//! Convert sample-clock edit decisions to an editable hard-cut scene timeline.
use clap::{Args, ValueEnum};
use rve_audio::{AudioLimits, AudioSource, WavSource};
use rve_project::Project;
use rve_scene::FrameRate;
use serde_json::{Value, json};
use std::{error::Error, path::PathBuf};

#[derive(Args)]
pub struct DialogueTimelineArgs {
    /// Scene with one untrimmed, full-length WAV dialogue track.
    pub scene: PathBuf,
    /// JSON result emitted by dialogue-cut.
    pub decisions: PathBuf,
    /// New timeline file beside the source scene.
    #[arg(long)]
    pub output: PathBuf,
    /// Output native timeline, LosslessCut CSV, or OpenTimelineIO.
    #[arg(long, value_enum, default_value_t = TimelineFormat::Rve)]
    pub format: TimelineFormat,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum TimelineFormat {
    Rve,
    LosslessCutCsv,
    Otio,
}

pub fn run(args: DialogueTimelineArgs) -> Result<Value, Box<dyn Error>> {
    let decisions = crate::dialogue_cut::EditList::read(&args.decisions)?;
    let project = Project::open(&args.scene)?;
    let scene = &project.scene;
    let audio = scene
        .audio
        .as_ref()
        .ok_or("scene needs an audio timeline")?;
    if audio.sample_rate != decisions.source.sample_rate || audio.tracks.len() != 1 {
        return Err("scene needs one dialogue track with the decision sample rate".into());
    }
    let track = &audio.tracks[0];
    let rate = track.playback_rate;
    if track.start_frame != 0
        || track.end_frame != scene.duration_frames
        || track.source_start_sample != 0
        || track.looped
        || rate.is_some_and(|v| v.numerator != v.denominator)
    {
        return Err(
            "dialogue track must cover the full scene from source sample zero at unit speed".into(),
        );
    }
    // Match the analysis against the captured source bytes, not just its user-supplied filename.
    let digest = project
        .audio_asset_hashes
        .iter()
        .find(|(id, _)| id == &track.asset)
        .ok_or("audio track asset has no captured hash")?;
    if digest.1 != decisions.source.blake3 {
        return Err("decision WAV digest differs from the captured scene audio".into());
    }
    // Compare the stored EDL clock to the immutable captured WAV header and length.
    let reader = project.audio_inputs.open_snapshot_reader(&track.asset)?;
    let wav = WavSource::new(reader, &AudioLimits::default())?;
    let format = wav.format();
    if format.sample_rate != decisions.source.sample_rate
        || format.channels != decisions.source.channels
        || wav.total_samples() != decisions.source.total_samples
    {
        return Err("decision audio clock differs from the captured WAV".into());
    }
    let scene_samples = scene
        .fps
        .frame_ticks_floor(scene.duration_frames, audio.sample_rate)?;
    if decisions.source.total_samples != scene_samples
        || track.source_end_sample.is_some_and(|v| v < scene_samples)
    {
        return Err("dialogue source must have the scene's exact duration".into());
    }
    if decisions.keep.is_empty() || decisions.keep.len() > 64 {
        return Err("timeline requires 1..=64 retained ranges".into());
    }
    let scene_dir = args
        .scene
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .canonicalize()?;
    let output_dir = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .canonicalize()?;
    if scene_dir != output_dir {
        return Err("timeline must be beside its source scene".into());
    }
    let scene_name = args
        .scene
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("source scene requires a UTF-8 filename")?;
    if !rve_scene::safe_relative_path(scene_name) {
        return Err("unsafe source scene filename".into());
    }
    let denominator = u128::from(audio.sample_rate) * u128::from(scene.fps.denominator);
    let numerator = u128::from(scene.fps.numerator);
    let mut clips: Vec<(u64, u64)> = Vec::new();
    for range in &decisions.keep {
        // Expand to whole frames so rounding cannot discard kept dialogue or protected reactions.
        let start = (u128::from(range.start_sample) * numerator / denominator)
            .min(u128::from(scene.duration_frames));
        let end = (u128::from(range.end_sample) * numerator)
            .div_ceil(denominator)
            .min(u128::from(scene.duration_frames));
        let (start, end) = (u64::try_from(start)?, u64::try_from(end)?);
        if start >= end {
            continue;
        }
        if let Some(last) = clips.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
            continue;
        }
        clips.push((start, end));
    }
    if clips.is_empty() {
        return Err("retained ranges do not intersect the scene".into());
    }
    // The existing mixer truncates unequal independently rounded sample spans.
    // Reject only cuts whose source and destination frame clocks differ in length.
    let mut destination = 0_u64;
    for &(start, end) in &clips {
        let duration = end - start;
        let destination_end = destination
            .checked_add(duration)
            .ok_or("timeline overflow")?;
        let source_samples = scene.fps.frame_ticks_floor(end, audio.sample_rate)?
            - scene.fps.frame_ticks_floor(start, audio.sample_rate)?;
        let output_samples = scene
            .fps
            .frame_ticks_floor(destination_end, audio.sample_rate)?
            - scene
                .fps
                .frame_ticks_floor(destination, audio.sample_rate)?;
        if source_samples != output_samples {
            return Err("this cut would change audio length by a sample due to fractional frame phase; adjust a boundary".into());
        }
        destination = destination_end;
    }
    let scenes: Vec<_> = clips
        .iter()
        .map(|&(start, end)| {
            json!({
                "scene": scene_name, "start_frame": start, "duration_frames": end - start
            })
        })
        .collect();
    // CSV is an interchange view of the same frame-rounded source ranges.
    let encoded = match args.format {
        TimelineFormat::Rve => serde_json::to_vec_pretty(&json!({"version": 4, "scenes": scenes}))?,
        TimelineFormat::Otio => {
            let audio_path = audio
                .assets
                .iter()
                .find(|asset| asset.id == track.asset)
                .ok_or("audio track asset not found")?
                .path
                .as_str();
            serde_json::to_vec_pretty(&make_otio(
                &clips,
                scene.fps,
                scene.duration_frames,
                scene_name,
                &project.content_hash,
                audio_path,
                &digest.1,
            )?)?
        }
        TimelineFormat::LosslessCutCsv => {
            let seconds = |frame: u64| {
                let ticks = u128::from(frame) * u128::from(scene.fps.denominator) * 1_000_000_000;
                let nanos =
                    (ticks + u128::from(scene.fps.numerator) / 2) / u128::from(scene.fps.numerator);
                format!("{}.{:09}", nanos / 1_000_000_000, nanos % 1_000_000_000)
            };
            let mut csv = String::from("Start,End,Name\n");
            for (index, &(start, end)) in clips.iter().enumerate() {
                csv.push_str(&format!(
                    "{},{},clip {}\n",
                    seconds(start),
                    seconds(end),
                    index + 1
                ));
            }
            csv.into_bytes()
        }
    };
    rve_project::atomic_write_new(&args.output, &encoded)?;
    let captions = match args.format {
        TimelineFormat::Rve => "source scene visual caption layers remain synchronized",
        TimelineFormat::LosslessCutCsv => "CSV contains source ranges only",
        TimelineFormat::Otio => {
            "visual media is missing until relinked; captions are not exported as OTIO tracks"
        }
    };
    Ok(json!({"output": args.output, "clips": clips.len(),
        "output_frames": clips.iter().map(|&(a,b)| b-a).sum::<u64>(),
        "rounding": "kept intervals expanded to full frames",
        "captions": captions}))
}

