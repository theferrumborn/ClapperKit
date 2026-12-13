---
name: rve-motion-principles
description: Apply Disney's 12 animation principles, reusable brand_file kits, and visual contact-sheet self-check loops to polish any RustVideo motion composition.
---

# Motion Design Principles, Brand Kits & Visual QA

Use this skill alongside any RustVideo production task to elevate timing, weight, brand consistency and visual polish before final export.

## References

- Motion fields (`brand_file`, `theme`, `enter`, `exit`, `keyframes`, `stacks`): [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Translating Classic Animation Principles to RustVideo

| Principle | RustVideo Implementation |
|---|---|
| **Slow In / Slow Out** | Avoid raw `linear` on hero moves; prefer `quint_out`, `cubic_out`, `ease_in_out` or custom `cubic-bezier(0.22,1,0.36,1)`. |
| **Anticipation & Overshoot** | Use `back_out` for snappy UI entrances or `spring(1,180,14)` for elastic settling; precede large slides with a 2–3 frame opposing keyframe. |
| **Follow-Through & Overlapping Action** | Never land every element on the exact same frame—use `stagger_frames: 4..8` or `chains` so accent rules, headlines and subtitles settle in sequence. |
| **Staging & Contrast** | Place one clear focal point per beat using `stacks` with `place: {"x":"center","y":"center"}` and verify text contrast with `rve palette-review`. |
| **Timing & Rhythm** | Match duration to weight: micro-accents `8–12` frames, cards `14–20` frames, camera glides `35–60` frames (at 30 fps). |
| **Secondary Action** | Pair primary text motion with subtle background parallax (`depth`), `line_boil`, or a slow accent bar sweep. |

## Reusable Brand Kit (`brand_file`)

Share one project-relative `brand.json` across multiple videos so colors, typography and motion tokens stay consistent:

```json
{
  "background": "#0a0f1c",
  "theme": {
    "text": "#e8eefc",
    "accent": "#5eead4",
    "muted": "#7c8aa5",
    "durations": { "fast": 10, "base": 16 },
    "easings": { "hero": "quint_out" }
  },
  "font": { "path": "assets/NotoSans-Regular.ttf", "family": "Noto Sans" }
}
```

Reference `"brand_file": "brand.json"` at the root of any `motion.json`; any field declared directly in `motion.json` overrides the brand default.

For post-generation human tweaks (copy edits, nudged coordinates, color/timing overrides) that must survive regenerating `motion.json`, add `"overrides_file": "overrides.json"` or pass `--overrides overrides.json` on `rve motion compile` / `inspect`.

## Visual Self-Check Loop (Required Before Final Render)

1. Compile and check lint diagnostics (`rve motion inspect` / `rve motion compile` — aim for zero warnings, including `broken_nested_visibility`, `caption_split_cut`, and `unused_override`).
2. Validate budgets (`rve validate scene.json`) and run automated QA (`rve qa-check scene.json --deny-issues`).
3. Render a 4-frame contact sheet (`rve preview-sheet scene.json --range 0..90 --count 4 --columns 4 --output sheet.png`) and inspect it visually for clipping, overlap, contrast and focal balance.
4. Fix any visual flaw in `motion.json` (or `overrides.json`), re-render the sheet, and only then run `rve render ... --quality final`.
