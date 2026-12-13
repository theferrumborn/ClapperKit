# Indexed pixels, strict pixel canvases and alpha outlines

Earlier validation details identify the source and measurement scope.

ADR0022 records the design decision. Implementation lives in [scene pixel data](../crates/scene/src/pixel.rs), [strict declaration proof](../crates/scene/src/pixel_strict.rs), [shared preparation](../crates/render/src/prepared.rs), [palette/integer sampling math](../crates/render/src/pixel.rs), [CPU passes](../crates/render/src/cpu.rs) and [trusted WGSL](../crates/render/src/composite.wgsl). Source presence/version gates and semantic validation remain necessary in addition to JSON Schema.

## Version and interface boundary

Scene12 adds `Layer.sampling`, `Content::IndexedImage`, `Effect::PixelGrid`, `Effect::PaletteQuantize`, `Effect::AlphaOutline`, `OutputSettings.pixel_canvas` and `Composition.pixel_canvas`. Existing scene versions 1–11 reject these additions, including presence of new optional fields with explicit `null` or default values. Programmatically constructed old-version scenes must pass the same semantic gates. Migration does not automatically turn an old image or owner into a pixel canvas.

Published Scene 1–11 contracts and authoring-format-1 contracts stay frozen. The [copied V1 boundary](AUTHORING_COMPATIBILITY.md) rejects new live content/effect variants and every present `pixel_canvas`, even in identity effects or dormant source branches. A missing live output field converts to `None`. Authoring 1 keeps Compiler 1, sixteen compiler capabilities and Scene10 output; these runtime additions do not introduce Source2 syntax. The existing fourteen MCP tool names remain unchanged. Full recipe/runtime capability acceptance must follow actual evidence rather than this document's existence.

## Raster filters and native indexed assets

`Layer.sampling` independently selects `source` and `mask` filtering. It must select at least one role, and each selected role must have actual raster content: a PNG image, rasterized SVG, indexed image or supported child composition. Source selection never silently changes an independently transformed mask. Existing composition-mask restrictions still apply.

```rust
use rve_scene::{RasterFilter, SamplingModifiers};

// The image source stays crisp while its independently placed mask keeps ordinary interpolation.
let sampling = SamplingModifiers {
    source: Some(RasterFilter::Nearest),
    mask: Some(RasterFilter::Bilinear),
};
```

Ordinary existing image/SVG/child content defaults to bilinear. Indexed content defaults to nearest. Within a strict pixel owner, omitted raster filters resolve to nearest and explicit bilinear rejects. In normal mode explicit bilinear indexed painting is permitted: it looks up four native indices and interpolates their linear premultiplied palette colors. That mode deliberately loses the unmixed-color guarantee.

Normal nearest sampling applies the admitted inverse affine at owner pixel center `(x+0.5,y+0.5)`, then chooses `floor(local_x * native_width / display_width)` and its Y equivalent. Internal texel boundaries choose the higher index. Rectangle coverage and filtering remain separate: ordinary nearest can have fractional exterior alpha at a nonaligned geometric edge. Clamped edge texels receive that separate coverage. Strict sampling uses the integer map described below instead of a rounded floating inverse.

`IndexedImage` reuses `AssetKind::Png`; it is not a custom asset format. Its display `width`/`height` do not change its native decoded dimensions. [The separate decoder](../crates/graphics/src/png_assets.rs) uses the pinned `png` 0.18.1 IDENTITY path and preserves original index identity for color type 3, depths 1/2/4/8 and Adam7 interlace. It unpacks only real row pixels and ignores packed padding bits. The destination starts at zero because the audited sub-byte Adam7 path combines bits into that buffer.

The decoder retains existing CRC/chunk/metadata/sRGB-only/APNG exclusion, exact inflated-scanline and unused-compressed-byte checks, decoder limits and finalization. Before decoder construction it requires a complete PLTE with 1–256 RGB entries, no more than `2^depth`, and indexed tRNS after PLTE with no more alpha entries than palette entries. Missing trailing alpha entries are 255. Every real decoded index must refer to a declared palette entry. The prior malformed four/five-byte PLTE expansion guard remains in the legacy path as well.

