# Liquid Study recipe packs

[Liquid Study v1](../../presets/recipes/liquid-study-v1.json) is a declarative
Compiler1 definition for animated smooth-union geometry, editorial text and a
flat theme color. `tidal.request.json` and `ember.request.json` reuse that same
definition with different instance IDs, title/eyebrow, colors and 640×360 versus
720×480 canvases. The checked-in current-schema documents are standalone and
editable. The accompanying Noto Sans font is covered by `assets/OFL.txt`; see
[font provenance](../../assets/fonts/README.md).

The five blob paths and their frame 0/95/160/299 motion are literal source data,
not request-controlled audio timing or automatically fitted layout. The recipe
scales its field with canvas height; it has not been established for arbitrary
aspect ratios, long text, different frame rates, or durations shorter than its
last key. Only the solid field color is theme-bound; these outputs are not the
gradient scenes in [liquid-study](../liquid-study/README.md). This recipe is a
bounded functional subset, not the completed Liquid Motion style or a reference
reproduction.

## Recorded checks

Each request was compiled twice by the pinned application-only release binary
from source `8ae3bb7`; each repeated scene was byte-identical and the receipts
matched. The resulting liquid content was identical across packs, while the
canvas, field color and title differed. The pinned binaries, reports and SHA-256 hashes of the definition, requests,
scenes and font are recorded in `artifacts/liquid-recipe-study/` on the selected work volume.

Both GPU videos fully decoded all 300 frames, with exact PTS 0/30–299/30 and
10-second container duration; the decoder did not supply 600 individual sample
durations. The six selected CPU/Metal PNG pairs at frames 0, 110 and 230 have a
maximum stored RGBA channel difference of 5. The video checks establish decode
and timing, not whole-sequence visual fidelity. Codex inspected one selected
PNG; **external human review has not occurred**. Reusable geometric/timing
controls, encoded perceptual quality, broader motion/style coverage and human
acceptance remain open.

```sh
rve styles compile presets/recipes/liquid-study-v1.json examples/liquid-recipes/tidal.request.json --output examples/liquid-recipes/fresh.scene.json
rve render examples/liquid-recipes/fresh.scene.json --output /path/on/the selected work volume/fresh.mp4 --backend gpu --no-frame-cache
```

Compilation publishes exclusively; use fresh output names. The actual study
captured separate `tidal` and `ember` scenes and videos.

## Event-controlled group motion, revision 2

[Liquid Study v2](../../presets/recipes/liquid-study-v2.json) preserves the v1
input format and adds an event-bound whole-field rotation track. The request
provides `tilt_start`, `tilt_peak` and `tilt_return` frame events and a bounded
`tilt_degrees` parameter. The `tidal-event` request uses 30/100/200 and 16°;
`tidal-retimed` uses 90/160/260 and the same angle; `ember-event` uses
55/150/265 and −14°. These events affect the entire liquid layer. The five
blobs' internal motion remains fixed at frames 0/95/160/299, so this does not
provide per-blob, audio-derived or arbitrary-duration timing control.

The captured explicit `styles recompose` flow transformed the original tidal
scene using the trusted prior definition, request and report. Its result was
byte-identical to an independent compilation, with an identical receipt. A
modified background was rejected without publication; an event collision was
also rejected without publication. These checks do not authenticate the input
supplier, attest external asset bytes, lock the source or atomically replace it.
At frame 75, the original and retimed GPU PNGs differ in 2,841 stored RGBA
pixels, verifying that changing the events changes rendered output.

All three silent 300-frame videos independently decoded 900 frames total with
exact expected PTS and ten-second container durations; all 900 individual OS
decoded sample durations were unavailable. Six CPU/Metal PNG pairs at frames
75 and 150 have maximum stored channel error 5. These selected-frame checks do
not prove whole-sequence visual equivalence, perceptual quality or human review.
Binaries, reports, input/output hashes and negative checks are in
`artifacts/liquid-event-study/`; the application binary is pinned to source
`8ae3bb7` and the independently supplied v2 inputs are hashed separately.

