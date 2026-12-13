# Native motion graphics authoring

A motion document is one small JSON file that describes a video: a canvas,
ordered scenes, and elements with motion. `rve motion compile` turns it into a
native scene, which the deterministic CLI validates, previews and renders.
`rve-motion` is this compact authoring layer above the engine's scene
contracts; an agent writes the document instead of hand-written scene JSON.

Every field, its unit and its limit is listed on one page in
[MOTION_REFERENCE.md](MOTION_REFERENCE.md), printed by `rve motion reference`
(`rve motion reference layout` prints one section). Read it first. This
document explains how each area behaves and does not repeat the field tables.

This is not a browser, HTML or GSAP implementation. There is no DOM, no
JavaScript runtime, no Chrome capture and no external motion library. Motion is
evaluated by the Rust animation and scene pipeline.

## Workflow

```sh
rve motion templates
rve motion init project/ --template title --style paper
rve motion inspect project/motion.json           # lint, writes nothing
rve motion compile project/motion.json --output project/scene.json
rve validate project/scene.json
rve preview-sheet project/scene.json --range 0..90 --count 4 --columns 4 --output sheet.png
rve render project/scene.json --output out.mp4
```

`compile` without `--output` writes next to the input with a `.scene.json`
extension. The standalone `rve-motion` binary exposes the same compile, inspect
and init commands for agents that prefer a small dedicated executable.

The compiler validates its own references and timing, and the result still
passes the normal scene admission path; it does not bypass asset, font, budget
or renderer contracts. The CLI compiler emits the current scene schema version for all supported
features, including clips, audio rates, crossfades and pivots.

Paths have two roots. `font.path`, `assets[].path` and
`audio_timeline.assets[].path` are relative to the **output scene** file.
`audio.path` and `component_files` are relative to the **input motion
document**. Keeping `motion.json`, `scene.json` and `assets/` in one directory
makes both roots the same. Compilation does not copy or generate files.

`inspect` resolves fitted assets and fonts against the input directory. To
inspect against the asset root of a later compile, pass the prospective output:
`rve motion inspect input/motion.json --output output/scene.json`. Inspection
never writes or replaces that file and does not check that it is writable.
Both `rve` and `rve-motion` accept the option.

There is no live preview surface or GUI timeline. Preview means deterministic
still frames, contact sheets or a rendered review clip.

## Document and canvas

The root declares the canvas (`width`, `height`, rational `fps`), a
`background` colour, the `theme` tokens, exactly one `font` and the ordered
`scenes`. The origin is the top-left corner of the canvas and `y` grows
downward. This is a complete document; the fragments in the rest of this file
fit into it at the place each section names.

```json
{"format_version":1,"name":"hello","width":640,"height":360,
 "fps":{"numerator":30,"denominator":1},"background":"#0b0b0f",
 "theme":{"text":"#f5f5f0","accent":"#ffb76b","muted":"#8a8f98"},
 "font":{"path":"assets/NotoSans-Regular.ttf","family":"Noto Sans"},
 "scenes":[{"id":"intro","duration_frames":90,"elements":[
   {"id":"title","kind":"text","text":"Hello","size":64,"x":48,"y":96,
    "color":"text","enter":{"kind":"slide_up","duration_frames":18}}]}]}
```

## Scenes and timing

All times are whole frames. A scene plays for `duration_frames`, and fields
inside a scene (element windows, `animate`, `keyframes`, captions, `count`) use
that scene's local clock starting at 0. The composition `camera`, a top-level
`rig` and `audio_timeline` tracks count from the start of the video. A
component has its own clock, starting when each instance becomes visible.

