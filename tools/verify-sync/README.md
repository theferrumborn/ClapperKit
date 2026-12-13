# Independent fractional flash/click proof

This verification-only Rust tool fully decodes a finalized PCM WAV through Symphonia0.6.1 and cross-checks the selected centers/PTS from a complete AVFoundation video decode. It does not invoke production rendering, mixing or audio encoding. The unmodified optional decoder license boundary is documented in [THIRD_PARTY_AUDIO](../../docs/THIRD_PARTY_AUDIO.md); no external executable or native codec library is added.

The independently authored generator creates a new directory, a v3scene, a simple PCM16 source and expectations JSON:

```sh
cargo run -p rve-cli --example create_sync_project -- examples/sync-study
```

The fixture is320×180,300frames at30000/1001fps (10.01s),48kHz mono with480480 source/output sample frames. Frames17,60,150,299 are solid white for exactly one frame; every other frame is black. Four-sample positive pulses begin at integer floors27227,96096,240240,478878. Four manual Turkish UTF-8 cue intervals coincide with these pulses. A single unity-gain/identity-channel track has no fades, source offset or rate conversion. This isolates synchronization from separately tested FIR-delay, resampling and looping behavior. The source WAV's small original PCM writer is independent of the production hound output writer. Existing directories/files are never overwritten.

After the production CLI has exported the separate silent AV1 MP4 and PCM16 WAV, verify the actual files:

```sh
cargo build --release -p rve-verify-media -p rve-verify-sync
rve-verify-media artifacts/sync-study.mp4 \
  --expected-frames 300 --width 320 --height 180 --fps-num 30000 --fps-den 1001 \
  --sample-stride 1 > artifacts/sync-study.video.verify.json
rve-verify-sync artifacts/sync-study.wav artifacts/sync-study.video.verify.json \
  --scene examples/sync-study/scene.json > artifacts/sync-study.sync.verify.json
```

Use the actual output names from export; this tooling does not manufacture successful results or render missing files. A scaled variant must update both scene dimensions and full-frame rectangle dimensions; verification uses the scene's dimensions while preserving the exact timing fixture.

The checker requires the complete video report to prove300frames, exact rational PTS and increasing order. It checks every reported center, and requires each flash plus its existing immediate neighbors. BGRA RGB channels must be≥240 on a flash and≤16 elsewhere, with alpha≥240. `--sample-stride 1` proves all300center states. Every WAV sample is decoded and compared against the exact pulse/silence schedule; decoded pulse starts/lengths/counts are checked. Fractional click/flash displacement is reported as an exact signed ratio in **audio samples** and must be≤1sample. Container terminal time is actual AVFoundation metadata and must differ from decoded WAV duration by<1sample. If unavailable, that gate fails as unverified; requested FPS is never substituted for it. Individual decoded video durations remain separately reported as known/unknown.

JSON input is capped at16MiB, video summaries at1024, WAV decoding at4093-frame blocks, and only four detected pulse intervals are retained. Neither video nor WAV PCM is accumulated for the full duration. Negative tests reject wrong centers, missing flash neighbors and wrong rational PTS. Production admission/snapshot/output-path tests are separate root integration gates.

This proves separate-file timeline correspondence for this fixture. It does not certify audio/video muxing, automatic dual-file playback, compressed audio, perceptual lip sync, ASR/karaoke or a one-hour audio export. Timing evidence is added only after actual export/full decoding; source presence alone is not a passing acceptance result.

## Authored pulse/cue specifications

Optional `--spec SPEC.json` selects a reusable authored oracle. Omitting it preserves the original fixture and behavior above. The spec describes timing independently of the engine's scene evaluator, renderer and mixer:

```json
{
  "fps_num":60,"fps_den":1,"frame_count":240,"sample_rate":48000,
  "pulses":[
    {"frame":24,"text":"İşık","cue_end_frame":64},
    {"frame":72,"text":"ritim","cue_end_sample":89600}
  ]
}
```

Every pulse is mono PCM amplitude0.5 for four samples, with zero elsewhere. Its start sample is independently calculated as `floor(frame * fps_den * sample_rate / fps_num)` with checked `u128` arithmetic. Exactly one `cue_end_frame` or `cue_end_sample` is required per entry. The UTF-8 text and both cue endpoints must match the scene's corresponding root word cue exactly; normalization or inferred lyric timing is absent. Cue windows can extend beyond the four-sample clicks. Pulses/cues must be ordered, nonoverlapping and within the declared sample timeline. Each existing adjacent frame is checked because this mode requires **every** frame summary and center, including all black nonflash frames.

