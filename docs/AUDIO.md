# Audio foundation

`crates/audio` supplies bounded PCM/WAV and DSP. Scene audio supports source trims, loops, rational placement, fades and channel matrices through immutable project inputs. ADR 0008, ADR 0010 and the [audio export guide](AUDIO_PCM.md) describe the boundaries.

## Clock and PCM contract

The Rust audio library also exposes `BlockResampler::new_with_playback_rate`
and `ResampledSource::new_with_playback_rate`. The positive `FrameRate` argument
is a rational playback-speed multiplier: 2/1 plays twice as fast and raises
pitch, while 1/2 plays half as fast and lowers pitch. Physical input/output PCM
formats remain unchanged. The exact reduced rate determines FFT block sizes
and finite output sample count; requests exceeding the configured FFT or block
budget fail before allocating the resampler. Scene26 and `rve motion` audio
tracks can set this rate, and source-domain word cues use the same clock.
It does not provide pitch-preserving time stretching or automatically extract
and synchronize embedded video audio.

Scene27 tracks may additionally carry absolute sample-domain `transition`
windows with optional `fade_in` and `fade_out` ranges. Each linear factor is
evaluated against its original scene window even if the track starts or ends
partway through it; factors multiply each other and existing track-local fades.
Bounds are half-open. The transition is not an equal-power curve or a limiter.

`AudioFormat { sample_rate, channels }` describes interleaved, finite f32 PCM with headroom (values outside `[-1,1]` are allowed until PCM16 output). `PcmBlock { start_sample, format, samples }` uses a **per-channel sample-frame index**: stereo at 48 kHz has48000 sample frames/second and96000 interleaved scalar samples/second. Every block validates format, interleaved length, finite values, bounded frame count and checked end position.

`SampleClock::{frame_to_sample,sample_to_frame,rescale}` performs checked integer rational arithmetic through `u128` and returns `u64`; overflow is an error. `Rounding::Floor` truncates toward the previous boundary; `Nearest` rounds half upward. There is no accumulated floating time. At60000/1001fps and48kHz, frame1 is sample800 floor/sample801 nearest; frame60000 is sample48048000 exactly. At44.1kHz, frame600 is sample441441 exactly and lies after the10s example. `WordCue { text,start_sample,end_sample }` accepts ordered, nonoverlapping, nonempty UTF-8 intervals within a known sample length. Cues are manually supplied metadata, not recognized speech.

`AudioSource::read_block(max_frames)` returns a nonempty block containing at most the requested frame count or explicit `None` at EOF. Short blocks do not imply EOF. Consumers validate contiguous sample positions and format. Pull calls impose synchronous backpressure; no background producers or unbounded queues exist.

`SampleClock::sample_to_frame_ceil` selects the first video frame at or after
an authored sample boundary, using checked integer arithmetic. Rig and caption
cue authoring share this mapping. At 30000/1001 fps and 48 kHz, sample 1601
maps to frame 1 and sample 1602 maps to frame 2; a cue between frame starts
is never anticipated. Existing `Rounding` variants and floor/nearest behavior
are unchanged.

Scene validation rejects fade lengths longer than the actual output sample interval of their track, before attempting audio admission. Each frame endpoint is floored independently, so adjacent frames at fractional rates can have different sample counts. Overlapping fade-in and fade-out remain allowed when each individually fits the track.

## Processing

For unequal sample rates, FFT block selection uses an even GCD multiple so
both filter centers map to integral sample positions. The actual enlarged blocks
are admitted before allocation; some tighter custom limits can reject an input
previously accepted. Affected sample values can change. The phase and musical
recovery evidence
records the correction and its measured scope.

- `mix_block` mixes explicitly supplied block inputs into the requested sample interval. Missing coverage contributes silence. Sources must already share a sample rate. `ChannelMap.weights` is an output-channel × input-channel matrix; `ChannelMap::identity(channels,limits)` validates before allocation. Finite gains/matrix coefficients have absolute value≤16; there is no implicit limiter. Accumulation uses f64 and rejects f32 overflow.
- `Fade` defines an exclusive `[start,end)` window. Fade-in is `min((sample-start)/fade_in_samples,1)`; fade-out is `min((end-1-sample)/fade_out_samples,1)`. Zero lengths mean unity; overlapping fades multiply. Differences are computed in integers before conversion, preserving long-timeline precision. The first/last active samples become zero when their respective fades are enabled.
- `BlockResampler` uses rubato's real fixed synchronous FFT anti-alias filter. GCD-rounded input/output blocks and FFT work are checked before plans allocate. It removes reported startup delay, zero-flushes bounded overlap, and emits exactly nearest-rounded rate-converted sample count. `ResampledSource` fills input chunks across short pulls, queues at most four output blocks and splits output to the consumer's requested size. The source format is pinned at construction; later channel/rate changes fail before division or buffer allocation. Downstream pull sizes produce identical samples. It is sequential; arbitrary seeking requires a new processor and defined preroll. Callback failure poisons the processor. Its reported `startup_delay_samples()` is in **output** sample frames and has already been removed from published samples.
- `EnvelopeWriter` is terminal after a failed or unwinding push. A sink can have
  written part of a record before failure; create a new writer and output rather
  than reusing it. The partial-write regression
  checks this contract.
