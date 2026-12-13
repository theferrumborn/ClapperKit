---
name: rve-frame-review
description: Run a rigorous frame-by-frame visual and geometric review before delivering any RustVideo render. Combines automated `rve qa-check` overlap/overflow/craft auditing with 3-sheet `rve preview-sheet --review` visual inspection (`beats`, `cuts`, `phone-360px`), P0/P1/P2 triage, and a fresh-eyes subagent pass.
---

# Frame-by-Frame Visual & Geometric Video Review

You authored the timeline, so you know what is supposed to happen; the viewer sees it once, at full speed, often on a phone. Review is how you see the film as a harsh motion director rather than a proud author.

Run this skill after compiling a scene and before finalizing or delivering any video export (and after any edit that changes layout, copy, effects, or timing).

## References

- CLI commands & flags (`qa-check`, `preview-sheet`, `watch`): [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Motion layout & budgets: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Preview sheets & memory bounds: [PREVIEW_SHEET.md](../../docs/PREVIEW_SHEET.md)

## 1. Measure First, Then Look

Trust measured numbers over first impressions where they disagree (a 4% corner collision or sub-floor text size can look harmless in a small thumbnail).

1. **Automated geometric & pixel QA (`rve qa-check`):**

For an intentional 2D assembly, inspect the exact layer pair at the reported
frames before declaring it with `--allow-overlap LEFT,RIGHT`. Record the reason
and inspect the remaining findings. Layer names must describe the artwork.
For 3D, inspect the reported frames and distinguish bounds-only candidates from
indexed surface contacts. Sampled frames cannot establish continuous clearance.

```sh
rve qa-check project/scene.json --deny-issues
```

   This measures across sampled frames and every scene segment:
   - `content_overlap` — held sibling bounding-box collisions (e.g., `code_diff` colliding with a `pip` inset, overlapping texts, text crossing a card border) → **P0 error**.
   - `canvas_overflow` — foreground element extending beyond the canvas edge across multiple frames → **P0/P1**.
   - `text_below_floor` — text smaller than the readability floor → **P0/P1**.
   - `dead_stretch` / `static_hold` — `>= 3.0 s` with zero pixel change → **P1**.
   - `blank_or_black_frame` / `flat_solid_frame` — empty opening/mid frames → **P0**.
   - `determinism_mismatch` — reversed-order seek pixel mismatch → **P0**.
   - `audio_clipping` / `audio_mostly_silent` — when an audio timeline is present.

2. **Generate the 3-sheet visual review pack (`rve preview-sheet --review`):**

```sh
rve preview-sheet project/scene.json --review --output project/review.png
```

   This single pass writes three sheets (and reuses the rendered beat frames for the phone sheet):
   - **`project/review-beats.png`** — early-settled and climax beat frames from every scene segment.
   - **`project/review-cuts.png`** — cut strips (`-0.2 s | cut | +0.2 s` per row) across every scene boundary.
   - **`project/review-phone.png`** — every beat frame downscaled to **360 px phone width** for mobile legibility inspection.

   Open and visually inspect **all three PNGs** via your image-reading tool. Never skip the phone sheet or cut strip.

3. **Targeted motion inspection when needed:**
   For complex entrances, curved paths, or a stubborn visual bug, inspect dense frames around the problem timestamp:

```sh
rve preview-sheet project/scene.json --range 110..150 --count 8 --columns 4 --output project/debug-strip.png
```

## 2. Brutal Director Inspection Rubric

First, perform the **Stranger Test** on `review-beats.png`: describe each beat frame in one plain sentence as a viewer who has never read `motion.json`. Any element you would have to explain ("that blank blue box is a PiP placeholder", "those dots are halftone") is an automatic **P0**.

Then audit all three sheets against every question below:

| Lens | What it catches | Severity |
|---|---|---|
| **Contact & Overlap** | Any two cards, `pip` insets, diagrams, callouts, or text blocks touching or overlapping by even 1 px; floating callout dots detached from their target; leader lines crossing card text | **P0** |
| **Framing & Clipping** | Elements clipped at canvas edges, tilted 2.5D cards cropped off-screen, headlines hitting card borders, text inside caption/player UI safe zones | **P0** |
| **Empty Placeholders** | Blank `pip` insets, empty `split_screen` panels, or decorative shapes with no purpose or label | **P0** |
| **Separation & Contrast** | Dark-on-dark gradients or noisy kernels (`halftone-dots-v1` on dark fills), low-contrast captions, color×gradient darkening | **P0** |
| **Cut & Motion Continuity** | Inspect `review-cuts.png`: abrupt pops, unfinished reveals at cut boundaries, dead blank frames between scenes, overlapping text from outgoing/incoming scenes | **P1** (or **P0** if broken) |
| **3D & Hybrid Polish** | Flat-shaded water/terrain specular faceting, sky-backdrop top seam against `clear_rgba`, foreground landmark/vehicle silhouette collisions, misaligned 2D sun vs 3D shadow direction | **P1** (or **P0** if clipped/broken) |
| **Phone Readability** | Inspect `review-phone.png` at 360 px: can every headline, chart label, subtitle (`>= 20 px` at 1080p), and code line still be read without squinting? | **P0** / **P1** |

## 3. Triage Format & Fix Loop (Never Score Out of 10)

**Never rate a video out of 10** — a score finds nothing to fix. Instead, record every defect as one concrete line:

```text
[P0] t=4.20s (f=126) · code_diff / pip-inset · bottom-right of diff overlaps PiP inset by 57x145px → shrink code_diff width 780->680 and fill PiP inset with status lines · keep PiP corner and diff content
```

- **P0 (Block):** Unreadable, overlapping, clipped, empty placeholder, broken contrast, or failed `qa-check` error. **Must be zero before final render.**
- **P1 (Weak):** Dead stretch, awkward pacing, weak cut transition, cramped spacing. Fix all high-impact P1s.
- **P2 (Polish):** Minor visual refinements.

### Fresh Pair of Eyes (Sub-Agent Pass)

Authors miss their own layout bugs. When your runtime supports launching a fresh read-only subagent, send it **only** the brief/goal and the three review PNGs (`*-beats.png`, `*-cuts.png`, `*-phone.png`), ask it to return strictly `[P0]`/`[P1]` defect lines in the format above, and apply the fixes in the main thread.

### Fix & Re-Verify Loop

1. Fix all **P0** findings (layout/overlap first, then copy/contrast, then timing/polish) in `motion.json` or non-destructive `overrides.json`.
2. Recompile, re-run `rve qa-check project/scene.json --deny-issues`, and regenerate the review pack (`rve preview-sheet project/scene.json --review --output project/review.png`).
3. Re-inspect every changed frame visually. Stop only when **0 P0 findings** remain and `qa-check` passes cleanly.
4. Only then run final `rve render`.

## 4. Delivery Note (`REVIEW.md`)

For opaque AV1 exports, use the decoded color review
on matching renderer PNGs at a hold, an action and a high-contrast edge.
Inspect the decoded sRGB PNGs and the reported peak-error locations. Keep
raw AVFoundation RGBA dumps unchanged as numerical evidence. Wrapping their
channel codes directly in a normal PNG can make shadows appear darker.
Record the decoder, transfer assumption and any unresolved edge differences.

Write a short `REVIEW.md` beside the project recording:
- What was measured (`rve qa-check` verdict, overlap/overflow counts, determinism, audio metrics if any).
- Which review sheets and frames were visually inspected (`review-beats.png`, `review-cuts.png`, `review-phone.png`, plus decoded MP4 spot-checks if performed).
- Every P0/P1 finding caught and fixed during the review loop.
- Any known limits or warnings intentionally retained (and what was not checked, e.g., audio playback when silent).
