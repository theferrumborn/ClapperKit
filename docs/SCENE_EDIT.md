# Typed CLI scene edits, request version 1

`rve edit SCENE --ops REQUEST.json --output NEW_SCENE` applies an ordered,
versioned operation list to a copy of an existing scene. It validates the
candidate and local inputs, reparses its serialized bytes using the scene's
numeric policy and creates a new sibling file exclusively. The source scene is
not overwritten and an existing output is not replaced. The output must be in
the source project's canonical directory so relative asset paths retain their
meaning. Successful JSON reports the output path, source and output content
hashes, schema version, change flag and operation count.

Example, replacing `orb` with an existing root-layer ID:

```json
{
  "version": 1,
  "operations": [
    {"type":"set_layer_color", "id":"orb", "color":[0.4,0.7,0.95,1.0]},
    {"type":"add_track", "id":"orb", "track":{
      "property":"opacity", "keyframes":[
        {"frame":0, "value":0.0}, {"frame":30, "value":1.0}
      ]
    }}
  ]
}
```

## Operations

Frame numbers are zero-based integers on the clock of the owner being edited
(the root scene, or a composition definition's local clock). Layer order
indices are zero-based. A `transform` carries `x`, `y`, `scale_x`, `scale_y`,
`rotation_degrees`, `opacity` and `anchor`; their units and origin are defined
in [SCENE_FORMAT.md](SCENE_FORMAT.md) and by `rve explain layers.transform`.
Colours are four RGBA components in 0–1. Native 3D positions are in the
layer's world units and rotations are `[x, y, z, w]` quaternions.

Available operation types are `set_layer_transform` (`id`, full `transform`),
`set_layer_color` (`id`, RGBA `color`), `set_text` (`id`, `text`),
`set_scoped_text` (`id`, `text`, optional `composition` and `mask`),
`replace_native_texture_bindings` (`id`, complete `textures`, optional
`composition` and `mask`), `set_native_material_texture` (`id`, existing
`material`, new `asset`, optional `composition` and `mask`),
`replace_native_camera` (`id`, full `camera`), `replace_native_object`
(`id`, full `object`), `replace_native_material` (`id`, full `material`),
`replace_native_mesh` (`id`, full `mesh`),
`add_native_mesh` (`id`, full `mesh`), `remove_native_mesh` (`id`, `mesh_id`),
`add_native_material` (`id`, full `material`), `remove_native_material` (`id`,
`material_id`), `add_native_object` (`id`, full `object`), and
`remove_native_object` (`id`, `object_id`),
`add_native_light` and `replace_native_light` (`id`, full `light`),
`remove_native_light` (`id`, `light_id`),
`replace_native_skin_joint` (`id`, `mesh_id`, zero-based `joint_index`, full
`joint`),
`add_layer` (full `layer`, optional
zero-based `index`), `remove_layer` (`id`), `move_layer` (`id`, zero-based final
`index`), `add_track` and `replace_track` (`id`, full `track`), and
`remove_track` (`id`, `property`). Track properties, easing and layer syntax
use the existing scene contracts. Media and timing operations are
`replace_layer_content` (`id`, complete `content`), `set_layer_window` (`id`,
`start_frame`, `end_frame`), `set_duration` (`duration_frames`),
`replace_audio` (complete `audio` timeline), and `remove_audio` (requires an
existing timeline). `end_frame` is required; use JSON `null` to extend the
layer to the scene end. `add_asset` and `replace_asset` accept a complete
`asset` (`id`, relative `path`, and `kind`); `remove_asset` accepts `id`.

### Layer timelines

`set_scoped_layer_timeline` assigns a complete scene `TimelineChain` to a
layer by `id` and optional `composition` definition ID. Omitting `composition`
targets the root; editing a shared definition affects all its instances.
`remove_scoped_layer_timeline` removes an existing timeline and rejects a
missing one. Final validation enforces the existing timeline and schema gates;
these operations do not modify the mask track list or automatically
retime audio. The timeline receives its owner's local frame; the layer's
`start_frame` is not subtracted automatically, and the layer's window remains
an independent visibility constraint. Every operation name is a variant of
the public Rust `EditOperation` enum, so downstream exhaustive matches must
cover them all.

### Fonts, assets and compositions

`add_font` and `replace_font` accept a complete `font` (`id`, relative `path`,
and `family`); `remove_font` accepts `id`. Add rejects an existing ID; replace
and remove require an existing ID. Replace retains the supplied ID rather than
renaming references. Add an asset and reference it in a later operation in the
same request; remove references before final validation when removing an asset.
`add_compositions` accepts a nonempty `compositions` array of complete
definitions. It admits a generated DAG as one operation, allowing forward
references within that batch before final scene validation. Existing/repeated
IDs and the scene composition-count limit are checked before adding definitions;
the existing 1 MiB request budget, ownership guards and final graph validation
remain in force. It does not raise the 128-operation request limit.

`add_composition` and `replace_composition` accept a complete `composition`
definition; `remove_composition` accepts its `id`. Add rejects an existing ID;
replace and remove require one existing unambiguous ID. A definition and its
first instance may be added in one request. Remove or redirect its references
in the same request before removing the definition. Final validation checks
composition references, cycles, schema-version gates, bounds and local assets;
replacing a definition affects all its instances. These operations do not
automatically create transitions, isolate a single instance, or migrate the scene.

### Ordering, failure and root native 3D resources

These operations use the existing scene schema and
asset-relative paths. Operations are sequential; missing or
ambiguous IDs, duplicate tracks, invalid final scenes and unsupported request
versions fail. Native additions and removals target an existing root Scene3d
layer; additions reject existing IDs and removals require an existing ID. A
request can add a mesh, material and object together, or remove an object and
its now-unused resources together. References and resource limits are checked
on the final candidate; dangling references cause the entire edit to fail.
Native replacements target an existing root `scene3d` or `scene3d_textured` layer; the
object, material or mesh payload must retain an existing ID. A mesh replacement
preserves object-to-mesh references and may use the existing procedural, indexed
or schema-permitted skinned source forms; final validation checks topology,
skin, scene-version gates and source budgets. The request remains limited to
1 MiB, so large authored meshes may need a separate bounded workflow. This
operation preserves existing texture bindings, which must remain valid after the change.

### Scoped text, content, effects and caption styles

`set_scoped_text` selects a root layer by default or a layer local to the named
`composition`; `mask: true` selects its mask content. The selected content must
be text. It changes the composition definition, so all instances of that
definition reflect the change. The source and unrelated local IDs are not
changed; final validation rejects invalid bindings. This operation does not fit
text, change fonts, establish glyph coverage or prove readability. Use the text
fit commands and preview the result before export. `set_text` addresses
root layer content only.
`replace_scoped_layer_content` replaces a layer's complete `content`. Omit
`composition` to select the root or name a shared definition to edit all its
instances; `mask: true` replaces the selected existing mask's content rather
than the layer content. A missing mask is an error. Final scene validation
checks the new content, references, cycles and version gates before publishing;
an invalid later operation leaves the original scene and output unchanged.
`replace_layer_content` addresses root layer content only.
`set_scoped_layer_effects` replaces a layer's ordered effect chain. Omit
`composition` to select a root layer, or name a composition definition to
update all of its instances. An empty array removes all effects. The operation
targets layer effects; masks do not have a separate effect chain. Final scene
validation checks supported effect parameters, resource bounds and schema
versions before publication, and any invalid operation rejects the transaction.
`apply_caption_style` takes `id`, optional `composition` and a `preset` of
`plain`, `outline`, `shadow`, `glow` or `highlight`. It sets the layer colour to
white, replaces the effect chain with the preset's outline/shadow/glow, and, when
the layer has karaoke bindings, sets dim upcoming, preset active and white spoken
colours. Fine-tune afterwards with `set_scoped_layer_effects`. `outline` and
`highlight` use the alpha-outline effect, which scene validation admits only
from schema 12 on; older scenes accept `plain`, `shadow` and `glow`.

### Scoped transform, colour, gradient, mask and window

`set_scoped_layer_transform` and `set_scoped_layer_color` accept `id`, a full
`transform` or RGBA `color`, and an optional `composition` definition ID.
Omitting `composition` selects a root layer; specifying it selects a local
layer in that definition. Changing a definition affects every instance that
references it, not one selected instance. Existing root-only operations keep
their original behavior. Final validation and transactional publication apply;
an animation track can still override a static transform at a frame.
`set_scoped_layer_gradient` sets a complete linear or radial `gradient` on a
root layer or a layer in the named shared `composition` definition.
`remove_scoped_layer_gradient` removes an existing gradient and fails if none
is present. The complete gradient is required on set; existing references,
version gates and gradient geometry are validated transactionally. Updating a
shared definition changes all of its instances. Masks have no gradient field.
`set_scoped_layer_mask` accepts `id`, a complete non-null `mask` object, and an
optional `composition` definition ID; it adds or replaces the whole mask.
`remove_scoped_layer_mask` accepts `id` and the same optional `composition`,
and rejects a layer that has no mask. Omitting `composition` selects a root
layer. Editing a shared definition affects all its instances. Final scene
validation rejects unsupported versions, invalid masks and missing assets.
Generic edits still reject managed-authoring scenes.
`set_scoped_layer_window` accepts `id`, `start_frame`, required `end_frame`,
and an optional `composition` definition ID. Omit `composition` for a root
layer; otherwise the window uses the selected definition's local frame clock
and affects all instances of that definition. `end_frame: null` extends to
the owner duration. Invalid or empty windows reject the entire edit without
publishing an output; the original root-only `set_layer_window` is unchanged.

### Scoped layer order and tracks

`add_scoped_layer`, `remove_scoped_layer` and `move_scoped_layer` edit the
layer order of the selected composition definition, or the root if
`composition` is omitted. Add accepts a complete `layer` and optional `index`
(`null` or omitted appends); remove accepts `id`; move accepts `id` and a
zero-based final-order `index`. A definition edit affects every instance that
references it. Duplicate IDs within the selected owner, missing IDs, invalid
indices and invalid final scene references reject the complete edit request.
The original root-only `add_layer`, `remove_layer` and `move_layer` remain
available with their existing semantics.
`add_scoped_track`, `replace_scoped_track` and `remove_scoped_track` accept the
same `id` and `track` or `property` as their existing root counterparts, plus an
optional `composition` definition ID. Omit it to select a root layer. Each
targets the layer's animation tracks, not mask content. Adding an existing
property or replacing/removing an absent property fails the entire edit. Tracks
in a composition use that definition's local frame clock; modifying the shared
definition affects all its instances, whose playback may be retimed separately.
Final validation checks the resulting tracks and scene. These commands do not
automatically fit, retime, or visually verify animation.
`add_scoped_mask_track`, `replace_scoped_mask_track` and
`remove_scoped_mask_track` use the same owner selection and `id`/`track` or
`property` fields, but change the selected layer's existing mask animations.
They fail if the mask is absent, a property is duplicated, or a replacement or
removal is missing. The mask follows the owning layer's evaluated local clock;
shared-definition edits affect all instances. Final validation and atomic
publication remain in force.

### Scoped native 3D camera and resources

`replace_scoped_native_camera` accepts `id`, a full `camera`, optional
`composition` and optional boolean `mask`. Omit `composition` for a root
layer; otherwise it names the owning composition definition. Set `mask` to true
to select that layer's mask content instead of its main content. The selected
content must be native 3D. IDs are resolved only within the chosen owner; a
missing owner, layer or mask fails the whole transaction. The earlier
`replace_native_camera` continues to target root layer content. A camera track
can override its static pose, and the edit changes the shared definition for
every composition instance that uses it. Final scene validation and the same
bounded copy-on-write admission apply.
`replace_scoped_native_object`, `replace_scoped_native_material`, and
`replace_scoped_native_mesh` use the same owner and mask selectors and accept
the complete `object`, `material`, or `mesh`, retaining an existing ID.
`replace_scoped_native_skin_joint` likewise selects a native layer or mask and
accepts `mesh_id`, zero-based `joint_index`, and a complete `joint`. Replacing
resources preserves the remaining native scene and texture bindings; final
validation checks all references, geometry, skinning, version gates and resource
limits. Editing a shared composition definition affects all of its instances.
`add_scoped_native_object`, `add_scoped_native_material`, and
`add_scoped_native_mesh` accept `id`, a complete `object`, `material`, or `mesh`,
and optional `composition` and `mask` selectors. Their remove counterparts are
`remove_scoped_native_object` (`object_id`), `remove_scoped_native_material`
(`material_id`), and `remove_scoped_native_mesh` (`mesh_id`). Omit
`composition` to select the root and set `mask: true` to edit that layer's
mask content. The selected content must already be native 3D. Adds reject
existing resource IDs and removals require an existing unambiguous resource.
These operations edit a shared definition and affect all its instances. Final
validation checks object references, texture/UV bindings, skin data and source
limits, so resources and their references may be added or removed together in
one transaction. The existing root-only add/remove operations keep their
original meaning. All scoped native mutations share the cumulative copy-on-write
admission budget; a later invalid operation rejects the entire request.

### Adjusting a normal map

The `set_native_normal_scale` operation changes the signed normal-map strength
of a PBR material in an inline textured Scene35 layer. Zero removes the normal
map’s XY perturbation. One applies the texture at unit strength. A glTF model may declare a different initial strength. The accepted
finite range is -1,048,576 through 1,048,576. The material must already have
a normal-map binding and tangent data.

```json
{
  "version": 1,
  "operations": [{
    "type": "set_native_normal_scale",
    "id": "model",
    "material": "surface",
    "scale": 0.5
  }]
}
```

Save the operation in `normal-scale.json` and run
`rve edit scene.json --ops normal-scale.json --output edited.json`. Add
`"composition": "child"` for a composition layer and `"mask": true` to
select its mask. Linked GLB layers must first be imported as expanded geometry
to edit their source materials. Scene snapshots and the edit's other operations
remain transactional, and invalid intermediate scale values are rejected.

### Editing a 3D light rig

An expanded `rve model import` writes editable lights into the layer whose ID
is `model`. This request adds a warm fill to that layer in Scene35.

```json
{
  "version": 1,
  "operations": [{
    "type": "add_native_light",
    "id": "model",
    "light": {
      "id": "warm-fill",
      "emitter": {"type": "point", "position": [-1, 1, 2], "range": 4},
      "linear_rgb": [1, 0.8, 0.3],
      "intensity": 1.5,
      "rotation_xyzw": [0, 0, 0, 1],
      "rotation_keys": [],
      "intensity_keys": [],
      "shadow": {"type": "none"}
    }
  }]
}
```

Save the request as `fill.json` and run
`rve edit scene.json --ops fill.json --output relit.json`. Use
`rve preview relit.json --frame 0 --output relit.png` to see the result.
To adjust one light, copy its complete definition into a `replace_native_light`
request and change the desired fields. Retain its ID, position tracks, rotation keys and
intensity keys to preserve the existing animation. To remove it, use
`{"type":"remove_native_light","id":"model","light_id":"warm-fill"}`.

`add_scoped_native_light`, `replace_scoped_native_light` and
`remove_scoped_native_light` also accept the composition definition ID and
the optional mask selector. The rig allows up to eight lights. Directional
lights use the existing scene format. Point and spot emitters require Scene35.
To animate one world-space coordinate of an inline point or spot light, use
`set_native_light_position_track`. The following operation moves the fill from
X = −1 at frame 0 to X = 2 at frame 20. The other axes and existing light
properties are preserved.

```json
{
  "version": 1,
  "operations": [{
    "type": "set_native_light_position_track",
    "id": "model",
    "light_id": "warm-fill",
    "track": {
      "axis": "x",
      "keyframes": [{"frame": 0, "value": -1}, {"frame": 20, "value": 2}]
    }
  }]
}
```

Use `remove_native_light_position_track` with the same layer and light IDs
and `"axis": "x"` to return that axis to its base position. These operations
also accept `composition` and `mask` to select a scoped light.

A linked GLB owns its source lights. Use an expanded import when lights need
individual edits.

### Native texture bindings and request limits

`replace_native_texture_bindings` replaces the complete UV and material bindings of an
existing Scene23 textured layer or its mask. `composition` selects a named composition
definition; omit it for the root. Set `mask` to `true` to target the selected layer’s
mask; omission or `false` targets its content. Layer IDs are resolved within that owner.
Final validation checks mesh/UV counts, materials and PNG asset references. Use `add_asset` earlier in the same request to introduce a
new asset. The CLI validates captured PNG dimensions and opacity before publishing, with
a shared bounded texture-validation work allowance. It does not create UVs or
modify PNG files. Skin joint replacement
requires an existing skinned mesh and joint; it replaces the complete joint and
final validation checks the full hierarchy, weights and animation bounds. The
legacy `replace_native_skin_joint` targets root content; use
`replace_scoped_native_skin_joint` for a composition or mask. A camera or object track
may override its static transform at a given time. Requests contain 1–128
operations, at most 1 MiB of raw input and at most 1 MiB when serialized in
canonical compact JSON. The second limit also applies to the direct Rust API;
an under-limit raw request can be rejected if canonical serialization expands.
These are byte bounds, not total heap or CPU-time limits. Shared 3D source
copy-on-write has a separate conservative cumulative source-capacity budget;
it can reject an edit even when the actual cloned capacity would be smaller.

An add/remove resource example and CLI walkthrough are in
[`examples/native3d-orbit/EDIT-RESOURCES.md`](../examples/native3d-orbit/EDIT-RESOURCES.md).

For example, on an existing textured layer whose `panel` mesh has four vertices
and whose `surface` material uses a declared opaque PNG asset, replace both
bindings together:

```json
{
  "version": 1,
  "operations": [
    {"type":"replace_native_texture_bindings", "id":"textured-panel", "textures":{
      "mesh_uvs":[{"mesh":"panel", "uv":[[0,1],[1,1],[0,0],[1,0]]}],
      "materials":[{"material":"surface", "asset":"pattern"}]
    }}
  ]
}
```

For a mask in a composition, add `"composition":"intro"` and `"mask":true`
to the operation, using the actual owner and layer IDs.

To switch one existing material binding without resending UV coordinates, use
`{"type":"set_native_material_texture","id":"textured-panel","material":"surface","asset":"pattern"}`.
The material binding must already exist, and the final asset must be a declared
opaque PNG. The same optional `composition` and `mask` selectors apply. Shared
UV/binding copies and bounded replacement strings use the native edit
copy-on-write allowance; allocator metadata is excluded.

The `textures` object is the complete replacement, so retain every binding the
layer still needs. IDs and UV counts must match the target scene. Save the
request, run `rve edit scene.json --ops request.json --output edited.json`, and
preview the new sibling scene before exporting. Existing PNG opacity and backend
restrictions still apply.

A complete Scene22 joint-edit request is in
[`examples/kinetic-bloom/joint-edit.json`](../examples/kinetic-bloom/joint-edit.json).
The example deliberately bends one petal
for a visible technical check; use a joint's full existing declaration as the
starting point and edit its tracks for the desired motion. Run `rve edit` with
that request to a new sibling filename, then preview representative frames.


## Scope and publication safety

Managed authoring/instance scenes are rejected to avoid invalidating ownership
receipts. These 3D operations are not full granular geometry, material
or camera authoring; media and timing operations do not constitute a complete
media or timeline editor. The typed Rust API checks structural validity; the
CLI additionally verifies local inputs before publishing. It does not silently upgrade schema
versions. For managed work use the corresponding existing recipe commands;
for unsupported general editing use documented scene JSON cautiously.

The canonical-parent check prevents a later change to the supplied symlink alias
from redirecting the output, but does not guarantee safety against hostile
renaming or replacement of the canonical directory or its ancestors. A failure
after exclusive publication explicitly reports that the output was published;
no rollback of that output is claimed. Export remains a separate command, and
the user's 300-second limit applies to every initiated video.

Test and still-frame evidence for these operations is recorded in the
[ledger](FIVE_FRAMEWORK_SCOPE.md).

## Scoped dissolve

`add_scoped_dissolve` authors a linear opacity track on an existing incoming
composition layer. For example, save this as `dissolve.json` and run
`rve edit scene.json --ops dissolve.json --output edited.json`:

```json
{"version":1,"operations":[{"type":"add_scoped_dissolve","outgoing":"shot-a","incoming":"shot-b","start_frame":30,"end_frame":45}]}
```

Optionally specify `"composition":"sequence"` to edit a shared definition;
otherwise the owner is the root. Frame numbers use the owner's local clock,
including when the owner is instantiated multiple times. The incoming layer's
opacity is zero through the start key and one from the end key onward. The
outgoing layer and both existing visibility windows remain unchanged: author a
cut or a suitable outgoing end window separately. Both layers must be adjacent
composition instances in declaration order, with incoming immediately above
outgoing, and both visibility windows and child durations must cover the end
frame. Existing opacity tracks, non-unit opacity, explicit layer timelines,
audio drivers and rig attachments on either layer are rejected. Owners with a
rig or a depth-sorted camera are also rejected. The usual atomic edit and final
validation rules apply.

This is source-over compositing, not a general two-image interpolation. It
produces the usual dissolve where incoming and outgoing fully cover the same
pixels with opaque content and no intervening effects. Transparency, masks,
transforms, effects, or other layers may change the result. This operation
does not change audio or establish visual continuity; preview representative
frames and the decoded export.

## Scoped 2D rig editing

The CLI's existing `rve edit SCENE --ops REQUEST --output NEW_SCENE` route
accepts these data-only operations for unmanaged scene v8 and later:

- `set_scoped_rig` / `remove_scoped_rig`: replace or remove an owner's rig.
- `set_scoped_layer_rig_attachment` / `remove_scoped_layer_rig_attachment`:
  bind or unbind an existing layer to an owner-local bone.
- `set_scoped_layer_rig_playback` / `remove_scoped_layer_rig_playback`:
  replace or remove a composition instance's named pose/expression playback.
- `update_rig_scopes`: change several owners and their layer bindings in one
  transaction, including references to a changed child composition rig.

Each scoped operation uses optional `composition`; omission selects the root,
and a composition ID selects the shared definition, affecting all instances.
For example, in a scene already containing layer `boot` and bone `ankle`:

```json
{"version":1,"operations":[{"type":"set_scoped_layer_rig_attachment","id":"boot","attachment":{"bone":"ankle","mask_space":"owner"}}]}
```

`update_rig_scopes` contains `scopes`, each with `composition`, the complete
final `rig`, and a `layers` list. Each listed layer has `id`, `attachment` and
`playback`. The three nullable state fields are required: explicit `null`
removes that state; a missing key is an error. Unlisted owners and layers are
preserved. Duplicate owners/targets and missing or ambiguous IDs are errors.
The final scene is validated after the complete batch; removing a rig or
renaming a pose must also update every affected reference in that batch.
The existing 1 MiB request and 128-operation budgets remain; one grouped
operation can contain more than 128 layer changes within the byte budget.

The direct RVE Inspector's **2D rig** panel authors these transactions with
bone, pose, expression, playback and layer controls. Drafts are separate from
the applied scene until Apply or a successful save. Save As, recovery and
document switches account for pending drafts; invalid or stale drafts fail
without discarding them. This is FK editing of separate layers, not SVG path
editing, automatic rigging, IK or deformable skinning.

## Native environment lighting

Bind a project-local Radiance file to a native layer with a single edit request.
The request can declare the HDR file and assign it in the same transaction.

```json
{"version":1,"operations":[
  {"type":"add_asset","asset":{"id":"studio-sky","kind":"hdr","path":"assets/studio.hdr"}},
  {"type":"set_native_environment","id":"model","asset":"studio-sky"}
]}
```

`set_native_environment` requires Scene35. Use `"asset": null` to clear the
binding while keeping the declared source available. The `composition` and
`mask` selectors follow the same layer addressing as native camera edits.
The final scene must resolve each binding to a declared HDR asset.

## Physical thin-lens authoring

`set_physical_native_lens` authors a static perspective projection and depth of
field on a schema 35 native 3D camera. Supply **all lengths in millimetres**
and explicitly declare how many millimetres one native scene unit represents.
For example, a 36 mm wide sensor, 50 mm focal length, f/2 and a focus plane
one metre from the camera can be authored as follows:

```json
{"version":1,"operations":[{"type":"set_physical_native_lens",
 "id":"native-geometry","sensor_width_mm":36,"focal_length_mm":50,
 "f_number":2,"millimeters_per_unit":1000,"focus_distance_mm":1000}]}
```

Save this request as `lens.json`, then run
`rve edit scene.json --ops lens.json --output scene-with-lens.json`. As with
other edit operations, the output is a new scene and all changes are validated
before publication. Optional `composition` selects a shared definition, and
`mask: true` selects the native 3D mask content. The native viewport aspect
ratio determines the implied sensor height and vertical field of view. Aperture
radius is `focal_length_mm / (2 * f_number * millimeters_per_unit)`, and focus
distance is `focus_distance_mm / millimeters_per_unit` in native units.

Omit `focus_object` to use the static focus distance. To follow an authored object, add its ID to the same edit, for example `"focus_object":"orb"`. At each sampled time the camera projects the object's world origin onto its forward axis. This tracks an off-centre subject as either the subject or the camera moves. The supplied physical distance must still exceed the focal length and lie strictly between the clipping planes. Tracking also checks the sampled object depth against those planes. Applying the operation again without a target restores static focus.

This lens uses four deterministic aperture samples and requires center spatial sampling. For a tracked camera, `dev/check-native3d-focus --rve rve` exercises translation and rotation against independently projected depth and checks that the coloured subject remains visible. See 3D camera evidence.

### Edit an embedded 3D camera in the native GUI

Open the scene in the **RVE Scene** workspace, select its 3D layer and open **RVE Inspector → Layer → 3D camera**. For a mask, open its mask controls first. For a shared composition use **Edit shared definition → Nested layers** and select the source layer. Changes to a shared definition affect its instances.

- **Projection and clipping** sets the perspective angle or orthographic span and the near and far planes. Switching a lens camera to orthographic explicitly removes depth of field and tracking.
- **Lens and focus** accepts millimetres, f-number and scene scale. Choose a fixed distance or a named object and click the labelled apply button. It identifies any required Scene35 upgrade and switch from fixed-four spatial sampling to center sampling. These changes and the lens occupy one undo entry. In a CLI lens operation, `"use_center_samples":true` explicitly selects center sampling. Omission preserves the viewport's selected spatial mode.
- **Camera orbit** sets target position, radius, elevation, start and end yaw, frame range and segment count. Enable **Move target during orbit** to add an end target and intermediate waypoints. Applying replaces the camera pose and its translation and rotation keys. The lens, focus target and clipping planes carry through. Shorter segments reduce the radius loss between keys.

For a scene older than Scene20, applying a projection or orbit explicitly upgrades the document to Scene20 for exact numeric round trips. On an unmapped layer that starts after frame zero, the panel offers Scene35 so camera keys can span the visible window in the containing composition's clock. Undo restores the original version and camera together.

The saved scene contains its projection, aperture radius, focus distance, tracking ID and editable pose tracks. When a scene reopens the lens form expresses those optics using a 36 mm sensor and 100 mm per scene unit. Reuse an exact physical calibration or orbit recipe across projects by retaining the CLI operation or orbit specification. A linked GLB uses its prepared camera. Choose the expanded import to edit an embedded camera.

The same orbit helper is available to the CLI. Use `rve camera-orbit scene.json --layer hero --spec orbit.json --output orbit-ops.json`, then `rve edit scene.json --ops orbit-ops.json --output moving.json`. Add `--composition shot` to select a shared definition and `--mask` to select the inline mask. A retimed layer uses its mapped source clock. Scene35 unmapped layers and masks use the containing scene or composition clock. The GUI starts an unmapped orbit at the first visible layer frame.
