# Native 3D orbit study

This original, asset-free Scene35 project places an animated sphere and rotating
box in a perspective camera with a directional light. The timeline is 300 frames
at 30 fps and the native viewport is 320×180. It exercises real 3D geometry,
depth and shading inside the 2D scene compositor; it is a technical study, not a
complete 3D style recipe.

From the repository root, with the SSD toolchain configured:

```sh
cargo build --locked --offline -p rve-cli --features gpu
rve validate examples/native3d-orbit/scene.json
rve preview examples/native3d-orbit/scene.json --frame 150 --output ./artifacts/orbit-preview.png --backend gpu --no-cache
```

On an Apple M4, frames 0 and 150 were rendered on CPU and Metal and compared
with `tools/compare-frames`. Alpha matched exactly; 613 and 621 of 57,600
pixels respectively differed in RGB. The maximum stored-code differences were
55 and 36 (out of 255), so exact cross-backend agreement is not claimed. The
retained PNGs, comparison JSON, render diagnostics and hashes are under
`artifacts/native3d-orbit-study/`. Only two stills were compared; the cause of
the largest differences remains unverified and no external human review occurred.

The pinned debug CLI also exported a silent 300-frame AV1 MP4 at speed 10,
quantizer 120 and two encoder threads. AVFoundation independently decoded all
300 frames with exact PTS 0/30 through 299/30, varying image content and actual
container duration 300/30. The OS reported all individual sample durations as
invalid, so their exactness is unverified. The render took 164.20 seconds wall
time and 73,023,488 bytes peak RSS in this single debug-build run; this is not a
release performance benchmark or measured GPU memory. The video, independent
decode report, render statistics, pinned binaries, source commit and hashes are
in `artifacts/native3d-orbit-study/`. Encoded visual quality and full-motion
human review are not established.

## Edge-difference investigation

The read-only `locate-differences` diagnostic reports the largest stored RGBA8
code differences and counts above fixed thresholds. For frame 0, 608 of 613
changed pixels differ by only one code; five differ by at least four codes,
with four at least 32. Frame 150 has two pixels at least 32 codes apart. In a
separate frame-0 variant using one center sample, no pixel differs by more than
one code. In another fixed-four variant, shifting both objects 0.017 world units
in X leaves one pixel at least 32 codes apart, at a different position and with
the CPU/GPU ordering reversed. The changed variant JSON and the four pairs of
images and location reports are retained alongside the original artifacts.

These observations are consistent with edge-coverage precision differences for
subpixel samples, but they do not establish the hardware's internal rounding or
prove that all discrepancies have that cause. The CPU rasterizer intentionally
uses mathematical top-left coverage and does not assert cross-GPU edge
quantization parity. No tolerance was widened and no rendering change was made.

A subsequent controlled test at source commit `22e2d68` swept the vertical
edge of one actual Metal triangle across the center of a pixel in a 4×4 target.
It compared 129 near-edge positions and two farther controls against the CPU mathematical top-left
reference, with no lighting variation or shadow. On the Apple M4, at positive
offsets 1 through 7/4096 pixel the CPU excluded the sample while Metal covered
it; the remaining tested positions agreed. The test independently requires
agreement at the two offsets of ±512/4096 pixel from the center and observes both
covered and uncovered GPU cases. Its raw output and scoped Clippy log are in
`artifacts/native3d-edge-sweep/`. This directly establishes near-edge coverage
differences for this triangle and device; it does not prove Metal's internal
rounding rule, explain every orbit discrepancy, or establish parity on other
devices. It does not change production rendering or provide human review.

Run this focused GPU diagnostic with:

```sh
cargo test --locked --offline -p rve-render --features gpu native_3d_edge_precision_sweep_compares_real_metal_with_math_reference -- --nocapture
```

Reproduce the bounded diagnostic with:

```sh
cargo run --manifest-path tools/compare-frames/Cargo.toml --locked --offline --release --example locate-differences -- artifacts/native3d-orbit-study/cpu-000.png artifacts/native3d-orbit-study/metal-000.png
```

## 1080p native viewport and encoded-frame check

[The 1080p variant](scene-1080.json) changes both the root output and native 3D
viewport to 1920×1080 while keeping the original geometry, light, animation,
30 fps, 300 frames and fixed-four sampling. On one Apple M4 Metal run using the
release application from source `7ebd3dd`, cache disabled and rav1e speed 10,
quantizer 120, threads 2, all 300 frames were rendered and encoded. The
measurement wrapper observed 42.257 s wall time and 83 half-second process RSS
samples, with a 240,107,520-byte sampled maximum and no sampling failures.
The engine reported 41.535 s elapsed, 5.594 s frame acquisition/render, 34.854 s
encoder calls, 300 GPU readbacks and 655,613,916 bytes peak admitted GPU
resources. These caller timings are not GPU-kernel timers; admitted resources are
not measured GPU-driver or VRAM usage. Sampling is not a kernel peak-RSS guarantee.
The observed throughput is below 30 fps and does not establish a real-time or
cross-device result.

AVFoundation independently decoded all 300 AV1 frames at 1920×1080, with exact
expected PTS and 300/30 container duration. All 300 individual sample durations
were unavailable. Two CPU/Metal raw PNG comparisons at frames 0 and 150 had
maximum stored-channel differences of 24 and 55 codes; they do not establish
full-frame or cross-device parity. Codex inspected a selected frame; **external
human review has not occurred**.

For a limited encoded check, the decoder separately dumped opaque RGBA channel
codes at frames 0, 150 and 299; a Rust wrapper preserved those codes in PNG.
Under the explicitly conditional assumption that raw renderer RGB is sRGB and
the decoded codes follow the BT.709 OETF, their linear RGB RMSE versus the
corresponding raw Metal PNG was 0.003801, 0.003997 and 0.004042. Raw stored-code
maximum differences were 109, 151 and 110; cross-transfer byte differences are
not perceptual errors. Metadata reported a BT.709 track transfer, but the OS
report explicitly did **not** verify the transfer of decoded RGB. These
conditional three-frame numbers do not establish calibrated color, perceptual
quality or a full sequence benchmark. The silent MP4, raw/decoded frames, pinned
binaries, scene, checksums, monitor trace and decoder/comparison reports are in
`artifacts/native3d-1080-study/` on the selected work volume.
