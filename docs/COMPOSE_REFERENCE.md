# `rve-compose` API reference

The one-page index of the Rust code-first SDK in `tools/compose`: every public
type, constructor, method and enum variant, one line each, grouped by job.
Longer explanations live in [COMPOSE.md](COMPOSE.md) and the linked documents.
A test (`cargo test -p rve-compose --test reference_doc`) fails when a
public item is missing from this page, and compiles the example below.

The SDK builds a `Film` and compiles it to the current scene schema.
Use the re-exported `rve_compose::scene` types for [native content](SCENE_REFERENCE.md)
including vectors, images, clips, particles and 3D. Native layer content uses the
same resource limits as the renderer. See [Motion](MOTION_REFERENCE.md) for
declarative templates.

## Procedural modeling

- `surfaces::refine_edges` (`refine_edges`) calls a selection predicate once per indexed edge per pass (1–6), with endpoints in ascending index order. Midpoints interpolate position and colour and are shared across incident faces. Disconnected seams remain separate. Apply displacement after refinement.
- `sculpt` sums up to 256 `Pull` controls on an indexed rest mesh. Each `center` is local XYZ from the mesh origin, `radii` are positive XYZ half-extents and `offset` is local XYZ displacement at the centre. `weight` is a finite signed multiplier. Smooth falloff reaches zero at the ellipsoid boundary. Vertex indices stay fixed. Both operations rebuild normals and allow up to 131,072 vertices and 65,536 triangles per mesh.
- `strand` takes two or more local XYZ and positive radius rows, all in mesh units. It sweeps an open tube with 3–64 sides and at most 32,768 side quads. Avoid repeated points and tangent reversals. See the [offline portrait example](COMPOSE.md#offline-viewport-study).

Start with [drawn.rs](../tools/compose/examples/drawn.rs). Each example writes one new editable scene, refusing replacement. Geometry is baked on the host. Preserve Rust source and seeds to rebuild it.

```sh
cargo run --locked -p rve-compose --example drawn -- 2d .tmp/estuary.json
cargo run --locked -p rve-compose --example drawn -- 3d .tmp/tide.json
```

### Vector and solid construction

- `Pen::morph` returns a filled layer that interpolates matching path commands using ordered local frame and progress pairs in [0,1]. Maintain command correspondence and inspect intermediate silhouettes.

- `design` exposes `Pen`. Begin with its default value. `Pen::start` starts a subpath, `Pen::line` adds an endpoint, `Pen::curve` takes two cubic controls and an endpoint, `Pen::close` joins to the subpath start. Coordinates are local pixels from the upper left, Y down. `Pen::transform` remaps all controls and endpoints. `Pen::draw` returns a layer with an even-odd fill toggle, tint and optional native stroke. `Pen::ribbon` encloses a sampled centerline with positive full widths in pixels. Supply at least two points with defined tangents.
- `Film::batch_static()` packs disjoint untransformed opaque inline path fills in root pixels. Call on a scenery film without a camera or rig before adding performers. Matching colour, fill rule and frame window are required. Masks, gradients, effects and animated layers stop a run. A compound layer retains its first ID. Keep an editable original and render the returned copy. Use the [station example](../tools/compose/examples/handoff.rs) for repeated panes.
- With feature `text-fit`, `Film::spoken_list(root, style, rows)` measures 1–32 fixed rows against fonts under the project root. Attach the audio word clock first. Each row takes a nonempty ordered half-open range of zero-based word indices and a list of visual layers timed locally to that row. The marker and visuals start at the first integer frame at or after the first sample and end at the first frame at or after the exclusive last sample. Word highlighting follows the original sample clock. Layout fails when no measured size fits. Use a flat film without a camera.
- `CueList` in the `cues` module takes an ID prefix `id`, registered `font` ID, `origin` in pixels from the top left (+Y down), total `width` and `row_height` in pixels, `sizes` as minimum and maximum font pixels (16 descending trials), and `base` and `accent` colours. The marker gutter takes 20% of row height horizontally. Ink and line boxes must fit within 86% of row height and the remaining width. See [Night shift](../tools/compose/examples/night_shift.rs) for a five-row example.
- `Field` evaluates signed scalar fields in XYZ world units, negative inside. `Field::custom` wraps a finite function. `Field::sample` probes a position. `Field::ball` and `Field::block` are centered at zero and take radius or half extents and corner radius. `Field::limb` interpolates endpoint radii along a segment. `Field::extrude` extends a 3–4096 point XY polygon along Z by a positive half-depth on either side.
- `Field::at` translates by an offset. `Field::warp` remaps query points into local space. `Field::union`, `Field::cut` and `Field::intersect` use minimum, difference and maximum operations. `Field::blend` softens a union by a radius in field units. Warps and blends can change distance accuracy.
- `Field::mesh` samples a min/max box and XYZ cell counts (2–512 per axis, at most two million grid nodes). It triangulates the zero surface, up to 65,536 triangles. `Field::section` extracts a closed XY contour at Z as a pen, with 2–1024 cells per axis and at most 32,768 links. Coordinates transfer directly. Map world Y to negative screen Y and apply pixel scale and origin with `Pen::transform`. Both require outside samples along the boundary. Thin detail can disappear between samples.
- `graph` accepts 1–1024 ordered `Node` values and returns the last field. Earlier inputs are zero-based and reusable. JSON uses a snake_case `op` tag. `Node::Ball`, `Node::Box`, `Node::Limb` specify radius, rounded half extents, or endpoints with two radii. `Node::Translate`, `Node::Scale`, `Node::RotateY` take one input and an offset, nonzero factors or degrees around Y. `Node::Union` takes left, right and smoothing radius, `Node::Subtract` and `Node::Intersect` take left and right. Evaluation permits depth 128, cost 65,536 per point and 150 million per grid. Cost counts primitive and warp evaluations with polygon edges charged individually. Custom function work is caller controlled.

### Surface design

- `surfaces` provides `patch` for a function of normalized U,V returning XYZ. Winding follows U cross V. Resolution counts cells, up to 32,768 total. Edges remain separate. `bezier` uses a 4×4 cubic net with rows along V. `nurbs` accepts a rectangular net of XYZ and positive weight, U/V degrees, clamped knot vectors and cell counts. Maximum 64 controls per axis. Knot count equals control count plus degree plus one. Both return triangle meshes.
- `subdivide` applies 1–6 Loop passes to indexed triangles with an explicit boundary rule. Each pass quadruples face count. Keep the result within 65,536 triangles. `noise` returns seeded, smooth 3D lattice values in [0,1]. `finish_mesh` takes a position and normal callback returning RGB multipliers and signed normal displacement in world units. Displacement rebuilds area-weighted normals. Detail depends on vertex density.
- `world` exposes `Assembly`. Start with its default value. `Assembly::append` copies indexed triangles using local scale, Y rotation in degrees and world translation. Reflections flip winding. `Assembly::brick` adds a centered box with full XYZ size and RGB. `Assembly::build` returns one indexed mesh. Limits are 131,072 vertices and 65,536 faces before scene-wide checks.
- `facade` builds 1–24 floors and 1–16 bays with a window seed, front at Z=0 and ground at Y=0. `sapling` generates 3–48 branches and two-sided leaves from a seed, rooted at zero. `skeleton` blends 1–96 tapered bone segments with a joint softness. It produces an anatomical field for sampling. Rig bindings are separate. `fabric` wraps 2–64 ascending Y rings with X/Z radii, 0–32 pleats and fold depth smaller than both radii, centered around Y.
- `Grain` specifies frequency in cycles per world unit, seed and relief in world units. `Stage::sculpt` applies a finish-specific procedural pattern to an indexed mesh before adding it at an XYZ origin. The pattern uses local vertex coordinates.

## Native production

- `fluid` exposes `Fluid` for two or three dimensions. `Fluid::tank` accepts positive extents from zero, particle spacing (1e-6 to 1e6 units, 2 to 1e6 spacings per axis), and gravity in units/s². Use pixels with Y down for 2D and world units with Y up for 3D. Viscosity and cohesion are dimensionless controls in [0,1].
- `Fluid::fill` seeds a lattice at the first particle center with axis counts and velocity in units/s. Blocks require clear space. `Fluid::obstacle` adds a stationary circle or sphere by center and radius. `Fluid::positions` and `Fluid::velocities` follow insertion order.
- `Fluid::advance` integrates 1e-8 to 1 second with 1–32 pressure iterations per adaptive substep. Failed steps preserve state. Limits are 65,536 particles, 64 solids, two million nearby pairs and 256 substeps per call.
- `Fluid::bake` samples a 2D clone at integer fps into layers of up to 32 smooth blobs each. Up to 1024 frames and 32,768 particle frames. Different layers composite separately. `Fluid::surface` polygonizes one 3D state with a grid step of 0.25–0.75 spacings, up to two million grid nodes and 100,000 triangles. `Fluid::surfaces` streams indexed meshes in frame order to a callback at integer fps, beginning with the current state. Scene budgets apply separately. This is a particle approximation for a single liquid.
- `anatomy` exposes `JointDelta` with unit XYZW quaternion and translation in mesh space. `JointDelta::around` constructs the transform about a mesh-local pivot. `Corrective` stores a weight and sparse vertex-index, position and normal deltas. `deform` applies these in bind space then blends four (joint index, nonnegative weight) entries per vertex with dual quaternions. Returns an indexed snapshot, with normalized normals and unchanged triangles.
- `walk` generates `BodyKey` values from height and initial ground contact origin in pixels, frames per stride (at least 8), and 1–15 cycles moving right. `library` provides `dress` for a film without a prior rig, height, body keys, ordered `ActingKey` cues (frame, blink, smile, jaw and grip weights in [0,1]), coat and skin colors. Use separate compositions per actor. `dialogue` samples acting on the audio envelope frame clock, replacing jaw motion with attack/release from linear RMS gate and peak levels. It does not recognize phonemes.
- `Stage::dusk` adjusts a studio key, filtered shadows, four spatial samples, fog, ambient occlusion and screen-space ground reflection (0–1). `Stage::place` accepts a `Prop`, unique ID prefix, XYZ ground origin and positive uniform scale. `Prop::Lodge`, `Prop::Pine`, `Prop::Car` and `Prop::StreetLamp` share identical mesh and material records on the same stage.

- `Layer::native` takes an ID, parent-local x/y pixel translation, typed scene Content and tint. Content keeps its own origin. `Layer::attached` binds the layer to a bone with owner-local mask coordinates.
- `Film::asset` registers a project-relative visual asset. Nested films share identical declarations and reject conflicting IDs. `Film::rig` assigns a rig to the visual owner. `Film::validated_scene` compiles, parses and validates in memory. Project file access and render budgets are checked separately by the CLI.
- `Stage` wraps a public Scene3d in world units (+Y up, camera faces local −Z). `Stage::studio` creates a viewport in pixels with three lights. `Stage::object` adds a native mesh source, named material and object at a world translation. `Stage::layer` places the viewport at (0,0).
- `library::Performance` combines a `look` slice, `hair` color and optional `item`. `Performance::perform` accepts a film, height in pixels, body poses, acting cues, coat and skin colors as for `dress`. Use one actor per composition. Each `LookKey` has an increasing local `frame` inside the film, `gaze` [right, down] in head space and `brows` [left lift, right lift], all weights in [−1,1].
- `Performance::portrait` takes the same inputs as `perform`, including full body height in pixels and body pose keys. It uses the same head rig and face tracks with a wider shoulder silhouette, shaped ears and chin shadow. Limb artwork and lower buttons are omitted. Held props require `perform`. See the [reaction example](../tools/compose/examples/change.rs).
- `Film::dialogue_facing(turn, rear)` adjusts a standard `Performance::perform` actor once, before custom artwork edits. Use −1 for screen left, 0 for front or +1 for screen right, with fractional turns allowed. Eye centers move horizontally by 0.030 × body height × turn in local pixels. Supply a slice of ordered, nonempty half-open local frame intervals for rear holds. Merge adjacent holds and keep them within the film. Rear holds hide shirt, lapels and buttons and add a collar and hair silhouette. This stylized view keeps the original skeleton and arm poses.
- `Film::redraw(art)` replaces a root layer with the same ID in paint order, preserving only the original bone attachment. Supply unbound artwork with its own local placement, timing and effects.
- `Film::handoff(receiver, frame)` transfers identical full-duration `held-item` artwork at an interior zero-based frame. Give both silent performers matching dimensions, rate and duration, independent local handles and a shared world contact pose. The solved source origin and axes at one viewport-long edge must match within 0.25 pixels. Apply a common camera and audio afterwards. Plain compatible rigs sharing a pose clock merge on one surface with a `receiver-` prefix. Other clocks use separate child compositions with independent paint order. See [station handoff](../tools/compose/examples/handoff.rs).
- `HeldItem` takes `arm`, `handle` and `degrees` as for `carrying_rig`, and a nonempty vector of `layers` in item-local pixels. The performer binds the layers to the grip, in order, between palm and fingers. For an editable example run `cargo run --locked -p rve-compose --example prop_acting -- .tmp/letter.json` with an unused output path.
- `Stage::lens` sets vertical FOV in degrees and optional depth of field in world units. `Stage::camera_path` accepts ordered `Shot` values with local frame, eye and target, starting at frame zero. Positions interpolate linearly and orientation follows quaternion keys.
- `Stage::dialogue_cuts` takes two world XYZ eye positions (+Y up), a reverse-side flag and strictly increasing (local frame, `Coverage`) cuts starting at zero. Use a perspective lens and separate the marks by at least 0.000001 world units in XZ. The default viewing side is the horizontal normal (−ΔZ, 0, ΔX). `Coverage::Wide` frames both marks. `Coverage::OnFirst` and `Coverage::OnSecond` look past the other actor. `Coverage::Insert` takes a world XYZ detail target. Keys hold through fractional shutter times before each cut. Keep actors and details inside the lens clipping range.
- `Stage::dialogue_board(eyes, frames)` samples a valid perspective stage with two fixed world XYZ eye marks (same separation as above), positive clip duration in frames and only in-range Step camera keys. It returns a serializable `DialogueBoard`. Rebuild it after any stage or timing edit. `DialogueBoard::views` returns one `DialogueView` per half-open local frame interval [`start`, `end`) across all rotation and translation keys. `camera` is the world XYZ position and `forward` is the world unit direction of local −Z.
- `screen` gives both projected eyes as normalized XY from the top left (+Y down). Values outside 0–1 indicate offscreen positions. Depth outside near/far gives `None`. `axis_distance` is signed world distance from the XZ line through the eyes, positive toward the default camera side. `axis_break` flags a position on the line (within 1e−9 of the XZ span) or across it from the first off-axis view. These are geometric checks. Check actual pupil direction, occlusion and intentional reorientation in the preview.
- `Stage::moving_dialogue_board([&first, &second], frames)` takes two `WorldMark` paths for world-space eye centers and 1–36000 frames. Supply one mark at frame zero for a stationary actor. It samples the stage's native perspective camera and both paths at each integer frame, recording one view per frame and both sampled marks in `moving_eyes`. XZ separation below 0.000001 world units fails with the frame number. This does not check motion between samples.
- `DialogueBoard::axis_breaks()` returns contiguous flagged ranges [start, end) in local frames. The first off-axis sample sets the baseline for the entire report. The serialized `axis_breaks` array is omitted when empty. Use the [read-only review example](../tools/compose/examples/review_axis.rs) on an untrimmed embedded stage to resample the camera against the saved marks. Its report uses the selected owner clock and stage viewport before outer layer transforms. Use `root` or `composition/ID` as the owner. With `--deny-breaks`, the report still goes to stdout and flagged ranges cause exit code 2.
- `DialogueBoard::overlay(prefix, [x, y, width, height])` returns editable layers for up to 128 held shots or a moving board with at most eight layers and Step tracks. Use a unique nonempty ID prefix and a panel inside the frame, with nonnegative top-left pixel origin and at least 96 pixels per side. World +X points right and +Z down. Gold and teal identify the two marks. The active camera arrow turns red for an axis break. A dot indicates a vertical view. Place layers above the matching footage as in [the executable example](../tools/compose/examples/dialogue_board.rs).
- `WorldMark` pairs a zero-based local `frame` with a world XYZ `point` (+Y up). Paths start at frame zero and increase strictly, interpolate linearly and hold their last point. `WorldMark::jump` returns both endpoints and intervening integer marks for a constant-acceleration arc over 2–300000 frames. Positive clearance is measured in world units above the higher endpoint at the continuous apex. Skip repeated endpoints when stitching arcs.
- `JumpRoute::plan(stops, sole_half_xz, clearance, lead)` joins 2–128 `PlatformStop` values on one local clock. Each `arrival` is a WorldMark at the deck top centre, starting at frame zero. `half_xz` and the centred sole half extents are positive world units. Centres and deck half extents are bounded by 1,000,000 per axis. `takeoff` ends the planted hold (last stop sets its review endpoint), before frame 36000. Use positive camera lead frames within each pre-jump hold, at least two flight frames and positive clearance above the higher deck. `feet` drives Stage::travel, `camera` drives Stage::follow with separate offsets and `landings` lists contact frames excluding the initial stance. Each linear foot segment is checked against all solid, axis-aligned columns extending down from the decks. Check upper-body clearance and screen framing separately. Run `cargo run --locked -p rve-compose --example sky_steps -- .tmp/sky.json` with a new output file. See [sky steps](../tools/compose/examples/sky_steps.rs).
- `Stage::travel` adds a root path to the initial local translations of named objects. Use distinct IDs without existing translation tracks, at most 300000 object-mark pairs. `Stage::follow` replaces camera motion using world-space eye and target offsets from the same path. For a level camera during a jump, follow a second path at fixed Y.
- `Stage::paper_cast` returns a film with a 3D backdrop and 1–128 camera-facing `Billboard` actors, up to 300000 actor-frames before scene limits. Each silent `artwork` film has matching fps and duration. Its `anchor` is measured in pixels from top left (+Y down), `units_per_pixel` is positive world scale, and `path` contains in-clip world marks. Perspective or orthographic projection, clipping and depth order use the anchor at integer frames. Transforms hold between samples. Optional same-size foreground geometry inherits the camera and always paints over actors. Add captions to the returned film. Flat actors do not share per-pixel depth or lighting with the set. See [paper cast](../tools/compose/examples/paper_cast.rs).
- `Billboard::formation` lays out 1–128 actors along a shared row-zero centre path. Positive X and Z spacing is in world units. Columns centre on the path, rows recede toward negative Z. The zero-based row and column callback returns a film, anchor and world scale per actor. Keep names inside their actor film. The cast limits and scene validation still apply.
- `Stage::roster_cast` takes the same stage and optional foreground as `paper_cast`. Pair each actor with one or more sorted, nonempty, separated half-open frame ranges within its film. Merge touching ranges first. Re-entry preserves the child clock. During absences the generated depth track holds the actor at the camera plane, outside its positive near clip, so the evaluator skips the child tree. Keep labels in the child film to inherit its projection and depth. The callback receives the scheduled actor count and first frame of each constant run, including empty periods. It returns root overlay layers with unique IDs, for example `|n, f| vec![Layer::text(format!("total_{f}"), n.to_string(), 8., 8., 16., ink, "sans")]` with a registered font. The run sets layer start and end. Simultaneous replacements keep the same counter. Clipping and occlusion do not change the count. See the [moving camera regression](../tools/compose/tests/native_authoring.rs).
- `Stage::orbit` takes target, horizontal-plane orbit with spherical radius, elevation inside ±90°, start/end yaw in degrees from +Z toward +X and inclusive last frame. Up to ten turns, each frame under half a turn.
- `Stage::terrain` builds seeded XZ terrain with world width/depth, amplitude and a 32×32 grid. `Stage::pedestal` makes a cylinder of given radius and height with its top at Y=0.
- `Finish` and `Finish::material` create editable PBR material values. Presets are `Finish::Steel`, `Finish::Gold`, `Finish::Leather`, `Finish::Sapphire` (alpha blend), `Finish::Porcelain`, `Finish::Walnut`, `Finish::Fabric` and `Finish::Stone`.
- `dynamics` uses local pixels, +Y down. `burst` emits a seeded group at frame zero with count, lifetime in frames and tint. `ParticleEmitter` exposes the full native controls.
- `BounceTrack::falling(release, first_hit, start_y, rest_y, restitution, rebounds)` uses zero-based local frame indices and the layer origin Y in pixels from the top. Subtract the radius from surface Y for a centred disk. The first hit follows release by 1–36000 frames. The complete fall through final contact fits 36000 frames. Use a positive drop, restitution in [0,1) and 0–32 rebounds. The `vertical` animation holds before release, samples gravity at integer frames and holds after settling. Each rebound duration rounds to whole frames. Flights below two frames are suppressed. `contacts` contains (frame, relative impact speed) pairs starting at speed 1. Schedule sound and visual reactions with the same contact frames via `Film::cue`. See [coin contact](../tools/compose/examples/coin_contact.rs).
- The [change example](../tools/compose/examples/change.rs) connects a hand release, a camera punch-in, three impacts and an articulated reaction. Run `cargo run -p rve-compose --example change -- change.json` with a new output beside Noto Sans Regular as `font.ttf` and a 48 kHz mono `coin.wav` from the coin preset. A root audio track can continue through the picture cut. The line is captioned without recorded speech.
- `Drop` stores center, velocity in pixels/frame and radius. `liquid` bakes 1–32 drops into smooth-union tracks for 1–1024 frames, with gravity in pixels/frame² and a horizontal floor Y. Drops blend visually and bounce independently.
- `Cloth`, `Cloth::pinned` create a grid (2–64 per axis) with pixel spacing and fixed upper edge. `Cloth::step` integrates one frame of acceleration in pixels/frame² with distance constraints. `Cloth::silhouette` returns a filled vector outline translated to the supplied origin for the current step.
- `limb_rig` converts ordered (frame, target) keys into upper/lower bones in parent pixels using `solve_two_bone_ik`. Positive bend selects the positive elbow angle. Unreachable positions clamp to reach. Use `TwoBoneIkSolution` to inspect the clamp directly.
- `body_rig` builds a 15-bone upright figure for a height of 1 through 1,000,000 pixels. Supply 1–128 ordered `BodyKey` values with owner-local `frame`, `pelvis`, `wrists` and `ankles` in pixels from the top left (+Y down, screen left first), and clockwise `head_degrees`. Attach artwork to pelvis, chest, head or left-/right- followed by arm, forearm, hand, thigh, shin or foot. IK clamps unreachable goals. Feet stay level, with position constrained at key frames only.
- `carrying_rig` takes the same height and keys, an `Arm`, a handle point in item-local pixels from the origin (+Y down), and one finite clockwise owner-space angle in degrees per key. Attach the prop at zero translation to `held-item` and palm artwork to the selected hand. The handle follows the solved wrist between keys. Angles interpolate as supplied, so use 170 and 190 for a short turn across 180. The prop stays attached throughout the rig.
- `routing` provides `production_skills` for ordered English/Turkish brief matching. Run the [router](../tools/compose/examples/route_skills.rs) to print the selected skill names.

Run the [native studio example](../tools/compose/examples/atelier.rs) from the repository root with a fresh output path.

```sh
cargo run -p rve-compose --example atelier -- .tmp/atelier.json
rve validate .tmp/atelier.json
rve preview .tmp/atelier.json --frame 60 --output .tmp/atelier.png
```

## Minimal example

```rust
use rve_compose::prelude::*;

fn main() -> Result<(), String> {
    Film::new(1280, 720, 30, 60)
        .name("minimal")
        .background(Color::hex("#101418"))
        .add(
            Layer::circle("dot", 640.0, 360.0, 80.0, Color::hex("#ff6a1a"))
                .animate(Animation::linear("opacity", [(0, 0.0), (20, 1.0)])),
        )
        .save("scene.json")
}
```

Then `rve validate scene.json` and `rve render scene.json --output out.mp4`.
The copyable [visual checks example](../tools/compose/examples/visual_checks.rs)
shows uniform audio-envelope scale, a light leak, and centered zoom transitions.
`rve_compose::prelude` exports the common types; `Mask`, `Gradient`,
`GradientStop`, `Camera`, `Pose`, `Audio`, `AudioTrack`, `SpringSettling`,
`spring_settling_frame`, the timecode functions and `storyboard` are imported
from the crate root or their module.

## Coordinates and units

- Pixels, origin at the top-left of the film, `y` grows downward.
- `Layer::rect`, `Layer::rounded_rect`, `Layer::text`: `x`/`y` is the
  **top-left** corner. `Layer::circle`: `x`/`y` is the **centre**.
- Rotation and scale act about that same point. Zoom transition groups use
  the film centre as their local pivot. Other layers have no anchor setter;
  author the scene `anchor` field directly for a custom pivot.
- `Mask` positions are film pixels, not relative to the masked layer.
- `Gradient` points are relative to the layer's own origin.
- Frames are `u32`, absolute within the film that owns the layer. Films joined
  by `Film::sequence` or `Film::transition` each keep their own clock from 0.
- Builder methods take `self` and return it; errors surface at `compile`.

## Canvas and film

| Item | Meaning |
|---|---|
| `Film` | A canvas with layers, fonts, optional camera and audio. |
| `Film::new(width, height, fps, duration_frames)` | Integer `fps`; fractional rates are not supported here (edit `fps` in the scene). Background defaults to black. |
| `Film::name(name)` | Scene name. |
| `Film::background(color)` | Root background colour. |
| `Film::font(font)` | Register a font for `Layer::text`. |
| `Film::add(layer)` | Append a layer; later layers paint on top. |
| `Film::actor(actor)` | Append an `Actor`'s generated layers. |
| `Film::camera(camera)` | Root camera; layers then use `Layer::depth`. |
| `Film::audio(audio)` | Attach the sound timeline. |
| `Film::cue(start, end, layers, sounds)` | Place a nonempty event on [start, end) in film frames. Layer windows, transform and mask keys and sound frame ranges are relative to start. Unset layer ends use the cue end. Sound must begin inside the cue and may ring to the film end. Declare audio and assets first. Source samples, word times, rig animation and embedded scene clocks are unchanged. Use unique IDs. |
| `Film::compile()` | Returns the scene as `serde_json::Value`, or the first authoring error. |
| `Film::compile_exposed(samples, numerator, denominator)` | Compiles and validates the final document with 2–16 temporal samples and a positive rational shutter in frames. Exposure applies to the entire root. Keep overlays stationary throughout the shutter. Expanded work limits can reduce usable samples. |
| `Film::save(path)` | Compile and write the JSON file. |
| `Font` | A font declaration. |
| `Font::new(id, path, family)` | `path` is relative to the scene file. |
| `Color` | `[r, g, b, a]` floats in 0..1. |
| `Color::rgb(r, g, b)` | Opaque colour. |
| `Color::rgba(r, g, b, a)` | Colour with alpha. |
| `Color::hex(value)` | `#rrggbb` or `#rrggbbaa`. |

## Layers and shapes

| Item | Meaning |
|---|---|
| `Layer` | One painted element; the constructors set id, position and tint. |
| `Layer::rect(id, x, y, width, height, color)` | Rectangle; `x`/`y` top-left. |
| `Layer::rounded_rect(id, x, y, width, height, radius, color)` | Rectangle with corner `radius`; `x`/`y` top-left. |
| `Layer::circle(id, x, y, radius, color)` | Circle; `x`/`y` centre. |
| `Layer::opacity(opacity)` | Static opacity 0..1. |
| `Layer::rotation(degrees)` | Static rotation about the layer origin. |
| `Layer::scale(x, y)` | Static scale about the layer origin. |
| `Layer::depth(z)` | Distance from the camera plane; needs `Film::camera`. |
| `Layer::frames(start_frame, end_frame)` | Visibility window, end exclusive; an end of 0 means the film's end. |
| `Layer::gradient(gradient)` | Paint with a gradient instead of flat tint. |
| `Layer::mask(mask)` | Clip by a mask. |
| `Layer::effect(effect)` | Append an effect; order matters. |
| `Layer::animate(animation)` | Add a keyframe track; one track per property. The `scale` shorthand expands into `scale_x` and `scale_y`. |
| `Gradient` | Layer paint; 2–16 stops. |
| `Gradient::Linear` | Variant holding `start`, `end`, `stops`. |
| `Gradient::Radial` | Variant holding `center`, `radius`, `stops`. |
| `Gradient::linear(start, end, stops)` | Points are layer-local `[x, y]`; must differ. |
| `Gradient::radial(center, radius, stops)` | Centre is layer-local `[x, y]`. |
| `GradientStop` | `offset` (0..1, increasing) and `color`; build with a struct literal. |

For paths, polygons and lines use [Pen](#procedural-modeling). Use `Layer::native`
and `Film::asset` for linked images or SVG.

## Text

| Item | Meaning |
|---|---|
| `Layer::text(id, text, x, y, size, color, font)` | `x`/`y` is the top-left of the text box; `font` is a `Font` id. Wraps at 900 px. |
| `Layer::max_width(width)` | Change the wrap width; no effect on other layers. |
| `Film::title(id, text, x, y, size, color, font, start, end)` | `x`/`y` locate the text box's top-left in film pixels. Text layer visible for `start..end` with an 8-frame fade in and out. |

Centring and right alignment are not supported: text starts at `x`. Compute
`x` from a measured width, or use a motion document's `align`.

## Animation and easing

| Item | Meaning |
|---|---|
| `Animation` | One track: `property` and `keyframes`. Properties are `x`, `y`, `scale_x`, `scale_y`, `rotation_degrees`, `opacity`. |
| `Animation::new(property, keyframes)` | Sorts the keys by frame. |
| `Animation::linear(property, keys)` | From `(frame, value)` pairs with linear easing. |
| `Animation::reading_hold(first, last, fade_in, fade_out)` | Opacity 1 from first to last local frame inclusive. Eased fades take the specified frame counts immediately before and after. A zero fade holds full opacity on that side until the layer boundary. Requires ordered frames, room before first and no integer overflow. Fit the outgoing fade inside the layer. See [postmarks](../tools/compose/examples/postmarks.rs). |
| `Keyframe` | `frame`, `value`, `easing` (applies to the segment after the key). |
| `Keyframe::new(frame, value)` | Key with `Easing::EaseInOut`. |
| `Keyframe::linear(frame, value)` | Linear key. |
| `Keyframe::with_easing(frame, value, easing)` | Key with a chosen `Easing`. |
| `Easing` | Segment easing written into scene keyframes. |
| `Easing::Linear` | Constant speed. |
| `Easing::EaseInOut` | Cubic Bézier (0.42, 0, 0.58, 1). |
| `Easing::EaseIn` | Cubic Bézier (0.7, 0, 0.84, 0). |
| `Easing::EaseOut` | Cubic Bézier (0.16, 1, 0.3, 1). |
| `Easing::Step` | Hold, then jump. |

### Motion schedules

Detail: [MOTION_SCHEDULE.md](MOTION_SCHEDULE.md).

| Item | Meaning |
|---|---|
| `Motion` | A tree of timed tweens; durations are frames. |
| `Motion::Wait` | Variant: pause for N frames. |
| `Motion::Tween` | Variant: one property of one layer, `from` → `to`. |
| `Motion::SampledTween` | Variant: tween baked per frame from a `Curve`. |
| `Motion::Sequence` | Variant: children one after another. |
| `Motion::Parallel` | Variant: children together. |
| `Motion::Stagger` | Variant: children offset by a fixed number of frames. |
| `Motion::Repeat` | Variant: a child repeated `count` times. |
| `Motion::tween(layer, property, from, to, duration, easing)` | Build a tween on a layer id. |
| `Motion::sampled_tween(layer, property, from, to, duration, curve)` | Tween with any `Curve`, exact at integer frames. |
| `Motion::sequence(children)` | Run in order. |
| `Motion::parallel(children)` | Run together. |
| `Motion::stagger(offset, children)` | Start each child `offset` frames after the previous. |
| `Motion::repeat(count)` | Repeat this motion. |
| `Motion::ping_pong(layer, property, from, to, duration, cycles, easing)` | Out-and-back tween, `cycles` times. |
| `Motion::compile()` | Resolve to a `MotionSchedule`; rejects conflicting tracks and jumps. |
| `MotionSchedule` | `duration_frames` and per-layer `tracks`. |
| `MotionProperty` | The animatable property of a tween. |
| `MotionProperty::X` | Horizontal position, pixels. |
| `MotionProperty::Y` | Vertical position, pixels. |
| `MotionProperty::ScaleX` | Horizontal scale. |
| `MotionProperty::ScaleY` | Vertical scale. |
| `MotionProperty::RotationDegrees` | Rotation. |
| `MotionProperty::Opacity` | Opacity 0..1. |
| `Film::with_motion(motion)` | Attach a schedule to the film's layers; fails if a layer already has that track or the motion leaves its window. |

### Cue sheets

Detail: [CUE_SHEETS.md](CUE_SHEETS.md).

| Item | Meaning |
|---|---|
| `CueSheet` | Named `cues` plus `placements` of motions at cues. |
| `Cue` | `name` and `position`. |
| `CuePosition` | Where a cue sits. |
| `CuePosition::Frame` | Variant: an absolute frame. |
| `CuePosition::Relative` | Variant: `offset` frames from another `cue`. |
| `CuePlacement` | A `motion` that starts at a `cue`. |
| `CueSheet::renamed(old, new)` | Rename a cue and its references. |
| `CueSheet::shifted(offset)` | Move the whole sheet by signed frames. |
| `CueSheet::resolve()` | Returns a `ResolvedCueMotion`. |
| `ResolvedCueMotion` | `cue_frames`, the combined `motion`, `duration_frames`. |
| `Film::with_cues(cues)` | Attach a sheet; returns the film and the resolved cue frames. |

### Value interpolation

Pure functions for computing keyframe values; they do not touch a film.
Detail: [COMPOSE.md](COMPOSE.md), [STRING_INTERPOLATION.md](STRING_INTERPOLATION.md).

| Item | Meaning |
|---|---|
| `interpolate(input, input_range, output_range, options)` | Map a number through matching ordered ranges. |
| `InterpolationOptions` | `left`, `right`, `curves`, `output`, `posterize`. |
| `Extrapolate` | Behaviour outside the input range. |
| `Extrapolate::Extend` | Continue the end segment. |
| `Extrapolate::Clamp` | Hold the end value. |
| `Extrapolate::Wrap` | Repeat the range. |
| `Extrapolate::Identity` | Return the input unchanged. |
| `OutputMapping` | How output values blend. |
| `OutputMapping::Linear` | Direct scalar blend. |
| `OutputMapping::PerceptualScale` | Blend scale by signed area. |
| `interpolate_string(input, input_range, output_range, options, kind)` | Interpolate numbers inside matching strings, or colours. |
| `StringInterpolationKind` | Selects the string mode. |
| `StringInterpolationKind::Template` | Strings identical except for their numbers. |
| `StringInterpolationKind::Color` | Hex, `transparent`, `rgb()`, `rgba()`. |
| `Curve` | Easing equations for `interpolate` and `Motion::sampled_tween`. |

`Curve` variants: `Curve::Linear`, `Curve::Step`, and In / Out / InOut forms of
each family: `Curve::InQuad`, `Curve::OutQuad`, `Curve::InOutQuad`,
`Curve::InCubic`, `Curve::OutCubic`, `Curve::InOutCubic`, `Curve::InQuart`,
`Curve::OutQuart`, `Curve::InOutQuart`, `Curve::InQuint`, `Curve::OutQuint`,
`Curve::InOutQuint`, `Curve::InSine`, `Curve::OutSine`, `Curve::InOutSine`,
`Curve::InExpo`, `Curve::OutExpo`, `Curve::InOutExpo`, `Curve::InCirc`,
`Curve::OutCirc`, `Curve::InOutCirc`, `Curve::InBack`, `Curve::OutBack`,
`Curve::InOutBack`, `Curve::InElastic`, `Curve::OutElastic`,
`Curve::InOutElastic`, `Curve::InBounce`, `Curve::OutBounce`,
`Curve::InOutBounce`.

### Springs and timecode

| Item | Meaning |
|---|---|
| `SpringConfig` | `from`, `to`, `mass`, `stiffness`, `damping`, `initial_velocity` (units per second), `delay_frames`, `clamp_position`. |
| `spring_at_frame(frame, fps_numerator, fps_denominator, config)` | Returns a `SpringSample` at a fractional frame. |
| `SpringSample` | `value` and `velocity` (units per second). |
| `spring_settling_frame(config, fps_numerator, fps_denominator, position_tolerance, velocity_tolerance, max_frame)` | Conservative frame after which the spring stays within tolerance. |
| `SpringSettling` | Result of the settling search. |
| `SpringSettling::Settled` | Variant: settled by `frame`. |
| `SpringSettling::NotSettledWithinLimit` | Variant: still moving at `max_frame`. |
| `SpringSettling::Unbounded` | Variant: undamped, never settles. |
| `format_timecode(frame, numerator, denominator, drop_frame)` | Frame index to an SMPTE label. |
| `parse_timecode(label, numerator, denominator, drop_frame)` | SMPTE label to a frame index. |

A spring is not a keyframe easing here; sample it per frame into
`Animation::linear` keys.

## Actors

A blockout figure built from rectangles. `x` is the figure's centre line and
`y` the baseline 5 × `scale` pixels below its feet; at `scale` 1 its head starts 278 px above the baseline.
Action `start`/`duration` are frames.

| Item | Meaning |
|---|---|
| `Actor` | The figure and its queued actions. |
| `Actor::new(id, x, y)` | `x` is the centre line and `y` the baseline 5 × `ActorStyle::scale` pixels below the feet; its layers are named `id-part` (for example `hero-torso`). |
| `Actor::style(style)` | Apply an `ActorStyle`. |
| `ActorStyle` | `body`, `trim`, `visor` colours and `scale`; has `Default`. |
| `Actor::armed()` | Add a sidearm; `Actor::shoot` flashes at its muzzle. |
| `Actor::walk_to(to_x, start, duration)` | Walk horizontally to `to_x`. |
| `Actor::punch(arm, start, duration)` | Punch with an `Arm`. |
| `Actor::kick(leg, start, duration)` | Kick with a `Leg`. |
| `Actor::shoot(start, duration)` | Right-arm thrust plus a muzzle flash. |
| `Actor::crouch(start, duration)` | Crouch and return. |
| `Actor::jump(start, duration)` | Jump and land. |
| `Actor::hit(start, duration)` | Recoil from a hit. |
| `Actor::fall(start, duration)` | Fall over. |
| `Actor::pose(pose, start, duration)` | Blend to a `Pose` and hold it. |
| `Arm` | Which arm. |
| `Arm::Left`, `Arm::Right` | The two arms. |
| `Leg` | Which leg. |
| `Leg::Left`, `Leg::Right` | The two legs. |
| `Pose` | Limb angles in degrees: `head`, `torso`, `arm_l`, `arm_r`, `leg_l`, `leg_r`. |
| `Pose::new(head, torso, arm_l, arm_r, leg_l, leg_r)` | Custom pose. |
| `Pose::guard()` | Preset: fists up. |
| `Pose::aim()` | Preset: right arm extended. |
| `Pose::hit()` | Preset: recoil. |

Imported character art and bone rigs are not supported here; see
[RIGS.md](RIGS.md).

## Effects

| Item | Meaning |
|---|---|
| `Effect` | A layer effect. Sigmas and offsets are pixels. |
| `Effect::DropShadow` | Variant holding `offset`, `sigma`, `color`. |
| `Effect::Bloom` | Variant holding `threshold`, `knee`, `sigma`, `intensity`. |
| `Effect::Grain` | Variant holding `amount`, `seed`, `hold_frames`, `chromatic`. |
| `Effect::drop_shadow(offset, sigma, color)` | `offset` is `[dx, dy]`; positive moves the shadow right and down. |
| `Effect::bloom(threshold, knee, sigma, intensity)` | Glow from bright areas. |
| `Effect::grain(amount, seed, hold_frames, chromatic)` | Film grain that changes every `hold_frames`. |
| `Film::light_leak(id, center, radius, start, end, tint)` | Soft radial glow at film-pixel `center`, fading in and out over `start..end`. |
| `Film::vignette(id, strength)` | Full-frame darkened edges, `strength` 0..1. |

Blur, glow, displacement and the other scene effects are not exposed; see
[EFFECTS.md](EFFECTS.md) and add them to the compiled scene.

## Transitions

Detail: [TRANSITION_TIMELINE.md](TRANSITION_TIMELINE.md).

| Item | Meaning |
|---|---|
| `Film::transition(a, b, transition, overlap)` | Join two films with `overlap` shared frames. Both need the same size and fps, no audio, and `overlap` shorter than each. |
| `Film::crossfade(a, b, overlap)` | `Film::transition` with `Transition::Fade`. |
| `Transition` | The transition kind. |
| `Transition::Fade` | Cross-dissolve of two opaque films. |
| `Transition::SlideLeft`, `Transition::SlideRight`, `Transition::SlideUp`, `Transition::SlideDown` | Both films move one film-width (or height) in that direction; the incoming one pushes the outgoing one out. |
| `Transition::WhipLeft`, `Transition::WhipRight` | Accelerate then decelerate across one viewport width over the overlap in frames. Use [whip](../tools/compose/examples/whip.rs) with a new scene path and relative font path. |
| `Transition::WipeLeft`, `Transition::WipeRight`, `Transition::WipeUp`, `Transition::WipeDown` | The incoming film starts at the left, right, top or bottom edge respectively and the edge moves across the frame. |
| `Transition::Zoom` | The outgoing film shrinks to 0.82 while the incoming one fades in settling from 1.18. Both scale around the film centre. |
| `Transition::ZoomOut` | The outgoing film grows while the incoming one settles from small, both around the film centre. |
| `Transition::Iris` | A circle grows from the centre of the incoming film. |

For two dated letters and a vote, run `cargo run -p rve-compose --example postmarks -- postmarks.json 17 18` beside a Noto Sans Regular file named `font.ttf`. The output path must be new. Supply two distinct October days (1–31) or omit both for 17 and 18. The [example](../tools/compose/examples/postmarks.rs) separates the text plates across the shutter boundary.

For the isolated 1080×1920 camera move use `cargo run -p rve-compose --example postmarks -- --closeup insert.json 17 18`. This 90-frame insert at 30 fps uses eight shutter samples, a compound paper cutout and two independently timed archive labels. The text travels outside the canvas during the whip. Inspect the settled letters separately from the transit frames.

## Masks

| Item | Meaning |
|---|---|
| `Mask` | A rectangle or circle that clips one layer. |
| `Mask::rect(width, height)` | Rectangle mask; its position is the top-left corner. |
| `Mask::circle(radius)` | Circle mask; its position is the centre. |
| `Mask::position(x, y)` | Film pixels; default `(0, 0)`. |
| `Mask::invert()` | Hide the inside instead of the outside. |
| `Mask::animate(animation)` | Animate the mask's own transform (for example `scale_x` for a wipe). |

Text, image and path masks are not supported here; the scene `mask` accepts them.

## Camera

Detail: [CAMERAS.md](CAMERAS.md).

| Item | Meaning |
|---|---|
| `Camera` | Perspective camera giving parallax to layers with `Layer::depth`. |
| `Camera::new(width, height)` | Identity view for that canvas: centred, focal length = `width`. |
| `Camera::distance(distance)` | Distance of the camera in front of the depth-0 plane. |
| `Camera::focal_length(pixels)` | Focal length in pixels. |
| `Camera::clip(near, far)` | Clip distances; `0 < near < far`. |
| `Camera::animate(animation)` | Tracks named `x`, `y`, `z`, `zoom`, `roll_degrees`. |

## Audio

The `library` function `speaker_dialogue(scene, stem, track_ids, acting, gate, peak)` takes the full-length PCM16 WAV from `rve audio-stems --speaker` and the matching track IDs for one role. Pass the original validated scene (1–1,000,000 frames), ordered acting keys and linear amplitude thresholds as for `dialogue`. The sample rate, channel count and length must match. Frame boundaries use the absolute rational scene clock. The result is one `ActingKey` per frame with blink, grip and smile interpolated. Jaw motion uses RMS energy across channels, resetting outside the union of the selected half-open track intervals. Nonzero audio outside those intervals is rejected. A different recording occupying the same intervals cannot be identified by timing. This measures loudness and does not infer phonemes or separate a premixed performance. See [speaker jaw](../tools/compose/examples/speaker_jaw.rs).

Detail: [AUDIO.md](AUDIO.md).

| Item | Meaning |
|---|---|
| `Audio` | Sound timeline: WAV assets and tracks. Needs at least one of each. |
| `Audio::new(sample_rate, channels)` | Output format. |
| `Audio::asset(id, path)` | Declare a WAV file. |
| `Audio::track(track)` | Add an `AudioTrack`. |
| `Audio::word(text, start_sample, end_sample)` | Append one cue on the root output sample clock, zero-based and end-exclusive, in nonoverlapping order. A timeline with only cues and no assets or tracks is silent. |
| `Layer::highlight_words(first, active, mode)` | Bind a text layer to consecutive root audio cues starting at zero-based index `first`. Use an active `Color` and `scene::KaraokeMode::Step` or `ClusterSweep`. The layer color returns after each cue. Match punctuation and UTF-8 text exactly. Spaces and hard line breaks can separate cues. One cue cannot cross a line break. |
| `AudioTrack` | Struct literal: `id`, `asset`, `start_frame`, `end_frame`, `source_start_sample`, `source_end_sample`, `gain`, `fade_in_samples`, `fade_out_samples`, `channel_map`, `looped`. |
| `AudioEnvelope` | Per-frame loudness of a PCM16 WAV, normalised to 0..1, for driving keyframes. |
| `AudioEnvelope::from_wav(path, fps_numerator, fps_denominator, duration_frames)` | Read the file and measure each frame. |
| `AudioEnvelope::peak()` | Largest value. |
| `AudioEnvelope::scale_track(min, max)` | A uniform `scale` animation following loudness. `Layer::animate` expands it into matching `scale_x` and `scale_y` tracks. |
| `AudioEnvelope::beats(threshold)` | Frames where loudness first crosses `threshold`. |

Films with audio cannot go through `Film::transition`; attach `Film::audio`
to the joined film.

## Sequencing

| Item | Meaning |
|---|---|
| `Film::sequence(films)` | Play films one after another; each keeps its own clock and background. All need the same size and fps. |
| `Film::choice_reel(alternatives, labels, question, font, seconds)` | Append two same-size, same-fps visual films A and B, then replay both side by side from frame zero with distinct short labels, a question and a 1–300 second countdown. Both clips must cover the countdown. Add audio at the root afterwards. Check total duration including the opening, both clips and the countdown before export. This produces a visual poll without collecting votes. See [decision.rs](../tools/compose/examples/decision.rs). |
| `Film::parallel(films)` | Overlay films from frame 0; the first film's background shows, later backgrounds are dropped. |
| `Film::foreground(self, artwork, start, from, to)` | Place a different-sized film over the base for its local duration, starting at parent frame `start` (inclusive). Its top left moves linearly from `from` to `to` at the exclusive end, in parent pixels from the upper left (+x right, +y down). Both backgrounds retain alpha. Require equal positive fps, finite coordinates and a nonempty insert fitting the base timeline. Attach audio after assembly. See the [foreground example](../tools/compose/examples/foreground.rs). |

## Storyboard

`rve_compose::storyboard`. A shot list that compiles to a `Film::sequence`
with a fixed built-in layout. Detail: [COMPOSE.md](COMPOSE.md), "Storyboard IR".

| Item | Meaning |
|---|---|
| `Storyboard` | `title` and `shots`; serialisable as JSON. |
| `Storyboard::new(title)` | Empty board. |
| `Storyboard::title_card(title, subtitle, duration_frames)` | Append a `StoryboardShot::Title`. |
| `Storyboard::statement(text, caption, duration_frames)` | Append a `StoryboardShot::Statement`. |
| `Storyboard::end_card(title, subtitle, duration_frames)` | Append a `StoryboardShot::End`. |
| `Storyboard::explainer(title, hook, points, close, beat_frames)` | Title card, one statement per `(text, caption)` point, end card. |
| `Storyboard::from_json(bytes)` | Parse a board. |
| `Storyboard::to_json()` | Serialise a board. |
| `Storyboard::validate()` | Reject empty titles, empty boards, zero-length shots and actions outside their shot. |
| `Storyboard::diagnostics()` | Warnings and errors as `Diagnostic` values, without failing. |
| `Storyboard::compile(width, height, fps, font)` | Build the `Film`. |
| `StoryboardShot` | One shot. |
| `StoryboardShot::Title` | `title`, `subtitle`, `duration_frames`. |
| `StoryboardShot::Statement` | `text`, `caption`, `duration_frames`. |
| `StoryboardShot::End` | `title`, `subtitle`, `duration_frames`. |
| `StoryboardShot::Duel` | `title`, `caption`, `duration_frames`, and `hero` / `enemy` actor cues. Struct literal only. |
| `ActorCue` | `x`, `y` (as `Actor::new`), `armed`, `actions`. |
| `ActorCueAction` | One timed action, mirroring the `Actor` methods. |
| `ActorCueAction::WalkTo` | `to_x`, `start`, `duration`. |
| `ActorCueAction::Punch`, `ActorCueAction::Kick` | `right` (false is left), `start`, `duration`. |
| `ActorCueAction::Shoot`, `ActorCueAction::Fall`, `ActorCueAction::Crouch`, `ActorCueAction::Jump`, `ActorCueAction::Hit` | `start`, `duration`. |
| `Diagnostic` | `severity` (`warning` or `error`), `code`, `shot`, `message`. |
| `Diagnostic::is_error()` | True for errors. |

Shot layout, colours and type sizes are fixed; for custom layouts build the
films yourself and join them with `Film::sequence`.
