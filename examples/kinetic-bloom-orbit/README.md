# Kinetic Bloom: camera orbit study

This separate editable Scene35 project tests a sampled camera arc from an
oblique front view through a side view to the rear of the nine-joint sculpture.
The shared Rust generator rebuilds the skin binding and camera arc. Run
`cargo run -p rve-compose --example studies -- orbit artifacts/my-orbit` from the repository root with a new destination.
It is ten seconds at 640×360 and 30 FPS, and has not been exported as video.

CPU previews at frames 0, 120, 200 and 299 confirmed the camera passes from
front to back. A second iteration added rear fill after the reverse view was too
dark; selected new rear frames were inspected. The subject is a simple stylized
study, not a professional-quality claim. Petal seams and edges remain visible,
the lighting remains limited, and temporal smoothness, decoded video, GPU
parity and human visual acceptance remain unverified. Refer to
`research/evidence/kinetic-bloom-v1/README.md` for the saved previews.
