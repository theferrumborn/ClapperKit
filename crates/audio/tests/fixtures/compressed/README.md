# Original compressed decoder fixtures

`source.wav` is generated PCM16 stereo at 48 kHz for 12,000 frames: left is a
440 Hz sine at amplitude 14,000 and right is a 997 Hz sine at amplitude 9,000,
rounded to the nearest integer. No third-party audio is used. The other files
were encoded on the selected work volume with FFmpeg 9.0.1 solely to produce independent test
inputs; FFmpeg is not a runtime dependency of the engine.

```sh
ffmpeg -i source.wav -map_metadata -1 -c:a flac tone.flac
ffmpeg -i source.wav -map_metadata -1 -c:a libmp3lame -b:a 192k tone.mp3
ffmpeg -i source.wav -map_metadata -1 -c:a libmp3lame -write_xing 0 -b:a 192k tone-untagged.mp3
ffmpeg -i source.wav -map_metadata -1 -strict experimental -c:a vorbis -q:a 5 tone.ogg
```

The FLAC has a 4,096-frame maximum block. The test compares every decoded scalar
sample against the PCM source and checks truncation and a smaller packet budget.
The MP3 fixture decodes to 12,000 stereo frames with sample-aligned per-channel
RMS error below 0.03 against the source, and identical decoded values for three
pull sizes. Its 1,152-frame decoder allocation is checked before admission.
The separately libvorbis-encoded `tone-reference.ogg` decodes to 12,000 aligned
frames within the per-channel RMS test bound; another decoder produced 11,872.
The original native-encoder Ogg showed separate timing and quality discrepancies. This one MP3 sample does not establish general gapless, delay,
padding, malformed-input or MP3 compatibility behavior. These small fixtures do not
certify adversarial decoder allocations, broad format compatibility or long-form
performance.

The tagged MP3 fixture is rejected when truncated by 1, 100 or 1,000 bytes; the
untagged fixture checks that a bitrate-derived length estimate is not treated as
an exact frame count. This is not a general malformed-input corpus.
