# Ordered layer stagger example

The two rectangles have the same five-frame local motion. `stagger.json`
prepends an outer clock to each, starting red at owner frame 3 and green at
frame 6. Each clock runs forward once and then in reverse. Existing layer
visibility windows and root audio cues are not shifted.

From the repository root, using a fresh output path beside the source scene:

```sh
rve apply-layer-stagger examples/layer-stagger/scene.json --script examples/layer-stagger/stagger.json --output examples/layer-stagger/staggered.scene.json
rve preview examples/layer-stagger/staggered.scene.json --frame 6 --backend cpu --no-cache --output artifacts/layer-stagger-frame-6.png
```

The exact input files were copied to a fresh the selected work volume directory and the authoring
command was run with an existing debug CLI on 2026-11-01. Its output contained
the requested mapping with stagger indices 0 and 1; a repeated command failed
without changing the output bytes. The temporary copy was removed. The preview
command was not run, and the executable's exact source provenance was not
established. See the timing contract for
shared definitions, visibility, cue clocks and the 128-layer bound. The example
is a functional timing fixture, not a visual-quality benchmark.

A later release-CLI check
ran the same authoring command on a fresh copy, checked exclusive publication,
and verified the red and green CPU still bounds at six selected frames. It does
not establish GPU equivalence or general timeline correctness.
