# Kinetic Bloom: controlled petal-geometry correction

This separate editable copy addresses authored adjacent-petal intersections and
raised terminal lips found in `kinetic-bloom-textured`. It retains the same
1080p canvas/viewport, camera, objects, light/material declarations, animation,
skin weights, topology, colors and UV arrays. Only the scene name and bloom
vertex positions/normals change. No object is removed or moved to hide a defect.

The generator smoothly limits petal width within an angular sector, retains a
small nonzero terminal width to avoid degenerate triangles, tapers transverse
camber to zero at root/tip, and derives area-weighted normals from the actual
indexed rest mesh. It narrows the inner petals and changes their shape; it does
not add geometry detail or alter the existing skin-normal approximation.

Regenerate from the repository root:

```sh
cargo run -p rve-compose --example studies -- corrected artifacts/my-corrected-bloom
cargo test -p rve-compose --example studies
```

The Rust test compares generated geometry and pixel values with the saved fixtures.
The original `preparation.json` identifies intentional changes and source
hashes. The independent numerical report
checks all 300 integer poses: each petal's triangles stay inside disjoint convex
angular sectors, with at least 3.897 degrees of boundary clearance. Direct
strict segment/triangle checks at frames 0, 150 and 299 found zero adjacent
crossing pairs. This is not a continuous-time or arbitrary-scene guarantee.

CLI validation and three 1080p Fixed4 GPU stills passed after authoring; the
middle still was also rendered on CPU. An independent AI review found cleaner
separation and fewer tip notches, but narrow angular petals and limited depth.
See the inspection record.
Low mesh resolution, constant-weight skin normal approximation, repeated
material texture and absent mipmaps remain limits. No video was exported and
human visual acceptance is outstanding.
