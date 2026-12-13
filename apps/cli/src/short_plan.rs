//! Validate an authored short-form shot plan and publish native timeline or SRT.
use clap::Subcommand;
use rve_project::Project;
use rve_scene::FrameRate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    error::Error,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub enum Command {
    /// Check cast, shot ranges, dialogue timing and source scene compatibility.
    /// Effect: reports only.
    Inspect {
        /// Input file path.
        input: PathBuf,
    },
    /// Write a version-4 hard-cut timeline beside the plan.
    /// Effect: writes a new output.
    Timeline {
        /// Input file path.
        input: PathBuf,
        /// New output file path.
        #[arg(long)]
        output: PathBuf,
    },
    /// Export the selected shot order as a UTF-8 Fountain screenplay.
    /// Effect: writes a new output.
    Fountain {
        /// Input file path.
        input: PathBuf,
        /// New output file path.
        #[arg(long)]
        output: PathBuf,
    },
    /// Write a timed SRT sidecar beside the plan.
    /// Effect: writes a new output.
    Subtitles {
        /// Input file path.
        input: PathBuf,
        /// New output file path.
        #[arg(long)]
        output: PathBuf,
        /// Include each speaker's name at the start of their caption.
        #[arg(long)]
        speaker_names: bool,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u32,
    title: String,
    cast: Vec<Character>,
    shots: Vec<Shot>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Character {
    id: String,
    name: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    id: String,
    scene: String,
    start_frame: u64,
    duration_frames: u64,
    action: String,
    dialogue: Vec<Dialogue>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Dialogue {
    speaker: String,
    text: String,
    start_frame: u64,
    end_frame: u64,
}

struct Checked {
    plan: Plan,
    fps: FrameRate,
    width: u32,
    height: u32,
    duration: u64,
    warnings: Vec<String>,
}

fn nonempty(value: &str, field: &str, limit: usize) -> Result<(), Box<dyn Error>> {
    if value.trim().is_empty() || value.len() > limit || value.chars().any(|c| c.is_control()) {
        return Err(format!("{field} must be nonempty and contain no control characters").into());
    }
    Ok(())
}
fn parent(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    Ok(path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?)
}
fn checked(path: &Path) -> Result<Checked, Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(path, 1024 * 1024)?;
    let plan: Plan = serde_json::from_slice(&bytes)?;
    checked_plan(plan, &parent(path)?, true)
}

fn checked_plan(
    plan: Plan,
    root: &Path,
    check_destination: bool,
) -> Result<Checked, Box<dyn Error>> {
    let shot_limit = if check_destination { 64 } else { 1024 };
    if plan.version != 1
        || plan.shots.is_empty()
        || plan.shots.len() > shot_limit
        || plan.cast.len() > 128
    {
        return Err(format!(
            "plan requires version 1, 1..={shot_limit} shots and at most 128 cast members"
        )
        .into());
    }
    nonempty(&plan.title, "title", 1024)?;
    let mut names = BTreeSet::new();
    for character in &plan.cast {
        nonempty(&character.id, "character id", 128)?;
        nonempty(&character.name, "character name", 128)?;
        if !names.insert(character.id.as_str()) {
            return Err("character ids must be unique".into());
        }
    }
    let mut ids = BTreeSet::new();
    let mut visual = None;
    let mut audio = None;
    let mut duration = 0_u64;
    let mut warnings = Vec::new();
    let mut cue_count = 0usize;
    for shot in &plan.shots {
        nonempty(&shot.id, "shot id", 128)?;
        nonempty(&shot.action, "shot action", 2048)?;
        if !ids.insert(shot.id.as_str()) {
            return Err("shot ids must be unique".into());
        }
        if !rve_scene::safe_relative_path(&shot.scene) || shot.duration_frames == 0 {
            return Err(
                format!("shot {} has an unsafe scene path or zero duration", shot.id).into(),
            );
        }
        let scene = Project::open(&root.join(&shot.scene))?;
        let source_end = shot
            .start_frame
            .checked_add(shot.duration_frames)
            .ok_or("shot range overflow")?;
        if source_end > scene.scene.duration_frames {
            return Err(format!("shot {} exceeds source scene", shot.id).into());
        }
        let dimensions = (scene.scene.width, scene.scene.height, scene.scene.fps);
        if check_destination && visual.is_some_and(|previous| previous != dimensions) {
            return Err("all shot scenes must have identical dimensions and frame rates".into());
        }
        visual = Some(dimensions);
        if let Some(a) = &scene.scene.audio {
            let format = (a.sample_rate, a.channels);
            if check_destination && audio.is_some_and(|previous| previous != format) {
                return Err("shot audio timelines must share sample rate and channel count".into());
            }
            audio = Some(format);
            // The timeline mixer requires matching integer sample spans at both clocks.
            let destination_end = duration
                .checked_add(shot.duration_frames)
                .ok_or("duration overflow")?;
            let source_samples = scene
                .scene
                .fps
                .frame_ticks_floor(source_end, a.sample_rate)?
                - scene
                    .scene
                    .fps
                    .frame_ticks_floor(shot.start_frame, a.sample_rate)?;
            let output_samples = scene
                .scene
                .fps
                .frame_ticks_floor(destination_end, a.sample_rate)?
                - scene.scene.fps.frame_ticks_floor(duration, a.sample_rate)?;
            if check_destination && source_samples != output_samples {
                return Err(format!(
                    "shot {} has an incompatible fractional audio frame phase",
                    shot.id
                )
                .into());
            }
        }
        // Cue times are relative to the selected source range, independent of its in-point.
        let mut previous = 0;
        for cue in &shot.dialogue {
            cue_count += 1;
            if cue_count > 4096 {
                return Err("plan exceeds 4096 dialogue cues".into());
            }
            if !names.contains(cue.speaker.as_str()) {
                return Err(
                    format!("shot {} names unknown speaker {}", shot.id, cue.speaker).into(),
                );
            }
            // Retain explicit subtitle line breaks while rejecting empty SRT blocks.
            if cue.text.len() > 1024
                || cue.text.lines().count() > 2
                || cue.text.lines().any(|line| line.trim().is_empty())
                || cue.text.trim().is_empty()
                || cue.text.ends_with('\n')
                || cue.text.chars().any(|c| c.is_control() && c != '\n')
            {
                return Err("dialogue text must contain one or two nonempty subtitle lines".into());
            }
            if cue.start_frame < previous
                || cue.start_frame >= cue.end_frame
                || cue.end_frame > shot.duration_frames
            {
                return Err(format!(
                    "shot {} has overlapping, reversed or out-of-range dialogue",
                    shot.id
                )
                .into());
            }
            previous = cue.end_frame;
        }
        if shot.dialogue.is_empty() {
            warnings.push(format!("shot {} has no authored dialogue", shot.id));
        }
        duration = duration
            .checked_add(shot.duration_frames)
            .ok_or("duration overflow")?;
    }
    let (width, height, fps) = visual.ok_or("no scenes")?;
    Ok(Checked {
        plan,
        fps,
        width,
        height,
        duration,
        warnings,
    })
}

// Reuse the validated destination clock and shot order for editorial reports.
pub(super) fn checked_sequence(path: &Path) -> Result<(Value, FrameRate), Box<dyn Error>> {
    let checked = checked(path)?;
    Ok((serde_json::to_value(checked.plan)?, checked.fps))
}

// Validate the document and return this exact parsed snapshot for branching.
pub(super) fn checked_document(path: &Path) -> Result<Value, Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(path, 1024 * 1024)?;
    let plan: Plan = serde_json::from_slice(&bytes)?;
    Ok(serde_json::to_value(
        checked_plan(plan, &parent(path)?, false)?.plan,
    )?)
}

// Validate selected shot order before publishing a branch.
pub(super) fn validate_document(
    document: &Value,
    source_path: &Path,
) -> Result<(), Box<dyn Error>> {
    let plan: Plan = serde_json::from_value(document.clone())?;
    checked_plan(plan, &parent(source_path)?, true)?;
    Ok(())
}

fn fountain_text(text: &str) -> Result<String, Box<dyn Error>> {
    // Inline notes can hide authored text across lines in Fountain readers.
    if text.contains("[[") {
        return Err("Fountain export cannot represent a literal opening note delimiter".into());
    }
    Ok(text
        .replace('\\', "\\\\")
        .replace('*', "\\*")
        .replace('_', "\\_"))
}

fn screenplay(plan: &Plan) -> Result<String, Box<dyn Error>> {
    use std::fmt::Write;
    let mut out = format!("Title: {}\n", fountain_text(&plan.title)?);
    for (index, shot) in plan.shots.iter().enumerate() {
        // A shot plan need not specify an interior, exterior or time of day.
        writeln!(
            out,
            "\n.SHOT {}\n\n!{}",
            index + 1,
            fountain_text(&shot.action)?
        )?;
        for cue in &shot.dialogue {
            let speaker = plan
                .cast
                .iter()
                .find(|member| member.id == cue.speaker)
                .ok_or("unknown speaker")?;
            if speaker.name.contains(['^', '(', ')']) {
                return Err(format!(
                    "speaker {} contains reserved Fountain character-cue syntax",
                    speaker.id
                )
                .into());
            }
            if cue
                .text
                .lines()
                .any(|line| line.trim().starts_with('(') && line.trim().ends_with(')'))
            {
                return Err(format!(
                    "shot {} contains spoken text that Fountain reads as a parenthetical",
                    shot.id
                )
                .into());
            }
            writeln!(
                out,
                "\n@{}\n{}",
                fountain_text(&speaker.name)?,
                fountain_text(&cue.text)?
            )?;
        }
    }
    Ok(out)
}

pub fn run(command: Command) -> Result<Value, Box<dyn Error>> {
    let input = match &command {
        Command::Inspect { input }
        | Command::Fountain { input, .. }
        | Command::Timeline { input, .. }
        | Command::Subtitles { input, .. } => input,
    };
    let input = input.clone();
    let c = checked(&input)?;
    match command {
        Command::Inspect { .. } => Ok(json!({
            "version": 1, "title": c.plan.title,
            "fps": c.fps, "width": c.width, "height": c.height,
            "duration_frames": c.duration, "shot_count": c.plan.shots.len(),
            "dialogue_count": c.plan.shots.iter().map(|s|s.dialogue.len()).sum::<usize>(),
            "warnings": c.warnings,
            "scope": "Authored shot plan and source scene checks; dialogue is not synthesized or checked against recorded audio."
        })),
        Command::Fountain { output, .. } => {
            let script = screenplay(&c.plan)?;
            rve_project::atomic_write_new(&output, script.as_bytes())?;
            Ok(json!({"output":output,"shots":c.plan.shots.len(),"format":"fountain"}))
        }
        Command::Timeline { output, .. } => {
            if parent(&input)? != parent(&output)? {
                return Err("timeline output must be beside the plan".into());
            }
            let scenes: Vec<Value> = c.plan.shots.iter().map(|shot|
                json!({"scene":shot.scene,"start_frame":shot.start_frame,"duration_frames":shot.duration_frames})
            ).collect();
            let bytes = serde_json::to_vec_pretty(&json!({"version":4,"scenes":scenes}))?;
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"output":output,"duration_frames":c.duration,"shot_count":c.plan.shots.len(),
                "scope":"Native scene timeline. Authored dialogue text is exported separately using short-plan subtitles."}),
            )
        }
        Command::Subtitles {
            output,
            speaker_names,
            ..
        } => {
            if parent(&input)? != parent(&output)? {
                return Err("subtitle output must be beside the plan".into());
            }
            let mut out = String::new();
            let mut global_start = 0_u64;
            let mut count = 0_u32;
            let mut last_end_ms = 0_u128;
            for shot in &c.plan.shots {
                for cue in &shot.dialogue {
                    let begin = global_start
                        .checked_add(cue.start_frame)
                        .ok_or("cue offset overflow")?;
                    let end = global_start
                        .checked_add(cue.end_frame)
                        .ok_or("cue offset overflow")?;
                    let ms = |frame: u64| {
                        u128::from(frame) * u128::from(c.fps.denominator) * 1000
                            / u128::from(c.fps.numerator)
                    };
                    let a = ms(begin);
                    let b = ms(end);
                    if b > u128::from(u64::MAX) {
                        return Err("cue timestamp exceeds the supported SRT clock".into());
                    }
                    if a >= b || a < last_end_ms {
                        return Err("cue timestamps collapse or overlap in SRT milliseconds".into());
                    }
                    last_end_ms = b;
                    count += 1;
                    let text = if speaker_names {
                        let speaker = c
                            .plan
                            .cast
                            .iter()
                            .find(|v| v.id == cue.speaker)
                            .ok_or("speaker not found")?;
                        format!("{}: {}", speaker.name, cue.text)
                    } else {
                        cue.text.clone()
                    };
                    if text.len() > 1024 {
                        return Err("speaker name and text exceed the SRT cue byte limit".into());
                    }
                    out.push_str(&format!(
                        "{}\n{} --> {}\n{}\n\n",
                        count,
                        timestamp(a),
                        timestamp(b),
                        text
                    ));
                }
                global_start = global_start
                    .checked_add(shot.duration_frames)
                    .ok_or("offset overflow")?;
            }
            if count == 0 {
                return Err("plan contains no dialogue to export".into());
            }
            rve_project::atomic_write_new(&output, out.as_bytes())?;
            Ok(
                json!({"output":output,"cues":count,"scope":"Authored dialogue timings; sync against final recorded takes before use."}),
            )
        }
    }
}
fn timestamp(ms: u128) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}
