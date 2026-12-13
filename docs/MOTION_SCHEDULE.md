# Frame-based motion scheduling

The `rve-compose` SDK accepts declarative motion trees and translates them to
the engine's existing transform tracks. This is an initial Motion Canvas-style
scheduling capability, not JavaScript compatibility or full project parity.

```rust
use rve_compose::prelude::*;

let entrance = Motion::parallel([
    Motion::tween("title", MotionProperty::X, 0.0, 100.0, 30, Easing::EaseOut),
    Motion::tween("title", MotionProperty::Opacity, 0.0, 1.0, 30, Easing::Linear),
]);
let animation = Motion::sequence([entrance, Motion::Wait(15)]);
let film = Film::new(1920, 1080, 30, 90)
    .font(Font::new("sans", "assets/font.ttf", "Example"))
    .add(Layer::text("title", "Hello", 0.0, 100.0, 64.0, Color::rgb(1.0, 1.0, 1.0), "sans"))
    .with_motion(&animation)?;
let scene = film.compile()?;
# Ok::<(), String>(())
```

`Motion::sequence` advances each child after the preceding child finishes;
`parallel` starts children together; `stagger` offsets each child's start by a
fixed number of frames; and `repeat` runs its child sequentially. Empty groups
and zero repetitions have zero duration. Every tween requires a positive
duration. The compiler rejects overlapping tweens for the same layer and
property, discontinuous transitions, non-finite values and overflow. Between
successive tweens it holds the previous value. When attached to a film, a tween
starting after the layer becomes visible preserves the layer's original value
until its start, then changes to the tween's `from` value. A standalone compiled
schedule has no layer defaults and holds its first key backwards. Repeating a motion that ends at
a different value from its starting value needs an explicit return tween.

For a repeated outward-and-return tween, `Motion::ping_pong("title",
MotionProperty::X, 0.0, 100.0, 30, 3, Easing::EaseInOut)?` creates three
complete cycles, each with a 30-frame outward leg and a 30-frame return leg.
It accepts linear, ease-in-out, ease-in and ease-out curves; ease-in and
ease-out are paired time reversals. Step curves are rejected because their
discontinuity would move to the opposite boundary. A zero cycle count has zero
duration. The usual layer, value, duration, track-conflict and frame-overflow
checks are applied when the resulting motion is compiled.

`Motion::sampled_tween("title", MotionProperty::Y, 0.0, 200.0, 60,
Curve::OutBounce)?` bakes a curve from the interpolation API into ordinary
scene animation tracks. Each integer frame becomes a keyframe; fractional
samples are linearly interpolated between those keys, so this is not an exact
continuous-curve representation. The duration is limited to 1–16,384 frames,
and the whole schedule must still fit its shared node/tween budgets. `Curve`
is available from `rve_compose::prelude` or `rve_compose::interpolate`.
Overshooting curves can create opacity samples outside 0–1, which the schedule
compiler rejects rather than clamping silently. Trigonometric and exponential
curves do not promise cross-platform bit-identical results; see
`THIRD_PARTY_MOTION_CANVAS_RS.md` for provenance and limits.

`Film::with_motion` requires uniquely named existing layers, rejects existing
tracks on the same properties, and ensures the schedule and its keyframes fit
the film and layer visibility intervals. It does not import Motion Canvas code,
provide coroutines, or implement audio, nested composition or camera scheduling.
The new code has not been built or tested in this work session.

Editable cue JSON can also specify a sampled tween without writing Rust:

```json
{"type":"sampled_tween","value":{"layer":"title","property":"x","from":0.0,"to":200.0,"duration":30,"curve":"out_bounce"}}
```

This uses the same integer-frame sampling and tween budget as the Rust helper;
it can be placed in a cue sheet consumed by `cue-resolve` or `cue-apply`.
The new JSON route has not been built or tested.
