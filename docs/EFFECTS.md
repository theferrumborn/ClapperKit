# Materials, liquid fields and trusted effects — scene v9

Scene v9 extends the existing CPU reference and Metal renderer with source effects, an isolated backdrop compositor, animated liquid geometry, host-registered kernels and optional root dithering. It keeps linear-light premultiplied float surfaces throughout nested rendering. Proper temporal shutter integration remains an open original-goal requirement; these effects do not provide motion blur. Full style/reference coverage and external human animation review also remain open.

## Current built-in RGB split

The trusted default registry also contains `rgb-split-linear-v1`, a static
horizontal channel split with one integer `offset_px` parameter from 0 through
32 output pixels. For each pixel, red comes from the left sample, green from
the center, and blue from the right sample; samples clamp within the same row.
Alpha is the maximum of the three sample alphas, preserving premultiplied color
coverage. Offset zero is an identity for valid premultiplied input. The paired
Rust and WGSL implementations operate on linear premultiplied surfaces; the
scene supplies only the registered ID and parameter, never executable code.
Adding a built-in changes the registry fingerprint, so previous frame-cache
keys are invalidated even for scenes that do not use this effect. This fixed
split is not animated tape tracking or dropout.

## Current built-in tape tracking

`tape-tracking-v1` is selected with the trusted kernel ID
`tape-tracking-v1` and four integer parameters: maximum horizontal shift
(0–32 pixels), band height (1–64 pixels), dropout threshold (0–256), and
segment width (1–128 pixels). A deterministic wrapping-u32 hash combines both
32-bit halves of seed and held effect tick with the row band and segment. A
band selects one integer horizontal shift in the inclusive signed range,
clamped to its own row. Independently selected output-space segments have RGB
set to black while preserving the shifted source alpha when the low eight hash
bits fall below the threshold. Threshold zero disables dropout; 256 selects
every segment. Zero shift and zero threshold preserve the input. `seed`,
`hold_frames`, and owner/layer clock are the existing kernel effect fields.
This is an authored bounded stylization, not a physical analog tape model.
It does not generate chroma noise, rolling sync loss, head switching, or sound.

The fixed Rust and WGSL implementations are registered by trusted host code;
scene documents cannot supply executable programs. Adding this built-in changes
the registry fingerprint and invalidates all older frame-cache keys, including
keys for scenes that do not use it.

## Built-in halftone, vignette and CRT scanlines

Three additional trusted kernels are registered in the default host registry with
paired linear-light Rust CPU and WGSL GPU implementations:

- `halftone-dots-v1` takes four integer parameters: `cell_size_px` (2–32),
  `angle_deg` (0–90), `contrast` (1–200 percent), and `invert` (0 or 1). It
  projects each pixel center onto a rotated screen grid, converts Rec.709 linear
  luminance to dot radius, anti-aliases the circular dot edge across one pixel,
  and writes monochrome ink premultiplied by the original source alpha.
- `vignette-linear-v1` takes three integer parameters: `strength` (0–100
  percent), `inner_radius` (0–100 percent of half-canvas), and `outer_radius`
  (10–150 percent of half-canvas). It smoothly darkens RGB toward the frame
  corners while preserving alpha. `strength` zero is an exact identity.
- `crt-scanlines-v1` takes three integer parameters: `line_period_px` (2–16),
  `darkness` (0–100 percent), and `flicker` (0–30 percent). It modulates rows
  with a cosine scanline wave and deterministic per-tick flicker while
  preserving alpha. Zero `darkness` and zero `flicker` is an exact identity.
- `film-grain-v1` takes three integer parameters: `strength` (0–100),
  `grain_size_px` (1–8), and `midtone_weight` (0–100 percent). It applies
  deterministic cell-clumped luminance-weighted grain with smooth shadow
  rolloff (suppressing near-black salt-and-pepper noise on dark linear
  backgrounds) across RGB while preserving alpha. Zero `strength` is an exact
  identity.
- `chromatic-aberration-v1` takes two integer parameters: `strength_px` (0–24)
  and `falloff` (10–200 percent). It shifts red outward and blue inward
  radially from the frame center proportional to normalized radial distance,
  taking the union alpha across channels. Zero `strength_px` is an exact
  identity.
- `duotone-v1` takes eight integer parameters: `shadow_r`, `shadow_g`,
  `shadow_b`, `highlight_r`, `highlight_g`, `highlight_b` (each 0–255),
  `contrast` (50–200 percent), and `mix` (0–100 percent). It maps Rec.709
  luminance between the shadow and highlight colours and blends with the source
  by `mix`. Zero `mix` is an exact identity.
