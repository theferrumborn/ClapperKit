# CLI command reference

The one-page index of what the `rve` binary can do, grouped by the job being
done. It is the first file to read before concluding that a command does not
exist. Flags and arguments are in `rve <command> --help`.

`rve commands` prints this page; `rve commands TOPIC` prints the section whose
heading contains TOPIC (for example `render`, `audio` or `import`). A unit test compares the table with the binary’s command tree and catches both
missing and stale commands, accounting for feature and platform gates.

Leaf-command help includes an `Effect:` declaration, and the clap-tree guard
checks command descriptions, argument help and these declarations. A declaration
uses `new`, a `replace` form or `reports only` to state the effect. Conditional
commands name each applicable behavior. The **Effect** column uses three words:

- **new**: writes the file or directory you name (`--output`, `OUTPUT`, `--dir`)
  and leaves its inputs unchanged.
- **replaces**: rewrites an existing file in place.
- **reports**: prints JSON or text on stdout without publishing an output file.
  Input snapshots or internal cache directories may still be created.

## Quick path

From nothing to a rendered video in five commands:

```sh
rve motion init project/ --template title --style paper
rve motion compile project/motion.json --output project/scene.json
rve validate project/scene.json
rve preview-sheet project/scene.json --range 0..90 --count 4 --columns 4 --output sheet.png
rve render project/scene.json --output out.mp4
```

Look at the preview sheet before the full render. The motion document fields
are in [MOTION_REFERENCE.md](MOTION_REFERENCE.md) (`rve motion reference`);
scene fields are described by `rve explain PATH`.

## Create a project

| Command | What it does | Effect |
|---|---|---|
| `rve motion init` | Creates a ready-to-compile motion project with the bundled font, from a template and colour style. | creates motion.json and may replace existing font assets; concurrent writers may race |
| `rve motion templates` | Lists the built-in motion templates and styles. | reports |
| `rve motion spec` | Prints the machine-readable `motion.json` spec or a llama.cpp/ollama-compatible GBNF constrained-decoding grammar (`--gbnf`). | reports |
| `rve motion from-md` | Converts a structured Markdown script (`##` scenes, `>` quotes, `-` bullets, code blocks, `[3d:stage]`) into an editable `motion.json`. | creates or replaces motion JSON |
| `rve project` | Group: create a scene project, bring media in, audit and package it. | - |
| `rve project new` | Creates an editable scene with licensed local font assets in DIRECTORY (`--style`, default `flat-vector`). | new directory |
| `rve project import-media` | Copies a PNG, SVG or supported AV1/MP4 into the project and adds it as a layer. | new sibling scene and created or reused media file |
| `rve project inputs` | Audits declared font, visual and audio inputs as versioned JSON. | reports |
| `rve media` | Group: pack native animation assets and create scenes that reference them. | - |
| `rve media pack-png-sequence` | Packs ordered PNG files into one reproducible `.rvepng` animation asset. | new |
| `rve media scene` | Creates an editable scene that references an animation asset; the output's parent directory is the asset root. | new |
| `rve canvas-init` | Creates a blank Canvas command document. | new |
| `rve cue-init` | Creates a blank named-cue document. | new |

## Author from a motion document, storyboard or recipe

| Command | What it does | Effect |
|---|---|---|
| `rve motion` | Group: author and compile motion graphics into native scenes. | - |
| `rve motion reference` | Prints the motion field reference, or the section matching TOPIC. | reports |
| `rve motion inspect` | Validates and summarizes a motion document, including lint warnings; supports `--variables` and non-destructive `--overrides`. `--output` only resolves the asset root. | reports |
| `rve motion compile` | Compiles motion JSON into a native scene with optional `--variables` and non-destructive `--overrides`; the output defaults to INPUT with a `.scene.json` extension. | creates or replaces scene |
| `rve motion compile-timeline` | Compiles a motion recipe into isolated scenes and a shader-transition timeline. | new timeline and scenes |
| `rve compose` | Group: the code-first storyboard IR. | - |
| `rve compose inspect` | Validates a storyboard and summarizes its shots. | reports |
| `rve compose storyboard` | Compiles storyboard JSON into a renderable scene; the output defaults to INPUT with a `.scene.json` extension. | creates or replaces scene and optional PNG sheet |
| `rve compose report` | Writes an acceptance report for a compiled storyboard, its scene and its video. | creates or replaces output |
| `rve compositions` | Group: parameterized compositions from a registry. | - |
| `rve compositions list` | Lists registered composition IDs and their input property declarations. | reports |
| `rve compositions inspect` | Resolves props and reports the compiled metadata. | reports |
| `rve compositions compile` | Compiles one variant to an editable scene. | new scene |
| `rve compositions plan` | Validates a bounded set of variants. | reports; `--output` writes a new job plan |
| `rve canvas-compile` | Compiles a bounded Canvas 2D command document into a native scene. | new scene and optional source record; --dry-run reports |
| `rve canvas-configure` | Edits Canvas dimensions, clock or background. | new document |
| `rve canvas-motion-upsert` | Adds or replaces one named Canvas draw motion. | new document |
| `rve canvas-motion-remove` | Removes one named Canvas draw motion. | new document |
| `rve canvas-motion-batch` | Applies a JSON array of named Canvas motion edits atomically. | new document |
| `rve canvas-inspect` | Lists emitted Canvas draw labels and motion-binding identity. | reports |
| `rve canvas-fingerprint` | Reports the Canvas command hash that the edit commands require as `--expected-commands-hash`. | reports |
| `rve short-plan` | Group: inspect timed shot plans and export timelines, subtitles or Fountain screenplays. | - |
| `rve short-plan inspect` | Checks cast, shot ranges, dialogue timing and source scene compatibility. | reports |
| `rve short-plan timeline` | Writes a version-4 hard-cut timeline beside the plan. | new |
| `rve short-plan fountain` | Exports the selected shot order as a UTF-8 Fountain screenplay. | new |
| `rve short-plan subtitles` | Writes a timed SRT sidecar beside the plan. | new |
| `rve story-route` | Resolves an audience vote into a selected short plan, or lists the pending choices. | reports; `--output` writes a new plan |
| `rve storyboard-segments` | Lists contiguous shot segments on a validated short plan. | reports |