The returned immutable image retains native dimensions, one `u8` index per pixel, ordered straight-sRGB RGBA8 palette and `max_index`. Duplicate palette colors remain distinct indices. Declared hidden RGB is retained in asset metadata; prepared zero-alpha lookup colors canonicalize to transparent zero. `Embedded` uses PLTE/tRNS, optionally cycled. `Override` supplies a typed palette and checks `max_index < override_length` without rescanning the native pixels for each instance. Every indexed binding is checked, including inactive layers, masks and unused definitions.

PNG defaults retain a 32 MiB input cap, 16,777,216 native-pixel cap, 64 MiB RGBA/output cap, 1 MiB metadata cap, 64 MiB decoder budget and 192 MiB conservative allocation cap. Indexed decoding retains the existing `8 * pixels + decoder_budget` model and adds retained RGBA palette bytes; it also checks packed/unpacked/palette capacities. These are parser/admission limits, not claims about total process RSS.

Renderer indexed snapshots are pinned in the **shared 256 MiB decoded-asset pool**. Their index/palette capacities and bookkeeping reduce the capacity available to the existing linear-image LRU. Linear entries can evict; immutable indexed entries do not evict merely to rescan inactive bindings on the next frame. If pinned indices plus a requested linear/indexed allocation cannot fit, rendering returns a typed resource error. Active retained index storage also counts against prepared exposure metadata. Original asset bytes and device uploads have their own ownership/accounting scopes.

The GPU receives declared native index bytes and a bounded palette, then performs lookup/paint itself. It does not receive a CPU-rendered indexed frame. Four index bytes share each little-endian storage word; only a final incomplete word needs padding. Nested compositions continue through native linear float surfaces without intermediate readback.

## Palettes, exact classification and cycling

A typed palette has 1–256 straight-sRGB RGBA8 colors in declaration order. Indexed palettes may contain partial alpha. Quantizer and pixel-canvas palettes require opaque entries. The pinned [sRGB-byte table](../crates/core/src/palette.rs), version `srgb8-linear-rgb15-v1`, supplies identical linear-f32 bit patterns and RGB15 values to palette preparation. Legacy arbitrary-float color transfer is unchanged.

`PaletteQuantize` first handles alpha. Alpha at or below zero returns canonical transparent zero. `Preserve` replaces straight color and retains source alpha. `Binary { threshold }` returns zero below its finite threshold in `(0,1]`; equality and higher alpha select an opaque palette entry. It unpremultiplies only surviving nontransparent input, then searches the **fixed base palette**.

Classification minimizes squared Euclidean distance on 15-bit linear RGB. The channel rule is the exact mathematical `floor(clamp(x,0,1)*32767+0.5)` for the represented finite `f32` input. Rust uses bounded integer decomposition and `u64`; WGSL uses two 32-bit words with explicit carries and shift cases. It does not assume matching floating multiply/add rounding or require shader 64-bit integers. Each signed channel difference is squared separately, converted to `u32`, then summed: the maximum sum is 3,221,028,867. A strict less-than comparison leaves equal-distance candidates at the lowest declared base index.

This gives exact conversion/classification **for equal input bits**. Independently rasterized/composited/divided CPU and GPU floats may differ near a palette boundary. Such cases can select different valid members. The strict-root guarantee is palette-code membership and binary alpha, with exact indexed/nearest fixtures checked separately; it is not universal CPU/Metal byte equality for arbitrary float composites or a perceptual color metric.

Cycling permutes the selected base index after classification. For a range starting at `s`, length `L` in 2–256, let `h` be the exact held phase and `v=(h mod L + phase_offset) mod L`. Forward lookup maps an in-range base index `i` to `s+((i-s+v) mod L)`; reverse subtracts `v` modulo `L`. Other entries remain unchanged. Phase offset must be less than length. Indexed paint applies the same mapping directly to its retained source index, without a nearest-color search.

The held phase is `floor(sample_frames * fps.denominator/fps.numerator * rate.numerator/rate.denominator)`, using the full rational `FrameSample` and `u128` arithmetic. Reduction modulo `L` happens before narrowing/upload. Owner and layer-local clocks follow existing nested/reverse/loop timeline mapping. A mask has no independent layer-local timeline, so either cycle clock choice resolves to its owner sample. An owner-final pixel canvas requires owner clock. No floating absolute seconds or raw-frame shader counter drives these cycles.

