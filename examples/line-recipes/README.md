# Reusable line-study source and packs

`presets/recipes/line-study-v1.json` is one Compiler1 definition. Ridge and
Current provide distinct original named SVG geometry, text, themes, title-entry
frames and canvas sizes (640×360 and 720×480). Both request 300 frames at 30 fps.
Without an overlay, the shared definition keeps its vector reveal keys fixed at
frames 10 and 150; the title-entry event is request-controlled. The optional
[timing overlay](../../docs/STYLE_RECIPES.md) binds reveal keys to request events;
the `*-timed` packs demonstrate two distinct durations and draw windows. The
`ridge-retimed` scene changes the original timed reveal from frames 15–95 to
35–105 through the explicit recompose flow. Asset
paths must refer to an SVG with the expected `trace` path ID. Output scenes use the current schema, are standalone editable documents and do not require a model at render time.

The line art and wording are original; the unmodified Noto Sans font is supplied
with its OFL notice. Layout is authored for these two packs, not a general
responsive or text-fitting guarantee. The compiler emits text-review diagnostics.
This study does not establish a complete line-art grammar, reference equivalence,
audio synchronization, encoded perceptual quality or human review.

Compile to a new filename in this directory, then render:

```sh
rve styles compile presets/recipes/line-study-v1.json examples/line-recipes/ridge.request.json --output examples/line-recipes/fresh.scene.json
rve vector-cues examples/line-recipes/fresh.scene.json --layer r.ridge.drawing --sample-rate 48000
rve preview examples/line-recipes/fresh.scene.json --frame 180 --backend gpu --no-cache --output artifacts/fresh-line.png
```

`vector-cues` reports mathematical endpoint crossings; it does not make sound or
prove visible-pixel timing. Curve length is flattened at the renderer's static
transform-dependent tolerance. The separate [vector contract](../../docs/VECTOR.md)
documents this restriction and the independent timing fixture.

## Recorded checks

At source commit `10bee02`, a pinned release CLI compiled both requests into
fresh paths; each result matched the then-checked-in Scene10 file byte for byte. The
compiler emitted text-review diagnostics. On Apple M4/Metal, CPU and GPU PNGs
were compared at frames 0, 50, 86, 150 and 299 of each scene. Alpha matched in
all ten pairs; maximum stored RGBA8 differences were 5 codes for Ridge and 2 for
Current. These selected-frame metrics do not establish full-motion perceptual
parity. The assistant technically inspected each frame-180 preview; no external
person reviewed the scenes or videos.

The command reported Ridge endpoint crossings at frames 86, 113 and 150, and
Current at 82 and 150. These are mathematical local-reveal positions only, not
actual sound cues or a guarantee that a specific pixel appears at those frames.
The independent line and curved audio-indicator studies remain separate evidence.

Both silent AV1 MP4s used speed 10, quantizer 120, two threads and disabled frame
cache. Each submitted, rendered and encoded all 300 frames, with 300 Metal
readbacks. AVFoundation independently decoded all 600 total frames, checked
every 30 fps PTS and each actual ten-second container endpoint. All 600
individual decoded sample durations were invalid/unknown. Single-run wall times
were 5.59 and 6.99 seconds, with maximum RSS 93,913,088 and 107,397,120 bytes,
respectively; these are not general performance or encoded-quality claims.
Source commit, pinned binaries/hashes, compilation receipts, cue reports, stills,
comparison reports, videos and decoder records are under
`artifacts/line-recipes-study/` on the selected work volume.

## Derived audible endpoint cues

The additional [Ridge audio variant](ridge-audio.scene.json) reuses the original
geometry and derives three original stereo cue tracks from its actual
`vector-cues` crossings (frames 86, 113 and 150). Independent dense source-curve
length estimates corroborate these selected frames. A pinned older release
exported a full 300-frame video and separate ten-second WAV; all presentation
timestamps and all 960,000 PCM values were checked, including explicit visual
cue-indicator boundaries. Evidence and reproduction
record the source scope and limitations. These mathematical crossings and cue
annotations do not certify the first visible stroke pixel, muxed playback,
listening quality or human visual acceptance.
