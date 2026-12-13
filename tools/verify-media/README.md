# Independent AV1 decode verification

This Rust-only development executable reads an existing local AV1 video through macOS AVFoundation, CoreMedia and CoreVideo. It never renders, encodes, launches an external process or uses FFmpeg. macOS system media APIs are an expressly permitted OS-service boundary in the project brief; they are not part of the production export pipeline.

```sh
cargo build --locked --release -p rve-verify-media
rve-verify-media artifacts/demo-1080p60.mp4 \
  --expected-frames 600 --width 1920 --height 1080 \
  --fps-num 60 --fps-den 1 > artifacts/demo-1080p60.decode.json
```

The verifier requires exactly one video track with an encoded `av01` fourcc, requests uncompressed BGRA, and reads every decoded frame until AVAssetReader reports **Completed**. It rejects early decoder failure, invalid timestamps, nonincreasing presentation times, dimension changes, all-black output and unexpectedly static multiframe output. Optional expected count/dimensions/FPS arguments turn those expectations into failing checks. `--allow-static` accepts an intentionally unchanged multiframe picture while retaining the nonblack check. No arguments prompts are issued.

PTS comparison uses checked integer cross-products. When FPS is supplied, every frame's PTS must equal `frame × fps_den / fps_num`, beginning at zero. JSON records encoded codec, decoded dimensions, count, first/last PTS values and timescales, a BLAKE3 digest of all visible decoded pixel bytes, and first/last three frame summaries with individual digests, Rec.709-weighted code-value luma statistics and center BGRA samples. Row padding is excluded. Summary memory does not grow with duration; per-frame autorelease pools avoid retaining every decoder sample.

Optional `--sample-frame N` may be repeated to retain requested decoded summaries. `--sample-stride N` retains every Nth summary; N must be positive. The existing first/last three defaults remain included, selected frames are deduplicated and sorted, and the final union is capped at **1024 summaries**. An absent requested frame or exceeded cap fails explicitly. Every video frame still undergoes decoding, timestamp checks and pixel hashing. For a300-frame sync fixture, `--sample-stride 1` records every decoded center with bounded report memory; a long video should use a sufficiently large stride or a few explicit indices. The default hour-scale path still retains only six summaries.

Explicit decoded pixel dumps can support an encoded-versus-raw comparison:

```sh
rve-verify-media ./artifacts/study.mp4 \
  --expected-frames 300 --width 1920 --height 1080 --fps-num 30 \
  --sample-stride 1 --dump-frame 0 --dump-frame 150 --dump-frame 299 \
  --dump-dir ./artifacts/study-decoded-frames
```

`--dump-frame` and an absolute `--dump-dir` must appear together. At most eight distinct frame indices are admitted; duplicates are deduplicated. An index outside the expected or actual decoded frame count fails. The destination directory must be fresh, with an existing parent; directory/file creation is exclusive, and existing files, directories and destination symlinks are rejected. With no dump arguments the verifier creates no output directory/files and omits `dumps` from its report. Summary selection, including `--sample-stride 1`, never implicitly writes pixel files.

Each selected frame produces `frame-NNNNNNNNNNNNNNNNNNNN.rgba8`: tightly packed, top-to-bottom RGBA8 **channel codes**. The only conversion is R=decoded BGRA[2], G=[1], B=[0], A=[3]. Source RGB and alpha bytes are preserved, including hidden RGB and partial alpha. No transfer conversion, filtering, unpremultiplication or general straight-alpha claim is introduced. Dump metadata records dimensions, exact bytes, a BLAKE3 digest of the written RGBA8 bytes, the absolute path, channel contract and alpha minimum/maximum/opaque status. An opaque-alpha result supplies the alpha assumption needed for the intended original AV1 comparisons; it is checked rather than assumed. Existing BGRA summaries and whole-track hashes remain unchanged.

Before the first dump allocation or file creation, actual decoded dimensions admit the whole requested selection: positive dimensions, at most16,777,216 pixels, at most64MiB per frame and256MiB total, with a maximum65,536-byte active row. Expected width/height and subsequent dimension changes also reject before dump writes. Conversion retains one bounded RGBA row and an8KiB buffered writer, excluding decoder stride padding. Every selected frame is flushed and synced before its success metadata is recorded. On writing/validation failure, only a file successfully created by that dump writer is removed; completed earlier dumps and the fresh directory may remain if later decoding/timing verification fails. The tool never recursively cleans output directories.

These files contain OS-decoded pixels for measurement, not rendered source frames. A separate Rust-only development helper may wrap their unchanged codes in PNG for inspection; this verifier adds no image encoder dependency. PNG wrapping must copy the codes without filtering, repainting or image edits. A selected-frame quality comparison still needs matching independent raw renderer frames, explicit metrics and scope; the dump operation itself does not establish codec fidelity.

Reports additionally include `container_duration` from the actual `AVAsset.duration` metadata as `{value,timescale}` or `null` when invalid. This is distinct from individual decoded sample durations: neither missing OS timing field is filled using requested FPS. The separate sync verifier compares real container terminal time to fully decoded WAV duration.

