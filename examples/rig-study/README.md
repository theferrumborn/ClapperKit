# Signal / original rig acting study

An independently drawn geometric signal robot demonstrates scene-v8 forward kinematics, named local poses and facial expression palettes. The 960×540,60FPS,240-frame silent scene is four seconds. Its15-bone forest uses stable parent IDs, including a deliberately non-topological declaration order. The character anticipates, reaches for an amber signal token, lifts it, waves, blinks and settles. Named expressions select separate mouth/eyelid artwork and move brows; this is authored acting, not mesh deformation or automatic lip sync.

The character is one reusable400×320 composition. A smaller second instance replaces the complete playback with a different performance and applies0.5 group opacity to the completed float character. Bones have no alpha. A parent scale1→1.015 gently changes the main completed character, preserving native viewport bounds. The right-hand dot and a one-frame root crosshair at frame60 expose an independently calculated pickup landmark. A separate S(2,1)→R(45°) rig produces genuine shear; its columns have dot product−1.5 and cannot be reproduced by discarding shear into a single TRS.

`expectations.json` derives hand/token coordinates and the shear tip using ordinary trigonometry, not the engine evaluator. At frame60 the shoulder is(230,165), its two45px segments point at−60°, giving hand(230+45√3,210). The token center is(0,−18) in the hand frame, hence(230+36√3,201). Standing and held token variants switch with an explicit step key at that pickup pose. Camera/FK/root-audio-clock interactions have separate permanent engine fixtures; this visual-only example introduces no audio or inferred cues.

```sh
cargo run --locked -p rve-cli --example create_rig_project -- artifacts/rig-study-new
cargo build --release --locked -p rve-cli --features gpu
rve preview examples/rig-study/scene.json --frame 120 --backend cpu --output artifacts/rig-cpu-120.png
rve preview examples/rig-study/scene.json --frame 120 --backend gpu --output artifacts/rig-metal-120.png
rve render examples/rig-study/scene.json --backend gpu --output artifacts/rig-study.mp4 --speed 10 --quantizer 120 --threads 2
artifacts/v3-release-bin/rve-verify-media artifacts/rig-study.mp4 --expected-frames 240 --width 960 --height 540 --fps-num 60 --fps-den 1
```

Generation refuses an existing destination. Two captured post-fix GPU application exports now independently decode all240frames with exactPTS0/60…239/60, actual4second duration and byte-identical214,805-byte silent movies. Benchmarks, structured evidence and hashes preserve provenance and scope. The engine's normal shapes/vectors, rig palette data and composition controls perform all animation; no renderer branch recognizes this sample. All geometry, robot design, wording and acting were authored independently. No reference mascot, music, art or code was copied. Noto Sans is the unmodified pinned local font with its SIL OFL1.1 text in `assets/fonts/`; the hash is recorded in expectations. All generated files stay on the selected work volume.

Pinned CPU/Metal frame comparisons and independent frame60 token/hand/shear landmarks have numerical reports. They remain distinct from external human review, encoded-video perceptual quality and full video human playback, which are unperformed. AI technical image inspection is not human review. This scene does not claim IK, skinning, constraints, arbitrary3D, automatic lip sync or real-time rendering.
