# Distance / original camera observatory

An original 1920 × 1080, 60 FPS, 180-frame scene-v6 study (three seconds, silent). Coral, mint and blue observatory marks start at equal apparent size and respond differently to a shared perspective camera. The typography and frame remain in the root visual, so they stay fixed while the reusable `observatory` definition moves. The far blue seal is a separate float composition; its compass is original SVG path geometry. The mint mark contains an original raster checker. Sparse foreground rails and a gold satellite with animated depth exercise ordering without turning the presentation into a 3D scene.

Frames 0–59 pan the camera +60 world units in x: near, middle and far silhouettes move −120, −60 and −30 pixels. Frames 60–119 reset the pan, then dolly z from −1000 to −750. Their radius ratios are 2, 4/3 and 8/7. Frames 120–179 reset the dolly and animate roll and uniform zoom while the gold satellite crosses the middle depth. The bottom orthographic control demonstrates the same −60-pixel pan at all three depths. Segment resets are intentional. The independent calculations are recorded in `expectations.json`; the renderer is not used to generate those expectations.

The native perspective viewport is 1536 × 660. Its camera starts at `[768,330,-1000]` with focal length 1000 pixels and depth ordering. The three planes are z = −500, 0 and +1000; world radii 50, 100 and 200 all project initially to 100 pixels. This is a fixed-axis, camera-facing billboard study with pan, dolly, roll and zoom. It makes no pitch, yaw, look-at, mesh, lighting or full-3D claim. Independent analytic tests provide the numerical acceptance evidence; the designed frames provide visual review material.

Generate a fresh copy through exclusive project creation:

```sh
cargo run --locked -p rve-cli --example create_camera_project -- artifacts/camera-study-new
```

The destination must not exist. The generator copies the canonical authored scene, SVG and calculation record, generates the checker PNG, and obtains the repository's bundled Noto Sans Regular and its SIL OFL license through `create_project`. Font provenance is recorded in [assets/fonts/README.md](../../assets/fonts/README.md). No reference artwork, music, characters or prompts were copied.

```sh
cargo build --locked --release -p rve-cli --features gpu
rve validate examples/camera-study/scene.json
rve inspect examples/camera-study/scene.json
rve preview examples/camera-study/scene.json --frame 59 --backend cpu --output artifacts/camera-pan-cpu.png
rve preview examples/camera-study/scene.json --frame 119 --backend gpu --output artifacts/camera-dolly-metal.png
rve render examples/camera-study/scene.json --backend gpu --output artifacts/camera-study.mp4 --speed 10 --quantizer 120 --threads 2 --fragment-frames 30
```

These are reproduction commands, not a claim that Metal export or decode has already passed. Release metrics and complete decoded-video checks are captured separately. The export is silent AV1 in fragmented MP4. Useful review frames are 0, 30, 59, 60, 90, 119, 120, 149 and 179. Output frames are review candidates and do not replace any previously approved golden.
