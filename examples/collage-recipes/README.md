# Paper Pivot Study

`presets/recipes/paper-pivot-study-v1.json` is one reusable Compiler1 source.
The Field and Signal requests provide different text, paper and type colors,
PNG asset paths and four local pivot coordinates. Each ten-second request gives
each cutout seven independent event frames for a fixed eight-pose,
step-interpolated rotation sequence. For a 190×190 image, each pivot coordinate
must be in `[0, 190]`; event frames must stay ordered within each cutout.
Both images live wholly inside their own transparent 640×360 composition before
the composition rotates. Precomputed sine/cosine coefficients for each fixed
angle translate the group so the requested local pivot stays fixed in the
parent coordinate system. Inputs do not support arbitrary rotation angles.

The scene is a fixed 640×360 authored layout, not general responsive layout or
automatic text fitting. Colors inside each original straight-alpha PNG are
part of that asset, not theme tokens. The 128×128 art is enlarged to 190×190
and may soften; textures, variable cutout counts, image-slot content analysis,
audio, full collage grammar and perceptual/reference matching are not supplied.
The Noto Sans font is redistributed with its OFL notice. Neither AI inspection
nor the numeric checks below constitute independent human visual approval.

Compile a fresh standalone scene and preview it from the repository root:

```sh
./rve styles compile presets/recipes/paper-pivot-study-v1.json examples/collage-recipes/field.request.json --output examples/collage-recipes/fresh.scene.json
./rve preview examples/collage-recipes/fresh.scene.json --frame 24 --backend cpu --no-cache --output artifacts/collage-recipes/fresh.png
cargo test --locked --offline -p rve-project --test collage_recipe
```

The test recompiles both requests and checks their stored scene bytes; checks
the analytic world-space pivot for every held pose, strict pivot range and
independent parameter/event edits; and renders ten CPU frames to check both
step boundaries. It verifies the child image bounds inside each composition,
not every possible image or arbitrary layout.

On Apple M4, the pinned local release CLI built from source `5c74e3a`
(SHA-256 `51553d6149f8b77ea30484404f13809653aca380fe49731a6f4f2c5644822558`)
rendered each request at frames 0 and 24 on CPU and Metal. The independent
Rust PNG comparison reported equal alpha and a maximum raw RGBA8 difference of
2 codes for each of the four pairs. Both 300-frame silent Metal AV1 exports
fully decoded through the independent macOS AVFoundation verifier: each had
all 300 expected 30 fps timestamps and a ten-second container duration.
AVFoundation returned invalid individual decoded-sample durations for all 600
samples, so those durations are not verified. The two single render runs
reported 6.94 and 7.40 seconds elapsed; these uncontrolled small-scene values
are not a general speed benchmark. The four stills do not prove complete
motion parity, encoded-video quality or human review. Images, command
receipts, comparison JSON, videos and decoder reports are retained on the selected work volume in
`artifacts/collage-recipes/v1-300/`. The verifier binary's SHA-256 was
`eb06b574dad018687fb0c152576f5c605c28985c80658f1ef0d69f13b2a98104`.

## Arbitrary held angles and variable cutout counts

`rve styles cutouts layout.json --output recipe.json` prepares a separate
`held-cutouts` revision-1 Compiler1 definition from one to eight cutouts. Each
cutout supplies a unique role, request asset ID, pixel dimensions, base position,
local pivot and one to thirty-two ordered pose events. Angles can be any finite
value within ±3600 degrees. The existing fixed Paper Pivot recipe is preserved.

The preparer evaluates each pose's sine/cosine and translates the owner by
`p - R p`, so its local pivot stays at `(x + pivot_x, y + pivot_y)` in the parent.
Rotation and both translations use step easing. This formula guarantees the
requested held poses; it does not implement continuous arbitrary-pivot rotation.
Generated floating coefficients are normalized through at most eight canonical
JSON readbacks before publication, and preparation fails if they do not stabilize.
The compiler's exact source-readback guard is retained. Pivot equality is subject
to floating-point precision; selected tests use a 1e-9 scene-pixel bound.
Event names must be distinct within each cutout. The ordinary compiler resolves
their actual frame order and rejects missing, equal or reversed frames. The first
pose extends backward to the scene start, as ordinary keyframe tracks do.

The two original PNG cutouts are reused by `held.layout.json` and
`held.request.json`. From the repository root, with a fresh destination directory:

```sh
mkdir -p artifacts/held-cutouts-fresh
./rve styles cutouts examples/collage-recipes/held.layout.json --output artifacts/held-cutouts-fresh/recipe.json
./rve styles compile artifacts/held-cutouts-fresh/recipe.json examples/collage-recipes/held.request.json --output examples/collage-recipes/held.fresh.scene.json
./rve preview examples/collage-recipes/held.fresh.scene.json --frame 10 --backend cpu --no-cache --output artifacts/held-cutouts-fresh/frame-10.png
```

Geometry uses fixed scene pixels: finite base coordinates within ±4096,
dimensions 1–4096 and pivots inside the unrotated image rectangle. Images are
animated directly, without an intermediate composition that would clip the
source before rotation. Final-canvas cropping still applies. Cutout painter order is authored list order.
There is no automatic layout, packing, occlusion sorting, responsive fitting,
paper texture generation, continuous pose interpolation or asset analysis.

The focused tests check evaluated world-space pivots on every frame, held raster
changes at independent event boundaries, admission limits and real CLI
prepare/compile/CPU previews with no-clobber/path validation. These are scoped
functional checks, not encoded quality, broad GPU parity or human visual review.

## Continuous arbitrary-pivot variants

`field-continuous.scene.json` and `signal-continuous.scene.json` preserve the
complete original 300-frame compositions while replacing held cutout motion
with linear rotation around independently specified local pivots. Their
`*-continuous.layout.json` files provide editable angle schedules. These are
ordinary scene rigs: a root bone sits at each fixed world pivot and its owner
composition is offset by the negative local pivot. Unioned event frames preserve
each cutout's independent piecewise-linear angle schedule.

The scoped development preparer accepts one to eight existing composition
owners with unit scales and no existing rig, mask, motion path or timeline.
It is an authored scene helper, not a new production CLI command or general
collage compiler. Write a fresh destination beside the source to retain its
asset paths:

```sh
cargo run -p rve-compose --example cutouts -- examples/collage-recipes/field.scene.json examples/collage-recipes/field-continuous.layout.json examples/collage-recipes/field-continuous.fresh.scene.json
```

Both scenes passed real CLI validation and an independent all-frame geometry
oracle (1,200 evaluated cutout poses). Selected uncached CPU previews check
continuous change, exact repeatability and an isolated pivot marker against a
deliberately incorrect origin-rotation control. Reproduction, immutable source
and binary hashes, measurements and limits are recorded in
`research/evidence/continuous-cutout-v1/README.md`. These checks do not establish
GPU parity, full encoded motion quality, complete style coverage or human
visual approval.
