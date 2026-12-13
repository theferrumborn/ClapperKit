# Export benchmarks

These local results come from an Apple M4 with a 10-core CPU, 8-core GPU and 16 GB unified memory, running macOS 27.2.1. The CLI used the fast-release profile, Metal and the native VideoToolbox H.264 encoder. [Measurement data](m4.json) includes a binary hash, per-run fields and decoded timestamps.

## What the numbers mean

`elapsed_seconds` is the CLI export timer through MP4 finalization. Compilation, launch, independent decoding and review are outside the timer. Throughput equals encoded frames divided by elapsed seconds. A 30 fps movie can export at more or less than 30 frames per second.

GPU host time is `gpu_profile.gpu_frame_host_ns` converted to seconds for the run with the median export time. It measures host-side renderer work, not GPU execution timestamps. Rendering, transfers and encoding overlap. Subtracting that column from elapsed time does not isolate encoder cost.

| Scene | FPS of movie | Frames | GPU host | Median export | Measured range | Bytes in median run |
|---|---:|---:|---:|---:|---:|---:|
| Geometry in Motion | 60 | 60 | 0.223 s | 0.378 s | 0.375–0.381 s | 316,241 |
| Make Space | 30 | 60 | 1.876 s | 1.994 s | 1.949–2.147 s | 451,304 |
| Sky Steps | 30 | 60 | 1.113 s | 3.433 s | 3.426–3.549 s | 1,189,790 |
| Navigation Array | 30 | 60 | 3.366 s | 3.519 s | 3.467–3.578 s | 678,113 |
| The Orbital | 30 | 60 | 1.598 s | 4.716 s | 4.509–4.783 s | 287,819 |
| Portrait sync · 1080 × 1920 | 30 | 120 | 0.381 s | 0.606 s | 0.599–0.610 s | 1,183,897 |
| UHD sync · 3840 × 2160 | 30 | 60 | 0.249 s | 1.077 s | 1.075–1.093 s | 1,024,256 |

The first five runs use the first 60 frames of the silent gallery shots. The last two render complete synthetic sync fixtures with 48 kHz stereo audio. They include mixing, AAC-LC, video encoding and muxing. They intentionally have small moving regions and brief flashes. They are timing inputs, separate from the showcase.

The three timed movies for each case had identical SHA-256 hashes on this system. An independent Rust decoder checked one copy per case, including every video timestamp. The two audio files decoded to 192,000 and 96,000 sample frames. These short tests do not establish long-form stability, perceptual quality or identical bytes on other systems.

## Reproduce

Run from the source root or extracted CLI directory with `rve` on PATH. Start in a fresh output directory. Use one untimed warm-up, then three measured rounds. In each round, export the cases sequentially and use new filenames. Keep the default quality and no persistent frame cache. Retain the JSON output of each run.

```sh
rve capabilities --json
rve render examples/vector-study/scene.json --range 0..60 --backend gpu --no-frame-cache --output vector.mp4
rve render examples/gallery/motion/scene.json --range 0..60 --backend gpu --no-frame-cache --output motion.mp4
rve render examples/gallery/hud/scene.json --range 0..60 --backend gpu --no-frame-cache --output hud.mp4
rve render examples/gallery/cinema/scene.json --range 0..60 --backend gpu --no-frame-cache --output cinema.mp4
rve render examples/gallery/sky-steps/scene.json --range 0..60 --backend gpu --no-frame-cache --output sky.mp4
rve render benchmarks/portrait.json --backend gpu --no-frame-cache --output portrait.mp4
rve render benchmarks/uhd.json --backend gpu --no-frame-cache --output uhd.mp4
rve-media-oracle portrait.mp4
```

The verifier ships in the binary archive. From source, build it independently with `cargo build --locked -p rve-media-oracle --profile fast-release`. It checks supported MP4 layouts. A decoder refusal should be recorded separately from an export failure.

## Earlier optimizations

The previous audio export comparison used four alternating measured pairs after a warm-up. On the same M4, portrait export went from 0.796 to 0.610 s and UHD from 1.334 to 1.099 s. The new path changed the encoder integration, NV12 submission, video quality control and stereo bitrate from 192 to 256 kbit/s. The first measured UHD file grew from 312,145 to 1,024,256 bytes. The comparison measures the entire pipeline and cannot attribute the gain to AAC alone.

The often-quoted **15.7×** was a historical single-frame result. The old renderer took 293.07 ms to submit 120 separate window shapes and 18.66 ms to draw one compound path. In the current build the same inputs took **17.04 ms and 16.03 ms** respectively, with byte-identical PNGs. Both inputs are now fast. The historical factor is not a video export multiplier.

```sh
rve preview benchmarks/batch1.json --frame 0 --backend gpu --no-cache --output separate.png
rve preview benchmarks/batch120.json --frame 0 --backend gpu --no-cache --output compound.png
```

The filename suffix counts windows per layer. Current preview timings use median GPU host time across five measured pairs after one warm-up pair. The historical data uses three runs.

## Contribute hardware results

AMD and Intel CPUs, AMD Radeon, NVIDIA and Intel GPUs still need runtime testing. Include the commit, CPU, GPU, memory, driver, OS, build flags, adapter, encoder, exact command, frame range and all timings. Remove personal paths. For a CPU comparison change only `--backend gpu` to `--backend cpu` where supported, and report the encoder separately. Keep software fallback, different codecs and different quality settings in separate rows. Share a sanitized error if the hardware path fails.
