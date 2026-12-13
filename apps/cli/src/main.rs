use clap::Parser;
use rve_compose::{Font, storyboard::Storyboard};
use rve_project::{FrameCache, Project};
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

mod animated_media;
mod audio_fx;
mod audio_stems;
mod blueprint;
mod caption_add;
mod caption_common;
mod caption_look;
mod captured_archive_cli;
mod chroma_diagnostic;
mod cli_reference;
mod compare_sheet;
mod composition_jobs;
mod continuity_check;
mod cue_scene;
mod dialogue_cut;
mod dialogue_timeline;
#[cfg(test)]
mod documentation_examples;
mod editorial_compare;
mod event_binding;
mod explain;
mod group_entrance;
mod hardware_encode;
mod inspect_frame;
mod line_edit;
mod lottie_import;
mod lut_apply;
mod media_import;
mod model_import;
mod motion_from_md;
mod motion_md;
mod motion_timeline;
mod mouth_cues;
mod music_synth;
mod nle_export;
mod palette_review;
mod prefilter_png;
mod preview_sheet;
mod preview_time;
mod project_inputs;
mod agent_entry;
mod qa_check;
mod render_snapshot;
mod scopes;
mod sfx_synth;
mod short_plan;
mod snapshot;
mod spectral_onsets;
mod speech_assemble;
mod speech_audition;
mod speech_captions;
mod speech_request;
mod speech_take_review;
mod staging_review;
mod story_route;
mod storyboard_segments;
mod subtitle_sync;
mod svg_explode;
mod tex_gen;
mod trace_svg;
mod transients;
mod transition_ease;
mod transition_job;
mod transition_multiscene;
mod transition_timeline;
mod verify_bundle;
mod verify_video_timing;
mod verify_wav;
mod watch;
mod yt_package;

mod cli_args;
mod managed_and_agent;
use cli_args::*;
use managed_and_agent::*;

fn main() {
    // Cover indirect exports from managed jobs as well as direct CLI calls.
    #[cfg(not(feature = "av1-export"))]
    rve_media::disable_av1_encoding();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                error.exit();
            }
            // Keep malformed agent arguments machine-readable, alongside engine operation errors.
            eprintln!(
                "{}",
                json!({"error":{"code":"invalid_arguments","message":error.to_string()}})
            );
            std::process::exit(2);
        }
    };
    if let Command::Agent { root } = &cli.command {
        if let Err(error) = serve_agent(root) {
            eprintln!(
                "{}",
                json!({"error":{"code":"operation_failed","message":error.to_string()}})
            );
            std::process::exit(2);
        }
        return;
    }
    match run(cli.command) {
        Ok(CommandOutput::Json(result)) => println!(
            "{}",
            serde_json::to_string_pretty(&result).expect("JSON result is serializable")
        ),
        Ok(CommandOutput::Markdown(text)) => print!("{text}"),
        Err(error) => {
            eprintln!(
                "{}",
                json!({"error":{"code":"operation_failed","message":error.to_string()}})
            );
            std::process::exit(2);
        }
    }
}

fn timing_source<'a>(
    vector: Option<&'a rve_project::style::RecipeTimingOverlay>,
    liquid: Option<&'a rve_project::style::LiquidTimingInput>,
) -> rve_project::style::TimingSource<'a> {
    match (vector, liquid) {
        (Some(vector), None) => rve_project::style::TimingSource::Vector(vector),
        (None, Some(rve_project::style::LiquidTimingInput::V1(liquid))) => {
            rve_project::style::TimingSource::Liquid(liquid)
        }
        (None, Some(rve_project::style::LiquidTimingInput::V2(liquid))) => {
            rve_project::style::TimingSource::LiquidV2(liquid)
        }
        (None, None) => rve_project::style::TimingSource::None,
        (Some(vector), Some(liquid)) => rve_project::style::TimingSource::Combined(vector, liquid),
    }
}

