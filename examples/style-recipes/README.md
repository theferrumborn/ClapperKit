# Original recipe reuse corpus

These four authoring requests exercise two unchanged declarative definitions. They are functional compiler and renderer fixtures, not completion evidence for the fifteen required styles, broad reference equivalence, native 1080p performance or human review.

| Definition | Request | Canvas / timeline | Content substitution |
|---|---|---|---|
| `signal-workshop-v1.json` | `signal-solar.request.json` | 640×360 (16:9), 30 FPS, 120 frames | Solar buoy; three invented measures; navy/mint theme |
| same definition | `signal-river.request.json` | 720×480 (3:2), 30 FPS, 180 frames | River sensors; four different invented measures; cream/coral theme |
| `modular-tempo-v1.json` | `poster-small.request.json` | 640×360 (16:9), 30 FPS, 120 frames | Four named modules; yellow/coral theme |
| same definition | `poster-river.request.json` | 810×360 (9:4), 30 FPS, 180 frames | Six different named modules; blue/cyan theme |

The definitions are [Signal Workshop](../../presets/recipes/signal-workshop-v1.json) and [Modular Tempo](../../presets/recipes/modular-tempo-v1.json). Their content, theme, event frames, canvas and seeds are request data. No recipe name participates in a renderer branch. The expanded current-schema scene is authoritative and renders without these authoring files. A separate compiler receipt is a provenance artifact; it does not establish ownership or permission to overwrite later manual edits.

## Storyboards

**Signal Workshop:** the eyebrow introduces the fictional workshop. The headline slides and fades into place while an independently built concentric signal mark settles. The lower data chart and its ordered legend enter next. Every bar maps the corresponding numeric value from `[0,100]` into its declared chart height, with an equal cell per item and an explicit inter-bar gap. A final restrained signal pulse and footer hold provide an editable ending. The second pack changes the number of measures as well as the words, colors, mark size, dimensions and event timing.

**Modular Tempo:** a large two-line title enters beside a rule. Finite content items expand into independently identified stems, discs and labels. Each stem grows, each disc settles, labels appear and all stems turn by 90° over the authored closing interval. The second pack changes the count from four to six, the stable item IDs, coordinates, initial angles, words, palette, module length and timing. Coordinates are normalized item data; the recipe remains unchanged.

Both stories use integer event frames. They do not claim beat detection, sample-domain motion drivers, geometric line boil, true 3D, indexed-pixel sampling or automatic text fitting. Text diagnostics require review; source text is never silently shortened.

The second pack for each recipe changes the actual aspect ratio, not only its pixel dimensions. This corpus exercises landscape layout substitutions. A separate [portrait brief](../portrait-recipes/README.md) provides two portrait packs; these landscape fixtures do not establish arbitrary portrait typography or safe-area support.

## Reproduce

From `.`, after building the CLI with `cargo build -p rve-cli --features gpu`, run:

```sh
./rve styles compile presets/recipes/signal-workshop-v1.json examples/style-recipes/signal-solar.request.json --output examples/style-recipes/signal-solar.scene.json
./rve styles compile presets/recipes/signal-workshop-v1.json examples/style-recipes/signal-river.request.json --output examples/style-recipes/signal-river.scene.json
./rve styles compile presets/recipes/modular-tempo-v1.json examples/style-recipes/poster-small.request.json --output examples/style-recipes/poster-small.scene.json
./rve styles compile presets/recipes/modular-tempo-v1.json examples/style-recipes/poster-river.request.json --output examples/style-recipes/poster-river.scene.json
./rve preview examples/style-recipes/signal-solar.scene.json --frame 60 --backend gpu --no-cache --output artifacts/recipe-signal-solar-60.png
```

Compilation publishes a new file exclusively. Use a new output filename on repeat; it does not overwrite an existing scene. Input asset paths resolve relative to the expanded scene directory. The bundled font paths therefore match these four output locations.

Actual build, parse, compile, runtime, visual and media verification must be recorded separately after execution. Commands alone do not establish successful validation.

## Rights and provenance

All wording, fictional measurements, geometry, colors, module names, coordinates and storyboards were independently authored for this engine. No reference repository code, music, prompt text, logos, characters, images or demonstration frames are copied. The words “solar buoy” and “river sensors” describe fictional study subjects and do not identify a sponsor or a factual product claim. There is no audio in these fixtures.

The unmodified `assets/fonts/NotoSans-Regular.ttf` is copied from the existing engine font asset and distributed under the accompanying [OFL.txt](assets/fonts/OFL.txt). Font rights do not extend to unrelated reference assets. Human review has not been performed.
