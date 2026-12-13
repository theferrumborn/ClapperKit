# Media export behavior and measurements

`rve-media::export_mp4` renders a validated scene, converts each straight-alpha sRGB frame to 8-bit limited-range BT.709 YCbCr 4:2:0, encodes AV1 with rav1e, and writes silent fragmented MP4. It uses the same renderer and scene model as previews. No external encoder, decoder, shell command or network service participates in export.

For CLI exports, `rve render ... --no-frame-cache` explicitly renders every
requested frame without opening, reading or writing the persistent frame cache.
It still uses normal scene preparation, rendering, encoding, audio bundle and
exclusive output publication. Its source counters show zero cache hits and
misses because cache lookup was bypassed; rendered-frame counters report actual
work. The default remains the existing cached path and its JSON response is
unchanged. This CLI option does not change MCP jobs or their cache-assisted
recovery; uncached exports do not populate frames for later reuse.

The scene's reduced frame rate is `N/D`. Encoder time base is `D/N`; MP4 media timescale is `N`; sample `i` has integer PTS and DTS `i × D` and duration `D`. All products and counters are checked. Low-latency encoding preserves presentation order. The vendored muxide CFR-duration patch makes one-sample fragments, including a one-frame movie, obey this mapping. Odd movie lengths and fractional rates do not require padding or repeated frames.

An independent fragment-timing diagnostic
checks the stored fields and payload extents of selected real exports, including
the fractional-rate one-frame case. Its scope is a restricted single-track
layout; it does not supply missing decoded-sample durations.

## Procedural contact sounds

The cue sheet mixer sizes the output from the same seeded variations as synthesis. It stores timing and parameters, then mixes one take at a time in cue order. It still holds the interleaved output and temporary buffers for the current take. A stereo sheet of 300 seconds at 48 kHz requires 115,200,000 bytes for its f32 output alone. The standalone multi-take API returns all requested variations together.

For a reproducible mix comparison, build the [foley benchmark](../crates/audio/examples/foley_benchmark.rs) with the same profile on both revisions. Pass a new destination path as the sole argument. It writes interleaved stereo little-endian f32 at 48 kHz and prints synthesis microseconds excluding file conversion and writing. Compare the complete sample files. Process peak memory includes conversion to bytes.

## Measuring a moving GPU range

Run the GPU probe in a single process to measure a changing shot without
AV1. Set `RVE_WORK_ROOT` to the trusted project directory containing the
scene. The last two arguments are the first frame and exclusive end.
The probe accepts 1–4096 frames and writes JSON to stdout only.

```sh
RVE_WORK_ROOT="$PWD" cargo run --offline --locked --profile fast-release -p rve-cli --example pipeline_probe -- profile shot.json 0 30
```

Compare against the same range with the same exposure, scale, backend and
frame cache disabled in the exporter. `render_seconds` sums synchronous
renderer calls. Initialization, RGBA hashing and reporting are outside this
sum. `gpu_frame_host_ns` measures host time around the GPU backend, including
waits. It is not a device timestamp. Readback waits may include unfinished
GPU work. Do not add these nested counters to frame time. Compare the RGBA
digest between runs before treating the source pixels as byte-identical.
For transparent transitions see the black matte review.

## Color and alpha

Renderer input to this subsystem is tightly packed **straight-alpha sRGB RGBA8**, not premultiplied bytes or linear RGB. Export decodes the sRGB transfer to linear light, flattens transparency onto **black in linear light**, applies the BT.709 transfer, then uses the BT.709 matrix. Limited-range luma codes are 16–235; chroma codes are 16–240 with neutral 128. Chroma is averaged over each 2×2 pixel cell before quantization. The AV1 stream advertises BT.709 primaries, transfer and matrix, limited range, and unspecified chroma sample position. Input dimensions must be even for this export path.

This deliberate sRGB-to-BT.709 transfer conversion matters even though the two spaces share primaries. Merely tagging unchanged sRGB RGB values as BT.709 would alter midtones. Alpha is not stored in the AV1 output. Preview PNG can retain alpha; compositing over a different matte requires changing the scene background. Quantization currently rounds to nearest without dithering; HDR, wide gamut and configurable output mattes remain deferred.

Tests cover fixed numeric limited-range codes for eight original full-intensity color bars, reversed lower rows to catch plane/row layout errors, mixed-color 2×2 chroma averaging, transfer-sensitive neutral gray and transparent pixels. A renderer-to-converter test derives half-red over quarter-blue from the original floating-point alphas: alpha `0.5 + 0.25 × (1 − 0.5) = 0.625`, then a black matte leaves linear RGB `(0.5, 0, 0.125)`. The expected YCbCr is evaluated analytically before intermediate RGBA8 quantization; the test allows at most one output code of rounding error. These checks validate conversion and composition; they are not a lossy-codec quality or perceptual benchmark.

