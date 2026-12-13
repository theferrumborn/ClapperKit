# Aurora Glass

An independently authored Compiler1 recipe combines three diffuse colored
light fields, a translucent rounded panel and actual ordered backdrop blur
with held seeded refraction. The light fields move horizontally over three
request events; both packs use the same source geometry and material settings
while substituting text, colors and the turn time. This is a stylized light
study, with circular blurred fields rather than a physical aurora simulation.

The source is [aurora-glass-v1.json](../../presets/recipes/aurora-glass-v1.json).
`north.request.json` and `dusk.request.json` are 480×270, 48-frame/30 FPS
requests. `flow_start < flow_turn < flow_end` controls motion. The panel blur,
refraction amplitude/seed/hold and text geometry are authored constants; this
does not provide arbitrary glass geometry, responsive text fitting, audio
timing or a complete Aurora/Glassmorphism style grammar. Font diagnostics and
replacement wording require review. Noto Sans is copied unmodified with its OFL
license under `assets/fonts`.

Create fresh scenes beside the requests to resolve the relative font paths:

```sh
rve styles compile presets/recipes/aurora-glass-v1.json examples/aurora-glass/north.request.json --output examples/aurora-glass/north-fresh.scene.json
rve preview examples/aurora-glass/north-fresh.scene.json --frame 12 --backend gpu --no-cache --output artifacts/aurora-north-12.png
rve render examples/aurora-glass/north-fresh.scene.json --backend gpu --no-frame-cache --output artifacts/aurora-north.mp4
```

## Verification scope

Six CPU/Apple M4 Metal PNG pairs at frames 0, 12 and 31 in the two packs had
identical alpha and maximum raw RGBA8 channel difference 3 (North: 3/2/1;
Dusk: 2/2/2). The actual existing debug CLI was pinned under
`artifacts/aurora-glass-v1/rve` before execution, with its SHA256 recorded in
`binary.sha256`. It is not a clean release or a source-build attestation of
the concurrently edited working tree. Scenes, preview metadata, PNGs and
comparison reports are retained in that artifact directory. One frame received
technical AI inspection only; no independent human review has been performed.

The separate current-source project test passed (one test, no failures). It
compiles both requests, checks actual
CPU motion and repeatability, removes the backdrop material as a negative
control, and rejects a missing motion event. Render/decode results are recorded
only after their processes complete; no perceptual or encoded-quality pass is
inferred from selected frame similarity.

Both silent Metal/AV1 exports fully decoded all 48 frames each through the
independent AVFoundation verifier, 96 total, with exact PTS 0/30–47/30 and
container duration 48/30 for each. All 96 individual decoded sample durations
were unavailable. Both uncached runs rendered and encoded all 48 frames afresh.
The unoptimized debug encoder
ran alongside other work; neither its wall time nor this short 480×270 output
establishes a high-resolution or general throughput result.

## Ten-second reusable revision 2

[Revision 2](../../presets/recipes/aurora-glass-v2.json) exposes four bounded
canvas-relative controls: `field_radius`, `panel_height`, `title_size` and
`detail_size`. The unchanged revision 1 remains available. The two new requests
reuse revision 2 with distinct ratios, typography sizes, motion-turn times,
content and palettes: `north-ten` is 640×360 and `dusk-square` is 480×480. Each
runs 300 frames at 30 fps. The expanded standalone `.scene.json` files are
checked in beside their request data, using the same local licensed font.

```sh
rve styles compile presets/recipes/aurora-glass-v2.json examples/aurora-glass/north-ten.request.json --output examples/aurora-glass/north-ten-fresh.scene.json
rve render examples/aurora-glass/north-ten-fresh.scene.json --backend gpu --no-frame-cache --output artifacts/aurora-ten-fresh.mp4
```

Executed evidence
records both full GPU exports and independent decoding of all 600 frames on an
earlier pinned release build. Selected CPU/Metal PNG differences were at most
two raw RGBA8 codes with identical alpha. Out-of-range parameter and missing
backdrop controls were exercised. The examples remain silent and do not supply
an audio-envelope grammar, arbitrary responsive text fitting, universal GPU
parity, perceptual quality or human visual approval.

An [RMS-driven light variant](rms-synth.scene.json) uses an original continuous
synthetic stereo track. Its numeric controls and ten-second export
cover selected frames and retain the limitations of the audio and visual checks.
