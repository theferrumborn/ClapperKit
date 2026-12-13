# Independently timed storyboard shots

`rve styles storyboard layout.json --output recipe.json` prepares one to
sixteen authored shots as ordinary Compiler1 groups. Each shot selects an asset,
caption slot, matte color token and four timing events: start, entrance end,
exit start and end. A linear 0→1→1→0 opacity track fades its full-canvas matte,
image and caption together. Groups use the existing half-open windows and
authored painter order. Overlapping shots use ordinary source-over; two fading
shots can reveal the root background, so this is not a special normalized
cross-dissolve operator.

The image rectangle and caption x/y/max-width use fractions of the corresponding
canvas axes; font size uses canvas width. The image is sized to the requested
rectangle. There is no automatic aspect-ratio crop or text ink fitting. Theme
tokens `background`, `image` and `ink`, plus each shot's matte token, remain in
the request. Asset paths and fonts remain ordinary request inputs.

The original three-shot layout/request reuse this directory's original cutout
PNGs and licensed font. From the repository root, using a fresh destination:

```sh
mkdir -p artifacts/storyboard-fresh
cp -R examples/collage-recipes/assets artifacts/storyboard-fresh/assets
./rve styles storyboard examples/collage-recipes/storyboard.layout.json --output artifacts/storyboard-fresh/recipe.json
./rve styles compile artifacts/storyboard-fresh/recipe.json examples/collage-recipes/storyboard.request.json --output artifacts/storyboard-fresh/scene.json
./rve preview artifacts/storyboard-fresh/scene.json --backend cpu --frame 22 --no-cache --output artifacts/storyboard-fresh/overlap.png
```

Source admission checks normalized geometry, finite positive dimensions, one to
sixteen shots, bounded identifiers, unique shot roles and four distinct event
names per shot. The existing compiler rejects missing assets, fonts, slots,
tokens or events and non-increasing resolved timing. Preparing source never
runs a script or adds a rendering primitive. Canonical generated-source
normalization preserves the existing compiler's exact readback guard.

The local evidence records independent
CPU timing/compositing and actual CLI checks. This is a reusable image/caption
storyboard foundation for explainer and advertising workflows. It does not
establish automatic story generation, camera motion, painterly brush work,
acting, audio/lyric inference, encoded-video quality, broad GPU parity, complete
reference/style coverage or external human approval.