- `page-curl-v1` takes four integer parameters: `progress` (0–100 percent),
  `angle_deg` (0–360 degrees), `curl_radius` (5–100 percent of quarter minimum
  dimension), and `shadow` (0–100 percent). It performs a 2.5D cylindrical page
  peel with bilinear sampling, curved paper-underside shading, and cast drop
  shadow. Zero `progress` is an exact identity.
- `wave-warp-v1` takes four integer parameters: `amplitude_px` (0–80),
  `wavelength_px` (8–400), `speed` (0–100), and `direction` (0 horizontal ripple,
  1 vertical ripple). It is time-dependent and bilinearly samples a smooth
  sinusoidal displacement field. Zero `amplitude_px` is an exact identity.
- `perspective-tilt-v1` takes four integer parameters: `tilt_x` (−60–60 degrees),
  `tilt_y` (−60–60 degrees), `fov` (20–120 degrees), and `zoom` (50–200 percent).
  It projects the layer onto a 2.5D tilted plane via exact inverse ray-plane
  intersection with bilinear sampling and anti-aliased edge feathering. Zero
  `tilt_x`, zero `tilt_y`, and `zoom` 100 is an exact identity.
- `agx-tonemap-v1` takes four floating-point parameters: `exposure` (−4–4 EV stops),
  `contrast` (0.5–2.0 look power), `saturation` (0.0–2.0 Rec.709 chroma scale),
  and `mix` (0.0–1.0 blend with the original linear input). It applies the AgX
  inset matrix, log2 sigmoid highlight roll-off, optional punchy look grading,
  and outset linearization while preserving alpha and pure black. Zero `mix` is
  an exact identity.
- `god-rays-v1` takes six floating-point parameters: `sun_x_pct` (0–100),
  `sun_y_pct` (0–100), `threshold_pct` (0–100), `exposure_pct` (0–200),
  `decay_pct` (50–99), and `density_pct` (10–200). It marches 28 radial samples
  from each pixel toward the light origin, accumulating bright highlights with
  exponential decay. Zero `exposure_pct` is an exact identity.
- `anamorphic-flare-v1` takes six floating-point parameters: `threshold_pct`
  (0–100), `width_px` (2–96), `intensity_pct` (0–200), and RGB tint channels
  `tint_r`, `tint_g`, `tint_b` (0–255). It extracts bright highlights across a
  horizontal multi-tap streak and adds tinted anamorphic lens flare. Zero
  `intensity_pct` is an exact identity.
- `color-grade-v1` takes eight floating-point parameters: `exposure_ev`
  (−4–4 EV), `contrast` (0.5–2.0), `saturation` (0–2.0), `temperature`
  (−1–1 warm/cool), `tint` (−1–1 green/magenta), `shadows` (−0.5–0.5),
  `highlights` (−0.5–0.5), and `mix` (0–1.0). Zero `mix` is an exact identity.
- `lut-3d-v1` takes two parameters: integer `preset` (`0` identity, `1`
  `teal_orange`, `2` `kodak_warm`, `3` `noir`, `4` `cyber_neon`) and `mix`
  (`0–1.0`). Zero `preset` or zero `mix` is an exact identity.

## Wire and compositing contract

The [v9 schema](../schema/scene-v9.schema.json) adds `drop_shadow`, `bloom`, `grain`, `displacement` and `kernel` to `Layer.effects`; `Layer.backdrop`; `Content::LiquidField`; and root `Scene.output`. Strict readers reject new keys/features under versions1–8, including present null/default v9 fields. Frozen older schemas remain unchanged. Explicit migration to9 preserves prior data without adding effects or output changes; older migration targets refuse v9 input. Composition definitions do not accept root output settings.

A layer executes in this order:

1. Paint its source into an owner-sized linear premultiplied layer surface.
2. Apply `effects` in declaration order, using owner-output pixel coordinates.
3. Apply the independently placed inline mask, its opacity and inversion.
4. Apply layer opacity once while compositing into the owner's lower-sibling accumulator.

With `backdrop`, step4 uses the replacement rule below. A completed child composition stays float, then receives the parent instance's ordinary transform/effects/mask/opacity. A child sees its own lower siblings. It cannot blur or refract its parent's accumulator. Native visual viewports clip; effects do not enlarge them. Intentional zero-area sources retain lazy transparency, and empty masks retain their existing inversion semantics.

