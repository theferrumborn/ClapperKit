# Original indexed pixel workshop

The Rust example `create_pixel_sticker_projects` authors two current-schema functional projects from finite content packs. `scene.json` is 300 frames at 30 FPS, 1920×1080, with a real 320×180 native owner enlarged exactly 6×. `alternate.json` is 300 frames at 30 FPS, 960×720, with a 240×180 native owner enlarged 4×. The primary uses three rovers and four readings. The alternate changes words, colors, seed, actor count, readings and aspect ratio through the same generator.

Each independently authored 32×32 indexed PNG retains original palette indices and has two actual arm/flag drawings. Thirty-frame source windows change poses; integer Step keys move the crew. A four-entry embedded palette cycles at 6 Hz, so its full loop is 20 frames. A native tile chart reveals the declared unit counts. Both the root and native composition declare an opaque-palette PixelCanvas; all raster enlargement uses integral nearest sampling.

Pixel text uses shaped uppercase glyphs at a minimum native size of 9 px. Each text layer applies the generic PaletteQuantize primitive with its original single opaque ink color and a binary coverage threshold of 0.25 before owner compositing. This keeps small glyphs connected and prevents their antialiased edges from acquiring unrelated owner-palette colors. Glyph shaping and native GPU text rendering remain the normal engine paths.

Generate both families into a fresh the selected work volume parent:

```sh
cargo run --locked -p rve-cli --example create_pixel_sticker_projects -- artifacts/pixel-sticker-new
cargo run --locked -p rve-cli --example create_pixel_sticker_projects -- artifacts/pixel-sticker-custom examples/pixel-workshop/all-packs.json
./rve preview examples/pixel-workshop/scene.json --frame 20 --backend gpu --no-cache --output artifacts/pixel-20.png
./rve render examples/pixel-workshop/scene.json --backend gpu --output artifacts/pixel-workshop.mp4 --speed 10 --quantizer 120 --threads 2
```

Generation refuses existing child destinations, validates scenes before publication, and copies the pinned Noto Sans/OFL through the existing exclusive project helper. Its combined reusable input is `all-packs.json` inside either family; each family also records its own `packs.json`. Source/oracle/asset regeneration is checked before writes. A partial new directory can remain on unrelated I/O failure; no user directory is recursively deleted.

`*.expectations.json` independently derives the finite palette phase by integer `frame/5` and modulo 4, records native sizes, data, pose windows and expected equal semantic frames 0/20. Verify actual pixels and cache behavior separately. The storyboard itself is not asserted to loop. All images, indices, poses, words, data and direction are original. The only copied asset is the pinned unmodified local Noto Sans font with its SIL OFL 1.1 license.

These functional runtime fixtures leave complete style recipes, export/decode evidence, measured 1080p shading throughput, real-time performance, encoded quality and external human review open. The native render resolution is explicitly low; output resolution alone makes no throughput claim. The full Master goal remains open and the framework extension remains queued.