- `waveform` computes per-channel RMS/peak. `SpectrumAnalyzer` uses bounded power-of-two Hann windows, coherent-gain amplitude normalization, spectral peak/centroid and positive spectral flux. Inputs must advance in sample time. A simple adaptive threshold with a125ms refractory interval marks onsets. `BeatEstimator` retains at most 64 onset indices, selects consecutive intervals within 60–240 BPM, and uses their median to reject intervals more than 10% away. It computes BPM from the exact total and count of remaining intervals, reducing timestamp-window quantization bias; `interval_samples` is their mean rounded to the nearest sample and `intervals` counts all eligible intervals. Confidence is the inlier fraction and measures interval consistency, not tempo correctness. This is an honest heuristic, not production beat/downbeat tracking, pitch analysis or LUFS measurement.

  The 240 BPM interval boundary rounds `sample_rate / 4` upward to a whole sample. At rates not divisible by four this excludes the next shorter interval, whose implied tempo is above 240 BPM; the 60 BPM boundary remains inclusive.

## Scene v3 scheduling and captured synchronization

`Scene.audio` declares output sample rate, mono/stereo output, named PCM-WAV assets, ordered tracks and manual word cues. V1/v2 reject the new key even when null or empty; their schemas stay frozen and migration is explicit. [Scene format](SCENE_FORMAT.md) is the authoritative wire contract. Frame boundaries map once through `FrameRate::frame_ticks_floor`, shared by scene validation and `SampleClock` floor conversion. Final output has exactly the floor-converted scene sample count; the ideal rational video terminal difference is less than one sample.

`TimelineAsset` factories return independent logical `Read+Seek+Send` cursors over admitted immutable bytes. `TimelinePlan` and `TimelineTrack` are independent of scene JSON. `TimelineSource` validates headers, source bounds, matrices, fades, count/active-track budgets and rate-conversion sizing before starting export. Source trim precedes looping and one continuous resampler; no rounded duration accumulates per loop. Nonloop EOF pads silence, excess output cuts at track end, and fades/mixing use output sample positions. Track order stays stable. Returned blocks may stop at track event boundaries even when the consumer requested more frames; only explicit `None` signals EOF. This keeps retained PCM/FFT state proportional to simultaneously active tracks. Defaults: 32 assets, 64 tracks, 16 active, 4 GiB/input, 16 GiB aggregate input bytes; these are resource budgets, never seconds limits.

An error or caught unwind during a timeline pull leaves that source terminal;
create a fresh source rather than continuing partially advanced tracks. This
includes panics from asset factories and cancellation callbacks. See the
targeted regression.

`TimelineSource::map_word_cues(track_id, source_cues)` projects authored metadata
from the admitted asset sample clock into absolute timeline samples. It applies
source trim, repeats cues on the continuous source loop clock, converts both
boundaries with exact rational ceiling, and clips the final partial repetition
at the track end. Nonloop cues also stop at the resampler's nearest-rounded
finite output length before silence padding. Trimmed words retain their supplied
text; collapsed intervals are omitted. This read-only API uses the actual
admitted source rate/length and does not advance PCM playback. Its returned
`WordCue` values can feed output-domain captions or rig cue authoring. The
`apply-track-cues` CLI command projects an explicit source-domain script into a
new scene using the same admitted track and immutable input snapshots:

```json
{"version":1,"track":"voice","cues":[{"text":"hello","start_sample":1000,"end_sample":1200}]}
```

Run `rve apply-track-cues scene.json --script source-cues.json --output mapped.json`.
An editable [silent track example](../examples/track-cues/README.md) includes
the scene, source file, cue script and expected sample intervals.
The output must be beside the scene assets and must not already exist. Mapped
cues are appended only after all existing cues so existing cue indices remain
stable; overlap or insertion before an existing cue is rejected. Empty results
are rejected. The output is revalidated before publication. This maps supplied
metadata rather than recognizing speech or determining audible filter onset.