All authored RGBA colors are straight sRGB. The renderer decodes RGB to linear and premultiplies by alpha before effect math. Below, `C=(p,a)` is a premultiplied source, `over(A,B)` means B over A, and `Gσ` is the normalized separable Gaussian with transparent exterior and radius `ceil(3σ)`. Sigma is measured in owner-output pixels, after source placement. New scalar effect parameters reach CPU/Metal arithmetic as f32; authored bounds remain validated before rendering.

## Source effects

| Effect | Required data and defaulted data | Meaning |
| --- | --- | --- |
| `drop_shadow` | `offset:[dx,dy]`, `sigma`, `color` | Blurred/shifted current-source alpha casts a colored shadow behind that source. |
| `bloom` | `threshold`, `knee`, `sigma`, `intensity` | Extract straight linear highlights, blur their premultiplied RGBA and add bounded SDR emission. |
| `grain` | `amount`; `seed:0`, `hold_frames:1`, `clock:"owner"`, `chromatic:false` | Deterministic noise changes straight linear RGB while preserving alpha. |
| `displacement` | `amplitude_px:[x,y]`, `cell_size_px`; seed/hold/clock as above, `edge:"transparent"` | A deterministic smooth two-component noise field warps a snapshot's RGBA together. |
| `kernel` | `kernel` ID, `parameters` array; seed/hold/clock as above | Select a previously registered trusted Rust/WGSL implementation. Shader source is absent from scene data. |

For a shadow, `b(x)=Gσ(a)(x−offset)`. Decode/premultiply shadow color K, form `S=K*b`, then `C'=over(S,C)`. A positive offset shifts the shadow positively. `sigma:0` still produces a hard shifted shadow and requires an immutable neighbor snapshot. A transparent shadow color is an identity. Legacy `glow` deliberately keeps its prior `sigma:0` identity behavior; `blur` zero is also an identity.

Bloom uses `L=dot(p/a,[.2126,.7152,.0722])` when a>0. Threshold and knee are rounded to f32; a result that is zero or subnormal is explicitly canonicalized to zero on both backends, avoiding device-dependent subnormal flushing. With a positive canonical knee, let `u=clamp((L−threshold+knee)/(2*knee),0,1)` and `m=u²(3−2u)`. At zero raster knee, use the hard step `L>=threshold`; zero-alpha pixels extract zero. Extract `E=(p*m,a*m)`, blur all four channels and multiply by intensity to obtain H. Let `h=clamp(H.a,0,1)`, `A=a+h*(1−a)`, and `RGB'=min(p+H.rgb,A)`. Alpha is A. This explicit SDR additive model brightens opaque interiors and creates exterior halos while retaining RGB≤alpha. It does not implement HDR energy conservation or physical lens optics. Intensity0 is an identity; sigma0 still extracts and emits.

Grain uses `seed=visual.seed XOR effect.seed`. Its full u64 seed and u64 tick are split into low/high u32 halves. Sequential wrapping-u32 folding starts at `0x6d2b79f5` and folds `[seedLow,seedHigh,tickLow,tickHigh,x,y,channel]` through this avalanche:

```rust
// Multiplication wraps identically in the Rust reference and trusted WGSL.
value ^= value >> 16;
value = value.wrapping_mul(0x7feb_352d);
value ^= value >> 15;
value = value.wrapping_mul(0x846c_a68b);
value ^= value >> 16;
```

The noise value is `(hash>>8)/16777215−.5`. Monochrome grain shares channel0 noise across RGB; chromatic grain uses channels0,1,2. For a>0, `p'=clamp(p/a + amount*noise,0,1)*a`; alpha stays a. Zero-alpha output is zero. Amount0 is an exact identity.

`clock:"owner"` uses the visual's already-mapped composition frame; `clock:"layer"` uses the layer-local frame. `tick=floor(selectedClock/hold_frames)` uses integer division, preserving time above2^53 and both halves of u64. Hold must be positive. Reversing a part timeline changes layer-clock fields; changing a child composition clock changes its owner clock. Equal seed/tick/native coordinates reproduce the same field independently of render order.

Displacement samples its field at output center `(x+.5,y+.5)/cell_size_px`. Four lattice hashes per component produce values in [−1,1], interpolated first in x and then y with `t²(3−2t)`. It samples the immutable current layer bilinearly at `center + amplitude_px*field`; texel centers are at integer+.5. Exterior taps contribute transparent zero for `edge:"transparent"`; `"clamp"` clamps to edge texel centers. All four premultiplied channels follow the same coordinates. Both amplitudes zero are an exact identity. This is a generated field, not an external displacement-map/color-space contract.

