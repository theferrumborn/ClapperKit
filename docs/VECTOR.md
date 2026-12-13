# Vector scenes, strokes, reveal and morph

Scene v4 adds `{"type":"vector","shape":...}` to layers and masks. It uses the existing Rust geometry, scene, renderer, asset snapshots, cache, CLI and MCP operations. V1–v3 reject the new content variant; their published schemas remain frozen. V4 schema is [published](../schema/scene-v4.schema.json). Explicit migration changes only the version and preserves the original file and relative asset root.

`VectorShape` contains a `source`, `fill` (default true), optional `stroke`, optional `reveal` and optional `morph`. At least fill or stroke is required. Fill and stroke use the same enclosing layer paint/gradient. Stroke is drawn over fill in the same content coverage pass; independent stroke colors are not part of v4. Reveal clips only stroke; fill still covers the complete morphed path.

```json
{
  "type": "vector",
  "shape": {
    "source": {
      "type": "inline",
      "path": {
        "fill_rule": "non_zero",
        "commands": [
          {"type":"move","to":[20,80]},
          {"type":"cubic","control1":[60,0],"control2":[160,0],"to":[200,80]}
        ]
      }
    },
    "fill": false,
    "stroke": {"width":8,"line_cap":"round","line_join":"round","dash_array":[28,12],"dash_offset":-8},
    "reveal": {"keyframes":[
      {"frame":0,"range":{"start":0,"end":0}},
      {"frame":59,"range":{"start":0,"end":1}}
    ]}
  }
}
```

Commands are `move`, `line`, `cubic` and `close {}`. Each contour begins with Move. Close ends that contour; further drawing requires another Move. Multiple contours remain separate and may form holes or intersect themselves. Fill rules are `non_zero` (default) and `even_odd`; open contours close implicitly for fill, while open stroke ends retain their caps. Coordinate, command and work budgets apply before backend geometry is allocated.

Stroke supports positive width, `butt`/`round`/`square` caps, `miter`/`round`/`bevel` joins, miter limit, positive finite dash entries and finite dash offset. Odd dash arrays repeat twice. Dash phase resets at each contour and is measured on the original path before reveal clipping. A visible closed seam is joined instead of acquiring two caps. Zero-length point strokes with round/square caps produce an unsupported-geometry error.

Reveal ranges are ordered normalized `[start,end]` arc intervals in `[0,1]`. Arc length is a bounded chord approximation, not exact analytic length. Keyframes strictly increase, stay within the content clock duration and may use the engine's validated easings. Easing overshoot is clamped before reveal/morph interpolation. Exact endpoint states hold before/after the keys. Editing a future segment does not invalidate an earlier frame whose evaluated geometry is unchanged.

Morph is `{"target":VectorSource,"keyframes":[{"frame":0,"progress":0},{"frame":59,"progress":1}]}`. Source and target must have identical command kinds/count, contour topology and fill rule. Correspondence is explicit; the engine does not invent point matching, resample incompatible paths or perform arbitrary SVG morphing. Source/target bytes and topology are checked at project admission even if the first progress value is zero. Progress endpoints clone exact source coordinates; intermediate states evaluate independently of seek history.

Ordinary vector content uses `Layer::vector_frame`: explicit timeline mapping if present, otherwise `global_frame - start_frame`. This v4 rule does not change legacy transform/particle clocks. Vector masks keep the global scene clock, consistent with other mask content. Layer visibility windows still gate evaluation.

## Named SVG geometry

Use `{"type":"svg_path","asset":"declared-svg-id","path_id":"unique-path-id"}` as source or target. The named element must be an actual renderable `<path>`, with a unique ID of 1–128 ASCII letters/digits/dot/underscore/hyphen. The existing bytes-only XML/usvg admission is shared with static SVG rendering: DTDs, scripts, animation elements, CSS, text, images, external resource resolution and unsupported effects stay disabled. Selected/ancestor clipping is rejected because the returned path cannot represent it. Paths inside definitions/clip resources and non-renderable paths are rejected.

Import bakes root viewBox and ancestor/path transforms into viewport coordinates once. Relative, quadratic and arc SVG commands normalize to the canonical line/cubic format; quadratics use exact degree elevation. Close and inherited fill-rule semantics survive. Original SVG paint, opacity and stroke appearance are deliberately excluded from geometry import: the scene supplies paint, layer opacity and stroke styling. This is a geometry contract, not source-appearance preservation. The [original study](../examples/vector-study/assets/original-paths.svg) is independently authored and uses no reference-repository assets.

## Rasterization and limits

