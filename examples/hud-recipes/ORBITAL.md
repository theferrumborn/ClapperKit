# Orbital telemetry HUD study

`presets/recipes/hud-orbital-v1.json` is an original Compiler1 recipe with a
two-dimensional vector wireframe globe, cyan glow, moving scan line, and three
data-driven telemetry bars. The two fictional requests use different channel
names, readings, and values. Their compiled current-schema outputs remain editable.

The numeric bar width clamps each supplied value to 0–1. The reading text is
supplied independently by the author; Compiler1 does **not** format or validate
the text against the value. Tests verify that the two checked-in packs agree,
but arbitrary user-authored text may disagree. Globe geometry and glow color
are fixed in this first recipe; the line is a 2D illustration, not a 3D globe.
The optional [orbital readings helper](READINGS.md) prepares matching clamped
bar values and percentage text before compilation without changing Compiler1.

From the repository root, compile to a new file beside the example requests so
the bundled Noto Sans font path resolves:

```sh
cargo run --locked --offline -p rve-cli -- styles compile \
  presets/recipes/hud-orbital-v1.json examples/hud-recipes/orbital-a.request.json \
  --output examples/hud-recipes/fresh-orbital.scene.json
```

`crates/project/tests/hud_orbital_recipe.rs` verifies the checked-in labels and
bar widths, upper-bound clamping, scan movement, and positive glow contribution
on CPU. These tests do not establish automatic readability, arbitrary-canvas
responsive layout, complete cyberpunk style coverage, video compression quality,
reference fidelity, or independent human visual approval.

## Selected-frame observation

On the local Apple M4 Metal device, both checked-in scenes were rendered at
frames 0 and 119 with a GPU-enabled debug CLI and separately with its CPU
backend. Across the four PNG pairs, the maximum raw stored RGBA8 difference was
6 code values and alpha matched exactly. The independent comparator reports and
CLI adapter details are retained under
`research/evidence/hud-orbital-v1`.
The original PNGs and compiler reports remain under
`artifacts/hud-orbital-study/` on the selected work volume. The debug executable was subsequently
replaced by another Cargo build, so its binary identity was not retained: this
is a local observation, not a reproducible-build or full-frame video claim.

## Encoded output observation

Both 640×360 scenes were exported as 120-frame AV1 using a captured debug CLI
and Apple M4 Metal, then fully decoded. Each has exact 30 fps presentation
timestamps and a four-second container duration; OS sample-duration metadata
was invalid or absent. Export took 148.997 and 143.639 seconds respectively,
including 135.998 and 131.455 seconds reported for encoding. This is a local
debug observation, not a general speed benchmark. The export evidence
records the inputs, executable identity, settings and remaining limitations.

The source recipe and requests are independently authored fictional material;
the font remains Noto Sans under the OFL in `assets/fonts`. Preview inspection
is not independent human review or approval, and full decoded visual quality
and reference fidelity remain unverified.

## Experimental native 3D globe preparation

A separate, narrowly scoped Rust example, `globe-builder`, converts either
checked-in 640×360, 120-frame orbital scene into a current-schema scene by replacing
its vector globe with a native 3D sphere and spherical grid of indexed ribbons.
Both objects rotate together; opaque depth hides grid segments on the far side.
The text, data bars and moving 2D scan line remain in their existing order. It
uses fixed geometry and timing, and only checks the expected dimensions, schema,
duration and unique vector-globe layer; it is not a general scene migration,
style compiler feature, responsive layout or provenance-preserving managed edit.
Use a new output name beside the inputs to keep relative font paths valid:

```sh
cargo run --manifest-path examples/hud-recipes/globe-builder/Cargo.toml \
  --locked --offline -- examples/hud-recipes/orbital-a.scene.json \
  examples/hud-recipes/orbital-a-3d.scene.json
rve validate examples/hud-recipes/orbital-a-3d.scene.json
rve preview examples/hud-recipes/orbital-a-3d.scene.json --frame 15 \
  --output artifacts/hud-3d-globe-v1/example.png --backend gpu --no-cache
```

The builder refuses to overwrite an existing output. Repeated generation of the
first scene produced identical bytes; a second attempt targeting an existing
file failed without changing it. Both original pack outputs passed CLI validation.
On an Apple M4, CPU and Metal frames 0, 15 and 60 of the first pack differed by
maximum 27, 6 and 19 stored RGBA8 codes respectively, with identical alpha.
Thus frames 0 and 60 fail the existing eight-code CPU/Metal target. With the
scan layer removed in a separate diagnostic, Metal frames 0 and 15 differed at
1,484 pixels, showing motion independently of the scan; it is not a visual
quality or temporal smoothness assessment. Generated scene copies, images and
comparison JSON remain under `artifacts/hud-3d-globe-v1/` on the selected work volume; scene copies
there need the original relative font asset to be rendered directly. No encoded
sequence, full-frame parity or independent human visual review is claimed.
