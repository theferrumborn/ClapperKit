# Held Ink: reusable vector drawings

One [Compiler1 definition](../../presets/recipes/held-ink-v1.json) builds two
standalone current-schema projects with the separately versioned
[held-vector geometry overlay](../../docs/STYLE_RECIPES.md#separately-versioned-held-vector-geometry-overlay).
The `harbor` and `storm` packs change text, colors, canvas, seeds, amplitudes
and drawing rate (12 and 8 Hz). Source and vector-mask geometry are independently
modified. Two groups also move continuously over the 300-frame, 30 fps timeline;
therefore the output frames need not hold even when a drawing phase holds.
The vector art was authored for this engine's earlier [workshop](../line-boil-study/README.md),
and Noto Sans is redistributed under [OFL](assets/fonts/OFL.txt). This is a
bounded reusable example, not a complete style or human-reviewed animation.

The original Scene11 documents recompiled byte-for-byte from the shared definition and
their respective request/overlay. The release CLI from source `0ca4b89`
rendered two uncached silent 300-frame AV1 videos on Apple M4 Metal; independent
AVFoundation decoding read all 600 frames, with exact expected PTS and 300/30
container durations. All individual decoded sample durations were unavailable.
Six selected CPU/Metal frame comparisons at 30, 90 and 210 had maximum stored
RGBA channel difference 6. One run reported 9.629 seconds for harbor and 10.411
seconds for storm; this is not a cross-device or kernel-level benchmark.

In separate controls that remove the two group-motion tracks while retaining
the geometry effects, harbor frames 0, 1 and 2 were byte-identical PNGs and
frame 3 differed; storm frames 0–3 were identical and frame 4 differed. This
checks those initial held phases, not arbitrary times or the moving scenes' full
frame identity. Codex inspected a selected GPU frame; **external human review
has not occurred**. Complete encoded/perceptual quality and line-boil style
coverage remain open. Inputs, controls, pinned binaries, hashes, comparison
reports, videos and decoder records are in `artifacts/held-ink-study/` on
the selected work volume.

## Timed reveal and checked recomposition

`wake-timing.json` binds the stroked wake reveal to explicit request events.
The `harbor-timed` and `harbor-retimed` requests retain the same instance and
boil overlay but set the reveal end to frames 80 and 150. The CLI can compile
the first and prepare the second with `styles recompose`, verifying the old
Compiler1 receipt, original timing and boil hashes, Scene11 compiler digest and whole
current-schema scene before publishing a new file. The recomposed and directly compiled
replacement scene bytes matched. A separate comparison also confirmed that the
older untimed scene and its receipt/hash fields were unchanged by this update.

In selected GPU stills, the timing variants had zero changed pixels at frame 0,
326 at frame 50, 243 at frame 120 and zero at frame 160. Four corresponding
CPU/Metal pairs at 50 and 120 had maximum stored RGBA channel difference 6. Two
uncached 300-frame 640×360 AV1 videos independently decoded every frame with
exact expected PTS and 300/30 container durations; individual sample durations
were unavailable. A single Apple M4 Metal run reported 9.606 and 9.920 seconds.
Codex inspected selected frames; **external human review has not occurred**.
These results do not establish perceptual or full style quality. Source commit
`ee28998`, the source-pinned binary, old and replacement scenes/reports,
comparisons, videos, decoder records and hashes are in
`artifacts/held-ink-timing-study/` on the selected work volume.
