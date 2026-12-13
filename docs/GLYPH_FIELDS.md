# Sampled glyph distance fields

Earlier validation details identify the source and measurement scope.

## Authoring and compatibility

`Content::GlyphField { field: GlyphField }`, serialized with `type: "glyph_field"`, combines one immutable shaped-text field with an ordered, animated circle field. It can supply an ordinary layer source or mask. It owns its text descriptor directly; it does not refer to an arbitrary rendered layer.

`GlyphField` and `GlyphFieldSource` reject unknown fields. Every field in the table is required. The reused `LiquidBlob.animations` list retains its existing optional empty default.

| Field | Contract |
| --- | --- |
| `glyph.text` | Existing bounded text admission, including Unicode shaping and pinned fallback rules. Empty or whitespace text is allowed. |
| `glyph.font` | An existing declared font ID resolved from immutable captured font bytes. |
| `glyph.size` | Positive finite local font size within existing text/coordinate limits. Native shaping uses `size / texel_size`. |
| `glyph.max_width` | Positive finite local wrapping width. Native shaping uses `max_width / texel_size`. |
| `glyph.alpha_threshold` | Integer `[1,255]`; foreground means completed canonical A8 alpha is greater than or equal to this value. |
| `glyph.texel_size` | Finite `[0.5,4]` local units per native sample, denoted `h`. |
| `glyph.distance_range` | Finite `[2,128]` local truncation range, denoted `R`. |
| `blobs` | Zero to 32 existing `LiquidBlob` values, with finite centers, strictly positive radii and admitted X/Y/radius tracks. |
| `operation` | `union` or `intersection`, applied once between the glyph and aggregate circle fields. |
| `smoothness` | Finite `[0,128]` local smoothing width, denoted `k`. |
| `soft_edge` | Finite `[0,64]` full local coverage-transition width. Zero selects hard coverage. |

Always require `R >= k + soft_edge/2 + 2*h`, including the zero-blob case. Generated size/width schemas use `exclusiveMinimum: 0`; semantic validation also checks finite values, fonts, tracks and the cross-field range margin. Native size/wrapping limits apply after division by `h`, so a semantically admitted descriptor may still exceed renderer raster/work limits.

Scene14 admits glyph fields. Scene1–13 reject the variant recursively, including masks, inactive nodes and unused definitions; programmatic scenes have the same version gate. The preceding sixteen published scene/authoring/catalogue contracts remain unchanged. Scene13 lookup uses its independent snapshot; current 14 generation is checked against the new independent [Scene14 snapshot](../schema/scene-v14.schema.json),87,429 bytes, SHA256 `f59342d96ed60ebf85c9b0860214531ae6c869c12ff26ea18845e2e2f5e76237`. There are now seventeen published contracts; private source 1 wire and root lock remain unchanged. Publication provenance records the pinned debug export and byte comparison.

Strict `PixelCanvas` owners reject GlyphField. `text_motion` and karaoke remain Text-only. Frozen source 1 rejects GlyphField recursively without widening its private wire types; Compiler 1 remains sixteen capabilities with Scene10 output. The [style catalogue](STYLE_RECIPES.md) includes the `GlyphDistanceField` runtime capability. The complete `liquid-motion` recipe remains **planned**, with recipe, sequence, benchmark and human-review fields pending. Runtime availability does not admit Scene14 syntax into authoring 1.

## Immutable native mask

Preparation reuses the existing pinned `TextLayoutCache` and shaping snapshot with an explicit native-resolution text key. It creates no fabricated Text layer, replacement shaping stack, system-font lookup or later asset reopening. Output placement, layer paint, masks and effects do not enter the static glyph mask.

The native rectangle encloses retained bitmap bounds and their bilinear sampling footprints, including overhangs and fractional positions. Each side receives a checked `ceil(R/h) + 2` padding. Native sample `(i,j)` lies at local `origin + (i,j)*h`; `origin` is the center of the first padded native sample.

Neutral glyph alpha is inverse-bilinearly sampled with transparent bitmap borders and accumulated by source-over in the original glyph order. For each contribution `a`, completed alpha changes as `dst = a + dst*(1-a)`. Only after all overlaps, compute `A8 = round(clamp(dst,0,1)*255)` once, then threshold. Max, additive alpha, per-glyph rounding and per-glyph thresholding would define different geometry.

