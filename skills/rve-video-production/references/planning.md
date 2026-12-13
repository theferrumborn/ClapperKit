# From a request to an editable production plan

Use this workflow before authoring a new video or changing its creative
direction. The brief and shot plan are agent-authored project artifacts;
there is no automatic storyboard-to-scene CLI command. Keep them beside the
editable project on the user's authorized storage so another agent can continue
the same work.

## Establish the brief and supported scope

Extract the intended audience, purpose, supplied script, required subjects,
style, aspect ratio, resolution, rational FPS, duration, text, audio and output
requirements. Preserve supplied facts and wording; identify missing choices
and make conservative assumptions within the user's authorized scope. Separate
spoken narration, visible text and visual action so an instruction to show an
event is not silently reduced to a caption describing it.

For an existing project, inspect it first. Use the selected current CLI:

```sh
rve inspect scene.json
rve styles list --catalogue-version 2
```

Read the actual `schema_version` from inspection and obtain its matching
schema with `rve schema --version N --output NEW_SCHEMA`. Read the relevant
[scene contract](../../../docs/SCENE_FORMAT.md) before authoring unfamiliar
content. Check available runtime capabilities and `compiler_available`
separately in the style catalogue. A listed category, palette or planned
recipe does not establish a complete production style. See
[recipe authoring](../../../docs/STYLE_RECIPES.md).

Save a short brief containing the intended result, exact output settings,
source script, asset/audio provenance, chosen supported approach, assumptions
and any requirement the current engine cannot satisfy. Current video-clip
import support must be verified rather than inferred from image assets or
the word “video” in the product name. Do not promise an unsupported effect
or replace it silently with a visually different approximation.

## Turn the script into a shot plan

For each meaningful script beat, record a shot with these fields:

| Field | What to author |
|---|---|
| Purpose | What the viewer should understand or see in this shot |
| Timing | Root start/end frames and any local composition duration |
| Identity | Composition, layer, subject, asset and font IDs |
| Composition | Subject placement, framing, visual hierarchy and text area |
| Motion | Subject action, animation timing, camera path and transition |
| Sound | Root audio cue or narration interval and visible caption timing |
| Checks | Opening, key action, boundary, overlap and final preview frames |

Convert time using the project's rational FPS and keep the total new video
output at or below 300 seconds unless the user explicitly authorizes more.
Use adjacent half-open windows for cuts; explicitly author overlap and opacity
for dissolves. Definitions and instance tracks have different clocks, so use
[the sequencing workflow](sequencing.md) when mapping the shot list to scenes.

Choose style through supported geometry, typography, palette, materials,
lighting and motion rather than relying on a style name alone. Reuse declared
assets and shared definitions where identity and shared edits are intended;
use separate definitions deliberately when a shot needs independent edits.

## Plan characters and inspect movement

For a recurring character, record the design and pivot of each moving part,
including which side faces the camera. A single SVG layer is one linked asset;
its internal paths are not automatically separate editable layers. Where
individual limbs need independent movement or editing, author them as separate
native layers or declared SVG parts with stable IDs. The existing
[2D FK rig](../../../docs/RIGS.md) can parent those parts to bones and use named
poses and expressions. A composition instance can override a character's
playback. This is not an IK, mesh-deformation or automatic acting system; check
the scene version, existing edit surface and actual asset support before use.

Choose poses for the action and show the action, not merely a caption about it.
For a walk or run, define the contact, passing and lift poses and place the
shoe or hoof consistently at its limb's endpoint. If using discrete SVG pose
variants, inspect every distinct pose and both sides of each switch; a fixed
shoe path paired with changing leg paths can visibly detach. Compare ground
contact, body scale, facing, joint pivots and foot placement across a whole
cycle. Use interpolated rig or transform tracks where they fit the requested
motion, and check the result at the delivery frame rate. A handful of still
frames alone cannot establish smooth movement.

When revising a scene, edit the existing named layers and tracks where supported.
For a linked SVG whose internal geometry needs changing, create a new versioned
asset path and update the intended declaration; editing the file in place also
changes any older scene pointing at it. For an existing character rig, inspect
the actual schema and available CLI controls rather than assuming a
bone editor or an automatic SVG-to-rig conversion exists.

## Specify camera movement and continuity

Describe the camera's starting view, path, ending view and intended subject
visibility. Record subject positions and scale, camera side/direction, text
placement, palette and incoming/outgoing action across each cut. These facts
must become authored scene values; shared IDs do not automatically preserve
acting state or match camera poses.

For a supported root native-3D layer, use the existing `camera-orbit` and `edit`
workflow when an orbit fits the shot. Its target positions are supplied by
the caller, its clock is layer-local and its between-key path is polygonal.
It replaces camera tracks and does not solve occlusion or automatically track
an object. Read [the orbit contract](../../../docs/NATIVE_CAMERA_ORBIT.md)
before selecting parameters. Use authored tracks for other supported camera
movement; do not invent a general tracking or IK command.