### Style recipes

| Command | What it does | Effect |
|---|---|---|
| `rve styles` | Group: inspect styles and compile declarative recipes into ordinary scenes. | - |
| `rve styles list` | Lists the palette presets, or the versioned catalogue with `--catalogue-version 2`. | reports |
| `rve styles schema` | Prints a versioned authoring-input or catalogue-output contract (`--kind`). | reports; `--output` writes a new schema file |
| `rve styles compile` | Expands a definition and a request (content, theme, timing) into a scene. | new scene |
| `rve styles recompose` | Verifies the prior compile report and scene, then publishes a standalone scene from a new definition and request. | new scene |
| `rve styles storyboard` | Prepares independently faded image and caption storyboard shots. | new definition |
| `rve styles line-chart` | Prepares a data-domain line chart with reveal and timed markers. | new definition |
| `rve styles multi-line-chart` | Prepares a shared-domain chart with independently revealed series. | new definition |
| `rve styles isometric` | Prepares an isometric extrusion layout. | new definition |
| `rve styles cutouts` | Prepares independently held image rotations around local pivots. | new definition |
| `rve styles orbital` | Builds the orbital HUD with percent labels derived from its channel values. | new |
| `rve styles captions` | Prepares 1 to 16 independently timed caption panels. | new definition |
| `rve styles caption-safe-area` | Maps a caption layout into a normalized safe area. | new layout |
| `rve styles caption-cues` | Binds root word cues to caption request text and frame events. | new |
| `rve styles caption-srt` | Appends SRT blocks and binds them to caption cue windows. | new |
| `rve styles caption-reading` | Checks full-opacity caption holds against a reading-rate limit. | reports |
| `rve styles fit-captions` | Fits a caption scene's text within each moving panel. | new |
| `rve styles bind-spectral-events` | Applies spectral event suggestions (from `rve analyze-spectral-onsets`) to recipe events. | new request |
| `rve styles theme` | Changes colour tokens of one managed recipe instance. | replaces SCENE and may write an immutable recipe source; unchanged themes report only (guarded by `--expected-hash`) |
| `rve styles instance` | Group: a managed recipe instance inside a host scene. | - |
| `rve styles instance attach` | Adds a recipe to an existing host scene. | replaces SCENE and may write an immutable recipe source (guarded by `--expected-hash`) |
| `rve styles instance compose` | Recompiles one verified instance without touching other host content. | replaces SCENE and may write an immutable recipe source (guarded by `--expected-hash`) |
| `rve styles instance detach` | Removes the instance receipt and keeps the visual graph. | replaces SCENE (guarded by `--expected-hash`) |
| `rve styles whole` | Group: a scene owned entirely by one recipe. | - |
| `rve styles whole verify` | Verifies the scene against its stored recipe source. | reports |
| `rve styles whole compose` | Replaces a verified whole scene with a new recipe. | replaces SCENE and may write an immutable recipe source (guarded by `--expected-hash`) |
| `rve styles whole detach` | Removes recipe ownership; the original source is not required. | replaces SCENE (guarded by `--expected-hash`) |

## Inspect and lint

| Command | What it does | Effect |
|---|---|---|
| `rve commands` | Prints this page, or the section matching TOPIC. | reports |
| `rve validate` | Parses the scene, validates local assets and checks text paint work for the selected backend (default `auto`). Passing does not prove a frame renders. | reports |
| `rve lint` | Lints scene structure and likely authoring mistakes without rendering. | reports |
| `rve camera-probe` | Measures continuous-camera motion, abrupt jumps, hard-cut layer turnover and static holds without rendering. | reports |
| `rve inspect` | Describes the scene, asset identity, capabilities and the `content_hash` that `--expected-hash` commands require. | reports |
| `rve inspect-frame` | Lists active composition and layer clocks at one frame without rendering. | reports |
| `rve explain` | Describes one scene-schema field by dotted path, for example `layers.transform.x`; an empty path lists the root fields. | reports |
| `rve schema` | Prints the versioned scene JSON Schema. | reports; `--output` creates or replaces a schema file |
| `rve import-source-inspect` | Shows the source provenance record of an imported scene. | reports |
| `rve staging-review` | Checks normalized staging and protected composition regions of a plan. | reports |
| `rve palette-review` | Reviews contrast between a foreground and a background colour. | reports |
| `rve continuity-check` | Reviews declared character and prop state at consecutive shots. | reports |
| `rve editorial-compare` | Compares documented editorial observations for two revisions of one brief. | reports |
| `rve text-fit` | Measures text ink and suggests a font size. | reports |
| `rve vector-cues` | Reports vector reveal endpoint frames and their audio sample positions. | reports |
| `rve timecode` | Converts between frame indices and SMPTE timecode labels. | reports |
| `rve interpolate` | Evaluates a numeric interpolation. | reports |
| `rve interpolate-string` | Interpolates numeric templates or CSS colours. | reports |
| `rve spring-sample` | Evaluates an analytic spring at a frame. | reports |
| `rve spring-settle` | Estimates the frame at which a spring settles within tolerances. | reports |
| `rve signal-sample` | Evaluates a native signal graph at an integer or rational subframe. | reports |

