# Builds New Vitas's cooker and the tools it runs (Windows, release) and gathers them, with
# NVForever's schemas, in dist\newvitas-cooker\: the folder a player unzips and runs
# nvv-cooker.exe from. Nothing of the game goes in it (the tools read the player's own copy).
# Usage: powershell -File package-cooker.ps1 [-Out dist\newf3tas-cooker]
# Also zips it as dist\Fallout3vitas-cooker.zip, for a release (the tools only: never the
# profiles folder, which holds your cooked data and the cook's working links).
param([string]$Out = "dist\newf3tas-cooker")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

# Every tool the steps name (crates/nvv-cooker/src/steps.txt), and the cooker.
$bins = @(
    @("nvv-cooker", "nvv-cooker"), @("nvv-cooker", "Fallout3vitas-cooker"), @("nvv-cooker", "nvv-films"),
    @("nvv-cooker", "nvv-menuanim"),
    @("nvv-cook", "nvv-cook"), @("nvv-cook", "nvv-texpak"), @("nvv-cook", "nvv-mid"),
    @("nvv-actors", "nvv-actors"),
    @("nvv-dialogue", "nvv-dialogue"), @("nvv-dialogue", "nvv-gamesnap"), @("nvv-dialogue", "nvv-hostility"),
    @("nvv-dialogue", "nvv-lips"), @("nvv-dialogue", "nvv-loading"), @("nvv-dialogue", "nvv-navpieces"),
    @("nvv-dialogue", "nvv-radio"), @("nvv-dialogue", "nvv-voicepak"), @("nvv-dialogue", "nvv-voices"),
    @("nvv-dialogue", "nvv-fosimport"), @("nvv-dialogue", "nvv-cjkfont"),
    @("nvv-music", "nvv-music"), @("nvv-navcook", "nvv-navcook")
)
# The C runtime linked in (+crt-static): the tools run on a PC without the Visual C++
# Redistributable (2026-12-03: on another PC the cooker "did not open", VCRUNTIME140.dll
# missing). Given with --target, the flag reaches the tools only, not the build scripts and
# proc-macros, which are built for the host apart (target\release stays as it was).
$triple = "x86_64-pc-windows-msvc"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "-C target-feature=+crt-static"
$args = @("build", "--release", "--target", $triple)
foreach ($b in $bins) { $args += @("-p", $b[0], "--bin", $b[1]) }
& cargo @args
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
Remove-Item Env:\CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS

# The tools of a build before go, never the profiles folder: it holds the player's cooks,
# and a Fallout 3 cook's _work holds junctions into the game's own Data folder, which a
# recursive delete must not walk into. Deleting the whole folder here wiped the cooks at
# every cooker build (2026-12-15).
if (Test-Path $Out) {
    Get-ChildItem $Out -Force | Where-Object { $_.Name -ne "profiles" } | ForEach-Object { Remove-Item $_.FullName -Recurse -Force }
}
New-Item -ItemType Directory -Force $Out | Out-Null
# Built where CARGO_TARGET_DIR says (another drive when this one is full), else .\target.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
foreach ($b in $bins) {
    $exe = "$target\$triple\release\$($b[1]).exe"
    Copy-Item $exe $Out
    # None may need the Visual C++ runtime.
    $text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $exe)))
    if ($text -match "VCRUNTIME140") { throw "$($b[1]).exe still needs VCRUNTIME140.dll" }
}
# NVForever's schemas (GPL-3.0, its clean-room format descriptions), read by the tools.
New-Item -ItemType Directory -Force "$Out\schemas" | Out-Null
Copy-Item "..\nvforever\schemas\fnv" "$Out\schemas\fnv" -Recurse
Copy-Item "..\nvforever\schemas\nif" "$Out\schemas\nif" -Recurse
# The script functions' catalogue (schemas/script/functions.json), read next to schemas/fnv.
Copy-Item "..\nvforever\schemas\script" "$Out\schemas\script" -Recurse
# GPL-3.0 (New Vitas links NVForever, GPL-3.0): the licence's text goes with the tools.
if (Test-Path "LICENSE") { Copy-Item "LICENSE" $Out } else { Copy-Item "..\nvforever\LICENSE" "$Out\LICENSE.txt" }
@"
NewF3tas cooker (New Vitas for Tale of Two Wastelands)

