# Bounded video-clip decoding (optional feature)

The engine's mandatory video-clip importing/compositing requirement is not yet
complete. This page documents the optional, feature-gated, bounded AV1-in-MP4
decode path and its Scene24 CPU compositing integration: a host that selects the decoder feature can
preview/render `video_clip` layers on the CPU, and the Metal GPU path paints the
captured snapshots with verified CPU parity. CLI import/edit workflows for
arbitrary codecs, audio synchronization, seek/trim/VFR mapping and cache/resume
breadth for clips remain future work; see [SCENE_FORMAT.md](SCENE_FORMAT.md),
the recorded gap and the evidence records.

Scene34 also accepts PNG sequences and a bounded Lottie subset through the
default clip providers, and GIF through the independent `gif-decode` feature.
Their authoring commands, source clocks and memory limits are documented in
[ANIMATED_MEDIA.md](ANIMATED_MEDIA.md). The `clip-decode` feature below
applies to AV1-in-MP4.

## Enabling and testing

The default headless engine does not compile or link the decoder:

```sh
cargo test -p rve-media --locked --features clip-decode
cargo clippy -p rve-media --all-targets --locked --features clip-decode -- -D warnings
# Project/CLI CPU clip compositing:
cargo test -p rve-project --locked --features clip-decode
cargo test -p rve-cli --locked --features clip-decode --test scene24_clip_cli
cargo run -p rve-cli --features clip-decode -- preview <scene.json> --frame 0 --backend cpu --no-cache --output frame.png
```

`rve-project/clip-decode` forwards decoding to the media feature; `rve-cli/clip-decode`
enables it for the CLI binary. The default build has no decoder and clip
rendering fails with an explicit "clip decoding is not enabled" error.

The feature selects three pinned MIT forks vendored under `vendor/oxideav-*`;
see each `FORK_NOTES.md` for the upstream revision and applied evidence patches.

## Accepted input scope

- MP4 (plain or fragmented) byte snapshots containing exactly one AV1 video
  stream.
- 8-bit YUV420P AV1 with an `av1C`-style or bare-OBU extradata configuration.
- Other container streams are counted and reported by the cursor
  (`audio_stream_count`, `non_video_stream_count`). Project clip import rejects
  any clip asset carrying embedded audio or extra non-video streams: embedded
  clip audio is not decoded yet, and silently dropping it would break A/V
  correctness. The supported audio route is the existing scene audio timeline
  with a separately verified synchronized WAV.
- The returned frames are the decoder's shown output in output order; each
  frame keeps its stream PTS and its stream time base is returned separately.

Unsupported in the adapter: non-AV1 video, high bit depth, 4:2:2/4:4:4/mono
pictures, mid-stream output-shape changes, VFR/edit-list mapping, embedded audio
decode or synchronization, color-space conversion and alpha/orientation
metadata. These fail closed rather than being approximated. Keyframe seek and
contiguous trim windows are implemented and tested below.

## API and limits

```rust
use rve_media::clip_decode::{ClipDecodeLimits, decode_av1_mp4};

let info = decode_av1_mp4(path, &ClipDecodeLimits::default(), |frame| {
    // frame: DecodedClipFrame { index, pts, width, height, planes, plane_dimensions }
    // copy or analyse the visible plane bytes, then return Ok(())
    Ok(())
})?;
```

`decode_av1_mp4_bytes` and `decode_av1_mp4_cancellable` provide snapshot and
cooperative-cancellation variants. The callback is invoked per decoded picture;
the adapter retains no decoded picture after the callback returns.

`ClipDecodeLimits` is caller-owned. Defaults include a 256 MiB input, 4096×2304
dimensions and 4096×2304 luma area, two million packets, 500,000 frames, 64 MiB
per packet and per decoded frame, four GiB aggregate packet bytes, demuxer
metadata/iloc/CSGP budgets, one decoder thread, and per-temporal-unit header,
tile and OBU caps. Every limit is enforced before or at the corresponding
operation; errors distinguish input limits, unsupported input, container
failures, decode failures, cancellation and sink failures.

## Verified CPU compositing scope

With `clip-decode`, the CPU renderer composites the mapped Scene24 source frame
and the frame-cache key includes its captured identity. The focused reference
test renders scene frames 0 and 38 (source frames 0 and 37) byte-for-byte
identical to the independently decoded libdav1d `reference.yuv` after the same
documented BT.709 conversion (max channel diff 0). See the
CPU compositing evidence.
This remains eager-decoded; seek/VFR/edit lists, audio, source-metadata color and
hostile-input/general-codec coverage are not covered.

## Clip audio policy and long-form smoke

The clip cursor detects embedded audio and any other non-video stream without
decoding it. Project open rejects such an asset with an explicit message that
embedded clip audio is unsupported and that a synchronized separate WAV should
be supplied through the scene audio timeline. A test-only AAC-bearing remux of
the retained clips fixture proves the rejection; production code never invokes
the external encoder used to generate that fixture.

A clip project can also export its separate PCM16 WAV and sync manifest in the
same render: the retained 150-frame clip plus 220,720-sample WAV produced exact
video PTS (0…149149/30000), a 150150/30000 s container terminal clock, a
5.004988662 s WAV and a terminal difference of 0.5 audio sample (<1 sample).
That verifies the allowed separate-WAV route's file clocks, not embedded audio
or perceptual sync; see the
clip/WAV export evidence.

Long-form behavior is exercised with the retained one-hour 64×64 AV1 clip:
metadata reports 216,000 samples at a uniform 1/60 s duration, a keyframe seek
near the end reaches frame 215,999 without decoding the prefix, and a project
clip scene renders that late frame deterministically. This is a mechanism
smoke test, not an audiovisual quality or endurance claim.

## What these limits do not prove