The verifier also reads actual decoded `CMSampleBuffer` durations. Each valid duration must equal `fps_den / fps_num` when FPS is supplied, including a one-frame video where PTS differences cannot prove duration. Valid/invalid duration counts are reported separately. `all_decoded_sample_durations_exact` is `null` if any OS duration is invalid or expected FPS was omitted; requested FPS is never substituted for missing evidence. On this machine, AVFoundation returned invalid decoded durations for all 600 samples in the demo and the single `60000/1001` FPS sample. Both files decoded with exact PTS, but decoded sample-duration exactness remains unproven; their `.duration.verify.json` artifacts record that limitation explicitly.

A separate bounded container-timing diagnostic
checks explicit fragmented-MP4 sample durations and offsets for selected files,
including the singleton. It does not change the decoded-duration fields above or
claim they became available from AVFoundation.

The luma statistics detect empty output; they do **not** measure image quality or establish correct linear-light composition. OS color conversion, decoder versions and pixel rounding may change BGRA hashes across machines. This tool does not verify audio, metadata conformance beyond the inspected fields, visual equivalence to source frames, or playback on every player. Successful independent full decoding is stronger evidence than MP4 box inspection, but these limitations remain.

Unsafe code is confined to this verification-only crate. Retained Objective-C/CF objects stay on one thread, pixel buffers are locked read-only with an RAII unlock guard, dimensions/stride/storage length are checked before raw slices, and output configuration is complete before decoding starts. The erased `AVAssetTrack.formatDescriptions` array is cast only according to Apple's documented CMFormatDescription element contract. Synchronous track loading remains supported but deprecated; replacing it with async loading is follow-up tooling work. Other targets return an explicit unsupported error.

Primary API references: [AVAssetReader binding](https://docs.rs/objc2-av-foundation/0.3.2/objc2_av_foundation/struct.AVAssetReader.html), [AVAssetReaderTrackOutput binding](https://docs.rs/objc2-av-foundation/0.3.2/objc2_av_foundation/struct.AVAssetReaderTrackOutput.html), [Apple sample-buffer ordering/EOF contract](https://developer.apple.com/documentation/avfoundation/avassetreaderoutput/copynextsamplebuffer%28%29?language=objc), [CoreVideo pixel buffer access](https://docs.rs/objc2-core-video/0.3.2/objc2_core_video/fn.CVPixelBufferGetBaseAddress.html).

## Streaming center-flash schedule

For independently authored all-black/white flash diagnostics, repeat
`--flash-frame N` for each expected white frame and provide `--expected-frames`
and `--fps-num` (plus `--fps-den` when needed). At most 128 distinct flash frames
are accepted. Every decoded BGRA center is checked as it streams: alpha must be
at least 240, flash RGB channels at least 240, and every other center channel at
most 16. Missing, extra or out-of-order centers fail. The optional
`center_schedule` report records count, thresholds and frame numbers without
retaining a duration-sized center array. It is omitted entirely when the option
is unused, preserving the default report. This validates center pixels only,
not full-frame content or perceived quality.

## Bind decoding to captured input bytes

Legacy calls retain their existing behavior and now report
`input_identity_scope:"legacy-unbound-path"`. Their decoded-pixel hash identifies
decoder output; it does not identify the encoded input bytes.

For a bounded capture, supply an absolute **fresh** directory and a positive byte
budget together. The tool creates the directory itself; do not create it first:

```sh
rve-verify-media artifacts/sync-study.mp4 \
  --expected-frames 300 --width 320 --height 180 --fps-num 30000 --fps-den 1001 \
  --sample-stride 1 --input-snapshot-dir "$PWD/.tmp/sync-input-capture" \
  --max-input-bytes 1073741824 > artifacts/sync-study.video.verify.json
```

The source must be a regular file without a final-component symlink. Capture
uses fixed 64 KiB reads, hashes precisely the copied bytes, checks the source's
opened/path identity and enforces the input byte budget. AVFoundation reads the
capture while its owner guard remains live. The copy is checked again after
decoding and removed on ordinary success or error. The report's `input_snapshot`
contains `mode:"private-snapshot-v1"`, `bytes` and `blake3`; `input` continues to
name the original canonical path. The encoded input budget does not bound native
decoder memory or execution time. Unix captures use a 0700 directory and initially
0600 file, then mark the payload read-only. Private staging does not protect
against a process with the same privileges modifying and restoring it. Abrupt
process termination can leave the fresh directory behind; this mode does not
sweep or recover orphan captures. Cleanup removes only its owned payload and
empty directory, never recursively deletes unrelated contents. Allow filesystem
overhead and sufficient free space beyond the selected payload budget.

The private payload uses a fixed `input` basename and preserves only a final
1–16-byte ASCII alphanumeric source extension, lowercased (for example `.MP4`
becomes `input.mp4`). This is a decoder compatibility hint, not a file-format or
codec validation. The source basename is never copied. Empty, missing, overly
long, non-ASCII, non-UTF-8 or punctuation-containing suffixes use `input.media`;
AVFoundation can reject an otherwise recognizable file under that fallback.
An arbitrary admitted suffix is not a supported-format claim. A retained
same-byte experiment found this host decoded a 24-frame MP4 under `.mp4` but
reported no video track under `.media`; this observation does not prove general
container support. Encoded input identity remains based on bytes, not suffixes.

Native decoding remains macOS-only. On non-Unix targets the shared helper lacks
Unix no-follow/nonblocking open flags and device/inode identity checks; it does
not offer equivalent protection against racing path substitution. Non-Unix
checks must not be described as providing the Unix snapshot-admission guarantee.