## Edit a scene

Every command here reads SCENE and publishes a new scene; the source stays
unchanged unless the Effect column says otherwise. Operation fields are in
[SCENE_EDIT.md](SCENE_EDIT.md).

| Command | What it does | Effect |
|---|---|---|
| `rve edit` | Applies a bounded typed edit request (`--ops`). | new sibling scene |
| `rve camera-orbit` | Prepares a 3D orbit camera edit request from a JSON specification; apply it with `rve edit`. | new edit request |
| `rve fit-text-box` | Fits geometrically static text into a box on its owning canvas. | new scene |
| `rve fit-text-boxes` | Fits 1 to 16 static text layers atomically. | new scene |
| `rve fit-image-box` | Fits a static PNG image in a box using its source aspect. | new scene |
| `rve fit-svg-box` | Fits a static SVG image using its source viewport. | new scene |
| `rve svg-explode` | Reconstructs a linked SVG as editable native vectors; the original asset is retained. | new sibling scene; --dry-run reports |
| `rve prepare-perspective-grid` | Adds a native moving perspective grid. | new scene |
| `rve group-entrance` | Schedules coordinated entrances for a sequence of layers. | new scene |
| `rve apply-layer-stagger` | Adds an ordered local-clock stagger to selected layers. | new scene |
| `rve cue-apply` | Applies named cue motions to a scene. | new scene; --dry-run reports |
| `rve cue-resolve` | Resolves a named motion cue sheet. | reports |
| `rve cue-rename` | Renames a cue and its references. | new cue sheet |
| `rve cue-shift` | Shifts all cue anchors by a frame count, keeping relative timing. | new cue sheet |
| `rve recanvas` | Publishes the scene on another canvas, nesting the original scaled to fit or cover. | new sibling scene |
| `rve platform-presets` | Lists the delivery canvas presets for `rve recanvas`. | reports |
| `rve fonts` | Group: declared project fonts. | - |
| `rve fonts prune-unused` | Removes font declarations that no font scope or text uses; font files are kept. | replaces SCENE (guarded by `--expected-hash`) |
| `rve miracle` | Group: decompose a frame into post-production layers and edit them. | - |
| `rve miracle inspect` | Lists layer paths, depth, content and world labels without rendering. | reports |
| `rve miracle pick` | Reports the topmost extracted layer at a pixel. | reports |
| `rve miracle decompose` | Renders one frame and writes a verified layer and depth bundle. | creates a directory; concurrent destination creation may replace files |
| `rve miracle edit` | Applies a local edit plan. | new sibling scene |

## Audio and captions

| Command | What it does | Effect |
|---|---|---|
| `rve analyze-audio` | Analyzes a bounded prefix of the root audio mix. | reports |
| `rve analyze-transients` | Suggests threshold crossings in the root audio mix. | reports |
| `rve analyze-spectral-onsets` | Suggests onset windows from per-channel spectral flux. | reports |
| `rve sfx-synth` | Synthesizes deterministic pure-Rust procedural SFX hits (including foley/ambient presets, `--takes` variations, `--loop` seam crossfade, `--pitch-end-hz` Doppler sweeps, and `--stereo`/`--pan`/`--distance`/`--reverb` spatialization), ambient music beds, or a frame-synced mono/stereo SFX cue track as PCM16 WAV. `--preset coin` makes one metal strike (340 ms, 2120 Hz by default). Schedule rebounds separately. | new WAV(s) |
| `rve audio-fx` | Applies pure-Rust voice filters (`radio`, `telephone`), sidechain ducking (`--duck-by`), or mono WAV mixing. | new WAV |
| `rve audio-stems` | Exports one time-aligned full-duration PCM16 WAV per track. Repeat `--speaker ROLE=TRACK` to export only assigned tracks, mixed in scene order per role. Each track ID can occur once. Roles are case-sensitive names of 1–96 UTF-8 bytes without surrounding whitespace, path separators, control characters or equals signs. Read `speaker`, `track_ids` and `file` from the grouped report. Filenames are sanitized and disambiguated. `--pcm16-exact` selects exact-code quantization. | new WAVs in `--dir`, no overwrite |
| `rve align-words` | Aligns transcript words against real speech and pause energy islands in a WAV file. | reports; `--output` writes a new JSON file |
| `rve speech-request` | Builds a text-to-speech request body (OpenRouter or ElevenLabs) from a cast and dialogue manifest; it does not send it. | reports |
| `rve speech-take-review` | Reviews candidate voice takes for clipping and isolated spikes. | reports |
| `rve speech-audition` | Makes a level-matched listening comparison of two WAV candidates. | new WAV |
| `rve speech-assemble` | Assembles recorded takes into one WAV with sample-accurate cue timings. | new WAV |
| `rve line-edit` | Replaces one take in a speech assembly and reports timing changes. | new manifest |
| `rve speech-captions` | Converts aligned words from speech takes into SRT or sample-clock word JSON. | new SRT or JSON |
| `rve dialogue-cut` | Plans silence cuts while keeping protected dialogue and reactions. | reports |
| `rve apply-dialogue-cut` | Applies a verified dialogue edit list to the audio. | new PCM16 WAV |
| `rve dialogue-timeline` | Maps retained audio ranges into a synchronized scene editing timeline. | new timeline |
| `rve subtitle-sync` | Estimates a global subtitle offset from dialogue activity. | reports; `--output` writes a new SRT |
| `rve caption-inspect` | Checks SRT reading rate, gaps, line wrapping and bounds using a text layer's font. | reports |
| `rve caption-add` | Adds editable, font-measured dialogue layers from SRT cues. | new scene |
| `rve caption-look` | Changes the look of selected caption layers. | new scene |
| `rve apply-subtitle-cues` | Appends SRT subtitle intervals to the root audio clock. | new scene |
| `rve export-subtitle-cues` | Writes the root audio word cues as subtitles. | new SRT or WebVTT |
| `rve apply-track-cues` | Projects source word cues onto an audio track. | new scene |
| `rve apply-karaoke-cues` | Builds karaoke text and bindings from word cues. | new scene |
| `rve mouth-cues` | Applies mouth-shape intervals to root layers. | new scene |
| `rve apply-rig-cues` | Appends root-rig acting keys at word-cue boundaries. | new scene |
| `rve apply-rig-cue-transitions` | Transitions root rig states smoothly over set durations after word cues. | new scene |
| `rve apply-instance-rig-cues` | Binds root audio cues to a nested composition instance's rig playback. | new scene |
| `rve apply-instance-rig-cue-transitions` | Binds a smooth nested-instance rig transition to a root audio cue. | new scene |

