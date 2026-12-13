# Field receiver under a light stage

This editable Scene35 project combines the original animated field receiver with an authored RGBE light stage. The camera moves along the horizontal axis over 61 frames at 30 fps. The radio has five PBR materials with roughness values from 0.37 to 0.80. A moving warm point light and a fixed cool point light supplement the environment.

The receiver geometry, PNG textures and normal map come from the original [relief-sweep model](../gltf-import/relief-sweep.glb.attribution). The four PNGs are the model's extracted image assets. The light stage is original and uses three soft colored panels over a dim ambient field. Its 64×32 RGBE file can be recreated byte-for-byte on the reference platform with

```sh
mkdir -p .tmp/native3d-environment
rustc --edition 2024 examples/native3d-environment/generate-light-stage.rs -o .tmp/native3d-environment/generate-light-stage
.tmp/native3d-environment/generate-light-stage .tmp/native3d-environment/light-stage.hdr
cmp examples/native3d-environment/light-stage.hdr .tmp/native3d-environment/light-stage.hdr
```

The scene and its image files are self-contained in this directory. Preview any of the moving camera positions through the native CLI

```sh
mkdir -p .tmp/native3d-environment
rve preview examples/native3d-environment/scene.json --frame 0 --backend cpu --no-cache --output .tmp/native3d-environment/cpu-0.png
rve preview examples/native3d-environment/scene.json --frame 30 --backend gpu --no-cache --output .tmp/native3d-environment/gpu-30.png
rve preview examples/native3d-environment/scene.json --frame 59 --backend gpu --no-cache --output .tmp/native3d-environment/gpu-59.png
```

A two-second AV1/MP4 export of the first 60 frames uses

```sh
rve render examples/native3d-environment/scene.json --range 0..60 --backend gpu --speed 8 --quantizer 40 --no-frame-cache --output .tmp/native3d-environment/receiver.mp4
```

Edit the PBR materials, camera position tracks, lights or environment asset in `scene.json`. Frames 0, 30 and 59 from the pre-specular-IBL release provide a baseline for comparing the new implementation. This example demonstrates one original receiver and light stage. The independent environment-response checker covers additional materials and viewing angles.

To compare the three reviewed CPU frames with the stored references, use

```sh
rve snapshot examples/native3d-environment/scene.json --dir examples/native3d-environment/goldens --frame 0 --frame 30 --frame 59 --backend cpu --tolerance 0
```

The independent checker renders with and without the captured HDR, compares CPU with hardware Metal, and validates all presentation timestamps of the optional two-second export. It also measures full-HD center-sample previews when requested.

```sh
dev/check-native3d-reflection-receiver --rve rve --video --hd-center
```
