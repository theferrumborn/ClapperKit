# Highland horseback studies

Generate three editable 1920×1080, 30 fps, 10-second scenes with the Rust SDK:

```sh
cargo run -p rve-compose --example highland -- artifacts/my-horseback-studies
rve validate artifacts/my-horseback-studies/pixel/scene.json
rve preview artifacts/my-horseback-studies/pixel/scene.json --frame 75 --backend gpu --no-cache --output artifacts/my-horseback-studies/pixel/frame-75.png
rve render artifacts/my-horseback-studies/pixel/scene.json --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache --output artifacts/my-horseback-studies/pixel/showcase.mp4
```

Use a fresh output directory. Repeat preview and render for `lowpoly` and
`illustrated`. The Rust generator creates standalone SVGs and scene JSON.
The three styles share an MT19937 stream seeded with 88 for stalk placement.
The 2D plates move at different speeds to simulate
a tracking camera. Four handmade poses cycle as stepped opacity layers; the
rider and horse are simplified drawings, not motion-capture animation. The
low-poly-style version is 2D polygonal artwork, not a three-dimensional model.
The videos are silent. These are early studies, not evidence of production
quality; human review and higher-quality assets/animation remain necessary.
