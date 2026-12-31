//! Memory budget: DMR growth, free-memory queries, the asset arena and peak tracking.

use crate::config::{self, MIB};
use crate::sys;
use core::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug)]
pub struct Free {
    pub user: u32,
    pub cdram: u32,
    pub phycont: u32,
}

pub fn query_free() -> Free {
    let mut info = sys::SceKernelFreeMemorySizeInfo {
        size: core::mem::size_of::<sys::SceKernelFreeMemorySizeInfo>() as i32,
        ..Default::default()
    };
    unsafe { sys::sceKernelGetFreeMemorySize(&mut info) };
    Free { user: info.size_user as u32, cdram: info.size_cdram as u32, phycont: info.size_phycont as u32 }
}

/// Returns free bytes in vitaGL's CDRAM (`VGL_MEM_VRAM`) pool.
pub fn vram_free() -> usize {
    unsafe { sys::vglMemFree(sys::VGL_MEM_VRAM) }
}

fn mib(bytes: u64) -> f32 {
    bytes as f32 / MIB as f32
}

static GRANTED: Mutex<u32> = Mutex::new(0);

/// Grows the MAIN budget through DMR. Returns the bytes granted (0 without DMR).
pub fn grow_budget() -> u32 {
    let before = query_free().user;
    let mut total = 0u32;
    let mut last_err = 0u32;
    for step in config::GROW_STEPS {
        loop {
            let ret = unsafe { sys::sceAppMgrGrowMemory(step, 1) };
            if ret < 0 {
                last_err = ret as u32;
                break;
            }
            total += step;
        }
    }
    *GRANTED.lock().unwrap() = total;
    if total == 0 {
        crate::perf!(RamBound, "DMR: no growth granted (last error 0x{last_err:08X}). Install DMR under *KERNEL.");
    } else {
        let after = query_free().user;
        crate::info!(
            "DMR: MAIN budget grown by {:.1} MiB (free RAM {:.1} -> {:.1} MiB; the cap is 381 MiB in total)",
            mib(total as u64),
            mib(before as u64),
            mib(after as u64)
        );
    }
    total
}

/// One block of main RAM the engine sub-allocates for asset caches.
pub struct Arena {
    pub block: sys::SceUID,
    #[allow(dead_code)] // the cache allocator built on the arena reads it
    pub base: *mut u8,
    pub size: u32,
}

impl Arena {
    pub fn reserve(wanted: u32) -> Option<Arena> {
        let mut size = wanted & !(MIB - 1);
        while size >= 16 * MIB {
            let block =
                unsafe { sys::sceKernelAllocMemBlock(c"nv_arena".as_ptr(), sys::SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, size, core::ptr::null_mut()) };
            if block >= 0 {
                let mut base: *mut c_void = core::ptr::null_mut();
                unsafe { sys::sceKernelGetMemBlockBase(block, &mut base) };
                crate::info!("Arena: reserved {:.0} MiB for asset caches", mib(size as u64));
                return Some(Arena { block, base: base.cast(), size });
            }
            size -= 8 * MIB;
        }
        crate::perf!(RamBound, "Arena: could not reserve even 16 MiB of main RAM");
        None
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        unsafe { sys::sceKernelFreeMemBlock(self.block) };
    }
}

#[derive(Default)]
struct Peaks {
    heap: usize,
    gl_ram: usize,
    gl_vram: usize,
}
static PEAKS: Mutex<Peaks> = Mutex::new(Peaks { heap: 0, gl_ram: 0, gl_vram: 0 });

