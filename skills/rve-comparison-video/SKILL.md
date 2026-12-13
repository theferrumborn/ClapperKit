---
name: rve-comparison-video
description: Create side-by-side comparison, benchmark matrix and breakdown videos in RustVideo using native table, donut_chart, bar_chart, CSV/JSON data_file binding, and deterministic particle backdrops.
---

# Comparison, Benchmark & Breakdown Videos

Use this skill to build "A vs B", feature matrix, market-share, and benchmark ranking videos driven by inline arrays or project-relative CSV/JSON `data_file` datasets.

## References

- Motion `table`, `donut_chart`, `bar_chart`, `particles`, `split_screen`, `pip`, and `data_file`: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Design Rules

1. **Externalize repeatable datasets:** Put tabular benchmarks in a project-relative CSV or JSON file and load it via `"data_file": "data/benchmarks.csv"` on `table`, `bar_chart`, `donut_chart`, or `plot` so numbers stay auditable.
2. **Spotlight the winner:** Use `highlight_rows: [3]` on `kind: "table"` and reserve `accent` color for the winning bar or slice while keeping baseline rows `muted`.
3. **Keep particles subtle:** Pair data layouts with low-opacity `bokeh` particles (`count: 8..14`) for depth without competing with numbers; reserve `confetti` or `sparks` for celebration resolves.
4. **Use `split_screen` and `pip` for side-by-side visual comparisons:** Arrange 2–9 panels (`rect`, `image`, `svg`, `video_clip`, or `component`) with `kind: "split_screen"` (`direction: "horizontal"|"vertical"|"grid"`, weighted `ratio`, corner `label` pills) or overlay a speaker/camera inset over a full-frame demo with `kind: "pip"`.

## Workflow

1. **Scaffold from the `comparison` template**
   ```sh
   rve motion init cmp/ --template comparison --style editorial
   ```
2. **Bind CSV/JSON data or customize `table` and `donut_chart`**
   Edit `cmp/motion.json` to adjust `headers`, `rows`, `highlight_rows`, `slices`, `inner_radius` (`0.0` for pie, `0.55` for donut), or point them to a local `data_file`.
3. **Compile, visually verify and render**
   ```sh
   rve motion compile cmp/motion.json --output cmp/scene.json
   rve validate cmp/scene.json
   rve preview-sheet cmp/scene.json --range 0..120 --count 4 --columns 4 --output cmp/sheet.png
   rve render cmp/scene.json --quality draft --output cmp/comparison.mp4
   ```
