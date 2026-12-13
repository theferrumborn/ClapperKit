# Ordered procedural brush strokes

Earlier validation details identify the source and measurement scope.

## Authoring and compatibility

Scene13 adds `Content::BrushStroke { stroke: BrushStroke }`, serialized as `{"type":"brush_stroke","stroke":...}`. It is an immutable path-driven sequence of soft elliptical dabs. It has no mutable paint history, drying, bristle simulation, wet mixing or physical pigment model.

The current default scene version and migration target are 13. Scene 1–12 reject brush content, including programmatic scenes, masks, nested compositions and dormant definitions. Their published contracts stay frozen; Scene12 schema lookup uses its independent published snapshot. All fifteen previous scene/authoring/catalogue contracts and the root lock remain unchanged. Scene13 adds the sixteenth independent contract; focused equality guards pass for the generated current schema and agent version union against that independent snapshot.

`BrushStroke`, `BrushTip` and `BrushGrain` reject unknown fields. Every material field is required; only absent `reveal` and `morph` have implicit identity behavior.

| Field | Contract |
| --- | --- |
| `source` | Existing `VectorSource`: inline path or admitted named SVG path. |
| `reveal` | Optional existing `VectorReveal`; absent means the full path. |
| `morph` | Optional existing `VectorMorph`; the existing source/target topology rules apply. |
| `width` | Positive finite local normal diameter, within the coordinate budget. |
| `spacing` | Positive finite arc spacing in path-local units, within the coordinate budget. |
| `tip.aspect` | Finite `[0.25,4]`; tangent-axis diameter is `width * aspect`. |
| `tip.angle_deg` | Finite `[-360,360]` offset from the current path tangent. |
| `tip.hardness` | Finite `[0,1]` radial coverage parameter. |
| `opacity` | Finite `[0,1]`, applied to each dab. |
| `pigment_variation` | Finite `[0,1]`, independent neutral RGB modulation per dab/channel. |
| `jitter` | Finite `[0,1]`; each local coordinate moves by at most `width * jitter`. |
| `grain.amount` | Finite `[0,1]`; zero is identity. |
| `grain.cell_size` | Positive finite stroke-local cell size, within the coordinate budget even when grain is inactive. |
| `seed` | Required `u64` brush seed. |

Generated numeric schemas express strict positivity with `exclusiveMinimum: 0` for width, spacing and grain cell size. Runtime validation also requires finiteness and enforces the coordinate budget. Optionality is not a license to omit explicit material parameters.

Strict `PixelCanvas` owners reject BrushStroke with an explicit diagnostic, including dormant owner declarations. Ordinary owners can use it as source or mask. Frozen authoring/source 1 views reject the new runtime variant recursively, including inactive nodes and masks; the private V1 wire graph stays unchanged. Compiler 1 remains Scene10 with sixteen capabilities. Runtime capability reporting includes `BrushPaint`; see the [style catalogue](STYLE_RECIPES.md). This does not make full painterly recipes available or enable `ProceduralTexture`.

## Geometry, lattice and reveal

Brush preparation reuses borrowed vector path geometry and the bounded immutable SVG resolver. It does not construct a fake `VectorShape`, alter geometric stroke outlining or add a path parser. The order is:

1. Admit source and morph target, including dormant bindings, from immutable renderer inputs.
2. Evaluate morph, apply optional source/mask line boil, then flatten the complete centerline using the shared bounded compiler and output-scale tolerance.
3. Count the full potential arc-distance lattice before reveal or offscreen filtering.
4. Generate and validate each potential dab's randomness, f32 nib matrix and bounds; select original lattice members by reveal and then cull offscreen dabs.
5. Count tile references before allocating/filling the ordered CSR lists.

