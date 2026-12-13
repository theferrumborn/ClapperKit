//! Replace one recorded take while keeping the editable assembly manifest.
use clap::Args;
use serde_json::{Value, json};
use std::{
    error::Error,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct LineEdit {
    /// Existing version-1 speech-assemble manifest.
    pub manifest: PathBuf,
    /// One-based position of the take to replace.
    #[arg(long)]
    pub take: usize,
    /// New WAV path relative to the manifest directory.
    #[arg(long)]
    pub wav: String,
    /// New dialogue text, when the words also changed.
    #[arg(long)]
    pub text: Option<String>,
    /// New manifest in the same directory as the original.
    #[arg(long)]
    pub output: PathBuf,
}

pub fn run(args: LineEdit) -> Result<Value, Box<dyn Error>> {
    let mut manifest: Value =
        serde_json::from_slice(&crate::read_bounded_file(&args.manifest, 1024 * 1024)?)?;
    let root = args
        .manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let output_root = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    // Relative take paths retain their meaning when the new manifest stays beside the source.
    if output_root != root {
        return Err("output must be in the same directory as the source manifest".into());
    }

    let (old_format, old_total, old_cues) =
        crate::speech_assemble::inspect_manifest(&manifest, &root)?;
    let index = args
        .take
        .checked_sub(1)
        .filter(|&i| i < old_cues.len())
        .ok_or("take must be a one-based position in the manifest")?;
    let old_source = old_cues[index]["source"].clone();
    let old_frames = old_cues[index]["end_sample"]
        .as_u64()
        .ok_or("invalid cue")?
        - old_cues[index]["start_sample"]
            .as_u64()
            .ok_or("invalid cue")?;
    let take = manifest["takes"][index]
        .as_object_mut()
        .ok_or("invalid take")?;
    take.remove("pcm16le");
    take.insert("wav".into(), json!(args.wav));
    if let Some(text) = args.text {
        take.insert("text".into(), json!(text));
    }

    let (new_format, new_total, new_cues) =
        crate::speech_assemble::inspect_manifest(&manifest, &root)?;
    if old_format != new_format {
        return Err("replacement must share the original sample rate and channel count".into());
    }
    let new_frames = new_cues[index]["end_sample"]
        .as_u64()
        .ok_or("invalid cue")?
        - new_cues[index]["start_sample"]
            .as_u64()
            .ok_or("invalid cue")?;
    let shifted: Vec<Value> = ((index + 1)..new_cues.len())
        .map(|i| {
            json!({
                "take":i + 1,
                "old_start_sample":old_cues[i]["start_sample"],
                "new_start_sample":new_cues[i]["start_sample"],
            })
        })
        .collect();
    rve_project::atomic_write_new(&args.output, &serde_json::to_vec_pretty(&manifest)?)?;
    Ok(json!({
        "output":args.output, "take":args.take, "old_source":old_source, "new_source":args.wav,
        "sample_rate":old_format.sample_rate, "channels":old_format.channels,
        "old_take_frames":old_frames, "new_take_frames":new_frames,
        "duration_delta_samples":(i128::from(new_frames) - i128::from(old_frames)).to_string(),
        "subsequent_takes":shifted, "old_total_samples":old_total, "new_total_samples":new_total,
        "scope":"The assembly is sequential. Later takes move with the new length. Reassemble and realign changed words before exporting captions."
    }))
}
