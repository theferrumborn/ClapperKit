# glTF import

`rve model import` converts a glTF 2.0 JSON or GLB file into a native 3D
layer: a new standalone scene (`--output`) or a layer added to an existing
project (`--project`). Conversion lives in `crates/import3d`; scene assembly
and file policy live in `apps/cli/src/model_import.rs`. Dates, test counts and
measured comparisons for everything on this page are in the
[ledger](FIVE_FRAMEWORK_SCOPE.md).

## Command and options

```
rve model import MODEL.gltf|.glb (--output SCENE.json | --project PROJECT --name LAYER_ID)
    [--width 640] [--height 360] [--frames N] [--fps 30]
    [--animation N | --rest-pose] [--pbr] [--scene-lights] [--linked]
    [--max-bytes 268435456]
```

`--width` and `--height` are the canvas size in pixels. `--fps` is the native
sampling rate, an integer or a rational such as `30000/1001`. `--frames` is the
scene length in frames; it defaults to the selected animation's full grid, or
one static frame. `--max-bytes` bounds the source document and the captured
external data. Model coordinates are glTF units in a right-handed, +Y-up
space; UVs are passed through unflipped (glTF's UV origin is the top-left of
the image).


The default selection samples the first animation at 30 fps. Use `--rest-pose` for a static model, `--animation N` to select a zero-based clip or `--fps 30000/1001` for a rational sampling grid. An explicit `--frames` must cover the selected clip, including its last sampled pose.

```sh
rve model import examples/horseback-3d/assets/quaternius-horse.glb \
  --animation 0 --fps 30 --width 640 --height 360 --output .tmp/horse.scene.json
rve preview .tmp/horse.scene.json --frame 15 --backend cpu --output .tmp/horse.png
```

The native scene can contain rigid and skinned indexed meshes, baked joint and object tracks, and opaque PNG base-color textures. Geometry and animation remain editable in the scene file. PNG sidecars use content-addressed names next to it. Per-primitive skin palettes retain influencing joints and their ancestors. Integer-frame bounds use the native evaluator within its work budget. Inspect the import report for bounds or material warnings. The default preserves the existing lighting approximation. For direct-light metallic/roughness materials, use `rve model import model.glb --output imported.scene.json --pbr`. This opts into Scene35, translates linear glTF base factors and retains opaque base-color textures. A packed PNG can drive the metallic and roughness factors independently of the base color. Emissive PNGs and bounded tangent-space normal PNGs are supported. A self-contained GLB can keep its geometry, lights and selected clip in a project asset through the linked workflow below.

