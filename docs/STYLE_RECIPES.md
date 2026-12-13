# Declarative recipe authoring, format 1

The project crate compiles frozen authoring format 1 into ordinary Scene10 documents. The CLI publishes the validated compiler output in the current scene schema. Compiler 1 retains 16 explicit syntax capabilities; catalogue 2 reports 26 runtime capabilities, including the bounded Scene15 native 3D and Scene16 audio-envelope transform primitives. Neither is accepted as Compiler1 source syntax. The independently published definition, request and catalogue schemas remain frozen. Content, color tokens, numeric parameters, canvas, event frames and source geometry are independent inputs. The renderer receives the expanded Scene and uses its existing preparation, CPU/Metal, cache and export paths. It does not branch on recipe names and does not load a recipe runtime, LLM, script, shell command or shader body.

This is the first authoring gate of the style design. It does not complete the fifteen style grammars, eight reference sequences, painterly/pixel/3D primitives or human review in ACCEPTANCE.md. The framework extension remains queued behind the original Master goal.

## Frozen source boundary

Authoring 1 now owns a recursively frozen private wire graph: 80 graph types, including 58 transitive runtime/animation definitions. The 22 public source types keep their field types and delegate root/leaf Serde and Schemars through this boundary. Borrowed recursive serialization reaches the bounded writer before any owned conversion; decoded data converts by consumption. Future live fields/variants require explicit adapter review rather than silently widening V1. [AUTHORING_COMPATIBILITY.md](AUTHORING_COMPATIBILITY.md) and ADR0021 define exact defaults, omissions, strict easing, schema and non-JSON token preservation.

The completed validation checkpoint preserves canonical source bytes, hashes, seeds, receipts and diagnostics. The recorded Scene10 compiler outputs are canonical-byte exact against the retained Scene11 release, and the three authoring-schema responses match. Their existing terminal newline is absent from the published JSON files in both runs. All fourteen published contracts remain byte unchanged. This is default debug compiler evidence; the retained GPU movies and performance measurements keep their earlier scope. Authoring 2 remains a later explicit publication after primitive/API decisions.

## Inputs and expansion

`style::compile(&RecipeDefinition, &RecipeRequest)` returns a validated Scene10, a separate receipt and diagnostics. `parse_definition` and `parse_request` accept bounded JSON. The independently versioned [definition](../schema/recipe-definition-v1.schema.json) and [request](../schema/recipe-request-v1.schema.json) schemas are exposed by `rve styles schema --kind definition|request`; their authoring version is 1, while the resulting scene version is 10. The [catalogue output schema](../schema/styles-catalogue-v2.schema.json) is available with `--kind catalogue`. Regression tests keep all three published contracts frozen.

A definition contains generic layer, group, finite item-repeat and bar-chart nodes. Numeric expressions support literals, declared parameters, canvas fractions, item ordinals/fields, arithmetic, clamps and range maps. Text expressions bind literal, content-slot or item text; color expressions bind literals or theme tokens. Layers use typed shapes, text, images/SVG, vectors, liquid fields or particle emitters, plus approved existing scene effects and motion. Groups expand to ordinary composition definitions. Charts map declared finite data domains into rectangle positions and reject out-of-domain values. Zero-height bars remain invisible.

There is no arbitrary JSON patch language, expression string, callback or recursive recipe import. IDs derive from the instance, semantic roles and explicit item IDs. Long names use a versioned length-prefixed BLAKE3 mapping with collision checks. Item insertion may change ordinal layout, while existing member IDs and particle/effect seed domains remain stable. This does not claim that every random subfield receives a new domain: static mask-particle data keeps its authored seed.

Camera, rig and [Scene11 held-vector drawing](LINE_BOIL.md) authoring are available through the ordinary scene format rather than this compiler. The catalogue separates runtime availability from `compiler_available`; declaring a required capability cannot grant unsupported compiler syntax. The line-boil recipe remains planned, with sequence/benchmark/human verification pending.

## Clock contract

Event values are exact **owner-local frame numbers**. They are reusable timing values, without implicit conversion to global root time. Layer windows and tracks use their owning visual's clock. A group window starts relative to its parent, and its child composition starts at local frame 0 when the group starts. For example, a group starting at 10 with a child event at 15 reaches that event at root 25. The group's own track at 15 runs at parent 15. Nested group starts add in the same way.

