# Animated-media dependency audit

## Scope

GIF input is enabled by `rve-cli/gif-decode`, which selects
`rve-project/gif-decode`. The project manifest pins `gif 0.14.2` with default
features disabled and `std` enabled. The current root lock selects
`weezl 0.1.12` for its LZW implementation. PNG-sequence and Lottie input use
the existing PNG, scene and renderer packages.

The checked-in normalized manifests for both GIF packages identify
`MIT OR Apache-2.0` and `build = false`. Both crate roots contain
`#![forbid(unsafe_code)]`. The GIF source contains an `extern "C"` block
inside a documentation macro gated by `color_quant`; the selected feature
graph must establish whether that feature is active. These observations are
from reading local source and manifests. They do not replace the graph,
advisory, license and native-build checks below.

## Reproducible offline gate

After other Cargo work has finished, run from the repository root:

```sh
python3 .tmp/animated-media-deps/offline-audit.py --target aarch64-apple-darwin
```

The driver runs locked, offline commands serially. Each invocation creates
its own `.tmp/animated-media-deps/run-*/` directory and records command
arguments, exit codes, logs, selected features, manifest hashes and a JSON
receipt. It captures four separate CLI-root normal/build graphs:

1. Default CLI.
2. CLI with `gif-decode`.
3. CLI with `gpu`.
4. CLI with both `gif-decode,gpu`.

For each scope, it captures `cargo metadata` and `cargo tree`, passes those
files to `rve-dependency-audit`, and runs the locally installed cargo-deny
with the CLI manifest, selected feature set, one explicit target,
`--locked` and `--offline`. It also captures the selected GIF source
tripwires and reports package and feature differences against the matching
non-GIF graph. The driver rejects a changed manifest or lock during the run,
a failed command, or a graph missing the expected pinned GIF/LZW packages.

The manifest and source tripwire report is not a complete native-code,
assembly, runtime-subprocess or linked-binary inspection. Classify matches and
inspect the selected package sources and target-specific paths before
describing the complete dependency path. CPU and Metal support outside the
selected target require separate graphs and checks. Decoder behavior needs
its own functional and decoded-pixel verification.

## Advisory database coverage

The offline audit records the RustSec checkout commit, timestamp and tracked changes. Its results apply to that snapshot. Review the advisory database separately when checking for newer advisories. Earlier audit evidence records the graph and target scope.