Scenes play in order. A scene with an incoming transition of `n` frames starts
`n` frames before the previous scene ends, so the two overlap and the video is
shorter than the sum of the durations by every overlap: three 90-frame scenes
with two 15-frame transitions last 240 frames. Sound timed to absolute frames
must account for this; use hard cuts or add the overlaps back. The transition
length is `transition.frames`, or `transition_frames` when that is absent; 0
is a hard cut. It must be smaller than the scene's own duration and not longer
than the previous scene. The kinds are described under
[Transitions](#transitions-and-the-shader-timeline).

```json
{"scenes":[{"id":"a","duration_frames":90,"elements":[
    {"id":"a-box","kind":"rect","x":40,"y":40,"width":200,"height":120,"color":"accent"}]},
  {"id":"b","duration_frames":90,"transition":{"kind":"slide_left","frames":15},"elements":[
    {"id":"b-box","kind":"rect","x":40,"y":40,"width":200,"height":120,"color":"muted"}]}]}
```

Root scene element IDs are unique across all scenes.

## Elements

Elements are painted in document order; later ones are on top. Positions are
canvas pixels (component pixels inside a component).

### Visibility windows

`start_frame` and `end_frame` give a half-open window in scene-local frames:
the element is visible at `start_frame` and absent at `end_frame`. Missing
endpoints default to 0 and the scene duration. A window must be nonempty and
inside the scene. `enter` and `exit` are anchored to the window and must fit
inside it; `animate` and `keyframes` stay on the scene clock and are not offset
by the window start. Automatic scene transitions use the scene clock when the
window intersects them.

```json motion-element
{"id":"note","kind":"rect","x":40,"y":40,"width":120,"height":60,"color":"accent",
 "start_frame":20,"end_frame":70,"enter":{"kind":"fade","duration_frames":8},
 "exit":{"kind":"fade","duration_frames":8}}
```

`"repeat": n` (at most 255) on an element with `end_frame` replays its window
`n` more times back to back. Each play is a separate layer named
`<id>-loop-<k>` with its `animate` and `keyframes` frames shifted; entrance and
exit replay with it. All plays must fit in the scene. It is not available
inside component definitions, and chains and signals address the first play
only.

```json motion-element
{"id":"blink","kind":"circle","x":320,"y":180,"radius":20,"color":"accent",
 "start_frame":0,"end_frame":20,"repeat":2,"enter":{"kind":"fade","duration_frames":5}}
```

### Text

`x`/`y` is the top-left corner of the text box. `size` is the font size in
pixels; the text wraps at `max_width` and `\n` breaks lines. Text is
left-aligned; to centre a block use a [stack with `place`](#layout). All text
uses the document font.

### Rect and circle

A `rect` is positioned by its top-left corner and needs positive `width` and
`height`; `radius` rounds the corners. A `circle` is positioned by its
**centre** and extends `radius` from it.

```json
{"scenes":[{"id":"shapes","duration_frames":60,"elements":[
  {"id":"card","kind":"rect","x":40,"y":40,"width":200,"height":120,"radius":16,"color":"muted"},
  {"id":"dot","kind":"circle","x":400,"y":100,"radius":40,"color":"accent"}]}]}
```

### Vector

A `vector` draws any path: lines, cubic curves, fill or stroke. `x`/`y` is the
top-left origin of the layer and the path coordinates are layer-local pixels.
The reveal and morph clocks are relative to the layer start. Layer colour,
gradients, transforms and windows apply. A curve is a vector, not a stack of
rectangles:

```json motion-element
{"id":"curve","kind":"vector","x":40,"y":40,"color":"accent",
 "shape":{"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},
   {"type":"cubic","control1":[30,0],"control2":[40,60],"to":[80,60]}]}},
  "fill":false,"stroke":{"width":4},"reveal":{"keyframes":[
   {"frame":0,"range":{"start":0,"end":0}},{"frame":29,"range":{"start":0,"end":1}}]}}}
```

The full shape grammar, stroke constraints, morph topology and resource limits
are in [VECTOR.md](VECTOR.md). A named SVG path needs a declared SVG asset and
is checked against the captured asset bytes when the compiled project is
opened; compilation validates the scene structure only.

### Image, SVG, video clip and component

`image`, `svg` and `video_clip` elements show a declared asset inside a box
whose top-left corner is `x`/`y` and whose size is `width` × `height`; see
[Assets, images and clips](#assets-images-and-clips). A `component` element
places an instance of a reusable definition with its top-left corner at
`x`/`y`; see [Components](#components-and-component-files).

### Code

`"kind":"code"` builds editable text layers on a column grid from `text` and
`size`, with the top-left corner at `x`/`y`. `language` is `plain`, `rust` or
`json`. Options are `line_numbers`, `tab_width`, `cell_width`, `line_height`,
`padding` and `syntax_palette`, whose keys are `text`, `keyword`, `string`,
`comment`, `number` and `line_number`. The compiler measures glyph bounds and
baselines in the project font and chooses a cell width that fits; an explicit
width smaller than the measured glyph is rejected. The node is meant for short
listings: 128 lines, 512 columns and 2,048 generated glyphs. The grid supports
precomposed Latin, Greek and Cyrillic letters and selected symbols. Joining
scripts, bidi controls, combining marks and emoji sequences need shaping across
cells and produce a diagnostic.

```json motion-element
{"id":"listing","kind":"code","x":40,"y":40,"size":18,"language":"rust",
 "line_numbers":true,"text":"fn main() {\n    let n = 42; // answer\n}"}
```

### Latex

`"kind":"latex"` lays out `text` as a mathematical expression with the
top-left corner at `x`/`y`. Braces group terms. The native layout handles
superscripts, subscripts, fractions, square roots and the supported Greek
letters and operators, measuring the project font's glyph bounds and first
baseline to align the pieces. Fraction and radical rules are editable rectangle
layers. Literal atoms support precomposed Latin, Greek and Cyrillic letters,
ASCII and mathematical symbols. Arbitrary macros, TeX environments, external
typesetters, contextual scripts, combining marks and emoji are outside the
input grammar and are rejected. The project font must contain every glyph
used, including the radical sign for a square root; otherwise compilation
fails with "missing glyph in layer probe".

```json motion-element
{"id":"formula","kind":"latex","x":40,"y":200,"size":36,"text":"\\frac{1 - e^{-5t}}{1 + \\alpha^2}"}
```

Code and latex nodes become native components. The outer ID, transform,
opacity and animation remain available for later motion edits.
[code-and-formula.motion.json](../examples/handoff-visual/motion/code-and-formula.motion.json)
uses both with nested scheduling. Run `dev/check-visual-goldens` to compare its eight CPU reference frames at zero tolerance.

## Colour, theme tokens and gradients

A colour is a theme token, `#RRGGBB`, `#RRGGBBAA`, `hsl(h,s,l)` /
`hsla(h,s,l,a)` or an `[r,g,b,a]` float array. HSL values are plain numbers:
hue in turns (0.5 is cyan, it wraps), the others in 0..1; CSS degrees and
percent signs are rejected. The tokens are `text`, `accent`, `muted` and every key
of `theme.colors`, whose values must be concrete colours. Colours inside
`effects` are always float arrays.

`theme.durations` (whole frames) and `theme.easings` (easing names) define
motion tokens usable as `duration_frames` and `easing` on `enter` and `exit`,
in scenes and component definitions. They are substituted before typed
compilation; `animate`, `keyframes` and `reveal` do not take tokens.

```json
{"theme":{"text":"#f5f5f0","accent":"#ffb76b","muted":"#8a8f98","colors":{"surface":"#1c1f26"},
          "durations":{"quick":8},"easings":{"snappy":"back_out"}},
 "scenes":[{"id":"tokens","duration_frames":60,"elements":[
   {"id":"panel","kind":"rect","x":40,"y":40,"width":200,"height":100,"color":"surface",
    "enter":{"kind":"pop","duration_frames":"quick","easing":"snappy"}}]}]}
```

An element's `gradient` is layer-local paint multiplied with the content and
the layer `color`. Coordinates are layer-local pixels. A linear gradient has
`start` and `end`; a radial one has `center` and `radius`. There are 2–16
stops with strictly increasing offsets in [0,1], each coloured like any other
colour. Stops interpolate in linear-premultiplied colour. An omitted layer
colour defaults to white when a gradient is present, including for text.
Variable bindings can replace individual stop colours or offsets.

```json motion-element
{"id":"band","kind":"rect","x":40,"y":40,"width":400,"height":80,
 "gradient":{"type":"linear","start":[0,0],"end":[400,0],
   "stops":[{"offset":0,"color":"accent"},{"offset":1,"color":"#2244ff"}]}}
```

The gradient follows the element's transform and visibility window. On a
fitted image or SVG, a linear gradient is projected so the authored
coordinates are preserved, including for fractional boxes. A radial gradient
stays circular when the fitted viewport correction is unequal: the compiler
uses a uniform parent scale and a child-space box mask. That mask and the
different viewport sampling can change interior and edge pixels relative to an
unpainted fitted composition, so the two paths are not pixel-identical. Both
original and transformed gradient coordinates must satisfy the scene resource
limits. An unfitted image or SVG, or a PNG with `fit: "fill"`, uses the direct
layer.

Straight-alpha frames can keep nonzero RGB bytes where alpha quantizes to
zero, and hidden RGB can differ between the masked and direct paths. Consumers
must respect alpha. The native AV1 path flattens using alpha.

## Motion

### Enter and exit presets

`enter` plays at the start of the element's window after `delay_frames`;
`exit` always ends with the window. The kinds are `fade`, `slide_up`,
`slide_down`, `slide_left`, `slide_right`, `scale_in`, `scale_out`, `pop`,
`rotate_in`, `rotate_out` and `none`. `distance` is pixels for slides and
degrees for rotations. `rotate_in` and `rotate_out` animate rotation and
opacity: an `enter` starts at minus the angle and settles at zero, an `exit`
turns from zero to the angle as it fades; the angle defaults to 30.
Conflicting entrance and exit presets are rejected.

```json motion-element
{"id":"badge","kind":"rect","x":220,"y":130,"width":200,"height":100,"color":"accent",
 "pivot":"center",
 "enter":{"kind":"rotate_in","distance":45,"duration_frames":15,"easing":"back_out"},
 "exit":{"kind":"fade","duration_frames":10}}
```

### Animate and keyframes

The animatable properties are `x`, `y`, `opacity`, `scale_x`, `scale_y` and
`rotation_degrees`. `animate` is a two-point track; `keyframes` holds any
number of points. Frames are scene-local. Points are nonempty, strictly
increasing and inside the scene. Each point's easing applies from that point
to the next and defaults to `linear`; the endpoint values are held before the
first and after the last point. A property has one authored track across
`animate` and `keyframes`, and an entrance, exit or reactive track cannot
overwrite it. Aggregate points are bounded by the scene keyframe limit. Fitted
images keep their clipping while transforms animate.

```json motion-element
{"id":"mover","kind":"rect","x":10,"y":150,"width":60,"height":60,"color":"accent",
 "animate":[{"property":"opacity","from":0.2,"to":1,"start_frame":0,"end_frame":20,
             "easing":"ease_out"}],"keyframes":[{"property":"x","points":[
   {"frame":0,"value":10,"easing":"ease_out"},{"frame":15,"value":200,"easing":"step"},
   {"frame":25,"value":100}]}]}
```

### Repeat and yoyo

A `keyframes` track accepts `repeat` (extra plays after the first) and `yoyo`
(alternate direction on each repeat). The compiler unrolls them into ordinary
keyframes, and every key must still fall inside the scene. Without `yoyo` a
restart holds the end value for one frame and then snaps to the first point,
so each extra play lasts the track's span plus one frame.

```json motion-element
{"id":"pulse","kind":"circle","x":320,"y":180,"radius":30,"color":"accent",
 "keyframes":[{"property":"scale_x","repeat":2,"yoyo":true,"points":[
   {"frame":0,"value":1,"easing":"sine_in_out"},{"frame":15,"value":1.4}]}]}
```

### Easing catalogue

Easing names are accepted on entrances, exits, `animate` and keyframe points.

- `linear`, `step` (also spelled `hold`).
- `ease_in`, `ease_out`, `ease_in_out`: the engine presets.
- `ease`, `ease-in`, `ease-out`, `ease-in-out`: the CSS control points. The
  hyphenated names can have different curves from the underscore presets.
- `cubic-bezier(x1,y1,x2,y2)` with both x controls in [0,1].
- `sine`, `quad`, `cubic`, `quart`, `quint`, `expo`, `circ` and `back`, each
  with `_in`, `_out` and `_in_out`. They use the easings.net cubic-bezier
  forms, so they approximate the analytic Penner curves.
- `spring` (mass 1, stiffness 100, damping 10 over the segment's normalized
  time, the Remotion default) and `spring(mass,stiffness,damping)`.
- `elastic_out` (the native `elastic`) and `bounce_out` (the native `bounce`,
  the piecewise ease-out family of
  [motion-canvas-rs](https://github.com/PauloUbirajara/motion-canvas-rs/blob/276ff552b6111921df36846d9a7866e21c111d04/src/core/easings.rs)).
  Float precision differs from that project and exact cross-engine
  equivalence is not claimed.
- `easy_ease`, `easy_ease_in`, `easy_ease_out` and
  `temporal-bezier(out_speed,out_influence,in_speed,in_influence)`, described
  in EFFECTCRAFT_MOTION_EASING.md.

### Pivot

`"pivot":"center"` makes rotation and scale happen about the middle of the
content, while authored position tracks stay independent. It works on
rectangles, images, video clips, components, circles, text and vectors. Text
uses the renderer's shaped layout bounds (advances, wrapping and line boxes)
measured with the project font, which must be readable at compile time;
recompile after changing the font. Each counter value and resolved variable is
measured after expansion, and a text reveal pivots on the full shaped layout.
A circle pivots on its centre, a component on its canvas centre, and a vector
needs explicit positive `width` and `height`. The Enter and exit example above
uses it.

## Ordering helpers

These scene fields order entrances and exits without hand-computed delays.

- `stagger_frames`: each successive element that has an `enter` gets that many
  more frames of entrance delay, in document order.
- `chains`: lists of element IDs; in each list an entrance begins when the
  previous one ends, and the element's own `delay_frames` becomes a pause
  before it.
- `exit_stagger_frames`: each successive element that has an `exit` leaves
  that many frames after the previous one; the last keeps its end.
- `exit_chains`: ID lists; each exit begins when the previous one ends, the
  last ending with its own window.

An exit always ends with its element's window, so the exit helpers shorten the
`end_frame` of the earlier elements, which are hidden after their exit.

```json
{"id":"ordered","duration_frames":90,"chains":[["first","second"]],"exit_stagger_frames":6,
 "elements":[{"id":"first","kind":"rect","x":40,"y":40,"width":100,"height":60,"color":"accent",
   "enter":{"kind":"fade","duration_frames":10},"exit":{"kind":"fade","duration_frames":8}},
  {"id":"second","kind":"rect","x":160,"y":40,"width":100,"height":60,"color":"muted",
   "enter":{"kind":"fade","duration_frames":10},"exit":{"kind":"fade","duration_frames":8}}]}
```

### Flow

A scene's `flow` schedules whole elements. `play` addresses an element of the
same scene and sets its active duration. `all` starts its children together,
`chain` starts each child when its predecessor ends, `sequence` starts child
`i` at `i * offset_frames` relative to the group, and a finite `loop` repeats
its child. Groups nest, and the document order still controls painting.

```json
{"id":"scheduled","duration_frames":90,"elements":[
  {"id":"formula","kind":"rect","x":40,"y":40,"width":200,"height":80,"color":"muted"},
  {"id":"pulse","kind":"circle","x":400,"y":180,"radius":30,"color":"accent"}],
 "flow":{"type":"all","children":[{"type":"play","element":"formula","duration_frames":60},
   {"type":"loop","count":3,"child":{"type":"play","element":"pulse","duration_frames":20}}]}}
```

An element's first scheduled appearance keeps its ID; later appearances are
`<id>-flow-<n>`. ID collisions, overlapping appearances of one element and
windows outside the scene are errors. Flow runs after stack placement, and
scheduled elements can have entrances and exits that fit the play. An element
scheduled by flow cannot also use `repeat` or `count`. A signal bound to an
element that flow repeats is an error; bind each play explicitly.

## Layout

Scenes and components accept `stacks`. A stack sets the `x` and `y` of the
elements it lists, in order, before counter and repeat expansion; a stack
accepts element IDs and inline child stacks. Distances are pixels of the
owner's canvas.

A stack's `x`/`y` is its top-left origin. To position the whole block on the
canvas, give the stack `"place": {"x": "center", "y": "center"}` (each axis
`start`, `center` or `end`). The block is the measured bounding box including
padding; the canvas is the composition for a scene stack and the component for
a component stack. An axis left out of `place` keeps `x` or `y`; setting both
for one axis is an error, and only root stacks accept `place`.

```json
{"id":"centred","duration_frames":60,"elements":[
  {"id":"title","kind":"text","text":"Hello","size":64,"x":0,"y":0},
  {"id":"sub","kind":"text","text":"a longer second line","size":24,"x":0,"y":0}],
 "stacks":[{"direction":"column","gap":12,"align":"center",
            "place":{"x":"center","y":"center"},"elements":["title","sub"]}]}
```

**Measurement.** Text without explicit dimensions is measured with the
project font and the renderer's shaped layout bounds, so no size needs to be
given. Explicit `width`, `height` or the stack's `item_size` supply the slot
size on the corresponding axis. A circle's bounds come from its radius and a
component's from its canvas. A `count` element is measured as the union of all
its values so surrounding items stay still, and repeated timed copies inherit
the original placement. Layout uses static authored geometry; position tracks
and signals apply after it. Recompile after changing a font or a variable that
affects text. The font is resolved from the prospective output scene
directory.

**Direction, alignment and distribution.** `direction` is `row` or `column`.
`align` places each item on the cross axis inside the largest item's cross
size: `start` (the default), `center` or `end`. It centres items on each
other; `place` positions the whole block. `justify: "space_between"` needs a
finite main-axis `length` and replaces `gap` by the evenly divided free space;
items that do not fit in `length` are an error.

**Wrap.** `wrap` also needs a finite `length`. It fills each line in order,
with `gap` between items and `line_gap` (default `gap`) between lines;
`space_between` then distributes the free space within each line. Wrapped gaps
must be nonnegative, and an element larger than the available length is an
error.

**Padding and nesting.** `padding` is one nonnegative number or
`{left, top, right, bottom}`. A child stack's `x` and `y` must stay zero. Each
element ID may occur in only one stack per owner. Nesting is capped at 32
levels and the total number of stack nodes and items at 4096.

```json
{"id":"wrapped","duration_frames":60,"elements":[
  {"id":"marker","kind":"circle","x":0,"y":0,"radius":10,"color":"accent"},
  {"id":"label","kind":"text","text":"Measured\nlabel","size":20,"x":0,"y":0},
  {"id":"other-item","kind":"rect","x":0,"y":0,"width":120,"height":40,"color":"muted"}],
 "stacks":[{"direction":"row","x":48,"y":90,"length":410,
   "gap":26,"line_gap":16,"wrap":true,"align":"start","justify":"space_between",
   "padding":{"left":12,"top":8,"right":18,"bottom":4},"elements":[
     {"direction":"column","gap":5,"elements":["marker","label"]},"other-item"]}]}
```

[measured-stack.motion.json](../examples/handoff-visual/motion/measured-stack.motion.json)
shows shaped multiline text, circles and a wrapped row of nested columns.

## Text features

### Reveal and text motion

`reveal` shows a text element one shaped cluster at a time. `typewriter`
switches clusters on one after another; `fade` fades each in over
`duration_frames`. `stagger_frames` separates clusters and `start_frame`
(layer-local) delays the first. A typewriter cluster is transparent at its
scheduled onset and opaque one frame later: `start_frame` 10 with stagger 5
shows clusters at frames 11, 16, 21, 26.

```json motion-element
{"id":"typed","kind":"text","text":"Typed out","size":40,"x":48,"y":96,
 "reveal":{"kind":"typewriter","start_frame":10,"stagger_frames":2}}
```

A reveal compiles to the native `text_motion` opacity track described in
[TEXT_MOTION.md](TEXT_MOTION.md); that object can be supplied directly as
`text_motion` instead. Both apply to text only. The per-cluster paint budget
is in the reference's Limits section.

### Count

`count` animates a number linearly over scene-local frames. Text content
cannot animate natively, so the compiler emits one windowed text layer per
shown value: the element keeps its ID for the first value and later ones are
`<id>-count-<k>`. `text` is ignored. `animate` and `keyframes` tracks apply to
every layer; `enter` stays on the first and `exit` on the last, so each must
fit in that value's window (finish the entrance before the first change, or
fade with an `opacity` track). The count must end before the element's window
does. It is not combinable with `repeat`, not available inside component
definitions, and chains and signals address the first layer only.

```json motion-element
{"id":"percent","kind":"text","text":"0","size":64,"x":48,"y":96,
 "count":{"from":0,"to":100,"start_frame":10,"end_frame":40,"decimals":0,"suffix":"%"}}
```

### Captions

A scene's `captions` are timed lines with a scene-local `start_frame` and
`end_frame`. They are drawn in the theme `text` colour unless `color` is set,
at 8% of the canvas width from the left and 82% of its height from the top,
sized 5.5% of the height and wrapping at 84% of the width. With `words`, each
word is its own timed layer inside the caption window and the words are shown
one at a time; timing is authored explicitly. For a different position or
style, use ordinary text elements with windows.

```json
{"id":"spoken","duration_frames":90,
 "elements":[{"id":"bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"#101820"}],
 "captions":[{"text":"A whole line","start_frame":0,"end_frame":30},
  {"text":"two words","start_frame":30,"end_frame":80,"words":[
    {"text":"two","start_frame":30,"end_frame":55},
    {"text":"words","start_frame":55,"end_frame":80}]}]}
```

## Effects

`effects` is an ordered array of native scene effects applied to the element,
such as blur, glow and drop shadow. Fields and limits are in
[EFFECTS.md](EFFECTS.md); the per-frame effect budget is in the reference's
Limits section.

```json motion-element
{"id":"soft","kind":"rect","x":40,"y":40,"width":200,"height":100,"color":"accent",
 "effects":[{"type":"blur","sigma":6}]}
```

## Camera and depth

A composition-level `camera` maps onto the native root camera
([CAMERAS.md](CAMERAS.md)). `x`/`y` name the canvas point shown at the canvas
centre and default to the centre, so an empty camera is the identity. `zoom`
and `roll_degrees` complete it. Tracks use the element `keyframes` form
(including `repeat` and `yoyo`) for `x`, `y`, `zoom` or `roll_degrees`, one
per property, with frames counted from the start of the video. The compiled
camera is perspective at z −1000 with focal length 1000 and painter layer
order. A scene element accepts `"depth": z`: +z is farther, so it moves and
scales less; it needs the camera. The camera projects layer masks too,
including wipe and iris masks.

```json
{"camera":{"x":320,"y":180,"zoom":1,"roll_degrees":0,"keyframes":[
   {"property":"zoom","points":[{"frame":0,"value":1},
                                {"frame":60,"value":1.2,"easing":"ease_out"}]}]},
 "scenes":[{"id":"deep","duration_frames":90,"elements":[
   {"id":"far","kind":"rect","x":100,"y":80,"width":440,"height":200,"color":"muted","depth":400},
   {"id":"near","kind":"circle","x":320,"y":180,"radius":40,"color":"accent"}]}]}
```

## Rigs

A character rig is authored with `rig` (bones, poses, expressions, playback),
either at the top level (frames count from the start of the video) or inside a
component (component-local frames). Elements follow a bone through
`rig_attachment`, where `x`/`y` is the offset from the bone. A component
instance replaces the performance with `rig_playback`. The objects are the
native scene ones described in [RIGS.md](RIGS.md), passed through unchanged
and checked by scene validation.

```json
{"rig":{"bones":[{"id":"arm","rest":{"x":320,"y":100}}],
        "poses":[{"id":"down","bones":[]},
                 {"id":"up","bones":[{"bone":"arm","delta":{"rotation_degrees":-90}}]}],
        "playback":{"poses":[{"frame":0,"value":"down"},{"frame":30,"value":"up"}]}},
 "scenes":[{"id":"wave","duration_frames":60,"elements":[
   {"id":"limb","kind":"rect","x":-8,"y":0,"width":16,"height":70,"radius":8,
    "color":"accent","rig_attachment":{"bone":"arm"}}]}]}
```

A character is best made a component with its own `rig`: every instance
replays it, the instance can be moved, faded or given `effects` as a whole,
and `rig_playback` gives one instance a different performance.
`examples/motion-rig/motion.json` is a complete character with expressions, a
top-level rig and a second instance using `rig_playback`. The bone, pose and
expression fields, a two-bone example and the attachment rules are in the
reference's Rigs section. The `off_canvas` lint looks at the authored `x`/`y`,
so an attached element with a negative offset is reported although it is on
screen.

## Components and component files

A component is a reusable definition at the document root with its own
transparent, isolated canvas (`width`, `height`) and clock
(`duration_frames`). Its element coordinates and keyframes use that canvas and
clock. Each instance starts the clock at its own visibility start and becomes
transparent after the declared duration. Instances support the ordinary layer
transforms, windows, entrances and tracks. Definitions can use other
definitions and can carry `stacks` and a `rig`. Cycles, missing references and
resource-limit violations are rejected. Layer IDs are scoped to their
component.

```json
{"components":[{"id":"badge","width":120,"height":60,"duration_frames":60,
   "elements":[{"id":"panel","kind":"rect","x":0,"y":0,
                "width":120,"height":60,"color":"accent"}]}],
 "scenes":[{"id":"shot","duration_frames":90,"elements":[
  {"id":"first","kind":"component","component":"badge","x":20,"y":20},
  {"id":"second","kind":"component","component":"badge","x":200,"y":20,
   "start_frame":30,"playback_start_frame":7}]}]}
```

`playback_start_frame` starts an instance at that child frame while its own
transforms and transitions keep the scene clock. An omitted or zero value
leaves the output unchanged; a nonzero value creates an extra isolated
composition surface, subject to the scene resource limits and its sampling
behaviour. Offsets are whole frames.

**Parameters.** Root variable bindings change definition values for all
instances. For different values per instance, declare `variables` and
`bindings` inside the component, with JSON pointers relative to it, and pass
values through the instance's `params`. Nested component parameters can
themselves be binding targets. The typed value and scalar binding checks of
root variables apply; undeclared or mistyped values fail. The compiler expands
parameter variants into native compositions with bounded depth and count and
an 8 MiB expansion budget.

```json
{"components":[{"id":"chip","width":120,"height":60,"duration_frames":60,
   "variables":[{"id":"paint","type":"color","default":"#ffffff"}],
   "bindings":[{"pointer":"/elements/0/color","variable":"paint"}],
   "elements":[{"id":"panel","kind":"rect","x":0,"y":0,
                "width":120,"height":60,"color":"#ffffff"}]}],
 "scenes":[{"id":"shot","duration_frames":60,"elements":[
  {"id":"red","kind":"component","component":"chip","x":20,"y":20,"params":{"paint":"#ff0000"}},
  {"id":"plain","kind":"component","component":"chip","x":200,"y":20}]}]}
```

**Component files.** Definitions can be shared as JSON files listed in
`component_files`. Each file is an object with a `components` array and an
optional `component_files` array. All paths, including nested imports, are
relative to the input motion document's directory; the output location does
not change this root. Each unique file is read once, cycles and duplicate
component IDs are errors, and external definitions are resolved before root
variables and component parameters. Imports are limited to 128 files, 16
levels, 1 MiB per file and 8 MiB in total. Asset and font paths inside
definitions still refer to the compiled scene's output directory. Keep the
source files with the editable project; the compiled scene contains the
resolved definitions.

```json
{"component_files":["components/library.json"],
 "scenes":[{"id":"shot","duration_frames":60,"elements":[
  {"id":"shared","kind":"component","component":"library-badge","x":20,"y":20}]}]}
```

## Variables and bindings

Root `variables` are typed values; `bindings` write them onto existing scalar
fields addressed by JSON pointer. The CLI resolves defaults, then an optional
override object passed with `--variables`, before validating and compiling.

```json
{"variables":[{"id":"headline","type":"string","default":"Hello"},
   {"id":"title_x","type":"number","default":48},
   {"id":"tone","type":"enum","default":"warm","options":["warm","cool"]}],"bindings":[
   {"pointer":"/scenes/0/elements/0/text","variable":"headline"},
   {"pointer":"/scenes/0/elements/0/x","variable":"title_x"}],
 "scenes":[{"id":"intro","duration_frames":60,"elements":[
   {"id":"title","kind":"text","text":"placeholder","size":48,"x":0,"y":96}]}]}
```

```sh
rve motion inspect project/motion.json --variables project/values.json
rve motion compile project/motion.json --variables project/values.json --output project/scene.json
```

`values.json` is a JSON object such as `{"headline":"Merhaba","title_x":80}`.
The types are `string`, `color` (a string), finite `number`, `boolean`,
`enum`, `font` and `image`. Colour syntax is checked by the destination
field, not by the variable type. An enum has a nonempty list of unique string
options. Defaults and overrides must match their declaration. Overrides for
undeclared IDs, duplicate IDs or bindings, missing targets and incompatible
targets fail before the scene is written. Bindings replace existing scalar
leaves only, including keyframe point values and gradient stops; they cannot
modify arrays or objects, and arbitrary expressions are not supported. The
bounds are 256 variables, 4096 bindings, 8 MiB of aggregate replacement values
and 1 MiB of override input; this is not a total memory bound for the document
or the JSON parser. On Unix the override file is opened nonblocking and must
be a regular file, so a FIFO is rejected without waiting for a writer.
Resulting paths and values still undergo normal scene and project validation.

A `font` variable is a nonempty family string or an object with `name` and a
local scene-relative `source`. An `image` variable is a local scene-relative
path string or an object with `url` and optional `alt` and `fit`. A binding
selects an object field with `"field"`: `name` or `source` for a font, `url`,
`alt` or `fit` for an image; without a selector it takes `name` or `url`. The
family-string form has no `source`. An image object's `fit` takes effect only
through an explicit `fit` binding to the matching image element; a non-fill
value without such a binding fails instead of silently changing the layout,
and a string value or an object without `fit` means `fill`. `alt` can be bound
to a text field but is not exported as accessibility metadata. URL schemes and
absolute or traversing paths are rejected; nothing is fetched. File existence
and content are checked by the normal project workflow, not by variable
resolution.

```json
{"assets":[{"id":"photo","path":"assets/placeholder.png","kind":"png"}],"variables":[
   {"id":"brand_font","type":"font",
    "default":{"name":"Noto Sans","source":"assets/NotoSans-Regular.ttf"}},
   {"id":"picture","type":"image","default":{"url":"assets/photo.png","fit":"cover"}}],
 "bindings":[{"pointer":"/font/family","variable":"brand_font","field":"name"},
   {"pointer":"/font/path","variable":"brand_font","field":"source"},
   {"pointer":"/assets/0/path","variable":"picture","field":"url"},
   {"pointer":"/scenes/0/elements/0/fit","variable":"picture","field":"fit"}],
 "scenes":[{"id":"intro","duration_frames":90,"elements":[
   {"id":"photo","kind":"image","asset":"photo","fit":"fill",
    "x":0,"y":0,"width":640,"height":360}]}]}
```

This is a Rust CLI feature inspired by HyperFrames variables, not an import of
that format or of its runtime, discovery or validation behaviour.

## Signals

A root `signals` object is a versioned graph of scalar nodes whose outputs are
bound to element properties and baked into ordinary editable keyframes. Nodes
are expressions over the frame, the time in seconds, numeric variables and
other nodes; a binding names a layer, one of the six animatable properties and
a signal. A binding cannot replace an authored track on the same property.
Values are sampled at every whole frame, so nonlinear motion keeps frame-start
values rather than exact subframe curves. Stack layout runs before signals.

```json
{"variables":[{"id":"speed","type":"number","default":3}],"signals":{"version":1,"nodes":[
    {"id":"frame","expression":{"op":"frame"}},
    {"id":"speed","expression":{"op":"variable","name":"speed"}},
    {"id":"distance","expression":{"op":"multiply","left":"frame","right":"speed"}},
    {"id":"origin","expression":{"op":"constant","value":120.0}},
    {"id":"position","expression":{"op":"add","left":"origin","right":"distance"}}],"bindings":[
    {"layer":"headline","property":"x","signal":"position","interpolation":"linear"}]},
 "scenes":[{"id":"driven","duration_frames":60,"elements":[
   {"id":"headline","kind":"text","text":"Signal","size":40,"x":120,"y":96}]}]}
```

The expression list, component scopes (`motion-component-<id>`), clocks,
`rve signal-sample` and the graph limits are in
[MOTION_SIGNALS.md](MOTION_SIGNALS.md).

## Assets, images and clips

Declare existing files in the root `assets` array (`id`, `path`, `kind` of
`png`, `svg` or `clip`) and reference each ID from an element whose kind
matches. Paths are safe relative paths from the output scene's directory.
Keep assets next to the output scene or move them with the project; opening
and rendering the scene perform the normal project asset checks.

```json
{"assets":[{"id":"photo","path":"assets/photo.png","kind":"png"},
   {"id":"mark","path":"assets/mark.svg","kind":"svg"}],
 "scenes":[{"id":"media","duration_frames":60,"elements":[
   {"id":"photo-layer","kind":"image","asset":"photo","fit":"cover",
    "x":0,"y":0,"width":640,"height":360},
   {"id":"logo-layer","kind":"svg","asset":"mark","x":40,"y":40,"width":120,"height":80}]}]}
```

### Fit

An image or SVG element sets `fit` to `fill`, `contain`, `cover`, `none` or
`scale-down`. The last four preserve the source aspect ratio and centre the
result in the element box; `cover` and `none` clip overflow. Explicit SVG
`fill` stretches to the box, and PNG `fill` uses the direct layer. The other
cases use an isolated clipped child composition, so parent movement, rotation,
opacity and scale tracks continue to apply; this adds a resampling step and is
not pixel-identical to direct rendering at arbitrary scales.

Fit compilation reads and parses the source to capture its dimensions, using
the rooted asset and resource limits. The scene stores the asset path, not an
immutable source hash, so changing a source after compilation can invalidate
the captured geometry: recompile after changing assets.

### Video clips

```json
{"assets":[{"id":"footage","kind":"clip","path":"assets/footage.mp4"}],
 "scenes":[{"id":"shot","duration_frames":90,"elements":[
   {"id":"video","kind":"video_clip","asset":"footage",
    "x":0,"y":0,"width":640,"height":360,"start_frame":10,"end_frame":80,
    "clip":{"source_fps":{"numerator":30000,"denominator":1001},
            "source_start_frame":10,"source_frames":100}}]}]}
```

`clip` declares the real source frame rate and a half-open source range:
`source_frames` frames starting at `source_start_frame`. Playback maps
layer-local scene frames with exact rational rates. Scene validation checks
the declared metadata; project opening checks the captured media.

A clip whose window starts after frame zero of its scene or component starts
at its declared source frame while the parent animation is preserved. The
compiler keeps direct rasterization when every track has its knots at or after
the visibility start, a knot exactly on it, or has already reached its final
held value. When an animation segment crosses the visibility start without a
knot there, the engine keeps an independent source clock and preserves the
animation curve without an intermediate surface.

`"playback_rate":{"numerator":1,"denominator":2}` inside `clip` plays at half
speed; a zero rate is invalid. The
rate affects only the video source, not the parent animation or the audio
timeline. Some combined rates and fractional samples exceed the engine's exact
fraction representation and fail explicitly.

Clip playback needs an `rve` built with `--features clip-decode`; the default
build fails closed. The supported source is bounded 8-bit YUV420 AV1 in MP4.
[CLIP_DECODE.md](CLIP_DECODE.md) has the precise limits. Sound for a clip
comes from the audio timeline, described next.

## Audio

Two root fields deal with sound and they are independent.

**`audio`** names a PCM16 mono or stereo WAV, relative to the input document,
that is analysed and never heard. An element's `reactive` drives `scale_x` or
`scale_y` from its per-frame RMS envelope by `amount` (0 to 1, default 0.2).
The reactive property cannot also have another track. In `motion compile`
reactive elements belong to scenes, not component definitions.

```json
{"audio":{"path":"assets/beat.wav"},"scenes":[{"id":"beat","duration_frames":60,"elements":[
   {"id":"meter","kind":"rect","x":40,"y":40,"width":60,"height":200,"color":"accent",
    "reactive":{"property":"scale_y","amount":0.5}}]}]}
```

**`audio_timeline`** is the audible output, in the native
[scene audio timeline](SCENE_FORMAT.md) form. Track frames count from the
start of the video (the example needs at least 90 frames), and asset paths are
relative to the output scene. The same WAV can serve both fields if it is
present at both expected paths. Compilation validates the timeline structure
and limits; project opening captures and validates the files, so a file
changed after compilation changes the captured audio. Mixing, trims, gain,
fades, looping and channel mapping follow the scene audio contract.

```json
{"audio_timeline":{"sample_rate":44100,"channels":2,
   "assets":[{"id":"music","path":"assets/music.wav"}],
   "tracks":[{"id":"bed","asset":"music","start_frame":0,"end_frame":90,
              "gain":0.5,"channel_map":[[1,0],[0,1]]}]},
 "scenes":[{"id":"scored","duration_frames":90,"elements":[
   {"id":"bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"muted"}]}]}
```

Render with `rve render scene.json --output out.mp4 --single-file-pcm` to put
the sound in the MP4; [RENDER_MODES.md](RENDER_MODES.md) gives the option's
scope. The output is AV1 video with PCM audio; platforms that need H.264/AAC
require a conversion outside this engine.

A track's `"playback_rate":{"numerator":2,"denominator":1}` plays at double
speed. It applies after the source trim and loop, and changes
pitch as well as duration. Source word-cue projection follows the same
rational sample clock. Exact FFT sizes are resource bounded, so some unusual
rates fail explicitly during project admission. A separately authored track is
not bound to a video clip: set matching rates, windows and source trims
yourself, or use a linked track.

### Linked audio tracks

`linked_audio_tracks` derives a track's visible window and playback speed from
a video clip. Declare the audio asset in `audio_timeline.assets` and give the
matching start sample explicitly.

```json
{"assets":[{"id":"footage","kind":"clip","path":"assets/footage.mp4"}],
 "audio_timeline":{"sample_rate":48000,"channels":1,
   "assets":[{"id":"dialogue","path":"dialogue.wav"}],"tracks":[]},
 "linked_audio_tracks":[{"clip":"video","id":"voice","asset":"dialogue",
   "source_start_sample":0,"channel_map":[[1.0]]}],
 "scenes":[{"id":"shot","duration_frames":90,"elements":[
   {"id":"video","kind":"video_clip","asset":"footage","x":0,"y":0,"width":640,"height":360,
    "clip":{"source_fps":{"numerator":30,"denominator":1},
            "source_start_frame":0,"source_frames":90}}]}]}
```

Each link generates a normal editable audio track. No link is stored in the
compiled scene, so edit the motion document and recompile to change the
association. Optional fields are `source_end_sample`, `gain`,
`fade_in_samples` and `fade_out_samples`.

For a clip inside nested component instances, give the instance IDs from root
to leaf in `instance_path`, for example
`"instance_path":["first","child"],"clip":"video"`. Each reuse is a separate
instance and needs its own link. The track uses the intersection of the
ancestor and clip windows and accounts for each component's
`playback_start_frame`. `source_start_sample` is the audio sample matching the
**first frame of the resulting root window**; if an ancestor starts the
component midway through the clip, calculate that sample accordingly. Empty
intersections and unknown instance paths are errors. These are timeline
windows: opacity, occlusion and spatial transforms do not mute linked audio.

`"scene_crossfade":true` adds a linear audio fade over the root scene's
incoming and outgoing overlap windows. A clip that starts inside an overlap
begins at that overlap's current gain; the fade is not restarted at the clip
edge.
Explicit track fades stay in effect and are multiplied with the transition
gains. The linear audio curve is independent of the visual transition's
opacity, animation or easing, and when two transition windows overlap both
factors apply. There is no limiter and constant loudness for unrelated sounds
is not guaranteed.

A link does not extract embedded audio, infer matching source trims or loop
sound, and it does not check that the separate file has the same content or
length as the video. Audio past its end pads with silence, and video outside
its declared range follows the clip behaviour. Audio boundary times use
floored output samples. Only forward, offset
component playback is covered; reverse, repeated or nonlinear component time
mapping is not a supported link contract.

## Transitions and the shader timeline

### Transitions in `motion compile`

`motion compile` flattens all scenes into one scene and builds each transition
from layer tracks and masks. An incoming scene names its kind in
`transition.kind`; with only `transition_frames` the kind is `fade`. A
`transition` object without `kind` is an error on this path.

- `fade` dips through the background: outgoing elements fade over the first
  half of the overlap, and incoming entrances begin in the second half, plus
  their own entrance delay. It can therefore show several background-only
  frames.
- `slide_left`, `slide_right`, `slide_up`, `slide_down` add horizontal or
  vertical transform tracks, and `zoom` / `zoom_out` add scale tracks
  (incoming 1.1→1 or 0.9→1), when those properties are free. Otherwise the
  compiler falls back to the fade instead of corrupting an authored track.
- `wipe_left`, `wipe_right`, `wipe_up`, `wipe_down` are named as in
  `rve-compose` (`wipe_left` reveals from the left edge). Every layer of the
  incoming scene gets a canvas-sized rect mask that slides on over the
  overlap, and every layer of the outgoing scene the complementary mask
  sliding off; no automatic fade is added. Explicit `enter` and `exit` presets
  still run. A scene that is wiped in and out along the same axis needs the
  two overlaps not to intersect. A fitted image keeps its inner clip; the wipe
  mask is on the outer layer.
- `iris` gives every incoming layer a circle mask centred on the canvas whose
  scale grows 0→1 over the overlap (radius: half the canvas diagonal), and
  every outgoing layer the same circle inverted; no automatic fade is added. A
  layer has one mask, so a scene cannot be irised on one boundary and irised
  or wiped on the other; that is a compile error.

```json
{"scenes":[{"id":"a","duration_frames":60,"elements":[
    {"id":"a-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"muted"}]},
  {"id":"b","duration_frames":60,"transition":{"kind":"wipe_left","frames":12},"elements":[
    {"id":"b-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"accent"}]},
  {"id":"c","duration_frames":60,"elements":[
    {"id":"c-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"muted"}]},
  {"id":"d","duration_frames":60,"transition":{"kind":"iris","frames":12},"elements":[
    {"id":"d-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"#2244ff"}]}]}
```

`transition.ease` and `transition.accent` belong to the shader path below and
are rejected here.

### Shader transitions with `compile-timeline`

`rve motion compile-timeline motion.json --output timeline.json` produces a
version-3 transition timeline and one editable scene document per input scene,
joined by shader transitions. `--variables values.json` applies the same
variable bindings as `motion compile`. Input and output must share a
directory, which remains the asset root. Existing destinations are never
overwritten. Scene files are published before the manifest; a failure can
leave scene files without a manifest and reports the failure. An animated root rig, a rig with expression parts, or an
animated root camera uses the assembled timeline clock in each scene document.
The manifest selects the scene's window using `start_frame`, so poses,
expressions and camera tracks keep their global frame and subframe positions
through cuts and shader overlaps. Root signals and audio-reactive tracks follow
the same clock. A root rig expression can target layers in different scenes;
each generated scene keeps the parts belonging to its own layers.

```json
{"scenes":[{"id":"a","duration_frames":60,"elements":[
    {"id":"a-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"muted"}]},
  {"id":"b","duration_frames":60,
   "transition":{"kind":"whip-pan","frames":15,"ease":"none"},"elements":[
    {"id":"b-bg","kind":"rect","x":0,"y":0,"width":640,"height":360,"color":"accent"}]}]}
```

The kinds are `whip-pan`, `cinematic-zoom`, `gravitational-lens`,
`chromatic-split`, `flash-through-white`, `sdf-iris`, `ripple-waves`,
`light-leak`, `ridged-burn` and `crossfade`. For iris, ripple, light leak and
ridged burn an optional per-boundary `"accent":"#f04010"` sets the palette;
see [TRANSITION_TIMELINE.md](TRANSITION_TIMELINE.md) for palette,
compatibility and the export commands. A crossfade is `{"frames":15}` or a
`transition_frames` value without a `transition` object; it is emitted as an
explicit `crossfade` and defaults to `power2.inOut`, with `"ease":"none"` for
linear timing. When `kind` is omitted, unrecognized transition fields are
rejected so a typo cannot silently select a crossfade. Zero frames is a cut.
An overlap must fit both scenes and three scenes cannot overlap. There are at
most 64 scenes and 64 MiB of compiled scene documents. The layer-transition
kinds of `motion compile` are a separate vocabulary.

Audio on this path:

- A declared `audio_timeline` becomes a separate global audio scene. Its track
  positions stay on the timeline's frame/sample clock and visual transitions
  do not fade it.
- `linked_audio_tracks` may target root clips or nested component instances;
  their windows are mapped to the global clock, with optional
  `scene_crossfade` using the shader overlap. Referenced root IDs must occur
  in exactly one authored scene.
- Reactive tracks are compiled from `audio.path` on the global frame clock,
  including overlaps. They affect `scale_x`/`scale_y` on root elements and,
  on this path, on component elements. Reused and nested components receive
  separate bounded variants for their instance clocks, including
  `playback_start_frame`, which can consume additional composition and
  keyframe budget.
- The analysis source is captured in bounded disk-backed storage before
  analysis and kept as a protected project input in the timeline manifest. It
  must remain present when the timeline is opened.

The path uses exact rational frame/sample boundaries and supports the native
WAV reader's admitted PCM formats. The shared project-asset opener anchors
paths to directory descriptors on Unix; its non-Unix fallback has a
path-resolution/open race. Non-Unix hard-link aliases are not recognized by
the early source-identity check; output publication independently refuses to
replace an existing file.

## Templates and styles

`rve motion init DIR --template T --style S` writes a ready-to-compile project
with the bundled Noto Sans font and its OFL license. `rve motion templates`
lists both sets.

| Motion preset | Available names |
|---|---|
| Templates | `title`, `statement`, `product`, `kinetic`, `lower-third`, `list`, `onetake`, `collage`, `hand-drawn`, `story-short`, `math-explainer`, `data-viz`, `code-explainer`, `kinetic-type`, `architecture`, `changelog`, `terminal-demo`, `audiogram`, `comparison`, `breakdown` |
| Styles | `ember`, `paper`, `ink`, `signal`, `moss`, `noir`, `blueprint`, `terminal`, `watercolor`, `collage`, `documentary`, `risograph`, `bauhaus`, `isometric`, `storybook`, `archival`, `neon-grid`, `editorial`, `cinema-warm`, `clay` |

The default style is `ember`. The kinetic template staggers entrances and
reveals text before a left wipe. The lower third uses a centre-pivoted pop and
chains the entrance and exit. The list places staggered items in a column.

[The agent motion demo](../examples/agent-motion-demo/README.md) is a
three-scene project with slide and zoom transitions, word-level captions and a
reactive WAV rule.

## Lint diagnostics

`inspect` and `compile` report warnings in the summary; they do not stop
compilation.

| Code | Meaning |
|---|---|
| `empty_scene` | A scene has no elements and no captions. |
| `off_canvas` | An element's origin is outside the canvas. |
| `text_too_large`, `text_width` | Text taller than the canvas, or `max_width` wider than it. |
| `oversized_rect` | A rectangle exceeds the canvas. |
| `low_text_contrast` | Solid text colour has a contrast ratio below 3 against the background. |
| `gradient_text_contrast_unchecked` | Text has a gradient; the solid-colour check does not apply, review it visually. |
| `never_visible` | Base opacity 0 with no opacity track above 0, or blank text. |
| `entrance_fills_window` | Entrance delay plus duration reaches the end of the element's window, so it is never seen at rest. A longer entrance is a compile error. |
| `stack_overflow` | A stack's block extends beyond the canvas, using the same sizes as placement. |
| `caption_overflow` | A caption ends after its scene. |

A document with `signals` also gets the informational `signals_compiled`.

## Limits

Budgets that surface late (effect work per frame, per-cluster text reveal,
unrolled keyframes, preview sheet size) are measured in the
[Limits section of the reference](MOTION_REFERENCE.md#limits). Limits that
belong to one feature are stated with that feature above. `rve validate`
passing does not prove that a frame can render; look at a preview sheet.

## Legacy agent compiler

MCP exposes a frozen compiler as the typed `compile_motion` tool. It accepts
the compact composition inline, writes a root-relative Scene18 file, returns
the summary and diagnostics, and leaves preview, render and job control to the
other MCP tools. Its input is the subset that existed when it was frozen:
canvas, theme `text`/`accent`/`muted`, font, scenes with `fade`, slide and
zoom transitions, `text`, `rect` and `circle` elements, the non-rotating
`enter`/`exit` presets, two-point `animate`, captions, and `audio` with
`reactive`.

Everything else in this document is accepted only by the `rve motion` CLI
(and `rve-motion`), and the frozen compiler rejects it: assets, images, SVG,
vectors, clips, components and component files, code and latex nodes, element
windows, `keyframes`, gradients, `effects`, `pivot`, `reveal`, `text_motion`,
`count`, `repeat`, `depth` and `camera`, rigs, stacks, flow, chains and
stagger helpers, wipe and iris transitions, extra theme tokens, variables,
signals, `audio_timeline`, linked audio, HSL colours, and the easing names
beyond `linear`, `step` and the underscore `ease_*` presets.

## Not supported

| Not supported | Use instead |
|---|---|
| HTML, CSS, JavaScript, GSAP or HyperFrames documents as input | Author the motion document; variables and component files cover reuse. |
| Remote images, fonts or stylesheets | Local project-relative files. |
| More than one font per document | One `font`; a `font` variable can swap it per compile. |
| Text alignment fields | A stack with `align` and `place`. |
| Animated text content | `count` for numbers, `reveal` for clusters, windowed text elements otherwise. |
| Speech or forced alignment, full-sentence karaoke highlighting | Authored `words` windows, shown one word at a time. |
| Audio-reactive properties other than `scale_x`/`scale_y`, audio effects, waveform display | A `reactive` scale, or `keyframes`. |
| Reactive elements inside components with `motion compile` | `compile-timeline`, or a root element. |
| Embedded clip audio, codecs other than AV1 in MP4, variable frame rate | A separate WAV in `audio_timeline` or a linked track. |
| `fit` on video clips | Size the element to the clip's aspect ratio. |
| Component playback speed, reverse or looped component time | `playback_start_frame` offsets, or element `repeat` in a scene. |
| `repeat` and `count` inside component definitions | Use them on scene elements. |
| Per-scene camera, camera dolly (`z`) track | The composition camera with `zoom`, and element `depth`. |
| Inverse kinematics, skinning, mesh deformation in rigs | Poses and expressions ([RIGS.md](RIGS.md)). |
| Shader transitions in flattened `motion compile` | `compile-timeline`. |
| Arbitrary expressions in bindings | `signals` for computed motion. |
| Interactive per-instance overrides in a compiled scene | Change `params` and recompile. |
| Live preview or GUI timeline for motion documents | Preview sheets and review renders. |
| Automatic storyboard or design-assistant logic | Templates and styles as a starting point. |
