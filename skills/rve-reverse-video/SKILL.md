---
name: rve-reverse-video
description: Analyze an authorized reference video or baseline scene, rebuild it as an editable RustVideo motion.json + brand.json project, and verify visual fidelity frame-by-frame with `rve compare-sheet` (SSIM + 4x diff) and `rve qa-check --snapshots`.
---

# Reverse-Engineer & Rebuild a Reference Video in RustVideo

Use this skill when rebuilding an authorized reference video or migrating an existing baseline scene into a clean, editable, brand-parameterized RustVideo project verified frame-by-frame.

## References

- CLI commands (`measure-clip`, `compare-sheet`, `inspect-frame`, `qa-check`): [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Motion authoring reference: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Frame-by-frame visual QA gate: [rve-frame-review](../rve-frame-review/SKILL.md)

## Copyright & Ownership Boundary

Only analyze and rebuild reference videos the user owns or has permission to use. Borrow layout grammar, pacing, and motion timing — never copy third-party logos, trademarked characters, or copyrighted footage without authorization.

## Workflow

### 1. Measure Structure & Cuts

For a reference AV1/MP4 clip (on builds with `--features clip-decode`), extract shot cuts and dominant palette first with `rve measure-clip reference/input.mp4`.

For an existing RustVideo scene JSON being refactored or restyled, inspect its exact frame geometry without rendering pixels:

```sh
rve inspect-frame baseline/scene.json --frame 0
rve preview-sheet baseline/scene.json --review --output baseline/review.png
```

### 2. Extract Brand Kit & Rebuild Editable `motion.json`

1. Separate colors, typography, and motion timing tokens into `brand.json` so the rebuilt project can be re-skinned in one edit.
2. Structure scenes with named `events` (`{"hook": 0, "reveal": "1.5s"}`) matching the measured shot cuts and beat timings.
3. Prefer native RustVideo visual blocks (`diagram`, `bar_chart`, `donut_chart`, `code_diff`, `terminal`, `callout`, `split_screen`, `pip`, `sketch`) over flat baked images so every label and color remains editable.

### 3. Quantitative & Visual Side-by-Side Comparison (`rve compare-sheet`)

Compare your rebuilt candidate scene against the baseline scene across matched timestamps to measure 8x8 tile luminance SSIM, channel MAE, and inspect the 3-column `[Reference | Candidate | 4x Diff]` sheet:

```sh
rve compare-sheet baseline/scene.json candidate/scene.json --samples 6 --output candidate/compare.png
```

Open `candidate/compare.png` via your image viewer and inspect the `worst` diverging timestamp reported in the JSON output:
- Red/amber hotspots in the 3rd column pinpoint exact coordinate shifts, font-size mismatches, or timing offsets.
- Iterate with `rve watch candidate/motion.json --time 2.5 --output candidate/live.png` until layout and timing match cleanly.

### 4. Final QA Gate

Run the full automated + visual review gate before rendering the final deliverable:

```sh
rve qa-check candidate/scene.json --snapshots candidate/qa-snaps --deny-issues
rve preview-sheet candidate/scene.json --review --output candidate/review.png
```
