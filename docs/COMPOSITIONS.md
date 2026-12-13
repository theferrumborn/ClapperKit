# Nested visual compositions — scene v5

V5 adds a root `compositions` library and `{"type":"composition","composition":"definition-id"}` layer content. Definitions are reusable visual scenes with `id`, positive `width`/`height`/`duration_frames`, optional `seed` (0), explicit `background` and `layers`. They share the root's font/asset tables and exact rational FPS. Scene19 adds ordered `font_scope` selection from that root font table; absent composition scopes inherit the root scope rather than their caller's scope. Definition-local layer IDs may repeat; references to fonts/assets always resolve in the global root library. Child definitions have no independent FPS, font/asset declarations or audio. Unknown fields, including audio-bearing child documents, fail instead of being discarded. Root scene audio continues to use its existing checked sample clock.

```json
{
  "schema_version":5,"name":"One reusable visual","width":64,"height":32,
  "fps":{"numerator":30000,"denominator":1001},"duration_frames":60,
  "background":[0,0,0,0],"fonts":[],
  "compositions":[{
    "id":"mark","width":24,"height":24,"duration_frames":30,
    "background":[0,0,0,0],"layers":[
      {"id":"left","content":{"type":"rect","width":16,"height":16},"color":[1,0,0,1]},
      {"id":"right","content":{"type":"rect","width":16,"height":16},"color":[0,1,0,1],"transform":{"x":8,"y":8}}
    ]
  }],
  "layers":[{"id":"instance","content":{"type":"composition","composition":"mark"},
    "start_frame":5,"color":[1,1,1,1],"transform":{"x":8,"y":4,"opacity":0.5}}]
}
```

V1–v4 reject the new root key even when empty/null and reject composition content. Their schemas remain frozen; [v5 schema](../schema/scene-v5.schema.json) is separate. Explicit migration preserves older values/IDs/timing in a new file and refuses downgrades. A composition is not allowed as an inline mask; ordinary text/shape/vector/image masks on the instance and descendants remain supported. Loading external scene files and mixed-FPS/audio-bearing child imports are not part of this contract.

## Time, isolation and color

An active composition layer uses its explicit timeline mapping if present, otherwise `containing_frame - start_frame`. Its child becomes transparent outside its half-open duration; there is no implicit hold, loop or stretch. Use the existing checked timeline for delay, stagger, reverse and looping. Layer transform animation retains its existing containing-scene clock. Child masks use the child's current scene frame, while an instance mask uses the containing parent's frame. Root timestamps remain exact rational timestamps, including fractional FPS. Definition particle seed is root seed XOR definition seed; repeated instances have deterministic independent local clocks and no mutable shared simulation state.

Render every child at its native viewport into an isolated linear-premultiplied float accumulator. Descendant output clips at the child's edges. The completed float surface is sampled with the existing bilinear/viewport coverage semantics into the parent; scaling enlarges that precomposition rather than re-rasterizing its vectors at parent resolution. Apply instance tint/gradient, ordered effects, parent-space mask and opacity once before source-over. Overlapping opaque children inside a 0.5-opacity group therefore have alpha0.5 throughout their union, including the overlap. Child float color/alpha is not encoded to RGBA8 between nesting levels.

CPU uses depth-first float targets and releases child scratch after sampling. Metal uses the same evaluated tree and actual Vello rasterization, binds the child GPU accumulator directly as a read-only float source, and waits for its submitted uses before releasing temporary buffers. It performs sRGB encode and padded CPU readback only at the root. No CPU rendered frame or coverage bitmap replaces child GPU rendering. Actual Metal tests instrument one root readback for nested children and verify sub-byte alpha survives until final encoding.

`Scene::evaluate_tree(frame)` is the shared borrowed active clock walk used by rendering, graph construction and project frame-cache dependency state. Scoped instance keys prevent duplicate local layer IDs from colliding in text, vector, motion-path and particle caches. The validated graph names child target resources and dependencies explicitly.

## Resource and input admission

Validate all definitions, including unused ones, before expanding active instances. Missing IDs, duplicates, cycles, excessive depth and exponential repeated work fail with bounded diagnostics. Memoized checked/saturating DAG costs avoid expanding an exponential tree just to reject it. Source byte/keyframe/text/asset/vector/procedural budgets remain aggregate across the whole document, while repeated references count toward expanded work. Imported SVG command counts also use DAG multiplicity after immutable bytes resolve.

Default structural ceilings are256definitions,16reference levels and4096declared/expanded layers. Expanded pixel work is268,435,456; conservative nested target admission is1GiB, with actual CPU/GPU allocation/device limits enforced separately and existing caches charged alongside live targets. Gaussian work, source/expanded vector commands and active particles have independent limits. Complex valid geometry may fail the smaller runtime work limits. Per-frame geometry counters span every nested child and warm prepared-cache use; they do not reset for each repeated definition. This includes67,108,864 CPU vector-area work and separate1,048,576 limits for prepared vector vertices and particle contour vertices, plus particle union/boolean work counters. These are resource controls, not duration caps or process-wide RSS guarantees. Vello/driver/allocator memory and unrelated applications are not represented by the owned-buffer budget.

Immutable input snapshots include the global asset/font bytes once. Scene19 frame dependencies include only the ordered font scopes used by visible text sources and masks across admitted samples; full project snapshots still retain all declared inputs. See [Scene19 font scopes](SCENE_FORMAT.md#scene19-ordered-font-scopes). Named SVG sources in every definition validate even when unused. Reusing a Renderer after edits rechecks byte-dependent topology admission: the signature includes definition boundaries/IDs and every composition reference occurrence, not only the unchanged vector sources. A development probe that added130references to one SVG definition now fails equally in fresh and reused renderers.

Frame keys traverse active child state, including viewport/background/effective seed, transforms/masks/effects, evaluated vector ranges/progress and active byte dependencies. Future inactive child edits keep hits; active edits miss. Ended transparent children are omitted. Oriented motion paths also key the effective reverse flag: equal local frame/position can have opposite tangents and different output. Full project/job hashes still include the complete document and all declared immutable input bytes.

## Shared adapters and evidence

The existing `update_scene` operation authors the definition library. `add_layer`, `add_animation` and `apply_effect` accept an optional `composition` ID to edit a definition's local layer list; omission retains root behavior. Optimistic hashes and validation-before-persistence apply to either scope. Unknown scope, invalid cycles and unsafe input changes fail before replacing a scene. `add_scene` retains its separate-document meaning. Current palette presets retain root-layer behavior; they are not a complete nested style grammar.

The [original nested study](../examples/nested-study/scene.json) uses two reusable definitions/two nesting levels, repeated overlapping marks, native child glow, parent/child masks, forward/reverse/delayed clocks, group opacity and one shared OFL font. Discriminating tests cover analytic group alpha, float precision, viewport clipping, mask spaces, expiry, random seeks, scoped caches/particles, global work/memory bounds, cyclic/exponential libraries, immutable inputs, migrations, scoped agent edits and actual CLI/AV1 jobs. Independent review executed and replayed the reverse-cache and topology-admission probes. Numerical evidence and Codex image inspection remain technical AI review; external human visual review is unperformed. Final run counts, binaries, output hashes and independent video decode are recorded separately in progress/acceptance/benchmark evidence.
