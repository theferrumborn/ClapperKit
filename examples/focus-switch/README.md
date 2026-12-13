# Focus Switch

An independently authored UI-motion recipe shows a spring-driven toggle,
instant state-label windows and an associated progress rail. The same source
compiles two content/theme packs: dark Studio and light Pace. Request events
control the switch's on-start, on-settle, off-start and off-settle times; all
must be strictly ordered after frame zero and within the request duration.
The knob returns to its original position and the label returns to its idle
state. This is a rendered interface animation rather than a live interactive
control or a general UI component system.

The source is [focus-switch-v1.json](../../presets/recipes/focus-switch-v1.json).
Both supplied requests are 320×180, 48 frames at 30 FPS. Geometry uses canvas
fractions while font sizing, the three label windows, spring constants and
progress semantics are authored choices. The recipe does not measure or fit
arbitrary text, infer interaction from audio, provide arbitrary state graphs,
or certify safe areas on other aspect ratios. Font diagnostics require review;
Noto Sans is copied unmodified with its OFL license under `assets/fonts`.

For new, nonexisting scene/output names on the selected work volume:

```sh
rve styles compile presets/recipes/focus-switch-v1.json examples/focus-switch/studio.request.json --output examples/focus-switch/studio-fresh.scene.json
rve preview examples/focus-switch/studio-fresh.scene.json --frame 24 --backend gpu --no-cache --output artifacts/focus-switch-studio-24.png
rve render examples/focus-switch/studio-fresh.scene.json --backend gpu --no-frame-cache --output artifacts/focus-switch-studio.mp4
```

The current-source integration test compiles both requests and checks state
window endpoints, knob endpoint pixels, a moving spring frame, progress pixels,
repeat equality, missing events and reversed timing. It passed one test with
zero failures. This uses CPU rendering of real compiled scene pixels.

Six CPU/Apple M4 Metal PNG pairs, at frames 0, 10 and 24 for both packs, had
identical alpha. Studio's maximum stored RGBA8 error was three codes at each
frame; Pace's was one at each. These are selected numerical comparisons, not
an all-frame GPU parity or visual-quality result. One selected frame received
an assistant technical image check; no external human visual review occurred.

Preview/export evidence is retained under `artifacts/focus-switch-v1/`. Scenes
were compiled with a debug CLI SHA-256
`bad1272704b658063e783167bb6534a46481e5922a89eb1e744c3a05f2ba2442`;
all final PNG pairs and exports use the pinned GPU-enabled debug CLI SHA-256
`3ee301d2fcccc973180f6211117018e79f9a3730c0f99904c11dcdad2cef8326`.
These binaries came from previous shared working-tree builds, not a clean
source/binary attestation. Full style grammar, encoded perceptual quality,
responsive fitting, broad performance and independent human acceptance remain
open.

Both silent no-cache Metal/AV1 exports independently decoded all 48 expected
frames, 96 in total. Every PTS was exact from 0/30 through 47/30 and each
container duration was 48/30 seconds. All 96 individual OS-decoded sample
durations were invalid/unavailable, so those remain unproven. Each export
freshly rasterized/read back and encoded all 48 frames. Native verifier
reports, source scenes with their font copies, PNGs, MP4s and identities are
retained in the artifact directory. These short debug-binary sequences do not
establish encoded perceptual quality, UI interaction usability, long-form
performance, audio synchronization, complete UI-motion grammar or human
approval.
