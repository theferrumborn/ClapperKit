# Scene11 held vector drawings

Line boil is a generic vector geometry primitive. Earlier validation details identify the source and measurement scope.

The implementation lives in [scene geometry admission](../crates/scene/src/geometry.rs), [the point plan](../crates/render/src/vector_boil.rs), [vector preparation and coverage](../crates/render/src/vector.rs), [exposure preparation](../crates/render/src/prepared.rs), and [the rational clock helper](../crates/core/src/lib.rs). ADR0020 records the decision. [The original workshop](../examples/line-boil-study/README.md) supplies reusable authoring data and its own explicit limits.

## Wire and compatibility boundary

Scene11 adds optional `Layer.geometry`, containing optional `source_boil` and `mask_boil`. Each modifier is a `LineBoil` with these fields:

| Field | Contract |
|---|---|
| `path_id` | Explicit persistent path identity; 1–128 ASCII letters, digits, underscores, dots or hyphens. It is a noise-domain identity, separate from an SVG source's path selector. |
| `drawing_rate_hz` | Positive rational `FrameRate`, measured in drawings per second; it does not change output FPS or media PTS. |
| `amplitude` | Two finite, nonnegative maximum absolute offsets in path-local X/Y units, within the coordinate budget. Both zero gives exact geometry identity. |
| `seed` | Explicit u64 boil seed, defaulting to zero. |
| `point_ids` | Persistent semantic IDs in resolved control-slot order, using the same ID grammar as `path_id`. Repeated IDs declare aliases. |

`GeometryModifiers` and `LineBoil` reject unknown fields. A modifiers object with neither modifier is invalid. `source_boil` requires vector layer content. `mask_boil` requires an existing vector mask. Source and mask settings are independent. No callback, expression, shader source or fixture-specific renderer branch is accepted.

The `geometry` key is gated by field presence: schema versions 1–10 reject it even when its value is `null`. Scene11 accepts an absent or null field as no modifier. Root and composition-definition layers share this rule. Migration to 11 changes the header and enables no geometry modifier. Frozen scene 1–10 contracts remain unchanged; the Scene11 schema and compatibility checks are recorded in the canonical evidence below.

