# Explicit rig cue example

This fixture contains a root rig, one rectangle, and an original four-sample
48 kHz pulse. The manually authored cue starts at sample 1602. At 30000/1001
FPS that sample maps by ceiling to frame 2.

From the repository root, choose fresh output names beside the input assets:

```sh
rve apply-rig-cues examples/rig-cue/scene.json --script examples/rig-cue/jump.json --output examples/rig-cue/jump.scene.json
rve apply-rig-cue-transitions examples/rig-cue/scene.json --script examples/rig-cue/transition.json --output examples/rig-cue/transition.scene.json
rve apply-rig-cue-transitions examples/rig-cue/scene.json --script examples/rig-cue/arrival.json --output examples/rig-cue/arrival.scene.json
```

The jump begins at frame 2. Version 2 begins a four-frame transition at frame 2
and reaches the target at frame 6. Version 3 uses an explicit one-frame offset:
it starts at frame 1 and reaches the target at frame 3. The exact files were
copied to a fresh the selected work volume directory and run with the existing debug CLI on
2026-11-01. The generated pose keyframes matched these values, and all three
repeat commands failed without changing their output bytes. The temporary copy
was removed. Exact executable source provenance was not established, so this
does not verify the current uncommitted source; no video was rendered.

The source audio is a synthetic pulse, not speech, automatic acting or lip
synchronization. See [rig cue timing](../../docs/RIG_CUES.md) for anchoring,
collision and root-clock limits.

The existing debug CLI also analyzed a fresh the selected work volume copy with a 4,096-sample
prefix and 256-sample FFT windows. It reported 48 kHz mono, peak 0.5, RMS
0.015625 and one onset window starting at sample 1536, which contains the
authored pulse at sample 1602. The prefix was explicitly incomplete. This is
an audio analysis observation, not an exact onset, playback, synchronization or
current-source build verification; no video was rendered.

For the same bounded prefix, `analyze-transients` with threshold 0.25, release
threshold 0.1 and a 64-sample refractory period reported one crossing at sample
1602. Its `nearest` frame is 1; the cue authoring above uses ceiling and therefore
selects frame 2. These are different rounding policies, not a synchronization
measurement. The analysis used the same debug binary and temporary-copy scope.
Existing CLI tests separately check the nearest-frame transient result and the
ceiling-frame rig cue result for sample 1602.
