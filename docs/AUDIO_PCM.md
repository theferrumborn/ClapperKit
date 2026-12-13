# PCM in MP4

## Current state

- Vendored `muxide` now has `AudioCodec::PcmS16Le`.
- Fragmented MP4 audio track writes an ISO/IEC 23003-5 `ipcm` sample entry with
  a `pcmC` child (little-endian, 16-bit).
- A probe muxes 0.5 s of original 48 kHz stereo PCM into an audio-only fragmented
  MP4; ffprobe decodes it as `pcm_s16le` with the `ipcm` tag and exact 0.5 s
  duration.
- A second probe muxes **AV1 video + PCM audio into one file** via
  `rve_media::export_mp4_with_source_and_pcm`; both streams decode at exactly
  1.000000 s with the correct codecs and dimensions.
- Evidence: pcm-mp4-probe-v1,
  pcm-mp4-video-probe-v1.

## Not yet integrated

The scene-audio export path still supports the historical separate video+WAV
bundle. A new opt-in CLI path writes one file:

```sh
rve render scene.json --single-file-pcm --output out.mp4
```

It mixes the bounded scene audio before video encode, interleaves PCM chunks at
their sample-domain DTS with the AV1 samples, and publishes one fragmented MP4.
The single-file mode rejects `--audio-output`, `--sync-manifest` and
`--pcm16-exact`, and requires root scene audio.

Evidence: CLI single-file PCM.

This remains a local, unsigned, single-file delivery target. No claim is made
for browser or Windows playback yet. Audio-reactive/beat bindings are separate
follow-up work.