## Native decoded-color diagnostics

The canonical checkpoint and source/executable capture bind completed component checks and local measurement provenance.

The separate macOS 12+ development verifier now observes encoded track descriptions, decoded sample formats and actual CVImageBuffer attachments/getter independently. It records missing/incomplete/overflow states, bounded strings and sixteen-signature/descriptions caps; tags never backfill missing buffer metadata. All 900 legacy sample rows and nine complete raw dump pairs remain equal in the isolated baseline check. The integrated verifier also preserves every metadata/report value against that probe, apart from validated dump destinations.

Observed buffers identify `ITU_R_709_2` and `kCGColorSpaceCoreMedia709`. The [known-color study](DECODED_COLOR.md) measures thirty opaque patch interiors in two actual frame-0 dumps and supports a conditional retained-BT.709 numerical interpretation on this captured path. Both authored-static movies have varying decoded frames; this does not establish equal colors on every frame or calibrate a display. Individual decoded sample durations remain null when the OS supplies invalid values.

The comparator retains its default v1 numeric-sRGB report. Explicit `--left-transfer`/`--right-transfer` flags select a separate v2 report, with `srgb` or `bt709-oetf` caller assumptions. The latter inverts the source OETF rather than applying a display EOTF/profile. Raw/alpha metrics stay unchanged, profiles are ignored, and matte metrics use common linear RGB then continuous sRGB. Existing raw images and old declared-assumption measurements remain intact. Full conversion/subsampling/codec/OS-chain error, encoded perceptual quality and display calibration retain separate scopes; the renderer's eight-code bound does not apply to encoded comparisons.

## Stage statistics

The GPU profile counter `held_sample_reuses` counts skipped visual redraws of identical adjacent shutter samples within one frame. It accumulates across renders on the same renderer. Subtract successive readings for a single frame. All sample weights still contribute to temporal accumulation.

`held_child_reuses` counts individual composition draws served from a stored source during motion blur. Two children reused over eight samples can yield 14 hits. Parent transforms, sampling and blends still run. The counter is cumulative and separate from whole-sample reuse. See [temporal sampling](TEMPORAL.md).

Successful exports serialize these additional `ExportStats` fields:

| Field | Measurement |
|---|---|
| `render_seconds` | Caller elapsed time inside each synchronous `Renderer::render` call. Renderer construction/font loading done by the caller is excluded. A future GPU renderer's synchronous waits/readback would be included here. |
| `pixel_conversion_seconds` | Transfer-lookup initialization, per-frame YCbCr allocation/conversion, rav1e input-frame allocation, and copying the planes into that input frame. |
| `encoder_seconds` | Encoder configuration/context creation plus every synchronous `send_frame`/`receive_packet` call, including drain/flush. This is elapsed caller time, not the sum of encoder worker CPU time. |
| `mux_seconds` | Staging-file creation, sequence-header validation, MP4 initialization, packet insertion, fragment construction/writes, final file metadata/fsync/publication and staging-name removal. |
| `elapsed_seconds` | Export-function elapsed time through successful publication and staging cleanup, including validation, callbacks and bookkeeping. It excludes caller setup and final encoder/renderer destruction after the measured scope. |

The four stage intervals are disjoint in the default serial driver. Their sum need not equal `elapsed_seconds`: validation, progress callbacks, uninstrumented bookkeeping and destruction can occupy the remainder. These fields must not be labeled CPU seconds. Process wall time and peak RSS still require an external measurement harness. Timers do not change encoder settings, input pixels, bitstream assembly or timestamps.

An explicitly selected `rve render --pipeline` path overlaps caller-thread frame production with worker-thread AV1 encoding and muxing. The frame source and progress callback stay on the caller; neither needs to be `Send`. A one-slot queue and one producer-held frame bound the additional raw RGBA payload to at most two frames beyond the worker's active frame, in addition to the encoder, renderer and fragment allocations. The caller publishes the completed staged file only after the worker joins and progress callbacks finish; cancellation and errors remove staging. In this path the source and encoder stage intervals overlap and must not be summed as wall time. This is opt-in; the default remains serial.

On one uncached 300-frame 1080p30 native 3D scene on Apple M4/Metal, two serial process wall times were 42.42 and 44.27 s; two pipelined times were 36.31 and 36.28 s. The four AV1 files were byte-identical, and the pipelined file independently decoded all 300 frames with exact expected presentation timestamps and ten-second container duration. All individual OS decoded sample durations remained invalid. Process peak RSS ranged 236–278 MB serial and 256–257 MB pipelined. These sequential short trials, without a controlled cold-cache study, do not establish a general speedup, real-time rendering or measured VRAM. The exact source/binary hashes, raw logs and decoded report are retained in `artifacts/pipeline-overlap-study/`; the development probe is pipeline_probe.rs.

