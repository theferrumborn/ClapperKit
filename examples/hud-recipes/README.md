# HUD telemetry recipe study

`presets/recipes/hud-telemetry-v1.json` is one declarative Compiler1 definition for editable telemetry panels. Relay and Garden supply different wording, color tokens, channel counts, positions, values, event frames and canvas aspect ratios. The bars are derived from the supplied `value` as a fraction of the track width. Authors must provide values in the range 0–1 and choose positions that fit; this recipe does not independently validate that range or perform responsive layout. Zero-width shapes and arbitrary replacement text need additional review. Output scenes are standalone editable current-schema documents, with no renderer changes or model dependency.

Both studies are original, fictional designs. Noto Sans is distributed with its accompanying OFL license. This limited panel grammar does not establish full HUD/cyberpunk style coverage, reference matching, automatic readability or human review. The compiler's text-review diagnostics remain relevant; a technical machine inspection is not human acceptance.

Compile from the workspace root into a fresh path beside the requests, so font paths resolve:

```sh
rve styles compile presets/recipes/hud-telemetry-v1.json examples/hud-recipes/relay.request.json --output examples/hud-recipes/fresh.scene.json
rve preview examples/hud-recipes/fresh.scene.json --frame 120 --output artifacts/hud-study/fresh.png --backend gpu --no-cache
```

## Recorded verification

At source commit `a89b82a`, a release build recompiled each request into a fresh file and the resulting scene matched the checked-in scene byte for byte. On Apple M4/Metal, CPU and GPU PNGs for frames 0, 30, 120 and 299 were compared for each scene. Alpha matched exactly; the largest stored RGBA8 difference was 5 codes for Relay and 4 for Garden. These are eight selected-frame comparisons, not full-motion perceptual equivalence.

With the frame cache disabled, both silent AV1 MP4s rendered and encoded all 300 frames. An independent AVFoundation decoder decoded all 600 frames and verified each expected 30 fps presentation timestamp and both 10-second container endpoints. The OS reported all 600 individual sample durations as invalid/unknown. Relay took 9.18 seconds wall time with 164,970,496 bytes maximum resident set; Garden took 10.16 seconds with 185,122,816 bytes. These single measurements do not establish general performance or compatibility. The two frame-120 stills received technical AI inspection only, not human review.

Pinned executables and hashes, compiler receipts, PNG comparisons, export reports and decoder results are in `artifacts/hud-study/` on the workspace volume.
