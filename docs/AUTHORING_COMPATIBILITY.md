# Frozen authoring 1 compatibility

The root `style` API remains authoring 1 and Compiler 1: `AUTHORING_VERSION = 1`, `COMPILER_VERSION = "rve-recipe-1"`, 16 compiler capabilities and ordinary Scene10 output. The runtime capability catalogue is described in [STYLE_RECIPES.md](STYLE_RECIPES.md). Runtime additions do not grant compiler syntax. See [STYLE_RECIPES.md](STYLE_RECIPES.md) and ADR0021.

## Source boundary

The private [frozen wire graph](../crates/project/src/style/frozen_v1/wire.rs) owns the entire reachable definition/request format, including mask content, effects, asset kinds, vectors, animation, audio and output settings. Its 80 graph types cover the two roots and 78 uniquely named published definitions; 58 definitions describe transitive runtime/animation DTOs. Frozen fields do not alias mutable runtime DTOs, and defaults are local to this graph.

The 22 public source types keep their names and [field types](../crates/project/src/style/types.rs). Their [adapters](../crates/project/src/style/frozen_v1/mod.rs) delegate `Deserialize` and `JsonSchema` to the frozen graph, including independently usable leaf types. Direct public Serde decoding therefore retains the same frozen syntax as nested input. `schema_for!(RecipeDefinition)`, `schema_for!(RecipeRequest)` and public leaf schemas remain frozen as well as the convenience schema functions.

`Serialize` uses a recursive [borrowed view](../crates/project/src/style/frozen_v1/view.rs). Containers stream borrowed children; only primitive scalars delegate to live Serde. Large direct Rust vectors/audio maps reach the bounded writer without first cloning an owned wire graph. Fixed arrays retain tuple tokens and ordinary unit enums retain unit-variant tokens for non-JSON serializers. [Admission conversion](../crates/project/src/style/frozen_v1/convert.rs) consumes the decoded frozen graph into ordinary public/runtime values.

The graph retains existing field names/order, tags, defaults, omissions, requiredness, nullability, schema names/references and documentation. Strict tagged-unit easing decoding remains explicit. Unknown fields reject even when their value is null, zero or empty; unknown variants reject recursively. Existing structural duplicate-field rejection and user-map last-value behavior are preserved.

## Admission and limits

The official `parse_definition` and `parse_request` entry points cap each original JSON input at 1 MiB before decoding and retain serde_json's recursion guard. Definition parsing also performs AST preflight. Generic public `Deserialize` enforces frozen syntax; it does not promise a global heap bound for an arbitrary caller-provided Serde deserializer.

Direct Rust [compilation](../crates/project/src/style/compile.rs) retains this sequence:

1. Borrowed definition AST/depth preflight.
2. Borrowed V1 canonical serialization into the existing 1 MiB writer for each source.
3. Strict typed readback and equality against the original public values.
4. Version, binding and capability checks across all branches; checked expansion admission.
5. Expansion, ordinary Scene10 validation and bounded expanded serialization.

Readback/equality remains necessary because JSON serialization can turn nonfinite floats into null. Used and dormant values, optional fields and empty-repeat bodies cannot bypass it. Existing node/depth/work limits, exact integer frames, numeric range-map guards and empty-repeat control accounting remain in force; detailed limits are in [STYLE_RECIPES.md](STYLE_RECIPES.md).

## Published contracts and evidence

The three published schema files are byte unchanged. Their SHA-256 values are:

| Contract | SHA-256 |
| --- | --- |
| [Definition 1](../schema/recipe-definition-v1.schema.json) | `2bfbf7f5d1b6ee7786c413b9405e582dd07c001f569649d3d04914d59fded446` |
| [Request 1](../schema/recipe-request-v1.schema.json) | `6f263a233b501faa5ee41b7bf031935a078c055d1eb37128347e36a66daf3527` |
| [Catalogue 2](../schema/styles-catalogue-v2.schema.json) | `b8cd0da0613aef3aa3740cb44534e32fd2f3e9d1689c89968efcea67d8bbf037` |

[Compatibility tests](../crates/project/src/style/compatibility_tests.rs) pin both public root schemas and all 20 public leaf schemas against published definitions. They reject future syntax through roots, leaves, masks, tracks, easing, audio and output; preserve duplicate/map behavior; compare all nine existing mask-content variants and seven effects against live serialization; exercise 200,000 path commands and 300,000 audio coefficients through the bounded writer; and reject nested nonfinite data in active and dormant branches. Existing [style tests](../crates/project/src/style/tests.rs) continue to cover admission and all three schema snapshots.

The baseline captured before this change supplies fixed hashes for four original definition/request pairs: canonical definition, canonical request, source identity, full Scene and full result. Literal assertions retain Scene10 output, semantic IDs/bindings, seeds, receipts and diagnostics. `generated_members_digest` still hashes the full expanded Scene. `RecipeResult.scene` keeps its preexisting runtime output Serde and pinned Scene10 result schema; it is not an authoring-input format gate.

## Future changes

Live adapters use exhaustive enum matches and complete struct destructuring without wildcards or `..`. A new runtime variant/field must force review at this boundary. A new variant must explicitly reject V1; a new field may project to V1 absence only after checking its exact absent identity value. Add direct Rust rejection tests when such live types actually exist. Do not silently drop state, add fake production variants for tests, or rewrite frozen snapshots to accommodate new syntax.

The authoring 2 design remains a later explicit source/compiler publication after its primitive and API decisions. This boundary adds no validator dependency, version dispatch, source storage, recomposition transaction or tool branch. The original Master goal remains active and Phase2 remains queued; complete style/reference coverage, native 3D and external human acceptance remain separate work.
