---
name: rve-motion-doctrine
description: Apply the Seam Vector Law, continuous momentum cuts (cut-the-curve), stillness-before-climax, and curated high-contrast brand palettes so multi-scene RustVideo films feel like one continuous camera instead of a slideshow deck.
---

# Motion Doctrine, Seam Continuity & Curated Brand Palettes

Load this skill before authoring multi-scene animations in RustVideo. It prevents the two most common AI video tells: disconnected slideshow cuts where momentum dies at every boundary, and dark-on-dark or generic default styling.

## References

- Motion fields (`events`, `duration_frames: "auto"`, `transition`, `camera_drift`, `brand_file`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Frame-by-frame visual & geometric gate: [rve-frame-review](../rve-frame-review/SKILL.md)

## 1. The Seam Vector Law

How Scene A exits determines how Scene B enters:

1. **Axis Lock:** An `x` exit must be answered by an `x` entry; a `y` exit by `y`; a zoom (`scale`/`camera_drift`) exit by zoom. Never switch axes across a hard cut.
2. **Direction Continuity (No Mirroring):** Pick ONE dominant film current (default: left-to-right or upward push) and reuse it across ordinary seams. Reserve opposite directions for deliberate reversals or contrasts. On zoom seams, never follow a shrinking exit with a growing entrance.
3. **Matched Velocity:** Pair accelerating exits (`cubic_in` / `quint_in`) with decelerating entrances (`cubic_out` / `quint_out`) over similar distances and durations (`10–14` frames at 30 fps) so the cut lands mid-motion on both sides.
4. **No Idle Wobble:** Motion must *perform* (introduce, shift focus, connect cause and effect), never aimlessly breathe or float in place. Use deliberate stillness right before a climax beat so the payoff hits harder.
5. **No Blank Flash Dips:** Prefer `transition_mode: "preserve_duration"` or matched slide/wipe transitions over fading through empty black. Verify every cut seam with `rve qa-check` (`seam_blank_dip`) and `rve preview-sheet --review` (`*-cuts.png`).

## 2. Named Time Events & Auto Duration

Use Motion-Canvas-style named `events` instead of fragile hardcoded frame numbers, and set `duration_frames: "auto"` when a scene should fit its choreography or audio automatically:

```json
{
  "id": "reveal-scene",
  "duration_frames": "auto",
  "auto_duration_tail_frames": 18,
  "events": {
    "hook": 0,
    "reveal": "1.2s",
    "payoff": "2.8s"
  },
  "elements": [
    {
      "id": "headline",
      "kind": "text",
      "text": "One Continuous Camera",
      "x": 96,
      "y": 140,
      "size": 64,
      "start_frame": "@hook",
      "enter": { "kind": "slide_up", "delay_frames": "@reveal-0.2s", "duration_frames": 14, "easing": "quint_out" }
    }
  ]
}
```

## 3. Curated High-Contrast Palettes (Ready for `brand.json`)

Never improvise low-contrast dark-on-dark cards or apply `halftone-dots-v1` on near-black fills. Always set `"color": "#ffffff"` on any `rect` that carries a `gradient` (because `color` multiplies `gradient` stops).

| Palette | `background` | `text` | `accent` | `muted` | Best for |
|---|---|---|---|---|---|
| **Dark Premium** | `#070c18` | `#f8fafc` | `#38bdf8` | `#94a3b8` | Developer launches, architecture, benchmarks |
| **Warm Editorial** | `#f6f1e7` | `#1f1a17` | `#d94e28` | `#6e6259` | Sketch craft, essays, collage, explainer stories |
| **Clean Corporate** | `#f8fafc` | `#0f172a` | `#2563eb` | `#475569` | Product demos, tables, executive decks |
| **Neon Signal** | `#09090b` | `#fafafa` | `#22d3ee` | `#a1a1aa` | Kinetic typography, changelog reels, dark UI |
| **Nature Earth** | `#141b16` | `#ecfdf5` | `#34d399` | `#86efac` | Climate, finance, calm data stories |
| **Monochrome Ink** | `#111111` | `#f5f5f5` | `#f59e0b` | `#a3a3a3` | Film noir, editorial quotes, stark comparisons |

## 4. Verify Before Export

```sh
rve inspect-frame project/scene.json --frame 60
rve qa-check project/scene.json --snapshots project/qa-snaps --deny-issues
rve preview-sheet project/scene.json --review --output project/review.png
```
