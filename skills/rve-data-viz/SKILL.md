---
name: rve-data-viz
description: Build animated data visualization videos, bar charts, line charts and numeric counters in RustVideo using native bar_chart, plot, count and WCAG contrast checks.
---

# Animated Data Visualization Videos

Use this skill to turn benchmarks, metrics, survey numbers or time-series data into clear, animated pure-Rust videos.

## References

- Motion fields (`bar_chart`, `plot`, `count`, `brand_file`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Declarative chart recipes: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Visual Clarity Rules

1. **Lead with the takeaway, not the table name:** Put the key insight in the headline (`"7.3x Faster Export Pipeline"`) and the unit/scope in the muted kicker (`"BENCHMARK THROUGHPUT (FPS)"`).
2. **Highlight the winner:** Color baseline or comparison bars with `"muted"` and reserve `"accent"` strictly for the focal series or winning metric.
3. **Keep bar count readable:** Use 3–6 bars per beat (`bar_chart` accepts up to 16) with staggered entrances (`stagger_frames: 6–10`, `duration_frames: 18–24`, `easing: "cubic_out"`).
4. **Verify readability before rendering:** Check foreground/background swatches with `rve palette-review`.

## Workflow

1. **Start from the `data-viz` template**
   ```sh
   rve motion init chart/ --template data-viz --style editorial
   ```
2. **Customize `kind: "bar_chart"` (or pair with `count` and `plot`)**
   - Provide `bars: [{"label": "...", "value": 42, "color": "accent"}]`, optional `max_value`, `prefix`, `suffix`, `stagger_frames`, `duration_frames`, `easing` and `label_size`.
   - For multi-series time-series data, combine multiple `kind: "plot"` elements with shared `x_range` / `y_range`, or use `rve styles line-chart` / `rve styles multi-line-chart`.
3. **Preflight, preview and export**
   ```sh
   rve motion compile chart/motion.json --output chart/scene.json
   rve validate chart/scene.json
   rve preview-sheet chart/scene.json --range 0..120 --count 4 --columns 4 --output chart/sheet.png
   rve render chart/scene.json --quality draft --output chart/draft.mp4
   ```
   Inspect `chart/sheet.png` to verify zero label truncation and smooth stagger timing, then render `--quality final`.