FALLOUT 3 ONLY (what Fallout3vitas is for)
F1. Get Tale of Two Wastelands' files ready as in T1 and T2 below: Fallout 3 runs through
    TTW, so it needs both games and the TTW installer's output.
F2. Double-click Fallout3vitas-cooker.exe. It asks for that folder with a folder picker
    (or drag the folder onto the exe), checks the files are there, and cooks into
    profiles\F3\cooked here, leaving the Mojave out (its worlds, people, gear, radio and
    voices). Hours; run it again to resume if it stops, and it offers the same folder.
    Keep this folder on the same drive as that game folder.
    One step again: Fallout3vitas-cooker.exe --only worlds (--list shows the steps).
F3. Optional: put your own menu pictures in profiles\F3\menu-art (standby.dds for the
    Please Stand By screen, background.dds for the menu); they are used before the game's.
F4. Copy profiles\F3\cooked (without its _work folder) to the Vita as
        ux0:data/newf3tas/profiles/F3/cooked
    and install Fallout3vitas.vpk. The F3 cook is played by itself when it is the only one
    on the card; beside a TTW cook, make ux0:data/newf3tas/profile.txt holding the line F3.
F5. The films (the opening, the "years later" cards, the ending's slides) are made by the
    cooker's films step from the .bik files in the Data\Video folder of the game folder you
    cook from. It needs ffmpeg: winget install Gyan.FFmpeg, then open a new window. If
    Fallout 3's films are not in that folder, copy them there from your Fallout 3's own
    Data\Video. Cooked already? Only that step: Fallout3vitas-cooker.exe --only films

TALE OF TWO WASTELANDS (both games, the NewF3tas build)
T1. On the PC, install Fallout 3 GOTY and Fallout: New Vegas Ultimate (all add-ons of
    both), run each game's launcher once, then run the TTW installer from
    https://taleoftwowastelands.com. Install it the way TTW's own guide says (into a Mod
    Organizer 2 mod folder, or any empty output folder).
T2. Make one folder holding both games' files for the cooker. The easy and safe way:
    copy your whole Fallout New Vegas folder somewhere else (e.g. C:\Games\FNV-TTW),
    then copy EVERYTHING the TTW installer made (Fallout3.esm, Anchorage.esm, ThePitt.esm,
    BrokenSteel.esm, PointLookout.esm, Zeta.esm, TaleOfTwoWastelands.esm, YUPTTW.esm and
    all the .bsa files) into that copy's Data folder. The cooker only reads it, so your
    real game and MO2 setup stay untouched. Needs about 30 GB for the copy; it can be
    deleted after cooking.
T3. Run cook-ttw.bat and give it that folder (or drag the folder onto cook-ttw.bat).
    It cooks into profiles\TTW\cooked here. Hours; run it again to resume if it stops.
T4. Copy profiles\TTW\cooked (without its _work folder) to the Vita as
        ux0:data/newf3tas/profiles/TTW/cooked
    and install NewF3tas.vpk. It boots straight into TTW. The plain New Vegas cook
    (steps 1-2 below) is not needed for TTW.

Makes the data New Vitas needs on the PS Vita from YOUR OWN copy of Fallout: New Vegas
(Steam, GOG or Epic Games). Nothing of the game comes with New Vitas; the data you make is
for your own use only: do not share it. The tools need nothing else installed.

