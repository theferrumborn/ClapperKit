---
name: rve-procedural-modeling
description: Build original 2D artwork and 3D geometry from a brief in RustVideo. Use for sıfırdan çizim, procedural scenes, SDF and CSG, custom surfaces, anatomy, architecture, plants, garments and spatial materials without a model library.
---

# Author the shape in Rust

Start with the subject's silhouette, scale, contact points and camera distance. Pick a few dimensions that define its identity. Keep these, the seed and the editable Rust generator with the project. Use the [production workflow](../rve-video-production/SKILL.md) for scene checks. The [drawn example](../../tools/compose/examples/drawn.rs) contains two independent generators. Neither reads assets.

For editable constructive geometry, copy the [recipe](../../examples/procedural/carved.json) into the project. Change the shapes and node inputs yourself from the brief. The last node is the result. Set the positive half-extent of the sampling cube, the number of cells per axis and the Z coordinate of the section. Both modes consume the same file. Choose new output paths.

```sh
cargo build --locked -p rve-compose --example geometry
target/debug/examples/geometry examples/procedural/carved.json 2d .tmp/section.json
target/debug/examples/geometry examples/procedural/carved.json 3d .tmp/surface.json
```

Use Rust callbacks for forms outside the graph vocabulary. The recipe reader accepts up to one MiB and 2–512 cells per axis, subject to the [field budgets](../../docs/COMPOSE_REFERENCE.md#vector-and-solid-construction). The section uses four times the cell count, capped at 256. The 3D example normalizes the object to the turntable camera.

- **Ink and silhouette.** Use [Pen](../../docs/COMPOSE_REFERENCE.md#procedural-modeling) for Bézier contours, holes and tapered pressure strokes. Check closed winding and keep detail at the size the shot can resolve. Separate eyelids, fingers, carried props and occluders for animation. Use [character drawing](../rve-character-drawing/SKILL.md) when hands or faces carry the action.
- **Machined forms.** Compose signed fields, cut the apertures and inspect a section through the thinnest wall. Leave air on all six sides of the sampling box. Reserve several cells across a thin feature. Compare a second resolution before accepting the cut. Reuse the graph for a section or the surface. For a side elevation remap the sampling axes explicitly.
- **Curved surfaces.** For a vehicle fairing or ceramic vessel, keep adjacent patch boundaries coincident and align the first control rows for tangent continuity. Follow the twist with the sample grid. Check highlights under camera motion. Inspect both sides of sheets and cap open profiles where the camera can see inside.
- **Organics.** Describe a body using anatomical landmarks and tapered segments. Use different joint radii, inspect the negative space between limbs and preserve intentional gaps through blending. Fit ring profiles to measured sections of the body. Separate garments for material control. Retain a fixed vertex order before binding a deforming mesh. Remeshing a field each frame can change topology.
- **Environment.** Place repeated details with a shared origin and deterministic seed. Vary windows, depth, branching or canopy with spatial noise. Use stage instances for independently animated parts. Merge static geometry when editability permits. Shade from object coordinates so grain follows motion.

A supplied model may be kept as an optional separate layer. Do not fetch a model or substitute generated imagery by default. For a self-contained drawing verify all nested sources, assets and fonts. Reopen the exported scene in a clean directory, validate it and inspect the preview at the intended scale when media jobs are authorized. Inspect the final silhouette, seams and contacts in addition to numerical checks.

## One workflow for an unfamiliar subject

Do not wait for an object-specific skill. Keep a short construction record beside the Rust generator. The following checks apply equally to a face, a car and a spacecraft.

1. **Form and proportions.** Choose an origin, forward and up axes, a real or normalized unit, three cross sections and a scale anchor. Record at least two dimensionless ratios with their sources. Label invented proportions as design choices. Mark the silhouette breaks, negative spaces and asymmetries that carry identity.
2. **Construction.** Separate the continuous envelope, moving assemblies, contact surfaces and attached detail. Describe how they connect. Choose sections, fields, sweeps or curves from the shape. Share indices on continuous edges. Preserve intentional hard edges. For painted 2D parts keep common pivots and foreground occlusion order.
3. **Detail budget.** Estimate each feature's pixel footprint at the closest and farthest camera positions. Spend geometry on silhouettes and parallax. Use [local refinement and pulls](../../docs/COMPOSE_REFERENCE.md#procedural-modeling) before binding. Evaluate deformation from rest every frame. Use the same strand sweep for hair, cables or piping. Avoid per-frame changes in vertex count.
4. **Materials.** Record the substrate, coating, wear pattern and roughness per region. Attach pigment and relief to local coordinates. Keep cast shadows and highlights out of base colour when relighting. Inspect a grazing highlight and a diffuse front view. Use a diffusion radius only where the material actually scatters light.
5. **Spatial verification.** Compare front, side, rear and hero views at matching scale. Check gaps, normals, seams, thickness, ground contact and articulation extremes. Inspect a section where two surfaces meet. Verify that a mechanism clears its housing or an eyelid follows the globe. For 2D inspect the silhouette plus overlap order at the same poses.
6. **Isolate defects.** Hold camera, seed and pose fixed. Compare flat colour, neutral lighting, final material and final lighting one change at a time. A broken contour in every pass needs geometry work. A line that moves with the key suggests normals or visibility. Check sampling noise by doubling samples. Use the [offline viewport workflow](../../docs/COMPOSE.md#offline-viewport-study) for suitable opaque scenes.
7. **Critique.** Describe the worst visible defect by view, position and scale. Change one cause, inspect the same crop and an opposing view, and keep evidence of any regression. Report unverified views. Avoid a realism claim based on a successful render or one flattering angle.
