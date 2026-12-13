# `rve-compose` — pure-Rust code-first composition SDK

The projects below make video from code, but each one depends on a web, JS,
Python or browser runtime:

| Project | Authoring model | Runtime |
|---|---|---|
| [Remotion](https://github.com/remotion-dev/remotion) | React components, `useCurrentFrame` | browser + Node |
| [Motion Canvas](https://github.com/motion-canvas/motion-canvas) | TypeScript generator scenes | browser + Vite |
| [Revideo](https://github.com/midrender/revideo) | TypeScript/TSX scenes, headless render API | browser + Node |
| [Manim](https://github.com/3b1b/manim) | Python `Scene`/`Mobject` + `play` | Python + OpenGL/FFmpeg |
| [HyperFrames](https://github.com/heygen-com/hyperframes) | HTML + CSS + GSAP, seekable frames | headless Chrome + FFmpeg |
| [html-video](https://open-design.ai/html-video/) | storyboard + per-frame HTML, pluggable engines | local agent + Chromium/FFmpeg |

`rve-compose` keeps their **authoring model**, not their runtimes:

- a composition is ordinary Rust code;
- frame time is explicit and deterministic;
- scene graph = layers and groups;
- animation = scalar keyframe tracks;
- rendering = the existing native CPU/Metal engine and current scene contract;
- no HTML, CSS, JS, browser, Node, Python or external renderer.

## Example

Choose [Atelier](../tools/compose/examples/atelier.rs) for a typed product stage,
[studies](../tools/compose/examples/studies/main.rs) for procedural geometry,
or [the GLB fixture builder](../tools/compose/examples/gltf_fixtures.rs) for
standalone assets. The latter rebuilds all six box and receiver variants from
the original cube, authored layout data and procedural straight-alpha textures.
The output directory must be new.

```sh
cargo run -p rve-compose --example route_skills -- "3D ürün çekimi"
cargo run -p rve-compose --example gltf_fixtures -- .tmp/fixture-models
```

```rust
use rve_compose::prelude::*;

let film = Film::new(1920, 1080, 60, 1800)
    .font(Font::new("sans", "assets/NotoSans-Regular.ttf", "Noto Sans"))
    .add(Layer::rect("wall", 0., 0., 1920., 1080., Color::hex("#10131b")))
    .title("title", "FLOOR 13", 610., 360., 110., Color::hex("#f4f1e8"), "sans", 8, 210)
    .actor(
        Actor::new("hero", 430., 885.)
            .walk_to(720., 0, 90)
            .punch(Arm::Right, 260, 36)
            .shoot(520, 30)
            .kick(Leg::Left, 760, 40),
    );
film.save("scene.json")?;
```

```sh
cargo run -p rve-compose --example floor13 -- tools/compose/examples/scene.json
rve validate tools/compose/examples/scene.json
rve render tools/compose/examples/scene.json --output out.mp4
```

Positions and sizes are in canvas pixels with the origin at the top-left
corner and y pointing down. `Layer::rect(id, x, y, width, height, color)` takes
the rectangle's top-left corner; a circle's `x`/`y` is its centre, and circles
scale about their centre while other ordinary layers scale about their top-left
corner. `Film::new(width, height, fps, duration_frames)` and every keyframe use
absolute integer frames. `Film::title` locates the top-left of its text box
with `x` and `y`. `Actor::new(id, x, y)` uses the figure's centre line for
`x` and a baseline 5 × `ActorStyle::scale` pixels below its feet for `y`. Zoom transition groups scale
around the centre of their film. The incoming surface of a left, right, up or
down wipe begins at the corresponding canvas edge.

## Builder and actors

- `Film` / `Layer` / `Animation` / `Easing` builder;
- absolute-frame keyframes, deterministic evaluation through the scene renderer;
- code-first background, text, circle and rect layers;
- `AudioEnvelope::from_wav` converts a local PCM16 WAV into bounded per-frame
  RMS values for ordinary keyframes (`scale_track`, `beats`). Passing a
  `scale_track` to `Layer::animate` creates matching horizontal and vertical
  scale tracks;
- a procedural blocky `Actor` with `walk_to`, `punch`, `kick`, `shoot`,
  `fall`, `crouch`, `jump`, `hit`, named poses and an optional sidearm;
- muzzle flashes generated from actor events;
- validation against the real Scene schema (`rve_scene::parse_scene_bytes`);
- a 30-second 1080p60 fight example authored in Rust.

## Sequencing, camera, audio and looks

- `Film::sequence([...])` concatenates films/shot cards with shifted layers and
  keyframes (Remotion `Series` / Motion Canvas / Manim `play` equivalent);
- `Film::parallel([...])` overlays films at frame zero (Remotion tracks /
  Motion Canvas concurrent tasks);
- `Camera` + `Layer::depth` expose the native perspective camera with pan,
  dolly, zoom and roll tracks (2.5D);
- `Pose` + `Actor::pose` support guard/aim/hit limb poses;
- `Audio`/`AudioTrack` expose the scene audio mixer to code-first projects,
  and `rve render --single-file-pcm` muxes that root audio into the MP4;
- `Effect` presets (bloom, drop shadow, deterministic grain, glitch/displacement
  and posterize/kernel), native `Gradient` fills, `Film::light_leak` and
  `Film::vignette`, plus `Film::transition` (fade, four-direction slide, zoom, zoom-out, four-direction wipe, iris) and native rect/circle layer masks (`Mask::rect`, `Mask::circle`) provide
  looks and transitions without copying a HyperFrames/Remotion block.

## Storyboard IR

`rve_compose::storyboard::Storyboard` is the planning layer: titled
shots are validated as deterministic JSON and compiled through
`Film::sequence` into a scene. It is content planning, not an LLM call; an
agent can fill the JSON and the Rust compiler renders it.

```rust
let board = Storyboard::new("Floor 13")
    .title_card("FLOOR 13", "CONTAINMENT BREACH", 120)
    .statement("NO BROWSER. NO NODE.", "PURE RUST.", 150)
    .end_card("NO EXIT.", "FLOOR 13", 90);
let film = board.compile(1920, 1080, 60, font)?;
```

See `examples/storyboard.rs`.

`Storyboard::explainer(title, hook, points, close, beat_frames)` is a beat
template: a hook title card, one statement per `(text, caption)` point and a
close card, each `beat_frames` long. The result is an ordinary `Storyboard`.

`duel` shots add two procedural actors with absolute-frame actions (walk,
punch, kick, shoot, fall, crouch, jump, hit) and an optional `armed` flag for a
sidearm; actor ids are prefixed per shot so sequences remain unique. The CLI exposes the same pipeline:

```sh
rve compose inspect board.json
rve compose storyboard board.json --output scene.json \
  --sheet contact-sheet.png --sheet-columns 3
rve validate scene.json
```

`inspect` validates the IR and reports shot kinds/total duration plus
diagnostics (missing title/end, short shots, empty text, out-of-shot actor
actions) before any scene is written.

After a render, write a machine-readable acceptance report:

```sh
rve compose report --storyboard board.json --scene scene.json \
  --video video.mp4 --sheet contact-sheet.png --output acceptance.json
```

The report hashes the scene/video/sheet with BLAKE3, checks declared sample
timing against the scene frame count, and sets `human_review: "pending"`. It
does not decode AV1 or claim visual approval.

MCP exposes the same compiler as the typed `compile_storyboard` tool; the
storyboard output uses the existing scene contract.

## Not supported

- A reusable parameterized component library: use
  [motion components](MOTION.md#components-and-component-files). Film sequence,
  parallel and transitions retain nested compositions.
- Cue-based sugar on top of `Film::parallel`: place layers with explicit frames.
- A preview/edit UI for the Rust builder: compile to a scene and use
  `rve preview` or the native GUI on the result.
- MCP exposure of the Rust builder itself: only the storyboard IR is exposed,
  through `compile_storyboard`.
- Richer actor silhouettes: the actor is deliberately a blockout; use a
  [2D rig](RIGS.md) for a real character.

See [PURE_RUST_PARITY.md](PURE_RUST_PARITY.md) for the repo-by-repo plan.

The SDK emits the current scene schema, including for centered zoom
transitions and nested transitions. No source code or assets from the
projects above were copied.

## Numerical comparison with Remotion 4.0.374

The development oracle calls the pinned package's public `interpolate`,
`spring` and `interpolateColors` functions. Its 248 values are stored in
`tools/compose/tests/fixtures/remotion-numeric-4.0.374.json`.
`dev/remotion-numeric-oracle.mjs` regenerates the data from the local
development installation. Editor, CLI and library execution use Rust. Run
records are in the [ledger](FIVE_FRAMEWORK_SCOPE.md).

| Operation | CLI result against the oracle |
|---|---|
| Scalar interpolation | All 24 samples matched, covering extend, clamp and identity extrapolation over three stops. |
| Spring | At 24, 30 and 60 fps, the 168 underdamped or critically damped samples differed by at most 1.12e-15. Across 42 overdamped samples the largest difference was 0.286435 at frame 10 and 30 fps. |
| Color interpolation | Two three-stop ranges, including transparent and partially transparent stops, gave 14 samples. Compared as RGBA components, RGB differed by at most 0.5 of 255 and alpha by at most 0.000471. |

For mass 1 and stiffness 100, the upstream damping-40 samples equal its
damping-20 samples at every recorded frame. The native solver uses the two
real roots for damping 40. Existing physical animations depend on that decay.
The upstream adapter also rejects zero damping at positive time. The native
color operation retains fractional channel values, while the sampled upstream
formatter rounds RGB and alpha. The CLI comparison is recorded in
`.tmp/remotion-oracle/actual-cli-comparison.json`.

## Set construction and targeted edits

Use the [native API](COMPOSE_REFERENCE.md#native-production) to assemble the set,
reuse props and combine the stage with a rigged actor. The village example writes
one new scene. The direct example previews a constrained root-layer edit in text.
Pass a new sibling filename to write a validated candidate while keeping the original.

```sh
cargo run --locked -p rve-compose --example village -- .tmp/street.json
cargo run --locked -p rve-compose --example direct -- .tmp/street.json "street 12 piksel sağa taşı"
cargo run --locked -p rve-compose --example direct -- .tmp/street.json "move street 12 right" .tmp/street-edit.json
```

Use exact root layer IDs. Supported directions are left, right, up and down
or sola, sağa, yukarı and aşağı. Relative changes also shift matching keys.
Use `street rotate 5` for degrees and `street opacity 0.7` for static opacity.
`fix opacity` clamps out-of-range root opacity and keys only. Review the change
list before saving. Check the candidate with the CLI before accepting it.

## Offline viewport study

Use the Rust examples from the repository root with fresh output paths.

```sh
cargo run --locked -p rve-compose --example portrait -- .tmp/study.json 480 0.28
cargo --config 'profile.dev.package.rve-render.opt-level=2' run --locked -p rve-render --example cinema -- .tmp/study.json .tmp/study.png 26 32 2 skin=head skin=neck spread=0.23
```

The portrait takes width in pixels (16–3276) and an optional expression weight from −1 to 1. Providing a weight enables strand geometry and live lighting, with zero as the rest pose. The cinema example takes one embedded Scene35 viewport, a new PNG path, zero-based layer-local frame, samples per pixel (1–4096) and secondary bounce count (0–12). It captures the viewport before 2D layer transforms, opacity, effects or composition. Input files are limited to 64 MiB each. Settings belong to the invocation. Save them with the source. Use [the Cinema backend](CLI_REFERENCE.md#render-and-deliver) for composited previews and AV1 video.

The optional CPU path in `rve_render::scene3d::cinema::render` accepts evaluated geometry, linear HDR from `Settings.environment` or `hdr=FILE` (Radiance RGBE, 128 MiB decoded budget), directional emitters and up to 16 two-sided `Softbox` panels in Rust. Panel centre, U and V half-edges use world coordinates. Radiance is linear RGB. `spread` is the tangent of the directional source half-angle, 0–1. `exposure` is a linear multiplier, 0–10000. `fog` is homogeneous extinction per world unit, 0–10000. The source colour is linear RGB. A thin lens follows the evaluated camera. Each pixel has its own seeded sequence. A bounce count of zero excludes indirect illumination. Escaping secondary rays sample the environment or ambient colour.

`skin=ID` selects a material explicitly. Its screen-space diffusion approximates scattering with RGB radii 0.022, 0.010 and 0.006 world units, capped at eight pixels per channel. It filters diffuse light inside the same object. Object-space micro relief uses 58 cycles per unit and strength 0.035. Set custom radii, frequency and strength with `Surface`. `raw` disables the extra spatial denoiser. Diffusion and the highlight shoulder remain active.

Limits are 4,194,304 pixels and 500,000 vertices and triangles each after instancing, subject to scene limits. The offline path uses opaque RGB, vertex pigment and metallic-roughness shading. It accepts closed dielectric solids with transmission. It rejects masks, general alpha blending, punctual lights and transparent clears. See [material controls](SCENE_REFERENCE.md#native-3d). Supply an explicit environment when the scene names one. It does not resolve texture bindings, apply raster shadow maps or reproduce raster post-processing. Denoising is spatial. Check moving sequences separately.

## Cinema transport

With the `gpu` feature, `RVE_GPU_BACKEND=auto` (the default) considers Metal on macOS, Vulkan on Linux, and DX12 and Vulkan on Windows. An explicit API restricts the candidate list. Set `RVE_GPU_VENDOR` before starting the process to narrow the list to `nvidia`, `amd`, `intel` or `apple`. The default `auto` preserves all candidates. Vendor selection uses the reported vendor ID, with a Metal-only fallback for Apple GPUs reporting ID zero and a name starting with `Apple `. A pinned vendor excludes CPU adapters. Ordinary automatic rendering can still fall back to the CPU renderer. For device qualification use an explicit GPU backend and check the reported device. Encoder device selection is separate. The raster renderer and Cinema try discrete, integrated, virtual and other adapters in that order. Within each class the driver's order is preserved. Cinema attempts hardware queries on eligible devices before retrying ordinary GPU compute. Its selection is fixed for the process. The binary64 examples use the same native API selection and reject software adapters.

Cinema includes the selected adapter, API and driver information in persistent frame and resume identities. Metal also includes the macOS build. This selection applies across the process, including views that fall back to CPU. Explicit CPU mode reports no adapter.

The native adapter test requires a physical GPU. Select `metal` on macOS,
`vulkan` on Linux or Windows, or `dx12` on Windows. Run each API in a new
process. The test requires the requested API, identical nonuniform pixels across repeated renders and a bit-exact
comparison of single and split readback on an odd viewport. The shader translation test can also run on CPU-only hosts.
For device qualification, repeat the native test with `RVE_CINEMA_RT=1` and
`RVE_CINEMA_RT=0` in separate processes. The test requires ray queries in the
first run and ordinary compute in the second. Record the printed adapter and
driver for each run. Production auto selection still permits compute fallback.

```sh
RVE_GPU_BACKEND=metal RVE_CINEMA_STATS=1 cargo test --locked -p rve-render --features gpu --lib native_cinema_adapter_and_readback -- --ignored --nocapture
cargo test --locked -p rve-render --test cinema_shaders
```

Cold seeks with direct traversal publish the prior guide and skip result writes, retaining a 48-byte binding. Wavefront pilots accumulate across dispatches and keep 48 bytes per pixel.

Cinema keeps one idle scratch set. Queue entries, photon energy and filter lobes share one GPU allocation in successive passes. The device copies the final path count into the existing readback before clearing the photon region. Wavefront bindings expose only the logical queue so the tile size does not depend on filter storage. At 65,536 pixels or more, the first band starts mapping before the second vertical filter and copy are submitted when the storage offset alignment permits it. Filter taps always see the full input. Diagnostics count each mapped buffer. The frame is returned only after both transfers and linear validation succeed. Each band has its own `verticalPass` timestamp. Wavefront dispatch uses a tile of at most 131,072 live paths with 160 bytes per path and a 32-byte header. Concurrent wavefront renders share a single submission slot. Its GPU time spans all tiles and bounces. The optional SVGF filter keeps one previous four-path guide for seek reproducibility and propagates variance at spacings of 1, 2, 4 and 8 pixels. See [CLI reference](CLI_REFERENCE.md) for kernel selection.

Cinema requests a ray-query device only on adapters advertising the feature and nonzero acceleration limits. If initialization fails for every candidate, Cinema retries with ordinary compute. Set `RVE_CINEMA_RT=0` to force compute traversal on GPU. Applications can still request strict query initialization through `rve_render::scene3d::cinema::enable_ray_queries(token)` before adapter selection. The driver walks a triangle BLAS and an identity TLAS. In the default camera-space path the BLAS reads positions from the same 64-byte vertex records as the shader. Triangle indices preserve primitive order and use 16 bits through 65,536 vertices, then 32 bits. Buffer alignment padding is excluded from the index count. These are reused only while camera-space geometry is unchanged. The shader tests non-opaque candidates with the same culling, casting and barycentric math as the compute path. Shadow hits return immediately. Hardware candidate selection can still differ at triangle boundaries, so output cache identifiers append `-rt3`. Ordinary Metal compute and hardware queries use separate cache entries.

The `embedded-cli` feature exposes `rve_cli::run_from_process()` for hosts that initialize an adapter before handing over the process arguments. It uses the binary's command parser, file effects, exit policy and Cinema fallback rules. The GPU feature links the Rust `rve-ray-query` library. Its only unsafe expression accepts wgpu experimental feature risk, including potential undefined behavior. The token stays private to the device request. Workspace lints require explicit unsafe blocks and a documented safety rationale. A host can select `RVE_CINEMA_GPU=1` to make an incompatible viewport fail explicitly. Hardware traversal supersedes the BVH8 switch.

### Cinema calibration

Run the alternating-shot check on a physical adapter with an explicit backend.
It changes the sampling seed for every draw, compares each result to the
general pipeline and checks that both decisions survive later cuts.
Use `vulkan` or `dx12` for the corresponding native driver. Set
`RVE_CINEMA_RT=0` for ordinary compute and leave instancing off in that mode.
Run the transfer-count test separately with tuning disabled because calibration
also performs GPU readbacks.

```sh
RVE_GPU_BACKEND=metal RVE_CINEMA_RT=1 RVE_CINEMA_TUNE=1 cargo test --locked -p rve-render --features gpu --lib native_alternating_calibration -- --ignored --nocapture
```

On a mixed-GPU system, set `RVE_GPU_VENDOR` to the target family before testing. To exercise the union of legal workgroup sizes on the selected adapter, run
the following check with an explicit backend. It compares odd viewports with
and without temporal history. A pass qualifies only the selected device.

```sh
RVE_GPU_BACKEND=metal RVE_CINEMA_RT=1 RVE_CINEMA_INSTANCES=1 cargo test --locked -p rve-render --features gpu --lib native_portable_groups -- --ignored --nocapture
```

The optional tuner keeps the two most recently used scene classes on the current device. Revisiting either class avoids recalibration even when the general shader won. A third class evicts the least recently used decision. The cache stores no rendered pixels or temporal guides. It compares three-run medians for 8×8, 8×4 and 16×4 primary groups and, for ray queries, a dedicated visibility kernel. The search also tries 32×1 and 32×2 on NVIDIA, 16×8 and 32×2 on AMD, and 16×2 and 16×8 on Intel when the adapter permits them. Vendor identity never selects a winner. It halves both probe dimensions until at most 65,536 pixels remain. The initial probe provides immutable geometry, material buffers and acceleration structures to all timed probes of the same tree. Each probe computes its own image and guide. Full-size checks bind the caller's history separately. Every timed probe must match the general pipeline's linear color hash. A candidate must beat the current winner, save more than 3% against the general pipeline and pass a full-size comparison against the same history before reuse. Two timings that both fail the cutoff eliminate that candidate because its third timing cannot change the outcome. Every eligible winner still completes all three timings. Fixed sampling specializes only the primary stage. Adaptive sampling also specializes the refinement stage. The verified full-size pixels and their matching guide serve the current request directly. A history-free reference probe can serve that request only at the exact requested dimensions with no prior history. Subsequent requests reuse only the pipeline decision. The class includes dimensions, directional light count, shadow casters, material lobes and adaptive mode. A first-frame check cannot establish equivalence for arbitrary future frames. Use the general path for strict cross-run comparisons.

The wavefront queue stores glass continuations and other paths at opposite ends of each parity buffer. Fewer than 64 live paths finish their current bounce chain locally. Per-pixel random state is independent of queue order. For native instancing, the local vertex stream in stable triangle order determines mesh identity. The previous resident scene supplies matching structures, including when the camera moves. Changed geometry builds a new structure. Candidate hits address triangles in instance order. Original BVH indices break exact ties. The photon table retains its original probability thresholds and maps each selected face to its instance slot.

The GPU triangle record uses three 16-byte rows for the rounded origin and two edges. Each fourth word stores a 22-bit vertex index. The remaining ten bits per row hold object and visibility flags in the first row and a 20-bit instance permutation across the other two. This internal layout preserves the full floating-point positions and edges.

The CPU groups three binary levels into eight double-precision lanes when runtime SIMD is available and at least 32 triangles are present. Trees exceeding the 32 MiB auxiliary bound and rays with nonfinite reciprocal directions retain binary traversal. The child order preserves scalar tie breaking.

Cinema closest-hit queries include the near bound and exclude the far bound. At exactly equal distances the CPU keeps the first accepted face in traversal order. The GPU prefers the lowest triangle index among accepted candidates. Coincident faces with different materials can therefore shade differently across backends. Remove duplicate surfaces or separate the layers geometrically when their appearance differs.

CPU and GPU frame admission share a Rust linear RGBA validator. It selects NEON
on supported ARM64 hosts or AVX2 and SSE4.2 according to x86 feature detection.
Small slices, odd trailing pixels and other processors retain scalar checks.
The following in-memory diagnostic prints scalar then selected validation
times, each as the median of 21 passes over a 1920×1080 buffer.

```sh
cargo test --locked --profile fast-release -p rve-render --lib benchmark_linear_validation -- --ignored --nocapture
```

For performance work compare the current revision only against its immediate predecessor. Advance that baseline after checking quality, repeatability and timing. Benchmark automatic GPU routing and the explicit CPU reference separately. For production timings compile the complete chain with optimizations, including the encoder. Keep input, resolution, quantizer, encoder speed and thread count fixed. Measure cold frames without persistent frame caching. Use new paths for all outputs. Run serial and pipelined measurements separately since concurrent stages overlap.

```sh
cargo build --locked --profile fast-release -p rve-cli --features gpu --bin rve
cargo run --locked -p rve-compose --example cinema_materials -- .tmp/tissue.json skin
.target/fast-release/rve render .tmp/tissue.json --backend cinema --video-codec av1 --quantizer 65 --speed 9 --no-frame-cache --output .tmp/tissue.mp4
```

To exercise focused light with this fixture, pass `caustics` to `cinema_materials`. That switch uses opaque coverage and enables shadow casting while keeping physical transmission at 0.98. The default blended glass excludes shadow casting. Add `hd` to set both viewport and output to 1920×1080. For example, run `cargo run --locked -p rve-compose --example cinema_materials -- .tmp/caustic.json caustics hd`, then `RVE_CINEMA_GPU=1 .target/fast-release/rve preview .tmp/caustic.json --backend cinema --frame 11 --output .tmp/focus.png`.

The optional `skin` argument replaces one sample material with [volumetric tissue](SCENE_REFERENCE.md#native-3d). The still example's `skin=ID` is a surface diffusion preset. For closed tissue use the scene's `pbr.skin` block without that preset. Shared paths with RGB throughput use exponential free flights, null collisions, two sets of scattering and absorption coefficients, anisotropic scattering, internal reflection and a bounded 128-step walk. A diffuse exit approximation samples ambient or HDR and directional lights. Avoid open surfaces, self-intersections and reversed windings. This is an optical approximation with finite path truncation, without measured biological calibration.

The [CLI compute modes](CLI_REFERENCE.md#render-and-deliver) run camera, shadow, indirect, reflective and refractive paths through a Rust wgpu compute pipeline with an embedded WGSL kernel. The same compute queue runs temporal reprojection, directional photon transport, a fixed-point energy resolve, separable guided spatial filtering and the highlight shoulder. GPU history holds four-sample lobes, depth, normals, object IDs and matching vertices. The CPU layer compositor reads 16 bytes per pixel of linear RGBA plus one four-byte path counter per viewport. A cold history pass submits without a host wait or readback. With optional timestamp profiling, readback includes 16 additional bytes per timed stage. One idle scratch set can be recycled for a matching pixel count, sampling mode and photon configuration. The render clears counters and photon energy before reuse. Transfer counts cover buffer payloads and exclude driver overhead. GPU arithmetic is f32 and can diverge from f64 near edges, specular highlights and path decisions. Adaptive sampling uses the first four paths to estimate per-channel variance. If the predicted 16-sample standard error exceeds 0.009 plus 6.5% of the channel mean, trace 28 paths. Keep the pilot weight at 25% in both cases. A device-side queue carries each selected pixel and its random state to an indirect dispatch for the final 12 samples. Queue order cannot change a pixel's sampling stream. A separate CPU still rendered through the Rust example retains its explicit settings.

For sequential CLI renders each renderer can retain one preceding viewport of at most 2,097,152 pixels, 100,000 instantiated vertices and 100,000 triangles. A source digest, duration and exact local time guard reuse of geometry and the four-path GPU guide. The CPU reference retains the exact first four paths on viewports of up to 262,144 pixels and regenerates them on larger frames. Both CPU filter passes process disjoint output bands with access to the full input. Static transforms and cameras also share the acceleration tree with the current frame when meshes are unskinned. The GPU retains bounds, packed triangle edges and vertices while the immutable tree identity matches. Full frames can also share material and diffusion buffers and the photon emission table while the light list stays empty or stays nonempty. Light parameters and random seeds are updated per frame. A four-path pilot supplies no reusable surface buffers. Changed transforms rebuild current camera-space geometry. CPU workers acquire disjoint batches of at most 256 pixels and cache double-precision edges for trees of up to 100,000 triangles. Seeks regenerate missing history. This transient reuse is independent of the disk frame cache.

Cinema uses a surface-area partition for ray traversal. With `Settings.caustics` enabled, directional lights launch 8192–131072 samples each at transmissive geometry on CPU. Compute uses independent per-photon streams and four launches per pixel per light clamped to 32768–524288. The device accumulates positive RGB contributions in 20-fractional-bit unsigned integers with saturation just below 4096 per channel. This avoids execution-order dependence and limits the precision of very faint or intense contributions. Photons follow at most ten events subject to the bounce limit. Receiver-space kernels use a 3.5 pixel footprint and reject other objects. The estimate covers visible diffuse receivers, one dielectric medium at a time, and excludes caustics originating at emissive meshes, HDR and softbox sources. Concentrated highlights can retain noise. The still example's `no-caustics` restores straight glass shadow visibility.

With `Settings.temporal` and denoising enabled, Cinema uses a four-sample prior estimate from the preceding layer-local frame. The filter reprojects triangle coordinates through object and camera motion. It rejects silhouette changes, disocclusions, large motion, mismatched normals and abrupt changes in light. The blend is capped at 20 percent. The initial frame and active thin lens bypass history. No hidden playback state is required for a seek or cache miss. Use `no-temporal` in the still example to isolate spatial filtering.
