//! Thread-safe log: sceClibPrintf (for vita-agent-use / catlog) and ux0:data/newvitas/log.txt.
//! Performance and error lines carry a bottleneck tag.
//!
//! File writes go through a writer thread while the game runs: a memory-card write from the
//! main thread showed as one 43–56 ms frame in every 2 s stats window on the user's Vita.
//! While booting they are written at once by the thread that logs (a boot that hung lost
//! its last lines queued for the writer, 2026-11-28), and a watch thread writes, every 2 s,
//! the boot stage under way and the heap ([`stage`]).
use std::sync::atomic::{AtomicU32, AtomicBool, Ordering};

use std::ffi::CString;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::thread::JoinHandle;

#[derive(Clone, Copy)]
pub enum Tag {
    Info,
    Warn,
    Error,
    CpuBound,
    GpuBound,
    VmemBound,
    RamBound,
    BandwidthBound,
}

impl Tag {
    fn text(self) -> &'static str {
        match self {
            Tag::Info => "[info]",
            Tag::Warn => "[warn]",
            Tag::Error => "[error]",
            Tag::CpuBound => "[CPU-bound]",
            Tag::GpuBound => "[GPU-bound]",
            Tag::VmemBound => "[VMEM-bound]",
            Tag::RamBound => "[RAM-bound]",
            Tag::BandwidthBound => "[bandwidth-bound]",
        }
    }
}

