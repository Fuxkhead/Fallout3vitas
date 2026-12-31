#!/usr/bin/env bash
# Builds out/Fallout3vitas.vpk (Fallout3vitas: Fallout 3 through Tale of Two Wastelands). Run inside WSL (Ubuntu):
#   bash ./newvitas/build-vpk.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/../vita-env.sh"
# Build on the Linux filesystem: much faster than /mnt/c.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/newvitas-target}"
cd "$here"
# NVForever's NIF block layouts ship inside the VPK (app0:schemas/nif).
mkdir -p static/schemas/nif
cp "$here/../nvforever/schemas/nif/"*.json static/schemas/nif/
python3 tools/build_livearea.py static
catalog="${NVV_ACHIEVEMENT_CATALOG:-$here/cooked/achievements.json}"
if [[ -f "$catalog" ]]; then
    python3 tools/build_trophy_pack.py "$catalog" static/sce_sys/trophy/FTHR00001_00/TROPHY.TRP
fi
# The Vita build alone links with full LTO (the PC tools keep the quick thin one).
export CARGO_PROFILE_RELEASE_LTO=fat
mkdir -p out
# cargo goes by the files' dates, and a file out of a zip keeps the date it was made on: one
# made while an older copy was being built is taken for built already ("could not find
# `matedoors` in `nvv_game`", 2026-12-31). So what changed since the last build is told by
# what is in it, and dated now.
sums="$CARGO_TARGET_DIR/newvitas-sources.sum"
mkdir -p "$CARGO_TARGET_DIR"
touch "$sums"
find src crates build.rs Cargo.toml -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.glsl' -o -name '*.txt' \) -print0 | sort -z | xargs -0 md5sum > "$sums.new"
changed="$(grep -vxFf "$sums" "$sums.new" | cut -c35- || true)"
if [[ -n "$changed" ]]; then
    echo "$changed" | tr '\n' '\0' | xargs -0 touch
    echo "Changed since the last build: $(echo "$changed" | wc -l) files"
fi
mv "$sums.new" "$sums"
# Preserve unstripped ELF (.debug_line for arm-vita-eabi-addr2line on .psp2dmp crash dumps)
# before `cargo vita build vpk` strips it in place.
cargo +nightly vita build elf -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.elf" out/newvitas.unstripped.elf
cargo +nightly vita build vpk -- --release -p newvitas
cp "$CARGO_TARGET_DIR/armv7-sony-vita-newlibeabihf/release/newvitas.vpk" out/Fallout3vitas.vpk
ls -lh out/Fallout3vitas.vpk out/newvitas.unstripped.elf