Scene24 clip scenes parse, validate, inspect and capture their declared MP4
bytes. With `clip-decode`, project open creates a bounded incremental cursor for each
declared clip. Frames are decoded on demand into a small decoded-frame cache
(not the whole clip), the CPU/GPU renderers composite the mapped source frame,
and the cache key includes each captured frame identity. The GPU renderer uploads the same snapshot through a clip-keyed
linear asset slot and paints it; the retained fixture reports exact CPU/GPU and
snapshot parity. A two-asset/two-layer inset scene with 0.7 opacity and a
transform offset, a rotated (18°) rect-masked clip layer, a circle-masked clip
with `invert: true`, and a three-frame synthetic clip animation all report **0**
CPU/GPU channel difference. Without the feature, `preview`/render fail closed with the
disabled-decoding message.

This first compositing path assumes the retained engine MP4 layout: AV1 8-bit
YUV420P with one shown picture per container sample. The decoded H.273 colour
signal (range, primaries, transfer, matrix) is carried per frame. Project open
classifies the MP4 track display/orientation matrix before probing the first
decoded picture: pure 0/90/180/270-degree rotations, horizontal/vertical
mirrors and diagonal transposes are applied to the decoded RGBA (quarter turns
and diagonal transforms swap width/height), while translated, scaled or
otherwise unknown matrices fail closed. It then rewinds and rejects unsupported
source colour before the project is admitted. Cursor admission accepts 8-bit
YUV420P and 10-bit YUV420P10LE AV1; 10-bit samples are shifted to 8-bit
(`u16 >> 2`) before the existing BT.709-limited conversion. HDR colour remains
rejected by the colour preflight, and alpha/non-YUV420P sources still fail
closed rather than entering an unsupported pixel path. The current conversion accepts BT.709
primaries/transfer/matrix with limited range and centered/unspecified chroma
sitting. Full-range BT.709 is also supported via normalized 0..255 sample
scaling; HDR (BT.2020/PQ) and unspecified/mismatched colour still fail at open
with an explicit source-colour error rather than being silently interpreted as
BT.709 limited. Chroma sample position is not carried by this signal and remains an
explicit centered assumption. It maps scene frame → source frame with the Scene24 rules
above and requires the requested rational timestamp to match a decoded frame
exactly (no arbitrary seek, VFR or edit-list handling). At project open, every
declared source range is checked against container sample metadata: the source
must declare a uniform sample duration matching the declared `source_fps`, the
stream frame rate must agree, the media must be CFR at time zero with no edit
list, and the declared range must fit the sample count. VFR/non-uniform timing,
edit-list media and non-zero container start times fail closed with explicit
contract errors.
`source_start_frame` therefore selects a contiguous trimmed decoded index;
out-of-range or rate-mismatched declarations fail at open. A middle trim window
(`source_start_frame=50`, `source_frames=40`) is also compared against the
independent reference. A reversed 40-frame layer timeline maps scene frames
0/1/39 to local 39/38/0 and source frames 38/37/0, matching the independent
reference with max channel diff 0. Exact timestamps and per-frame decoding still
fail closed during the cursor walk.

Forward export decodes a single pass. A backward, skipped or out-of-order
request seeks the container to the nearest keyframe at or before the native
target timestamp (using the demuxer's `tfra`/`sidx`/sample-table seek), recreates
the decoder and decodes forward to the exact frame; if the container cannot
seek, the provider falls back to a full rewind. Random-access cost therefore
depends on keyframe spacing and the container index, not always on full clip
length. Only a small bounded frame cache is retained, so decoded-picture memory
does not grow with clip duration; decoder working set, demux sample metadata and
total heap remain separate unproven dimensions.

The prepared-frame cache key includes every captured clip snapshot identity.
Reopening the same bytes and scene reproduces the key, a stored frame can be
loaded as an exact hit, and a different exposure sample has a different key.
Declared project packages (`capture_declared_inputs`) retain the clip source
bytes, the Scene24 scene payload and their blake3 digests. The package can be
independently verified and restored to a new directory; the restored project
opens and renders the same clip frame as the original (byte-equal CPU output)
for the retained fixture. This is relocation within one host/profile, not
cross-machine, cross-filesystem or cross-platform portability; see the
validation/cache/package evidence
the incremental provider evidence
the keyframe-seek evidence
the source-colour evidence
the audio-policy/long-form evidence
the hostile-input/trim evidence
and the clip/WAV export evidence
the package restore evidence
the multi-layer GPU parity evidence
the rotation/mask/animation GPU evidence
the VFR/edit-list contract evidence
the timeline-retime/inverted-mask evidence
the source-colour preflight evidence
and the source-orientation support evidence
(earlier rejection study retained as history;
mirror support;
10-bit decode/downconversion evidence;
full-range evidence;
earlier pixel-format rejection evidence retained for the remaining alpha/non-YUV420P limits).

The budgets are admission and working caps, not a total process memory bound,
a hostile-input safety proof, a decoder-correctness claim for arbitrary AV1, or
an execution-time guarantee. The decoder and demuxer are experimental forks.
A deterministic hostile-input corpus (truncations, bit mutations and random
bytes through both the cursor and eager entry point) fails closed without
panics, but it is not comprehensive fuzzing, a memory-safety proof or a
general AV1/MP4 coverage claim. Long-form endurance, cross-platform behaviour,
multi-codec support, broader color management and external human review remain
open. Scene-level clip content/capture, the checked rational
mapping, CPU compositing and GPU snapshot-paint parity now exist, but
VFR/edit-list media is explicitly rejected rather than mapped; arbitrary VFR
timeline retiming, source-metadata-driven color/audio synchronization,
long-form memory behavior, cross-machine package/cache portability and broad GPU
clip coverage remain unimplemented.
