# Caption Sequence

`presets/recipes/caption-sequence-v1.json` is one Compiler1 source for three
independently timed portrait captions. Each caption is an isolated group with
an authored entry, settling, exit and exclusive end event. Its group moves in
with a damped spring and fades out; the panel, marker and shaped text share the
same group transform. The Harbor and Orbit requests change all wording,
colors and event schedules while retaining the source. Both are 360×640,
30 FPS and 180 frames.

This adds a bounded sequence recipe, not automatic transcription, lyric/beat
alignment, arbitrary caption-count layout, text fitting or collision detection.
The three text slots are `one`, `two` and `three`; each has four similarly named
events, such as `one_in`, `one_settle`, `one_out` and `one_end`. Events use the
root clock because they drive the outer groups. The child content is static in
each group's local clock. Maintain strictly increasing event times and avoid
overlapping group windows if captions must remain separate. Compiler validation
rejects missing events and invalid track order, but does not infer author intent.

From the workspace root, create a new output beside the request so font paths
resolve:

```sh
rve styles compile presets/recipes/caption-sequence-v1.json examples/caption-sequence/harbor.request.json --output examples/caption-sequence/harbor-fresh.scene.json
rve preview examples/caption-sequence/harbor-fresh.scene.json --frame 67 --output artifacts/caption-fresh.png --backend gpu --no-cache
rve render examples/caption-sequence/harbor-fresh.scene.json --output artifacts/caption-fresh.mp4 --backend gpu --no-frame-cache
```

The compiler reports `text_requires_review`; the authored font size and wrapping
are not proof that arbitrary replacement text fits. The wording and layout are
original. Noto Sans is copied unmodified with its OFL license in `assets/fonts`.

## Verification scope

Six selected transition-frame CPU/Apple M4 Metal PNG pairs (Harbor 6/67/126,
Orbit 4/51/128) had identical alpha and maximum raw RGBA8 channel difference 2.
The tested CLI was copied into `artifacts/caption-sequence-v1/rve`; its SHA256
is `0c1ee7edd25dc5b92dfbadd8c0ae3cc3a3b57865bc33bebd0712ce5f1a484804`.
This is an existing debug executable, not a clean release or proof of equivalence
with every shared-working-tree file. Scenes, PNGs, compiler output, comparisons
and binary hashes remain in that artifact directory. One transition PNG received
technical AI inspection only; human review remains open.

The current-source `caption_sequence` project integration test passed. It
compiles both requests, checks all three root windows, renders each entry,
settled frame and exclusive endpoint, verifies blank entry/end frames and
repeat output, and rejects a missing event and reversed track order. It does
not scan every pixel of every motion frame for layout or text readability.

Both silent Metal/AV1 movies fully decoded through the separately pinned macOS
AVFoundation verifier: 180 frames each, exact PTS 0/30–179/30 and container
duration 180/30. All 360 individual decoded sample durations were invalid or
unavailable. Harbor disabled the frame cache and rendered all 180 frames;
Orbit used the ordinary cache and recorded 93 hits/87 misses, with 87 actual
renders. Both encoded all 180 frames afresh. The modes and event schedules
differ, and the unoptimized debug encoder ran alongside development work, so
these runs are not a speed comparison or high-resolution performance claim.
Movies, render counters, full decode reports and output hashes are retained in
`artifacts/caption-sequence-v1/`. Full-motion readability, encoded perceptual
quality, realistic audio integration and external human review remain open.
# Variable-count caption preparation

`rve styles captions windows.layout.json --output recipe.json` prepares a normal
Compiler1 definition with one to sixteen independently timed caption windows.
Each entry supplies a unique `role`, a content `slot`, and four distinct event
names: start, settle, out and end. The compilation request supplies the actual
UTF-8 text, strictly ordered frame events, canvas, font and theme. The earlier
fixed three-caption recipe remains available.

The layout specifies a panel's x/y/width/height, text padding, font size, corner
radius and linear entrance/exit distances. Values use fractions of their canvas
axis; font size and radius use canvas width. The preparer bounds the full linear
panel-motion envelope inside the unit canvas and rejects empty/oversized lists,
duplicate roles, invalid names, and invalid or nonfinite dimensions. Missing
text/events or reversed timing fail during ordinary compilation. Overlapping
windows are allowed and retain input painter order.

From this directory, with a freshly named output:

```sh
../../rve styles captions windows.layout.json --output windows.recipe.json
../../rve styles compile windows.recipe.json windows.request.json --output windows.scene.json
../../rve preview windows.scene.json --backend cpu --frame 36 --no-cache --output windows.png
```

