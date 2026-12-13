# Camera movement and 2.5D billboards — scene v6

V6 adds an optional camera to the root and each visual composition, plus optional layer depth. This is a fixed-axis camera-facing billboard model: +x right, +y down and +z away from the camera. It supports real depth-dependent perspective/parallax, orthographic projection, pan, dolly, zoom, roll, clipping and optional stable depth order. It does not implement pitch/yaw, arbitrary look-at, tilted/projective planes, meshes, lighting, per-particle depth or depth-buffer intersections.

```json
{
  "schema_version":6,"name":"Depth-dependent pan","width":128,"height":64,
  "fps":{"numerator":60,"denominator":1},"duration_frames":60,
  "background":[0,0,0,0],"fonts":[],
  "camera":{
    "position":[64,32,-1000],
    "projection":{"type":"perspective","focal_length_px":1000},
    "near":1,"far":10000,"order":"depth",
    "animations":[{"property":"x","keyframes":[{"frame":0,"value":64},{"frame":59,"value":84}]}]
  },
  "layers":[
    {"id":"near","content":{"type":"circle","radius":8},"color":[1,0.3,0.1,1],
      "transform":{"x":48,"y":32},"depth":{"z":-500}},
    {"id":"far","content":{"type":"circle","radius":16},"color":[0.2,0.5,1,1],
      "transform":{"x":96,"y":32},"depth":{"z":1000}}
  ]
}
```

Camera fields are required `position:[x,y,z]`, tagged `projection`, positive `near` and larger `far`; optional positive `zoom` defaults1, `roll_degrees` defaults0, `order` defaults`layer_order`, and `animations` defaults empty. Projection is `perspective {focal_length_px}` or `orthographic {pixels_per_unit}`, both positive. These lens parameters are static in v6. Camera tracks use properties `x`, `y`, `z`, `zoom`, `roll_degrees` and existing keyed easing; one track/property. Layer `depth` is `{z:0,keyframes:[]}` by default when present; an empty curve uses z, otherwise existing scalar keyframes supply it. Depth requires a camera on that layer's owning visual; absent depth under a camera means z0.

Camera tracks evaluate on the containing visual frame. Depth uses the layer's existing mapped/local transform clock; a layer without an explicit timeline uses owner absolute frame, matching legacy transform animation. Child cameras use the child's checked mapped frame. There is no floating accumulated clock. Keyframe interpolation shares `rve_animation::evaluate_keyframes`, including integer subtraction before interpolation above2^53.

## Geometry and compositing

Let C=(width/2,height/2), world point q be the existing layer transform after motion path, and d=layer_z-camera_z. A billboard is visible iff `near <= d <= far`, inclusive. Clip before division, child expansion, asset decode, effects, masks or target allocation. Perspective scale is `zoom*focal_length_px/d`; orthographic scale is `zoom*pixels_per_unit`. The projected point is:

```text
P(q) = C + scale * R(-roll_degrees) * (q - camera_xy)
```

Subtract origin before multiplying to preserve large common offsets. Positive camera roll rotates objects counterclockwise on the screen. Position `[width/2,height/2,-1000]`, focal length1000, unit zoom and zero roll are identity at depth0. A camera pan of60 moves planes z=-500,0,1000 by-120,-60,-30 pixels from that base. Moving camera z to-750 changes their scales2→4,1→4/3,1/2→4/7. Uniform zoom cannot produce those different dolly ratios. Orthographic dolly changes visibility/order but not size.

Positive product/ratio arithmetic is exponent-scaled to avoid rejecting a finite scale because of intermediate overflow or compensated subnormal underflow. Static/evaluated inputs and effective inverse are checked; invalid eased zoom or unrepresentable placement returns a frame/path-specific error. Projection-induced determinant underflow of a valid nonsingular source is an error. Original singular sources remain transparent; both CPU and Metal skip them before child rendering, decode, effects and masks. A positive-area malformed image still fails, and static scene validation remains separate from lazy image decoding.

`order:depth` sorts far to near with declaration index as the stable tie-break, including signed-zero ties. `layer_order` retains painter order. A child camera resolves only its native composition. The parent camera then projects the completed float child rectangle once at the instance depth; cameras do not inherit across definition boundaries. Child layers cannot separately occlude unrelated parent siblings.

