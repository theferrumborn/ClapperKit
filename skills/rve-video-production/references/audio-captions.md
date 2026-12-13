# Authored audio and visible captions

Use this workflow when a project needs timed captions and separate audio. It
consumes supplied audio and authored cue metadata; it does not recognize speech
or automatically determine whether the words match the audio. Keep the request,
SRT, font, source sound and output scene together so asset paths resolve.

For an existing non-managed scene, targeted audio asset and track edits are
documented in [root-audio editing](../../../docs/AUDIO_EDIT.md). These operations
preserve authored word cues; changing track placement, trims or sources does
not automatically remap those cues. Validate the edited project and rebind
cues when needed. The current CLI check
covers selected asset/track edits and error cases; it is not a playback test.

1. Start from the editable layout, SRT request and cue bindings in
   `examples/caption-sequence/`. The request's `audio` needs an admitted PCM WAV
   asset and track for sound; the example request has no tracks and is silent.
   Set its canvas and timeline deliberately and provide a fresh output path for
   every step. Choose the binding version deliberately: v2 begins its full
   hold at the first frame timestamp at or after the cue; v3 begins at the
   frame already on screen when the cue starts. For non-frame-aligned starts,
   v2 can reach full opacity up to one frame after the cue. V3 needs enough
   preroll and non-overlapping panel windows; it rejects invalid timing instead
   of silently moving it. Its cue coverage assumes point-sampled opacity and
   each frame displayed until the next timestamp, without intervening occlusion
   or parent-compositing changes. It does not establish player synchronization.
   Review [the scene audio contract](../../../docs/AUDIO.md) for
   source ranges, channel maps, sample clocks and supported WAV formats.
2. Create a fresh project directory on the authorized storage and copy the
   example inputs and assets into it, or use an existing project with its own
   equivalent authored files. For this checkout, a fresh example is:

   ```sh
   P=artifacts/my-caption-project
   mkdir "$P"
   cp -R examples/caption-sequence/. "$P/"
   ```

   With `P` denoting that project directory, use the actual authored inputs:

   ```sh
   rve styles caption-srt "$P/windows.layout.json" "$P/windows.srt-request.json" --srt "$P/windows.srt" --cues "$P/windows.cues-v3.json" --output "$P/bound.request.json"
   rve styles caption-reading "$P/windows.layout.json" "$P/bound.request.json" --max-scalars-per-second 30 --max-graphemes-per-second 30
   rve styles captions "$P/windows.layout.json" --output "$P/recipe.json"
   rve styles compile "$P/recipe.json" "$P/bound.request.json" --output "$P/scene.json"
   rve validate "$P/scene.json"
   ```

   A recorded local CLI check
   covers this command sequence with the bundled silent example; it does not
   establish synchronized playback or visual quality.

   Inspect the reported frame windows and preview frames during holds, entries,
   exits and between cues. Caption fitting and reading-time inspection are
   separate operations. The rates above are illustrative thresholds chosen by
   the caller, not universal readability standards. Inspect each flagged hold;
   adjust text or cue timing and rerun binding and inspection as needed. The
   bundled SRT has three holds over the illustrative 30-per-second thresholds.
   Fit text before accepting the scene. See [caption preparation](../../../examples/caption-sequence/README.md)
   and [text fit](../../../docs/TEXT_INK_FIT.md). Human review decides actual
   readability and visual quality.

   To map a caption layout into a normalized safe rectangle, create a new
   editable layout before binding and compilation:

   ```sh
   rve styles caption-safe-area "$P/windows.layout.json" --x 0.1 --y 0.1 --width 0.8 --height 0.8 --output "$P/windows.safe.json"
   ```

   Substitute `windows.safe.json` consistently for the original layout in
   caption binding, reading inspection, recipe generation and fitting. This
   maps panel geometry and its linear motion; it does not guarantee that text
   ink, effects or other layers stay inside the rectangle. Run fitting and
   inspect representative frames as described in the text-fit documentation.
3. Render only after checking the exact rational duration against the current
   300-second output limit. Use fresh paths; for example:

   ```sh
   rve render "$P/scene.json" --output "$P/video.mp4" --audio-output "$P/audio.wav" --sync-manifest "$P/sync.json" --backend cpu --speed 10 --quantizer 120 --threads 2
   ```

   Choose quality and backend appropriate to the actual task; these settings are
   a fast technical check, not a production-quality recommendation. The MP4 is
   silent, the WAV is separate, and the manifest describes synchronization;
   do not call this muxing or assume a player will synchronize separate files.
