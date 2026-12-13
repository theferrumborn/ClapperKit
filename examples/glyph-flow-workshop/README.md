# Small waterworks / original glyph-flow workshop

Original silent studies share one generic Rust generator and strict finite JSON packs. Each runs for ten seconds, with 300 frames at 30 FPS. The generated pack files are:

- `scene.json`: 1920×1080 output, native 640×480 artwork, font size 88, A8 threshold 128, h 1. Calculated raster model term 314572800.
- `nightshift.json`: 720×960 output, native 480×560 artwork, font size 54, A8 threshold 144, h 0.75. Calculated raster model term 344064000.

Each pack contains one real union GlyphField and one real intersection GlyphField. Ordinary labels explain the operation and authored local parameters. The union combines the word with the ordered smooth union of moving circles. The intersection keeps their common region; the traveling window can leave that row empty. The actual field produces the word and droplets, with no separate word or circles behind it.

Immutable pinned font masks supply the sampled distance proxy. GPU final coverage must still evaluate scalar samples, circles, grouping and softness. The bilinear sampled field is approximate; it does not promise exact vector outline distance or glyph morphing. Frames 0/1 form an initial hold with visible union glyphs. All blobs settle by frame 280, so 295/296 form a second full frame hold expectation. Chapter captions change partway through the sequence; a complete storyboard loop is not claimed.

The generator accepts 1–8 packs, beginning with ID `scene`. Each pack has two panels, one union and one intersection, 1–3 bounded droplets per panel, and finite content, layout, theme, material and pose data. Default packs are embedded in the Rust example. The generated `packs.json` can reproduce the corpus through the optional second argument. The output parent must already exist on the selected work volume. Destination creation is exclusive, and the Rust project constructor copies the unchanged pinned Noto Sans font and its OFL license. A later IO or input admission failure can leave the newly owned partial directory for inspection.

From the repository root, after the root opens the serialized Cargo lane:

```sh
cargo run --locked -p rve-cli --example create_glyph_flow_projects -- ./.tmp/glyph-flow-generated
cargo run --locked -p rve-cli --example create_glyph_flow_projects -- ./.tmp/glyph-flow-reproduced ./.tmp/glyph-flow-generated/packs.json
```

Every `.expectations.json` contains authored states and calculated raster model terms only. Byte and mode reproduction, actual field admission and counters, retained renderer seeking, CPU/Metal comparison, complete export/decode/PTS, encoded color and selected AI/external human review require separate evidence. Composing native artwork into a larger owner does not establish native 1080p/4K style throughput. This functional primitive does not complete a liquid motion recipe, all fifteen styles/eight references, external human acceptance or the active original Master. Framework Phase 2 remains queued.
