# Headless GPU backend

The opt-in native 3D canonical raster path stores f32 attributes as their original bits in 312-byte triangle descriptors. Integer-only WGSL reconstructs f64 values for admitted finite inputs. Resource accounting uses the descriptor size.

Near-plane clipping on the default hardware path can differ from the CPU reference. The opt-in canonical paths use their documented feature gates and admission limits. Historical GPU comparisons record tested workloads and devices.

V10 adds true temporal motion blur with rational sample times. Root output uses 2–16 fixed, centered midpoint samples over a rational shutter width of 0–1 frame, with explicit endpoint clamp. Every visual clock receives the fractional sample; native linear premultiplied float results are summed before one final color encode, dither and readback. Absent or zero-width exposure uses the exact single-integer path. `PreparedFrame` supplies the same admitted states, geometry and text plans to cache keys and drawing, including aggregate work and memory limits. [Temporal contract](TEMPORAL.md) and ADR 0018 define scope. Published older scene schemas remain frozen; see the [scene reference](SCENE_REFERENCE.md) for the current schema.







GPU effects include drop shadows, SDR bloom, seeded grain and displacement, lower-sibling backdrop glass, liquid paint and masks, root Bayer dithering and paired host Rust/WGSL kernels. [EFFECTS.md](EFFECTS.md) specifies their formulas and resource ownership.

Neighborhood effects snapshot immutable float buffers and reuse the native visual's accumulator/layer/two scratch buffers. Glass captures only its owner's completed lower siblings after region masking; source RGB does not tint the backdrop. Liquid uploads bounded canonical blob metadata and evaluates four output-pixel samples in WGSL. Custom kernels read a distinct immutable float source and write the layer target; used pipelines are bounded by the 32-entry registry. The GPU path does not upload a CPU-rendered effect frame, and only the root encodes/readbacks.

Host kernel registration is trusted code authority, with paired CPU references and explicit implementation versions. Numeric/source/count bounds and a fixed binding ABI do not sandbox callbacks or shaders, prove arbitrary user code's work, or bound opaque driver pipeline allocations byte-for-byte. Hosts must keep arithmetic finite, obey WGSL domains and demonstrate CPU/Metal agreement; sanitation does not supply strict IEEE semantics for arbitrary invalid expressions. V10 supplies true fractional temporal exposure. Deeper kernel/readback/driver profiling and broader temporal/content/quality comparisons remain open.

The headless Metal path supports static SVG/PNG assets, linear and radial paint, ordered blur and glow, and inline animated alpha masks. See the [effects and input snapshot contract](EFFECTS.md).

V10 adds one root temporal float plane, clear/add/resolve passes and ordered fractional sample subgraphs. Children retain native linear float targets and owner-local glass snapshots; no child owns an exposure setting. Unscaled samples sum in fixed order and resolve once before root output color/dither, without CPU-rendered uploads or per-sample readback. None/zero shutter preserves the single-integer path and allocates no temporal plane.





## Build and API

The default build stays on CPU. Enable `gpu` explicitly:

```sh
cargo test -p rve-render --features gpu -- --nocapture --test-threads=1
cargo clippy -p rve-render --features gpu --all-targets -- -D warnings
cargo run --release -p rve-cli --features gpu -- preview examples/motion-study/scene.json --frame 180 --output artifacts/gpu-frame-180.png --backend gpu
```

The Rust entry point is `Renderer::new_with_backend(scene, project_root, Backend::Gpu)`. Existing `Renderer::new` selects `Backend::Cpu`; both use `render(scene, frame)` and return the same straight-alpha sRGB RGBA8 `Frame`. The convenience method prepares then draws. Cached clients call `prepare_frame(scene,frame)`, derive a key from its admitted states, and call `render_prepared(scene,&prepared)` on a miss. Preparations are bound to the captured scene/input snapshot and their owning renderer; they cannot be forged by passing a different document or input set. Requesting GPU in a build without the feature returns `GpuFeatureDisabled`. Backend selection matches the host OS (`Metal` on macOS; `DX12` or `Vulkan` on Windows; `Vulkan` on Linux). Missing or disabled adapters return an explicit error; the engine does not silently relabel a CPU render as GPU. The locked workspace manifest enables only `wgpu`'s `metal` feature; enabling `dx12` or `vulkan` on Windows/Linux requires adding those `wgpu` features, updating `Cargo.lock`, and verifying on target hardware.

