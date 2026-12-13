# Shared-domain multiple line chart

A version-1 `MultiLineChartLayout` accepts two through eight separately timed
series with a maximum of 128 points across the chart. Every series uses the
same explicit x/y domains and owner-local plot rectangle. Each series has
strictly increasing x values and uses the single-series chart's bounded,
linear arc-length reveal and optional arrival-timed markers. One shared axis
pair is emitted. Geometry and time inputs use the same validation and bounds as
[the single-series chart](../line-chart/README.md).

The generated Compiler1 recipe has id `data-multi-line-chart`, revision 1,
and expects `background`, `axes`, and `series-N` theme tokens, plus `marker-N`
when markers are enabled, where `N` is the zero-based series index. Source order
controls drawing order. The resulting ordinary recipe can be compiled with a
normal matching request; the enclosed sample provides two series. A positive
marker radius generates one marker per point; zero disables markers.

```sh
rve styles multi-line-chart examples/multi-line-chart/layout.json --output chart.recipe.json
rve styles compile chart.recipe.json examples/multi-line-chart/request.json --output chart.scene.json
rve preview chart.scene.json --frame 60 --backend cpu --no-cache --output chart.png
```

The helper accepts static explicit domains and coordinates; it does not infer
ranges, label axes, build legends, provide smooth curves, or accept streaming
data. Strokes and markers can extend outside the plot. Numeric and selected CPU
pixel tests do not establish broad GPU parity, full chart grammar, encoded
video quality or human visual review.
