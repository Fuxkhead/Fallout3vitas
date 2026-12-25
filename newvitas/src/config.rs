//! Fixed budgets and targets. Change them here, nowhere else.

pub const MIB: u32 = 1024 * 1024;

/// Locked 30 FPS: one flip every 2 vblanks of the 60 Hz panel.
pub const TARGET_FPS: u32 = 30;
pub const SWAP_INTERVAL: i32 = 2;
pub const FRAME_BUDGET_MS: f32 = 1000.0 / TARGET_FPS as f32;

/// Project ceilings: DMR main budget and usable CDRAM.
pub const RAM_CEILING: u32 = 381 * MIB;
pub const VMEM_CEILING: u32 = 112 * MIB;

/// DMR growth steps, largest first; each step is repeated while the system grants it, so the
/// budget ends within 1 MiB of DMR's 381 MiB cap (the app starts with ~365 MiB on a 3.65 Vita).
pub const GROW_STEPS: [u32; 9] = [125 * MIB, 64 * MIB, 32 * MIB, 16 * MIB, 8 * MIB, 4 * MIB, 2 * MIB, MIB, MIB / 2];

/// Split of main RAM; what is left after these becomes the asset arena.
/// Rust's allocator (newlib malloc): everything the engine and NVForever's game layer
/// allocate. 264 MiB since 2026-11-28: the asset arena it shared main RAM with was never
/// used, and NVForever's game data (cooked/game.snap) needs about 165 MiB of it. 292 MiB
/// since 2026-11-29: a game continued in the Mojave stood at 233-242 MiB, and walking into
/// Goodsprings ended the run without a word (the heap full; 43 MiB of main RAM lay unused
/// beside it, about 15 left now). 2026-12-02: a new game ran out at 281 of 292 MiB walking
/// in Goodsprings again; the game data was cut instead (NVForever's maps read in bulk, the
/// scripts' source and bytes left out of game.snap: 248 -> 209 MiB on the PC, nvv-snapsize).
/// 300 MiB since 2026-12-06: Tale of Two Wastelands' Capital Wasteland ran out at 272.6 of
/// 292 MiB after 18 minutes (a 0.8 MiB block not found in the 19 left: the heap in pieces)
/// while 21 MiB of main RAM lay free beside it all along; vitaGL's pool is held at the
/// 35 MiB it got anyway (`GL_RAM_POOL`), so about 13 MiB stays free for threads.
pub const NEWLIB_HEAP: u32 = 300 * MIB;
/// Main-thread stack size read by `vita-elf-create` (`sceUserMainThreadStackSize`): 2 MiB
/// instead of the Vita OS's 256 KiB default, matching Rust std's assumption for deep
/// `world::load` and `fnv-game` call trees.
pub const MAIN_STACK_SIZE: u32 = 2 * MIB;
/// The asset arena (a block of main RAM for caches nothing was built on): off.
pub const ARENA: bool = false;
/// vitaGL's internal circular vertex/uniform pool (default is 32 MiB; our static meshes use
/// STATIC_DRAW VBOs and only UI/billboards stream small per-frame vertices).
pub const GL_CIRCULAR_POOL: u32 = 12 * MIB;
/// Main RAM given to vitaGL (`VGL_MEM_RAM`, which includes `GL_CIRCULAR_POOL`): 36 - 12 = 24 MiB
/// usable GL RAM (up from 48 - 32 = 16 MiB) while freeing 12 MiB of main RAM.
/// 40 since 2026-12-01: with 36 and the 16 MiB reserve below vitaGL got only 30 MiB, and it
/// filled (30.0/30, VRAM 95/95) walking to Primm while 27 MiB of main RAM lay unused.
/// 35 since 2026-12-06: what vitaGL got of the 40 asked for in every run (17 of it used in
/// Tale of Two Wastelands), asked for outright so the bigger heap leaves the same pool.
// Asked for 40 again: asked for 35 with the 300 MiB heap, vitaGL got 30 (device log
// 2026-12-06, 18 MiB left free); 40 gives it the 35.
pub const GL_RAM_POOL: u32 = 40 * MIB;
/// Minimum USER_RW RAM kept outside vitaGL so `sceKernelCreateThread` stacks (audio, log,
/// workers, `nv_texread`, `nv_film`) never fail on consoles without `DMR.skprx`. 6 MiB since
/// 2026-12-01 (16 cut vitaGL's pool to 30 MiB; the threads' stacks are well under 6 MiB).
pub const KERNEL_USER_RESERVE: u32 = 6 * MIB;
/// Cap for streamed world/actor textures in `TextureCache` before LRU eviction of unused slots.
/// Set to 38 MiB so textures + world/LOD/actor VBOs (~38 MiB) + FBO/display stay inside Vita's 95 MiB CDRAM pool.
pub const TEXTURE_BUDGET_BYTES: usize = 38 * MIB as usize;
pub const ARENA_MARGIN: u32 = 24 * MIB;
pub const CDRAM_MARGIN: u32 = MIB;
pub const PHYCONT_MARGIN: u32 = MIB;

