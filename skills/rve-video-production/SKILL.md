---
name: rve-video-production
description: Create, inspect, refine, preview, validate, and export editable video scenes with this repository's Rust Video Engine CLI. Use when producing media from this project; does not provide capabilities beyond the checked-in CLI.
---

# Rust Video Engine production workflow

For a choice ending, stage two actions from the same starting state before the final comparison. Use [decision.rs](../../tools/compose/examples/decision.rs) with a new scene path next to `font.ttf`. `Film::choice_reel` plays A and B then restarts each local clock for the two panels. Make the difference visible early in each clip. Keep the labels short, inspect their contrast, and add narration and word cues to the assembled root film. Store the selected outcome separately for the next episode.

For fixed-layout word emphasis in a Rust-authored scene, follow the [prop acting example](../../tools/compose/examples/prop_acting.rs). Pass an unused scene path and a project-relative font path. Use `Audio::word` with the actual output sample intervals, then `Layer::highlight_words` on the complete line. Keep punctuation identical and place hard breaks between cues. Compare Step and ClusterSweep against the same clock and inspect a pause and a repeated word. A silent cue timeline is suitable for blocking only. Recheck the times against the recorded take before delivery.

For original scenes, default to [procedural drawing and modeling](../rve-procedural-modeling/SKILL.md) in Rust. Keep imported models optional and preserve any supplied references the brief requires.