Prepared cache state includes the effective lookup, selected filter and strict map. Indexed content omits raw rate/clock/tick and unused base-classification colors; quantizers retain fixed base classification plus effective lookup and alpha policy. Equal modulo states and duplicate-color lookup states can reuse a frame. Asset input hashes remain dependencies. The same prepared samples feed key, graph and drawing before a cache hit is allowed.

## Spatial grid sampling

`PixelGrid` reads a snapshot of the already painted/effected owner-sized layer. Cells are integer `[1,4096]` pixels per axis. For each axis, reduce signed origin `o` modulo cell size `c`, then use:

`q = o + floor_div_euclid(p-o,c)*c + floor(c/2)`.

Every destination pixel in that half-open cell copies one source pixel at `q`. Even-sized cells choose the higher center index on a tie. Partial boundary cells use the same formula; there is no hidden last-cell averaging. `edge: transparent` returns zero for an out-of-target selected source, while `clamp` clamps it. Congruent signed origins have the same cache identity. `[1,1]` is bit-preserving identity and omits the pass/state regardless of origin/edge after structural validation.

This is spatial sample selection, separate from channel posterization. It still operates on the full owner-sized layer. Efficient pixel art can instead declare a small native composition and nearest-enlarge it by an admitted integer placement; record that native size in performance results.

## Discrete alpha outlines

`AlphaOutline` reads the generic layer alpha after earlier ordered effects, for text, vectors, SVG/PNG/indexed assets or a child composition. Its integer radius is 0–32 **owner output pixels**; it does not scale automatically with source-local units. There is no new geometric antialiasing, blur, continuous-distance field, canvas enlargement or ROI optimization.

With threshold `t` finite in `(0,1]`, define `B(p)=1` iff source alpha `A(p)>=t`. Outside the framebuffer is background. The exact neighborhood is the discrete Euclidean disk `K_r={(dx,dy) in Z² | dx²+dy²<=r²}`. Dilation `D` is the neighborhood maximum of `B`; erosion `E` is the minimum. Outside ring is `Rout=D*(1-B)`; inside ring is `Rin=B*(1-E)`. `Outside`, `Inside` and `Both` select those rings. Holes remain background and may receive an outside border; small holes may close under dilation.

For original premultiplied color `P`, original alpha `A`, straight-linear outline color `C` and outline alpha `a`:

- Inside uses alpha-preserving tint: `w=a*Rin`, `Pi=P*(1-w)+C*A*w`, with alpha unchanged.
- Outside places a border behind the original source: `Oa=a*Rout`, `Pout=Pi+C*Oa*(1-A)`, `Aout=A+Oa*(1-A)`. For outside-only, `Pi=P`.

Fractional original coverage is therefore preserved for inside tint and source-over is respected outside. Radius 0 and outline alpha 0 skip bit-for-bit; malformed inactive parameters still reject. The actual order is paint → ordered effects → mask → whole-layer opacity once → owner source-over. A layer mask clips its outline. To outline an already masked silhouette, isolate the masked child and apply outline to its parent instance. Parent enlargement can enlarge the child's finished outline; apply it on the parent for parent-owner pixel units.

The baseline scans the finite disk for every target pixel and reuses scratch snapshots. It is not an SDF, a square max filter, a chamfer approximation, a row-interval optimization or a support-bounds ROI pass. The loops also evaluate integer membership in the enclosing square; work units below describe admitted taps/resolve work rather than measured machine instructions.

Thresholding is discontinuous. Normal CPU/Metal rasterization may supply slightly different float alpha near the same threshold, and one changed binary class can affect neighboring inside/outside rings. In the alternate sticker fixture at frames 0/299, a source alpha of `0.49999687` on CPU and `0.50000393` on Metal straddles0.5 at one pixel. An independent 49-site radius 4 oracle matches each backend's three affected outputs with zero observed code error; changing only that central class explains the difference. Equal final no-outline A8 values did not imply equal pre-effect alpha. The precision record preserves this limitation and the unchanged global comparison bound. The normal float path does not promise universal cross-backend outline byte equality.