fn wait_cli_job(
    engine: rve_agent::Engine,
    initial: rve_agent::JobStatus,
    verb: &str,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<Value, Box<dyn Error>> {
    // Print the durable identifier before waiting so an interrupted job can be resumed.
    eprintln!("{verb} job {}", initial.job_id);
    let mut cancellation_requested = false;
    loop {
        if !cancellation_requested
            && cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            // After admission, forward SIGINT to the job and wait for its staged-output cleanup.
            engine.cancel_render(rve_agent::JobRequest {
                job_id: initial.job_id.clone(),
            })?;
            cancellation_requested = true;
        }
        let status = engine.get_render_status(rve_agent::JobRequest {
            job_id: initial.job_id.clone(),
        })?;
        if status.state.is_terminal() {
            if status.state != rve_agent::JobState::Completed {
                return Err(format!(
                    "{verb} job {} ended {:?}: {:?}",
                    status.job_id, status.state, status.error
                )
                .into());
            }
            return Ok(serde_json::to_value(status)?);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

// The signal flag remains owned by the caller while the queued job is polled.
type SubmittedCliJob = (rve_agent::JobStatus, Option<Arc<AtomicBool>>);

fn submit_cli_job(
    engine: &rve_agent::Engine,
    request: rve_agent::RenderVideo,
    preserve: bool,
    rf64_max_bytes: Option<u64>,
    tiles: usize,
    cache_batch_size: usize,
) -> Result<SubmittedCliJob, Box<dyn Error>> {
    if rf64_max_bytes == Some(0) {
        return Err("--rf64-input-max-bytes must be positive".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    // Each foreground CLI command submits once. Install its process-wide handler
    // before admission, and fail rather than replacing any existing handler.
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let status = engine.render_video_cli_with_recovery_batch_cancellable(
        request,
        || cancel.load(Ordering::Acquire),
        preserve,
        rf64_max_bytes,
        tiles,
        cache_batch_size,
    )?;
    // Ordinary inputs and RF64 inputs both wait for cooperative worker cleanup.
    Ok((status, Some(cancel)))
}

fn publish_canvas_edit(
    input: &std::path::Path,
    output: &std::path::Path,
    document: &rve_project::canvas_scene::CanvasDocument,
) -> Result<(), Box<dyn Error>> {
    let input_parent = input
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let output_parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    // A new document must keep its existing relative asset paths meaningful.
    if fs::canonicalize(input_parent)? != fs::canonicalize(output_parent)? {
        return Err("edited canvas document must be saved beside its source".into());
    }
    rve_project::atomic_write_new(output, &serde_json::to_vec_pretty(document)?)?;
    Ok(())
}

fn validate_ecproj_stills(
    scene: &rve_scene::Scene,
    root: &std::path::Path,
) -> Result<(), Box<dyn Error>> {
    let inputs = rve_render::RendererInputs::load_with_limits(
        scene,
        root,
        &rve_scene::ResourceLimits::default(),
    )?;
    let mut sizes = std::collections::BTreeMap::new();
    for asset in &scene.assets {
        if asset.kind != rve_scene::AssetKind::Png {
            return Err("unsupported EffectCraft asset type".into());
        }
        let bytes = inputs
            .asset_bytes
            .get(&asset.id)
            .ok_or("missing EffectCraft PNG snapshot")?;
        let image = rve_graphics::rasterize_png(bytes, &rve_graphics::PngLimits::default())?;
        sizes.insert(asset.id.as_str(), (image.width, image.height));
    }
    for layer in &scene.layers {
        if let rve_scene::Content::Image {
            asset,
            width,
            height,
        } = &layer.content
        {
            let (actual_width, actual_height) = sizes
                .get(asset.as_str())
                .ok_or("missing EffectCraft image asset")?;
            // Metadata must describe the captured PNG, not a stale source file.
            if *width != f64::from(*actual_width) || *height != f64::from(*actual_height) {
                return Err(
                    format!("EffectCraft footage dimensions do not match PNG: {asset}").into(),
                );
            }
        }
    }
    Ok(())
}

enum CommandOutput {
    Json(Value),
    Markdown(String),
}

fn run(command: Command) -> Result<CommandOutput, Box<dyn Error>> {
    // Commands return their output so callers retain control of stdout and process lifetime.
    let result: Result<Value, Box<dyn Error>> = match command {
        Command::CameraProbe {
            scene,
            max_jump_px,
            max_zoom_ratio,
            max_static_frames,
        } => {
            if !max_jump_px.is_finite() || max_jump_px <= 0.0 {
                return Err("--max-jump-px must be a finite positive number".into());
            }
            if !max_zoom_ratio.is_finite() || max_zoom_ratio <= 1.0 {
                return Err("--max-zoom-ratio must be a finite number greater than 1.0".into());
            }
            let project = Project::open(&scene)?;
            let report = rve_project::camera_probe::probe_camera_continuity(
                &project.scene,
                rve_project::camera_probe::CameraProbeOptions {
                    max_jump_px,
                    max_zoom_ratio,
                    max_static_frames,
                },
            );
            Ok(serde_json::to_value(report)?)
        }
        Command::CaptionInspect {
            scene,
            srt,
            layer,
            max_cps,
            max_lines,
            lane_width,
        } => {
            let project = Project::open(&scene)?;
            let bytes = read_bounded_file(&srt, 1024 * 1024)?;
            let cues = rve_project::subtitle_review::review(
                &project, &bytes, &layer, max_cps, max_lines, lane_width,
            )?;
            let flagged = cues.iter().filter(|cue| !cue.findings.is_empty()).count();
            Ok(json!({"cue_count":cues.len(),"flagged_cues":flagged,"cues":cues}))
        }
        Command::LineEdit(args) => line_edit::run(args),
        Command::SfxSynth(args) => sfx_synth::run(args),
        Command::AudioFx(args) => audio_fx::run_audio_fx(args),
        Command::AudioStems(args) => audio_stems::run(args),
        Command::AlignWords(args) => audio_fx::run_align_words(args),
        Command::LottieImport(args) => lottie_import::run(args),
        Command::MotionMdImport(args) => motion_md::run(args),
        Command::NleExport(args) => nle_export::run(args),
        Command::CompareSheet(args) => compare_sheet::run(args),
        Command::QaCheck(args) => qa_check::run(args),
        Command::MusicSynth(args) => music_synth::run_music_synth(args),
        Command::AudioAnalyze(args) => music_synth::run_audio_analyze(args),
        Command::Scopes(args) => scopes::run(args),
        Command::LutApply(args) => lut_apply::run(args),
        Command::TexGen(args) => tex_gen::run(args),
        Command::TraceSvg(args) => trace_svg::run(args),
        Command::YtPackage(args) => yt_package::run(args),
        Command::Watch(args) => watch::run(args),
        Command::StagingReview(args) => staging_review::run(args),
        Command::PaletteReview(args) => palette_review::run(args),
        Command::EditorialCompare(args) => editorial_compare::run(args),
        Command::MouthCues(args) => mouth_cues::run(args),
        Command::ContinuityCheck(args) => continuity_check::run(args),
        Command::SpeechAssemble(args) => speech_assemble::run(args),
        Command::SpeechAudition(args) => speech_audition::run(args),
        Command::SpeechTakeReview(args) => speech_take_review::run(args),
        Command::SpeechCaptions(args) => speech_captions::run(args),
        Command::SpeechRequest(args) => speech_request::run(args),
        Command::StoryboardSegments(args) => storyboard_segments::run(args),
        Command::StoryRoute(args) => story_route::run(args),
        Command::ShortPlan { command } => short_plan::run(command),
        Command::GroupEntrance(args) => group_entrance::run(args),
        Command::SubtitleSync(args) => subtitle_sync::run(args),
        Command::CaptionAdd(args) => caption_add::run(args),
        Command::CaptionLook(args) => caption_look::run(args),
        Command::DialogueTimeline(args) => dialogue_timeline::run(args),
        Command::DialogueCut(args) => dialogue_cut::run(args),
        Command::ApplyDialogueCut(args) => dialogue_cut::apply(args),
        Command::Media { command } => animated_media::run(command),
        Command::EcprojAudioCheck {
            input,
            composition_id,
            sample_rate,
            expected_source_hash,
        } => {
            let bytes = read_bounded_file(&input, 16 * 1024 * 1024)?;
            let source_hash = blake3::hash(&bytes).to_hex().to_string();
            if expected_source_hash
                .as_deref()
                .is_some_and(|expected| expected != source_hash.as_str())
            {
                return Err("EffectCraft source hash mismatch".into());
            }
            let parent = input
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let root = fs::canonicalize(parent)?;
            let converted = rve_project::ecproj_audio::import_ecproj_audio(
                &bytes,
                composition_id,
                &root,
                sample_rate,
            )?;
            // The WAV identities are inspection results; future renders must recapture and verify them.
            match converted {
                Some(audio) => Ok(
                    json!({"schema":"rve.ecproj.audio-check.v1","source_hash":source_hash,
                    "composition_id":composition_id,"timeline":audio.timeline,"wav_hashes":audio.source_hashes,
                    "note":"inspection only; audio rendering and equivalence not verified"}),
                ),
                None => Ok(
                    json!({"schema":"rve.ecproj.audio-check.v1","source_hash":source_hash,
                    "composition_id":composition_id,"timeline":null,"wav_hashes":{}}),
                ),
            }
        }
        Command::EcprojFonts {
            input,
            composition_id,
            expected_source_hash,
        } => {
            let bytes = read_bounded_file(&input, 16 * 1024 * 1024)?;
            let hash = blake3::hash(&bytes).to_hex().to_string();
            if expected_source_hash
                .as_deref()
                .is_some_and(|expected| expected != hash.as_str())
            {
                return Err("EffectCraft source hash mismatch".into());
            }
            let fonts = rve_project::ecproj_text::inspect_text_fonts(&bytes, composition_id)?;
            // Family/style names do not establish font file identity, glyph coverage, or layout parity.
            Ok(
                json!({"schema":"rve.ecproj.font-requirements.v1","source_hash":hash,
                "composition_id":composition_id,"fonts":fonts,
                "note":"static direct text only; nested compositions and renderer fallbacks are not inspected"}),
            )
        }
        Command::EcprojList { input } => {
            let bytes = read_bounded_file(&input, 16 * 1024 * 1024)?;
            let project: Value = rve_scene::parse_exact_typed_json(&bytes, 16 * 1024 * 1024)?;
            if project.get("schema").and_then(Value::as_u64) != Some(2) {
                return Err("only EffectCraft schema 2 is supported".into());
            }
            let items = project
                .get("items")
                .and_then(Value::as_object)
                .ok_or("EffectCraft items must be an object")?;
            if items.len() > 100_000 {
                return Err("EffectCraft item count exceeds inspection limit".into());
            }
            let mut compositions = Vec::new();
            for (key, item) in items {
                let Some(kind) = item.get("kind") else {
                    continue;
                };
                if kind.get("type").and_then(Value::as_str) != Some("Comp") {
                    continue;
                }
                let id = item
                    .get("id")
                    .and_then(Value::as_u64)
                    .ok_or("composition has invalid id")?;
                if key != &id.to_string() {
                    return Err("composition id does not match item key".into());
                }
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("composition has invalid name")?;
                // Report only scalar metadata; compatibility still belongs to ecproj-check.
                compositions.push((id, json!({"id":id,"name":name,
                    "width":kind.get("width").and_then(Value::as_u64),
                    "height":kind.get("height").and_then(Value::as_u64),
                    "duration_ticks":kind.get("duration").and_then(Value::as_i64),
                    "fps_numerator":kind.get("frame_rate").and_then(|rate| rate.get("num")).and_then(Value::as_u64),
                    "fps_denominator":kind.get("frame_rate").and_then(|rate| rate.get("den")).and_then(Value::as_u64),
                    "layers":kind.get("layers").and_then(Value::as_array).map(Vec::len)})));
            }
            compositions.sort_by_key(|entry| entry.0);
            // Listing identifies candidates; import still validates all supported scene features.
            let compositions: Vec<Value> = compositions
                .into_iter()
                .map(|(_, metadata)| metadata)
                .collect();
            Ok(
                json!({"schema":"rve.ecproj.compositions.v1","source_hash":blake3::hash(&bytes).to_hex().to_string(),
                "compositions":compositions,"note":"listing does not validate import compatibility"}),
            )
        }
        Command::EcprojCheck {
            input,
            composition_id,
            expected_source_hash,
            require_accepted,
        } => {
            let bytes = read_bounded_file(&input, 16 * 1024 * 1024)?;
            // Bind agent decisions to the exact bytes seen during an earlier inspection.
            if expected_source_hash
                .as_deref()
                .is_some_and(|expected| expected != blake3::hash(&bytes).to_hex().as_str())
            {
                return Err("EffectCraft source hash mismatch".into());
            }
            // This is an importer admission check, not proof of rendered pixel equivalence.
            let result = rve_project::ecproj::import_ecproj(&bytes, composition_id);
            Ok(match result {
                Ok(scene) => {
                    // Exact rational arithmetic avoids misclassifying fractional-frame-rate durations.
                    let within_limit = u128::from(scene.duration_frames)
                        * u128::from(scene.fps.denominator)
                        <= 300 * u128::from(scene.fps.numerator);
                    json!({"composition_id":composition_id,"accepted":true,"layers":scene.layers.len(),
                        "width":scene.width,"height":scene.height,"duration_frames":scene.duration_frames,
                        "fps":{"numerator":scene.fps.numerator,"denominator":scene.fps.denominator},
                        "within_300_seconds":within_limit,"note":"import admission only; rendering and export settings not verified"})
                }
                Err(reason) if require_accepted => {
                    return Err(format!("EffectCraft composition rejected: {reason}").into());
                }
                Err(reason) => {
                    json!({"composition_id":composition_id,"accepted":false,"reason":reason})
                }
            })
        }
        Command::EcprojImport {
            input,
            output,
            composition_id,
            expected_source_hash,
            dry_run,
        } => {
            let source = read_bounded_file(&input, 16 * 1024 * 1024)?;
            // This checks the captured input bytes, not later external edits to the file.
            if expected_source_hash
                .as_deref()
                .is_some_and(|expected| expected != blake3::hash(&source).to_hex().as_str())
            {
                return Err("EffectCraft source hash mismatch".into());
            }
            let scene = rve_project::ecproj::import_ecproj(&source, composition_id)?;
            if !scene.fonts.is_empty() || scene.audio.is_some() {
                return Err(
                    "EffectCraft fonts and audio are not yet supported by this importer".into(),
                );
            }
            if !scene.assets.is_empty() {
                let source_parent = input
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                let output_parent = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                // Relative media references retain their original project root.
                if fs::canonicalize(source_parent)? != fs::canonicalize(output_parent)? {
                    return Err(
                        "EffectCraft output with assets must be saved beside the source".into(),
                    );
                }
                validate_ecproj_stills(&scene, &fs::canonicalize(source_parent)?)?;
            }
            if dry_run {
                Ok(
                    json!({"dry_run":true,"proposed_output":output,"scope":"effectcraft_subset","scene":scene}),
                )
            } else {
                let bytes = serde_json::to_vec_pretty(&scene)?;
                // Admit the serialized scene before publishing so numeric policy is unchanged.
                let readback = rve_scene::parse_scene_bytes(&bytes)?;
                if readback != scene {
                    return Err("EffectCraft scene changes during JSON readback".into());
                }
                // Exclusive creation preserves the source and any existing scene.
                rve_project::atomic_write_new(&output, &bytes)?;
                Ok(
                    json!({"output":output,"composition_id":composition_id,"layers":scene.layers.len(),"scope":"effectcraft_subset"}),
                )
            }
        }
        Command::Timecode {
            frame,
            label,
            fps_numerator,
            fps_denominator,
            drop_frame,
        } => {
            let index = match (frame, label) {
                (Some(frame), None) => frame,
                (None, Some(label)) => rve_compose::timecode::parse_timecode(
                    &label,
                    fps_numerator,
                    fps_denominator,
                    drop_frame,
                )?,
                _ => return Err("choose either frame or label".into()),
            };
            let label = rve_compose::timecode::format_timecode(
                index,
                fps_numerator,
                fps_denominator,
                drop_frame,
            )?;
            Ok(
                json!({"frame":index,"label":label,"fps_numerator":fps_numerator,"fps_denominator":fps_denominator,"drop_frame":drop_frame}),
            )
        }
        Command::CanvasMotionBatch {
            input,
            edits,
            output,
            expected_commands_hash,
        } => {
            let source: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            let edits: Vec<rve_project::canvas_edit::CanvasMotionEdit> =
                rve_scene::parse_exact_typed_json(
                    &read_bounded_file(&edits, 1024 * 1024)?,
                    1024 * 1024,
                )?;
            let edited = rve_project::canvas_edit::edit_named_motions(
                &source,
                &edits,
                &expected_commands_hash,
            )?;
            // Publication stays exclusive and beside the source, preserving relative asset paths.
            publish_canvas_edit(&input, &output, &edited)?;
            Ok(
                json!({"output":output,"commands_hash":expected_commands_hash,"edits":edits.len(),"named_motions":edited.named_motions.len()}),
            )
        }
        Command::CanvasConfigure {
            input,
            settings,
            output,
            expected_commands_hash,
        } => {
            let document: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            let edit: rve_project::canvas_edit::CanvasSetupEdit =
                rve_scene::parse_exact_typed_json(
                    &read_bounded_file(&settings, 1024 * 1024)?,
                    1024 * 1024,
                )?;
            let edited =
                rve_project::canvas_edit::edit_setup(&document, &edit, &expected_commands_hash)?;
            publish_canvas_edit(&input, &output, &edited)?;
            Ok(
                json!({"output":output,"commands_hash":expected_commands_hash,"note":"FPS changes retain frame numbers"}),
            )
        }
        Command::CueInit { output } => {
            let sheet = rve_compose::cues::CueSheet::default();
            // The authoring document is separate from any rendered scene.
            rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&sheet)?)?;
            Ok(json!({"output":output,"format":"rve.cue-sheet","cues":0,"placements":0}))
        }
        Command::CueRename {
            input,
            output,
            old,
            new,
        } => {
            let sheet: rve_compose::cues::CueSheet = rve_scene::parse_exact_typed_json(
                &read_bounded_file(&input, 1024 * 1024)?,
                1024 * 1024,
            )?;
            let renamed = sheet.renamed(&old, &new)?;
            // Exclusive publication leaves both source and pre-existing outputs untouched.
            rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&renamed)?)?;
            Ok(json!({"output":output,"old":old,"new":new}))
        }
        Command::CueShift {
            input,
            output,
            frames,
        } => {
            let sheet: rve_compose::cues::CueSheet = rve_scene::parse_exact_typed_json(
                &read_bounded_file(&input, 1024 * 1024)?,
                1024 * 1024,
            )?;
            let shifted = sheet.shifted(frames)?;
            // Keep the original editable sheet and reject an existing output path.
            rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&shifted)?)?;
            Ok(json!({"output":output,"frames":frames,"cues":shifted.cues.len()}))
        }
        Command::CueApply {
            scene,
            cues,
            output,
            dry_run,
        } => {
            let output_parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let limits = rve_scene::ResourceLimits::default();
            let (project, captured_scene) =
                Project::open_with_scene_snapshot(&scene, &limits, limits.max_scene_bytes)?;
            // A new scene must retain the original project's relative asset paths.
            if project.root != fs::canonicalize(output_parent)? {
                return Err("cue output must be saved beside its source scene".into());
            }
            project.check_output(&output)?;
            let sheet: rve_compose::cues::CueSheet = rve_scene::parse_exact_typed_json(
                &read_bounded_file(&cues, 1024 * 1024)?,
                1024 * 1024,
            )?;
            let (edited, cue_frames) = cue_scene::apply(&project.scene, sheet)?;
            // Ensure the edit retains the same captured media, font and clock declarations.
            let _edited_snapshot = project.snapshot_with_scene(edited.clone())?;
            if dry_run {
                Ok(
                    json!({"dry_run":true,"proposed_output":output,"cue_frames":cue_frames,"scene":edited}),
                )
            } else {
                // Detect source-scene edits after capture; external writers are not locked by this check.
                let current = read_bounded_file(&project.scene_path, limits.max_scene_bytes)?;
                if blake3::hash(&current) != blake3::hash(&captured_scene) {
                    return Err("source scene changed while applying cues".into());
                }
                let bytes = serde_json::to_vec_pretty(&edited)?;
                // Re-admit the bytes that will be published under the scene's numeric policy.
                let restored = rve_scene::parse_scene_bytes(&bytes)?;
                if restored != edited {
                    return Err("cue scene changes during JSON readback".into());
                }
                rve_project::atomic_write_new(&output, &bytes)?;
                Ok(json!({"output":output,"cue_frames":cue_frames}))
            }
        }
        Command::CueResolve { input } => {
            let sheet: rve_compose::cues::CueSheet = rve_scene::parse_exact_typed_json(
                &read_bounded_file(&input, 1024 * 1024)?,
                1024 * 1024,
            )?;
            // Resolution checks cue dependencies and bounded motion scheduling.
            Ok(serde_json::to_value(sheet.resolve()?)?)
        }
        Command::CanvasMotionUpsert {
            input,
            motion,
            output,
            expected_commands_hash,
        } => {
            let source: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            let update: rve_project::canvas_scene::CanvasNamedMotion =
                serde_json::from_slice(&read_bounded_file(&motion, 1024 * 1024)?)?;
            let edited = rve_project::canvas_edit::upsert_named_motion(
                &source,
                update,
                &expected_commands_hash,
            )?;
            publish_canvas_edit(&input, &output, &edited)?;
            Ok(
                json!({"output":output,"commands_hash":expected_commands_hash,"named_motions":edited.named_motions.len()}),
            )
        }
        Command::CanvasMotionRemove {
            input,
            output,
            draw_name,
            expected_commands_hash,
        } => {
            let source: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            let edited = rve_project::canvas_edit::remove_named_motion(
                &source,
                &draw_name,
                &expected_commands_hash,
            )?;
            publish_canvas_edit(&input, &output, &edited)?;
            Ok(
                json!({"output":output,"commands_hash":expected_commands_hash,"named_motions":edited.named_motions.len()}),
            )
        }
        Command::CanvasInspect { input } => {
            let document: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            // Run the same bounded compiler so labels describe actual emitted draws.
            let (scene, labels) = rve_project::canvas_scene::compile_document_labeled(&document)?;
            let hash = rve_project::canvas_scene::commands_hash(&document.commands)?;
            Ok(
                json!({"schema":"rve.canvas.inspection.v1","commands_hash":hash,"draws":scene.layers.len(),
                "labels":labels,"indexed_motions":document.motions.len(),"named_motions":document.named_motions.len(),
                "duration_frames":scene.duration_frames,"assets":scene.assets}),
            )
        }
        Command::ImportSourceInspect { scene } => Ok(serde_json::to_value(
            rve_project::import_source::inspect(&scene)?,
        )?),
        Command::CanvasFingerprint { input } => {
            let document: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&read_bounded_file(&input, 1024 * 1024)?)?;
            if document.version != 1 {
                return Err("unsupported canvas document version".into());
            }
            let hash = rve_project::canvas_scene::commands_hash(&document.commands)?;
            Ok(
                json!({"algorithm":"blake3:rve-canvas-commands-v1","commands_hash":hash,"commands":document.commands.len()}),
            )
        }
        Command::CanvasInit {
            output,
            name,
            width,
            height,
            fps_numerator,
            fps_denominator,
            duration_frames,
        } => {
            let document = rve_project::canvas_scene::CanvasDocument {
                version: 1,
                name,
                width,
                height,
                fps_numerator,
                fps_denominator,
                duration_frames,
                background: [0.0, 0.0, 0.0, 0.0],
                fonts: Vec::new(),
                commands: Vec::new(),
                motions: Vec::new(),
                named_motions: Vec::new(),
                motion_source_hash: None,
            };
            // The scene's existing resource checks also constrain newly created documents.
            let _scene = rve_project::canvas_scene::compile_document(&document)?;
            rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&document)?)?;
            Ok(json!({"output":output,"format":"rve.canvas.v1","commands":0}))
        }
        Command::SpringSettle {
            fps_numerator,
            fps_denominator,
            position_tolerance,
            velocity_tolerance,
            max_frame,
            config,
        } => {
            let settings: rve_compose::spring::SpringConfig = if let Some(path) = config {
                serde_json::from_slice(&read_bounded_file(&path, 1024 * 1024)?)?
            } else {
                Default::default()
            };
            let result = rve_compose::spring::spring_settling_frame(
                &settings,
                fps_numerator,
                fps_denominator,
                position_tolerance,
                velocity_tolerance,
                max_frame,
            )?;
            Ok(
                json!({"fps":{"numerator":fps_numerator,"denominator":fps_denominator},"result":result}),
            )
        }
        Command::SpringSample {
            frame,
            fps_numerator,
            fps_denominator,
            config,
        } => {
            let settings: rve_compose::spring::SpringConfig = if let Some(path) = config {
                serde_json::from_slice(&read_bounded_file(&path, 1024 * 1024)?)?
            } else {
                Default::default()
            };
            // The code-first SDK and CLI evaluate the same analytic model.
            let sample = rve_compose::spring::spring_at_frame(
                frame,
                fps_numerator,
                fps_denominator,
                &settings,
            )?;
            Ok(
                json!({"frame":frame,"fps":{"numerator":fps_numerator,"denominator":fps_denominator},"sample":sample}),
            )
        }
        Command::CanvasCompile {
            input,
            output,
            dry_run,
            record_source,
        } => {
            let source_bytes = read_bounded_file(&input, 1024 * 1024)?;
            let source: rve_project::canvas_scene::CanvasDocument =
                serde_json::from_slice(&source_bytes)?;
            let scene = rve_project::canvas_scene::compile_document(&source)?;
            let binding_guard = if source.motions.is_empty() && !source.named_motions.is_empty() {
                "named_targets"
            } else if source.motions.is_empty() {
                "not_applicable"
            } else if source.motion_source_hash.is_some() {
                "checked"
            } else {
                "unguarded_draw_indices"
            };
            if !scene.assets.is_empty() || !scene.fonts.is_empty() || record_source {
                let source_parent = input
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                let output_parent = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                let root = fs::canonicalize(source_parent)?;
                // Keep project-relative image and font paths meaningful in the generated scene.
                if root != fs::canonicalize(output_parent)? {
                    return Err("canvas scene with font or media assets must be saved beside the source document".into());
                }
                rve_project::validate_canvas_import_inputs(&scene, &root)?;
            }
            if dry_run {
                Ok(
                    json!({"dry_run":true,"proposed_output":output,"scene":scene,"motion_binding":binding_guard}),
                )
            } else {
                // Only a new path can receive the compiled document.
                let bytes = serde_json::to_vec_pretty(&scene)?;
                let source_name = if record_source {
                    Some(
                        input
                            .file_name()
                            .and_then(|name| name.to_str())
                            .ok_or("source filename must be UTF-8")?,
                    )
                } else {
                    None
                };
                rve_project::atomic_write_new(&output, &bytes)?;
                let sidecar = if let Some(name) = source_name {
                    Some(rve_project::import_source::write_new_checked(&output, name, rve_project::import_source::ImportKind::Canvas,
                        blake3::hash(&bytes).to_hex().as_str(), blake3::hash(&source_bytes).to_hex().as_str())
                        .map_err(|error| format!("scene was created but source record could not be published: {error}"))?)
                } else {
                    None
                };
                Ok(
                    json!({"output":output,"layers":scene.layers.len(),"scope":"bounded_canvas_subset","motion_binding":binding_guard,"source_record":sidecar}),
                )
            }
        }
        Command::Interpolate {
            value,
            input_range,
            output_range,
            left,
            right,
            curve,
            posterize,
        } => {
            let options = rve_compose::interpolate::InterpolationOptions {
                left: left.engine(),
                right: right.engine(),
                curves: vec![curve.engine()],
                posterize,
                ..Default::default()
            };
            // The same pure numeric implementation is shared with code-first composition authors.
            let result = rve_compose::interpolate::interpolate(
                value,
                &input_range,
                &output_range,
                &options,
            )?;
            Ok(
                json!({"input":value,"output":result,"input_range":input_range,"output_range":output_range}),
            )
        }
        Command::InterpolateString {
            value,
            input_range,
            output_values,
            kind,
            left,
            right,
            curve,
            posterize,
        } => {
            use rve_compose::interpolate_strings::{StringInterpolationKind, interpolate_string};
            let options = rve_compose::interpolate::InterpolationOptions {
                left: left.engine(),
                right: right.engine(),
                curves: vec![curve.engine()],
                posterize,
                ..Default::default()
            };
            let (kind, kind_name, color_model) = match kind {
                StringInterpolationChoice::Template => {
                    (StringInterpolationKind::Template, "template", None)
                }
                StringInterpolationChoice::Color => (
                    StringInterpolationKind::Color,
                    "color",
                    Some("encoded_srgb_straight_alpha"),
                ),
            };
            // Passing outputs separately preserves commas inside CSS color functions.
            let output = interpolate_string(value, &input_range, &output_values, &options, kind)?;
            Ok(
                json!({"input":value,"output":output,"input_range":input_range,"output_values":output_values,
                "kind":kind_name,"color_model":color_model,"scope":"bounded_string_interpolation"}),
            )
        }
        Command::SignalSample {
            graph,
            frame,
            subframe_numerator,
            subframe_denominator,
            fps_numerator,
            fps_denominator,
            variables,
        } => {
            let bytes = rve_project::read_bounded_file(&graph, 1_048_576)?;
            let graph: rve_motion::signals::SignalGraph = serde_json::from_slice(&bytes)?;
            let variables: serde_json::Map<String, Value> = match variables {
                Some(path) => {
                    serde_json::from_slice(&rve_project::read_bounded_file(&path, 1_048_576)?)?
                }
                None => Default::default(),
            };
            // Keep the query clock canonical; no temporal state or integer key bake is advanced.
            let sample =
                rve_scene::FrameSample::new(frame, subframe_numerator, subframe_denominator)?;
            let values = rve_motion::signals::evaluate_sample(
                &graph,
                sample,
                fps_numerator,
                fps_denominator,
                &variables,
            )?;
            Ok(
                json!({"scope":"direct_signal_graph", "frame":{"whole_decimal":sample.whole().to_string(),
                "numerator":sample.numerator(),"denominator":sample.denominator()},
                "fps":{"numerator":fps_numerator,"denominator":fps_denominator}, "values":values,
                "bindings_applied":false,"compiled_track_fractional_equivalence":false}),
            )
        }
        Command::ExportHistory { project_dir, limit } => {
            let scope = rve_agent::export_history::scope_from_root(&project_dir)?;
            // PathBuf serialization can fail on non-UTF-8 paths; do not pass it to json!'s infallible branch.
            let project_root = scope
                .root()
                .to_str()
                .ok_or("export history directory cannot be represented as JSON")?;
            let history = rve_agent::export_history::load_scoped(&scope, || false)?;
            let entries: Vec<Value> = history.entries.iter().take(usize::from(limit)).map(|entry| json!({
                "record": &entry.record, "receipt_path": entry.receipt_path.as_deref().and_then(Path::to_str), "persistence_error": &entry.persistence_error
            })).collect();
            // Stored accounting is never substituted for an independent decoded-media check.
            Ok(
                json!({"schema":"rustvideo.export-history-query.v1", "project_root":project_root,
                "loaded_entry_count":history.entries.len(), "returned_entry_count":entries.len(),
                "summary_truncated":entries.len() < history.entries.len(), "storage_truncated":history.truncated,
                "warnings":history.warnings, "entries":entries, "independent_media_verification":false}),
            )
        }
        Command::Agent { .. } => {
            unreachable!("persistent protocol is handled before one-shot output")
        }
        Command::StartJob {
            request,
            root,
            rf64_input_max_bytes,
            tiles,
        } => {
            let request: rve_agent::RenderVideo =
                serde_json::from_slice(&read_recipe_file(&request)?)?;
            if request.resume_job_id.is_some() {
                return Err("start-job does not accept resume_job_id".into());
            }
            let engine = rve_agent::Engine::open(&root, rve_agent::AgentLimits::default())?;
            let (status, cancel) =
                submit_cli_job(&engine, request, false, rf64_input_max_bytes, tiles, 1)?;
            let mut result = wait_cli_job(engine, status, "started", cancel)?;
            if tiles != 0 {
                // Keep legacy JSON unchanged and expose local tuning only when requested.
                result["encoder_tuning"] = json!({"requested_tiles":tiles});
            }
            Ok(result)
        }
        Command::ResumeJob {
            request,
            root,
            preserve_recovery_cache,
            cache_batch_size,
            rf64_input_max_bytes,
            tiles,
        } => {
            // Requiring the full request avoids guessing settings from legacy status defaults.
            let request_bytes = read_recipe_file(&request)?;
            // Validate typed bytes before Value can discard duplicate root or option fields.
            let request: rve_agent::RenderVideo = serde_json::from_slice(&request_bytes)?;
            let request_json: Value = serde_json::from_slice(&request_bytes)?;
            // Require every encoder and cache setting rather than silently filling legacy defaults.
            for field in ["scene", "output", "backend", "resume_job_id"] {
                if request_json.get(field).is_none() {
                    return Err(format!("resume-job requires explicit {field}").into());
                }
            }
            let options = request_json
                .get("options")
                .and_then(Value::as_object)
                .ok_or("resume-job requires explicit options")?;
            for field in [
                "speed",
                "quantizer",
                "threads",
                "fragment_frames",
                "frame_cache",
                "pipeline",
            ] {
                if !options.contains_key(field) {
                    return Err(format!("resume-job requires explicit options.{field}").into());
                }
            }
            if request.resume_job_id.is_none() {
                return Err("resume-job requires resume_job_id".into());
            }
            let engine = rve_agent::Engine::open(&root, rve_agent::AgentLimits::default())?;
            let (status, cancel) = submit_cli_job(
                &engine,
                request,
                preserve_recovery_cache,
                rf64_input_max_bytes,
                tiles,
                usize::from(cache_batch_size),
            )?;
            let mut result = wait_cli_job(engine, status, "resumed", cancel)?;
            if tiles != 0 {
                result["encoder_tuning"] = json!({"requested_tiles":tiles});
            }
            if cache_batch_size > 1 {
                // The per-attempt cache policy is not persisted in the job status schema.
                result["cache_batch_size"] = json!(cache_batch_size);
            }
            Ok(result)
        }
        Command::PrefilterPng {
            input,
            output,
            factor,
        } => {
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Decode and PNG encoding remain single non-preemptible library calls.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            prefilter_png::run(&input, &output, factor, || cancel.load(Ordering::Acquire))
        }
        Command::Project {
            command: ProjectCommand::New { directory, style },
        } => {
            let path = rve_project::create_project(&directory, &style)?;
            Ok(json!({"scene":fs::canonicalize(path)?,"style":style}))
        }
        Command::Project {
            command: ProjectCommand::Inputs { scene, sizes },
        } => project_inputs::report(&Project::open(&scene)?, sizes),
        Command::Project {
            command:
                ProjectCommand::ImportMedia {
                    scene,
                    input,
                    output,
                    asset_id,
                    layer_id,
                },
        } => {
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Cancellation is checked before both independent publications.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            media_import::run(&scene, &input, &output, asset_id, layer_id, || {
                cancel.load(Ordering::Acquire)
            })
        }
        Command::Project {
            command:
                ProjectCommand::PackageCaptured {
                    scene,
                    output,
                    max_bytes,
                    scene_draft,
                    extra,
                    max_extra_bytes,
                    include_managed,
                    max_managed_bytes,
                },
        } => captured_archive_cli::run(captured_archive_cli::Arguments {
            scene,
            output,
            max_bytes,
            scene_draft,
            extra,
            max_extra_bytes,
            include_managed,
            max_managed_bytes,
        }),
        Command::Project {
            command:
                ProjectCommand::PackageDeclared {
                    scene,
                    output,
                    max_bytes,
                    extra,
                    max_extra_bytes,
                    include_managed,
                    max_managed_bytes,
                },
        } => {
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Honor cancellation at the package writer's cooperative checkpoints.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            let (bytes, format, scope) = if include_managed {
                (
                    rve_project::project_package::capture_managed_inputs(
                        &scene,
                        &output,
                        &rve_scene::ResourceLimits::default(),
                        max_bytes,
                        &extra,
                        max_extra_bytes.unwrap_or(0),
                        max_managed_bytes.ok_or("managed sources require a byte budget")?,
                        || cancel.load(Ordering::Acquire),
                    )?,
                    "RVEDECL3",
                    "declared-inputs-extras-and-managed-recipe-sources",
                )
            } else if extra.is_empty() {
                (
                    rve_project::project_package::capture_declared_inputs(
                        &scene,
                        &output,
                        &rve_scene::ResourceLimits::default(),
                        max_bytes,
                        || cancel.load(Ordering::Acquire),
                    )?,
                    "RVEDECL1",
                    "declared-scene-font-visual-audio-only",
                )
            } else {
                (
                    rve_project::project_package::capture_declared_inputs_with_extras(
                        &scene,
                        &output,
                        &rve_scene::ResourceLimits::default(),
                        max_bytes,
                        &extra,
                        max_extra_bytes.ok_or("extras require a byte budget")?,
                        || cancel.load(Ordering::Acquire),
                    )?,
                    "RVEDECL2",
                    "declared-scene-font-visual-audio-and-explicit-extras",
                )
            };
            Ok(
                json!({"format":format, "scope":scope, "output":output, "bytes":bytes, "complete_project":false}),
            )
        }
        Command::Project {
            command: ProjectCommand::VerifyDeclared { package, max_bytes },
        } => {
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Verification observes cancellation between bounded reads.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            let report = rve_project::project_package::verify_declared_inputs(
                &package,
                &rve_scene::ResourceLimits::default(),
                max_bytes,
                || cancel.load(Ordering::Acquire),
            )?;
            Ok(
                json!({"format":report.format, "report":report, "authenticated":false, "restored":false}),
            )
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Command::Project {
            command:
                ProjectCommand::RestoreDeclared {
                    package,
                    output,
                    max_bytes,
                },
        } => {
            // Validate the JSON path representation before restoring any directory.
            let output_text = output
                .to_str()
                .ok_or("output path must be valid UTF-8 for JSON")?
                .to_owned();
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Restore checks cancellation before publishing the completed directory.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            let (report, scene_file) =
                rve_project::project_package::restore_declared_inputs_with_scene(
                    &package,
                    &output,
                    &rve_scene::ResourceLimits::default(),
                    max_bytes,
                    || cancel.load(Ordering::Acquire),
                )?;
            // The restore API chooses an ASCII filename, preserving the validated path's UTF-8.
            let scene_path = if output_text.is_empty() {
                scene_file.clone()
            } else if output_text.ends_with('/') {
                format!("{output_text}{scene_file}")
            } else {
                format!("{output_text}/{scene_file}")
            };
            Ok(
                json!({"format":report.format, "output":output_text, "scene_file":scene_file, "scene_path":scene_path, "report":report, "complete_project":false, "path_profile":"unicode-target-filesystem-v1"}),
            )
        }
        Command::Fonts {
            command:
                FontCommand::PruneUnused {
                    scene,
                    expected_hash,
                },
        } => prune_unused_fonts(&scene, &expected_hash),
        Command::Compositions { command } => composition_jobs::run(command),
        Command::Motion { command } => match command {
            MotionCommand::CompileTimeline {
                input,
                output,
                variables,
            } => motion_timeline::compile(&input, &output, variables.as_deref()),
            MotionCommand::Compile {
                input,
                output,
                variables,
                overrides,
            } => {
                let output = output.unwrap_or_else(|| {
                    let mut name = input.clone();
                    name.set_extension("scene.json");
                    name
                });
                rve_motion::compile_file_with_options(
                    &input,
                    &output,
                    variables.as_deref(),
                    overrides.as_deref(),
                )
                .map_err(Into::into)
            }
            MotionCommand::Inspect {
                input,
                variables,
                output,
                overrides,
            } => rve_motion::inspect_file_with_options(
                &input,
                variables.as_deref(),
                output.as_deref(),
                overrides.as_deref(),
            )
            .map_err(Into::into),
            MotionCommand::Init {
                directory,
                template,
                style,
            } => {
                let composition =
                    rve_motion::init_template_with_style(&directory, &template, &style)?;
                Ok(
                    json!({"composition":composition,"template":template,"style":style,"templates":rve_motion::TEMPLATES}),
                )
            }
            MotionCommand::Reference { topic } => {
                return Ok(CommandOutput::Markdown(rve_motion::reference(
                    topic.as_deref(),
                )?));
            }
            MotionCommand::Templates => Ok(json!({"templates":rve_motion::TEMPLATES,
                "styles":rve_motion::STYLES.iter().map(|style| style.0).collect::<Vec<_>>()})),
            MotionCommand::Spec { gbnf } => {
                if gbnf {
                    return Ok(CommandOutput::Markdown(
                        blueprint::motion_gbnf_grammar().to_owned(),
                    ));
                }
                Ok(json!({
                    "format_version": 1,
                    "templates": rve_motion::TEMPLATES,
                    "stage3d_shapes": [
                        "box", "plane", "sphere", "cylinder", "cone", "torus",
                        "capsule", "revolve", "bevel_box", "sweep", "loft", "heightfield",
                        "stairs", "arch", "tree"
                    ],
                    "material_presets": [
                        "brushed_steel", "gold", "copper", "matte_clay", "ceramic", "warm_wood",
                        "felt", "wet_asphalt", "frosted_glass", "obsidian", "neon_cyan", "toon_ink"
                    ],
                    "physics_kinds": ["pendulum", "spring_pop"],
                    "gbnf_flag": "--gbnf"
                }))
            }
            MotionCommand::FromMd(args) => motion_from_md::run(args),
        },
        Command::Compose { command } => match command {
            ComposeCommand::Report {
                storyboard,
                scene,
                video,
                sheet,
                output,
            } => {
                let board = Storyboard::from_json(&fs::read(&storyboard)?)?;
                let project = Project::open(&scene)?;
                let expected = project.scene.duration_frames;
                let timing = verify_video_timing::verify_path(
                    &video,
                    project.scene.fps.numerator,
                    project.scene.fps.denominator,
                    expected,
                    verify_video_timing::TimingLimits {
                        max_file_bytes: 8 * 1024 * 1024 * 1024,
                        max_boxes: 1_000_000,
                        max_metadata_bytes: 64 * 1024 * 1024,
                        max_samples: 1_000_000,
                    },
                )?;
                let hash = |path: &std::path::Path| -> Result<String, Box<dyn Error>> {
                    Ok(blake3::hash(&fs::read(path)?).to_hex().to_string())
                };
                let sheet_report = sheet
                    .as_ref()
                    .map(|path| -> Result<Value, Box<dyn Error>> {
                        Ok(json!({
                            "path": path,
                            "blake3": hash(path)?,
                            "bytes": fs::metadata(path)?.len(),
                        }))
                    })
                    .transpose()?;
                let accepted =
                    timing.samples == expected && timing.timescale == project.scene.fps.numerator;
                let report = json!({
                    "storyboard": board.title,
                    "shots": board.shots.len(),
                    "scene": {
                        "path": scene,
                        "blake3": hash(&scene)?,
                        "schema_version": project.scene.schema_version,
                        "duration_frames": expected,
                        "width": project.scene.width,
                        "height": project.scene.height,
                        "fps": {"numerator": project.scene.fps.numerator, "denominator": project.scene.fps.denominator},
                    },
                    "video": {
                        "path": video,
                        "blake3": hash(&video)?,
                        "bytes": fs::metadata(&video)?.len(),
                    },
                    "timing": {
                        "samples": timing.samples,
                        "fragments": timing.fragments,
                        "timescale": timing.timescale,
                        "expected_samples": expected,
                    },
                    "sheet": sheet_report,
                    "accepted": accepted,
                    "human_review": "pending",
                    "scope": "container timing and declared sample extents; no AV1 decode or visual review",
                });
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&output, serde_json::to_vec_pretty(&report)?)?;
                Ok(report)
            }
            ComposeCommand::Inspect { input } => {
                let bytes = fs::read(&input)?;
                let storyboard = Storyboard::from_json(&bytes)?;
                let mut duration_frames = 0_u32;
                let mut kinds = Vec::new();
                for shot in &storyboard.shots {
                    let (kind, duration) = match shot {
                        rve_compose::storyboard::StoryboardShot::Title {
                            duration_frames, ..
                        } => ("title", *duration_frames),
                        rve_compose::storyboard::StoryboardShot::Statement {
                            duration_frames,
                            ..
                        } => ("statement", *duration_frames),
                        rve_compose::storyboard::StoryboardShot::End {
                            duration_frames, ..
                        } => ("end", *duration_frames),
                        rve_compose::storyboard::StoryboardShot::Duel {
                            duration_frames, ..
                        } => ("duel", *duration_frames),
                    };
                    kinds.push(kind);
                    duration_frames = duration_frames
                        .checked_add(duration)
                        .ok_or("storyboard duration overflow")?;
                }
                Ok(json!({
                    "storyboard": storyboard.title,
                    "shots": storyboard.shots.len(),
                    "kinds": kinds,
                    "duration_frames": duration_frames,
                    "valid": true,
                    "diagnostics": storyboard.diagnostics(),
                }))
            }
            ComposeCommand::Storyboard {
                input,
                output,
                width,
                height,
                fps,
                font,
                family,
                sheet,
                sheet_columns,
                backend,
            } => {
                let bytes = fs::read(&input)?;
                let storyboard = Storyboard::from_json(&bytes)?;
                let output = output.unwrap_or_else(|| {
                    let mut name = input.clone();
                    name.set_extension("scene.json");
                    name
                });
                let film =
                    storyboard.compile(width, height, fps, Font::new("sans", font, family))?;
                film.save(&output)?;
                let scene = film.compile()?;
                let sheet_path = if let Some(sheet) = sheet {
                    ensure_parent(&sheet)?;
                    let project = Project::open(&output)?;
                    project.check_output(&sheet)?;
                    let mut midpoints = Vec::new();
                    let mut cursor = 0_u32;
                    for shot in &storyboard.shots {
                        let duration = match shot {
                            rve_compose::storyboard::StoryboardShot::Title {
                                duration_frames,
                                ..
                            } => *duration_frames,
                            rve_compose::storyboard::StoryboardShot::Statement {
                                duration_frames,
                                ..
                            } => *duration_frames,
                            rve_compose::storyboard::StoryboardShot::End {
                                duration_frames,
                                ..
                            } => *duration_frames,
                            rve_compose::storyboard::StoryboardShot::Duel {
                                duration_frames,
                                ..
                            } => *duration_frames,
                        };
                        midpoints.push(u64::from(cursor + duration / 2));
                        cursor = cursor
                            .checked_add(duration)
                            .ok_or("storyboard duration overflow")?;
                    }
                    if midpoints.len() > preview_sheet::MAX_FRAMES {
                        let stride = midpoints.len().div_ceil(preview_sheet::MAX_FRAMES);
                        midpoints = midpoints
                            .into_iter()
                            .step_by(stride)
                            .take(preview_sheet::MAX_FRAMES)
                            .collect();
                    }
                    let layout = preview_sheet::layout(&project.scene, &midpoints, sheet_columns)?;
                    let mut renderer = Renderer::new_with_inputs(
                        &project.scene,
                        project.render_inputs.clone(),
                        backend.engine()?,
                    )?;
                    let image =
                        preview_sheet::render(&project.scene, &mut renderer, &midpoints, layout)?;
                    image.save_png(&sheet)?;
                    Some(sheet)
                } else {
                    None
                };
                let mut result = json!({
                    "scene": output,
                    "storyboard": storyboard.title,
                    "shots": storyboard.shots.len(),
                    "duration_frames": scene["duration_frames"],
                    "layers": scene["layers"].as_array().map_or(0, Vec::len),
                    "schema_version": scene["schema_version"],
                    "diagnostics": storyboard.diagnostics(),
                });
                if let Some(sheet) = sheet_path {
                    result["sheet"] = json!(sheet);
                }
                Ok(result)
            }
        },
        Command::Miracle { command } => {
            match command {
                MiracleCommand::Inspect {
                    scene,
                    frame,
                    max_layers,
                } => {
                    let project = Project::open(&scene)?;
                    let analysis =
                        rve_miracle::analyze(&project, frame).map_err(|error| error.to_string())?;
                    if analysis.manifest.layers.len() > max_layers {
                        return Err(format!(
                            "miracle layer limit {max_layers} exceeded by {}",
                            analysis.manifest.layers.len()
                        )
                        .into());
                    }
                    Ok(json!({
                        "manifest": analysis.manifest,
                        "occurrence_count": analysis.occurrences.len(),
                    }))
                }
                MiracleCommand::Decompose {
                    scene,
                    frame,
                    output,
                    backend,
                    max_layers,
                    max_pixels,
                    alpha_threshold,
                } => {
                    let project = Project::open(&scene)?;
                    let options = rve_miracle::MiracleOptions {
                        backend: backend.engine()?,
                        limits: rve_miracle::MiracleLimits {
                            max_layers,
                            max_pixels,
                            alpha_threshold,
                        },
                    };
                    let decomposition = rve_miracle::decompose(&project, frame, &options)
                        .map_err(|error| error.to_string())?;
                    ensure_parent(&output)?;
                    let bundle = rve_miracle::write_bundle(&decomposition, &output, false)
                        .map_err(|error| error.to_string())?;
                    Ok(serde_json::to_value(decomposition.bundle_report(&bundle))?)
                }
                MiracleCommand::Pick {
                    scene,
                    frame,
                    x,
                    y,
                    backend,
                    max_layers,
                    alpha_threshold,
                } => {
                    let project = Project::open(&scene)?;
                    let options = rve_miracle::MiracleOptions {
                        backend: backend.engine()?,
                        limits: rve_miracle::MiracleLimits {
                            max_layers,
                            max_pixels: 33_554_432,
                            alpha_threshold,
                        },
                    };
                    let decomposition = rve_miracle::decompose(&project, frame, &options)
                        .map_err(|error| error.to_string())?;
                    let picked = decomposition.pick(x, y).map(|layer| {
                        json!({
                            "path": layer.path,
                            "id": layer.id,
                            "content_kind": layer.content_kind,
                            "depth": layer.depth,
                            "bounds": layer.bounds,
                            "coverage": layer.coverage,
                        })
                    });
                    Ok(json!({"frame": frame, "x": x, "y": y, "layer": picked}))
                }
                MiracleCommand::Edit {
                    scene,
                    plan,
                    output,
                } => {
                    let project = Project::open(&scene)?;
                    let parent = output
                        .parent()
                        .filter(|path| !path.as_os_str().is_empty())
                        .unwrap_or_else(|| std::path::Path::new("."));
                    if fs::canonicalize(parent)? != project.root {
                        return Err(
                            "miracle edit output must be in the original project directory".into(),
                        );
                    }
                    let output = project.root.join(
                        output
                            .file_name()
                            .ok_or("miracle edit output requires a filename")?,
                    );
                    let plan_bytes = read_bounded_file(&plan, 1024 * 1024)?;
                    let plan: rve_miracle::MiracleEditPlan = serde_json::from_slice(&plan_bytes)?;
                    let candidate = rve_miracle::apply_edits(&project.scene, &plan)
                        .map_err(|error| error.to_string())?;
                    rve_project::validate_inputs(&candidate, &project.root)?;
                    let bytes = serde_json::to_vec_pretty(&candidate)?;
                    let parsed = rve_scene::parse_scene_bytes(&bytes)?;
                    if parsed != candidate {
                        return Err("miracle-edited scene did not survive a strict serialization round trip".into());
                    }
                    rve_project::atomic_write_new(&output, &bytes)?;
                    let updated = Project::open(&output)?;
                    Ok(json!({
                        "output": output,
                        "schema_version": updated.scene.schema_version,
                        "source_content_hash": project.content_hash,
                        "content_hash": updated.content_hash,
                        "changed": candidate != project.scene,
                        "operations": plan.edits.len(),
                    }))
                }
            }
        }
        Command::Model { command } => match command {
            ModelCommand::Inspect {
                file,
                max_bytes,
                clips,
            } => {
                if clips {
                    let bytes = rve_import3d::read_bounded(&file, max_bytes)?;
                    // The digest identifies the exact document whose clip indices are shown.
                    return Ok(CommandOutput::Json(json!({
                        "file": file,
                        "source_blake3": blake3::hash(&bytes).to_hex().as_str(),
                        "clips": rve_import3d::inspect_animation_clips(&bytes)?,
                    })));
                }
                let report = rve_import3d::inspect_path_with_limit(&file, max_bytes)
                    .map_err(|error| error.to_string())?;
                Ok(json!({
                    "file": file,
                    "report": report,
                }))
            }
            ModelCommand::Import(args) => model_import::run(&args),
            ModelCommand::Depth(args) => model_import::depth(args),
            ModelCommand::Beauty(args) => model_import::beauty(args),
            ModelCommand::Stage(args) => model_import::stage(args),
            ModelCommand::Blueprint(args) => blueprint::run(args),
        },
        Command::Validate { scene, backend } => {
            let project = Project::open(&scene)?;
            // The selected backend determines how much work each visible text cluster costs.
            if backend.engine()? == Backend::Gpu {
                rve_render::preflight_text_paint_for_backend(
                    &project.scene,
                    &project.render_inputs,
                    Backend::Gpu,
                )?;
            }
            // Validate captured texture pixels before reporting the project as valid.
            rve_project::validate_native_texture_inputs(&project.scene, &project.render_inputs)?;
            Ok(
                json!({"valid":true,"schema_version":project.scene.schema_version,"content_hash":project.content_hash}),
            )
        }
        Command::VerifyVideoTiming {
            video,
            fps_num,
            fps_den,
            samples,
            max_file_bytes,
            max_boxes,
            max_metadata_bytes,
            max_samples,
        } => {
            // Report container declarations only; samples have not been decoded.
            let summary = verify_video_timing::verify_path(
                &video,
                fps_num,
                fps_den,
                samples,
                verify_video_timing::TimingLimits {
                    max_file_bytes,
                    max_boxes,
                    max_metadata_bytes,
                    max_samples,
                },
            )?;
            Ok(json!({
                "valid": true,
                "scope": "supported-fragmented-mp4-declared-sample-timing-and-extents",
                "track_id": summary.track_id,
                "timescale": summary.timescale,
                "samples": summary.samples,
                "fragments": summary.fragments,
                "duration_ticks": summary.duration_ticks,
                "limitations": "does not decode AV1, validate AV1 configuration or mvex/trex, establish player duration, or support arbitrary MP4 layouts"
            }))
        }
        Command::VerifyBundleIntegrity {
            manifest,
            video,
            audio,
            max_manifest_bytes,
            verify_wav,
            max_wav_bytes,
            wav_snapshot_dir,
            verify_video_timing,
            max_video_bytes,
            video_snapshot_dir,
        } => {
            if verify_video_timing {
                // All expectations come from the parsed manifest, never independent CLI clocks.
                verify_bundle::verify_with_options(
                    &manifest,
                    &video,
                    &audio,
                    max_manifest_bytes,
                    verify_bundle::VerificationOptions {
                        wav: if verify_wav {
                            Some((
                                max_wav_bytes.ok_or("WAV byte budget is required")?,
                                wav_snapshot_dir
                                    .as_deref()
                                    .ok_or("WAV snapshot directory is required")?,
                            ))
                        } else {
                            None
                        },
                        video_timing: Some((
                            verify_video_timing::TimingLimits {
                                max_file_bytes: max_video_bytes
                                    .ok_or("video byte budget is required")?,
                                max_boxes: 100_000,
                                max_metadata_bytes: 64 * 1024 * 1024,
                                max_samples: 10_000_000,
                            },
                            video_snapshot_dir
                                .as_deref()
                                .ok_or("video snapshot directory is required")?,
                        )),
                    },
                )
            } else if verify_wav {
                verify_bundle::verify_with_wav(
                    &manifest,
                    &video,
                    &audio,
                    max_manifest_bytes,
                    max_wav_bytes.ok_or("WAV byte budget is required")?,
                    &wav_snapshot_dir.ok_or("WAV snapshot directory is required")?,
                )
            } else {
                verify_bundle::verify(&manifest, &video, &audio, max_manifest_bytes)
            }
        }
        Command::SvgExplode {
            scene,
            layer,
            composition,
            prefix,
            output,
            expected_svg_hash,
            dry_run,
        } => svg_explode::run(
            &scene,
            &layer,
            composition.as_deref(),
            &prefix,
            &output,
            expected_svg_hash.as_deref(),
            dry_run,
        ),
        Command::Edit { scene, ops, output } => {
            let project = Project::open(&scene)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            // Sibling output keeps the original project's relative assets meaningful.
            if fs::canonicalize(parent)? != project.root {
                return Err("edited scene output must be in the original project directory".into());
            }
            // Publish using the checked canonical parent, not a mutable symlink alias.
            let output = project.root.join(
                output
                    .file_name()
                    .ok_or("edited scene output requires a filename")?,
            );
            let request_bytes = read_bounded_file(&ops, 1024 * 1024)?;
            let request = rve_project::scene_edit::parse_edit_request(&request_bytes)?;
            let candidate = if project.scene.authoring.is_none()
                && !project.scene.authoring_instances.is_empty()
            {
                // Reject malformed requests before opening the managed source store.
                rve_project::scene_edit::preflight_instance_audio_edit(&project.scene, &request)?;
                // Each immutable source is required to prove host-audio edits preserve ownership.
                let store = rve_project::style::RecipeSourceStore::open_existing(&project.root)?
                    .ok_or("recipe source store not found")?;
                let mut sources = Vec::with_capacity(project.scene.authoring_instances.len());
                for receipt in &project.scene.authoring_instances {
                    let source = store
                        .load_envelope(&receipt.storage_hash)?
                        .ok_or("managed instance source not found")?;
                    sources.push((source, receipt.storage_hash.clone()));
                }
                rve_project::scene_edit::apply_audio_edits_with_instance_sources(
                    &project.scene,
                    &request,
                    &sources,
                )?
            } else {
                rve_project::scene_edit::apply_edit_operations(&project.scene, &request)?
            };
            rve_project::validate_inputs(&candidate, &project.root)?;
            let bytes = serde_json::to_vec_pretty(&candidate)?;
            // Reparse before publication to preserve the source schema's exact wire contract.
            let parsed = rve_scene::parse_scene_bytes(&bytes)?;
            if parsed != candidate {
                return Err(
                    "edited scene did not survive a strict serialization round trip".into(),
                );
            }
            rve_project::atomic_write_new(&output, &bytes)?;
            // Reopen the published scene and report its actual captured identity.
            let updated = Project::open(&output).map_err(|cause| {
                format!("scene published but post-publication verification failed: {cause}")
            })?;
            Ok(
                json!({"output":output,"schema_version":updated.scene.schema_version,
                "source_content_hash":project.content_hash,"content_hash":updated.content_hash,"changed":candidate != project.scene,
                "operations":request.operations.len()}),
            )
        }
        Command::CameraOrbit {
            scene,
            layer,
            composition,
            mask,
            spec,
            output,
        } => {
            let project = Project::open(&scene)?;
            let parent = output
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("orbit edit request must be in the original project directory".into());
            }
            let (layers, owner_duration) = if let Some(id) = &composition {
                let definition = project
                    .scene
                    .compositions
                    .iter()
                    .find(|entry| &entry.id == id)
                    .ok_or("orbit composition was not found")?;
                (&definition.layers, definition.duration_frames)
            } else {
                (&project.scene.layers, project.scene.duration_frames)
            };
            let owner = layers
                .iter()
                .find(|candidate| candidate.id == layer)
                .ok_or("orbit layer was not found")?;
            // Inline masks sample in composition time, while a layer may shorten or remap native time.
            let (content, local_duration) = if mask {
                (
                    &owner
                        .mask
                        .as_ref()
                        .ok_or("orbit layer has no mask")?
                        .content,
                    owner_duration,
                )
            } else {
                (
                    &owner.content,
                    owner.content_duration(project.scene.schema_version, owner_duration),
                )
            };
            let native = match content {
                // Textured native layers use the same editable camera contract.
                rve_scene::Content::Scene3d { scene }
                | rve_scene::Content::Scene3dTextured { scene, .. } => scene,
                rve_scene::Content::Scene3dAsset(_) => {
                    return Err("orbit editing requires an embedded 3D scene; this layer references a captured GLB".into());
                }
                _ => return Err("orbit layer is not native 3D content".into()),
            };
            let orbit: rve_project::native_camera_orbit::NativeCameraOrbit =
                rve_scene::parse_exact_typed_json(&read_recipe_file(&spec)?, 1024 * 1024)?;
            let prepared = rve_project::native_camera_orbit::prepare_native_camera_orbit(
                &native.camera,
                &orbit,
                local_duration,
            )?;
            let camera = Box::new(prepared.camera);
            let operation = if composition.is_some() || mask {
                rve_project::scene_edit::EditOperation::ReplaceScopedNativeCamera {
                    id: layer,
                    composition,
                    mask,
                    camera,
                }
            } else {
                // Preserve the established root operation for callers that persist the request.
                rve_project::scene_edit::EditOperation::ReplaceNativeCamera { id: layer, camera }
            };
            let request = rve_project::scene_edit::EditRequest {
                version: rve_project::scene_edit::EDIT_REQUEST_VERSION,
                operations: vec![operation],
            };
            // Apply validation before publishing an operation that might otherwise be unusable.
            let candidate =
                rve_project::scene_edit::apply_edit_operations(&project.scene, &request)?;
            rve_project::validate_inputs(&candidate, &project.root)?;
            let output = project
                .root
                .join(output.file_name().ok_or("orbit output needs a filename")?);
            project.check_output(&output)?;
            let bytes = serde_json::to_vec_pretty(&request)?;
            // Verify the exact public edit parser agrees with the generated operation.
            let parsed = rve_project::scene_edit::parse_edit_request(&bytes)?;
            if rve_project::scene_edit::apply_edit_operations(&project.scene, &parsed)? != candidate
            {
                return Err("orbit edit request did not survive exact serialization".into());
            }
            // Existing edit publication requires the resulting scene to round-trip too.
            let scene_bytes = serde_json::to_vec_pretty(&candidate)?;
            if rve_scene::parse_scene_bytes(&scene_bytes)? != candidate {
                return Err("orbit scene cannot round-trip in its current schema; migrate it explicitly before preparing the edit".into());
            }
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":output,"key_count":prepared.key_count,
                "max_segment_yaw_degrees":prepared.max_segment_yaw_degrees,
                "max_inward_radius_error":prepared.max_inward_radius_error,
                "radius_error_scope":"ideal_chord_excludes_floating_point",
                "intermediate_look_at":"approximate",
                "clock": if mask { "owner_composition_frames" } else { "native_layer_local_frames" },
                "sample_origin":if mask || owner.timeline.is_none() { "owner_frame" } else { "mapped_frame" }, "duration_frames":local_duration}))
        }
        Command::AnalyzeAudio {
            scene,
            max_samples,
            fft_size,
        } => {
            // Reject invalid analysis budgets before capturing any project assets.
            if !(1..=100_000_000).contains(&max_samples)
                || !(16..=65_536).contains(&fft_size)
                || !fft_size.is_power_of_two()
            {
                return Err("analysis requires 1..=100000000 samples and a power-of-two FFT size from 16 to 65536".into());
            }
            let project = Project::open(&scene)?;
            if project.scene.audio.is_none() {
                return Err("scene has no root audio timeline".into());
            }
            let mut source = project.audio_inputs.timeline_source(&project.scene)?;
            let total = source.total_samples();
            let result =
                rve_agent::audio_analysis::analyze(&mut source, total, max_samples, fft_size)?;
            Ok(
                json!({"analysis_version":1,"content_hash":project.content_hash,
                "scope":"root mixed audio; onset positions are FFT window starts, not exact transients",
                "tempo_note":"bounded onset-interval heuristic; consistency is not an accuracy probability",
                "analysis":result}),
            )
        }
        Command::AnalyzeTransients {
            scene,
            threshold,
            release_threshold,
            refractory_samples,
            max_samples,
            max_events,
            rounding,
        } => transients::run(
            &scene,
            transients::Options {
                threshold,
                release_threshold,
                refractory_samples,
                max_samples,
                max_events,
                rounding,
            },
        ),
        Command::AnalyzeSpectralOnsets {
            scene,
            fft_size,
            threshold,
            refractory_samples,
            peak_radius_samples,
            max_samples,
            max_events,
            rounding,
            event_names,
            event_use_peaks,
            tempo_grid,
            tempo_use_peaks,
            tempo_positions,
            tempo_candidate,
            tempo_local_windows,
            tempo_local_start_index,
        } => spectral_onsets::run(
            &scene,
            spectral_onsets::Options {
                fft_size,
                threshold,
                refractory_samples,
                peak_radius_samples,
                max_samples,
                max_events,
                rounding,
                event_names,
                event_use_peaks,
                tempo_grid,
                tempo_use_peaks,
                tempo_positions,
                tempo_candidate,
                tempo_local_windows,
                tempo_local_start_index,
            },
        ),
        Command::Styles {
            command: StyleCommand::Instance { command },
        } => edit_instance(command),
        Command::Styles {
            command: StyleCommand::Whole { command },
        } => edit_whole(command),
        Command::Styles {
            command:
                StyleCommand::Theme {
                    scene,
                    instance,
                    expected_hash,
                    tokens,
                },
        } => theme_instance(&scene, &instance, &expected_hash, &tokens),
        Command::Styles {
            command: StyleCommand::List {
                catalogue_version: None,
            },
        } => Ok(
            json!({"styles":rve_project::styles()?,"scope":"palette presets; listed capabilities are implemented, no full visual parity claim"}),
        ),
        Command::Styles {
            command:
                StyleCommand::List {
                    catalogue_version: Some(CatalogueChoice::V2),
                },
        } => Ok(serde_json::to_value(
            rve_project::style::catalogue::catalogue_v2()?,
        )?),
        Command::Styles {
            command: StyleCommand::Isometric { layout, output },
        } => {
            // Publish only a new external definition; never overwrite the source or reserved storage.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            // Inspect the version without parsing into Value so duplicate version keys fail.
            #[derive(serde::Deserialize)]
            struct LayoutVersion {
                version: u32,
            }
            let bytes = read_recipe_file(&layout)?;
            let version: LayoutVersion = serde_json::from_slice(&bytes)?;
            let definition = match version.version {
                1 => {
                    rve_project::style::prepare_isometric_recipe(&serde_json::from_slice(&bytes)?)?
                }
                2 => rve_project::style::prepare_isometric_recipe_v2(&serde_json::from_slice(
                    &bytes,
                )?)?,
                3 => rve_project::style::prepare_isometric_recipe_v3(&serde_json::from_slice(
                    &bytes,
                )?)?,
                4 => rve_project::style::prepare_isometric_recipe_v4(&serde_json::from_slice(
                    &bytes,
                )?)?,
                _ => return Err("unsupported isometric layout version".into()),
            };
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision}),
            )
        }
        Command::Styles {
            command:
                StyleCommand::BindSpectralEvents {
                    request,
                    analysis,
                    source_scene,
                    output,
                },
        } => {
            // Preserve asset-relative paths and reject reserved or existing destinations.
            if rve_project::contains_internal_component(&output) {
                return Err("event request output uses reserved engine storage".into());
            }
            let parent = |path: &std::path::Path| {
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."))
                    .to_owned()
            };
            if fs::canonicalize(parent(&request))? != fs::canonicalize(parent(&output))? {
                return Err("event request output must remain beside its source request".into());
            }
            let request_data = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let binding = event_binding::apply(request_data, &read_recipe_file(&analysis)?)?;
            // Verify declarations and captured bytes before publishing the request.
            let audio_identity_verified = if let Some(scene_path) = source_scene {
                event_binding::verify_audio_identity(
                    &binding.request,
                    &binding.content_hash,
                    &scene_path,
                    &parent(&request),
                )?;
                true
            } else {
                false
            };
            rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&binding.request)?)?;
            Ok(
                json!({"request":output,"events":binding.events,"clock":"root_frames","audio_identity_verified":audio_identity_verified,
                "scope":"spectral suggestions; report is not authenticated and musical accuracy is not verified"}),
            )
        }
        Command::Styles {
            command:
                StyleCommand::FitCaptions {
                    scene,
                    layout,
                    request,
                    min_size,
                    max_size,
                    steps,
                    horizontal_align,
                    vertical_align,
                    output,
                },
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("caption fit output must remain beside source assets".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let request = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let fitted = rve_project::style::prepare_caption_fits(
                &project,
                &layout,
                &request,
                min_size,
                max_size,
                steps,
                [horizontal_align.engine(), vertical_align.engine()],
            )?;
            let bytes = serde_json::to_vec_pretty(&fitted.scene)?;
            // Re-admit the exact serialized scene before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != fitted.scene {
                return Err("caption scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?,"source_hash":fitted.source_hash,"fits":fitted.fits,
                "scope":"Source-verified standalone caption windows; bounded owner-local shaped layout and glyph boxes, not human readability"}),
            )
        }
        Command::Styles {
            command: StyleCommand::Captions { layout, output },
        } => {
            // Reject internal destinations before reading input and publish exclusively.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let definition = rve_project::style::prepare_caption_sequence(&layout)?;
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision}),
            )
        }
        Command::Styles {
            command:
                StyleCommand::CaptionSafeArea {
                    layout,
                    x,
                    y,
                    width,
                    height,
                    output,
                },
        } => {
            // Preserve the caller's source and publish the adapted layout exclusively.
            if rve_project::contains_internal_component(&output) {
                return Err("caption layout output uses reserved engine storage".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let adapted =
                rve_project::style::caption_layout_in_safe_area(&layout, [x, y, width, height])?;
            let bytes = serde_json::to_vec_pretty(&adapted)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":output,"safe_area":[x,y,width,height],
                "scope":"normalized panel motion envelope; text fit and visual review remain required"}))
        }
        Command::Styles {
            command:
                StyleCommand::CaptionReading {
                    layout,
                    request,
                    max_scalars_per_second,
                    max_graphemes_per_second,
                },
        } => {
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let request = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let estimates = if let Some(limit) = max_graphemes_per_second {
                serde_json::to_value(rve_project::style::inspect_caption_reading_with_graphemes(
                    &layout,
                    &request,
                    max_scalars_per_second,
                    limit,
                )?)?
            } else {
                serde_json::to_value(rve_project::style::inspect_caption_reading(
                    &layout,
                    &request,
                    max_scalars_per_second,
                )?)?
            };
            let mut report = json!({"estimates":estimates,"fps":request.canvas.fps,
                "max_scalars_per_second":max_scalars_per_second,
                "scope":"Unicode scalar counts include whitespace and combining marks; authored full-opacity holds do not prove unobstructed visibility or human readability"});
            if let Some(limit) = max_graphemes_per_second {
                // Keep the original response unchanged unless the extra metric is requested.
                report["max_graphemes_per_second"] = json!(limit);
                report["grapheme_scope"] = json!(
                    "Extended grapheme clusters include whitespace and do not equal glyphs, words or proven reading effort"
                );
            }
            Ok(report)
        }
        Command::Styles {
            command:
                StyleCommand::CaptionCues {
                    layout,
                    request,
                    cues,
                    audio_scene,
                    output,
                },
        } => {
            if rve_project::contains_internal_component(&output) {
                return Err("caption request output uses reserved engine storage".into());
            }
            let parent = |path: &std::path::Path| {
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."))
                    .to_owned()
            };
            // Keep relative font and asset declarations beside their source request.
            if fs::canonicalize(parent(&request))? != fs::canonicalize(parent(&output))? {
                return Err("caption request output must remain beside its source request".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let mut request_data = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            if let Some(scene_path) = audio_scene {
                // Matching project roots keep relative audio paths bound to the same files.
                if fs::canonicalize(parent(&request))? != fs::canonicalize(parent(&scene_path))? {
                    return Err("caption audio scene must be beside its source request".into());
                }
                let project = Project::open(&scene_path)?;
                // Resolve file symlinks too: lexical siblings can point to different asset roots.
                if fs::canonicalize(&request)?.parent() != Some(project.root.as_path())
                    || fs::canonicalize(parent(&output))? != project.root
                {
                    return Err(
                        "caption audio scene and request resolve to different project roots".into(),
                    );
                }
                let source_fps = project.scene.fps;
                let target_fps = request_data.canvas.fps;
                if source_fps.numerator == 0
                    || source_fps.denominator == 0
                    || target_fps.numerator == 0
                    || target_fps.denominator == 0
                    || u64::from(source_fps.numerator) * u64::from(target_fps.denominator)
                        != u64::from(target_fps.numerator) * u64::from(source_fps.denominator)
                    || project.scene.duration_frames != request_data.timeline.duration_frames
                {
                    return Err("caption audio scene clock does not match request".into());
                }
                let source = project
                    .scene
                    .audio
                    .as_ref()
                    .ok_or("caption audio scene has no root audio")?;
                let target = request_data
                    .audio
                    .as_mut()
                    .ok_or("caption request has no root audio")?;
                // Preserve previously authored cue indices and reject changed track configuration.
                if !source.word_cues.starts_with(&target.word_cues) {
                    return Err("caption request cues must be a prefix of scene cues".into());
                }
                if source.sample_rate != target.sample_rate
                    || source.channels != target.channels
                    || source.assets != target.assets
                    || source.tracks != target.tracks
                {
                    return Err("caption audio scene and request tracks do not match".into());
                }
                target.word_cues.clone_from(&source.word_cues);
            }
            let bytes = read_recipe_file(&cues)?;
            let script: rve_project::style::CaptionCueScript = serde_json::from_slice(&bytes)?;
            // Dispatch after strict deserialization, preserving duplicate-field rejection.
            let prepared = match script.version {
                2 => rve_project::style::prepare_caption_cues_preroll(
                    &layout,
                    &request_data,
                    &script,
                )?,
                3 => rve_project::style::prepare_caption_cues_full_hold(
                    &layout,
                    &request_data,
                    &script,
                )?,
                _ => rve_project::style::prepare_caption_cues(&layout, &request_data, &script)?,
            };
            let bytes = encode_recipe_request(&prepared.request)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            // Keep version 1's response shape stable for existing CLI clients.
            Ok(if script.version == 3 {
                json!({"request":output,"placements":prepared.placements,"clock":"root_audio_sample_floor_start_ceiling_end","end":"exclusive","window_policy":"full_cue_hold_with_preroll"})
            } else if script.version == 2 {
                json!({"request":output,"placements":prepared.placements,"clock":"root_audio_sample_ceiling","end":"exclusive","window_policy":"cue_hold_with_preroll"})
            } else {
                json!({"request":output,"placements":prepared.placements,"clock":"root_audio_sample_ceiling","end":"exclusive"})
            })
        }
        Command::Styles {
            command:
                StyleCommand::CaptionSrt {
                    layout,
                    request,
                    srt,
                    cues,
                    output,
                },
        } => {
            if rve_project::contains_internal_component(&output) {
                return Err("caption request output uses reserved engine storage".into());
            }
            let parent = |path: &std::path::Path| {
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."))
                    .to_owned()
            };
            // Relative font and audio asset paths remain beside the source request.
            if fs::canonicalize(parent(&request))? != fs::canonicalize(parent(&output))? {
                return Err("caption request output must remain beside its source request".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let request = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let script = serde_json::from_slice(&read_recipe_file(&cues)?)?;
            let srt = read_bounded_file(&srt, 1024 * 1024)?;
            let prepared =
                rve_project::style::prepare_caption_srt(&layout, &request, &script, &srt)?;
            let bytes = encode_recipe_request(&prepared.request)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            // Preserve the existing v2 receipt while describing v3's different start clock.
            let (clock, policy) = if script.version == 3 {
                (
                    "root_audio_sample_floor_start_ceiling_end",
                    "full_cue_hold_with_preroll",
                )
            } else {
                ("root_audio_sample_ceiling", "cue_hold_with_preroll")
            };
            Ok(json!({"request":output,"placements":prepared.placements,
                "clock":clock,"end":"exclusive",
                "window_policy":policy,"source":"authored_srt_blocks"}))
        }
        Command::Styles {
            command: StyleCommand::MultiLineChart { layout, output },
        } => {
            // Publish a complete validated definition without replacing existing files.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let definition = rve_project::style::prepare_multi_line_chart(&layout)?;
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision}),
            )
        }
        Command::Styles {
            command: StyleCommand::LineChart { layout, output },
        } => {
            // Validate the destination before reading and publish without clobbering.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let definition = rve_project::style::prepare_line_chart(&layout)?;
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision}),
            )
        }
        Command::Styles {
            command:
                StyleCommand::Storyboard {
                    layout,
                    assets_from,
                    output,
                },
        } => {
            // Reject internal destinations before reading and publish exclusively.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            #[derive(serde::Deserialize)]
            struct StoryboardVersion {
                version: u32,
            }
            let input = read_recipe_file(&layout)?;
            let version: StoryboardVersion = serde_json::from_slice(&input)?;
            let mut sources = None;
            if assets_from.is_some() && !(2..=6).contains(&version.version) {
                return Err("--assets-from requires storyboard layout version 2–6".into());
            }
            // Capture once, so every shot and layout wrapper uses identical bytes.
            let captured = assets_from
                .as_ref()
                .map(|scene| Project::open(scene))
                .transpose()?;
            // Keep v1 preparation unchanged; motion uses a separate versioned contract.
            let definition = match version.version {
                1 => rve_project::style::prepare_storyboard(&serde_json::from_slice(&input)?)?,
                2 => {
                    let layout = serde_json::from_slice(&input)?;
                    if let Some(project) = &captured {
                        let prepared = rve_project::style::prepare_storyboard_motion_from_project(
                            project, &layout,
                        )?;
                        sources = Some(prepared.sources);
                        prepared.definition
                    } else {
                        rve_project::style::prepare_storyboard_motion(&layout)?
                    }
                }
                3 => {
                    let layout = serde_json::from_slice(&input)?;
                    if let Some(project) = &captured {
                        let prepared =
                            rve_project::style::prepare_storyboard_eased_motion_from_project(
                                project, &layout,
                            )?;
                        sources = Some(prepared.sources);
                        prepared.definition
                    } else {
                        rve_project::style::prepare_storyboard_eased_motion(&layout)?
                    }
                }
                // Version 4 links overlapping shots while preserving the earlier layouts.
                4 => {
                    let layout = serde_json::from_slice(&input)?;
                    if let Some(project) = &captured {
                        let prepared =
                            rve_project::style::prepare_storyboard_crossfade_motion_from_project(
                                project, &layout,
                            )?;
                        sources = Some(prepared.sources);
                        prepared.definition
                    } else {
                        rve_project::style::prepare_storyboard_crossfade_motion(&layout)?
                    }
                }
                // Version 5 slides incoming shots over stationary outgoing shots.
                5 => {
                    let layout = serde_json::from_slice(&input)?;
                    if let Some(project) = &captured {
                        let prepared =
                            rve_project::style::prepare_storyboard_slide_motion_from_project(
                                project, &layout,
                            )?;
                        sources = Some(prepared.sources);
                        prepared.definition
                    } else {
                        rve_project::style::prepare_storyboard_slide_motion(&layout)?
                    }
                }
                // Version 6 adds bounded easing to the incoming slide transition.
                6 => {
                    let layout = serde_json::from_slice(&input)?;
                    if let Some(project) = &captured {
                        let prepared =
                            rve_project::style::prepare_storyboard_eased_slide_motion_from_project(
                                project, &layout,
                            )?;
                        sources = Some(prepared.sources);
                        prepared.definition
                    } else {
                        rve_project::style::prepare_storyboard_eased_slide_motion(&layout)?
                    }
                }
                _ => return Err("unsupported storyboard layout version".into()),
            };
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            let mut result = json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision});
            if let Some(sources) = sources {
                result["sources"] = serde_json::to_value(sources)?;
            }
            Ok(result)
        }
        Command::Styles {
            command: StyleCommand::Cutouts { layout, output },
        } => {
            // Reject internal destinations before reading input and publish exclusively.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let layout = serde_json::from_slice(&read_recipe_file(&layout)?)?;
            let definition = rve_project::style::prepare_cutout_recipe(&layout)?;
            let bytes = serde_json::to_vec_pretty(&definition)?;
            ensure_parent(&output)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"definition":output,"recipe_id":definition.id,"revision":definition.revision}),
            )
        }
        Command::Styles {
            command: StyleCommand::Orbital { request, output },
        } => {
            // Reject reserved destinations before loading or normalizing the request.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let request = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let normalized = rve_project::style::prepare_orbital_readings(&request)?;
            let definition = rve_project::style::parse_definition(include_bytes!(
                "../../../presets/recipes/hud-orbital-v1.json"
            ))?;
            let mut result = rve_project::style::compile(&definition, &normalized)?;
            // Keep the Compiler1 receipt while publishing the current scene schema.
            result.scene = current_standalone_scene(&result.scene)?;
            let scene_bytes = scene_file_bytes(&result.scene)?;
            ensure_parent(&output)?;
            let parent = output
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            // The published scene resolves declared font and asset paths beside its destination.
            rve_project::validate_inputs(&result.scene, parent)?;
            rve_project::atomic_write_new(&output, &scene_bytes)?;
            Ok(
                json!({"scene":fs::canonicalize(output)?,"receipt":result.receipt,
                "normalized_request":normalized,"diagnostics":result.diagnostics,
                "ownership":"standalone expanded scene"}),
            )
        }
        Command::Styles {
            command:
                StyleCommand::Compile {
                    definition,
                    request,
                    timing,
                    liquid_timing,
                    boil,
                    output,
                },
        } => {
            // Reject internal destinations before reading untrusted authoring files.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let definition = rve_project::style::parse_definition(&read_recipe_file(&definition)?)?;
            let request = rve_project::style::parse_request(&read_recipe_file(&request)?)?;
            let vector = timing
                .map(|path| -> Result<_, Box<dyn Error>> {
                    Ok(rve_project::style::parse_timing_overlay(
                        &read_recipe_file(&path)?,
                    )?)
                })
                .transpose()?;
            let liquid = liquid_timing
                .map(|path| -> Result<_, Box<dyn Error>> {
                    Ok(rve_project::style::parse_liquid_timing_input(
                        &read_recipe_file(&path)?,
                    )?)
                })
                .transpose()?;
            let timing = timing_source(vector.as_ref(), liquid.as_ref());
            if let Some(path) = boil {
                let overlay = rve_project::style::parse_boil_overlay(&read_recipe_file(&path)?)?;
                let mut result = rve_project::style::compile_with_boil_and_timing(
                    &definition,
                    &request,
                    &overlay,
                    timing,
                )?;
                result.scene = current_standalone_scene(&result.scene)?;
                let scene_bytes = serde_json::to_vec_pretty(&result.scene)?;
                if scene_bytes.len() as u64 > rve_scene::ResourceLimits::default().max_scene_bytes {
                    return Err("expanded scene exceeds the scene file byte budget".into());
                }
                ensure_parent(&output)?;
                let parent = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                rve_project::validate_inputs(&result.scene, parent)?;
                rve_project::atomic_write_new(&output, &scene_bytes)?;
                let mut report = json!({"scene":fs::canonicalize(output)?,"compiler1_receipt":result.compiler1_receipt,
                    "boil_source_hash":result.overlay_source_hash,"scene_digest":result.scene_digest,
                    "diagnostics":result.diagnostics,"ownership":"standalone expanded scene"});
                if let Some(hash) = result.timing_source_hash {
                    report["timing_source_hash"] = json!(hash);
                }
                return Ok(CommandOutput::Json(report));
            }
            let (mut result, timing_hash) = match timing {
                rve_project::style::TimingSource::Vector(overlay) => {
                    let timed =
                        rve_project::style::compile_with_timing(&definition, &request, overlay)?;
                    (timed.result, Some(timed.timing_source_hash))
                }
                rve_project::style::TimingSource::Liquid(overlay) => {
                    let timed = rve_project::style::compile_with_liquid_timing(
                        &definition,
                        &request,
                        overlay,
                    )?;
                    (timed.result, Some(timed.timing_source_hash))
                }
                rve_project::style::TimingSource::LiquidV2(overlay) => {
                    let timed = rve_project::style::compile_with_liquid_timing_v2(
                        &definition,
                        &request,
                        overlay,
                    )?;
                    (timed.result, Some(timed.timing_source_hash))
                }
                rve_project::style::TimingSource::None => {
                    (rve_project::style::compile(&definition, &request)?, None)
                }
                rve_project::style::TimingSource::Combined(vector, liquid) => {
                    let timed = rve_project::style::compile_with_combined_timing(
                        &definition,
                        &request,
                        vector,
                        liquid,
                    )?;
                    (timed.result, Some(timed.timing_source_hash))
                }
            };
            result.scene = current_standalone_scene(&result.scene)?;
            let scene_bytes = serde_json::to_vec_pretty(&result.scene)?;
            if scene_bytes.len() as u64 > rve_scene::ResourceLimits::default().max_scene_bytes {
                return Err("expanded scene exceeds the scene file byte budget".into());
            }
            ensure_parent(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            // Asset paths belong to the expanded scene's directory, never the recipe's directory.
            rve_project::validate_inputs(&result.scene, parent)?;
            rve_project::atomic_write_new(&output, &scene_bytes)?;
            let mut report = json!({"scene":fs::canonicalize(output)?,"receipt":result.receipt,
                "diagnostics":result.diagnostics,"ownership":"standalone expanded scene"});
            // Omitted overlays preserve the existing CLI report shape exactly.
            if let Some(hash) = timing_hash {
                report["timing_source_hash"] = json!(hash);
            }
            Ok(report)
        }
        Command::Styles {
            command:
                StyleCommand::Recompose {
                    old_definition,
                    old_request,
                    old_report,
                    current_scene,
                    new_definition,
                    new_request,
                    old_timing,
                    new_timing,
                    old_liquid_timing,
                    new_liquid_timing,
                    old_boil,
                    new_boil,
                    output,
                },
        } => {
            // Never permit publication into the engine-owned namespace.
            if rve_project::contains_internal_component(&output) {
                return Err("recipe output uses reserved engine storage".into());
            }
            let old_definition =
                rve_project::style::parse_definition(&read_recipe_file(&old_definition)?)?;
            let old_request = rve_project::style::parse_request(&read_recipe_file(&old_request)?)?;
            let new_definition =
                rve_project::style::parse_definition(&read_recipe_file(&new_definition)?)?;
            let new_request = rve_project::style::parse_request(&read_recipe_file(&new_request)?)?;
            // Accept the captured compile report, not a caller-selected source path from it.
            #[derive(serde::Deserialize)]
            struct Report {
                receipt: rve_project::style::RecipeReceipt,
                #[serde(default)]
                timing_source_hash: Option<String>,
            }
            let report_bytes = read_bounded_file(&old_report, 16 * 1024 * 1024)?;
            let load_timing = |path: PathBuf| -> Result<_, Box<dyn Error>> {
                Ok(rve_project::style::parse_timing_overlay(
                    &read_recipe_file(&path)?,
                )?)
            };
            let old_timing = old_timing.map(load_timing).transpose()?;
            let new_timing = new_timing.map(load_timing).transpose()?;
            let load_liquid = |path: PathBuf| -> Result<_, Box<dyn Error>> {
                Ok(rve_project::style::parse_liquid_timing_input(
                    &read_recipe_file(&path)?,
                )?)
            };
            let old_liquid = old_liquid_timing.map(load_liquid).transpose()?;
            let new_liquid = new_liquid_timing.map(load_liquid).transpose()?;
            let load_boil = |path: PathBuf| -> Result<_, Box<dyn Error>> {
                Ok(rve_project::style::parse_boil_overlay(&read_recipe_file(
                    &path,
                )?)?)
            };
            let old_boil = old_boil.map(load_boil).transpose()?;
            let new_boil = new_boil.map(load_boil).transpose()?;
            if old_boil.is_some() != new_boil.is_some() {
                return Err("boil recomposition requires both --old-boil and --new-boil".into());
            }
            let project = Project::open(&current_scene)?;
            if let (Some(old_boil), Some(new_boil)) = (&old_boil, &new_boil) {
                let receipt: rve_project::style::BoilReceipt =
                    serde_json::from_slice(&report_bytes)?;
                let mut result = rve_project::style::prepare_boil_recompose(
                    rve_project::style::BoilRecomposeInput {
                        definition: &old_definition,
                        request: &old_request,
                        timing: timing_source(old_timing.as_ref(), old_liquid.as_ref()),
                        boil: old_boil,
                    },
                    &receipt,
                    &project.scene,
                    rve_project::style::BoilRecomposeInput {
                        definition: &new_definition,
                        request: &new_request,
                        timing: timing_source(new_timing.as_ref(), new_liquid.as_ref()),
                        boil: new_boil,
                    },
                )?;
                result.scene = current_standalone_scene(&result.scene)?;
                let scene_bytes = serde_json::to_vec_pretty(&result.scene)?;
                if scene_bytes.len() as u64 > rve_scene::ResourceLimits::default().max_scene_bytes {
                    return Err("expanded scene exceeds the scene file byte budget".into());
                }
                ensure_parent(&output)?;
                let parent = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                rve_project::validate_inputs(&result.scene, parent)?;
                rve_project::atomic_write_new(&output, &scene_bytes)?;
                let mut output_report = json!({"scene":fs::canonicalize(output)?,"compiler1_receipt":result.compiler1_receipt,
                    "boil_source_hash":result.overlay_source_hash,"scene_digest":result.scene_digest,
                    "diagnostics":result.diagnostics,"ownership":"standalone expanded scene"});
                if let Some(hash) = result.timing_source_hash {
                    output_report["timing_source_hash"] = json!(hash);
                }
                return Ok(CommandOutput::Json(output_report));
            }
            let report: Report = serde_json::from_slice(&report_bytes)?;
            let prepared = rve_project::style::prepare_recompose_flexible(
                rve_project::style::FlexibleRecomposeInput {
                    definition: &old_definition,
                    request: &old_request,
                    timing: timing_source(old_timing.as_ref(), old_liquid.as_ref()),
                },
                &report.receipt,
                report.timing_source_hash.as_deref(),
                &project.scene,
                rve_project::style::FlexibleRecomposeInput {
                    definition: &new_definition,
                    request: &new_request,
                    timing: timing_source(new_timing.as_ref(), new_liquid.as_ref()),
                },
            )?;
            let mut result = prepared.result;
            result.scene = current_standalone_scene(&result.scene)?;
            let scene_bytes = serde_json::to_vec_pretty(&result.scene)?;
            if scene_bytes.len() as u64 > rve_scene::ResourceLimits::default().max_scene_bytes {
                return Err("expanded scene exceeds the scene file byte budget".into());
            }
            ensure_parent(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            // Validate asset paths relative to the new scene before exclusive publication.
            rve_project::validate_inputs(&result.scene, parent)?;
            rve_project::atomic_write_new(&output, &scene_bytes)?;
            let mut output_report = json!({"scene":fs::canonicalize(output)?,"receipt":result.receipt,
                "diagnostics":result.diagnostics,"ownership":"standalone expanded scene"});
            if let Some(hash) = prepared.timing_source_hash {
                output_report["timing_source_hash"] = json!(hash);
            }
            Ok(output_report)
        }
        Command::Styles {
            command: StyleCommand::Schema { kind, output },
        } => {
            let schema = match kind {
                RecipeSchemaChoice::Definition => rve_project::style::definition_schema(),
                RecipeSchemaChoice::Request => rve_project::style::request_schema(),
                RecipeSchemaChoice::Catalogue => rve_project::style::catalogue::catalogue_schema(),
                RecipeSchemaChoice::Timing => rve_project::style::timing_overlay_schema(),
                RecipeSchemaChoice::LiquidTiming => {
                    rve_project::style::liquid_timing_overlay_schema()
                }
                RecipeSchemaChoice::LiquidTimingV2 => {
                    rve_project::style::liquid_timing_overlay_v2_schema()
                }
                RecipeSchemaChoice::Boil => rve_project::style::boil_overlay_schema(),
            };
            if let Some(output) = output {
                ensure_parent(&output)?;
                rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&schema)?)?;
            }
            Ok(schema)
        }
        Command::VectorCues {
            scene,
            layer,
            sample_rate,
            scan_easing,
        } => {
            let project = Project::open(&scene)?;
            let source = project
                .scene
                .layers
                .iter()
                .find(|item| item.id == layer)
                .ok_or("root vector layer not found")?;
            if source.timeline.is_some()
                || source.geometry.is_some()
                || source.rig_attachment.is_some()
            {
                return Err("vector cues require an unremapped root layer without geometry modifiers or rig attachment".into());
            }
            let rve_scene::Content::Vector { shape } = &source.content else {
                return Err("selected layer is not a vector".into());
            };
            let path =
                rve_render::resolve_vector_analysis_path(&shape.source, &project.render_inputs)?;
            let has_curve = path
                .commands
                .iter()
                .any(|command| matches!(command, rve_scene::vector::PathCommand::Cubic { .. }));
            // Curved length uses the exact static transform-dependent tolerance of the renderer.
            if has_curve
                && (project.scene.camera.is_some()
                    || !source.animations.is_empty()
                    || source.motion_path.is_some()
                    || source.depth.is_some()
                    || source.audio_driver.is_some())
            {
                return Err("curved vector cues require a static unprojected transform".into());
            }
            let limits = if has_curve {
                rve_render::static_vector_flatten_limits(&source.transform)?
            } else {
                // Straight-line arc length is independent of flattening tolerance.
                rve_scene::vector::VectorLimits::default()
            };
            let tolerance = limits.tolerance;
            let mut resolved_shape = shape.clone();
            resolved_shape.source = rve_scene::VectorSource::Inline { path };
            let marks = if scan_easing {
                rve_scene::vector::scan_reveal_landmark_frames(&resolved_shape, &limits)?
            } else {
                rve_scene::vector::linear_reveal_landmark_frames(&resolved_shape, &limits)?
            };
            let mut cues = Vec::with_capacity(marks.len());
            for mark in marks {
                if mark.local_frame < source.start_frame
                    || mark.local_frame >= source.end_frame.unwrap_or(project.scene.duration_frames)
                {
                    return Err(
                        "a reveal landmark falls outside the layer visibility interval".into(),
                    );
                }
                let sample = project
                    .scene
                    .fps
                    .frame_ticks_floor(mark.local_frame, sample_rate)?;
                cues.push(
                    json!({"command_index":mark.command_index,"subpath_index":mark.subpath_index,
                    "point":mark.point,"distance":mark.distance,"fraction":mark.fraction,
                    "frame":mark.local_frame,"sample":sample}),
                );
            }
            let mut report = json!({"scene":fs::canonicalize(scene)?,"layer":layer,"fps":project.scene.fps,
                "sample_rate":sample_rate,"sample_rounding":"floor","landmarks":cues,
                "scope":"first integer reveal-fraction crossing; not pixel visibility or automatic audio alignment"});
            if scan_easing {
                // The opt-in mode identifies its bounded exhaustive evaluation in its receipt.
                report["crossing_search"] = json!("bounded_integer_scan");
                report["scope"] = json!(
                    "first integer reveal-fraction crossing within the keyed interval; not pixel visibility or automatic audio alignment"
                );
            }
            // Preserve the previous line-only JSON while reporting the approximation for curves.
            if has_curve {
                report["flatten_tolerance"] = json!(tolerance);
            }
            Ok(report)
        }
        Command::TextFit {
            scene,
            layer,
            composition,
            max_height,
            min_size,
            max_size,
            steps,
            layout_box,
        } => {
            let project = Project::open(&scene)?;
            let layers = if let Some(id) = &composition {
                &project
                    .scene
                    .compositions
                    .iter()
                    .find(|value| &value.id == id)
                    .ok_or("composition not found")?
                    .layers
            } else {
                &project.scene.layers
            };
            let selected = layers
                .iter()
                .find(|value| value.id == layer)
                .ok_or("layer not found")?;
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                Backend::Cpu,
            )?;
            let rect = |bounds: rve_render::TextInkBounds| {
                [bounds.left, bounds.top, bounds.right, bounds.bottom]
            };
            if layout_box {
                let current = renderer.measure_text_layout_for_owner(
                    &project.scene,
                    composition.as_deref(),
                    selected,
                )?;
                let fit = renderer.fit_text_layout_for_owner(
                    &project.scene,
                    composition.as_deref(),
                    selected,
                    max_height,
                    min_size,
                    max_size,
                    steps,
                )?;
                return Ok(CommandOutput::Json(
                    json!({"layer":layer,"composition":composition,"mode":"layout_box",
                    "current":{"bounds":rect(current.bounds),"ink_bounds":current.ink_bounds.map(rect),"visual_lines":current.visual_lines},
                    "candidate":fit.map(|value| json!({"font_size":value.font_size,"bounds":rect(value.layout.bounds),"ink_bounds":value.layout.ink_bounds.map(rect),"visual_lines":value.layout.visual_lines,"align_offset":value.align_offset,"trials":value.trials})),
                    "search":{"min_size":min_size,"max_size":max_size,"steps":steps,"max_height":max_height},
                    "scope":"Static local shaped line/advance and glyph bitmap boxes; apply returned offset separately. Excludes transforms, animation, effects and masks. Discrete candidates are not a continuous optimum. The scene is unchanged."}),
                ));
            }
            let current = renderer
                .measure_text_ink_for_owner(&project.scene, composition.as_deref(), selected)?
                .map(rect);
            let fit = renderer.fit_text_ink_for_owner(
                &project.scene,
                composition.as_deref(),
                selected,
                max_height,
                min_size,
                max_size,
                steps,
            )?;
            Ok(
                json!({"layer":layer,"composition":composition,"current_ink_bounds":current,
                "candidate":fit.map(|value| json!({"font_size":value.font_size,"ink_bounds":value.bounds.map(rect),"trials":value.trials})),
                "search":{"min_size":min_size,"max_size":max_size,"steps":steps,"max_height":max_height},
                "scope":"Untransformed static glyph bitmap extents only; align returned bounds separately. Excludes blank lines, placement, animation, effects and masks. Discrete candidates are not a continuous optimum. The scene is unchanged."}),
            )
        }
        Command::PreparePerspectiveGrid {
            scene,
            config,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("grid output must remain beside source assets".into());
            }
            let config: rve_project::perspective_grid::PerspectiveGridConfig =
                serde_json::from_slice(&read_bounded_file(&config, 1024 * 1024)?)?;
            let prepared =
                rve_project::perspective_grid::prepare_perspective_grid(&project, &config)?;
            let bytes = serde_json::to_vec_pretty(&prepared)?;
            // Validate the exact serialized scene before publishing without replacing files.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared {
                return Err("grid scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "layer":config.layer_id, "schema_version":prepared.schema_version}),
            )
        }
        Command::ApplyInstanceRigCueTransitions {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("instance transition output must remain beside source assets".into());
            }
            let script: rve_project::rig_instance_transitions::InstanceTransitionScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared = rve_project::rig_instance_transitions::prepare_instance_transitions(
                &project, &script,
            )?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Validate the exact serialized graph before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("instance transition scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?,"placements":prepared.placements,
                "owner_definition":prepared.owner_definition,"target_definition":prepared.target_definition,
                "cloned_definitions":prepared.cloned_definitions,
                "scope":if script.isolate { "duration and anchor are local frames; loops and reverse playback can affect earlier root frames" }
                    else { "duration and anchor are local frames; shared instances, loops and reverse playback can affect other or earlier root frames" }}),
            )
        }
        Command::ApplyInstanceRigCues {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("instance rig cue output must remain beside source assets".into());
            }
            let script: rve_project::rig_instance_cues::InstanceRigCueScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared =
                rve_project::rig_instance_cues::prepare_instance_rig_cues(&project, &script)?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Re-admit the exact serialized scene before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("instance rig cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            let destination = fs::canonicalize(output)?;
            Ok(if script.version == 2 {
                json!({"output":destination,"placements":prepared.placements,
                    "owner_definition":prepared.owner_definition,"target_definition":prepared.target_definition,
                    "cloned_definitions":prepared.cloned_definitions,
                    "scope":"selected instance path isolated; loops and reversed playback may affect earlier root frames"})
            } else {
                json!({"output":destination,"placements":prepared.placements,
                    "owner_definition":prepared.owner_definition,"target_definition":prepared.target_definition,
                    "scope":"local keys may affect other instances, loops, reversed playback and earlier root frames"})
            })
        }
        Command::ApplyRigCues {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("rig cue output must remain beside source assets".into());
            }
            let script: rve_project::rig_cues::RigCueScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared = rve_project::rig_cues::prepare_rig_cues(&project, &script)?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Re-admit the emitted scene before exclusive, non-overwriting publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("rig cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "placements":prepared.placements,
                "scope":"Explicit authored cue boundaries mapped to root rig keys; no beat or speech inference."}),
            )
        }
        Command::ApplyRigCueTransitions {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("rig cue output must remain beside source assets".into());
            }
            let script: rve_project::rig_cues::RigCueTransitionScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared = rve_project::rig_cues::prepare_rig_cue_transitions(&project, &script)?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Re-admit the emitted scene before exclusive, non-overwriting publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("rig cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "placements":prepared.placements,
                "scope":"Explicit authored cue boundaries mapped to bounded root rig transitions; no beat or speech inference."}),
            )
        }
        Command::ApplyLayerStagger {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("stagger output must remain beside source assets".into());
            }
            let script: rve_project::layer_stagger::LayerStaggerScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared = rve_project::layer_stagger::prepare_layer_stagger(&project, &script)?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Validate the exact serialized scene before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("stagger scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "placements":prepared.placements,
                "scope":"Ordered owner-local outer clocks; root layer windows and root audio cues are unchanged"}),
            )
        }
        Command::ApplyTrackCues {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("track cue output must remain beside source assets".into());
            }
            let script: rve_project::audio_cues::TrackCueScript =
                serde_json::from_slice(&read_bounded_file(&script, 1024 * 1024)?)?;
            let prepared = rve_project::audio_cues::prepare_track_cues(&project, &script)?;
            let bytes = serde_json::to_vec_pretty(&prepared)?;
            // Admit the exact serialized scene before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared {
                return Err("track cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "track":script.track,
                "word_cues":prepared.audio.as_ref().map(|audio| audio.word_cues.len()),
                "scope":"Authored source metadata mapped to timeline samples; not speech recognition or audible FIR onset."}),
            )
        }
        Command::ApplySubtitleCues {
            scene,
            srt,
            offset_samples,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("subtitle cue output must remain beside source assets".into());
            }
            let input = read_bounded_file(&srt, 1024 * 1024)?;
            let prepared = rve_project::subtitle_cues::prepare_subtitle_cues_with_offset(
                &project,
                &input,
                offset_samples,
            )?;
            let bytes = serde_json::to_vec_pretty(&prepared)?;
            // Re-admit serialized scene and assets before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared {
                return Err("subtitle cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":fs::canonicalize(output)?,
                "word_cues":prepared.audio.as_ref().map(|audio| audio.word_cues.len()),
                "scope":"Explicit SRT subtitle blocks on the root sample clock; no speech recognition or word segmentation."}))
        }
        #[cfg(feature = "clip-decode")]
        Command::MeasureClip {
            input,
            cut_threshold,
            palette_colors,
        } => {
            let measurement = rve_media::clip_measure::measure_av1_mp4(
                &input,
                &rve_media::clip_decode::ClipDecodeLimits::default(),
                cut_threshold,
                usize::from(palette_colors),
            )?;
            Ok(json!({"measurement": measurement,
                "scope":"Source-code luma-histogram cuts and a 16-level sRGB palette converted from BT.709 full/limited YUV; unspecified chroma assumed centered. Unsupported color metadata is rejected."}))
        }
        Command::Snapshot {
            scene,
            frames,
            range,
            count,
            dir,
            update,
            tolerance,
            backend,
        } => {
            let project = Project::open(&scene)?;
            let frames = match (&range, count) {
                (Some(range), Some(count)) => preview_sheet::spaced_frames(range, count)?,
                _ => frames,
            };
            if backend.engine()? == Backend::Gpu {
                // Check the selected frames together before writing any golden image.
                rve_render::preflight_text_paint_frames(
                    &project.scene,
                    &project.render_inputs,
                    Backend::Gpu,
                    frames.iter().copied(),
                )?;
            }
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                backend.engine()?,
            )?;
            snapshot::run(&project, &mut renderer, &frames, &dir, update, tolerance)
        }
        Command::Sequence {
            scene,
            range,
            step,
            dir,
            scale,
            backend,
        } => {
            let source = Project::open(&scene)?;
            let project = draft_project(&source, scale)?;
            let std::ops::Range { start, end } = parse_frame_interval(&range)?;
            if end > project.scene.duration_frames {
                return Err("range must be non-empty and inside the scene duration".into());
            }
            // The 300-second output cap applies to the span covered, whatever the step.
            let fps = &project.scene.fps;
            if u128::from(end - start) * u128::from(fps.denominator)
                > 300 * u128::from(fps.numerator)
            {
                return Err("sequence range exceeds the 300-second output limit".into());
            }
            let step = usize::try_from(step)?;
            if backend.engine()? == Backend::Gpu {
                // Include exactly the selected frames, not the frames skipped by step.
                rve_render::preflight_text_paint_frames(
                    &project.scene,
                    &project.render_inputs,
                    Backend::Gpu,
                    (start..end).step_by(step),
                )?;
            }
            fs::create_dir_all(&dir)?;
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                backend.engine()?,
            )?;
            let mut written = 0_u64;
            for frame in (start..end).step_by(step) {
                let path = dir.join(format!("frame-{frame:06}.png"));
                project.check_output(&path)?;
                renderer
                    .render(&project.scene, frame)?
                    .save_png_new(&path)?;
                written += 1;
            }
            Ok(
                json!({"directory": fs::canonicalize(&dir)?, "start": start, "end": end,
                "step": step, "frames_written": written, "backend": backend.cache_tag()}),
            )
        }
        Command::Commands { topic } => {
            return Ok(CommandOutput::Markdown(cli_reference::reference(
                topic.as_deref(),
            )?));
        }
        Command::Explain { path, version } => {
            let schema =
                rve_scene::schema_json_for_version(version.unwrap_or(rve_scene::SCHEMA_VERSION))?;
            Ok(explain::explain(&schema, &path)?)
        }
        Command::Skills { action } => agent_entry::run(action),
        Command::Capabilities { .. } => return run(Command::Doctor { scene: None }),
        Command::Diagnose { scene } => agent_entry::review(scene, false),
        Command::Repair { scene, .. } => agent_entry::review(scene, true),
        Command::Doctor { scene } => {
            let gpu_available = rve_render::gpu_available();
            let hw_h264 = hardware_encode::detect_hardware_encoder_opt(VideoCodecChoice::H264Hw);
            let mut report = json!({
                "version": env!("CARGO_PKG_VERSION"),
                "scene_schema_version": rve_scene::SCHEMA_VERSION,
                "features": {
                    "gpu": cfg!(feature = "gpu"),
                    "clip_decode": cfg!(feature = "clip-decode"),
                    "audio_decode": cfg!(feature = "audio-decode"),
                },
                "auto_defaults": {
                    "backend": if gpu_available { "gpu" } else { "cpu" },
                    "gpu_available": gpu_available,
                    "video_codec": "h264-hw", "av1_encoding":cfg!(feature="av1-export"), "native_apple_silent":cfg!(target_os="macos") && hardware_encode::native_enabled(),
                    "hardware_h264_encoder": hw_h264,
                },
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
            });
            if let Some(scene) = scene {
                // Opening admits the scene and every declared input under the default limits.
                report["scene"] = match Project::open(&scene) {
                    Ok(project) => json!({"ok": true, "content_hash": project.content_hash,
                        "schema_version": project.scene.schema_version,
                        "width": project.scene.width, "height": project.scene.height,
                        "duration_frames": project.scene.duration_frames,
                        "layers": project.scene.layers.len()}),
                    Err(error) => json!({"ok": false, "error": error.to_string()}),
                };
            }
            Ok(report)
        }
        Command::Bench {
            scene,
            frame,
            runs,
            scale,
            backend,
        } => {
            let source = Project::open(&scene)?;
            let project = draft_project(&source, scale)?;
            if frame >= project.scene.duration_frames {
                return Err("bench frame outside scene duration".into());
            }
            let setup = std::time::Instant::now();
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                backend.engine()?,
            )?;
            let setup_ms = setup.elapsed().as_secs_f64() * 1000.0;
            let mut times = Vec::new();
            for _ in 0..runs {
                let start = std::time::Instant::now();
                renderer.render(&project.scene, frame)?;
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            // The first run includes cold caches; report it apart from the sorted spread.
            let first_ms = times[0];
            times.sort_by(f64::total_cmp);
            Ok(
                json!({"frame": frame, "runs": runs, "backend": backend.cache_tag(),
                // Draft dimensions include rounding performed by the normal render path.
                "scale": scale, "width": project.scene.width, "height": project.scene.height,
                "gpu_adapter": renderer.gpu_adapter_info(),
                "renderer_setup_ms": setup_ms, "first_ms": first_ms,
                "min_ms": times[0], "median_ms": times[times.len() / 2],
                "max_ms": times[times.len() - 1],
                "scope":"Wall-clock single-frame render time on this machine; no encode, no output."}),
            )
        }
        Command::PlatformPresets => Ok(json!({"presets": rve_project::recanvas::PLATFORM_PRESETS
            .iter()
            .map(|(name, width, height)| json!({"name":name,"width":width,"height":height}))
            .collect::<Vec<_>>(),
            "scope":"Canvas sizes only; platform safe areas are not modelled."})),
        Command::Recanvas {
            scene,
            preset,
            width,
            height,
            cover,
            output,
        } => {
            let (width, height) = match (preset, width, height) {
                (Some(name), _, _) => rve_project::recanvas::PLATFORM_PRESETS
                    .iter()
                    .find(|(preset, _, _)| *preset == name)
                    .map(|(_, width, height)| (*width, *height))
                    .ok_or("unknown preset; list them with `rve platform-presets`")?,
                (None, Some(width), Some(height)) => (width, height),
                _ => return Err("give --preset or both --width and --height".into()),
            };
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("re-canvased scene output must remain beside source assets".into());
            }
            let prepared = rve_project::recanvas::recanvas(&project.scene, width, height, cover)?;
            let bytes = serde_json::to_vec_pretty(&prepared)?;
            // Re-admit serialized scene and assets before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared {
                return Err("re-canvased scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "width":width, "height":height,
                "fit": if cover { "cover" } else { "contain" },
                "scope":"The original root is nested as one composition; its content is not re-laid out."}),
            )
        }
        Command::ExportSubtitleCues {
            scene,
            format,
            output,
        } => {
            use rve_project::subtitle_cues::{SubtitleFormat, export_subtitle_cues};
            let project = Project::open(&scene)?;
            let format = if format == "srt" {
                SubtitleFormat::Srt
            } else {
                SubtitleFormat::Vtt
            };
            let text = export_subtitle_cues(&project.scene, format)?;
            rve_project::atomic_write_new(&output, text.as_bytes())?;
            Ok(json!({"output":fs::canonicalize(output)?,
                "word_cues":project.scene.audio.as_ref().map(|audio| audio.word_cues.len()),
                "scope":"Root audio word cues with boundaries floored to milliseconds; no styling is exported."}))
        }
        Command::VersionSave { scene } => {
            let saved = rve_project::versions::save_version(
                &scene,
                rve_scene::ResourceLimits::default().max_scene_bytes,
            )?;
            Ok(json!({"version": saved}))
        }
        Command::VersionList { scene } => {
            Ok(json!({"versions": rve_project::versions::list_versions(&scene)?}))
        }
        Command::VersionRestore { scene, id, output } => {
            let limit = rve_scene::ResourceLimits::default().max_scene_bytes;
            let root = fs::canonicalize(
                scene
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new(".")),
            )?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != root {
                return Err("restored scene output must remain beside source assets".into());
            }
            let bytes = rve_project::versions::read_version(&scene, &id, limit)?;
            // The current scene may be the broken one, so only the saved version is admitted.
            let restored = rve_scene::parse_scene_bytes_with_limit(&bytes, limit)?;
            rve_project::validate_inputs(&restored, &root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":fs::canonicalize(output)?, "version": id}))
        }
        Command::ApplyKaraokeCues {
            scene,
            script,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("karaoke cue output must remain beside source assets".into());
            }
            let script_bytes = read_bounded_file(&script, 1024 * 1024)?;
            let document: Value = serde_json::from_slice(&script_bytes)?;
            // Keep version 1's strict schema while admitting the separate layout contract.
            let prepared = match document.get("version").and_then(Value::as_u64) {
                Some(2) => {
                    let script = serde_json::from_slice(&script_bytes)?;
                    rve_project::karaoke_cues::prepare_karaoke_cue_layout(&project, &script)?
                }
                _ => {
                    let script = serde_json::from_slice(&script_bytes)?;
                    rve_project::karaoke_cues::prepare_karaoke_cues(&project, &script)?
                }
            };
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Complete admission precedes exclusive publication; failed shaping
            // or serialized roundtrips never leave a partial output scene.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("karaoke cue scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":fs::canonicalize(output)?,"bindings":prepared.bindings,
                "scope":"Root authored sample-clock word cues; no speech inference or nested-clock remapping."}),
            )
        }
        Command::FitTextBox {
            scene,
            layer,
            composition,
            x,
            y,
            width,
            height,
            min_size,
            max_size,
            steps,
            horizontal_align,
            vertical_align,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("text box output must remain beside the source scene so asset paths keep their meaning".into());
            }
            let prepared = rve_project::text_box::prepare_aligned_static_text_box_for_owner(
                &project,
                composition.as_deref(),
                &layer,
                [x, y, width, height],
                min_size,
                max_size,
                steps,
                [horizontal_align.engine(), vertical_align.engine()],
            )?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Re-admit serialized source before exclusive publication; never overwrite a scene or receipt.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("fitted scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            let owner = match composition.as_deref() {
                Some(id) => prepared
                    .scene
                    .composition(id)
                    .ok_or("fitted composition missing")?,
                None => prepared.scene.visual(),
            };
            let mut result = json!({"output":fs::canonicalize(output)?,"layer":layer,"font_size":prepared.fit.font_size,
                "box":[x,y,width,height],"translation":owner.layers.iter().find(|l|l.id==layer).map(|l|[l.transform.x,l.transform.y]),
                "trials":prepared.fit.trials,"scope":"Static root shaped layout and glyph bitmap box, discrete font-size search; no optical readability or human acceptance guarantee"});
            // Keep default output stable while reporting explicit non-default placement.
            if !matches!(horizontal_align, TextBoxAlignment::Start)
                || !matches!(vertical_align, TextBoxAlignment::Start)
            {
                result["alignment"] = json!({"horizontal": horizontal_align.name(), "vertical": vertical_align.name()});
            }
            if let Some(composition) = composition {
                // A definition-local box is not a root-space bound through caller transforms.
                result["composition"] = json!(composition);
                result["scope"] = json!(
                    "Static composition-local shaped layout and glyph bitmap box; shared definition edit affects every instance. Caller transforms, clipping and optical readability require separate checks"
                );
            }
            Ok(result)
        }
        Command::FitImageBox {
            scene,
            layer,
            composition,
            x,
            y,
            width,
            height,
            horizontal_align,
            vertical_align,
            fit,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("image box output must remain beside source assets".into());
            }
            let prepared = rve_project::image_box::prepare_static_image_box_for_owner_with_fit(
                &project,
                composition.as_deref(),
                &layer,
                [x, y, width, height],
                [horizontal_align.engine(), vertical_align.engine()],
                fit.engine(),
            )?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Re-admit the serialized edit before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("fitted image scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":fs::canonicalize(output)?,"layer":layer,
                "composition":composition,"source_size":prepared.source_size,
                "source_blake3":prepared.source_blake3,"fitted_rectangle":prepared.fitted_rectangle,
                "fit":fit.name(),
                "scope":"Static owner-local PNG placement; overflowing source is clipped, shared definition edits affect all instances"}))
        }
        Command::FitSvgBox {
            scene,
            layer,
            composition,
            x,
            y,
            width,
            height,
            horizontal_align,
            vertical_align,
            fit,
            output,
        } => {
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("SVG box output must remain beside source assets".into());
            }
            let prepared = rve_project::image_box::prepare_static_svg_box_for_owner_with_fit(
                &project,
                composition.as_deref(),
                &layer,
                [x, y, width, height],
                [horizontal_align.engine(), vertical_align.engine()],
                fit.engine(),
            )?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Validate the exact scene and its current assets before exclusive publication.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("fitted SVG scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(json!({"output":fs::canonicalize(output)?, "layer":layer,
                "composition":composition, "source_viewport":prepared.source_viewport,
                "source_blake3":prepared.source_blake3, "fitted_rectangle":prepared.fitted_rectangle,
                "fit":fit.name(),
                "scope":"Static owner-local SVG placement; overflowing source is clipped, shared definitions affect all instances"}))
        }
        Command::FitTextBoxes {
            scene,
            edits,
            output,
        } => {
            let batch: rve_project::text_box::StaticTextBoxBatch =
                serde_json::from_slice(&read_bounded_file(&edits, 1024 * 1024)?)?;
            if batch.version != 1 {
                return Err("text box batch version must be 1".into());
            }
            let project = Project::open(&scene)?;
            project.check_output(&output)?;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            if fs::canonicalize(parent)? != project.root {
                return Err("text box output must remain beside the source scene so asset paths keep their meaning".into());
            }
            let prepared =
                rve_project::text_box::prepare_static_text_boxes(&project, &batch.edits)?;
            let bytes = serde_json::to_vec_pretty(&prepared.scene)?;
            // Publish only after every fit and the complete serialized scene pass admission.
            let restored = rve_scene::parse_scene_bytes(&bytes)?;
            if restored != prepared.scene {
                return Err("fitted scene changes during JSON readback".into());
            }
            rve_project::validate_inputs(&restored, &project.root)?;
            rve_project::atomic_write_new(&output, &bytes)?;
            let fits: Vec<_> = batch
                .edits
                .iter()
                .zip(&prepared.fits)
                .map(|(edit, fit)| {
                    json!({"composition":edit.composition,"layer":edit.layer_id,
                    "box":edit.rectangle,"font_size":fit.font_size,"trials":fit.trials})
                })
                .collect();
            Ok(json!({"output":fs::canonicalize(output)?,"fits":fits,
                "scope":"Static owner-local shaped layout and glyph bitmap boxes; animated caller placement requires separate envelope checks"}))
        }
        Command::AnalyzeChroma {
            scene,
            frame,
            threshold_chroma_codes,
            backend,
        } => {
            chroma_diagnostic::validate_threshold(threshold_chroma_codes)?;
            let project = Project::open(&scene)?;
            // Reject oversized or odd images before constructing a renderer.
            chroma_diagnostic::validate_dimensions(project.scene.width, project.scene.height)?;
            let cancel = Arc::new(AtomicBool::new(false));
            let signal_cancel = Arc::clone(&cancel);
            // Rendering itself is one non-preemptible call; the scan checks between row batches.
            ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                backend.engine()?,
            )?;
            // Inspect actual current renderer pixels, without reading or creating a preview cache.
            let image = renderer.render(&project.scene, frame)?;
            let mut result = chroma_diagnostic::analyze(&image, threshold_chroma_codes, || {
                cancel.load(Ordering::Acquire)
            })?;
            result["frame"] = json!(frame);
            result["backend"] = json!(backend.cache_tag());
            result["gpu_adapter"] = json!(renderer.gpu_adapter_info());
            Ok(result)
        }
        Command::PreviewSheet {
            scene,
            frames,
            range,
            count,
            review,
            quad_3d,
            onion,
            pose_trace,
            times,
            columns,
            output,
            backend,
        } => {
            let project = Project::open(&scene)?;
            if quad_3d {
                ensure_parent(&output)?;
                project.check_output(&output)?;
                let target_frame = frames.first().copied().unwrap_or(0);
                let grid = preview_sheet::render_quad_3d(
                    &project.scene,
                    &project.render_inputs,
                    target_frame,
                    backend.engine()?,
                )?;
                grid.save_png(&output)?;
                return Ok(CommandOutput::Json(json!({
                    "mode": "quad_3d",
                    "frame": target_frame,
                    "views": ["front", "right", "top", "iso"],
                    "width": grid.width,
                    "height": grid.height,
                    "output": output.display().to_string(),
                })));
            }
            if review {
                let (beats_path, cuts_path, phone_path) =
                    preview_sheet::review_output_paths(&output);
                for p in [&beats_path, &cuts_path, &phone_path] {
                    ensure_parent(p)?;
                    project.check_output(p)?;
                }
                let mut renderer = Renderer::new_with_inputs(
                    &project.scene,
                    project.render_inputs.clone(),
                    backend.engine()?,
                )?;
                let gpu_adapter = renderer.gpu_adapter_info().map(str::to_owned);
                let pack =
                    preview_sheet::render_review_pack(&project.scene, &mut renderer, &output)?;
                for p in [&pack.beats.path, &pack.cuts.path, &pack.phone.path] {
                    project.check_output(p)?;
                }
                pack.beats_image.save_png(&pack.beats.path)?;
                pack.cuts_image.save_png(&pack.cuts.path)?;
                pack.phone_image.save_png(&pack.phone.path)?;
                return Ok(CommandOutput::Json(json!({
                    "review": true,
                    "backend": backend.cache_tag(),
                    "gpu_adapter": gpu_adapter,
                    "beats": {
                        "output": fs::canonicalize(&pack.beats.path)?,
                        "frames": pack.beats.frames,
                        "columns": pack.beats.columns,
                        "rows": pack.beats.rows,
                        "cell_width": pack.beats.cell_width,
                        "cell_height": pack.beats.cell_height,
                        "width": pack.beats.width,
                        "height": pack.beats.height,
                    },
                    "cuts": {
                        "output": fs::canonicalize(&pack.cuts.path)?,
                        "frames": pack.cuts.frames,
                        "columns": pack.cuts.columns,
                        "rows": pack.cuts.rows,
                        "cell_width": pack.cuts.cell_width,
                        "cell_height": pack.cuts.cell_height,
                        "width": pack.cuts.width,
                        "height": pack.cuts.height,
                    },
                    "phone": {
                        "output": fs::canonicalize(&pack.phone.path)?,
                        "frames": pack.phone.frames,
                        "columns": pack.phone.columns,
                        "rows": pack.phone.rows,
                        "cell_width": pack.phone.cell_width,
                        "cell_height": pack.phone.cell_height,
                        "width": pack.phone.width,
                        "height": pack.phone.height,
                    },
                })));
            }
            let frames = match (&range, count) {
                (Some(range), Some(count)) => preview_sheet::spaced_frames(range, count)?,
                _ => frames,
            };
            // Check the count before resolving times or allocating a new frame list.
            if times.len() > preview_sheet::MAX_FRAMES {
                return Err("preview sheet requires 1 to 16 frames".into());
            }
            let frames = if times.is_empty() {
                frames
            } else {
                times
                    .iter()
                    .map(|time| {
                        time.frame(
                            project.scene.fps.numerator,
                            project.scene.fps.denominator,
                            project.scene.duration_frames,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            // Validate the complete request before creating or replacing output.
            if pose_trace && frames.len() != 2 {
                return Err("pose trace requires exactly two frames in display order".into());
            }
            let layout = if onion || pose_trace {
                // An onion skin is one frame in size; only the frame list itself needs checking.
                if frames.len() > preview_sheet::MAX_FRAMES
                    || frames
                        .iter()
                        .any(|frame| *frame >= project.scene.duration_frames)
                {
                    return Err("onion skin needs 1 to 16 frames inside the scene duration".into());
                }
                preview_sheet::layout(&project.scene, frames.get(..1).unwrap_or_default(), 1)?
            } else {
                preview_sheet::layout(&project.scene, &frames, columns)?
            };
            if backend.engine()? == Backend::Gpu {
                // A sheet samples only its selected frames, which may be non-contiguous.
                rve_render::preflight_text_paint_frames(
                    &project.scene,
                    &project.render_inputs,
                    Backend::Gpu,
                    frames.iter().copied(),
                )?;
            }
            ensure_parent(&output)?;
            project.check_output(&output)?;
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                backend.engine()?,
            )?;
            let gpu_adapter = renderer.gpu_adapter_info().map(str::to_owned);
            let sheet = if pose_trace {
                preview_sheet::pose_trace(
                    &project.scene,
                    &mut renderer,
                    [frames[0], frames[1]],
                    layout,
                )?
            } else if onion {
                preview_sheet::onion(&project.scene, &mut renderer, &frames, layout)?
            } else {
                preview_sheet::render(&project.scene, &mut renderer, &frames, layout)?
            };
            // Recheck project input aliases after potentially long rendering.
            project.check_output(&output)?;
            sheet.save_png(&output)?;
            let mut result = json!({"output":fs::canonicalize(output)?, "frames":frames,
                "columns":columns,"rows":layout.rows,"cell_width":project.scene.width,
                "cell_height":project.scene.height,"width":sheet.width,"height":sheet.height,"onion":onion,
                "backend":backend.cache_tag(),"gpu_adapter":gpu_adapter,"cache":"disabled"});
            if pose_trace {
                result["pose_trace"] =
                    json!({"red_frame":frames[0],"cyan_frame":frames[1],"matte":"white"});
            }
            if !times.is_empty() {
                result["times_seconds"] = json!(
                    times
                        .iter()
                        .map(|time| json!({
                            "numerator":time.numerator, "denominator":time.denominator
                        }))
                        .collect::<Vec<_>>()
                );
                result["time_selection_policy"] = json!("floor-to-containing-frame");
            }
            Ok(result)
        }
        Command::TransitionTimelinePreview {
            timeline,
            frame,
            output,
            backend,
        } => {
            let mut source = transition_job::TransitionJob::open(&timeline, backend.engine()?)?;
            let scene = source.output_scene();
            if frame >= scene.duration_frames {
                return Err("frame outside transition timeline".into());
            }
            ensure_parent(&output)?;
            source.check_output(&output)?;
            // Preview calls the same frame source as export, including independent source clocks.
            let image = rve_media::FrameSource::frame(&mut source, &scene, frame)?;
            image.save_png_new(&output)?;
            Ok(
                json!({"output":fs::canonicalize(output)?, "frame":frame, "width":image.width,
                "height":image.height, "backend":backend.cache_tag(), "transition":source.shader_name(),
                "transitions":source.transitions()}),
            )
        }
        Command::TransitionRender {
            video_codec,
            timeline,
            output,
            backend,
            speed,
            quantizer,
            threads,
        } => {
            let render_backend = backend.engine()?;
            let codec = hardware_encode::resolve_video_codec(video_codec)?;
            if !matches!(codec, VideoCodecChoice::H264Hw | VideoCodecChoice::Av1) {
                return Err("transition-render expects h264-hw or av1".into());
            }
            if codec != VideoCodecChoice::Av1 && (speed != 10 || threads != 2) {
                return Err(
                    "transition-render uses hardware H.264; remove AV1 speed and thread overrides"
                        .into(),
                );
            }
            let mut source = transition_job::TransitionJob::open(&timeline, render_backend)?;
            source.preflight_text(render_backend)?;
            ensure_parent(&output)?;
            source.check_output(&output)?;
            let scene = source.output_scene();
            let cancel = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&cancel);
            ctrlc::set_handler(move || signal.store(true, Ordering::Release))?;
            // Preserve exact PCM assertions in opt-in compatibility suites.
            #[cfg(feature="av1-export")]
            if codec == VideoCodecChoice::Av1 {
                let options=rve_media::ExportOptions{speed,quantizer,threads,..Default::default()};
                let pcm=source.mixed_audio(&cancel)?;
                let stats=if let Some(audio)=pcm.as_ref(){
                    rve_media::export_mp4_with_source_and_pcm(&scene,&mut source,audio,&output,&options,&Default::default(),&cancel,|_|{})?
                }else{
                    rve_media::export_mp4_with_source(&scene,&mut source,&output,&options,&cancel,|_|{})?
                };
                return Ok(CommandOutput::Json(json!({"output":fs::canonicalize(&output)?,"timeline":fs::canonicalize(timeline)?,
                  "transition":source.shader_name(),"backend":backend.cache_tag(),"transitions":source.transitions(),
                  "audio":pcm.as_ref().map(|p|json!({"codec":"pcm_s16le","sample_rate":p.sample_rate,"channels":p.channels,"samples":p.samples.len()/usize::from(p.channels)})),
                  "video_codec":"av1","stats":stats})));
            }
            let stats = hardware_encode::export_transition(
                &mut source,
                &scene,
                &output,
                quantizer,
                &cancel,
            )?;
            Ok(
                json!({"output":fs::canonicalize(&output)?,"timeline":fs::canonicalize(timeline)?,
                "transition":source.shader_name(),"backend":backend.cache_tag(),"transitions":source.transitions(),
                "audio":stats["audio"],"video_codec":"h264-hw","stats":stats}),
            )
        }
        Command::TransitionPreview {
            from_scene,
            from_frame,
            to_scene,
            to_frame,
            progress,
            shader,
            accent,
            output,
            backend,
        } => {
            // Reject invalid inputs before allocating renderers or creating an output directory.
            if !progress.is_finite() || !(0.0..=1.0).contains(&progress) {
                return Err("progress must be finite and between zero and one".into());
            }
            let colors = accent
                .as_deref()
                .map(rve_render::TransitionColors::from_hex)
                .transpose()?
                .unwrap_or_default();
            let render_backend = backend.engine()?;
            let from = Project::open(&from_scene)?;
            let to = Project::open(&to_scene)?;
            if from.scene.width != to.scene.width || from.scene.height != to.scene.height {
                return Err("transition scenes must have the same dimensions".into());
            }
            if from_frame >= from.scene.duration_frames || to_frame >= to.scene.duration_frames {
                return Err("transition frame is outside its scene duration".into());
            }
            if render_backend == Backend::Gpu {
                // Validate each source at its selected transition frame before output creation.
                for (project, frame) in [(&from, from_frame), (&to, to_frame)] {
                    rve_render::preflight_text_paint_frames(
                        &project.scene,
                        &project.render_inputs,
                        Backend::Gpu,
                        [frame],
                    )?;
                }
            }
            ensure_parent(&output)?;
            // Both source projects must approve the destination before any PNG is written.
            from.check_output(&output)?;
            to.check_output(&output)?;
            let mut first =
                Renderer::new_with_inputs(&from.scene, from.render_inputs.clone(), render_backend)?;
            let first_frame = first.render(&from.scene, from_frame)?;
            drop(first);
            let mut second =
                Renderer::new_with_inputs(&to.scene, to.render_inputs.clone(), render_backend)?;
            let second_frame = second.render(&to.scene, to_frame)?;
            let image = second.transition_with_colors(
                &first_frame,
                &second_frame,
                progress,
                shader.engine(),
                colors,
            )?;
            let gpu_adapter = second.gpu_adapter_info().map(str::to_owned);
            image.save_png(&output)?;
            Ok(
                json!({"output": fs::canonicalize(output)?, "transition":shader.engine().name(),
                "from_frame":from_frame, "to_frame":to_frame, "progress":progress,
                "width":image.width, "height":image.height, "backend":backend.cache_tag(),
                "gpu_adapter":gpu_adapter}),
            )
        }
        Command::Preview {
            scene,
            frame,
            time,
            output,
            no_cache,
            backend,
        } => {
            let render_backend = backend.engine()?;
            let project = Project::open(&scene)?;
            let frame = match (frame, time) {
                (Some(frame), None) => frame,
                (None, Some(time)) => time.frame(
                    project.scene.fps.numerator,
                    project.scene.fps.denominator,
                    project.scene.duration_frames,
                )?,
                _ => return Err("preview requires exactly one of --frame or --time".into()),
            };
            // Preflight only the requested frame, before creating preview output.
            if render_backend == Backend::Gpu {
                let end = frame.checked_add(1).ok_or("preview frame overflow")?;
                rve_render::preflight_text_paint_range(
                    &project.scene,
                    &project.render_inputs,
                    render_backend,
                    frame..end,
                )?;
            }
            ensure_parent(&output)?;
            project.check_output(&output)?;
            // Device identity prevents GPU rounding differences from sharing cached pixels.
            let mut renderer = Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                render_backend,
            )?;
            let gpu_adapter = renderer.gpu_adapter_info().map(str::to_owned);
            let cache = FrameCache::new(&project.root, 512 * 1024 * 1024)?;
            let identity = format!(
                "{}:{}:{}:{}:{}",
                backend.cache_tag(),
                rve_render::renderer_fingerprint(),
                std::env::consts::OS,
                std::env::consts::ARCH,
                gpu_adapter.as_deref().unwrap_or("none")
            );
            // Preparation validates every exposure sample before lookup, and survives a cache miss.
            let prepared = renderer.prepare_frame(&project.scene, frame)?;
            let key = cache.key_with_prepared(&project, &prepared, &identity)?;
            let cached = if no_cache {
                None
            } else {
                cache.load(&key, project.scene.width, project.scene.height)?
            };
            let hit = cached.is_some();
            let image = match cached {
                Some(image) => image,
                None => {
                    let image = renderer.render_prepared(&project.scene, &prepared)?;
                    if !no_cache {
                        cache.store(&key, &image)?;
                    }
                    image
                }
            };
            image.save_png(&output)?;
            let mut result = json!({"output":fs::canonicalize(output)?,"frame":frame,"width":image.width,"height":image.height,"cache_hit":hit,"cache_key":key,"backend":backend.cache_tag(),"gpu_adapter":gpu_adapter});
            if let Some(time) = time {
                result["time_seconds"] =
                    json!({"numerator":time.numerator,"denominator":time.denominator});
                result["time_selection_policy"] = json!("floor-to-containing-frame");
            }
            if render_backend == Backend::Gpu {
                // Report the actual renderer build mode, including dependency feature unification.
                result["gpu_profile"] = json!(renderer.gpu_profile_counters());
                result["native_3d_gpu_raster_mode"] =
                    json!(rve_render::native_3d_gpu_raster_mode());
            }
            if let Some(diagnostics) = renderer.last_render_diagnostics() {
                result["diagnostics"] = json!(diagnostics.to_counters());
            }
            Ok(result)
        }
        Command::Render {
            scene,
            output,
            range,
            quality,
            scale,
            temporal_samples,
            audio_output,
            sync_manifest,
            pcm16_exact,
            single_file_pcm,
            project_snapshot,
            snapshot_max_bytes,
            snapshot_managed_max_bytes,
            speed,
            quantizer,
            threads,
            tiles,
            render_workers,
            encode_workers,
            fragment_frames,
            no_frame_cache,
            cache_batch_size,
            pipeline,
            rf64_input_max_bytes,
            backend,
            video_codec,
        } => {
            let effective_codec = hardware_encode::resolve_video_codec(video_codec)?;
            // Never accept a request for lossless PCM and silently write AAC.
            if effective_codec != VideoCodecChoice::Av1
                && (single_file_pcm
                    || speed.is_some()
                    || threads.is_some()
                    || tiles.is_some()
                    || render_workers.is_some()
                    || encode_workers.is_some()
                    || fragment_frames != 30
                    || cache_batch_size > 1)
            {
                return Err("AV1-only settings cannot be applied to hardware export; remove --single-file-pcm, --speed, --threads, --tiles, --render-workers, --encode-workers, --fragment-frames and --cache-batch-size".into());
            }
            // Reject an inapplicable output policy before creating any destination directory.
            if effective_codec != VideoCodecChoice::Av1
                && (audio_output.is_some() || sync_manifest.is_some() || pcm16_exact)
            {
                return Err(
                    "external `--video-codec` handles audio muxing directly (or omits audio for gif) and does not accept --audio-output, --sync-manifest or --pcm16-exact"
                        .into(),
                );
            }
            if pcm16_exact && (audio_output.is_none() || sync_manifest.is_none()) {
                return Err("--pcm16-exact requires --audio-output and --sync-manifest".into());
            }
            if single_file_pcm && (audio_output.is_some() || sync_manifest.is_some()) {
                return Err(
                    "--single-file-pcm does not accept --audio-output or --sync-manifest".into(),
                );
            }
            if single_file_pcm && pcm16_exact {
                return Err("--single-file-pcm and --pcm16-exact are mutually exclusive".into());
            }
            if let Some(snapshot) = &project_snapshot {
                let mut outputs = vec![output.as_path()];
                outputs.extend(audio_output.as_deref());
                outputs.extend(sync_manifest.as_deref());
                // File/ancestor conflicts must fail before ensure_parent can create a directory.
                render_snapshot::preflight(snapshot, &outputs)?;
            }
            let (scale, temporal_samples, backend) =
                quality_settings(quality, scale, temporal_samples, backend);
            // H.264 uses a bitrate scale. Default to its highest target for unprofiled exports.
            let quantizer = quantizer.or_else(|| {
                (effective_codec == VideoCodecChoice::H264Hw && quality.is_none()).then_some(0)
            });
            let (speed, quantizer, threads, tiles, pipeline) =
                quality_encoder_settings(quality, speed, quantizer, threads, tiles, pipeline);
            // Keep ray transport busy while the bounded Rust AV1 worker consumes
            // the prior frame. Explicit --pipeline still wins for reproducible runs.
            let pipeline = pipeline
                || (matches!(backend, BackendChoice::Cinema)
                    && effective_codec == VideoCodecChoice::Av1
                    && std::env::var("RVE_CINEMA_PIPELINE").as_deref() != Ok("0"));
            let (render_workers, encode_workers) =
                quality_worker_settings(quality, render_workers, encode_workers);
            let render_backend = backend.engine()?;
            let cancel = Arc::new(AtomicBool::new(false));
            if rf64_input_max_bytes.is_some() {
                // RF64 admission can copy large files, so install cancellation before capture.
                let signal_cancel = Arc::clone(&cancel);
                ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            }
            let mut limits = rve_scene::ResourceLimits::default();
            let source = if let Some(max_bytes) = rf64_input_max_bytes {
                if max_bytes == 0 {
                    return Err("--rf64-input-max-bytes must be positive".into());
                }
                // One explicit cap bounds each audio file and the aggregate snapshot store.
                limits.max_audio_asset_bytes = max_bytes;
                limits.max_total_audio_asset_bytes = max_bytes;
                Project::open_with_rf64_input_cancellable(&scene, &limits, || {
                    cancel.load(Ordering::Acquire)
                })?
            } else {
                Project::open(&scene)?
            };
            let mut tuning = rve_media::ExportTuning::default()
                .with_tile_target(tiles)?
                .with_render_workers(render_workers)?
                .with_encode_workers(encode_workers)?;
            if let Some(interval) = &range {
                tuning = tuning.with_frame_range(interval.start, interval.end)?;
            }
            let interval = tuning.frame_range(source.scene.duration_frames)?;
            let project = draft_project(&source, scale)?;
            let project = quality_temporal_project(project, temporal_samples)?;
            // Check the effective scale and shutter configuration before creating export output.
            if render_backend == Backend::Gpu || scale != 1.0 || temporal_samples.is_some() {
                rve_render::preflight_text_paint_range(
                    &project.scene,
                    &project.render_inputs,
                    render_backend,
                    interval.clone(),
                )?;
            }
            if scale != 1.0 && (project.scene.width < 16 || project.scene.height < 16) {
                return Err(
                    "draft AV1 output requires both dimensions to be at least 16 pixels".into(),
                );
            }
            // Keep original and rendered scene identities so a captured project can replay the selection.
            let selection = (range.is_some() || scale != 1.0 || quality.is_some() || temporal_samples.is_some()).then(|| {
                let mut value = json!({
                    "source_frame_range": {"start": interval.start, "end_exclusive": interval.end},
                    "source_content_hash": source.content_hash, "render_content_hash": project.content_hash,
                    "scale": scale, "width": project.scene.width, "height": project.scene.height
                });
                // Existing range/scale JSON remains unchanged when no temporal profile is requested.
                if quality.is_some() || temporal_samples.is_some() {
                    value["quality_profile"] = json!(quality.map(QualityProfile::label));
                    value["temporal_samples"] = json!(temporal_samples);
                    value["effective_temporal"] = json!(project.scene.output.as_ref().and_then(|o| o.temporal.as_ref()));
                    value["backend"] = json!(backend.cache_tag());
                    if quality.is_some() {
                        value["effective_encoder"] = json!({
                            "speed": speed,
                            "quantizer": quantizer,
                            "threads": threads,
                            "tiles": tiles,
                            "pipeline": pipeline,
                            "render_workers": render_workers,
                            "encode_workers": encode_workers
                        });
                    }
                }
                value
            });
            ensure_parent(&output)?;
            project.check_output(&output)?;
            let audio = match (audio_output, sync_manifest) {
                (Some(wav), Some(manifest)) => {
                    ensure_parent(&wav)?;
                    ensure_parent(&manifest)?;
                    Some(rve_agent::bundle::BundleAudioPaths { wav, manifest })
                }
                (None, None) => None,
                _ => {
                    return Err(
                        "--audio-output and --sync-manifest must be supplied together".into(),
                    );
                }
            };
            if rf64_input_max_bytes.is_none() {
                let signal_cancel = Arc::clone(&cancel);
                // Signal handling only flips a flag; the Rust exporter owns safe cleanup/finalization.
                ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
            }
            let options = rve_media::ExportOptions {
                speed,
                quantizer,
                threads,
                fragment_frames,
            };
            let mut last_report = 0;
            let snapshot = if let Some(path) = project_snapshot {
                ensure_parent(&path)?;
                let mut outputs = vec![output.as_path()];
                if let Some(paths) = &audio {
                    outputs.extend([paths.wav.as_path(), paths.manifest.as_path()]);
                }
                let receipt = render_snapshot::publish(
                    &source,
                    &render_snapshot::SnapshotOptions {
                        output: path,
                        max_bytes: snapshot_max_bytes
                            .ok_or("project snapshot requires a byte budget")?,
                        managed_max_bytes: snapshot_managed_max_bytes,
                    },
                    &outputs,
                    &limits,
                    &cancel,
                )?;
                // Keep the capture receipt visible even when encoding later fails or is cancelled.
                eprintln!("{}", json!({"project_snapshot": &receipt}));
                Some(receipt)
            } else {
                None
            };
            if effective_codec != VideoCodecChoice::Av1 {
                let hw = hardware_encode::export_hardware_mp4(
                    &project,
                    &output,
                    interval.clone(),
                    render_backend,
                    effective_codec,
                    quantizer,
                    !no_frame_cache,
                    &cancel,
                    |frames, total| {
                        if frames >= last_report + 30 || frames == total {
                            eprintln!("{}", json!({"progress":{"frames":frames,"total":total}}));
                            last_report = frames;
                        }
                    },
                )?;
                let mut response = json!({
                    "output": fs::canonicalize(&output)?,
                    "video_codec": hw.video_codec,
                    "hardware_encoder": hw.hardware_encoder,
                    "frames_encoded": hw.frames_encoded,
                    "bytes_written": hw.bytes_written,
                    "elapsed_seconds": hw.elapsed_seconds,
                    "render_seconds": hw.render_seconds,
                    "writer_profile": hw.writer_profile,
                    "cache_hits": hw.cache_hits,
                    "cache_misses": hw.cache_misses,
                    "video_execution": "pipelined",
                    "backend": hw.backend,
                    "gpu_adapter": hw.gpu_adapter,
                });
                // Timing data belongs to this run, never to the content identity.
                if !hw.gpu_profile.is_empty() {
                    response["gpu_profile"] = json!(hw.gpu_profile);
                }
                if let Some(audio_summary) = hw.audio_summary {
                    response["audio"] = audio_summary;
                }
                if let Some(selection) = selection {
                    response["selection"] = selection;
                }
                if let Some(snapshot) = &snapshot {
                    response["project_snapshot"] = snapshot.clone();
                }
                return Ok(CommandOutput::Json(response));
            }
            if single_file_pcm {
                let stats = rve_agent::bundle::export_single_file_pcm(
                    &project,
                    &output,
                    render_backend,
                    &options,
                    &tuning,
                    pipeline,
                    &cancel,
                    |progress| {
                        if progress.frames_encoded >= last_report + 30
                            || progress.frames_encoded == progress.total_frames
                        {
                            eprintln!(
                                "{}",
                                json!({"progress":{"frames":progress.frames_encoded,"total":progress.total_frames}})
                            );
                            last_report = progress.frames_encoded;
                        }
                    },
                )?;
                let mut response = json!({"output":fs::canonicalize(output)?,"stats":stats.video,
                    "audio":{"codec":"pcm_s16le","sample_rate":stats.sample_rate,"channels":stats.channels,"sample_frames":stats.audio_samples},
                    "single_file_pcm":true,"backend":stats.backend,"gpu_adapter":stats.gpu_adapter});
                if let Some(selection) = selection {
                    response["selection"] = selection;
                }
                if let Some(snapshot) = &snapshot {
                    response["project_snapshot"] = snapshot.clone();
                }
                if pipeline {
                    response["video_execution"] = json!("pipelined");
                }
                if tiles != 0 {
                    response["encoder_tuning"] = json!({"requested_tiles": tiles});
                }
                if render_backend == Backend::Gpu {
                    response["native_3d_gpu_raster_mode"] =
                        json!(rve_render::native_3d_gpu_raster_mode());
                }
                return Ok(CommandOutput::Json(response));
            }
            let bundle = rve_agent::bundle::export_bundle_cli_with_encoder_tuning(
                &project,
                &output,
                audio.as_ref(),
                render_backend,
                &options,
                &tuning,
                !no_frame_cache,
                pipeline,
                usize::from(cache_batch_size),
                if pcm16_exact {
                    rve_audio::Pcm16Quantization::ExactCodes
                } else {
                    rve_audio::Pcm16Quantization::Legacy
                },
                &cancel,
                |progress| {
                    if progress.frames_encoded >= last_report + 30
                        || progress.frames_encoded == progress.total_frames
                    {
                        eprintln!(
                            "{}",
                            json!({"progress":{"frames":progress.frames_encoded,"total":progress.total_frames}})
                        );
                        last_report = progress.frames_encoded;
                    }
                },
            )?;
            let mut response = json!({"output":fs::canonicalize(output)?,"stats":bundle.video,"audio_stats":bundle.audio,
                "audio_output":audio.as_ref().map(|paths|&paths.wav),"sync_manifest":audio.as_ref().map(|paths|&paths.manifest),
                "backend":bundle.backend,"gpu_adapter":bundle.gpu_adapter});
            if let Some(selection) = selection {
                response["selection"] = selection;
            }
            if let Some(snapshot) = &snapshot {
                response["project_snapshot"] = snapshot.clone();
            }
            if render_backend == Backend::Gpu {
                // The configured path is reported even if this particular scene has no 3D layers.
                response["native_3d_gpu_raster_mode"] =
                    json!(rve_render::native_3d_gpu_raster_mode());
            }
            if pcm16_exact {
                // Report the opt-in mapping in both the result and the sync manifest.
                response["pcm16_quantization"] = json!("exact-codes-v1");
            }
            if tiles != 0 {
                response["encoder_tuning"] = json!({"requested_tiles": tiles});
            }
            // Keep the legacy default JSON unchanged; expose disabled caching explicitly when selected.
            if no_frame_cache {
                response["frame_cache"] = json!("disabled");
            }
            if cache_batch_size > 1 {
                response["cache_batch_size"] = json!(cache_batch_size);
            }
            if pipeline {
                // Overlapping stage wall times are not additive.
                response["video_execution"] = json!("pipelined");
            }
            Ok(response)
        }
        Command::Lint {
            scene,
            deny_warnings,
        } => {
            let project = Project::open(&scene)?;
            let value: Value = serde_json::from_slice(&fs::read(&scene)?)?;
            let mut diagnostics = Vec::new();
            let duration = value["duration_frames"].as_u64().unwrap_or(0);
            let width = value["width"].as_f64().unwrap_or(0.0);
            let height = value["height"].as_f64().unwrap_or(0.0);
            if duration == 0 {
                diagnostics.push(json!({"severity":"error","code":"empty-duration","message":"scene has no frames"}));
            }
            let layers = value["layers"].as_array().cloned().unwrap_or_default();
            if layers.is_empty() {
                diagnostics.push(json!({"severity":"warning","code":"no-layers","message":"scene has no layers"}));
            }
            for layer in &layers {
                let id = layer["id"].as_str().unwrap_or("<unknown>");
                let start = layer["start_frame"].as_u64().unwrap_or(0);
                let end = layer["end_frame"].as_u64().unwrap_or(duration);
                if start >= end {
                    diagnostics.push(json!({"severity":"error","code":"empty-layer","layer":id,"message":"layer has no visible frame range"}));
                }
                if end > duration {
                    diagnostics.push(json!({"severity":"warning","code":"layer-past-end","layer":id,"message":"layer ends after the scene"}));
                }
                let content = &layer["content"];
                if content["type"] == "text"
                    && content["text"].as_str().unwrap_or("").trim().is_empty()
                {
                    diagnostics.push(json!({"severity":"warning","code":"empty-text","layer":id,"message":"text layer is empty"}));
                }
                let transform = &layer["transform"];
                let x = transform["x"].as_f64().unwrap_or(0.0);
                let y = transform["y"].as_f64().unwrap_or(0.0);
                let cw = content["width"].as_f64().unwrap_or(0.0);
                let ch = content["height"].as_f64().unwrap_or(0.0);
                if cw > 0.0
                    && ch > 0.0
                    && (x >= width || y >= height || x + cw <= 0.0 || y + ch <= 0.0)
                {
                    diagnostics.push(json!({"severity":"warning","code":"offscreen-layer","layer":id,"message":"layer is entirely outside the canvas"}));
                }
            }
            let errors = diagnostics
                .iter()
                .filter(|item| item["severity"] == "error")
                .count();
            let warnings = diagnostics
                .iter()
                .filter(|item| item["severity"] == "warning")
                .count();
            if deny_warnings && warnings > 0 {
                return Err(format!("scene lint found {warnings} warning(s)").into());
            }
            Ok(
                json!({"scene":scene,"schema_version":project.scene.schema_version,
                "valid":true,"errors":errors,"warnings":warnings,"diagnostics":diagnostics}),
            )
        }
        Command::HyperframesInspect { input } => {
            // Reuse the bounded regular-file reader; parsing never opens referenced paths.
            let bytes = read_bounded_file(&input, 1024 * 1024)?;
            let source = std::str::from_utf8(&bytes)?;
            let report = rve_project::hyperframes::inspect_html(source)?;
            Ok(serde_json::to_value(report)?)
        }
        Command::HyperframesTimeline {
            input,
            fps_numerator,
            fps_denominator,
        } => {
            // This is a timing projection, not a CSS/GSAP evaluator or a scene importer.
            let bytes = read_bounded_file(&input, 1024 * 1024)?;
            let report = rve_project::hyperframes::inspect_html(std::str::from_utf8(&bytes)?)?;
            let intervals =
                rve_project::hyperframes::frame_intervals(&report, fps_numerator, fps_denominator)?;
            Ok(
                json!({"schema":"rve.hyperframes.timeline-inspection.v1", "fps":{"numerator":fps_numerator,"denominator":fps_denominator},
                "intervals":intervals,"diagnostics":report.diagnostics,"diagnostics_omitted":report.diagnostics_omitted,
                "limitations":report.limitations}),
            )
        }
        Command::HyperframesVideoProbe { root, asset } => {
            let metadata = rve_project::hyperframes_video::probe(&root, &asset)?;
            Ok(
                json!({"schema":"rve.hyperframes.video-probe.v1","asset":asset,"metadata":metadata,
                "scope":"container_metadata_and_first_frame","note":"A successful probe does not prove all frames decode or guarantee full clip provider acceptance"}),
            )
        }
        Command::HyperframesImport {
            input,
            output,
            fps_numerator,
            fps_denominator,
            dry_run,
            record_source,
            font_path,
            font_family,
        } => {
            let bytes = read_bounded_file(&input, 1024 * 1024)?;
            let source = std::str::from_utf8(&bytes)?;
            let source_parent = input
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."));
            let source_root = fs::canonicalize(source_parent)?;
            let font = match (font_path, font_family) {
                (Some(path), Some(family)) => {
                    Some(rve_project::hyperframes_import::HyperframesFont { path, family })
                }
                (None, None) => None,
                _ => return Err("font-path and font-family must be supplied together".into()),
            };
            let imported = rve_project::hyperframes_import::import_html_with_options(
                source,
                fps_numerator,
                fps_denominator,
                &source_root,
                font.as_ref(),
            )?;
            let scene = imported.scene;
            if !scene.assets.is_empty()
                || !scene.fonts.is_empty()
                || scene.audio.is_some()
                || record_source
            {
                let output_parent = output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new("."));
                let output_root = fs::canonicalize(output_parent)?;
                // Imported asset paths stay relative to the HTML directory and cannot follow escaping links.
                if source_root != output_root {
                    return Err(
                        "import output must share the HTML directory when assets are referenced"
                            .into(),
                    );
                }
                for asset in &scene.assets {
                    let resolved =
                        rve_project::safe_asset(&source_root, std::path::Path::new(&asset.path))?;
                    if !resolved.is_file() {
                        return Err(format!("asset {} is not a regular file", asset.path).into());
                    }
                }
                for font in &scene.fonts {
                    let resolved =
                        rve_project::safe_asset(&source_root, std::path::Path::new(&font.path))?;
                    if !resolved.is_file() {
                        return Err(format!("font {} is not a regular file", font.path).into());
                    }
                }
                rve_project::validate_hyperframes_import_inputs(
                    &scene,
                    &source_root,
                    &imported.video_hashes,
                    &imported.audio_hashes,
                )?;
                rve_project::validate_hyperframes_font_inputs(
                    &scene,
                    &source_root,
                    &imported.font_hashes,
                )?;
            }
            let note = "CSS, scripts and media outside the supported subset are rejected; symbolic timing uses exact estimates that may differ from JavaScript at frame boundaries";
            if dry_run {
                // Preserve the proposed document for inspection without modifying the destination.
                Ok(
                    json!({"dry_run":true,"proposed_output":output,"scope":"html_gsap_subset","scene":scene,"note":note}),
                )
            } else {
                let document = serde_json::to_vec_pretty(&scene)?;
                let source_name = if record_source {
                    Some(
                        input
                            .file_name()
                            .and_then(|name| name.to_str())
                            .ok_or("source filename must be UTF-8")?,
                    )
                } else {
                    None
                };
                // Publish exclusively so an existing project or input cannot be overwritten.
                rve_project::atomic_write_new(&output, &document)?;
                let sidecar = if let Some(source_name) = source_name {
                    let font_record =
                        font.as_ref()
                            .map(|value| rve_project::import_source::ImportFont {
                                path: value.path.clone(),
                                family: value.family.clone(),
                            });
                    let kind = rve_project::import_source::ImportKind::Hyperframes {
                        fps_numerator,
                        fps_denominator,
                        font: font_record,
                    };
                    Some(rve_project::import_source::write_new_checked(&output, source_name, kind,
                        blake3::hash(&document).to_hex().as_str(), blake3::hash(&bytes).to_hex().as_str())
                        .map_err(|error| format!("scene was created but source record could not be published: {error}"))?)
                } else {
                    None
                };
                Ok(
                    json!({"output":output,"schema_version":scene.schema_version,"layers":scene.layers.len(),
                    "scope":"html_gsap_subset","note":note,"source_record":sidecar}),
                )
            }
        }
        Command::InspectFrame { scene, frame, time } => {
            let project = Project::open(&scene)?;
            // Share the same exact rational conversion and end boundary as preview.
            let frame = match (frame, time) {
                (Some(frame), None) => frame,
                (None, Some(time)) => time.frame(
                    project.scene.fps.numerator,
                    project.scene.fps.denominator,
                    project.scene.duration_frames,
                )?,
                _ => return Err("inspect-frame requires exactly one of --frame or --time".into()),
            };
            let mut report = inspect_frame::inspect(&project.scene, frame)?;
            if let Some(time) = time {
                report["requested_time_seconds"] =
                    json!({"numerator": time.numerator, "denominator": time.denominator});
            }
            Ok(report)
        }
        Command::Inspect { scene } => {
            let project = Project::open(&scene)?;
            let duration = project
                .scene
                .fps
                .frame_timestamp(project.scene.duration_frames)?;
            Ok(
                json!({"name":project.scene.name,"schema_version":project.scene.schema_version,"width":project.scene.width,"height":project.scene.height,
                "fps":project.scene.fps,"duration_frames":project.scene.duration_frames,"duration_seconds_approximate":duration.as_seconds_f64(),
                "layers":project.scene.layers.len(),"composition_definitions":project.scene.compositions.len(),
                "root_camera":project.scene.camera,
                "camera_definitions":project.scene.compositions.iter().filter(|definition|definition.camera.is_some()).count(),
                "depth_layers":project.scene.layers.iter().chain(project.scene.compositions.iter().flat_map(|definition|definition.layers.iter())).filter(|layer|layer.depth.is_some()).count(),
                // These are declared feature counts, independent of visibility or expanded instances.
                "text_motion_layers":project.scene.layers.iter().chain(project.scene.compositions.iter().flat_map(|definition|definition.layers.iter())).filter(|layer|layer.text_motion.is_some()).count(),
                "karaoke_layers":project.scene.layers.iter().chain(project.scene.compositions.iter().flat_map(|definition|definition.layers.iter())).filter(|layer|layer.karaoke.is_some()).count(),
                "root_rig":project.scene.rig.as_ref().map(|rig|json!({"bones":rig.bones.len(),"poses":rig.poses.len(),"expressions":rig.expressions.len()})),
                "rig_definitions":project.scene.compositions.iter().filter(|definition|definition.rig.is_some()).count(),
                "declared_bones":project.scene.rig.iter().chain(project.scene.compositions.iter().filter_map(|definition|definition.rig.as_ref())).map(|rig|rig.bones.len()).sum::<usize>(),
                "rig_attachment_layers":project.scene.layers.iter().chain(project.scene.compositions.iter().flat_map(|definition|definition.layers.iter())).filter(|layer|layer.rig_attachment.is_some()).count(),
                "rig_playback_layers":project.scene.layers.iter().chain(project.scene.compositions.iter().flat_map(|definition|definition.layers.iter())).filter(|layer|layer.rig_playback.is_some()).count(),
                "declared_visual_layers":project.scene.layers.len()+project.scene.compositions.iter().map(|definition|definition.layers.len()).sum::<usize>(),
                "font_hashes":project.asset_hashes,"asset_hashes":project.media_asset_hashes,"audio_asset_hashes":project.audio_asset_hashes,"audio_snapshot_disk_bytes":project.audio_inputs.disk_bytes(),"content_hash":project.content_hash,
                "renderer":"cpu-linear-reference","gpu_feature_enabled":cfg!(feature="gpu"),"video":"AV1 8-bit 4:2:0 Rec.709 fragmented MP4; no audio",
                "audio":project.scene.audio,"limitations":["GPU backend supports Metal only","2D rigs use forward kinematics and authored pose/expression palettes; 2D rig skinning, IK and automatic lip sync are unsupported","native 3D supports bounded linear-blend skinning; Scene23 opaque PNG textures are experimental and use bilinear filtering without mipmaps","2D composition cameras use fixed-axis billboards; pitch/yaw/tilted planes are unsupported; native 3D has a separate camera","nested compositions are visual and share assets/FPS; Scene19 supports explicit font scopes; audio is root-only","text motion uses whole shaped clusters; karaoke uses explicit root-audio cue byte bindings with step or atomic cluster sweep","audio is synchronized separate WAV; MP4 remains silent","presets currently provide palettes","Scene24 video_clip content is composited on the CPU only when built with the optional clip-decode feature; GPU, audio, seek/VFR and color-management clip paths remain unsupported","each rav1e context has i32::MAX frame limit"]}),
            )
        }
        Command::Migrate {
            scene,
            output,
            target_version,
        } => {
            // Reject paths JSON cannot represent before the migration publishes its output.
            let (_, output_json) = migration_output_identity(&output)?;
            let migrated = rve_project::migrate_project(&scene, &output, target_version)?;
            Ok(
                json!({"output":output_json,"schema_version":migrated.scene.schema_version,"content_hash":migrated.content_hash}),
            )
        }
        Command::MigrateManaged {
            scene,
            output,
            expected_hash,
            target_version,
        } => migrate_managed(&scene, &output, &expected_hash, target_version),
        Command::Schema { version, output } => {
            let schema = rve_scene::schema_json_for_version(version)?;
            if let Some(output) = output {
                ensure_parent(&output)?;
                rve_project::atomic_write(&output, &serde_json::to_vec_pretty(&schema)?)?;
                Ok(json!({"schema":fs::canonicalize(output)?}))
            } else {
                Ok(schema)
            }
        }
    };
    result.map(CommandOutput::Json)
}
