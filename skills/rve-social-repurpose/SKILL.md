---
name: rve-social-repurpose
description: Repurpose a master RustVideo scene across 16:9 YouTube, 9:16 Shorts/Reels and 1:1 square formats using rve platform-presets, rve recanvas, caption safe-areas, and cinematic finishing kernels (film-grain-v1, chromatic-aberration-v1, duotone-v1).
---

# Multi-Platform Social Repurposing & Finishing

Use this skill to adapt a validated master scene into multiple social delivery aspect ratios without duplicating authoring work, while checking safe areas and adding deterministic finishing looks.

## References

- Delivery presets and `rve recanvas`: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Built-in trusted finishing kernels (`film-grain-v1`, `chromatic-aberration-v1`, `duotone-v1`, `vignette-linear-v1`): [EFFECTS.md](../../docs/EFFECTS.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Repurposing Rules

1. **Discover canonical platform dimensions first:** Run `rve platform-presets` instead of guessing resolution or safe-area numbers.
2. **Use `rve recanvas` for clean aspect adaptation:** Publish sibling scenes for 9:16 vertical or 1:1 square deliveries using `--preset NAME` (or explicit `--width`/`--height`), keeping the default letterboxed `contain` mode for text-dense explainers or passing `--cover` for full-bleed visuals.
3. **Finish deterministically:** Apply lightweight trusted kernels (`film-grain-v1`, `duotone-v1`, `chromatic-aberration-v1`, `vignette-linear-v1`, or 2.5D warps `page-curl-v1` / `wave-warp-v1` / `perspective-tilt-v1`) consistently across variants; all run identically on CPU and GPU.
4. **Deliver in the right container & verify QA:** Use default `--video-codec auto` (hardware H.264 + AAC on supported hosts, AV1 fallback) for social feeds, `prores4444` or `webm-alpha` for transparent overlays, `gif` for short loops, `rve audio-stems` for DAW mixes, and `rve nle-export` (`.otio` / `.fcpxml`) for NLE handoff. Gate every cut with `rve qa-check --deny-issues`.

## Workflow

1. **List platform presets and re-canvas a master scene**
   ```sh
   rve platform-presets
   rve recanvas master/scene.json --width 1080 --height 1920 --output master/scene-9x16.json
   ```
2. **Validate and visually inspect the adapted aspect ratio**
   ```sh
   rve validate master/scene-9x16.json
   rve preview-sheet master/scene-9x16.json --range 0..90 --count 4 --columns 4 --output master/sheet-9x16.png
   ```
3. **Render the social cut & generate YouTube packaging metadata**
   ```sh
   rve render master/scene-9x16.json --quality draft --output master/short-9x16.mp4
   rve yt-package --motion master/motion.json --title "Your Title" --thumbnail "Short Angle"
   ```
   Inspect `master/sheet-9x16.png` to confirm headlines and captions sit cleanly inside the mobile safe zone, and verify that YouTube chapters (`0:00`, >= 3 chapters, each >= 10s) and title + thumbnail pairing pass without duplication before final delivery. When working from a spoken transcript, pass `--srt transcript.srt` to `rve yt-package` to flag dead-air gaps and filler cues as an edit decision list (EDL).