The four-window example uses the existing licensed Noto Sans fixture. Font and
asset paths resolve beside the compiled scene, so copy `assets/` if publishing
the scene in another directory. Preparation and compilation publish exclusively
and reject reserved engine destinations. No source is overwritten.

The panel envelope is geometric. Text wrapping and line height can exceed the
panel, particularly with long content or a different aspect ratio; run the
existing `text-fit --layout-box` measurement and inspect representative final
frames. This helper does not infer lyric timing, transcribe audio, reflow text,
enforce text safe areas, or establish complete caption-style/human acceptance.
The focused tests check four independently timed windows, one-window operation,
invalid input, raster panel bounds for this fixture, and the real CLI prepare,
compile and preview chain.

## Fit all caption boxes before publication

`fit-text-boxes` fits one to sixteen distinct static text layers into explicit
owner-local rectangles and publishes one new scene after every fit succeeds.
The version-1 `windows.fit.json` targets all four caption definitions in this
640×360 example. Its boxes are the panel interior after padding; the parent
composition retains its linear entrance/exit animation.

```sh
../../rve migrate windows.scene.json --target-version 20 --output windows.exact.scene.json
../../rve fit-text-boxes windows.exact.scene.json --edits windows.fit.json --output windows.fitted.scene.json
../../rve preview windows.fitted.scene.json --backend cpu --frame 36 --no-cache --output windows.fitted.png
```

The edit file supplies `composition` (null for root), `layer_id`, `rectangle`
as x/y/width/height, `min_size`, `max_size`, `steps`, and two `alignment` values
(`start`, `center`, `end`). Font sizes are searched over the bounded discrete
candidate set. The entire shaped layout and glyph bitmap bounds must fit;
blank lines and glyph overhangs are included. A failed late edit, duplicate
target, existing destination or unsupported version publishes no new scene.
The original scene stays intact. Output remains beside the input so captured
font and asset paths retain their meaning.

Boxes use pixels in their owning canvas, so recompute them after a canvas or
panel-layout change. Generic batches bound local static text only; caller
transforms need their own envelope proof. For the linear caption-window layout,
the existing panel-envelope validation combines with the padded local box.
The regression renders every frame in two aspect ratios with long multiline
content and checks actual CPU ink within the moving padded box. It also checks
failed-batch atomicity. This does not certify arbitrary spring/rotation/effect
motion, optical readability, full-sequence GPU equivalence or human approval.
Recipe-owned scenes must be detached before manual fitting; ordinary
`styles compile` output is already standalone. Recompile and fit again after
changing content, rather than treating fitted output as a managed recipe.
The explicit Scene20 migration preserves the captured legacy numeric values
while enabling exact-decimal JSON readback. A legacy scene whose fitted values
change during serialization is safely rejected rather than silently rounded.

## Bind explicitly authored audio word cues

`styles caption-cues` maps root `audio.word_cues` metadata to caption text and
the four layout event names. `windows.audio-cues.request.json` is an editable
fractional-30-fps timing fixture with a 48 kHz audio clock and no source tracks
(it exports silence). Its four manual cue labels are metadata, not recognized
speech. Attach actual source tracks and author their cue labels for a real clip.

When `apply-track-cues` has mapped source cues into a scene, pass that scene to
`styles caption-cues` with `--audio-scene mapped.scene.json`. The scene and
request must resolve to the same project directory and have equivalent frame
rates, the same frame duration, and identical audio settings, assets and tracks.
The request's existing cues must be a prefix of the scene cues; the command
copies the complete scene cue list without changing those indices. Audio paths
remain relative references and are captured again when the project is opened.
The command rejects mismatches and exclusively creates its output beside the
request; it does not transcribe speech or automatically establish cue accuracy.

`styles caption-srt` accepts an explicitly authored UTF-8 SRT file directly
when preparing a version-2 caption request:

```sh
rve styles caption-srt windows.layout.json windows.srt-request.json --srt windows.srt --cues windows.cues-v2.json --output windows.srt-bound.request.json
```

