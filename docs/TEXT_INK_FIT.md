# Bounded text ink measurement and candidate fitting

`Renderer::measure_text_ink` uses the same pinned-font shaping and glyph bitmap
path as static text rendering and returns the conservative union of nonempty
glyph bitmap rectangles in the layer's **untransformed local coordinates**.
`Renderer::fit_text_ink` tests a descending, evenly spaced grid of 2–32 sizes
and returns the largest tested size whose bitmap union width fits the text's
`max_width` and whose bitmap union height fits a caller-supplied limit. It
returns `None` if no candidate fits. This is a discrete search, not a proof of
the largest possible continuous size. No scene or layer is changed.

The input is bounded to 512 Unicode scalar values and existing glyph/font/cache
limits still apply. Missing fonts/glyphs, invalid numbers and excessive search
sizes fail. Empty ink, such as spaces, returns no ink bounds. Bounds include
entire bitmap rectangles and may include transparent pixels, so they are a
conservative geometric proxy rather than exact painted coverage.

The reported width and height are **extents**, not coordinates relative to the
layout origin: align the returned left/top as part of placement. Empty lines,
leading/trailing whitespace, line boxes and advance widths are not included.
Layer/composition transforms, animation, rigging, effects, gradients and masks
are not included. Thus a candidate is not a guarantee that the final rendered
scene fits a visual safe area or is readable; typography and motion still need
review. The search is not automatic recipe reflow or an assertion of human
acceptance.

The CLI exposes this without adding or changing MCP tools:

```sh
rve text-fit examples/portrait-recipes/harbor.scene.json \
  --composition c.r.harbor.headline --layer r.harbor.headline.title \
  --max-height 88 --min-size 12 --max-size 60 --steps 25
```

The JSON contains the current ink bounds, optional candidate, number of tried
sizes, exact requested range and a scope warning. A missing layer/composition,
non-text layer or invalid bounds returns an error. Use the returned size only
after separately checking its alignment and final scene; this command never
rewrites source files.

For a more conservative static layout check, add `--layout-box`. The renderer's
`measure_text_layout` and `fit_text_layout` combine glyph bitmap rectangles with
COSMIC's shaped visual line heights and positioned glyph advances. Explicit
blank lines contribute height and space glyphs contribute advance. The fit
returns an `align_offset` that aligns the local box's left/top to an origin;
apply it separately at the desired box location. A fitting candidate satisfies
both the layer's `max_width` and the requested height for that local box. The
same 512-scalar and 2–32-candidate limits apply, and the search is discrete.

Line boxes are shaped layout metrics, not a universal typography guarantee.
Transforms, parent compositions, clipping, shadows/effects, masks, animation,
optical appearance and human readability remain outside this check. The API
does not rewrite source, and the returned local offset is not automatically
composed through a scene hierarchy. Mixed scripts and different font fallback
configurations still need representative validation.

At source commit `4210075`, the documented command for the Harbor title chose
size 44 on trial 9 of 25; the measured ink extent was 222×86 local units.
Its bounds were approximately `[0, 13.572, 222, 99.572]`, demonstrating why
an 88-unit extent does not by itself place the ink inside a box starting at
zero. The pinned debug CLI, exact JSON and SHA-256 identities are retained in
`artifacts/text-ink-fit-study/`. Focused tests compare measured rectangles to
actual CPU and Apple M4 Metal output with a one-pixel filtering allowance;
they do not cover every font, script, transform or device.

At source commit `97e438d`, running the same Harbor title and 88-unit height
with `--layout-box` selected size 34 on trial 14; its two visual line boxes and
ink occupied 171.36×85 local units and required zero origin offset. The current
original title's local layout box is 94.5 units high. This differs intentionally
from the earlier ink-only candidate: line height is part of the newer constraint.
The pinned binary, JSON, input hashes and source commit are retained in
`artifacts/text-layout-fit-study/`. Focused tests cover explicit blank lines,
space advances, Turkish and Arabic shaping, independent CPU and Metal ink
coverage, nonmutation and search bounds; they do not establish every font or
script's behavior.

## Apply a static root text box

`fit-text-box` selects a discrete layout-box candidate, updates the selected
root text's font size and wrapping width, and applies the returned alignment
offset at an authored canvas-space box. It publishes a new scene next to the
input scene, keeping relative asset paths valid and rejecting existing outputs,
source/input aliases and reserved storage destinations.

The target may have karaoke coloring when its geometry is otherwise static.
The fit preserves its cue bindings and sample times, and rechecks the resulting
font-shaped cluster boundaries before publication. Karaoke colors and opacity
do not expand the measured geometry. Opacity-only tracks are accepted and
preserved; position, scale or rotation tracks, text motion, masks and effects
remain outside the supported fit.

```sh
rve fit-text-box scene.json --layer title --x 24 --y 20 --width 240 --height 96 \
  --min-size 12 --max-size 48 --steps 25 --output fitted.json
rve preview fitted.json --frame 0 --output fitted.png
```

The application path requires geometrically static text with unit scale, no
rotation, owner camera, position/scale/rotation animation, mask or paint-expanding
modifiers, and a scene
without whole-scene or managed-instance recipe ownership. It preserves the
text's color, opacity and visibility interval. Detach managed content before
using this explicit standalone edit. A missing fitting candidate fails before
publication; the source is unchanged. The Rust API
`rve_project::text_box::prepare_static_text_box` prepares the same edit without
writing a file. Publication validates serialized source before creating the
new scene.

This bounds the selected static root shaped-layout/glyph box, rather than all
scene content or optical readability. It does not reflow recipes, animate the
box, fit composition instances through parent transforms, choose a continuous
optimal font size, or establish human visual acceptance. The existing
read-only `text-fit --composition` command now measures using that definition's
ordered font scope, so child-only font namespaces work for both ink and layout
diagnostics.

