#!/bin/sh
# Regenerates the Windows icon (.ico, 16–256 px) and the Android adaptive-icon
# foreground from docs/logo.png (transparent) with ImageMagick. The results are
# committed, so building the app never needs ImageMagick.
set -eu
cd "$(dirname "$0")/.."
OUT=apps/atlas3d
M="magick"; command -v magick >/dev/null || M="convert"
# Windows: one .ico with 16/24/32/48/64/128/256 (256 is PNG-compressed, the
# smaller ones are 32-bit BMP with alpha, as Explorer expects).
$M docs/logo.png -background none -define icon:auto-resize=256,128,64,48,32,24,16 "$OUT/assets/atlas3d.ico"
# Android adaptive icon: the logo sits inside the central 66 % (the launcher
# crops the outer third into circles, squircles…). 432 px = 108 dp at xxxhdpi.
for spec in mdpi:108 hdpi:162 xhdpi:216 xxhdpi:324 xxxhdpi:432; do
  d=${spec%%:*}; s=${spec##*:}; inner=$((s * 62 / 100))
  $M docs/logo.png -background none -resize ${inner}x${inner} -gravity center -extent ${s}x${s} "$OUT/res/mipmap-$d/ic_launcher_foreground.png"
done
