//! Verification-only full WAV decoding and rational cross-check of independently decoded video.
#[path = "../../media_input_identity.rs"]
mod media_input_identity;
mod spec;
use rve_audio::{AudioLimits, AudioSource, SymphoniaSource};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
const FLASHES: [u64; 4] = [17, 60, 150, 299];
const WORDS: [&str; 4] = ["ışık", "ritim", "eşleşme", "bitiş"];
const FRAMES: u64 = 300;
const RATE: u64 = 48_000;
const FPS_NUM: u64 = 30_000;
const FPS_DEN: u64 = 1001;
const JSON_BUDGET: u64 = 16 * 1024 * 1024;
type VideoEvidence = (BTreeMap<u64, Value>, (i128, i128));
fn floor_sample(frame: u64) -> Result<u64, String> {
    let scaled = u128::from(frame)
        .checked_mul(u128::from(FPS_DEN))
        .and_then(|value| value.checked_mul(u128::from(RATE)))
        .ok_or("rational sample calculation overflow")?;
    u64::try_from(scaled / u128::from(FPS_NUM))
        .map_err(|_| "rational sample result overflow".into())
}
fn read_json(path: &Path) -> Result<Value, String> {
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("JSON input must be a regular file".into());
    }
    let mut data = Vec::new();
    file.take(JSON_BUDGET + 1)
        .read_to_end(&mut data)
        .map_err(|error| error.to_string())?;
    if data.len() as u64 > JSON_BUDGET {
        return Err("verification JSON byte budget exceeded".into());
    }
    serde_json::from_slice(&data).map_err(|error| error.to_string())
}
fn integer(value: &Value, name: &str) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("missing/noninteger {name}"))
}
fn time(value: &Value) -> Result<(i128, i128), String> {
    let numerator = value["value"].as_i64().ok_or("timestamp value missing")?;
    let denominator = value["timescale"]
        .as_i64()
        .ok_or("timestamp timescale missing")?;
    if numerator < 0 || denominator <= 0 {
        return Err("nonpositive/negative timestamp components".into());
    }
    Ok((i128::from(numerator), i128::from(denominator)))
}
fn verify_video(video: &Value, width: u64, height: u64) -> Result<VideoEvidence, String> {
    if video["frames"] != FRAMES
        || video["width"] != width
        || video["height"] != height
        || video["codec_fourcc"] != "av01"
        || video["all_pts_strictly_increasing"] != true
        || video["all_expected_pts_exact"] != true
    {
        return Err(
            "video report does not prove expected count/dimensions/AV1/exact full-frame PTS".into(),
        );
    }
    let samples = video["samples"].as_array().ok_or("video samples missing")?;
    if samples.len() > 1024 {
        return Err("video summary count exceeds1024".into());
    }
    let mut by_frame = BTreeMap::new();
    for sample in samples {
        let frame = integer(&sample["frame"], "video frame")?;
        if frame >= FRAMES || by_frame.contains_key(&frame) {
            return Err("out-of-range/duplicate video summary".into());
        }
        let (value, timescale) = time(&sample["pts"])?;
        if value * i128::from(FPS_NUM) != i128::from(frame) * i128::from(FPS_DEN) * timescale {
            return Err(format!("sampled frame{frame} rational PTS mismatch"));
        }
        let center = sample["center_bgra"]
            .as_array()
            .ok_or("center BGRA missing")?;
        if center.len() != 4 {
            return Err("center BGRA must have four channels".into());
        }
        let pixel: Vec<u64> = center
            .iter()
            .map(|value| integer(value, "BGRA channel"))
            .collect::<Result<_, _>>()?;
        if pixel.iter().any(|value| *value > 255) || pixel[3] < 240 {
            return Err("invalid/transparent decoded center".into());
        }
        let white = FLASHES.contains(&frame);
        if (white && pixel[..3].iter().any(|value| *value < 240))
            || (!white && pixel[..3].iter().any(|value| *value > 16))
        {
            return Err(format!(
                "decoded center flash state mismatch at frame{frame}: {pixel:?}"
            ));
        }
        by_frame.insert(frame, sample.clone());
    }
    let required: BTreeSet<_> = FLASHES
        .iter()
        .flat_map(|frame| {
            [
                frame.checked_sub(1),
                Some(*frame),
                frame.checked_add(1).filter(|next| *next < FRAMES),
            ]
        })
        .flatten()
        .collect();
    for frame in required {
        if !by_frame.contains_key(&frame) {
            return Err(format!(
                "missing flash/neighbor frame{frame}; use --sample-stride 1 for this 300-frame fixture"
            ));
        }
    }
    let duration=time(&video["container_duration"]).map_err(|_|"actual AVFoundation container duration unavailable; terminal duration gate is unverified")?;
    Ok((by_frame, duration))
}
fn verify(wav: &Path, video_path: &Path, scene_path: &Path) -> Result<Value, String> {
    verify_report(wav, &read_json(video_path)?, video_path, scene_path)
}
fn verify_report(
    wav: &Path,
    video: &Value,
    video_path: &Path,
    scene_path: &Path,
) -> Result<Value, String> {
    let scene = read_json(scene_path)?;
    if scene["schema_version"] != 3
        || scene["fps"]["numerator"] != FPS_NUM
        || scene["fps"]["denominator"] != FPS_DEN
        || scene["duration_frames"] != FRAMES
        || scene["audio"]["sample_rate"] != RATE
        || scene["audio"]["channels"] != 1
    {
        return Err("scene is not the original30000/1001fps/300frame/48kmono sync fixture".into());
    }
    let width = integer(&scene["width"], "scene width")?;
    let height = integer(&scene["height"], "scene height")?;
    let (frames, container_duration) = verify_video(video, width, height)?;
    let expected_total = floor_sample(FRAMES)?;
    let expected_starts: Vec<_> = FLASHES
        .into_iter()
        .map(floor_sample)
        .collect::<Result<_, _>>()?;
    let cues = scene["audio"]["word_cues"]
        .as_array()
        .ok_or("word cues missing")?;
    if cues.len() != 4 {
        return Err("expected four manual cues".into());
    }
    for (index, cue) in cues.iter().enumerate() {
        if cue["text"] != WORDS[index]
            || cue["start_sample"] != expected_starts[index]
            || cue["end_sample"] != expected_starts[index] + 4
        {
            return Err(format!(
                "manual UTF-8 cue{index} differs from expected pulse interval"
            ));
        }
    }
    // Symphonia decodes the finalized PCM bytes; no production mixer/renderer is invoked.
    let mut decoder =
        SymphoniaSource::open(wav, &AudioLimits::default()).map_err(|error| error.to_string())?;
    if decoder.format().sample_rate != RATE as u32 || decoder.format().channels != 1 {
        return Err("decoded WAV format is not48kHz mono".into());
    }
    let mut count = 0u64;
    let mut runs = Vec::<(u64, u64)>::new();
    let mut open_run = None;
    let mut peak = 0.0f32;
    let mut silence_peak = 0.0f32;
    while let Some(block) = decoder
        .read_block(4093)
        .map_err(|error| error.to_string())?
    {
        if block.start_sample != count {
            return Err("noncontiguous decoded WAV samples".into());
        }
        for sample in block.samples {
            if count >= expected_total {
                return Err("WAV contains excess sample frames".into());
            }
            let expected_active = expected_starts
                .iter()
                .any(|start| (*start..*start + 4).contains(&count));
            let expected = if expected_active { 0.5 } else { 0.0 };
            let tolerance = if expected_active { 1.0 / 32768.0 } else { 1e-7 };
            if !expected_active {
                silence_peak = silence_peak.max(sample.abs());
            }
            if !sample.is_finite() || (sample - expected).abs() > tolerance {
                return Err(format!(
                    "decoded sample{count} differs from original pulse/silence pattern: {sample}"
                ));
            }
            let active = sample.abs() > 0.25;
            if active && open_run.is_none() {
                open_run = Some(count);
            }
            if !active && let Some(start) = open_run.take() {
                if runs.len() == 4 {
                    return Err("too many decoded pulse runs".into());
                }
                runs.push((start, count - start));
            }
            peak = peak.max(sample.abs());
            count = count.checked_add(1).ok_or("WAV sample counter overflow")?;
        }
    }
    if let Some(start) = open_run {
        runs.push((start, count - start));
    }
    if count != expected_total || runs.len() != 4 {
        return Err(format!(
            "decoded WAV count/pulses mismatch: {count}frames,{}pulses",
            runs.len()
        ));
    }
    let mut alignments = Vec::new();
    for (index, (start, length)) in runs.iter().enumerate() {
        if *start != expected_starts[index] || *length != 4 {
            return Err("decoded pulse start/length differs from exact floor schedule".into());
        }
        let frame = FLASHES[index];
        let (pts, timescale) = time(&frames[&frame]["pts"])?;
        let delta = i128::from(*start) * timescale - pts * i128::from(RATE);
        if delta.abs() > timescale {
            return Err("flash/click discrepancy exceeds one audio sample".into());
        }
        alignments.push(json!({"frame":frame,"video_pts":frames[&frame]["pts"],"pulse_start_sample":start,"pulse_length_samples":length,"signed_difference_samples":{"numerator":delta,"denominator":timescale},"absolute_difference_samples":delta.abs() as f64/timescale as f64,"within_one_sample":true,"manual_cue":cues[index]}));
    }
    let (duration_value, duration_scale) = container_duration;
    let terminal_delta = i128::from(count) * duration_scale - duration_value * i128::from(RATE);
    if terminal_delta.abs() >= duration_scale {
        return Err(
            "actual container/WAV terminal duration discrepancy is not below one sample".into(),
        );
    }
    Ok(
        json!({"verifier":env!("CARGO_PKG_VERSION"),"fixture":"original-fractional-flash-click-v1","wav_decoder":"Symphonia0.6.1 PCM decoder; full finalized WAV read","video_decoder_report":video_path,"scene":scene_path,"wav":wav,"all_wav_samples_checked":true,"decoded_sample_frames":count,"sample_rate":RATE,"channels":1,"peak":peak,"silence_peak":silence_peak,"pulse_value_tolerance":1.0/32768.0,"decoded_video_frames":FRAMES,"sampled_video_centers_checked":frames.len(),"all_reported_centers_match_flash_schedule":true,"all_flash_neighbors_checked":true,"all_expected_pts_exact":true,"alignments":alignments,"container_duration":video["container_duration"],"container_duration_matches_scene_exact":duration_value*i128::from(FPS_NUM)==i128::from(FRAMES)*i128::from(FPS_DEN)*duration_scale,"terminal_difference_samples":{"numerator":terminal_delta,"denominator":duration_scale},"terminal_difference_below_one_sample":true,"decoded_sample_duration_exact":video["all_decoded_sample_durations_exact"],"duration_basis":"actual AVFoundation container metadata; individual decoded video sample durations remain separately reported","audio_video_muxed":false,"automatic_dual_file_playback_tested":false}),
    )
}
fn check_video_identity(video: &Value, actual: &Path, max: u64) -> Result<Value, String> {
    if video["input_identity_scope"] != "private-snapshot-v1"
        || video["input_snapshot"]["mode"] != "private-snapshot-v1"
    {
        return Err("strict video binding requires a private-snapshot-v1 decoder report".into());
    }
    let expected_bytes = video["input_snapshot"]["bytes"]
        .as_u64()
        .ok_or("missing video byte identity")?;
    let expected_hash = video["input_snapshot"]["blake3"]
        .as_str()
        .ok_or("missing video digest")?;
    if expected_hash.len() != 64
        || !expected_hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid video BLAKE3 identity".into());
    }
    let identity = media_input_identity::hash_file(actual, max)?;
    if identity.bytes != expected_bytes || identity.blake3 != expected_hash {
        return Err("explicit video differs from decoder report's captured bytes".into());
    }
    Ok(json!({"bytes":identity.bytes,"blake3":identity.blake3}))
}
fn run() -> Result<Value, String> {
    let mut args = std::env::args_os().skip(1);
    let wav = PathBuf::from(args.next().ok_or("usage: rve-verify-sync OUTPUT.wav VIDEO.verify.json --scene SCENE.json [--spec SPEC | --long-spec SPEC] [--video MP4 --max-video-bytes N]")?);
    let video = PathBuf::from(args.next().ok_or("missing video verifier JSON")?);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--scene")) {
        return Err("expected --scene SCENE.json".into());
    }
    let scene = PathBuf::from(args.next().ok_or("missing scene JSON")?);
    let mut specification = None;
    let mut actual_video = None;
    let mut max_video_bytes = None;
    while let Some(option) = args.next() {
        let value = args.next().ok_or("missing option value")?;
        if option == "--spec" || option == "--long-spec" {
            if specification.is_some() {
                return Err("only one verification specification is allowed".into());
            }
            specification = Some((PathBuf::from(value), option == "--long-spec"));
        } else if option == "--video" {
            if actual_video.is_some() {
                return Err("duplicate --video".into());
            }
            actual_video = Some(PathBuf::from(value));
        } else if option == "--max-video-bytes" {
            if max_video_bytes.is_some() {
                return Err("duplicate --max-video-bytes".into());
            }
            let max = value
                .to_str()
                .ok_or("invalid video byte budget")?
                .parse::<u64>()
                .map_err(|_| "invalid video byte budget")?;
            if max == 0 {
                return Err("video byte budget must be positive".into());
            }
            max_video_bytes = Some(max);
        } else {
            return Err("unknown verification option".into());
        }
    }
    if actual_video.is_some() != max_video_bytes.is_some() {
        return Err("--video and --max-video-bytes must be supplied together".into());
    }
    // Freeze the report's content identity across its separate diagnostic read.
    let binding = if let (Some(actual), Some(max)) = (&actual_video, max_video_bytes) {
        let report_hash = media_input_identity::hash_file(&video, JSON_BUDGET)?;
        let report = read_json(&video)?;
        let identity = check_video_identity(&report, actual, max)?;
        Some((report_hash, identity, report))
    } else {
        None
    };
    let mut result = if let Some((_, _, report)) = &binding {
        // The diagnostic consumes the same parsed report whose identity was admitted.
        if let Some((specification, selected)) = specification {
            spec::verify_with_mode_report(&wav, &video, &scene, &specification, selected, report)?
        } else {
            verify_report(&wav, report, &video, &scene)?
        }
    } else if let Some((specification, selected)) = specification {
        if selected {
            spec::verify_with_mode(&wav, &video, &scene, &specification, true)?
        } else {
            spec::verify(&wav, &video, &scene, &specification)?
        }
    } else {
        // Omitting --spec retains the original fractional-FPS fixture and its exact checks.
        verify(&wav, &video, &scene)?
    };
    if let Some((before, identity, report)) = binding {
        if media_input_identity::hash_file(&video, JSON_BUDGET)? != before {
            return Err("decoder report changed during verification".into());
        }
        let after = check_video_identity(
            &report,
            actual_video.as_deref().expect("paired strict video"),
            max_video_bytes.expect("paired strict budget"),
        )?;
        if after != identity {
            return Err("video identity changed during verification".into());
        }
        result["video_identity_scope"] = json!("private-snapshot-report-matched-explicit-video-v1");
        result["video_identity_verified"] = json!(true);
        result["video_file_admission_scope"] = json!(media_input_identity::ADMISSION_SCOPE);
        result["video_file_identity"] = identity;
        result["video_file"] = json!(actual_video);
    } else {
        result["video_identity_scope"] = json!("legacy-unbound-decoder-report");
        result["video_identity_verified"] = json!(false);
    }
    result["identity_limitations"] = json!(
        "does not authenticate the report, prove synchronized playback, or protect against same-privilege mutation and restoration"
    );
    Ok(result)
}

