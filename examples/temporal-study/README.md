# Time / original integrated study

An independently authored 640×360,30FPS,90-frame silent scene uses eight centered shutter midpoints over one frame. A six-pixel mint bar moves at24pixels/frame; a small rig rotates through eight unwrapped turns; a separate glass module samples only its own lower moving light, with an independent owner-space mask and alternating local timeline. Static text stays sharp because its state is unchanged throughout the exposure. The normal engine evaluates every fractional clock and averages linear-premultiplied scene states once per output frame.

`scene-sharp.json` is the same authored scene with the temporal output setting disabled. `expectations.json` independently derives frame10 midpoint positions, exact pixel/rectangle overlaps,168pixel area and315px centroid. Its finite eight-midpoint oracle is distinct from continuous exposure integration, and no engine evaluator or rendered-frame average generated these expected values. The opaque background requires color/linear-light analysis to recover bar coverage; this is not a transparent-alpha landmark claim.

```sh
cargo run --locked -p rve-cli --example create_temporal_project -- artifacts/temporal-study-new
cargo build --release --locked -p rve-cli --features gpu
rve preview examples/temporal-study/scene.json --frame 10 --backend cpu --no-cache --output artifacts/temporal-cpu-10.png
rve preview examples/temporal-study/scene.json --frame 10 --backend gpu --no-cache --output artifacts/temporal-metal-10.png
rve preview examples/temporal-study/scene-sharp.json --frame 10 --backend gpu --no-cache --output artifacts/temporal-sharp-10.png
rve render examples/temporal-study/scene.json --backend gpu --output artifacts/temporal-study.mp4 --speed 10 --quantizer 120 --threads 2
```

These commands are reproduction instructions, not export/decode/performance evidence. Generation refuses an existing destination. All art, geometry, wording and motion are original. Noto Sans is the pinned unmodified local font with its SIL OFL1.1 text included beside it. Root audio/cue timing has separate engine tests; this sample contains no audio and establishes no audio synchronization. It makes no physical camera, real-time, complete style/reference or external human-review claim. Everything generated stays on the selected work volume.
