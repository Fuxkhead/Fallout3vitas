//! Small pieces of memory without the heap's lock.
//!
//! newlib's heap has one lock for everything, and a thread that waits for it goes to sleep in
//! the kernel. The game's tick asks for memory some 460 times and gives as much back (his own
//! game on the PC, 2026-12-25), and a path map put together beside it asks 40,000 times: on
//! crossing into a new square of the map the two took turns at the lock for 1 to 3 seconds,
//! ticks of 30 to 206 ms each with the frame waiting for them, and the map took 3 s instead of
//! 0.3 (device log 2026-12-25: the ticks' waits lie on their parts as their requests do, not
//! as their work does).
//!
//! Pieces up to 1 KiB come from one region taken at the start: a list of free pieces for each
//! size, taken from and given back to with one atomic exchange, so nobody ever waits for
//! anybody. With the region used up (or before [`Pool::open`]) they come from the heap as
//! before; which of the two a piece is from is seen by its address.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

/// The largest piece kept here, bytes.
pub const MOST: usize = 1024;
/// The sizes: every 8 bytes to 128, every 16 to 256, every 32 to 512, every 64 to 1024.
const SIZES: usize = 40;
/// What a size takes from the region at a time, bytes.
const PAGE: usize = 16 * 1024;
/// The most pages a region has.
const PAGES: usize = 1024;

const fn class_of(size: usize) -> usize {
    match size {
        0..=128 => (if size == 0 { 1 } else { size }).div_ceil(8) - 1,
        129..=256 => 16 + (size - 129) / 16,
        257..=512 => 24 + (size - 257) / 32,
        _ => 32 + (size - 513) / 64,
    }
}

const fn size_of_class(class: usize) -> usize {
    match class {
        0..=15 => (class + 1) * 8,
        16..=23 => 128 + (class - 15) * 16,
        24..=31 => 256 + (class - 23) * 32,
        _ => 512 + (class - 31) * 64,
    }
}

pub struct Pool {
    base: AtomicUsize,
    /// Pages in the region, and those given to a size so far.
    pages: AtomicU32,
    taken: AtomicU32,
    open: AtomicBool,
    /// Each size's free pieces: the first one's place (its distance from the base in eighths,
    /// plus one; 0 none) in the low half, and in the high half a count that goes up with
    /// every change, so a list that changed and changed back is not taken for the same one.
    free: [AtomicU64; SIZES],
    /// The size a page was given to.
    class: [AtomicU8; PAGES],
    /// Requests of a small size the region could not serve since it opened.
    missed: AtomicU32,
}

impl Pool {
    #[allow(clippy::declare_interior_mutable_const)]
    pub const fn new() -> Pool {
        const NONE: AtomicU64 = AtomicU64::new(0);
        const PLAIN: AtomicU8 = AtomicU8::new(0);
        Pool {
            base: AtomicUsize::new(0),
            pages: AtomicU32::new(0),
            taken: AtomicU32::new(0),
            open: AtomicBool::new(false),
            free: [NONE; SIZES],
            class: [PLAIN; PAGES],
            missed: AtomicU32::new(0),
        }
    }

    /// The region pieces come from, `len` bytes at `base` (8-aligned, never given back).
    ///
    /// # Safety
    /// Nothing else may use those bytes from now on.
    pub unsafe fn give_region(&self, base: *mut u8, len: usize) {
        if base.is_null() || self.base.load(Ordering::Relaxed) != 0 {
            return;
        }
        self.pages.store((len / PAGE).min(PAGES) as u32, Ordering::Relaxed);
        self.base.store(base as usize, Ordering::Release);
    }

    /// Pieces are served from now on. Not from the start: what the game reads as it boots
    /// stays for good and would fill the region.
    pub fn open(&self) {
        self.open.store(self.base.load(Ordering::Acquire) != 0, Ordering::Release);
    }

    fn place(&self, base: usize, p: usize) -> u32 {
        ((p - base) / 8 + 1) as u32
    }

    /// The next free piece's place, kept in a free piece's first four bytes.
    ///
    /// # Safety
    /// `at` is a place in the region.
    unsafe fn link(&self, base: usize, at: u32) -> &AtomicU32 {
        unsafe { &*((base + (at as usize - 1) * 8) as *const AtomicU32) }
    }

    /// Whether `p` is a piece of the region.
    pub fn has(&self, p: *const u8) -> bool {
        let base = self.base.load(Ordering::Relaxed);
        base != 0 && (p as usize).wrapping_sub(base) < self.pages.load(Ordering::Relaxed) as usize * PAGE
    }