## Strict owner-final pixel canvases

`pixel_canvas` belongs to the root's output settings or a native child composition. Cell dimensions 1–4096 must divide that owner's actual width/height. After all layers, effects, masks, opacity and composites, the owner samples its final accumulator on the zero-origin grid and quantizes with binary alpha. Quantizing each individual layer would not prove the final palette because source-over/masks can create new colors.

A child finalizer returns native linear-premultiplied float pixels to its parent. At a strict root, CPU writes the selected declared RGBA8 code directly; GPU resolves into a validated `rgba8uint` output texture. Ordinary and strict output formats have separate reusable-resource compatibility. The final root has one byte readback, with no normalized-store/transfer/dither operation after palette selection. Below-threshold output is `[0,0,0,0]`. These integer-surface bytes are declared sRGB codes, not linear floats mislabeled as sRGB.

The exact declared palette/binary-alpha guarantee applies at that owner's finalization point. A strict child sampled/composited by an ordinary parent may subsequently acquire mixed colors; a strict root is required for the final renderer RGBA frame and lossless PNG guarantee. Media alpha flattening, RGB-to-YUV conversion, chroma subsampling and lossy AV1 encoding can change those colors. Independently decoded movies require their own quality measurements and are not certified as exact palette-code output.

Within a strict owner, completed neutral legacy glyph coverage is canonicalized to A8 before tint, gradient, effects or mask application. This matches the existing GPU coverage texture's eight-bit domain for both source text and text masks. Normal CPU text retains its established floating coverage path. An observed 9px glyph had CPU coverage `0.2493174970` and GPU coverage `64/255`; both finally encoded to alpha64, but an earlier binary0.25 effect selected different classes. The strict conversion aligns that pre-effect domain rather than changing the authored threshold. This does not establish universal CPU/GPU classification equality for arbitrary floating composites.

Admission is intentionally conservative:

- Static transform components or Step-interpolated tracks only. Every outgoing animated segment must be Step; the last knot's unused easing is unrestricted. Transform scale components must be nonzero bounded integers, translations cell-aligned and rotation exact multiples of 90°. No epsilon-based near-quarter-turn acceptance or fractional-factor cancellation proof.
- Strict raster display extents must be positive integral full multiples of native dimensions, up to the existing 16,384 extent bound. Placement coefficients, composed cell steps and translations are bounded to 1,048,576 in magnitude. Non-square cell axes are checked under quarter turns/reflections.
- Orthographic cameras only, with bounded positive integral `pixels_per_unit` and zoom, cell-aligned camera coordinates, exact quarter-turn roll and owner center on its cell lattice. The conservative camera proof checks both cell axes for every allowed Step channel combination. Some mathematically equivalent placements reject until a separate broader proof exists.
- Every child sampled by a strict owner must declare its own pixel canvas and nearest raster sampling. Motion paths, glyph transform plans, rig placement/playback/declarations, layer depth, liquid fields and continuous procedural particles currently reject. General vector/text coverage can exist before the explicit final threshold; this is not a promise of integer source-path anchors.
- Nonidentity blur/glow/shadow/bloom/grain/displacement/backdrop materials and custom kernels reject. Proven existing identity cases remain subject to their ordinary structural validation. Explicit bilinear rejects for each raster role.
- If **any** root or declared child pixel canvas exists, even an unused definition, root dither and effective multiple temporal samples reject. A validated zero-width shutter has one effective sample and remains permitted. This is a conservative scene-wide restriction, not merely a root-output-format check.

Preparation revalidates the fully composed owner/camera/source/mask placement for the exact requested sample before cache lookup. Quarter-turn coefficients are built exactly; strict raster lookup uses checked doubled pixel centers and signed integer division, without a floating inverse that can round a native index across a boundary. Invalid declarations, resolved display ratios, lattice overflow and binding errors produce typed diagnostics rather than silently degrading filtering.

## Work, ownership and GPU backpressure

The default aggregate filter-work ceiling is 1,000,000,000 units. Checked admission sums owner-local work, active windows, expanded composition multiplicities and the root exposure multiplier; it does not charge a shared definition as a single instance. New costs for owner pixel count `P` are:

