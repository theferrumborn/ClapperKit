# Synthwave native-grid regression fixtures

These are byte-for-byte snapshots of the violet and copper native-grid scenes
and their Noto Sans font from `examples/synthwave-recipes`. The font's SIL Open
Font License is included as `assets/OFL.txt`. Keeping the test inputs inside
this crate makes the canonical GPU integration test independent of the
workspace-level example directory when Cargo packages the crate.

The selected-frame regression is not a general style, hardware parity or human
visual-quality acceptance test. Updating the example scenes does not silently
change these pinned test fixtures.
