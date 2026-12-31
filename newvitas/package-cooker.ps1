# Builds Fallout3vitas's cooker (Windows, release) and gathers it in dist\newf3tas-cooker\: the
# one program a player starts, Fallout3vitas-cooker.exe, and beside it the tools folder with
# what it runs and NVForever's schemas. Nothing of the game goes in it (the tools read the
# player's own copy).
# Usage: powershell -File package-cooker.ps1 [-Out dist\newf3tas-cooker]
# Also zips it as dist\Fallout3vitas-cooker.zip, for a release (never the profiles folder,
# which holds your cooked data and the cook's working links).
param([string]$Out = "dist\newf3tas-cooker")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

# Every tool the steps name (crates/nvv-cooker/src/steps.txt), and the cooker.
$bins = @(
    @("nvv-cooker", "nvv-cooker"), @("nvv-cooker", "Fallout3vitas-cooker"), @("nvv-cooker", "nvv-films"),
    @("nvv-cooker", "nvv-menuanim"),
    @("nvv-cook", "nvv-cook"), @("nvv-cook", "nvv-texpak"), @("nvv-cook", "nvv-mid"), @("nvv-cook", "nvv-shrink"),
    @("nvv-cook", "nvv-f3menu"),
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
# every cooker build (2026-12-15). The folders picked last time are kept too, so the cooker
# need not ask for them again.
$keep = @("profiles", "last-game-folder.txt", "last-fallout3-folder.txt", "interfaceshared0.dds")
if (Test-Path $Out) {
    Get-ChildItem $Out -Force | Where-Object { $keep -notcontains $_.Name } | ForEach-Object { Remove-Item $_.FullName -Recurse -Force }
}
$tools = "$Out\tools"
New-Item -ItemType Directory -Force $tools | Out-Null
# Built where CARGO_TARGET_DIR says (another drive when this one is full), else .\target.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
foreach ($b in $bins) {
    $exe = "$target\$triple\release\$($b[1]).exe"
    # The one to start stands alone; what it runs is in tools.
    if ($b[1] -eq "Fallout3vitas-cooker") { Copy-Item $exe $Out } else { Copy-Item $exe $tools }
    # None may need the Visual C++ runtime.
    $text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $exe)))
    if ($text -match "VCRUNTIME140") { throw "$($b[1]).exe still needs VCRUNTIME140.dll" }
}
# NVForever's schemas (GPL-3.0, its clean-room format descriptions), read by the tools.
New-Item -ItemType Directory -Force "$tools\schemas" | Out-Null
Copy-Item "..\nvforever\schemas\fnv" "$tools\schemas\fnv" -Recurse
Copy-Item "..\nvforever\schemas\nif" "$tools\schemas\nif" -Recurse
# The script functions' catalogue (schemas/script/functions.json), read next to schemas/fnv.
Copy-Item "..\nvforever\schemas\script" "$tools\schemas\script" -Recurse
# GPL-3.0 (New Vitas links NVForever, GPL-3.0): the licence's text goes with the tools.
if (Test-Path "LICENSE") { Copy-Item "LICENSE" $Out } else { Copy-Item "..\nvforever\LICENSE" "$Out\LICENSE.txt" }
@"
Fallout3vitas cooker: makes the data for Fallout 3 on the PS Vita from your own copy

Nothing of the game comes with this. What it makes is for your own use: do not share it.