Frame expressions use integer event offsets and duration subtraction with checked arithmetic; they do not pass absolute timestamps through floating point. Existing explicitly selected root-audio karaoke cues keep their separate root sample clock. The compiler does not infer beats, quantize sample-domain events, retime global cues or automatically fit text.

`TextRequiresReview.authored_window_frames` describes only the leaf's authored local window. Ancestor visibility, occlusion, text shaping, wrapping and perceived reading time require separate inspection. Source text is never shortened to fit.

## Admission and source identity

Official byte parsers limit each input to 1 MiB before decoding. Generic public `Deserialize` enforces frozen syntax without promising a caller-independent heap bound. Direct Rust calls undergo bounded borrowed canonical serialization and typed readback/equality checks so non-finite dormant data cannot silently become JSON null. Definition preflight limits combined nodes/number expressions to 4,096, nesting to 32, group nesting to 16, parameters/theme tokens to 64, total items to 1,024, each collection to 256 and item fields to 64. Checked expansion admits at most 4,096 generated layers, 256 compositions, 16 MiB of conservative expanded-byte cost and 65,536 control visits. Empty repeats still charge control traversal; nested zero-output loops cannot bypass the work budget. Ordinary Scene10 limits, temporal multipliers and input validation also apply.

All source branches receive binding/role/expression checks, including empty item collections. Geometry/effect/mask semantics are validated on the final expanded Scene; an uninstantiated primitive is not a hypothetical rendered scene. These limits bound this compiler's own admitted work and source/output allocations. They are not a total process, font parser, GPU driver or operating-system memory sandbox, and they impose no video-duration limit.

The receipt hashes canonical definition/request bytes with the compiler version and records semantic bindings. `generated_members_digest` currently hashes the **entire expanded Scene**, including its metadata, font/asset records, audio and output settings. External file bytes are captured and validated later by `Project`; the source receipt is not an asset-byte, executable or render attestation. Unused source metadata can change the receipt while leaving the expanded Scene and its pixel dependencies identical.

The compiler receipt is returned separately, and the expanded Scene can be edited or rendered without the compiler or original sources. `style::prepare_recompose` verifies previous sources, their receipt and the complete current Scene before compiling replacement inputs. Its comparison is deliberately whole-Scene, so it rejects unrelated edits rather than merging them. Scene17 adds a separate opt-in managed path. Scene18 adds an isolated-instance path that preserves unrelated host layers, definitions and audio. Scene19 extends that path with independent ordered font scopes; the CLI can also update referenced color tokens of a verified instance. Arbitrary host compatibility and cross-project asset copying remain outside this path. Managed and legacy compiler digests have different scopes; neither authenticates an author or external asset bytes. Legacy palette behavior remains available.

`style::RecipeSourceStore` is a Rust API for bounded immutable source bytes. It accepts one valid JSON document of at most 1 MiB and returns the lowercase BLAKE3 hash of its **exact bytes**; reads validate JSON and recheck that hash. A strict versioned envelope also preserves a typed definition, request and optional timing/boil overlays. Its storage key is not `RecipeReceipt.source_hash`: the latter follows the compiler's distinct source identity contract. MCP `add_scene` can store an envelope with `persist_source: true` without ownership, or use `managed: true` to create Scene17 with an explicit receipt. On Unix, descriptor-relative directory and file operations reject symlink traversal; the trusted project root is opened before accessing `.rve/recipes`. Cooperative writers hold an advisory lock, with a 128 MiB logical-byte and 1,024-file limit; crash-left temporary files count against both limits and are not automatically removed. Admission reserves two names and twice the new source's logical bytes, because a crash after hard-link publication can leave both temporary and final names; this quota deliberately counts each hard-link name separately. An existing source is checked and never overwritten, and staging is published with an exclusive hard link. A project-owning process can still rename open directories, alter files, or replace an advisory lock; these are not hostile-same-user isolation guarantees. Reads detect content corruption but do not authenticate the author. Non-Unix systems, including Windows, fail closed because this API has no descriptor-relative implementation there. The CLI instance and theme commands below use this managed integration; standalone Scene rendering never needs the store.

