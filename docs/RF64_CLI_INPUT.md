# Explicit RF64 input for local render

`rve render` can admit the PCM16 RF64 subset supported by
`WavSource::new_with_rf64` when the caller provides an explicit positive byte
limit, for example:

```sh
rve render scene.json --output video.mp4 --audio-output audio.wav \
  --sync-manifest sync.json --rf64-input-max-bytes 8589934592
```

The number bounds each source audio file and the aggregate on-disk audio
snapshot store, including ownership-marker bytes and existing active snapshots.
It is not a request to allocate that amount of RAM. The engine copies each
admitted input into its private, immutable project snapshot, hashes it and
fully validates its decoded samples before rendering; large files therefore
require corresponding SSD space and substantial admission I/O. The same limit
is retained when the captured audio is reopened for timeline mixing. The CLI
installs its cooperative SIGINT handler before this opt-in capture, and checks
cancellation during bounded copying and validation. The scene and ordinary
channel, track, work and output limits still apply.

Without the option, the existing project admission path is unchanged. This
option is available to synchronous `render`, `start-job` and `resume-job`, not
project inspection or the frozen MCP dispatch. Supply the byte limit explicitly
on every start and resume attempt; it is not written to the job record. A new
attempt may use a different adequate quota, but the existing checkpoint still
requires the captured scene, audio bytes, paths and encoder settings to match.
Opt-in jobs install SIGINT handling before admission and forward a later SIGINT
to cooperative job cancellation; SIGKILL still requires an explicit resume.
Input support is
limited to the explicit PCM16 RF64 subset; arbitrary RF64 formats and external
players are not certified. Higher limits are caller-selected; defaults are not
silently raised.

With `audio-decode` enabled, a focused CLI test renders a small RF64 scene to a
real AV1/WAV/manifest bundle. It verifies refusal without the option, per-file
and aggregate quota failures, malformed `ds64` rejection, and the decoded
short output WAV samples. A separate project test verifies that changing the
original RF64 after admission does not change the captured timeline. These
fixtures also exercise cancellation after snapshot bytes are written and check
private-stage cleanup. A separate local job test kills a real worker after its
checkpoint, rejects missing/insufficient quotas and changed audio, then resumes
with a larger adequate quota. On Unix, a second interrupted attempt exercises
cooperative SIGINT cancellation before the final resume verifies all WAV samples.
These small fixtures
do not prove real 4 GiB snapshot copying, duration-scale
throughput, playback, or broad RF64 compatibility.
