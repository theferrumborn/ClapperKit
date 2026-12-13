---
name: rve-math-explainer
description: Create 3Blue1Brown/Manim-style mathematical, geometric and algorithmic explainer videos in RustVideo using native plot curves, latex formulas, vector morphs, and geometry-before-algebra pacing.
---

# Mathematical & Algorithmic Explainers

Use this skill to author crisp, Manim-style mathematical and technical explanation videos entirely in pure-Rust RustVideo—without Python, LaTeX binaries or headless browsers.

## References

- Motion document fields (`plot`, `latex`, `vector`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Vector geometry and morphing: [VECTOR.md](../../docs/VECTOR.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Pedagogical Directing Rules

1. **Geometry before algebra:** Draw the geometric curve, vector or graph first (`kind: "plot"` with `draw_frames`), let it settle for 15–20 frames, and introduce the symbolic formula (`kind: "latex"` or clean headline text) only after the viewer sees the shape.
2. **One visual idea per beat:** Keep backgrounds calm (`--style blueprint`, `ink`, or `noir`) and reserve `accent` strictly for the active term or curve being explained.
3. **Smooth transformations over hard cuts:** Connect consecutive beats by keeping the coordinate axes visible while new curves draw over them or camera zooms toward an interesting region.

## Authoring Workflow

1. **Scaffold from the `math-explainer` template**
   ```sh
   rve motion init lesson/ --template math-explainer --style blueprint
   ```
2. **Author curves with `kind: "plot"`**
   - Pass either a symbolic expression (`"function": "sin(x) + 0.35 * sin(3 * x)"` using `x`, `pi`, `e`, `+ - * / ^`, `sin`, `cos`, `tan`, `exp`, `ln`, `sqrt`, `abs`) or explicit `points: [[x, y], ...]`.
   - Set `"draw_frames": 60` to animate the curve drawing smoothly along its path, and tune `x_range`, `y_range`, `samples`, `axes`, `grid`, and `stroke_width`.
3. **Compile, inspect frames and render**
   ```sh
   rve motion compile lesson/motion.json --output lesson/scene.json
   rve validate lesson/scene.json
   rve preview-sheet lesson/scene.json --range 0..120 --count 4 --columns 4 --output lesson/sheet.png
   rve render lesson/scene.json --quality draft --output lesson/draft.mp4
   ```
   Inspect `lesson/sheet.png` to confirm curve visibility, label spacing and contrast before rendering `--quality final`.
