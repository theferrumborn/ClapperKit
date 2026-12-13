# rve-animation

Stateless scalar keyframes, integer-frame timeline mapping, compiled motion paths and seeded analytical particles. Evaluation can seek directly to any `u64` frame; no preceding frames or mutable random generator are required. This crate adds no dependencies beyond the workspace's existing Serde and Schemars.

## Cubic easing precision

Cubic Bézier easing keeps its established 60-step bisection result when the
parameter bracket has adequate relative precision. A root very close to zero
can remain poorly resolved by that absolute grid; in that case, at most 62
additional comparisons search ordered nonnegative `f64` encodings down to
adjacent parameters. Subnormal target comparisons scale the positive X
polynomial by an exact power of two before products can underflow. This removes
the previous absolute progress floor for long timelines and tiny subframes.
The mathematical X curve is monotone for validated controls, but rounded
polynomial values can have plateaus or local rounding irregularities. The
solver remains a bounded floating-point approximation, not a guarantee of
correctly rounded mathematical inversion or cross-platform bit identity.

## Timeline mapping

`TimelineMapping::map(frame, stagger_index)` returns `Result<Option<TimelineSample>, AnimationError>`. Inactive clips return `None`. The onset is `start_frame + delay_frames + stagger_frames * stagger_index`, computed in `u128`. An onset beyond the `u64` clock remains inactive instead of wrapping. Finite repeat counts need not have a representable total duration.

Each iteration occupies `duration_frames` samples, with local frames `0..duration_frames-1`. `iterations: null` repeats indefinitely; finite counts and durations must be positive. `PlaybackDirection` supports `normal`, `reverse`, `alternate` and `alternate_reverse`. Progress includes both endpoints when duration is at least two; a one-frame clip has progress zero. Integer local frames retain exact adjacent-frame timing above `2^53`; floating progress necessarily has ordinary `f64` precision.

`TimelineChain { stages: Vec<TimelineStage> }` applies outermost stages first. Each stage has its own mapping and explicit stagger index. The parent's local frame becomes its child's input clock. An inactive parent makes descendants inactive. `validate(max_depth)` validates every stage, including inactive descendants, and `map(frame, max_depth)` enforces the same explicit work limit. The resulting `iteration` belongs to the innermost stage; `reversed` is the XOR of stage directions and represents net time orientation.

```rust
use rve_animation::{PlaybackDirection, TimelineMapping};

let clip = TimelineMapping {
    start_frame: 100, delay_frames: 10, stagger_frames: 3,
    duration_frames: 60, iterations: Some(2),
    direction: PlaybackDirection::Alternate,
};
// Element two begins at frame 116. The second iteration traverses backwards.
let sample = clip.map(176, 2)?.unwrap();
assert_eq!(sample.local_frame, 59);
assert!(sample.reversed);
# Ok::<(), rve_animation::AnimationError>(())
```

## Compiled motion paths

`MotionPath { segments, transform }` accepts connected line and cubic Bézier segments. `Affine2.matrix` is `[a,b,c,d,tx,ty]`, mapping `[x,y]` to `[a*x+c*y+tx,b*x+d*y+ty]`. Transforming control points before measuring length means nonuniform scaling and reflection affect speed and tangents correctly.

`compile(&PathLimits)` validates finite geometry, checked lookup size and allocation, and constructs an immutable chord-length lookup. Defaults allow 4096 segments, 64 subdivisions per cubic and 262145 lookup entries. This is a bounded **approximation** to constant arc speed, rather than exact arc integration. Raise lookup resolution explicitly when a path requires more precision. Lines use exact distance mapping. Disconnected segments are rejected instead of adding an implicit jump or connector.

`CompiledPath::sample(progress)` performs a binary search and evaluates the original transformed segment with de Casteljau interpolation. Finite progress clamps to the endpoints; NaN and infinity are errors. Results contain position, unit tangent and angle in degrees. A stationary derivative has tangent `[0,0]` and angle zero. At an exact segment junction the preceding segment supplies the tangent. `sample_timeline(sample)` also reverses the tangent for net reverse playback. Compile once and reuse; compiling for each frame is unnecessary.

## Seeded particles

`ParticleEmitter::compile(&ParticleLimits)` validates an analytical emitter. A burst begins at `start_frame + emission * interval_frames`. A particle lives while `age_frames < lifetime_frames`; births are included and deaths excluded. `emissions: null` emits for every reachable frame. There is no duration limit. The explicit default limit is 100000 simultaneously alive particles, calculated from lifetime, interval, finite event count and reachable `u64` clock before evaluation.

Positions and velocities are evaluated analytically from birth:

`position = origin + birth_jitter + initial_velocity * age + acceleration * age² / 2`

`velocity = initial_velocity + acceleration * age`

Velocity uses units per frame and acceleration uses units per frame squared. A counter hash of `(seed, emission, particle index, channel)` determines fixed birth jitter and velocity; no dead particles or previous frames are simulated. `ParticleId { emission, index }` avoids overflowing a flattened ordinal on long timelines. Output order is stable by emission then index. `particles_at(frame)` allocates output; `evaluate_into(frame, &mut Vec<Particle>)` reuses caller storage and clears partial output on error. Evaluation work is proportional to particles alive at the requested frame.

The integer counter hash is platform independent; floating trajectories use normal `f64` arithmetic and do not promise bit identity across different CPU/compiler floating implementations. Nonfinite computed trajectories return an explicit numerical error. This is a ballistic emitter, with no collision simulation, turbulence, texture choice or renderer-specific particle drawing.

Tiny nonzero accelerations below twice the smallest normal `f64` are scaled by
an exact power of two while evaluating `acceleration * age² / 2`, then scaled
back. This avoids losing the coefficient when halving it before a large age
magnifies its displacement. Ordinary accelerations retain the previous expression
order. Genuine output underflow and ordinary floating-point rounding remain.

## Integration boundary and verification

Timeline/path/emitter configurations derive strict Serde and JSON Schema types. Compiled objects and work-limit policies are runtime objects. Scene versioning, renderer draw calls and CLI exposure are owned by their respective crates; these primitives alone do not imply scene support for paths or particles.

Run `cargo test -p rve-animation` and `cargo clippy -p rve-animation --all-targets -- -D warnings`. Coverage includes direct random seeks, all playback directions, nested composition, delay/stagger and repeat boundaries, `u64::MAX`, unreachable onsets, affine path length/tangents, cubic speed approximation, subnormal path lengths, nonfinite arithmetic, bounded lookup/particle work, particle lifetime boundaries, seed changes and reusable output.
