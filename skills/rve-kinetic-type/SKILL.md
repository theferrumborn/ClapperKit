---
name: rve-kinetic-type
description: Direct rhythm-locked kinetic typography videos in RustVideo using staggered text reveals, spring/back_out physics, spectral audio onset binding and text-paint budget validation.
---

# Kinetic Typography Videos

Use this skill to author punchy, rhythm-locked kinetic typography reels, title sequences and quote clips natively in RustVideo.

## References

- Motion timing, easings and `reveal`: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Text motion budgets: [TEXT_MOTION.md](../../docs/TEXT_MOTION.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Typography Choreography Rules

1. **Contrast scale and weight rhythm:** Alternate huge hero words (`size: 56..120` at 1080p) with small muted counter-lines (`size: 16..24`) and geometric accent rules (`rect` bars with `pivot: "center"`).
2. **Commit to directional choreography:** Pair complementary entrances (`slide_up` + `back_out` for primary words, `slide_right` + `quint_out` for connectors, `scale_in` + `spring` for the punchline word).
3. **Lock to audio beats when sound is present:** Use `rve analyze-spectral-onsets` on the backing WAV to locate exact hit frames and align scene `chains`, `stagger_frames` or `start_frame` windows to those frames.
4. **Stay inside the text-paint budget:** Per-cluster `reveal` (`typewriter`/`fade`) is best for short punchlines (≤ 6 words). For dense paragraphs, fade or slide whole text elements and run `rve validate SCENE --backend gpu` before exporting.

## Workflow

1. **Scaffold from the `kinetic-type` template**
   ```sh
   rve motion init promo/ --template kinetic-type --style signal
   ```
2. **Compose beats, stagger and transitions**
   - Keep each kinetic beat 2–3.5 seconds (`60–105` frames at 30 fps) with `wipe_left`, `zoom` or crisp hard cuts on audio transients.
3. **Compile, validate, preview and render**
   ```sh
   rve motion compile promo/motion.json --output promo/scene.json
   rve validate promo/scene.json
   rve preview-sheet promo/scene.json --range 0..120 --count 4 --columns 4 --output promo/sheet.png
   rve render promo/scene.json --quality draft --output promo/draft.mp4
   ```
   Review `promo/sheet.png` across every transition boundary before rendering `--quality final`.

For spoken lists with a visual example per row, build Compose with the `text-fit` feature. Keep one root `Audio::word` clock. Feed consecutive cue ranges and local illustration layers to [Film::spoken_list](../../docs/COMPOSE_REFERENCE.md). Measure using the actual project font, check the longest line, and compare a frame before, at and after a row change. Leave time for a pause. Use the same data source for the highlighted words and the matching graphic.
