//! Bounded authored pulse/cue oracle independent of production scene and audio evaluation.

use super::{integer, read_json, time};
use rve_audio::{AudioLimits, AudioSource, SymphoniaSource};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

const SPEC_BYTES: u64 = 64 * 1024;
const MAX_FRAMES: u64 = 1024;
const MAX_PULSES: usize = 128;
const MAX_SAMPLES: u64 = 64 * 1024 * 1024;
const LONG_MAX_FRAMES: u64 = 1_000_000;
const LONG_MAX_SAMPLES: u64 = 1_000_000_000;
const PULSE_SAMPLES: u64 = 4;

#[derive(Debug)]
struct Pulse {
    frame: u64,
    text: String,
    start: u64,
    cue_end: u64,
}

#[derive(Debug)]
struct Spec {
    fps_num: u64,
    fps_den: u64,
    frame_count: u64,
    sample_rate: u64,
    sample_count: u64,
    pulses: Vec<Pulse>,
}

fn object<'a>(
    value: &'a Value,
    allowed: &[&str],
    path: &str,
) -> Result<&'a Map<String, Value>, String> {
    let fields = value
        .as_object()
        .ok_or_else(|| format!("{path} must be an object"))?;
    if let Some(field) = fields.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unknown {path} field {field}"));
    }
    Ok(fields)
}

// Value parsing intentionally precedes this small token walk, so syntax and escape validity
// remain serde_json's responsibility. The walk additionally rejects duplicate object keys.
fn reject_duplicates(bytes: &[u8]) -> Result<(), String> {
    enum Scope {
        Object(BTreeSet<String>, bool),
        Array,
    }
    let mut scopes = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => scopes.push(Scope::Object(BTreeSet::new(), true)),
            b'[' => scopes.push(Scope::Array),
            b'}' | b']' => {
                let _ = scopes.pop();
            }
            b',' => {
                if let Some(Scope::Object(_, key)) = scopes.last_mut() {
                    *key = true;
                }
            }
            b'"' => {
                let start = index;
                index += 1;
                while index < bytes.len() && bytes[index] != b'"' {
                    if bytes[index] == b'\\' {
                        index += 1;
                    }
                    index += 1;
                }
                if index >= bytes.len() {
                    return Err("unterminated spec string".into());
                }
                if let Some(Scope::Object(keys, next_is_key)) = scopes.last_mut()
                    && *next_is_key
                {
                    let key: String =
                        serde_json::from_slice(&bytes[start..=index]).map_err(|e| e.to_string())?;
                    if !keys.insert(key) {
                        return Err("duplicate verification spec field".into());
                    }
                    *next_is_key = false;
                }
            }
            _ => {}
        }
        if scopes.len() > 8 {
            return Err("verification spec nesting exceeds8".into());
        }
        index += 1;
    }
    Ok(())
}

impl Spec {
    fn read(path: &Path) -> Result<Self, String> {
        Self::read_with_mode(path, false)
    }

    fn read_with_mode(path: &Path, selected: bool) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("verification spec must be a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(SPEC_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > SPEC_BYTES {
            return Err("verification spec exceeds64KiB".into());
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        reject_duplicates(&bytes)?;
        Self::parse_with_mode(&value, selected)
    }

    #[cfg(test)]
    fn parse(value: &Value) -> Result<Self, String> {
        Self::parse_with_mode(value, false)
    }

