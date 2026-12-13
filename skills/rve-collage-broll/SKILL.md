---
name: rve-collage-broll
description: Create 5-second vertical 9:16 editorial halftone paper-collage B-roll animations in RustVideo using a 3-gate approval workflow, halftone-dots-v1, paper grain, and 24 fps stop-motion step snaps.
---

# Editorial Halftone Paper-Collage B-Roll (3-Gate Workflow)

Use this skill to turn a short spoken line (~5 seconds) into an editorial **halftone paper-collage B-roll** clip (`9:16`, 24 fps, stop-motion `step` snap-in assembly) rendered natively and deterministically in RustVideo.

## Visual Signature

- **Canvas:** Vertical `9:16` (`720×1280` or `1080×1920`), **24 fps**, 120 frames (~5 s).
- **Surface:** Flat solid paper color field (`--style collage` or `paper`) with subtle `grain` (`amount: 0.05–0.08`, `hold_frames: 2`).
- **Cutouts:** High-contrast monochrome halftone plates using `{"type":"kernel","kernel":"halftone-dots-v1","parameters":[6,35,125,0]}` paired with bold colored cardstock shapes and tight `drop_shadow` (`sigma: 2.0`).
- **Motion:** Pieces snap into place from an empty paper field in discrete stop-motion jumps (`easing: "step"` every 3–4 frames) rather than smooth fades or Ken Burns zooms.

## 3-Gate Approval Workflow

Pause for user confirmation at each gate before doing heavier work:

### Gate 1 — Visual Metaphor (Text Only, Zero Render Cost)
Propose in plain text before writing any scene JSON:
1. The core visual metaphor for the spoken line.
2. The 3–5 paper/halftone cutout pieces (subject, color card accents, optional 2–3 word stamp headline).
3. Background paper tone and exact snap-in assembly order (empty frame 0 → final assembled collage).

Wait for user approval before proceeding to Gate 2.

### Gate 2 — Static Assembled Frame & Contact Sheet
1. Scaffold and author the scene:
   ```sh
   rve motion init broll/ --template collage --style collage
   rve motion compile broll/motion.json --output broll/scene.json
   rve validate broll/scene.json
   ```
2. Render a preview sheet covering frame 0 (empty paper), mid-assembly beats, and the final assembled collage:
   ```sh
   rve preview-sheet broll/scene.json --range 0..120 --count 4 --columns 4 --output broll/sheet.png
   ```
3. Inspect `broll/sheet.png` and present it to the user for composition, contrast and halftone dot size confirmation.

Wait for user approval before proceeding to Gate 3.

### Gate 3 — 24 fps Stop-Motion Assembly Render & QA
1. Render the final vertical clip with fast parallel workers:
   ```sh
   rve render broll/scene.json --no-frame-cache --pipeline --render-workers 4 --encode-workers 4 --tiles 4 --output broll/collage.mp4
   ```
2. Verify QA criteria on the rendered contact sheet / frames:
   - Frame 0 shows the clean paper backdrop before elements snap in.
   - Cutouts snap crisply on `step` beats without blurry slow drifts.
   - Final frame matches the approved Gate 2 static composition cleanly.
