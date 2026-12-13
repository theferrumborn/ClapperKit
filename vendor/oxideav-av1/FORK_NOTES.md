# oxideav-av1 fork notes

- Upstream: https://github.com/OxideAV/oxideav-av1
- Version: 0.1.21 (MIT), description: "Pure-Rust AV1 codec — orphan-rebuild
  scaffold pending clean-room re-implementation."
- Baseline inspected revision: `b3c95abe071037bb8ecf06dfc6ec17f1424a380d`
  (2026-10-25), copied from `.tmp/clip-research-oxideav-av1`.
- Adopted fork: `.tmp/clip-av1-obu-budget-1204`, which carries the cumulative
  isolated budget patches from the clip research line: per-temporal-unit frame
  header and OBU-count caps, per-frame tile cap, and the supporting encoder
  fixture helper. Changed files versus the baseline: `src/decoder/frame_driver.rs`,
  `src/encoder/tile_group_obu.rs`, `src/lib.rs`, `src/registry.rs`.
  Evidence: `research/evidence/clip-av1-tile-budget-v1/README.md`,
  `research/evidence/clip-av1-unit-frame-budget-v1/README.md` and
  `research/evidence/clip-av1-obu-budget-1204/README.md`.
- No build script, native source, assembly, FFI or C dependency is present. The
  only runtime dependency is `oxideav-core`.
- Functional scope observed in the isolated probes: the committed engine AV1
  exports decode to matching Y/U/V plane hashes and PTS against libdav1d
  references for the retained short fixtures. General AV1 coverage, malformed
  input safety, total heap bounds and performance are not established.
- `src/registry.rs` additionally gains a small bounded-constructor patch
  (`DecoderLimits`/`make_decoder_bounded`) so the production adapter can set
  picture-size, thread, frame-header, tile and OBU limits on one session.
- The optional `ReferenceFrameMemoryBudget` hook reserves logical bytes for
  retained `u16` reference planes before they are created. A lease follows
  the shared slot payload until its last owner drops. The bounded registry
  constructor installs the hook before reading configuration OBUs. Frames that
  refresh no reference slot no longer build an unused reference-plane copy.
  This does not bound decoder work, output/queued frames, CDF/motion state,
  scratch, metadata, allocator capacity overhead, or the full process heap.
  The hook has not been runtime-tested as part of this change.
- The registry propagates refused reference-plane reservations as the shared
  typed core error. End-of-stream flush joins all hidden frame workers and
  retains any first decode failure until an explicit reference reset; queued
  visible frames remain available. No runtime verification is claimed.
