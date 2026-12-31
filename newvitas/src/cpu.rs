//! Clocks and cores. The app only reads clocks; the overclock is the user's to set.

use crate::config;
use crate::sys;

pub fn core_mask(core: usize) -> i32 {
    match core {
        0 => sys::SCE_KERNEL_CPU_MASK_USER_0,
        1 => sys::SCE_KERNEL_CPU_MASK_USER_1,
        2 => sys::SCE_KERNEL_CPU_MASK_USER_2,
        _ => sys::SCE_KERNEL_CPU_MASK_USER_3,
    }
}

/// Pins the calling thread to one core. False when the kernel refuses (core 3 without CapUnlocker).
pub fn pin_current_thread(core: usize) -> bool {
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), core_mask(core)) >= 0 }
}

/// The main thread's priority (64 high to 191 low): over every thread of the game's but the
/// sound's, the display's and the tick's, which have cores of their own.
///
/// It started at the system's default of 160, and Rust's threads at 159. Those not pinned to
/// a core (the texture readers of a cell coming in, three to a cell; the path maps put
/// together) went to whichever core ran the least important thread, and with cores 1 and 2
/// at work that was core 0: they held the frame up for as long as they had something to do.
/// Every step of a frame grew at once as streets streamed in, 370 to 570 ms in Grayditch
/// (priorities: crash dump 2026-12-25; frames: device log of the same day).
pub const MAIN_PRIORITY: i32 = 112;

/// The threads a frame waits for: the main thread and the game's tick.
static FRAME_THREADS: [std::sync::atomic::AtomicI32; 2] = [std::sync::atomic::AtomicI32::new(0), std::sync::atomic::AtomicI32::new(0)];

/// Notes the calling thread as one a frame waits for (`k` 0 the main thread, 1 the tick).
pub fn is_frame_thread(k: usize) {
    FRAME_THREADS[k].store(unsafe { sys::sceKernelGetThreadId() }, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the calling thread is one a frame waits for.
pub fn on_frame_thread() -> bool {
    let id = unsafe { sys::sceKernelGetThreadId() };
    FRAME_THREADS.iter().any(|t| t.load(std::sync::atomic::Ordering::Relaxed) == id)
}

/// Pins the main thread to core 0 and puts it over the threads beside it.
pub fn main_thread() {
    is_frame_thread(0);
    pin_current_thread(0);
    let r = unsafe { sys::sceKernelChangeThreadPriority(0, MAIN_PRIORITY) };
    if r < 0 {
        crate::warn!("Main thread: its priority stays the system's ({r:#010x})");
    }
}

static CORE3: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps the calling thread off the main thread's core: on any of the others.
pub fn beside() {
    let two = sys::SCE_KERNEL_CPU_MASK_USER_1 | sys::SCE_KERNEL_CPU_MASK_USER_2;
    let id = unsafe { sys::sceKernelGetThreadId() };
    let set = |mask: i32| unsafe { sys::sceKernelChangeThreadCpuAffinityMask(id, mask) >= 0 };
    if !(CORE3.load(std::sync::atomic::Ordering::Relaxed) && set(two | sys::SCE_KERNEL_CPU_MASK_USER_3)) {
        set(two);
    }
}

pub fn current_core() -> usize {
    (unsafe { sys::sceKernelGetCpuId() } & 3) as usize
}

pub fn report_clocks() {
    let (arm, bus, gpu, xbar) = unsafe {
        (
            sys::scePowerGetArmClockFrequency(),
            sys::scePowerGetBusClockFrequency(),
            sys::scePowerGetGpuClockFrequency(),
            sys::scePowerGetGpuXbarClockFrequency(),
        )
    };
    // scePowerGetGpuClockFrequency reads 0 from a game app on 3.65 [observed on the user's Vita].
    let gpu_text = if gpu > 0 { format!("{gpu} MHz") } else { "not reported".to_string() };
    crate::info!("Clocks: CPU {arm} MHz, bus {bus} MHz, GPU {gpu_text}, GPU xbar {xbar} MHz");
    if arm < config::EXPECTED_ARM_MHZ {
        // scePower does not see PSVshell's overclock (observed), so this is a reminder, not proof.
        crate::warn!(
            "scePower reports CPU {arm} MHz. If you have not, set the overclock yourself in PSVshell \
             (444/222/222/166 or {}/222); it raises heat and wear. PSVshell's clocks do not show here.",
            config::EXPECTED_ARM_MHZ
        );
    }
    if gpu > 0 && gpu < config::EXPECTED_GPU_MHZ {
        crate::perf!(GpuBound, "GPU at {gpu} MHz, below the {} MHz target (PSVshell).", config::EXPECTED_GPU_MHZ);
    }
    // The user's fell from 166 to 111 between two sessions and nothing said so for days.
    if xbar > 0 && xbar < config::EXPECTED_XBAR_MHZ {
        crate::warn!("GPU xbar (its way to memory) at {xbar} MHz, not {}: dense places run slower. Set it in PSVshell (XBAR) and save the profile.", config::EXPECTED_XBAR_MHZ);
    }
}

/// Runs a short thread pinned to core 3. True when CapUnlocker lets it run there.
pub fn probe_core3() -> bool {
    let result = std::thread::Builder::new()
        .name("nv_core3_probe".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            if !pin_current_thread(3) {
                return Err("affinity refused");
            }
            unsafe { sys::sceKernelDelayThread(1000) }; // let the scheduler move it
            if current_core() == 3 { Ok(()) } else { Err("ran elsewhere") }
        })
        .map(|h| h.join().unwrap_or(Err("panicked")));
    match result {
        Ok(Ok(())) => {
            CORE3.store(true, std::sync::atomic::Ordering::Relaxed);
            crate::info!("Core 3: available (CapUnlocker active)");
            true
        }
        Ok(Err(why)) => {
            crate::warn!("Core 3: {why}; CapUnlocker missing, running on 3 cores");
            false
        }
        Err(e) => {
            crate::warn!("Core 3: probe thread not created ({e}); running on 3 cores");
            false
        }
    }
}