WHAT YOU NEED
1. On the PC: Fallout 3 (GOTY) and Fallout: New Vegas (Ultimate, all add-ons), each started
   once, and the Tale of Two Wastelands installer (https://taleoftwowastelands.com). Fallout 3
   runs through Tale of Two Wastelands (TTW) here, so both games are needed.
2. One folder with everything in it: copy your whole Fallout New Vegas folder somewhere else
   (C:\Games\FNV-TTW, say), then copy EVERYTHING the TTW installer made (the .esm files and all
   the .bsa files) into that copy's Data folder. About 30 GB; it can go once you have cooked.
3. Your real Fallout 3 left installed. Its menu, menu music, slides and letters come from it:
   the TTW folder has New Vegas's or its own under the same names.

Nothing else has to be installed: the cooker makes every file by itself, the films (the
opening, the ending) too. ffmpeg is no longer needed. If your PC has it, the films are made
with it.

COOKING
4. Put this whole folder on the same drive as the folder of step 2, and double-click
   Fallout3vitas-cooker.exe. It asks for the folder of step 2 with a folder picker, finds
   your Fallout 3 by itself (or asks), checks that nothing is missing, and cooks into
   profiles\F3\cooked here. It takes hours. If it stops, run it again: it goes on from there.
5. Copy profiles\F3\cooked (without its _work folder) to the Vita as
       ux0:data/newf3tas/profiles/F3/cooked
   and install Fallout3vitas.vpk with VitaShell. With the Vita connected (VitaShell: SELECT for
   USB) the cooker offers to copy it at the end.

ONE STEP AGAIN
       Fallout3vitas-cooker.exe --only menu     the menu, its music and the letters
       Fallout3vitas-cooker.exe --only films    the films
       Fallout3vitas-cooker.exe --only loading  the HUD's pictures and the button prompts
       Fallout3vitas-cooker.exe --list          every step there is
   Another Fallout 3 folder: --fallout3 "D:\Games\Fallout 3"

YOUR OWN MENU PICTURES (if you want them)
   Put them in profiles\F3\menu-art under the names they have in profiles\F3\cooked\ui\menu
   (background.dds, standby.dds, title.dds, welcome01.dds to welcome04.dds, theme.mp3) and run
   --only menu. They are used instead of Fallout 3's, in their own colours. Take the folder
   away and run it again to have Fallout 3's back.

PLAYSTATION BUTTON PROMPTS (if you want them)
   Without these the hints are words: "CROSS) Open". The pictures come from a mod you
   download yourself; they are not included here.
   1. Download "PlayStation Prompts" for Fallout: New Vegas, by hand (a free Nexus account):
          https://www.nexusmods.com/newvegas/mods/86805
   2. Open the download, find the file interfaceshared0.dds (in textures\interface) and put
      it in this folder, next to Fallout3vitas-cooker.exe. Nothing else of the mod is needed.
   3. Cooking everything for the first time picks it up by itself. If you have cooked already,
      open Command Prompt in this folder and run these two, in this order:
          Fallout3vitas-cooker.exe --only loading
          Fallout3vitas-cooker.exe --only menu
      The first should say "pad buttons (PlayStation Prompts): 7 of 7". The second puts Fallout
      3's own loading pictures back, which the first writes over.
   4. Copy profiles\F3\cooked\ui to the Vita as ux0:data/newf3tas/profiles/F3/cooked/ui
   To have the words back, delete the buttons folder in cooked\ui on the Vita and the PC, and
   take interfaceshared0.dds away.

ON THE VITA
   - HENkaku or Enso, with "Enable Unsafe Homebrew" on in HENkaku Settings.
   - ur0:data/libshacccg.suprx (ShaRKBR33D or PIB Configuration).
   - Recommended under *KERNEL in ur0:tai/config.txt: DMR.skprx and CapUnlocker.skprx.
   Overclocking (PSVshell, say) is up to you: it raises heat and wear.

Translations: a Russian copy (its *_lang.esp plugins and fonts) and a simplified Chinese
translation are found by themselves; --code-page 1251 or --code-page 936 names it when the
cooker guesses wrong.

These tools are free software under the GNU GPL version 3 (LICENSE.txt); they use NVForever
(GPL-3.0). Source code: https://github.com/Fuxkhead/Fallout3vitas (engine:
https://github.com/Fuxkhead/NVforeverTTW; New Vitas:
https://github.com/elpepi21/NVForever/tree/newvitas-source)
Not made by or affiliated with Bethesda Softworks or Microsoft.
"@ | Set-Content "$Out\README.txt" -Encoding UTF8
$size = (Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Cooker in {0} ({1:N0} MiB)" -f (Resolve-Path $Out), $size)
# The release's download: the tools zipped (Fallout3vitas-cooker.zip next to the folder).
# The profiles folder stays out: cooked data is the player's own (never shared), and a
# Fallout 3 cook's _work holds links into the game's Data folder.
$zip = Join-Path (Split-Path -Parent (Resolve-Path $Out)) "Fallout3vitas-cooker.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
$parts = Get-ChildItem $Out | Where-Object { $keep -notcontains $_.Name }
Compress-Archive -Path $parts.FullName -DestinationPath $zip
Write-Host ("Zipped as {0} ({1:N0} MiB)" -f $zip, ((Get-Item $zip).Length / 1MB))
