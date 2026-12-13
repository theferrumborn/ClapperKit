---
name: rve-animated-shorts
description: Produce vertical 9:16 animated story shorts (55-70 s) in RustVideo by layering 2D ink-outlined rigged characters over painted parallax or native 3D depth-of-field worlds with synced narration, SFX and music.
---

# Vertical Animated Story Shorts

Use this skill to author and render 55–70 second vertical (`1080×1920`, 30 fps) animated story shorts natively in RustVideo—combining expressive 2D ink-outlined characters with painted multi-plane parallax or native 3D depth-of-field backgrounds and synchronized sound.

## References

- Field catalog: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Effects and kernels: [EFFECTS.md](../../docs/EFFECTS.md)
- Character rigs: [RIGS.md](../../docs/RIGS.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Workflow

1. **Scaffold a vertical story short**
   ```sh
   rve motion init short/ --template story-short --style storybook
   ```
   Scale the canvas to `1080×1920` (30 fps) for final delivery, or preview at `540×960` / `--quality draft` first.

2. **Structure the 55–70 s beat sheet**
   - **0–4 s (Hook):** Immediate visual question or tension in the foreground; camera starts moving on frame 0.
   - **4–45 s (3–5 story beats):** Alternate wide painted establishing planes (`depth: 120..260`) with close foreground character beats (`depth: 0` or `-20`). Keep each shot 5–10 s with an audible transition or camera push.
   - **45–65 s (Turn & payoff):** Bring the character rig to its strongest pose/expression and resolve the hook visually before the final caption.

3. **Layer 2D ink characters over painted depth worlds**
   - **Background planes:** Use multi-depth `rect`, `vector`, `brush`, or native 3D scenes with physical thin-lens aperture blur. Add a subtle `vignette-linear-v1` kernel (`[45, 35, 120]`) on the backdrop plane to anchor the frame.
   - **Shot variety with `camera_drift`:** Never lock an entire multi-scene short to one static wide angle. Use `camera_drift` with `focus: [x, y]` and `zoom_from`/`zoom_to` to cut cleanly between wide establishing shots (`1.0`), medium two-shots (`1.25`), and close-up reaction portraits (`1.6–2.0`) without repositioning characters.
   - **Foreground character:** Load or adapt a reusable rigged character via `component_files` (starter kits in [human-three-quarter.json](../../examples/character-kits/human-three-quarter.json) and [cat-tabby.json](../../examples/character-kits/cat-tabby.json)). Use `kind: "circle"` for round eyes/details, `ellipse` + `outline: {"color", "width"}` for clean ink contours, `rig.poses[*].ik_targets` for hand-to-prop contact, and `rig_playback.lip_sync`/`auto_blink` for automatic voice acting.

4. **Sync narration, SFX and music**
   - Declare local WAV tracks in `audio_timeline` (voice track at `gain: 1.0`, SFX hits aligned to beat frames, music bed ducked under speech via `rve audio-fx --duck-by`). Use `transition_mode: "preserve_duration"` on scenes so fades never shift audio sync.
   - Generate word timings with `rve align-words` and render non-overlapping lower-third captions natively via `kind: "captions"` (`source`, `max_words`, `speaker_styles`) in the safe lower third (`y: 1380..1680`).

5. **Pre-render QA checklist & fast render**
   - Check `rve motion compile` diagnostics for `component_clip_overflow` (widen the component bounds if any limb/tail pose clips) and `low_text_contrast`.
   - Verify text and vector budgets with `rve validate short/scene.json --backend gpu`.
   - Inspect `preview-sheet` frames across **every scene**, including extreme rig poses (`reach`, `alarm`, `jump`) and the single busiest frame with the most characters visible simultaneously, checking: (a) zero caption overlap, (b) feet/torsos grounded cleanly behind or on counters/floors, (c) character eyeline matches the active target, and (d) at least two distinct shot scales (wide + close-up).
   ```sh
   rve motion compile short/motion.json --output short/scene.json
   rve validate short/scene.json
   rve preview-sheet short/scene.json --range 0..300 --count 4 --columns 4 --output short/sheet.png
   rve render short/scene.json --quality draft --single-file-pcm --output short/draft.mp4
   ```
   After inspecting the preview sheet and draft timing, render final delivery with `--quality final --single-file-pcm` (keep video duration ≤ 300 s).
