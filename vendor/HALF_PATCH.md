# half 2.7.1: AArch64 portable Rust policy patch

Upstream: [half-rs v2.7.1](https://github.com/VoidStarKat/half-rs/tree/v2.7.1), published [half 2.7.1](https://crates.io/crates/half/2.7.1). The source was copied from the project's SSD Cargo registry, not a mutable Git branch. `.cargo_vcs_info.json` identifies commit `8cc891f3e4aad956eca7fa79b1f42f87ecd141ae`. The unmodified published archive is retained as `vendor/half/upstream-half-2.7.1.crate`; its SHA-256 is `6ea2d84b969582b4b1864a92dc5d27cd2b77b622a8d79306834f1be5ba20d84b`, matching the registry checksum originally recorded in the engine lockfile. `vendor/half/UPSTREAM.sha256` permits rechecking the archive. Both MIT and Apache-2.0 license files, `.reuse` copyright metadata, original manifests and source copyright notices are retained.

## Why the patch is necessary

The official [architecture dispatcher](https://github.com/VoidStarKat/half-rs/blob/v2.7.1/src/binary16/arch.rs) selects AArch64 FP16 implementations through either compile-time `target_feature="fp16"` or runtime CPU detection. Disabling default features does not disable the compile-time path. The [AArch64 module](https://github.com/VoidStarKat/half-rs/blob/v2.7.1/src/binary16/arch/aarch64.rs) contains twelve handwritten inline-assembly blocks for conversion and arithmetic. Apple Silicon's FP16 target feature makes these relevant to the actual build. `use-intrinsics` is a deprecated feature and supplies no force-software switch.

The root `[patch.crates-io]` entry routes **both target dependencies and host shader-build dependencies** resolving half 2.7.1 to this vendored package. Its dependencies and features, including optional `num-traits` with `libm`, remain unchanged. Root feature unification that forces libm's portable implementation is preserved; this patch does not replace or bypass that independent policy.

## Source changes

The complete source diff is [half/rve-portable-aarch64.patch](half/rve-portable-aarch64.patch):

1. The upstream AArch64 assembly module is retained for provenance but excluded from compilation with `#[cfg(any())]`. It is not merely unused behind a runtime branch.
2. The first branch in **both** `convert_fn!` and `math_fn!` selects the existing portable Rust fallback on every AArch64 build. This covers scalar, vector/slice conversion, arithmetic, sums and products, with or without `std` and with explicit FP16 target features. Discarded macro branches cannot resolve or invoke the excluded module.
3. A focused test uncovered an upstream fallback rounding defect: `f64_to_f16_fallback` discarded the low 32 significand bits without preserving sticky information. For `1 + 2^-11 + 2^-40`, that erased the distinction between a tie and a value above the tie, incorrectly rounding to `0x3c00` instead of `0x3c01`. The minimal fix retains discarded nonzero bits in the least significant retained bit before the existing ties-to-even calculation. Tests cover this normal boundary, underflow midpoint and subnormal-to-normal boundary, including sliced conversion. No new conversion algorithm or native code was introduced.

The scan of all upstream `src/` found handwritten assembly only in this excluded AArch64 module. x86/x86_64 F16C and optional nightly LoongArch use Rust `core::arch` intrinsics and remain unchanged. Other targets continue to use upstream fallback behavior. This is evidence about half's source, not an audit of every other dependency or the Rust compiler/OS/driver implementations. The compiler can generate native machine instructions from Rust; that differs from embedding handwritten assembly.

Packaging adds an isolated `[workspace]` to the normalized vendored manifest so its upstream unit tests can be run directly, and explicitly declares the new `rve_portable` integration test because the published manifest disables test auto-discovery. The engine's root manifest change is only the half patch entry. The upstream Cargo lockfile is retained for reproducing its development tests; its benchmark/dev graph is distinct from the engine's production lockfile and can include other crate versions.

## Executed validation on Apple Silicon

- `./dev/cargo-ssd check --manifest-path vendor/half/Cargo.toml --lib --no-default-features` passed, checking the no-std library path.
- `./dev/cargo-ssd test --manifest-path vendor/half/Cargo.toml --lib --features num-traits` passed all **53 upstream unit tests**.
- `./dev/cargo-ssd test --manifest-path vendor/half/Cargo.toml --test rve_portable --features num-traits` passed all **5 focused tests**. Coverage includes all 65,536 half bit patterns for exact finite roundtrips and nonfinite classification, signed zeros, ties-to-even, subnormals, overflow, NaN/infinity, arithmetic, 17-element slice conversion and the additional f64 sticky-bit boundaries.
- `env RUSTFLAGS='-C target-feature=+fp16' ./dev/cargo-ssd test --manifest-path vendor/half/Cargo.toml --no-default-features --features num-traits --test rve_portable` passed the same **5 focused tests**, exercising the no-std library with the assembly-enabling target feature explicitly requested.
- `shasum -a 256 -c UPSTREAM.sha256` from `vendor/half` passed. The vendored upstream Cargo lockfile is byte-identical to the registry copy. `./dev/cargo-ssd tree -p rve-render --features gpu -i half` confirms both Naga target paths and Vello shader-build paths resolve to `vendor/half`.

Compiler dependency output for the patched library lists `src/binary16/arch.rs` but **does not list** `src/binary16/arch/aarch64.rs`, consistent with excluding that module. Focused conversion tests exercise the public dispatch interfaces rather than private fallback functions alone. Cross-platform behavior has not been executed on x86/LoongArch, and these tests do not establish GPU image equivalence or performance. Rebuild and rerun the engine's headless GPU tests after applying this patch; old GPU evidence does not validate the patched dependency graph.