    fn parse_with_mode(value: &Value, selected: bool) -> Result<Self, String> {
        object(
            value,
            &["fps_num", "fps_den", "frame_count", "sample_rate", "pulses"],
            "spec",
        )?;
        let fps_num = integer(&value["fps_num"], "fps_num")?;
        let fps_den = integer(&value["fps_den"], "fps_den")?;
        let frame_count = integer(&value["frame_count"], "frame_count")?;
        let sample_rate = integer(&value["sample_rate"], "sample_rate")?;
        if fps_num == 0
            || fps_den == 0
            || fps_num > u64::from(u32::MAX)
            || fps_den > u64::from(u32::MAX)
            || !(1..=if selected {
                LONG_MAX_FRAMES
            } else {
                MAX_FRAMES
            })
                .contains(&frame_count)
            || !(1..=384_000).contains(&sample_rate)
        {
            return Err(if selected {
                "long spec exceeds FPS, frame or sample-rate bounds"
            } else {
                "spec needs positive u32 FPS terms,1..=1024frames and1..=384000Hz mono"
            }
            .into());
        }
        let mut result = Self {
            fps_num,
            fps_den,
            frame_count,
            sample_rate,
            sample_count: 0,
            pulses: Vec::new(),
        };
        result.sample_count = result.floor_sample(frame_count)?;
        if result.sample_count == 0
            || result.sample_count
                > if selected {
                    LONG_MAX_SAMPLES
                } else {
                    MAX_SAMPLES
                }
        {
            return Err(if selected {
                "long verification sample count must be1..=1000000000"
            } else {
                "verification sample count must be1..=67108864"
            }
            .into());
        }
        let pulses = value["pulses"]
            .as_array()
            .ok_or("spec pulses must be an array")?;
        if pulses.is_empty() || pulses.len() > MAX_PULSES || pulses.len() as u64 > frame_count {
            return Err("spec requires1..=128ordered pulses within frame budget".into());
        }
        let mut previous_frame = None;
        let mut previous_cue_end = 0;
        let mut previous_pulse_end = 0;
        for pulse in pulses {
            let fields = object(
                pulse,
                &["frame", "text", "cue_end_frame", "cue_end_sample"],
                "pulse",
            )?;
            let frame = integer(&pulse["frame"], "pulse frame")?;
            if frame >= frame_count || previous_frame.is_some_and(|previous| frame <= previous) {
                return Err("pulse frames must be strictly ordered inside the video".into());
            }
            let text = pulse["text"]
                .as_str()
                .ok_or("pulse text must be UTF-8 text")?;
            if text.trim().is_empty() || text.len() > 1024 {
                return Err("pulse text must have1..=1024nonblank UTF-8bytes".into());
            }
            let start = result.floor_sample(frame)?;
            let cue_end = match (fields.get("cue_end_frame"), fields.get("cue_end_sample")) {
                (Some(end), None) => {
                    let end = integer(end, "cue_end_frame")?;
                    if end <= frame || end > frame_count {
                        return Err(
                            "cue end frame must follow its start inside the timeline".into()
                        );
                    }
                    result.floor_sample(end)?
                }
                (None, Some(end)) => integer(end, "cue_end_sample")?,
                _ => {
                    return Err(
                        "each pulse requires exactly one cue_end_frame or cue_end_sample".into(),
                    );
                }
            };
            let pulse_end = start
                .checked_add(PULSE_SAMPLES)
                .ok_or("pulse end overflow")?;
            if start < previous_cue_end
                || start < previous_pulse_end
                || cue_end <= start
                || cue_end > result.sample_count
                || pulse_end > cue_end
                || pulse_end > result.sample_count
            {
                return Err("cue/pulse intervals must be ordered, nonoverlapping and inside the sample timeline".into());
            }
            result.pulses.push(Pulse {
                frame,
                text: text.into(),
                start,
                cue_end,
            });
            previous_frame = Some(frame);
            previous_cue_end = cue_end;
            previous_pulse_end = pulse_end;
        }
        Ok(result)
    }

    fn floor_sample(&self, frame: u64) -> Result<u64, String> {
        let product = u128::from(frame)
            .checked_mul(u128::from(self.fps_den))
            .and_then(|value| value.checked_mul(u128::from(self.sample_rate)))
            .ok_or("spec sample product overflow")?;
        u64::try_from(product / u128::from(self.fps_num))
            .map_err(|_| "spec sample count overflow".into())
    }
}

fn verify_video(
    video: &Value,
    width: u64,
    height: u64,
    spec: &Spec,
) -> Result<BTreeMap<u64, Value>, String> {
    verify_video_with_mode(video, width, height, spec, false)
}

fn verify_video_with_mode(
    video: &Value,
    width: u64,
    height: u64,
    spec: &Spec,
    selected: bool,
) -> Result<BTreeMap<u64, Value>, String> {
    if video["frames"] != spec.frame_count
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
    if samples.len() > MAX_FRAMES as usize
        || (!selected && samples.len() as u64 != spec.frame_count)
    {
        return Err("spec verification requires every decoded frame summary, at most1024; use --sample-stride 1".into());
    }
    let mut frames = BTreeMap::new();
    for sample in samples {
        let frame = integer(&sample["frame"], "video frame")?;
        if frame >= spec.frame_count || frames.contains_key(&frame) {
            return Err("duplicate/out-of-range decoded frame summary".into());
        }
        let (pts, scale) = time(&sample["pts"])?;
        if pts * i128::from(spec.fps_num) != i128::from(frame) * i128::from(spec.fps_den) * scale {
            return Err(format!("decoded frame{frame} rational PTS mismatch"));
        }
        let pixel = sample["center_bgra"]
            .as_array()
            .ok_or("decoded center BGRA missing")?;
        if pixel.len() != 4 {
            return Err("decoded center must have four BGRA channels".into());
        }
        let pixel: Vec<_> = pixel
            .iter()
            .map(|value| integer(value, "BGRA channel"))
            .collect::<Result<_, _>>()?;
        let white = spec.pulses.iter().any(|pulse| pulse.frame == frame);
        if pixel.iter().any(|value| *value > 255)
            || pixel[3] < 240
            || (white && pixel[..3].iter().any(|value| *value < 240))
            || (!white && pixel[..3].iter().any(|value| *value > 16))
        {
            return Err(format!(
                "decoded center flash state differs at frame{frame}"
            ));
        }
        frames.insert(frame, sample.clone());
    }
    if selected {
        // Every pulse and each existing immediate neighbor must have an independently decoded center.
        let mut required = BTreeSet::from([0, spec.frame_count - 1]);
        for pulse in &spec.pulses {
            required.insert(pulse.frame);
            if pulse.frame > 0 {
                required.insert(pulse.frame - 1);
            }
            if pulse.frame + 1 < spec.frame_count {
                required.insert(pulse.frame + 1);
            }
        }
        if required.iter().any(|frame| !frames.contains_key(frame)) {
            return Err("selected report is missing a pulse, neighbor or endpoint center".into());
        }
    }
    for (field, frame) in [("first_pts", 0), ("last_pts", spec.frame_count - 1)] {
        let (pts, scale) = time(&video[field])?;
        if pts * i128::from(spec.fps_num) != i128::from(frame) * i128::from(spec.fps_den) * scale {
            return Err(format!("actual {field} differs from expected timeline"));
        }
    }
    let (duration, scale) = time(&video["container_duration"])?;
    if duration * i128::from(spec.fps_num)
        != i128::from(spec.frame_count) * i128::from(spec.fps_den) * scale
    {
        return Err(
            "actual AVFoundation container duration differs from exact scene duration".into(),
        );
    }
    Ok(frames)
}

