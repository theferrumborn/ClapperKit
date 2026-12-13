# Explicit audio cues for root-rig acting

`apply-rig-cues` appends authored named pose and expression keys to an existing
root rig. It reads the scene's root `audio.word_cues`; it does not recognize
speech, estimate beats, create cues, or interpret audio content. Its input is a
small JSON script, for example:

```json
{
  "version": 1,
  "actions": [
    {"cue_index": 0, "boundary": "start", "pose": "reach"},
    {"cue_index": 1, "boundary": "end", "expression": "smile", "offset_frames": 2}
  ]
}
```

```sh
rve apply-rig-cues scene.json --script acting.json --output acting-scene.json
```

The output is a new scene beside the source and assets; existing output is never
overwritten. Root audio and rig palettes must already exist, and the chosen
state names must be present in that rig. The helper rejects recipe-owned scenes
rather than invalidate their source-verified receipts. It edits the root rig only;
composition instances, retiming, speed changes and nested owner clocks are not
implicitly mapped.

Each boundary is an output-audio sample-frame index: `start` uses the cue start,
and `end` uses its exclusive end. The mapped frame is exactly
`ceil(sample * fps_numerator / (sample_rate * fps_denominator))`; a signed integer
`offset_frames` is then applied. Thus without an offset the key's video time is
not earlier than the selected audio boundary, but can be almost one frame later.
An explicit negative offset intentionally permits anticipation. The resulting
frame must lie within the rendered frame range, excluding the end boundary.

Existing pose and expression keys are retained. Different tracks can receive
keys on the same frame, but two keys on the same track at that frame are rejected,
including collisions created by quantization or with existing keys. The first
key on an edited track must be at frame zero or already have a prior key; and the
prior key must use `step` easing. This prevents an inserted state from being
held or interpolated into existence before its mapped frame. The new key itself
uses `step` by default; an explicit easing controls its transition *toward the
next key*, which can alter the interval after the cue. The helper validates the
complete resulting scene before publication.

Each CLI result lists source cue indices, sample positions and mapped frames.
It does not guarantee one-sample audio/video alignment, automatic acting quality,
lip synchronization, nested timing correctness or independent human approval.

An editable [rig cue example](../examples/rig-cue/README.md) supplies one
synthetic pulse and scripts for jump, transition and anticipatory arrival.
Its exact example files have not yet been run through the CLI.

## Bounded smooth transitions

Use `apply-rig-cue-transitions` with a version 2 script to animate toward a
named state over an explicit number of frames. This leaves the version 1 command
and its jump-at-cue behavior unchanged.

```json
{
  "version": 2,
  "actions": [
    {"cue_index": 0, "boundary": "end", "duration_frames": 8, "pose": "reach"},
    {"cue_index": 1, "boundary": "start", "duration_frames": 4,
     "expression": "smile", "easing": {"type": "linear"}}
  ]
}
```

```sh
rve apply-rig-cue-transitions scene.json --script acting.json --output smooth-scene.json
```

Cue mapping and optional signed `offset_frames` are identical to version 1.
`duration_frames` must be positive. The command inserts the current named state
at the mapped start, with the requested outgoing easing (linear by default),
and the target state at exactly `start_frame + duration_frames`, with step
easing. The target must be reached before the scene's exclusive end frame.
The result reports both endpoints and the original sample for every action.
Pose and expression can transition together or independently.

An existing step key strictly before the start must anchor each edited track.
This keeps all earlier frames unchanged and makes the transition start state
unambiguous. A transition cannot begin at frame zero, cut through an existing
interpolation, replace a key, or contain another key in its inclusive start/end
interval. Transitions on the same track cannot overlap or share an endpoint;
leave at least one frame between them. Actions are resolved in timeline order,
so their JSON order does not change the source state. Later transitions can
reuse the state reached by earlier ones. Original keys are retained, including
any later authored state changes. Invalid actions reject the whole operation
before publication; existing destination files remain intact.

