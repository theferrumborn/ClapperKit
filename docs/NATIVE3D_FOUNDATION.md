# Native 3D foundation

The newer [Scene21 ordered blend contract](NATIVE3D_BLEND.md) adds fractional
alpha alongside the opaque/mask modes described in this historical foundation.

The Rust engine contains a bounded 3D preparation and raster foundation. The
Scene15 integration in this checkout admits a native 3D source as layer or mask
content and composes its linear viewport through the existing 2D pipeline.
Source and mask use their respective local and owner clocks. Preparation checks
sampled geometry, frame-wide work and backend memory before frame-cache lookup;
the cache identifies the prepared state. Scene versions 1–14 remain frozen and
reject the new content, including dormant declarations. Further release and
capability evidence remains open; this is not a complete Master acceptance.

`rve-core::math3d` provides checked double-precision transforms and quaternion
sampling. `rve-scene::scene3d` validates bounded authored meshes, materials,
objects, cameras, lights, and one optional directional shadow. The separate
evaluator consumes an already mapped rational content sample and borrows the
validated source rather than cloning mesh arrays. The render foundation expands
bounded box, plane, sphere or indexed geometry, transforms vertices in double
precision, clips them to the six homogeneous WebGPU planes, and admits a
canonical shared float vertex representation before CPU or GPU rendering.
`scene3d_memory::source_owned_bytes` separately counts the source owner and
retained nested vector/string capacities; scene admission includes shared `Arc`
control blocks once per source owner.

The CPU reference uses a mathematical top-left coverage rule, a float depth
buffer with clear 1 and `LessEqual`, perspective-correct attributes, linear SDR
lighting, alpha-mask discard, and an actual directional-light depth map. The
Metal path uses real triangle render passes, `Depth32Float`, an `Rgba16Float`
attachment, integer shadow-map comparisons and a float viewport resolve. Center
and four explicitly jittered single-sample passes are supported. GPU shading and
depth are produced on the GPU; CPU preparation supplies geometry and descriptors.
The returned viewport stays linear and premultiplied for later composition.

The model admits bounded source data, prepared metadata, candidate raster work,
CPU buffers and GPU resources through explicit checked limits. Receipts describe
tracked allocations and conservative work units; they do not measure driver
allocation, GPU instructions or process RSS. The scene integration reserves
other bounded live resources and charges repeated layer, mask, composition and
shutter visits against shared frame budgets before cache reuse or submission.

On the development Apple M4, selected actual-Metal diagnostics exercised depth
ordering, alpha discard, real shadow-map rendering, one-tap and 3×3 shadow
comparisons, and a fully masked caster. A shared prepared scene
also produced matching CPU and Metal results in selected opaque, masked and
four-pass-clear fixtures; a moving-shadow receiver matched within 0.001 linear
channel units at the selected pixel. The 92 focused GPU-feature foundation tests
and strict renderer Clippy checks passed for this source checkpoint. These are
small technical fixtures, not a 1080p benchmark, universal edge-parity claim,
full scene-integration proof, visual-style acceptance or human review. Shared
preparation is a common dependency of both paths, so its independent mathematical
tests remain necessary.

A separate test submitted a native GPU viewport to the existing GPU 2D painter
as a storage buffer without an intervening CPU readback or pixel upload. It
checked sampled placement and scale, tint and gradient, independent mask
placement, and mask opacity; test-only readbacks observed the resulting float
targets. That diagnostic queried a separate adapter with matching reported identity;
the scene integration retains and checks the renderer's originating adapter.
A CPU diagnostic also sampled a native viewport with the existing bilinear raster
and gradient functions under a scaled and translated placement.

An additional Metal test supplies a foreshortened triangle directly and compares
one interpolated red value against the analytic perspective result `2/27`;
ordinary affine interpolation would give `1/8`. The observed value was
`0.074035645`, within one binary16 step of the analytic value. An initial exact
nearest-binary16 assertion failed (`0.07409668` was expected); the diagnostic
now checks the declared one-step bound, rather than claiming bit equality for
this interpolation and attachment conversion. The failed run is retained in
`.tmp/native3d-metal-oracle-initial.log` on the development SSD.
