---
name: rve-podcast-audiogram
description: Build vertical 9:16 or horizontal 16:9 podcast audiograms and voice quote videos in RustVideo using native waveform bars driven by real WAV audio, karaoke word cues, and caption safe-area framing.
---

# Podcast & Voice Audiograms

Use this skill to turn recorded speech, podcast clips, or voiceover quotes into polished audiogram videos with native WAV-driven `waveform` bars and synchronized captions—entirely in pure Rust.

## References

- Motion `waveform` and `audio_timeline` fields: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Audio, captions and karaoke CLI tools: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Composition Rules

1. **Respect vertical safe zones:** Keep the top 10% and bottom 20% clear of essential text so platform overlays never obscure speaker badges or captions.
2. **Drive `waveform` from the actual WAV:** Point `kind: "waveform"` at your project-relative voice WAV (`"source": "assets/clip.wav"`, `"style": "mirror"`, `20..36` bars) so every syllable moves the bars deterministically.
3. **Readable quote pacing:** Pair the voice clip with short 2–4 line quotes or word-level karaoke bindings (`rve apply-karaoke-cues`) checked with `rve caption-inspect`.

## Workflow

1. **Scaffold from the `audiogram` starter**
   ```sh
   rve motion init clip/ --template audiogram --style editorial
   ```
2. **Bind voice WAV and compile**
   Add `"source": "assets/voice.wav"` to the `waveform` element and declare the same WAV inside `audio_timeline`.
   ```sh
   rve motion compile clip/motion.json --output clip/scene.json
   rve validate clip/scene.json
   rve preview-sheet clip/scene.json --range 0..120 --count 4 --columns 4 --output clip/sheet.png
   ```
3. **Optional karaoke subtitles and final export**
   ```sh
   rve render clip/scene.json --single-file-pcm --quality draft --output clip/audiogram.mp4
   ```
   Inspect `clip/sheet.png` to verify waveform balance, quote margins and WCAG contrast before switching to `--quality final`.