## Backdrop glass

`Layer.backdrop` is `{sigma,tint,refraction?}`. Refraction uses the same displacement configuration, clocks, seed folding and edge modes as the source displacement effect. For example:

```json
{
  "sigma": 3.0,
  "tint": [0.7, 0.85, 1.0, 0.12],
  "refraction": {
    "amplitude_px": [2.0, -1.0],
    "cell_size_px": 12.0,
    "seed": 27,
    "hold_frames": 2,
    "clock": "owner",
    "edge": "clamp"
  }
}
```

After source effects and inline masking, let `m=clamp(layerAlpha*layerOpacity,0,1)` and let D be the current lower-sibling accumulator. Snapshot D, blur its premultiplied RGBA, optionally refract the blurred snapshot, and put the explicit tint over that sample to obtain F. Write `D'=(1−m)D+mF`. This replacement mix avoids adding another copy of the unfiltered background's alpha. Layer source RGB is ignored at this terminal compositor; it defines coverage only. Color/gradient alpha and source effects can still alter that coverage. The explicit `tint` supplies color.

Mask preparation finishes before the backdrop snapshot so it cannot overwrite the filtered background scratch. Gaussian exterior is transparent; optional refraction edge mode governs sampling of the resulting blurred snapshot. Multiple glass layers follow normal painter order, each observing previously completed lower siblings. This is a bounded screen-space material, without physical transmission, depth reconstruction or a separate UI runtime.

## Animated liquid geometry

Liquid is a distinct source/mask primitive:

```json
{
  "type": "liquid_field",
  "field": {
    "blobs": [
      {
        "center": [0.0, 0.0],
        "radius": 24.0,
        "animations": [
          {"property": "x", "keyframes": [{"frame": 0, "value": 0.0}, {"frame": 60, "value": 40.0}]}
        ]
      },
      {"center": [42.0, 0.0], "radius": 18.0}
    ],
    "smoothness": 16.0,
    "soft_edge": 1.0
  }
}
```

The shared scene tree evaluates blob center/radius tracks on the source's layer-local frame, or on the owner frame for an inline mask. Tracks use the existing keyframe/easing evaluator, hold endpoints, reject duplicate properties and count toward the aggregate keyframe budget. The result is canonical finite f32 geometry, with a strictly positive representable radius, before frame-cache lookup. Intentional empty sources/masks and expired children retain lazy evaluation behavior.

At a local point q, each circle has signed distance `di=length(q−center_i)−radius_i`. Fold circles in author order. For smoothness k>0, `h=max(k−abs(d−di),0)/k` and the union becomes `min(d,di)−h²*k/4`; k0 is ordinary minimum. The fold order matters because smooth union is nonassociative. Distance evaluation handles far-field and tiny-placement arithmetic without allowing nonfinite coverage to become visible.

Before raster coverage, CPU and GPU prepare the same binary normalization of the canonical field and output-to-local inverse. The exact common power-of-two factor scales centers, radii, smoothness, soft edge and inverse coefficients together, preserving the field's intended coverage. Gradient geometry and its linear length/radial radius participate in range admission too, so a long gradient cannot overflow merely because the field needs a large scale. GPU gradient coordinates/lengths use that same factor; CPU gradient math keeps the mathematically equivalent original coordinate space.

Preparation admits a factor only when all nonzero operands are at least2^-100 and field/gradient constants plus the conservative mapped viewport extent are at most2^60. The lower margin leaves26 exponent bits above the f32 subnormal boundary for quarter-pixel mapping and distance cancellation. Safe ordinary inputs retain factor1 and their original bits; otherwise choose a feasible binary exponent near unit maximum. If no factor spans this shared160-bit range, both backends return typed `LiquidDynamicRange` rather than silently flushing a visible tiny shape to a full panel. This is a renderer arithmetic-domain limit, distinct from scene keyframe/blob validation. The supported tiny-local/large-rig case includes radius1e-37 under a1e38 placement, which remains an approximately10-output-pixel circle.

Coverage averages four samples at output `(x+.25,y+.25)`, `(x+.75,y+.25)`, `(x+.25,y+.75)`, `(x+.75,y+.75)`, mapped through the complete source/mask inverse, including rig/camera placement. Each sample is `clamp(.5−distance/soft_edge,0,1)` for positive soft edge, or the hard inside test `distance<=0` at zero. Soft-edge width is in local field units. Paint/gradient modulation uses the existing source-coordinate rules. This four-sample SDF coverage is not the vector renderer's exact polygon-area model. No per-blob target is allocated.