1. Run nvv-cooker.exe (a double click is enough: its window stays open at the end until you
   press Enter, so you can read what it said). It finds the game by itself; if not, open
   PowerShell in this folder and give it the game's folder:
       .\nvv-cooker.exe --game "C:\path\to\Fallout New Vegas"
   The cooked data goes to the "cooked" folder here (--out <folder> for another place).
   It needs about 14 GiB free while cooking (an estimate). The finished "cooked" folder is
   about 7.5 GB with the four add-ons (measured on one full cook; less without them), and it takes
   a while. If it stops, run it again: it goes on from the step it was on.
   Optional, before cooking: the pad's button pictures in the key hints. Download the
   "PlayStation Prompts" mod (Nexus Mods, Fallout New Vegas, mod 86805) yourself and put
   its interfaceshared0.dds here as
       newvitas-mods\playstation-prompts\interfaceshared0.dds
   (next to the "cooked" folder). Without it the hints are written as words.
   The films are made by the films step when ffmpeg is on the PC (winget install
   Gyan.FFmpeg); without it the game starts without its opening and passes the others over.
2. Copy the "cooked" folder (without its _work folder) to the Vita as
       ux0:data/newf3tas/cooked
   With the Vita connected (VitaShell: SELECT for USB, ux0:) the cooker offers to copy it
   at the end (only what changed); --card E: copies to that drive, --no-copy never.
3. PS Vita prerequisites:
   - HENkaku / Enso with "Enable Unsafe Homebrew" turned on in HENkaku Settings.
   - ur0:data/libshacccg.suprx installed (e.g. via ShaRKBR33D or PIB Configuration);
     vitaGL needs it to compile shaders.
   - Recommended kernel plugins under *KERNEL in ur0:tai/config.txt:
       * DMR.skprx (unlocks up to 381 MiB main RAM for the full Mojave + game.snap)
       * CapUnlocker.skprx (unlocks the 4th CPU core for streaming and audio)
4. Install NewF3tas.vpk with VitaShell and play. It starts in Tale of Two Wastelands when
   ux0:data/newf3tas/profiles/TTW/cooked is there (the TTW cook, step 2 with --profile TTW).

nvv-cooker.exe --list shows the steps; --from <step> / --only <step> run them again.

Bringing a save of the original (vanilla + add-ons; not one made with mods) to the Vita:
    nvv-fosimport.exe "<Documents>\My Games\FalloutNV\Saves\Save 12 ... .fos" cooked
It writes a new numbered slot in the "saves" folder next to "cooked"; copy that slot's
folder to ux0:data/newf3tas/saves/. The original save is only read.
Translations: a Russian copy (its *_lang.esp plugins and fonts) and a simplified Chinese
translation are found by themselves (the cooker says "Text: windows-1251" or "windows-936");
--code-page 1251 or --code-page 936 names it when it guesses wrong. For Chinese, the
characters are drawn from a Chinese font of this PC (Microsoft YaHei, which Windows has;
set NVV_CJK_FONT to the file of another). A translation made as an .esp is cooked as a
mod profile: --profile Chinese --mods <its .esp>.
Overclocking the Vita (e.g. PSVshell) is up to you: it raises heat and wear.

