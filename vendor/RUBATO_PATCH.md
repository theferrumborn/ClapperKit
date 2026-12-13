# rubato 5.0.1: Rust no-op cache prefetch on AArch64

Date: 2026-10-30. This is a narrowly scoped source policy patch, not a native-code or assembly exception.

## Published source and rights

The unmodified published [rubato 5.0.1](https://crates.io/crates/rubato/5.0.1) archive is retained as `rubato/upstream-rubato-5.0.1.crate`. SHA256 `cc1e951b9f5432ec1422f4dcfa5733fc501265902612edf5ef8bd8ecdd960930` matches the inspected official registry version record. That record is preserved in `rubato/UPSTREAM.json`; `rubato/UPSTREAM.sha256` supports local rechecking. The published `.cargo_vcs_info.json` pins upstream commit `eb9190855133fd40d54b17f8d17065ef98ab4db0`.

The source is MIT OR Apache-2.0. Both license files, LICENSE.txt, original copyright notices, published manifests and original archive remain intact. `Cargo.lock.upstream` preserves the published development lockfile; the isolated development-test lockfile may differ from both it and the engine lockfile. A `[workspace]` declaration was added to the normalized vendored manifest only to run upstream tests independently. Dependency declarations are unchanged.

## Exact runtime change

The [published NEON interpolator](https://github.com/HEnquist/rubato/blob/eb9190855133fd40d54b17f8d17065ef98ab4db0/src/sinc_interpolator/sinc_interpolator_neon.rs) overrides `prefetch_sinc` with a handwritten AArch64 `prfm pldl1keep` inline-assembly instruction. The module is compiled for AArch64, without an off-feature for that instruction. The [existing trait](https://github.com/HEnquist/rubato/blob/eb9190855133fd40d54b17f8d17065ef98ab4db0/src/sinc_interpolator/mod.rs) already provides an empty Rust default for the same cache hint.

The patch removes **only that production override** and adds a `//` policy comment. NEON now inherits the existing trait no-op. Rust NEON dot-product/combined-sinc intrinsics, resampler arithmetic, sinc tables, FFT logic and x86 Rust intrinsics are unchanged. Prefetch is a cache hint, so removing it does not intentionally change numerical results; its performance impact is unmeasured. A focused test addition checks valid/out-of-range hints leave deterministic f32/f64 NEON outputs unchanged.

The complete source diff, including the test-only addition, is `rubato/rve-no-asm-prefetch.patch`. The engine root changes only its `[patch.crates-io] rubato = { path = "vendor/rubato" }` entry. `rve-audio` selects exact rubato 5.0.1 with defaults off and `fft_resampler` enabled. This patch does not select the application's resampling/mixing API or authorize additional native dependencies.

## Executed checks

```sh
cargo test --manifest-path vendor/rubato/Cargo.toml --lib \
  --no-default-features \
  --config 'patch.crates-io.half.path="./vendor/half"' sinc_interpolator
cargo test --manifest-path vendor/rubato/Cargo.toml --lib \
  --no-default-features --features fft_resampler \
  --config 'patch.crates-io.half.path="./vendor/half"' sinc_interpolator
```

Both configurations actually passed **five** focused tests on Apple ARM64: upstream scalar f32/f64 comparisons, upstream NEON f32/f64 comparisons, and the new trait-no-op regression. Raw compiler/test stdout/stderr is retained in `rubato/validation-engine-policy-no-default.log` and `rubato/validation-fft.log`. The explicit half override applies the engine's already documented half policy to the benchmark-serialization dependencies of this standalone test workspace; dependency-workspace patches are otherwise not inherited from the engine root. The standalone upstream lock selected realfft 3.5.0; the actual engine audio graph selected realfft 3.5.1. These focused tests establish interpolation behavior, not complete streaming-resampler correctness, hour-scale audio sync or performance.

## Active dependency inspection and limits

`rubato/ENGINE_AUDIO_GRAPH.txt` captures the actual engine `rve-audio` normal/build graph for `aarch64-apple-darwin`, with repeated host/target feature contexts retained. It selects 40 distinct name/version pairs at this snapshot. `ENGINE_PACKAGES.json` records versions/licenses/build scripts; `ENGINE_METADATA.json` preserves the associated locked package metadata.

The resampling additions select rubato 5.0.1 (MIT/Apache), realfft 3.5.1 (MIT), RustFFT 6.4.1 (MIT/Apache), audioadapter 5.0.0 and buffers/sample 5.2.0 (MIT/Apache), audio-codec-algorithms 0.8.1 (0BSD OR Apache), windowfunctions 0.1.1 (MIT) and visibility 0.1.1 (Zlib OR MIT OR Apache). These packages have no custom build scripts in this captured graph. RustFFT's NEON/SSE/AVX features use Rust intrinsics. audio-codec-algorithms supplies Rust sample-codec helpers; its name does not indicate a native codec wrapper.

The patched rubato and selected DSP sources produced no remaining inline-assembly/native-link/subprocess tripwires. Broader audio-graph source matches are preserved in `ENGINE_SOURCE_TRIPWIRES.txt` and classified rather than hidden: libm architecture assembly is excluded by `force-soft-floats` in **both** active host/target occurrences; autocfg invokes Rust compiler probes during building; several C-ABI strings are documentation or a Rust function declaration. The preexisting serde_json dependency zmij 1.0.23 contains active AArch64 `asm!` compiler/register barriers whose templates contain only comments. These are classified as compiler-control Rust implementation: no handwritten computational instruction or native media implementation is introduced, and no new native exception is granted. They remain inline-assembly syntax, so this is explicitly **not** a zero-asm-syntax claim. Their exact sites remain visible in the evidence; the numerically sensitive formatter is not modified merely to remove comment barriers.

This is not a blanket claim that all transitive code, architectures, dev-test packages or OS/compiler implementations are native-free. Existing engine policy and future dependency updates require their own review. No additional license waiver or native implementation exception was added here. Rebuild and run application audio/streaming tests against the final engine lockfile before declaring those higher-level capabilities complete.