// OTIO represents RationalTime using doubles. Integer tick values keep 30000/1001
// time exact on the file boundary, until a reader itself rounds those doubles.
fn make_otio(
    clips: &[(u64, u64)],
    FrameRate {
        numerator,
        denominator,
    }: FrameRate,
    total_frames: u64,
    scene_name: &str,
    scene_hash: &str,
    audio_path: &str,
    audio_hash: &str,
) -> Result<Value, Box<dyn Error>> {
    const EXACT_F64_INTEGER: u128 = 1_u128 << 53;
    let ticks = |frames: u64| -> Result<u64, Box<dyn Error>> {
        let value = u128::from(frames) * u128::from(denominator);
        if value > EXACT_F64_INTEGER {
            return Err("OTIO tick value exceeds exact double integer range".into());
        }
        Ok(value as u64)
    };
    let time = |frames: u64| -> Result<Value, Box<dyn Error>> {
        Ok(json!({"OTIO_SCHEMA":"RationalTime.1","value":ticks(frames)?,"rate":numerator}))
    };
    let range = |start: u64, duration: u64| -> Result<Value, Box<dyn Error>> {
        Ok(
            json!({"OTIO_SCHEMA":"TimeRange.1","start_time":time(start)?,"duration":time(duration)?}),
        )
    };
    let available = range(0, total_frames)?;
    // Percent-encode relative UTF-8 paths as URL paths while keeping directory separators.
    let mut media_url = String::new();
    for byte in audio_path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            media_url.push(char::from(byte));
        } else {
            media_url.push_str(&format!("%{byte:02X}"));
        }
    }
    let mut video = Vec::with_capacity(clips.len());
    let mut audio = Vec::with_capacity(clips.len());
    for (index, &(start, end)) in clips.iter().enumerate() {
        let source_range = range(start, end - start)?;
        let common = |reference: Value| {
            json!({
                "OTIO_SCHEMA":"Clip.1","name":format!("Clip {}",index+1),"enabled":true,
                "metadata":{},"effects":[],"markers":[],"source_range":source_range,
                "media_reference":reference
            })
        };
        // A RustVideo scene is not a playable media file. Preserve its identity as
        // metadata and mark the visual reference missing until a movie is relinked.
        video.push(common(json!({
            "OTIO_SCHEMA":"MissingReference.1","name":scene_name,
            "available_range":available,
            "metadata":{"rustvideo":{"scene":scene_name,"scene_content_hash":scene_hash}}
        })));
        audio.push(common(json!({
            "OTIO_SCHEMA":"ExternalReference.1","name":audio_path,
            "target_url":media_url,"available_range":available,
            "metadata":{"rustvideo":{"audio_blake3":audio_hash}}
        })));
    }
    let make_track = |name: &str, kind: &str, children: Vec<Value>| {
        json!({
            "OTIO_SCHEMA":"Track.1","name":name,"kind":kind,"metadata":{},
            "source_range":null,"effects":[],"markers":[],"enabled":true,"children":children
        })
    };
    Ok(json!({
        "OTIO_SCHEMA":"Timeline.1","name":scene_name,
        "metadata":{"rustvideo":{"scene":scene_name,"scene_content_hash":scene_hash,
            "audio_path":audio_path,"audio_blake3":audio_hash,
            "fps_numerator":numerator,"fps_denominator":denominator,
            "visual_reference":"missing_until_relinked",
            "audio_note":"raw source audio; scene mix settings are not exported"}},
        "tracks":{"OTIO_SCHEMA":"Stack.1","name":"tracks","metadata":{},
            "source_range":null,"effects":[],"markers":[],"enabled":true,
            "children":[make_track("Video","Video",video),make_track("Audio","Audio",audio)]}
    }))
}