`gpu_adapter_info()` returns wgpu's adapter report plus macOS's `NSProcessInfo::operatingSystemVersionString` through safe Rust Foundation bindings. The OS version/build therefore changes the GPU cache identity even when Metal reports empty driver strings. It is labeled as OS identity, not an invented driver version; no subprocess or engine `unsafe` code is used. `renderer_fingerprint()` hashes the package version, renderer/graph/build-script sources, Cargo.lock, core/scene/animation sources, and, when GPU is compiled, its Rust/WGSL and the audited half path-patch source. Local path patches have no registry checksum, so the changed half dispatch source is included explicitly. This conservative build identity may invalidate CPU caches after an unrelated lockfile change. Backend and adapter/OS identity are additional cache-key inputs; the source fingerprint alone does not identify a GPU/driver.

## Executed passes and resources

The public render graph defines pass kinds, layer IDs, dependency indices, resource reads and resource writes. Generated graphs use this order:

```text
SceneEvaluation -> Clear linear accumulator
  -> Vector/Text coverage or AssetDecode/Upload -> Paint
  -> [BlurHorizontal -> BlurVertical -> BlurCommit/GlowComposite] in effect order
  -> [Mask coverage/asset -> MaskPaint -> MaskApply]
  -> Composite linear source-over ...
  -> ColorEncode -> Readback -> Frame
```

Validation rejects forward/self dependencies, repeated dependencies, uninitialized reads, reads without the current writer in their ancestry, unordered writes to a reused resource, and graphs lacking a final frame. Generated nodes directly depend on current writers, keeping normal validation linear in pass count rather than storing a quadratic transitive-closure matrix. GPU execution follows these pass records. Layer transforms are evaluated once per frame and looked up by stable ID.

Vello runs with `use_cpu: false` and area antialiasing. It GPU-rasterizes each shape/text layer into a reusable white coverage texture. Rounded rectangles/circles share bounded 0.01-output-pixel vector flattening with the CPU reference; CPU uses precise convex polygon/pixel-area coverage and GPU uses Vello's line rasterization. This resolves the independently measured native curve/coverage errors described in EFFECTS.md while preserving genuine GPU rasterization. COSMIC supplies the same project-font layout and monochrome glyph masks as CPU; glyph affine placement, sampling and layer coverage composition execute on GPU. Stable glyph-image Blob IDs allow Vello atlas reuse. A transparent pixel border supports bilinear edge sampling. No CPU-rendered whole frame is uploaded as the GPU result.

A built-in WGSL pipeline combines coverage or inverse-sampled float assets with linear tint/gradients, performs separable Gaussian effects and global masks in reusable f32 storage buffers, then composites layers. Text opacity is applied once to the union of glyph coverage, including overlapping glyphs. Root ColorEncode unpremultiplies, applies the sRGB transfer, optionally applies the explicit Bayer8 RGB quantizer and writes a straight-alpha RGBA8 output texture. Child targets remain linear float. A copy pass transfers this texture into a mapped staging buffer with 256-byte padded rows; the CPU strips padding into `Frame.rgba` and unmaps the buffer.

For a fixed resolution the engine reuses coverage/output textures, four float buffers, the uniform buffer, bind group, staging buffer, vector-scene allocation and pipelines. A resolution change releases the old frame pool before constructing another. Texture dimensions, storage binding size, buffer size, checked row arithmetic, frame pixels and an engine-owned **1 GiB frame-pool plus asset-slot budget** are checked before allocation. The asset slot is also capped at 256 MiB. This budget excludes Vello's internal work buffers/atlas and OS driver memory. Vello 0.11's image atlas grows from 1024² to at most 8192² RGBA8 (256 MiB) and evicts stale entries under pressure; this is source evidence, not measured total GPU-memory use.