The Unix store adds a direct dependency on the already-locked MIT-licensed `nix` 0.31.3, with its `dir` and `fs` features and defaults disabled. This Rust wrapper calls OS filesystem APIs through `libc` FFI; those operating-system calls are an explicit native boundary, not Rust implementations of the OS or an external encoder. Its `build.rs` emits target configuration aliases. The project crate keeps `unsafe_code = forbid`; the wrapper's internal FFI is outside that crate's lint boundary. The offline workspace cargo-deny check passed with the configured advisory exceptions and existing warnings. This does not establish a complete fresh native-dependency or cross-platform audit.

## CLI and catalogue

Scene18 through the current version support isolated instances created and edited from the
CLI. A `recipe.json` file contains the same typed `RecipeBuild` object used by
the Rust authoring API, with a definition, request and optional overlays:

```sh
rve styles instance attach scene.json --expected-hash HASH --recipe recipe.json
rve styles instance compose scene.json --expected-hash HASH --instance harbor --recipe replacement.json
rve styles instance detach scene.json --expected-hash HASH --instance harbor
```

Obtain the current `HASH` from `rve inspect scene.json` after every successful
edit. These in-place commands hold the cooperative writer lease, validate the
project and selected owned graph, and recheck the expected hash before atomic
publication. New immutable sources are published first; a later failure can
leave a quota-counted orphan. Detach removes only the selected receipt and
works if its source is missing. Host canvas, FPS, duration, output and required
audio must match. Scene18 requires the complete ordered host font list to match
the recipe. Scene19 and later namespace recipe font IDs and binds each imported definition
to its source order while preserving the host root scope. Unix-only source-store
restrictions apply. Machine-readable success reports
include the resulting content hash and, when applicable, source storage hash.
An error during the final post-publication inspection can occur after the Scene
has already been replaced.

Scene19 and later keep a single root declaration pool with at most **64 fonts**; each root
or composition `font_scope` is an ordered list of up to 64 distinct declared IDs.
An absent root scope selects the declaration order. An absent composition scope
uses the root scope, including when its caller has a different explicit scope.
Explicit `[]` selects no fonts. Import freezes an implicit host root scope before
adding namespaced declarations, so added recipe fallback faces do not enter the
host's existing selection. Text and GlyphField sources and masks use their owning
visual's scope. Recompose and detach retain old font declarations to preserve
independent edits; repeated descriptor changes can exhaust the 64-font limit and
then fail before scene publication. Font files are not copied or deleted by these
operations.

For Scene19 and later, `rve fonts prune-unused scene.json --expected-hash HASH` removes
font declarations outside every root and composition scope, including dormant
definitions, while retaining source and mask references. It never deletes font
files. An implicit root scope includes every declared font, so it cannot be
pruned. The CLI opens and validates the original project before cleanup, and
therefore rejects a project whose declared font file is already missing. Obtain
the current `HASH` from `rve inspect scene.json`.

For Scene19 and later, frame keys bind each visible text source and mask to its effective
ordered scope and include the captured font bytes in that scope. Dormant scope
edits and unused font-byte changes retain unrelated frame keys; full project
content hashes still include the complete document and input snapshot. The
font-scope design and validation limits record
CPU/Metal, snapshot and lifecycle coverage. The frozen agent protocol remains
capped at Scene18; authoring newer scenes uses direct Rust APIs and CLI commands.

An existing managed instance in Scene18 through the current version can change referenced color tokens with
`rve styles theme scene.json --instance harbor --expected-hash HASH --tokens theme.json`.
Obtain `HASH` from `rve inspect scene.json`; `theme.json` is an object such as
`{"accent":[0.1,0.3,0.8,1.0]}`. The command accepts 1–64 distinct existing,
referenced RGBA tokens and reports the new project and storage hashes as JSON.
It holds the cooperative scene-writer lease, validates the old source and owned
graph, and writes the new source before atomically replacing the scene. A
verified no-op does not rewrite either file. Unknown, duplicate, invalid or
stale inputs fail; missing sources are not recreated. A failure after source
publication can leave an immutable quota-counted orphan. Source ownership,
host compatibility and platform limitations are unchanged. A post-publication
inspection error can occur after the scene has already been replaced.

