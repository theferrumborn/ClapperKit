# Original nested study

This original scene-v5 study is 640×360, 60 FPS and 60 frames (one second), with two reusable visual definitions and two levels of nesting: root → `card` → `mark`. Both definitions have transparent backgrounds and share the root's exact frame rate and local Noto Sans font. Geometry, palette, layout and timing are authored in [create_nested_project.rs](../../apps/cli/examples/create_nested_project.rs); no reference-project artwork, code, characters, music or prompt asset was copied.

The left card plays forward. The right instance starts at frame 6, plays 48 local frames in reverse and ends at frame 54, with rotation, scale and group opacity 0.5. Each card reuses the same overlapping coral/mint mark twice at different transforms. The second mark starts eight local frames later; marks become transparent at their own 48-frame duration. A moving child mask uses the card clock, and each root card has its own rounded parent mask. The small mark glow runs at its native 48×48 resolution. Text inside the card resolves the root font table.

The supplied scene and assets are generated with:

```sh
cargo run --locked -p rve-cli --example create_nested_project -- examples/nested-study
```

The generator refuses an existing destination through `create_project`; regeneration requires a new directory such as `artifacts/nested-study-new`. The bundled font is the unmodified Noto Sans Regular from [notofonts/noto-fonts at ffebf8c1ee449e544955a7e813c54f9b73848eac](https://github.com/notofonts/noto-fonts/blob/ffebf8c1ee449e544955a7e813c54f9b73848eac/hinted/ttf/NotoSans/NotoSans-Regular.ttf), under SIL OFL 1.1. Its license travels with it in `assets/fonts/OFL.txt`; the repository's [font provenance](../../assets/fonts/README.md) records source hashes.

To validate, preview and export using the actual engine:

```sh
cargo build --locked --release -p rve-cli --features gpu
rve validate examples/nested-study/scene.json
rve inspect examples/nested-study/scene.json
rve preview examples/nested-study/scene.json --frame 24 --backend cpu --output artifacts/nested-cpu-24.png
rve preview examples/nested-study/scene.json --frame 24 --backend gpu --output artifacts/nested-metal-24.png
rve render examples/nested-study/scene.json --backend gpu --output artifacts/nested-study.mp4 --speed 10 --quantizer 120 --threads 2 --fragment-frames 30
```

The export is silent AV1 in fragmented MP4. Frame 24 shows both nested card instances; frame 55 demonstrates the reverse instance's end and expired marks. CPU frame 24 was rendered and visually inspected during authoring. Release export hashes, complete decode verification and CPU/Metal comparison belong to the captured v5 release evidence rather than this source description.
