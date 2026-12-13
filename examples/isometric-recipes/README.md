# Isometric extrusion studies

The `styles isometric` preparation command converts bounded, version-1 layout
JSON into an ordinary Compiler1 definition. Each of one to eight blocks has an
independent origin, width, depth, vertical height and top-face lift. Its three
filled vector faces use a 2:1 isometric projection; request theme tokens color
the top, left and right faces. Block order is painter order supplied by the
author: it is not automatic visibility sorting. The lifted top interpolates
to the body at the request's `settle` event. Zero lift produces no track.

For a fresh output directory on the selected work volume, from the repository root:

```sh
mkdir -p artifacts/isometric-fresh
./rve styles isometric examples/isometric-recipes/terrace.layout.json --output artifacts/isometric-fresh/terrace.recipe.json
./rve styles compile artifacts/isometric-fresh/terrace.recipe.json examples/isometric-recipes/terrace.request.json --output artifacts/isometric-fresh/terrace.scene.json
./rve preview artifacts/isometric-fresh/terrace.scene.json --backend cpu --frame 30 --no-cache --output artifacts/isometric-fresh/terrace.png
```

The command creates an exclusive new definition and rejects reserved engine
storage and existing output files. The two stored definitions can also be
compiled directly with their corresponding requests. Changing the layout
requires a new definition; theme and timing stay in the request. `settle`
must be a valid later frame in the request when a top is lifted. The helper
does not calculate a responsive layout, clip or fit geometry to the canvas,
add labels, textures, shadows or camera movement, or resolve overlaps. It is
a small reusable extrusion facility, not the complete isometric style grammar.

Two original 640×360, 90-frame packs were generated and compiled through the
CLI. Two tests independently check projection corners and render changes and
holds for both packs; a CLI integration test checks compilation, invalid input,
source aliasing, reserved destinations and no-clobber publication. Four selected
CPU/Apple M4 Metal PNG pairs at frames 0 and 60 differ by at most one stored
RGBA code and have equal alpha. AI inspection is not human visual approval.
These small fixtures and selected frames do not establish general visual
quality or broad CPU/GPU parity. Results are retained under
`artifacts/isometric-recipes-v1/` on the selected work volume.

Both silent AV1 exports fully decoded with the existing independent macOS
AVFoundation verifier: each contains 90 frames with exact 30 fps PTS and a
three-second container duration. Decoded sample durations were unavailable.
This does not verify encoded perceptual quality or human review. The CLI was
a GPU-enabled debug build from the shared working tree (SHA-256
`e2eac23ea5d950520a381d559b5256f2455edc4b962d24299623306d1b2aa057`), not a
clean pinned release; the verifier SHA-256 was
`eb06b574dad018687fb0c152576f5c605c28985c80658f1ef0d69f13b2a98104`.

## Version 2: individually timed whole-block entrances

A version-2 layout can add `entrance` to a block. `distance` is a bounded
vertical displacement, and `start_event` and `end_event` select distinct
Compiler1 events. The same y track is attached to all three faces, so an
extrusion moves as a unit. Blocks may use different event pairs. Request timing
must place each start strictly before its end. To avoid ambiguous competing y
tracks, a block with `entrance` must have zero legacy top-face `lift`; other
blocks can still use their version-1 lifted tops. Version 1 rejects `entrance`
and produces the same definition as before. This is authored timing, not audio
beat inference or automatic collision/occlusion sorting.

Rust callers can continue constructing the existing `IsometricBlock` and
`IsometricLayout` structs and calling `prepare_isometric_recipe` unchanged.
Version 2 uses separate `IsometricBlockV2` and `IsometricLayoutV2` types with
`prepare_isometric_recipe_v2`.

`assembly.layout.json` and `assembly-a.request.json` / `assembly-b.request.json`
share geometry and use opposite event order and distinct themes. For a fresh
the selected work volume output directory:

```sh
mkdir -p artifacts/isometric-assembly-v2
./rve styles isometric examples/isometric-recipes/assembly.layout.json --output artifacts/isometric-assembly-v2/assembly.recipe.json
./rve styles compile artifacts/isometric-assembly-v2/assembly.recipe.json examples/isometric-recipes/assembly-a.request.json --output artifacts/isometric-assembly-v2/assembly-a.scene.json
./rve preview artifacts/isometric-assembly-v2/assembly-a.scene.json --frame 40 --backend cpu --no-cache --output artifacts/isometric-assembly-v2/a-40-cpu.png
```

The request's event order and its scene dimensions are author responsibilities;
this does not fit the layout to the canvas, reorder overlapping blocks, or
constitute a complete isometric style grammar. Human visual review remains open.