    /// A piece for `size` bytes aligned to `align`, or None (it comes from the heap then).
    /// `last` says whether the asker may use the region's last third (the frame and the tick:
    /// the loaders leave them that much).
    #[inline]
    pub fn take(&self, size: usize, align: usize, last: impl FnOnce() -> bool) -> Option<*mut u8> {
        if size > MOST || align > 8 || !self.open.load(Ordering::Acquire) {
            return None;
        }
        let (base, class) = (self.base.load(Ordering::Relaxed), class_of(size));
        let head = &self.free[class];
        let mut now = head.load(Ordering::Acquire);
        loop {
            let at = now as u32;
            if at == 0 {
                return self.new_page(base, class, last);
            }
            // The piece may be taken by another at this moment and its first bytes be
            // anything: the count in `now` makes the exchange fail then.
            // SAFETY: a place from the list lies in the region, which stays mapped.
            let next = unsafe { self.link(base, at) }.load(Ordering::Relaxed);
            let then = (((now >> 32) as u32).wrapping_add(1) as u64) << 32 | next as u64;
            match head.compare_exchange_weak(now, then, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some((base + (at as usize - 1) * 8) as *mut u8),
                Err(n) => now = n,
            }
        }
    }

    /// Puts a chain of free pieces, `first` to `end` linked already, before a size's others.
    fn put(&self, base: usize, class: usize, first: u32, end: u32) {
        let head = &self.free[class];
        let mut now = head.load(Ordering::Relaxed);
        loop {
            // SAFETY: `end` is a place in the region that is ours until the exchange.
            unsafe { self.link(base, end) }.store(now as u32, Ordering::Relaxed);
            let then = (((now >> 32) as u32).wrapping_add(1) as u64) << 32 | first as u64;
            match head.compare_exchange_weak(now, then, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return,
                Err(n) => now = n,
            }
        }
    }

