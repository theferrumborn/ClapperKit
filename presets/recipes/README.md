# Declarative recipe definitions

`signal-workshop-v1.json` and `modular-tempo-v1.json` are independently authored, versioned data for the shared Rust recipe compiler. Both use generic shape, text, content, theme, event, chart or bounded-repeat nodes. Neither installs renderer code or shaders.

Their four request packs, rights and storyboards are in [examples/style-recipes](../../examples/style-recipes/README.md). Reusing either definition with different input data is the purpose of this corpus. These two recipes do not establish completion of the full style catalogue or the original Master Prompt.

`line-study-v1.json` also uses the shared compiler and accepts replaceable named SVG geometry, wording and themes; [line-study packs](../../examples/line-recipes/README.md) include both its original fixed timing and optional `line-study-timing-v1.json` event-driven overlay.

`liquid-study-v1.json` uses the existing liquid-field primitive with replaceable text, colors and canvas; its two [request packs](../../examples/liquid-recipes/README.md) retain fixed geometric motion and do not complete the Liquid Motion style.

`liquid-study-v2.json` adds request-event-controlled whole-field rotation with a bounded angle while keeping individual blob timing fixed; [v2 examples and recompose checks](../../examples/liquid-recipes/README.md#event-controlled-group-motion-revision-2) record the scope.

`liquid-study-timing-v1.json` is a separate overlay binding the existing liquid blob key times to request events; [its contract](../../docs/STYLE_RECIPES.md#separately-versioned-liquid-timing-overlay) documents shared-schedule constraints.

`liquid-study-independent-timing-v2.json` separately targets blob-property tracks using the [liquid timing v2 contract](../../docs/STYLE_RECIPES.md#liquid-timing-v2-individual-blob-tracks); v1 remains unchanged.

`liquid-line-study-v1.json` and its vector overlay demonstrate simultaneous vector and liquid event timing; [the combined flow](../../docs/STYLE_RECIPES.md#combined-vector-and-liquid-timing) records the constraints and evidence.

`neon-horizon-v1.json` is an original Synthwave study with theme, text and event-controlled timing; its two [request packs](../../examples/synthwave-recipes/README.md) document the rendered scope and remaining VHS limitations.

`neon-horizon-v2.json` adds four periodic moving horizontal grid strips while keeping the v1 recipe intact; [the two moving packs](../../examples/synthwave-recipes/README.md#moving-grid-revision-2) document timing and validation.

`neon-horizon-v3.json` adds a fixed bounded RGB split to the title and radial grid; [its two packs and validation](../../examples/synthwave-recipes/README.md#fixed-rgb-split-revision-3) describe the scope.

`neon-horizon-v4.json` adds held band tracking and segment dropout to the title and radial grid; [its packs and validation](../../examples/synthwave-recipes/README.md#held-tape-tracking-revision-4) document scope and limitations.

`bauhaus-pulse-v1.json` uses a fixed geometric grid and four explicitly authored timing events; [two original packs](../../examples/bauhaus-recipes/README.md) verify diagnostic clicks, cue boundaries and center flashes.

`held-ink-v1.json` compiles with a separate held-vector overlay into Scene11; [two ten-second packs](../../examples/held-ink-recipes/README.md) use different source/mask drawing rates and record their limits.
