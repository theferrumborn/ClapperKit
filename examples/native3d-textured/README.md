# Native texture technical preview

This editable one-frame Scene35 fixture demonstrates an opaque PNG bound to an
indexed native 3D mesh. The original 64×64 pattern is deliberately easy to inspect
for UV orientation and bilinear filtering. The 320×180 canvas is a technical
preview; production-resolution visual quality and human acceptance are unverified.

From the repository root, with a newly built CLI:

```sh
rve validate examples/native3d-textured/scene.json
rve preview examples/native3d-textured/scene.json --frame 0 --backend cpu --output artifacts/native3d-textured-cpu.png
rve preview examples/native3d-textured/scene.json --frame 0 --backend gpu --output artifacts/native3d-textured-gpu.png
```

The GPU command requires a GPU-enabled CLI and a supported Metal device. Canonical
GPU rasterization currently rejects textured content explicitly. The example
was validated and previewed through the GPU-enabled debug CLI on CPU and Apple
M4 Metal; those technical results are recorded in the
integration evidence.

Edit `scene.json` to change UV coordinates, material tint, geometry, or camera.
Replace `pattern.png` with another declared opaque PNG to change surface detail.
Bindings require indexed or skinned indexed geometry and an opaque material.
Sampling decodes encoded sRGB into linear light and uses clamp-to-edge bilinear
filtering. Transparent textures, mipmaps, and managed Scene23 migrations are not
available. The feature-frozen MCP protocol does not accept Scene23.