The scene's [2D billboard camera](../../../docs/SCENE_FORMAT.md) can move in x/y,
dolly, zoom and roll with depth-dependent parallax. It is not a free 3D orbit.
If a shot instead moves SVG or other layers independently, describe it as
layer motion and check the relative foreground, subject and background paths.
Use distinct staging and actual camera angles where the story calls for them;
reusing a backdrop with a small horizontal shift does not itself create a new
viewpoint.

## Preserve an editable revision

Record the scene, asset and audio identities with the export settings and output
identity. A scene file refers to asset paths: saving or renaming only the JSON
does not preserve the bytes previously rendered. Use new revision directories
or new asset paths for later changes, keeping the prior inputs untouched.
`rve project inputs SCENE --sizes` reports the captured declared paths and their
BLAKE3 digests; compare like algorithms when matching earlier SHA-256 records.

When a render is authorized, the CLI's opt-in snapshot uses the same admitted
project capture for both the archive and that render:

```sh
rve render artifacts/my-video/scene.json --output artifacts/my-video-final.mp4 --project-snapshot artifacts/my-video-final.rvedecl --snapshot-max-bytes 1073741824
```

This captures the declared scene, font, visual and audio inputs before encoding;
`--snapshot-managed-max-bytes N` optionally includes verified managed sources.
It does not include arbitrary authoring scripts or licenses. The archive must be
new and separate from render outputs; its receipt is emitted before encoding
and it remains if export later fails. This path has source-review and GPU-enabled CLI-check
evidence but its archive/render workflow has not yet been executed. It does not
recover assets overwritten before capture or prove that every project dependency
was included. It applies to `rve render`, not the separate Reel-specific helper.

For a project whose required source bytes are still present, the existing
captured archive workflow can
capture the open project's declared font, visual and audio data. Include a
project-relative authoring script and license as explicit extras if needed:

```sh
rve project package-captured artifacts/my-video/scene.json --output artifacts/my-video-v1.rvedecl --max-bytes 1073741824 --extra src/main.rs --extra Cargo.toml --extra Cargo.lock --extra assets/OFL.txt --max-extra-bytes 1048576
rve project verify-declared artifacts/my-video-v1.rvedecl --max-bytes 1073741824
```

Restore on macOS or Linux only.

```sh macos linux
rve project restore-declared artifacts/my-video-v1.rvedecl --output artifacts/my-video-v1-restored --max-bytes 1073741824
```

These are templates: use existing project-relative extras, appropriate limits
and a new output/destination. Restore uses the returned `scene_path`; it is
currently available on macOS and Linux. Managed sources need their explicit
capture options. Extras are read from disk and are not discovered automatically;
the archive is not a complete backup or an authenticity guarantee. A separate
`project package-captured` invocation and rendering open the project separately,
so compare captured hashes with the actual render/job input record when
available; without matching evidence, state that the association is unverified.
An archive created after an asset was
overwritten cannot recover its prior bytes. Do not rerun an old generator in a
live asset directory merely to recreate them; use an isolated new directory and
verify the original recorded hashes first.

## Move from plan to evidence

Create or edit the scene through the documented CLI and versioned JSON. When
the user's current instructions permit validation and media inspection,
validate it and preview the chosen frames before exporting. Low-resolution
previews can check clocks and placement; visual-quality decisions require
representative frames at the actual target resolution, such as 1920×1080 or
1080×1920. Check text, subject visibility, depth, camera direction and continuity
across shot boundaries. Classify defects as authoring, missing capability,
renderer/animation, asset quality or encoding/color before deciding what to fix.

Follow [audio and caption timing](audio-captions.md) for supplied sound and
explicit cues. This plan does not generate narration or music or automatically
align speech or character action. Follow the main skill's export and
independent decoded-media checks after previews are suitable. Keep the brief,
shot plan, source scene, edit requests and verification receipts together;
record unresolved defects and request the user's visual assessment before
claiming professional quality.

### Teaching with a moving chart

Write down the comparison the viewer should make and its units. For comparable shots keep the same axis endpoints, series identity and legend, or visibly explain a changed scale. Choose a zero baseline for length-encoded bars when their lengths represent magnitudes. A line can use a tighter labelled domain when the question concerns variation. Treat missing observations as gaps; draw separate path segments if the chosen recipe would otherwise connect across the missing interval. Use text or shape as a second cue when the series are hard to distinguish by color.

The native [line-chart recipe](../../../examples/line-chart/README.md) takes explicit domains. Its reveal follows path length, so a visible marker reaching a vertex does not establish that a matching amount of historical or physical time has elapsed. To synchronize an event, author the corresponding scene time and verify its frame. These decisions adapt [Vega-Lite scale domains](https://vega.github.io/vega-lite/docs/scale.html).
