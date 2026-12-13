# Rational temporal exposure

This document describes the temporal contract introduced in schema 10 and retained under current default 11. Frozen schema files 1–10 retain their published bytes. Canonical v10 checkpoint evidence records 473 default/521 GPU+decode workspace tests, strict combined all-target Clippy/format, separate application-only releases and 13 pinned-release MCP tests. Both original 90-frame movies fully independently decode with exact PTS and are byte-identical. Those receipts retain their captured source/binary scope. This contract does not complete the original Master Prompt or begin the queued framework extension.

## Root output contract

Set the shutter through the normal root scene JSON or `update_scene` operation. This root-output fragment is valid for schema 10 and 11 documents:

```json
{
  "output": {
    "temporal": {
      "type": "motion_blur",
      "samples": 8,
      "shutter": {"numerator": 1, "denominator": 2},
      "boundary": "clamp"
    },
    "dither": {"type": "ordered_bayer8"}
  }
}
```

`samples` is required and accepts 2–16. The shutter is a rational fraction of one video frame: denominator 1–1024, numerator 0–denominator. `boundary` defaults to `clamp`. Strict parsing rejects unknown fields. Root `temporal` presence, including null, is rejected by versions 1–9; composition definitions have no output settings. Migration to 10 or 11 preserves existing data and enables no exposure setting. Older migration targets reject newer documents.

Absent temporal output and zero shutter width both select one integer sample directly. They allocate no exposure plane and perform no temporal sum, preserving the normal byte-encoding path. Sample-count and shutter validation still apply to a zero-width setting. These are numerical sampling bounds, without a video-duration ceiling.

For output frame f, sample count N, width a/b and index i=0…N−1, the exact sample offset is:

`offset(i) = a * (2*i + 1 − N) / (2*N*b)` frames.

The common grid is at most32,768. Samples are ordered fixed midpoints with equal mathematical weight1/N. Signed i128 construction prevents a negative first-frame offset from wrapping into a large positive clock. Clamp every root position to `[0,duration_frames−1]`, holding the first/last renderable integer state. Duplicate clamped samples retain their weights and work admission. A one-frame scene therefore samples time0 repeatedly. No internal shot boundary is inferred: a centered exposure can straddle a layer cut or activation window.

## Time and timeline semantics

[FrameSample](../crates/core/src/frame_sample.rs) stores a private canonical u64 whole frame plus a reduced u32 fraction. Integral values have the unique fraction0/1. Construction checks carry, zero denominators and overflow; comparisons use integer cross-products. Translation, differences, reverse subtraction and integer cycle remainders preserve exact fractions. Progress conversion subtracts the segment origin before converting a relative ratio to f64, preserving nearby knots above2^53.

Continuous progress uses the nearest representable f64 ratio without epsilon nudges or an artificial next-down bias. An exact rational interior position extremely close to the right knot can round to1 in continuous interpolation. Exact time comparison coexists with finite-precision channel math: large endpoint values followed by compensating cancellation can lose real subpixel differences. The clock contract does not certify exact real-valued geometry under every extreme compensation. Step transitions use exact key bracketing and therefore keep their half-open boundary independently of that rounded continuous ratio.

Existing integer entry points retain their arithmetic order and fast paths. One deliberate correctness fix also applies to old versions: on an extraordinarily wide key interval, a rounded ratio could previously make Step easing switch before its exact next key. Exact key bracketing now holds the left value until that key. This is a Step-boundary bug fix, rather than a claim that every previously buggy wide-interval output remains identical. Ordinary approved CPU golden images remain byte-exact in the scoped checks.

[Timeline mappings](../crates/animation/src/timeline.rs) remain half-open iterations of D integer knots0…D−1. For a fractional within-cycle position u in `[0,D)`, use `h=min(u,D−1)`; normal playback maps to h and reverse maps to `D−1−h`. The last unit interval holds the terminal authored knot. At the exact cycle boundary, enter the next iteration with its existing normal/reverse/alternate convention. Chains preserve the full rational local position and net reverse orientation. Duration1 maps to0.

Layer activation windows remain exact `[start_frame,end_frame)` intervals. Without an explicit timeline, ordinary leaf animation keeps the owner clock; vector content and composition instances retain their existing start-relative origins. A child receives the mapped rational position from its parent and generates no second shutter. Expired children contribute transparent pixels. Masks retain their independent owner clock. Camera clipping and stable depth order are evaluated at each shutter sample.

The sampled paths cover transform/easing channels, motion paths and tangent orientation, vector reveal/morph, camera/depth, named rig poses/expressions and affine shear, liquid-field tracks, shaped-cluster motion and root-cue karaoke. Particle identity/birth/death stay integer/rational and death remains exclusive; analytical position/velocity use fractional age. Particle progress holds at the last authored lifetime knot while physical motion continues through the remaining live fractional interval.