    /// A page for a size with no free pieces: its first piece back, the others in its list.
    #[cold]
    fn new_page(&self, base: usize, class: usize, last: impl FnOnce() -> bool) -> Option<*mut u8> {
        let pages = self.pages.load(Ordering::Relaxed);
        let most = if last() { pages } else { pages - pages / 3 };
        let Ok(page) = self.taken.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < most).then_some(n + 1)) else {
            self.missed.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        self.class[page as usize].store(class as u8, Ordering::Release);
        let start = base + page as usize * PAGE;
        let (size, n) = (size_of_class(class), PAGE / size_of_class(class));
        for k in 1..n - 1 {
            // SAFETY: the page is this caller's alone until `put`.
            unsafe { self.link(base, self.place(base, start + k * size)) }.store(self.place(base, start + (k + 1) * size), Ordering::Relaxed);
        }
        self.put(base, class, self.place(base, start + size), self.place(base, start + (n - 1) * size));
        Some(start as *mut u8)
    }

    /// How many bytes a piece of the region holds.
    pub fn room(&self, p: *const u8) -> usize {
        let base = self.base.load(Ordering::Relaxed);
        size_of_class(self.class[(p as usize - base) / PAGE].load(Ordering::Acquire) as usize)
    }

    /// Gives a piece back.
    ///
    /// # Safety
    /// `p` came from [`Pool::take`] ([`Pool::has`]) and is not used again.
    #[inline]
    pub unsafe fn give(&self, p: *mut u8) {
        let base = self.base.load(Ordering::Relaxed);
        let class = self.class[(p as usize - base) / PAGE].load(Ordering::Acquire) as usize;
        let at = self.place(base, p as usize);
        self.put(base, class, at, at);
    }

    /// (KiB given to the sizes, KiB of the region, requests it could not serve).
    pub fn state(&self) -> (usize, usize, u32) {
        let kib = |a: &AtomicU32| a.load(Ordering::Relaxed) as usize * PAGE / 1024;
        (kib(&self.taken), kib(&self.pages), self.missed.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(pages: usize) -> &'static Pool {
        let p: &'static Pool = Box::leak(Box::new(Pool::new()));
        let mem: &'static mut [u64] = Box::leak(vec![0u64; pages * PAGE / 8].into_boxed_slice());
        unsafe { p.give_region(mem.as_mut_ptr() as *mut u8, pages * PAGE) };
        assert!(p.take(8, 8, || true).is_none(), "closed until opened");
        p.open();
        p
    }

    #[test]
    fn every_size_fits_its_class_and_no_smaller_one() {
        for size in 1..=MOST {
            let c = class_of(size);
            assert!(c < SIZES && size_of_class(c) >= size, "{size}");
            assert!(c == 0 || size_of_class(c - 1) < size, "{size}");
            assert_eq!(size_of_class(c) % 8, 0);
        }
        assert_eq!(size_of_class(SIZES - 1), MOST);
    }

    #[test]
    fn a_piece_given_back_is_used_again() {
        let p = pool(4);
        let a = p.take(40, 8, || true).unwrap();
        assert!(p.has(a) && p.room(a) == 40 && a as usize % 8 == 0);
        unsafe { p.give(a) };
        assert_eq!(p.take(33, 8, || true), Some(a));
        assert!(p.take(1025, 8, || true).is_none() && p.take(16, 16, || true).is_none());
        let on_the_heap = Box::new(1u8);
        assert!(!p.has(&*on_the_heap));
    }

    #[test]
    fn the_last_third_is_the_frames() {
        let p = pool(9);
        let mut got = 0;
        while p.take(1024, 8, || false).is_some() {
            got += 1;
        }
        assert_eq!(got, 6 * 16);
        assert!(p.take(1024, 8, || true).is_some());
        while p.take(1024, 8, || true).is_some() {
            got += 1;
        }
        assert_eq!(got + 1, 9 * 16);
        assert_eq!(p.state(), (9 * 16, 9 * 16, 2));
    }

    /// Eight threads take, fill, check, hand to one another and give back: no piece is ever
    /// in two hands, and none is lost.
    #[test]
    fn no_piece_is_ever_in_two_hands() {
        let p = pool(64);
        let swap: &'static [AtomicUsize] = Box::leak((0..64).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>().into_boxed_slice());
        let fill = |at: *mut u8, size: usize, with: u8| unsafe { std::ptr::write_bytes(at, with, size) };
        let check = |at: *mut u8, size: usize, with: u8| assert!((0..size).all(|i| unsafe { *at.add(i) } == with), "another wrote into it");
        let threads: Vec<_> = (0..8u32)
            .map(|t| {
                std::thread::spawn(move || {
                    let mut rng = 0x9e37_79b9u32.wrapping_mul(t + 1);
                    let mut held: Vec<(usize, usize, u8)> = Vec::new();
                    for turn in 0..400_000u32 {
                        rng ^= rng << 13;
                        rng ^= rng >> 17;
                        rng ^= rng << 5;
                        // Few sizes, so the threads meet at the same lists all the time.
                        let size = [8usize, 24, 24, 64, 200, 1000][rng as usize % 6];
                        if held.len() < 24 && rng & 64 == 0 {
                            if let Some(at) = p.take(size, 8, || true) {
                                let with = (turn ^ t) as u8;
                                fill(at, size, with);
                                held.push((at as usize, size, with));
                            }
                        } else if let Some((at, size, with)) = (!held.is_empty()).then(|| held.swap_remove(rng as usize / 64 % held.len())) {
                            check(at as *mut u8, size, with);
                            // One in four goes to another thread to give back.
                            if rng & 0x300 == 0 {
                                let old = swap[rng as usize / 1024 % 64].swap(at, Ordering::AcqRel);
                                if old != 0 {
                                    unsafe { p.give(old as *mut u8) };
                                }
                            } else {
                                unsafe { p.give(at as *mut u8) };
                            }
                        }
                    }
                    for (at, size, with) in held {
                        check(at as *mut u8, size, with);
                        unsafe { p.give(at as *mut u8) };
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        for s in swap {
            let old = s.swap(0, Ordering::AcqRel);
            if old != 0 {
                unsafe { p.give(old as *mut u8) };
            }
        }
        // All back: each size's list holds exactly its pages' pieces, each once.
        let base = p.base.load(Ordering::Relaxed);
        for class in 0..SIZES {
            let pages = (0..p.taken.load(Ordering::Relaxed) as usize).filter(|&k| p.class[k].load(Ordering::Relaxed) as usize == class).count();
            let mut seen = std::collections::HashSet::new();
            let mut at = p.free[class].load(Ordering::Relaxed) as u32;
            while at != 0 {
                assert!(seen.insert(at), "twice in its list");
                at = unsafe { p.link(base, at) }.load(Ordering::Relaxed);
            }
            assert_eq!(seen.len(), pages * (PAGE / size_of_class(class)), "class {class}");
        }
    }
}