```sh
rve-verify-media artifacts/karaoke-study.mp4 \
  --expected-frames 240 --width 960 --height 540 --fps-num 60 --fps-den 1 \
  --sample-stride 1 > artifacts/karaoke-study.video.verify.json
rve-verify-sync artifacts/karaoke-study.wav artifacts/karaoke-study.video.verify.json \
  --scene examples/karaoke-study/scene.json --spec examples/karaoke-study/sync-spec.json \
  > artifacts/karaoke-study.sync.verify.json
```

Spec input is at most64KiB, with strict field types, unknown/duplicate-field rejection (including escaped duplicate keys),1–128pulses,1–1024video frames and1–67,108,864decoded mono samples. FPS terms are positive `u32`; sample rate is1–384,000Hz. These are development diagnostic bounds, **not engine duration limits**. Full video/scene JSON retains the16MiB input bound. Every WAV sample and decoded center/PTS is checked; actual first/last PTS and AVFoundation container duration must agree exactly with the authored rational video timeline. WAV terminal discrepancy and each click-to-frame displacement must be strictly below one audio sample. Decoded per-sample video duration fields can remain null and are preserved separately.

The original [karaoke study](../../examples/karaoke-study/sync-spec.json) supplies five cue-start flashes and manually authored longer lyric windows. This verifier proves those independent indicator/click/cue timings; it does not inspect glyph paint inside a cue, infer speech alignment, establish muxed playback or perform human review. Separate text-layout/paint/cue-state tests and actual frame comparisons retain their own scope.

## Long timelines with selected center samples

`--long-spec SPEC.json` selects a separate bounded mode for up to 1,000,000
video frames and 1,000,000,000 mono audio sample frames. The authored spec and
pulse limits remain 64 KiB and 128 pulses. It requires the complete independent
video report to attest every PTS and the expected frame count, but retains at
most 1,024 decoded center summaries. Summaries must include each pulse, both
existing immediate neighbors, and the first and last frame; every supplied
summary is checked against the pulse/black schedule. It independently decodes
and checks every WAV sample, cue and terminal timestamp using bounded blocks.
The report explicitly states that **unselected visual centers are not checked**.
Use `rve-verify-media --sample-frame` for each required frame. This is a
verification-tool work bound, not a production timeline limit. The original
`--spec` mode still requires every center and retains its prior limits.

When a long-mode video report also contains the complete `center_schedule`
produced by `rve-verify-media --flash-frame`, the sync verifier requires its
frame count, thresholds and flash list to match the authored spec. Only then it
reports `all_video_centers_checked:true`; otherwise long mode retains the selected
center-only scope. The WAV is still independently checked sample by sample.

## Require the decoded report to match an explicit video

Existing calls remain available and now explicitly report
`video_identity_scope:"legacy-unbound-decoder-report"` and
`video_identity_verified:false`. They validate the supplied report's diagnostic
claims without establishing which encoded file produced it.

After creating a `rve-verify-media` report using its bounded private input-capture
mode, append an explicit video and byte budget to require a content match:

```sh
rve-verify-sync artifacts/sync-study.wav artifacts/sync-study.video.verify.json \
  --scene examples/sync-study/scene.json --video artifacts/sync-study.mp4 \
  --max-video-bytes 1073741824 > artifacts/sync-study.sync.verify.json
```

This also works with `--spec` and `--long-spec`. The two new options are paired;
zero budgets, legacy reports, missing/malformed identities and changed video
bytes are rejected. The diagnostic uses the same parsed decoder report whose
identity was checked, then checks report and video identity again before success.
The report records the video byte count and BLAKE3 with
`video_identity_scope:"private-snapshot-report-matched-explicit-video-v1"`.
It does not authenticate a report, turn reported assertions into a fresh video
decode, prevent same-privilege modification/restoration, or establish synchronized
player playback. It binds existing independent diagnostic evidence to explicit
encoded bytes under those limits.

On non-Unix targets the shared file-identity helper uses length and modification
time checks without Unix no-follow/nonblocking open flags or device/inode
identity. Strict reports on such targets do not establish equivalent resistance
to racing path substitution. Native input-capture decoding currently remains
macOS-only; this work does not expand Windows decoder or race-safety claims.
