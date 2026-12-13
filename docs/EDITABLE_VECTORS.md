# Editable SVG reconstruction and vector Inspector

The native scene workspace has a **Vector** Inspector. Choose the root or a
shared composition, then an SVG/vector layer. Inline paths expose paged
Move/Line/Cubic/Close commands, anchors and Bézier control points, fill rule,
stroke width/cap/join/dashes and color. Coordinates are numeric; canvas handles
and shared geometry between separate fill/stroke layers are not implemented.
Composition instances can be opened with **Open group** and left with **Back to
parent**. Group opacity preserves the other transform values; an authored
opacity track or audio driver locks the base-opacity control. One group-opacity
drag is one undo entry while each admitted value updates the live draft. Point,
Bézier-control and stroke drags use the same live coalescing path, including
vector masks. Color-popup drags use the inner slider's widget ID from the actual
egui 0.37 interaction APIs; an ambiguous pointer target falls back to separate
undo entries. Keyboard commits, topology buttons and other discrete edits remain
separate. Save, history, document changes and unrelated edits end coalescing;
releasing a drag without a final value change still closes its gesture.
A native vector mask can use the
same point editor with **Edit vector mask geometry**, keeping its transform,
tracks and inversion. Group/definition edits affect all instances of that
definition. Navigation and layer choices are bounded and paged.
Morph topology and fill rule are locked; coordinate edits retain morph/reveal
tracks. Existing scene validation, managed-source guards and undo remain in use.

For an SVG layer, **Convert to editable vectors** consumes its captured asset
bytes, constructs a new isolated composition and replaces only the selected
layer's content. Transforms, masks, effects, timing and wrapper identity remain.
A layer inside a shared parent definition affects every instance of that parent.
The original asset remains declared and is not changed or removed. Reimporting
it does not update the new native geometry. Failed conversion leaves the draft
unchanged; a successful conversion is one ordinary undo step.

The CLI has the same reconstruction path:

```sh
rve svg-explode ./my-project/scene.json \
  --layer character --prefix character-edit \
  --output ./my-project/scene-editable.json --dry-run
```

Omit `--dry-run` to publish a new sibling scene without overwriting an existing
file. Use `--composition OWNER` for a nested definition and optional
`--expected-svg-hash BLAKE3` to require a particular captured SVG. The receipt
maps native layer IDs to SVG element IDs, fill/stroke/group draws and each
draw's owning composition. Relative inputs
remain linked; the output is not a self-contained archive. These commands are
documented examples, not execution permission under a no-execution instruction.

Supported reconstruction is bounded static visible geometry, solid paint,
appropriate pad linear sRGB gradients, fill rules, and stroke styling. Fill and
stroke become independent layers in original paint
order. Native linear-light compositing and antialiasing differ from the SVG
raster pipeline; this is **not pixel-identical SVG import**. Inspect the result
before relying on its appearance. Hidden source paths remain in the retained
SVG, not in the reconstructed editable draws.

Nonsingular affine linear gradients use inverse-transpose direction mapping;
simply transforming their endpoints under shear or nonuniform scale gives the
wrong color field. Similarity transforms retain the prior mapping. Degenerate
source gradients follow tiny-skia's source-space pad fallback to the last stop's
solid color before applying gradient transforms. Numerical/coordinate and GPU
parameter limits still apply; none of this proves CPU/GPU pixel equivalence.

Similarity-transformed strokes retain a centerline and editable width/dashes.
Nonuniform/sheared strokes are expanded in source space using the existing
bounded Rust stroke-outline adapter, then transformed into target coordinates;
solid and supported linear-gradient paint remain available. These become filled
`stroke_outline` paths, not live-width strokes. Their source centerline is
flattened with a tolerance adjusted by an affine scale bound (0.01 target-pixel
centerline tolerance at conversion); stroker/output and aggregate work/command
limits still apply. This is an approximation at conversion scale, not a pixel
equivalence or unlimited future-zoom guarantee. Reconstruct from the retained
source when a different conversion scale or editable centerline is needed.

Group opacity and isolation use native compositions. Contain-fit is baked
once into geometry in target-pixel coordinates; nested group surfaces have
identity placement and share the selected wrapper's admitted local clock.
Group opacity is applied once after clipping, preserving the distinction from
individually fading each child. A generated composition graph is admitted in
one bounded batch and converted as one undoable edit.

Clips use native vector masks, including transformed user-space and normalized
object-bounding-box geometry, multi-shape union with individual fill rules, and
linked/nested clip intersections. Common whole-clip intersections use an isolated
wrapper; empty clips become fully transparent masks. Curve union uses the same
Pure Rust topology library as the fork's path operations, with explicit errors
instead of its silent-empty failure fallback. Multi-shape topology is bounded
to 16 shapes and 128 source commands; a single path retains the normal native
path budget. The finite-epsilon sweep and antialiasing are not pixel-equivalence
claims. A clip applying to one branch before sibling union uses an expression
tree, preserving `(A intersect C) union B` association in one bounded topology
sweep. The fallback admits at most 256 expression nodes with shared traversal
and depth budgets; simple paths and common clip chains keep their prior fast
paths. It does not allocate an expanded tree of intermediate Boolean polygons.

SVG masks/filters, non-normal blends, radial/pattern paint, miter-clip joins and
numerically unrepresentable transforms return explicit errors. Fractional
content extents are rejected; composition extents are integer pixels. Compositions
need Scene 5+, and imported sRGB gradients need Scene 33; no automatic scene
upgrade occurs. The existing 1 MiB edit-request limit and scene/path/surface
budgets still apply, so some large otherwise valid paths cannot be edited in
this Inspector yet. Existing scene composition-count, nested-depth, surface and
expanded-work limits apply to the generated graph in addition to import budgets.

## Film composition behavior

The code-first `Film` SDK lowers sequences and parallel films into native
isolated compositions. Each child keeps its local clock, layers, masks, camera
and effects. Sequence children keep their own backgrounds. Parallel paints its
first root background once, preserves that first child's nested backgrounds,
and suppresses later children's backgrounds recursively. Fade/wipe nested in
an overlay that suppresses their required opaque backgrounds are rejected.

Fade and wipe currently require provably opaque child surfaces. Fade keeps the
outgoing surface opaque and fades the incoming whole surface; wipe masks only
the incoming surface to avoid an alpha dip at antialiased edges. This follows
native linear compositing, not the encoded-RGB frame transition helper. Slide
and zoom act on whole groups; zoom retains the existing top-left anchor.
Overlap intervals are half-open: the end key belongs to the first frame after
overlap. Authored child transform/opacity tracks are retained independently.

Adding `background()` after grouping changes the root background, not nested
shots. Adding `camera()` then projects group instances; child cameras stay
inside their visual. Grouped audio is still unsupported. Child keyframes beyond
their own film duration are rejected explicitly instead of being silently
trimmed; old flattened parent acceptance is not preserved for those inputs.
Composition count/depth and layer limits apply. The compiled JSON hierarchy
has changed; callers must not assume child layers are root layers.

## Evidence

Historical vector validation records source and verification scope.
