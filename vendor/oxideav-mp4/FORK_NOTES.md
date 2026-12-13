# oxideav-mp4 fork notes

- Upstream: https://github.com/OxideAV/oxideav-mp4
- Version: 0.0.10 (MIT)
- Baseline inspected revision: `8d8176aa2ea2664d68d5a85f959ef73f8b5fdbf0`
  (2026-10-25), copied from `.tmp/clip-research-oxideav-mp4`.
- Adopted fork: `.tmp/clip-linear-index-1129`; one source file differs from the
  baseline (`src/demux.rs`) and carries the cumulative bounded-demux and
  metadata-budget patches: caller-supplied input, top-level metadata, sample
  count and packet-byte limits; iloc item/extent/byte budgets; CSGP requested
  storage and option-work budgets; corrected chunk-offset/sample-index
  arithmetic. Evidence: `research/evidence/clip-mp4-bounded-v1/README.md`,
  `research/evidence/clip-mp4-offset-v2/README.md`,
  `research/evidence/clip-mp4-iloc-budget-v4/README.md`,
  `research/evidence/clip-csgp-option-budget-1126/README.md`,
  `research/evidence/clip-linear-index-1129/README.md` and
  `research/evidence/clip-av1-obu-budget-1204/README.md`.
- No build script, native source, assembly or FFI is present. Runtime
  dependencies are `oxideav-core` and the pure-Rust AES/CBC/CTR crates used by
  the CENC cipher driver.
- These limits remain caller-owned budgets; they do not bound every parser or
  decoder allocation, nested metadata or total process memory, and the fork is
  not a production untrusted-input safety proof.
- The track-duration summary and next-packet size peek avoid materializing a
  second sample index and allow callers to reserve packet storage in advance.
  Nested `moov` / `trak` / `mdia` / `minf` / `stbl` box bodies are borrowed
  from their checked parent buffer instead of copied. Parsed tables, other
  metadata paths and decoder allocations still require separate admission.