## Root output dithering

Opt in with root `"output":{"dither":{"type":"ordered_bayer8"}}`. Absence, null output or absent/null dither keeps the prior quantization path. Dither runs only after the root float image is complete, after linear unpremultiplication and sRGB transfer. Children never dither or encode.

For encoded value v in [0,1], `threshold=(Bayer8[x%8,y%8]+.5)/64`; select RGB code `floor(v*255+threshold)`, clamped0–255. One spatial rank is shared across RGB to preserve neutral channels. Alpha keeps nearest-half-up quantization. Enabled dithering explicitly writes RGB0 whenever the encoded alpha byte is0. The pattern is time-invariant. It changes byte selection; it is not a claim that every image improves perceptually.

## Trusted host kernels

The default registry includes `posterize-linear-v1`, whose single integer `levels` parameter ranges2–256. It quantizes straight linear RGB to `levels` equally spaced values using nearest-half-up, then premultiplies by unchanged alpha. Scene example: `{"type":"kernel","kernel":"posterize-linear-v1","parameters":[5]}`.

An embedding Rust application may construct a `TrustedKernelRegistry::builder()` (or `builder_with_builtins()`), call `register(KernelSpec,wgsl_body,CpuKernel)` or `register_wgsl_shader(KernelSpec,wgsl_body,Option<CpuKernel>)` (which runs `validate_custom_wgsl` to check the `fn kernel_pixel` signature, forbid extra bindings/entry-point overrides, and reject unbounded `loop`/`while` constructs), and freeze it with `build()`. `TrustedKernelRegistry::list_specs()` enumerates all registered kernel descriptors in deterministic ID order. The builder starts empty. `RendererInputs::load_with_kernels` / `load_with_limits_and_kernels` and `Project::open_with_kernels` / `open_with_limits_and_kernels` accept the immutable Arc registry. This is explicit host-code authority. The fourteen CLI/MCP operations accept IDs and typed numeric data; they do not register programs, shader text, include paths, shell commands or native libraries. An unknown ID, including in an unused definition, or a descriptor-invalid parameter fails input admission. A reused renderer and frame-cache lookup recheck the scene's kernel selections.

