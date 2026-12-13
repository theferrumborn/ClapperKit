# Native HyperFrames box layout

The HyperFrames HTML importer contains a bounded Rust-native static box
layout path. It produces the existing editable RVE scene format; the same scene
is passed to the EffectCraft interchange converter. No browser, script engine,
Node process, image model or external rendering runtime is involved.

The previous direct-child absolute-positioning path is retained for documents
without nested visual elements or new layout declarations. The layout path
accepts nested `div`, `section`, `article`, `header`, `footer`, `main`, `aside`
and `nav` containers with those block elements, `span`, `img` and muted `video`
children, as well as direct root WAV audio. Blocks and flex containers can use:

- `position:static|relative|absolute`, explicit `left`/`top` for absolute boxes;
- `width`, `height`, `padding` and `margin` in px or percentages, with an exact
  integral-pixel result; `box-sizing:content-box|border-box`;
- measured auto height for block containers whose children have measurable
  heights, with percentage heights and collapsing vertical margins rejected;
- `display:flex`, row/column direction, wrapping, integer `flex-grow`, row and
  column gaps, `justify-content`, `align-items`, `align-self`, and line
  distribution through `align-content`;
- inherited `font-family`, `font-size`, regular `font-weight`/`font-style`,
  `color` and `white-space`, plus a local font declaration or CLI mapping;
- `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` and `transparent` colors.

Each nested container becomes a separate native composition. Its background
and children remain editable, and the container opacity applies after those
children have been composited. An untimed nested element inherits its parent
visibility interval; an explicitly timed child must fit the parent interval.
The importer uses a non-repeating identity timeline with one extra frame so
owner-frame values survive nesting without adding a fractional final-frame hold.
The existing GSAP declaration subset targets named nested elements, retaining
its existing timing and overlap rules.

A container with `overflow:hidden` gets a viewport matching its box. Its clip
therefore moves with the group when the group is translated. A rounded viewport
uses an additional inner composition and static rounded mask; the mask stays
inside the moving outer composition. `overflow:visible` uses a root-sized
intermediate surface. Simultaneous translations of a visible-overflow ancestor
and one of its descendants are rejected because that intermediate surface can
otherwise clip a child before it moves back into view. DOM boxes must initially
fit inside the composition viewport. Background and child coordinates are
translated into their containing composition's local coordinates.

CSS positioned and translucent boxes form a later paint class than in-flow
boxes; DOM order remains stable within each class. Unsupported cases where
positioned descendants can escape a sibling's stacking context are rejected.
Opacity animation that changes a sibling stacking context is also rejected.
Static or animated descendant opacity below one also creates a CSS stacking
context; it is rejected when it could escape a non-isolating sibling group.
This bounded representation does not establish browser paint equivalence.

Example source document (use a font mapping only when text is included):

```html
<div id="main" data-composition-id="main" data-width="1920" data-height="1080"
     data-duration="5" style="position:relative;width:1920px;height:1080px;
     background-color:#101827;overflow:hidden;display:flex;box-sizing:border-box;
     padding:80px;gap:40px;align-items:center;justify-content:center;">
  <div id="left" style="display:flex;flex-direction:column;box-sizing:border-box;
       width:800px;height:800px;padding:40px;gap:20px;background-color:#24364b;
       border-radius:24px;overflow:hidden;opacity:0.9;">
    <div style="width:720px;height:200px;background-color:#4984b7;"></div>
    <div style="width:720px;height:200px;background-color:#ea9554;"></div>
  </div>
  <div id="right" style="display:flex;flex-direction:column;box-sizing:border-box;
       width:800px;height:800px;padding:40px;gap:20px;background-color:#24364b;
       border-radius:24px;overflow:hidden;opacity:0.9;">
    <div style="width:720px;height:200px;background-color:#6cba94;"></div>
    <div style="width:720px;height:200px;background-color:#e7c773;"></div>
  </div>
</div>
```

The established `rve hyperframes-import` and `dev/studio import-html` paths
are intended to use this importer, subject to their existing options and asset
admission. A single regular `@font-face` may map a CSS family alias to one
project-local font file, for example:

```html
<style>
@font-face { font-family: 'Brand'; src: url('fonts/brand.ttf') format('truetype'); }
.title { font-family: 'Brand'; font-size: 48px; font-weight: normal; font-style: normal; color: #fff; white-space: pre; }
</style>
```

The file is read under the source root with the native font byte limit; its
actual internal family and BLAKE3 identity are recorded. A single-face file is
required. Variable faces and CFF2 outlines may be used with normal CSS weight;
font variation metadata must contain at most 32 valid axes with finite ordered
ranges. The native bridge carries the selected glyph weight while other axes
remain at their defaults. Custom CSS font weights, font styles and axis ranges
are still unsupported. Remote/data URLs, CSS escapes, multiple font
declarations and source fallback are rejected. A format hint does not imply
decoder support: the native font parser must admit the bytes. An
explicit CLI mapping overrides the file and native family while the CSS alias
remains the stylesheet's family. Import evidence exposes the font hash for
subsequent capture checks. Assets remain relative to the original source root.
No example was executed.

Text and media boxes may have a painted background and uniform border radius.
They become editable wrapper compositions so background and content share the
element opacity. Rounded images and videos receive a local mask; clipped text
uses its own viewport. Moving the wrapper also moves its clip. Muted video uses
Scene25's independent 1:1 source clock beginning at the layer's visibility
start, including inherited nested intervals. For a video without its own
timing, all inherited authored start and duration boundaries must align exactly
with the frame grid. Rounded frame intervals alone do not establish alignment.

This is not a complete CSS layout engine. Among other gaps: inline formatting,
flex shrink, fractional pixel placement, intrinsic image/text/flex dimensions,
CSS transforms beyond the admitted GSAP translation/opacity grammar, arbitrary
selectors, mixed inline text, nested audio, multiple CSS faces and fallback, margins that require
collapse, and responsive media queries are unsupported. Rectangular clips
use composition viewport behavior; rounded clips use a native mask, whose edge
rasterization can differ across CPU, GPU and EffectCraft. Native text shaping and baselines can differ from CSS typography. Group surfaces consume native
composition resources and remain subject to existing scene limits.

The importer applies the native scene and rendering contracts to its supported subset.
