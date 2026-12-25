# Fallout3vitas

**Fallout 3 on the PlayStation Vita, made through Tale of Two Wastelands.**

Fallout3vitas is the Fallout 3-only build of [NewF3tas](https://github.com/Fuxkhead/NewF3tas), which is itself a fork of [New Vitas](https://github.com/elpepi21/NVForever/tree/newvitas-source) by **elpepi21**, the open-source, clean-room *Fallout: New Vegas* port for the PS Vita built on [NVForever](https://github.com/LootJunkieAzza/NVForever).

Fallout 3 has no engine of its own to port, so this build plays it through **Tale of Two Wastelands (TTW)**, which runs Fallout 3 inside New Vegas. The cooker then leaves the Mojave out: New Vegas's worldspaces, its interiors, the people and objects in them, the New Vegas gear TTW adds to Fallout 3's lists, its radio stations and its voice lines. What is left is the Capital Wasteland and Fallout 3's add-ons, smaller on the card than a full TTW cook. Hardcore mode stays.

It ships **no game content**. You cook the data on your own PC from your own copies of the games.

## What you need

| | |
|---|---|
| **Games (PC)** | *Fallout 3 GOTY* and *Fallout: New Vegas Ultimate*, with every add-on of both (Steam or GOG): TTW needs both games installed |
| **Mod** | [Tale of Two Wastelands](https://taleoftwowastelands.com), installed with its own installer |
| **PC** | Windows 10/11, about 30 GB free for TTW's files, plus room while cooking. The cooker must be on the same drive as the game's Data folder |
| **ffmpeg** | Optional, for the game's films (`winget install Gyan.FFmpeg`). Without it everything works except the opening |
| **Vita** | HENkaku/Enso with *Enable Unsafe Homebrew* on, and `ur0:data/libshacccg.suprx`. The `DMR.skprx` and `CapUnlocker.skprx` kernel plugins are strongly recommended |

## Quick start

1. Build or download the VPK and the cooker (`Fallout3vitas-cooker.zip`); to build them, follow **[BUILDING.md](BUILDING.md)**.
2. Install TTW on the PC, then put its files together with New Vegas for the cooker (see [BUILDING.md, part 3](BUILDING.md#3-get-ttws-files-ready-for-the-cooker-pc)).
3. Unzip the cooker **outside** the game folders and double-click `Fallout3vitas-cooker.exe`. It asks for your TTW folder with a folder picker, checks the files are there, and cooks. Hours; run it again to go on from where it stopped.
4. Copy `profiles\F3\cooked` (without `_work`) to the Vita as `ux0:data/newf3tas/profiles/F3/cooked`.
5. Install the VPK with VitaShell and launch **Fallout 3** (title ID `FTHR00001`).

That is all of it. There is no `profile.txt` to write: with F3 the only cook on the card it is played automatically. The films are cooked from your own copy by the cooker's `films` step, so nothing has to be converted by hand.

Saves, settings and `log.txt` live in `ux0:data/newf3tas/`; the F3 profile's saves are in `profiles/F3/saves`. **Never share cooked folders or converted films**: they are made from your own copy of the games.

## Alongside the TTW build

Fallout3vitas and NewF3tas have different title IDs, so both can be installed at once and each gets its own bubble. They share one folder on the card and keep their games apart as profiles inside it:

```
ux0:data/newf3tas/profiles/F3/cooked     <- Fallout3vitas
ux0:data/newf3tas/profiles/TTW/cooked    <- NewF3tas
```

Each profile keeps its own saves, and each build starts in its own game. Choosing a profile in either build's **MODS** menu writes a shared `profile.txt` and applies to both bubbles until changed; delete that file and each goes back to its own default.

## Reporting bugs

Open an issue with `ux0:data/newf3tas/log.txt` and any `.psp2dmp` crash dump from `ux0:data/`. Screenshots help. Never attach game files, cooked data or films.

## Credits and licence

- **elpepi21**: New Vitas, the Vita engine, renderer and cooker this build is based on.
- **Fuxkhead**: Fallout 3 compatibility and Tale of Two Wastelands fixes to accommodate.
- **[NVForever](https://github.com/LootJunkieAzza/NVForever)** (`LootJunkieAzza` and contributors): the clean-room format parsers and game simulation.
- **[VitaSDK](https://vitasdk.org/)** and **[vitaGL](https://github.com/Rinnegatamante/vitaGL)** (`Rinnegatamante`).
- **The Tale of Two Wastelands team**: TTW itself. Get it only from their site.

Licensed under **GPL-3.0-or-later**; see [LICENSE](LICENSE) and [nvforever/LEGAL.md](nvforever/LEGAL.md). A fuller guide to the port is in [newvitas/docs/fallout3vitas-readme.md](newvitas/docs/fallout3vitas-readme.md).

Fallout3vitas is not affiliated with or endorsed by Bethesda Softworks, ZeniMax Media, Microsoft, Obsidian Entertainment, Sony Interactive Entertainment or the TTW team.

**brewology forum: Fuxkhead**
