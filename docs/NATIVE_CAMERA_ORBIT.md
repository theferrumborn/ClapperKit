# Native 3D orbit camera authoring

`rve camera-orbit` creates a version-1 `edit` request for an embedded native 3D
layer or mask. It preserves projection, clipping, depth of field and focus tracking, and
replaces its pose and all camera animation tracks. Apply the request with
`rve edit` to publish a new editable sibling scene; neither command overwrites
an existing file. Managed authoring scenes remain unsupported by generic edit.
Some older scene versions cannot round-trip generated floating-point
camera keys through their historical number parser. In that case, explicitly
migrate to a fresh version-22 sibling with `rve migrate scene.json
--target-version 22 --output migrated.scene.json`, then prepare the orbit from
that migrated scene. The command rejects the request without publishing it
when the resulting scene would fail the same round-trip check used by `edit`.
The complete edit request contract is documented in [SCENE_EDIT.md](SCENE_EDIT.md).

Example `orbit.json`:

```json
{
  "version": 1,
  "center": [0.0, 0.0, -4.0],
  "radius": 6.0,
  "height": 1.0,
  "start_yaw_degrees": -90.0,
  "end_yaw_degrees": 180.0,
  "start_frame": 0,
  "end_frame": 299,
  "segments": 12
}
```

For a 300-frame scene with a root native-3D layer named `native-geometry`:

```sh
rve camera-orbit scene.json --layer native-geometry --spec orbit.json --output orbit.edit.json
rve edit scene.json --ops orbit.edit.json --output orbit.scene.json
rve preview orbit.scene.json --frame 0 --backend cpu --no-cache --output orbit-000.png
rve preview orbit.scene.json --frame 149 --backend cpu --no-cache --output orbit-149.png
rve preview orbit.scene.json --frame 299 --backend cpu --no-cache --output orbit-299.png
```

Use fresh paths beside the source scene. Select a layer in a shared definition with
`--composition ID`. Add `--mask` to address its inline mask. Layer keys use the
last mapped stage's duration on a retimed layer. Without a mapping they sample
absolute owner time. Scene35 admits keys across that owner clock. Earlier versions
retain the historical bound of trimmed layer length on key declarations. Migrate
a late-starting layer to Scene35 to author every visible frame.
Mask keys use the full duration of the containing scene or composition. Both
endpoints are inclusive. The report includes the clock and its frame count.
Zero yaw puts the camera on +Z from the target. Positive yaw moves toward +X.
Elevation is relative to the target. The local −Z axis points toward the target
at each generated key.

The direct RVE Inspector offers the same generator under **3D camera → Camera orbit**.
See [native camera editing](SCENE_EDIT.md#edit-an-embedded-3d-camera-in-the-native-gui).

For a target moving in a straight line, add an optional `end_center`, for
example `"end_center": [2.0, 0.0, -7.0]`. The starting target is `center`,
and the end target is reached at `end_frame`; the target position is linearly
interpolated in the same local frame clock as the camera. Leaving `end_center`
out preserves the original stationary-target behavior. This follows a supplied
path, not an object ID, an arbitrary animation, or a constraint solver;
the caller must choose target positions matching the subject's movement. When a
subject is paused or moves nonlinearly, use a separately authored camera track
or add `target_waypoints`, for example:

```json
"target_waypoints": [
  { "frame": 75, "center": [1.0, 0.0, -5.0] },
  { "frame": 125, "center": [1.0, 0.0, -5.0] }
]
```

Waypoints require `end_center`, must have strictly increasing interior frame
numbers, and form a piecewise-linear target path from `center` to `end_center`.
The example pauses between frames 75 and 125. The helper adds camera keys at
each waypoint and rejects a combined key count above 4096. It still does not
automatically follow an object or detect occlusion; choose the waypoints to
match its animation. Existing rotation interpolation and polygonal-path
limitations also apply to moving targets.

An editable example request is
[`moving-target-waypoints.json`](../examples/native3d-orbit/moving-target-waypoints.json).
With a current CLI, it can be applied to the existing asset-free fixture as
follows; choose fresh output names:

```sh
cp -n examples/native3d-orbit/scene.json artifacts/waypoint-original.scene.json
rve migrate artifacts/waypoint-original.scene.json --target-version 22 --output artifacts/waypoint-source.scene.json
rve camera-orbit artifacts/waypoint-source.scene.json --layer native-geometry --spec examples/native3d-orbit/moving-target-waypoints.json --output artifacts/waypoint.edit.json
rve edit artifacts/waypoint-source.scene.json --ops artifacts/waypoint.edit.json --output artifacts/waypoint.scene.json
rve preview artifacts/waypoint.scene.json --frame 100 --output artifacts/waypoint-preview.png --no-cache
```

This fixture is asset-free; copying a different scene would also require its
assets to be placed appropriately. It demonstrates authoring a target path;
its existing scene objects are not bound to that path. A current GPU-featured
debug CLI has generated and applied the request, and its keys matched an
independent reference.
The focused Cargo project tests and five CLI integration tests passed. The
selected 320×180 preview does not establish production
visual quality.

The path between keys is a line segment, not an exact circular arc. The report's
`max_inward_radius_error` is the ideal-arithmetic sagitta of the largest chord;
it excludes floating-point rounding and is not an absolute runtime bound.
Rotation uses shortest-arc quaternion interpolation. Every segment is limited
to at most 90 degrees to retain the requested direction. Intermediate look-at
is approximate, especially with nonzero height. Integer key times are spaced
across the requested range and yaw follows actual elapsed frame time; the
polygonal position path does not have exactly constant linear speed. Increase
segments to reduce chord approximation where permitted by the edit-request and
scene budgets. Review previews and do not infer visual quality from validation.
