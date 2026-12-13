# oxideav-core fork notes

- Upstream: https://github.com/OxideAV/oxideav-core
- Version: 0.1.42 (MIT)
- Baseline inspected revision: `c1d9313fb4a16901f6793b2410cc824563446221`
  (2026-10-26), copied from `.tmp/clip-research-oxideav-core`.
- Adopted fork: `.tmp/clip-csgp-work-core-1127`; one source file differs from
  the baseline (`src/options.rs`) and adds the bounded CSGP option-comparison
  work budget used by the pinned MP4 demuxer fork. Provenance and tests:
  `research/evidence/clip-csgp-work-budget-1127/README.md`,
  `research/evidence/clip-csgp-work-vfr-1128/README.md` and
  `research/evidence/clip-av1-obu-budget-1204/README.md`.
- No build script, native source, assembly, FFI or codec implementation is
  present. The crate is pure Rust, and its only dependencies are `thiserror`,
  `serde_json` and `bytemuck`.
- This is an experimental pinned fork for the optional video-clip decode
  feature. It is not a claim of adversarial-input safety, total memory bounds
  or general codec support.
- `src/error.rs` adds `ReferenceFrameMemoryExhausted` so a codec can report a
  refused shared reference-frame reservation without string matching. It is
  also classified by `is_resource_exhausted`; callers still need a specific
  recovery action and must not blindly retry arbitrary resource errors.
