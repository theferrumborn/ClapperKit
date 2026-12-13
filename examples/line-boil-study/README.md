# Original line-boil workshop

This reusable Rust authoring example creates current-schema scene JSON from the data in [packs.json](packs.json). The primary study is 640×360,60 FPS,240 frames; the alternate is 720×480,30 FPS,120 frames. Both are four-second silent functional fixtures. The same vector, rig, mask and composition mechanisms receive different words, colors, seeds, amplitudes, rational drawing rates and motion keys. No renderer recognizes a study ID.

## Storyboard and mechanisms

A hand-drawn signal buoy bobs and turns continuously inside a workshop card. Its closed cubic shell has an even-odd aperture. An open stroked mast and an independently stroked wake complete the signal motif. The shell and mast attach to a one-bone rig; the whole native240×168 composition also travels continuously. A small second instance reuses that same child with an alternate clock and group opacity0.6.

The weather card contains an original wavy source band clipped by a closed cubic ring mask. Source and mask both have explicit point identities and separate line-boil settings. The source follows an alternate local timeline, while the mask uses its owning visual clock. The primary pack draws the source at12 Hz and the mask at15/2 Hz; the alternate reverses those rates. Source amplitudes are5 and6 path-local units, with the mast, wake and mask using80% of that amplitude. Parent scales and native child resolutions are explicit; local units are not universally output pixels.

`point_ids` persist the semantic slot order: Move and Line each contribute one anchor, Cubic contributes two handles and its endpoint, and Close contributes none. Explicit closing endpoints repeat their Move IDs exactly. The shell's outer loop and aperture, the weather source and both mask loops use those declared aliases. No coordinate rounding or array-position RNG supplies persistent identity. The renderer perturbs actual control points after morphing and before flattening; this fixture has no morph track and makes no morph-order proof by itself.

Continuous rig/placement changes coexist with held drawing phases. Two frames within one drawing phase can therefore have different whole-frame pixels. The line-boil mechanism is not a held output bitmap, temporal blur or a post-raster displacement effect. The sample does not use shutter integration.

## Generate and inspect

```sh
cargo run --locked -p rve-cli --example create_boil_project -- artifacts/line-boil-study-new
# Optional second argument replaces the finite data packs without changing the generator.
cargo run --locked -p rve-cli --example create_boil_project -- artifacts/line-boil-custom examples/line-boil-study/packs.json
cargo build --locked --release -p rve-cli --features gpu
./rve preview artifacts/line-boil-study-new/scene.json --frame 30 --backend cpu --no-cache --output artifacts/boil-cpu-30.png
./rve preview artifacts/line-boil-study-new/scene.json --frame 30 --backend gpu --no-cache --output artifacts/boil-metal-30.png
./rve render artifacts/line-boil-study-new/scene.json --backend gpu --output artifacts/boil-study.mp4 --speed 10 --quantizer 120 --threads 2
```

Generation refuses an existing destination and uses the engine's existing project helper to supply the unmodified Noto Sans font and its OFL text. The generator validates scenes before creating a destination and admits each saved scene through the ordinary project/input snapshot. A partial directory can remain on an I/O failure; the generator never recursively deletes user files.

Each generated `*.expectations.json` contains a finite integer-clock oracle. It computes `floor(frame × FPS.denominator × Hz.numerator / (FPS.numerator × Hz.denominator))` directly, with checked integer arithmetic, and independently derives the alternate source's local integer frame. It does not call the engine's clock evaluator, predict noise offsets or generate rendered expected images. Large internal phases are represented as decimal strings.

For a repeatability check, render frames30,0,10,30 to separate output files with the same backend and `--no-cache`, and compare both frame30 files. Separate CLI processes check deterministic regeneration; they do not test one renderer's retained state through shuffled seeks. Equality is only established after executing the check. CPU/Metal contour/raster comparisons, independent full movie decode, cache hits, actual performance and observed resource counters belong to separate recorded validation evidence. The authoring1 recipe compiler intentionally remains Scene10-only and does not accept line-boil syntax.

## Rights and limits

All geometry, buoy design, weather aperture, words, motion, data and colors are independently authored for this engine. No reference repository code, prompts, linked creator images, music or characters are copied. The fictional workshop describes no factual product claim. Noto Sans is the pinned unmodified local font with its SIL OFL1.1 file copied beside it; its SHA256 is recorded in each expectation file.

These short landscape fixtures do not establish all fifteen style grammars, complete character acting, native1080p performance, a ten-second style benchmark, automatic lip sync, tangent or self-intersection preservation, exact continuous shutter integration, external human review or completion of the original Master goal. AI technical image inspection is separate from human review. All generated artifacts stay on the selected work volume.

A separate [ten-second pair](../line-boil-ten/README.md) now exercises the same
unchanged generator with 300-frame timing, alternative aspect ratios and
rational drawing clocks. Its evidence
retains the exact measured scope; the original four-second scenes remain intact.
