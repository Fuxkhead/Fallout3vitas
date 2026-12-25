//! Where each draw's uniforms (its matrices, light and colours) wait for the GPU.
//!
//! vitaGL keeps them in one ring of 2 MiB (`UNIFORM_CIRCULAR_POOL_SIZE`, source/utils/
//! gxm_utils.c), whatever `vglSetCircularPoolSize` says, and goes round it without asking
//! whether the GPU is done. The GPU reads a frame's colours while the next one or two frames
//! are being written; a skinned draw writes over 3 KiB. In a crowded room the ring came
//! round within that time, and the rooms, whose light is written once at the start of a
//! frame, were shaded with some other draw's numbers: flat red, green and white, tile by
//! tile, the shapes right (the user's video of the Super-Duper Mart, 2026-12-24; Rivet
//! City's market, Tenpenny Tower's lobby, the Citadel).
//!
//! build.rs has the linker send vitaGL's own calls here (`--wrap`), to a ring three
//! times the size in vitaGL's main RAM pool, of which half lay unused.

#[cfg(target_os = "vita")]
mod vita {
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    const SIZE: u32 = 6 * crate::config::MIB;
    static POOL: AtomicUsize = AtomicUsize::new(0);
    static AT: AtomicU32 = AtomicU32::new(0);
    static USED: AtomicU32 = AtomicU32::new(0);

    extern "C" {
        fn __real_vglReserveUniformCircularPoolBuffer(size: u32) -> *mut c_void;
    }

    /// Takes the ring's memory, after `vglInit`. Without it vitaGL's own is used.
    pub fn init() {
        let p = unsafe { crate::sys::vglAlloc(SIZE, crate::sys::VGL_MEM_RAM) };
        if p.is_null() {
            crate::warn!("Uniform ring: no {} MiB for it; vitaGL's own 2 MiB is used (colours may break in crowded rooms)", SIZE / crate::config::MIB);
            return;
        }
        POOL.store(p as usize, Ordering::Release);
        crate::info!("Uniform ring: {} MiB instead of vitaGL's 2", SIZE / crate::config::MIB);
    }

    /// Bytes written since the last call.
    pub fn take_used() -> u32 {
        USED.swap(0, Ordering::Relaxed)
    }

    /// vitaGL's calls come here. Only the thread that draws makes them.
    #[no_mangle]
    pub unsafe extern "C" fn __wrap_vglReserveUniformCircularPoolBuffer(size: u32) -> *mut c_void {
        let pool = POOL.load(Ordering::Relaxed);
        if pool == 0 || size > SIZE {
            return __real_vglReserveUniformCircularPoolBuffer(size);
        }
        let size = (size + 15) & !15;
        let at = AT.load(Ordering::Relaxed);
        let at = if at + size > SIZE { 0 } else { at };
        AT.store(at + size, Ordering::Relaxed);
        USED.fetch_add(size, Ordering::Relaxed);
        (pool + at as usize) as *mut c_void
    }

    /// Keeps the function above through the link's own pruning.
    #[used]
    static KEEP: unsafe extern "C" fn(u32) -> *mut c_void = __wrap_vglReserveUniformCircularPoolBuffer;
}

#[cfg(target_os = "vita")]
pub use vita::{init, take_used};

#[cfg(not(target_os = "vita"))]
pub fn init() {}
#[cfg(not(target_os = "vita"))]
pub fn take_used() -> u32 {
    0
}