V9 grain, displacement, glass refraction and kernel ABI phase retain their explicit held behavior: `floor(owner_or_local_sample)/hold_frames`, preserving both halves of u64. Hash fields are not interpolated. Static kernel descriptors receive tick0 while retaining seed. [Trusted host authority and the paired ABI](EFFECTS.md) remain unchanged; the same fourteen tools select registered IDs and numeric data.

Scene11 [line boil](LINE_BOIL.md) instead converts the complete rational source-vector or owner-mask sample to a held drawing phase in u128 at its authored rational drawing rate. It does not floor the sample first. Source reverse/loop mapping and independent mask owner time retain their existing meaning. Each shutter sample morphs, boils and flattens its corresponding drawing before rasterization; a phase boundary can contribute distinct held drawings to one exposure. No offset interpolation or additional media frame/readback is introduced. ADR0020, the [Scene11 schema](../schema/scene-v11.schema.json) and [original study](../examples/line-boil-study/README.md) document the independent geometry contract and evidence limits.

## Audio and final media cadence

Root karaoke queries floor the exact fractional video time into the root audio sample clock. Child reversal/looping does not change that root clock. For whole frame w, fraction n/d, FPS p/q and audio rate r, let `A=w*q*r`, `Q=A/p` and `R=A%p`. The floor sample is `Q+floor((R*d+n*q*r)/(p*d))`, using checked u128 operations and a checked u64 result. This quotient/remainder form avoids multiplying the enormous absolute timestamp by an extra denominator. Cue windows stay half-open integer sample intervals.

The audio stream itself is not shutter-integrated. Existing PCM/WAV samples, trims, fades, output sample count and rational video PTS cadence remain unchanged. The media source returns one final RGBA8 frame per integer output index, and rav1e receives that one frame. Shutter samples do not become extra encoded frames or packets. Existing real codec/container limits, including rav1e's per-context frame-counter constraint, remain separate from the renderer's u64 clock and scene duration.

## One preparation for cache, graph and drawing

`Renderer::prepare_frame(scene,frame)` produces a borrowed [PreparedFrame](../crates/render/src/prepared.rs). It retains the ordered sampled trees and the placements, text plans/bitmaps, vectors, particle contours/boundaries and normalized liquid data needed by those trees. The production cache walk and `render_prepared` consume this same admitted state. Feature-text digests come from retained draw plans; cache lookup does not shape a second plan. Legacy glyph snapshots also remain retained across layout-cache eviction.

Preparation validates immutable kernels and sampled derived states before accepting a pixel-cache hit. Full composed text-cluster matrices receive the shared final f32 rank/inverse checks; an independently reproduced CPU/Metal rank-collapse discrepancy now returns typed `TextGeometry` during preparation. The object is tied to its scene, renderer preparation identity and immutable input fingerprint. Renderer input fingerprints cover sorted font/asset IDs and exact bytes plus the installed kernel registry; project/renderer mismatches are rejected. This does not make path-based asset admission a descriptor-relative filesystem sandbox.

Cache identity uses ordered effective sample states with equal weights. It includes admitted placement and vector/particle/text state, evaluated liquid state, masks/backdrop order, effective held phases, final dithering and renderer/backend/device/registry identity. The dependency set is the union across samples, so a briefly active asset contributes even when it is absent at the central integer frame. Empty or expired sources retain their lazy dependency behavior. Raw frame number and an averaged transform are not substitutes for the effective sample vector. Static/held equivalent exposures can reuse pixels; zero width uses the ordinary single-state signature.

The render graph records sample index and exact time on target occurrences. It is built once during preparation and retained through cache lookup and drawing. Graph target/pass strings, Vec growth and writer/dependency bookkeeping reserve space before allocation inside the same128MiB metadata allowance. Reported prepared metadata bytes therefore include conservative graph/control capacity headroom, rather than an observed process heap measurement. Root temporal clear/add/resolve resources are distinct from the current instantaneous accumulator; child accumulators stay private. Neighborhood filters retain snapshot dependencies and children retain linear float surfaces.

## Accumulation, memory and work

CPU and GPU sum unscaled linear-premultiplied RGBA samples in fixed midpoint order, then multiply once by the f32 reciprocal1/N. Only the root owns the additional16-byte/pixel temporal plane. Existing sample/child surfaces are reused one sample at a time. The completed average is unpremultiplied, transferred to sRGB and quantized/dithered once. GPU performs one final color encode/readback; CPU performs one final byte encode. Error paths publish no partial frame/cache entry.

For a moving composition, the GPU can retain up to two unchanged child images in existing root scratch buffers during one exposure. Root compositions must have no masks, filters or backdrops. Flat overlays and plain captions may share the root when their paint uses neither scratch buffer. Text motion, karaoke and custom text layout on a root overlay bypass child reuse. Strict pixel output and compact targets bypass this path. Each retained image must fit its buffer.

