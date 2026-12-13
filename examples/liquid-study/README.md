# Liquid Motion study

Two original, standalone Scene35 documents animate five smooth-union blobs
between spread and merged states, with separate color palettes, captions and
canvas sizes. `tidal.scene.json` is 640×360; `ember.scene.json` is 720×480.
Each is 300 frames at 30 fps (10 seconds). These are editable scene documents,
not a reusable style recipe or a reproduction of a reference animation. The
Noto Sans font in `assets/` is redistributed under its adjacent OFL license;
see also [font provenance](../../assets/fonts/README.md).

## Recorded checks

The application-only GPU release built from source commit `8ae3bb7`, together
with separately pinned verifier binaries and SHA-256 hashes, is in
`artifacts/liquid-motion-study/`. The two scene files and font are also hashed
there. On M4 Metal, both 10-second silent AV1 outputs fully decoded: 300 frames
per output, exact expected PTS and 300/30 container duration, with varying
frames. All 600 individual decoded sample durations were unavailable from the
OS decoder. Six native CPU/Metal PNG pairs at frames 0, 110 and 230 have maximum
stored RGBA channel differences of 4 for tidal and 5 for ember; these are
selected-frame numerical comparisons, not whole-sequence parity.

The measured render command reported 6.407 seconds for tidal and 7.599 seconds
for ember, with caching disabled; these are single machine, single run caller
measurements, not GPU kernel timings or cross-device benchmarks. Codex inspected
three selected PNGs; this is technical AI inspection, **not external human
review**. The 600-frame decode checks timing and successful decode, not the
full visual appearance or perceptual/encoded quality. Complete Liquid Motion
style grammar, a reusable recipe, broader compositions, performance profiling,
reference equivalence and external human approval remain open.

```sh
rve preview examples/liquid-study/tidal.scene.json --frame 110 --output /path/on/the selected work volume/tidal.png --backend gpu --no-cache
rve render examples/liquid-study/tidal.scene.json --output /path/on/the selected work volume/tidal.mp4 --backend gpu --no-frame-cache
rve-verify-media /path/on/the selected work volume/tidal.mp4 --expected-frames 300 --width 640 --height 360 --fps-num 30 --fps-den 1
```