fn main() {
    match run() {
        Ok(report) => println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serializable report")
        ),
        Err(error) => {
            eprintln!("{}", json!({"error":error}));
            std::process::exit(1);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn report() -> Value {
        json!({"frames":300,"width":320,"height":180,"codec_fourcc":"av01","all_pts_strictly_increasing":true,"all_expected_pts_exact":true,"container_duration":{"value":1001,"timescale":100},"samples":(0..300u64).map(|frame|json!({"frame":frame,"pts":{"value":frame*1001,"timescale":30000},"center_bgra":if FLASHES.contains(&frame){[255u8;4]}else{[0u8,0,0,255]}})).collect::<Vec<_>>()})
    }
    #[test]
    fn original_floor_indices_and_full_flash_neighbors_are_checked() {
        assert_eq!(
            FLASHES.map(|frame| floor_sample(frame).unwrap()),
            [27227, 96096, 240240, 478878]
        );
        assert_eq!(floor_sample(300).unwrap(), 480480);
        let mut video = report();
        assert!(verify_video(&video, 320, 180).is_ok());
        video["samples"][17]["center_bgra"] = json!([0, 0, 0, 255]);
        assert!(verify_video(&video, 320, 180).is_err());
        let mut video = report();
        video["samples"].as_array_mut().unwrap().remove(18);
        assert!(verify_video(&video, 320, 180).is_err());
        let mut video = report();
        video["samples"][17]["pts"]["value"] = json!(17018);
        assert!(verify_video(&video, 320, 180).is_err());
    }
    #[test]
    fn full_independent_wav_read_rejects_shifted_pulses_and_truncation() {
        use std::{
            fs,
            io::{BufWriter, Write},
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "verify-sync-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir(&root).unwrap();
        let wav = root.join("pulse.wav");
        let scene = root.join("scene.json");
        let video = root.join("video.json");
        fs::write(&video, serde_json::to_vec(&report()).unwrap()).unwrap();
        let cues:Vec<_>=FLASHES.into_iter().zip(WORDS).map(|(frame,text)|json!({"text":text,"start_sample":floor_sample(frame).unwrap(),"end_sample":floor_sample(frame).unwrap()+4})).collect();
        fs::write(&scene,serde_json::to_vec(&json!({"schema_version":3,"width":320,"height":180,"fps":{"numerator":30000,"denominator":1001},"duration_frames":300,"audio":{"sample_rate":48000,"channels":1,"word_cues":cues}})).unwrap()).unwrap();
        let write = |shift: u64| {
            let mut writer = BufWriter::new(File::create(&wav).unwrap());
            let total = 480480u32;
            let bytes = total * 2;
            // Independently construct ordinary mono PCM16, without invoking any engine encoder.
            writer.write_all(b"RIFF").unwrap();
            writer.write_all(&(bytes + 36).to_le_bytes()).unwrap();
            writer.write_all(b"WAVEfmt ").unwrap();
            writer.write_all(&16u32.to_le_bytes()).unwrap();
            writer.write_all(&1u16.to_le_bytes()).unwrap();
            writer.write_all(&1u16.to_le_bytes()).unwrap();
            writer.write_all(&48000u32.to_le_bytes()).unwrap();
            writer.write_all(&96000u32.to_le_bytes()).unwrap();
            writer.write_all(&2u16.to_le_bytes()).unwrap();
            writer.write_all(&16u16.to_le_bytes()).unwrap();
            writer.write_all(b"data").unwrap();
            writer.write_all(&bytes.to_le_bytes()).unwrap();
            for sample in 0..u64::from(total) {
                let active = [27227u64, 96096, 240240, 478878]
                    .into_iter()
                    .any(|start| (start + shift..start + shift + 4).contains(&sample));
                writer
                    .write_all(&(if active { 16384i16 } else { 0 }).to_le_bytes())
                    .unwrap();
            }
            writer.flush().unwrap();
        };
        write(0);
        let result = verify(&wav, &video, &scene).unwrap();
        assert_eq!(result["decoded_sample_frames"], 480480);
        assert_eq!(result["terminal_difference_samples"]["numerator"], 0);
        write(1);
        assert!(verify(&wav, &video, &scene).is_err());
        write(0);
        let file = fs::OpenOptions::new().write(true).open(&wav).unwrap();
        file.set_len(file.metadata().unwrap().len() - 1).unwrap();
        drop(file);
        assert!(verify(&wav, &video, &scene).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn strict_video_identity_rejects_legacy_reports_tampering_and_budget_overage() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("strict-sync-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("video.mp4");
        std::fs::write(&path, b"actual video").unwrap();
        let mut document = json!({"input_identity_scope":"private-snapshot-v1","input_snapshot":{
            "mode":"private-snapshot-v1","bytes":12,"blake3":blake3::hash(b"actual video").to_hex().to_string()}});
        assert!(check_video_identity(&document, &path, 12).is_ok());
        assert!(check_video_identity(&document, &path, 11).is_err());
        std::fs::write(&path, b"other video!").unwrap();
        assert!(check_video_identity(&document, &path, 12).is_err());
        document["input_identity_scope"] = json!("legacy-unbound-path");
        assert!(check_video_identity(&document, &path, 12).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
