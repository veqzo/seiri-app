# Foundation app icon

**TL;DR**
- `brand.svg` uses the approved 整 mark in a rounded tile.
- The SVG colors come from the light theme's `fg` and `bg` tokens.
- `icon.png` is the rendered source; the Tauri CLI generated the ICO and ICNS files from it.

## Origin

The PNG was rendered locally from [brand.svg](brand.svg) with Chromium and its system CJK font fallback. It contains no remote imagery. The native build consumes the committed assets and does not need the rendering font. These assets provide the Tauri context icon even while installer bundling is disabled.

## Open questions

- The final brand font and distribution artwork remain release work.
