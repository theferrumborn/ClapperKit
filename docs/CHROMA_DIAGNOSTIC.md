# Inspecting 4:2:0 chroma variation

Render one scene frame and report areas where neighboring colors vary in
chroma before encoding:

```sh
rve analyze-chroma my-project/scene.json --frame 180
rve analyze-chroma my-project/scene.json --frame 180 --threshold-chroma-codes 16 --backend cpu
```

The command renders current scene pixels without a frame cache. It flattens
straight-alpha sRGB over black in linear light, applies the Rec.709 transfer,
and computes f64 Cb/Cr values in limited-range chroma-code units. Each aligned
2×2 cell reports its largest deviation from its own mean; adjacent horizontal
and vertical cell-mean differences are counted separately. Up to twelve cells
and twelve adjacent edges above the chosen threshold are reported, with pixel
coordinates. An edge's `x,y` identifies the top-left pixel of the current cell;
`neighbor` is `left` or `above`. Coordinates are ordered deterministically on
ties. The default threshold of eight is an exploratory filter, not a pass/fail
or visual quality standard.

This describes scene pixels; it does **not** encode or decode a video, model
quantization, chroma sample reconstruction, codec settings, color metadata,
temporal behavior, player scaling or display. It does not predict visible
defects or prove output quality. Inspect decoded output and obtain human review
separately. A neutral brightness edge may have no chroma signal but can still
have other artifacts. Only one selected frame is analyzed per invocation.

Nonzero even dimensions, at most 16,384 pixels per dimension and 16,777,216
pixels overall are required. Scan memory is proportional to frame width plus
the renderer frame; the JSON result is bounded. Cancellation is checked during
the scan, but project opening happens before the signal handler is installed
and an individual rendering call is not preempted. See the
selected evidence.