static TX: Mutex<Option<Sender<String>>> = Mutex::new(None);
static WRITER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static FILE: Mutex<Option<File>> = Mutex::new(None);
/// Lines written at once (booting) rather than queued.
static SYNC: AtomicBool = AtomicBool::new(true);
static STAGE: Mutex<(&'static str, u64)> = Mutex::new(("start", 0));
/// The main-thread system that finished last (`World::note`): told with an out-of-memory
/// line, which otherwise says nothing of what was going on.
static LAST_SYSTEM: Mutex<&'static str> = Mutex::new("none");
/// When the frame loop last went round (µs), and the step under way within a system
/// ([`sub`]): the frame watch reads them ([`booted`]).
static FRAME_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SUB: Mutex<&'static str> = Mutex::new("none");

/// The frame loop went round.
pub fn frame_tick() {
    sample_heap();
    let now = crate::now_us();
    FRAME_AT.store(now, Ordering::Relaxed);
    if let Ok(mut t) = SUB_TIMES.try_lock() {
        t.list.clear();
        t.at = now;
        t.cur = "-";
    }
}

/// The time each named step (`sub`) took this frame, µs: a slow system says which of its
/// steps it was (the frame watch only speaks after 2 s; the fight's 200-300 ms frames
/// outside Raven Rock said nothing of where they went, 2026-12-12).
struct SubTimes {
    at: u64,
    cur: &'static str,
    list: Vec<(&'static str, u64)>,
}
static SUB_TIMES: Mutex<SubTimes> = Mutex::new(SubTimes { at: 0, cur: "-", list: Vec::new() });

fn sub_close(t: &mut SubTimes, now: u64) {
    let d = now.saturating_sub(t.at);
    let cur = t.cur;
    match t.list.iter_mut().find(|x| x.0 == cur) {
        Some(x) => x.1 += d,
        None => t.list.push((cur, d)),
    }
    t.at = now;
}

/// The steps' times since the last take (or the frame's start), and starts afresh.
pub fn sub_take() -> Vec<(&'static str, u64)> {
    let now = crate::now_us();
    let Ok(mut t) = SUB_TIMES.lock() else { return Vec::new() };
    sub_close(&mut t, now);
    t.cur = "-";
    std::mem::take(&mut t.list)
}

/// Names the step under way within a system, for the frame watch.
pub fn sub(name: &'static str) {
    if let Ok(mut g) = SUB.try_lock() {
        *g = name;
    }
    if let Ok(mut t) = SUB_TIMES.try_lock() {
        sub_close(&mut t, crate::now_us());
        t.cur = name;
    }
}
/// Above this heap use (MiB) lines are written straight into the file, not queued: the
/// queued lines die with the run when the heap runs out, and with them the lines that say
/// what was going on (two crashes in Megaton's ruins left the last 1-2 s out, 2026-12-08).
const HEAP_WRITE_THROUGH_MIB: f32 = 280.0;

/// Names the main-thread system that just finished.
pub fn mark(name: &'static str) {
    if let Ok(mut g) = LAST_SYSTEM.try_lock() {
        *g = name;
    }
}

/// The heap in use now, MiB (0 off the Vita).
/// The heap in use, as of this frame. `mallinfo` walks the allocator's free lists, so what
/// it costs grows as the heap fragments, and it was asked ~22 times a frame by `World::note`
/// and once per log line. Measured after each system's own span and before the next, it fell
/// outside every timer and showed up as `untracked`, climbing from 1 to 8 ms over a session
/// (device logs 2026-12-19). Taken once a frame now and handed out from here.
pub fn heap_now() -> f32 {
    f32::from_bits(HEAP_AT_FRAME.load(Ordering::Relaxed))
}

/// A heap reading taken now, whatever the frame's is: for `heap_watch` in gfxtest.txt.
pub fn heap_fresh() -> f32 {
    heap_mib()
}

/// Frames between readings: each walks every free piece of the heap, a millisecond of the
/// main thread with the allocator's lock held against all the others (1.14 ms a frame on
/// average, device logs 2026-12-25). Near its end the heap is looked at every frame.
const HEAP_EVERY: u32 = 15;

/// Takes the heap reading the coming frames go by. Called by [`frame_tick`].
fn sample_heap() {
    static LEFT: AtomicU32 = AtomicU32::new(0);
    let left = LEFT.load(Ordering::Relaxed);
    if left > 0 && heap_now() < HEAP_WRITE_THROUGH_MIB - 15.0 {
        LEFT.store(left - 1, Ordering::Relaxed);
        return;
    }
    LEFT.store(HEAP_EVERY - 1, Ordering::Relaxed);
    HEAP_AT_FRAME.store(heap_mib().to_bits(), Ordering::Relaxed);
}

/// The frame's heap reading (`f32` bits), so every caller in the frame shares one `mallinfo`.
static HEAP_AT_FRAME: AtomicU32 = AtomicU32::new(0);

pub fn init(dir: &str, path: &str) {
    let _ = std::fs::create_dir_all(dir);
    // The last run's log is kept beside (a quick second start replaced a whole session's
    // log, 2026-11-28).
    let prev = format!("{}_prev.txt", path.trim_end_matches(".txt"));
    let _ = std::fs::remove_file(&prev);
    let _ = std::fs::rename(path, &prev);
    let Ok(file) = File::create(path) else { return };
    *FILE.lock().unwrap() = Some(file);
    let (tx, rx) = channel::<String>();
    let handle = std::thread::Builder::new().name("nv_log".into()).stack_size(64 * 1024).spawn(move || {
        crate::cpu::beside();
        // Ends when every sender is dropped (shutdown), after writing what is queued. Lines
        // that wait together go in one write: each takes its turn at the card, which the
        // streets coming in want too.
        while let Ok(mut lines) = rx.recv() {
            while let Ok(l) = rx.try_recv() {
                lines.push_str(&l);
                if lines.len() > 32 * 1024 {
                    break;
                }
            }
            if let Some(f) = FILE.lock().unwrap().as_mut() {
                let _ = f.write_all(lines.as_bytes());
            }
        }
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.flush();
        }
    });
    if let Ok(h) = handle {
        *TX.lock().unwrap() = Some(tx);
        *WRITER.lock().unwrap() = Some(h);
    }
    // The boot watch: the stage under way every 2 s while booting.
    let _ = std::thread::Builder::new().name("nv_watch".into()).stack_size(32 * 1024).spawn(|| {
        while SYNC.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if !SYNC.load(Ordering::Relaxed) {
                break;
            }
            let (name, since) = *STAGE.lock().unwrap();
            let heap = heap_mib();
            write(Tag::Info, format_args!("boot watch: in \"{name}\" for {:.1} s, heap {heap:.1} MiB", (crate::now_us().saturating_sub(since)) as f64 / 1e6));
        }
    });
}

/// Names the boot stage now under way (the watch thread reports it).
pub fn stage(name: &'static str) {
    *STAGE.lock().unwrap() = (name, crate::now_us());
}

/// Booting is over: lines go to the writer thread, the watch stops.
pub fn booted() {
    SYNC.store(false, Ordering::Relaxed);
    // The frame watch: a frame that has not ended for 2 s is told with where it is (the
    // last system done, the step under way), every 2 s while it lasts: the march to the
    // Purifier stood still 14 s in the fight, then for good, with nothing to say where
    // (2026-12-12).
    let _ = std::thread::Builder::new().name("nv_frame_watch".into()).stack_size(32 * 1024).spawn(|| {
        crate::cpu::beside();
        loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let at = FRAME_AT.load(Ordering::Relaxed);
        let now = crate::now_us();
        if at == 0 || now.saturating_sub(at) < 2_000_000 {
            continue;
        }
        let last = LAST_SYSTEM.lock().map(|g| *g).unwrap_or("?");
        let sub = SUB.lock().map(|g| *g).unwrap_or("?");
        let line = format!("{:9.3} [warn] frame watch: the frame has run {:.1} s (after \"{last}\", in \"{sub}\"), heap {:.1} MiB\n", now as f64 / 1e6, now.saturating_sub(at) as f64 / 1e6, heap_mib());
        // Straight to the file (the writer thread may wait on a lock the frame holds).
        if let Ok(mut f) = FILE.try_lock() {
            if let Some(f) = f.as_mut() {
                let _ = f.write_all(line.as_bytes());
                let _ = f.flush();
            }
        }
        }
    });
}

