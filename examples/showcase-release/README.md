# Editable video showcase preview workflow

This preview workflow generates three independent, editable Scene35 projects:
editorial motion, a native-3D orbital object and a fictional telemetry HUD.
The content is original; the copied Noto Sans font retains its OFL license.
Scenes, native text, 3D meshes, animation keys, SVG plates and the configuration
can all be edited as files. These projects are **preview candidates**, not a
claim of professional-quality approval or a completed Master Goal.

From the repository root with Rust:

```sh
# Use project-local SSD caches and portable CPU defaults.
cargo build --locked --offline --release -p rve-cli --features gpu
cp rve ./artifacts/rve-preview-hardware
cargo build --locked --offline --release -p rve-cli --features gpu-canonical-bands
cp rve ./artifacts/rve-preview-canonical

# Edit config.json or supply another JSON config; output must be a new directory.
cargo run -p rve-compose --example showcase -- examples/showcase-release/config.json \
  artifacts/my-showcase

# Preview an arbitrary frame before export; select a new output filename each time.
artifacts/rve-preview-hardware validate artifacts/my-showcase/motion/scene.json
artifacts/rve-preview-hardware preview artifacts/my-showcase/motion/scene.json \
  --frame 180 --backend gpu --no-cache --output artifacts/my-showcase/motion/frame-180.png

# A 12-second / 30 fps example, output files are never overwritten.
artifacts/rve-preview-hardware render artifacts/my-showcase/motion/scene.json \
  --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache \
  --output artifacts/my-showcase/motion/showcase.mp4
```

An optional orbital-motion variant makes the six small satellites follow the
outer ring. Use `examples/showcase-release/config-orbital-motion.json` as the first argument after `--`;
the default config preserves the original showcase exactly. The extra config
property `orbital_satellites` is a boolean and can be copied into a custom config.
This is an animated-object study, not a claim of physically based material or
human-approved cinematic quality. Its evidence is recorded in
the orbital motion study.

Use the canonical executable for `cinema/scene.json` when reference-aligned 3D
coverage is more important than speed; the default hardware path has an open
near-edge CPU/Metal discrepancy. The choice is compile-time, not automatic.
Preview and render the `cinema` and `hud` projects in the same way. Each scene
currently produces silent AV1 MP4; audio-in-MP4 is not supported. Scene audio
can instead be exported as synchronized separate WAV where configured; see
[media](../../docs/MEDIA.md) and [audio](../../docs/AUDIO.md).

`config.json` controls the titles, subtitles, frame rate and duration. These
three generated compositions use a fixed 1920×1080 design, bounded single-line
text and at least 120 frames; duration is capped at 300 seconds. Editing SVG or
scene geometry directly offers broader changes; extreme text or geometry still
needs manual layout review. The generated scenes are standalone documents, not
Compiler1 recipe receipts; regeneration from the same inputs produces identical
scene and SVG bytes for the same Rust build. Never overwrite a
project you want to keep.

On macOS, the separately built [AVFoundation verifier](../../tools/verify-media/README.md)
can decode all frames and check every PTS. Its individual sample-duration and
color-metadata limits are reported explicitly. Other OS/device combinations,
real-time playback, packaged release installation and external human review are
not established by this local workflow. MCP remains unchanged.
