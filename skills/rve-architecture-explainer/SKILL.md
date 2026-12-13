---
name: rve-architecture-explainer
description: Direct system-design, microservice and data-pipeline explainer videos in RustVideo using native diagram nodes and arrows, pointed callout annotations, and continuous camera travel.
---

# System Architecture & Data-Flow Explainers

Use this skill to build clean technical architecture and pipeline walkthrough videos (ByteByteGo / systems-engineering style) using native `diagram` and `callout` blocks.

## References

- Motion `diagram`, `callout` and `camera` fields: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Camera continuity verification: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Directing Rules

1. **Reveal topology before traffic:** Stagger `diagram` nodes (`stagger_frames: 5..8`) so the viewer maps the components first, then draw directed edges (`draw_frames: 16..24`) sequentially in data-flow order.
2. **Anchor insights with `callout`:** Highlight one bottleneck, SLA, or optimization per beat using `kind: "callout"` with `target: [x, y]` pointing directly to the relevant node or edge.
3. **Calm technical palettes:** Prefer `--style blueprint`, `ink`, `noir`, or `terminal` so accent arrows pop cleanly against quiet cards.

## Workflow

1. **Scaffold from the `architecture` template**
   ```sh
   rve motion init arch/ --template architecture --style blueprint
   ```
2. **Author nodes, edges, Mermaid diagrams and callouts**
   Define explicit `nodes` (`id`, `label`, `sublabel`, `x`, `y`, `width`, `height`) and `edges` (`from`, `to`, `label`, optional `start_frame` and `draw_frames`) inside `kind: "diagram"`, OR supply inline `mermaid` / project-relative `mermaid_file` (`.mmd` `flowchart`, `graph`, or `sequenceDiagram`) for automatic topological layout. Add `focus_steps` (`[{"frame": 22, "target": "node_id"}]`) spotlights and place a `kind: "callout"` pointing to the key stage.
3. **Compile, check camera continuity and inspect preview sheet**
   ```sh
   rve motion compile arch/motion.json --output arch/scene.json
   rve validate arch/scene.json
   rve camera-probe arch/scene.json
   rve preview-sheet arch/scene.json --range 0..120 --count 4 --columns 4 --output arch/sheet.png
   rve render arch/scene.json --quality draft --output arch/arch.mp4
   ```
