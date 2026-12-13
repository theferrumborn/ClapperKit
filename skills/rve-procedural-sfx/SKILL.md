---
name: rve-procedural-sfx
description: Synthesize deterministic pure-Rust procedural SFX hits and frame-synced audio tracks in RustVideo using rve sfx-synth (whoosh, pop, click, keystroke, chime, riser, sub_impact, tick) with zero external audio files.
---

# Procedural SFX & Frame-Synced Foley

Use this skill to add crisp, frame-exact sound design to any RustVideo motion composition without external sample packs or FFmpeg. All audio is synthesized deterministically in pure Rust via `rve sfx-synth`.

## References

- CLI audio and synthesis commands: [CLI_REFERENCE.md](../../docs/CLI_REFERENCE.md)
- Motion `audio_timeline` fields: [MOTION_REFERENCE.md](../../docs/MOTION_REFERENCE.md)
- Fast export modes: [RENDER_MODES.md](../../docs/RENDER_MODES.md)

## Available Procedural Presets

| Preset | Best paired with |
|---|---|
| `whoosh` | Scene transitions (`slide_left`, `wipe_left`), camera swooshes |
| `pop` | `pop` / `scale_in` entrances, chart bars, diagram nodes |
| `click` | Focus changes, UI toggles, highlight steps |
| `keystroke` | `terminal` commands and `typewriter` text reveals |
| `chime` | Callout reveals, success states, final brand resolve |
| `riser` | 15–30 frames before a headline drop or beat reveal |
| `sub_impact` | Hero title landing, major stat or benchmark punch |
| `tick` | Numeric counters (`count`), timers, countdown beats |
| `footstep` | Character walk cycles and gravel/floor foley (use `--takes 4` to avoid machine-gun repetition) |
| `wind` | Outdoor/aerial parallax, desert/sand and snow ambience (pair with `--loop`) |
| `fire` | Campfire, torch, hearth and warm cozy scenes (pair with `--loop`) |
| `water` | Sea, river, rain and shore ambience (pair with `--loop`) |
| `impact` | Heavy collision, debris crunch, slam transitions |
| `coin` | One small metal strike on a counter. Use a separate event for each visible rebound. |
| `creak` | Wooden doors, ships, puppets, suspenseful reveals |
| `retro` | 8-bit/arcade stings, cartoon zips, retro UI bursts |

## Contact and reaction

For a dropped item, derive the reaction and each sound from [BounceTrack](../../docs/COMPOSE_REFERENCE.md#native-production). Place the layer origin one radius above the table for a round coin. Let the first strike ring across a picture cut, with softer subsequent impacts. Keep the sound on the root clock when cutting to the reaction. Avoid a fixed repeat gap for accelerating rebounds.

With a fresh project directory, run `rve sfx-synth --preset coin --output project/coin.wav`, then `cargo run --locked -p rve-compose --example coin_contact -- project/contact.json`. The [editable example](../../tools/compose/examples/coin_contact.rs) uses 48 kHz mono and prints the expected frame and sample for each contact. Check the root mix with `rve analyze-transients` and inspect the object position immediately before and on the reported frames. A detector threshold can delay the measured crossing by a few samples.

## Workflow

1. **Synthesize single hits, variation takes, seamless loops, or stereo spatial cues**
   ```sh
   rve sfx-synth --preset footstep --takes 4 --output project/assets/step.wav
   rve sfx-synth --preset wind --duration-ms 4000 --loop --stereo --reverb 0.35 --output project/assets/wind_loop.wav
   rve sfx-synth --cues project/sfx_cues.json --output project/assets/sfx_track.wav
   ```
   A cue sheet JSON file schedules frame-exact hits with optional stereo spatialization (`pan`, `distance`, `reverb`), Doppler/pitch bend (`pitch_end_hz`), and automatic variation repeats (`repeat`, `repeat_gap_ms`):
   `{"fps": 30, "sample_rate": 48000, "total_frames": 120, "cues": [{"frame": 0, "preset": "whoosh", "pan": -0.6, "pitch_end_hz": 220}, {"frame": 18, "preset": "footstep", "repeat": 4, "repeat_gap_ms": 240, "reverb": 0.25}, {"frame": 42, "preset": "chime", "pan": 0.4, "gain": 0.75}]}`.
2. **Attach the WAV to `motion.json`**
   Declare `audio_timeline` with `sample_rate: 48000`, `channels: 1` (or `2` for stereo), `assets: [{"id": "sfx", "path": "assets/sfx_track.wav"}]`, and `tracks: [{"id": "t1", "asset": "sfx", "start_frame": 0, "end_frame": 120, "gain": 0.9}]`.
   External WAV foley (for example from an optional external synthesizer such as `earshot`) plugs into the same `audio_timeline.assets` list without adding any runtime dependency to RustVideo.
3. **Compile, run measured audio QA + AV-sync, and export**
   ```sh
   rve motion compile project/motion.json --output project/scene.json
   rve qa-check project/scene.json --deny-issues
   rve render project/scene.json --single-file-pcm --quality draft --output project/out.mp4
   ```
   `rve qa-check` checks clipping, silence, DC offset, abrupt cut-end clicks, single-sample discontinuities, and reports `av_sync` onset lag against sampled visual beats.
