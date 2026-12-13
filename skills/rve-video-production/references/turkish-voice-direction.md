# Directing a Turkish dialogue scene

Start with the model requested for the episode. For the Duru series the requested baseline is Gemini 3.8 Flash-Lite TTS on OpenRouter. Record the provider, exact model, voice ID per role, language, direction, take ID and source audio. Preserve cast identity across episodes. A change to the model or voice goes on the audition sheet before a full episode is generated.

## Audition the performance

Keep each line as a separately addressable track. Group the approved takes by performer, including a separate narrator role. For example, if Ada speaks on `home` and `key` while a narrator uses `intro`, run the following with a fresh stem directory.

```sh
rve audio-stems scene.json --dir voices --speaker Ada=home --speaker Ada=key --speaker Narrator=intro --pcm16-exact
cargo run -p rve-compose --example speaker_jaw -- scene.json voices/Ada.wav home key
```

Use the reported filenames if a name was sanitized. Feed [speaker_dialogue](../../../docs/COMPOSE_REFERENCE.md#audio) the same track IDs and the actor's blink, smile and grip keys. Pass the result to `Performance::perform` on the same frame clock. For a shot with its own clock, slice the keys at the cut and rebase their frame indices. Check a narrator-only pause, a return to the same speaker and any simultaneous lines. Each visible mouth follows its own voice. A mixed recording needs isolated takes for this workflow.

Use a real exchange where the listener's reply changes the meaning of the first line. Our [two-turn Turkish audition](../../../examples/voice-audition/openrouter-tr.json) is an OpenRouter request body, ready for the speech endpoint when synthesis is authorized. Ece announces a time change and Duru realizes it collides with an exam. Acting direction is a separate field. To compare the 3.8 Flash candidate, change only the model ID to `google/gemini-3.8-flash-tts`. Keep the voices, words, direction, playback level and device the same. Record which take the listener preferred and why. The sample request produces one continuous exchange. Separate takes give the editor independent pickup points.

Listen on phone speakers at equal loudness. Check the emphasis on “on bir”, the difference between a startled question and a hushed reply, breath before the second sentence and whether the friend on the phone remains recognizable. Test a whispered aside or an interrupted laugh on a line that calls for it. With Eleven v4 use documented audio tags. With Gemini on OpenRouter place delivery notes in `instructions`. Check that directions are never spoken aloud. A clean waveform can still contain a poor performance.

## Edit from the approved recording

1. Keep human/AI dialogue, room tone, score and effects on separate tracks until the listening pass. Leave the listener's reaction in the cut. Record planned pauses and verify the result in the scene.
2. Keep the approved WAV or PCM takes as project inputs. Assemble their actual lengths with RustVideo. The CLI reports source take spans including internal silence. For word-level captions, obtain aligned words from the approved audio or mark phrase boundaries by ear. Listen around the word “bir” and both sides of the cut. Character counts are unsuitable for locating a spoken syllable.
3. Preview one- and two-line subtitles on a phone at the intended frame rate. Check names, punctuation and speaker turns against the actual recording. Open the delivered MP4, listen to the quietest reply and check its last syllable against the next cut.

## Evidence and scope

- HyperFrames separates dialogue and performance direction and documents model choice and transcription in its [17 November TTS skill revision](https://github.com/heygen-com/hyperframes/blob/6115945cf4e6/skills/media-use/audio/references/tts.md).
- ElevenLabs' [10 November TTS skill](https://github.com/elevenlabs/skills/blob/0364bb791628079c37d5ab5ae7a8d6c24c503f36/text-to-speech/SKILL.md) and [13 November transcription skill](https://github.com/elevenlabs/skills/blob/1d84076319721b3e0b3c8189c76e91a0d859d9d4/speech-to-text/SKILL.md) give provider-specific generation and alignment workflows.
- Zenstory's [22 November edit skill](https://github.com/zenstory-ai/drama-skills/blob/83c28c6bd822/skills/short-drama-edit/SKILL.md) connects the cut to the action and the listener's response. Remotion's [23 November captions skill](https://github.com/remotion-dev/remotion/blob/4664bd64e636/packages/skills/skills/remotion-captions/SKILL.md) uses timed text to drive the display.
- OpenRouter documents how each turn can carry its own voice and delivery instruction, and lists supported response formats. [Speech endpoint and multi-speaker input](https://openrouter.ai/docs/guides/overview/multimodal/tts)

## Assemble locally with RustVideo

The saved five-take example describes the raw API responses from Kırmızı Kayıt at their recorded 24 kHz mono format. From the repository root, use fresh output names:

```sh
rve speech-assemble artifacts/kirmizi-kayit/audio/takes-pcm.json --output dialogue-24k.wav > take-spans.json
```

For WAV inputs, replace the whole `pcm16le` object in each take with `"wav": "take-01.wav"`. All takes share a sample rate and channel count. Pauses are specified in milliseconds, and returned intervals use sample frames. A multi-speaker API recording is one take: use alignment or editorial listening to split it into turns. Keep a single-take receipt for the full exchange until those boundaries have been measured.

For the [two-turn request](../../../examples/voice-audition/openrouter-tr.json), place the returned Gemini 24 kHz mono PCM16LE stream beside the [matching manifest](../../../examples/voice-audition/takes.json) as `exchange.pcm`. Run `rve speech-assemble examples/voice-audition/takes.json --output audition.wav`. This wraps the take at the original rate and works offline once the recording exists.

## Prepare, compare and time a revision

```sh
rve speech-request examples/voice-audition/cast-and-turns.json
rve speech-request examples/voice-audition/cast-and-turns.json --turn duru-reply
rve speech-request examples/voice-audition/elevenlabs-dialogue.json --provider elevenlabs
rve speech-audition candidate-a.wav candidate-b.wav --gap-ms 1000 --output compare.wav
```

The first three commands print the request body locally. Choose account-accessible ElevenLabs voice IDs in the cast sheet before sending. Speech direction goes in Gemini instructions. For ElevenLabs, choose the appropriate audio tags for the turn. Inspect the generated body when switching providers. For the listening comparison, use two recordings of the same words at the same sample rate and channel count. The comparison preserves timing, matches active RMS and reports segment boundaries. Judge the acting by listening. Listen for differences in the onset of “On bir mi?” and the pause before the second sentence.

```sh
rve speech-captions examples/voice-audition/alignment/example-receipt.json examples/voice-audition/alignment/map.json --max-words 5 --output comparison.srt
rve speech-captions examples/voice-audition/alignment/example-receipt.json examples/voice-audition/alignment/map.json --format words --track voice --output words.json
rve apply-track-cues scene.json --script words.json --output scene-timed.json
```

The two JSON alignments are timing examples. For production, assemble the approved recordings, map each receipt source to its own Remotion caption array or Scribe word JSON, and use the actual assembled WAV as the scene track's source. Copy the approved receipt's `take_blake3` into the corresponding mapping entry alongside the alignment when accepting it. A later assembly can move the same recording by changing the pauses. Re-running `speech-captions` translates each word into the new edit clock. Re-recording the same line requires freshly reviewed alignment and updating its fingerprint. An old mapping without fingerprints can still import timings but cannot detect a replaced waveform.

## Inspect take artifacts

After saving several takes of the same line, inspect their technical observations before listening:

```sh
rve speech-take-review candidate-a.wav candidate-b.wav candidate-c.wav
```

The report identifies silent or quiet recordings, full-scale samples and isolated impulse candidates with sample and channel positions. The candidate rule marks one high sample surrounded by quiet neighbors. Listen around each marked instant because an intentional transient can also satisfy it. A full-scale sample is a potential clipping indicator rather than proof of distortion. Use `speech-audition` to compare performance at matched active RMS after reviewing these observations. Stickman Shorts similarly generates multiple recordings and inspects artifacts before selecting a take. [Voice take implementation](https://github.com/SyedBahjat/claude-stickman-shorts/blob/2fb64aa5c3e8/scripts/audio/voice_takes.py)

## Replace one dialogue take and compare caption looks

BaoCut's editable transcript, voice and subtitle layers inform the following
reversible RustVideo workflow. Work with individual source takes. In this
example the replacement WAV is inside the original manifest directory and has
the same sample rate and channel count. Take numbers start at one.

```sh
rve line-edit artifacts/kirmizi-kayit/audio/takes-pcm.json \
  --take 2 --wav 02-Duru.wav \
  --output artifacts/kirmizi-kayit/audio/takes-revised.json
rve speech-assemble artifacts/kirmizi-kayit/audio/takes-revised.json \
  --output artifacts/kirmizi-kayit/audio/dialogue-revised.wav > revised-spans.json
```

Use `--text` when the actual words change. The manifest keeps pauses and all
other takes. `line-edit` reports how far later takes move on the sample clock.
Its sequential assembly has no inter-take overlap. Rerecording a take requires
a new alignment and fingerprint. Update the mapping and run `speech-captions`
again with the new assembly receipt before changing the scene. Earlier approved
manifest, sound and scene files remain available for comparison.

For direct RVE scenes with existing timed subtitle layers, create two fresh
style variants from the same scene. Select real layer IDs from the project and
substitute the desired output paths:

```sh
rve caption-look scene-timed.json --prefix subtitle- --preset shadow --output captions-shadow.json
rve caption-look scene-timed.json --prefix subtitle- --preset outline --output captions-outline.json
```

The operations change the selected layers' look while their existing cue
timings remain in the scene. Compare the same frames at phone size and listen
against the approved recording before choosing a look. For caption generation
from word timing, use the `speech-captions` and `apply-track-cues` steps above.
See [BaoCut](https://github.com/JimLiu/baocut) and the
[Remotion captions skill](https://github.com/remotion-dev/skills/tree/main/skills/remotion-captions)
for the source workflows.

Strict pixel canvases restrict filtering. Use a compatible text treatment there, or place the styled subtitle on a standard overlay outside the strict pixel composition.

For drawn 2D dialogue with independently authored mouth layers, apply timed mouth-shape intervals with the [Rhubarb-format mouth cue workflow](../../../examples/mouth-cues/README.md). Keep the original cue JSON with the matching take. Choose layer artwork that corresponds to each supplied Rhubarb shape, and place the take using the scene or composition clock. The conversion preserves the source timestamp until it selects the first frame at or after the cue boundary. Inspect mouth poses against the actual spoken audio. A cue file contains authored or externally derived timing, so assess its correctness by listening.

For a manual correction on the actual Turkish take, mark mouth regions while listening to the isolated recording and export a standard Audacity label track. For example, in “On bir mi?” pay attention to the brief lip closures around *b* and *m*. Give stops a visible closure when the shot duration and frame rate allow it. A waveform is useful for locating a pause; choosing the mouth drawing requires listening and reviewing the face. Use the [region-label example](../../../examples/mouth-cues/README.md#adjust-poses-while-listening) on the selected take and regenerate only the affected character scene.

When music masks a spoken line, first mark the line's entrance, meaningful pauses and the last consonant on the approved take. Use the [editable ducking study](../../../examples/archive-cut/README.md#lower-a-background-bed-under-a-line) to lower the music before the entrance and return it after the line. If two lines belong to one thought, audition the hold across their pause before adding another ramp. Compare the voice alone with the summed mix at the same listening level and check that the bed's rhythm continues through the recovery.
