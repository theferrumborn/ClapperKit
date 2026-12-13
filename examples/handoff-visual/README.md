# Handoff visual regression inputs

See the dated verification record for
inspection findings and scope. `manifest.json` lists 50 editable scene cases and
322 inspected CPU reference frames. Motion authoring inputs are under `motion/`;
caption/re-canvas inputs and generated template variants are under `presets/`.
Each local font directory includes the original OFL license.

The anchor cases compare four reflected quarter turns and a rotating two-line
title with independently positioned transforms rendered by the previous CLI.
The measured-stack case compares nested, wrapped captions against four frames
with independently measured and manually placed text.

From the repository root, after building the current release CLI:

```sh
dev/check-visual-goldens
```

The command requires existing goldens and compares at tolerance0. It does not
update references, export video or grant human visual-quality approval.
