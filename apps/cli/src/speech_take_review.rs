//! Report technical observations in candidate voice takes.
use clap::Args;
use rve_audio::{AudioLimits, AudioSource, WavSource};
use serde_json::{Value, json};
use std::{error::Error, io::BufReader, path::PathBuf};

#[derive(Args)]
pub struct SpeechTakeReview {
    /// Two or more WAV takes of the same line.
    #[arg(required = true, num_args = 2..=32)]
    pub takes: Vec<PathBuf>,
}

pub fn run(args: SpeechTakeReview) -> Result<Value, Box<dyn Error>> {
    let limits = AudioLimits::default();
    let mut reports = Vec::new();
    for path in &args.takes {
        let file = crate::dialogue_cut::open_audio(path)?;
        let mut source = WavSource::new(BufReader::new(file), &limits)?;
        let format = source.format();
        let channels = usize::from(format.channels);
        let total = source.total_samples();
        if total == 0 {
            return Err(format!("empty take: {}", path.display()).into());
        }
        let mut history = vec![(0.0f32, 0.0f32); channels];
        let mut sum = 0.0f64;
        let mut peak = 0.0f32;
        let mut clipped = 0u64;
        let mut frame = 0u64;
        let mut spikes = Vec::new();
        let mut spike_count = 0u64;
        while let Some(block) = source.read_block(4096)? {
            for samples in block.samples.chunks_exact(channels) {
                for (channel, &sample) in samples.iter().enumerate() {
                    let value = sample.abs();
                    peak = peak.max(value);
                    sum += f64::from(sample).powi(2);
                    if value >= 32767.0 / 32768.0 {
                        clipped += 1;
                    }
                    let (left, center) = history[channel];
                    // A lone high sample with quiet immediate neighbors is a review candidate.
                    if frame >= 2 && center.abs() >= 0.5 && left.abs() <= 0.1 && value <= 0.1 {
                        spike_count += 1;
                        if spikes.len() < 100 {
                            spikes.push(json!({"sample":frame - 1, "channel":channel,
                                "seconds":(frame - 1) as f64 / f64::from(format.sample_rate)}));
                        }
                    }
                    history[channel] = (center, sample);
                }
                frame += 1;
            }
        }
        let rms = (sum / (frame as f64 * channels as f64)).sqrt();
        reports.push(json!({
            "take": path, "sample_rate":format.sample_rate, "channels":channels,
            "sample_frames":frame, "rms":rms, "peak":peak,
            "signal":if peak == 0.0 { "silent" } else if rms < 10_f64.powf(-50.0 / 20.0) { "quiet" } else { "present" },
            "clipped_samples":clipped,
            "isolated_spike_candidates":spike_count,
            "spike_candidates":spikes,
            "spike_list_truncated":spike_count > 100
        }));
    }
    Ok(
        json!({"takes":reports, "scope":"Technical observations only. Listen to judge acting and verify spike candidates.",
        "spike_rule":"one sample >= 0.5 with both immediate same-channel neighbors <= 0.1",
        "clip_rule":"absolute sample >= 32767/32768; counts include valid full-scale samples"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // The fixture includes speech-like oscillations and an isolated impulse.
    fn write_wav(path: &std::path::Path, samples: &[i16]) {
        let mut file = std::fs::File::create(path).unwrap();
        let n = (samples.len() * 2) as u32;
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + n).to_le_bytes()).unwrap();
        file.write_all(b"WAVEfmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap();
        file.write_all(&24000u32.to_le_bytes()).unwrap();
        file.write_all(&48000u32.to_le_bytes()).unwrap();
        file.write_all(&2u16.to_le_bytes()).unwrap();
        file.write_all(&16u16.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&n.to_le_bytes()).unwrap();
        for sample in samples {
            file.write_all(&sample.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn finds_lone_impulse_but_not_continuous_oscillation() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("take-review-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("tone.wav");
        let b = dir.join("impulse.wav");
        let tone: Vec<i16> = (0..9000)
            .map(|i| if i % 2 == 0 { 20000 } else { -20000 })
            .collect();
        let mut impulse = vec![0i16; 9000];
        impulse[4096] = 32767;
        write_wav(&a, &tone);
        write_wav(&b, &impulse);
        let result = run(SpeechTakeReview { takes: vec![a, b] }).unwrap();
        assert_eq!(result["takes"][0]["isolated_spike_candidates"], 0);
        assert_eq!(result["takes"][1]["clipped_samples"], 1);
        assert_eq!(result["takes"][1]["spike_candidates"][0]["sample"], 4096);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
