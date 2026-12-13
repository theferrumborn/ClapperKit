# Morph Mark

An independently authored two-contour ring morphs into a rounded kite and back.
The outer and inner contours each retain four cubic segments, so the hole stays
open throughout the transition. The same Compiler1 recipe accepts two original
text/theme/scale packs. Both use a 480×270 canvas, 30 FPS and 48 frames.

The vector morph's keys are fixed at frames 0, 23 and 47. Request event
`phase_peak` controls the separate horizontal phase rule only; it does not
retime the morph. `mark_scale` is bounded to 0.6–1.1 and uses the mark's local
origin, so this is a fixed-layout preparation rather than automatic fitting or
a general shape-correspondence system. Replacement `ring`/`kite` paths must
retain compatible contour and command topology. The unused `triangle` path is
an explicitly incompatible admission control.

For a fresh output beside the requests, preserving relative asset paths:

```sh
./rve styles compile presets/recipes/morph-mark-v1.json examples/morph-mark/tide.request.json --output examples/morph-mark/tide.scene.json
./rve preview examples/morph-mark/tide.scene.json --frame 12 --backend gpu --no-cache --output artifacts/new-morph-tide-12.png
./rve render examples/morph-mark/tide.scene.json --backend gpu --no-frame-cache --output artifacts/new-morph-tide.mp4
```

`ember.request.json` uses the same source definition with a second color theme,
wording, scale and phase-rule event. The geometry, text and creative direction
were authored for this project; they are not redistributed reference artwork
or copied prompts. Noto Sans is retained with its OFL in `assets/fonts`.

The project integration test compiles both packs and checks actual CPU pixels:
frames 0 and 47 equal a fixed source-path control at their respective times;
frame 23 equals a fixed target-path control; frame 12 differs from both controls
and repeats exactly. It also checks a pixel inside the preserved hole,
incompatible target-topology rejection and a missing-event error. The focused
test passed on 2026-11-01.

Six selected CPU/Apple M4 Metal PNG pairs cover frames 0, 12 and 23 of both
packs. The maximum stored RGBA8 channel differences were 5 codes for Tide and
4 for Ember; alpha matched in all six pairs. One generated still received a
technical AI inspection for visible text/layout. These are selected-frame
functional checks, not a full perceptual benchmark, cross-device parity proof,
encoded-quality assessment or independent human approval.

The pinned debug CLI SHA-256 was
`3ee301d2fcccc973180f6211117018e79f9a3730c0f99904c11dcdad2cef8326`.
It came from a shared working tree, not a clean source/build attestation.
Generated scenes, stills, comparison reports and the pinned binary are retained
under `artifacts/morph-mark-v1/` on the selected work volume.

Both silent Metal/AV1 exports completed with the frame cache disabled and 48
fresh rasterizations, readbacks and encoded frames per pack. The independent
macOS AVFoundation verifier decoded all 96 frames, checked exact PTS 0/30–47/30
and an actual 48/30-second container duration for each movie, and observed
nonblack varying content. All 96 individual decoded sample durations were
invalid/null. This verifies sequence decoding and timestamps, not encoded
perceptual quality, playback smoothness or human acceptance. Inputs and
generated scenes with their assets are preserved in the artifact's `project`
subdirectory; no generated scene is required in this source directory.
