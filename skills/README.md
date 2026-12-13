# Agent skills for RustVideo

## Select a Rust production workflow

From the repository root, pass the brief as one quoted argument.

```sh
cargo run -q -p rve-compose --example route_skills -- "Sessiz 2D + 3B dizi, karakter ve PBR"
```

Read the returned skill names in order. The local matcher uses English and Turkish words and can miss synonyms, inflections or negation. Check the brief against the table below and add any missing discipline. A silent request excludes sound work. The selector reads no project files and starts no render.

Use Rust for all procedural scene and asset generation, layout calculations, captions, validation and review helpers. Keep editable Scene and Motion documents, linked assets and vector data beside the Rust authoring source. Run the existing Rust CLI directly for supported operations. For custom generators, use the [Compose SDK](../docs/COMPOSE_REFERENCE.md) and its [examples](../tools/compose/examples/visual_checks.rs). Never introduce a Python generator, helper, notebook or subprocess.

Start with the deliverable. The project skills exposed through `.agents/skills` cover writing, directing, shot planning, drawing prompts, character drawing, continuity, motion doctrine, film styles, data/code/architecture explainers, procedural audio, reference video rebuilding, frame-by-frame visual review, and social repurposing. Production and import instructions are also available directly below.

| When you need to… | Open | Try it with |
|---|---|---|
| Draw an original environment, character or object from scratch | [Procedural modeling](rve-procedural-modeling/SKILL.md) | Start with the [2D and 3D Rust generators](../tools/compose/examples/drawn.rs). Imported models are optional. |
| Write a short drama or carry a viewer's choice into the next episode | [Screenwriting](rve-screenwriting/SKILL.md) | [Choice graph](../examples/short-plan/choices.json) and [source shots](../examples/short-plan/choice-plan.json). Use `story-route` to select a branch and `short-plan fountain` to read its script. |
| Write or revise the drawing and acting prompt for one shot | [Shot prompts](rve-shot-prompts/SKILL.md) | Turn approved dialogue and visible assets into a Turkish brief for the artist. |
| Draw or critique a character, hand contact or practical prop | [Character drawing](rve-character-drawing/SKILL.md) | Build the face, contact and setting at the scale of the actual shot. |
| Decide what the camera shows and when it moves | [Storyboard](rve-storyboard/SKILL.md) | [Seven-angle character turn](../examples/lookout-turn/README.md) or [a lake map that retains a landmark during the zoom](../examples/van-lake-map/README.md). |
| Check the same character or prop across a cut | [Character continuity](rve-character-continuity/SKILL.md) | [State ledger](../examples/short-plan/continuity.json). Use `continuity-check --handoff` on the selected plan. |
| Draw and time physical acting | [2D acting](rve-character-continuity/art-direction.md) | [Held drawings and continuous travel](../examples/swallow-flight/README.md), [hand contact](../examples/rig-study/README.md) and [editable mouth poses](../examples/mouth-cues/README.md). |
| Direct the voice, change one take or align captions | [Turkish voice direction](rve-video-production/references/turkish-voice-direction.md) | [Cast and dialogue](../examples/voice-audition/cast-and-turns.json). `speech-request` prepares a provider request. `speech-audition` compares recorded candidates. |
| Edit a reaction, a pause or a sound crossing the picture cut | [Dialogue editing](rve-video-production/references/dialogue-edit.md) | [Archive counter and night clerk](../examples/archive-cut/README.md). Inspect the cue, reaction and cut on their respective clocks. |
| Make key sounds understandable with muted playback | [Audio and captions](rve-video-production/references/audio-captions.md) | [Sound captions for the night clerk](../examples/archive-cut/night-register.tr.srt). |
| Compare two revisions of the same brief | [Editorial comparison](rve-video-production/references/editorial-comparison.md) | [Baseline](../examples/short-plan/review-baseline.json) and [candidate](../examples/short-plan/review-candidate.json). The example observations are illustrative. |
| Choose conventions for drama, horror or historical storytelling | [Genre direction](rve-screenwriting/references/genre-direction.md) | Carry the chosen beat, sound or dated source into the shot plan. |
| Import Lottie, Motion.md, Canvas, storyboard JSON or HyperFrames material | [Imports and storyboard JSON](rve-video/SKILL.md) | Use `rve lottie-import`, `rve motion-md-import`, `rve canvas-compile` or `rve hyperframes-import`, then inspect before export. |
| Author, contrast-check and import HyperFrames HTML/CSS/GSAP scenes | [HyperFrames](rve-hyperframes/SKILL.md) | Check [import coverage](../docs/HYPERFRAMES_IMPORT_COVERAGE.md) and run `rve hyperframes-import`. |
| Produce vertical 9:16 animated story shorts with rigged 2D characters over depth worlds | [Animated shorts](rve-animated-shorts/SKILL.md) | Start with `rve motion init short/ --template story-short --style storybook`. |
| Direct code-rendered mini-films with curated styles and trusted kernels | [Film styles](rve-film-styles/SKILL.md) | List 20 styles via `rve motion templates` and pair with `halftone-dots-v1`, `vignette-linear-v1` or `crt-scanlines-v1`. |
| Build continuous single-camera product launch films without slideshow cuts | [One-take films](rve-onetake-film/SKILL.md) | Start with `--template onetake` and verify continuity with `rve camera-probe`. |
| Create 5 s vertical halftone paper-collage B-roll with a 3-gate approval flow | [Collage B-roll](rve-collage-broll/SKILL.md) | Start with `rve motion init broll/ --template collage --style collage`. |
| Animate hand-painted watercolor and boiling-ink cartoons with 31 acting emotions | [Hand-drawn animation](rve-handdrawn-animation/SKILL.md) | Start with `rve motion init cartoon/ --template hand-drawn --style watercolor`. |
| Build Manim-style mathematical curves, equations and algorithmic explainers | [Math explainer](rve-math-explainer/SKILL.md) | Start with `rve motion init lesson/ --template math-explainer --style blueprint`. |
| Turn metrics and benchmarks into animated bar and line chart videos | [Data visualization](rve-data-viz/SKILL.md) | Start with `rve motion init chart/ --template data-viz --style editorial`. |
| Create syntax-highlighted code walkthroughs and terminal explainers | [Code explainer](rve-code-explainer/SKILL.md) | Start with `rve motion init walkthrough/ --template code-explainer --style ink`. |
| Direct rhythm-locked kinetic typography reels and title sequences | [Kinetic typography](rve-kinetic-type/SKILL.md) | Start with `rve motion init promo/ --template kinetic-type --style signal`. |
| Apply motion design principles, reusable `brand_file` kits and visual QA loops | [Motion principles](rve-motion-principles/SKILL.md) | Share one `brand.json` across scenes and inspect every beat with `rve preview-sheet`. |
| Connect multi-scene cuts with matched momentum vectors and high-contrast curated brand palettes | [Motion doctrine](rve-motion-doctrine/SKILL.md) | Follow the Seam Vector Law, use named `events` / `duration_frames: "auto"`, and verify seams with `rve qa-check`. |
| Direct a film from brief to delivery with `TREATMENT.md`, 3-second hook and anti-bias checks | [Director](rve-director/SKILL.md) | Draft 3 structures in `TREATMENT.md`, deliver `poster.png`, `CREDITS.md` and `REVIEW.md`. |
| Rebuild an authorized reference video or baseline scene and verify SSIM fidelity frame-by-frame | [Reverse video](rve-reverse-video/SKILL.md) | Measure cuts with `rve measure-clip` / `rve inspect-frame` and compare via `rve compare-sheet`. |
| Inspect a video frame-by-frame for overlaps, clipping, cuts and 360 px readability before delivery | [Frame review](rve-frame-review/SKILL.md) | Run `rve qa-check --deny-issues` and `rve preview-sheet --review`, fix all P0 findings and write `REVIEW.md`. |
| Synthesize deterministic pure-Rust procedural SFX hits and frame-synced audio tracks | [Procedural SFX](rve-procedural-sfx/SKILL.md) | Run `rve sfx-synth --preset whoosh --output assets/whoosh.wav` or pass a `--cues` JSON track. |
| Build vertical or horizontal podcast audiograms with real WAV-driven waveform bars | [Podcast audiogram](rve-podcast-audiogram/SKILL.md) | Start with `rve motion init clip/ --template audiogram --style editorial`. |
| Direct system-architecture and data-pipeline explainer videos with arrows and callouts | [Architecture explainer](rve-architecture-explainer/SKILL.md) | Start with `rve motion init arch/ --template architecture --style blueprint`. |
| Turn PR diffs, git commits and CLI commands into animated release-notes videos | [Changelog video](rve-changelog-video/SKILL.md) | Start with `rve motion init release/ --template changelog --style ink` or `--template terminal-demo`. |
| Build comparison matrices, donut breakdowns and CSV-driven benchmark videos | [Comparison video](rve-comparison-video/SKILL.md) | Start with `rve motion init cmp/ --template comparison --style editorial` or bind a CSV `data_file`. |
| Repurpose a master scene across 16:9, 9:16 and 1:1 with deterministic finishing kernels | [Social repurpose](rve-social-repurpose/SKILL.md) | Use `rve recanvas` with `film-grain-v1`, `chromatic-aberration-v1` or `duotone-v1`. |
| Preview, QA-check, render, export NLE/stems or verify an editable scene | [Production](rve-video-production/SKILL.md) | Follow the CLI path (`--backend auto`, `--video-codec auto`, `rve qa-check`, `rve audio-stems`, `rve nle-export`). |