/// Logs current and peak use; tags [RAM-bound]/[VMEM-bound] over the ceilings.
pub fn report(label: &str, arena_size: u32, gl_ram_pool: u32, gl_vram_pool: u32) {
    let f = query_free();
    let heap = unsafe { sys::mallinfo() }.uordblks;
    let gl_ram_free = unsafe { sys::vglMemFree(sys::VGL_MEM_RAM) };
    let gl_vram_free = unsafe { sys::vglMemFree(sys::VGL_MEM_VRAM) };
    let gl_ram = (gl_ram_pool as usize).saturating_sub(gl_ram_free);
    let gl_vram = (gl_vram_pool as usize).saturating_sub(gl_vram_free);

    let mut p = PEAKS.lock().unwrap();
    p.heap = p.heap.max(heap);
    p.gl_ram = p.gl_ram.max(gl_ram);
    p.gl_vram = p.gl_vram.max(gl_vram);

    let ram_now = (heap + gl_ram) as u64 + arena_size as u64;
    let ram_peak = (p.heap + p.gl_ram) as u64 + arena_size as u64;
    let granted = *GRANTED.lock().unwrap();
    crate::info!(
        "MEM {label} | {} | RAM now {:.1} peak {:.1} / {:.0} MiB (heap {:.1}/{:.0}, glRAM {:.1}/{:.0}, arena {:.0}, DMR +{:.0}, free {:.1}) \
         | VMEM now {:.1} peak {:.1} / {:.0} MiB (pool {:.1}, free {:.1}) | phycont free {:.1}",
        small_line(),
        mib(ram_now),
        mib(ram_peak),
        mib(config::RAM_CEILING as u64),
        mib(heap as u64),
        mib(config::NEWLIB_HEAP as u64),
        mib(gl_ram as u64),
        mib(gl_ram_pool as u64),
        mib(arena_size as u64),
        mib(granted as u64),
        mib(f.user as u64),
        mib(gl_vram as u64),
        mib(p.gl_vram as u64),
        mib(config::VMEM_CEILING as u64),
        mib(gl_vram_pool as u64),
        mib(f.cdram as u64),
        mib(f.phycont as u64),
    );
    if ram_peak > config::RAM_CEILING as u64 {
        crate::perf!(RamBound, "RAM peak {:.1} MiB is over the {:.0} MiB ceiling", mib(ram_peak), mib(config::RAM_CEILING as u64));
    }
    if p.gl_vram > config::VMEM_CEILING as usize {
        crate::perf!(VmemBound, "VMEM peak {:.1} MiB is over the {:.0} MiB ceiling", mib(p.gl_vram as u64), mib(config::VMEM_CEILING as u64));
    }
}


/// The small pieces' own region (`crate::pool`): 2% of the heap, taken before anything else.
static SMALL: crate::pool::Pool = crate::pool::Pool::new();
const SMALL_BYTES: usize = 6 * MIB as usize;

/// Takes the small pieces' region (at the start, while the heap has it in one piece).
pub fn small_region() {
    let l = std::alloc::Layout::from_size_align(SMALL_BYTES, 16).unwrap();
    // SAFETY: the size is not zero; the block is never given back.
    let p = unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, l) };
    if p.is_null() {
        crate::warn!("Memory: no region for the small pieces; they come from the heap");
        return;
    }
    unsafe { SMALL.give_region(p, SMALL_BYTES) };
}

/// Small pieces come from their region from now on: the game's data is in (what is read at
/// boot stays for good, and would fill it).
pub fn small_open() {
    SMALL.open();
}

/// What of the region no size has taken yet, MiB: held, but not in use.
pub fn small_untaken_mib() -> f32 {
    let (taken, whole, _) = SMALL.state();
    (whole - taken) as f32 / 1024.0
}

/// The region in a word, for the log.
pub fn small_line() -> String {
    let (taken, whole, missed) = SMALL.state();
    format!("small pieces {taken}/{whole} KiB, {missed} asked past it, {} big ones beside the heap", OUTSIDE_COUNT.load(Ordering::Relaxed))
}

/// Room kept aside in one piece for a save (`crate::world`): given back to the heap just
/// before the game's state is copied for it, taken again once the save is written. The heap
/// had 29 MiB free at 270.7 MiB in use and still no 1.6 MiB in one piece for that copy: two
/// runs ended at the start of an autosave (2026-12-12). It is also the first thing given to
/// a request the heap has no piece for ([`Guarded::rescue`]): a bare pointer, so that no
/// lock is taken there.
static RESERVE: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
pub const RESERVE_BYTES: usize = 6 * MIB as usize;
fn reserve_layout() -> std::alloc::Layout {
    std::alloc::Layout::from_size_align(RESERVE_BYTES, 16).unwrap()
}

/// Takes the room aside, if it is not held. False when the heap has no such piece now.
pub fn reserve_fill() -> bool {
    if !RESERVE.load(Ordering::Acquire).is_null() {
        return true;
    }
    // SAFETY: the size is not zero.
    let p = unsafe { std::alloc::GlobalAlloc::alloc(&std::alloc::System, reserve_layout()) };
    if p.is_null() {
        return false;
    }
    if RESERVE.compare_exchange(core::ptr::null_mut(), p, Ordering::AcqRel, Ordering::Acquire).is_err() {
        // SAFETY: just taken, and nobody else has it.
        unsafe { std::alloc::GlobalAlloc::dealloc(&std::alloc::System, p, reserve_layout()) };
    }
    true
}