pub(super) fn verify(
    wav: &Path,
    video_path: &Path,
    scene_path: &Path,
    spec_path: &Path,
) -> Result<Value, String> {
    verify_with_mode(wav, video_path, scene_path, spec_path, false)
}

pub(super) fn verify_with_mode(
    wav: &Path,
    video_path: &Path,
    scene_path: &Path,
    spec_path: &Path,
    selected: bool,
) -> Result<Value, String> {
    let video = read_json(video_path)?;
    verify_with_mode_report(wav, video_path, scene_path, spec_path, selected, &video)
}

pub(super) fn verify_with_mode_report(
    wav: &Path,
    video_path: &Path,
    scene_path: &Path,
    spec_path: &Path,
    selected: bool,
    video: &Value,
) -> Result<Value, String> {
    let spec = if selected {
        Spec::read_with_mode(spec_path, true)?
    } else {
        Spec::read(spec_path)?
    };
    let scene = read_json(scene_path)?;
    if scene["fps"]["numerator"] != spec.fps_num
        || scene["fps"]["denominator"] != spec.fps_den
        || scene["duration_frames"] != spec.frame_count
        || scene["audio"]["sample_rate"] != spec.sample_rate
        || scene["audio"]["channels"] != 1
    {
        return Err("scene FPS/duration/audio format differs from authored spec".into());
    }
    let width = integer(&scene["width"], "scene width")?;
    let height = integer(&scene["height"], "scene height")?;
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err("verification dimensions must be1..=16384".into());
    }
    let frames = if selected {
        verify_video_with_mode(video, width, height, &spec, true)?
    } else {
        verify_video(video, width, height, &spec)?
    };
    let all_centers = if selected && !video["center_schedule"].is_null() {
        let schedule = &video["center_schedule"];
        let expected = spec
            .pulses
            .iter()
            .map(|pulse| pulse.frame)
            .collect::<Vec<_>>();
        let recorded = schedule["flash_frames"]
            .as_array()
            .ok_or("center schedule frames missing")?
            .iter()
            .map(|frame| integer(frame, "center schedule frame"))
            .collect::<Result<Vec<_>, _>>()?;
        if schedule["checked_frames"] != spec.frame_count
            || schedule["matched_flashes"] != expected.len()
            || schedule["white_min"] != 240
            || schedule["black_max"] != 16
            || schedule["alpha_min"] != 240
            || recorded != expected
        {
            return Err("full center schedule does not match authored pulse specification".into());
        }
        true
    } else {
        false
    };
    let cues = scene["audio"]["word_cues"]
        .as_array()
        .ok_or("manual word cues missing")?;
    if cues.len() != spec.pulses.len() {
        return Err("manual cue count differs from spec".into());
    }
    for (index, (cue, pulse)) in cues.iter().zip(&spec.pulses).enumerate() {
        if cue["text"] != pulse.text
            || cue["start_sample"] != pulse.start
            || cue["end_sample"] != pulse.cue_end
        {
            return Err(format!(
                "manual UTF-8 cue{index} differs from authored text/sample interval"
            ));
        }
    }
    // Full independent Symphonia decoding verifies finalized bytes, not a production mixer oracle.
    let mut decoder =
        SymphoniaSource::open(wav, &AudioLimits::default()).map_err(|e| e.to_string())?;
    if u64::from(decoder.format().sample_rate) != spec.sample_rate || decoder.format().channels != 1
    {
        return Err("decoded WAV format differs from mono spec".into());
    }
    let mut count = 0_u64;
    let mut peak = 0.0_f32;
    let mut silence_peak = 0.0_f32;
    let mut pulse_index = 0;
    while let Some(block) = decoder.read_block(4093).map_err(|e| e.to_string())? {
        if block.start_sample != count {
            return Err("decoded WAV samples are not contiguous".into());
        }
        for sample in block.samples {
            if count >= spec.sample_count {
                return Err("decoded WAV has excess sample frames".into());
            }
            while pulse_index < spec.pulses.len()
                && count >= spec.pulses[pulse_index].start + PULSE_SAMPLES
            {
                pulse_index += 1;
            }
            let active = spec
                .pulses
                .get(pulse_index)
                .is_some_and(|pulse| count >= pulse.start);
            let expected = if active { 0.5 } else { 0.0 };
            let tolerance = if active { 1.0 / 32768.0 } else { 1e-7 };
            if !sample.is_finite() || (sample - expected).abs() > tolerance {
                return Err(format!(
                    "decoded sample{count} differs from authored pulse/silence: {sample}"
                ));
            }
            peak = peak.max(sample.abs());
            if !active {
                silence_peak = silence_peak.max(sample.abs());
            }
            count = count
                .checked_add(1)
                .ok_or("decoded sample count overflow")?;
        }
    }
    if count != spec.sample_count {
        return Err("decoded WAV is shorter than the authored sample timeline".into());
    }
    let mut alignments = Vec::with_capacity(spec.pulses.len());
    for (index, pulse) in spec.pulses.iter().enumerate() {
        let (pts, scale) = time(&frames[&pulse.frame]["pts"])?;
        let delta = i128::from(pulse.start) * scale - pts * i128::from(spec.sample_rate);
        if delta.abs() >= scale {
            return Err("pulse/frame discrepancy is not below one audio sample".into());
        }
        alignments.push(json!({"frame":pulse.frame,"video_pts":frames[&pulse.frame]["pts"],"pulse_start_sample":pulse.start,
            "pulse_length_samples":PULSE_SAMPLES,"manual_cue":cues[index],
            "signed_difference_samples":{"numerator":delta,"denominator":scale},
            "absolute_difference_samples":delta.abs() as f64 / scale as f64,"difference_below_one_sample":true}));
    }
    let (duration, scale) = time(&video["container_duration"])?;
    let terminal_delta = i128::from(count) * scale - duration * i128::from(spec.sample_rate);
    if terminal_delta.abs() >= scale {
        return Err("WAV/container terminal discrepancy is not below one sample".into());
    }
    let mut report = json!({"verifier":env!("CARGO_PKG_VERSION"),"fixture":"authored-pulse-cue-spec-v1","spec":spec_path,
        "scene":scene_path,"wav":wav,"video_decoder_report":video_path,
        "wav_decoder":"Symphonia0.6.1 PCM decoder; full finalized WAV read",
        "fps":{"numerator":spec.fps_num,"denominator":spec.fps_den},"decoded_video_frames":spec.frame_count,
        "sample_rate":spec.sample_rate,"channels":1,"decoded_sample_frames":count,"all_wav_samples_checked":true,
        "peak":peak,"silence_peak":silence_peak,"pulse_value_tolerance":1.0/32768.0,
        "sampled_video_centers_checked":frames.len(),"all_reported_centers_match_flash_schedule":true,
        "all_flash_neighbors_checked":true,"all_expected_pts_exact":true,"container_duration":video["container_duration"],
        "container_duration_matches_scene_exact":true,"alignments":alignments,
        "terminal_difference_samples":{"numerator":terminal_delta,"denominator":scale},"terminal_difference_below_one_sample":true,
        "decoded_sample_duration_exact":video["all_decoded_sample_durations_exact"],
        "audio_video_muxed":false,"automatic_dual_file_playback_tested":false,
        "limits":{"spec_bytes":SPEC_BYTES,"video_frame_summaries":MAX_FRAMES,"pulses":MAX_PULSES,"decoded_sample_frames":if selected {LONG_MAX_SAMPLES} else {MAX_SAMPLES}},
        "scope":if selected {"Selected pulse, neighbor and endpoint centers only; full WAV samples and full-frame PTS. Unselected centers, glyph paint and human playback are not assessed."} else {"Authored diagnostic only; full independent WAV samples and AVFoundation report centers/PTS. Indicator flashes verify cue starts, not the interior glyph paint or human playback."}});
    if selected {
        report["all_video_centers_checked"] = json!(all_centers);
        if all_centers {
            report["scope"] = json!(
                "All decoded video centers/PTS and WAV samples checked; full-frame spatial appearance, glyph paint and human playback are not assessed."
            );
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