Any mask with no foreground after this threshold has a canonical constant `+R` payload. Whitespace is one case; threshold 255 may also erase non-whitespace thin antialiased glyphs. The empty payload is one scalar at a canonical unit grid/origin. Its original full construction sample/visit counts remain charged. Padding and native bounds are admitted before thresholding, so an empty result cannot hide excessive source work.

Native hinting and thresholding depend on `h`. This field does not promise an unchanged legacy Text raster when resolution changes. A shaped glyph is also not a Unicode scalar count: for example, the pinned shaper composes A plus acute in `İş\nÁ` into one visible glyph.

## Exact discrete transforms and approximate signed proxy

For binary seed set `S`, the discrete squared transform is `D(p) = min(q in S) ((px-qx)^2 + (py-qy)^2)`. Preparation runs exact separable row/column transforms for foreground and background. Integer envelope breakpoints use checked arithmetic and Euclidean floor division; ties prefer the earlier candidate. Unreachable candidates are skipped, and every all-unreachable one-dimensional line stays unreachable until another pass supplies a finite candidate. A sentinel is never used as an ordinary parabola cost.

Stored native values are `clamp((sqrt(D_foreground) - sqrt(D_background))*h, -R, R)`, converted to f32. Inside is negative. There is no hidden half-pixel correction. Every nonempty field verifies background on the binary outer border and bitwise `+R` on its scalar outer border. An unreachable production result after valid padding is an error.

The squared transforms are exact on the declared sample lattice. Their signed difference, f32 storage and bilinear interpolation form an **approximate sampled-mask distance proxy**. They are not exact distance to original glyph outlines or native pixel-square boundaries. Across adjacent opposite-class sample centers, values change from `-h` to `+h` over distance `h`, giving interpolated slope 2 there. This approximation affects local softness and smooth merging; it must not be presented as a metric vector SDF.

CPU and WGSL return `+R` outside the scalar rectangle, and otherwise bilinearly interpolate four values, clamping upper neighbors at the last valid sample. Bounds are tested before integer conversion or indexing. The exact positive border makes this finite-field extension continuous. The range margin keeps truncation beyond the visible smoothing/coverage band.

## Circles, clocks and final coverage

The source evaluates circle tracks on the layer-local rational sample. Without an explicit timeline, that sample is the owning visual's time; `start_frame` gates visibility and does not subtract time. An explicit timeline can remap the source sample. A mask evaluates tracks on its owning visual clock, independently of source remapping, matching existing liquid behavior. Nested playback, shutter samples, holds and large frame indices keep the existing exact clock arithmetic. Centers and radii remain f64 until renderer preparation.

For `k = 0`, smooth minimum is ordinary `min`. Otherwise it is `smin(a,b,k) = min(a,b) - (k/4)*max(1-abs(a-b)/k,0)^2`. Fold circles in original authored order, then combine the aggregate with the glyph exactly once: union uses `smin(glyph,circles,k)`; intersection uses `-smin(-glyph,-circles,k)`. Smooth minimum is nonassociative, so sorting circles or merging each separately with the glyph changes the result.

Zero blobs explicitly means glyph-only for either operation. Prepared metadata canonicalizes its irrelevant operation and smoothing to the same identity; authored bounds/range validation still applies. This is an optional-operand convention, not set-theoretic intersection with an empty set.

Each device pixel samples the four quarter positions `(0.25,0.25)`, `(0.75,0.25)`, `(0.25,0.75)` and `(0.75,0.75)`. Sample circle distance is `sqrt(dx*dx + dy*dy) - radius` in the same local units as the glyph field. Hard coverage is 1 when `d <= 0`; otherwise use `clamp(0.5-d/soft_edge,0,1)`. Average the four coverages into a neutral linear-premultiplied `[coverage;4]` source. Existing color/gradient, effects, mask and once-only whole-layer opacity retain their ordinary order.

## Prepared coordinates and identity

For a nonempty grid, preparation subtracts its common local origin in f64 from both inverse placement and evaluated circle centers before rounding to f32. It also precomposes native-cell division into a direct device-to-grid matrix. WGSL never subtracts a huge layout origin from a rounded local point. Empty fields may rebase around the first circle center; their unused grid map canonicalizes to identity.