```sh
rve styles compile presets/recipes/liquid-study-v2.json examples/liquid-recipes/tidal-event.request.json --output examples/liquid-recipes/fresh-event.scene.json > /path/on/the selected work volume/fresh-event-report.json
rve styles recompose presets/recipes/liquid-study-v2.json examples/liquid-recipes/tidal-event.request.json /path/on/the selected work volume/fresh-event-report.json examples/liquid-recipes/fresh-event.scene.json presets/recipes/liquid-study-v2.json examples/liquid-recipes/tidal-retimed.request.json --output examples/liquid-recipes/fresh-retimed.scene.json
```

Use fresh filenames: both outputs are published exclusively. Full style grammar,
per-blob timing, reference equivalence and external human approval remain open.

## Event-controlled blob timing

The separate [liquid timing overlay](../../presets/recipes/liquid-study-timing-v1.json)
binds all animated blob tracks in the `flow` layer to common request events. The
`tidal-blob-timed` and `tidal-blob-retimed` 200-frame packs use the same v1
recipe and overlay with schedules 0/55/100/150 and 0/75/125/180. Their individual
track values and easing remain authored data; v1 uses one shared schedule per
selected layer. The v2 contract below supports separate blob-property schedules. The checked-in outputs use the current scene schema.

The explicit timed recompose matched an independent compilation byte-for-byte
and retained the same receipt/source hash. At frame 70, the two GPU results
changed 1,137 stored pixels. Two 200-frame videos fully decoded with exact PTS;
four selected CPU/Metal pairs had maximum stored channel difference 5. This is
not whole-sequence visual quality, audio alignment or external human approval.
The [timing contract and reproduction commands](../../docs/STYLE_RECIPES.md#separately-versioned-liquid-timing-overlay)
and `artifacts/liquid-blob-timing-study/` preserve the details and limits.

## Independent blob-property timing

The [v2 liquid timing overlay](../../presets/recipes/liquid-study-independent-timing-v2.json)
selects blob 0's X track and blob 2's Y track separately. The two request packs
supply different event schedules for each track, retaining all other tracks and
the same authored values/easing. Selection uses the blob's positional index in
the source definition; it is not a persistent blob ID.

The retimed result was prepared from the original captured report and scene,
then matched an independent direct compilation byte-for-byte and by receipt and
source hash. The two 300-frame videos fully decoded with exact PTS; a selected
frame changed 1,814 stored pixels, and four CPU/Metal PNG pairs had maximum
channel difference 5. Individual decoded sample durations and external human
review remain unavailable. See the [contract](../../docs/STYLE_RECIPES.md#liquid-timing-v2-individual-blob-tracks)
and `artifacts/liquid-independent-study/` for evidence and limits.

```sh
rve styles compile presets/recipes/liquid-study-v1.json examples/liquid-recipes/tidal-independent.request.json --liquid-timing presets/recipes/liquid-study-independent-timing-v2.json --output examples/liquid-recipes/fresh-independent.scene.json
```

## Combined vector and liquid timing

[Liquid and Line Study](../../presets/recipes/liquid-line-study-v1.json) adds a
vector underline to the liquid scene. The `tidal-combined` and
`tidal-combined-retimed` requests use 200-frame timelines. One vector overlay
controls the reveal and one liquid v1 overlay controls blob key times; either
alone leaves the other track beyond the duration, while the combined compile
succeeds. Liquid v2 is also accepted by the combined interface.

The original Scene10 outputs were created with a release binary pinned to
source `1071d39`. Their recomposition matched an independent direct compile in bytes,
receipt and source hash. Both 200-frame videos fully decoded with exact PTS;
four selected CPU/Metal comparisons had maximum stored channel error 5. A
selected frame differed by 1,424 pixels between event schedules. These are not
whole-sequence perceptual or external human-review evidence. Full reports and
hashes are in `artifacts/combined-timing-study/`.

```sh
rve styles compile presets/recipes/liquid-line-study-v1.json examples/liquid-recipes/tidal-combined.request.json --timing presets/recipes/liquid-line-vector-timing-v1.json --liquid-timing presets/recipes/liquid-study-timing-v1.json --output examples/liquid-recipes/fresh-combined.scene.json
```
