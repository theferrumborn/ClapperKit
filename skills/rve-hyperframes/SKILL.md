---
name: rve-hyperframes
description: Author, contrast-check, import and render HyperFrames HTML/CSS/GSAP compositions natively in RustVideo without a browser or Node runtime.
---

# HyperFrames HTML/CSS/GSAP Workflow in RustVideo

Use this skill when creating or importing HyperFrames-style HTML + CSS + GSAP compositions into RustVideo's pure-Rust deterministic renderer—without headless Chrome, Puppeteer or FFmpeg.

## References

- Exact supported/rejected HTML, CSS and GSAP grammar: [HYPERFRAMES_IMPORT_COVERAGE.md](../../docs/HYPERFRAMES_IMPORT_COVERAGE.md)
- Layout subset details: [HYPERFRAMES_LAYOUT.md](../../docs/HYPERFRAMES_LAYOUT.md)
- CLI commands: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)

## Authoring Rules for Native Import

1. **Root composition element:** One root `div` in `body` with `data-composition-id`, `data-width`, `data-height`, `data-duration`, and an explicit `background-color`.
2. **Supported HTML & timing:**
   - Containers/text: `div`, `section`, `article`, `header`, `footer`, `main`, `aside`, `nav`, `span` (one text node per text element, `white-space: pre`, project-local `@font-face`).
   - Media: project-relative `img` (PNG/SVG), muted `video` (AV1 MP4), and top-level `audio` (WAV with optional `data-volume`, `data-fade-in`, `data-fade-out`).
   - Timing: integer-frame aligned `data-start` and `data-duration` in seconds.
3. **Supported CSS:**
   - Static layout (`position`, `left`, `top`, `width`, `height`, `padding`, `margin`, `display: block|flex|grid`, `border-radius`, `overflow`, `opacity`).
   - Colors: `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(r,g,b)`, `rgba(r,g,b,a)` and `transparent`.
4. **Supported GSAP timeline:**
   - One inline classic `<script>` declaring `const tl = gsap.timeline({ paused: true })` and registering `window.__timelines['<composition-id>'] = tl`.
   - Animate `x`, `y`, `opacity`, `autoAlpha` using `to`, `from`, `fromTo`, `set`, `addLabel`, `add(child, pos)`, `stagger`, `repeat`, `yoyo`, and standard GSAP eases (`power1`–`power4`, `back`, `elastic`, `bounce`, `steps(n)`).

## Preflight, Import & Render

1. **Check readability contrast (WCAG preflight):**
   ```sh
   rve palette-review --foreground '#f5f5f0' --background '#0b0b0f'
   ```
2. **Inspect and import the HyperFrames document into editable Scene35:**
   ```sh
   rve hyperframes-inspect composition/index.html
   rve hyperframes-import composition/index.html composition/scene.json --fps-numerator 30
   ```
3. **Validate, preview and render with fast parallel workers:**
   ```sh
   rve validate composition/scene.json
   rve preview-sheet composition/scene.json --range 0..90 --count 4 --columns 4 --output composition/sheet.png
   rve render composition/scene.json --quality draft --output composition/draft.mp4
   ```
   If the importer rejects an unsupported CSS or GSAP feature (such as `scale`, `rotation`, `clip-path`, or CSS filters), edit the imported Scene35 JSON or switch to `rve motion` where native transforms, effects and trusted kernels are directly supported.