Admission includes final coefficient rounding plus a `gamma3` multiply/add error estimate over the whole viewport. The native map allows at most 1/16 cell error. The local map uses the effective grid cell size divided by 64; circle center/radius rounding and norm arithmetic must fit its cell-size/16 allowance. Empty payloads use their canonical unit grid for those numeric bounds. Inputs also have a bounded finite local norm domain. Signed zero and f32 subnormals canonicalize to zero; a collapsed radius or unsupported numeric range fails with `RenderError::GlyphFieldDynamicRange`. These are admission rules, not a universal byte-parity theorem near hard cutoffs.

The immutable native digest hashes actual scalar bits, dimensions, range, cell/origin and empty state. `OnceLock` computes it once, avoiding a complete scalar-plane scan for each dynamic key. Prepared identity adds actual rounded matrices, target dimensions, ordered circles, effective operation, smoothing and softness. It does not hash raw output frame numbers or future track knots. Font/input identity and dormant-source admission precede frame-cache reuse. Glyph metadata has no random seed; existing conservative owner-seed frame-key policy remains intact.

## Work, memory and GPU execution

| Scope | Bound or accounting rule |
| --- | --- |
| Native field | At most 2048 samples per axis and 1,048,576 padded samples. |
| Declared native sources | At most 4,194,304 native samples, 16,777,216 native glyph-pixel visits and 1,000,000,000 preparation-model units, including masks and unused definitions. |
| Active exposure | The same native-sample/visit ceilings, counting every source/mask/instance/shutter visit even when a prepared Arc is reused. |
| Field cache |32 MiB and 64 entries, including controls, grids, current dynamic plans and bounded scratch. The retained reserve stays active after allocation/eviction. |
| Prepared exposure | Shared 128 MiB; actual native-grid Arc identity and dynamic-plan Arc identity are charged separately. |
| GPU ownership | Shared 1 GiB renderer-owned estimate including targets, retained allowances, device/host metadata capacities and pending upload staging. This is not measured VRAM or process RSS. |

Per visit, the conservative model is `64*N + 64*G + 1024*C + 4*P*(32 + 64*B)`, where `N` is full padded construction samples, `G` admitted native bitmap-footprint visits, `C` retained shaped-glyph count, `P` target pixels and `B` evaluated circles. Add existing active filter/owner/brush work under a combined 1,000,000,000 ceiling when glyph fields are present. Earlier glyphless/brushless admission behavior remains separately scoped. Remaining native counts, visits, model work and bytes are checked before new native construction; cached visits still spend those allowances. The weights are admission units, not measured GPU instructions or timing.

Construction reserves simultaneous full-grid capacities before allocation: float coverage `4N`, threshold seeds `N`, foreground/background squared grids `4N + 4N`, scalar output `4N`, plus at most 64 KiB line scratch and bounded object/control storage. The `17N` grid workspace is at most 17 MiB at the native cap. Cache eviction makes room for old retained cache state plus construction; actual capacities are checked. The numeric cache retains no additional shaped-layout Arc. Existing shaped-layout cache/old-new resources keep their separate renderer allowance. PreparedFrame ownership continues to charge grids/plans retained after cache eviction.

The GPU uploads one numeric storage buffer: a 128-byte header, 16 bytes per circle and 4 bytes per scalar value. Its trusted WGSL kernel performs real scalar sampling, circle geometry, combination and coverage in one whole-target dispatch. Uploading this immutable field is font preprocessing; no CPU final coverage surface is uploaded. Shared graph metadata ordering covers source, mask and nested consumers through `GlyphFieldPrepare`, `GlyphFieldUpload` and `GlyphFieldPaint`. There is no per-circle full-frame dispatch or additional coverage readback.

Host/device capacities and the largest pending linear/indexed/brush/glyph upload staging copy share admission. Changed uploads drain earlier submissions, including upload-without-dispatch paths; replacement/growth releases old storage and verifies actual capacity before queue writes. The same slots can serve changing fields, masks, ordinary assets and indexed/brush workloads without assuming the previous upload was drawn.

`PreparedFrame::glyph_field_stats()` exposes read-only `GlyphFieldPreparationStats`: `native_sample_visits`, `glyph_pixel_visits`, `glyph_field_model_work`, `filter_model_work`, `unique_prepared_plans` and `unique_native_fields`; absent active fields return `None`. `glyph_field_digest(sample_index, scoped_key)` exposes actual prepared identity. These counters are models and ownership counts, not utilization, kernel timers or VRAM.

## Verification evidence

Historical glyph field validation retains its source and measurement scope.

See ADR0024 for the decision and alternatives.
