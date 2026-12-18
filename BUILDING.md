# Building Fallout3vitas

This builds the two things a player needs, then cooks Fallout 3 out of Tale of Two Wastelands and puts it on the Vita:

| Part | Built on | Gives |
|---|---|---|
| 1. The cooker | Windows (PowerShell) | `newvitas\dist\Fallout3vitas-cooker.zip` |
| 2. The Vita app | WSL Ubuntu on the same PC | `newvitas/out/Fallout3vitas.vpk` |
| 3. TTW's files for the cooker | Windows | one folder with New Vegas + TTW |
| 4. The cook | Windows | `profiles\F3\cooked` |
| 5. The Vita | VitaShell | the game, ready to play |

If you only want to play, take the prebuilt files from Releases and start at part 3.

Fallout 3 is reached through Tale of Two Wastelands, so you need your own copies of **both** games. The Mojave is left out of the cook: this is Fallout 3 and its five add-ons.

---

## 0. Get the source

Install [Git for Windows](https://git-scm.com/download/win), then in a Command Prompt:

```
cd /d C:\dev
```
```
git clone --recurse-submodules https://github.com/Fuxkhead/Fallout3vitas.git Fallout3vitas
```

The `nvforever` folder is a submodule (the engine side, branch `ttw-engine`). If it came down empty:

```
cd /d C:\dev\Fallout3vitas
```
```
git submodule update --init --recursive
```

---

## 1. Build the cooker (Windows)

Needs [Rust](https://rustup.rs) (the MSVC toolchain, with *Desktop development with C++* from the Visual Studio Build Tools installer) and [Python 3.11+](https://www.python.org/downloads/).

```
cd /d C:\dev\Fallout3vitas\newvitas
```
```
powershell -ExecutionPolicy Bypass -File package-cooker.ps1
```

You get:

- `newvitas\dist\newf3tas-cooker\` — the cooker folder (`Fallout3vitas-cooker.exe`, `nvv-cooker.exe`, the step tools, `README.txt`)
- `newvitas\dist\Fallout3vitas-cooker.zip` — the same, zipped for a release

The tools are linked statically, so they run on PCs without the Visual C++ runtime. Rebuilding leaves `dist\newf3tas-cooker\profiles\` alone, so a cook already there survives, and the zip never contains it.

**ffmpeg** is worth installing too — the cooker uses it to convert the game's films. Without it everything works except the opening.

```
winget install Gyan.FFmpeg
```

---

## 2. Build the VPK (WSL Ubuntu)

### One-time setup

In PowerShell (as admin), if you don't have WSL yet:

```
wsl --install -d Ubuntu
```

Then inside Ubuntu:

```bash
sudo apt update && sudo apt install -y build-essential git cmake python3 curl
```
```bash
curl https://sh.rustup.rs -sSf | sh -s -- -y
```
```bash
source ~/.cargo/env
```
```bash
rustup toolchain install nightly --component rust-src
```
```bash
cargo +nightly install cargo-vita
```

Install the **hard-float VitaSDK** (with vitaGL) following [vitasdk.org](https://vitasdk.org/), into `~/vitasdk-hf`. If you put it somewhere else, set `VITASDK` to that folder before building; `vita-env.sh` uses `~/vitasdk-hf` only when `VITASDK` is not set.

### Build

```bash
cd /mnt/c/dev/Fallout3vitas
```
```bash
CARGO_BUILD_JOBS=2 bash ./newvitas/build-vpk.sh
```

`CARGO_BUILD_JOBS=2` keeps WSL from running out of memory during the full-LTO link; raise it if your PC has plenty of RAM. The output:

- `newvitas/out/Fallout3vitas.vpk` — install this on the Vita
- `newvitas/out/newvitas.unstripped.elf` — keep it to read crash dumps (`arm-vita-eabi-addr2line`)

The build generates a default LiveArea banner and icon, so a fresh clone builds without any artwork of your own. Trophies are optional: set `NVV_ACHIEVEMENT_CATALOG` to the `achievements.json` a cook writes, and the build packs them.

---

## 3. Get TTW's files ready for the cooker (PC)

The cooker reads **one** folder holding both New Vegas and the TTW files. TTW normally lives in a Mod Organizer 2 mod folder, so its files have to be brought next to New Vegas's for the cooker.

1. **Install both games** with all their add-ons: *Fallout 3 GOTY* and *Fallout: New Vegas Ultimate*. Start each game's launcher once so it sets up its settings, then close it.
2. **Install TTW** with the installer from [taleoftwowastelands.com](https://taleoftwowastelands.com), following their install guide. It builds TTW into an output folder (for MO2, a mod folder such as `...\MO2\mods\Tale of Two Wastelands`).
3. **Make a cook folder.** Copy your whole New Vegas folder to a new place, for example:

   ```
   robocopy "C:\Program Files (x86)\Steam\steamapps\common\Fallout New Vegas" C:\Games\FNV-TTW /E
   ```

   (GOG: `C:\GOG Games\Fallout New Vegas`.) Working on a copy keeps your real game and MO2 setup untouched.
4. **Copy the TTW output into the copy's Data folder:**

   ```
   robocopy "C:\path\to\TTW output folder" C:\Games\FNV-TTW\Data /E
   ```

   Afterwards `C:\Games\FNV-TTW\Data` must hold, next to `FalloutNV.esm` and the New Vegas add-ons:

   - `Fallout3.esm`, `Anchorage.esm`, `ThePitt.esm`, `BrokenSteel.esm`, `PointLookout.esm`, `Zeta.esm`
   - `TaleOfTwoWastelands.esm` (and `YUPTTW.esm`, if your TTW version has it)
   - every `.bsa` the TTW installer made (`Fallout3 - Meshes.bsa`, `TaleOfTwoWastelands - Main.bsa`, …)
   - the `Video` folder, for the game's films

The copy takes about 30 GB. Delete it once the cook is done; the cooker only reads it.

---

## 4. Cook Fallout 3 (PC)

Unzip `Fallout3vitas-cooker.zip` to a folder **outside** the game folders (for example `C:\Fallout3vitas-cooker`), on a drive with ~20 GB free, then **double-click `Fallout3vitas-cooker.exe`**.

It asks for your TTW folder with a folder picker, checks the files are really there, and cooks the **F3** profile into `profiles\F3\cooked` beside it. You can also drag the folder onto the exe, or give it on the command line:

```
cd /d C:\Fallout3vitas-cooker
```
```
Fallout3vitas-cooker.exe C:\Games\FNV-TTW
```

It remembers the folder, so later runs just offer it again — press Enter to accept.

It takes hours and the finished cook is around 12.5 GB. If it stops, run it again: it resumes from the step it was on. To redo one step after an update:

```
Fallout3vitas-cooker.exe --only actors
```

`--list` shows the step names, and `--from <step>` runs from one onwards. Anything you pass is handed to the cooker unchanged.

Two settings go in the environment rather than on the command line, because each step's own arguments are fixed:

```
set NVV_FFMPEG=C:\path\to\ffmpeg.exe
```
```
set NVV_FILMS_AGAIN=1
```

`NVV_FFMPEG` names ffmpeg when it isn't on your PATH. `NVV_FILMS_AGAIN` makes the `films` step redo films it has already converted — without it they are left alone. Both last only for the Command Prompt window you type them in, so clear `NVV_FILMS_AGAIN` afterwards or your next cook will convert them all again.

Your PC game folder is only read, never modified.

---

## 5. Put it on the Vita

1. In VitaShell press **SELECT** and connect USB; `ux0:` shows up as a drive (say `D:`).
2. Copy the cook to the card, skipping the work files:

   ```
   robocopy C:\Fallout3vitas-cooker\profiles\F3\cooked D:\data\newf3tas\profiles\F3\cooked /E /XD _work
   ```

   Run the same line again after a re-cook; robocopy only copies what changed. **Never use `/MIR`** — it deletes files the cook did not write, fonts among them.
3. Copy `Fallout3vitas.vpk` to the card, install it from VitaShell, and launch **Fallout 3**.
4. Always eject safely in VitaShell before unplugging.

That is everything it needs. There is no `profile.txt` to write: with the F3 cook on the card it is played automatically.

Settings, saves and `log.txt` live under `ux0:data/newf3tas/`. **Never share a cooked folder or a converted film** — they are built from your own copy of the game, for your own use.

If the LiveArea still shows old pictures after an update, delete the bubble and install the VPK again; saves and the cook stay on the card.

### Alongside the TTW build

Fallout3vitas and NewF3tas have different title IDs, so both can be installed at once and each gets its own bubble. They share one folder on the card and keep their games apart as profiles inside it:

```
ux0:data/newf3tas/profiles/F3/cooked     <- Fallout3vitas
ux0:data/newf3tas/profiles/TTW/cooked    <- NewF3tas
```

Each profile keeps its own saves, and each build starts in its own profile when no choice has been recorded.

The one thing to know: choosing a profile in either build's **MODS** menu writes `ux0:data/newf3tas/profile.txt`, and that file is shared, so the choice applies to **both** bubbles until you change it again. If the wrong game loads, pick the right profile in the MODS menu, or delete `profile.txt` and each build goes back to its own default.

---

## For the maintainer

### Publishing a release

After parts 1 and 2, with the [GitHub CLI](https://cli.github.com/) signed in:

```
cd /d C:\dev\Fallout3vitas
```
```
gh release create v0.1.0 newvitas\out\Fallout3vitas.vpk newvitas\dist\Fallout3vitas-cooker.zip --title "Fallout3vitas v0.1.0" --notes "Fallout 3 for the Vita, cooked from your own TTW install. See BUILDING.md."
```

(Or on GitHub: **Releases → Draft a new release**, then drag both files in.)

Never attach a cooked folder, a converted film, or any game file to a release.

### Taking in upstream updates

Always merge on a test branch first, build, and play a bit before it touches `main`:

```
git fetch upstream
```
```
git checkout -b try-upstream main
```
```
git merge upstream/ttw
```

Do the same in `nvforever` with `ttw-engine` and its upstream. When it builds and plays right, merge `try-upstream` into `main` and push. If it breaks something, delete the branch: `main` is untouched.