New Vitas and these tools are free software under the GNU GPL version 3 (LICENSE.txt); they
use NVForever (GPL-3.0). NewF3tas is New Vitas with Tale of Two Wastelands fixes; its source code:
https://github.com/Fuxkhead/NVforeverTTW (New Vitas: https://github.com/elpepi21/NVForever/tree/newvitas-source)
New Vitas is not made by or affiliated with Bethesda Softworks or Microsoft.
"@ | Set-Content "$Out\README.txt" -Encoding UTF8
$size = (Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Cooker in {0} ({1:N0} MiB)" -f (Resolve-Path $Out), $size)
# Tale of Two Wastelands in one go: asks for the game's folder, cooks the TTW profile.
@"
@echo off
rem Cooks Tale of Two Wastelands for NewF3tas (the TTW profile).
rem The folder given must hold New Vegas (FalloutNV.esm) AND the TTW files copied into it
rem (Fallout3.esm, TaleOfTwoWastelands.esm and their .bsa archives): see README.txt.
cd /d "%~dp0"
set "GAME=%~1"
if "%GAME%"=="" set /p GAME=Fallout New Vegas folder with TTW copied into its Data folder: 
set "GAME=%GAME:"=%"
set "DATA=%GAME%"
if not exist "%GAME%\FalloutNV.esm" if exist "%GAME%\Data\FalloutNV.esm" set "DATA=%GAME%\Data"
if not exist "%DATA%\FalloutNV.esm" (
  echo FalloutNV.esm is not in "%GAME%" or its Data folder.
  pause
  exit /b 1
)
if not exist "%DATA%\TaleOfTwoWastelands.esm" (
  echo TaleOfTwoWastelands.esm is not in "%DATA%".
  echo Copy the TTW installer's output into this Data folder first (README.txt, step T2^).
  pause
  exit /b 1
)
set "MODS=Fallout3.esm,Anchorage.esm,ThePitt.esm,BrokenSteel.esm,PointLookout.esm,Zeta.esm,TaleOfTwoWastelands.esm"
if exist "%DATA%\YUPTTW.esm" set "MODS=%MODS%,YUPTTW.esm"
nvv-cooker.exe --game "%DATA%" --profile TTW --mods %MODS% %2 %3 %4 %5 %6 %7 %8 %9
echo.
echo Copy profiles\TTW\cooked (without _work) to the Vita as ux0:data/newf3tas/profiles/TTW/cooked
pause
"@ | Set-Content "$Out\cook-ttw.bat" -Encoding ASCII
# Fallout 3 only, through TTW: the Capital Wasteland without the Mojave (profile F3).
@"
@echo off
rem Cooks Fallout 3 only for NewF3tas (the F3 profile): Tale of Two Wastelands' Capital
rem Wasteland and Fallout 3's add-ons, without New Vegas's worlds, their people and things,
rem and without the New Vegas gear TTW adds to Fallout 3's lists. The same folder as for
rem cook-ttw.bat (New Vegas with the TTW files copied into its Data folder); the cooker's
rem folder must be on the same drive as it.
cd /d "%~dp0"
set "GAME=%~1"
if "%GAME%"=="" set /p GAME=Fallout New Vegas folder with TTW copied into its Data folder: 
set "GAME=%GAME:"=%"
set "DATA=%GAME%"
if not exist "%GAME%\FalloutNV.esm" if exist "%GAME%\Data\FalloutNV.esm" set "DATA=%GAME%\Data"
if not exist "%DATA%\TaleOfTwoWastelands.esm" (
  echo TaleOfTwoWastelands.esm is not in "%DATA%".
  pause
  exit /b 1
)
set "MODS=Fallout3.esm,Anchorage.esm,ThePitt.esm,BrokenSteel.esm,PointLookout.esm,Zeta.esm,TaleOfTwoWastelands.esm"
if exist "%DATA%\YUPTTW.esm" set "MODS=%MODS%,YUPTTW.esm"
nvv-cooker.exe --game "%DATA%" --profile F3 --mods %MODS% --f3-only %2 %3 %4 %5 %6 %7 %8 %9
echo.
echo Copy profiles\F3\cooked (without _work) to the Vita as ux0:data/newf3tas/profiles/F3/cooked
pause
"@ | Set-Content "$Out\cook-f3.bat" -Encoding ASCII
# The release's download: the tools zipped (Fallout3vitas-cooker.zip next to the folder).
# The profiles folder stays out: cooked data is the player's own (never shared), and a
# Fallout 3 cook's _work holds links into the game's Data folder.
$zip = Join-Path (Split-Path -Parent (Resolve-Path $Out)) "Fallout3vitas-cooker.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
$tools = Get-ChildItem $Out | Where-Object { $_.Name -ne "profiles" }
Compress-Archive -Path $tools.FullName -DestinationPath $zip
Write-Host ("Zipped as {0} ({1:N0} MiB)" -f $zip, ((Get-Item $zip).Length / 1MB))
