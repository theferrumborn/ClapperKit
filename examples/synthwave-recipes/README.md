# Neon Horizon: reusable Synthwave study

## Native perspective-grid variants

`violet-native3d.scene.json` and `copper-native3d.scene.json` replace the tape
packs' two hand-authored grid layers with native XZ-plane mesh strips. A real
perspective camera translates along X/Z while the transverse strips also move
in world Z. The native viewport follows each canvas and uses fixed-four spatial
samples. Existing sun, mountain, text, opacity timing, RGB split, tape effects
and font resources are retained. These are editable Scene35 study variants,
not a new Compiler1 recipe version or complete Synthwave reference sequence.

The [Rust example](../../tools/compose/examples/synthwave.rs) replaces the grid
layers in the two tape scenes using the Rust CLI and the checked-in grid configurations.
It restores opacity and tape settings and validates each output. Run from the repository
root with a local CLI binary and a new output directory.

```sh
cargo run --locked -p rve-compose --example synthwave -- rve .tmp/synthwave-new
```



Selected current-source CPU previews at frames 90 and 210 show movement. Isolating
the grid and removing tape/grain/other layers changes 32,673 pixels for violet
and 46,869 for copper; revisiting frame 90 is byte-identical in decoded RGBA.
Alpha bounds keep the grid below the intended horizon at both canvas sizes.
Evidence and reproduction
retain the binary/input/output identities. Two silent CPU AV1 exports now fully
decode 300 frames each with the expected dimensions, every presentation timestamp
and ten-second container duration. Individual decoded sample-duration fields are
unavailable on the verifier's OS. GPU parity, encoded perceptual quality and
external human review remain unverified for these variants.

```sh
rve preview examples/synthwave-recipes/violet-native3d.scene.json --frame 90 --output /path/on/the selected work volume/violet-native.png --no-cache --backend cpu
```

## Original stereo soundtrack and authored cue onsets

`violet-native3d-audio.scene.json` preserves the full 640×360, 300-frame native
study and adds an original deterministic stereo synth score plus four authored
click/cue onsets at seconds 1, 3, 5 and 7. A top-right indicator turns white on
the corresponding video frame. The Rust example generates the stereo waveform and applies the
[cue layout](pulses.layout.json). No sound is sampled
from a commercial recording.

A pinned canonical GPU CLI exported all 300 frames with a separate exact-PCM16
WAV and manifest. Independent video decoding checked every expected PTS and the
ten-second endpoint; all 960,000 stereo scalar samples matched the authored
reference, and eight decoded before/onset indicator pixels matched the cue
clock. Shifted-audio and wrong-frame controls failed as expected. See the
evidence and scope.
The selected onsets are manual; this does not establish automatic beat inference,
all-pixel CPU/GPU parity, muxed playback, perceptual quality or human approval.
The tested GPU path uses a CLI built with `--features gpu-canonical-raster`.

```sh
rve render examples/synthwave-recipes/violet-native3d-audio.scene.json --output /path/on/the selected work volume/violet-sync.mp4 --audio-output /path/on/the selected work volume/violet-sync.wav --sync-manifest /path/on/the selected work volume/violet-sync.json --pcm16-exact --backend gpu --no-frame-cache --pipeline
```

[Neon Horizon v1](../../presets/recipes/neon-horizon-v1.json) is an original
Compiler1 definition that combines a rising sun, horizontal scan cuts,
mountain silhouette, authored perspective grid, held grain, glow and editorial
text. `violet.request.json` and `copper.request.json` change wording, colors,
canvas (640×360 versus 720×480) and the sun/grid/title event timing. Both are
300 frames at 30 fps. The checked-in current-schema outputs are standalone editable
scenes. The Noto Sans font is covered by the accompanying `assets/OFL.txt`; see
[font provenance](../../assets/fonts/README.md).

The perspective is hand-authored 2D geometry, not a moving 3D camera; the grid
fades in but does not scroll. Scan cuts are static dark shapes and the grain is
a deterministic effect. This does not implement analog tape tracking errors,
chromatic displacement, dropout, audio, or a complete VHS/reference sequence.
Glow color is authored in the definition rather than theme-bound. Text fitting
and arbitrary aspect ratios have not been established.

## Recorded checks

Each request was compiled twice using the application-only GPU release binary
pinned to source `1071d39`; the repeated scene bytes and receipts matched. Both
silent videos independently decoded 300 frames each, with exact expected PTS and
300/30 container duration. All 600 individual sample durations were unavailable
from the OS decoder. Six selected CPU/Metal frame pairs at 0, 90 and 210 had a
maximum stored RGBA channel difference of 6; these are not whole-sequence or
perceptual comparisons.

On one M4 Metal run with the frame cache disabled, caller-reported export times
were 9.601 seconds for violet and 11.621 seconds for copper. No cross-device or
kernel-level performance claim follows. Codex inspected two selected GPU PNGs;
**external human review has not occurred**. Full encoded quality, broad style
and reference equivalence, genuine VHS effects and human approval remain open.
Pinned binaries, input/output hashes, compile/preview reports, videos and decode
records are in `artifacts/synthwave-recipe-study/` on the selected work volume.

```sh
rve styles compile presets/recipes/neon-horizon-v1.json examples/synthwave-recipes/violet.request.json --output examples/synthwave-recipes/fresh.scene.json
rve render examples/synthwave-recipes/fresh.scene.json --output /path/on/the selected work volume/fresh.mp4 --backend gpu --no-frame-cache
```

