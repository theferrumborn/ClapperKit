# Audio-driven fractional synchronization study

This Scene35 study reuses the original Rust-generated PCM and Turkish cue
schedule from `examples/sync-study`. Its only visual layer is a full-frame white
rectangle whose opacity is driven by the peak of the mixed root audio. There are
no manually timed visual flashes or opacity tracks. A one-sample window, gain 2
and clamp 0–1 turn the four 0.5-amplitude, four-sample pulses into white flashes.
The scene has 300 frames at 30000/1001 fps and 480,480 mono samples at 48 kHz.
The source WAV is copied into this project so the scene owns a local asset path.

At commit `9ab250f`, a pinned release binary on Apple M4/Metal exported a silent
AV1 MP4 plus a separate PCM16 WAV and synchronization manifest. AVFoundation
independently decoded every video frame and checked all 300 rational PTS and
center pixels; Symphonia independently decoded and checked every WAV sample.
Four flashes matched pulse starts and manual cue intervals; their largest
absolute displacement from the rational frame time was 0.4 sample. Actual
container duration 300300/30000 matched the WAV endpoint exactly. Individual
OS-decoded frame durations were invalid/unknown. The render reused two visual
states (298 cache hits and two misses); all 300 AV1 frames were encoded.

A separate negative control used the same input with driver gain zero and a dark
nonblack background. The full decoded video passed the explicit static-video
admission, then the sync verifier rejected the missing flash at frame 17. An
earlier control attempt omitted the required sync-manifest argument and did not
produce a video; it remains in `control/` rather than being treated as a test.
The valid control is in `control-valid/`. Source commit, pinned binaries,
checksums, both output files, independent reports and logs are retained in
`artifacts/audio-driver-sync-study/`.

Reproduce with fresh output paths from the repository root:

```sh
cargo build --release --locked --offline -p rve-cli --features gpu
cargo build --release --locked --offline -p rve-verify-media -p rve-verify-sync
rve render examples/audio-driver-sync/scene.json --output artifacts/new-driver.mp4 --audio-output artifacts/new-driver.wav --sync-manifest artifacts/new-driver.sync.json --backend gpu --speed 10 --quantizer 120 --threads 2
rve-verify-media artifacts/new-driver.mp4 --expected-frames 300 --width 320 --height 180 --fps-num 30000 --fps-den 1001 --sample-stride 1 > artifacts/new-driver.video.verify.json
rve-verify-sync artifacts/new-driver.wav artifacts/new-driver.video.verify.json --scene examples/audio-driver-sync/scene.json --spec examples/audio-driver-sync/spec.json > artifacts/new-driver.sync.verify.json
```

This demonstrates one original pulse/flash schedule, sample-accurate separately
exported WAV timing and the audio-driven transform path. It does not establish
muxed audio, automatic playback of both files, realistic music, lip sync,
encoded visual quality, all scene clocks, human review or hour-long video.