For a source trim `[2,6)`, equal source/output rates and looped output track
`[3,14)`, source cues `cut=[1,4)` and `tail=[4,8)` map to
`cut=[3,5), tail=[5,7), cut=[7,9), tail=[9,11), cut=[11,13), tail=[13,14)`.
Candidate visits are limited by `max_cues` before loop traversal, and repeated
text must fit `max_cue_text_bytes`; very long repetition requests fail instead
of allocating duration-sized metadata. Gain/fades do not remove metadata.
Ceiling is an authored timestamp policy, not a guarantee of audible onset
through the resampler's FIR transient and not speech recognition.

`rve apply-subtitle-cues scene.json --srt captions.srt --output mapped.json`
imports authored UTF-8 SRT blocks into the root audio sample clock. The strict
subset requires sequential indices starting at one, `HH:MM:SS,mmm -->
HH:MM:SS,mmm` timing lines, and nonempty text; LF and CRLF are accepted, and
multiline text remains one cue. Markup is retained literally. Both boundaries
use integer ceiling to avoid anticipating the authored timestamp; collapsed,
overlapping or out-of-scene cues fail. For example at 44,100 Hz the 1 ms and
3 ms boundaries map to samples 45 and 133. Input is bounded to 1 MiB, and
existing cues must precede the imported cues so their indices remain stable.
Output is validated and exclusively created beside scene assets. This is
subtitle-block import, not speech recognition or automatic word segmentation.

Use `--offset-samples N` to shift every imported boundary by the same signed
number of samples on the **output** audio clock, after millisecond conversion.
For example, `--offset-samples 48000` moves the imported cues one second later
at 48 kHz; `--offset-samples -48000` moves them one second earlier. Omission
means zero, preserving the existing import behavior. Negative positions,
overflow, overlap with existing cues and intervals beyond the scene fail the
whole operation without publishing an output. Existing cues and their indices
remain unchanged. The option does not shift audio, infer synchronization, or
update any previously authored cue bindings.

Project audio inputs are streamed into owned disk snapshots and hashed from the bytes used by decoding, avoiding whole-file PCM/input vectors. Existing input paths and snapshots receive output-overwrite protection; individual logical readers do not rely on shared OS file-clone seek positions. Existing hostile concurrent filesystem replacement limits remain documented by the project boundary.

Silent MP4 and PCM16 WAV can be published as separate files with a manifest-last completion contract. This does not make the multiple-file publication atomic. Historical sync checks record their tested scope.

## WAV and cancellation

Synchronous `rve render` supports the opt-in `--pcm16-exact` policy when both
`--audio-output` and `--sync-manifest` are supplied. It maps finite floats to
signed PCM16 with a 32768 scale, nearest rounding and saturation; thus an
unchanged decoded PCM16 sample re-encodes to the same integer code, including
both endpoints. Values outside `[-1,1]` are still counted as clipped. The
manifest records `audio.pcm16_quantization: "exact-codes-v1"` for this option.
Existing exports retain their historical 32767-scale mapping and manifest;
jobs and MCP do not expose the new option. Mixing, gain, fades, resampling,
lossy inputs and 24/32-bit sources can alter samples before quantization, so
this policy is not a general lossless-audio claim.

`WavSource<R:Read+Seek>::new` reads PCM integer8/16/24/32-bit or float32 RIFF WAV in bounded blocks; unsupported formats, truncation and nonfinite PCM fail. Explicit `WavSource::new_with_rf64` also accepts the engine's PCM16 RF64 subset with a 28-byte `ds64` chunk and no size table, including 64-bit sample seeking; other RF64 formats remain unsupported. Header scans, sample framing and physical extents are bounded and validated. Default `AudioLimits` rejects inputs above 4 GiB; an explicit larger caller-supplied limit is required. Project snapshots and timelines remain RIFF-only by default; the explicitly bounded local CLI render opt-in is described in [RF64 CLI input](RF64_CLI_INPUT.md), while the frozen MCP contract stays unchanged. Project snapshots copy, hash and fully validate inputs on disk before use, so large files incur corresponding disk and time costs. `seek_sample` rejects padded RIFF storage such as 24 valid bits in 32 stored bits, whose upstream hound seek stride would be wrong. `WavSink<W:Write+Seek>` writes PCM16 RIFF through a fixed 64 KiB internal buffer, clips only during explicit quantization and counts clipped scalar samples. Output block positions must be contiguous. `pcm16_wav_data_bytes` retains the RIFF size check. The known-length `export_wav_exact` instead validates the u64 payload size and automatically chooses RF64 when RIFF cannot hold it; smaller output remains byte-identical to the existing RIFF path. Local CLI bundle export and local CLI jobs use the known scene length; the frozen agent/MCP path retains its prior RIFF bound. A 4 GiB sparse RF64 extent passed native metadata and endpoint-seek decoding, but has not established sustained long-file writing or broad player compatibility. Symphonia RF64 input is not claimed. RF64 PCM reads use an 8 KiB temporary byte buffer rather than a second allocation proportional to the returned block; an eight-test WAV selection includes multichannel chunk-boundary equivalence with RIFF.

