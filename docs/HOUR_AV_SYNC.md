# One-hour-plus fractional A/V synchronization study

At source commit `2438f2f`, a bounded Rust generator independently wrote a
mono PCM16 pulse source and a Scene3 project on the selected work volume. The scene has 108,000
frames at 30000/1001 fps, yielding **3603.6 seconds**, a 64×64 canvas, 48 kHz
mono audio and four manually timed full-frame flashes/cues. Pulse frames are 0,
30000, 60000 and 107999. Their source sample starts are 0, 48,048,000,
96,096,000 and 172,971,198; each pulse lasts four samples. These are original
synthetic signals and labels, not music or automatic transcription.

A pinned release CLI exported the complete timeline on the CPU backend with
`--no-frame-cache`, AV1 speed 10, quantizer 120 and two encoder threads. It
submitted, rendered and encoded all 108,000 frames and separately wrote a PCM16
WAV containing 172,972,800 samples (345,945,600 data bytes), with no clipped
samples. The video is 4,791,837 bytes. The monitor observed 28.504 seconds wall
time, 56 process RSS samples, no sampling failures and a maximum sampled RSS of
19,906,560 bytes. Sampled RSS can miss spikes; it excludes the monitor and
system-wide memory. This was not an hour-long wall-clock soak.

The pinned independent AVFoundation verifier decoded all 108,000 video frames,
checked every strictly increasing PTS against the rational frame clock and read
the actual container endpoint 108108000/30000 seconds. All individual decoded
sample durations were invalid/unknown on this OS. Twelve decoded frame-center
summaries were checked: every pulse, each existing immediate neighbor, the first
and last frame, plus verifier-provided edge samples. **Unselected centers were
not checked for image content.**

A separate Symphonia-based verifier decoded and checked all 172,972,800 WAV
samples against the independently specified pulse/silence schedule, checked all
four cue intervals and compared pulse positions to actual decoded video PTS.
The absolute discrepancies were 0, 0, 0 and 0.4 audio sample; the WAV endpoint
and actual container endpoint differed by zero samples. AVFoundation verification
took 15.39 seconds; the WAV/sync verifier took 0.64 seconds on this machine.
Those timings are observations, not generalized throughput guarantees.

Two negative controls establish relevant failure behavior: removing the frame
30000 summary was rejected as missing a required pulse/neighbor, and changing
one silent PCM sample at index 80,000,000 to 0.125 was rejected at that exact
sample. The first attempted command used the read-only zsh variable `status`
and failed while recording its exit; its output was retained, and the control
was rerun with a different variable and explicitly verified to fail as expected.

Pinned binaries and SHA-256 lists, generated source/spec, real outputs, raw RSS
samples, render metadata, full-decoder report, sync report, negative controls
and logs are under `artifacts/hour-av-sync-study/`. This establishes timing for
one synthetic one-hour-plus **timeline** using separately stored MP4 and WAV.
It does not prove muxed audio, automatic synchronized playback, every visual
frame's center, realistic music/lyrics, hour-long real-time execution,
high-resolution memory stability, checkpoint recovery or human quality review.

To reproduce, build `rve`, `rve-verify-sync`, `rve-verify-media`,
`create_hour_sync` and `monitor_export` with the workspace SSD helper. Generate
in a new SSD directory, pass `--no-frame-cache --separate-audio` to the monitor,
run the video verifier with all pulse/neighbor `--sample-frame` selections, and
run `rve-verify-sync ... --long-spec spec.json`. Exact executable paths, flags,
input hashes and raw output records are preserved in the artifact directory;
see also [verification mode](../tools/verify-sync/README.md).

For example, with fresh paths and the development verifier built:

```sh
./cargo build --release --locked --offline -p rve-cli -p rve-verify-sync -p rve-verify-media --features rve-cli/gpu --bin rve --bin rve-verify-sync --bin rve-verify-media --example create_hour_sync --example monitor_export
.target/release/examples/create_hour_sync --output ./artifacts/new-hour-av-project
.target/release/examples/monitor_export --binary ./rve --scene ./artifacts/new-hour-av-project/scene.json --output ./artifacts/new-hour-av-export --backend cpu --no-frame-cache --separate-audio
rve-verify-media artifacts/new-hour-av-export/video.mp4 --expected-frames 108000 --width 64 --height 64 --fps-num 30000 --fps-den 1001 --sample-frame 0 --sample-frame 1 --sample-frame 29999 --sample-frame 30000 --sample-frame 30001 --sample-frame 59999 --sample-frame 60000 --sample-frame 60001 --sample-frame 107998 --sample-frame 107999 > artifacts/new-hour-av-video.verify.json
rve-verify-sync artifacts/new-hour-av-export/audio.wav artifacts/new-hour-av-video.verify.json --scene artifacts/new-hour-av-project/scene.json --long-spec artifacts/new-hour-av-project/spec.json > artifacts/new-hour-av-sync.verify.json
```

## Complete center-schedule verification

At verifier source commit `aafc352`, the retained video was independently decoded
again with an explicit four-frame `--flash-frame` schedule. A bounded streaming
checker examined the BGRA center of **every one of the 108,000 decoded frames**:
all four specified centers were white and every other center was black within
its stated code thresholds. The independent sync verifier required this exact
schedule, repeated the check of all 172,972,800 WAV samples and reported
`all_video_centers_checked:true`; terminal discrepancy remained zero. A negative
run omitted frame 30000 from the expected schedule and the decoder rejected the
actual white center at frame 30000. Pure tests also reject wrong thresholds,
missing flashes and inconsistent frame counts.

The new decoder report, after removing only its added `center_schedule` field,
matched the earlier selected-center report byte-for-byte after canonical JSON
ordering. The new decoder took 15.40 seconds and recorded 19,251,200 bytes peak
RSS. Pinned verifier binaries, hashes, reports, canonical comparison files and
negative-run evidence are in `artifacts/hour-av-sync-study/full-centers/`.
This strengthens the earlier selected-center statement; it still does not verify
all pixels in each frame, perceptual quality, audio muxing, playback, realistic
content or a wall-clock-hour soak.