| Operation | Admitted work |
| --- | --- |
| Nonidentity PixelGrid | `2P` snapshot/sample writes |
| PaletteQuantize with `L` colors | `P*(L+32)` candidate/resolve units |
| Nonidentity AlphaOutline | `P*(|K_r|+12)` tap/resolve units |
| Owner-final pixel canvas | `P*(L+34)`, including conservative snapshot/selection even with unit cells |
| Indexed source/mask paint | `P` nearest or `4P` explicitly bilinear lookups, per role |

At 1920×1080, radius 4 has 49 disk sites and 126,489,600 outline units per sample; eight samples need 1,011,916,800 and exceed the default cap even before other work. Radius8 has 197 sites and 433,382,400 units per sample. Radius32 has 3,209 sites and 6,679,065,600 units per sample, so a full-HD call rejects. Radius32 remains useful for small native owners. These are analytical admission examples, not benchmarked throughput. The radius syntax limit does not promise every resolution/shutter combination is renderable.

Prepared exposure/graph metadata retains its 128 MiB cap, including active retained Arc/Vec capacities and palettes. The existing 32 MiB vector cache remains separate. Renderer-owned target/admission accounting retains the 1 GiB ceiling plus adapter buffer/binding/format limits. CPU parser snapshots, shared decoded assets, device slots and staging are distinct counted ownership scopes; process RSS/footprint and opaque graphics allocations require measurement.

The GPU reuses one linear asset slot, one packed-index slot and an 8 KiB palette buffer. The working staging bound reserves those retained slot capacities, **one staging copy of the larger linear/index slot**, the palette buffer and at most 16 MiB of pending small writes. Changed large uploads drain prior submissions, including same-capacity replacements. Palette replacement currently waits as well; small writes drain before the cumulative 16 MiB bound is exceeded. Only a partial final native-index word is copied for padding, rather than a full second CPU index image.

This backpressure can synchronize CPU and GPU and has a real throughput cost. It bounds the implementation's queued-upload model; it is not measured VRAM or a bound on every Vello/driver/OS allocation. Opaque Vello/driver allocations remain outside the renderer-owned estimate. Actual Metal tests cover staging drains, repeated upload without an intervening dispatch, alternating asset slots and same-size ordinary/strict output transitions. Captured release provenance and isolated performance measurements remain separate evidence.

## Checkpoint evidence and remaining acceptance

Focused numeric/indexed PNG/cache/V1 tests and actual Metal dispatch checks have run. Full workspace runs passed 626 default and 685 GPU/decode cases before the strict text correction; the later affected renderer suites passed 186+5 default and 245+6 GPU cases. The subsequent diagnostic-only normal-outline probe passed one case, with 245 filtered out. These overlapping counts describe different source scopes and must not be summed or relabeled as a fresh full-workspace result. Implementation notes preserve initial failures, the correction and the normal precision limit. The fixed-source capture records local binaries and byte-checked build inputs; current pinned MCP stdio passes 16 cases with fourteen tools.

The fresh studies cover both original functional families with two packs each, shuffled seeks, full palette membership and actual retained-window cache behavior. All eight selected strict pixel CPU/Metal frames are byte-identical; all sixteen selected pairs have identical alpha. Two alternate sticker pairs still exceed the unchanged eight-code RGB bound at the documented float threshold. Native geometry, palette/radius/work and upload/readback/admission counters retain their individual report scopes.

The export evidence records four distinct 10-second movies plus two primary repeats: 1800 freshly encoded and independently decoded frames, exact PTS/container timing and byte-identical primary repeat movies. Individual OS sample durations are invalid and their exactness remains null. Isolated export stages and wall/RSS/footprint observations are recorded without a real-time or total-VRAM claim. The twelve selected decoded-code comparisons measure the complete color-conversion/chroma/AV1/OS chain; they do not certify exact decoded palettes, output display transfer or perceptual equivalence.

Four decoded stills received technical AI inspection: layouts and labels remain readable, while coarse glyphs, chroma bleed, block/ringing texture and edge halos remain visible. External human review is unperformed.

These functional clips do not close all fifteen complete style recipes, all eight reference families, high-resolution style benchmarks, sustained long-form/profiling/client/release obligations or external human acceptance.