/// Gives the room back to the heap: the bytes given.
pub fn reserve_release() -> usize {
    let p = RESERVE.swap(core::ptr::null_mut(), Ordering::AcqRel);
    if p.is_null() {
        return 0;
    }
    // SAFETY: taken in `reserve_fill` with this layout; the swap makes it ours alone.
    unsafe { std::alloc::GlobalAlloc::dealloc(&std::alloc::System, p, reserve_layout()) };
    RESERVE_BYTES
}

/// The bytes held aside now.
pub fn reserve_held() -> usize {
    if RESERVE.load(Ordering::Acquire).is_null() {
        0
    } else {
        RESERVE_BYTES
    }
}

/// Requests the heap had no piece for since [`take_short`], the biggest of them, and the
/// longest one waited (ms).
static SHORT: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// What fell short of memory since the last call: how many requests, the biggest (bytes),
/// the longest wait (ms). None when nothing did.
pub fn take_short() -> Option<(u32, u32, u32)> {
    if SHORT[0].load(Ordering::Relaxed) == 0 {
        return None;
    }
    let [n, most, wait] = [0, 1, 2].map(|i| SHORT[i].swap(0, Ordering::Relaxed));
    Some((n, most, wait))
}

/// Milliseconds between two tries of a request that waits, and how many: a worker waits up
/// to 3 s (the other reads end, the main thread lets go of what it can), the main thread
/// half a second (the workers end theirs).
const RETRY_MS: u64 = 5;
const RETRIES: u32 = 600;
const RETRIES_MAIN: u32 = 100;

/// Big pieces taken straight from the system, beside the heap: where each lies (0: a free
/// place, 1: being taken) and its block. About 8 MiB of the app's memory is in no heap, and
/// each piece goes back whole, so it does not crumble: a run of 1 h 44 min ended for want of
/// 2 MB in one piece, with 38 MiB of the heap free in crumbs (device log 2026-12-29).
static OUTSIDE: [(AtomicUsize, AtomicI32); 16] = [const { (AtomicUsize::new(0), AtomicI32::new(0)) }; 16];
static OUTSIDE_COUNT: AtomicU32 = AtomicU32::new(0);
/// The smallest piece worth a block of its own, and what is left to the system.
const OUTSIDE_FROM: usize = 128 * 1024;
const OUTSIDE_LEFT: usize = 2 * MIB as usize;

#[cold]
fn outside_take(size: usize, align: usize) -> *mut u8 {
    let whole = (size + 0xFFF) & !0xFFF;
    if size < OUTSIDE_FROM || align > 4096 || (query_free().user as usize) < whole + OUTSIDE_LEFT {
        return core::ptr::null_mut();
    }
    let Some(place) = OUTSIDE.iter().find(|o| o.0.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Relaxed).is_ok()) else { return core::ptr::null_mut() };
    let block = unsafe { sys::sceKernelAllocMemBlock(c"nv_big".as_ptr(), sys::SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, whole as _, core::ptr::null_mut()) };
    let mut base: *mut c_void = core::ptr::null_mut();
    if block >= 0 {
        unsafe { sys::sceKernelGetMemBlockBase(block, &mut base) };
    }
    if base.is_null() {
        if block >= 0 {
            unsafe { sys::sceKernelFreeMemBlock(block) };
        }
        place.0.store(0, Ordering::Release);
        return core::ptr::null_mut();
    }
    place.1.store(block as i32, Ordering::Relaxed);
    OUTSIDE_COUNT.fetch_add(1, Ordering::AcqRel);
    place.0.store(base as usize, Ordering::Release);
    base.cast()
}

/// The place of a piece from [`outside_take`].
fn outside_of(p: *mut u8) -> Option<&'static (AtomicUsize, AtomicI32)> {
    if p.is_null() || OUTSIDE_COUNT.load(Ordering::Acquire) == 0 || p as usize & 0xFFF != 0 {
        return None;
    }
    OUTSIDE.iter().find(|o| o.0.load(Ordering::Acquire) == p as usize)
}

fn outside_give(o: &(AtomicUsize, AtomicI32)) {
    unsafe { sys::sceKernelFreeMemBlock(o.1.load(Ordering::Relaxed) as _) };
    OUTSIDE_COUNT.fetch_sub(1, Ordering::AcqRel);
    o.0.store(0, Ordering::Release);
}