#[cfg(target_os = "vita")]
fn heap_mib() -> f32 {
    // The small pieces' region counts as far as it is in use.
    unsafe { crate::sys::mallinfo() }.uordblks as f32 / 1048576.0 - crate::mem::small_untaken_mib()
}

#[cfg(not(target_os = "vita"))]
fn heap_mib() -> f32 {
    0.0
}

pub fn write(tag: Tag, msg: std::fmt::Arguments<'_>) {
    let seconds = crate::now_us() as f64 / 1e6;
    let line = format!("{seconds:9.3} {} {msg}\n", tag.text());
    platform_print(&line);
    if SYNC.load(Ordering::Relaxed) || heap_now() > HEAP_WRITE_THROUGH_MIB {
        if let Some(f) = FILE.lock().unwrap().as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
        return;
    }
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.send(line);
    }
}

/// An allocation the heap could not give (the run is about to abort: Rust's allocation
/// failure ends the process without a panic, and the queued lines with it): one line
/// written straight into the log file without allocating, the heap's use with it. Only the
/// first few are written.
pub fn out_of_memory(bytes: usize) {
    static TOLD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if TOLD.fetch_add(1, Ordering::Relaxed) >= 4 {
        return;
    }
    struct Buf {
        b: [u8; 320],
        n: usize,
    }
    impl std::fmt::Write for Buf {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let k = s.len().min(self.b.len() - self.n);
            self.b[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut buf = Buf { b: [0; 320], n: 0 };
    let last = LAST_SYSTEM.try_lock().map(|g| *g).unwrap_or("?");
    // The step within (`sub`), when one was marked.
    let step = SUB.try_lock().map(|g| *g).unwrap_or("?");
    let _ = std::fmt::Write::write_fmt(
        &mut buf,
        format_args!(
            "{:9.3} [error] OUT OF MEMORY: {bytes} bytes not given (heap {:.1} MiB in use of {} MiB), after the main thread's {last} (last step marked: {step}); a room of {:.1} MiB being read whole; the run ends\n",
            crate::now_us() as f64 / 1e6,
            heap_mib(),
            crate::config::NEWLIB_HEAP / crate::config::MIB,
            nvv_render::cooked::WHOLE.load(Ordering::Relaxed) as f32 / 1048576.0
        ),
    );
    if let Ok(mut g) = FILE.try_lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(&buf.b[..buf.n]);
            let _ = f.flush();
        }
    }
}

/// A panic (the run is about to end): its line written straight into the log file, the
/// queued lines first, so the reason is kept (a worker's panic left nothing in the log,
/// crash dump 2026-11-29 19:08).
pub fn panicked(text: &str) {
    let line = format!("{:9.3} [error] PANIC: {text}\n", crate::now_us() as f64 / 1e6);
    // The writer may be at the file this moment (the crash at an intercom left no word of
    // itself, device log 2026-12-29): waited for, a fifth of a second at most.
    for _ in 0..100 {
        let mut g = match FILE.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(g)) => g.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
                continue;
            }
        };
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
        break;
    }
}

/// A line written straight into the log file after `shutdown` (the writer is gone): what
/// happened to a restart that came back.
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
pub fn after_shutdown(text: &str) {
    let line = format!("{:9.3} [error] {text}
", crate::now_us() as f64 / 1e6);
    if let Ok(mut g) = FILE.try_lock() {
        if let Some(f) = g.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

/// Writes out everything queued and stops the writer. Call before exiting the process.
pub fn shutdown() {
    drop(TX.lock().unwrap().take());
    if let Some(h) = WRITER.lock().unwrap().take() {
        let _ = h.join();
    }
}

#[cfg(target_os = "vita")]
fn platform_print(line: &str) {
    if let Ok(c) = CString::new(line) {
        unsafe { crate::sys::sceClibPrintf(c"%s".as_ptr(), c.as_ptr()) };
    }
}

#[cfg(not(target_os = "vita"))]
fn platform_print(line: &str) {
    let _ = CString::new(line); // keeps the import used on the host
    eprint!("{line}");
}

#[macro_export]
macro_rules! info { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Info, format_args!($($a)*)) } }
#[macro_export]
macro_rules! warn { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Warn, format_args!($($a)*)) } }
#[macro_export]
macro_rules! error { ($($a:tt)*) => { $crate::log::write($crate::log::Tag::Error, format_args!($($a)*)) } }
#[macro_export]
macro_rules! perf { ($tag:ident, $($a:tt)*) => { $crate::log::write($crate::log::Tag::$tag, format_args!($($a)*)) } }