## Preview and review

For 2D layout checks, `qa-check` uses the evaluated bone matrix of rigged circles, text and rectangular artwork. It checks root captions against artwork attached to the `head` bone inside a scene wrapper even when the text fits entirely inside the face. The boxes are conservative estimates. Cropped limbs, intentional anatomical overlaps and decorative elements still need inspection. This check does not trace vector outlines or resolve arbitrary nested wrapper transforms.

Automatic video export selects H.264 including Cinema and uncached ranges.
Unprofiled H.264 defaults to quantizer 0 (highest target bitrate, still lossy).
The standard CLI disables AV1 encoding, including indirect jobs. Only a build
with the optional `av1-export` feature can explicitly request AV1 or use AV1-only
job paths. No automatic fallback. Hardware export rejects AV1 speed, tile,
worker, fragment, cache batch and PCM sidecar overrides. The hardware queue
already overlaps encoding and rendering.

For even-sized H.264, macOS uses VideoToolbox and a Rust fast-start MP4
writer. HEVC uses VideoToolbox with audio and AVFoundation when silent.
Disabling native Apple encoding with `RVE_NATIVE_APPLE=0` disables these
routes. `RVE_H264_MODE=system` selects AVFoundation for silent Apple exports
and a continuous stream otherwise. `direct` requests one continuous track
and `segments` requests independent IDR-starting runs. Audio works in either
mode and on transitions. Set `RVE_H264_DRIVER=videotoolbox` on macOS, or
build with `--features vendor-h264` on x86-64 Linux/Windows and select
`nvenc`, `amf` or `qsv` in direct or segments mode. A corresponding explicit
`RVE_GPU_VENDOR` can supply the driver when the latter is unset. Missing
drivers fail the request. See [segment settings](RENDER_MODES.md#independent-h264-segments).
On the GPU backend `--no-frame-cache` permits direct NV12 delivery to the native
writer. Set `RVE_GPU_NV12=0` to compare with CPU color conversion. For the
x86-64 vendor H.264 drivers, even dimensions and `--no-frame-cache` permit
planar BT.709 conversion on the GPU. Set `RVE_GPU_YUV420=0` to compare with
CPU conversion on those drivers. See
[GPU delivery and reuse](RENDER_MODES.md#gpu-delivery-and-reuse).
MP4 audio uses in-process Rust AAC-LC. The audio summary counts presented
sample frames, priming and padding separately. See [audio timing](RENDER_MODES.md#mp4-audio).
Odd dimensions or unavailable native drivers stop hardware export.
Use `rve-verify-media FILE --codec h264` on macOS to require avc1, or
`--codec hevc` for hvc1. Omitting the option retains strict AV1 verification.

GPU previews and GPU hardware-video exports report `gpu_profile` for the current renderer instance.
The host frame, submission wait, readback wait and copy times use nanoseconds and can overlap.
For asynchronous delivery, `render_seconds` measures the producer through submission.
Use `elapsed_seconds` for the complete export. Hardware export JSON includes
`writer_profile` with cumulative wall times in seconds. `setup_seconds`
measures native writer initialization. `audio_encode_seconds` measures AAC
work that can overlap video encoding. `renderer_setup_seconds` covers renderer initialization,
adapter identification and optional cache identity in single-project exports
(zero for transitions). Native macOS H.264 and HEVC exports can start
both setups concurrently. `setup_overlap_seconds` reports the intersection
of their time intervals, zero for serial startup. Renderer setup is excluded
from `render_seconds`. `receive_seconds` measures waiting for deliveries,
`resolve_seconds` includes GPU fence waits and any host conversion, and
`append_seconds` measures submission to the native encoder.
Native `ready_seconds` covers input readiness checks and waits, with
`readiness_polls` counting failed checks followed by sleep. The AVFoundation writer
checks immediately, estimates the first retry from recent frame intervals
minus time already spent preparing the next frame, then retries at 1 ms.
It caps the interval estimate at 16 ms and resets it on immediate acceptance.
Both counters are zero for the callback writer.
Direct writer reports include `queue_depth` in deliveries per worker,
`max_sessions` for outstanding encoder jobs, `segment_frames` (zero for
continuous output), `encoded_segments`, `reused_segments` and
`reused_encoded_frames`. A single continuous encode counts as one segment.
`frames_encoded` counts all output frames including reused ones.
`target_bitrate` is in bits/s or null for quality-based encoding.
`quality` is the native 0–1 quality request or null for bitrate control.
Overlapping worker times are cumulative and include the first session's
setup overlap with the renderer. `finish_seconds` covers native session finalization
or the remaining child process wait after the pipe thread joins.
`send_seconds` measures producer queue sends including backpressure.
Producer and writer work overlap. These values cannot be added to determine
total elapsed time or used as isolated GPU execution times.

`writer_profile.repeated_surfaces` counts additional timestamps encoded
from the preceding unchanged native surface. In `gpu_profile`,
`native_nv12_frames` counts converted surfaces, excluding repeats.
`direct_nv12_frames` counts the subset written by the conversion
shader directly into both encoder planes without buffer-to-texture copies.
`planar_frames` counts frames delivered as separate Y, U and V planes for
the external writer. `reused_planar_pixels` counts luma pixels whose
previously computed YUV data was retained after alignment to 8×2 cells.
`planar_readback_bytes` counts mapped payload bytes including row padding.
An unchanged retained frame adds zero bytes. This excludes encoder pipe writes.
`deferred_nv12_frames` counts native tickets handed off with a
completion fence, including those already complete when the writer checks.
`async_maps` counts deferred RGBA and planar reads and `pipelined_submissions`
counts submissions with a previous ticket in the other slot, including completed tickets.
`readback_pool_bytes` is the current total allocated capacity of the renderer's
one or two staging buffers in bytes. It excludes host tickets, encoder surfaces
and other GPU allocations. Direct native delivery releases both slots.
`retained_pixels` counts pixels outside restored rectangles, `unchanged_frames`
counts draws with an empty update rectangle (including shutter samples),
`reused_output_pixels` counts already encoded sRGB pixels that skipped the
final linear-to-sRGB pass on eligible single-sample root draws,
`skipped_layers` counts paint skipped outside it and `culled_layers` counts
offscreen or fully covered layers omitted before coverage generation.
They measure host activity, not hardware shader timestamps. Static asset hits, misses, evictions,
host raster reuses, environment buffer uploads and hits are cumulative counts. Linear upload bytes,
transparent bytes saved and current static resident bytes describe texture traffic and occupancy.
For nested motion blur, `child_pool_hits` counts reused child surfaces, `text_row_hits` includes
neutral glyph cache hits, `text_pixels_skipped` counts pixels outside label strips, and
`fused_child_pixels` counts parent pixels composited without a layer round trip.
`direct_text_pixels` counts pixels submitted for blending cached root text
directly from saved rows, after clipping to the changed region. This includes
transparent pixels within the submitted rectangles and repeated shutter samples.
`held_sample_reuses` counts adjacent shutter samples that share an earlier
draw within the same exposure. All samples still contribute to the average.
`clipped_child_pixels` counts destination pixels excluded from translated page
blends. Backdrop counters include cached shape prefixes on pooled flat pages.
`visibility_pairs` counts adjacent pages submitted for per-pixel GPU visibility
testing. The value counts dispatch pairs, not occluded pixels or saved time.
`coverage_fused_pixels` counts the area of direct flat blends.
`coverage_staged_pixels` counts the area painted for gradients and fades
before composition, once per region across both passes. `coverage_skipped_pixels`
counts excluded pixels for both kinds of submitted coverage regions.
`fused_mask_passes` counts masks whose application shares a dispatch with
painting or compositing. `direct_blur_passes` counts Gaussian blurs whose
vertical filter writes directly into the layer. `direct_glow_passes` counts
vertical filters that also apply glow. `gaussian_pixels_skipped` counts
output pixels outside the guarded vertical filter window once per eligible
layer. It excludes the horizontal sampling margin and does not measure
elapsed time. These counts include repeated work for shutter samples.
See [motion blur in nested flat artwork](RENDER_MODES.md#motion-blur-in-nested-flat-artwork).
A cached preview can return without a GPU draw. Use `--no-cache` to measure a fresh preview.

| Command | What it does | Effect |
|---|---|---|
| `rve preview` | Renders one frame. `--no-cache` disables cached-frame reads and writes; cache directories can still be created. | creates or replaces PNG; may write frame cache |
| `rve preview-sheet` | Renders selected frames as one full-resolution grid, with `--review` renders a 3-sheet review pack (`*-beats.png`, `*-cuts.png`, `*-phone.png`), or with `--quad-3d` renders a 2×2 multi-angle 3D inspection sheet (`front`, `right`, `top`, `iso`). | creates or replaces PNG |
| `rve sequence` | Renders a frame range as `frame-NNNNNN.png` files in `--dir`; existing frame files are never replaced. | new PNGs |
| `rve snapshot` | Compares rendered frames with golden PNGs in `--dir`. | writes missing goldens; `--update` replaces all and concurrent writers may race |
| `rve transition-preview` | Renders one frame of a two-scene shader transition. | creates or replaces PNG |
| `rve transition-timeline-preview` | Renders one frame of a scene-transition timeline. | new PNG |
| `rve analyze-chroma` | Inspects one frame for chroma variation that 4:2:0 encoding damages. | reports |
| `rve qa-check` | Samples frames, checks shuffled seek determinism, blank/flat frames, dead stretches, cuts, layout, typography and audio. Repeat `--allow-overlap LEFT,RIGHT` with exact 2D paths from a `content_overlap` finding to record that pair under `layout_audit.intentional_overlaps`. Other pairs, overflow and readability remain checked. Indexed 3D meshes get triangle surface checks at sampled frames, including flat crossings. Touches count as contacts. Each crossing pair lists affected root frames, bounds-only samples and its instance path (escape ~ as ~0 and / as ~1). The report marks conservative `bounds_only` warnings for other meshes or after 200,000 triangles or 32 million pair comparisons. Sampling warns at one million object-pair visits, 32,768 3D layer samples or 32,768 recorded pairs. Surface checks do not measure enclosed volume or continuous motion between samples. | reports; `--snapshots` creates or replaces PNGs |
| `rve music-synth` | Synthesizes a deterministic 48 kHz stereo procedural background music bed WAV (`ambient_pad`, `lofi_pulse`, `cinematic_drone`, `tech_arp`, `tension_ostinato`) from `--bpm`, `--key`, `--duration`, `--seed`, and optional `--loop`. | creates new WAV |
| `rve audio-analyze` | Analyzes a WAV file into compact structured JSON with estimated BPM, beat-grid frames, onset frames, macro energy sections (`intro`/`build`/`peak`/`drop`/`outro`), loudness, and spectral brightness. | reports |
| `rve scopes` | Computes video color/exposure telemetry (luma percentiles, clipping/crush %, RGB balance) and optionally writes a 2×2 diagnostic PNG (`Histogram`, `Waveform`, `RGB Parade`, `YUV Vectorscope` with 123° skin-tone line). | reports, or creates/replaces PNG with `--output` |
| `rve lut-apply` | Parses and applies an external Adobe/DaVinci `.cube` 3D LUT (trilinear interpolation) to a PNG image, or synthesizes a starter `.cube` preset (`identity`, `teal_orange`, `kodak_warm`, `noir`, `cyber_neon`). | creates or replaces `--output` PNG or `.cube` |
| `rve tex-gen` | Synthesizes deterministic seamless PBR texture sets (`<preset>_albedo.png`, `<preset>_normal.png`, `<preset>_mr.png`) from built-in presets (`brick`, `wet_asphalt`, `wood`, `marble`, `felt`, `brushed_metal`, `cobblestone`) with `--size`, `--seed`, `--scale`, and `--wear`. | creates new files |
| `rve trace-svg` | Traces a PNG image into a simplified vector SVG `<path>` using Marching Squares and Douglas-Peucker simplification (`--threshold`, `--simplify`, `--invert`, `--fill`). | creates or replaces SVG |
| `rve yt-package` | Lints YouTube title + thumbnail pairings for truncation and duplication, scores 3-second spoken hooks on a 5-axis panel, generates YouTube-validated chapters from `motion.json`, and analyzes `.srt` transcripts for dead-air gaps and filler cues (EDL). | reports |
| `rve compare-sheet` | Compares two scenes side-by-side at matched timestamps, computes 8x8 tile luminance SSIM and MAE, identifies the worst diverging timestamp, and writes a 3-column `[Reference \| Candidate \| 4x Diff]` PNG sheet. | creates or replaces PNG |
| `rve watch` | Watches a `motion.json` (plus `brand_file`, `overrides_file`, `component_files`, `mermaid_file`, `data_file`, `--overrides`, `--variables`) or `scene.json` and atomically updates a single-frame (`--frame`/`--time`) or contact-sheet (`--range` + `--count`) PNG on every save. | creates or replaces PNG (and compiled scene when watching motion JSON) |
| `rve measure-clip` | Measures histogram shot cuts and a coarse palette from an AV1/MP4 clip when built with `clip-decode`. | reports |
| `rve bench` | Times repeated renders of one frame. | reports |

## Render and deliver

A started video output is capped at 300 seconds.

Select `--backend cinema` on preview, QA, sheet and render commands for path tracing of embedded `scene3d` layers. Automatic export uses H.264. The standard layer compositor and exposure clock are retained. Each viewport uses at least 16 samples per pixel, up to six secondary bounces and intra-frame worker threads. The denoiser limits indirect highlight contributions to 1.5 in linear RGB and may reduce reflected highlights. CPU reference frames use `cinema-linear-v2`. Auto selection stays on the raster backends.

The CLI enables GPU support by default. Before starting the CLI, set `RVE_GPU_BACKEND=auto` (default), `metal` (macOS), `vulkan` (Linux or Windows) or `dx12` (Windows) to restrict both raster and Cinema adapter selection. Set `RVE_GPU_VENDOR=auto` (default), `nvidia`, `amd`, `intel` or `apple` before launch to filter native rendering adapters within the chosen API. Explicit vendor filters exclude software CPU adapters and do not configure video encoding. A mismatched or invalid API or vendor leaves no eligible GPU. Automatic modes can fall back to CPU and explicit GPU requests fail. Cinema uses the same hardware export policy.

Build with `--no-default-features` for a CPU-only CLI. With `--backend cinema` the automatic route selects adaptive GPU integration on supported viewports and uses CPU for unsupported optics or materials. Without a usable device it selects the CPU reference. Set `RVE_CINEMA_GPU=1` before launching the process for adaptive 16/28 sample integration (`cinema-adaptive-v6-0`), or `RVE_CINEMA_GPU=fixed` for exactly 16 (`cinema-fixed-v6-0`). Use `RVE_CINEMA_GPU=0` or `cpu` for CPU reference integration. Unset or other values select automatic routing. The setting is read once. Use the same environment for preview, QA and export. Set `RVE_CINEMA_STATS=1` for adapter identification, geometry hits, primary path counts, photon launches upload/readback bytes, scratch reuse and host preparation, submission and wait times on stderr. When the adapter exposes timestamp queries, the same option prints individual GPU pass durations. A zero interval can reflect timestamp resolution. GPU integration needs a hardware compute adapter with eight storage bindings, adequate buffer and dispatch limits, at most 2,097,152 pixels and sufficient memory. HDR environments, active thin lenses, fog and volumetric skin require the CPU mode. Forced compute, allocation failures and runtime device errors return errors. With automatic selection, readback counters distinguish GPU and CPU work. See [Cinema transport](COMPOSE.md#cinema-transport) for history and precision.

The normal `rve` binary automatically tries experimental wgpu ray queries for `--backend cinema`. If query initialization fails it tries portable GPU compute, then the usual CPU fallback for automatic routing. The `-rt3` suffix identifies the query engine, for example `cinema-auto-v6-0-rt3`. Set `RVE_CINEMA_RT=0` before launch to disable queries while retaining GPU compute. Other values allow automatic selection. Use `RVE_CINEMA_STATS=1` to confirm the actual viewport transport. See [Cinema transport](COMPOSE.md#cinema-transport) for the safety boundary and numerical differences.

Choose optional Cinema GPU kernels before process startup. The low four bits use a hexadecimal digit after `-v6-` in cache and export identifiers. Enabling any higher bit selects a two-digit hexadecimal mask after `-v7-`. Unset variables keep the default kernels. These choices can affect cost and numerical output. Compare the same frame and a motion sequence before using them in production.

| Environment | Bit value | Effect |
|---|---|---|
| `RVE_CINEMA_BVH=8` | 1 | Traverse eight children per branch instead of threaded binary traversal. |
| `RVE_CINEMA_WAVEFRONT=1` | 2 | Schedule live paths by bounce with indirect dispatch and bounded state buffers. |
| `RVE_CINEMA_SVGF=1` | 4 | Use luminance moments, reprojection and four spatial wavelet passes. |
| `RVE_CINEMA_STRATIFIED=1` | 8 | Stratify primary subpixel samples in groups of four and twelve. |
| `RVE_CINEMA_RESTIR=1` | 16 | Resample distant light indices at the first hit from two shared light-space reservoir banks. At least two lights are required to change sampling. |
| `RVE_CINEMA_GUIDING=1` | 32 | Learn four diffuse sectors per pixel with cosine exploration. Ignored in wavefront mode. |
| `RVE_CINEMA_HISTORY=1` | 64 | Reconstruct valid subpixel pilot history with separate motion rejection for highlights. |

The three higher bits change estimators or reconstruction and can increase noise. They are opt-in. The light sampler replays the preceding seed using the current proposal distribution. It does not cache visibility or reuse entire indirect paths.

Set `RVE_CINEMA_INSTANCES=1` to build a local-space BLAS per unique mesh and a camera-relative TLAS on hardware traversal (`-rt3i`). On local mesh cache misses the builder uses 16-bit indices when at most 65,536 distinct vertex IDs are referenced and the padded upload shrinks. Other local meshes keep expanded positions. Instance masks exclude objects with `casts_shadow=false` from shadow queries while keeping them visible to camera and bounce rays. Object-space rounding can change hits near triangle edges. The default keeps camera-space triangle queries. Set `RVE_CINEMA_INT64=1` to request native 64-bit RNG multiplication when advertised, with two-word arithmetic on other adapters.

Set `RVE_CINEMA_RAY_STATS=1` for a separate discarded diagnostic pass sampled at approximately one pixel in 256. It reports query, candidate and hit counts by ray kind, bounce counts, material classes and overflow on stderr. Do not use this pass for throughput measurements. Set `RVE_CINEMA_TUNE=1` for bounded calibration of workgroup sizes and scene-specialized shaders. Calibration includes extra renders and is intended for repeated frames. It is disabled with ray counters or wavefront. See [Cinema calibration](COMPOSE.md#cinema-calibration).

Cinema requires an opaque viewport clear, embedded geometry and directional lights. A transmissive material can use blend mode with base alpha one. Other blend modes, masks, textured layers and external model layers are refused. Up to 4,194,304 pixels and 500,000 instantiated triangles and vertices each, subject to earlier native geometry, CPU memory and scene admission limits. See [physical materials](SCENE_REFERENCE.md#native-3d).

```sh
cargo run --locked -p rve-compose --example cinema_materials -- .tmp/materials.json
rve preview .tmp/materials.json --frame 12 --backend cinema --output .tmp/materials.png
rve render .tmp/materials.json --backend cinema --video-codec h264-hw --output .tmp/materials.mp4
```

| Command | What it does | Effect |
|---|---|---|
| `rve render` | Renders the scene using `--backend auto` (GPU when available, else CPU) and `--video-codec auto` (hardware H.264 with AAC for audio). Also supports explicit `h264-hw`, `hevc-hw`, alpha overlays (`prores4444`, `webm-alpha`), and transparent animated `gif`. Compatibility builds with explicit AV1 and audio require paired `--audio-output` and `--sync-manifest` sidecars, or `--single-file-pcm` to mux PCM into the MP4. Silent scenes use neither. | new video/GIF, optional audio sidecars and project snapshot; may write frame cache |
| `rve transition-render` | Renders a transition timeline with `--video-codec h264-hw` (default) and AAC. Explicit `--video-codec av1` requires `av1-export` and retains PCM16 audio. Other codecs are rejected. | new MP4 |
| `rve start-job` | Starts a local render job from a RenderVideo request file and waits for it. | new files named by the request |
| `rve resume-job` | Resumes an interrupted job and waits for its final status. | writes job data and publishes new output files for the resumed job |
| `rve agent` | Serves the engine operations as JSON lines on stdin and stdout until stdin closes. | reports, writes new files or replaces files as requested |
| `rve verify-video-timing` | Checks declared sample timing of a fragmented MP4 without decoding video. | reports |
| `rve nle-export` | Exports a validated scene (video lanes, media refs, audio tracks, word-cue markers) to OpenTimelineIO (`.otio`) or Final Cut Pro XML (`.fcpxml`). | new OTIO or FCPXML |
| `rve verify-bundle-integrity` | Checks delivery bundle hashes and clocks, optionally decoding the WAV. | reports |
| `rve export-history` | Reads a project's stored export accounting. | reports |
| `rve prefilter-png` | Reduces a static PNG by an exact integer factor in linear premultiplied colour. | new PNG |

## Package and versions

| Command | What it does | Effect |
|---|---|---|
| `rve version-save` | Copies the scene into `.rve-versions/<scene file name>/` beside the scene. | new stored version |
| `rve version-list` | Lists a scene's saved versions, oldest first. | reports |
| `rve version-restore` | Publishes a saved version (`--id`) as a validated scene. | new sibling scene |
| `rve project package-captured` | Packages one captured project snapshot, optionally with an edited scene draft. | new archive |
| `rve project package-declared` | Exports declared inputs and explicit extras. It is not a complete project archive; use `package-captured` for that. | new archive |
| `rve project verify-declared` | Verifies archive structure and hashes without extracting it. It does not authenticate the archive. | reports |
| `rve project restore-declared` | Restores a verified declared archive with path checks. | new directory |
| `rve migrate` | Migrates a scene to another schema version beside its assets. | new scene |
| `rve migrate-managed` | Migrates a scene with verified recipe ownership into an independent scene, targeting the current schema by default. | new scene |

## Import other formats

Media files (PNG, SVG, AV1/MP4) enter through `rve project import-media`;
3D models through `rve model import`.

| Command | What it does | Effect |
|---|---|---|
| `rve ecproj-list` | Lists composition IDs in an EffectCraft schema-2 project. | reports |
| `rve ecproj-check` | Reports whether one EffectCraft composition is accepted by the importer. | reports |
| `rve ecproj-fonts` | Lists font requirements of static EffectCraft text layers. | reports |
| `rve ecproj-audio-check` | Inspects a supported EffectCraft WAV audio timeline. | reports |
| `rve ecproj-import` | Imports a supported EffectCraft composition. | new scene; --dry-run reports |
| `rve hyperframes-inspect` | Inspects one HyperFrames HTML file without executing code or loading external files. | reports |
| `rve hyperframes-timeline` | Maps HyperFrames timing to half-open frame intervals. | reports |
| `rve hyperframes-video-probe` | Inspects AV1/MP4 metadata and first-frame admission. | reports |
| `rve hyperframes-import` | Imports a supported HyperFrames HTML and GSAP subset. | new scene and optional source record; --dry-run reports |
| `rve lottie-import` | Imports a Lottie (.json) animation (shapes, keyframes, trim paths, solids, precomps, masks) into an editable native scene. | new scene; --dry-run reports |
| `rve motion-md-import` | Imports an OpenMotion `Motion.md` recipe (or a `rve measure-clip` JSON report with `--from-clip-report`) into an editable `motion.json`. | new motion document; --dry-run reports |

## 3D

`rve 3d` is an alias of `rve model`. Camera moves use `rve camera-orbit`.

| Command | What it does | Effect |
|---|---|---|
| `rve model` | Group: inspect, stage and import 3D models, and export 3D layer passes. | - |
| `rve model inspect` | Reads glTF/GLB metadata. | reports |
| `rve model stage` | Copies a self-contained GLB into a project, beside its scene, for `rve model import`. | new file or reused identical staged file |
| `rve model blueprint` | Exports a 2D orthographic silhouette and optional horizontal cross-section (`--section-y`) technical SVG (`front`, `right`, `top`, `iso`, or `quad`) from a native 3D scene layer. | creates or replaces SVG |
| `rve model import` | Converts a glTF/GLB model into a scene with one native `scene3d` layer. | new scene with `--output`; replaces project scene with `--project`; creates or reuses model assets |
| `rve model depth` | Exports one 3D layer's depth and coverage at a frame. | new PNG or OpenEXR |
| `rve model beauty` | Exports one 3D layer at a frame as scene-linear premultiplied float OpenEXR. Automatic selection uses CPU for standalone and combined scene-linear beauty channels. | new OpenEXR |

## Diagnostics

| Command | What it does | Effect |
|---|---|---|
| `rve capabilities` | Reports OS, architecture, feature flags, GPU and encoder discovery as JSON. Accepts --json. | reports |
| `rve skills` | Access bundled workflows offline. | subcommands |
| `rve skills list` | Lists embedded specialist names. | reports |
| `rve skills route` | Selects workflows for a quoted Turkish or English BRIEF by keyword. | reports |
| `rve skills show` | Returns a specialist NAME and Markdown as JSON. | reports |
| `rve skills install` | Writes one entry skill and references to --dir (default .agents/skills/rustvideo). Refuses an existing directory. | new directory |
| `rve diagnose` | Samples SCENE using the default QA checks (8 frames, 3 repeat checks). | reports |
| `rve repair` | Requires SCENE and --dry-run. Suggests manual fixes using the sampled QA report. Never applies them. | reports |
| `rve doctor` | Reports this build's features and, given a scene, whether it opens and validates. | reports |

Also useful when something fails: `rve validate`, `rve lint`,
`rve inspect-frame`, `rve explain`, `rve bench`, `rve analyze-chroma`.