Both backends consume the same output-scale flattened geometry. Curve-to-chord tolerance is conservatively adapted to at most 0.01 output pixel using a bound on affine scale. Stroke outline tolerance follows that scale. Numerical f32 conversion and backend rasterization can still differ.

CPU computes winding/parity polygon area through edge intersections, disjoint trapezoids and per-pixel clipping. Metal submits vector contours/fill rules to Vello for actual GPU rasterization; it does not upload CPU coverage or complete frames. Fill, tint/gradient, ordered effects, global mask and layer opacity follow the existing linear-premultiplied pipeline.

Default source limits include 16,384 commands/path, 131,072 aggregate resolved commands/scene, 262,144 flattened segments, depth 24, 64 dash entries, 65,536 dash fragments, 524,288 expanded vertices and 2,097,152 geometry work steps. Rendering additionally caps 65,536 device vertices/content, 67,108,864 CPU scan-conversion work steps and 262,144 scan events. Complex but finite geometry can return a resource error. These are work/memory controls, not video-duration limits.

Input validation retains at most 32 MiB of deduplicated resolved paths. Renderer vector cache retains at most 32 MiB/256 entries and one prepared instant per key; long timelines do not accumulate every frame. These budgets are separate from scene/asset snapshots and frame/effect buffers, and do not claim total RSS is 32 MiB. Frame cache identity includes evaluated reveal/morph values, source/target bytes, paint, transform, backend/device and implementation fingerprint.

## Reproduction and evidence

```sh
./cargo test -p rve-scene -p rve-graphics -p rve-project
./cargo test -p rve-render --features gpu vector_tests -- --nocapture
./cargo test -p rve-cli --test commands vector_v4
./cargo build --release --locked -p rve-cli --features gpu
rve preview examples/vector-study/scene.json --frame 89 --backend gpu --output artifacts/vector-89.png
rve render examples/vector-study/scene.json --backend gpu --output artifacts/vector-example.mp4 --speed 10 --quantizer 120 --threads 2
```

Tests include analytic holes, winding/parity, caps, exact cubic pixel area, a self-intersecting bow-tie, open contour closure, dash/reveal clipping, morph endpoints, reverse/global-mask clocks, random seeks, work rejection, source immutability and cache invalidation. Actual Apple M4 Metal comparisons cover fractional transforms, curved paths, caps/joins, odd dashes and effects/masks. Independent review also used an oversampled point-winding oracle on twelve deterministic polygons. AI technical review and numerical comparisons do not constitute external human visual review. Final run counts, sample hashes and exported-video evidence are recorded separately in the acceptance/progress/benchmark records.

## Reveal endpoint timing and audio-clock positions

At source commit `9fefc26`, `VectorPath::compile_with_landmarks` added an
opt-in bounded query for authored Line, Cubic and Close endpoints. It uses the
same flattened path and cumulative arc length as the existing compiler, excludes
gaps between subpaths, includes actual closing edges, and returns no fraction
for a zero-length path. Normal rendering does not retain landmark metadata.
Cubic distances are approximations at the caller's tolerance.

`rve_scene::vector::linear_reveal_landmark_frames` locates the first integer
content-clock frame, within the two-key interval, at which a simple linear
0-to-1 forward reveal reaches each command endpoint. It rejects SVG references
until resolved, morphs, zero-length paths, non-linear easing and other track forms;
it bounds binary-search work. It does not map nested or remapped clocks. It
reports a mathematical reveal crossing, not guaranteed pixel visibility:
stroke caps, dashes, masks, transforms, opacity, clipping and temporal exposure
can change what is seen.

The optional `--scan-easing` mode additionally supports valid eased two-key
forward reveals. It scans integer frames in the keyed interval in order, so
the first crossing is retained even for a curve that overshoots or recedes.
The scan has an explicit work budget and can reject long or complex requests;
the original linear mode remains the default. This is still mathematical
path timing, not an assertion of visible pixels or audible synchronization.

`rve vector-cues SCENE --layer ID --sample-rate 48000` exposes this for a root
vector layer with no timeline remapping, geometry modifier or rig attachment.
Inline and named SVG paths use the renderer's bounded captured input resolver.
For cubic curves it uses the same flattening limits as the renderer for the
static transform; curves with animation, motion path, depth, audio driver or a
scene camera are rejected because their effective tolerance may vary. Line-only
queries retain their earlier behavior. Each reported frame must be inside the
layer's declared visibility window. Sample indices use the existing exact
rational frame clock rounded down; the command creates no audio and does not
assert that a cue exists or plays. No scene or tool schema was widened.