```sh
./cargo build --locked -p rve-cli --features gpu
./rve styles compile presets/recipes/signal-workshop-v1.json examples/style-recipes/signal-solar.request.json --output examples/style-recipes/signal-solar.scene.json
./rve preview examples/style-recipes/signal-solar.scene.json --frame 90 --backend gpu --no-cache --output artifacts/recipe-signal-solar-90.png
./rve styles list --catalogue-version 2
```

The CLI compiles the frozen Compiler1 result and publishes its validated current-schema upgrade. Receipt hashes describe the original Compiler1 scene. Recomposition verifies the complete upgraded scene against that original output before publishing a new current-schema scene. Compilation validates assets relative to the output scene's directory and publishes a new file exclusively. Both relative and absolute output roots support audio staging; the root is canonicalized before input validation. Existing files and reserved engine destinations are rejected. A repeat run needs a new filename.

An explicit, offline CLI recompose flow accepts the prior definition, request,
captured compile stdout report, current scene, replacement definition and request:

```sh
rve styles compile definition.json request.json --output scene.json > report.json
rve styles recompose definition.json request.json report.json scene.json definition.json next-request.json --output next-scene.json > next-report.json
```

The new scene is validated with assets relative to its own output directory and
published exclusively. The prior file is never overwritten; a changed prior
scene or inconsistent receipt fails before output publication. This captures a
snapshot rather than locking the source scene: concurrent changes after reading it
are not detected, and the caller must supply trusted source files and report.
This standalone workflow does not provide managed source ownership, durable
receipt storage, asset-byte attestation, in-place atomic replacement or MCP
integration. The report is bounded to 16 MiB; source inputs retain their 1 MiB
per-file limit. Filesystem operations are not a defense against hostile
same-permission races.

Legacy CLI `styles list`, JSON-lines/MCP `list_styles {}` and the Rust `Engine::list_styles` keep their three-palette response shape. An explicit numeric `catalogue_version:2` selects the typed catalogue through the same fourteen operations. It lists all fifteen required mg categories, nine additional Master families and eight reference identities. Planned/blocked recipes, runtime verification, benchmark receipts and human review are separate fields. A catalogue entry or implemented primitive is not a completed style. Numeric 2 and 2.0 are accepted; null, strings, booleans, fractional neighbors, unsupported versions and unknown request fields are rejected.

The [original reuse corpus](../examples/style-recipes/README.md) supplies two unchanged definitions with four distinct requests. Its two layouts vary words, data counts, colors, parameters, seeds, timing and landscape ratios 16:9, 3:2 and 9:4. Portrait layout, automatic fitting, complete style/reference equivalence and human review remain unverified. Runtime/test/media receipts are recorded separately after execution; reproduction commands alone are not acceptance evidence.

## Separately versioned vector timing overlay

The optional timing overlay is an independent input, not Authoring 2 and not a
change to the frozen Compiler1 definition/request contracts. Its strict
[version 1 schema](../schema/recipe-timing-overlay-v1.schema.json) allows 1–64
bindings, each with a definition role path of 1–32 components and two existing
Compiler1 frame expressions (`frame`, `event` with offset, or `end_before`).
Names, source byte limits and owner-local clock semantics match Compiler1.
Role paths traverse group and finite repeat definitions; the target must be a
stroked vector layer. Duplicate, missing and wrong-type targets are errors even
in empty repeats. The overlay replaces the target's entire reveal with two
strictly increasing, in-duration keys for a linear 0-to-1 forward reveal; it
does not infer timing from audio or alter other animations. The normal expanded
Scene validation still applies, including nested owner windows. The original
inputs are bounded and round-trip checked before a modified copy is compiled;
the original definition is never changed. This permits replacement of a template
reveal whose old end frame would not fit a shorter requested scene.

```sh
rve styles compile presets/recipes/line-study-v1.json examples/line-recipes/ridge-timed.request.json --timing presets/recipes/line-study-timing-v1.json --output examples/line-recipes/fresh-timed.scene.json
rve styles schema --kind timing
```

