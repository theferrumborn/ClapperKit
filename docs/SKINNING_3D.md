# Scene22 native 3D skinning

Scene22 adds `skinned_indexed` to native 3D mesh sources. It retains the indexed
mesh's `vertices` and `triangles` and adds `skin`, containing `joints` and one
`influences` entry per vertex. A joint has an explicit `parent` (index or
`null` for a root), a local `transform`, ordinary 3D transform `animations`,
and a 16-number column-major `inverse_bind`. Each influence has four joint
indices and four nonnegative weights. At least one weight must be positive;
zero-weight joint indices are ignored. Weights are normalized and ratios that
cannot be represented are rejected. Joint parents may follow children but must
form an acyclic hierarchy. See [the schema](../schema/scene-v22.schema.json)
for the wire shape and existing [native 3D documentation](NATIVE3D_FOUNDATION.md) for
coordinates and rendering rules.

At each source-clock sample, joint-local transforms are composed with parents
and inverse binds to deform positions and normals in mesh space, before the
object transform. Normal transformation uses the inverse transpose of the
locally blended matrix with locally constant weights. It is an approximation;
it does not include spatial weight gradients. Singular or numerically unstable
normal transforms may fail during preparation. Deformed triangle index order
defines the front face; skin-induced reflections and folds can change culling.
The existing outer-object reflection rule still applies. Color and shadow
passes use the same deformed geometry. CPU preparation feeds the existing
renderer backends; this does not claim hardware skinning.

Scene21 and earlier reject the new mesh source, including within dormant
compositions and masks. Use the explicit project migration command to migrate
an unmanaged scene before introducing Scene22 data. Whole-scene and instance
ownership require their source-aware `migrate-managed --target-version 22`
workflow; generic Scene22 migration rejects those owned scenes. Scene22
font cleanup and caption fitting have scoped project tests; font cleanup also
has a CLI reopen test. Managed instances can be attached to a Scene22 host with
scoped source verification and lifecycle tests. Source-aware migration validates
the owned source before and after the transition; Scene18 instance migrations
first use the existing font-scope migration, which may update their receipts.
The MCP compatibility boundary remains frozen.

Source admission bounds joints, vertex influences and animation keys. Preparation
charges per-instance skin work and checks overlapping palette and mesh capacities;
the declared budget excludes allocator metadata and some diagnostic temporaries,
and allocator over-reservation may transiently exceed an allowance before
rejection. This feature is an initial implementation: broad character rigs,
folded or reflected animation behavior, cross-device GPU parity, export quality
and human visual acceptance require further evidence.
