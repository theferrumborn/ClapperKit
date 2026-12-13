# Data-domain line charts

`rve styles line-chart` converts a version-1 bounded layout into an ordinary
Compiler1 definition. It accepts 2–128 points with strictly increasing x values,
explicit x/y domains and a pixel-space plot rectangle. Points outside either
domain are rejected. The preparer maps y upward, emits two axes and a round-cap
polyline, and animates its existing vector reveal between the supplied frames.
Optional markers appear when the linear arc-length reveal reaches each vertex;
the first and last marker frames are exact authored endpoints.

The resulting source takes `background`, `axes`, `series` and `marker` theme
tokens from a normal recipe request. No fonts or external assets are needed.
From a fresh output directory on the selected work volume:

```sh
mkdir -p artifacts/line-chart-fresh
./rve styles line-chart examples/line-chart/layout.json --output artifacts/line-chart-fresh/chart.recipe.json
./rve styles compile artifacts/line-chart-fresh/chart.recipe.json examples/line-chart/request.json --output artifacts/line-chart-fresh/chart.scene.json
./rve preview artifacts/line-chart-fresh/chart.scene.json --frame 70 --backend cpu --no-cache --output artifacts/line-chart-fresh/chart.png
```

Version 1 bounds domain values to ±1e9, plot origins to ±4096, plot dimensions
to 1–4096, stroke width to 0.25–32 pixels and marker radius to 0–32 pixels.
Radius zero disables markers. Reveal end must follow start and be at most
1,000,000; the ordinary compiler additionally validates the request duration,
scene limits and theme. A projected path with no finite positive length is
rejected even if distinct data points collapsed under floating-point rounding.
Generated floats are normalized through at most eight canonical JSON readbacks;
failure to stabilize is rejected without changing the frozen compiler guard.

Coordinates are authored pixels, so a different canvas requires an appropriately
changed plot. Stroke and marker bounds may extend outside the plot or final
canvas. This helper provides one linear-axis series and two axes; labels,
legends, multi-series charts, logarithmic domains, smoothing, auto-ranging,
responsive fitting and data ingestion remain separate. Marker timing uses the
mapped polyline length and the first output frame at or after arrival; this is not musical
or sample-accurate timing. No encoded-video quality, broad GPU parity, complete
HUD/flat-vector grammar or human visual approval is established.
