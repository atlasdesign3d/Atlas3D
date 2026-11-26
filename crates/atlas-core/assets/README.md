# 3D text font

`dejavu-sans-bold-subset.ttf` (16 KB) is a subset of DejaVu Sans Bold,
covering Latin-1 printable characters plus typographic quotes, dashes,
ellipsis and the euro sign. It is embedded in `atlas-core` so Text
objects can be turned into extruded meshes without any system font.

DejaVu fonts are free (Bitstream Vera license for the Vera-derived
glyphs, public domain for the additions). See
https://dejavu-fonts.github.io/ for the full license text.

Regenerate with:

```sh
pyftsubset /usr/share/fonts/TTF/DejaVuSans-Bold.ttf \
  --unicodes="U+0020-007E,U+00A0-00FF,U+2013,U+2014,U+2018,U+2019,U+201C,U+201D,U+2026,U+20AC" \
  --layout-features='' --no-hinting \
  --output-file=crates/atlas-core/assets/dejavu-sans-bold-subset.ttf
```
