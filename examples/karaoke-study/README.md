# Many forms / original text study

An independently authored 960 × 540, 60/1 FPS, 240-frame scene-v7 study (four seconds). A quiet slate-and-mint layout holds Turkish/Latin, Arabic and Hebrew text. The principal line contains decomposed `I + U+0307`, Turkish letters and an `office` ligature. Explicit UTF-8 byte ranges bind the three words to root audio cues. Whole shaped clusters rise into place and acquire mint paint progressively; spaces retain their layout and motion ranks. This is atomic cluster sweep, not a continuous pixel wipe.

The Arabic and Hebrew panels use step highlights, joining/marks, mixed Latin or digits and pinned project-local fallback fonts. Three small `office` chips compare logical versus visual-right-to-left stagger and a reversed local parent clock. All three use the same root cue from frame120 inclusive to160 exclusive: reversing local motion never reverses the lyric clock. Their 60-frame motion repeats four times. A modest 1→1.025 camera zoom affects only the native860×128 primary visual. Bitmaps can soften under enlargement; no outline-text or arbitrary3D implementation is claimed.

Five original four-sample clicks begin at frames24/72/120/168/208, with one root-center white flash on each start frame. The center pixel is black otherwise. The mono48kHz source has192,000sample frames, no other sound, no fades or resampling. These are verification clicks, not a music performance. Manually authored cue windows last longer than the clicks so text highlight state is visible. `expectations.json` records exact byte ranges, integer sample/frame tables and camera/clock controls. The source oracle uses `floor(frame*48000/60)` with integeru128 arithmetic and calls no engine clock or projection helper.

Generate into a new destination (the generator refuses an existing directory):

```sh
cargo run --locked -p rve-cli --example create_text_project -- artifacts/text-study-new
rve validate artifacts/text-study-new/scene.json
```

Preview or export with a separately built current application:

```sh
cargo build --release --locked -p rve-cli --features gpu
rve preview examples/karaoke-study/scene.json --frame 140 --backend cpu --output artifacts/text-cpu-140.png
rve preview examples/karaoke-study/scene.json --frame 140 --backend gpu --output artifacts/text-metal-140.png
rve render examples/karaoke-study/scene.json --backend gpu --output artifacts/text-study.mp4 --audio-output artifacts/text-study.wav --sync-manifest artifacts/text-study.sync.json --speed 10 --quantizer 120 --threads 2 --fragment-frames 30
artifacts/v3-release-bin/rve-verify-media artifacts/text-study.mp4 --expected-frames 240 --width 960 --height 540 --fps-num 60 --fps-den 1 --sample-stride 1 > artifacts/text-study.video.verify.json
rve-verify-sync artifacts/text-study.wav artifacts/text-study.video.verify.json --scene examples/karaoke-study/scene.json --spec examples/karaoke-study/sync-spec.json
```

Two captured v7 application-only Metal exports now independently decode all240frames and192,000WAVsamples, with all240centers/five cue-start clicks checked and exactly0sample click/terminal differences. Both MP4s and both WAVs are byte-identical; benchmarks, structured evidence and hashes retain provenance and limits. MP4 remains silent; audio is a synchronized separate WAV with a completion manifest. The verifier's legacy default is the older300-frame fractional fixture; use its optional strict `--spec examples/karaoke-study/sync-spec.json` with `--scene examples/karaoke-study/scene.json` for this study. Individual decoded sample-duration metadata remains null on this host; actual container and WAV durations agree exactly at4seconds. These indicator checks do not measure glyph paint inside the encoded movie or automatic two-file playback.

Fonts are unmodified local Noto Sans Regular, Noto Naskh Arabic Regular and Noto Sans Hebrew Regular. The three SHA-256 values are in `expectations.json`; `assets/fonts/README.md`, `ARABIC_HEBREW_PROVENANCE.md` and accompanying SIL OFL1.1 texts retain upstream provenance and rights. All wording, geometric layout, click samples and timing were authored for this engine; no reference artwork, music, character or source code was copied.

Useful inspection frames include23/24,63/64,119/120,140,159/160,167/168,207/208 and231/232. Full Unicode coverage, named-client interoperability, all-device behavior, encoded-video quality, human visual review and real-time throughput remain separate gates. Numeric or AI inspection does not substitute for human review.
