---
name: rve-changelog-video
description: Turn git commits, pull request diffs and release notes into animated changelog videos in RustVideo using native code_diff panels, live terminal demos, kinetic headlines and procedural keystroke SFX.
---

# Changelog & Release-Notes Videos

Use this skill to convert a PR diff, commit range, or `CHANGELOG.md` release into a punchy developer announcement video using native `code_diff` and `terminal` blocks.

## References

- Motion `code_diff`, `terminal` and `code` fields: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Procedural SFX synthesis (`rve sfx-synth`): [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Story Arc (3 Beats)

1. **Beat 1 — Headline hook (`kinetic-type`):** Announce the release tag and headline metric in 2–3 seconds.
2. **Beat 2 — The diff (`code_diff`):** Show the 4–8 lines that changed, with `-` red removals and `+` green additions revealing cleanly line by line.
3. **Beat 3 — Live CLI proof (`terminal`):** Show the new command running with typewriter input (`type_frames`) and staggered green verification output.

## Workflow

1. **Scaffold a diff or terminal starter**
   ```sh
   rve motion init release/ --template changelog --style ink
   rve motion init demo/ --template terminal-demo --style terminal
   ```
2. **Optional keystroke & impact audio**
   ```sh
   rve sfx-synth --preset keystroke --output release/assets/key.wav
   rve sfx-synth --preset sub_impact --output release/assets/drop.wav
   ```
3. **Compile, visually verify and render**
   ```sh
   rve motion compile release/motion.json --output release/scene.json
   rve validate release/scene.json
   rve preview-sheet release/scene.json --range 0..120 --count 4 --columns 4 --output release/sheet.png
   rve render release/scene.json --quality draft --output release/changelog.mp4
   ```
   Check `release/sheet.png` to confirm no diff or terminal line clips past the panel border before rendering `--quality final`.
