# Scene format versions 1–35

The engine source admits explicit `schema_version` values 1–35; unknown future
versions and unknown object fields fail without implicit migration. The default
schema version is 35. Earlier published schema artifacts remain separate frozen
contracts. [Scene24](../schema/scene-v24.schema.json) adds bounded clip sources,
[Scene25](../schema/scene-v25.schema.json) adds clip clocks,
[Scene26](../schema/scene-v26.schema.json) adds audio playback rate,
[Scene27](../schema/scene-v27.schema.json) adds audio transitions and
[Scene28](../schema/scene-v28.schema.json) adds PNG source regions and
[Scene29](../schema/scene-v29.schema.json) adds editable Canvas text anchoring. Scene23 adds
experimental textured native 3D, with earlier feature history below. The frozen
MCP protocol remains a separate contract; Scene29 does not expand it. JSON
Schema alone never replaces semantic `Scene::validate`.

Scene35 embedded 3D camera, object and light keys use the containing composition's frame coordinates when the layer has no explicit time mapping. Trimming the layer controls its visibility. An explicit mapping uses its last stage's duration, including when the mapped source is longer than the owner. Inline masks use the containing composition clock. [Camera and orbit examples](NATIVE_CAMERA_ORBIT.md)

Scene35 point and spot lights accept `position_tracks` beside `emitter`. Each track uses an `axis` of `x`, `y` or `z` and a sorted nonempty `keyframes` array with absolute world-space coordinates. Each axis can appear once. Axes without keys use the corresponding component of `emitter.position`. Key values and evaluated positions must lie within ±10¹². The keys share the scene's 3D animation budget. Use `rve explain layers.content.scene.lights.position_tracks` to inspect the live schema. [Edit operations and examples](SCENE_EDIT.md#editing-a-3d-light-rig)

Scene35 adds optional native 3D camera and material properties. A perspective camera may specify `depth_of_field` with a positive `aperture_radius` and a `focus_distance` strictly between its near and far planes. Its viewport uses `center` spatial sampling. Four lens samples converge at the focus plane. Omitting the field retains the original projection. Materials may carry a `pbr` object with `metallic` and `roughness` factors in [0,1]. Earlier versions reject these properties. The Scene34 schema is frozen.

In Scene35, `pbr.emissive_rgb` supplies three linear channels in [0,1]. The default is black. Visible surfaces add this light after ordinary shading and before alpha premultiplication. A base-colour texture does not tint the emission.

