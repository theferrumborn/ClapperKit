# Agent motion demo

A short, fully offline end-to-end agent demo for the native motion layer.

- **Brief:** [brief.md](brief.md)
- **Composition:** [motion.json](motion.json) — 3 scenes, 13 elements/layers,
  slide-left and zoom transitions, word-level caption windows, and a PCM WAV
  pulse driving a reactive rule.
- **Compiled scene:** [scene.json](scene.json) (current scene schema).
- **Audio:** [pulse.wav](pulse.wav), a generated PCM16 test pulse.
- **Run:** `./run.sh` compiles, validates, renders and verifies 138 frames.

Current output is a silent MP4 plus the WAV used for authoring; single-file PCM
audio muxing is the next export step. Word-level captions currently display one
word per timed window; they are not inferred from speech and do not highlight a
full sentence.