A later five-second 4K60 observation
used the same scene, input and binary for one serial and one pipeline export.
Their MP4 and WAV bytes matched; the observed wall times were 251.11 and
155.00 seconds respectively. The pipeline's sampled RSS high was about 29.5 MiB
larger. These single sequential runs are not a controlled general speedup or
long-duration stability result; pipeline remains opt-in.

## Working-set counters and backpressure

`frames_submitted` and `frames_encoded` must both equal the scene duration on success. `max_in_flight_frames` is the largest observed `submitted − encoded` after an input submission. Input is produced only when rav1e requests more data; packets are drained before the next request. This backlog counter does **not** include already-encoded reference pictures retained internally by the codec, and is not itself a proof of total memory bounds.

`max_buffered_fragment_samples` measures queued compressed samples before a flush. The queue flushes at the requested `fragment_frames`, with an unconditional 4096-sample ceiling. `max_fragment_payload_bytes` measures compressed payload held by that queue, capped at 64 MiB; a single larger packet is rejected explicitly. Fragment emission temporarily duplicates payload into the returned segment. The encoder, renderer, YCbCr planes, font caches and allocator overhead are separate memory consumers. There is no array of all rendered frames or movie-length encoded samples in this driver.

Duration has no arbitrary seconds limit. The exporter now drains and replaces a
rav1e context before its internal frame counter limit while preserving global
timestamps and requiring identical sequence headers and a keyframe at each
boundary. Forced short-boundary tests
verify serial/pipeline encoding and independent decoding; no billion-frame run
has been performed. Real limits still include nonzero 32-bit frame-rate
components, supported dimensions/resource budgets, checked 64-bit media ticks,
and muxide's 32-bit fragment sequence numbering. These are validated or checked
before overflow. Cancellation and failure never publish the staging file; an
atomic hard link refuses destination replacement, including a competing writer
race. A filesystem lacking hard-link support returns an error rather than
exposing an incomplete destination.

## Existing evidence and long-duration stress plan

The pre-instrumentation sample in `artifacts/demo-1080p60.mp4` is a real 600-frame, 1920×1080, 60 FPS export. `demo-1080p60.result.json` records 425,157 bytes and 68.400496 seconds inside the export function. `demo-1080p60.time.log` records 68.68 seconds process wall time and 240,877,568 bytes maximum RSS on this Mac. `demo-1080p60.verify.json` records independent AVFoundation decoding of all 600 frames with exact expected presentation timestamps. This older result has **no per-stage timing/backlog fields**; none can be reconstructed from it. The numbers do not demonstrate real-time output, hour-scale RAM stability, seeking or A/V sync.

The hour-scale acceptance run is **planned, not performed by this document**:

1. Record commit, lockfile, Rust version, OS/hardware, free SSD space, resolution, rational FPS, scene hash, fonts, CPU renderer settings, rav1e speed/quantizer/thread count, fragment budget, thermal/power conditions and whether filesystem/font caches are warm. Build beforehand so compilation is excluded.
2. Start with a small-resolution, one-hour **timeline** at 60000/1001 FPS to exercise frame/tick/fragment counters affordably. A one-hour timeline is not one hour of process wall time; record actual frame count and rational duration rather than rounding both independently.
3. Compare otherwise identical short, medium and one-hour timeline runs in separate processes. Collect final stage/backlog/fragment statistics and sampled RSS over time, not only the final RSS. Preserve monotonic-time samples and process exit codes on the selected work volume. Check that peak buffered payload/sample/backlog counters stop growing with timeline duration; inspect RSS plateaus after warmup. Do not infer a plateau from two isolated memory values.
4. Run the actual 1920×1080 60 FPS one-hour timeline once the small-resolution run is sound. Decode the complete output independently, verify every expected PTS and sample count, confirm no trailing truncation, and compare representative decoded frames with their original render. Keep decode measurement separate from export measurement. No audio-sync assertion is possible for silent exports.
5. Interrupt jobs during rendering, encoding and fragment finalization through the engine cancellation flag; confirm no final output or abandoned `.partial` names. Separately simulate write errors/destination races and verify preserved existing files. Hard termination/power-loss recovery requires a future journal/resume design and is not implied by cooperative cancellation.
6. Publish raw measurement files and a concise result with pass/fail criteria. A sustained unexplained RSS increase, rising queue counters, timestamp mismatch, incomplete decode, leaked staging output or false success status fails the run. A measured working-set plateau plus all-frame decode/timestamp checks is evidence for that exact configuration, not proof for every scene/resolution/backend.

Scoped checks: `./cargo test -p rve-media` and `./cargo clippy -p rve-media --all-targets -- -D warnings`. These tests inspect actual short encoded MP4 sample tables and cancellation paths, but independent full-video decode and sustained RSS sampling remain separate acceptance gates.
