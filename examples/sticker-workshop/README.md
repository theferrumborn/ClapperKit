# Original alpha-outline sticker workshop

Two current-schema functional projects use the same original cutout/chart/camera grammar. `scene.json` is 10 seconds, 1920×1080, 30 FPS with two original cutouts and four fictional percentage readings. `alternate.json` is 10 seconds, 720×960, 30 FPS with three cutout silhouettes, five different readings, changed words/theme/seed and a portrait layout.

Each 128×128 straight-alpha PNG is independently authored from integer polygons, real punched apertures and stripe colors. Sixty-four native subpixel centers provide partial edge alpha. The images are enlarged; source native size is recorded. The generic AlphaOutline pass reads those image silhouettes after camera/source placement and uses radius 3 or 4 in root-owner pixels, including hole edges. Outside and Both placements exercise the defined alpha rules. A continuous orthographic camera and gentle source rotation keep the declared outline radius in its chosen owner space.

The bar chart uses actual pack values on one 0–100% scale. Paired height/position tracks retain the baseline while bars grow; percentage labels appear after their own settle times. Four caption windows motivate cut, edge, comparison and ready beats. All survey values are invented and make no real product/scientific claim.

Generate with the Rust example documented in the sibling pixel workshop, then use:

```sh
./rve preview examples/sticker-workshop/scene.json --frame 150 --backend gpu --no-cache --output artifacts/sticker-150.png
./rve render examples/sticker-workshop/scene.json --backend gpu --output artifacts/sticker-workshop.mp4 --speed 10 --quantizer 120 --threads 2
```

`*.expectations.json` records exact discrete disk sizes 29/49, conservative full-target tap/resolve work, source sizes, chart values/settle frames and shuffled seek order. Complexity estimates are separate from measured timings. The new outline adds no geometric AA; partial coverage belongs to the original PNG. Font and OFL are the pinned local Noto Sans assets. Cut geometry, apertures, colors, words, data and motion are independently authored; no reference code, prompt, image, music or character is copied.

These functional runtime fixtures leave completed Sticker Explainer recipes, export/decode evidence, numeric/perceptual parity, performance acceptance and external human review open. Actual CPU/Metal inspection, full movie decode, counters and benchmarks require separate recorded execution. The original full Master goal remains open.
