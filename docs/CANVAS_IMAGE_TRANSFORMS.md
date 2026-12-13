# Canvas image transforms

The bounded Canvas compiler retains its existing positive axis-aligned image
output and adds an ordered `TransformedImage` output for exactly representable
native image-layer transforms. The project bridge preserves PNG/SVG references,
opacity, draw labels/order, editable motion bindings and canvas-space masks.
It does not bake the source into a generated image or run JavaScript.

A Canvas document can now express a centered rotated image using the existing
commands. This example requires a real project-local `assets/picture.png`:

```json
{
  "version": 1,
  "name": "Rotated image",
  "width": 1280,
  "height": 720,
  "fps_numerator": 30,
  "fps_denominator": 1,
  "duration_frames": 90,
  "background": [0.02, 0.03, 0.05, 1.0],
  "commands": [
    {"op": "save"},
    {"op": "translate", "value": {"x": 640, "y": 360}},
    {"op": "rotate", "value": {"radians": 0.7853981633974483}},
    {"op": "label_next_draw", "value": {"id": "picture"}},
    {"op": "draw_image", "value": {"source": "assets/picture.png", "x": -160, "y": -90, "width": 320, "height": 180}},
    {"op": "restore"}
  ]
}
```

With a built CLI, inspect the prospective scene without publishing it:

```sh
rve canvas-compile composition.canvas.json scene.json --dry-run
```

The example is documentation, not an executed render or acceptance fixture.
The resulting scene must keep its source assets in the expected project root.

## Supported contract and remaining work

Negative image destination sizes normalize the rectangle before the current
transform; they do not reverse the pixels. A reflected current transform is
represented by native signed scale. This follows the
[Canvas drawImage algorithm](https://html.spec.whatwg.org/multipage/canvas.html#dom-context-2d-drawimage).

Native translation/rotation/scale coefficients must reconstruct the authored
matrix exactly. General shear, non-reconstructible floating coefficients and
ambiguous determinant failures return explicit errors. A definitely zero row
or column is a zero-area draw; broader rank-one singular matrices are not
silently admitted as general Canvas behavior. The old axis-aligned route
retains its earlier numerical scope.

This is incomplete affine compatibility: even a mathematically representable
rotation can fail the exact floating reconstruction check. Source-crop output
acceptance, text, general compositing, image smoothing controls, arbitrary nested
clipping and browser raster equivalence remain unfinished. No source review or build proves
the actual CPU/GPU output. Existing paint/scene budgets and project-relative
source protections remain authoritative.

## PNG source regions in progress

The source adds a `draw_image_region` operation with a PNG source rectangle
`sx`, `sy`, `sw`, `sh` and a destination rectangle `x`, `y`, `width`, `height`.
For example, this command selects the 120 by 80 pixel area at (40, 20):

```json
{"op":"draw_image_region","value":{"source":"assets/picture.png","sx":40,"sy":20,"sw":120,"sh":80,"x":0,"y":0,"width":360,"height":240}}
```

Source and destination negative extents are normalized independently before
the current transform; neither operation reflects pixels. The emitted scene
retains source coordinates until raster preparation has decoded the original
image dimensions. Non-finite, out-of-budget or unrepresentable rectangle edges
return errors. General shear and non-reconstructible native transforms
remain explicit errors, and SVG source rectangles are not admitted. Labels,
draw order, opacity and canvas-space clipping follow the existing image path.
The project bridge now passes constructed scenes through the bounded,
version-aware byte parser, which is required for current scene versions.

The decoded original PNG remains intact, including pixels outside the source
rectangle that may be sampled during interpolation. For Scene 28, see the
PNG source-region workflow for GUI migration,
nested layers and masks, the portable CPU reference and the GPU restrictions.
GPU nearest sampling admits only a bounded axis-aligned exact dyadic grid;
general GPU nearest support is still open. Strict pixel-canvas ownership and
SVG source regions are not supported.

The new operation is under end-to-end integration; source changes alone do not
establish CPU/GPU output or full browser equivalence, and no video was rendered
for this change.

## Evidence

Verification records are available in the [project ledger](FIVE_FRAMEWORK_SCOPE.md) and earlier source review.
