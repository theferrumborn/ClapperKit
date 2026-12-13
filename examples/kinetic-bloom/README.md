# Kinetic Bloom

An original ten-second Scene35 study of an articulated flower sculpture. Eight
spoon-shaped petals deform through a shared nine-joint skin binding. Each petal
blends from the fixed center toward its hinge, with staggered eased poses. A
small metallic center, individual pollen details, stem and plinth establish a
coherent physical subject. A slow camera dolly changes perspective throughout.
The left typography column is separated from the sculpture's silhouette.

The project uses 640×360 at 30 FPS and 300 frames (10 seconds). It contains
1,080 skinned vertices, 1,792 skinned triangles and nine joints. All geometry is
original and generated locally; the bundled Noto Sans font retains its OFL
license in `assets/OFL.txt`.

Rebuild the skinned mesh and editable scene from the bundled layout into a new directory:

```sh
cargo run -p rve-compose --example studies -- bloom artifacts/my-bloom
```

The generated `scene.json` can be edited directly or via supported typed CLI
operations. Preview before deciding to export, using a current CLI:

```sh
rve validate examples/kinetic-bloom/scene.json
rve preview examples/kinetic-bloom/scene.json --frame 0 --no-cache --output artifacts/kinetic-bloom/frame-000.png
rve preview examples/kinetic-bloom/scene.json --frame 90 --no-cache --output artifacts/kinetic-bloom/frame-090.png
rve preview examples/kinetic-bloom/scene.json --frame 195 --no-cache --output artifacts/kinetic-bloom/frame-195.png
rve preview examples/kinetic-bloom/scene.json --frame 299 --no-cache --output artifacts/kinetic-bloom/frame-299.png
```

The included `joint-edit.json` is a deliberately exaggerated one-joint edit;
the following command writes a new sibling scene and leaves the source intact:

```sh
rve edit examples/kinetic-bloom/scene.json --ops examples/kinetic-bloom/joint-edit.json --output examples/kinetic-bloom/edited.json
```

This edit is a technical demonstration and produces a visible hard fold at the
first frame, rather than an approved artistic pose.

Create the output directory first. Keep all generated files on the selected work volume. An
optional `--backend gpu` requires a GPU-enabled CLI and supported adapter.
Higher-resolution output requires editing both root dimensions and native 3D
viewport dimensions and scaling the 2D layout coherently; resolution alone is
not a visual-quality improvement.

The current source was validated and CPU previewed at frames 0, 150 and 299.
An initial view was revised to add a stronger lateral camera move; the scene
remains a simple stylized study, not a professional-quality claim. The scene
uses opaque diffuse/specular
materials and two directional lights without shadows; it does not imply PBR,
subsurface scattering, translucency or hardware skinning. Surface normals follow
the engine's locally constant-weight skinning approximation. Inspect composition,
edge quality and temporal behavior before any video export. Export and independent
decode verification, CPU/GPU comparison and human visual acceptance are tracked
in its evidence directory. Every newly initiated video must remain at or below
300 seconds.

## Export the sculpture’s floor shadow

The edit recipe lights the existing sculpture with an elevated directional key and makes the floor light enough to inspect its shadow. It also places the caption above the horizon and brightens the footer for the lighter floor. The original camera, skinned animation and title layers stay editable. From a copy of this project directory, run the following commands with the release CLI on your path.

```sh
rve edit scene.json --ops shadow-catcher.edit.json --output relit.json
rve preview relit.json --backend gpu --frame 185 --output relit-185.png
rve model depth relit.json --layer sculpture --frame 185 --shadow-catcher floor --output floor-185.exr
```

In a compositor, use the FLOAT channel `shadow.Catcher` as the opacity of a dark overlay on a background plate. The channel covers only visible samples on the named floor. Objects passing in front exclude those samples. Zero leaves the plate fully lit, one means the selected directional light is fully occluded. Adjust the overlay opacity for the plate’s other illumination. The frame 0 and 185 mattes have reviewed [reference images](goldens/).

To deliver the floor matte, depth, coverage, object IDs, emission and view-space normals together in a losslessly compressed file, run:

```sh
rve model depth relit.json --layer sculpture --frame 185 --shadow-catcher floor \
  --object-id --view-normal --emission --exr-rle --output sculpture-185.exr
```

## Track the heart during a camera orbit

The physical lens recipe uses a 36 mm sensor, a 27 mm lens at f/4 and a scene scale of 100 mm per unit. Focus follows the sculpture's heart. The orbit moves from −25° to +45° around a target just left of the sculpture, leaving the typography column clear. It has fourteen segments over frames 0–299.

From a working copy of this example with its font, run the following commands. Each output needs a fresh filename.

```sh
rve migrate scene.json --target-version 35 --output migrated.json
rve edit migrated.json --ops tracked-lens.edit.json --output lens-scene.json
rve camera-orbit lens-scene.json --layer sculpture --spec camera-orbit.json --output camera-ops.json
rve edit lens-scene.json --ops camera-ops.json --output camera-scene.json
rve snapshot camera-scene.json --frame 0 --frame 149 --frame 299 --dir goldens/camera-orbit --backend cpu --tolerance 0
```

The checked reference images show the initial angle, the opened petals near the midpoint and the turned plinth at the end. Open `camera-scene.json` in the RVE Scene workspace to edit the lens, projection or pose keys.

## Export the sculpture’s motion vectors

From the project directory, export the motion of the visible surface from frame 149 to frame 150. The original pinhole scene includes the animated petals, camera and pedestal.

```sh
rve model depth scene.json --layer sculpture --frame 149 --motion --object-id --exr-rle --output sculpture-motion-149.exr
```

Read the FLOAT channels `motion.X` and `motion.Y` as forward displacement in the 640×360 layer viewport. Positive X points right and positive Y points down. The nearest covered spatial sample supplies both the object ID and motion. A compositor can use `mask.coverage` to separate empty pixels from stationary surfaces. The outer title layers have their own 2D transforms and are outside this layer export.

The [reviewed motion reference](goldens/motion-review.png) shows two controlled poses of the sculpture and their forward motion. Red encodes horizontal movement and green encodes vertical movement. The floor and pedestal have zero displacement in this fixed-camera example.

## Recover bright details from a linear EXR

The light edit raises the original soft key to intensity 3 while retaining the sculpture's materials, animation and moving camera. Copy the project directory, then run these commands from that copy.

```sh
rve edit scene.json --ops linear-key.edit.json --output linear-key.scene.json
rve preview linear-key.scene.json --frame 185 --backend cpu --output linear-key-sdr.png
rve model beauty linear-key.scene.json --layer sculpture --frame 185 \
  --exr-rle --output linear-key-beauty.exr
```

The EXR contains premultiplied linear sRGB `beauty.R/G/B/A` FLOAT channels. Its values can exceed 1. In a compositor, lower the linear RGB exposure by two stops before applying the sRGB display transform. The resulting highlights reveal the light gradient on the petals. The EXR is the native sculpture layer and excludes the outer 2D title and caption. The [reviewed exposure comparison](goldens/linear-exposure-review.png) shows this isolated layer at normal and reduced exposure.
