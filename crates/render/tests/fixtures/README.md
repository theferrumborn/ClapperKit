# Original visual fixtures

`emblem.svg`, the two JSON scene compositions and the integer-generated RGBA tile are original work authored for this project. They do not reproduce or include artwork from the eight creative reference repositories. They are distributed under the repository's MIT OR Apache-2.0 source license. The emblem uses only simple paths/circles with no external references, scripts, fonts or embedded images.

Generate `alpha-tile.png` with `cargo run -p rve-render --example update_goldens -- --fixture-png`. The PNG generator is in `tests/visual.rs`; its checker colors, circular coverage and horizontal alpha ramp are deterministic. This command only creates the source fixture, not an approved renderer golden. Original RGB can remain present beneath fully transparent source pixels; visible comparison metrics composite alpha correctly.

`paint-lab.json` exercises a transparent output, linear-premultiplied gradient interpolation, original SVG/PNG assets, blur, glow, output-space masks and animated mask translation. `multilingual.json` combines those scene-v2 features with Latin/Turkish, Arabic, Hebrew, mixed bidi, combining characters and text layout. Their paths are relative to the workspace root and do not rely on machine fonts.

Font files are separately licensed. See `assets/fonts/README.md` for the existing Latin font and `assets/fonts/ARABIC_HEBREW_PROVENANCE.md` plus `OFL-ArabicHebrew.txt` for the added Arabic/Hebrew fonts. A font license does not grant rights in unrelated creative reference assets.

CPU renderer numeric tests must pass before candidate images are generated; candidate images must then receive explicit visual review before being copied into approved golden baselines. `tests/goldens/candidates/` contains review material, not automatic approval. Golden comparisons detect regression against reviewed output; analytic impulse/color/compositing tests supply independent algorithm checks.