The compiler output remains standalone Scene10 and the CLI publishes its current-schema upgrade. The normal Compiler1 `receipt` hashes
the **transformed definition** and request, while `timing_source_hash` separately
binds the original canonical definition, request, overlay and timing/compiler
versions. Neither hash authenticates the supplier or external asset bytes. A
timed report must be accompanied by its original overlay when recomposing.
`--old-timing` verifies the original timing source hash, and `--new-timing`
selects an overlay for the replacement. Either may be omitted for an untimed
side of the transition. Omitting `--timing` from compilation retains the prior
compiler and report shape. This standalone `styles recompose` command does not
manage stored sources; instance commands are a separate path above.

```sh
rve styles recompose presets/recipes/line-study-v1.json examples/line-recipes/ridge-timed.request.json artifacts/line-timing-study/ridge-timed.compile.json examples/line-recipes/ridge-timed.scene.json presets/recipes/line-study-v1.json examples/line-recipes/ridge-retimed.request.json --old-timing presets/recipes/line-study-timing-v1.json --new-timing presets/recipes/line-study-timing-v1.json --output examples/line-recipes/fresh-retimed.scene.json
```

Whole-scene comparison accepts both the original in-memory result and its JSON
round-trip, accounting for floating-point representation changes on reading.
It still rejects actual edits and does not authenticate the supplied inputs or
external asset bytes. The output is exclusively created; this is not an atomic
expected-version replacement or a lock on the original scene.

A recorded 120-frame retiming changed the reveal window from frames 15–95 to
35–105. Recomposition and independent compilation produced identical scene
bytes, receipts and timing hashes. Frame 60 differed in 394 stored RGBA pixels.
The Metal export independently decoded all 120 frames with exact expected PTS;
the decoder did not report individual sample durations. These checks do not
establish visual quality or human approval. Binaries, inputs, hashes, comparisons
and media receipts are in `artifacts/timed-recompose-study/`.

The same line recipe and overlay were exercised with 120-frame and 300-frame
requests, setting reveal keys to 15–95 and 60–220 respectively. At source commit
`e9c14cf`, both timed scenes recompiled byte-identically; legacy scenes and
legacy compilation reports also matched the earlier pinned results byte for byte.
The resulting silent Metal AV1 exports freshly rendered/encoded 120 and 300
frames, all independently decoded with exact 30 fps PTS and four- and ten-second
container endpoints; all 420 individual OS sample durations were invalid or
unknown. Five CPU/Metal PNG pairs per scene had identical alpha and maximum
stored-code differences 5 and 2 respectively. One run each took 2.34 and 6.99
seconds wall time with 95,043,584 and 105,873,408 bytes maximum RSS; this is not
general performance or perceptual-quality proof. The derived reveal landmarks
are mathematical crossings, not verified audio or pixel visibility. No external
human review occurred. Pinned binaries, hashes, receipts, PNG comparisons, cue
reports, videos and decoder records are under `artifacts/line-timing-study/`.

Forty-one style tests, thirteen CLI integration tests and strict relevant
all-target Clippy passed; legacy frozen schemas/receipt fixtures remain covered.
These are scoped tests, not a complete style catalogue or Master Prompt gate.

## Separately versioned liquid timing overlay

The independent [liquid timing v1 schema](../schema/recipe-liquid-timing-overlay-v1.schema.json)
retimes existing animated blob tracks without changing frozen Compiler1 source
syntax. Each of 1–64 bindings names a definition role path to a liquid layer and
supplies 2–64 existing owner-local frame expressions. All animated tracks in
that layer must have exactly that many keys; the resolved frames must increase
strictly and remain inside the requested duration. A target with no animated
tracks, wrong type or duplicate path is rejected. Static blobs, key values,
easing and all other content are retained. All tracks in a selected layer share
one schedule in v1. Time warping and audio inference are not implemented. The
separate v2 contract below adds individual blob-property selection; vector timing
can also be combined as described below.

Use `--liquid-timing` for compilation and `--old-liquid-timing` /
`--new-liquid-timing` for explicit recomposition. Either side may supply vector timing, liquid timing, both or neither. These
forms may be recomposed across formats. A separate domain-bound `timing_source_hash` covers
the original definition, request and overlay; the regular receipt covers the
transformed definition. As with the vector flow, this is not supplier or
asset-byte authentication, source locking, or an in-place atomic update. Output
publication remains exclusive. `rve styles schema --kind liquid-timing` emits
the separately versioned contract.