RIFF input admission also enforces the container's declared size: the header and
data chunk must fit within that extent, which itself must fit in the physical
file. A bounded pre-scan walks at most 65,536 top-level chunk headers, rejects
duplicate format chunks and invalid per-channel block alignment, and requires
the decoder to select the same data chunk. The locally patched hound reader
handles odd-chunk padding, extended `fact` payloads and extended PCM format
tails consistently with the pre-scan. Other unsupported WAV variants may still
be rejected; the patch does not certify arbitrary malformed files.
Physical bytes after a complete RIFF container are allowed but are not part of
its audio data; malformed files that previously relied on ignoring the RIFF
size or chunk boundaries are rejected.

RF64 reads poll cancellation between their 8 KiB chunks and once after the last
chunk, then seek back to the
start of a partially read block on cancellation or an I/O error. A
failed underlying seek prevents rollback and permanently invalidates that source
instead of allowing a later misaligned read. RIFF decoding polls every
1,024 scalar samples and after the final sample. After a partial read, failed
sample validation or cancellation it reconstructs the reader before seeking
back to the block start, since Hound advances its internal counter even when a
sample read fails. If recovery fails or the input uses unsupported padded seek
storage, the reader rejects later pulls instead of returning shifted audio.
For RIFF and RF64 alike, an I/O failure during an explicit sample seek also
invalidates that source because the underlying cursor may already have moved.
If a custom reader, seek operation or cancellation callback unwinds, the panic
continues to the caller and the WAV source becomes terminal. Catching that panic
does not permit later reads or seeks; reopen the immutable input instead.
Cancellation before any scalar read leaves padded inputs usable. Arbitrary
custom sources retain their own cancellation and recovery behavior.

`export_wav` pulls one block at a time and checks an `AtomicBool` before/after source pulls and before publication. Cancellation/error removes its exclusively created same-directory partial file. Hound finalization explicitly flushes the buffer and propagates errors; finalized data is then synced and hard-linked to the destination without overwriting an existing/racing file; no parent-directory durability guarantee is claimed. Cancellation is cooperative at block boundaries and does not interrupt an in-flight custom source call. A test cancels after three blocks have been written and proves that no final/partial remains; an existing output remains unchanged.

Default resource limits (callers can deliberately supply different budgets):

| Resource | Default |
|---|---:|
| channels / sample rate |16 /384000Hz|
| public PCM block / maximum FFT size |16384 /65536frames|
| input file bytes |4294967296|
| optional decoded packet frames / encoded packet bytes |65536 /1048576|
| cue count / aggregate UTF-8 bytes |100000 /1048576|
| one cue text |1024UTF-8 bytes|
| mix inputs per call |256|
| retained beat onsets / resampler output queue |64 /4blocks|

Resampling buffers depend on bounded channel counts, rates and chunk size. FFT buffers depend on the configured FFT size.

## Optional decoder

`--features decode` enables `SymphoniaSource::open(local_path,limits)` and `open_reader(reader,limits)` using the actual published0.6.1 API. The reader form measures a seekable Send reader from its full extent and rewinds it; the caller is responsible for keeping those bytes stable during decoding. It accepts the existing timeline reader type. With the `audio-decode` feature enabled on the project, CLI or MCP app, captured compressed inputs can be used by scene timelines. Upstream defaults are off; only PCM/WAV, FLAC, MP3, Vorbis and Ogg components are built. An absent provable allocation bound or changing sample rate/channel count is an error. FLAC uses STREAMINFO, MP3 uses the pinned decoder’s fixed buffer size and Ogg Vorbis uses its identification header when the demuxer does not declare a bound. Metadata tag/visual budgets and retained packet/block budgets are set; failures propagate instead of skipping packets. Upstream demuxer/decoder internal allocations are not fully certified by these wrapper checks. Use separate admission/sandbox policy for hostile compressed media until that gate is addressed.

FLAC STREAMINFO bounds the decoder allocation and a declared native frame count is checked at EOF. MP3 requires a budget covering the decoder’s 1,152-frame buffer. For Xing/LAME-tagged MP3 with declared frame count and delay/padding, the decoded count is checked at EOF. Ogg Vorbis uses the identification header for its allocation bound. Unknown compressed-audio lengths and general padding require separate evaluation. Symphonia provides decoding. Historical fixture results record tested inputs and scope.

