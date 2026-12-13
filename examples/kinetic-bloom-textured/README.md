# Kinetic Bloom: porcelain vein draft

This distinct editable Scene35 variation adds an original opaque porcelain/gold
vein PNG to the eight skinned petals of `examples/kinetic-bloom`. Both the root
canvas and native 3D viewport are 1920×1080. Text layout dimensions are scaled
explicitly; world geometry, lights, joints, camera and animation are preserved.
The scene is 300 frames at 30 FPS, ten seconds.

Generate the source scene, PNG and bundled font assets from the repository root:

```sh
cargo run -p rve-compose --example studies -- textured artifacts/my-textured-bloom
```

The Rust generator computes the PNG pixels analytically;
the engine receives an ordinary declared PNG asset. The copied Noto Sans font
retains its OFL text under `assets/OFL.txt`. The checked-in `preparation.json` records
the original fixture's hashes. The Rust parity test compares decoded pixels
and scene values independently of PNG compression and JSON formatting.

With a current CLI, prepare representative stills before choosing export:

```sh
rve validate examples/kinetic-bloom-textured/scene.json
rve preview examples/kinetic-bloom-textured/scene.json --frame 0 --backend cpu --no-cache --output artifacts/bloom-texture-000.png
rve preview examples/kinetic-bloom-textured/scene.json --frame 150 --backend gpu --no-cache --output artifacts/bloom-texture-150.png
rve preview examples/kinetic-bloom-textured/scene.json --frame 299 --backend gpu --no-cache --output artifacts/bloom-texture-299.png
```

The authored Fixed4 GPU preview initially exceeded its work budget. After a
duplicate sampling charge was corrected, it produced frames 0, 150 and 299;
the middle frame was also rendered on CPU. See the
inspection record.
No video, representative performance result or visual-quality approval is
claimed. Existing petal
seams and the constant-weight normal approximation remain; the texture does not
fix them. Clamp bilinear filtering has no mipmaps, so foreshortened veins may
alias or shimmer and require temporal inspection. Inspect the full composition,
text readability, skin deformation, edges and CPU/GPU differences at 1080p.
The PNG only modulates diffuse RGB; it is not PBR, displacement or new geometry.
Canonical GPU rasterization rejects textured scenes. New video outputs must be
at most 300 seconds, and human acceptance remains necessary.
