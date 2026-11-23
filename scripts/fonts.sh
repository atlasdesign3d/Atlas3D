#!/bin/sh
# Rebuild the icon font subsets from the symbols used in the source code.
# Needs fonttools (pyftsubset) and the DejaVu Sans / Noto Sans Symbols 2 fonts.
set -e
cd "$(dirname "$0")/.."
grep -ohP '[^\x00-\x7F]' apps/atlas3d/src/*.rs crates/atlas-core/src/*.rs | sort -u | tr -d '\n' > /tmp/atlas-chars.txt
pyftsubset "${DEJAVU:-/usr/share/fonts/TTF/DejaVuSans.ttf}" --text-file=/tmp/atlas-chars.txt --output-file=apps/atlas3d/assets/symbols-dejavu.ttf --no-hinting
pyftsubset "${NOTO:-/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf}" --text-file=/tmp/atlas-chars.txt --output-file=apps/atlas3d/assets/symbols-noto.ttf --no-hinting
