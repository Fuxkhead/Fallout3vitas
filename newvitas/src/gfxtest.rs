//! Switches for finding what breaks the picture (flat colours and triangles stretched across
//! the screen, even on a loading screen: the Citadel's lab, 2026-12-11), read once at boot
//! from `ux0:data/newf3tas/gfxtest.txt`. No file: everything as it always was.
//!
//! One `key value` a line (`#` starts a comment):
//! - `param_mib 32`: the GPU's parameter buffer (where a frame's triangles wait for their
//!   tiles) in MiB, instead of vitaGL's 16; it comes out of the VRAM pool.
//! - `circular_mib 20`: vitaGL's circular pool (each draw's uniforms) in MiB, instead of 12.
//! - `gxm_direct 0`: textures uploaded level by level through vitaGL, not as one chain.
//! - `prune 0`: textures nothing draws are not let go when VRAM runs low.
//! - `relief 0`: indoors, the outside's cells and LOD are not let go when VRAM runs low.
//! - `small_distance 2500`: how far a loaded cell's small objects (bounding radius under 150
//!   units) are drawn; medium ones (150-500) reach 1.8x it. Normally 3,500, which already cut
//!   the worst view at Goodsprings from 461k to 307k triangles for 0.11% of the pixels. Lower
//!   it to buy GPU time back in Megaton, where the heavy views ask 20-39 ms of a ~18 ms budget
//!   (2026-12-19). Read the gain from `swap wait` with `swap_interval 0`.
//! - `swap_interval 1` and `2`: passed over; Settings > Display > Uncapped FPS says it now.
//! - `swap_interval 0`: no wait for the display, so the frame's period is the work's own
//!   time instead of being rounded up to 33.3 or 50 ms. The picture tears; it is a
//!   measurement, not a way to play. Normally 2.
//! - `gpu_timer 1`: the per-frame glFinish that times the GPU's own work is left out. On by
//!   the per-frame glFinish that times the GPU's own work. Off by default: it drains the GPU
//!   every frame, which costs the driver its pipelining (the frame rate halved and the main
//!   thread's own time trebled, 2026-12-19), and it reads the wait for the display rather
//!   than the GPU's work anyway (31.9 ms on a menu of three draws).
//! - `cull 0`: every surface is drawn from both sides, not from its front alone.
//! - `hide 1`: what stands behind walls is looked for and left out ([`crate::hide`]). Off: it
//!   left out 3% of the triangles in the middle of 184 windows (device log 2026-12-25) for a
//!   third of core 2 and a longer read of every cell.
//! - `large_far 14000`: how far a loaded cell's large objects are drawn, instead of out to
//!   the fog. They were given the whole fog range (2026-12-15) because the distant LOD left
//!   holes where Megaton's walls should be; with the LOD cooked, capping them again is what
//!   buys the frames back. 0 keeps the fog range.
//!
//! What is drawn indoors (1 drawn, 0 left out), to find which drawing brings the garbage:
//! - `world 0`: the interior's own rooms and fixtures.
//! - `actors 0`: people, creatures, loose objects and objects that move.
//! - `body 0`: the player's own third-person body.
//! - `gun 0`: the first-person arms and gun.
//! - `hud 0`: the HUD, menus and loading screens.

use std::sync::OnceLock;

pub const FILE: &str = "ux0:data/newf3tas/gfxtest.txt";

#[derive(Debug, Clone)]
pub struct GfxTest {
    pub param_mib: u32,
    pub circular_mib: u32,
    pub gxm_direct: bool,
    pub prune: bool,
    /// Take a fresh heap reading for every system's `note`, so a heap jump is named with the
    /// system it came in. `mallinfo` walks the heap, so this costs several ms a frame once
    /// the heap is large: off unless a heap question is being chased.
    pub heap_watch: bool,
    /// Give the player's controls back once, just after a save loads. For a save left stuck
    /// with movement, the Pip-Boy or fighting disabled by a script that never gave them
    /// back. Take the line out again once the save is free.
    pub free_controls: bool,
    pub relief: bool,
    /// Units, or 0 for the fog's reach.
    pub large_far: f32,
    /// Leave out what stands behind walls.
    pub hide: bool,
    pub cull: bool,
    pub gpu_timer: bool,
    /// None for [`crate::config::SWAP_INTERVAL`].
    pub swap_interval: Option<i32>,
    /// None for [`crate::config::SMALL_DISTANCE`].
    pub small_distance: Option<f32>,
    pub world: bool,
    pub actors: bool,
    pub body: bool,
    pub gun: bool,
    pub hud: bool,
    /// Whether the file was there.
    pub from_file: bool,
}

impl Default for GfxTest {
    fn default() -> Self {
        GfxTest { param_mib: 0, circular_mib: 0, gxm_direct: true, prune: true, heap_watch: false, free_controls: false, relief: true, large_far: 0.0, hide: false, cull: true, gpu_timer: false, swap_interval: None, small_distance: None, world: true, actors: true, body: true, gun: true, hud: true, from_file: false }
    }
}

static TEST: OnceLock<GfxTest> = OnceLock::new();

/// The switches (read on the first call).
pub fn get() -> &'static GfxTest {
    TEST.get_or_init(|| match std::fs::read_to_string(FILE) {
        Ok(text) => parse(&text),
        Err(_) => GfxTest::default(),
    })
}

fn parse(text: &str) -> GfxTest {
    let mut t = GfxTest { from_file: true, ..GfxTest::default() };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut it = line.split_whitespace();
        let (Some(key), Some(value)) = (it.next(), it.next()) else { continue };
        let num = value.parse::<u32>().ok();
        match (key.to_ascii_lowercase().as_str(), num) {
            ("param_mib", Some(n)) => t.param_mib = n.min(64),
            ("circular_mib", Some(n)) => t.circular_mib = n.min(32),
            ("gxm_direct", Some(n)) => t.gxm_direct = n != 0,
            ("prune", Some(n)) => t.prune = n != 0,
            ("heap_watch", Some(n)) => t.heap_watch = n != 0,
            ("free_controls", Some(n)) => t.free_controls = n != 0,
            ("relief", Some(n)) => t.relief = n != 0,
            ("large_far", Some(n)) => t.large_far = n as f32,
            ("hide", Some(n)) => t.hide = n != 0,
            ("cull", Some(n)) => t.cull = n != 0,
            ("gpu_timer", Some(n)) => t.gpu_timer = n != 0,
            ("swap_interval", Some(n)) => t.swap_interval = Some((n as i32).min(4)),
            ("small_distance", Some(n)) => t.small_distance = Some((n as f32).clamp(500.0, 20000.0)),
            ("world", Some(n)) => t.world = n != 0,
            ("actors", Some(n)) => t.actors = n != 0,
            ("body", Some(n)) => t.body = n != 0,
            ("gun", Some(n)) => t.gun = n != 0,
            ("hud", Some(n)) => t.hud = n != 0,
            _ => {}
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_switches() {
        let t = parse("param_mib 32 # bigger\n# circular_mib 20\ngxm_direct 0\nprune 1\nactors 0\n");
        assert!(!t.actors && t.world && t.hud);
        assert_eq!(t.param_mib, 32);
        assert_eq!(t.circular_mib, 0);
        assert!(!t.gxm_direct);
        assert!(t.prune);
        assert!(t.from_file);
    }
}
