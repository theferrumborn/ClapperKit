# Ten-second held drawing packs

These two original packs reuse the unchanged Rust authoring generator
`apps/cli/examples/create_boil_project.rs`. Both contain 300 frames at 30 fps:
Harbor is 640×360 and Storm is 600×400. `packs.json` changes content, colors,
seed, amplitude, rational source/mask drawing rates, local source loop lengths
and five continuous motion knots without changing generator code.

Harbor uses 9 Hz source drawing and 13/2 Hz mask drawing, a 75-frame source
loop and amplitude 4. Storm swaps the rates, uses a 100-frame loop and
amplitude 5.5. Drawings are held while placement/rig motion remains continuous.
The scenes retain explicit persistent control-point IDs, an even-odd aperture,
clipped weather source, and a reused buoy composition with alternate time.
These are ordinary editable current-schema documents, with no scene-specific renderer.

Regenerate into a fresh the selected work volume destination:

```sh
cargo run --locked --offline -p rve-cli --example create_boil_project -- artifacts/line-boil-ten-new examples/line-boil-ten/packs.json
```

The generator refuses existing destinations. The font and its OFL text are
copied unmodified. All geometry, words and colors are original fictional
workshop artwork. Neither pack includes audio.

The development evidence
records actual source/binary scope and checks. Numeric phases in expectations
are an integer-clock oracle, not an independent pixel-noise oracle. Complete
style grammar, encoded perceptual quality, character acting, reference fidelity
and external human review remain separate requirements.