The application command also accepts `--composition ID`. This selects a shared
definition and interprets the target rectangle in that definition's local canvas,
using its ordered font scope. The edit affects every instance of the definition;
caller transforms, cameras and clipping can change its root-space appearance.

```sh
rve fit-text-box scene.json --composition card --layer title \
  --x 12 --y 8 --width 96 --height 54 --min-size 8 --max-size 32 \
  --output fitted-card.json
```

The selected owner must have no camera, and the same static-text and ownership
restrictions apply. The command changes only the selected layer in the selected
definition; the default still selects root text. This bounds local layout and
glyph boxes rather than proving a final safe area through arbitrary instance
transforms. A missing definition or a rectangle exceeding its local canvas fails
before publication.

### Place the fitted block inside its box

`fit-text-box` accepts `--horizontal-align start|center|end` and
`--vertical-align start|center|end`. Both default to `start`, preserving the
existing top-left placement. For example, add `--horizontal-align center
--vertical-align end` to place a title at the bottom center of its box.
These controls place the complete shaped block (including blank lines and
glyph overhangs); they do not change paragraph alignment or individual line
alignment. The same controls apply in a selected composition's local canvas.
The CLI reports non-default placement in its `alignment` field.

## Inspect caption hold time

`rve styles caption-reading LAYOUT REQUEST --max-scalars-per-second N` validates
an existing caption-window recipe and request, then reports each caption's
full-opacity hold `[settle, out)` in root frames and compares its text against
the caller-selected 1–1000 Unicode-scalar-per-second limit. Frame rate and
threshold comparison use integer arithmetic, so fractional frame rates and exact
threshold ties are not rounded. The report includes spaces and combining marks;
Unicode scalar values are not grapheme clusters or shaped glyphs.

Add `--max-graphemes-per-second N` to also report Unicode extended grapheme
clusters and compare them with an independently chosen limit from 1 to 1000.
The extra metric includes whitespace and uses exact rational frame arithmetic.
A cluster is not necessarily a glyph, word, or a unit of reading effort; neither
threshold is a universal readability guarantee. Without the option, the JSON
report retains its existing scalar-only shape.

This is an authored timing estimate, not a guarantee of visible or readable
text. Overlapping panels, clipping, size, font, script, animation, screen and
human reading differences are not assessed. A limit is a user-selected review
threshold, not a universal accessibility standard. The command reads inputs and
prints JSON; it does not write or change the scene or request.

## Fit generated caption panels

For caption-window layouts, `rve styles caption-safe-area` saves an adapted,
editable layout using normalized canvas coordinates `[x, y, width, height]`.
The rectangle must be finite, positive and entirely inside `[0, 1]²`. Pass the
adapted layout to both `styles captions` and `styles fit-captions`; this keeps
source verification consistent and leaves the original layout unchanged.
The output uses the existing version-1 caption layout fields; the rectangle is
supplied as CLI arguments and does not alter the frozen Compiler1 schemas.

```sh
rve styles caption-safe-area windows.layout.json --x 0.1 --y 0.1 \
  --width 0.8 --height 0.8 --output windows.safe.json
rve styles captions windows.safe.json --output caption.recipe.json
rve styles compile caption.recipe.json windows.request.json --output scene.json
rve styles fit-captions scene.json windows.safe.json windows.request.json \
  --min-size 6 --max-size 40 --output fitted.json
```

The mapping applies independent horizontal and vertical scales to the panel
position, size, padding and its linear entrance/exit envelope. Font size and
panel radius use the horizontal canvas scale, as in the original layout; an
unequal rectangle can alter their visual proportions. This controls the panel
envelope only: it does not guarantee text, glyph overhangs, effects, strokes,
other layers, transformed instances or occlusion stay inside the safe area.
Use fitting and previews at the target aspect ratio, then obtain human review.
The output is created exclusively; existing files are never replaced.

`rve styles fit-captions SCENE LAYOUT REQUEST --min-size N --max-size N
--steps N --output NEW_SCENE` derives the panel-local text boxes and semantic
caption targets from the supplied caption-window layout and request. It first
recompiles the supplied sources and requires the input scene to match that
expanded scene exactly, including explicit Scene20–23 migration. Both the
direct compiled representation and the deterministic legacy write/reopen then
migrate representation are recognized; no numeric tolerance is applied.
It uses the captured project fonts and fits all captions atomically using the
existing shaped-layout and glyph-bitmap batch. A missing candidate, stale source,
modified scene or existing output fails before publication. Horizontal and
vertical alignment default to center and can be set separately.

```sh
rve styles fit-captions scene.json windows.layout.json windows.request.json \
  --min-size 6 --max-size 40 --steps 17 --output fitted.json
```

The output is a standalone scene, not a source-recomposable recipe receipt.
Legacy scenes are migrated to Scene20 for exact fitted-coordinate readback;
Scene20–23 inputs keep their version. Fits are local to the panel and use the
same linear parent movement as its rectangle. This does not establish optical
readability, occlusion by other layers, arbitrary transforms, or human approval.
Changing a font file after fitting can invalidate the measured result.

The opacity-only regression
checks the hidden and visible endpoints, preservation of the track, and
rejection of position animation. A CLI isometric example also fits an
opacity-animated title; these cases do not cover arbitrary parent transforms.

The Scene23 caption-fit regression
covers both the CLI migration path and exact rejection of stale text and a
nearby altered coordinate. It does not establish visual readability.

The grapheme timing regression
checks combined characters and exact rate boundaries. It is an authored timing
estimate, not a human-readability verdict.
