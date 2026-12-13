# Scene sequencing and continuity

Use composition definitions and root composition instances to assemble shots
inside one editable project. Start by inspecting the actual scene, its schema
version, root FPS, duration and existing IDs. Compositions require Scene5 or
later; generic `edit` rejects managed authoring scenes. Use explicit migration
or the managed recipe workflow when appropriate rather than silently changing
the document version or ownership.

## Plan the shots in one root clock

Write a short shot list with each shot's purpose, root start/end frames,
composition ID, subject/asset IDs, camera or motion intent, and audio cue
boundaries. Convert seconds using the project's rational FPS. Keep every new
video at or below 300 seconds. Reuse the same declared assets, fonts, palette
and character definitions when continuity is intended; sharing an ID does not
create automatic state carry, acting continuity or camera matching.

A composition definition supplies its own viewport, duration, background and
layers. Definitions share the root FPS and asset/font libraries. They cannot
declare independent FPS or child audio. Place narration, music and cues on the
root audio timeline using [the audio workflow](audio-captions.md).

Without an explicit instance timeline, child time is
`containing_frame - start_frame`. Child content is transparent outside its
half-open local duration; there is no implicit hold, loop or stretch. Root
instance transform/opacity animation uses root frame numbers, while tracks
inside a definition use that definition's local frames. Explicit timeline
mapping can retime an instance. Use `set_scoped_layer_timeline` with a complete `timeline` chain
and layer `id` to replace the mapping, or `remove_scoped_layer_timeline` to
restore the implicit clock. An optional `composition` selects a shared
definition, so the edit affects all its instances; omitting it selects the root.
The final scene validator checks timeline and version limits. These operations
do not retime root audio or automatically maintain character continuity. The
mapping receives the owner's local frame; `start_frame` is not subtracted from
that clock automatically, and the layer window remains a separate constraint.
See [the clock contract](../../../docs/COMPOSITIONS.md).

## Apply a sequence as a checked edit

Use `add_composition` for a new full definition and `add_layer` for each
instance. Definition and first instance may be added in the same request.
For example, the following two instances refer to an already declared
30-frame composition named `shot`; the root must be at least 60 frames long:

```json
{
  "version": 1,
  "operations": [
    {"type":"add_layer","layer":{
      "id":"shot-a","content":{"type":"composition","composition":"shot"},
      "start_frame":0,"end_frame":30,"color":[1,1,1,1]
    }},
    {"type":"add_layer","layer":{
      "id":"shot-b","content":{"type":"composition","composition":"shot"},
      "start_frame":30,"end_frame":60,"color":[1,1,1,1]
    }}
  ]
}
```

Save the request beside the project and publish a fresh sibling scene:

```sh
rve edit scene.json --ops shots.edit.json --output sequenced.scene.json
rve validate sequenced.scene.json
rve inspect sequenced.scene.json
rve preview sequenced.scene.json --frame 29 --no-cache --output before-cut.png
rve preview sequenced.scene.json --frame 30 --no-cache --output after-cut.png
```

Paths above assume the project directory is the working directory and `rve`
is the selected CLI. Use its absolute path if needed. `edit` requires output
in the original project's canonical directory and refuses existing files.
Choose frame numbers from the actual shot list. For the example, frame 29
samples local frame 29 of `shot-a`, and frame 30 samples local frame 0 of
`shot-b`. Retain source and operation files so the project remains editable.

`replace_composition` replaces a full definition and changes every instance
using it. `add_scoped_track`, `replace_scoped_track` and
`remove_scoped_track` target definition-local animation. With a CLI built from
the current source, `set_scoped_layer_color` and
`set_scoped_layer_transform` target a layer inside a named definition without
replacing the entire definition. Such edits also affect every instance of it;
the scoped edit check
records the tested scope. To change only one
shot, author a distinct definition and use `replace_layer_content` to redirect
that instance; do not expect a
shared-definition edit to isolate it. Remove or redirect all references in the
same transaction before `remove_composition`. Final validation rejects missing
references and cycles. See [the edit contract](../../../docs/SCENE_EDIT.md).

## Author and verify transitions

For a cut, use adjacent half-open instance windows. For a bounded dissolve,
prepare overlapping adjacent composition instances, then use the
`add_scoped_dissolve` edit described in the
[edit contract](../../../docs/SCENE_EDIT.md#scoped-dissolve). Its frame keys
belong to the owner's local clock; a shared-definition edit affects every
instance. It creates the incoming opacity track and leaves the outgoing window
unchanged. Source-over blending is a conventional dissolve only where both
shots cover the same pixels opaquely; transparency and effects need separate
inspection. There is no automatic storyboard-to-scene command.

Preview the opening, each side of every cut, overlap midpoints, local expiry
and final frame. Inspect subject placement, camera direction, color, typography
and root-audio cue timing across shots. Child viewports clip their content;
scaling a child enlarges its precomposed pixels rather than re-rasterizing its
vectors at the parent's resolution. For visual quality, inspect actual target
resolution, normally at least 1920×1080, before export. Then follow the main
skill's export and independent decoded-video verification steps.

External scene-file loading, mixed-FPS child imports, child audio and using a
composition as an inline mask are unsupported by this contract. Independently
verify any media-import path before promising support. This workflow does not
prove automatic character consistency, temporal continuity, visual quality or
human acceptance.
