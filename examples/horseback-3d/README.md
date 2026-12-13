# Highland 3D orbit: experimental scene authoring

This is a low-poly study, not a quality-approved showcase. It uses original
CC0 models and offline pose baking; see [attribution](ATTRIBUTION.md). It does
not add a glTF importer, skinning, or animation support to the engine. The
default horse cycles twelve discrete baked Gallop poses; the seated rider follows an
approximate saddle anchor but does not animate its limbs.
The environment is deliberately simple, and the sky/ground horizon is a 2D
plate. The horse, rider, mountains, barley and orbiting camera are 3D.

Run the Rust recipes from the workspace root with fresh output paths.

```sh
mkdir -p artifacts/my-gallop-poses
cargo run -p rve-import3d --example bake_poses -- artifacts/my-gallop-poses/baked-horse-12.json examples/horseback-3d/assets/quaternius-horse.glb Gallop 12
cargo run -p rve-import3d --example bake_poses -- artifacts/my-gallop-poses/baked-man-seated.json examples/horseback-3d/assets/quaternius-man.glb 'HumanArmature|Man_Sitting' 1 .5
cargo run -p rve-compose --example gallop -- artifacts/my-gallop-poses/baked-horse-12.json artifacts/my-3d-horseback artifacts/my-gallop-poses/baked-man-seated.json 1.5
rve validate artifacts/my-3d-horseback/scene.json
rve preview artifacts/my-3d-horseback/scene.json --frame 120 --backend gpu --no-cache --output artifacts/my-3d-horseback/frame-120.png
rve render artifacts/my-3d-horseback/scene.json --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache --output artifacts/my-3d-horseback/showcase.mp4
```

Output folders must be new; the first optional parameter specifies travel in
world units (0–2). The source GLB animations are approximated by fixed
poses, not runtime skeletal animation; the converter has only been exercised
on the two bundled assets. Hidden poses are moved beyond the far plane and must
remain outside the camera's visible range. Large native ground geometry triggered
a clipping failure on an earlier engine version; an opposite-plane fix now
addresses that captured case, while broad clipping guarantees remain open.
The video remains silent; no sound synchronization is claimed.

To enable a 3D ground and experimental shadow map, append `tiled-shadow` to
the scene author command after the travel value; `tiled` selects the ground
without a shadow. Omitting the mode retains the screen-space horizon. The
large single ground plane still fails clipping in some camera positions; tiled
geometry is a scene-specific workaround rather than an engine fix. Shadow
filtering and color are subject to the evidence in
the tiled-ground study.

To use the denser, varied barley geometry, append `dense` after the ground mode
(e.g. `1.5 tiled-shadow dense`). It is an optional scene-authoring variant;
the default remains the original basic geometry. The denser 3D geometry is
not a physical crop simulation, and its higher resource cost depends on scene
and hardware.

To use the native single-plane ground with shadows, select `single-shadow`
instead of `tiled-shadow` (for example `1.5 single-shadow dense`). This mode
requires an engine build containing the opposite-plane apex correction; older
binaries may reject the scene. The sky and distant horizon remain a 2D plate.

To create a separate scene with an original synthetic hoof/wind soundtrack:

```sh
cargo run -p rve-compose --example hoof_wind -- artifacts/my-3d-horseback artifacts/my-3d-horseback-sound
rve render artifacts/my-3d-horseback-sound/scene.json \
  --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache --pcm16-exact \
  --output artifacts/my-3d-horseback-sound/video.mp4 \
  --audio-output artifacts/my-3d-horseback-sound/audio.wav \
  --sync-manifest artifacts/my-3d-horseback-sound/sync.json
```

The tool writes an editable scene and original synthetic mono PCM16 source; it
requires the 300-frame 30 fps recipe and a new destination. Its cue labels mark
synthetic impact starts rather than speech. AV1 MP4 remains silent and the WAV
is a separate file; a player or editor must align both at zero. This does not
provide muxed playback or prove perceived sync or soundtrack quality.

To make a second, separately editable ten-second shot using the same baked
horse and rider, start with the single-ground 300-frame recipe above:

```sh
cargo run -p rve-compose --example gallop -- sequel artifacts/my-3d-horseback artifacts/my-second-shot
rve validate artifacts/my-second-shot/scene.json
rve preview artifacts/my-second-shot/scene.json --frame 120 --backend gpu --no-cache --output artifacts/my-second-shot/preview.png
rve render artifacts/my-second-shot/scene.json --backend gpu --speed 8 --quantizer 80 --threads 4 --pipeline --no-frame-cache --output artifacts/my-second-shot/video.mp4
```

The destination must not exist. This specialized recipe requires the original
horse/rider object names and six, twelve, or eighteen baked poses. It reuses the character meshes,
continues the camera and pose sequence at the cut, and changes the lighting,
backdrop and river while retaining the basic terrain. These are two silent,
separate files, each starting at timestamp zero; no seamless playback or natural
character motion is implied. See the continuity study.

The authoring recipes sample the rider's longitudinal saddle offset on every
output frame, rather than freezing its travel between pose changes. The first
and second shot checks are documented in the anchor study.
The interpolation between frames does not implement skeletal binding or prove
motion-blur/subframe correspondence to the discrete horse poses. Earlier
exported videos remain historical outputs made with the previous authoring
recipe; regenerate scenes and exports to use this correction.

For one baked pose per 30 fps output frame, substitute an eighteen-pose bake
for the twelve-pose bake and use its path as the first authoring argument:

```sh
cargo run -p rve-import3d --example bake_poses -- artifacts/my-gallop-poses/baked-horse-18.json examples/horseback-3d/assets/quaternius-horse.glb Gallop 18
cargo run -p rve-compose --example gallop -- artifacts/my-gallop-poses/baked-horse-18.json artifacts/my-18-pose-shot artifacts/my-gallop-poses/baked-man-seated.json 1.5 single-shadow dense
cargo run -p rve-compose --example gallop -- sequel artifacts/my-18-pose-shot artifacts/my-18-pose-sequel
```

This preserves the eighteen-frame gait period but samples eighteen distinct
poses instead of twelve. It uses more mesh memory and preparation work; pose
changes are still discrete, and arbitrary subframes are not skeletal motion.
See the scoped validation.
