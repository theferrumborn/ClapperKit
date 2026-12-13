# Source-domain cue projection

This small example mirrors the existing CLI regression fixture. `source.wav`
is an original silent mono PCM file at 48 kHz; the cue is authored metadata,
not recognized speech. The track trims source samples `[800,2400)`, repeats
them, and starts at video frame 1. The scene already has one earlier cue.

From the repository root, choose a fresh output path beside the scene:

```sh
rve apply-track-cues examples/track-cues/scene.json --script examples/track-cues/source-cues.json --output examples/track-cues/mapped.scene.json
```

At 30 FPS, frame 1 starts at output sample 1600. The cue's source-relative
offset is 200 samples, so the expected projected intervals are `[1800,2000)`
and `[3400,3600)`; the existing cue remains at index zero. The output is a new
scene and is never overwritten. See [audio synchronization](../../docs/AUDIO.md)
for resampling, finite-source and filter-onset limits. The exact example files
were copied to a fresh the selected work volume directory and run with the existing debug CLI on
2026-11-01. The three resulting intervals matched the values above; a repeated
command failed and left the output bytes unchanged. The temporary copy was
removed. The executable's exact source provenance was not established, so
this is not a verification of the current uncommitted source. No video was
rendered.

With the same debug CLI, three temporary scripts were also checked: a reversed
cue interval, an unknown track and a cue outside the trimmed source range each
failed without publishing a scene. These checks do not establish current-source
behavior or audible synchronization.
The current-source CLI regression test now also includes the reversed and
out-of-range cases; both track-cue integration tests passed locally.