/// The intro film before a new game (`intro.rs`). The system's AvPlayer never decoded a picture on
/// the device (every try, 2026-11-29: 10 s of black, and a hang on the restart), so the film is
/// decoded by New Vitas itself from `video/intro.nvj` (pictures as JPEGs, `nvv_game::jpeg`), on a
/// thread of its own, the pictures a slow frame misses skipped. Off if it ever hangs the device.
pub const INTRO_FILM: bool = true;

/// The boot's self tests (music, radio, voice, navmesh, sight, save: 3.5 s on the device, all OK in
/// every run since 2026-11-28). Off: the main menu comes that much sooner; on to check a new build.
pub const BOOT_SELFTESTS: bool = false;

/// Clocks the project assumes; the user sets the overclock, the app only reads it.
pub const EXPECTED_ARM_MHZ: i32 = 500;
pub const EXPECTED_GPU_MHZ: i32 = 222;
pub const EXPECTED_XBAR_MHZ: i32 = 166;

pub const DATA_DIR: &str = "ux0:data/newf3tas";
pub const LOG_FILE: &str = "ux0:data/newf3tas/log.txt";
/// Where the user's own game files go on the memory card.
pub const GAME_DATA_DIR: &str = "ux0:data/newf3tas/Data";
/// The ESM store's saved index (rebuilt when a plugin's size or date changes).
pub const ESM_INDEX_FILE: &str = "ux0:data/newf3tas/cache/esm-index.bin";
/// Bytes of decompressed records the ESM store keeps between reads (LRU).
pub const RECORD_CACHE: usize = 8 * MIB as usize;
/// NVForever's NIF block layouts, shipped inside the VPK.
pub const NIF_SCHEMA_DIR: &str = "app0:schemas/nif";
/// Cells loaded around the start: 1 = 3x3 (5x5 is ~1,800 draws a frame on the PC preview).
pub const SCENE_RADIUS: i32 = 1;
/// Largest mip levels dropped from every texture (each level saves 3/4 of the VRAM).
pub const SKIP_MIPS: u32 = 2;
/// Fog reaches the distant LOD's edge; near objects stop at OBJECT_FAR.
pub const FOG_NEAR: f32 = 9000.0;
/// 45,000 (2026-12-15, was 30,000): Fallout 3's clear weathers fog out at 250,000, and the
/// Capital Wasteland's distant LOD ended at the old fog with the land beyond it unseen.
pub const FOG_FAR: f32 = 45000.0;
pub const OBJECT_FAR: f32 = 14000.0;
/// Distant LOD squares (4x4 cells each) kept around the camera: 2 = 5x5 squares, 20x20 cells.
/// 3 (7x7 squares, 28x28 cells) since the fog reaches 45,000: the ring's nearest edge is
/// 49,152 units off, past the fog, wherever the camera stands in its square.
pub const LOD_RADIUS: i32 = 3;
pub const LOD_UPLOAD_BUDGET_MS: f32 = 2.0;
/// Middle-distance cells (`cooked/mid`, `nvv-mid`) kept around the camera: 3 = 7x7, the 3x3
/// loaded cells left out; their large objects cut down, drawn to about 14,000 units, where
/// before only the game's few distant LOD objects stood. 0 turns them off.
pub const MID_RADIUS: i32 = 3;
pub const MID_UPLOAD_BUDGET_MS: f32 = 1.0;
/// Rows kept loaded past the ring on the side the camera faces (cells and LOD 0 since
/// 2026-12-15: with them the GPU's 95 MiB pool stayed full outside, 35 reliefs in one walk): full cells (3x3 becomes
/// 3x4, 12 cells), LOD squares (5x5 becomes 5x7) and middle-distance cells (7x7 becomes
/// 7x9). New Vitas 0.6 keeps 15 cells and 35 squares about the camera (2026-12-15).
pub const CELLS_AHEAD: i32 = 0;
pub const LOD_AHEAD: i32 = 0;
pub const MID_AHEAD: i32 = 1;
/// Cooked cells and textures from `nvv-cook` (copy the PC's `cooked` folder here): the plain
/// game's. A mod profile has a whole cook of its own (see [`cooked_dir`]).
pub const BASE_COOKED_DIR: &str = "ux0:data/newf3tas/cooked";
/// The mod profiles: `profiles/<name>/cooked` each (`nvv-cooker --profile <name> --mods ...`),
/// and the saves played with it in `profiles/<name>/saves`.
pub const PROFILES_DIR: &str = "ux0:data/newf3tas/profiles";
/// The original game's saves (`.fos`, with their `.nvse` co-saves) put here from the PC are
/// offered by the main menu's IMPORT; they are only read.
pub const IMPORT_DIR: &str = "ux0:data/newf3tas/import";
/// The profile played: its name on the first line; none (or a profile no longer on the card)
/// is the plain game. The file is not needed when the card holds one profile and no other:
/// that one is played (see [`active_profile`]).
pub const PROFILE_FILE: &str = "ux0:data/newf3tas/profile.txt";

