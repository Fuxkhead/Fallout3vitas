# Fallout3vitas

An open-source, clean-room port of **Fallout 3** for the **PlayStation Vita**, built on [New Vitas](https://github.com/LootJunkieAzza/NVForever)'s Vita engine and renderer and on [NVForever](https://github.com/LootJunkieAzza/NVForever)'s format and game-simulation crates, written in Rust (`vitaGL` / GXM).

The Capital Wasteland is reached through **[Tale of Two Wastelands](https://taleoftwowastelands.com/)**, so the data comes from *your own copies* of Fallout 3 and Fallout: New Vegas on PC. It ships no Bethesda content and contains no Bethesda or Gamebryo code. The Mojave is left out: this is Fallout 3 and its add-ons only.

Fallout3vitas is not affiliated with or endorsed by Bethesda Softworks, ZeniMax Media, Microsoft, Obsidian Entertainment, or Sony Interactive Entertainment. See [LICENSE](../LICENSE) and [nvforever/LEGAL.md](../../nvforever/LEGAL.md).

## What's in the port

- **Full game simulation:** quests, scripts, dialogue with voices and lip-sync, S.P.E.C.I.A.L., skills, perks, FaceGen character creation (using the Vita's on-screen keyboard to type your name), V.A.T.S., ranged, melee and unarmed combat (iron sights, ammo swapping, condition and repair, DR, crippled limbs, dismemberment and ragdolls), fall damage, stealth and crime, lockpicking, terminal hacking, barter, companions, radio stations, weather, Vita trophy support, and the five add-ons (Operation: Anchorage, The Pitt, Broken Steel, Point Lookout, Mothership Zeta).
- **Front touchscreen everywhere:** menus can be played almost entirely by touch — Pip-Boy tabs and sub-pages, items, dropping and hotkeying gear, fast travel on the map, radio stations, dialogue choices, loot and barter lists, level-up points, the sleep/wait slider, terminal entries, hacking words, and lockpicking. Out in the world, holding a finger on loose objects or bodies lets you grab, carry and throw them.
- **Rear touchpad & gyro aiming:** a single-finger tap on the back opens **V.A.T.S.** (filtered so resting your fingers there won't trigger it), and the gyroscope can be used for fine aim down sights, adjustable in Settings.
- **Vita button layout:**
  - Short press **Circle** opens the Pip-Boy; holding **Circle** toggles the Pip-Boy light.
  - **D-Pad Up** opens an 8-slot quick-select wheel (bind with **START** in the Pip-Boy).
  - **D-Pad Left** swaps ammo types; **D-Pad Down** toggles sneak.
  - **L** aims down sights, or raises your guard with melee weapons and fists.
  - **Triangle** jumps, or drops the selected item in the Pip-Boy.
  - On the Pip-Boy's **STATS → Status (CND)** page, **SELECT** picks a limb and **Cross** puts a Stimpak into it; **Square** uses a Doctor's Bag on the whole body.

## Performance & Vita setup

- **Target:** **30 FPS** at native `960×544`, streaming a `3×3` grid of exterior cells around the player plus distant LOD.
- **Memory:** Vita extra-RAM mode (`DMR.skprx`, up to ~`381 MiB` main RAM) with a `38 MiB` LRU VRAM texture cache.
- **Overclocking:** **PSVshell** at `444`–`500 MHz` CPU / `222 MHz` GPU, plus `CapUnlocker.skprx` for the 4th core, is strongly recommended. The app never changes clocks behind your back.

## Getting started

### 1. Prepare your PS Vita
- HENkaku / Enso with **Enable Unsafe Homebrew** turned on.
- `ur0:data/libshacccg.suprx` installed (needed by `vitaGL` for shader compilation).
- Recommended kernel plugins under `*KERNEL` in `ur0:tai/config.txt`:
  - `DMR.skprx` — extra main RAM
  - `CapUnlocker.skprx` — the 4th CPU core for streaming and audio
  - `PSVshell` — CPU/GPU overclocking

### 2. Install Tale of Two Wastelands on PC
You need Fallout 3 and Fallout: New Vegas, both with all their add-ons, and TTW's installer run against them. Follow TTW's own instructions. What the cooker wants afterwards is the **New Vegas folder you installed TTW into** — the one holding `FalloutNV.esm`, `TaleOfTwoWastelands.esm` and `Fallout3.esm`, or a `Data` folder that holds them.

Nothing else needs installing. The cooker makes every file itself, including the game's films (the opening, the "years later" cards and the ending). ffmpeg is no longer needed; if your PC has it, the films are made with it.

### 3. Cook your game files
Unpack the cooker **outside** the game folder and double-click `Fallout3vitas-cooker.exe`. It asks for your TTW folder with a folder picker, checks the files are there, and cooks. You can also drag the folder onto the exe, or pass it on the command line.

```
Fallout3vitas-cooker.exe "C:\path\to\Fallout New Vegas"
```

It remembers the folder, so later runs just offer it again. Cooking takes hours and needs a good deal of free space; closing it partway is fine, as running it again goes on from the step it stopped at. Your PC game folder is only read, never modified.

Useful arguments, passed straight through to the cooker:

```
Fallout3vitas-cooker.exe --list
Fallout3vitas-cooker.exe --only actors
Fallout3vitas-cooker.exe --from places
```

These are set by the environment rather than the command line, because each step's own arguments are fixed:

```
set NVV_FILMS_BUILTIN=1
set NVV_FFMPEG=C:\path\to\ffmpeg.exe
set NVV_FILMS_AGAIN=1
```

`NVV_FILMS_BUILTIN` makes the films without ffmpeg even when the PC has it. `NVV_FFMPEG` names ffmpeg when it isn't on your PATH. `NVV_FILMS_AGAIN` makes the `films` step convert films it has already done — otherwise it leaves them alone. They last only for the Command Prompt window you type them in.

#### Optional: PlayStation button prompts
Without these, on-screen hints use words (`CROSS) Open`). The pictures come from a mod you download yourself; they aren't included with the cooker.

1. Manually download [PlayStation Prompts](https://www.nexusmods.com/newvegas/mods/86805) for Fallout: New Vegas (needs a free Nexus account).
2. Find `interfaceshared0.dds` in the download (under `textures\interface`) and put it next to `Fallout3vitas-cooker.exe`. It's the only file you need.

A first full cook picks it up by itself. If you've already cooked, run these two in this order, then copy `cooked\ui` to the Vita again:

```
Fallout3vitas-cooker.exe --only loading
Fallout3vitas-cooker.exe --only menu
```

The first should print `pad buttons (PlayStation Prompts): 7 of 7`. The second puts Fallout 3's own loading pictures back, which the first writes over. To go back to words, delete `cooked\ui\buttons` on the Vita and the PC and take `interfaceshared0.dds` away.

### 4. Copy to the Vita & play
Copy the cooked folder, **without its `_work` subfolder**, to:

```
ux0:data/newf3tas/profiles/F3/cooked
```

Then install `Fallout3vitas.vpk` through VitaShell and launch **Fallout 3**.

That is everything it needs. There is no `profile.txt` to write: with F3 the only cook on the card it is played automatically.

Settings, saves and `log.txt` live under `ux0:data/newf3tas/`. **Never share a cooked folder** — it is built from your own copy of the game, for your own use.

## Running alongside the TTW build

Fallout3vitas and the TTW build (**NewF3tas**) have different title IDs, so both can be installed at once and each gets its own bubble. They share one folder on the card, `ux0:data/newf3tas/`, and keep their games apart as profiles inside it:

```
ux0:data/newf3tas/profiles/F3/cooked     <- Fallout3vitas
ux0:data/newf3tas/profiles/TTW/cooked    <- NewF3tas
```

Each profile keeps its own saves, so the two never tread on each other, and you can cook them one at a time — the F3 cook does not disturb a TTW cook already there.

Each build starts in its own profile when no choice has been recorded: Fallout3vitas in `F3`, NewF3tas in `TTW`.

The one thing to know: choosing a profile in either build's **MODS** menu writes `ux0:data/newf3tas/profile.txt`, and that file is shared, so the choice applies to **both** bubbles until you change it again. If the wrong game loads, either pick the right profile in the MODS menu, or delete `profile.txt` and each build goes back to its own default.

## Mods & importing PC saves

### Mods
Mods are cooked into separate profiles on PC rather than loaded loose on the Vita:

```
nvv-cooker.exe --game "C:\path\to\Fallout New Vegas" --profile MyMods --mods "ModA.esp,ModB.esm"
```

Copy `profiles/MyMods/cooked` to `ux0:data/newf3tas/profiles/MyMods/cooked`. With more than one profile on the card a **MODS** entry appears on the main menu for switching between them; each keeps its own saves.

Mods made of plugins, quests and assets (`Data` loose files plus `.esp`/`.esm`) work. Mods needing PC `.dll` engine plugins or ENB will not load, though many script-extender functions (xNVSE / JIP / JohnnyGuitar) built into NVForever's clean-room script VM still run.

### Bringing over a PC save (`.fos`)
Drop a PC `.fos` save (and its `.nvse` co-save, if any) into `ux0:data/newf3tas/import/` and an **IMPORT** option appears on the main menu to convert and load it on the console. You can also convert ahead of time on PC:

```
nvv-fosimport.exe "C:\Users\<you>\Documents\My Games\FalloutNV\Saves\Save 12.fos" cooked
```

Then copy the generated save slot folder into the profile's `saves` folder. Your original `.fos` is only read.

## Building from source

Needs [Rust](https://rustup.rs) and Python 3.11+.

### PC cooker & tools (Windows)
```
cd newvitas
powershell -ExecutionPolicy Bypass -File package-cooker.ps1
```

Builds the cooking binaries in release mode and bundles them with NVForever's format schemas into `newvitas/dist/newf3tas-cooker/`, then zips that folder as `newvitas/dist/Fallout3vitas-cooker.zip` for release. Your cooks under `dist/newf3tas-cooker/profiles/` are left alone by a rebuild and are never put in the zip.

### PS Vita `.vpk` (WSL Ubuntu)
Needs a hard-float [VitaSDK](https://vitasdk.org/) setup (`vita-env.sh`), nightly Rust (`rust-src`), and `cargo-vita`. The build generates a default LiveArea banner and icon; to include trophies, set `NVV_ACHIEVEMENT_CATALOG` to the `achievements.json` your cooker generated.

```
cd newvitas
./build-vpk.sh
```

Produces `newvitas/out/Fallout3vitas.vpk`, plus `newvitas/out/newvitas.unstripped.elf` with debug line tables for `arm-vita-eabi-addr2line` on crash dumps.

## Bugs & logs

Logs are written to `ux0:data/newf3tas/log.txt`, and crash dumps land in `ux0:data/` as `.psp2dmp`. Never attach copyrighted game files, cooked assets or films when reporting an issue.

## Credits & Licence

- **[NVForever](https://github.com/LootJunkieAzza/NVForever)** (`LootJunkieAzza` and contributors) — clean-room *Fallout: New Vegas* format parsers, world and combat rules, AI, and script/quest simulation.
- **[Tale of Two Wastelands](https://taleoftwowastelands.com/)** — the conversion that brings the Capital Wasteland to the New Vegas engine, run on your own copies of both games.
- **[VitaSDK](https://vitasdk.org/)** and **[vitaGL](https://github.com/Rinnegatamante/vitaGL)** (`Rinnegatamante`) — PS Vita toolchain and OpenGL/GXM driver.

Licensed under **GPL-3.0-or-later**; see [LICENSE](../LICENSE) and [nvforever/LEGAL.md](../../nvforever/LEGAL.md).