Use the [brief router](../README.md#select-a-rust-production-workflow) before choosing specialist skills. Write generators and supporting calculations in Rust. Use the existing Rust CLI for declarative documents and asset import. For procedural shots, start from [rve-compose](../../docs/COMPOSE_REFERENCE.md), keep the Rust source and lockfile with the project, and emit an editable scene. Keep custom logic out of the engine when an example or project crate suffices. Avoid Python at every stage, including scene assembly, SVG generation, font measurement, QA and contact sheets.

For intentional assemblies, inspect moving parts at their extremes. Do not rename layers to evade QA. Record remaining findings alongside the inspected frames and the actual command exit status.

Before writing a motion document, run `rve motion reference` (the page is `docs/MOTION_REFERENCE.md`). It lists every field, where `x`/`y` are measured from for each element kind, and the budgets that reject a scene. Do not report a capability as missing without checking it there.

For recurring sets, start with the [village and scoped edit examples](../../docs/COMPOSE.md#set-construction-and-targeted-edits). Inspect the edit report before writing a sibling candidate. Use the existing CLI edit operations for changes outside that small grammar. For liquid contact, use [Fluid](../../docs/COMPOSE_REFERENCE.md#native-production), check wall clearance and inspect seams between 2D groups. For a 3D shot, sample the surface at the project frame rate and check the mesh budget before baking a sequence. Keep the initial state and solver inputs with the project.

For paired reviews of directing or editing revisions, follow the [editorial comparison workflow](references/editorial-comparison.md).







Use the installed CLI and matching source release. Keep inputs and outputs in the user-approved workspace.

For Canvas JSON and the bounded native HyperFrames import, use the
project's [CLI skill](../rve-video/SKILL.md#imported-authoring); what the
importer accepts is in the [import coverage](../../docs/HYPERFRAMES_IMPORT_COVERAGE.md),
and what was tested is in the [ledger](../../docs/FIVE_FRAMEWORK_SCOPE.md). The
importers do not provide browser or upstream parity. Do not generate imagery
with an image model.
Nested block/flex layout, inherited typography and admitted local `@font-face`
sources are documented in [HTML layout](../../docs/HYPERFRAMES_LAYOUT.md).
Canvas image rotation/reflection and PNG source rectangles use the ordered
command format. See [image transforms](../../docs/CANVAS_IMAGE_TRANSFORMS.md)
and the Scene28 source-region guide. Crops retain
the original PNG and have explicit numeric/filter limits; general GPU nearest
sampling, complete text semantics and compositing are not supported. Existing
scenes require explicit migration before source-region edits. Respect the user's
current restrictions on rendering and media operations.
The media copy guide documents the
source-level CLI routes for external assets and their publication limits.
The direct RVE workspace source also includes project-local silent AV1/MP4
import; read the video import guide for
its clock, format, ownership and linked-file limits. Probing decodes a frame;
do not perform it under a no-media instruction.
For existing project-local PNG/SVG assets, see the direct RVE workspace
image import guide. This source-level
workflow links files rather than packaging or hash-pinning them; there is no
CLI import command for it.
To place a static 3D model in an existing editable project, run
`rve model import model.glb --project PROJECT --name LAYER_ID --pbr`.
For standalone studio-lit PBR imports, add `--environment studio` (or `warm_studio`, `cool_studio`, `sunset`) and `--agx`, or author `kind: "model_3d"` directly inside `motion.json` (see [rve-3d-showcase](../rve-3d-showcase/SKILL.md)).
Preview the updated scene at a frame where the surrounding layers are visible.
Use a fresh layer ID for each placement. The response reports the captured
source and the scene version before and after placement. For an animated GLB,
use `rve model inspect model.glb --clips` to find the clip index. Add
`--animation N` to the placement command. The scene must be long enough to
cover that clip at its existing frame rate. See the
[native model workflow](../../docs/GLTF_IMPORT_STATUS.md).

For explicitly declared fonts and bounded native Scene29 Canvas text, see the
Canvas text guide. The direct RVE workspace
is distinct from `.ecproj` conversion and does not provide browser parity.
The included example is authoring data, not a render.
For managed scenes, use the explicit source-aware Scene28 workflow in the
managed upgrade guide. Preserve
ownership and do not assume an draft is the saved CLI input.
Missing or mismatched sources must fail without silently detaching ownership.
Keep initiated video outputs at or below 300 seconds unless the user
explicitly authorizes a longer output.

For matching numeric strings or explicit encoded-sRGB color values, use
[`rve interpolate-string`](../../docs/STRING_INTERPOLATION.md). Repeat
`--output-value` for each authored value so commas inside color functions stay
intact. This outputs JSON values and does not modify scene properties or render.
String identity extrapolation, mismatched units and unsupported CSS are errors.

For two existing AV1/MP4 outputs, the standalone
`compare-frames --video` workflow
matches actual decoded PTS and reports unmatched timestamps and coded-pixel
metrics. It does not infer alignment from FPS, evaluate audio or grant human
visual approval. Keep its source/build evidence distinct from unperformed
media comparisons. Respect the user's current execution restrictions and
identify comparisons that were not actually performed.

For spoken shorts, subtitle complaints or a dialogue edit, use the [dialogue subtitle pass](references/dialogue-edit.md) before export. It covers transcript coverage, timing against the final take and phone-size review.

For episodic fiction, start with the [screenwriting skill](../rve-screenwriting/SKILL.md) for the season and episode cards, then use the [storyboard skill](../rve-storyboard/SKILL.md) to stage the selected episode. For recurring cast or revisions across cuts, carry the [character continuity ledger](../rve-character-continuity/SKILL.md) into the next shot or episode. An existing approved script can go directly to staging.

For a new prompt, script, storyboard or creative direction, begin with
[the production planning workflow](references/planning.md). It covers character
pose continuity, editable parts, and preserving the inputs behind a delivered
version; scene JSON alone does not freeze linked assets.

For compact motion compositions, `rve motion` also accepts declared existing
PNG and SVG files as image elements; the [motion guide](../../docs/MOTION.md)
describes the asset IDs, safe scene-relative paths and element dimensions.
This compiles references to existing files and does not create images or copy
assets. Keep the files beside the output project and validate the scene.

Use [reusable nested components](../../docs/MOTION.md#components-and-component-files)
for repeated animated groups. Instances have separate local clocks; define
component-local variables and bindings and pass `params` for per-instance
values. Root bindings can still affect the shared definition. This authoring
path is CLI-only. Reuse JSON libraries through root-relative `component_files`;
the motion guide explains file limits and the distinction between input and
output asset roots. Set `playback_start_frame` on a component instance to start
its child clock later; this adds an isolated surface and does not change speed.

For bounded AV1-in-MP4 footage, the motion CLI can declare a `clip` asset and
`video_clip` element with explicit source frame rate and trim. Clips can set a
positive rational `playback_rate`; set the same rate and matching timing on a
separate audio track when needed. Clips do not automatically extract or link
audio. The motion CLI emits the current scene schema;
preview and rendering require a CLI built with `--features clip-decode` and
reject embedded clip audio. See [video clips](../../docs/MOTION.md#video-clips)
for the supported input and timing limits. 


For a static, otherwise unmodified image layer, `rve fit-image-box` and
`rve fit-svg-box` support `--fit contain|cover|fill|none|scale-down` with
alignment and an explicit owner-local box; see the [image fit guide](../../docs/IMAGE_BOX.md).
Overflow is clipped by a mask. For animated `rve motion` image or SVG elements,
set `fit` directly; image variables can bind their `fit` field explicitly to the
matching PNG element. The [motion guide](../../docs/MOTION.md#assets-images-and-clips)
documents source paths, clipping, resampling and recompilation after asset changes.

For reusable text and numeric variants, `rve motion inspect` and
`rve motion compile` accept `--variables path/to/values.json` with explicitly
declared scalar bindings; see [CLI composition variables](../../docs/MOTION.md#variables-and-bindings).
For manual copy, layout, color or timing tweaks that survive regenerating `motion.json`,
place non-destructive patches in a project-relative `overrides_file` or pass
`--overrides path/to/overrides.json` (`elements.<id>` and `scenes.<id>`); unmatched IDs
emit an `unused_override` diagnostic.
When inspection precedes compilation to a different directory, pass the same
prospective `--output` scene path to `inspect`; it selects the asset root and
does not create or replace that file.

For a collection of parameterized compositions and batch variants, use
`rve compositions list|inspect|plan|compile` and the
[composition registry workflow](../../docs/COMPOSITION_JOBS.md). Registry props
use declared Motion variables; metadata comes from the actual compiled scene.
Plans identify sources, props and scene bytes, and separately report captured
analysis inputs. They do not embed all external media or execute render jobs.
A plan flag indicating duration over 300 seconds is a requirement for explicit
render authorization, not authorization to start that video.

For dependencies between animated properties, use the CLI-only
[signal graph](../../docs/MOTION_SIGNALS.md). It supports stateless frame/time
evaluation, component variables and editable generated tracks. Nonlinear
sampling at integer frames does not prove subframe or motion-blur equivalence.
`rve signal-sample` directly queries a standalone graph at a rational subframe;
provide resolved variables explicitly. It does not resolve composition/component
defaults or apply bindings, and does not change the integer-baked render path.
For more than two motion points on one property, use CLI `keyframes` tracks
with scene-local ordered frames and per-segment easing; see
[multiple motion keyframes](../../docs/MOTION.md#animate-and-keyframes).
To show an element during only part of its scene, use scene-local
`start_frame`/`end_frame`; [element windows](../../docs/MOTION.md#visibility-windows)
describe their interaction with entrances, exits and animation clocks.
For native layer-local linear or radial paint, see
[motion gradients](../../docs/MOTION.md#colour-theme-tokens-and-gradients), including the fitted-image
viewport sampling detail and text contrast warning. Fitted PNG/SVG
elements support both linear and radial paint.
For linked SVG parts that need native point edits, use the bounded
[editable vector workflow](../../docs/EDITABLE_VECTORS.md): `rve svg-explode`
. Preserve the original asset and inspect color/AA
differences; this is a supported-subset reconstruction, not complete SVG parity.
Native group opacity and supported clip unions/intersections retain editable
subcomposition/vector-mask geometry. Use group navigation for parts; branch-local
clips preserve union/intersection association within bounded topology and expression
admission. Affine strokes may become filled outlines with conversion-scale tolerance;
do not promise live centerline width or unlimited zoom quality for those outlines.
The same guide documents whole-group Film transitions and their opaque-surface,
background, clock and audio limits. Do not build another whole-image pose swap
when existing rigged parts and editable paths meet the scene's needs.
For audible sound in a motion project, use the CLI-only `audio_timeline`;
the older `audio.path` drives reactive animation and does not add output sound.
An audio track may set a positive rational `playback_rate`, which changes both
speed and pitch. Source word-cue projection uses the same rate. Matching a video
clip requires an explicitly matched separate audio source and trim.
`linked_audio_tracks` derives placement and speed from a clip, including nested
component instances addressed by `instance_path`. The required audio source
start is the sample matching the first frame of the resulting visible window,
including any ancestor clipping. It does not extract embedded audio or infer
matching content. See the clip link example in the motion documentation.
For opt-in linear audio scene transitions, set `scene_crossfade` on a linked
track; the scene-overlap gain multiplies explicit track fades. The audio fade
is independent of the visual opacity curve and does not limit loudness.
See [audible output audio](../../docs/MOTION.md#audio) for roots,
native mixer options and export details.
For two-source flash, chromatic-split, whip-pan, cinematic-zoom, gravitational-lens,
sdf-iris, ripple-waves, light-leak, ridged-burn or crossfade transitions, use the editable
[`transition-render` timeline](../../docs/TRANSITION_TIMELINE.md). Version 2
defaults to `power2.inOut`; version 1 remains linear. Source scenes must share
dimensions and frame rate, and their audio formats must match when both have
audio. Versions 3 and 4 support up to 64 ordered scenes, cuts and per-boundary
effects; they reject three-scene overlaps. If a transition omits its shader,
v3 defaults to flash and v4 to crossfade. Iris, ripple, light leak and ridged burn
accept a per-boundary `accent` such as `"#f04010"`; see the timeline reference
for defaults and compatibility limits. Audio crossfades are
linear and subject to the documented PCM and fractional-boundary limits.
For motion recipes with these shader transitions, use `rve motion
compile-timeline motion.json --output timeline.json` and preview with `rve
transition-timeline-preview timeline.json --frame 45 --backend cpu --output preview.png`.
An incoming `{"transition":{"frames":15}}` or `"transition_frames":15`
without a transition object selects crossfade in this timeline workflow;
an omitted transition with zero frames is a cut.
The source and generated timeline share a directory; existing outputs are
protected. A recipe's `audio_timeline` plays once on the global timeline clock;
linked clip audio follows its scene or nested instance window and optional scene
crossfades. Referenced root IDs must be unique across scenes. Root-element
reactive scale tracks on roots and nested components use `audio.path` on the
global clock with per-instance playback offsets. Specialization consumes extra
composition/keyframe budget. The captured analysis source is not automatically
audible and must remain available to open the timeline. Component-local reactive
tracks are supported by `compile-timeline`, not the older `motion compile` path.
See the motion guide for details.
Overrides are data, not expressions, and must match the declared types. This
interface is CLI-only .

## Create or continue a scene

For a readable insert that moves between two pages, use
[`Animation::reading_hold`](../../docs/COMPOSE_REFERENCE.md) on each text track.
Count the frames when the message and its identifying details are both fully
visible. End the outgoing fade before the pan and begin the incoming fade on
arrival. Give the viewer time to read the actual copy on a phone. The
[postmarks example](../../tools/compose/examples/postmarks.rs) animates a
cancellation mark independently while the text holds still.

For a passing vehicle or shutter, use [Film::foreground](../../docs/COMPOSE_REFERENCE.md)
with transparent openings. Keep the caption on the parent after assembly.
Inspect the signal, reaction, first occlusion, open window, edge crossing and
exit in order. Seek back to the open window and compare the caption strip
against a stationary frame. For a choice, check each replay against its own
take at the same local time. The [Rust example](../../tools/compose/examples/foreground.rs)
writes a new scene with `cargo run -p rve-compose --example foreground -- shot.json`
in a directory containing NotoSans-Regular.ttf.

From the repository root, use a release CLI built from the current checkout;
an existing binary can predate new commands. The documented build command
stores Cargo data in this checkout:

```sh
cargo build --release --locked -p rve-cli
rve project new artifacts/my-video --style flat-vector
```

Use the optimized release binary for throughput measurements. Debug builds can
be substantially slower; a controlled, narrow fixed-frame comparison is
recorded in the AV1 profiling evidence.
That result is not a general speed guarantee and does not justify changing the
portable CPU target or quality settings.

Project creation requires a new directory. It creates an editable `scene.json` and bundled assets; the documented default example is 1920×1080, 60 FPS, and 600 frames (10 seconds). Keep all file and asset paths within the project and respect the scene format's path checks. Inspect the project and read [docs/SCENE_FORMAT.md](../../docs/SCENE_FORMAT.md) before changing unfamiliar fields:

```sh
rve inspect artifacts/my-video/scene.json
```

Read the actual scene's `schema_version` from inspection, then use that value
with `rve schema --version N --output NEW_SCHEMA`. Do not assume a version from
another example or migrate the scene merely to match a schema example.

Use `rve project inputs SCENE` to audit declared font, visual and audio paths
and their captured BLAKE3 hashes; add `--sizes` for captured byte lengths.
This is not a complete package manifest and
does not guarantee inputs remain unchanged after capture; see the
[input audit guide](../../docs/PROJECT_INPUT_AUDIT.md).

For an editable project handoff, package declared inputs with an explicit
output byte budget. Managed recipes require `--include-managed` and their own
source byte budget. Include each additional project-relative license or other
needed file with `--extra` and an aggregate `--max-extra-bytes`; the engine
does not discover every dependency automatically.

For a captured project snapshot, see the
captured archive guide; follow its
source and restore limits rather than assuming a complete backup.
For an authorized `rve render`, the opt-in `--project-snapshot` workflow captures
the same admitted project inputs before encoding; see
[revision preservation](references/planning.md#preserve-an-editable-revision)
for its byte budget, extras limitation and current verification status.

For example, when the generated project contains this font license:

```sh
rve project package-declared artifacts/my-video/scene.json --output artifacts/my-video.rvepack --max-bytes 1073741824 --extra assets/fonts/OFL.txt --max-extra-bytes 1048576
rve project verify-declared artifacts/my-video.rvepack --max-bytes 1073741824
```

Restore on macOS or Linux only.

```sh macos linux
rve project restore-declared artifacts/my-video.rvepack --output artifacts/my-video-restored --max-bytes 1073741824
```

For a managed scene add `--include-managed --max-managed-bytes 16777216` to
the first command. Restore currently targets macOS and Linux and requires a
new destination and trusted parent. Unix packaging rejects multiply hardlinked
inputs; non-Unix capture of declared inputs is currently unavailable. A
successful verification checks the observed package structure and hashes; it
does not authenticate its origin, prove all dependencies were included or
establish cross-filesystem portability. See [package scope](../../docs/DECLARED_PACKAGE.md).

`inspect` reports scene description, asset identity, and supported capabilities; it does not edit the scene. For supported changes to root layers or layers inside a composition definition, write a versioned operation request and produce a new sibling scene without replacing the source:

```sh
cat > artifacts/my-video/edit.json <<'JSON'
{"version":1,"operations":[{"type":"set_layer_color","id":"orb","color":[0.4,0.7,0.95,1.0]}]}
JSON
rve edit artifacts/my-video/scene.json --ops artifacts/my-video/edit.json --output artifacts/my-video/edited.json
rve validate artifacts/my-video/edited.json
```

The ID must exist in the actual scene. The `edit` interface handles text/color/transform and content of root layers and, through the `*_scoped_*` operations, of layers inside a composition definition or a mask, layer insertion/removal/reordering and timing, duration, whole animation tracks, complete audio timeline replacement/removal, visual asset and font registration/replacement/removal, native 3D mesh/material/object insertion, replacement and removal, and replacement of a native 3D camera or skinned-mesh joint using full typed values; see [its request contract](../../docs/SCENE_EDIT.md). It is not a complete project, camera, 3D material, media or timeline editor; managed authoring scenes are rejected. After an edit, substitute `edited.json` for `scene.json` in the following preview and render commands. For unsupported edits, modify `scene.json` only after checking the matching schema and format documentation. Preserve version, field types, asset-relative paths, IDs, references and resource limits. Keep source assets alongside the scene so the project remains reproducible.

Before a risky edit, `rve version-save SCENE` keeps a copy of the scene JSON; `version-list` and `version-restore --id ID --output NEW` recover it. Assets are not versioned. `rve export-subtitle-cues SCENE --format srt|vtt --output FILE` writes the root word cues. 

For another aspect ratio, `rve platform-presets` lists canvases and `rve recanvas SCENE --preset portrait-9x16 --output NEW` (or `--width/--height`, optional `--cover`) nests the original unchanged and scales it to fit; re-layout by hand afterwards if the letterbox is not wanted. `rve measure-clip REF.mp4` (clip-decode builds) reports shot cuts and a coarse palette from a reference AV1/MP4. Caption looks: the `apply_caption_style` edit operation.

Use `add_composition`, `replace_composition` and `remove_composition` to manage
complete composition definitions. Add a definition and its first instance in
one request, or remove its references in the same request before removing it.
Replacement affects all instances; final validation rejects dangling references
and cycles. These operations do not isolate individual shared instances.

To adjust a layer window inside a composition definition, use
`set_scoped_layer_window` with `composition`, `id`, `start_frame` and required
`end_frame` (`null` extends to that definition's duration). The window uses the
definition's local clock and affects every instance of that shared definition.
Omit `composition` to target the root. See the scoped operations in the
[edit request contract](../../docs/SCENE_EDIT.md) for examples and constraints.
Use `add_scoped_layer`, `remove_scoped_layer`, and `move_scoped_layer` to edit
layer structure in a named composition or, when `composition` is omitted, the
root. Changes to a shared definition affect all its instances; the final scene
must remain valid and the request fails as a unit if any operation is invalid.
Use `set_scoped_layer_mask` with a complete mask object to add or replace a
mask, and `remove_scoped_layer_mask` to remove an existing mask. These use the
same root or shared-composition targeting and scene validation.
Use `replace_scoped_layer_content` to replace the complete content of a root
or definition-local layer; `mask: true` selects its existing mask content.
An edit to a shared definition affects every instance. A missing mask or an
invalid final scene fails the request without publishing the output.
Use `set_scoped_layer_effects` to replace the ordered effects of a root or
definition-local layer; an empty array clears them. Shared-definition edits
affect every instance, and final validation applies the scene's version and
effect limits. Masks have no separate effect chain in this operation.
Use `set_scoped_layer_gradient` with a complete linear or radial gradient, or
`remove_scoped_layer_gradient` to clear an existing one. Omitting `composition`
selects the root; naming a shared definition updates all its instances. Scene
version and gradient validation apply, and these operations do not target masks.

For resources inside an existing native 3D composition layer or mask, use
`add_scoped_native_object`, `add_scoped_native_material`, `add_scoped_native_mesh`
and their `remove_scoped_native_*` counterparts with `composition` and `mask`
selectors. Keep cross-references and texture bindings valid in the final scene;
combine dependent resource changes in one request. The
[edit contract](../../docs/SCENE_EDIT.md) specifies payloads and limits.

For a shot list, multiple scenes, authored transitions or continuity across
shots, read [the sequencing workflow](references/sequencing.md).

To inspect motion at several integer frames, use `rve preview-sheet` with
repeated `--frame` arguments, a `--columns` count and a PNG `--output`. It
preserves the requested order and renders at full scene resolution;
`--range START..END --count N` picks evenly spaced frames and `--onion` blends
them into one image. The
[preview-sheet guide](../../docs/PREVIEW_SHEET.md) describes the frame count,
buffer limits and output protections. Alternatively repeat `--time` with
decimal or rational seconds; it selects the containing frame using exact
floor arithmetic. A single sheet cannot mix `--frame` and `--time`.

For an existing native-3D layer, `camera-orbit` generates an editable
camera replacement request from center, radius, height, yaw and local frame
parameters; `--composition ID` selects a layer in a shared definition and
`--mask` its inline mask camera. `edit` also supports `replace_scoped_native_camera` for a native
3D layer inside a named composition or a layer mask; it replaces the complete
camera and edits the shared composition definition for all its instances.
The scoped `replace_scoped_native_object`, `replace_scoped_native_material`,
`replace_scoped_native_mesh`, and `replace_scoped_native_skin_joint` operations
also target a root or composition layer and optionally its mask; use complete
typed values and preserve the existing IDs and bindings.
For text inside a named composition or mask, use `set_scoped_text`; replacing
the words does not automatically fit them or guarantee glyph coverage.
Use `add_scoped_track`, `replace_scoped_track`, or `remove_scoped_track` for a
layer's animation within a named composition. The animation uses the local
composition clock and all instances of that definition share the edit.
For an existing mask's animation use `add_scoped_mask_track`,
`replace_scoped_mask_track`, or `remove_scoped_mask_track`; omitting
`composition` selects the root layer, and shared definitions affect all
instances. Invalid requests publish no output.
See [the scoped edit contract](../../docs/SCENE_EDIT.md) and [the orbit workflow
and approximation limits](../../docs/NATIVE_CAMERA_ORBIT.md).

## Validate and preview before export

The duration of every initiated video output must be at most 300 seconds, regardless of resolution or frame rate. Apply the same cap to temporary video exports and final exports. Before rendering, calculate exact scene duration as `duration_frames × fps.denominator / fps.numerator`; reject a scene above 300 seconds. Do not rely on an approximate duration field. PNG previews are still useful at any valid scene frame, but do not render an over-limit video as a preview.

Validate the scene, then inspect multiple representative frames (for example, opening, early motion, middle, late motion, and final frame). Substitute in-range frame numbers for the actual scene:

```sh
rve validate artifacts/my-video/scene.json
rve preview artifacts/my-video/scene.json --frame 0 --output artifacts/my-video/preview-000.png
rve preview artifacts/my-video/scene.json --frame 120 --output artifacts/my-video/preview-120.png
rve preview artifacts/my-video/scene.json --frame 300 --output artifacts/my-video/preview-300.png
rve preview artifacts/my-video/scene.json --frame 599 --output artifacts/my-video/preview-599.png
```

Choose preview frames based on the scene's frame count; never assume the example's 600-frame duration. Inspect the PNGs for composition, text readability, edge quality, gradients, transparency, lighting, and continuity between frames. CPU is the default. `--backend gpu` is optional and only available in a CLI built with the `gpu` feature on a supported Metal adapter; do not imply it works on every platform or that CPU/GPU edge rounding is always identical. Do not claim visual quality or user acceptance from automated checks alone.

For timestamp-based navigation, replace `--frame` with `--time 3.5` or exact
rational seconds such as `--time 1001/30000`. The CLI selects the frame containing
that time by flooring `seconds × FPS`; it rejects the exact scene end and later
times. Use one selector only. This selects an integer frame with the scene's
existing shutter settings, not an arbitrary subframe render.

PNG previews preserve straight alpha, while the H.264 exporter flattens
transparency onto black in linear light. A transparent preview shown over a
viewer’s checkerboard or white background can therefore look different from
the exported video. For an opaque deliverable, author the intended opaque
background in the editable scene and inspect previews again. Independently
decode and inspect the exported video as well; see [the media color contract](../../docs/MEDIA.md).

For a selected even-sized frame, `rve analyze-chroma SCENE --frame N` reports
bounded 2×2 and adjacent-cell chroma variation that can guide inspection of
sharp color edges. Its threshold is exploratory: it does not simulate encoding,
predict visible defects, or replace decoded-video or human review. See
[the diagnostic guide](../../docs/CHROMA_DIAGNOSTIC.md).

Low-resolution previews can diagnose geometry and timing. For a scene intended
for visual-quality review, also inspect representative frames rendered at its
actual output resolution, such as 1920×1080 or 1080×1920, including the beginning, middle,
end and important transitions. Do not start an expensive showcase export when
those frames already reveal obvious defects. A technical test is not a visual
quality demonstration.

## Render and independently verify

Use a fresh output path and keep each video at or below 300 seconds.
Choose an even canvas and preserve authored temporal samples. Standard export
uses hardware H.264. Do not add AV1 tuning, sidecar or PCM flags.
Use direct VideoToolbox for continuous macOS H.264 projects.
For localized revisions, keep the range origin and segment settings fixed,
check reused frame counts, and compare a clean export before delivery.
See [independent H.264 segments](../../docs/RENDER_MODES.md#independent-h264-segments).
Keep scene audio attached. MP4 export encodes AAC-LC internally. Compare
decoded timing against the range origin and the reported presented sample
count. Exclude priming and padding. Check the first and last audible events
after a trim or a soundtrack-only revision.
See [render modes](../../docs/RENDER_MODES.md).

```sh
rve render scene.json --backend auto --video-codec h264-hw --output final.mp4
rve-verify-media final.mp4 --codec h264 --expected-frames 60 --width 1080 --height 1920 --fps-num 30 --fps-den 1
```

Replace the example counts, dimensions and rate with the actual selection.
Verify audio independently when present. Check the decoded picture against
the source, including the linear black matte on transparent frames.

Before final delivery, run `rve qa-check SCENE --deny-issues` to verify pixel-exact seek determinism on a reversed frame subset, catch blank/black/flat frames or frozen holds, and audit mixed audio for clipping or dead silence. For external NLE/DAW handoff, export multi-track timelines with `rve nle-export SCENE OUT --format otio|fcpxml` and isolated full-duration PCM16 track stems with `rve audio-stems SCENE --dir DIR`.

The separate `rve-reel-delivery` source
is a bounded 1080×1920, 30 fps, 1,800-frame H.264/AAC workflow for one 48 kHz
stereo PCM WAV. Its scene mode uses GPU frames and the supplied WAV rather than
mixing an arbitrary scene's audio; it is not a general `rve render` codec
option. Its AAC track carries a 1,024-sample source delay. The tool does not
guarantee general portability, exact audio alignment or Instagram upload.

AV1-specific recovery workflows require a compatibility build. Do not silently switch codecs.

## Project portability

Resolve paths relative to the project. Respect the user’s storage constraints.

For a cast-and-shot plan, selectable endings, staggered layer entries, correcting a constant subtitle offset or handing a dialogue cut to another editor, use the [native authoring commands and limits](../../docs/NATIVE_AUTHORING_REFERENCES.md). Check the exact feature's scope before selecting a workflow.

For Turkish drama, casting, a voice-provider change or a complaint about synthetic dialogue, use the [Turkish voice direction and audition workflow](references/turkish-voice-direction.md). Keep the user's selected baseline and align the edit to the approved recording.

For a fast lateral reveal, use [the letter insert](../../tools/compose/examples/whip.rs). Bind repeated facts such as the date once. Apply the whip to the two shots, then add the fixed caption to the parent. Compile exposure only at the root. Inspect before, mid-pan and after settling. Text that changes inside a shutter can ghost even when stationary. Hold the cue across the transition. For a crowd, attach each name to its own child in `Billboard::formation`, check near and far rows and keep the event counter in screen space.

For a hand contact, a counter change or a line reaction, select the contact frame once. Declare the audio assets after assembling transitions. Use `Film::cue` with local frame zero for the contact sound and the first visual change. Give the reaction a deliberate offset. Keep the sound tail when the picture cuts. Inspect the preceding frame and the contact frame, then check the decoded onset against the recorded transient. A track placement test alone cannot establish audible sync.

When expanded composition pixel work is rejected, estimate (one owner + peak simultaneous layers) × owner width × height × exposure samples, adding referenced child work at each instance. Group disjoint opaque static shapes with the same paint into a compound path only where paint order, coverage and editing intent survive. Check the resulting frame. Reducing a circle radius alone leaves this charge unchanged. See [composition budgets](../../docs/COMPOSITIONS.md).

Call `Film::batch_static()` on an editable copy of the static vector set before adding rigs. Keep separate layers for elements edited independently after compilation. GPU previews can also combine consecutive flat, same-paint shapes whose evaluated paths remain disjoint. Check `coverage_passes_saved` on a fresh GPU preview. Compare exact output pixels with the same frame before optimization and include crowded or crossing poses.