The Rust callback receives `KernelContext {width,height,seed,tick}`, an immutable `&[[f32;4]]` snapshot, a separate mutable output slice and numeric parameters, returning `Result<(),RenderError>`. CPU output is cleared first. A static descriptor receives tick0; its seed is still significant. After execution, each nonfinite channel becomes0; alpha clamps to [0,1], and RGB clamps to [0,alpha]. WGSL sanitation classifies exponent bits instead of relying on arithmetic NaN comparisons. [WGSL floating-point rules](https://www.w3.org/TR/WGSL/#floating-point-accuracy) permit differences from strict IEEE arithmetic, including subnormal handling; the shared sanitation policy does not promise that arbitrary overflowing or invalid intermediate expressions produce matching CPU/GPU bits. Host authors must provide matching CPU/WGSL behavior and change `cpu_version` whenever native callback behavior changes. Function addresses are not a portable code identity.

WGSL body ABI `rve-trusted-kernel-v1` defines `fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32>`. The engine supplies its compute entry and sanitizes each returned pixel by the same policy. A body can read the immutable source for neighborhood operations. Bindings are fixed:

| Binding | Resource |
| --- | --- |
| group0/binding0 | Read-only storage `kernel_input: array<vec4<f32>>` |
| group0/binding1 | Read-write storage `kernel_output: array<vec4<f32>>` |
| group0/binding2 | 96-byte uniform `kernel_context` |

The uniform contains width/height/seedLow/seedHigh/tickLow/tickHigh/reserved0/reserved1 at byte offsets0–31, then `parameters:array<vec4<f32>,4>` at32–95; unused parameters/reserved words are zero. Parameter i is `kernel_context.parameters[i/4u][i%4u]`. GPU entry groups are8×8 with dimension checks. Source/target are distinct snapshots; shader validation errors become render errors. Only used kernels compile. A GPU renderer retains at most32 fingerprint-keyed pipelines and one 96-byte kernel uniform in flight, waiting for that dispatch before reusing the transient allocation.

The registry admits at most32 entries, each1–65,536 UTF-8 WGSL bytes and at most16 parameters. Stable IDs/version strings are1–128 ASCII alphanumeric/`.`/`_`/`-` bytes. Parameter names are unique, with finite bounds within±1,000,000 and optional integer enforcement. Declared `work_per_pixel` is1–64. These numeric/source/count checks and fixed resource ABI do not sandbox trusted Rust callbacks or prove a shader's work bound. A host can supply expensive or incorrect code; it is responsible for the declared bounded-work and CPU-reference contract. No untrusted shader-upload or dynamic-plugin runtime is introduced.

## Scratch, budgets and cache identity

Accumulator, layer, scratch A and scratch B are reused for all layer effects in one native visual. Shadow blurs layer→A→B, then samples B; sigma0 copies layer→B. Bloom extracts layer→A, optionally blurs A→B→A, then merges A into the preserved layer. Displacement and host kernels snapshot layer→A before writing layer. Glass snapshots accumulator→A after inline masking, optionally blurs A→B→A, then mixes accumulator+layer-alpha+A. Neighborhood reads never alias the target being written. The graph versions these reads/writes. Only the root encodes/readbacks; trusted kernels do not upload CPU-rendered frames to satisfy the GPU path.

Let P be native owner pixels and `G=2*P*(2*ceil(3σ)+1)` for positive sigma, else0. Default filter admission is 4,000,000,000 work units; default liquid admission is268,435,456. Work is a structural conservative contract, not measured nanoseconds. P is the whole owner whatever the layer's size, because the filter passes run over the owner-sized layer and scratch buffers: Metal dispatches every owner pixel times every tap, and the CPU sweeps the same buffers but skips all-zero spans, so a small layer finishes sooner without changing the worst case. Scene validation sums the work of the layers whose windows overlap and compares the peak with the allowance. Its error states the peak, the frame, the number of filtered layers active there and the largest layer by id. On 1080x1920 the allowance is 482P: one sigma 38 glow (458P) or three sigma 10 glows (366P) pass, while glows of sigma 10, 18, 26 and 30 with six sigma 6 shadows request 3,089,664,000 (1490P) and fail validation. A full-frame layer with a sigma 38 glow, which nearly fills the allowance, previews in about 0.3 s on the CPU backend:

| Operation | Declared work |
| --- | --- |
| Legacy blur/glow | G, retaining prior zero-sigma convention |
| Shadow | G+5P; sigma0 uses6P; transparent shadow uses0 |
| Bloom | G+2P; intensity0 uses0 |
| Grain | P monochrome or3P chromatic; amount0 uses0 |
| Displacement | 13P; both amplitudes0 use0 |
| Any host kernel | 64P, conservatively independent of descriptor's lower declared cost |
| Backdrop glass | G+15P |
| Liquid source or mask | 4P per blob |

Occurrence-weighted composition-DAG admission charges each repeated native instance, uses child dimensions and checks unused definitions too. Existing expanded layer/target/geometry/input budgets still apply. Liquid blobs are limited1–32, smoothness0–4096, soft edge0–64; centers/radii use the existing bounded coordinate rules. Sigma is0–64, shadow/displacement offsets±4096, cell size1–4096, bloom threshold/knee0–1 and intensity0–16, grain amount0–1. All hold values are positive u64. These limits constrain resources rather than seconds of video.

Registry host allocation capacities are counted beside retained renderer inputs/caches. GPU-retained descriptor/shader copies have their own count/metadata bound. Driver-owned compiled pipeline memory is opaque and has no claimed byte-exact bound. Existing CPU/GPU target ceilings remain authoritative. There is no growing per-frame effect history or mutable RNG.

Pixel keys include backend identity, registry fingerprint and root dither selection. The registry fingerprint covers ordered stable IDs, descriptors, exact WGSL/ABI text and explicit CPU version; registration order does not matter. Full project/job identity also includes it. Animated fields key their visual/effect seed inputs, effective held tick and parameters, omitting raw frame/clock selectors when they resolve to the same state. Zero-intensity identities omit their irrelevant time dependencies. Static kernels omit tick while retaining seed. Liquid keys use evaluated canonical blob geometry rather than unobserved future curves. Root and nested lower-sibling state remains in the enclosing visual key, so background changes invalidate glass output.

The focused tests in `cpu.rs`, `fx.rs`, `effects_gpu_tests.rs`, `kernels_tests.rs`, scene effect tests and project cache tests cover these contracts at their stated sizes. They are technical correctness checks; export timing, decoded video evidence, creative quality and human review have separate acceptance records. The original Master Prompt remains active until its full gates pass.
