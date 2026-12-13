//! Clap command-line argument definitions, choices, and quality profiles.

use crate::managed_and_agent::parse_frame_interval;
use crate::{
    animated_media, audio_fx, audio_stems, caption_add, caption_look, compare_sheet,
    composition_jobs, continuity_check, dialogue_cut, dialogue_timeline, editorial_compare,
    group_entrance, line_edit, lottie_import, model_import, motion_md, mouth_cues, nle_export,
    palette_review, preview_time, qa_check, sfx_synth, short_plan, speech_assemble,
    speech_audition, speech_captions, speech_request, speech_take_review, staging_review,
    story_route, storyboard_segments, subtitle_sync, transients, verify_bundle, watch,
};
use clap::{Parser, Subcommand, ValueEnum};
use rve_render::Backend;
use std::error::Error;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "rve",
    version,
    about = "Offline, model-independent Rust motion graphics engine"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Replace one take in an editable speech assembly and report timing changes.
    /// Effect: writes a new manifest.
    LineEdit(line_edit::LineEdit),
    /// Inspect normalized staging and protected composition regions.
    /// Effect: reports only.
    StagingReview(staging_review::StagingReview),
    /// Review contrast between authored foreground and background colors.
    /// Effect: reports only.
    PaletteReview(palette_review::PaletteReview),
    /// Compare documented editorial observations for two revisions of the same brief.
    /// Effect: reports only.
    EditorialCompare(editorial_compare::EditorialCompare),
    /// Apply supplied mouth-shape intervals to editable root layers.
    /// Effect: writes a new scene.
    MouthCues(mouth_cues::MouthCues),
    /// Review declared character and prop state at consecutive shots.
    /// Effect: reports only.
    ContinuityCheck(continuity_check::ContinuityCheck),
    /// Assemble recorded speech takes into one WAV with sample-accurate cue timings.
    /// Effect: writes a new WAV.
    SpeechAssemble(speech_assemble::SpeechAssemble),
    /// Make a level-matched listening comparison of two WAV candidates.
    /// Effect: writes a new WAV.
    SpeechAudition(speech_audition::SpeechAudition),
    /// Review candidate voice takes for clipping and isolated spikes.
    /// Effect: reports only.
    SpeechTakeReview(speech_take_review::SpeechTakeReview),
    /// Convert aligned words from speech takes into SRT or sample-clock word JSON.
    /// Effect: writes a new SRT or JSON file.
    SpeechCaptions(speech_captions::SpeechCaptions),
    /// Build an OpenRouter Gemini or ElevenLabs TTS request from an editable cast and dialogue.
    /// Effect: reports only.
    SpeechRequest(speech_request::SpeechRequest),
    /// Synthesize deterministic pure-Rust procedural SFX hits, ambient beds, or a frame-synced SFX cue track as PCM16 WAV.
    /// Effect: writes a new WAV.
    SfxSynth(sfx_synth::SfxSynth),
    /// Apply pure-Rust voice filters (radio, telephone), sidechain ducking, or mono WAV mixing.
    /// Effect: writes a new WAV.
    AudioFx(audio_fx::AudioFx),
    /// Export time-aligned PCM16 WAV stems per track or per explicitly assigned speaker.
    /// Effect: writes new WAV files in --dir.
    AudioStems(audio_stems::AudioStems),
    /// Align transcript words against real speech/pause energy islands in a WAV file.
    /// Effect: reports; --output writes a new JSON file.
    AlignWords(audio_fx::AlignWords),
    /// Inspect contiguous shot segments on a validated short plan.
    /// Effect: reports only.
    StoryboardSegments(storyboard_segments::StoryboardSegments),
    /// Resolve an audience vote into a selected short plan, or inspect the pending choices.
    /// Effect: reports; --output writes a new plan.
    StoryRoute(story_route::StoryRoute),
    /// Inspect short plans and export timelines, subtitles or Fountain screenplays.
    ShortPlan {
        #[command(subcommand)]
        command: short_plan::Command,
    },
    /// Schedule coordinated entrances for a sequence of editable layers.
    /// Effect: writes a new scene.
    GroupEntrance(group_entrance::GroupEntrance),
    /// Estimate a global subtitle offset from recorded dialogue activity.
    /// Effect: reports; --output writes a new SRT.
    SubtitleSync(subtitle_sync::SubtitleSync),
    /// Inspect SRT reading rate, gaps, line wrapping and bounds using a root text layer's font.
    /// Effect: reports only.
    CaptionInspect {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input SRT subtitle file.
        srt: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Maximum characters per second.
        #[arg(long, default_value_t = 20)]
        max_cps: u32,
        /// Maximum line count.
        #[arg(long, default_value_t = 2)]
        max_lines: u32,
        /// Caption lane width.
        #[arg(long)]
        lane_width: Option<f64>,
    },
    /// Add editable, font-measured dialogue layers from timed SRT cues.
    /// Effect: writes a new scene.
    CaptionAdd(caption_add::CaptionAdd),
    /// Change the look of selected editable caption layers.
    /// Effect: writes a new scene.
    CaptionLook(caption_look::CaptionLook),
    /// Plan silence cuts while retaining protected dialogue and reactions.
    /// Effect: reports only.
    DialogueCut(dialogue_cut::DialogueCutArgs),
    /// Map retained audio ranges into a synchronized native scene editing timeline.
    /// Effect: writes a new timeline.
    DialogueTimeline(dialogue_timeline::DialogueTimelineArgs),
    /// Apply a verified dialogue edit to a new PCM16 WAV.
    /// Effect: writes a new PCM16 WAV.
    ApplyDialogueCut(dialogue_cut::ApplyDialogueCutArgs),
    /// Pack PNG sequences into animation assets and create scenes referencing them.
    Media {
        #[command(subcommand)]
        command: animated_media::MediaCommand,
    },
    /// Compile parameterized compositions and plan bounded, reproducible batch variants.
    Compositions {
        #[command(subcommand)]
        command: composition_jobs::Command,
    },
    /// Inspect continuous-camera travel, abrupt jumps, slideshow cuts and static holds without rendering.
    /// Effect: reports only.
    CameraProbe {
        /// Scene JSON file path.
        scene: PathBuf,
        /// Maximum single-frame camera translation in pixels before flagging a jump.
        #[arg(long, default_value_t = 180.0)]
        max_jump_px: f64,
        /// Maximum single-frame camera zoom ratio (> 1.0) before flagging a jump.
        #[arg(long, default_value_t = 1.35)]
        max_zoom_ratio: f64,
        /// Maximum consecutive static frames before flagging a hold.
        #[arg(long, default_value_t = 45)]
        max_static_frames: u64,
    },
    /// List composition IDs in an EffectCraft schema-2 project.
    /// Effect: reports only.
    EcprojList {
        /// Input file path.
        input: PathBuf,
    },
    /// Inspect a supported EffectCraft WAV audio timeline without exporting it.
    /// Effect: reports only.
    EcprojAudioCheck {
        /// Input file path.
        input: PathBuf,
        /// Composition identifier.
        #[arg(long)]
        composition_id: u64,
        /// Audio sample rate in Hz.
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Expected source content hash.
        #[arg(long)]
        expected_source_hash: Option<String>,
    },
    /// Inspect authored font requirements for static EffectCraft text layers.
    /// Effect: reports only.
    EcprojFonts {
        /// Input file path.
        input: PathBuf,
        /// Composition identifier.
        #[arg(long)]
        composition_id: u64,
        /// Expected source content hash.
        #[arg(long)]
        expected_source_hash: Option<String>,
    },
    /// Inspect whether one EffectCraft composition is accepted by the importer.
    /// Effect: reports only.
    EcprojCheck {
        /// Input file path.
        input: PathBuf,
        /// Composition identifier.
        #[arg(long)]
        composition_id: u64,
        /// Require the source bytes to match this BLAKE3 digest.
        #[arg(long)]
        expected_source_hash: Option<String>,
        /// Return a nonzero exit status when the importer rejects the composition.
        #[arg(long)]
        require_accepted: bool,
    },
    /// Import a supported EffectCraft composition into a native scene.
    /// Effect: reports on --dry-run; otherwise writes a new scene.
    EcprojImport {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Composition identifier.
        #[arg(long)]
        composition_id: u64,
        /// Require the source bytes to match this BLAKE3 digest.
        #[arg(long)]
        expected_source_hash: Option<String>,
        /// Validate and report without publishing output.
        #[arg(long)]
        dry_run: bool,
    },
    /// Import a Lottie (.json) animation into an editable native scene.
    /// Effect: reports on --dry-run; otherwise writes a new scene.
    LottieImport(lottie_import::LottieImport),
    /// Import an OpenMotion Motion.md recipe (or `rve measure-clip` JSON with --from-clip-report) into an editable motion.json.
    /// Effect: reports on --dry-run; otherwise writes a new motion document.
    MotionMdImport(motion_md::MotionMdImport),
    /// Export a native scene into multi-track OpenTimelineIO (.otio) or Final Cut Pro XML (.fcpxml) for NLE editing.
    /// Effect: writes a new OTIO or FCPXML timeline.
    NleExport(nle_export::NleExport),
    /// Compare two scenes side-by-side at matched timestamps with 8x8 tile SSIM, MAE, and a 3-column `[Reference | Candidate | 4x Diff]` PNG sheet.
    /// Effect: creates or replaces PNG.
    CompareSheet(compare_sheet::CompareSheet),
    /// Run automated pre-delivery visual, layout/overlap, audio, and shuffled-order determinism QA checks on a native scene.
    /// Effect: reports only; --snapshots creates or replaces diagnostic PNGs in its directory.
    QaCheck(qa_check::QaCheck),
    /// Synthesize a deterministic royalty-free 48 kHz stereo procedural background music bed WAV from mood, BPM, and musical key.
    /// Effect: writes a new WAV file (refuses to overwrite existing files).
    MusicSynth(crate::music_synth::MusicSynthArgs),
    /// Analyze a WAV file into structured BPM, beat-grid frames, energy sections, spectral brightness, and loudness JSON for AI agents.
    /// Effect: reports only.
    AudioAnalyze(crate::music_synth::AudioAnalyzeArgs),
    /// Compute video color/exposure scopes (Histogram, Waveform, RGB Parade, Vectorscope) and optional 2×2 diagnostic PNG.
    /// Effect: reports only; --output creates or replaces PNG.
    Scopes(crate::scopes::ScopesArgs),
    /// Parse and apply an external `.cube` 3D LUT to a PNG image, or synthesize a built-in `.cube` preset.
    /// Effect: creates or replaces the `--output` PNG or `.cube` file.
    LutApply(crate::lut_apply::LutApplyArgs),
    /// Synthesize seamless procedural PBR texture maps (`albedo`, `normal`, `mr`) as opaque PNGs from built-in presets.
    /// Effect: writes new PNG files under --out-dir (refuses to overwrite existing files).
    TexGen(crate::tex_gen::TexGen),
    /// Trace a PNG bitmap into a simplified vector SVG `<path>` using Marching Squares and Douglas-Peucker simplification.
    /// Effect: creates or replaces SVG.
    TraceSvg(crate::trace_svg::TraceSvgArgs),
    /// Lint YouTube title + thumbnail pairings, score 3-second spoken hooks, generate validated YouTube chapters from motion.json, and analyze SRT transcripts for dead-air EDL cuts.
    /// Effect: reports only.
    YtPackage(crate::yt_package::YtPackage),
    /// Watch a motion.json or scene.json and atomically re-render a live preview frame or contact sheet on every save.
    /// Effect: creates or replaces --output PNG (and compiled scene when watching motion.json).
    Watch(watch::Watch),
    /// Convert frame indices and SMPTE timecode labels.
    /// Effect: reports only.
    Timecode {
        /// Frame position.
        #[arg(long, conflicts_with = "label", required_unless_present = "label")]
        frame: Option<u64>,
        /// Input timecode label.
        #[arg(long, conflicts_with = "frame", required_unless_present = "frame")]
        label: Option<String>,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Use drop-frame timecode.
        #[arg(long)]
        drop_frame: bool,
    },
    /// Apply a JSON array of Canvas named motion edits atomically.
    /// Effect: writes a new document.
    CanvasMotionBatch {
        /// Input file path.
        input: PathBuf,
        /// Input edits JSON path.
        edits: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Expected hash of the Canvas commands.
        #[arg(long)]
        expected_commands_hash: String,
    },
    /// Edit Canvas dimensions, clock or background into a new document.
    /// Effect: writes a new document.
    CanvasConfigure {
        /// Input file path.
        input: PathBuf,
        /// Input settings JSON path.
        settings: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Expected hash of the Canvas commands.
        #[arg(long)]
        expected_commands_hash: String,
    },
    /// Create a blank editable named-cue document without overwriting files.
    /// Effect: writes a new output.
    CueInit {
        /// New cue document path; existing files are preserved.
        output: PathBuf,
    },
    /// Rename a cue and its references into a new editable cue sheet.
    /// Effect: writes a new cue sheet.
    CueRename {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Current identifier.
        #[arg(long)]
        old: String,
        /// Replacement identifier.
        #[arg(long)]
        new: String,
    },
    /// Shift all cue anchors while preserving relative timing.
    /// Effect: writes a new cue sheet.
    CueShift {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Signed shift in frames.
        #[arg(long, allow_hyphen_values = true)]
        frames: i64,
    },
    /// Apply named cue motions to a new editable scene.
    /// Effect: reports on --dry-run; otherwise writes a new scene.
    CueApply {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input cue data path.
        cues: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Validate and report without publishing output.
        #[arg(long)]
        dry_run: bool,
    },
    /// Resolve a named motion cue sheet without rendering.
    /// Effect: reports only.
    CueResolve {
        /// Input file path.
        input: PathBuf,
    },
    /// Upsert a named Canvas draw motion into a new editable document.
    /// Effect: writes a new document.
    CanvasMotionUpsert {
        /// Input file path.
        input: PathBuf,
        /// Input motion data path.
        motion: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Expected hash of the Canvas commands.
        #[arg(long)]
        expected_commands_hash: String,
    },
    /// Remove a named Canvas draw motion into a new editable document.
    /// Effect: writes a new document.
    CanvasMotionRemove {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Canvas draw name.
        #[arg(long)]
        draw_name: String,
        /// Expected hash of the Canvas commands.
        #[arg(long)]
        expected_commands_hash: String,
    },
    /// Inspect emitted Canvas draw labels and motion-binding identity.
    /// Effect: reports only.
    CanvasInspect {
        /// Input file path.
        input: PathBuf,
    },
    /// Inspect the optional source provenance record for an imported scene.
    /// Effect: reports only.
    ImportSourceInspect {
        /// Scene JSON path.
        scene: PathBuf,
    },
    /// Report a Canvas command identity for stable draw-motion bindings.
    /// Effect: reports only.
    CanvasFingerprint {
        /// Input file path.
        input: PathBuf,
    },
    /// Create a blank editable Canvas command document without overwriting files.
    /// Effect: writes a new output.
    CanvasInit {
        /// Destination path for the command output.
        output: PathBuf,
        /// Name or identifier.
        #[arg(long, default_value = "Canvas composition")]
        name: String,
        /// Canvas width in pixels.
        #[arg(long, default_value_t = 1920)]
        width: u32,
        /// Canvas height in pixels.
        #[arg(long, default_value_t = 1080)]
        height: u32,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Duration in frames.
        #[arg(long, default_value_t = 300)]
        duration_frames: u64,
    },
    /// Estimate a conservative continuous-time spring settling frame.
    /// Effect: reports only.
    SpringSettle {
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Allowed position error.
        #[arg(long)]
        position_tolerance: f64,
        /// Allowed velocity error.
        #[arg(long)]
        velocity_tolerance: f64,
        /// Maximum frame index.
        #[arg(long)]
        max_frame: u64,
        /// Input configuration file.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Evaluate an analytic spring at a frame without rendering.
    /// Effect: reports only.
    SpringSample {
        /// Frame position.
        #[arg(long)]
        frame: f64,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Optional JSON spring configuration; omitted fields use defaults.
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Compile a bounded Canvas 2D command document into a native scene.
    /// Effect: reports on --dry-run; otherwise writes a new scene and optional source record.
    CanvasCompile {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Return the scene as JSON without creating the output file.
        #[arg(long)]
        dry_run: bool,
        /// Record the source identity beside the new scene.
        #[arg(long, conflicts_with = "dry_run")]
        record_source: bool,
    },
    /// Evaluate a numeric interpolation without rendering a scene.
    /// Effect: reports only.
    Interpolate {
        /// Input value.
        #[arg(long)]
        value: f64,
        /// Input value range.
        #[arg(long, value_delimiter = ',', num_args = 1..)]
        input_range: Vec<f64>,
        /// Output value range.
        #[arg(long, value_delimiter = ',', num_args = 1..)]
        output_range: Vec<f64>,
        /// Left value.
        #[arg(long, value_enum, default_value_t = ExtrapolateChoice::Extend)]
        left: ExtrapolateChoice,
        /// Right value.
        #[arg(long, value_enum, default_value_t = ExtrapolateChoice::Extend)]
        right: ExtrapolateChoice,
        /// Curve selection.
        #[arg(long, value_enum, default_value_t = CurveChoice::Linear)]
        curve: CurveChoice,
        /// Sampling rate for posterized animation.
        #[arg(long)]
        posterize: Option<f64>,
    },
    /// Interpolate matching numeric templates or supported CSS colors without rendering.
    /// Effect: reports only.
    InterpolateString {
        /// Input value.
        #[arg(long)]
        value: f64,
        /// Input value range.
        #[arg(long, value_delimiter = ',', num_args = 1..)]
        input_range: Vec<f64>,
        /// Repeat once per range value; use --output-value=-20px for a leading minus.
        #[arg(long = "output-value", required = true, action = clap::ArgAction::Append)]
        output_values: Vec<String>,
        /// Output or operation kind.
        #[arg(long, value_enum, default_value_t = StringInterpolationChoice::Template)]
        kind: StringInterpolationChoice,
        /// Left value.
        #[arg(long, value_enum, default_value_t = ExtrapolateChoice::Extend)]
        left: ExtrapolateChoice,
        /// Right value.
        #[arg(long, value_enum, default_value_t = ExtrapolateChoice::Extend)]
        right: ExtrapolateChoice,
        /// Curve selection.
        #[arg(long, value_enum, default_value_t = CurveChoice::Linear)]
        curve: CurveChoice,
        /// Sampling rate for posterized animation.
        #[arg(long)]
        posterize: Option<f64>,
    },
    /// Evaluate a native signal graph directly at an integer or rational subframe.
    /// Effect: reports only.
    SignalSample {
        /// Input signal graph path.
        graph: PathBuf,
        /// Frame position.
        #[arg(long)]
        frame: u64,
        /// Numerator of the subframe offset.
        #[arg(long, default_value_t = 0)]
        subframe_numerator: u32,
        /// Denominator of the subframe offset.
        #[arg(long, default_value_t = 1)]
        subframe_denominator: u32,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Optional JSON object of graph variables; no scene properties are modified.
        #[arg(long)]
        variables: Option<PathBuf>,
    },
    /// Read stored RVE export accounting without loading scene assets or rendering media.
    /// Effect: reports only.
    ExportHistory {
        /// Project directory path.
        project_dir: PathBuf,
        /// Maximum number of results.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8).range(1..=64))]
        limit: u8,
    },
    /// Render one frame from a scene-transition timeline as lossless PNG.
    /// Effect: writes a new PNG.
    TransitionTimelinePreview {
        /// Input timeline path.
        timeline: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long)]
        frame: u64,
        /// New PNG output path; an existing file is never replaced.
        #[arg(long)]
        output: PathBuf,
        /// Rendering backend.
        #[arg(long, value_enum)]
        backend: BackendChoice,
    },
    /// Export a transition timeline to hardware H.264/MP4.
    /// Effect: writes a new MP4.
    TransitionRender {
        /// Hardware H.264 or explicit AV1/PCM in an av1-export build.
        #[arg(long, value_enum, default_value_t=VideoCodecChoice::H264Hw)]
        video_codec: VideoCodecChoice,
        /// Input timeline path.
        timeline: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Rendering backend.
        #[arg(long, value_enum)]
        backend: BackendChoice,
        /// Compatibility value 10. Hardware encoding rejects other values.
        #[arg(long, default_value_t = 10)]
        speed: u8,
        /// Encoder quantizer.
        #[arg(long, default_value_t = 0)]
        quantizer: usize,
        /// Compatibility value 2. Hardware encoding rejects other values.
        #[arg(long, default_value_t = 2)]
        threads: usize,
    },
    /// Prefilter a static PNG for an exact integer reduction in linear premultiplied color.
    /// Effect: writes a new PNG.
    PrefilterPng {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Integer reduction factor; must divide both dimensions exactly.
        #[arg(long)]
        factor: u32,
    },
    /// Inspect one scene frame for local chroma variation before 4:2:0 encoding.
    /// Effect: reports only.
    AnalyzeChroma {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long)]
        frame: u64,
        /// Exploratory threshold in limited-range chroma code units; not a quality limit.
        #[arg(long, default_value_t = 8.0)]
        threshold_chroma_codes: f64,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Serve the shared engine operations as bounded JSON lines until stdin closes.
    /// Effect: reports, writes new files or replaces files according to each request.
    Agent {
        /// Project root directory.
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
    /// Start a local render job with current scene schemas and wait for its result.
    /// Effect: writes new files named by the request.
    StartJob {
        /// Strict RenderVideo request with scene, output and optional settings.
        request: PathBuf,
        /// Project root directory.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Admit RF64 PCM16 snapshots within this explicit per-file and aggregate disk budget.
        #[arg(long)]
        rf64_input_max_bytes: Option<u64>,
        /// Request 2, 4 or 8 AV1 tiles; repeat the same value on resume.
        #[arg(long, default_value_t = 0, value_parser = parse_tile_target)]
        tiles: usize,
    },
    /// Resume an interrupted Engine job and wait for its terminal status.
    /// Effect: writes job data and publishes new output files for the resumed job.
    ResumeJob {
        /// Strict RenderVideo request with resume_job_id and the original paths and settings.
        request: PathBuf,
        /// Project root directory.
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Protect existing cache entries until first lookup; stale entries may block new cache writes.
        #[arg(long)]
        preserve_recovery_cache: bool,
        /// Batch protected recovery cache writes; pending frames may be lost on interruption.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=32))]
        cache_batch_size: u8,
        /// Explicit RF64 snapshot budget for this attempt; supply again on every resume.
        #[arg(long)]
        rf64_input_max_bytes: Option<u64>,
        /// Encoder tile target from the original attempt; default jobs use 0.
        #[arg(long, default_value_t = 0, value_parser = parse_tile_target)]
        tiles: usize,
    },
    /// Create projects, import media, audit inputs and package or restore archives.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Author and compile motion graphics into versioned native scenes.
    Motion {
        #[command(subcommand)]
        command: MotionCommand,
    },
    /// Compile a deterministic code-first storyboard IR into a current scene project.
    Compose {
        #[command(subcommand)]
        command: ComposeCommand,
    },
    /// Decompose an authored scene frame into exact post-production layers and depth.
    Miracle {
        #[command(subcommand)]
        command: MiracleCommand,
    },
    /// Inspect, stage and import 3D models, or export native beauty and depth channels.
    #[command(visible_alias = "3d", after_long_help = model_import::AUTHORING_HELP)]
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    /// Manage declared project fonts without deleting font files.
    Fonts {
        #[command(subcommand)]
        command: FontCommand,
    },
    /// Parse the strict scene and validate local assets.
    /// Effect: reports only.
    Validate {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Check text paint work for the selected backend without rendering.
        #[arg(long, value_enum, default_value = "auto")]
        backend: BackendChoice,
    },
    /// Check declared sample timing in the supported fragmented MP4 layout, without decoding video.
    /// Effect: reports only.
    VerifyVideoTiming {
        /// Input video path.
        video: PathBuf,
        /// Frame-rate numerator.
        #[arg(long)]
        fps_num: u32,
        /// Frame-rate denominator.
        #[arg(long)]
        fps_den: u32,
        /// Number of samples.
        #[arg(long)]
        samples: u64,
        /// Maximum admitted file size in bytes.
        #[arg(long)]
        max_file_bytes: u64,
        /// Maximum parsed box headers.
        #[arg(long, default_value_t = 100_000)]
        max_boxes: u64,
        /// Maximum metadata bytes read, excluding skipped media payloads.
        #[arg(long, default_value_t = 64 * 1024 * 1024)]
        max_metadata_bytes: u64,
        /// Maximum samples accepted for this inspection.
        #[arg(long, default_value_t = 10_000_000)]
        max_samples: u64,
    },
    /// Check bundle hashes and clocks, optionally decoding a private WAV capture.
    /// Effect: reports only.
    VerifyBundleIntegrity {
        /// Input manifest path.
        manifest: PathBuf,
        /// Video to check; embedded manifest paths are never opened.
        #[arg(long)]
        video: PathBuf,
        /// WAV to check; embedded manifest paths are never opened.
        #[arg(long)]
        audio: PathBuf,
        /// Manifest byte budget; default 16 MiB, maximum 64 MiB.
        #[arg(long, default_value_t = verify_bundle::DEFAULT_MANIFEST_BYTES)]
        max_manifest_bytes: u64,
        /// Decode and count WAV audio samples; requires an explicit byte budget.
        #[arg(long, requires_all = ["max_wav_bytes", "wav_snapshot_dir"])]
        verify_wav: bool,
        /// Maximum admitted WAV bytes; requires --verify-wav.
        #[arg(long, requires = "verify_wav")]
        max_wav_bytes: Option<u64>,
        /// Existing private-snapshot parent directory; requires --verify-wav.
        #[arg(long, requires = "verify_wav")]
        wav_snapshot_dir: Option<PathBuf>,
        /// Inspect container sample timing from the same private bytes as the video hash.
        #[arg(long, requires_all = ["max_video_bytes", "video_snapshot_dir"])]
        verify_video_timing: bool,
        /// Maximum video bytes captured on disk; requires --verify-video-timing.
        #[arg(long, requires = "verify_video_timing")]
        max_video_bytes: Option<u64>,
        /// Existing video capture parent directory; requires --verify-video-timing.
        #[arg(long, requires = "verify_video_timing")]
        video_snapshot_dir: Option<PathBuf>,
    },
    /// Apply a bounded typed edit request and publish a new sibling scene file.
    /// Effect: writes a new sibling scene.
    Edit {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Versioned JSON operation list, at most 1 MiB.
        #[arg(long)]
        ops: PathBuf,
        /// New scene in the same project directory; existing files are never replaced.
        #[arg(long)]
        output: PathBuf,
    },
    /// Reconstruct a linked SVG as editable native vectors (linear compositing).
    /// Effect: reports on --dry-run; otherwise writes a new sibling scene.
    SvgExplode {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Omit to select the root scene; editing a definition affects all its instances.
        #[arg(long)]
        composition: Option<String>,
        /// Unique ASCII prefix for the generated composition and its vector layers.
        #[arg(long)]
        prefix: String,
        /// New sibling scene; original SVG asset bytes and declarations are retained.
        #[arg(long)]
        output: PathBuf,
        /// Require the captured SVG bytes to match this BLAKE3 digest.
        #[arg(long)]
        expected_svg_hash: Option<String>,
        /// Prepare and validate the reconstruction without publishing a scene.
        #[arg(long)]
        dry_run: bool,
    },
    /// Prepare an editable native 3D orbit camera operation from a bounded JSON specification.
    /// Effect: writes a new edit request.
    CameraOrbit {
        /// Input scene JSON path.
        scene: PathBuf,
        /// ID of the layer that contains the embedded camera.
        #[arg(long)]
        layer: String,
        /// Edit the layer inside this shared composition definition.
        #[arg(long)]
        composition: Option<String>,
        /// Select the layer's inline mask camera.
        #[arg(long)]
        mask: bool,
        /// Versioned orbit parameters; frame numbers use the native layer's local clock.
        #[arg(long)]
        spec: PathBuf,
        /// New edit request in the project directory; apply it with `rve edit`.
        #[arg(long)]
        output: PathBuf,
    },
    /// Analyze a bounded prefix of the captured root audio mix as machine-readable JSON.
    /// Effect: reports only.
    AnalyzeAudio {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Maximum sample frames to analyze, with a hard cap of 100 million.
        #[arg(long, default_value_t = 28_800_000)]
        max_samples: u64,
        /// Power-of-two FFT window size, also used as the nonoverlapping hop.
        #[arg(long, default_value_t = 1024)]
        fft_size: usize,
    },
    /// Suggest sample-domain threshold crossings from the captured root audio mix.
    /// Effect: reports only.
    AnalyzeTransients {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Detection threshold.
        #[arg(long)]
        threshold: f32,
        /// Release threshold.
        #[arg(long)]
        release_threshold: f32,
        /// Minimum spacing between detections in samples.
        #[arg(long)]
        refractory_samples: u64,
        /// Maximum admitted samples.
        #[arg(long, default_value_t = 28_800_000)]
        max_samples: u64,
        /// Maximum returned events.
        #[arg(long, default_value_t = 256)]
        max_events: usize,
        #[arg(long, value_enum, default_value_t = transients::RoundingChoice::Nearest)]
        /// Rounding policy for projected positions.
        rounding: transients::RoundingChoice,
    },
    /// Suggest onset windows using overlapping, per-channel spectral flux.
    /// Effect: reports only.
    AnalyzeSpectralOnsets {
        /// Input scene JSON path.
        scene: PathBuf,
        /// FFT window size in samples.
        #[arg(long, default_value_t = 1024)]
        fft_size: usize,
        /// Detection threshold.
        #[arg(long)]
        threshold: f64,
        /// Minimum spacing between detections in samples.
        #[arg(long)]
        refractory_samples: u64,
        /// Also select local spectral-flux maxima within this sample radius.
        #[arg(long)]
        peak_radius_samples: Option<u64>,
        /// Maximum admitted samples.
        #[arg(long, default_value_t = 28_800_000)]
        max_samples: u64,
        /// Maximum returned events.
        #[arg(long, default_value_t = 256)]
        max_events: usize,
        #[arg(long, value_enum, default_value_t = transients::RoundingChoice::Nearest)]
        /// Rounding policy for projected positions.
        rounding: transients::RoundingChoice,
        /// Bind the first suggestions to ordered Compiler1 event names on the root frame clock.
        #[arg(long = "event-name")]
        event_names: Vec<String>,
        /// Bind named events from local maxima rather than all threshold crossings.
        #[arg(long, requires_all = ["peak_radius_samples", "event_names"])]
        event_use_peaks: bool,
        /// Return competing bounded tempo-grid hypotheses from the stored onset prefix.
        #[arg(long)]
        tempo_grid: bool,
        /// Estimate competing tempo grids from local maxima instead of all crossings.
        #[arg(long, requires_all = ["peak_radius_samples", "tempo_grid"])]
        tempo_use_peaks: bool,
        /// Project one candidate into its observed onset span, capped at this count.
        #[arg(long, requires = "tempo_grid")]
        tempo_positions: Option<usize>,
        /// Zero-based ranked candidate to project (requires --tempo-positions).
        #[arg(long, requires = "tempo_positions")]
        tempo_candidate: Option<usize>,
        /// Inspect up to 64 overlapping local tempo-hypothesis windows.
        #[arg(long, requires = "tempo_use_peaks")]
        tempo_local_windows: Option<usize>,
        /// Resume local windows at the prior result's next onset index.
        #[arg(long, requires = "tempo_local_windows")]
        tempo_local_start_index: Option<usize>,
    },
    /// Inspect styles or compile a declarative recipe into an ordinary offline scene.
    Styles {
        #[command(subcommand)]
        command: StyleCommand,
    },
    /// Render a frame to PNG, creating or replacing the output file.
    /// Effect: creates or replaces PNG and may write the frame cache.
    Preview {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, required_unless_present = "time", conflicts_with = "time")]
        frame: Option<u64>,
        /// Exact decimal or rational seconds; select floor(time × scene FPS).
        #[arg(long, conflicts_with = "frame")]
        time: Option<preview_time::PreviewTime>,
        /// PNG output path; an existing file may be replaced.
        #[arg(long)]
        output: PathBuf,
        /// Disable cache lookup and writes.
        #[arg(long)]
        no_cache: bool,
        /// Rendering backend (`auto`, `cpu`, `cinema`, or `gpu`).
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Preview a two-scene shader transition, creating or replacing a PNG.
    /// Effect: creates or replaces PNG.
    TransitionPreview {
        /// Outgoing scene path.
        #[arg(long)]
        from_scene: PathBuf,
        /// Outgoing scene frame index.
        #[arg(long)]
        from_frame: u64,
        /// Incoming scene path.
        #[arg(long)]
        to_scene: PathBuf,
        /// Incoming scene frame index.
        #[arg(long)]
        to_frame: u64,
        /// Transition progress.
        #[arg(long)]
        progress: f32,
        /// Transition shader.
        #[arg(long, value_enum, default_value_t = TransitionChoice::FlashThroughWhite)]
        shader: TransitionChoice,
        /// Optional shader accent as #RRGGBB; omit for the upstream default palette.
        #[arg(long)]
        accent: Option<String>,
        /// PNG output path; an existing file may be replaced.
        #[arg(long)]
        output: PathBuf,
        /// Rendering backend.
        #[arg(long, value_enum)]
        backend: BackendChoice,
    },
    /// Render selected frames as a PNG grid (or a 3-sheet `--review` pack), creating or replacing output PNG(s).
    /// Effect: creates or replaces PNG.
    PreviewSheet {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame indices in display order; repeat for each cell.
        #[arg(
            long = "frame",
            required_unless_present_any = ["times", "range", "review", "quad_3d"],
            conflicts_with = "times"
        )]
        /// Frame count or selected frames.
        frames: Vec<u64>,
        /// `START..END` or `START..=END`; with --count, picks evenly spaced frames.
        #[arg(long, requires = "count", conflicts_with_all = ["frames", "times", "review", "quad_3d"])]
        range: Option<String>,
        /// Number of frames taken from --range (1 to 16).
        #[arg(long, requires = "range")]
        count: Option<usize>,
        /// Render a 3-sheet visual review pack (`*-beats.png`, `*-cuts.png`, `*-phone.png` at 360px width).
        #[arg(long, conflicts_with_all = ["frames", "times", "range", "onion", "pose_trace", "quad_3d"])]
        review: bool,
        /// Render a 2×2 multi-angle 3D inspection sheet (`front`, `right`, `top`, `iso`) for the first Scene3d layer.
        #[arg(long, conflicts_with_all = ["times", "range", "review", "onion", "pose_trace"])]
        quad_3d: bool,
        /// Blend the selected frames into one onion-skin image instead of a grid.
        #[arg(long)]
        onion: bool,
        /// Compare two poses by placing the first luma in red and the second in cyan.
        #[arg(long, conflicts_with = "onion")]
        pose_trace: bool,
        /// Exact decimal or rational seconds in display order; repeat for each cell.
        #[arg(long = "time", conflicts_with = "frames")]
        times: Vec<preview_time::PreviewTime>,
        /// Number of cells per row.
        #[arg(long, default_value_t = 1)]
        columns: u32,
        /// PNG output path (or base path when `--review` writes `*-beats.png`, `*-cuts.png`, `*-phone.png`); existing files may be replaced.
        #[arg(long)]
        output: PathBuf,
        /// Rendering backend (`auto`, `cpu`, `cinema`, or `gpu`).
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Measure local text ink and suggest a font size from a bounded discrete search.
    /// Effect: reports only.
    TextFit {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Composition identifier.
        #[arg(long)]
        composition: Option<String>,
        /// Maximum height.
        #[arg(long)]
        max_height: f64,
        /// Minimum candidate text size in pixels.
        #[arg(long)]
        min_size: f64,
        /// Maximum candidate text size in pixels.
        #[arg(long)]
        max_size: f64,
        /// Number of search steps.
        #[arg(long, default_value_t = 17)]
        steps: u8,
        /// Include shaped line and advance boxes in addition to visible glyph ink.
        #[arg(long)]
        layout_box: bool,
    },
    /// Fit geometrically static text (opacity animation allowed) into its owning canvas.
    /// Effect: writes a new scene.
    FitTextBox {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Edit a shared definition in local coordinates, affecting all its instances.
        #[arg(long)]
        composition: Option<String>,
        /// Box left edge in owner-canvas pixels from the left.
        #[arg(long)]
        x: f64,
        /// Box top edge in owner-canvas pixels from the top.
        #[arg(long)]
        y: f64,
        /// Box width in owner-canvas pixels.
        #[arg(long)]
        width: f64,
        /// Box height in owner-canvas pixels.
        #[arg(long)]
        height: f64,
        /// Minimum candidate text size in pixels.
        #[arg(long)]
        min_size: f64,
        /// Maximum candidate text size in pixels.
        #[arg(long)]
        max_size: f64,
        /// Number of search steps.
        #[arg(long, default_value_t = 17)]
        steps: u8,
        /// Position the whole shaped text block horizontally within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Start)]
        horizontal_align: TextBoxAlignment,
        /// Position the whole shaped text block vertically within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Start)]
        vertical_align: TextBoxAlignment,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Fit a static PNG image in a local box using its captured source aspect.
    /// Effect: writes a new scene.
    FitImageBox {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Composition identifier.
        #[arg(long)]
        composition: Option<String>,
        /// Box left edge in owner-canvas pixels from the left.
        #[arg(long)]
        x: f64,
        /// Box top edge in owner-canvas pixels from the top.
        #[arg(long)]
        y: f64,
        /// Box width in owner-canvas pixels.
        #[arg(long)]
        width: f64,
        /// Box height in owner-canvas pixels.
        #[arg(long)]
        height: f64,
        /// Horizontal artwork alignment within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        horizontal_align: TextBoxAlignment,
        /// Vertical artwork alignment within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        vertical_align: TextBoxAlignment,
        /// Image fit behavior; overflowing artwork is clipped to the box.
        #[arg(long, value_enum, default_value_t = ImageFitChoice::Contain)]
        fit: ImageFitChoice,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Fit a static SVG image using its validated fractional source viewport.
    /// Effect: writes a new scene.
    FitSvgBox {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Composition identifier.
        #[arg(long)]
        composition: Option<String>,
        /// Box left edge in owner-canvas pixels from the left.
        #[arg(long)]
        x: f64,
        /// Box top edge in owner-canvas pixels from the top.
        #[arg(long)]
        y: f64,
        /// Box width in owner-canvas pixels.
        #[arg(long)]
        width: f64,
        /// Box height in owner-canvas pixels.
        #[arg(long)]
        height: f64,
        /// Horizontal artwork alignment within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        horizontal_align: TextBoxAlignment,
        /// Vertical artwork alignment within the box.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        vertical_align: TextBoxAlignment,
        /// Image fit behavior; overflowing artwork is clipped to the box.
        #[arg(long, value_enum, default_value_t = ImageFitChoice::Contain)]
        fit: ImageFitChoice,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Atomically fit 1–16 static text layers using versioned owner-local box edits.
    /// Effect: writes a new scene.
    FitTextBoxes {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input edits JSON path.
        #[arg(long)]
        edits: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Add a native moving perspective grid to a new scene.
    /// Effect: writes a new scene.
    PreparePerspectiveGrid {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input configuration file.
        #[arg(long)]
        config: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Append root-rig acting keys at explicit word-cue boundaries and publish a new scene.
    /// Effect: writes a new scene.
    ApplyRigCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// JSON script with cue indices, boundaries and named rig states.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Bind root audio cues to a nested composition instance's local rig playback.
    /// Effect: writes a new scene.
    ApplyInstanceRigCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Bind a smooth local rig transition to a root audio cue.
    /// Effect: writes a new scene.
    ApplyInstanceRigCueTransitions {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Smoothly transition root rig states over explicit durations after word cues.
    /// Effect: writes a new scene.
    ApplyRigCueTransitions {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Project authored source word cues onto an audio track in a new scene.
    /// Effect: writes a new scene.
    ApplyTrackCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Add an ordered outer local-clock stagger to selected layers.
    /// Effect: writes a new scene.
    ApplyLayerStagger {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Append explicitly authored SRT subtitle intervals to the root audio clock.
    /// Effect: writes a new scene.
    ApplySubtitleCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input SRT subtitle file.
        #[arg(long)]
        srt: PathBuf,
        /// Shift imported cues by an exact signed number of output samples.
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        offset_samples: i64,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Measure a reference AV1/MP4 clip: histogram shot cuts and a coarse palette.
    /// Effect: reports only.
    #[cfg(feature = "clip-decode")]
    MeasureClip {
        /// Input file path.
        input: PathBuf,
        /// Histogram distance in (0,1] above which a frame starts a new shot.
        #[arg(long, default_value_t = 0.35)]
        cut_threshold: f64,
        /// Palette color count.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8).range(1..=64))]
        palette_colors: u8,
    },
    /// Compare rendered frames with stored golden PNGs; missing goldens are written.
    /// Effect: writes missing goldens; --update or a concurrent writer may cause replacement.
    Snapshot {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame indices; repeat for each frame (1 to 16).
        #[arg(long = "frame", required_unless_present = "range")]
        frames: Vec<u64>,
        /// `START..END` or `START..=END`; with --count, picks evenly spaced frames.
        #[arg(long, requires = "count", conflicts_with = "frames")]
        range: Option<String>,
        /// Number of items.
        #[arg(long, requires = "range")]
        count: Option<usize>,
        /// Directory holding `frame-NNNNNN.png` goldens.
        #[arg(long)]
        dir: PathBuf,
        /// Rewrite every golden from the current render.
        #[arg(long)]
        update: bool,
        /// Largest accepted per-channel difference in 8-bit levels.
        #[arg(long, default_value_t = 2)]
        tolerance: u8,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Render a frame range as new lossless `frame-NNNNNN.png` files.
    /// Effect: writes new PNGs.
    Sequence {
        /// Input scene JSON path.
        scene: PathBuf,
        /// `START..END` (half-open) or `START..=END`.
        #[arg(long)]
        range: String,
        /// Render every Nth frame of the range.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u64).range(1..))]
        step: u64,
        /// Output directory; existing frame files are never replaced.
        #[arg(long)]
        dir: PathBuf,
        /// Draft scale in (0,1]: render the whole scene at this fraction of its size.
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Print the one-page command reference, or the section matching TOPIC.
    /// Effect: reports only.
    Commands {
        /// Part of a section heading, e.g. `render`, `audio`, `import`.
        topic: Option<String>,
    },
    /// Describe one scene-schema field by dotted path, e.g. `layers.transform.x`.
    /// Effect: reports only.
    Explain {
        /// Dotted field path; empty lists the root fields.
        #[arg(default_value = "")]
        path: String,
        /// Scene schema version; defaults to the current one.
        #[arg(long)]
        version: Option<u32>,
    },
    /// Browse or install the bundled production workflows. Effect: reports only unless installing a new directory.
    Skills {
        #[command(subcommand)]
        action: crate::agent_entry::Guide,
    },
    /// Report platform, encoder and renderer availability. Effect: reports only.
    Capabilities {
        /// Request machine-readable JSON (also the default).
        #[arg(long)]
        json: bool,
    },
    /// Sample the scene and report QA findings. Effect: reports only.
    Diagnose {
        /// Scene JSON path.
        scene: PathBuf,
    },
    /// Suggest manual corrections from sampled QA. Effect: reports only.
    Repair {
        /// Scene JSON path.
        scene: PathBuf,
        /// Required acknowledgement that this is a plan without edits.
        #[arg(long, required = true)]
        dry_run: bool,
    },
    /// Report this build's features and, for a scene, whether it opens and validates.
    /// Effect: reports only.
    Doctor {
        /// Scene JSON path.
        scene: Option<PathBuf>,
    },
    /// Time repeated renders of one frame without writing any output.
    /// Effect: reports only.
    Bench {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, default_value_t = 0)]
        frame: u64,
        /// Number of runs.
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=100))]
        runs: u32,
        /// Draft scale in (0,1]: render the whole scene at this fraction of its size.
        #[arg(long, default_value_t = 1.0)]
        scale: f64,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// List delivery canvas presets for `recanvas`.
    /// Effect: reports only.
    PlatformPresets,
    /// Publish a sibling scene on another canvas, nesting the original scaled to fit or cover.
    /// Effect: writes a new sibling scene.
    Recanvas {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Preset name from `platform-presets`; alternatively give --width and --height.
        #[arg(long, conflicts_with_all = ["width", "height"], required_unless_present_all = ["width", "height"])]
        preset: Option<String>,
        /// Canvas width in pixels.
        #[arg(long, requires = "height")]
        width: Option<u32>,
        /// Canvas height in pixels.
        #[arg(long, requires = "width")]
        height: Option<u32>,
        /// Fill the new canvas and crop the overflow instead of letterboxing.
        #[arg(long)]
        cover: bool,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Write the root audio word cues as a new SRT or WebVTT file.
    /// Effect: writes a new SRT or WebVTT.
    ExportSubtitleCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Selected format.
        #[arg(long, value_parser = ["srt", "vtt"])]
        format: String,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Copy the scene into .rve-versions/<scene file name>/ beside it.
    /// Effect: writes a new stored version.
    VersionSave {
        /// Scene JSON path.
        scene: PathBuf,
    },
    /// List a scene's saved versions, oldest first.
    /// Effect: reports only.
    VersionList {
        /// Scene JSON path.
        scene: PathBuf,
    },
    /// Publish a saved version as a new validated sibling scene file.
    /// Effect: writes a new sibling scene.
    VersionRestore {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Identifier.
        #[arg(long)]
        id: String,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Build root karaoke text and UTF-8 bindings from explicitly authored word cues.
    /// Effect: writes a new scene.
    ApplyKaraokeCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input script path.
        #[arg(long)]
        script: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Report vector reveal endpoint frames and floor-mapped audio sample positions.
    /// Effect: reports only.
    VectorCues {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Target layer ID.
        #[arg(long)]
        layer: String,
        /// Audio sample rate in Hz.
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Exhaustively scan bounded integer frames for eased reveal crossings.
        #[arg(long)]
        scan_easing: bool,
    },
    /// Render video using hardware H.264 by default.
    /// Effect: writes a new MP4, optional audio sidecars and project snapshot, and may write cache.
    Render {
        /// Input scene JSON path.
        scene: PathBuf,
        /// New MP4 output path; an existing file is never replaced.
        #[arg(long)]
        output: PathBuf,
        /// Export original scene frames START..END or START..=LAST, with movie time starting at zero.
        #[arg(long, value_parser = parse_frame_interval)]
        range: Option<std::ops::Range<u64>>,
        /// Bundle scale, temporal samples, pure-Rust encoder settings and CPU backend; explicit flags override it.
        /// Previs: 0.25/1/q140/4t, draft: 0.5/2/q120/8t, final: 1.0/4/q100/8t (pipelined).
        #[arg(long, value_enum)]
        quality: Option<QualityProfile>,
        /// Canvas scale in (0,1]; explicit values override the quality profile.
        #[arg(long)]
        scale: Option<f64>,
        /// Exposure samples (1 disables blur; 2-16 override the profile). When newly
        /// enabled, blur uses a half-frame shutter; existing shutter settings are retained.
        #[arg(long, value_parser = parse_temporal_samples)]
        temporal_samples: Option<u8>,
        /// New WAV sidecar for an audio scene; requires --sync-manifest.
        #[arg(long)]
        audio_output: Option<PathBuf>,
        /// New synchronization manifest for an audio scene; requires --audio-output.
        #[arg(long)]
        sync_manifest: Option<PathBuf>,
        /// Preserve integer PCM16 codes when exporting an unchanged decoded PCM16 signal.
        #[arg(long)]
        pcm16_exact: bool,
        /// Mux AV1 video and the scene's mixed PCM S16LE audio into one MP4; no WAV/manifest.
        #[arg(long)]
        single_file_pcm: bool,
        /// Archive this render's captured scene and declared inputs before encoding starts.
        #[arg(long, requires = "snapshot_max_bytes")]
        project_snapshot: Option<PathBuf>,
        /// Maximum snapshot archive bytes; existing destinations are never replaced.
        #[arg(long, requires = "project_snapshot", value_parser = clap::value_parser!(u64).range(1..))]
        snapshot_max_bytes: Option<u64>,
        /// Include managed recipe sources under this additional explicit byte budget.
        #[arg(long, requires = "project_snapshot", value_parser = clap::value_parser!(u64).range(1..))]
        snapshot_managed_max_bytes: Option<u64>,
        /// Encoder speed setting (default 10; explicit values override --quality).
        #[arg(long)]
        speed: Option<u8>,
        /// Encoder quantizer (default 120; explicit values override --quality).
        #[arg(long)]
        quantizer: Option<usize>,
        /// Encoder thread count (default 2; explicit values override --quality).
        #[arg(long)]
        threads: Option<usize>,
        /// Request 2, 4 or 8 AV1 tiles; 0 keeps codec defaults (explicit values override --quality). May change pixels and file size.
        #[arg(long, value_parser = parse_tile_target)]
        tiles: Option<usize>,
        /// Parallel CPU frame-rendering workers (0 or 1 = serial; 2..=32; explicit values override --quality).
        #[arg(long, value_parser = parse_render_workers)]
        render_workers: Option<usize>,
        /// Parallel closed-GOP AV1 encoder contexts (0 or 1 = single context; 2..=16; explicit values override --quality).
        #[arg(long, value_parser = parse_encode_workers)]
        encode_workers: Option<usize>,
        /// Frames per MP4 fragment.
        #[arg(long, default_value_t = 30)]
        fragment_frames: usize,
        /// Render each frame without reading or writing the persistent frame cache.
        #[arg(long)]
        no_frame_cache: bool,
        /// Batch cache writes (1-32); interruption may discard pending cached frames.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=32))]
        cache_batch_size: u8,
        /// Overlap frame rendering and AV1 encoding with a bounded frame queue. Cinema enables this by default unless RVE_CINEMA_PIPELINE=0.
        #[arg(long)]
        pipeline: bool,
        /// Admit PCM16 RF64 inputs with an explicit per-file and aggregate snapshot-store byte limit;
        /// files are copied and fully validated, and this option is unavailable to start/resume-job.
        #[arg(long)]
        rf64_input_max_bytes: Option<u64>,
        /// Explicit `auto`, `cpu`, `cinema`, or `gpu` backend overrides the profile (defaults to `auto`: GPU when available, else CPU).
        #[arg(long, value_enum)]
        backend: Option<BackendChoice>,
        /// Video codec: auto selects hardware H.264 without AV1 fallback. HEVC, alpha overlays and GIF require explicit selection.
        #[arg(long, value_enum, default_value_t = VideoCodecChoice::Auto)]
        video_codec: VideoCodecChoice,
    },
    /// Lint scene structure and likely authoring mistakes without rendering.
    /// Effect: reports only.
    Lint {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Treat warnings as a failing result.
        #[arg(long)]
        deny_warnings: bool,
    },
    /// Describe the scene, asset identity and supported capabilities.
    /// Effect: reports only.
    Inspect {
        /// Scene JSON path.
        scene: PathBuf,
    },
    /// Inspect one HyperFrames HTML file without executing code or loading external files.
    /// Effect: reports only.
    HyperframesInspect {
        /// Input file path.
        input: PathBuf,
    },
    /// Map authored HyperFrames timing to half-open frame intervals without rendering.
    /// Effect: reports only.
    HyperframesTimeline {
        /// Input file path.
        input: PathBuf,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
    },
    /// Inspect bounded AV1/MP4 metadata and first-frame admission without rendering video.
    /// Effect: reports only.
    HyperframesVideoProbe {
        /// Project directory containing the video asset.
        root: PathBuf,
        /// Safe project-relative asset path.
        asset: String,
    },
    /// Import a supported HyperFrames HTML and GSAP subset into a native scene.
    /// Effect: reports on --dry-run; otherwise writes a new scene and optional source record.
    HyperframesImport {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        output: PathBuf,
        /// Numerator of the frame rate.
        #[arg(long, default_value_t = 30)]
        fps_numerator: u32,
        /// Denominator of the frame rate.
        #[arg(long, default_value_t = 1)]
        fps_denominator: u32,
        /// Return the converted scene without publishing a file.
        #[arg(long)]
        dry_run: bool,
        /// Record source identity beside the new scene.
        #[arg(long, conflicts_with = "dry_run")]
        record_source: bool,
        /// Project-relative font file for supported text layers.
        #[arg(long, requires = "font_family")]
        font_path: Option<String>,
        /// Exact family name inside the supplied font file.
        #[arg(long, requires = "font_path")]
        font_family: Option<String>,
    },
    /// Inspect active composition and layer clocks at one frame without rendering pixels.
    /// Effect: reports only.
    InspectFrame {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, required_unless_present = "time", conflicts_with = "time")]
        frame: Option<u64>,
        /// Exact decimal or rational seconds; select floor(time × scene FPS).
        #[arg(long, conflicts_with = "frame")]
        time: Option<preview_time::PreviewTime>,
    },
    /// Print or save the generated versioned JSON Schema.
    /// Effect: reports; --output creates or replaces the schema file.
    Schema {
        /// Schema or catalogue version.
        #[arg(long, default_value_t = rve_scene::SCHEMA_VERSION)]
        version: u32,
        /// Optional destination for the generated output.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Explicitly migrate a scene into a new file beside its original assets.
    /// Effect: writes a new scene.
    Migrate {
        /// Input scene JSON path.
        scene: PathBuf,
        /// New scene output path; an existing file is never replaced.
        #[arg(long)]
        output: PathBuf,
        /// Target schema version.
        #[arg(long, default_value_t = rve_scene::SCHEMA_VERSION)]
        target_version: u32,
    },
    /// Migrate verified recipe ownership into an independent scene file.
    /// Effect: writes a new scene.
    MigrateManaged {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
        /// Target schema version. Defaults to the current scene schema.
        #[arg(long)]
        target_version: Option<u32>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProjectCommand {
    /// Copy a selected PNG/SVG or supported AV1/MP4 into a new sibling scene.
    /// Effect: writes a new scene and creates or reuses a media file.
    ImportMedia {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Explicit asset ID; otherwise choose an unused deterministic ID.
        #[arg(long)]
        asset_id: Option<String>,
        /// Explicit root-layer ID; otherwise choose an unused deterministic ID.
        #[arg(long)]
        layer_id: Option<String>,
    },
    /// Restore a verified declared archive with target-filesystem path checks.
    /// Effect: writes a new directory.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    RestoreDeclared {
        /// Input package path.
        package: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Maximum admitted archive size in bytes.
        #[arg(long)]
        max_bytes: u64,
    },
    /// Verify archive structure and hashes without extracting or authenticating it.
    /// Effect: reports only.
    VerifyDeclared {
        /// Input package path.
        package: PathBuf,
        /// Maximum admitted archive size in bytes.
        #[arg(long)]
        max_bytes: u64,
    },
    /// Package one captured project snapshot, optionally with an edited scene draft.
    /// Effect: writes a new archive.
    PackageCaptured {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Maximum archive size in bytes; temporary snapshots are additional.
        #[arg(long)]
        max_bytes: u64,
        /// Bounded scene JSON draft to combine with the captured input snapshots.
        #[arg(long)]
        scene_draft: Option<PathBuf>,
        /// Project-relative extra file to include; repeat for each file.
        #[arg(long, requires = "max_extra_bytes")]
        extra: Vec<String>,
        /// Maximum total bytes and per-file size of explicit extras.
        #[arg(long, requires = "extra")]
        max_extra_bytes: Option<u64>,
        /// Include verified managed recipe sources referenced by the scene.
        #[arg(long, requires = "max_managed_bytes")]
        include_managed: bool,
        /// Maximum total bytes of captured managed recipe sources.
        #[arg(long, requires = "include_managed")]
        max_managed_bytes: Option<u64>,
    },
    /// Export declared inputs and optional explicit extras; not a complete project archive.
    /// Effect: writes a new archive.
    PackageDeclared {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Maximum total output file size; temporary input snapshots are additional.
        #[arg(long)]
        max_bytes: u64,
        /// Project-relative extra file to include; repeat for each file.
        #[arg(long, requires = "max_extra_bytes")]
        extra: Vec<String>,
        /// Maximum total bytes of explicit extras and maximum size of each extra.
        #[arg(long, requires = "extra")]
        max_extra_bytes: Option<u64>,
        /// Include verified managed recipe sources referenced by the scene.
        #[arg(long, requires = "max_managed_bytes")]
        include_managed: bool,
        /// Maximum total bytes of captured managed recipe sources.
        #[arg(long, requires = "include_managed")]
        max_managed_bytes: Option<u64>,
    },
    /// Audit declared font, visual, and audio input snapshots as versioned JSON.
    /// Effect: reports only.
    Inputs {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Include input sizes in the report.
        #[arg(long)]
        sizes: bool,
    },
    /// Create an editable project directory with a scene and licensed fonts.
    /// Effect: writes a new directory.
    New {
        /// Directory path.
        directory: PathBuf,
        /// Style name.
        #[arg(long, default_value = "flat-vector")]
        style: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum FontCommand {
    /// Replace the scene in place after removing unused font declarations.
    /// Effect: replaces SCENE (guarded by --expected-hash).
    PruneUnused {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
    },
}
#[derive(Subcommand)]
pub(crate) enum MotionCommand {
    /// Compile a motion recipe into isolated scenes and a shader-transition timeline.
    /// Effect: writes a new timeline and scenes.
    CompileTimeline {
        /// Input file path.
        input: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// JSON path containing variable overrides.
        #[arg(long)]
        variables: Option<PathBuf>,
    },
    /// Compile motion JSON into a native scene with the current schema version.
    /// Effect: creates or replaces the output scene.
    Compile {
        /// Input file path.
        input: PathBuf,
        /// Scene output; defaults to INPUT with a .scene.json extension.
        #[arg(long)]
        output: Option<PathBuf>,
        /// JSON object containing declared variable overrides.
        #[arg(long)]
        variables: Option<PathBuf>,
        /// Optional non-destructive overrides JSON (`elements` / `scenes`) layered over the document.
        #[arg(long)]
        overrides: Option<PathBuf>,
    },
    /// Validate and summarize a compact motion composition, including lint warnings.
    /// Effect: reports only.
    Inspect {
        /// Input file path.
        input: PathBuf,
        /// JSON object containing declared variable overrides.
        #[arg(long)]
        variables: Option<PathBuf>,
        /// Prospective scene path; used only to resolve its asset root, never written.
        /// Optional destination for the generated output.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Optional non-destructive overrides JSON (`elements` / `scenes`) layered over the document.
        #[arg(long)]
        overrides: Option<PathBuf>,
    },
    /// Create a ready-to-compile motion project with the bundled font.
    /// Effect: writes motion.json, may replace existing fonts, and concurrent creation may replace files.
    Init {
        /// Directory path.
        directory: PathBuf,
        /// Template name.
        #[arg(long, default_value = "title")]
        template: String,
        /// Colour style: ember, paper, ink, signal or moss.
        #[arg(long, default_value = "ember")]
        style: String,
    },
    /// Print the one-page motion field reference, or the section matching TOPIC.
    /// Effect: reports only.
    Reference {
        /// Part of a section heading, e.g. `layout`, `limits`, `element`.
        topic: Option<String>,
    },
    /// List built-in motion templates.
    /// Effect: reports only.
    Templates,
    /// Print the machine-readable motion.json specification or a GBNF constrained-decoding grammar (--gbnf).
    /// Effect: reports only.
    Spec {
        /// Emit a llama.cpp/ollama-compatible GBNF grammar for constrained LLM generation.
        #[arg(long)]
        gbnf: bool,
    },
    /// Convert a structured Markdown script (`##` scenes, `>` quotes, `-` bullets, code blocks, `[3d:stage]`) into an editable motion.json.
    /// Effect: creates or replaces motion.json.
    FromMd(crate::motion_from_md::FromMdArgs),
}

#[derive(Subcommand)]
pub(crate) enum ComposeCommand {
    /// Validate a storyboard and summarize its shots without writing a scene.
    /// Effect: reports only.
    Inspect {
        /// Input file path.
        input: PathBuf,
    },
    /// Write an acceptance report, replacing the output file if it exists.
    /// Effect: creates or replaces output.
    Report {
        /// Input storyboard path.
        #[arg(long)]
        storyboard: PathBuf,
        /// Input scene JSON path.
        #[arg(long)]
        scene: PathBuf,
        /// Input video path.
        #[arg(long)]
        video: PathBuf,
        /// Contact sheet path.
        #[arg(long)]
        sheet: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Compile storyboard JSON through rve-compose into a renderable scene.
    /// Effect: creates or replaces the scene and optional PNG sheet.
    Storyboard {
        /// Input file path.
        input: PathBuf,
        /// Scene output; defaults to INPUT with a .scene.json extension.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Canvas width in pixels.
        #[arg(long, default_value_t = 1920)]
        width: u32,
        /// Canvas height in pixels.
        #[arg(long, default_value_t = 1080)]
        height: u32,
        /// Frame rate.
        #[arg(long, default_value_t = 60)]
        fps: u32,
        /// Font path relative to the compiled scene's project root.
        #[arg(long, default_value = "assets/NotoSans-Regular.ttf")]
        font: String,
        /// Font family name.
        #[arg(long, default_value = "Noto Sans")]
        family: String,
        /// Optional contact-sheet PNG with one midpoint per storyboard shot.
        #[arg(long)]
        sheet: Option<PathBuf>,
        /// Contact-sheet cells per row.
        #[arg(long, default_value_t = 3)]
        sheet_columns: u32,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
}

#[derive(Subcommand)]
pub(crate) enum MiracleCommand {
    /// Inspect exact layer paths, depth, content and world labels without rendering.
    /// Effect: reports only.
    Inspect {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, default_value_t = 0)]
        frame: u64,
        /// Maximum layer count.
        #[arg(long, default_value_t = 256)]
        max_layers: usize,
    },
    /// Render the frame and write a verified layer/depth bundle directory.
    /// Effect: creates a bundle directory; concurrent destination creation may replace files.
    Decompose {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, default_value_t = 0)]
        frame: u64,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
        /// Maximum layer count.
        #[arg(long, default_value_t = 256)]
        max_layers: usize,
        /// Maximum pixel count.
        #[arg(long, default_value_t = 33_554_432)]
        max_pixels: u64,
        /// Alpha cutoff.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8))]
        alpha_threshold: u8,
    },
    /// Pick the topmost extracted layer at a pixel.
    /// Effect: reports only.
    Pick {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Frame index on the scene clock.
        #[arg(long, default_value_t = 0)]
        frame: u64,
        /// Pixel column from the left edge.
        #[arg(long)]
        x: u32,
        /// Pixel row from the top edge.
        #[arg(long)]
        y: u32,
        /// Rendering backend.
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
        /// Maximum layer count.
        #[arg(long, default_value_t = 256)]
        max_layers: usize,
        /// Alpha cutoff.
        #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8))]
        alpha_threshold: u8,
    },
    /// Apply a Miracle local edit plan to a new scene beside the source.
    /// Effect: writes a new sibling scene.
    Edit {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input plan path.
        #[arg(long)]
        plan: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum ModelCommand {
    /// Read glTF/GLB metadata without writing project files.
    /// Effect: reports only.
    Inspect {
        /// Input file path.
        file: PathBuf,
        /// Maximum admitted model size in bytes.
        #[arg(long, default_value_t = 256 * 1024 * 1024)]
        max_bytes: u64,
        /// List animation indices and names for use with model import --animation.
        #[arg(long)]
        clips: bool,
    },
    /// Import a glTF/GLB model into a scene with one native scene3d layer.
    /// Effect: writes a new scene or replaces the scene named by --project, with model assets.
    Import(model_import::Args),
    /// Export one native 3D layer's depth and coverage as PNG or OpenEXR.
    /// Effect: writes a new PNG or OpenEXR.
    Depth(model_import::DepthArgs),
    /// Export one native 3D layer as scene-linear premultiplied FLOAT OpenEXR.
    /// Effect: writes a new OpenEXR.
    Beauty(model_import::BeautyArgs),
    /// Stage a self-contained GLB in a project for subsequent model import.
    /// Effect: writes a new file or reuses an identical staged file.
    Stage(model_import::StageArgs),
    /// Export a 2D orthographic blueprint and optional horizontal cross-section SVG from a native 3D scene layer.
    /// Effect: creates or replaces SVG.
    Blueprint(crate::blueprint::BlueprintArgs),
}

#[derive(Subcommand)]
pub(crate) enum StyleCommand {
    /// Apply complete spectral event suggestions to existing root-clock recipe events.
    /// Effect: writes a new request.
    BindSpectralEvents {
        /// Input request JSON path.
        request: PathBuf,
        /// Input analysis path.
        analysis: PathBuf,
        /// Verify the current analyzed scene and request audio snapshots.
        #[arg(long)]
        source_scene: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Prepare independently faded image/caption storyboard shots.
    /// Effect: writes a new definition.
    Storyboard {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Read source PNG dimensions from an existing scene (layout versions 2–5).
        #[arg(long)]
        assets_from: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Prepare a bounded data-domain line chart with reveal and timed markers.
    /// Effect: writes a new definition.
    LineChart {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Prepare a bounded shared-domain chart with independently revealed series.
    /// Effect: writes a new definition.
    MultiLineChart {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// List built-in palettes or the versioned style catalogue.
    /// Effect: reports only.
    List {
        /// Catalogue version to inspect.
        #[arg(long, value_enum)]
        catalogue_version: Option<CatalogueChoice>,
    },
    /// Write a style definition for a bounded isometric extrusion layout.
    /// Effect: writes a new definition.
    Isometric {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Write a style definition for 1–16 independently timed caption panels.
    /// Effect: writes a new definition.
    Captions {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Map a caption layout into a normalized safe area and save an editable layout.
    /// Effect: writes a new layout.
    CaptionSafeArea {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Normalized left coordinate in the canvas.
        #[arg(long)]
        x: f64,
        /// Normalized top coordinate in the canvas.
        #[arg(long)]
        y: f64,
        /// Normalized width of the safe rectangle.
        #[arg(long)]
        width: f64,
        /// Normalized height of the safe rectangle.
        #[arg(long)]
        height: f64,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Fit a source-verified caption scene's text within each moving panel.
    /// Effect: writes a new output.
    FitCaptions {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Input layout JSON path.
        layout: PathBuf,
        /// Input request JSON path.
        request: PathBuf,
        /// Minimum candidate text size in pixels.
        #[arg(long)]
        min_size: f64,
        /// Maximum candidate text size in pixels.
        #[arg(long)]
        max_size: f64,
        /// Number of search steps.
        #[arg(long, default_value_t = 17)]
        steps: u8,
        /// Horizontal text alignment.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        horizontal_align: TextBoxAlignment,
        /// Vertical text alignment.
        #[arg(long, value_enum, default_value_t = TextBoxAlignment::Center)]
        vertical_align: TextBoxAlignment,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Inspect authored full-opacity caption holds against a chosen scalar-rate limit.
    /// Effect: reports only.
    CaptionReading {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Input request JSON path.
        request: PathBuf,
        /// Maximum Unicode scalars per second.
        #[arg(long)]
        max_scalars_per_second: u32,
        /// Also compare extended grapheme clusters to a separately chosen rate.
        #[arg(long)]
        max_graphemes_per_second: Option<u32>,
    },
    /// Bind authored root word cues to caption request text and exact frame events.
    /// Effect: writes a new output.
    CaptionCues {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Input request JSON path.
        request: PathBuf,
        /// Input cue data path.
        #[arg(long)]
        cues: PathBuf,
        /// Import root cues from a matching, validated scene in this project.
        #[arg(long)]
        audio_scene: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Append authored SRT blocks and bind them to caption cue windows.
    /// Effect: writes a new output.
    CaptionSrt {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Input request JSON path.
        request: PathBuf,
        /// Input SRT subtitle file.
        #[arg(long)]
        srt: PathBuf,
        /// Input cue data path.
        #[arg(long)]
        cues: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Prepare independently held image rotations around local pivots.
    /// Effect: writes a new definition.
    Cutouts {
        /// Input layout JSON path.
        layout: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Build the orbital HUD with percent labels derived from its clamped channel values.
    /// Effect: writes a new output.
    Orbital {
        /// Input request JSON path.
        request: PathBuf,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Expand typed content, theme and timing without running a script or renderer.
    /// Effect: writes a new scene.
    Compile {
        /// Input style definition path.
        definition: PathBuf,
        /// Input request JSON path.
        request: PathBuf,
        /// Bind vector reveal timing through a separately versioned overlay.
        #[arg(long)]
        timing: Option<PathBuf>,
        /// Bind liquid blob keyframe timing with its separate versioned overlay.
        #[arg(long)]
        liquid_timing: Option<PathBuf>,
        /// Apply a separately versioned Scene11 held-vector geometry overlay.
        #[arg(long)]
        boil: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Verify the prior compile report and scene, then publish a new standalone scene.
    /// Effect: writes a new scene.
    Recompose {
        /// Previous definition path.
        old_definition: PathBuf,
        /// Previous request path.
        old_request: PathBuf,
        /// Previous report path.
        old_report: PathBuf,
        /// Current scene path.
        current_scene: PathBuf,
        /// New definition path.
        new_definition: PathBuf,
        /// New request path.
        new_request: PathBuf,
        /// Previous timing path.
        #[arg(long)]
        old_timing: Option<PathBuf>,
        /// New timing path.
        #[arg(long)]
        new_timing: Option<PathBuf>,
        /// Previous liquid timing path.
        #[arg(long)]
        old_liquid_timing: Option<PathBuf>,
        /// New liquid timing path.
        #[arg(long)]
        new_liquid_timing: Option<PathBuf>,
        /// Prior held-vector overlay used to generate the current Scene11.
        #[arg(long)]
        old_boil: Option<PathBuf>,
        /// Replacement held-vector overlay for the new Scene11.
        #[arg(long)]
        new_boil: Option<PathBuf>,
        /// Destination path for the command output.
        #[arg(long)]
        output: PathBuf,
    },
    /// Replace the scene in place with changed color tokens for one managed recipe instance.
    /// Effect: replaces SCENE and may write a source; unchanged themes only report.
    Theme {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Managed instance identifier.
        #[arg(long)]
        instance: String,
        /// Current project content hash returned by `rve inspect`.
        #[arg(long)]
        expected_hash: String,
        /// JSON object mapping existing theme-token names to RGBA arrays.
        #[arg(long)]
        tokens: PathBuf,
    },
    /// Attach, recompose or detach an isolated managed recipe instance.
    Instance {
        #[command(subcommand)]
        command: InstanceCommand,
    },
    /// Verify, recompose or detach a whole-scene managed recipe.
    Whole {
        #[command(subcommand)]
        command: WholeCommand,
    },
    /// Print an independently versioned authoring input or catalogue output contract.
    /// Effect: reports; --output writes a new schema file.
    Schema {
        /// Output or operation kind.
        #[arg(long, value_enum)]
        kind: RecipeSchemaChoice,
        /// Optional destination for the generated output.
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum InstanceCommand {
    /// Replace the scene in place after attaching a recipe instance.
    /// Effect: replaces SCENE and may write an immutable recipe source.
    Attach {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
        /// JSON file containing a typed RecipeBuild.
        #[arg(long)]
        recipe: PathBuf,
    },
    /// Replace the scene in place after recompiling one verified instance.
    /// Effect: replaces SCENE and may write an immutable recipe source.
    Compose {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
        /// Managed instance identifier.
        #[arg(long)]
        instance: String,
        /// Input recipe JSON path.
        #[arg(long)]
        recipe: PathBuf,
    },
    /// Replace the scene in place after removing a receipt while retaining the visual graph.
    /// Effect: replaces SCENE (guarded by --expected-hash).
    Detach {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
        /// Managed instance identifier.
        #[arg(long)]
        instance: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum WholeCommand {
    /// Verify the whole scene against its stored immutable source.
    /// Effect: reports only.
    Verify {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
    },
    /// Replace the scene in place with a new typed recipe after verifying ownership.
    /// Effect: replaces SCENE and may write an immutable recipe source.
    Compose {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
        /// Input recipe JSON path.
        #[arg(long)]
        recipe: PathBuf,
    },
    /// Replace the scene in place after removing ownership without requiring the original source.
    /// Effect: replaces SCENE (guarded by --expected-hash).
    Detach {
        /// Input scene JSON path.
        scene: PathBuf,
        /// Expected current project content hash returned by inspect.
        #[arg(long)]
        expected_hash: String,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum TextBoxAlignment {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ImageFitChoice {
    Contain,
    Cover,
    Fill,
    None,
    ScaleDown,
}

impl ImageFitChoice {
    pub(crate) fn engine(self) -> rve_project::image_box::ImageFit {
        // CLI values map to the reusable Rust placement implementation.
        match self {
            Self::Contain => rve_project::image_box::ImageFit::Contain,
            Self::Cover => rve_project::image_box::ImageFit::Cover,
            Self::Fill => rve_project::image_box::ImageFit::Fill,
            Self::None => rve_project::image_box::ImageFit::None,
            Self::ScaleDown => rve_project::image_box::ImageFit::ScaleDown,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Contain => "contain",
            Self::Cover => "cover",
            Self::Fill => "fill",
            Self::None => "none",
            Self::ScaleDown => "scale-down",
        }
    }
}

impl TextBoxAlignment {
    pub(crate) fn engine(self) -> rve_project::text_box::TextBoxAlign {
        // CLI names describe block placement, independent of paragraph direction.
        match self {
            Self::Start => rve_project::text_box::TextBoxAlign::Start,
            Self::Center => rve_project::text_box::TextBoxAlign::Center,
            Self::End => rve_project::text_box::TextBoxAlign::End,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Center => "center",
            Self::End => "end",
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum CatalogueChoice {
    #[value(name = "2")]
    V2,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum RecipeSchemaChoice {
    Definition,
    Request,
    Catalogue,
    Timing,
    LiquidTiming,
    LiquidTimingV2,
    Boil,
}

// Profiles affect rendering only; absent profiles preserve the scene's authored settings.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum QualityProfile {
    Previs,
    Draft,
    Final,
}

impl QualityProfile {
    pub(crate) fn settings(self) -> (f64, u8, BackendChoice) {
        match self {
            Self::Previs => (0.25, 1, BackendChoice::Auto),
            Self::Draft => (0.5, 2, BackendChoice::Auto),
            Self::Final => (1.0, 4, BackendChoice::Auto),
        }
    }
    pub(crate) fn encoder_settings(self) -> (u8, usize, usize, usize, bool) {
        match self {
            Self::Previs => (10, 140, 4, 4, true),
            Self::Draft => (10, 120, 4, 8, true),
            Self::Final => (8, 100, 8, 8, true),
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Previs => "previs",
            Self::Draft => "draft",
            Self::Final => "final",
        }
    }
}

pub(crate) fn quality_encoder_settings(
    profile: Option<QualityProfile>,
    speed: Option<u8>,
    quantizer: Option<usize>,
    threads: Option<usize>,
    tiles: Option<usize>,
    pipeline: bool,
) -> (u8, usize, usize, usize, bool) {
    let defaults = profile.map(QualityProfile::encoder_settings);
    (
        speed.or(defaults.map(|v| v.0)).unwrap_or(10),
        quantizer.or(defaults.map(|v| v.1)).unwrap_or(120),
        threads.or(defaults.map(|v| v.2)).unwrap_or(2),
        tiles.or(defaults.map(|v| v.3)).unwrap_or(0),
        pipeline || defaults.is_some_and(|v| v.4),
    )
}

pub(crate) fn quality_worker_settings(
    profile: Option<QualityProfile>,
    render_workers: Option<usize>,
    encode_workers: Option<usize>,
) -> (usize, usize) {
    let default_workers = if profile.is_some() { 4 } else { 0 };
    (
        render_workers.unwrap_or(default_workers),
        encode_workers.unwrap_or(default_workers),
    )
}

pub(crate) fn parse_temporal_samples(value: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .ok()
        .filter(|samples| (1..=16).contains(samples))
        .ok_or_else(|| "temporal samples must be an integer in 1..=16".into())
}

pub(crate) fn quality_settings(
    profile: Option<QualityProfile>,
    scale: Option<f64>,
    samples: Option<u8>,
    backend: Option<BackendChoice>,
) -> (f64, Option<u8>, BackendChoice) {
    let defaults = profile.map(QualityProfile::settings);
    (
        scale.or(defaults.map(|v| v.0)).unwrap_or(1.0),
        samples.or(defaults.map(|v| v.1)),
        backend
            .or(defaults.map(|v| v.2))
            .unwrap_or(BackendChoice::Auto),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum BackendChoice {
    /// Automatically use GPU (Metal/DX12/Vulkan) when available, falling back to CPU.
    Auto,
    /// Software CPU renderer (bit-exact across all hosts).
    Cpu,
    /// Path tracing for embedded 3D. Automatic hardware ray queries, then GPU compute and CPU fallback. Set RVE_CINEMA_GPU=0 for the CPU reference.
    Cinema,
    /// Hardware GPU renderer (requires a build with `--features gpu` and a usable adapter).
    Gpu,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ExtrapolateChoice {
    Extend,
    Clamp,
    Wrap,
    Identity,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum StringInterpolationChoice {
    Template,
    Color,
}

impl ExtrapolateChoice {
    pub(crate) fn engine(self) -> rve_compose::interpolate::Extrapolate {
        use rve_compose::interpolate::Extrapolate;
        match self {
            Self::Extend => Extrapolate::Extend,
            Self::Clamp => Extrapolate::Clamp,
            Self::Wrap => Extrapolate::Wrap,
            Self::Identity => Extrapolate::Identity,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum CurveChoice {
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InQuart,
    OutQuart,
    InOutQuart,
    InQuint,
    OutQuint,
    InOutQuint,
    InSine,
    OutSine,
    InOutSine,
    InExpo,
    OutExpo,
    InOutExpo,
    InCirc,
    OutCirc,
    InOutCirc,
    InBack,
    OutBack,
    InOutBack,
    InElastic,
    OutElastic,
    InOutElastic,
    InBounce,
    OutBounce,
    InOutBounce,
    Step,
}

impl CurveChoice {
    pub(crate) fn engine(self) -> rve_compose::interpolate::Curve {
        use rve_compose::interpolate::Curve;
        // Keep CLI choices mapped explicitly to the shared interpolation implementation.
        match self {
            Self::Linear => Curve::Linear,
            Self::InQuad => Curve::InQuad,
            Self::OutQuad => Curve::OutQuad,
            Self::InOutQuad => Curve::InOutQuad,
            Self::InCubic => Curve::InCubic,
            Self::OutCubic => Curve::OutCubic,
            Self::InOutCubic => Curve::InOutCubic,
            Self::InQuart => Curve::InQuart,
            Self::OutQuart => Curve::OutQuart,
            Self::InOutQuart => Curve::InOutQuart,
            Self::InQuint => Curve::InQuint,
            Self::OutQuint => Curve::OutQuint,
            Self::InOutQuint => Curve::InOutQuint,
            Self::InSine => Curve::InSine,
            Self::OutSine => Curve::OutSine,
            Self::InOutSine => Curve::InOutSine,
            Self::InExpo => Curve::InExpo,
            Self::OutExpo => Curve::OutExpo,
            Self::InOutExpo => Curve::InOutExpo,
            Self::InCirc => Curve::InCirc,
            Self::OutCirc => Curve::OutCirc,
            Self::InOutCirc => Curve::InOutCirc,
            Self::InBack => Curve::InBack,
            Self::OutBack => Curve::OutBack,
            Self::InOutBack => Curve::InOutBack,
            Self::InElastic => Curve::InElastic,
            Self::OutElastic => Curve::OutElastic,
            Self::InOutElastic => Curve::InOutElastic,
            Self::InBounce => Curve::InBounce,
            Self::OutBounce => Curve::OutBounce,
            Self::InOutBounce => Curve::InOutBounce,
            Self::Step => Curve::Step,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum VideoCodecChoice {
    /// Automatic hardware H.264 with no fallback to AV1.
    Auto,
    /// Legacy AV1 (requires av1-export at build time).
    #[cfg_attr(not(feature = "av1-export"), value(hide = true))]
    Av1,
    /// Hardware H.264 (VideoToolbox or vendor-h264 NVENC/AMF/QSV) with Rust AAC-LC.
    H264Hw,
    /// Hardware HEVC/H.265 (macOS VideoToolbox) with Rust AAC-LC.
    HevcHw,
    /// Apple ProRes 4444 (.mov) with 12-bit colour, 16-bit alpha and PCM16 audio.
    Prores4444,
    /// VP9 WebM (.webm) with alpha channel (`yuva420p`) and Opus audio.
    WebmAlpha,
    /// Transparent animated GIF (.gif) with per-frame palettes (silent).
    Gif,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum TransitionChoice {
    FlashThroughWhite,
    ChromaticSplit,
    WhipPan,
    CinematicZoom,
    GravitationalLens,
    SdfIris,
    RippleWaves,
    LightLeak,
    Crossfade,
    RidgedBurn,
    SwirlVortex,
}

impl TransitionChoice {
    pub(crate) fn engine(self) -> rve_render::TransitionKind {
        match self {
            Self::FlashThroughWhite => rve_render::TransitionKind::FlashThroughWhite,
            Self::ChromaticSplit => rve_render::TransitionKind::ChromaticSplit,
            Self::WhipPan => rve_render::TransitionKind::WhipPan,
            Self::CinematicZoom => rve_render::TransitionKind::CinematicZoom,
            Self::GravitationalLens => rve_render::TransitionKind::GravitationalLens,
            Self::SdfIris => rve_render::TransitionKind::SdfIris,
            Self::RippleWaves => rve_render::TransitionKind::RippleWaves,
            Self::LightLeak => rve_render::TransitionKind::LightLeak,
            Self::Crossfade => rve_render::TransitionKind::Crossfade,
            Self::RidgedBurn => rve_render::TransitionKind::RidgedBurn,
            Self::SwirlVortex => rve_render::TransitionKind::SwirlVortex,
        }
    }
}

impl BackendChoice {
    pub(crate) fn engine(self) -> Result<Backend, Box<dyn Error>> {
        match self {
            Self::Auto => Ok(if rve_render::gpu_available() {
                Backend::Gpu
            } else {
                Backend::Cpu
            }),
            Self::Cpu => Ok(Backend::Cpu),
            Self::Cinema => Ok(Backend::Cinema),
            Self::Gpu if cfg!(feature = "gpu") => Ok(Backend::Gpu),
            Self::Gpu => Err("GPU support requires a build with --features gpu".into()),
        }
    }
    pub(crate) fn cache_tag_for(backend: Backend) -> &'static str {
        match backend {
            Backend::Cpu => "cpu-linear-v1",
            Backend::Cinema => rve_render::scene3d::cinema::cache_tag(),
            Backend::Gpu => "vello-linear-v1",
        }
    }
    pub(crate) fn cache_tag(self) -> &'static str {
        Self::cache_tag_for(self.engine().unwrap_or(Backend::Cpu))
    }
}

pub(crate) fn parse_tile_target(value: &str) -> Result<usize, String> {
    let requested: usize = value
        .parse()
        .map_err(|_| "tile target must be 0, 2, 4 or 8")?;
    // Validate at argument admission, before project snapshots or output directories are created.
    rve_media::ExportTuning::default()
        .with_tile_target(requested)
        .map(|tuning| tuning.requested_tiles())
        .map_err(|error| error.to_string())
}

pub(crate) fn parse_render_workers(value: &str) -> Result<usize, String> {
    let requested: usize = value
        .parse()
        .map_err(|_| "render workers must be an integer in 0..=32")?;
    rve_media::ExportTuning::default()
        .with_render_workers(requested)
        .map(|tuning| tuning.render_workers())
        .map_err(|error| error.to_string())
}

pub(crate) fn parse_encode_workers(value: &str) -> Result<usize, String> {
    let requested: usize = value
        .parse()
        .map_err(|_| "encode workers must be an integer in 0..=16")?;
    rve_media::ExportTuning::default()
        .with_encode_workers(requested)
        .map(|tuning| tuning.encode_workers())
        .map_err(|error| error.to_string())
}