Masks remain independently positioned in owner visual coordinates. The same plane projection applies to the source affine and mask affine; a mask does not become layer-local. Gradients remain source-local through the inverse effective affine. Effect sigma is measured in owner output pixels; child effects are part of the sampled float surface. Ordered effects, mask, group opacity and linear-premultiplied over retain their established order. Particles remain 2D on the layer plane.

CPU and Metal use one shared placement function. Uniform scale/roll/translation fits the existing Transform/Affine, Vello rasterization and inverse-sampled image/float-child shader; there is no new matrix dependency, CPU pixel fallback or untrusted shader interface. Metal retains one final root encode/readback.

## Versions, resources and cache

Published v1–v5 schemas are frozen; v6 has a new [schema](../schema/scene-v6.schema.json). Old versions reject camera/depth presence even when null, zero or empty, in root and composition layers. Version-aware `CompositionWire` conversion prevents nested layers from silently using the latest version's fields. Hand-built old-version scenes also validate against the old semantics. Explicit migration preserves existing data and adds no camera; downgrades fail.

All camera/depth keys, including unused definitions, count toward existing aggregate budgets. Layer/definition/depth/expanded pixel/filter/target/geometry limits still apply. Native surfaces do not grow to projected extents. Sorting is bounded by admitted layer counts. No XY frustum culling is claimed because blur/glow bounds must remain conservative. Resource controls are not video-duration caps.

The shared evaluated tree supplies visible ordered layers and effective projection to rendering, graph and project cache. Keys include effective scale/roll/origin/center and existing motion/mask state, rather than whole camera/depth curves. Future unbracketed edits can keep hits; projection changes, visible depth crossings and clipping change the affected state. Orthographic depth or camera-z edits that change neither projection, order nor visibility keep their frame keys. Source/input hashes still cover the full document for optimistic edits/jobs.

## Evidence and reproduction

The original [camera study](../examples/camera-study/scene.json) is1920×1080/60FPS/180frames. Its camera-bearing observatory is a reusable1536×660 definition under a static root HUD. Three planes, a raster checker, vector compass, float composition, foreground rail, animated depth satellite and orthographic control exercise actual engine features. [Hand-derived calculations](../examples/camera-study/expectations.json) do not call the renderer's projection helper.

```sh
./cargo test -p rve-scene camera
./cargo test -p rve-render --features gpu camera_tests -- --nocapture
./cargo test -p rve-project camera_tests
./cargo test -p rve-agent camera_tests
./cargo test -p rve-cli --test cameras
./cargo build --release --locked -p rve-cli --features gpu
rve preview examples/camera-study/scene.json --frame 59 --backend gpu --output artifacts/camera-59.png
rve render examples/camera-study/scene.json --backend gpu --output artifacts/camera-study.mp4 --speed 10 --quantizer 120 --threads 2
```

Tests include analytic parallax/dolly/zoom/roll, orthographic controls, clipping, depth crossing/ties/alpha interiors, camera/mask/gradient/effect spaces, nested isolation, large origins, subnormal arithmetic, invalid overshoot/inverse, zero-area sources, current/future cache edits and legacy rejection/migration. Actual Apple M4 Metal mixed vector/PNG/float-child tests verify parity and one root readback. Numerical/AI technical inspections do not constitute external human review or all-driver correctness. Final full-workspace totals, captured binaries, PNG metrics and independent movie decode retain their own progress/benchmark evidence.

The frozen checkpoint passes294default /315GPU+decode workspace tests, strict all-target Clippy and formatting; the separately captured MCP release passes9actual stdio tests. Structured evidence and benchmarks pin both application-only executables, original inputs and before-build source archive. Both180-frame1080p60MP4s independently decode with exact PTS and byte-identical output. Read-only Metal PNG geometry gives the expected−120/−60/−30pixel pan and bounded dolly ratios independently of the projection helper. Full frame59 CPU/Metal comparison has identical alpha and maximumRGB5/255. Human visual review remains pending.