The included SRT request starts with no cues so the four blocks can be appended
within its four-second timeline. It has no audio tracks and therefore produces
silence; add an authored audio track to synchronize actual speech or music.
The included v2 bindings use two-frame entrance and exit windows. On
2026-11-01 the exact inputs were copied to the selected work volume and the command was run with
an existing debug CLI. The generated sample boundaries matched the SRT times,
and the four reported windows were `[4,23)`, `[28,47)`, `[52,71)` and
`[76,95)`. A repeat failed without changing the output bytes; the temporary
copy was removed. A second fresh copy then passed the `caption-srt`, `captions`
and `compile` authoring commands; the scene retained all four sample intervals,
four layers and 120 frames at 30000/1001 FPS. Repeating each command refused to
overwrite its output. The executable's exact source provenance was not
established, and no preview or video was rendered.
Three additional temporary SRT inputs with overlapping intervals, a malformed
timestamp and invalid UTF-8 were individually rejected without publishing an
output, using the same debug executable and fresh the selected work volume files.
A later release-CLI check
repeated the authoring chain with exact cue/window checks, no-clobber controls,
and CPU previews at four visible and five blank selected frames. It does not
establish text readability, GPU parity or human visual approval.
Each SRT block is one cue, not an inferred word. Existing root cues remain at
their original indices; imported blocks append after them and must not overlap.
Bindings use absolute cue indices in this combined list, including any existing
prefix. The strict SRT parser maps millisecond endpoints to the request's audio
sample clock with integer ceiling; the v2 preparer then checks non-overlapping
pre/post-roll windows and validates the generated request before exclusive
publication. It does not infer speech or make edited asset paths immutable.

```sh
../../rve styles caption-cues windows.layout.json windows.audio-cues.request.json --cues windows.cues.json --output windows.bound.request.json
../../rve styles captions windows.layout.json --output windows.bound.recipe.json
../../rve styles compile windows.bound.recipe.json windows.bound.request.json --output windows.bound.scene.json
```

Each version-1 binding selects an inclusive `first_cue`/`last_cue` range for its
layout role and positive `entrance_frames`/`exit_frames`. Text joins those cue
labels with a space. Ranges follow layout order, remain disjoint, and may skip
unselected cues. All layout roles need a binding. Start and end boundaries use
`ceil(sample * fps_numerator / (sample_rate * fps_denominator))`; the end frame
is exclusive. The first sample in this example maps to frame 1, and its final
sample boundary maps to exclusive frame 120. There is no clamping or clock
accumulation. Short intervals without a positive hold, conflicting shared event
or text slots, bad cue order, out-of-range samples and unknown versions fail
without publishing a request. Existing mapped event/text values are deliberately
replaced; unrelated request fields remain. Publication refuses existing files
and stays beside the source request to preserve relative asset paths.

Version 2 uses the same binding fields but places entrance **before** the first
cue's ceiling frame and exit **after** the final cue's exclusive ceiling frame.
The panel reaches full opacity at the first boundary and begins leaving at the
last boundary. Requested entrance before frame zero, exit beyond the video,
zero-length visible cue spans, or overlapping panel windows are rejected; no
timing is silently clamped. This requires space between adjacent cue ranges.
It does not move the audio or change the authored word timings. If a cue
starts between frame timestamps, the fully opaque hold starts at the next
frame, up to one frame after the audio cue.

Version 3 is an explicit alternative for continuous cue coverage: it floors the
first cue sample to the frame already on screen, and ceilings the final cue
sample. The full-opacity hold therefore begins at or before the cue and ends at
or after it, assuming point-sampled opacity and each displayed frame persists
until the next timestamp. Temporal exposure, parent compositing, occlusion and
actual player synchronization require separate verification.
The entrance may begin one frame earlier than version 2; insufficient preroll
or overlapping windows are rejected. Set `"version":3` in the bindings file
and use `caption-cues` or `caption-srt`; their result reports
`root_audio_sample_floor_start_ceiling_end`. Versions 1 and 2 retain their
existing timing policies. This is authored frame/sample arithmetic, not a
claim about independent audio/video playback or a particular player.

`windows.cues-v3.json` provides the same role bindings as the v2 example with
the v3 policy selected. The portable [audio/caption workflow](../../skills/rve-video-production/references/audio-captions.md)
shows the CLI sequence and separate readability inspection. The example SRT's
second, third, and fourth captions exceed an illustrative 30-per-second scalar
and grapheme threshold; choose thresholds for the actual audience and edit text
or cue durations when needed rather than treating successful compilation as
proof of readability.

This binds declared root sample times to panel animation windows. In version 1,
fade-in means the first visible text pixel may occur later; glyph shaping, audio playback,
ASR, beat inference, nested audio clocks and listening/visual quality are outside
this helper. Compile and fit the resulting text boxes for the selected content.
