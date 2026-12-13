---
name: rve-code-explainer
description: Produce developer walkthroughs, code/PR explainers and terminal demos in RustVideo using syntax-highlighted code panels, highlight_lines spotlights, CRT scanlines and continuous camera pans.
---

# Code, Diff & Terminal Explainer Videos

Use this skill to create sharp developer videos—code walkthroughs, PR/diff spotlights, CLI sessions and architecture explainers—rendered natively in pure Rust.

## References

- Motion fields (`code`, `highlight_lines`, `camera`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Effects and CRT scanlines: [EFFECTS.md](../../docs/EFFECTS.md)
- Camera continuity checks: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)

## Authoring Rules

1. **Keep snippets tight (4–12 lines per beat):** Trim boilerplate so every token stays legible at 1080p and mobile widths (`size: 16..24`, `padding: 14..20`).
2. **Spotlight what matters with `highlight_lines`:** Pass 1-based line numbers (`"highlight_lines": [2, 3]`) and optional `highlight_color` on `kind: "code"` to place an accent bar behind the exact lines under discussion.
3. **Choose the right aesthetic:**
   - Modern IDE walkthrough: `--style ink` or `noir` with `language: "rust"` (or `"json"`), `line_numbers: true`.
   - Retro CLI / terminal session: `--style terminal` with a subtle `crt-scanlines-v1` kernel (`[4, 30, 4]`).
4. **Guide the eye smoothly:** When walking down a longer snippet or connecting code to an architecture diagram, glide root `camera` smoothly and verify zero jarring jumps with `rve camera-probe`.

## Workflow

1. **Start from the `code-explainer` template**
   ```sh
   rve motion init walkthrough/ --template code-explainer --style ink
   ```
2. **Edit the code snippet, `highlight_lines`, and beats**
   - Sequence multiple code beats or shift focus lines across scenes with crisp titles above the panel.
3. **Compile, validate, preview and render**
   ```sh
   rve motion compile walkthrough/motion.json --output walkthrough/scene.json
   rve validate walkthrough/scene.json
   rve preview-sheet walkthrough/scene.json --range 0..120 --count 4 --columns 4 --output walkthrough/sheet.png
   rve render walkthrough/scene.json --quality draft --output walkthrough/draft.mp4
   ```
   Check `walkthrough/sheet.png` for glyph sharpness, line highlight alignment and safe margins before rendering `--quality final`.
