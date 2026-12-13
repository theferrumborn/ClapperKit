---
name: rve-video
description: Author storyboard JSON, import Canvas JSON or supported HyperFrames HTML, and inspect the resulting RustVideo scene.
---

# Storyboard JSON and imported scenes

For original scenes, default to [procedural drawing and modeling](../rve-procedural-modeling/SKILL.md) in Rust. Keep imported models optional and preserve any supplied references the brief requires.

Follow the [Rust production workflow](../rve-video-production/SKILL.md). Generate custom scene, asset and verification logic in Rust. Keep declarative source documents editable.

RVE is a native Rust renderer, not a web renderer. A video is ordinary Rust code
or deterministic JSON; every frame is a function of frame time. Limited HTML
and GSAP can be statically imported; there is no browser or JS runtime.



Check current build/test evidence for the five-framework additions. Inspect the
checkout and [scope](../../docs/FIVE_FRAMEWORK_SCOPE.md) before using them; do
not claim full HyperFrames, Canvas or browser equivalence.

## Loop

1. **Plan** the shot list as a storyboard JSON or a Rust `Film`.
2. **Preflight** the shot list: `rve compose inspect board.json` (read its
   diagnostics before compiling).
3. **Compile** to the engine's current scene format:
   - `rve compose storyboard board.json --output scene.json`
   - add `--sheet contact-sheet.png` for one midpoint frame per shot
   - or a Rust binary using the `rve-compose` crate.
4. **Validate** the scene and local assets: `rve validate scene.json`.
   Run `rve lint scene.json` for authoring diagnostics; `--deny-warnings`
   makes warnings fail.
5. **Look** before rendering: `rve preview scene.json --frame N --output frame.png`;
   take several frames across every shot, not just frame 0.

6. **Render** only after the frames are acceptable:
   `rve render scene.json --backend auto --video-codec h264-hw --output video.mp4`.
7. **Verify** frame count, dimensions and PTS with `rve-verify-media video.mp4 --codec h264`.
   Check AAC separately for scenes with audio.
8. **Report** the technical gate:
   `rve compose report --storyboard board.json --scene scene.json --video video.mp4 --output acceptance.json`.
   Keep `human_review: pending` until a person has actually watched the result.

For caption styling, subtitle QC or silence-based editing, follow the [native dialogue CLI](../../docs/DIALOGUE_EDITING.md). Use the source scene and final voice take together when creating a synchronized cut.

## Storyboard JSON

Use `rve_compose::storyboard::Storyboard`. Shots are `title`, `statement`,
`end`, or `duel` (procedural actors with absolute-frame actions). See
`tools/compose/examples/duel.example.json` and `storyboard.example.json`.

Actor actions: `walk_to`, `punch`, `kick`, `shoot`, `fall`, `crouch`, `jump`,
`hit`; `armed: true` adds a sidearm. Times are absolute frames inside the shot. The compiler prefixes actor ids per shot, so multiple
duel shots can be sequenced safely.

## Imported authoring

- Use `rve lottie-import input.json scene.json --dry-run` to inspect a Lottie
  animation (compositions, precomps, solids, shapes, trim-path reveals, masks,
  keyframed transforms) before writing an editable native scene.
- Use `rve motion-md-import recipe.md motion.json --dry-run` to parse an
  OpenMotion `Motion.md` recipe (or pass `--from-clip-report` with `rve measure-clip`
  JSON) into an editable `rve motion` document.
- Use `rve nle-export scene.json timeline.otio --format otio` (or `--format fcpxml`)
  to hand off validated multi-track scenes, audio tracks and word-cue markers to
  external NLEs.
- Use `rve hyperframes-inspect input.html` and `rve hyperframes-timeline
  input.html --fps-numerator 30` to inspect supported declarations. `rve
  hyperframes-import input.html scene.json --dry-run` returns the proposed
  native scene; remove `--dry-run` to write a new file. Supply `--font-path`
  and `--font-family` together for supported text. Video input requires the
  optional `clip-decode` feature and the documented restricted format.
- Use `rve canvas-compile canvas.json scene.json --dry-run` to inspect a
  version-1 Canvas command document before publishing. It compiles a limited
  declarative subset, not JavaScript. Asset-bearing outputs must stay beside
  the input document.
- PNG `draw_image_region` compiles to Scene28 source rectangles. Follow the
  source-region guide for explicit migration,
  editable layer/mask coordinates and CPU/GPU numeric limits. Generic GPU
  nearest, SVG source regions, strict pixel-canvas crops, text and general
  compositing remain unsupported or unverified; do not infer browser parity.
- `rve interpolate`, `rve spring-sample` and `rve spring-settle` expose native
  numeric animation helpers; they do not execute Remotion components.

## Rules

- Do not execute imported JS or add a browser dependency.
- Never generate imagery with an image-generation model; use the engine and
  any user-provided assets.
- New video exports must be no longer than 300 seconds unless the user
  explicitly authorizes a longer output.
- Prefer short shots, explicit frame windows and a readable caption.
- Do not claim a render is good because validation passed; inspect frames.
- Consult the current CLI and audio documentation for supported muxing paths.
- Use the SSD workspace for temp/build output.