static ACTIVE_PROFILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Whether a cooked folder holds a whole cook (its game data).
fn is_cook(dir: &std::path::Path) -> bool {
    dir.join("game.snap").is_file() || dir.join("cells").is_dir()
}

/// The profile Fallout3vitas starts in when none was chosen: Fallout 3, when its cook is on
/// the card (`profiles/F3/cooked`). The TTW build's default is its own, so the two sit on
/// one card and each starts in its own game.
pub const DEFAULT_PROFILE: &str = "F3";
/// What [`PROFILE_FILE`] says for the plain game chosen in the menu (so the default does
/// not come back).
const PLAIN_GAME: &str = "none";

/// The mod profile played this run (read once from [`PROFILE_FILE`]), None for the plain game.
/// No file: [`DEFAULT_PROFILE`] if it is cooked, else the plain game.
pub fn active_profile() -> Option<&'static str> {
    ACTIVE_PROFILE
        .get_or_init(|| {
            let name = match std::fs::read_to_string(PROFILE_FILE) {
                Ok(text) => text.lines().next()?.trim().to_string(),
                // No file: the usual default when it is cooked, else the one profile on the
                // card when there is only one. A Fallout 3 card holds F3 and nothing else,
                // and writing profile.txt by hand was a step every player forgot, for a
                // game that then found no data at all (2026-12-18).
                Err(_) => {
                    if is_cook(&std::path::Path::new(PROFILES_DIR).join(DEFAULT_PROFILE).join("cooked")) {
                        DEFAULT_PROFILE.to_string()
                    } else {
                        match list_profiles().as_slice() {
                            [(only, _)] => only.clone(),
                            _ => return None,
                        }
                    }
                }
            };
            if name.eq_ignore_ascii_case(PLAIN_GAME) {
                return None;
            }
            let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            (ok && is_cook(&std::path::Path::new(PROFILES_DIR).join(&name).join("cooked"))).then_some(name)
        })
        .as_deref()
}

/// The cooked data played this run: the active mod profile's, else the plain game's.
pub fn cooked_dir() -> &'static str {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| match active_profile() {
        Some(p) => format!("{PROFILES_DIR}/{p}/cooked"),
        None => BASE_COOKED_DIR.to_string(),
    })
}

/// Whether this run's cook is Fallout 3 only (`nvv-cooker --f3-only`, the F3 profile: TTW's
/// Capital Wasteland without the Mojave): its `profile.txt` says `f3only true`.
pub fn f3_only() -> bool {
    static F3: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F3.get_or_init(|| {
        std::fs::read_to_string(std::path::Path::new(cooked_dir()).join("profile.txt"))
            .unwrap_or_default()
            .lines()
            .any(|l| l.trim() == "f3only true")
    })
}

/// Where this run's saves (and the restart marker) live: a profile's saves are its own, as
/// its plugins number the game's forms differently.
pub fn play_data_dir() -> &'static str {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| match active_profile() {
        Some(p) => format!("{PROFILES_DIR}/{p}"),
        None => DATA_DIR.to_string(),
    })
}