#[cfg(test)]
mod tests {
    use super::{FrameRate, make_otio};

    #[test]
    fn fractional_frames_keep_exact_rational_timing_and_media_identity() {
        let timeline = make_otio(
            &[(3, 10), (20, 24)],
            FrameRate {
                numerator: 30000,
                denominator: 1001,
            },
            30,
            "scene.json",
            "scene-hash",
            "ses/çağrı.wav",
            "audio-hash",
        )
        .unwrap();
        let tracks = timeline["tracks"]["children"].as_array().unwrap();
        for track in tracks {
            let clips = track["children"].as_array().unwrap();
            assert_eq!(clips.len(), 2);
            assert_eq!(clips[0]["source_range"]["start_time"]["value"], 3003);
            assert_eq!(clips[0]["source_range"]["duration"]["value"], 7007);
            assert_eq!(clips[1]["source_range"]["start_time"]["rate"], 30000);
        }
        assert_eq!(
            tracks[0]["children"][0]["media_reference"]["OTIO_SCHEMA"],
            "MissingReference.1"
        );
        assert_eq!(
            tracks[1]["children"][0]["media_reference"]["target_url"],
            "ses/%C3%A7a%C4%9Fr%C4%B1.wav"
        );
        assert_eq!(timeline["metadata"]["rustvideo"]["fps_denominator"], 1001);
        assert!(
            make_otio(
                &[(0, u64::MAX)],
                FrameRate {
                    numerator: 30,
                    denominator: 1001
                },
                30,
                "a",
                "b",
                "c",
                "d"
            )
            .is_err()
        );
    }
}
