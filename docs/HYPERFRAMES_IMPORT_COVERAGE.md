# HyperFrames import coverage

What the static HyperFrames importer (`crates/project/src/hyperframes*.rs`)
accepts and what it rejects. The importer never executes JavaScript and never
opens a browser: it reads one HTML document, a bounded CSS subset and a literal
GSAP timeline, and writes an editable native scene. Anything it cannot
represent exactly on the scene's integer frame grid is an error that names the
feature. Layout details are in `HYPERFRAMES_LAYOUT.md`.

The importer represents sampled animation on integer frame boundaries. Numeric
fixtures come from GSAP 3.15.1, and do not establish browser-rendered pixel
equivalence. The scalar ease fixture uses 31 ratios per recorded easing. The
whole-timeline fixture contains 21 timelines sampled at 90 frames apiece at
30, 24 or 30000/1001 fps. GSAP rounds target values, so the latter test uses
0.00011 CSS px tolerance. The tracked fixtures are
`crates/project/tests/fixtures/gsap_ease_samples.json` and
`crates/project/tests/fixtures/gsap_tween_samples.json`.

The associated targets are `hyperframes_gsap_coverage`,
`hyperframes_gsap_oracle`, and `hyperframes_tween_oracle` under
`crates/project/tests/`. The whole-timeline fixture can be regenerated using
`node dev/gsap-tween-oracle.mjs` with the separately installed GSAP 3.15.1
oracle under `.tmp/gsap-oracle/`. JavaScript is only a development oracle.

The importer matches GSAP's 1e−7-second timeline rounding, including for
nested repeat clocks. Test runs are recorded in the
[ledger](FIVE_FRAMEWORK_SCOPE.md).

## GSAP timeline

### Supported

