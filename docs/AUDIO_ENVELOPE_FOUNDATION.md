# Sample-domain envelope foundation

The audio crate can stream contiguous PCM blocks into a bounded fixed-record
envelope and query it by rational sample position or rational video frame time.
Scene16 can use the mixed root-audio envelope to replace one layer transform
property. Capability publication and the full Master acceptance remain open.
Opening a project captures and validates its audio input bytes but defers envelope
analysis until preview or an admitted render job needs it.

Each window starts at an integer multiple of `window_samples`. RMS is computed
across all sample frames and channels in the window; peak is the greatest
absolute channel sample. The final partial window uses its actual frame count.
The writer processes frames in sample order and stores one little-endian f32
per window after a fixed 40-byte versioned header. It checks the format,
duration, continuity, finite samples and a caller-supplied total byte limit.
It poisons itself after a failed push and cannot finish an incomplete stream.
Callers supply an empty output and own atomic publication and cleanup of partial
outputs. The source adapter rejects empty blocks, changed formats and incomplete
or excessive streams; it can consume the existing mixed timeline incrementally.

The reader checks the header, declared count and exact file length. Each query
reads no more than two neighboring values and validates those values as finite
and nonnegative. Values are anchored at window starts; interpolation is linear
between starts, and the final value holds until the exclusive audio duration.
The rational frame conversion uses the root audio clock and does not round to
integer audio samples. It separates the whole-frame calculation from the
fraction before interpolation, preserving nearby positions at large clocks.
Out-of-range or arithmetically unrepresentable positions fail explicitly.

The project capture writes through a bounded buffer inside an owned private
stage, checks per-file, aggregate disk and analysis-frame limits, hashes the
output and captured-audio/mix provenance, and syncs it before making it
available. A shared reader serializes seek-and-read operations and retains the
stage until its last owner drops it. Failed construction removes its own stage;
unknown store files are preserved. The reader assumes the private captured file
remains unchanged and validates values as they are read; it does not rehash the
entire file per query or protect against hostile same-user file mutation. The
optional cooperative cancellation callback is checked while waiting for the store
lock, between bounded source pulls, and before returning the snapshot. A single
filesystem or decoder call may still run until it returns; process interruption
uses the owned-stage recovery path.

Each optional layer `audio_driver` supplies a transform `property`, `measure`
(`rms` or `peak`), `window_samples` from 1 through 3,840,000, `gain`, `bias`,
`min` and `max`. Numeric driver parameters are finite and within the scene's
coordinate limit; opacity bounds also stay within zero through one.
The sampled amplitude is multiplied by gain, bias is added, and the result is
clamped to the declared range before replacing the selected property. All drivers
in a scene share one measure/window configuration and require root audio. A
driver conflicts with a keyframe track for the same property; rig-attached,
rig-playback, motion-path and strict-pixel placements reject drivers. Masks have
their existing independent owner clock and do not accept audio drivers.

The provider uses the root shutter sample even inside a reversed or nested
composition. Each exposure subframe reads the envelope once and all its drivers
share that value. The render graph records sampling and placement; the frame-cache
key includes final effective placement rather than the whole audio hash. The
renderer also binds prepared frames to the provider and exact root mix
declaration. Project capture defaults cap envelope payload at 64 MiB, the shared
store at 256 MiB, and analyzed sample frames at 1,382,400,000. The root audio
endpoint is exclusive; positions beyond its floor-rounded endpoint are silent.

A render job creates its identity before preparing the envelope and can cancel
analysis while waiting for the store or between audio blocks. Initial render
admission copies and validates WAV snapshots before the job ID exists; MCP request
cancellation or the cooperative local admission API can stop this scan between
bounded reads. Once a job exists, `cancel_render` controls the durable job.
MCP inspection and preview also honor request cancellation during their own
input scans; preview additionally cancels envelope preparation and checks again
before final PNG publication. Other synchronous project operations retain their
own input scan behavior. An Engine shares an in-process envelope cache across its projects:
up to eight entries and 64 MiB of cache-owned payload, with LRU eviction and a
single cancellable build gate for misses. Active project snapshots can outlive
eviction and remain subject to the separate store budget. Each reuse checks the
entire payload hash; each new analysis rechecks captured input hashes before
publication. Direct Project opens share only when given the same explicit cache.
Cache stages last until their last owner drops; they are not persistent across
processes. Private files are not protected from a same-user actor changing them
during or after verification. Broader performance, persistent reuse, release,
named-client and external human acceptance remain open.
