# Fractional SVG viewport fitting

The original red rectangle has an 8.5 × 4.25 SVG viewport. The scene initially
places it in a differently proportioned destination. The following command
uses the captured viewport to contain it in a 60 × 60 box with centered alignment:

```sh
rve fit-svg-box examples/svg-box/scene.json --layer art --x 10 --y 10 --width 60 --height 60 --output examples/svg-box/fitted.scene.json
```

The expected fitted rectangle is `[10,25,60,30]`, preserving the 2:1 viewport
aspect. The result is published beside the source asset and an existing output
is not overwritten. See [image fitting](../../docs/IMAGE_BOX.md) for owner-local
coordinates and limitations. The exact example files were copied to a fresh
the selected work volume directory and run with the existing debug CLI on 2026-11-01. The CLI
reported the expected rectangle and the published scene contained matching
position and dimensions. A repeat failed without changing output bytes. The
temporary copy was removed. The executable's exact source provenance was not
established; no preview or video was rendered.
