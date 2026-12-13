# Portrait Brief — reusable source and two content packs

`presets/recipes/portrait-brief-v1.json` is one declarative Compiler1 definition.
It expands a title, subtitle, footer and a finite collection of positioned text
cards; card IDs, positions and labels come from request data. The Harbor pack
contains three cards and the Orbit pack four, with different words, themes,
seeds and entry timing. Both request 360×640, 30 fps and 300 frames. Their
The current-schema scenes are ordinary standalone editable output; rendering does not
require the recipe or an LLM.

The wording, colors and layout are original. The bundled Noto Sans font is
unmodified and covered by the accompanying OFL license. This is a portrait
layout/reuse study, not a complete variety-caption grammar, automatic fitting,
human review or acceptance for an entire reference style.

From the workspace root, compile into a fresh filename in this directory so
relative font paths resolve, then render:

```sh
cargo build --release --locked --offline -p rve-cli --features gpu
rve styles compile presets/recipes/portrait-brief-v1.json examples/portrait-recipes/harbor.request.json --output examples/portrait-recipes/fresh.scene.json
rve preview examples/portrait-recipes/fresh.scene.json --frame 120 --output artifacts/fresh-portrait.png --backend gpu --no-cache
```

Compilation is exclusive and does not replace an existing file. Text is not
silently shortened: the compiler emits `text_requires_review` diagnostics.
Positions are authored normalized values; longer or differently shaped text and
other aspect ratios need separate review. Machine viewing is not human review.

## Recorded verification

At source commit `aa92a02`, a pinned release CLI recompiled both requests
into fresh paths; each resulting Scene was byte-identical to its checked-in
counterpart. The compiler returned text-review diagnostics; it does not assert
that arbitrary replacement text fits.

On an Apple M4 with Metal, four frames per pack (0, 30, 120 and 299) were
rendered separately on CPU and GPU. For these eight PNG pairs, alpha was
identical and the maximum stored RGBA8 code difference was 5. The measured
values are selected-frame technical comparisons, not whole-motion or perceptual
parity. Two silent AV1 MP4s were then produced with speed 10, quantizer 120 and
two encoder threads. AVFoundation independently decoded all 300 frames in each,
with exact PTS 0/30–299/30 and actual container duration 300/30. All 600
individual OS sample durations were invalid/unknown. The renders respectively
recorded 224/76 and 209/91 frame-cache hits/misses; all 600 frames were encoded.
Single-run wall times were 6.08 and 6.96 seconds, with peak RSS 123,846,656 and
142,639,104 bytes. These measurements do not establish general performance,
encoded visual quality, device compatibility or human acceptance.

Pinned executables, source commit, hashes, compiler receipts, PNGs, comparison
reports, render records and full decoder reports are under
`artifacts/portrait-brief-study/`. Selected frame images received technical AI
inspection only. No external person reviewed the videos.

The separate [text ink measurement and candidate fitting API](../../docs/TEXT_INK_FIT.md)
can help choose a static title size from the actual captured font. Its optional
layout-box mode includes blank lines and shaped advances and proposes an offset;
it does not apply placement, inspect animation or effects, or guarantee final
safe-area fit and human readability.