Each `Move` starts a separate lattice at local distance zero. Spacing carries across corners within a subpath, and disconnected subpaths acquire no connecting dabs. For ordinal `n`, use the represented `f64` distance `n * spacing`: an open subpath admits it when that value is `<= length`; a closed subpath requires `< length`, avoiding a second dab at the closed seam. Counting tests this multiplication directly with a bounded sentinel. `floor(length / spacing)` and `ceil(length / spacing)` can cross an integer through rounding and are not the endpoint contract.

Zero-length subpaths emit no dabs. A whole path with no positive length rejects with `brush requires a positive-length path`. Positive-length paths may contain zero-length subpaths without causing an emission loop.

Reveal is a normalized interval over the sum of subpath lengths. Members on both interval boundaries are included when `start < end`; zero-length reveal is empty. No new dab is created at a moving reveal endpoint, and visible dabs retain their `(subpath ordinal, lattice ordinal)` identities. Tiny reveal cannot hide an excessive full-path lattice. Morph/boil can change length and lattice membership; this is a redraw, without a promise of material transport along a changing shape.

Reveal, morph and placement use the existing rational sample. Line boil retains the exact held full-`u128` phase and existing path binding admission. It adds no brush drawing-rate clock. Static brush randomness does not depend on raw output frame index.

## Randomness, grain and identity

The versioned `rve-brush-random-v1` hash domain contains scene seed, visual seed, brush seed and the scoped owner/layer/source-or-mask key. Dab randomness then adds `dab`, subpath ordinal, lattice ordinal and channel. Sibling entry order is not a seed. Jitter uses channels 0/1; pigment uses channels 2/3/4. Pigment RGB is straight neutral modulation in `[1 - pigment_variation, 1]`; alpha remains the authored per-dab opacity. There is no authored per-dab color list.

Spatial grain is shared by all dabs at a sample and anchored in stroke-local coordinates. The prepared device-to-local affine maps each device sample, then divides by the prepared cell size. Floor selects signed cell coordinates; bilinear interpolation of four hashed corner values makes noise continuous across cell edges, including negative cells. Grain reduces deposition by `1 - amount * noise`.

Corner hashing starts with `seed XOR (u32(x) * 0x9e3779b9) XOR (u32(y) * 0x85ebca6b)`, using wrapping/two's-complement integer semantics. It applies XOR-shift 16, multiply `0x7feb352d`, XOR-shift 15, multiply `0x846ca68b`, XOR-shift 16. The upper 24 bits divided by `16777216` form the f32 corner value. The grain seed is the first little-endian u32 of the base hash extended with `grain`. Preparation bounds the entire output sample domain before signed conversion and reserves neighboring corners; the conservative local/cell bound is at most `1048574`.

The prepared digest hashes actual ordered f32 nib/pigment arrays, tile lists, dimensions, hardness and effective grain. Inactive grain canonicalizes its matrix/cell/seed and omits them from the digest. With zero jitter, pigment variation and grain amount, irrelevant seeds do not alter effective identity. The cache may rebuild after authored-data changes while retaining the same effective digest. Reveal/boil identities use evaluated state and full boil phases rather than raw frames. Source/morph assets and dormant boil bindings are admitted before frame-cache reuse.

## Deposition and paint order

Each dab stores a finite, nonsingular f32 device-to-nib affine in `(a,b,c,d,tx,ty)` order. The ellipse's local radii are `width * aspect / 2` along the tangent-plus-angle axis and `width / 2` along its normal. Conservative bounds account for the rounded matrix used by the kernel, then clip to the target before tile indexing.

Each target pixel samples `(0.25,0.25)`, `(0.75,0.25)`, `(0.25,0.75)` and `(0.75,0.75)`. With normalized nib radius `r`, coverage is zero for `r >= 1`; inside, hardness 1 gives coverage 1, otherwise coverage is `clamp((1-r)/(1-hardness),0,1)`. Thus hardness is a radial coverage ramp, with a fully covered inner radius, rather than an opacity multiplier.

