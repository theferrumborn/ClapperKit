# Native authoring and editorial commands

## Choosing and compiling an episode

The editable [short plan](../examples/short-plan/choice-plan.json) uses stable cast IDs and local dialogue timing. The [choice graph](../examples/short-plan/choices.json) maps audience actions to specific shot IDs. Its shared scene is a timing fixture. The action descriptions are staging notes for an animator.

```sh
cd examples/short-plan
rve story-route choice-plan.json choices.json
rve story-route choice-plan.json choices.json --pick A --output selected-a.json
rve short-plan inspect selected-a.json
rve short-plan timeline selected-a.json --output ending-a.timeline.json
rve short-plan subtitles selected-a.json --output ending-a.srt --speaker-names
```

Use a fresh sibling path for each plan and timeline to preserve relative assets. The first command reports available choices. Repeatable picks select a finite path. Dialogue uses half-open frame intervals measured from the beginning of its shot. The output SRT accumulates only the chosen shots.

## Motion and dialogue editing

```sh
rve group-entrance scene.json --layer headline --layer byline --start 4 --duration 10 --stagger 5 --from-x=-8 --fade --output staged.json
rve subtitle-sync voice.wav dialogue.srt --max-offset-ms 5000 --threshold-db=-36
rve subtitle-sync voice.wav dialogue.srt --max-offset-ms 5000 --threshold-db=-36 --output aligned.srt
rve caption-look scene.json --prefix subtitle- --suffix=-fill --preset shadow --fill '#fff4dc' --size 68 --output restyled.json
rve dialogue-cut voice.wav --threshold-db=-36 --min-silence-ms 800 --margin-ms 180 --protect 2.4:3.4 > decisions.json
rve dialogue-timeline scene.json decisions.json --format otio --output cut.otio
```

Use the first subtitle-sync invocation to inspect the estimated global offset before writing. It compares cue occupancy with audio activity. A repeating musical bed or continuous sound can mask speech. A new take with different pacing may need individual cue edits. For dialogue-timeline, choose the OTIO format for separate source ranges on video and audio tracks. Relink externally rendered RVE pictures in the receiving application. Audio references point to the original WAV. Recreate scene gain and panning in the receiving application when needed.

## Where each reference applies

| Sources | Decision in RustVideo |
|---|---|
| [ManimGL animation groups](https://github.com/3b1b/manim/blob/master/manimlib/animation/composition.py), [Manim Community groups](https://github.com/ManimCommunity/manim/blob/main/manim/animation/composition.py), [Motion Canvas sequence](https://github.com/motion-canvas/motion-canvas/blob/main/packages/core/src/flow/sequence.ts) | Ordered, overlapping entrances compile to editable native layer animations. The stagger is specified in frames. |
| [Remotion Sequence](https://www.remotion.dev/docs/sequence), [Theatre sheets](https://github.com/theatre-js/theatre/blob/main/packages/core/src/sheets/Sheet.ts), [p5 transform scope](https://p5js.org/reference/p5/push/) | Use local clocks, stable layer identities and scoped transforms. These projects also contain broader runtime APIs. |
| [MoneyPrinterTurbo](https://github.com/harry0703/MoneyPrinterTurbo), [NarratoAI short schema](https://github.com/linyqh/NarratoAI/blob/main/app/services/SDP/utils/short_schema.py), [ShortGPT editing prompt](https://github.com/RayVentura/ShortGPT/blob/master/shortGPT/prompt_templates/chat_video_edit_script.yaml), [MoneyPrinterV2](https://github.com/FujiwaraChoki/MoneyPrinterV2) | Split narration, shot actions and pipeline stages. A single authored plan feeds native timeline and SRT exporters. Social publishing and automated footage acquisition are outside this workflow. |
| [Fabric patterns](https://github.com/danielmiessler/Fabric/tree/main/data/patterns), [Anthropic skill creator](https://github.com/anthropics/skills/tree/main/skills/skill-creator), [Composio content research writer](https://github.com/ComposioHQ/awesome-claude-skills/tree/master/content-research-writer), [Instructor](https://github.com/567-labs/instructor) | Review hooks, check facts and exercise both endings in the writing skill. Typed Rust records and semantic validation check the board independently of the writing model. Instructor supplies a structured-output pattern. The author supplies the dramatic beats. |
| [LosslessCut segment formats](https://github.com/mifi/lossless-cut/blob/master/src/renderer/src/edlFormats.ts), [OTIO time ranges](https://github.com/AcademySoftwareFoundation/OpenTimelineIO/blob/main/docs/tutorials/time-ranges.md) | LosslessCut CSV serves simple cuts. OTIO carries track identity, rational time values and source in-points. |
| [Shotcut subtitle model](https://github.com/mltframework/shotcut/blob/master/src/models/subtitlesmodel.h), [Kdenlive subtitle model](https://github.com/KDE/kdenlive/blob/master/src/bin/model/subtitlemodel.hpp), [ffsubsync](https://github.com/smacke/ffsubsync) | Group editing and undo in the direct RVE editor, with a separate native CLI for estimating a constant cue offset. |
| [Ink choices and diverts](https://github.com/inkle/ink/blob/master/Documentation/WritingWithInk.md) | Native story-route resolves a validated directed acyclic graph against real shot IDs. Ink scripts, variables and looping narratives are outside the format. |
| [Lottie Web](https://github.com/airbnb/lottie-web), [Rough.js](https://github.com/rough-stuff/rough), [Mermaid](https://github.com/mermaid-js/mermaid) | Additional references for exchanging animation, stylized strokes and diagram layout. This change adds no new importers for these formats. |

GitHub API snapshot, 23 November 2026: ManimGL 96,866 stars, Manim Community 42,852, Remotion 75,191, Motion Canvas 20,165, Theatre.js 13,102, p5.js 24,415, MoneyPrinterTurbo 145,219, NarratoAI 11,913. The workflow choices above use specific upstream behavior. The star counts only document adoption at review time.

Among the additional projects, Ink showed about 5.0k stars and 1,560 commits, Rough.js 21.5k stars, Lottie Web 32.6k, and Mermaid 91.2k on their GitHub pages at review time. Ink's choice model addressed an immediate production problem and was implemented in this pass.

## Observed behavior on the release CLI

- The example's A path selected `door → bus` and ended with “Çıkışta seni ararım.” The B path selected `door → stage` and ended with “Çantama yer açar mısın?” Each produced its own native timeline and SRT.
- A two-shot 25 fps timing fixture compiled to 100 frames and rendered to a four-second AV1 file. This exercises the production path. The fixture contains a marker for timing review.
- A 12-second WAV with a known 600 ms displacement returned +600 ms. Silent and continuously active examples yielded insufficient evidence.
- The official OpenTimelineIO 0.18.1 Python reader loaded the release CLI's fractional-rate output. Both tracks had two clips and a total of 3003 ticks at 30000 ticks per second.
- For a two-layer entrance with a five-frame stagger, decoded preview pixels at frames 0, 9, 14 and 19 matched the expected position and visibility.