/// The mod profiles on the card, by name, with their plugins (`cooked/profile.txt`).
pub fn list_profiles() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = std::fs::read_dir(PROFILES_DIR)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let cooked = e.path().join("cooked");
            if !is_cook(&cooked) {
                return None;
            }
            let text = std::fs::read_to_string(cooked.join("profile.txt")).unwrap_or_default();
            let mods = text.lines().find_map(|l| l.strip_prefix("mods ")).map(|m| m.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
            Some((name, mods))
        })
        .collect();
    out.sort();
    out
}

/// Keeps `profile` (None: the plain game) for the next start.
pub fn choose_profile(profile: Option<&str>) -> std::io::Result<()> {
    match profile {
        Some(p) => std::fs::write(PROFILE_FILE, format!("{p}
")),
        // Said, not left out: without the file the game starts in [`DEFAULT_PROFILE`].
        None => std::fs::write(PROFILE_FILE, format!("{PLAIN_GAME}\n")),
    }
}
/// Small objects (bounding radius under 150 units) are drawn only this close; medium ones
/// (150-500) to 1.8x this. 3,500 cut the worst view at Goodsprings from 461k to 307k triangles
/// with 0.11% of the pixels changed (what goes is hidden behind houses and hills).
pub const SMALL_DISTANCE: f32 = 3500.0;
/// Fallout 3's own: 2,000. Megaton is far denser than the Mojave, and 2,000 held 30 FPS or
/// better in 29 of 47 windows there against 3,500's handful, with the heavy views' triangles
/// capped near 290k instead of 440k (device log 2026-12-19). `small_distance` in gfxtest.txt
/// overrides it either way.
// 1600 cut fences and other small objects out close enough to the player to be seen
// popping (2026-12-19): 2000 is the lowest that looked right, so it stays the floor.
pub const SMALL_DISTANCE_F3: f32 = 2000.0;

/// How far a loaded cell's small objects are drawn: gfxtest.txt's, else the profile's own.
pub fn small_distance() -> f32 {
    crate::gfxtest::get().small_distance.unwrap_or(match f3_only() {
        true => SMALL_DISTANCE_F3,
        false => SMALL_DISTANCE,
    })
}
/// Main-thread time per frame for streamed cells' GPU uploads.
pub const UPLOAD_BUDGET_MS: f32 = 4.0;

/// Game time: the hour the session starts at, and game seconds per real second (the game's
/// default timescale, 30). Holding TRIANGLE runs the clock at FAST_HOURS_PER_SECOND.
pub const START_HOUR: f32 = 10.0;
pub const TIMESCALE: f32 = 30.0;
pub const FAST_HOURS_PER_SECOND: f32 = 1.0;

pub const STATS_EVERY_FRAMES: u32 = 60; // 2 s at 30 FPS
pub const MEM_REPORT_EVERY_FRAMES: u32 = 300; // 10 s

/// The view distance the player chose (0 near, 1 medium, 2 far), as the settings hold it.
/// The streams and the fog read it through the functions below rather than the constants
/// above, which stay as the far setting's values.
static VIEW_DISTANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

/// Sets the view distance. The fog and what is drawn follow at once; the squares and the
/// middle distance already streamed keep their reach until the area is loaded again.
pub fn set_view_distance(level: u8) {
    VIEW_DISTANCE.store(level.min(2), std::sync::atomic::Ordering::Relaxed);
}

pub fn view_distance() -> u8 {
    VIEW_DISTANCE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Distant squares each way: 7x7 far, 5x5 medium (New Vitas's own in the Mojave), 3x3 near.
pub fn lod_radius() -> i32 {
    match view_distance() {
        0 => 1,
        1 => 2,
        _ => LOD_RADIUS,
    }
}

/// Middle-distance cells each way. Far is the whole ring; medium keeps the near town walls
/// that the game's own distant LOD leaves out; near draws only the cells next to the player.
pub fn mid_radius() -> i32 {
    match view_distance() {
        0 => 1,
        1 => 2,
        _ => MID_RADIUS,
    }
}

/// Where the fog ends. Near and medium bring it in, which is what buys the frames: less is
/// drawn, and what is left is hazed sooner.
pub fn fog_far() -> f32 {
    match view_distance() {
        0 => 24000.0,
        1 => 33000.0,
        _ => FOG_FAR,
    }
}
