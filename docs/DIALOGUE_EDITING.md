# Dialogue editing from the RustVideo CLI

For this checkout’s existing GPU/GIF/clip capabilities, build with `cargo build --locked --release -p rve-cli --features gpu,gif-decode,clip-decode`. The editing commands also work with default features. Examples below use the resulting `rve` on PATH. All six commands run in Rust. Rendered subtitle layers stay editable in the scene.

## Restyle captions and check the actual font

Run these commands from the directory containing the Duru episode’s editable project:

```sh
rve caption-look stil-proje.json --prefix subtitle- --suffix=-fill \
  --fill '#FFEDC4' --output duru-warm.json
rve caption-inspect duru-warm.json sinema-tr.srt \
  --layer subtitle-1-0-fill --lane-width 910 --max-cps 20 --max-lines 2
```

Use repeated `--layer ID` for exact selection or `--composition ID` to select inside one composition. `--font` takes a declared font ID. `--size`, `--max-width`, `--fill`, built-in `--preset` looks and configurable `--shadow` change native text properties. For scenes built with separate fill and shadow text layers, select both to resize them together; use the fill suffix to change only the foreground colour. Existing coordinates are retained, so preview a size change on long cues. For a single text layer, `--shadow --shadow-y 4 --shadow-blur 3 --shadow-color '#30212BCC'` replaces its effect chain. Scene outputs are new sibling files so linked media paths continue to resolve.

The inspection command takes plain UTF-8 SRT and a root text layer as the typography sample. Its JSON includes millisecond gaps, reading rate in Unicode graphemes per second, the renderer’s shaped width and actual visual line count at that width. It flags extra wrapping, overwide layout, excessive line count or speed, and cue ends past the project. Findings are review data. The measurement is local to the layer; camera transforms and foreground occlusion require a preview.

## Add subtitles to an existing project

For an uncaptioned scene that already declares your font, import ordinary native text layers from an authored SRT:

```sh
rve caption-add scene.json --srt dialogue.srt --output captioned.json \
  --font caption-semibold --size 68 --width 910 --baseline 1600 --leading 78 \
  --prefix dialogue --fill '#FFF1D9'
rve caption-look captioned.json --prefix dialogue- --shadow \
  --shadow-y 4 --shadow-blur 3 --shadow-color '#30212BCC' --output captioned-shadow.json
```

Choose the width and baseline for the actual canvas. The importer measures each authored line with the Rust renderer, centers the shaped bounds, and anchors the final line to the requested baseline. One- and two-line cues share this baseline. It uses the first frame timestamp at or after each SRT boundary, rejects collapsed or out-of-bounds cues, and appends new layers. Choose a fresh prefix when adding another track. These settings need no Python helper or external rendering process.

## Protect a reaction, audition a cut and apply it

```sh
rve dialogue-cut duru.wav --threshold-db=-36 --window-ms 10 \
  --min-silence-ms 500 --margin-ms 150 --protect 50.4:56.44 > decisions.json
rve apply-dialogue-cut duru.wav --edl decisions.json --output dialogue-trimmed.wav
rve dialogue-timeline duru-warm.json decisions.json --output duru-cuts.json
rve transition-render duru-cuts.json --backend cpu --output duru-cut.mp4
rve dialogue-timeline duru-warm.json decisions.json \
  --format lossless-cut-csv --output duru-cuts.csv
```

Set the threshold against the dialogue recording. Low-energy speech and a meaningful pause can both be quiet; mark protected time spans explicitly. The example protects the final question and vote. Repeat `--protect` for other reaction shots. `dialogue-cut` writes its JSON to stdout; choose a fresh destination when redirecting. Review the half-open `keep` ranges, measured in source sample frames. An edited decision list must keep `remove` as their exact complement and retain every protected interval. The separate WAV follows these exact samples. Keep the original WAV linked in the scene when building a synchronized video timeline.

The timeline command matches the source WAV digest, requires a single full-length untrimmed dialogue track and expands retained spans outward to video frame boundaries. This can retain a little more silence than the sample-exact WAV. It emits a version-4 native hard-cut timeline or CSV source segments in seconds. The current native timeline supports up to 64 clips. On fractional frame rates a cut that would change a clip’s sample length by one sample is rejected. The rendered picture and visible caption layers follow the source frame clock. A separate SRT sidecar retains its original timestamps and needs its own reconform for the shortened movie. Inspect the emitted frame count before starting a render subject to a duration limit.

## Related projects reviewed on 23 November 2026

| Source | What maps to RustVideo |
| --- | --- |
| [Subtitle Edit](https://github.com/SubtitleEdit/subtitleedit/blob/main/docs/features/subtitle-grid.md) | Per-cue width, gap and reading-rate inspection. |
| [Auto-Editor](https://github.com/WyattBlue/auto-editor/tree/master/skills/auto-editor) | Audio-activity-based cuts and margins. RustVideo exposes a per-channel RMS threshold and reviewable keep ranges. |
| [Drama Skills](https://github.com/zenstory-ai/drama-skills/tree/main/skills/short-drama-edit) | Preserve a listener’s reaction and narrative pause when adjusting an edit. Protected time spans implement this editorial decision. |
| [LosslessCut segment formats](https://github.com/mifi/lossless-cut/blob/master/src/renderer/src/edlFormats.ts) | Implemented interchange with its seconds CSV header and source segment ranges. |
| [OpenTimelineIO time ranges](https://github.com/AcademySoftwareFoundation/OpenTimelineIO/blob/main/docs/tutorials/time-ranges.md) | Native OTIO export preserves per-clip source ranges and separate video/audio tracks. Relink pictures in the receiving editor. |
| [Kdenlive subtitle model](https://github.com/KDE/kdenlive/blob/master/src/bin/model/subtitlemodel.hpp) | Direct RVE text inspector supports group edits with undo. |
| [Shotcut subtitle model](https://github.com/mltframework/shotcut/blob/master/src/models/subtitlesmodel.h) | Shift supported static root text layers together after checking their timing bounds. |
| [Olive ripple undo](https://github.com/olive-editor/olive/blob/master/app/timeline/timelineundoripple.h) | Older design reference for undoable time-range removal across tracks. |
| [ffsubsync](https://github.com/smacke/ffsubsync) | Native subtitle-sync estimates a constant offset using cue and audio activity, and can write a new SRT. |
| [MLT playlist](https://github.com/mltframework/mlt/blob/master/src/framework/mlt_playlist.h) | Reference for timeline split/join and source in/out bookkeeping. |
| [pysubs2 WebVTT handling](https://github.com/tkarabela/pysubs2/blob/master/pysubs2/formats/webvtt.py) · [subtp](https://github.com/mochi-neko/subtp) | Candidates for format fixtures and wider SRT/WebVTT import; subtp is written in Rust. |

These integrations use RustVideo’s own scene, text, audio and timeline implementations. The table distinguishes implemented behaviour from research candidates.