```sh
rve styles compile presets/recipes/liquid-study-v1.json examples/liquid-recipes/tidal-blob-timed.request.json --liquid-timing presets/recipes/liquid-study-timing-v1.json --output examples/liquid-recipes/fresh-blob.scene.json > artifacts/fresh-blob-report.json
rve styles recompose presets/recipes/liquid-study-v1.json examples/liquid-recipes/tidal-blob-timed.request.json artifacts/fresh-blob-report.json examples/liquid-recipes/fresh-blob.scene.json presets/recipes/liquid-study-v1.json examples/liquid-recipes/tidal-blob-retimed.request.json --old-liquid-timing presets/recipes/liquid-study-timing-v1.json --new-liquid-timing presets/recipes/liquid-study-timing-v1.json --output examples/liquid-recipes/fresh-retimed.scene.json
```

The [two checked-in packs](../examples/liquid-recipes/README.md#event-controlled-blob-timing)
use 200 frames and retime the authored keys from 0/55/100/150 to 0/75/125/180.
The explicit recompose result and an independent compile matched byte-for-byte,
including source hashes and receipts. A selected frame differs in 1,137 stored
RGBA pixels between schedules. Four selected CPU/Metal pairs have maximum stored
channel error 5. Both GPU videos independently decode all 400 frames, with exact
PTS and 200/30 container duration; all 400 individual OS sample durations are
unavailable. These selected checks are not visual-equivalence, audio-sync or
external-human-review evidence. Pinned binaries, inputs, hashes and reports are
in `artifacts/liquid-blob-timing-study/` on the selected work volume.

Focused verification passed 42 project style tests, 14 CLI integration tests and
strict project/CLI GPU all-target Clippy. Existing frozen authoring, vector
timing and catalogue contract tests remained in those suites. No broader release
or full-style acceptance is inferred.

## Liquid timing v2: individual blob tracks

The separate [liquid timing v2 schema](../schema/recipe-liquid-timing-overlay-v2.schema.json)
selects each target by definition role path, zero-based blob index and `x`, `y`
or `radius` property. Each binding supplies 2–64 owner-local frame expressions;
there are at most 64 bindings. The selected animated track must exist and have
exactly the supplied key count. Frames must increase strictly inside the scene
duration; duplicate targets, absent blobs/properties and wrong layer types fail.
Untargeted tracks, blob geometry, key values and easing remain unchanged. Blob
indices are positional: reordering a definition's blobs can change what an
overlay addresses. A source hash binds the exact definition, request, overlay,
compiler and version; it does not authenticate a supplier or external assets.

The existing `--liquid-timing` and `--old-liquid-timing` / `--new-liquid-timing`
flags accept either liquid version. `rve styles schema --kind liquid-timing-v2`
emits the v2 schema. Explicit recomposition can transition between liquid v1,
liquid v2, vector timing, combined timing and untimed inputs. Existing whole-scene conflict, exclusive publication and
caller-owned trust/locking limitations remain in force.

The [independent timing packs](../examples/liquid-recipes/README.md#independent-blob-property-timing)
retime blob 0's X and blob 2's Y independently. Between the two outputs, only
those two authored tracks changed. Explicit recomposition matched direct
compilation byte-for-byte with the same receipt and source hash; an invalid blob
index was rejected without output. At frame 70 the two GPU results differ in
1,814 stored RGBA pixels. Four selected CPU/Metal pairs have maximum channel
error 5. Both 300-frame GPU videos independently decoded all 600 frames with
exact PTS and 300/30 container durations; individual OS sample durations were
unavailable. These checks do not establish whole-sequence visual quality, audio
alignment or external human approval. Binaries, input/output hashes and reports
are under `artifacts/liquid-independent-study/` on the selected work volume, using source commit
`a20e652`.

Focused verification passed 43 project style tests, 15 CLI integration tests and
strict project/CLI GPU all-target Clippy. The v1 schema remains unchanged. These
are scoped results, not complete Liquid Motion style or release acceptance.

## Combined vector and liquid timing

`styles compile` accepts `--timing` and `--liquid-timing` together. Both bounded,
strict overlay inputs are resolved against the same original definition and
request, then applied to a private clone before the complete Scene10 is
validated. Liquid v1 and v2 are both supported. This permits a shorter request
when an old vector reveal and old liquid tracks each exceed its duration: neither
intermediate scene needs to compile. A failure in either overlay returns no
result. The combined source hash uses a distinct domain and binds both canonical
overlays, original definition, request and compiler version; the usual receipt
binds the transformed definition. Recomposition accepts both `--old-timing` /
`--old-liquid-timing` and both `--new-timing` / `--new-liquid-timing`, as well
as transitions to and from a single overlay or none. Existing full-scene conflict,
exclusive publication, trust and locking limits still apply.

[Liquid and Line Study](../examples/liquid-recipes/README.md#combined-vector-and-liquid-timing)
exercises this with two 200-frame packs. Each overlay alone failed because the
other original animation exceeded the requested duration; together they compiled.
The retimed recomposition matched a direct compilation byte-for-byte with the
same receipt and source hash. The two frame-70 GPU PNGs differ in 1,424 stored
RGBA pixels; four CPU/Metal PNG pairs have maximum channel error 5. Both silent
GPU videos independently decoded all 400 frames with exact PTS and 200/30
container duration; individual OS sample durations were unavailable. Selected
frame and decode checks are not perceptual quality or external human approval.
The pinned source commit `1071d39`, binaries, input/output hashes and reports are
in `artifacts/combined-timing-study/` on the selected work volume. Codex inspected one selected
PNG; no external human review occurred.

Forty-four project style tests, sixteen CLI integration tests and strict
project/CLI GPU all-target Clippy passed. A subsequent focused test also verified
both source hashes and transition from combined timing to liquid v2. These are
scoped checks; complete styles, reference equivalence and release gates remain
open.

## Separately versioned held-vector geometry overlay

The strict [boil overlay v1 schema](../schema/recipe-boil-overlay-v1.schema.json)
is an independent input applied after ordinary Compiler1 expansion. Each of
1–64 bindings names a **concrete expanded member path** beneath the instance;
for repeated items it includes their explicit item IDs. A path has 1–32 valid
recipe-name components, targets exactly one expanded layer, and cannot be
repeated. Each binding supplies typed Scene11 `geometry` with source and/or
mask boil data, including explicit path/point IDs and rational drawing rate.
Unknown, non-layer, missing, duplicate and invalid targets reject the whole
compilation. A target that disappears when a repeated collection is empty is
an error. This is deliberate concrete-member targeting, not a wildcard template.

The compiler first validates and expands frozen Compiler1 inputs to Scene10;
it upgrades the resulting in-memory scene to Scene11, attaches modifiers and
validates the entire scene. The public Rust API enforces a 1 MiB canonical
round-trip bound on the overlay before cloning and hashing it. Inline path
kind, point slots and aliases receive Scene11 validation. SVG-dependent
geometry must additionally be resolved against captured asset bytes by normal
project validation before rendering; the CLI validates those inputs before
exclusive scene publication. Direct Rust callers must perform that input
admission themselves. Compiler1 syntax and published v1 schemas remain unchanged.

The result exposes `compiler1_receipt` for the original unmodified Scene10,
`boil_source_hash` binding that receipt's source hash and canonical overlay,
and `scene_digest` over the compact serialized Scene11 compiler result. The CLI
publishes an upgraded current-schema scene, so its file digest differs from the
Scene11 compiler digest. Both hashes continue to identify their documented
compiler-stage values. Vector and liquid timing overlays
can be applied first, separately or together; the optional `timing_source_hash`
is included in `boil_source_hash` so distinct original timing sources remain
distinguishable even if they resolve to the same scene. Untimed hash values stay
unchanged. These hashes do not attest external asset bytes or executable identity.

`styles recompose` accepts both `--old-boil` and `--new-boil`, alongside the
optional old/new vector and liquid timing flags. It recompiles the supplied old
sources and verifies the complete captured receipt and current Scene11 before
preparing a new scene. A manual scene edit, mismatched source/overlay/hash, or
changed recipe/instance identity rejects publication. It creates a fresh output,
not an in-place transaction; source trust, asset-byte attestation, concurrent
changes after capture, managed ownership and MCP recomposition remain outside the
contract. No callback, shader or arbitrary patch is accepted from the overlay.

```sh
rve styles schema --kind boil
rve styles compile presets/recipes/held-ink-v1.json examples/held-ink-recipes/harbor.request.json --boil examples/held-ink-recipes/harbor.boil.json --output examples/held-ink-recipes/fresh.scene.json
```

For a timed held-vector source and a fresh replacement, the CLI accepts:

```sh
rve styles compile presets/recipes/held-ink-v1.json examples/held-ink-recipes/harbor-timed.request.json --boil examples/held-ink-recipes/harbor.boil.json --timing examples/held-ink-recipes/wake-timing.json --output examples/held-ink-recipes/original.scene.json > original.report.json
rve styles recompose presets/recipes/held-ink-v1.json examples/held-ink-recipes/harbor-timed.request.json original.report.json examples/held-ink-recipes/original.scene.json presets/recipes/held-ink-v1.json examples/held-ink-recipes/harbor-retimed.request.json --old-boil examples/held-ink-recipes/harbor.boil.json --new-boil examples/held-ink-recipes/harbor.boil.json --old-timing examples/held-ink-recipes/wake-timing.json --new-timing examples/held-ink-recipes/wake-timing.json --output examples/held-ink-recipes/replacement.scene.json > replacement.report.json
```

The [Held Ink packs](../examples/held-ink-recipes/README.md) use distinct rates,
seeds and source/mask amplitudes with one definition. Their evidence is scoped to
those concrete inputs and does not complete the line-boil style or human review.

### Source-aware Scene18 instance migration

A version-only migration cannot preserve Scene18 managed-instance receipts when
Scene19's isolated font scopes and aliases are introduced. For an instance-owned
Scene18 project with its immutable recipe sources available, use:

```sh
rve migrate-managed scene18.json --output scene-current.json --expected-hash HASH
```

Use the current `content_hash` from `rve inspect scene18.json`. The command
verifies every old receipt and its stored source, rebuilds the same owner and
composition IDs in place, preserves the original root font order and unrelated
content, and verifies the new receipts before exclusively publishing a separate
file beside the original assets. The original scene and sources are not changed.
Font/asset snapshots are compared and the original project and sources are
rechecked before publication; these cooperative checks do not prevent all races
from external processes.

The instance path rejects missing or corrupted sources, modified ownership, descriptor
collisions and any result exceeding resource limits. In
particular, preserving the root fonts and instance-specific aliases can exceed
the 64-font limit. This path does not automatically discard whole-scene ownership
or prove all possible visual parity; the selected CPU and Metal parity tests and
external-reference case are scoped regression evidence.

For whole-scene Compiler1 ownership, the same `rve migrate-managed` command
verifies the stored source and complete original scene before exclusively writing
a scene at the current schema version. The receipt and its `managed_scene_digest` keep their original
Scene17 meaning; the new document must equal that verified source-derived scene
apart from its version. This also permits recovery of Scene18/19 files produced
by older version-only migration when their contents remain source-identical.
`rve styles whole verify`, `compose --recipe`, and `detach` take the current
`--expected-hash`; compose preserves the current scene version and detach needs no
stored source. In-place edits use the cooperative writer lease and hash recheck.
Migration does not recover numeric bits lost by an earlier legacy JSON parse,
and missing/corrupt sources or manual scene changes fail before publication.

For a whole-scene Compiler1 document at Scene17–22, select Scene23 explicitly:

```sh
rve migrate-managed scene.json --target-version 23 --output scene23.json --expected-hash HASH
```

Use the current `content_hash` from `rve inspect scene.json` and keep the stored
recipe source beside the output. The same source and receipt verification runs
before and after migration; `styles whole verify` and recomposition retain the
Scene23 version. This migration changes the schema version of an existing
verified scene; it does not create textured 3D content. The focused project and CLI coverage is recorded
in the Scene23 migration evidence.
The render check
also compares selected CPU frames before and after migration and verifies that
tampered sources do not publish an output.

The explicit target also supports verified Scene18–22 managed-instance scenes.
Source-aware verification and recomposition of migrated Scene23 instances are
covered by these project and CLI tests.
Scene23 instance attach and theme operations have separate source-validation
and preservation coverage.
