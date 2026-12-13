# Animated clipped translucent receivers: CPU and Metal

These independently authored 128×128 Scene21 diagnostics use fixed-four spatial
samples, two blended meshes and an opaque shadow caster. `generate.py` derives
four deterministic inputs from the existing intersection diagnostic. A rerun
reproduced all four hashes in `inputs.sha256`.

The working-tree regression `scene21_clipped_animated_translucent_receivers_match_cpu` renders
each near and far/side scene at frames 0, 7, then 0 again, comparing every RGBA
channel against the unchanged eight-code threshold. CPU frame-zero output must
remain identical after visiting frame seven. Motion changes 8,453 pixels in the
near scene and 312 in the far/side scene. Changing only near 0.1→0.02 changes
4,194 pixels; changing only far 9→12 changes 60. Thus these controls exercise
actual animation and plane clipping. The side plane is crossed geometrically,
but no separate side-plane-only control is included.

## Actual results

The default hardware-triangle Metal path **fails** the full-frame threshold:

| Scene/frame | Maximum code difference | Channels above eight |
|---|---:|---:|
| Near / 0 (both visits) | 1 | 0 |
| Near / 7 | 232 | 3 |
| Far-side / 0 (both visits) | 1 | 0 |
| Far-side / 7 | 1 | 0 |

Near frame seven has exactly two affected pixels: `(81,22)` is CPU
`[232,0,0,50]` versus GPU `[232,0,0,33]`; `(64,106)` is CPU `[0,0,0,0]` versus
GPU `[232,0,0,23]`. The initial failure is preserved in
`hardware-first-failure.log`; `hardware-diagnostic.log` records every case and
the pixel coordinates before the final assertion. No tolerance was increased.

The opt-in `gpu-canonical-raster` path **passes** all six rendered comparisons,
with maximum difference one in every frame and no channels above eight; see
`canonical-diagnostic.log`. Both paths use shared prepared clipped geometry,
while CPU uses mathematical f64 top-left coverage and the default hardware path
uses device triangle coverage. Canonical success and the alpha/coverage-only
location of the discrepancy strongly implicate hardware edge quantization;
this is a diagnosis, not an independently measured hardware subpixel rule.
The default path remains an open correctness limitation for this input.
The failing test is deliberately retained as an uncommitted change rather than
silenced. For a clean checkout, `git apply research/evidence/scene21-clipping-v1/regression.patch`
restores the diagnostic before running the test commands below; the hardware
command is expected to fail until its coverage discrepancy is resolved.

The edge-distance probe
examines the actual prepared, separately jittered and clipped geometry at frame
seven. In pass 1 the nearest projected edge is 0.000287438 pixel from `(81,22)`
and 0.000719868 pixel from `(64,106)`; the CPU reference classifies the former
triangle as covered and the latter as uncovered. All four pass results and the
source/input hashes are in `edge-probe.txt` and `edge-probe.sha256`. The nearest
edge can belong to an occluded triangle and this probe does not identify the
GPU's selected primitive or measure its subpixel rounding rule.

These runs used the shared source tree as captured in the logs before subsequent
CLI raster-mode reporting changes, not an isolated immutable build.
`source.sha256` captures the relevant test, preparation, clipping, raster execution
and shader source identities. The tests do not prove all drivers, all clipping
configurations, order-independent transparency, encoded quality or human review.

```sh
./dev/cargo-ssd test --locked --offline -j 2 -p rve-render --features gpu --lib scene21_clipped_animated_translucent_receivers_match_cpu -- --nocapture
./dev/cargo-ssd test --locked --offline -j 2 -p rve-render --features gpu-canonical-raster --lib scene21_clipped_animated_translucent_receivers_match_cpu -- --nocapture
./dev/cargo-ssd run --locked --offline -j 2 -p rve-render --example scene21_edge_probe -- research/evidence/scene21-clipping-v1/near.json
```