/// The small pieces' region first (no lock), then the system allocator. A request it has no
/// piece for waits for one ([`Self::rescue`]); one that never gets it is told to the log
/// (`crate::log::out_of_memory`) before the process aborts on it.
pub struct Guarded;

impl Guarded {
    /// A request of `size` bytes the heap could not give: the save's room goes back to it
    /// and the request is made again, then every few ms while others end what they are at.
    /// The run used to end there: three cells of the wasteland read at once, 2.5 MiB wanted
    /// in one piece with 30 MiB free in many (device log 2026-12-28).
    #[cold]
    fn rescue(size: usize, align: usize, again: &dyn Fn() -> *mut u8) -> *mut u8 {
        SHORT[1].fetch_max(size as u32, Ordering::Relaxed);
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        let p = outside_take(size, align);
        if !p.is_null() {
            return p;
        }
        if reserve_release() > 0 {
            let p = again();
            if !p.is_null() {
                return p;
            }
        }
        let tries = if crate::cpu::on_frame_thread() { RETRIES_MAIN } else { RETRIES };
        for i in 1..=tries {
            unsafe { sys::sceKernelDelayThread(RETRY_MS as u32 * 1000) };
            let p = match again() {
                p if p.is_null() => outside_take(size, align),
                p => p,
            };
            if !p.is_null() {
                SHORT[2].fetch_max(i * RETRY_MS as u32, Ordering::Relaxed);
                return p;
            }
        }
        crate::log::out_of_memory(size);
        core::ptr::null_mut()
    }
}

unsafe impl std::alloc::GlobalAlloc for Guarded {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        if let Some(p) = SMALL.take(l.size(), l.align(), crate::cpu::on_frame_thread) {
            return p;
        }
        let p = unsafe { std::alloc::System.alloc(l) };
        if p.is_null() {
            return Self::rescue(l.size(), l.align(), &|| unsafe { std::alloc::System.alloc(l) });
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        if let Some(p) = SMALL.take(l.size(), l.align(), crate::cpu::on_frame_thread) {
            // SAFETY: a piece holds at least what was asked.
            unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            return p;
        }
        let p = unsafe { std::alloc::System.alloc_zeroed(l) };
        if p.is_null() {
            let p = Self::rescue(l.size(), l.align(), &|| unsafe { std::alloc::System.alloc_zeroed(l) });
            if outside_of(p).is_some() {
                // SAFETY: the block holds at least what was asked.
                unsafe { std::ptr::write_bytes(p, 0, l.size()) };
            }
            return p;
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        match SMALL.has(p) {
            // SAFETY: by its address it came from there, and its owner is done with it.
            true => unsafe { SMALL.give(p) },
            false => match outside_of(p) {
                Some(o) => outside_give(o),
                None => unsafe { std::alloc::System.dealloc(p, l) },
            },
        }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, n: usize) -> *mut u8 {
        if SMALL.has(p) {
            if n <= SMALL.room(p) {
                return p;
            }
            // SAFETY: the new size is over the piece's room, so not zero; both blocks hold
            // the old size's bytes.
            unsafe {
                let q = self.alloc(std::alloc::Layout::from_size_align_unchecked(n, l.align()));
                if !q.is_null() {
                    std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
                    SMALL.give(p);
                }
                return q;
            }
        }
        if let Some(o) = outside_of(p) {
            if n <= (l.size() + 0xFFF) & !0xFFF && n >= OUTSIDE_FROM && n > l.size() {
                // (Within its last page.)
                return p;
            }
            // SAFETY: as above; the old block is let go of after the copy.
            unsafe {
                let q = self.alloc(std::alloc::Layout::from_size_align_unchecked(n, l.align()));
                if !q.is_null() {
                    std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
                    outside_give(o);
                }
                return q;
            }
        }
        let q = unsafe { std::alloc::System.realloc(p, l, n) };
        if q.is_null() {
            // (A realloc that gives nothing leaves the block it was asked to grow as it is.)
            let q = Self::rescue(n, l.align(), &|| unsafe { std::alloc::System.realloc(p, l, n) });
            if outside_of(q).is_some() {
                // SAFETY: a new block, the old one still whole.
                unsafe {
                    std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
                    std::alloc::System.dealloc(p, l);
                }
            }
            return q;
        }
        q
    }
}

#[global_allocator]
static ALLOC: Guarded = Guarded;