4. Independently decode the complete video and check every expected frame PTS,
   container duration, and decoded output. Independently inspect the WAV format,
   channel count and all expected sample frames; verify actual samples or
   selected cue boundaries against a suitable source-specific reference. Inspect
   the checked-in media verifier and its CLI help for platform support and scope
   rather than assuming the host supports it. Unknown decoder-reported frame
   durations remain unknown. Verify timing separately from human review.

   The source now also provides `verify-bundle-integrity` to check the
   BLAKE3 digests of the explicitly provided files and the manifest's rational
   endpoint calculation after building a CLI containing this command:

   ```sh
   rve verify-bundle-integrity "$P/sync.json" --video "$P/video.mp4" --audio "$P/audio.wav"
   ```

   For a separate actual WAV stream check, choose a sufficient input-byte
   budget and an existing dedicated snapshot directory on the user's authorized
   storage. Add
   `--verify-wav --max-wav-bytes 1048576 --wav-snapshot-dir "$P/verify-scratch"`
   after creating that directory (the example budget applies only to files no
   larger than 1 MiB). This captures the WAV in a marked private disk stage,
   hashes exactly the captured bytes, then decodes and counts the
   supported WAV audio data stream, and compares its sample rate, channels and
   frame count with the manifest. Without media-inspection options the check is hash-only.

   The check never opens the paths embedded in the manifest. It does not
   decode the video, authenticate the manifest or establish synchronized
   playback. WAV verification does not establish that every trailing metadata
   chunk is valid. The WAV hash and decode use one private capture; video and
   manifest verification are separate observations. It rejects final
   symlinks and detects ordinary file changes while reading, but does not
   create an atomic bundle snapshot or protect against same-privilege staging
   tampering. The WAV payload file length is at most the selected byte budget;
   allow filesystem allocation overhead and small staging metadata as well.
   The directory must have sufficient free space.
   Its default manifest budget is 16 MiB; `--max-manifest-bytes` accepts a
   caller-selected limit from 1 through 67,108,864 bytes. File hashing reads
   at most the length observed at open plus one byte.
   A scoped current CLI capture check
   covers one real separate-WAV bundle, budget/hash failures and private-stage
   cleanup. The earlier direct-read CLI checkpoint retains its historical scope.

   For supported single-track fragmented MP4 output, a separate portable
   container timing check can run without loading the media payload:

   ```sh
   rve verify-video-timing "$P/video.mp4" --fps-num 30000 --fps-den 1001 --samples 150 --max-file-bytes 1073741824
   ```

   Replace the timing, sample count and byte budget with the actual project
   values. This inspects declared sample timing and extents; it does not decode
   AV1, verify all MP4 boxes or prove a player duration. Other layouts can be
   unsupported. It is a separate read from bundle hashing and WAV capture,
   so it does not establish an atomic bundle snapshot. Independently decode
   the video and verify actual frames and timestamps as described above.

   To bind container timing inspection to the video bytes whose hash was
   checked, use the bundle command's explicit capture mode instead:

   ```sh
   mkdir -p "$P/video-verify-scratch" "$P/wav-verify-scratch"
   rve verify-bundle-integrity "$P/sync.json" --video "$P/video.mp4" --audio "$P/audio.wav" --verify-video-timing --max-video-bytes 1073741824 --video-snapshot-dir "$P/video-verify-scratch" --verify-wav --max-wav-bytes 1048576 --wav-snapshot-dir "$P/wav-verify-scratch"
   ```

   Select budgets for the actual files. Video timing expectations come from
   the already parsed manifest. Video is captured, hashed and inspected first;
   its stage guard is dropped before WAV capture. Cleanup can defer when the
   staging namespace is busy, so allow up to the sum of both payload budgets
   per invocation, plus filesystem overhead and staging metadata. No aggregate
   quota covers concurrent invocations or older recoverable orphan stages.
   Integrated timing inspection permits at most 100,000 box headers, 64 MiB
   metadata reads and 10,000,000 declared samples. The result still does not
   decode AV1, verify `mvex`/`trex` or AV1 configuration, prove player duration
   or playback synchronization, or create an atomic snapshot across video,
   audio and manifest. Private staging does not prevent same-privilege tampering.

One synthetic-audio example and its independent checks are recorded in
the workflow evidence.
The current CLI cue-aligned check
also verifies a separate WAV and decoded video at low resolution; it does not
prove synchronized player playback or visual quality.
The v3 1080p timing fixture
checks a short export and separate WAV; it does not prove playback synchronization.

`apply-subtitle-cues` only adds root audio cue metadata to a scene; it does not
make captions visible. `apply-track-cues` maps source-sample cue metadata into
an existing scene. To bind those cues to visible windows, a matching request
can import them with `styles caption-cues`:

```sh
rve apply-track-cues "$P/source.scene.json" --script "$P/source-cues.json" --output "$P/mapped.scene.json"
rve styles caption-cues "$P/windows.layout.json" "$P/request.json" --cues "$P/windows.cues-v2.json" --audio-scene "$P/mapped.scene.json" --output "$P/bound.request.json"
```

The scene and request must have the same project root, frame clock, duration,
and audio configuration apart from cues. Request cues must be a prefix of scene
cues, so existing cue indices cannot silently change. The new request is written
beside the input; source files are not overwritten. Audio remains a referenced
asset and can change later; it is captured again when the project is opened.
Do not append overlapping SRT and track-derived cues as independent cues.
Neither input mode performs transcription. Use `caption-srt` for an SRT-driven
request, or `caption-cues` for already authored audio cues.

For root audio cues imported with `rve apply-subtitle-cues`, the optional
`--offset-samples N` shifts every imported SRT boundary by an exact signed
number of output-clock samples after conversion. The default is zero. It does
not move audio or infer synchronization; invalid positions and overlaps fail
without publishing. Existing cue indices and previously authored bindings stay
unchanged. See [the audio contract](../../../docs/AUDIO.md).

Include sounds that carry story information when authoring accessible captions. In a reveal, describe what can be heard at that moment. Identify a recurring sound consistently and time it against the actual take. Review the result muted. The [night clerk example](../../../examples/archive-cut/README.md#caption-the-sound-that-drives-the-reveal) includes a Turkish SRT and a selectable WebVTT workflow. [W3C guidance on captions](https://www.w3.org/WAI/media/av/captions/)

The SRT and WebVTT writers retain millisecond precision. If flooring both sample boundaries puts a cue on a single timestamp, the export reports its index and sample range. Revise that cue on the project clock before exporting.