Scene35 also accepts `textures.emissive`, an optional array of `{"material":"display","asset":"dial-png"}` bindings on textured 3D layers. Each binding requires a PBR material, a declared PNG and mesh UVs for objects using the material. RGB samples are converted from sRGB to linear before filtering. Multiply the filtered RGB by `pbr.emissive_rgb` to obtain the surface emission. Alpha in the emissive image has no effect on this calculation or surface coverage. The array accepts at most 128 bindings and each material has one emissive binding. [Native example and reference frame](GLTF_IMPORT_STATUS.md#import-a-luminous-instrument-display)

Scene35 textured native PBR layers accept `textures.normal_maps`, an optional array of `{"material":"surface","asset":"normal-png"}` bindings. Each material has at most one normal map and must have a PBR material block. Each affected indexed or skinned mesh needs a matching `textures.mesh_uvs` entry with one UV and one `tangents` value per vertex. A tangent is `[x,y,z,w]` in mesh space, with finite nonzero XYZ nonparallel to its vertex normal and handedness `w` equal to -1 or 1. The three vertices of a triangle share the same handedness. Texture RGB is interpreted as linear data and alpha is ignored. `pbr.normal_scale` is a finite value in [-1,048,576, 1,048,576], defaults to 1 and scales tangent-space X and Y. Zero removes the tangent-space X and Y components before normalization. Material and texture validation also applies the existing scene budgets. Earlier schema versions reject these fields. [Import guidance and limits](GLTF_IMPORT_STATUS.md#using-a-tangent-space-normal-png)

An optional `camera.focus_object` identifies a native object in the same 3D layer. At each camera sample, its world-space origin defines the focus plane along the camera's forward axis. An evaluated target outside the clipping planes fails that sample. The field requires a perspective camera with depth of field.

An optional `scene.environment_asset` names a declared `hdr` asset. The project captures the Radiance file under a 16 MiB per-file limit and includes its bytes in the project identity. The renderer uses its directional diffuse lighting for native geometry, including geometry with an opaque base-color texture. Asset and lighting checks

Scene20–35 use the bounded, version-aware `rve_scene::parse_scene_bytes` or
`parse_scene_bytes_with_limit` numeric decoding path. Generic Serde
`Scene` deserialization is rejected for these versions because an intermediate
value may have already lost original numeric-token precision. Project opening
uses the byte parser; native builders serialize their own generated values
through a bounded writer before parsing. Scene1–19 retain their existing parser
and wire behavior. Migration cannot recover precision already lost when reading
an older document. Source-aware managed migration to Scene28 is available
through the existing verified source workflow. Scene29 source-aware migration
remains open; ordinary migration refuses owned scenes rather than silently
removing ownership.

## Scene34 local transform anchor

A layer or mask can declare an optional two-number `transform.anchor` in local
pixels. For example, a 72 × 32 rectangle at `x = 116, y = 76` with
`anchor = [20, 8]` rotates and scales about parent-space point `[136, 84]`.
Negative scale reflects about that same point. An omitted anchor uses the local
origin. An explicit null is invalid. Coordinates may be fractional or outside
the content, subject to the scene's coordinate budget.

For local point `p`, anchor `a`, translation `t`, rotation `R` and scale `S`,
the result is `t + a + R S (p − a)`. Parent, bone and camera transforms then
map that result into their own coordinate systems. Masks retain their declared
space and use their own pivot. Named rig expression deltas interpolate their
local anchor coordinates alongside rotation and scale. Strict pixel canvases
require the anchor to align with both the source and owner pixel grids.

`rve schema --version 34` prints the current wire contract and
`rve explain layers.transform.anchor` describes the field. Migrate an
unmanaged scene with `rve migrate old.scene.json --output new.scene.json
--target-version 34`, keeping both files beside their assets. Migration keeps
the previous local origin. Recipe ownership still requires a source-aware
migration, whose latest supported target is Scene28. The previous wire
contract is frozen in [the Scene33 snapshot](../schema/scene-v33.schema.json).

Scene23's `scene3d_textured` contains the ordinary native `scene` plus `textures`, with `mesh_uvs` mapping an indexed or skinned indexed mesh ID to one UV pair per vertex and `materials` mapping an opaque material ID to a declared PNG asset ID. Bound objects require UVs for their mesh. Pixels must be opaque. RGB is decoded from sRGB to linear light and the default path uses clamp-to-edge bilinear filtering without mipmaps; transparent textures are not supported. A separate opt-in experimental mipmapped path exists, but its 1080p full-frame comparison recorded open failures and is not a production-quality guarantee. The default GPU path and CPU reference have a small-scene comparison; canonical GPU rasterization rejects textured scenes explicitly. This experimental feature still needs broader device, mask, temporal and production-resolution validation. Source-verified Scene23 migration is available for whole-scene Compiler1 projects and managed instances, within those tests' stated limits.
The CLI `validate` command and edit input validation decode referenced native
texture PNG snapshots and reject non-opaque texels within a shared work budget;
this does not validate rendered appearance or guarantee GPU support.

The Scene20 correction path applies an additional bounded work budget of at most 256 MiB for its temporary owned byte and numeric-tag buffers, and reports an error if that budget is exceeded. This bound excludes the input, one typed Scene, parser internal allocations, and small constant overhead; it is not a bound on total process memory. Large scenes should be measured for their actual workload. Parsing alone does not replace semantic validation.

[V12](../schema/scene-v12.schema.json) adds indexed PNG content, source/mask raster sampling, palette cycling/quantization, spatial grids, alpha outlines and strict owner-final pixel canvases; [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md) records exact code/placement guarantees and normal floating-point limits. [V11](../schema/scene-v11.schema.json) adds optional Layer geometry modifiers for held vector source/mask drawings; [LINE_BOIL.md](LINE_BOIL.md) defines persistent identities, exact clocks and bounds. [V10](../schema/scene-v10.schema.json) introduces rational temporal exposure; [TEMPORAL.md](TEMPORAL.md) records its contract. Earlier additions retain their versioned semantics: v2 assets/effects, v3 audio/local timelines/motion paths/particles, v4 vectors, v5 compositions, v6 cameras/depth, v7 cluster text/karaoke, v8 rigs and v9 materials/liquid/output dithering. ADR0007 preserves v2 semantics; ADR0010 records v3 clocks and separate audio publication.

The versioned types, validation, explicit migration and schema tests are executable. Their existence alone does not prove CPU/Metal effect integration, rendered migration equivalence or exported v2 sample quality; those require the separate renderer/integration evidence named in the ADR.

## Independent authoring contracts

Recipe authoring format 1 remains frozen to ordinary validated Scene10 output and 16 explicit compiler capabilities; Scene11–16 runtime syntax is unavailable to compiler 1. Catalogue 2 reports runtime capabilities including LineBoil, AlphaOutline, PixelSampling, PaletteCycle, BrushPaint and GlyphDistanceField. The [style catalogue](STYLE_RECIPES.md) describes their scope. The [definition](../schema/recipe-definition-v1.schema.json), [request](../schema/recipe-request-v1.schema.json) and [catalogue version 2](../schema/styles-catalogue-v2.schema.json) remain independent frozen contracts. Scene 1–16 plus these three contracts have nineteen versioned snapshots. `rve styles schema --kind definition|request|catalogue` exports authoring contracts; `rve schema` exports scene contracts.

Typed source binds content, theme, parameters, finite items and canvas to generic layers/groups/repeats/charts. Event frames are exact owner-local values: a group starting at 10 with a child event at 15 reaches that event at root 25. No implicit global-time conversion, text fitting or beat inference occurs. Expansion uses checked bounds and final Scene validation, including existing temporal work multipliers. [STYLE_RECIPES.md](STYLE_RECIPES.md) defines full semantics and limits.

`style::compile` returns the Scene plus a separate receipt and diagnostics. `generated_members_digest` hashes the entire expanded Scene, including metadata, font/asset declarations, audio and output settings; external asset bytes are captured later by Project. The Scene can be edited and rendered without the sources. The standalone receipt is not a hidden sidecar or an ownership rule. The separate opt-in Scene17 managed path and Scene18/Scene19 instance path add verified source storage and recompose/theme/detach operations, described in [STYLE_RECIPES.md](STYLE_RECIPES.md). The CLI writes a new scene exclusively, and MCP provides catalogue discovery without a recipe-compile tool. Authoring execution evidence is separate from these wire contracts.

Historical scene validation retains the checkpoint scope.



## Common v1/v2 contract

Root fields are `schema_version`, `name`, `width`, `height`, `fps: {numerator, denominator}`, `duration_frames`, optional `seed` (0), `background` (sRGB RGBA channels), `fonts` and `layers`. FPS components are positive 32-bit integers; frame counters are unsigned 64-bit integers. Frame `n` is sampled at exact rational seconds `n * denominator / numerator`, with checked `u128` intermediates and a reduced rational result. There is no arbitrary seconds cap; real encoder/container counters have separately documented limits.

Fonts are `{id, path, family}` with safe project-relative paths. IDs are unique in their category and contain 1–128 ASCII letters/digits/dot/underscore/hyphen. Paths use `/` separators; absolute paths, empty/`.`/`..` components, backslashes, NULs and colon-based URL/drive syntax are rejected. Filesystem containment, actual bytes, font/image parsing and immutable renderer snapshots are separate project/graphics boundaries.

Layer order is paint order. Common layer fields are `id`, `content`, `color`, `transform`, `animations`, optional `start_frame` (0) and optional exclusive `end_frame` (project duration). A layer window must be nonempty and contained in the project. The transform fields are `x`, `y`, `scale_x`, `scale_y`, `rotation_degrees`, `opacity`; defaults are translation/rotation 0 and scales/opacity 1. Translation is in output pixels; rotation is about local origin. Rectangles and text start at local `(0,0)`; a circle's local origin is its center.

Common tagged content is `rect {width,height,radius?}` (radius defaults 0), `circle {radius}`, and `text {text,font,size,max_width}`. Geometry/font size/text width must be positive and finite. Rectangle radius is finite, nonnegative and at most half the smaller side. Text font references must exist. Audio and local timelines require v3; nested visual scenes require v5; cameras/depth require v6. Other unsupported fields fail rather than disappear.

Animation tracks contain `property` and ordered `keyframes`. Supported scalar properties are the transform fields. A keyframe is `{frame,value,easing?}`, where easing defaults to `{type:"linear"}` and belongs to the outgoing segment. Equal/descending positions, empty tracks and duplicate property tracks are invalid. Keyframes may reach the exclusive project endpoint but not extend beyond it. Before/after the endpoints, the endpoint value is held. Relative integer subtraction occurs before floating interpolation, preserving adjacent-frame precision above `2^53`.

Easings are `linear`, `step`, `cubic_bezier {x1,y1,x2,y2}`, `spring {mass,stiffness,damping,initial_velocity}`, `elastic`, and `bounce`. Bézier x controls lie in `[0,1]`; springs require finite positive mass/stiffness and nonnegative damping, with numerical-range checks. Every transform/keyframe scalar is finite and fits the configured coordinate budget. Input opacity/color channels lie in `[0,1]`; eased opacity overshoot is clamped during evaluation. Unsupported easing keys are rejected even on unit variants.

## Strict v1 compatibility

Version 1 has **no root `assets` key** and **no layer `gradient`, `mask` or `effects` keys**. It rejects those keys even when they contain `[]` or `null`. It also rejects `svg`/`image` content variants. This is enforced by presence-aware typed deserialization, so an explicit null cannot be confused with an omitted field; duplicate JSON fields remain errors. New fields in the public Rust structs are omitted when empty/None, allowing validated legacy scenes to serialize/read round-trip with the original v1 field set.

Version 1's original published schema is not regenerated from expanded v2 types. Code requesting version 1 receives that exact frozen artifact, including its three original content variants. Scene semantic validation still applies after schema/Serde validation.

## Version 2 assets and content

`assets` defaults to an empty array and is omitted when empty. An entry is `{id,path,kind}`, with `kind` exactly `svg` or `png`. Asset IDs are distinct from font/layer ID categories. No JPEG, WebP, audio, network asset or embedded byte/base64 form is silently accepted.

Additional content variants are:

```json
{"type":"svg","asset":"diagram","width":640,"height":360}
```

```json
{"type":"image","asset":"picture","width":640,"height":360}
```

`svg` requires an asset whose kind is `svg`; `image` requires kind `png`. References and positive finite destination dimensions are validated both in layers and masks. PNG maps into the local rectangle. SVG uses the bounded static importer's aspect-preserving fit inside it; static SVG acceptance does not imply animated SVG. Asset RGB is multiplied by the layer's linear tint; white layer color preserves original asset color.

## Gradients

An optional layer `gradient` is omitted when absent:

```json
{"type":"linear","start":[0,0],"end":[640,0],"stops":[{"offset":0,"color":[1,0,0,0]},{"offset":1,"color":[0,0,1,1]}]}
```

```json
{"type":"radial","center":[320,180],"radius":180,"stops":[{"offset":0,"color":[1,1,1,1]},{"offset":1,"color":[0,0,0,0]}]}
```

Coordinates are layer-local and finite within the coordinate budget. Linear endpoints must differ; radial radius must be positive. Each gradient has **2–16** stops with finite, strictly increasing offsets in `[0,1]` and finite sRGB RGBA channels in `[0,1]`. The first/last colors extend beyond the stop interval. Interpolation happens in **linear-premultiplied** color, including transparent stops; the gradient's premultiplied paint multiplies content and layer tint. An absent gradient means white paint. JSON Schema expresses stop count/ranges; endpoint inequality, stop ordering and cross-field semantics additionally require `Scene::validate`.

## Inline animated alpha masks

An optional layer `mask` contains `content`, optional `transform` (normal defaults), optional `animations` (empty), and optional `invert` (false). No nested mask/effects/gradient fields exist inside a mask. Its content uses the same shape/text/SVG/PNG types and reference validation as a layer.

In the v2 baseline, mask coordinates are **scene/output pixels**, independent of the parent layer transform. Shape/text masks use coverage; SVG/PNG masks use asset alpha. Mask transform opacity multiplies alpha first, then inversion produces `1-alpha`. Mask tracks use the same validation/evaluation helper as layer tracks, including duplicate-property, keyframe, finite-value and shared resource-budget checks. `Mask::evaluated_transform(frame)` evaluates those tracks deterministically.

## Ordered effects and compositing

Layer `effects` defaults empty and is omitted when empty. The v2 baseline tagged effects are `blur {sigma}` and `glow {sigma,color,intensity?}`. Sigma is output-pixel standard deviation, finite in `[0,64]`; glow intensity is finite in `[0,16]` and defaults to **1**. Glow color is sRGB RGBA in `[0,1]`. Effect order in the array is significant and preserved.

The contract is:

```text
content coverage/asset -> tint and optional gradient -> ordered effects
  -> inline mask -> layer opacity -> linear-premultiplied source-over
```

Blur uses normalized separable Gaussian weights truncated at radius `ceil(3*sigma)`, with transparent pixels outside the frame. Sigma zero is identity. Glow blurs source alpha, tints/clamps it and places the original source over that glow behind it. Effects precede masks, so a mask can clip a glow; frame boundaries clip offscreen support. Colors are decoded from sRGB once at the boundary. Final frames remain straight-alpha sRGB before Rec.709 video conversion.

## Resource limits and filter work

`ResourceLimits` retains the v1 budgets and adds asset/effect limits. Defaults:

| Resource | Default |
|---|---|
| Scene input bytes | 16 MiB |
| Output pixels / layer count / font count | 16,777,216 / 4,096 / 64 |
| Per-font bytes / aggregate text UTF-8 bytes | 32 MiB / 1 MiB |
| Layer + mask keyframes | 1,000,000 |
| Coordinate magnitude | 1e9 |
| Asset count / per-asset bytes / aggregate asset bytes | 256 / 32 MiB / 128 MiB |
| Shared native clip visible YUV + packets + RGBA/conversion payload | 128 MiB |
| Shared native AV1 reference-pixel payload | 256 MiB |
| Effects per layer / total effects in scene | 8 / 64 |
| Peak active Gaussian work per output frame | 4,000,000,000 pixel-taps |

Scene validation checks declarations, IDs, references, geometry, tracks, stop/effect values and work. Project/graphics readers enforce actual input byte budgets and parser/decoded-pixel limits; renderer allocation limits remain separate. The smaller bounded SVG importer limits still apply to SVG bytes. These are resource controls, not seconds caps.

`ResourceLimits::max_clip_frame_bytes` can lower the 128 MiB native frame pool;
`max_clip_reference_bytes` can lower the separate 256 MiB reference-pixel pool.
Cached/prepared snapshot and shared visible-plane clones retain their lease
until the last owner drops. Exact reference u16 planes are reserved at their
codec allocation boundary and follow shared reference slots. Other AV1/MP4
working state, queued decoder output, metadata/indexes, allocator overhead and
total process memory remain outside these gates.

Public `gaussian_filter_work(width,height,sigma)` returns checked two-pass work `pixels * 2 * (2*ceil(3*sigma)+1)`, zero for sigma zero, and `None` for invalid sigma/dimensions or arithmetic overflow. Layer effect work is summed in declared order. Validation sorts start/exclusive-end events to bound the **peak concurrently active** work across the complete timeline, without iterating frames or imposing a duration cap. Ending layers are removed before same-frame starts, so nonoverlapping effect layers do not incorrectly consume one joint frame budget. The budget is a conservative full-frame Gaussian cost, not a timing guarantee or whole-process memory bound.

## Explicit migration and schema commands

`migrate_to_v2(&Scene)` first validates the source. It clones a valid v1 scene, changes only `schema_version` to 2, validates the result and returns it. IDs, field values, timing/FPS, seed, colors, fonts/content and animation arrays remain unchanged; no assets/effects are synthesized. Valid v2 input is idempotent. Invalid/unknown-version input fails. Writing a migration is a separate project/CLI operation that must protect inputs and target a separate output.

```sh
cd .
cargo test -p rve-scene
cargo clippy -p rve-scene --all-targets -- -D warnings
cargo run -p rve-scene --example schema -- 2 > .tmp/scene-v2.schema.json
cargo run -p rve-scene --example schema -- 1 > .tmp/scene-v1.schema.json
cmp schema/scene-v1.schema.json .tmp/scene-v1.schema.json
```

The default schema example emits v11; pass `1` through `10` explicitly for a frozen legacy contract. Do not overwrite old schema files with default output. The original 14-test v2 result is historical; subsequent tests cover strict version presence, floor sample clocks, active audio work, UTF-8 cues, local reverse clocks, procedural work, vectors, compositions, cameras and shaped-cluster text. Whole-workspace results are recorded in the progress/acceptance ledgers.

## Version 3 local time and procedural content

V1/v2 reject `audio`, layer `timeline` and layer `motion_path` keys even when null, plus particle content in layers or masks. V3 omits these optional fields when absent. `migrate_to_v3` validates and changes only the version; `migrate_to_v2` remains an explicit v1→v2 operation and rejects later downgrades. CLI migration now defaults to v11 and preserves the source and relative asset root; explicit target 3 remains available for v1–v3 input.

`timeline` is a `TimelineChain` with bounded outer→inner stages. Each stage has `mapping` and `stagger_index`; mapping declares `start_frame`, `delay_frames`, `stagger_frames`, `duration_frames`, optional positive finite `iterations` (null means unbounded) and `direction`. Mapping uses integer half-open iteration ranges, not accumulated seconds. An inactive map hides the layer. Transform tracks evaluate on the mapped local frame; their local endpoint budget follows the innermost stage. Masks keep their independent global clock. At most sixteen mapping stages execute per layer. [Animation API](../crates/animation/README.md) documents reverse/alternate and endpoint conventions.

`motion_path` contains `path`, `start_frame`, `end_frame`, optional easing and `orient_to_path`. Path geometry has connected line/cubic segments and an optional affine matrix. Sampled position is added to animated x/y; orientation adds the tangent angle and reverses it for a reversed local clock. Values hold outside the path interval. Bounded compiled lookup tables are reused, with a conservative 32 MiB total working-set admission. Arc length uses documented bounded chord approximation rather than exact integration. The direct Rust path API uses at least three intervals per cubic, even when one or two are requested, and charges the resulting lookup entries against its configured work limit; this prevents an exactly symmetric closed cubic from disappearing when its endpoints and midpoint coincide. Floating-point and sampling approximation limits remain.

`{"type":"particles","emitter":{...},"radius":...}` draws an analytically evaluated circle union. Births depend on immutable scene/emitter seeds and counters, not seek history or a mutable RNG. Layer particles use mapped local time; particle masks use global time. Radius/transform/paint/effects/opacity follow ordinary layer semantics. CPU exact area and Metal Vello geometry rasterize the true union; overlapping particles receive layer opacity once. Configured live-particle, geometry, intersection and raster-work caps may reject expensive content. These are per-frame resource limits, never seconds caps. See [renderer contract and runnable example](../crates/render/README.md).

## Version 3 audio and word cues

`audio` declares `sample_rate`, mono/stereo `channels`, WAV `assets:{id,path}`, ordered `tracks` and optional `word_cues`. Audio assets are separate from SVG/PNG assets. Track fields are `id`, `asset`, exclusive `start_frame`/`end_frame`, source-domain `source_start_sample`/optional `source_end_sample`, gain (default1), sample-position fades (default0), `loop` (defaultfalse) and an explicit output×source channel matrix. Header/source-range/rate-pair checks run at project admission.

Every output boundary is `floor(frame * fps.denominator * sample_rate / fps.numerator)`. Adjacent intervals tile exactly; the whole output has the floor scene sample count. Trimming/repetition happens before continuous resampling, and fades/mixing use output sample positions. Nonloop EOF contributes silence until track end. Cues are ordered, nonoverlapping `{text,start_sample,end_sample}` metadata on that same output clock; there is no speech recognition, automatic lyric layout or glyph-level highlighting yet.

Defaults bound 32 assets,64 tracks,16 active tracks,4 GiB per source and 16 GiB aggregate snapshot disk bytes. Files are copied/hashed/validated in bounded blocks, then independent logical cursors decode the immutable private snapshots. Marked stages hold OS locks and support safe orphan cleanup; legacy/unmarked data is preserved. [AUDIO.md](AUDIO.md), [STAGING.md](STAGING.md) and AUDIO_LONG_FORM.md define exact supported formats, RIFF limits and measured scope.

MP4 remains silent. An audio scene requires both `--audio-output` and `--sync-manifest` when rendered; the finalized manifest is published last. A failed commit may leave finalized files without a manifest, never a false complete bundle. Published paths are never removed as rollback. The original [sync study](../examples/sync-study/scene.json) has independent full video/WAV decoding and measured sub-sample flash/click alignment. Automatic dual-file player synchronization and compressed audio muxing remain separate gates.

## Version 4 vector content

V1–v3 reject `vector` content in layers and masks. V4 adds `VectorShape` with inline or named SVG geometry, explicit fill rule/contours, optional stroke style, arc-range reveal and compatible topology morph. Ordinary vector reveal/morph clocks use the explicit timeline if present, otherwise `global_frame - start_frame`; legacy transform tracks keep their old clock, and vector masks use global time. All sources/targets resolve against immutable bytes and validate before project admission. Reused renderer edits also recheck byte-dependent aggregate budgets. [VECTOR.md](VECTOR.md) contains the complete wire examples, geometry/paint semantics and bounded work/cache rules; ADR 0012 records the decision. `migrate_to_v4` explicit migration preserve earlier IDs/values/assets/time in a separate new file.

## Version 5 visual composition library

V1–v4 reject root `compositions` presence, including empty/null, and composition content. V5 adds definitions with local layers/native viewport/duration/background/seed, sharing the global root font/asset library and rational FPS. Scene19 can restrict font selection through explicit ordered scopes without adding child font declarations. Reference DAGs validate cycles/depth and aggregate work without exponential expansion. `{"type":"composition","composition":"id"}` uses an explicit mapped or start-relative child clock, with out-of-range transparency. Isolated linear float child output is sampled into the parent before group appearance and opacity once. Root audio remains separate; audio-bearing child definitions and composition-as-mask fail. [COMPOSITIONS.md](COMPOSITIONS.md) and ADR 0013 define complete semantics, resource limits, scoped cache/adapters and tests. `migrate_to_v5` changes only the version after validation; v4 and older migration targets reject newer inputs.

## Version 6 cameras and layer depth

V1–v5 reject root/definition `camera` and layer `depth` field presence, including null/default/empty values. Version-aware composition deserialization applies the enclosing version to every nested layer. V6 omits absent cameras/depth and preserves previous rendering when absent; `migrate_to_v6` changes only the validated version and adds no camera. V5 and older migration targets reject v6 input.

An owner camera declares `position:[x,y,z]`, a tagged positive perspective focal length or orthographic pixels-per-unit, and positive `near < far`; optional zoom, roll, painter/depth order and bounded property tracks extend it. Layer depth is a static `z` with optional keyframes and requires an owner camera. Camera tracks use the owner frame; depth uses the layer local clock. Inclusive clipping and optional stable far-to-near order precede child expansion. This is a fixed-axis billboard model, with pan/dolly/zoom/roll and real depth-dependent parallax; pitch/yaw, arbitrary tilted planes, meshes and full 3D are not implemented. [CAMERAS.md](CAMERAS.md) supplies exact fields, math, mask/effect spaces, resource/cache semantics and examples.

Opt-in agent/MCP document inspection retains the source version and advertises exact isolated `oneOf` branches 1–18 for inspection and scene-edit inputs. It never migrates a legacy document. Its separate 1 MiB serialized response-document cap does not reduce the local 16 MiB scene-file admission limit. MCP_INSPECTION.md defines that interface boundary.

## Version 7 shaped-cluster text motion and manual karaoke

V1–v6 reject layer `text_motion`/`karaoke` presence, including null/default values in composition definitions. V7 accepts these fields only on ordinary text layers; text masks remain static. Their absence preserves the legacy bitmap path. `migrate_to_v7` validates and changes only the version; older targets reject v7.

`text_motion` animates atomic shaped clusters using the existing transform tracks/easings, fixed layout anchors and checked stagger scheduling on the layer's local clock. `karaoke` binds exact nonoverlapping UTF-8 source byte ranges to manual root audio word cues, with whole-cluster alignment checked against admitted immutable fonts. Its explicit root sample clock stays independent of child/local visual retiming. `step` and discrete `cluster_sweep` select replacement sRGB palette colors; linear-premultiplied assembly preserves painter order before ordinary effects/mask/opacity. No ASR, inferred timing, arbitrary character splitting or continuous geometric wipe is implied.

[TEXT_MOTION.md](TEXT_MOTION.md) defines fields, endpoint/whitespace/bidi behavior, paint math, cache identity and budgets. Layout pools are bounded to512entries/32 MiB, with 16,384glyphs/16 MiB masks per entry. Root-frame text work charges viewport pixels times `(2*visible_cluster_groups + visible_bitmap_glyphs)` against268,435,456units, including repeated definitions and cached layouts. Bitmap magnification can soften edges; crisp outline extraction remains separate work. Final full-source validation/export evidence is recorded separately from this wire contract.

## Version 8 reusable 2D rigs and acting

V1–v7 reject `rig` at root/composition boundaries and layer `rig_attachment`/`rig_playback` even when null/empty/default. V8 accepts an optional owner `rig:{bones,poses,expressions,playback}`. Bones have stable IDs, optional owner-local parents and rest transforms; named pose overrides add local bone transforms, while named expression overrides add part transforms/opacity. Named-state playback uses existing easing types; use explicit step for discrete artwork. `rig_attachment:{bone,mask_space?}` defaults masks to owner space, with `bone` as the alternative. Composition-instance `rig_playback` replaces the child's complete playback and samples the already-mapped child clock. `migrate_to_v8` validates, preserves source data and changes only the version; older targets reject v8.

Bone FK is `parentWorld * rest * poseDelta`; attached source placement is `boneWorld * existingLayerTransform * expressionDelta`. All six affine coefficients, including shear, survive owner camera projection and CPU/Metal sampling. Owner masks remain independent; bone masks use `boneWorld * maskTransform`. Expression opacity multiplies part opacity once; isolated composition opacity applies once to the completed child. Part-local animation and root-audio karaoke remain on their existing clocks.

Intermediate FK must remain finite f64, but may be compensated by descendants/parts/camera. Final post-camera source/mask coefficients and inverse must be finite f32, with nonzero rank in f64 and in the f32-rounded coefficient domain. Intentional zero scale is transparent; unrepresentable or rank-collapsed nonzero geometry fails with path/frame context before frame-cache reuse. This is bounded data-only FK, with no IK, skinning, physics, automatic lip sync or full 3D.

Defaults allow 256 bones per rig, 64 ancestry levels, 4,096 declared bones globally, 128 poses/expressions per rig, 65,536 aggregate overrides in each palette category and the existing 1,000,000 keyed-state total. Static/DAG admission and a shared runtime counter cap root bone/part evaluations at 65,536. Per-tree motion-path preparation is limited to 64 entries/32 MiB then released; no per-frame retained rig cache or per-bone target is added. [RIGS.md](RIGS.md) supplies exact fields, spaces, interpolation, lazy transparency and effective-cache semantics. Final execution/export evidence remains separately recorded.

## Version 9 trusted effects, liquid geometry and output dithering

Versions 1–8 reject root `output`, layer `backdrop`, new effect variants and `liquid_field` content in sources or masks, including null/empty/default presence where applicable. Their published schemas remain unchanged. `migrate_to_v9` validates, changes only the version and creates no effects, fields or output setting; project/CLI migration writes a new file beside the original assets. Older targets reject v9 input.

The new source effects are `drop_shadow`, `bloom`, `grain`, `displacement` and `kernel`. Their array order remains significant. `clock:"owner"` selects the already-mapped native visual frame; `"layer"` selects the part-local frame. Positive `hold_frames` groups integer frames into deterministic ticks. Seeds preserve all 64 bits. `Layer.backdrop` carries `{sigma,tint,refraction?}` and replaces covered regions with a filtered snapshot of completed lower siblings, after source effects and masking. Source RGB is not an implicit glass tint.

`Content::LiquidField` contains 1–32 animated circles, a smooth-union width and soft-edge width. Source blob tracks sample layer-local time; mask blob tracks sample owner time. The evaluator admits canonical finite f32 geometry before cache lookup. Four output-pixel samples supply coverage through the complete source/mask inverse; this is a bounded SDF model rather than exact vector pixel area.

Root `output:{dither:{type:"ordered_bayer8"}}` opts into spatial Bayer8 RGB quantization after root unpremultiplication and sRGB transfer. Absent/null output or absent/null dither keeps legacy quantization. Alpha retains nearest-half-up quantization. Children remain float and never encode or dither.

`kernel` contains an installed stable ID and up to 16 numeric parameters; it cannot contain WGSL, callbacks or include paths. Default CLI/MCP admission accepts only the built-in `posterize-linear-v1` with integer levels 2–256. An embedding Rust host may explicitly install paired Rust/WGSL kernels through an immutable registry; installed code fingerprints participate in source/frame/resume identity. Unknown IDs and invalid descriptor parameters fail before jobs or cached pixels are accepted, including unused definitions.

[EFFECTS.md](EFFECTS.md) specifies formulas, wire examples, host ABI, scratch ownership and conservative per-frame work. New effect/liquid tracks join existing aggregate keyframe and occurrence-weighted DAG limits. These limits constrain work and memory rather than video seconds.




## V10 rational temporal exposure

V10 introduced true temporal motion blur with rational sample times. Root output uses 2–16 fixed, centered midpoint samples over a rational shutter width of 0–1 frame, with explicit endpoint clamp. Every visual clock receives the fractional sample; native linear premultiplied float results are summed before one final color encode, dither and readback. Absent or zero-width exposure uses the exact single-integer path. `PreparedFrame` supplies the same admitted states, geometry and text plans to cache keys and drawing, including aggregate work and memory limits. [Temporal contract](TEMPORAL.md) and ADR0018 define scope. This retained v10 contract also applies under current default 19.

```json
{"schema_version":10,"output":{"temporal":{"type":"motion_blur","samples":8,"shutter":{"numerator":1,"denominator":2},"boundary":"clamp"}}}
```

This is a root/output fragment, not a complete scene. Samples are 2–16; denominator is 1–1024 and numerator is 0–denominator. The centered midpoint offset is `a*(2*i+1-N)/(2*N*b)` frames, evaluated on checked rational clocks and clamped to `[0,duration_frames-1]`. Width 0 and absent temporal settings select one unchanged integer sample; migration enables no shutter. Frozen versions 1–9 reject `output.temporal` presence, including null, and composition definitions still cannot own output settings.

Transforms/easings, masks, nested/looped/reversed timelines, paths, particle birth/death/ballistics, vector reveal/morph, cameras/depth ordering, rigs/expressions, liquid fields and cluster text motion all receive fractional state. Masks retain owner time; root lyrics retain exact root audio-sample time despite child retiming. Discrete grain/displacement/refraction and trusted-kernel ticks floor the selected exact clock before held-phase division. Loop tails hold the last authored local sample until the half-open next iteration; they do not interpolate across a loop boundary. Audio production and one AV1 frame per integer output timestamp remain unchanged.

`PreparedFrame` admits every sampled tree, effective placement/geometry/text plan and aggregate work before cache acceptance; drawing consumes that same object. Work charges sum across samples, including unused-definition/static limits and runtime text/geometry costs. Metadata is capped at 128 MiB with graph headroom, and the optional root exposure plane adds 16 bytes/pixel within existing backend lifetime admission. Final dither/color encoding/readback occurs once after linear premultiplied accumulation. Shared fraction/affine checks preserve exact endpoint decisions and reject unsupported composed f32 rank; no arbitrary duration cap is introduced.



The original [temporal study](../examples/temporal-study/scene.json) is 640 × 360, 30 FPS, 90 frames / three seconds, silent, with 8 shutter samples. Both movies independently decode all 90 frames, exact PTS 0/30–89/30 and terminal 90/30; decoded individual frame durations remain null. The 42,282-byte files are byte-identical. Initially 90 cache misses execute 90 output renders, 720 root sample draws and 90 readbacks; the warm run has 90 hits, 0 draws / 0 readbacks but still freshly encodes all 90 AV1 frames. Benchmarks disclose timings, memory and limits. This short fixture does not close broader quality, device, profiling, long-form, named-client, release, external human-review or all fifteen style / all eight reference gates. The original Master Prompt remains active and the framework extension remains queued.

## V11 held vector drawings

Optional `Layer.geometry` contains `source_boil` and/or `mask_boil`; an empty modifiers object is invalid. Each modifier requires vector content in its corresponding role and stores `path_id`, rational `drawing_rate_hz`, two-axis `amplitude`, optional `seed` and ordered semantic `point_ids`. Move/Line each contribute one slot, Cubic contributes its two handles then endpoint, and Close contributes none. Aliases must agree exactly in source and morph target; explicit duplicate closing endpoints share the Move ID. Unknown fields fail. Versions 1–10 reject `geometry` presence, including null, in root and composition layers. Scene11 migration enables no modifier.

Source boil uses the existing vector local/timeline sample; mask boil uses owner visual time. Checked rational conversion retains the full u128 held phase. Perturbation occurs after morph and before flattening, reveal/dashes and stroke expansion; both-zero amplitude preserves admitted legacy geometry/cache identity. [LINE_BOIL.md](LINE_BOIL.md) specifies deterministic domains, raw CPU fills, bounded Metal auxiliary normalization, cache keys and separate stored/dynamic resource limits. ADR0020, the [schema](../schema/scene-v11.schema.json) and [original study](../examples/line-boil-study/README.md) provide the decision, wire contract and reusable authoring example; their scoped evidence does not complete style/performance/human-review gates.

## V12 indexed paint, sampling and strict pixel owners

`IndexedImage` retains admitted PNG indices/palette for nearest paint and exact rational palette cycling. Source and mask raster sampling are explicit independent fields. Spatial grids, palette quantization and discrete alpha outlines operate within bounded work limits. Root/composition `PixelCanvas` owners declare strict palettes and integer placement constraints; supported final output writes exact declared channel codes without a transfer round trip. Normal floating-point layers retain their separate precision domain. Frozen versions 1–11 reject the new content/effect variants and field presence. [PIXELS_AND_OUTLINES.md](PIXELS_AND_OUTLINES.md), ADR0022 and the [schema](../schema/scene-v12.schema.json) define complete wire rules, limits and evidence scopes.

## V13 ordered procedural brush strokes

`Content::BrushStroke { stroke }` serializes with tag `brush_stroke`. Required fields are `source`, positive finite `width`/`spacing`, `tip { aspect, angle_deg, hardness }`, `opacity`, `pigment_variation`, `jitter`, `grain { amount, cell_size }` and `seed`; only `reveal`/`morph` may be absent. Unknown fields fail, and schemas express strict positivity for width, spacing and grain cell size. The source is the existing inline/named-SVG vector contract. Scene13 source/mask boil can modify vector or brush path geometry, retaining exact full-u128 phases. Older Scene 1–12 reject brush content recursively, including dormant definitions; strict PixelCanvas owners reject it explicitly.

Preparation generates a fixed arc-distance lattice before reveal or offscreen culling, preserving per-dab identity and original order. Soft elliptical dabs apply continuous local grain, four coverage samples and linear-premultiplied source-over; layer tint/gradient, existing effects/mask and whole-layer opacity retain their established order. The CPU and trusted WGSL consume common bounded numeric plans, with no painted CPU coverage upload. [BRUSHES.md](BRUSHES.md), ADR0023 and the [schema](../schema/scene-v13.schema.json) specify membership, deterministic domains, numeric bounds and independent proof. Runtime availability does not add BrushStroke to frozen authoring 1 or establish full painterly-style/human acceptance.



## V14 sampled shaped-glyph distance fields

`Content::GlyphField { field }` serializes with tag `glyph_field`. Its strict required fields are `glyph { text, font, size, max_width, alpha_threshold, texel_size, distance_range }`, `blobs`, `operation`, `smoothness` and `soft_edge`. Size/wrapping width are positive finite; threshold is 1–255, native cell size `h` is 0.5–4, truncation range `R` is 2–128, circles number 0–32, smoothing `k` is 0–128 and softness is 0–64. Operations are `union` and `intersection`. Semantic validation requires `R >= k + soft_edge/2 + 2*h`. Existing LiquidBlob track syntax/defaults apply. Scene 1–13 reject the content recursively, including masks and dormant/programmatic nodes; strict pixel owners reject it, and text motion/karaoke remain Text-only.

Pinned native glyph alpha is bilinearly sampled and source-overed in shape order, rounded once to A8, then thresholded. Exact discrete squared Euclidean transforms generate a truncated signed sampled-mask proxy, which is approximate distance to the thresholded glyph boundary rather than exact vector-outline/pixel-square distance. Post-threshold empty masks become constant `+R`, including non-whitespace threshold 255 cases. Four output quarter samples combine circles in authored order before one glyph operation and final coverage. Existing paint/effect/mask/opacity order applies once. Source time is owner time unless an explicit timeline remaps it; `start_frame` only controls visibility. Mask circles retain owner time.

[GLYPH_FIELDS.md](GLYPH_FIELDS.md) and ADR0024 define checked common-origin rebasing, native border/bilinear semantics, visit/work/ownership limits and actual CPU/WGSL proof.


## Scene19 ordered font scopes

Scene19 adds optional `font_scope: [font_id, ...]` at root and composition
boundaries. An absent or null root scope uses all root `fonts` in declaration
order. An absent or null composition scope uses the root effective scope, never
its caller's scope. An explicit empty list selects no fonts. Scope order controls
fallback; IDs must be distinct and resolve in the root declaration pool. A
Text/GlyphField source or mask's primary font must belong to its owner's effective
scope. All definitions, including dormant ones, validate these rules. Scene1–18
reject scope-field presence, including null and empty arrays.

The root declaration pool remains limited to **64 fonts**, each scope to 64 IDs,
and explicit references across root and all definitions to 4,096. Existing font
byte and renderer work limits also apply. Renderers retain one active font
database and separate bitmap/layout cache identity by ordered scope and captured
font bytes. Scoped selection applies to legacy and shaped text, GlyphField
sources/masks and owner-selected text measurement/fitting.

Scene19 frame keys include the effective ordered scope at each visible text
source/mask and the captured bytes of fonts in those scopes. Dormant definitions,
ended children and unread collapsed masks do not add font dependencies to that
frame. Temporal exposure includes the dependencies of every admitted sample.
Full project/job hashes and prepared-frame snapshot ownership retain the complete
input identity. Explicit `migrate_to_v19` preserves absent scopes and changes only
the version after validating the source.

Scene19 managed imports namespace recipe font IDs, freeze an implicit host root
scope before extending the pool, and retain explicit source scopes on imported
definitions. Source fallback order and unrelated host selection stay independent.
Recompose and detach preserve old declarations; repeated revisions may reach the
64-font limit and fail before publication. [STYLE_RECIPES.md](STYLE_RECIPES.md)
documents the direct CLI path and other compatibility restrictions.
Font-scope validation records the tested
CPU/Metal, cache, snapshot and lifecycle cases; it does not close broader
visual-quality, performance or human-review acceptance.

## Scene24 bounded video-clip source contract

Scene24 adds `AssetKind::Clip` and `Content::VideoClip` as the versioned source
contract for the mandatory video-clip importing path. A clip asset is a
project-relative MP4 path; the content record is:

```json
{"type":"video_clip","asset":"clip","width":320.0,"height":180.0,
 "source_fps":{"numerator":30000,"denominator":1001},
 "source_start_frame":0,"source_frames":150}
```

`width`/`height` are positive finite placement dimensions. `source_fps` must
have positive numerator and denominator. `source_frames` is at least one and
`source_start_frame + source_frames` must fit in `u64`. A clip content record
must reference an asset declared with kind `clip`; a clip asset cannot back
image/SVG content. Clip content is rejected in masks in Scene24. Scene1–23
reject clip asset declarations or clip content, including dormant definitions,
before conversion; changing the schema version is the only migration action, so
legacy scenes carry no implicit clip source.

`Content::video_clip_source_frame(scene_fps, local_frame)` defines the checked
floor mapping for integral samples:
`source_start_frame + floor(local_frame * scene_denominator *
source_fps.numerator / (scene_numerator * source_fps.denominator))`. It returns
`None` for non-clip content, invalid rates, arithmetic overflow or a mapped
frame at/after the declared source range. Edit and export must use this same
rule. `video_clip_source_sample` extends it to rational samples: the fractional
owner-local time is retained through the rate conversion, then the source index
is floored. Explicit layer timelines map the full sample before conversion.

Project open captures declared clip bytes within the existing per-asset and aggregate budgets. Captured snapshot identities participate in package digests and frame-cache keys. With `clip-decode` enabled, project open validates the source range and exact CFR metadata and creates a bounded incremental cursor. CPU and GPU paths composite the captured source frame. Out-of-order reads seek to a keyframe where supported and otherwise rewind. Without the feature, preview and render report that decoding is disabled.

The source-color admission supports limited- and full-range BT.709 within the documented metadata bounds. VFR timing, edit lists, embedded audio and unsupported color metadata fail admission. Use a separate synchronized WAV timeline for audio. See [CLIP_DECODE.md](CLIP_DECODE.md) for pixel formats, metadata assumptions, timeline mapping and decoder limits.

The [published Scene24 schema](../schema/scene-v24.schema.json) remains frozen. Historical clip validation records the tested fixtures and their source and backend scopes.

## Scene25 independent clip source clock

Scene25 adds optional `clip_clock: {"numerator":1,"denominator":2}` to a
video-clip layer. Both terms must be positive. The source time is the exact
owning-visual sample minus `start_frame`, multiplied by this rational rate;
the source frame is then selected using the clip's source frame rate and
trim. Layer transform tracks retain their existing owner/timeline clock. An
explicit layer timeline continues to gate visibility and transforms but does
not retime the independent clip source. Samples whose exact scaled fraction is
not representable fail explicitly. The separate audio timeline is not retimed.

Without `clip_clock`, Scene25 retains Scene24 clip behavior. Scene1–24 reject
this key even if it is null; the published old schemas stay unchanged. Explicit
migration to Scene25 leaves the field absent. This does not expand the frozen
agent interface, which remains limited to Scene18.

## Scene26 audio track playback rate

An audio track may specify `playback_rate: {"numerator":2,"denominator":1}`.
Both terms must be positive; absence preserves the original unit-rate behavior.
The rate acts on the source clock after source trim and continuous looping and
before output-rate mixing and fades. It changes pitch. Cue projection follows
the same exact rational clock and finite-source rounding. Scene1–25 reject the
field even when explicitly null; migration leaves it absent. FFT planning and
resource admission may reject ratios whose exact blocks exceed configured
budgets. Audio is still a separate declared asset: embedded clip audio and
automatic audio/video linking are not implemented. Existing MCP interfaces
remain frozen. Track start and end use independently floored output-sample
boundaries; at fractional frame rates this can differ from the exact frame
timestamp by less than one output sample.

## Scene27 audio transition windows

An audio track may specify `"transition":{"fade_in":{"start":8000,
"end":16000},"fade_out":{"start":32000,"end":40000}}`. Each optional
window is an absolute output-sample interval inside the scene, with `start <
end`. Incoming gain is zero before its interval and one after it; outgoing
gain is one before its interval and zero after it. Inside an interval the gain
is linearly interpolated using the exact integer sample offset. The factors
multiply each other and the existing track gain/fades. A track may occupy only
part of a window without resetting it. Scene1–26 reject the `transition` key
even when null; explicit migration leaves it absent. Frozen agent interfaces
remain unchanged. These audio curves do not promise a match to visual opacity.


## Scene28 PNG source rectangles

`image_region` adds an independently editable source rectangle for a declared
PNG asset, usable as a layer or mask, including inside composition definitions:

```json
{"type":"image_region","asset":"picture","width":360,"height":240,"source_rect":[40,20,120,80]}
```

`source_rect` is `[sx, sy, sw, sh]` in original PNG pixels; `sw` and `sh`
must be finite, positive and have representable endpoints within the scene's
coordinate budget. `width` and `height` are positive local destination
dimensions. Out-of-image source areas clip the destination proportionally when
the asset's actual decoded dimensions are known. Interpolation uses the original
PNG, including neighboring texels outside the source rectangle. Old scene
versions reject this new content in layers and masks. SVG source regions and
strict pixel-canvas ownership are not admitted.

Canvas `draw_image_region` normalizes negative source and destination dimensions
independently before applying its current transform; neither negative extent
flips the image. Exact native translation/rotation/scale reconstruction remains
required. The GPU nearest path currently admits a bounded axis-aligned exact
dyadic grid; general nearest-region support remains open. Bilinear GPU sampling
uses a conservative precision admission and may reject safe values. Pixel output depends on backend and admission; decoded output and other platforms require separate evaluation.


### Source-aware managed migration to Scene28

The source implementation provides explicit Scene28 migration for a verified
whole-scene Compiler1 owner or verified managed instances. It retains source
identity and validates ownership before and after the version transition.
Whole-scene receipts continue to attest their canonical Scene17 compiler
output; manually changed owned scenes fail without being detached. Instance
migration preserves unrelated permitted scene content. Scene18 font-scope
migration adds namespaced font IDs and can rebuild scoped subtree digests.

The GUI prepares managed upgrades in the background from the current captured
draft and existing recipe store; it retains captured font/media/audio/clip
inputs and does not automatically save. It keeps undo/redo binding state and
rejects stale results. A new font alias must map to matching captured font
bytes. CLI `migrate-managed --target-version 28 --expected-hash HASH --output
NEW_SCENE` works from a saved, source-verified project and publishes a separate
file beside the assets. Without a target, existing whole-scene and instance
defaults remain 20 and 19, respectively. The source store currently supports
Unix; this migration is unavailable through it on Windows.

Migration reads up to 16 MiB of raw source data per pass, up to 64 sources;
preparation and revalidation can read up to 32 MiB total, with typed heap
allocations additional. Cancellation is cooperative around source compilation
and input admission. The managed upgrade guide
describes the workflow and the continuing source-owned edit restriction.
Full managed GUI migration/undo/save and cross-platform runtime acceptance
remain open. The frozen MCP interface is unchanged.

## Scene29 editable Canvas text

`Layer.text_layout` is optional and applies only to `Content::Text`. It stores
`alignment` (`left`, `center`, `right`) and optional positive `max_width`. The
anchor is the alphabetic baseline. Native shaping supplies the unwrapped line's
advance and baseline at preparation time, so later font/text/anchor edits do not
leave baked offsets. Maximum width condenses horizontally without wrapping.
The legacy Text `max_width` wrap field has no effect under this policy.

Absent policy retains existing text semantics. Versions 1–28 reject the new
field, including explicit null; serialization omits None. Gradient, per-cluster
text motion, karaoke and strict PixelCanvas combinations are rejected for this
initial route. Native bidi direction remains automatic; explicit browser
direction, other baselines, strokeText and browser pixel equivalence stay open.


The Canvas version-1 document accepts explicit `fonts` declarations and
`set_font`, `set_text_align`, `fill_text` commands. Font-bearing CLI imports
validate captured inputs and keep source/output in one project root. The
compiler preserves text, labels, native TRS, clipping and named motions in
the current scene version. It does not execute JavaScript. Ordinary migration to 29 preserves
legacy text placement and refuses managed ownership; existing source-aware
Scene28 upgrades remain available. Scene29 source-aware upgrades remain open.