Compilation creates a new file exclusively; choose a fresh output name.

## Moving-grid revision 2

[Neon Horizon v2](../../presets/recipes/neon-horizon-v2.json) replaces v1's
static horizontal grid lines with four independently animated horizontal strips
inside a full-canvas nested composition. The existing radial rays remain fixed;
this is a hand-authored 2D perspective approximation, not an actual perspective
camera. Each strip follows a 60-frame owner-local position/opacity cycle, using
pre-authored linear keys every five frames and at frame 299. Position accelerates toward the
bottom; the strip is transparent during its return to the horizon. A group
opacity track uses the request's `grid_in` event. The two `*-moving` requests
retain their different colors, wording, canvas sizes and event timings. The
motion keys are fixed source data through frame 299, so shorter durations and
arbitrary frame rates are not established.

The original Scene10 documents recompiled byte-for-byte with matching
receipts. A numerical audit checked four strips' Y and opacity at every integer
frame 0–235 against frame +60; maximum difference was zero for both packs. It
also checked 19 backward-wrap intervals per pack had zero opacity at both
endpoints. This concerns those tracks, not full-frame repetition: grain still
changes. In a separate violet control with the grain effect removed, the sun and
title already settled, frame 90 versus 95 changed 8,339 stored RGBA pixels;
frames 90 versus 105 and 90 versus 150 were byte-identical in decoded RGBA. The
15-frame apparent repeat occurs because the four identical strips have phase
offsets of 15 frames. The actual grain-enabled sequence is not claimed to repeat
pixel-for-pixel.

Both silent GPU videos independently decoded all 600 frames total with exact
expected PTS and 300/30 container duration each; all 600 individual decoded
sample durations were unavailable. Six selected CPU/Metal frame pairs at 90,
105 and 150 had maximum stored-channel difference 6. One M4 Metal uncached export
reported 17.436 seconds for violet and 20.504 seconds for copper; this is not a
cross-device, real-time or kernel-level benchmark. Codex inspected one selected
PNG; **external human review remains unperformed**. Full motion/perceptual
quality, tape distortion and complete Synthwave/VHS reference coverage remain
open. Binaries, source commit `1071d39`, input/output hashes, control scene,
cycle audit, frame comparisons, videos and decoder records are under
`artifacts/synthwave-moving-study/` on the selected work volume.

```sh
rve styles compile presets/recipes/neon-horizon-v2.json examples/synthwave-recipes/violet-moving.request.json --output examples/synthwave-recipes/fresh-moving.scene.json
rve render examples/synthwave-recipes/fresh-moving.scene.json --output /path/on/the selected work volume/fresh-moving.mp4 --backend gpu --no-frame-cache
```

## Fixed RGB split revision 3

[Neon Horizon v3](../../presets/recipes/neon-horizon-v3.json) retains the v2
moving strips and applies the trusted `rgb-split-linear-v1` kernel to the
title and fixed radial-grid layers at offsets of 3 and 2 output pixels. Its
two `*-rgb` requests and current-schema outputs keep the original pack
variations. This is a static channel shift, not tape tracking or dropout.

The original Scene10 outputs recompiled byte-for-byte. On Apple M4 Metal with the
frame cache disabled, both silent 300-frame videos independently decoded with
exact expected presentation timestamps and 300/30 container duration; all
600 individual sample durations were unavailable from the OS decoder. Four
selected CPU/Metal frame pairs at frames 90 and 210 had maximum stored RGBA
channel difference 6. A violet frame-90 control differing only in removal of
the two split effects changed 14,078 stored RGBA pixels. Uncached export times
were 18.456 and 21.599 seconds for violet and copper in this single run; these
are not cross-device or kernel-level benchmarks. Codex inspected the violet
frame-90 image; **external human review remains unperformed**. Full sequence
quality, animated tape errors and reference coverage remain open. Source commit
`9189a22`, pinned binaries, inputs and hashes, control, comparisons, videos
and independent decoder reports are in `artifacts/synthwave-rgb-study/` on
the selected work volume.

## Held tape tracking revision 4

[Neon Horizon v4](../../presets/recipes/neon-horizon-v4.json) adds the
trusted deterministic `tape-tracking-v1` effect to the title and fixed radial
grid after their RGB split. Horizontal bands shift with held seeded clock ticks,
and selected short segments black out while preserving coverage. The moving
strips do not receive this effect. The two `*-tape` request packs retain their
existing content and canvas variants. This is a bounded stylization, not a
complete physical VHS or analog-signal simulation.

Both expanded scenes recompiled byte-for-byte. Both silent 300-frame GPU videos
independently decoded with exact expected presentation timestamps and 300/30
container duration; all 600 individual decoded sample durations were
unavailable. Six selected CPU/Metal frame pairs at 90, 91 and 210 had maximum
stored RGBA channel difference 6. A violet frame-90 control differing only in
removal of the two tape effects changed 14,933 stored RGBA pixels. Tests also
check identity, full dropout, seed and tick high bits, held clocks, layer-local
remapping, cache keys and actual Metal output on a small controlled scene.
One Apple M4 Metal uncached run reported 21.464 and 24.833 seconds for violet
and copper; this is not a cross-device or kernel-level benchmark. Codex
inspected one selected frame; **external human review remains unperformed**.
Complete encoded/perceptual quality, audio degradation, full reference coverage
and human acceptance remain open. Source commit `9639148`, pinned binaries,
inputs and hashes, control, comparisons, videos and independent decoder
reports are in `artifacts/synthwave-tape-study/` on the selected work volume.
