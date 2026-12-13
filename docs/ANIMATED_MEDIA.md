# Native animated media

A current-version scene can use an animated source as the content of a normal
`video_clip` layer. Its layer transform, mask, placement, compositing and
source range use the existing clip pipeline. The project captures the source
bytes when it opens. Reopening captures a changed source. A saved scene keeps
a project-relative reference to its editable source.

## CLI authoring

Build the CLI on the project disk. Select `gif-decode` for GIF input and
`gpu` for the Metal preview path.

```sh
cargo build --locked --offline --release -p rve-cli --features gif-decode,gpu
rve media pack-png-sequence --fps 30000/1001 \
  --frame shot/first.png --frame shot/second.png --output shot/take.rvepng
rve media scene shot/take.rvepng --output shot/take.scene.json
rve media scene shot/visit.gif --output shot/visit.scene.json
rve media scene shot/map.lottie.json --output shot/map.scene.json
rve preview shot/take.scene.json --frame 1 --output shot/preview.png
rve render shot/map.scene.json --output shot/map.mp4
```

The scene and asset output commands create new files. Put source files inside
the new scene's directory tree. A generated layer uses the source dimensions,
intrinsic frame rate and full duration. Where needed the output canvas gains
one pixel on the right or bottom to satisfy the scene's even-size requirement.
The extra area is transparent. The scene can subsequently use another output
rate. Keep the layer's `source_fps` at the intrinsic rate and use
`source_start_frame` and `source_frames` to trim in source frames. Existing
clip clocks control playback speed. These sources carry image data only.

## Source formats

| Input | Clock and pixels | Supported scope |
| --- | --- | --- |
| `.gif` | Integer centiseconds represented as a 100/1 source clock | One pass through the GIF. A positive delay keeps its exact duration. Zero delay occupies one centisecond. The compositor handles local and global palettes, offsets, transparency, interlacing and previous/background disposal. Repetition is an authoring decision. |
| `.rvepng` | One PNG per tick of the stored rational frame rate | The order of the repeated CLI arguments is the source order. Every frame uses the same dimensions and passes the native PNG admission policy. The archive contains the individual PNG bytes. |
| `.lottie.json` | Whole-frame layer in/out and animation keys, checked source frame rate | The native vector compiler admits solid layers, filled rectangles, ellipses and static cubic paths, supported transforms, static pivots and hold or linear keys. The vector composition is sampled on the CPU at its intrinsic canvas size before the outer layer uses the selected renderer. |

The Lottie compiler emits the current scene version. A Lottie feature outside the supported input grammar produces a diagnostic.
Examples include external images and fonts, scripting and expressions,
precompositions, animated path geometry, 3D layers, path effects and arbitrary
easing handles. Repeated scaling of a sampled clip depends on the intrinsic
source resolution. Use native scene vector layers for resolution-independent
editing. Default input limits include 32 MiB per asset and 128 MiB of total
encoded assets. A PNG sequence retains an index and the encoded bytes.
Opening verifies the frames, and playback decodes the requested frame against
the shared frame and decoder working-memory budgets. GIF also uses a bound
on composited frames. Lottie admits
the vector scene and its working surfaces against separate project budgets.
A large vector scene can exceed those budgets before its source file reaches
the encoded-byte limit.

## Acceptance

The original GIF, PNG and Lottie inputs are in
`examples/handoff-visual/animated-media/`. Native opening, rational sampling,
disposal and transparency, immutable capture, and the CLI preview comparisons
have separate acceptance checks. With `gif-decode,clip-decode` enabled, the
project library passed 285 tests with four ignored, and all four
`animated_media_capture` integration tests passed. They check immutable PNG
capture, re-opening after a source change, nested trim and clock checks, shared
memory budgets and legacy suffix dispatch. The release checker ran on CPU
and Metal with 17 sample frames per backend. It compared 12 CPU frames to
reviewed goldens at zero tolerance, then independently decoded 111 frames
from three AV1 exports. Every rational timestamp matched. Run
`dev/check-animated-media --rve rve --gpu --video` with a
release CLI built with `gif-decode,gpu`. Pillow, ffprobe and ffmpeg serve
as development-only inspection tools. Dependency evidence is in
[ANIMATED_MEDIA_DEPENDENCIES.md](ANIMATED_MEDIA_DEPENDENCIES.md).
