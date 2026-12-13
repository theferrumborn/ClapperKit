# Ordered fractional alpha for native 3D

Scene21 adds material alpha mode `{"type":"blend"}`. The older `opaque`
and `mask` modes retain their behavior, and Scene15–20 reject the new variant.
Scene21 uses the same exact-decimal byte parser as Scene20. Use `rve migrate
<scene> --target-version 21 --output <new-scene>` to upgrade an ordinary scene;
source-managed ownership requires `migrate-managed --target-version 21` with
the existing source verification and expected hash.

Opaque and masked surfaces render first and write depth. Blend surfaces then
render in authored object and primitive order, testing against opaque depth but
not writing depth. They use premultiplied linear-light source-over; material
alpha multiplies perspective-interpolated vertex alpha. Put translucent
objects back-to-front when that appearance is desired. The renderer does not
sort objects or solve intersecting transparent geometry automatically.

A blend material can receive the existing opaque/masked shadow map, but an
object using it must set `casts_shadow` to false. Validation rejects a blend
caster: a depth-only shadow map cannot represent partial transmission. The
underlying scene's clear color and the final 2D composition retain alpha.

This is a bounded, explicitly ordered transparency mode, not order-independent
transparency or translucent shadow transmission. CPU and GPU agree only within
the measured test scopes; drivers, half-precision blending and arbitrary scenes
can differ. See the retained Scene21 evidence for measured comparisons and
remaining limits. Human visual acceptance has not been performed.

The Rust `AlphaMode3d` enum gains a public `Blend` variant. Downstream Rust
code that exhaustively matches the older enum must add a new match arm; frozen
JSON schema compatibility does not prevent this source-level break. The workspace
remains an experimental 0.x API and this change is not a released SemVer
compatibility promise. A future published release needs an appropriate version
and migration notice. A separate versioned Rust scene/type graph could preserve
the previous enum for source consumers, but that alternative is not implemented.
The lazy GPU blend pipelines and driver allocations are not measured by the
renderer-owned byte receipt; no process- or driver-wide memory bound is claimed.
