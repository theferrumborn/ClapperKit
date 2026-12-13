---
name: rve-handdrawn-animation
description: Author hand-painted watercolor and boiling-ink 2D cartoon animations in RustVideo using native brush strokes, 12 Hz line_boil, and a 31-emotion acting rig vocabulary.
---

# Hand-Painted Watercolor & Boiling-Ink Animation

For original scenes, default to [procedural drawing and modeling](../rve-procedural-modeling/SKILL.md) in Rust. Keep imported models optional and preserve any supplied references the brief requires.

Use this skill to create organic, hand-painted 2D cartoon scenes in RustVideo—combining native procedural `brush` strokes (watercolor pigment variation and grain), `line_boil` (held 8–12 Hz redraw wobble), and structured character acting poses.

## References

- Motion fields (`brush`, `line_boil`, `rig`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Procedural brush strokes: [BRUSHES.md](../../docs/BRUSHES.md)
- Rigs, poses and expressions: [RIGS.md](../../docs/RIGS.md)

## Visual Building Blocks

1. **Start from the `hand-drawn` template**
   ```sh
   rve motion init cartoon/ --template hand-drawn --style watercolor
   ```
2. **Use native circles, `ellipse`, `vector.outline`, and `sketch` mode for organic ink contours**
   - Prefer `kind: "circle"` for round pupils, catchlights, buttons and dials (zero vector scan-conversion cost).
   - Use `kind: "ellipse"` (`rx`, `ry`) and `outline: {"color": "#261812", "width": 7}` on `vector`/`ellipse` elements instead of duplicating every shape into two manual fill/stroke layers.
   - Set `sketch: true` (or `sketch: {"roughness": 1.6, "bowing": 1.2, "fill_style": "hachure", "seed": 7}`) on `rect`, `circle`, `ellipse`, or inline `vector` elements for deterministic Rough.js-style double-pass wobbly ink outlines and `hachure` / `cross-hatch` / `solid` fills.
   - Add cel-shading shadow ovals/paths (`opacity: 0.35..0.5`) on the shadow side of heads, hair and clothing so characters read with volume rather than flat fills.
3. **Paint fills with `kind: "brush"`**
   - Use wider low-opacity strokes (`width: 28..56`, `opacity: 0.35..0.55`, `pigment_variation: 0.2..0.35`, `grain: {"amount": 0.45, "cell_size": 2.5}`) for soft watercolor washes.
   - Use tighter opaque strokes (`width: 4..10`, `tip.hardness: 0.8..0.95`, `opacity: 0.9..1.0`) for dry-ink brush lines.
4. **Add living ink outlines with `line_boil`**
   - Attach `line_boil` to `vector` or `brush` elements with `drawing_rate_hz: {"numerator": 12, "denominator": 1}` (on twos at 24 fps) or `8/1` (on threes) and subtle `amplitude: [1.5, 1.5]` to `[3.0, 3.0]`.
   - Ensure `point_ids.len()` matches the exact path control-point count (`move` = 1, `line` = 1, `cubic` = 3).
5. **Drive talking, blinking, and arm contact declaratively**
   - Use `rig_playback.lip_sync` (backed by `rve align-words` JSON) and `rig_playback.auto_blink` instead of hand-coding hundreds of mouth/blink keyframes.
   - Use `rig.poses[*].ik_targets` (2-bone analytical IK) when an arm must reach a prop or counter landmark cleanly.
   - Keep a dedicated `gaze` bone under `head` for pupils/catchlights so characters look at each other or at props rather than staring straight ahead.

## 31-Emotion Character Acting Vocabulary

Map character acting beats cleanly onto `rig.poses` (body/head bone rotations & translations) and `rig.expressions` (eye, brow, mouth layer deltas and visibility toggles using `opacity: 0` / `1`):

- **Joy & warmth (6):** `neutral`, `content`, `happy`, `laughing`, `proud`, `relieved`
- **Curiosity & focus (6):** `curious`, `thinking`, `focused`, `scheming`, `eureka`, `amazed`
- **Surprise & fear (5):** `surprised`, `shocked`, `nervous`, `scared`, `panicked`
- **Tension & anger (5):** `skeptical`, `annoyed`, `frustrated`, `angry`, `furious`
- **Sadness & fatigue (5):** `disappointed`, `sad`, `heartbroken`, `embarrassed`, `exhausted`
- **Social beats (4):** `waving`, `pointing`, `shrugging`, `celebrating`

**Pacing rules:**
- Hold an acting pose for at least 12–18 frames so the audience reads the silhouette before transitioning.
- Use `{"type": "step"}` on expression swaps (`opacity` flips between mouth/eye variants) while keeping body `poses` smoothly interpolated with overshoot (`back_out` or 2-frame anticipation).

## Verify & Render

```sh
rve motion compile cartoon/motion.json --output cartoon/scene.json
rve validate cartoon/scene.json
rve preview-sheet cartoon/scene.json --range 0..120 --count 4 --columns 4 --output cartoon/sheet.png
rve render cartoon/scene.json --quality draft --output cartoon/draft.mp4
```
Inspect `cartoon/sheet.png` to verify boil amplitude, brush pigment coverage and character silhouettes before running `--quality final`.
