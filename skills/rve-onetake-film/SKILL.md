---
name: rve-onetake-film
description: Direct continuous single-camera product launch and feature demo films in RustVideo with zero slideshow cuts, spatial world staging, and deterministic verification via rve camera-probe.
---

# Continuous One-Take Product Films

Use this skill to build product launch films and feature demos where a **single continuous camera** moves through one connected spatial world—eliminating disconnected slide-to-slide cuts.

## References

- Motion camera and depth: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Camera projection model: [CAMERAS.md](../../docs/CAMERAS.md)
- CLI command reference: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)

## Directing Principles

1. **One spatial world, not a deck of slides:** Lay out every beat (headline, UI card, metric callout, closing mark) on one shared coordinate canvas (for example `x = 0..2400`) inside a single continuous scene.
2. **Every beat grows out of the previous one:** Travel from beat A to beat B by gliding root `camera.keyframes` (`x`, `y`, `zoom`, subtle `roll_degrees`) with smooth `ease_in_out` or `cubic-bezier` curves, never `step` jumps.
3. **Use depth layers for spatial feel:** Place background geometry at `depth: 120..260`, hero UI/text at `depth: 0`, and foreground accents at `depth: -20..-40` so camera movement creates genuine parallax.
4. **Avoid dead holds:** Keep subtle ambient motion (camera micro-drift, rule reveal, card float or zoom breathing) active during reading holds so no stretch sits completely frozen.

## Workflow

1. **Start from the `onetake` template**
   ```sh
   rve motion init launch/ --template onetake --style ink
   ```
2. **Stage beats spatially and author the camera spline**
   - Place each product beat along a planned trajectory (left-to-right sweep, Z-push zoom into a UI detail, or diagonal pull-back to reveal the full architecture).
   - Keep consecutive camera frame deltas well below `180 px/frame` and zoom step ratios below `1.35x`.
3. **Compile and run the deterministic continuity probe**
   ```sh
   rve motion compile launch/motion.json --output launch/scene.json
   rve validate launch/scene.json
   rve camera-probe launch/scene.json
   ```
   Review the JSON report:
   - `camera_jump` / `camera_zoom_jump`: smooth out abrupt camera keyframes.
   - `hard_cut_turnover`: replace full-screen layer swaps with spatial travel or overlapping entrances.
   - `static_hold`: add subtle camera drift or element motion during long pauses.
   - `empty_frames`: ensure the world stays populated from frame 0 to the final frame.
4. **Inspect motion and render**
   ```sh
   rve preview-sheet launch/scene.json --range 0..150 --count 4 --columns 4 --output launch/sheet.png
   rve render launch/scene.json --quality draft --output launch/draft.mp4
   ```
   Iterate until `rve camera-probe` reports `"passed": true` and `"continuity_score": 100`, then render `--quality final`.
