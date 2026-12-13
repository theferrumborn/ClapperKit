---
name: rve-film-styles
description: Direct code-rendered mini-films in RustVideo using curated film styles, deterministic trusted kernels (halftone, vignette, CRT scanlines, tape tracking), and frame-exact cue sheets.
---

# Code-Rendered Film Styles

Use this skill to direct short films with a cohesive, reproducible visual aesthetic rendered entirely in code by RustVideo—without cloud video generators.

## References

- Motion fields and templates: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Effects and trusted kernels: [EFFECTS.md](../../docs/EFFECTS.md)
- Cue sheets: [CUE_SHEETS.md](../../docs/CUE_SHEETS.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Curated Style Palette (`rve motion init --style NAME`)

Pick one visual direction before writing scenes so background, text, accent and muted tokens stay disciplined:

| Aesthetic family | Built-in `--style` names | Recommended native effects & kernels |
|---|---|---|
| Editorial & print | `paper`, `editorial`, `collage`, `risograph`, `bauhaus` | `halftone-dots-v1`, subtle `grain` (`hold_frames: 2`), `drop_shadow` |
| Documentary & cinema | `documentary`, `cinema-warm`, `archival`, `noir`, `storybook` | `vignette-linear-v1`, `grain`, slow root `camera` push |
| Technical & retro screen | `terminal`, `blueprint`, `neon-grid`, `isometric`, `signal` | `crt-scanlines-v1`, `rgb-split-linear-v1`, `tape-tracking-v1`, `bloom` |
| Organic & hand-crafted | `watercolor`, `clay`, `moss`, `ember`, `ink` | `brush` strokes with `grain`, `line_boil` (12 Hz), soft `drop_shadow` |

## Stateless Directing Workflow

1. **Choose a style and template**
   ```sh
   rve motion templates
   rve motion init film/ --template title --style documentary
   ```
2. **Lock timing with a shared cue sheet (optional for multi-beat films)**
   - Initialize and shift named frame beats with `rve cue-init` / `rve cue-shift` so visual changes, captions and audio hits share one deterministic frame clock.
3. **Apply restrained style-defining kernels**
   - **Halftone print:** `{"type":"kernel","kernel":"halftone-dots-v1","parameters":[6,35,120,0]}`
   - **Cinematic lens framing:** `{"type":"kernel","kernel":"vignette-linear-v1","parameters":[55,35,120]}`
   - **Retro terminal / monitor:** `{"type":"kernel","kernel":"crt-scanlines-v1","parameters":[4,45,8]}`
   - **2.5D spatial warps (CPU + GPU parity):** `page-curl-v1`, `wave-warp-v1`, and `perspective-tilt-v1` (parameters documented in [EFFECTS.md](../../docs/EFFECTS.md)).
   - Keep heavy Gaussian blurs (`blur`, `glow`, `drop_shadow`) to small radii and hero layers to stay well inside the per-frame filter budget documented in [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md).
4. **Verify contrast and frames before full export**
   - Check foreground/background readability with `rve palette-review`.
   - Compile, validate and inspect contact sheets across every beat with `rve preview-sheet`.
   - Export quickly with `rve render film/scene.json --quality draft --output film/draft.mp4`, then `--quality final` once approved.
