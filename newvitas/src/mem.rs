//! Memory budget: DMR growth, free-memory queries, the asset arena and peak tracking.

use crate::config::{self, MIB};
use crate::sys;
use core::ffi::c_void;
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
    format!("small pieces {taken}/{whole} KiB, {missed} asked past it")
}

/// The small pieces' region first (no lock), then the system allocator, telling the log when
/// it cannot give memory (`crate::log::out_of_memory`) before the process aborts on it.
pub struct Guarded;

unsafe impl std::alloc::GlobalAlloc for Guarded {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        if let Some(p) = SMALL.take(l.size(), l.align(), crate::cpu::on_frame_thread) {
            return p;
        }
        let p = unsafe { std::alloc::System.alloc(l) };
        if p.is_null() {
            crate::log::out_of_memory(l.size());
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
            crate::log::out_of_memory(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        match SMALL.has(p) {
            // SAFETY: by its address it came from there, and its owner is done with it.
            true => unsafe { SMALL.give(p) },
            false => unsafe { std::alloc::System.dealloc(p, l) },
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
        let q = unsafe { std::alloc::System.realloc(p, l, n) };
        if q.is_null() {
            crate::log::out_of_memory(n);
        }
        q
    }
}

#[global_allocator]
static ALLOC: Guarded = Guarded;