| Feature | Accepted form | Native representation |
| --- | --- | --- |
| Timeline | `const\|let\|var tl = gsap.timeline({paused:true})`, optional `defaults:{duration, ease}` | one registered root timeline |
| Registration | `window.__timelines['id'] = tl`, `window.__timelines.id = tl`, optional `window.__timelines = window.__timelines \|\| {}`, or direct assignment of the chained constructor | must equal `data-composition-id` |
| Methods | `to`, `from`, `fromTo`, `set`, `addLabel`, `add(child, position)`, chained or as separate statements | keyframe tracks and statically scheduled child timelines |
| Targets | `'#id'`, `'#a, #b'` (document order), `'.class'` (document order, every match needs an `id`), `['#a', '#b']` (array order) | one track per target |
| Properties | `x`, `y` (CSS px offsets from the element's laid-out `left`/`top` position; +x right, +y down), `opacity`, `autoAlpha` (imported as opacity) | `x`, `y`, `opacity` tracks |
| Duration, ease | optional; GSAP defaults 0.5 s and `power1.out`, or the timeline `defaults` | |
| Eases, compact | `none`, `linear`, `power0`; `power1`/`quad`, `power2`/`cubic`, `back` with optional overshoot `back.out(1.7)`, each `.in`, `.out`, `.inOut` | one cubic Bézier segment (two for `inOut` on an even frame span) |
| Eases, native | `elastic.out` (also `elastic.out(1, 0.3)`), `bounce.out` | native `elastic` / `bounce` easing |
| Eases, sampled | `power3`/`quart`, `power4`/`quint`/`strong`, `sine`, `circ`, `expo`, `elastic.in`, `elastic.inOut`, `bounce.in`, `bounce.inOut`, and compact curves with an odd midpoint | one linear keyframe per frame |
| Eases, stepped | `steps(n)` for integer `n` in 1–4096 | frame-sampled step keys that hold their value between frames |
| `immediateRender:false` | on `from` and `fromTo` | CSS value held with a step key until the tween's first frame |
| `set` | zero-duration assignment at its position | step key |
| Late first tween | a property's first tween may start after its layer | start value held from the layer start |
| Gaps and jumps | a later tween may start from a different value after a gap | step key at the end of the gap |
| `stagger` | seconds, or `{each, from:'start'\|'end'}` | per-target start offset |
| `delay`, `repeatDelay` | nonnegative literal seconds aligned to frames | delayed start and endpoint hold between repeat cycles |
| `repeat`, `yoyo` | `repeat` 0–64, `yoyo` true/false | unrolled per frame, using step keys for stepped ease and linear keys otherwise |
| Nested timeline | a previously declared nonempty `const child = gsap.timeline()` or `gsap.timeline({})`, attached exactly once with `parent.add(child, position)` | local clock and labels flattened into the parent; maximum nesting depth 64 |
| Numeric position constant | `const t = 0.5;` used as `t` or `t + 0.3` for a timeline position | exact decimal sum mapped to a frame boundary |
| Positions | seconds, `'+=N'`, `'-=N'` (timeline end), `'<'`, `'>'` with optional `N`, `+N`, `-N`, `+=N`, `-=N` (start/end of the preceding tween, including its stagger and repeats), `'label'`, `'label+=N'`, `'label-=N'` | frames |

Sampled and unrolled continuous eases use linear interpolation between frames.
Stepped eases hold each sampled value until the next key, so their sub-frame
transition positions are also quantized to the output frame grid. At sampled
boundaries, the importer accounts for GSAP 3.15.1's seven-decimal timeline
clock rounding, including nested timeline starts and repeat delays. A stepped
tween whose duration rounds to zero is rejected. Such tracks are less
convenient to edit than compact tracks. A sampled or repeated tween's
total duration including repeat delays may span at most 2048 frames per
property. The import-wide budget is 262,144 GSAP keys.

### Rejected

| Feature | Reason |
| --- | --- |
| JavaScript outside the static grammar: `let`/`var` numeric variables, mutable assignments, arithmetic beyond one `const + nonnegative literal` position, loops, functions, callbacks, `gsap.to`, `gsap.set`, `gsap.utils`, plugins | Nothing is executed. Numeric constants are nonnegative literals and can be used only as positions. |
| More than one script, external `src` scripts, module scripts | Only one inline classic script is read. |
| Paused, empty, unattached, reused or not-yet-declared child timelines; dynamically produced children; `tl.call`, `tl.addPause` | Each child must be a declared, unpaused, nonempty static timeline attached exactly once. Child labels belong to their own scope. |
| Timeline options other than `paused:true` and `defaults` (`repeat`, `yoyo`, `delay`, callbacks) | Timeline-level repeat would have to unroll every track. |
| `steps` outside 1–4096 or with extra arguments; `rough`, `slow`, `CustomEase`, or non-default elastic amplitude/period | Outside the bounded supported ease grammar. Explicit `elastic(1, 0.3)` parameters are accepted only for in/out forms. |
| `back` or `elastic` on `opacity` | The curve leaves `[0,1]`; browser clamping is not modelled. |
| `scale`, `scaleX`, `scaleY`, `rotation`, `skewX`, `xPercent`, `yPercent`, `transformOrigin` | Native scale and rotation pivot differently from CSS `transform-origin`; percentages need the laid-out box. |
| `clipPath`, `filter`, `width`, `height`, `top`, `left`, colors, CSS variables, `backgroundSize`, SVG stroke properties | No animated native counterpart in the imported layer model. |
| Relative or unit values (`'+=10'`, `'50%'`, `'10vw'`), function values, `random()` | Only finite numeric literals. |
| `keyframes`, `overwrite`, `onComplete` and other unsupported tween options; negative or non-frame-aligned `delay`/`repeatDelay` | Cannot be safely reduced to the supported frame schedule. |
| `repeat:-1`, fractional `repeat`, `repeat` above 64 | An infinite repeat has no bounded timeline; the cap bounds work. |
| `stagger` `amount`, `from:'center'\|'edges'\|'random'\|index`, `grid`, `ease`, negative stagger, function stagger | Offsets could fall between frames or depend on runtime state. Only `each` with `start`/`end` is implemented. |
| Descendant, attribute, tag or combined selectors; a `.class` match without an `id`; a selector matching nothing | Targets must resolve statically to imported layers. |
| Duration, combined position, delay, repeat delay, stagger or label time that is not a whole number of frames | Native keyframes sit on integer frames. A constant-plus-literal sum is checked as a whole. |
| Positions `'<50%'`, `'>25%'`, a label used before its `addLabel`, `'<'`/`'>'` before any tween | Percent positions are not implemented; forward labels would need a second pass. |
| Two tweens of one property on one target that overlap in time | GSAP overwrite order is not modelled. |
| Two different values of one property on the same frame (for example `set` exactly at the end of a tween with another value) | One keyframe holds one value. |
| A second `from`/`fromTo` on a property without `immediateRender:false` | Eager rendering changes what earlier tweens record as their start. |
| A tween outside its target's `data-start`/`data-duration` interval | The layer does not exist there. |
| Translating a masked (rounded, clipped) group, or both a visible-overflow group and its descendant | The clip would not follow correctly; see `HYPERFRAMES_LAYOUT.md`. |
| Opacity animation that changes CSS stacking among siblings | Paint order would change mid-animation. |
| Scripts over 128 KiB or 16,384 tokens, over 1,024 tweens, over 256 targets per tween, or over 64 nested levels; non-ASCII script text | Bounds on parsing and evaluation. Sampled keys also have the per-tween and import-wide budgets above. |

## HTML elements and timing

| Supported | Rejected | Reason for rejection |
| --- | --- | --- |
| One composition `div` in `body` with `data-composition-id`, `data-width`, `data-height`, `data-duration`, start 0 | Several root elements, nested compositions, `data-composition-src`, templates | One native scene per document; sub-compositions need their own clock. |
| `div`, `section`, `article`, `header`, `footer`, `main`, `aside`, `nav`, `span` | `svg`, `canvas`, `iframe`, `p`, `h1`–`h6`, lists, tables, forms and every other tag | No native mapping in this importer. |
| `img` with a project-relative PNG or SVG | JPEG, WebP, GIF, remote and `data:` URLs, query strings | Only PNG and SVG assets are admitted here. |
| Muted `video` with a project-relative AV1 MP4 | Unmuted video, other containers, `data-media-start` on video, `object-fit` other than `fill` | The clip provider plays one muted stream from its first frame. |
| `audio` as a direct child of the composition, WAV, `data-volume` 0–3.98, `data-media-start`, `data-fade-in`, `data-fade-out` | Nested audio, other formats, fades longer than the clip, mixed sample rates, CSS on audio | Sample-exact mixing only. |
| One text node per element, with a mapped local font, `white-space:pre`, regular weight and style | Mixed inline text, text outside an element, bold/italic, several fonts | No inline formatting engine. |
| Attributes `id`, `class`, `style`, `data-start`, `data-duration`, plus `src`, `alt`, `muted`, `playsinline` where relevant | `data-track-index`, `data-layer`, `data-end`, `data-loop` and any other attribute | Unknown attributes may carry behavior the importer does not implement. |
| `data-start` as seconds or a resolvable reference to another clip; `data-duration` in seconds | Unresolved, cyclic or ambiguous references; missing duration; a child outside its parent's interval | Timing must resolve statically. |
| Video and audio boundaries on exact frames (and samples) | Media boundaries between frames | The media clock would drift from the layer clock. |

## CSS

| Supported | Rejected | Reason for rejection |
| --- | --- | --- |
| Inline `style`, `<style>` in `head`, `body` or the composition | External stylesheets, `@import`, `@media`, `@keyframes`, CSS animations and transitions | Not parsed. |
| Compound `#id` and `.class` selectors; every class used on an element (except `clip`) must have a rule | Descendant, child, attribute, pseudo-class and tag selectors | The cascade matcher is deliberately small. |
| `position`, `left`, `top`, `width`, `height`, `padding`, `margin`, `box-sizing` in px or % that resolve to whole pixels | Fractional results, `em`/`rem`/`vw`/`vh`/`calc()`, `right`/`bottom`, `z-index`, collapsing vertical margins | Geometry must be integral and static. |
| `display:block`, `display:flex` (direction, wrap, integer grow, gap, justify/align), grid with explicit tracks | Inline layout, intrinsic sizing, flex shrink with automatic minimum, grid distribution | See `HYPERFRAMES_LAYOUT.md`. |
| `background-color`, `color` as `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(r,g,b)`, `rgba(r,g,b,a)`, `transparent` | `hsl()`, named colors, gradients, background images | Only hex, `rgb()`/`rgba()` (0–255 integers, alpha 0–1) and `transparent` are parsed. |
| `opacity` 0–1, uniform `border-radius` in px, `overflow:hidden\|visible` | Percentages, per-corner radii, radii larger than half the box, borders, shadows, filters, blend modes | No exact native counterpart in the layer model used here. |
| One local `@font-face`, `font-family`, `font-size` in px, `white-space:pre` | Remote fonts, several faces, custom weights, `line-height`, `letter-spacing`, `text-align` | Text metrics are native, not browser metrics. |
| — | `transform`, `transform-origin`, `clip-path`, `mask` | Static CSS transforms are not imported; only GSAP `x`/`y` translate. |

## What the fixtures do not establish

- The GSAP 3.15.1 fixtures compare numeric values. They do not compare pixels
  against a HyperFrames or browser render or cover all possible documents.
- Native cubic Bézier and floating-point evaluation can differ from JavaScript
  arithmetic. Whole-timeline comparisons also account for GSAP target rounding.
- Other GSAP versions are not covered by the fixtures.