When a full child exceeds the slot, the GPU can store a rectangle covering the union of all parent views during the exposure. The bounds include filter neighbors and rounding error. The first draw still needs the full child target. Later draws retain the native sampling coordinates and read from the packed rectangle. If the union is too large, a transform is singular or the oversized source requires strict or indexed sampling, the renderer skips that snapshot.

The renderer checks layer identity, order, placement and eligibility across every shutter sample in the child. For morph and reveal tracks it also compares prepared contour coordinates and fill rules. An animated parent may still change the placement of that image. A changed child draws normally. The next frame and every seek start with empty slots. Identical adjacent whole draws can also share their root image. Each sample contributes separately in the original order, including when its image was reused. See the [profile counters](MEDIA.md#stage-statistics).

Preparation accounts retained metadata/geometry against128MiB, including text layouts/glyph snapshots retained beyond ordinary cache eviction. CPU and GPU admission add this accounting, the root temporal plane, live target peaks and retained input/cache reserves to their existing1GiB renderer ceiling. CPU also accounts retained target capacity when modes/resolution change and releases the exposure plane for the single-sample path. GPU's lifetime admission includes its known target/control/cache reserves; opaque driver allocations remain outside that accounting. These are owned-resource admission limits, not an exact process-wide or hostile-font memory sandbox.

Conservative expanded-DAG filter, liquid, rig, pixel, occurrence, vector, active boil-control and particle work multiplies by the effective sample count before comparison with existing frame-wide budgets. Unused definition subtrees keep their independent admission checks. Input bytes, stored point-ID slots/bytes, keyframe cardinality and hierarchy depth do not multiply. Runtime text cluster/glyph, vector raster/normalization/control and particle work accumulates across samples rather than resetting for each sample. Preparation and drawing share those charges; prepared geometry reuse does not grant a new allowance.

`Renderer::last_render_diagnostics()` reports the output index, prepared exposure count, completed root draws, GPU readback delta, actual temporal buffer bytes, accounted preparation bytes and `renderer_peak_admitted_gpu_bytes`. The last field is a conservative renderer lifetime admission high-water value. It is not measured VRAM, GPU utilization, a kernel timer or OS process footprint. Diagnostics describe actual rendering; a frame-cache hit performs no new rendering/readback.

## Verification scope

Focused tests include rational construction/order/arithmetic and huge clocks; timeline loop/held-tail/reverse boundaries; fractional camera/mask/rig/vector/liquid/particle paths; high-frame shaped-cluster stagger; exact root-cue floors; effective cache dependencies; zero-width compatibility; and summed memory/work admission. [CPU tests](../crates/render/src/cpu.rs), [shared helper tests](../crates/render/src/sampling_tests.rs), [Metal temporal tests](../crates/render/src/temporal_gpu_tests.rs) and [prepared-state tests](../crates/render/src/prepared.rs) record their specific assertions. Whole-source and media proofs retain their separate scopes in the canonical report and benchmarks.

The original640×360,30FPS,90-frame silent [study](../examples/temporal-study/scene.json) uses eight shutter samples. Its initially empty-cache export records720 actual root draws,90 readbacks and90 fresh AV1 inputs; warm repetition hits all90 RGBA frames, performs zero new draws/readbacks and still freshly encodes90 inputs. Both files fully decode to exactPTS0/30…89/30 and duration90/30. Per-frame decoded duration fields are null. Lossless CPU/Metal frame10/30 checks and the independently recovered bar profile establish their stated numeric scope, not encoded perceptual quality or human review.

The independent translating-rectangle oracle integrates the piecewise spatial-overlap primitive directly. For width4, height4, velocity8 units/frame, a full-frame centered exposure at frame2 has column coverage `[1,3,5,7,8,8,8,8,7,5,3,1]/16` on columns12…23 and rows1…4. Its area is16; source alpha0.5 yields integrated alpha area8. The N=8/16 midpoint bins align with the relevant knots, permitting comparison against that analytical profile within spatial/byte quantization tolerances. This checks blur support, alpha and one final transfer without generating a reference by averaging engine screenshots.

For non-aligned velocity3.25, CPU tests use an explicit finite midpoint bound `v/(2*N²)` before source-alpha scaling and spatial/final byte-quantization allowance. Fixed-N exposure is a quadrature approximation; arbitrary trajectories, discontinuities and curved/approximate spatial coverage do not become universally exact continuous integrals. Liquid coverage remains its separate four-output-sample smooth-circle approximation from v9.

Full style/reference sequences, broader profiling and long-form/device/quality evidence, named-client interoperability, release obligations and external human visual review remain open under ACCEPTANCE.md. Technical AI image inspection is not human review. Optional studio/HTTP remain optional, and the queued HyperFrames/Remotion/Motion Canvas goal starts only after the original Master goal is actually achieved.
