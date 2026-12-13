# Vendored dependency changes

## muxide 0.5.0

Source: the published [muxide 0.5.0 crate](https://crates.io/crates/muxide/0.5.0), downloaded 2026-10-30. Original archive and crates.io version/checksum metadata are retained in `research/evidence/media-crates/muxide.tar.gz` and `research/evidence/media-crate-muxide.json`. The original package manifest is retained as `vendor/muxide/Cargo.toml.orig`. Both upstream MIT and Apache-2.0 license texts are retained.

Vendored files are the complete library/CLI source, manifests, README and licenses. Upstream examples, test fixtures, integration tests, external-language bindings and development scripts are not shipped; normalized manifest declarations for those omitted targets were removed. This packaging change does not alter library dependency versions/features. The engine depends on this package with default features disabled and never invokes its CLI.

Source patch: [rve-cfr-duration.patch](muxide/rve-cfr-duration.patch). Added an opt-in `FragmentedMuxer::set_cfr_sample_duration(NonZeroU32)` that supplies the singleton video sample duration in media ticks. Unconfigured callers retain upstream behavior. This corrects a singleton fragment's implicit 30 FPS duration for 60 FPS and fractional-rate videos. A focused upstream-module unit test checks three successive singleton fragments at 60000/1001 FPS, including each `trun` duration and `tfdt` base time. Engine tests additionally inspect actually encoded 1-, 2- and 3-frame exports with an independent box walker.

No codec, native production dependency, subprocess, optional assembly or license exception was added. Upstream progressive muxing remains unbounded and is not used. The engine enforces a 64 MiB compressed payload budget, 4096 samples maximum per fragment, and checked timestamp/sequence limits before calling the fragmented writer; it validates the encoder's sequence header before generating `av1C`, avoiding upstream's silent default configuration fallback. Upstream dev dependencies are retained for its focused unit test; their build graph is not evidence that the development toolchain is entirely Rust.

Regenerate the patch with `diff -u research/evidence/media-crates/muxide-0.5.0/src/fragmented.rs vendor/muxide/src/fragmented.rs > vendor/muxide/rve-cfr-duration.patch`. A diff exit status of 1 means changes were found. Run focused vendor unit tests with `./dev/cargo-ssd test --manifest-path vendor/muxide/Cargo.toml --lib explicit_cfr_duration` and the engine media tests with `./dev/cargo-ssd test -p rve-media`.

Publication uses a same-directory staging file and an atomic hard link that refuses replacement. Filesystems without hard-link support return an explicit I/O error; no partially copied final file is exposed. Cancelled and failed jobs remove their staging names. Complete MP4 files are silent AV1 fragmented streams; compressed audio, independent segment decoding and arbitrary seeking are not claimed.

## vello_shaders 0.12.0

The local Cargo patch uses the published crate with registry SHA-256
`8af58dc04b4e7b87a9688fa12443a49d5916814fe78fa64d93f5b2d3f3e5bcac`.
Both upstream licenses and shader notices are retained. Only
[the fine raster shader](vello_shaders/shader/fine.wgsl) differs in source.
The analytic path keeps signed whole winding and a 24-bit fractional residue
per lane. Each edge contribution is rounded once before addition. Atomic tile
slot allocation can change segment order, but no longer changes the sum.
The residue is normalized on every segment, keeping high winding counts
independent of fractional precision. Bilinear filtering derives weights in
image coordinates and adds the atlas offset to integer tap locations only.
Recheck repeated cold renders and frame seeks when changing this dependency.
