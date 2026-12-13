# Held cutout studies

These two editable Scene35 projects reuse the original straight-alpha PNG
silhouettes from the sibling sticker workshop. The fictional titles, palettes,
arrangements and independent stepped rotation tracks differ between packs.
Each image rotates around its local origin; the first changes at frames 24,
60 and 96, and the second at 18, 54 and 90. Transparent holes expose the
colored paper beneath. The Noto Sans font is distributed with its OFL notice.

They are functional scene examples, not Compiler1 recipes. They do not supply
an adjustable arbitrary pivot, textured paper, generalized content
substitution, masks, or a collage style benchmark. The 128×128 source art is
enlarged to 190×190 and may visibly soften. There is no encoded-video,
full-sequence CPU/Metal comparison, independent reference comparison, or
human visual approval.

From the repository root:

```sh
cargo test --locked --offline -p rve-project --test collage_cutout_study
./rve preview examples/collage-cutout/field.scene.json --frame 18 --backend cpu --no-cache --output artifacts/collage-cutout/example.png
```

The test renders both scenes on CPU at frames 0, 17, 18, 23, and 24 and
checks image equality across holds and inequality at each boundary. During
local inspection both packs were also rendered on Apple M4 Metal at frames 0
and 24 with the preexisting `artifacts/v14-release-bin/rve` (SHA-256
`3d89daaaaa9a64ae882f253299fb968e2a42f301845e9c323f9771dd51c5fc51`).
Those observations are examples, not a numeric parity measurement or a claim
about a newly packaged release.