For anticipatory acting, the same command also accepts `version: 3` scripts
with the same action fields. In version 3 the mapped cue plus `offset_frames`
is the **end** of the transition, so the target pose or expression is reached
at that frame and the start is `duration_frames` earlier. This is useful for a
character settling into a gesture as a word begins. For example:

```json
{"version":3,"actions":[
  {"cue_index":1,"boundary":"start","duration_frames":4,"pose":"reach"}
]}
```

The same preceding step-key, collision and final-frame checks apply. If the
requested duration would start before frame zero, or at frame zero without a
strictly earlier anchor, the command rejects the entire script rather than
clamping it. As with version 2, this is explicit authoring; it is not automatic
gesture inference or a claim of perceptual lip synchronization.

## Bind cues to a nested rig instance

`apply-instance-rig-cues` takes a version 1 script with an ordered path of
composition-layer IDs from the root. Actions use the same explicit cue index,
boundary, offset, pose, expression and easing fields as `apply-rig-cues`.

```json
{"version":1,"instance_path":["stage","character"],"actions":[
  {"cue_index":0,"boundary":"start","pose":"move"}
]}
```

```sh
rve apply-instance-rig-cues scene.json --script nested-acting.json --output acted.json
```

Each root sample boundary maps to the first non-anticipating integer frame,
then any signed root-frame offset is applied. At that frame the helper uses
the engine's evaluated composition tree to resolve the chosen path and its
actual local clock, including nested timelines, repeats and reverse direction.
It adds named keys to that instance layer's playback override, copying the
child rig's default playback if no override exists. The selected path must be
active and evaluable at every cue. Local collisions and keys that would
interpolate prematurely in the *local* clock are rejected; the full resulting
scene and its inputs are revalidated before exclusive publication.

The output reports both root and local frames, the target composition and the
owner definition. If the selected layer is inside a definition used multiple
times, the edit changes that layer in **every instance** of the owner definition.
Repeats, reverse playback and other uses of that definition can expose a new
local key at earlier root frames. The operation does not promise one-time global
cue behavior, visible pixels through opacity/masks, speech recognition or
perceptual lip synchronization. Recipe-owned scenes are rejected; source and
existing output files are not overwritten.

### Isolate a selected instance path

Set the script's `version` to 2 to isolate a nested target from other uses of
its owning composition. The command deterministically copies each ancestor
definition along the selected root-to-owner path and rewrites only that path;
the output lists the source and new definition IDs in `cloned_definitions`.
A root-owned target needs no copies. Existing definitions and sibling references
remain in the scene. A generated-ID collision or a scene resource-limit failure
rejects the operation before publication. The copies preserve each definition's
content, seed and font scope, but have new IDs and can invalidate cached data.

Isolation separates other instances of the shared definitions. It does not
unroll repeated playback of the selected instance, so reverse/repeat clocks may
still expose the local key at earlier or multiple root frames. This is not a
promise of unchanged pixels across every possible scene, backend or device;
selected CPU frame checks are recorded separately.

### Smooth local transitions on an instance

`apply-instance-rig-cue-transitions` accepts explicit local-duration actions:

```json
{"version":1,"isolate":true,"instance_path":["stage","character"],"actions":[
  {"cue_index":0,"boundary":"start","anchor":"start","duration_local_frames":4,
   "pose":"reach","easing":{"type":"linear"}}
]}
```

```sh
rve apply-instance-rig-cue-transitions scene.json --script transitions.json --output acted.json
```

`anchor` is `start` or `end` in the selected composition's **local** frame
clock; the cue sample and optional `offset_frames` are mapped in the root clock
first. The report includes the cue sample, root frame and local interval.
`isolate: true` copies shared ancestor definitions on the selected path;
`false` edits the shared owner. Each affected pose or expression track needs a
strictly earlier step key. Overlapping keys, zero or out-of-range durations,
inactive paths and invalid rig names reject the script before publication.
The local interval can play backward, repeat or occur earlier in root time
when the timeline remaps it. It is not a guarantee of a fixed root-time
transition, one-time playback, audible speech recognition or lip sync.
