# Render speed modes

Standard exports select hardware H.264 with a bounded queue and no AV1 fallback.
Use an unused output path and an even-sized canvas. The macOS H.264 writer submits
frames to VideoToolbox. Audio-bearing HEVC also uses VideoToolbox.
Silent HEVC uses AVFoundation.
See [CLI settings](CLI_REFERENCE.md#render-and-deliver).

```sh
dev/render-video -s examples/effects-study/scene.json -o .tmp/study.mp4
```

The wrapper builds the fast-release CLI, disables persistent frame caching and
uses automatic rendering. Add `--fast` to require GPU rendering. The default
quantizer 0 requests the highest bitrate target. Larger values lower that target.
H.264 is lossy. Check decoded output with `rve-verify-media FILE --codec h264`.

## Export part of the timeline

This 60 fps scene exports 1.5 seconds from source frame 30 through 119 at half
scale. The first delivered frame has timestamp zero.

```sh
rve render examples/effects-study/scene.json \
  --range '30..120' --scale 0.5 --output .tmp/effects-excerpt.mp4
```

`30..=119` selects the same frames. Animation, masks, camera and cache lookups
use source frame numbers. Video progress counts delivered frames. The CLI
reports the half-open source interval, actual dimensions, requested scale and
the identities of both the source and the render project. A project snapshot
archives the captured source; replay it with the same range and scale.

With audio the hardware writer mixes the selected source interval into AAC.

Scale accepts values above zero through one. Drafts use the same contain fit
as PNG sequences and round each canvas side to the nearest even size. AV1
requires at least 16 pixels on each side. The re-canvas path rejects managed
scenes, strict pixel canvases, root karaoke or audio drivers, and a previously
wrapped root. These scenes can still use frame selection at their source size.


## Named render profiles

Hardware exports use scale, samples, backend and quantizer. Speed, thread, tile and worker columns below apply only to explicit AV1 in compatibility builds with the av1-export feature.

The optional `--quality` setting chooses a canvas scale, exposure sample count, pure-Rust parallel render/encode configuration and CPU backend. Explicit `--scale`, `--temporal-samples`, `--backend`, `--speed`, `--quantizer`, `--threads`, `--tiles`, `--render-workers`, `--encode-workers` and `--pipeline` flags take precedence. An invocation without a quality or sampling option uses the exposure authored in the source file and the default serial settings (`speed 10`, `quantizer 120`, `threads 2`, `tiles 0`, 1 render worker, 1 encoder context).

| Profile | Scale | Temporal samples | Speed | Quantizer | Threads | Tiles | Render workers | Encode workers | Pipeline | Default backend |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|
| `previs` | 0.25 | 1 | 10 | 140 | 4 | 4 | 4 | 4 | on | CPU |
| `draft` | 0.5 | 2 | 10 | 120 | 4 | 8 | 4 | 4 | on | CPU |
| `final` | 1.0 | 4 | 8 | 100 | 8 | 8 | 4 | 4 | on | CPU |

### Parallel workers, fast local builds, and opt-in `av1-asm`

- `--render-workers N` (`2..=32`) renders CPU frames across `N` independent threads with a bounded lookahead window (`2 * N` frames) and deterministic reordering, producing bit-identical pixels to single-threaded CPU rendering.
- `--encode-workers N` (`2..=16`) encodes contiguous closed-GOP fragments (`--fragment-frames`) across `N` parallel `rav1e` contexts and muxes them in exact frame order into one fragmented MP4.
- `./cargo build --profile fast-release --locked -p rve-cli` compiles an optimized local binary without thin-LTO (`codegen-units = 16`, incremental enabled) for fast iteration.
- `--features av1-asm` enables `rav1e`'s opt-in SIMD assembly kernels (AArch64 NEON via `cc`; x86_64 AVX2 via `nasm-rs`) while leaving the default build assembly-free. Combine with `--features gpu,av1-asm` for Metal rendering plus SIMD AV1 encoding.

```sh
rve render examples/effects-study/scene.json \
  --range '30..90' --quality draft --output .tmp/effects-draft.mp4
```

One sample uses the integer source frame. Two through sixteen samples retain an authored shutter and boundary rule. When enabling blur on a scene without a shutter, the exporter uses a half-frame shutter and clamps at timeline boundaries. Profiles operate on the captured render project and preserve the source file. Export JSON records the chosen profile, backend, actual dimensions, temporal settings and source interval. Replay a source snapshot using the same options. The canvas and AV1 limits above apply to profiles.


An AV1 export check exercised the three named profiles, explicit overrides, and the original authored shutter. Each export covered five frames at 30000/1001 fps and matched the decoded YUV bytes of a separately authored reference. All 50 frame timestamps in the ten files matched the rational clock. The checked canvas sizes were 32×24, 64×48 and 128×96. Previs and final at the same dimensions produced distinct exposures when the sampling count differed. Receipt: `.tmp/scene34/profile-e2e-j802wj7x/report.json`.

## Checking a draft

`rve bench scene.json --frame 5 --runs 3 --scale 0.5 --backend gpu` times one scene frame. Its JSON includes the actual rendered width and height, requested scale, backend and GPU adapter, along with setup and frame timings. A 128×96 source produced 64×48 on CPU and Metal in the release check. Three runs during a concurrent build checked those fields. They do not establish throughput. Recorded dimensions and adapter

`rve measure-clip video.mp4 --cut-threshold 0.35 --palette-colors 2` requires the `clip-decode` build feature. Cut scores compare consecutive sampled luma histograms. A 12-frame AV1 clip at 12 fps changed from black to white at frame 6. The CLI reported that frame at PTS 6 with score 1.0, matching the independent decode. Clip reference and CLI measurement

The palette uses the stream's BT.709 matrix, primaries, transfer and full or limited range. It reconstructs centered 4:2:0 chroma, converts to sRGB and reports the midpoint of each selected 16-code RGB cell with its sampled share. Unspecified chroma siting uses the same centered assumption as clip playback. Ten-bit samples follow the playback path's 8-bit reduction. Unsupported colour descriptions return an error. The release matched independent palette calculations for full- and limited-range coloured gradients, three neutral fixtures and one 10-bit neutral frame. A BT.2020/PQ control returned an error. Gradient, 10-bit and PQ comparisons and neutral comparisons

## GPU coverage batching

After placement, consecutive flat shapes with disjoint projected bounds can share one neutral coverage texture. Equal solid paints share a blend only when layer opacity also matches. Each gradient keeps its own inverse transform and stop table even when two shapes have the same tint. Different paints can share coverage when their padded blend rectangles do not intersect. Each color still blends separately in linear light. A same-color group reads its entire bounding rectangle, so even a different color in the gap between two group members forces a separate raster pass. A snapshot boundary always ends the run.

Eligible rectangles, circles and single-fill vectors retain their individual IDs and animation tracks. The renderer rechecks the current sample each time. Masks, effects, sampling overrides, nearby edges and overlap end a run. Linear, straight sRGB and radial gradients can share coverage across disjoint bounds. A run is bounded to 128 shapes and 16,384 path elements. Scene validation and memory limits still apply before this optimization.

Use a GPU preview with `--no-cache` and inspect `gpu_profile.coverage_passes_saved`. The subset `coverage_color_passes_saved` counts raster passes avoided by sharing coverage across different paints. Do not add the two counters. Compare `gpu_frame_host_ns` over repeated matching frames and time the encoded export separately.

At unit layer opacity, solid paints blend coverage directly into the destination. For gradients and fades, the GPU first writes the covered linear color into a bounded layer region, including transparent texels, then applies layer opacity during composition. This preserves the intermediate rounding of a full draw. Rasterization preserves the device origin and clips the right and bottom edges to keep fractional antialiasing coordinates stable. The blend reads coverage at absolute device coordinates within the projected rectangle clipped on all four sides, with a two-pixel guard. A rectangle entirely outside the canvas after padding skips both passes. `coverage_fused_pixels` counts the rectangular pixel area submitted for direct blending, `coverage_staged_pixels` counts the area staged for fades once per region, and `coverage_skipped_pixels` counts the remaining area of both kinds of runs. The counters exclude rasterization, fallback passes and workgroup padding. They describe submitted regions, not visible ink, elapsed time or VRAM usage.

### Reusing a flat 2D backdrop on the GPU

Keep stable artwork below the animated actors in drawing order. When the active root consists entirely of eligible flat rectangles, circles, vectors and plain text layers, the renderer can retain a leading group of at least four stable shapes in the existing filter scratch buffer. A leading static gradient rectangle whose local width and height equal or exceed the canvas dimensions can start this cache alone. Changes to the GPU gradient geometry, interpolation mode or stop table invalidate its stored pixels. Text ends the group and can draw above it. A same-color run stays together. A change to the background, evaluated placement, opacity, paint or normalized geometry changes the fingerprint. Seeking does not depend on the previous frame number. Only matching artwork is restored, and foreground layers still draw in order. This operates within a live GPU renderer even when the disk frame cache is off.

Temporal sampling, strict pixel output, compact targets, nested compositions and passes that need filter scratch bypass this path. A cold frame still draws the group. In GPU profile counters, `backdrop_stores` counts snapshots, `backdrop_hits` counts restores and `backdrop_layers_reused` sums the layers skipped across restores. A single first-frame preview cannot demonstrate reuse.

### Reusing shaped text during playback

For a highlighted list, put each line on its own text layer. Within the same flat root restrictions, karaoke and text-motion layers can reuse their transparent linear pixels in another idle scratch buffer. This requires the same shaped glyphs, cluster transforms, colors and projected placement. The renderer still applies the current layer opacity and composites over the current background. Text with gradients, masks, effects, backdrop processing or sampling overrides prevents reuse. Canvas text layout does not populate this cache.

Each entry occupies the full width of the covered rows. Writing overlapping rows invalidates the older entry, including text elsewhere on the same scanlines. The renderer keeps at most 128 entries per target. GPU profile counters `text_row_stores` and `text_row_hits` count layer strips saved and reused, respectively. Compare multiple frames within one renderer to observe a hit.

On a root strip hit the GPU reads the saved rows directly as the source layer.
It clips the blend to the intersection of those rows and the changed region.
Motion blur can reuse the same strip across shutter samples when no retained
child needs that scratch buffer. Each sample still uses its own opacity,
destination and exposure weight.

### GPU delivery and reuse

For even-sized H.264 or HEVC on macOS, the native writer can accept a
CoreVideo surface with both planes populated on Metal. Use the GPU backend with
`--no-frame-cache`. The compute pass reads resolved straight sRGB, uses the same
alpha-aware BT.709 table as CPU export and averages chroma over 2×2 cells.
When the adapter supports writable R8 and RG8 storage textures and CoreVideo
grants shader write access to both planes, each invocation writes four luma
samples and one chroma pair directly to the encoder's limited-range NV12
IOSurface. Otherwise the GPU packs NV12 in the idle layer buffer and copies
the two planes to the surface.
For flat draws the producer hands the writer a ticket immediately after
submission. The writer waits for the corresponding GPU work before appending
the surface to the selected native encoder. The renderer retires the oldest submission
before a third can start. Nested and native 3D work still waits on the
producer. Both surface paths avoid host readback and interleave. Both
require synchronization before encoding.
Strict pixel canvases, unavailable surfaces and insufficient scratch or budget
use RGBA delivery. Frame caching requires RGBA for persistence. Encoded segment caching can
reuse NV12 delivery on misses without materializing RGBA.

With the x86-64 H.264 vendor drivers, the portable GPU backend can convert
resolved color to limited-range BT.709 before readback. With even dimensions
and frame caching disabled, the CLI requests `Renderer::submit_yuv420_prepared`.
For `VideoOutput::Yuv420(ticket)`, `ticket.wait()?` returns contiguous Y, U
and V planes in that order. `ticket.wait_shared()?` returns the same complete
payload in an immutable shared buffer for the writer. U and V each contain
one sample per 2×2 cell.
The GPU pads luma rows to multiples of eight bytes and chroma rows to
multiples of four. The reader strips padding before driver submission.
At 1080×1920 a full payload is 3,110,400 bytes. Odd dimensions, strict pixel
canvases, CPU drawing and insufficient GPU scratch return the RGBA variant.
The native Apple encoder uses its own NV12 path.

Consecutive planar requests can reuse the previous YUV bytes when the root
retains its sRGB texture and paints only through bounded coverage. The
converter expands changed bounds to whole 8×2 pixel blocks so each write
owns complete chroma samples and complete packed words. The GPU packs
only the updated rectangle for readback. The reader applies its three
planes to the preceding host frame, copying the host frame if another
consumer still holds it. A repeated frame shares the previous buffer and
skips conversion and mapping. Full conversion uses a separate shader
entry point without a region uniform. Switching delivery formats, changing dithering,
replacing the target or losing draw history forces a full conversion.
The writer always receives a complete frame, including repeated frames.

`Renderer::submit_video_prepared` on macOS GPU builds returns `VideoOutput`.
Use `let pixel = surface.into_pixel()?;` on the writer thread for the native
variant. This call returns a GPU error if waiting for the surface fails.
Dropping the ticket leaves the GPU resources retained until completion.
Keep the delivery queue bounded since finished tickets also own surfaces.
For ordered video, start with `Renderer::submit_video_prepared`. After a
native result, `Renderer::submit_video_continuation` can return `None` for a
single-sample flat draw with an unchanged resolved image. In that case append
the last immutable native pixel buffer again at the new presentation time.
Resolve every new surface before its first append. Only the writer retains
the previous pixel buffer. The renderer never returns a shared mutable ticket.
Restart with an independent submission after a dropped ticket, error, fallback,
intervening render or change of stream. The CLI follows this sequence when
native GPU delivery is active with the disk frame cache disabled.
For the RGBA variant, resolve the ticket with `FrameTicket::wait()`. For portable RGBA,
`Renderer::submit_prepared` returns a ticket directly. Submission validates
renderer ownership just like `render_prepared`. A deferred map can report an
error at wait time. Keep the writer queue bounded. The first readback creates
one staging buffer. A subsequent flat draw can use a second slot when the
payload fits in 32 MiB and the admitted memory budget. Both slots use the
selected layout, including row padding. Changing size drains outstanding
reads before reuse. Native encoder surfaces and child targets need no
readback allocation. Admission still reserves capacity for RGBA fallback.
Nested targets and native 3D uploads drain synchronously. CPU tickets are ready.

The flat compositor keeps the last root accumulator for at most 1,024 layers
of eligible rectangles, circles, single-fill vectors and text. It groups old
and new ink bounds into at most two regions and repaints intersecting layers
in painter order. Two disjoint regions share a vertically packed dispatch
when its area is less than half their bounding rectangle and no foreground
layer intersects both. Otherwise one rectangle covers both regions.
Opaque axis-aligned rectangles can hide earlier ink inside their guarded
interiors. The host uses prepared bounds to skip unnecessary GPU commands.
Plain, canvas and shaped text can participate when they have no gradient,
mask, filter, backdrop or sampling override. The renderer tracks transformed
glyph bounds and the prepared layout or glyph pixels, including resolved cue
colours and cluster motion. When a changed region crosses a label, the source
can still be painted in full or restored from saved rows. The final text blend
only writes to the restored region. Text outside that region skips painting.
With effect fusion enabled, otherwise eligible shapes at any valid layer opacity
can retain a single Gaussian blur or glow with positive sigma. Both old and
new bounds include the kernel radius and a two-pixel guard. Changes to sigma,
glow colour or intensity invalidate the affected pixels. Only unfiltered solid rectangles with fully opaque paint and unit layer opacity
can hide earlier layers. The final blend is clipped to the changed region
so stationary translucent artwork cannot accumulate outside it.
Masks, other filter chains and unsupported paints use full drawing. During motion
blur, only adjacent samples share these pixels. The final average invalidates
the retained sample. Sample count, order and shutter weights stay unchanged.

Within one exposure, adjacent samples of the same immutable artwork can
share a draw. The GPU still adds every contribution in order. Matching layer
order and placement are required throughout the composition tree. For shaped
text and canvas labels the prepared layout, cluster positions and resolved
cue colours must also match. A cue boundary splits a run even when the layer
is stationary. Fixed gradients and one positive-radius Gaussian blur or glow
can participate. Masks and independently timed effects keep separate draws.

On eligible single-sample frames the resolved sRGB texture also persists.
The final conversion covers the same changed regions and uses absolute
pixel coordinates for Bayer dithering. Empty damage skips conversion.
Planar video readback uses one enclosing rectangle for both regions.
Changing dither mode, rebuilding the target or combining shutter samples
requires full conversion. Video writers still receive complete frames.

Full drawing can still combine GPU passes. Ordinary masks apply coverage
while painting the mask and blend into the accumulator when layer opacity
is one and no backdrop is needed. Fractional layer opacity retains the
masked value before the final multiplication to preserve rounding.
Brush and glyph-field masks first store coverage. Glass takes
its backdrop snapshot after masking so it can reuse the same scratch buffer.
Gaussian blur writes the vertical result directly to the layer. Glow combines
the vertical alpha result with the original centre pixel in the same pass.
For a rectangle, circle or vector with a single blur or glow, the renderer
can restrict filtering and composition to the transformed path bounds plus
the Gaussian kernel radius and a two-pixel coverage guard. The horizontal
pass covers an additional kernel radius above and below this window for
vertical sampling. Source painting still uses the full layer. Masks, glass,
custom sampling, pixel canvases and effect chains use full-frame filtering.

### Motion blur in nested flat artwork

For an animated page with fading labels, keep the page at a fixed canvas size
and put the camera move on its parent. Across exposures the renderer can
reuse a single child target when all root layers are unfiltered compositions
of equal-sized flat children. The target stays in the live memory budget
until eviction or an incompatible frame. Glyph addresses expire at the frame
boundary. Nested filters, masks, mixed sizes, strict pixels and deeper
nesting use the independent target path.

For a flat page translated at unit scale, the compositor dispatches the
intersection of the projected page and the viewport with a one-pixel guard.
It keeps the original sampling coordinates. Strict raster maps, scaling and
rotation use the full destination. If a page starts with flat shapes followed
by text, its idle second scratch buffer can retain the background and shapes.
The reuse key includes sampled contour coordinates so an animated morph can
reuse a held pose without treating a changed pose as identical.

The compositor can pair two overlapping flat pages in painter order. It samples
the foreground into the existing root layer, including the transformed edge
coverage. At alpha exactly one the GPU skips sampling the page behind that
pixel. At fractional alpha the lower blend is stored before the upper blend,
preserving the f32 rounding boundary. Both page sources are still rendered or
retrieved from the exposure cache. `visibility_pairs` counts eligible pairs.

This path requires equal-sized child pages no larger than the root in pixel
count, ordinary linear sampling, no gradient tint and unit foreground opacity.
For pure translations it requires at least one eighth of the viewport in
overlap. Rotations and scaling use the actual filtered alpha. Independent
effects, masks and strict sampling retain the separate drawing path.

Ordinary translated text on those pages caches neutral glyph coverage by
glyph run and translation for the duration of the prepared frame. Animated
opacity and color are evaluated at every sample. Overlapping writes evict the
older strip. Rotation, scaling and shaped text use the normal text renderer.
The counters in `gpu_profile` describe work rather than physical memory bandwidth.

- `child_pool_hits` counts child target allocations avoided.
- `clipped_child_pixels` counts destination pixels excluded from child blends.
- `text_row_hits` includes reused neutral coverage strips.
- `text_pixels_skipped` counts pixels outside the dispatched text rows.
- `fused_child_pixels` counts parent pixels that skip the intermediate layer
  write and read. Each RGBA32F pair represents 32 logical bytes.

To compare renderer output independently of compression, run
`cargo run --profile fast-release -p rve-cli --example pipeline_probe -- profile SCENE START END`.
The interval is half-open. Compare both the range and per-frame RGBA BLAKE3
digests. Set `RVE_PROBE_DUMP` to a fresh, existing directory for optional
uncompressed byte dumps. Each file uses four bytes per pixel in row-major order.

## Independent Rust checks

Run `cargo run --profile fast-release -p rve-media-oracle -- FILE.mp4`
to decode a direct H.264 MP4 or a fragmented AV1 compatibility file in Rust.
The checker targets local regression fixtures with a single video track,
up to 512 MiB input and 2 GB RGB. It retains decoded frames in memory.
It does not handle reordered H.264, arbitrary MP4 edits or general-purpose
media conversion. Use the platform verifier for other supported formats.

Supply `--i420 reference.yuv` for 8-bit planar PSNR and SSIM, or
`--pcm reference.f32` for interleaved little-endian PCM SNR. The dedicated
`--sync-fixture reference.f32` mode also checks the five white flashes
at (344,344) against first-channel chirps. It requires zero sample lag.
Use `dev/check-legacy-media` for the opt-in transition and motion tests.
The four image regression launchers accept `--rve PATH` and require a CLI
built with `--features av1-export,gif-decode,clip-decode` for their full
video paths. Each run writes to a fresh subdirectory under `.tmp`.

## MP4 audio

The CLI mixes the requested frame interval on the original sample clock.
A Rust AAC-LC worker encodes mono or stereo concurrently with picture
submission. Target bitrate is capped at 256 kbit/s and at five bits per
sample per channel. Standard AAC rates from 8 through 48 kHz retain
their clock. Other rates are resampled to 48 kHz. The MP4 edit list skips
encoder priming and the final sample duration excludes padding. An encoded
video cache hit still mixes and encodes the current soundtrack.
The muxer rejects a clock mismatch above two sample frames. No temporary
WAV or external encoder executable is required.

ProRes 4444 uses a MOV container with PCM16 audio. WebM carries VP9 with
a separate alpha payload and 48 kHz Opus. Animated GIF uses per-frame
palettes, binary transparency and centisecond delays without audio.

## Independent H.264 segments

For repeated edits, use an even-sized project. Give each export a new
path. The following commands share the project's encoded cache.

```sh
RVE_H264_MODE=segments RVE_H264_SESSIONS=2 RVE_H264_SEGMENT_FRAMES=30 rve render examples/effects-study/scene.json --backend gpu --video-codec h264-hw --output first.mp4
RVE_H264_MODE=segments RVE_H264_SESSIONS=2 RVE_H264_SEGMENT_FRAMES=30 rve render examples/effects-study/scene.json --backend gpu --video-codec h264-hw --output revision.mp4
```

The first segment starts at the requested range origin. Segment length is
1–240 frames, defaulting to two seconds rounded up and capped at 240.
`RVE_H264_SESSIONS` accepts 1 (default) or 2 in segment mode, 1 in direct
mode. Each session starts at an IDR. The producer submits in order, permitting
the preceding session to drain concurrently. The muxer checks configuration,
sample count and packet boundaries before non-clobbering publication.
Keep the same settings and range origin when comparing revisions.
A timing shift or shared asset change can invalidate several segments.

The renderer evaluates the visual keys for all frames before submitting
misses. A hit skips rasterization and compression. The cache under
`.rve/avc-v1` binds the frame keys, renderer, hardware identity, driver
selection, color path, geometry, rate and quantizer to a BLAKE3 digest.
It accepts up to 512 MiB of entries without automatic eviction. Corrupt
entries miss and are not overwritten. Each independent segment is limited
to 128 MiB in memory. Shorten segments if this limit is reached.
`--no-frame-cache` disables both encoded and raw frame persistence.

Continuous silent H.264 uses the standard bitrate mapping. Apple H.264
with audio and independent Apple segments use a quality request of
`0.99 - min(quantizer,255)/2000` to avoid repeatedly warming up bitrate
control. This can increase size. Compare decoded output against a clean
encode with the same segment settings. Independent GOP boundaries can
change decoded pixels relative to a continuous export.
The Apple writer removes only a known isolated private session SEI.
The muxer writes one constant-rate track, requires ordered AVC samples and
limits tracks to 2,000,000 samples within the CLI duration limit.

For x86-64 Linux or Windows, the optional `vendor-h264` feature uses Rust
bindings for NVENC, AMF and oneVPL. Building oneVPL types requires libclang.
The vendor runtime and compatible hardware must be installed. Choose
`RVE_H264_MODE=direct` or `segments` and set `RVE_H264_DRIVER` to
`nvenc`, `amf` or `qsv`. The portable GPU output is planar BT.709.
These workers interleave chroma into host NV12 before hardware submission.
They require one ordered picture per access unit and matching SPS/PPS.
Audio, odd dimensions, transitions and HEVC remain on their existing paths.
