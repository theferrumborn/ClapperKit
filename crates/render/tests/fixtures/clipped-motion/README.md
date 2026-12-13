# Clipped motion regression fixtures

`near.json` and `far-side.json` are copies of the independently authored Scene21
clipping fixtures in `research/evidence/scene21-clipping-v1`. They exercise
animated translucent receivers and, respectively, near-plane and far/side-plane
clipping. The canonical GPU integration test changes only one camera plane for
its clipping controls and checks the original scenes across all eight frames.
The far/side fixture does not isolate side-plane clipping on its own.

The test is restricted to macOS and the opt-in canonical GPU feature. It does
not establish default hardware-triangle parity or correctness on other devices.
