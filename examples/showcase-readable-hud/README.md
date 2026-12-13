# Readable HUD variant

This parameterized variant edits a copy of the original showcase HUD scene.
It increases seven smaller labels, brightens their muted color, thickens SVG
hairlines and moves three labels away from chart/orbit geometry. Both the
output scene and SVG remain editable. This is an authored design adjustment,
not a renderer change or a claim of professional visual quality.

From the workspace root, choose **new** output directories:

```sh
cargo run -p rve-compose --example showcase -- examples/showcase-readable-hud/config-4s.json artifacts/my-hud-baseline
cargo run -p rve-compose --example showcase -- readable artifacts/my-hud-baseline/hud artifacts/my-hud-readable 20 1.4
rve preview artifacts/my-hud-readable/scene.json --frame 60 --backend gpu --no-cache --output artifacts/my-hud-readable/frame-60.png
rve render artifacts/my-hud-readable/scene.json --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache --output artifacts/my-hud-readable/showcase.mp4
```

The Rust showcase example creates the input HUD. Its timing
comes from the supplied config. The copied project contains only scene inputs,
not previous renders or previews. Input files are not modified. Adjusting font
size or gain outside the recorded settings requires renewed layout review; the
script bounds those parameters but cannot guarantee text fit or readability.
The last two arguments are minimum size (15–28 px) and muted gain (1–1.6).
For decoded 1920×1080 RGBA comparisons, run
`cargo run -p rve-compose --example showcase -- measure ROOT` with
`frame-00000000000000000060.rgba8` in both `ROOT/decoded-baseline` and `ROOT/decoded-v3`.
See the comparison record.