For local RIFF/WAVE input, the open file is first checked by the strict `WavSource` header parser for supported PCM encoding and complete sample/channel framing. Its declared sample-frame count must match complete Symphonia output. Truncation and premature EOF fail. Other enabled formats retain normal successful EOF behavior when length is unknown.

The default graph remains permissively licensed. The optional, unmodified Symphonia0.6.1 family is deliberately allowed under MPL-2.0 with exact package scope; [third-party audio notice](THIRD_PARTY_AUDIO.md), [retained MPL text](licenses/Symphonia-MPL-2.0.txt) and ADR0008 record source/notice obligations. A distributable decode-enabled release still needs the matching covered-source availability record. RustFFT SIMD uses Rust intrinsics; rubato's sole upstream inline-assembly prefetch is removed by the [documented vendor patch](../vendor/RUBATO_PATCH.md). No native exception is added.

## Working original example

```sh
# All build caches and temporary files stay on the selected work volume; the output directory must be new.
./cargo run --release -p rve-audio --features decode --example original_audio -- research/evidence/audio-another-demo
```

The independently authored example generates480000 mono source sample frames at 48 kHz: a440Hz tone plus decaying2100Hz attacks every24000samples (designed120BPM). It maps mono to stereo with weights1.0/0.7, applies sample-position fades, converts to44.1kHz, exports PCM16, rereads the complete WAV through hound and optional Symphonia, analyzes fixed1024-frame windows and writes six manual Turkish word cues. Only bounded PCM blocks are retained; the fixed10s demonstration retains20 onset indices for its small JSON report.

Historical example measurements record the execution scope.

## Optional compressed scene inputs

Build the CLI or MCP with `--features audio-decode` (combine with `gpu` if needed). The project copies each input into its existing private, disk-budgeted immutable snapshot and fully decodes compressed inputs for validation. Timeline admission counts actual decoded samples with cancellation checks between pulls, rather than relying on estimated codec durations. WAV keeps its strict existing path. Source trim and looping use exact source sample positions; short loops cache at most one bounded block, while larger compressed loops reopen and decode from the beginning for each backward seek. This can be expensive for long source offsets. Cancellation now propagates through timeline activation, resampling and loop replay, and is checked between decoder packets and bounded pulls; an individual decoder, file or DSP call is not preempted. A failed, cancelled or unwinding `SymphoniaSource` or `ResampledSource` pull is terminal because a packet or source samples may already have been consumed without a committed output block. Catching a caller reader or cancellation callback panic requires reopening the decoder before another pull. A focused FLAC loop-replay cancellation test exercises `export_wav` and confirms that neither the destination nor its temporary file remains. Codec errors, malformed files, general compressed timing and hostile decoder allocation are not certified.

Historical compressed-scene checks record fixture, decoder and timing scope.

## Bounded CLI analysis of a scene mix

`rve analyze-audio SCENE [--max-samples N] [--fft-size N]` opens the scene
through normal project validation and immutable audio snapshots, then analyzes a
prefix of the actual root mixed timeline. Its JSON contains the project content
hash, per-channel RMS/peak, source and analyzed sample-frame counts, `complete`,
FFT window/hop, detected onset **window starts**, total/omitted onset counts and
the existing bounded tempo heuristic. Channels are averaged for spectral
analysis; opposite-phase channels can cancel. The final partial window is
zero-padded. These timestamps are not exact transients, and neither a beat grid
nor lyric timing is inferred or written back to the scene. Confidence measures
interval consistency, not probability of correctness.

The default prefix budget is 28,800,000 sample frames; callers can select
1–100,000,000. FFT size must be a power of two from 16 to 65,536. At most 256
onset timestamps are returned, with the total and omitted counts retained; the
beat heuristic retains its last 64 onsets. PCM pulls, window storage and output
are bounded independently of timeline duration. `complete` compares the analyzed
prefix to the known timeline length; it does not assert detector accuracy. Normal
project opening may still validate and snapshot the complete source assets, and
a scene with an audio-driven visual may prepare its own envelope; the analysis
prefix limit does not bound that existing admission work or decoder allocation.
The same analysis is available through opt-in `inspect_project.audio_analysis`
as described in MCP.md. It does not automatically synchronize playback.

```sh
rve analyze-audio examples/bauhaus-recipes/primary.scene.json --max-samples 480000 --fft-size 1024
```

Historical analysis checks record the source and signal scope.