Scene35 PBR shading samples a captured HDR environment in the reflected view
direction. Surface roughness controls the probe sample and metallic response
weights its contribution. Bind the environment to the layer with
[`set_native_environment`](SCENE_EDIT.md#native-environment-lighting).

With `--pbr`, a static glTF `emissiveFactor` is imported as linear RGB in `materials[].pbr.emissive_rgb`. Its contribution survives darkness and stays independent of the base-colour texture. Ordinary model import continues to report a dropped nonzero factor. The current CLI can describe the three channel bounds with `rve explain layers.content.scene.materials.pbr.emissive_rgb`. Render measurements

## Materials

### Import a luminous instrument display

Use `--pbr` to import a material's emissive PNG. The renderer decodes its sRGB channels before filtering, then multiplies the result by the material's linear `emissiveFactor`. PNG alpha is ignored in this role. Base color, packed metallic/roughness and emission have independent bindings. A source can use different image dimensions or share one PNG across these roles. Embedded PNGs use UV set zero with the supported linear clamp-to-edge sampler. [glTF material specification](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#additional-textures)

The original field receiver has a frequency dial, signal meter, metal case and two point lights. The green digits are stored at zero PNG alpha. Render its first frame from the repository root.

```sh
rve model import examples/gltf-import/emissive-signal-panel.glb \
  --linked --pbr --scene-lights --width 640 --height 360 --frames 4 \
  --fps 30000/1001 --output .tmp/receiver.scene.json
rve preview .tmp/receiver.scene.json --backend gpu --frame 0 \
  --output .tmp/receiver.png
```

`dev/check-native3d-signal-panel` reproduces the receiver check; the [reviewed CPU frame](../examples/gltf-import/goldens/emissive-signal-panel-pbr-640x360.png) is stored with the fixture.

Run `dev/check-native3d-signal-panel --rve rve --hd-budget` to check the full-HD still, four-frame AV1 exports and the over-budget control. The receiver uses three maps on the frequency display. Its other parts use untextured materials. The CPU and hardware GPU planners account for the sampled roles per draw.

### Using a tangent-space normal PNG

With `--pbr`, an opaque glTF material can use `normalTexture` with the supported PNG, UV set zero, linear sampling and clamp-to-edge sampler. RGB is linear data and source alpha is ignored. `normalTexture.scale` multiplies tangent-space X and Y before normalization. An authored `TANGENT` supplies XYZ and a handedness of -1 or 1. Per-pixel shading uses the interpolated normal and tangent, including mirrored object transforms. The expanded and linked paths carry the same texture and basis.

When tangents are absent, the importer derives tangents from triangle positions and UVs. A shared index on a mirrored UV seam can split into two vertices with opposite handedness. Each copy retains the source position, normal, colour, UV and skin influences. Degenerate UV triangles and incompatible tangent directions within the same handedness still require repair or authored tangents. General MikkTSpace smoothing remains open. If source normals are absent, this normal-mapped path creates flat normals and ignores any authored tangent before deriving its replacement. Normal mapping still observes the existing opaque material, PNG and sampler restrictions. Occlusion textures remain open. Scene35 PBR materials can reflect a separately captured HDR environment.

A mirrored-seam source that shares indices between opposite UV orientations imports in both expanded and linked form and renders as independently tilted triangles on CPU and Metal; both joints' vertex influences survive the split.

This original receiver fixture has a moving light and a procedurally authored normal PNG:

```sh
rve model import examples/gltf-import/relief-sweep.glb \
  --output .tmp/relief.scene.json --animation 0 --scene-lights --pbr \
  --fps 30 --frames 61 --width 640 --height 360
rve preview .tmp/relief.scene.json --frame 30 \
  --backend cpu --output .tmp/relief.png
```

The 61-frame scene covers the clip's final source key. To preserve the GLB as a linked source, add `--linked` to the import command. Run `dev/check-gltf-normal-map --rve rve` for constant and bilinear texture samples on expanded and linked CPU and Metal paths.

For full-HD previews, run `dev/check-gltf-normal-map --rve rve --receiver-hd`. This imports the animated receiver at 1920×1080 and checks CPU and hardware Metal at frames 0, 30 and 59. Add `--receiver-hd-baseline DIR` to compare all six RGBA images with a previous build's `raw-{cpu,gpu}-{0,30,59}.png` files.

Add `--aov --edit` to `dev/check-gltf-normal-map` to check signed camera-space EXR normals and the reviewed frame at the end of the receiver sweep. The check imports and restores both expanded and linked projects and compares the restored pixels on each backend. The [reviewed CPU frame](../examples/gltf-import/goldens/relief-sweep-pbr-frame59-640x360.png) is stored with the fixture.

### Using a metallic/roughness PNG

Run `rve model import model.glb --pbr --width 320 --height 180 --output scene.json` for an editable scene. Add `--linked` to keep a self-contained static GLB in the project. The green channel scales roughness and the blue channel scales metallic. Both use linear data, independent of the sRGB base color. Red and alpha have no effect on these factors. A model can supply just the packed map, use two different PNGs, or bind one opaque PNG in both roles. The importer accepts PNG with the supported first UV set and reports sampler approximations in the expanded import. The compact import requires a supported sampler configuration. [glTF material definition](https://github.com/KhronosGroup/glTF/blob/main/specification/2.0/schema/material.pbrMetallicRoughness.schema.json)

In native Scene35 JSON, put the packed map in `textures.metallic_roughness` as an array of `{"material":"surface","asset":"surface-data"}` bindings. Keep the UVs in `textures.mesh_uvs` and declare the PNG asset. The material needs a native `pbr` block. A repeat preview of the same frame hit the cache. The frame cache key includes the packed PNG's contents, so changing only that PNG invalidates cached frames and restoring it reuses them.

The [two-texture box](../examples/gltf-import/packed-uv-box.glb) includes four different metallicity and roughness pairs. To reproduce its [reviewed CPU image](../examples/gltf-import/goldens/packed-uv-box-pbr-320x180.png), run the following in the repository.

```sh
rve model import examples/gltf-import/packed-uv-box.glb \
  --pbr --linked --frames 1 --width 320 --height 180 --output .tmp/packed-box.json
rve preview .tmp/packed-box.json --frame 0 --backend cpu --output .tmp/packed-box.png
```

The packed map also applies after skinning.

## Lights

`--scene-lights` and `--pbr` work together, in linked and expanded form.

Pass `--scene-lights` to use the directional, point and spot lights attached to nodes in the glTF default scene. This sets ambient light to zero and replaces the fitted key light. Add `--pbr` for metallic/roughness materials. The CLI reports the number of imported light instances. An optional `--linked` stores this choice on each placement of a static GLB, along with the original file.

```sh
rve model import examples/gltf-import/punctual-box.glb \
  --scene-lights --pbr --linked --width 320 --height 180 --output .tmp/lit-box.json
rve preview .tmp/lit-box.json --backend gpu --frame 0 --output .tmp/lit-box.png
```

The example contains a warm point light, a blue spotlight and a directional fill. The first two share a rotated parent. Position and orientation are resolved through the node hierarchy. Spot half-angles use radians. An omitted cone uses zero and π/4. Native light intensity is bounded to 0–64 and the scene admits up to eight lights. With `--animation N --scene-lights`, animated parents move the lights in world space. Point and spot lights can follow position tracks. Spot and directional lights can also follow rotation tracks. Use `--rest-pose` to import the static authored rig. [Khronos light and cone definitions](https://github.com/KhronosGroup/glTF/blob/main/extensions/2.0/Khronos/KHR_lights_punctual/README.md)

The field receiver example includes a two-second sweep from a moving work light. To retain its source and export exactly 60 frames, run the following from the repository root.

```sh
rve model import examples/gltf-import/inspection-sweep.glb \
  --animation 0 --scene-lights --linked --pbr --fps 30 --frames 61 \
  --width 1920 --height 1080 --output .tmp/inspection-sweep.json
rve render .tmp/inspection-sweep.json --range 0..60 \
  --backend gpu --speed 8 --quantizer 40 --output .tmp/inspection-sweep.mp4
```

The 61st imported pose retains the endpoint at two seconds. The exported range ends just before that pose. To edit the individual lights, omit `--linked` on import. A selected clip shares the model's frame grid with its mesh and skin tracks. A source transition between two representable frames can shift to the next sampled frame. Several changes inside that interval can be lost.

The moving hierarchy uses held interpolation when its varying channels all use glTF STEP. A hierarchy combining continuous and stepped motion can approximate poses between sampled frames. `dev/check-gltf-animated-lights` reproduces the moving-light comparison. [glTF interpolation definitions](https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html#interpolation)

An omitted spot cone and an explicitly defaulted one import identically. An explicit null cone is rejected, and an invalid index accessor is reported as the invalid geometry reference.

Run `dev/check-gltf-lights --rve rve` to check the CLI, edit replay, preview, restore and reviewed images. [Reviewed box images](../examples/gltf-import/goldens)

## Add a GLB to an existing project

To add a model directly to an existing RVE project, pass its directory (containing `scene.json`) or its scene JSON and choose a new root layer ID. For example, from the engine checkout with an existing project at `artifacts/room`, run:

```sh
rve model import examples/gltf-import/packed-uv-box.glb \
  --project artifacts/room --name display-box --pbr
rve preview artifacts/room/scene.json --frame 0 --backend gpu \
  --output artifacts/room/display-box-preview.png
```

The new layer uses the project's canvas, frame rate and timeline. Its clear color is transparent so the layers below remain visible. A second placement takes a different `--name` and shares the captured GLB. Add `--scene-lights` to use the model’s own lights. The result includes the layer ID, relative source path, asset ID, reuse flag and project content hash. The source limit can be tightened with `--max-bytes`.

A linked placement requires Scene35. On an older editable scene the command applies the engine’s migration and reports the previous and resulting versions. A duplicate layer ID or invalid model leaves the saved scene intact. Concurrent RVE writers can return a busy error. Retry the command after the other save finishes. Managed scenes use their source authoring workflow. For editable geometry and individual joint tracks, create an expanded scene with `--output`.

## Select an animation from a linked GLB

```sh
rve model inspect examples/horseback-3d/assets/quaternius-horse.glb --clips
rve model import examples/horseback-3d/assets/quaternius-horse.glb \
  --linked --animation 1 --pbr --fps 30 --width 320 --height 180 --output .tmp/horse-kick.json
rve preview .tmp/horse-kick.json --backend gpu --frame 15 --output .tmp/horse-kick.png
```

The clip list gives the source index, optional name, channel count and sampler count. A linked file with animation or skins needs an explicit clip index. Use `--project PROJECT --name horse --animation 1` to place the clip on the host’s existing frame grid. The owning scene or composition must accommodate the whole sampled clip. Later frames hold its final pose. Supported meshes, skin weights, joint hierarchy and embedded PNGs stay in the captured GLB. The project layer stores the clip index. The converter reports the integer-frame resampling and bounds approximation.

The linked scene JSON stores a reference instead of geometry (about 1 KB for the horse `Attack_Kick` clip against about 9.2 MB expanded); the original GLB is also required. A sampler with unsupported wrapping returns an error. `dev/check-native3d-linked-animation` reproduces the linked/expanded comparison.

## Create a standalone scene with a static linked model

Use `model import --linked` to create a Scene35 layer and copy the original GLB beside the scene. The layer stores its viewport, clear color, material choice and asset ID. Its ordinary layer transform remains editable. Opening the project resolves the model from its captured bytes. A second scene in the same directory can share the same GLB. `project package-captured` includes the declared source automatically.

```sh
rve model import gui/crates/rve-workspace/tests/fixtures/untextured-cube.glb \
  --linked --width 160 --height 90 --fps 30 --frames 3 --output .tmp/cube-linked.json
rve preview .tmp/cube-linked.json --backend cpu --frame 0 --output .tmp/cube-linked.png
rve project package-captured .tmp/cube-linked.json \
  --max-bytes 4194304 --output .tmp/cube-linked.rvedecl
```

The JSON response includes an `edit_request` with `add_asset` and `add_layer` operations. Save that member to `ops.json` and apply it with `rve edit host.json --ops ops.json --output edited.json`. The host must support Scene35 and reside beside the copied GLB. The request uses the default IDs `model-source` and `model`; use unused IDs if the host already owns those names, updating the layer's asset reference together with the declaration.

The linked path also admits embedded opaque PNG base-color textures with native clamp-to-edge and linear sampling. Internal image IDs belong to the GLB. Adding two models that each reference glTF image index zero, or painting a project image before a model with the same texture ID, preserves the intended colors. The archive contains the declared GLB and the scene. Linked imports reject external URIs and unsupported material or sampler approximations. A source with animation or skins requires an explicit clip selection. Source lighting admits the self-contained `KHR_lights_punctual` extension. The expanded import command remains available for animated and skinned scenes. A rejected input leaves only the original GLB in the output directory.

For a reproducible textured example, substitute `examples/gltf-import/uv-box.glb` in the command above. Two reviewed CPU frames are stored with the fixture. [Reference images](../examples/gltf-import/goldens)

CPU and hardware Metal can differ at a few silhouette pixels that touch the background; the same differences appear in the expanded representation.

## Stage a self-contained GLB

`rve model stage model.glb --project path/to/existing-project` saves the original bytes beside the scene as `rve-model-<blake3>.glb`. The JSON result contains `relative_path`, `digest`, `bytes` and `reused`. Give the published GLB path to `rve model import` to create an editable scene. Staging accepts embedded GLB up to 16 MiB and rejects URIs, extension declarations and conflicting destination files. Standalone model import retains its wider glTF support. The scene still stores its converted geometry and any image bindings.

Staging the same bytes twice, even concurrently, produces one blob and reports `reused` for the other. An existing conflicting destination or symlink is left untouched.

To carry the original model along with the editable scene, pass the staged GLB's `relative_path` to `rve project package-captured` as `--extra`, with an explicit `--max-extra-bytes`. The CLI includes the declared PNG texture automatically. The editable scene still embeds geometry. `dev/check-native3d-model-package` reproduces the archive round trip.

## Import a model in the native GUI

The direct RVE editor's Media panel has an **Import 3D model** action for a self-contained, untextured GLB with static meshes. It captures one file on a worker, rejects unsupported content before placement, fits a camera to the project canvas and adds an editable layer with transparent clear. Save embeds the imported geometry. Repeated imports use a per-editor cache limited to four conversions and 16 MiB of retained data. Cache identity includes the captured file contents, conversion options and limits. Editor checks

The **Import 3D model with PBR** action is available for Scene35 projects. Its material choice travels with the file picker request and has its own cache entry. Editor material checks

## Default scene and file policy

- Bounded read (`rve_import3d::read_bounded`), then conversion.
- External buffers must be a plain file name next to the model: no `/`, `\`,
  `..`, `:` or `%` (no percent-decoding), and the file must be a regular file,
  so every symlink is refused. Each is read under the same `--max-bytes` cap.
- Unless `--scene-lights` is given, the scene gets a 40 degree perspective
  camera at yaw 30 / elevation 25 degrees (yaw about +Y from +Z toward +X,
  elevation toward +Y), fitted to the bounding sphere of `world_bounds`,
  ambient 0.25, one directional light (yaw 55 / elevation 40, intensity 0.9,
  no shadow) and a dark grey background. `--scene-lights` sets ambient to zero
  and replaces the fitted key light with the model's lights.
- An expanded import embeds meshes in the scene JSON; `--linked` stores a
  reference to the captured GLB instead.
- The scene is parsed back and checked with `rve_project::validate` before
  `atomic_write_new`; an existing output is never overwritten.
- Prints `output`, `source`, mesh/material/object counts, `world_bounds` and
  `warnings`.

## Converter API

```rust
// crates/import3d/src/convert.rs, re-exported from rve_import3d
pub fn convert_gltf(
    bytes: &[u8],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<ConvertedModel, ImportError>;

pub fn convert_gltf_with_options(
    bytes: &[u8],
    limits: &ConvertLimits,
    read_external: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    options: &GltfImportOptions, // pbr, scene lights, animation, fps, max_frames
) -> Result<GltfConversion, ImportError>;

pub struct ConvertLimits {
    pub max_bytes: u64,         // document bytes, default 256 MiB
    pub max_buffer_bytes: u64,  // all resolved buffers together, default 256 MiB
    pub max_nodes: usize,       // default 4096
    pub max_depth: usize,       // default 64
    pub source: rve_scene::scene3d::SourceLimits3d, // may tighten, not widen
}

pub struct ConvertedModel {
    pub meshes: Vec<Mesh3d>,               // MeshSource3d::Indexed only
    pub materials: Vec<Material3d>,
    pub objects: Vec<Object3d>,            // one per (node, primitive)
    pub mesh_uvs: Vec<MeshUvBinding3d>,    // TEXCOORD_0 where present
    pub world_bounds: Option<Bounds3>,
    pub warnings: Vec<String>,
}
```

`convert_gltf` is the static geometry-only converter: it rejects any animation
or skin, drops every texture and `COLOR_0`, and computes smooth normals where
they are missing. `convert_gltf_with_options` is what the CLI uses; it adds
animation sampling, skins, vertex colours, textures, PBR materials and scene
lights, returned in `GltfConversion` beside the `ConvertedModel`. The two
tables below mark where they differ. Import limits are reported as
`ImportError::Limit(String)`. The crate depends on `rve-scene`.

Both functions are pure. They never open a file: external buffers go through
`read_external`, which receives the raw URI string from the document (not
percent-decoded).


## What converts

| glTF | Native result |
| --- | --- |
| `.gltf` JSON and `.glb` containers | parsed by the `gltf` crate, which also validates index references |
| Buffers: GLB BIN chunk, `data:...;base64,` URIs, external relative URIs via the callback | each must be at least its `byteLength`; truncated to it |
| Triangle primitives, indexed (u8/u16/u32) or non-indexed | one `Mesh3d` `mesh{M}_p{P}` per primitive, `MeshSource3d::Indexed` |
| `POSITION`, `NORMAL` (float VEC3), tightly packed or interleaved (`byteStride`) | `Vertex3d.position` / `.normal` |
| `COLOR_0` (VEC3/VEC4, float or normalized unsigned byte/short, values in 0–1) | vertex `color` with options; plain `convert_gltf` drops it with a warning and writes `[1,1,1,1]` |
| Missing `NORMAL` | with options: flat normals; plain `convert_gltf`: area-weighted smooth normals, with a warning (glTF asks for flat shading) |
| `TEXCOORD_0` (float VEC2) | `MeshUvBinding3d { mesh, uv }`, values passed through unflipped |
| Node hierarchy, TRS and `matrix` nodes | world matrix accumulated in f64, decomposed to `Transform3d`; one `Object3d` `node{N}_p{P}` per (node, primitive). A negative determinant becomes a negative X scale |
| Default scene (else scene 0, else all parentless nodes) | only that scene's nodes are instanced |
| Meshes instanced by several nodes | converted once, shared by id |
| `baseColorFactor` | `base_rgba`: RGB encoded linear to sRGB, alpha unchanged |
| `metallicFactor` m | `diffuse = 1 - m`, `specular_rgb = mix(0.04, baseColor, m)` |
| `roughnessFactor` r | `shininess = clamp(2 / r^4 - 2, 1, 256)` |
| `alphaMode` / `alphaCutoff` | `Opaque`, `Mask { cutoff }`, `Blend` |
| `doubleSided` | `CullMode3d::None`, otherwise `Back` |
| Primitive without a material | `material_default`: white, diffuse 1, specular 0.04, shininess 32. This is deliberately not the glTF default, whose metallic 1 would shade black here |

| Animation clip, skins (with options) | baked joint and object tracks sampled on the integer frame grid; at most 4096 frames |

Objects have `receives_shadow = true`, and `casts_shadow = true` unless the
material is `Blend` (scene admission rejects blend shadow casters). A static
import leaves their animation tracks empty.

## Dropped, with a warning

- Textures the selected mode does not import: the occlusion texture always;
  metallic-roughness, normal and emissive textures and a nonzero emissive
  factor without `--pbr`; every texture in plain `convert_gltf`. UVs are kept.
- `TEXCOORD_1+` and any other attribute; `TANGENT` unless the material is
  normal-mapped under `--pbr`.
- Cameras. The scene owns its camera.
- Every extension in `extensionsUsed` that is not rejected below, reported as
  "not interpreted". `KHR_lights_punctual` is interpreted only with
  `--scene-lights`.
- Unselected animation clips under `--rest-pose` ("imported rest pose").
- Scenes other than the default one; meshes and materials no node uses are
  either skipped (meshes) or converted but unreferenced (materials).

Dropped without a warning: node, mesh and material names (ids are index based
because names may be absent, duplicated or not valid identifiers), and accessor
`min`/`max` (bounds are recomputed from the data).

## Rejected

`ImportError::Unsupported`:

- Draco, Meshopt, Basis/KTX2 extensions, in `extensionsUsed` or `Required`.
- Any animation or skin in plain `convert_gltf`. With options: skinned
  primitives with morph targets or additional `JOINTS`/`WEIGHTS` sets, and an
  animated skinned mesh node or ancestor.
- Morph targets in strict mode and animated morph weights. The flat-missing-normals option bakes rest POSITION and NORMAL deltas. Node weights override mesh defaults per instance. This does not preserve editable shape keys.
- Sparse accessors and accessors without a buffer view.
- Non-triangle primitive modes; primitives without `POSITION`.
- Non-float `POSITION` / `NORMAL` / `TEXCOORD_0` (so `KHR_mesh_quantization`
  and normalized integer UVs).
- Non-base64 data URIs; buffer URIs with a scheme, an absolute path or a `..`
  segment.
- A world transform with shear (non-uniform scale on a parent of a rotated
  child) or a non-affine matrix. `Object3d` holds only T*R*S. The fix, if real
  assets need it, is to bake such instances into their vertices.

`ImportError::Limit` / `TooLarge`:

- Document bytes, total buffer bytes, node count, node depth.
- Per accessor: vertex count over `max_declared_vertices`, index count over
  `3 * max_declared_triangles`. Checked before any allocation.
- Aggregate vertices and triangles over the same two caps (131 072 / 65 536
  by default, matching whole-scene admission), mesh, object, material and UV
  binding tables over 128, object vertex/triangle instance totals, UV
  components beyond +-1 048 576.

`ImportError::Parse`:

- Anything the `gltf` crate refuses (bad JSON, bad GLB header or chunk
  lengths, dangling indices).
- Buffer shorter than `byteLength`; buffer view outside its buffer; accessor
  outside its view; stride below element size; overflow in any of those sums.
- Index count not a positive multiple of 3; a triangle index past the vertex
  table; attribute counts that differ from `POSITION`; non-finite values.
- A node reachable twice (cycle or shared child). The traversal uses an
  explicit stack and visits each node at most once.
- A scene with no mesh instances.

## Not supported

- Occlusion textures, general MikkTSpace tangent smoothing, animated morph targets and
  compressed geometry or textures (Draco, Meshopt, Basis/KTX2): re-export the
  model without them.
- glTF cameras: the scene owns its camera; edit it with
  [the camera operations](SCENE_EDIT.md#physical-thin-lens-authoring).
- Non-PNG textures, and samplers other than linear clamp-to-edge on UV set
  zero, in a linked import: use an expanded import, which reports the sampler
  approximation.
- Per-light or per-material edits on a linked GLB: use an expanded import.
- An id prefix for expanded conversions: ids (`mesh0_p0`, `material0`,
  `node0_p0`) repeat across models, so place several models with `--project`
  and distinct `--name` values.