For each dab, multiply tip and grain at each sample and average the four coverages to obtain `g`. For straight neutral pigment `c` and per-dab opacity `a`, deposit linear-premultiplied `s = (c*a*g, a*g)`, then update `dst = s + dst*(1-s.a)`. Deposit in original dab order. This is per-dab filtered coverage followed by ordered source-over; it is a finite approximation to coverage, not exact area integration. Repeated opacity accumulates, and differently colored overlapping dabs are order-dependent.

The ordinary layer color/gradient modulates the completed neutral brush result. Existing effects, mask and whole-layer opacity keep their existing order; whole-layer opacity is applied once. A brush mask contributes accumulated alpha; its neutral RGB modulation does not change that alpha. Source and mask remain separately scoped, with existing owner-space mask placement.

CPU and WGSL consume the same prepared numeric metadata. The GPU uploads an 80-byte header, CSR offsets/indices and ten f32 words per visible dab, then runs a bounded trusted brush paint dispatch. It computes nib/grain/deposition in WGSL; no CPU-painted coverage image is uploaded. There is no full-frame dispatch per dab. The render graph exposes `BrushPrepare`, GPU `BrushUpload`, and `BrushPaint` with explicit prepared/device metadata dependencies. The shared device metadata slot is ordered across source/mask consumers.

## Admission and accounting

| Scope | Current cap/model |
| --- | --- |
| Potential dabs per stroke | 4,096, before reveal/offscreen filtering. |
| Potential dab visits per exposure | 65,536, counting source/mask/instance/shutter visits. |
| Tile size | 32 × 32 device pixels. |
| Tile references | 1,048,576 per prepared stroke and aggregate exposure. |
| Brush control visits per exposure | 1,048,576. |
| Brush cache | 32 MiB and 256 scoped entries, including source/target data, plans, capacities, control storage and preparation scratch. |
| Prepared exposure metadata | Shared 128 MiB cap; actual retained Arc identity and Vec capacities are charged. |
| Renderer-owned GPU estimate | Shared 1 GiB admission, including targets and upload/device/staging ownership. |
| Combined active brush/filter work | At most 1,000,000,000 checked model units per exposure. |

The raster model is `32*P + 4*64*sum(tile_pixels * dab_candidates)` plus `512*sum(nonempty_tile_pixels)` when grain is active. Edge tiles use their actual pixel counts. Preparation adds bounded path compilation/flattening, point walking, `1024` units per potential dab and `4` per reference/tile. These costs are charged for every active source/mask/instance/shutter visit even when an Arc is reused. Filter work includes the active owner/effect/indexed work and shares the aggregate ceiling. These are conservative admission weights, not measured CPU/GPU operations or timing.

Count passes precede array allocation. Accounting includes retained old plans, old/new growth, copied centerlines, bounds/count scratch, source/path/boil storage and actual capacities. Plans retained by a `PreparedFrame` remain charged after cache eviction; Arc deduplication uses actual identity within the exposure. There is no duration-sized table or per-frame cache history.

GPU admission checks device limits and the shared owned estimate before metadata growth. It accounts for host metadata capacity, device metadata capacity and the largest pending staging copy alongside existing linear/indexed slots. Changed brush uploads drain prior submissions, including writes left by a failed or undispatched paint; host/device replacement releases old storage before growth. Pending small writes retain the existing bounded drain policy. This owned estimate is separate from process RSS, driver/Vello allocations and measured VRAM.

`PreparedFrame::brush_stats()` exposes read-only `BrushPreparationStats`: `potential_dab_visits`, `tile_reference_visits`, `control_visits`, `brush_model_work`, `filter_model_work` and `unique_prepared_plans`; brushless frames return `None`. These are admitted model counters, not hardware measurements. `brush_digest(sample_index, scoped_key)` exposes effective prepared identity. The final retained-renderer observer records these counters. Earlier debug CLI captures predate the accessor; values are not backfilled into those historical diagnostics.

## Verification evidence

Historical brush validation retains its source and measurement scope.

