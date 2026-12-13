---
name: rve-director
description: Direct a RustVideo film from brief to delivery using a TREATMENT.md pre-production pass (3 candidate structures, 3-second hook, 1 native signature move), anti-bias design checks, poster/credits delivery artifacts, and a single disciplined fix round.
---

# Directing a RustVideo Film (`TREATMENT.md` → Delivery)

You are the director, not a tech demo. Good-looking frames are only the starting point; a film is judged by clarity, rhythm, camera grammar, staging, and emotional arc.

## References

- Continuous motion & curated palettes: [rve-motion-doctrine](../rve-motion-doctrine/SKILL.md)
- Mandatory frame-by-frame visual QA gate: [rve-frame-review](../rve-frame-review/SKILL.md)
- CLI commands & verification: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)

## 1. Pre-Production: Write `TREATMENT.md` First

Before authoring `motion.json`, write a concise `TREATMENT.md` in the project directory:

1. **Three Candidate Structures:** Sketch 3 distinct ways to tell the story (e.g., *single unbroken journey*, *before/after contrast*, *escalation → reveal*), then pick the least clichéd one and explain why.
2. **One Subject, One Goal, One Turn:** Define the 1-sentence logline (`setup → turn → echo ending`).
3. **3-Second Hook & Voice Check:** Never open with a slow empty logo fade or throat-clearing preamble ("Hey guys, in this video..."). Frame 0 must already have visual presence (`first_frame_empty` fails thumbnail review), and the viewer must grasp the premise within 3 seconds. If the project includes a `voice.md` channel-tone sheet, match its cadence, vocabulary, and banned phrases. Score the opening line and lint the title + poster/thumbnail text as one complementary pairing (avoiding word duplication and mobile truncation):

```sh
rve yt-package --hook "Your opening 3-second line here" --title "Video Title" --thumbnail "2-4 Word Angle"
```
4. **One Native Signature Move:** Design one memorable moment unique to vector/code video (a diagram node expanding into a terminal, a 3D tilted hero card, a page curl revealing the payoff) and place it at the climax.
5. **Cut Everything That Needs Explaining:** If a decorative shape, empty PiP box, or extra label does not carry information at phone size, delete it.

## 2. Anti-Bias Check (Avoid Generic Slide Decks)

Check that your treatment matches the actual request instead of defaulting to one house template:
- **Minimal silent brand film:** Allow deliberate calm holds and generous negative space; do not cram boxes onto every frame.
- **Software/CLI walkthrough:** Real readable UI and code typography take priority over flashy effects.
- **Pure typography / voice-driven short:** Drop unnecessary cards and borders; let type scale, pacing, and contrast carry the screen.
- **Data story:** Keep scales truthful and axes fixed; never clip labels or distort bar proportions.
- **Targeted single-cut revision:** When asked to fix one timestamp or shot, edit only that element (preferring `overrides.json` + `rve watch`) without redoing unrelated scenes.

## 3. Single Disciplined Fix Round & Delivery Bundle

1. Inspect frame geometry and automated QA before final render:

```sh
rve qa-check project/scene.json --snapshots project/qa-snaps --deny-issues
rve preview-sheet project/scene.json --review --output project/review.png
```

2. Fix every P0 finding from `rve-frame-review` in one clean pass, re-verify until `qa-check` passes with 0 P0 findings, and render the final video + poster frame:

```sh
rve preview project/scene.json --frame 45 --output project/poster.png
rve render project/scene.json --output project/final.mp4
```

3. Keep the project folder self-contained for reproducibility:
   - `TREATMENT.md` (creative structure and shot plan)
   - `motion.json`, `brand.json`, optional `overrides.json`, compiled `scene.json`
   - `REVIEW.md` (measured QA results + visually verified review pack notes)
   - `CREDITS.md` (third-party fonts, footage, or audio assets with their licenses)
   - `poster.png` and final rendered video