`VectorShape`, `VectorSource`, `Mask` and `Content` do not gain boil fields or variants. The frozen authoring1 recipe compiler still emits Scene10 and does not accept line-boil syntax; an independent [boil overlay](STYLE_RECIPES.md#separately-versioned-held-vector-geometry-overlay) can transform its expanded members into validated Scene11. Runtime capability, compiler syntax, catalogue availability and completed style coverage remain separate claims.

## Semantic slots and aliases

Point IDs address actual anchors and cubic handles, before flattening:

| Command | Slots, in order |
|---|---|
| Move | `to` |
| Line | `to` |
| Cubic | `control1`, `control2`, `to` |
| Close | None; closure returns to the subpath's already perturbed Move anchor. |

An implicit segment start is its previous endpoint, so it is perturbed once. Array positions locate slots; semantic IDs determine offsets. Saved IDs are explicit data. The SVG importer does not invent durable semantic IDs, and coordinate rounding, parser order, mutable RNG state and generated array indices are not persistent identities.

Every occurrence of an aliased ID must have the same source coordinate. If a morph target exists, every occurrence must also have the same target coordinate. Equality is exact, without an epsilon. Distinct coincident points can retain distinct IDs unless they declare a joint. At a Close command, an explicit final endpoint exactly equal to the Move coordinate must repeat the Move ID; inconsistent closing IDs are rejected. An implicit Close contributes no additional offset or slot.

The same ordered ID list addresses source and target. Morph correspondence requires equal command kinds/counts and fill rules. Slot count, aliases, topology and amplitude-expanded control hulls are validated even at morph progress zero or zero amplitude. Inline paths are checked during scene validation; immutable SVG source and target paths are checked after asset resolution, before project/input admission or a rendered frame-cache hit can succeed.

Adding a point with a new ID leaves the existing IDs' noise offsets unchanged when their domains are unchanged. It can still change the path, flattening and pixels. Adding an independently identified actor does not reseed existing actors. Independent handle IDs can change tangents; the modifier does not guarantee smooth joins, absence of self-intersections or topology repair.

## Exact held drawing clock

The renderer uses the exact sample already selected for that geometry:

- A source vector receives `layer.vector_sample(tree.frame)`: normally layer-start-relative time, or its explicitly mapped vector timeline.
- A vector mask receives the owning visual's `tree.frame`. Source reverse/loop mapping does not implicitly retime the mask.
- Child visuals retain their existing composition mapping. All visuals use the root rational output FPS when converting frame-domain samples to seconds.

No integer floor is taken before drawing-phase conversion. For sample `w + n/d`, output FPS `Nf/Df`, and drawing rate `Nr/Dr`, `FrameRate::sample_ticks_floor_rational` returns the exact integer phase:

```rust
// Checked u128 arithmetic keeps the fractional sample and the full absolute phase.
let a = Df * Nr;
let b = Nf * Dr;
let p = w * a;
let phase = p / b + ((p % b) * d + n * a) / (b * d);
```

Both rates are validated. The helper divides the absolute term before introducing the fractional denominator. With u64 whole frames and canonical u32 rate/fraction fields, every valid intermediate and result fits u128. Absolute time never passes through f64, and the phase is neither narrowed nor wrapped to u64. This adds a resource-bounded primitive without adding a duration cap. All 16 phase bytes enter the drawing hash. If phases are serialized by an inspection/oracle interface, decimal strings are required for values beyond that interface's integer range.

Useful exact clock cases are:

| Case | Phase |
|---|---|
| 30 FPS, 12 Hz, sample 2+49/100 | 0 |
| 30 FPS, 12 Hz, sample 2+1/2 or 2+51/100 | 1 |
| 30 FPS/sample 75; 60 FPS/sample 150; 30000/1001 FPS/sample 74+926/1001, all 12 Hz | 30 |
| 1 FPS, 2 Hz, sample u64MAX+3/4 | 2^65−1 |
| FPS 1/u32MAX, Hz u32MAX/1, sample u64MAX+(u32MAX−1)/u32MAX | `0xfffffffe00000000ffffffff00000001` |

Offsets are held throughout a phase. Placement, rig motion, morph and reveal still evaluate at their own exact samples, so equal drawing phases do not imply equal whole-frame pixels. When a root exposure crosses a phase boundary, its samples prepare and rasterize their corresponding held drawings, then use the existing ordered linear-premultiplied temporal integration. Offsets are not interpolated between drawings. The finite shutter quadrature retains the approximation scope documented in [TEMPORAL.md](TEMPORAL.md).

## Deterministic perturbation and pipeline order

The immutable point domain uses workspace-pinned BLAKE3 with this byte contract:

1. Literal tag `rve-vector-boil-point-v1`.
2. Little-endian u64 scene seed, visual seed and explicit boil seed.
3. One role byte: source `0` or mask `1`.
4. Scoped layer/mask key, `path_id`, and semantic point ID, each encoded as a little-endian u64 byte length followed by its ASCII bytes.

The stable scoped key includes the instance's semantic layer path. It does not use layer array index, actor count, cache history, backend or frame request order. Source and mask are distinct domains even with otherwise identical data. Renaming a semantic identity or changing a seed intentionally changes the domain.

A drawing digest hashes `rve-vector-boil-drawing-v1`, the 32-byte point-domain digest, and the little-endian full u128 phase. X and Y use the first and second little-endian u64 digest words. Each word's upper 53 bits map exactly to `[0,1)`, then to `[-1,1)`, multiplied by its axis amplitude. Thus each real-valued offset lies in `[-amplitude, amplitude)` before the final floating coordinate addition. One offset per unique ID is reused by all its slots. There is no mutable generator or trigonometric noise step.

Preparation resolves source/target → morphs control coordinates → applies boil to anchors/handles → compiles/flattens → expands stroke/reveal/dashes → applies the device affine. Reveal and dash lengths therefore follow the perturbed path. The amplitude is in local units, so placement and rig scale can change the visible offset in output pixels.

An axis with zero amplitude is left untouched, preserving its coordinate bits including signed zero. Both-zero amplitude bypasses offsets, carries no dynamic boil state or compiled point plan, and preserves the current no-modifier prepared geometry/cache identity after binding admission. It still validates rate, IDs, source/target correspondence and bounds. Conservative source and target control hulls expanded by amplitude must fit the coordinate budget; generated coordinates are checked again for finite values and bounds before flattening.

## CPU and Metal coverage contract

Both backends derive from the same admitted raw device contours and geometry digest. CPU area integration retains the original separate fills and their NonZero/EvenOdd rules. It resolves pointwise winding or parity before integrating pixel area. It remains independent of GPU auxiliary normalization.

Metal preparation additionally resolves each raw fill into disjoint, consistently oriented trapezoids. The bounded vertical arrangement splits at vertices and intersections, evaluates the original fill rule within each slab, and stores auxiliary NonZero contours whose winding is 0/1. This applies winding/parity before signed-edge area integration, including overlapping subpaths. Raw contours and their cache fingerprint remain unchanged. Normalization applies to vector GPU preparation generally, including vectors without boil.

The GPU submits one white fill operation for each original prepared fill, in order. Fill and expanded stroke remain separate SourceOver coverage operations, matching CPU coverage composition `source + destination × (1 − source)`; they are not merged into one geometric union. Layer paint/opacity is applied through the existing rendering path. Vello/Metal still rasterizes the normalized geometry. There is no CPU coverage-image upload, new boil WGSL kernel, GPU control-point generation or additional root readback introduced by this primitive.

## Cache and bounded admission

The reusable source cache retains resolved source/target paths and at most one prepared instant per scoped content key. An active effective state contains reveal and morph f64 bits, the six affine f64 bits, the complete u128 phase, amplitude bits, and an ordered binding/domain digest. GPU auxiliary-presence is also part of preparation compatibility. A set of IDs is insufficient: reordering slot bindings changes the digest.

Admission signatures include seeds, scope/role/path identity, rate, amplitude and ordered IDs. Resolved source/target topology is admitted separately against the shape and immutable inputs. Edited bindings are revalidated on a reused renderer before cached drawing reuse. A rate edit that preserves the same effective phase can reuse geometry. Zero amplitude contributes no latent dynamic key. Raw frame floor and unrelated future authoring metadata are not substitutes for admitted geometry identity.

Exposure preparation owns the exact `Arc<PreparedVector>` objects later used by cache and draw. Equal held states can share an Arc; differing samples can retain distinct Arcs even after the source cache replaces its one instant. Frame-cache source/mask dependencies hash the actual ordered raw fills and contour coordinates. Preparation and admission precede rendered frame-cache lookup.

Stored declarations and dynamic work have separate limits. Defaults and hard ceilings include:

| Resource | Bound/accounting |
|---|---|
| Per-source commands/point slots | At most `min(vector.max_commands,16384)` commands and three times that many IDs; default slot ceiling 49152. Slot count must match the resolved path exactly. |
| Declared slots | At most `min(max_declared_boil_control_slots,1048576)` over root and all composition definitions, including zero-amplitude and unused declarations. Vec lengths are checked before walking ID strings. |
| Declared point-ID bytes | At most `min(max_scene_bytes,16 MiB)` in aggregate and per source; count/bytes/ID grammar are checked before alias maps or copied point plans. |
| Active control visits | At most `min(max_boil_control_visits,1048576)` after DAG multiplicity and effective shutter-sample multiplication. Runtime charges every active source/mask use, including prepared-cache hits, with one reset per root exposure. |
| Vector source/cache and working storage | 32 MiB, at most 256 scoped entries. Boil-enabled or GPU vector preparation reserves source/target copies, morphed path, point assignments/domains, alias/sort/offset temporaries, output geometry and normalization peak before allocation. |
| Prepared exposure metadata | 128 MiB across all samples, with actual retained Vec capacities and distinct vector/point-plan Arcs charged once each. Boil-enabled or GPU vector preparation checks transient peak against remaining metadata capacity before work. |
| Raw device geometry | 65536 vertices per content and 1048576 raw vertices across an exposure, charged on cache hits too. |
| GPU auxiliary normalization | 262144 events; 65536 normalized vertices per content; 1048576 normalized vertices and 67108864 normalization-work units per exposure. Pair, sorting and slab work are charged before/while executed. |

The point plan retains slot assignments and 32-byte unique-ID domain digests, with capacity bounded by slot count. Its transient reservation includes borrowed-ID sorting, a conservative 160-byte-per-slot alias-map allowance and offsets. Prepared-vector and normalization peak reservations include retained contour headers, event/active buffers and old-plus-new Vec growth, rather than counting only the final contour length. CPU vectors without a modifier retain the legacy preparation path and charge retained exposure metadata afterward; the new peak reservation applies to boil-enabled or GPU vector preparation. These are renderer admission bounds, not a measurement of process RSS or opaque driver/VRAM allocation.

Static scene-DAG accounting and resolved SVG/DAG input accounting both include multiplicity, masks, source/target commands, effective temporal samples and independently bounded unused definitions. Zero-amplitude declarations spend stored validation/storage limits but do not spend dynamic boil visits. The source/input admission signature also tracks temporal sample count and DAG structure on reused renderers. Invalid bindings return vector/validation errors; exhausted arithmetic, storage or work budgets return typed resource-limit errors before GPU draw or frame-cache acceptance.

## Scoped evidence and open gates

The final focused run records 20 passing renderer tests, 0 failed, 0 ignored, with actual Metal assertions. Its covered cases include held clocks, source/mask separation, full-u128 domains, semantic insertion/aliases, post-morph application, zero identity, cache keys, exposure work and storage rejection. Duplicate contours, oriented holes and separate fill/stroke operations have direct regressions; cached auxiliary geometry still spends cumulative normalization work. The curved source/hole/stroke/mask temporal fixture checks shared raw geometry digests, repeated seeks, four root samples and one final GPU readback. Its existing maximum RGBA difference ≤8 and mean difference <0.25 bounds are unchanged. The observed maximum is 1 for all three visits; means are approximately 0.002790, 0.001116 and 0.002790.

The same log records an analytic overlapping-contour alpha oracle: NonZero CPU 214/Metal 215; EvenOdd CPU 184/Metal 183. Both Metal values are within one byte of the corresponding independently expected alpha. The earlier raw-area failure is historical diagnostic evidence, not a passing result; it motivated fill-rule normalization before GPU area integration.

The generator and reproduction produce the two original four-second silent studies: 240 frames at 640×360/60 FPS and 120 frames at 720×480/30 FPS. Scenes, expectations, font and licence reproduce bytewise. Rewritten pack JSON has equal values and different formatting. Four retained-renderer CPU/Metal observations perform eight shuffled visits each, reproducing frame30 RGBA and geometry exactly twice. Primary frames119/120 and alternate44/45 retain the source geometry while changing mask geometry, as their finite authored clock oracle states. All 128 paired raw geometry records match across CPU/Metal. The observer source capture preserves the executed diagnostic; it does not reproduce the noise algorithm.

The canonical evidence records 541 default/592 GPU+decode workspace tests, strict checks, exact old-schema guards, separate application-only releases, fifteen pinned MCP protocol tests and a 470-file byte-checked build-input archive. All four release preview PNGs match debug output. Three MP4s fully independently decode 600 frames with exact PTS and four-second container durations. Primary/repeat are byte-identical 193,911-byte files; alternate is 111,588 bytes. Individual decoded sample durations are invalid/null. Each export renders and freshly encodes every frame with zero cache hits; the 128 MiB sequential cache thrashes. Benchmarks retain actual timing and memory scope.

These short native-size fixtures leave full catalogue recipes, complete acting/reference sequences, ten-second 1080p style benchmarks, sustained/cross-device performance, encoded perceptual quality and external human review open. Technical AI PNG inspection is separately recorded. The original Master remains incomplete and its framework extension remains queued.
