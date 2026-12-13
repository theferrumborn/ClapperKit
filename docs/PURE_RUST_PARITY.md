# Pure-Rust parity plan

The six references below are code-as-video systems. None is a Rust runtime, so
parity means re-implementing their **authoring and production contracts** in
Rust — not embedding or translating their code.

| Capability | Reference behaviour | Rust implementation | Status |
|---|---|---|---|
| Frame-driven code composition | Remotion component + current frame | `Film`/`Layer` + absolute frames | done (first slice) |
| Generator/executor sequencing | Motion Canvas `yield*`, Manim `play`/`wait`, Revideo scenes | `Film::sequence` and `Film::parallel`; actor actions | done (basic) |
| Shapes/text/media | Remotion elements, Manim mobjects, Motion Canvas nodes | native layers: rect, circle, text, SVG, PNG, clip | done at engine level |
| Animation/easing | GSAP/Remotion interpolate/Manim animations | scalar keyframe tracks + linear/cubic/step | done |
| Camera/depth | Motion Canvas camera, Manim moving camera, Remotion 3D | root perspective camera + layer depth | done (first slice) |
| Effects/transitions | HyperFrames 450-item registry, Remotion effects, Motion Canvas effects | `Effect` presets, gradients, light leak, vignette, fade/slide/left-right wipe and masks; full registry open | done (core) |
| Procedural actors | Manim mobjects, Motion Canvas nodes/components | `Actor`: pose, walk, punch, kick, shoot, fall, crouch, jump, hit, sidearm | done (blockout) |
| Audio | Remotion/Revideo `<Audio>`, HyperFrames audio | scene audio tracks, WAV mix, `ipcm`, single-file CLI, WAV RMS envelope/beats | done (PCM + authoring envelope) |
| Captions | HyperFrames captions skill, Remotion captions | word-level caption compiler in `rve-motion` | done |
| Headless render | Node/browser/FFmpeg | native AV1 + fragmented MP4 | done |
| Preview/snapshot | Remotion Studio/Player, Motion Canvas editor, HyperFrames Studio | `rve preview` frames/sheets, no GUI | partial |
| Lint/check loop | HyperFrames `lint`/`check`/`snapshot` | `rve lint`, inspect diagnostics, contact sheet, report, validate | done (scene-level) |
| Storyboard/meta-layer | OpenDesign html-video content graph | `Storyboard` IR, cards + procedural duel shots, CLI compiler, agent skill | done (basic) |
| Agent skills/MCP | HyperFrames 9 skills, Remotion agent skills | `rve-video` skill, `rve compose storyboard`, typed MCP `compile_storyboard` | done (basic) |

## Roadmap

1. **P0 — SDK core (done):** `Film`, `Layer`, `Animation`, `Actor`, current scene output.
2. **P1 — sequencing and composition:** `Film::sequence` (done), nested compositions, parallel cues, reusable components.
3. **P2 — cinematic layer:** camera/depth (done basic), effect/transition presets, richer procedural actors.
4. **P3 — media and delivery:** audio API (done basic), PCM-in-MP4 mux, captions, audio-reactive.
5. **P4 — production loop:** snapshot/contact sheet, lint/check diagnostics, storyboard pipeline.
6. **P5 — surfaces:** CLI/MCP tools, agent skills, then the GUI editor last.

## Constraints

- Runtime: no HTML, CSS, JS, Node, browser, Python or FFmpeg.
- No source code or assets copied from the references.
- Licences: HyperFrames Apache-2.0; Motion Canvas/Revideo/Manim MIT;
  Remotion has a special licence; OpenDesign html-video Apache-2.0.
- The SDK outputs the current scene schema. The frozen agent storyboard
  protocol retains its Scene18 contract.