Readback polling has a 30-second device-operation timeout and explicit failure handling. It is not a video-duration limit. Duration remains independent of frame-resource allocation. GPU loss, resource exhaustion and very complex frames still require broader recovery/cancellation work; no real-time throughput guarantee follows from successful rendering.

## Color semantics audit

Vello 0.11's published `vello_encoding/src/draw.rs` converts solid colors to `Srgb`, premultiplies and packs RGBA8. Its standard color path is therefore not used as proof of linear-light scene compositing. Only white coverage alpha enters the engine's built-in float compositor. This preserves the reference backend's explicit sRGB-input -> linear-premultiplied source-over -> straight-sRGB-output contract. CPU and GPU antialiasing algorithms still differ at edges; cross-device floating-point and sampling variation are expected.

Untrusted scene files cannot submit WGSL. Default paint, sampling, source/backdrop effects, masks and compositor kernels are bundled at build time. A trusted embedding Rust host can explicitly freeze paired CPU/WGSL kernels in a registry. The default registry exposes only `posterize-linear-v1`; there is no scene/tool registration or dynamic native plugin loader. Color/emoji and subpixel glyph images remain explicitly rejected by the shared text stack pending verified source-specific alpha/color conversions.

## Dependencies and native boundary

| Selected package | Selection / source finding |
|---|---|
| [Vello 0.11.0](https://docs.rs/crate/vello/0.11.0/source/Cargo.toml) | MIT OR Apache-2.0; defaults disabled, `wgpu` enabled. The crate requests wgpu 30. No hot-reload feature. |
| [wgpu 30.0.1](https://docs.rs/crate/wgpu/30.0.1/source/Cargo.toml) | MIT OR Apache-2.0; defaults disabled, only `std,wgsl,metal`. Instance creation has no display handle or presentation surface. No browser backend, ANGLE, Vulkan portability or static DXC. |
| [pollster 1.0.1](https://docs.rs/crate/pollster/1.0.1/source/Cargo.toml) | Manifest license `Apache-2.0/MIT`, MSRV 1.69, `build=false`, no runtime dependencies without its optional macro. Its manifest/source were inspected before selection. Registry SHA-256: `bc6355899e1c9462875b6757c79f3caa011a1fdae12bbb1a2e72dd1f234f8336`. |
| [objc2-foundation 0.3.2](https://docs.rs/crate/objc2-foundation/0.3.2/source/Cargo.toml) | Optional macOS-only direct dependency, already present through wgpu. Defaults off, only `std,NSString,NSProcessInfo,NSObject`; safe `processInfo`/`operatingSystemVersionString` APIs supply OS cache identity. This is permitted OS-service FFI. |
| libm 0.2.16 | `force-soft-floats` is enabled for target and host build dependencies. Resolver 3 separates these feature contexts; the deliberate Rust build guard ensures Vello/Naga's host shader-build graph also disables optional architecture implementations. Current soft-float build output lists the feature and does not emit `cargo:rustc-cfg=arch_enabled`. |
| half 2.7.1 | Naga's dependency had AArch64 fp16 inline assembly without an off switch. The audited local path patch routes those dispatches to existing Rust fallback functions; actual Metal tests were repeated after rebuilding Naga/Vello with that patch. See the dependency-policy audit for the exact patch and numeric tests. |

Metal/Objective-C/CoreFoundation/QuartzCore system APIs are reached through Rust bindings; this is permitted OS/GPU API access, not a zero-FFI claim. wgpu's build scripts create Rust cfg aliases; Vello shader tables are built using Rust Naga. No external shader compiler subprocess, native codec, browser renderer or video encoder is introduced here. The separate dependency audit covers the resolved graph; this table is not a blanket assertion about all features or all platforms of these crates.

## Verification records

Historical GPU verification records the device, source and backend used.