The focused project integration test compiles both requests and renders frames
0, 30, 70 and 89 on CPU. It checks that each block's three faces share identical
tracks, that the scene changes during the authored interval and holds after it,
and that reversed or equal event times are rejected. The v1 stored definitions
also match regenerated v1 data in the same test. This is functional coverage,
not a broad quality or performance benchmark.

A GPU-enabled debug CLI compiled both version-2 requests into standalone scenes.
On Apple M4 Metal, each scene was rendered on CPU and GPU at frames 0, 40 and 70.
The six full-image comparisons report a maximum raw RGBA difference of one
8-bit code and identical alpha. PNGs, CLI renderer reports, comparison JSON and
input/tool SHA-256 hashes are in `artifacts/isometric-assembly-v2/`. These are
six selected frames and one machine; they do not establish broad GPU parity,
encoded-video quality, complete style coverage or independent human approval.
The focused CLI test also confirms byte-for-byte v1 output preservation and
rejects a duplicate version field before publication.

## Version 3: fit a complete entrance envelope to a target box

Version 3 retains the version-2 block fields and adds a required `fit` object
with `x`, `y`, `width`, `height` and `padding` in scene pixels. The preparer
computes bounds for all three faces over their full linear entrance or lifted-top
motion, scales both axes equally, then centers that envelope within the inset
rectangle. Uniform scaling preserves the 2:1 face slopes and shared seams.
The resulting Compiler1 definition contains ordinary fitted vector points and
scaled y tracks, so rendering needs no new runtime primitive. Version-1 and
version-2 preparation retain their original coordinate calculations and revisions.

The same two-block source appears in `fitted-landscape.layout.json` and
`fitted-portrait.layout.json`, with only the target rectangle changed. The
corresponding requests vary canvas, identity and theme. For a fresh directory:

```sh
mkdir -p artifacts/isometric-fitted-v3
./rve styles isometric examples/isometric-recipes/fitted-portrait.layout.json --output artifacts/isometric-fitted-v3/portrait.recipe.json
./rve styles compile artifacts/isometric-fitted-v3/portrait.recipe.json examples/isometric-recipes/fitted-portrait.request.json --output artifacts/isometric-fitted-v3/portrait.scene.json
./rve preview artifacts/isometric-fitted-v3/portrait.scene.json --frame 40 --backend cpu --no-cache --output artifacts/isometric-fitted-v3/portrait.png
```

Source geometry keeps the existing one-to-eight-block, finite-coordinate,
dimension and event-name limits. Target width/height are 1–4096, target origin
components are within ±4096, and nonnegative padding must leave positive inner
width and height. Source validation occurs before fitting. The target rectangle
is author data; this does not ensure that it is inside the request canvas, sort
overlapping blocks, reflow them, avoid inter-block collisions, or account for
later scene edits/camera/effects. The envelope is exact for this helper's linear
y tracks and filled faces; it is not a general animation-bounds system.

The project test independently checks a known scale/translation and scaled
entrance, then renders start/middle/end/held frames and checks occupied pixels
remain in the expected inset. Public CLI tests prepare and compile both aspect
ratios and still verify byte-for-byte version-1 output. These functional checks
do not establish encoded sequence quality, broad GPU parity or human approval.

## Version 4: explicit, event-timed labels

Version 4 keeps the version-3 fitted blocks and adds one to eight `labels`.
Each label specifies a text `slot`, declared `font`, theme `color`, scene-space
`x`, `y`, `size` and `max_width`. Its optional `fade` names two distinct request
events; Compiler1 checks that the resolved frames exist and are increasing.
Without `fade`, the text is visible throughout. Text, colors and timings remain
editable request data; the generated current-schema scene retains ordinary text layers.
Labels have explicit positions: the helper does not automatically fit text,
avoid geometry or move labels with blocks. `fit-text-box` can subsequently fit
an opacity-animated label in an explicit rectangle. Inspect each target aspect ratio.

For the supplied 1080p technical example, choose a fresh the selected work volume directory:

```sh
mkdir -p artifacts/isometric-labels/assets/fonts
cp examples/isometric-recipes/assets/fonts/* artifacts/isometric-labels/assets/fonts/
rve styles isometric examples/isometric-recipes/labeled.layout.json --output artifacts/isometric-labels/recipe.json
rve styles compile artifacts/isometric-labels/recipe.json examples/isometric-recipes/labeled.request.json --output artifacts/isometric-labels/scene.json
rve preview artifacts/isometric-labels/scene.json --frame 45 --backend cpu --no-cache --output artifacts/isometric-labels/frame-45.png
```

The selected-frame check
is a technical example rather than a finished visual style or user-approved
showcase. Versions 1–3 and Compiler1 remain unchanged.