The independently authored fixture generator
creates two segments of lengths 120 and 160, a reveal from frame 10 through 110,
and manually specified clicks/indicators at frames 53 and 110. The CLI returned
those frames and 48 kHz sample positions 84884 and 176176; the authored spec and
source PCM were generated separately from the endpoint query. A 640×360 Metal
AV1 export at 30000/1001 fps rendered and encoded all 150 frames and wrote a
separate WAV. AVFoundation independently checked all 150 PTS and frame centers;
Symphonia checked all 240,240 WAV samples and both cues. Onsets were -0.8 and
0 samples from decoded video PTS; the terminal difference was zero. A wrong
indicator schedule failed at frame 53. The indicator is an independent central
flash: decoding its center does not inspect every pixel of the actual drawn line.
Frame 53 CPU/Metal alpha was identical and maximum RGBA8 code difference was 1;
the assistant inspected that still technically, without human review. The
single export took 1.92 seconds wall time and 81,248,256-byte peak RSS; it is not
a general performance measurement. Audio/video are separate, and simultaneous
playback, visual identity and complete line-art style acceptance remain open.

Eleven core vector tests, six scene vector tests, twelve CLI integration tests,
44 GPU-feature vector-related renderer tests and strict relevant Clippy checks
passed at their respective scopes. The run's pinned binaries, hashes, source,
scene, numeric records, PNGs, MP4, WAV and independent reports are under
`artifacts/line-cue-study/` on the selected work volume. Reproduce with fresh paths:

```sh
./cargo build --release --locked --offline -p rve-cli --features gpu --bin rve --example create_line_cue_project
.target/release/examples/create_line_cue_project ./artifacts/new-line-cue-project
rve vector-cues ./artifacts/new-line-cue-project/scene.json --layer trace --sample-rate 48000
rve render ./artifacts/new-line-cue-project/scene.json --output ./artifacts/new-line-cue-video.mp4 --audio-output ./artifacts/new-line-cue-audio.wav --sync-manifest ./artifacts/new-line-cue-sync.json --backend gpu --no-frame-cache --speed 10 --quantizer 120 --threads 2
rve-verify-media ./artifacts/new-line-cue-video.mp4 --expected-frames 150 --width 640 --height 360 --fps-num 30000 --fps-den 1001 --flash-frame 53 --flash-frame 110 --sample-frame 0 --sample-frame 52 --sample-frame 53 --sample-frame 54 --sample-frame 109 --sample-frame 110 --sample-frame 111 --sample-frame 149 > ./artifacts/new-line-cue-video.verify.json
rve-verify-sync ./artifacts/new-line-cue-audio.wav ./artifacts/new-line-cue-video.verify.json --scene ./artifacts/new-line-cue-project/scene.json --long-spec ./artifacts/new-line-cue-project/spec.json
```

Build the separate verifiers using [the hour sync study](HOUR_AV_SYNC.md).

### Static named-SVG curve evidence

At source commit `5d03d69`, the generator's optional `--curve` variant created an
original named SVG containing a cubic followed by an 80-unit line. Independent
65,536-step Simpson integration of the analytic cubic derivative measured
179.9918378704 local units; the renderer's flattened path measured
179.9892239705, a 0.0026139-unit difference at the reported tolerance. The
independent continuous crossing was frame 79.2298, and both methods selected
integer frame 80; the final endpoint was frame 110. Their floor-mapped 48 kHz
positions were 128128 and 176176. This single example is not a general numeric
error bound for all curves. Default generator scene, spec and WAV were
byte-identical to the previous line fixture.

A GPU-enabled **debug** CLI rendered and encoded all 150 frames at 640×360 /
30000/1001 fps, with a separate WAV and manifest. AVFoundation checked all frame
PTS and center indicators, while Symphonia checked all 240,240 WAV samples and
both manual cue starts. Both audio/video onset offsets and the terminal offset
were zero samples. All 150 individual decoded video durations were invalid or
unknown. A negative indicator schedule failed at frame 80. Selected CPU/Metal
PNG pairs at frames 79, 80 and 110 had identical alpha and maximum RGBA8 code
difference 1. The assistant technically inspected frame 80; no external human
review occurred. These indicators do not independently verify the entire drawn
curve or simultaneous playback. The debug export took 128.79 seconds and
98,156,544 bytes peak RSS; it is not a release performance measurement.

The complete generated scene/SVG, numeric oracle, binaries and hashes, stills,
video/WAV and verifier records are in `artifacts/curve-cue-study/` on the selected work volume.
Use the generator command above with `--curve` to create a fresh curve fixture;
its expected cue frames are in its generated spec. CLI tests additionally check
named SVG/inline equivalence, nonuniform-scale tolerance, missing path rejection
and dynamic-transform rejection. No scene or MCP schema changed.
