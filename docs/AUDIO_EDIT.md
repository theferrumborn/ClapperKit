# Targeted root-audio edits

The existing `rve edit SCENE --ops REQUEST --output SIBLING` workflow accepts
small track and asset edits without resending the complete audio timeline.
An audio timeline must already exist; use `replace_audio` to create one or to
change its output sample rate/channel clock. Generic edits retain their
existing scene-version and no-overwrite constraints.

For a scene containing isolated managed instances (and no whole-scene
ownership), `rve edit` permits only root-audio operations after loading every
instance's immutable recipe source from the existing project source store. It
verifies all instance ownership against both the original and edited scene.
Missing, altered or mismatched sources reject the edit; an instance whose
recipe requires a particular audio timeline also prevents changing it. The
source store and receipts are not rewritten. Other generic edits remain
rejected for managed scenes. This path preserves the existing scene version
and does not add MCP operations.

The audio-only verifier accepts existing Scene18–23 hosts, including Scene23
hosts with independent textured native content. Its Scene23 permission does
not extend instance attachment, recomposition, theme editing or source-aware
migration. Creating or migrating a managed Scene23 project is a separate gap.
The edit verifies scene declarations and preserves unrelated content; external
texture bytes still pass through normal project input validation.

The version-1 edit request operations are:

| Operation | Fields | Behavior |
|---|---|---|
| `add_audio_asset` | complete `asset` (`id`, safe project-relative `path`) | Append; reject an existing ID. |
| `replace_audio_asset` | complete `asset` | Replace the matching ID at its original position; reject a missing ID. |
| `remove_audio_asset` | `id` | Remove the matching asset; final track references must remain valid. |
| `add_audio_track` | complete `track` | Append; reject an existing track ID. |
| `replace_audio_track` | complete `track` | Replace the matching ID at its original position; reject a missing ID. |
| `remove_audio_track` | `id` | Remove the matching track; reject a missing ID. |

Asset IDs and track IDs are separate namespaces. Replacement does not rename
an entry: the supplied ID identifies the target and remains its ID. Changing
an asset path updates the source used by all tracks referencing that asset.
Removing a referenced asset is permitted only if the same transaction removes
or redirects the tracks before final validation. All operations act on a
private scene clone; an error publishes no edited result and leaves the source
unchanged. Complete `AudioTrack` values use the existing scene contract for
frame windows, source-sample trims, scalar gain, fades, looping and channel
maps. Actual source format/trim admission still occurs through normal project
input validation; an edit does not prove that external media is readable.

For example, an existing stereo `narration` track can be replaced in place:

```json
{
  "version": 1,
  "operations": [{
    "type": "replace_audio_track",
    "track": {
      "id": "narration", "asset": "narration-source",
      "start_frame": 0, "end_frame": 150,
      "source_start_sample": 0, "source_end_sample": null,
      "gain": 0.7, "fade_in_samples": 240, "fade_out_samples": 480,
      "loop": false, "channel_map": [[1, 0], [0, 1]]
    }
  }]
}
```

Choose track duration, source trims and fades from the actual scene and audio
rates. Root word cues are preserved exactly by these operations: changing a
track's placement, trim, looping or source does not automatically remap cues,
captions or rig events. Rebind authored cues deliberately when necessary.
The small request remains subject to the existing 1 MiB/128-operation edit
budget; the complete resulting scene remains subject to its normal limits.
This makes a small audio change possible even when a valid cue-bearing
timeline is larger than one edit request. It does not expand the MCP surface.
