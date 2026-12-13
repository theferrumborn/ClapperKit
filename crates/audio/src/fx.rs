//! Pure-Rust audio post-processing (`radio` / `telephone` band-pass filters, sidechain ducking,
//! mono track mixing) and zero-ML energy/pause word alignment for captions and karaoke cues.

use crate::{AudioError, AudioLimits, AudioSource, WavSource};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::io::{Read, Seek};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceFilterMode {
    None,
    Radio,
    Telephone,
}

impl VoiceFilterMode {
    pub fn parse(name: &str) -> Result<Self, AudioError> {
        match name.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "radio" => Ok(Self::Radio),
            "telephone" => Ok(Self::Telephone),
            other => Err(AudioError::Invalid(format!(
                "unknown voice filter `{other}`; expected none, radio, or telephone"
            ))),
        }
    }
}

/// Read a bounded WAV stream (up to 300 s) into a mono f32 buffer and return `(sample_rate, samples)`.
pub fn read_mono_wav<R: Read + Seek>(reader: R) -> Result<(u32, Vec<f32>), AudioError> {
    let limits = AudioLimits::default();
    let mut source = WavSource::new(reader, &limits)?;
    let format = source.format();
    let channels = usize::from(format.channels).max(1);
    let max_frames = (format.sample_rate as usize).saturating_mul(300);
    let mut mono = Vec::new();
    while let Some(block) = source.read_block(4096)? {
        for frame in block.samples.chunks_exact(channels) {
            if mono.len() >= max_frames {
                return Err(AudioError::Limit(
                    "WAV input exceeds 300-second processing cap".into(),
                ));
            }
            let avg = frame.iter().copied().sum::<f32>() / channels as f32;
            mono.push(avg);
        }
    }
    Ok((format.sample_rate, mono))
}

/// Apply a deterministic band-pass voice filter (`radio` or `telephone`) with gentle saturation.
pub fn apply_voice_filter(
    samples: &[f32],
    sample_rate: u32,
    mode: VoiceFilterMode,
    seed: u64,
) -> Vec<f32> {
    if matches!(mode, VoiceFilterMode::None) || samples.is_empty() {
        return samples.to_vec();
    }
    let sr = sample_rate.max(8_000) as f32;
    let (hp_hz, lp_hz, drive, static_level) = match mode {
        VoiceFilterMode::Radio => (340.0_f32, 3_100.0_f32, 2.2_f32, 0.008_f32),
        VoiceFilterMode::Telephone => (420.0_f32, 2_750.0_f32, 1.7_f32, 0.003_f32),
        VoiceFilterMode::None => unreachable!(),
    };
    let hp_rc = 1.0 / (TAU * hp_hz);
    let dt = 1.0 / sr;
    let hp_alpha = hp_rc / (hp_rc + dt);
    let lp_alpha = (TAU * lp_hz * dt / (1.0 + TAU * lp_hz * dt)).clamp(0.01, 0.95);

    let mut hp1_y = 0.0_f32;
    let mut hp1_x = 0.0_f32;
    let mut hp2_y = 0.0_f32;
    let mut hp2_x = 0.0_f32;
    let mut lp1 = 0.0_f32;
    let mut lp2 = 0.0_f32;
    let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
    let mut out = Vec::with_capacity(samples.len());

    for &x in samples {
        // 2-stage high-pass removes chest rumble.
        hp1_y = hp_alpha * (hp1_y + x - hp1_x);
        hp1_x = x;
        hp2_y = hp_alpha * (hp2_y + hp1_y - hp2_x);
        hp2_x = hp1_y;

        // 2-stage low-pass narrows treble to communications band.
        lp1 += lp_alpha * (hp2_y - lp1);
        lp2 += lp_alpha * (lp1 - lp2);

        // Gentle soft-clipping + tiny communications floor static.
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let noise = (((state >> 40) as u32) as f32 / 8_388_607.5) - 1.0;
        let shaped = (lp2 * drive).tanh() * 0.85 + noise * static_level;
        out.push(shaped.clamp(-0.98, 0.98));
    }
    out
}

/// Smoothly attenuate `bed` whenever `guide_voice` has active speech energy (sidechain ducking).
pub fn apply_sidechain_ducking(
    bed: &[f32],
    guide_voice: &[f32],
    sample_rate: u32,
    duck_db: f32,
    attack_ms: f32,
    release_ms: f32,
) -> Result<Vec<f32>, AudioError> {
    if !duck_db.is_finite() || !(-48.0..=0.0).contains(&duck_db) {
        return Err(AudioError::Invalid(
            "duck_db must be finite and within -48.0..=0.0 dB".into(),
        ));
    }
    if !attack_ms.is_finite() || !release_ms.is_finite() || attack_ms <= 0.0 || release_ms <= 0.0 {
        return Err(AudioError::Invalid(
            "attack_ms and release_ms must be finite positive values".into(),
        ));
    }
    let sr = sample_rate.max(8_000) as f32;
    let duck_gain = 10.0_f32.powf(duck_db / 20.0);
    let attack_coeff = (-1.0 / (sr * (attack_ms * 0.001))).exp();
    let release_coeff = (-1.0 / (sr * (release_ms * 0.001))).exp();
    let rms_win = ((sr * 0.020) as usize).max(16);

    // Precompute smoothed voice envelope per sample.
    let mut env = 0.0_f32;
    let mut gain_smooth = 1.0_f32;
    let mut out = Vec::with_capacity(bed.len());
    let mut sq_sum = 0.0_f32;

    for (i, &b_sample) in bed.iter().enumerate() {
        let v = guide_voice.get(i).copied().unwrap_or(0.0);
        sq_sum += v * v;
        if i >= rms_win {
            let old = guide_voice.get(i - rms_win).copied().unwrap_or(0.0);
            sq_sum = (sq_sum - old * old).max(0.0);
        }
        let rms = (sq_sum / (i + 1).min(rms_win) as f32).sqrt();
        env = if rms > env {
            env * 0.92 + rms * 0.08
        } else {
            env * 0.995 + rms * 0.005
        };

        // Speech activity gate: smoothly transition from 0.015 (quiet) to 0.045 (active speech).
        let activity = ((env - 0.015) / 0.030).clamp(0.0, 1.0);
        let target_gain = 1.0 - activity * (1.0 - duck_gain);
        let coeff = if target_gain < gain_smooth {
            attack_coeff
        } else {
            release_coeff
        };
        gain_smooth = coeff * gain_smooth + (1.0 - coeff) * target_gain;
        out.push((b_sample * gain_smooth).clamp(-0.99, 0.99));
    }
    Ok(out)
}

/// Mix two mono buffers of matching sample rate with soft peak limiting.
pub fn mix_mono(a: &[f32], gain_a: f32, b: &[f32], gain_b: f32) -> Result<Vec<f32>, AudioError> {
    if !gain_a.is_finite() || !gain_b.is_finite() || gain_a < 0.0 || gain_b < 0.0 {
        return Err(AudioError::Invalid(
            "mix gains must be finite nonnegative numbers".into(),
        ));
    }
    let len = a.len().max(b.len());
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let s =
            a.get(i).copied().unwrap_or(0.0) * gain_a + b.get(i).copied().unwrap_or(0.0) * gain_b;
        let limited = if s.abs() <= 0.90 {
            s
        } else {
            s.signum() * (0.90 + 0.095 * ((s.abs() - 0.90) / 0.10).tanh())
        };
        out.push(limited);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlignedWord {
    pub word: String,
    pub start: f64,
    pub end: f64,
    pub start_sample: u64,
    pub end_sample: u64,
}

/// Align transcript words to actual speech/pause islands detected from a mono PCM waveform.
///
/// Splits the waveform into voiced segments separated by pauses (`>= 90 ms` below adaptive RMS
/// floor), maps punctuation-bounded phrases onto voiced segments proportionally to syllable-like
/// character weights, and produces word-level start/end timestamps ready for karaoke captions.
pub fn align_words_energy(
    samples: &[f32],
    sample_rate: u32,
    transcript: &str,
    start_offset_samples: u64,
) -> Result<Vec<AlignedWord>, AudioError> {
    if sample_rate == 0 || samples.is_empty() {
        return Err(AudioError::Invalid("audio buffer is empty".into()));
    }
    let words: Vec<&str> = transcript.split_whitespace().collect();
    if words.is_empty() {
        return Err(AudioError::Invalid("transcript contains no words".into()));
    }

    let sr = sample_rate as f64;
    let hop = ((sample_rate as usize) / 100).max(16); // 10 ms analysis frames
    let frame_count = samples.len().div_ceil(hop);
    let mut rms_frames = Vec::with_capacity(frame_count);
    let mut peak_rms = 0.0_f32;
    for chunk in samples.chunks(hop) {
        let sum_sq: f32 = chunk.iter().map(|s| s * s).sum();
        let rms = (sum_sq / chunk.len() as f32).sqrt();
        peak_rms = peak_rms.max(rms);
        rms_frames.push(rms);
    }

    let threshold = (peak_rms * 0.075).max(0.008);
    let min_pause_hops = 9_usize; // 90 ms pause separates islands
    let mut islands: Vec<(usize, usize)> = Vec::new();
    let mut in_speech = false;
    let mut seg_start = 0_usize;
    let mut silent_run = 0_usize;

    for (idx, &rms) in rms_frames.iter().enumerate() {
        if rms >= threshold {
            if !in_speech {
                seg_start = idx;
                in_speech = true;
            }
            silent_run = 0;
        } else if in_speech {
            silent_run += 1;
            if silent_run >= min_pause_hops {
                let seg_end = idx + 1 - silent_run;
                if seg_end > seg_start {
                    islands.push((seg_start * hop, (seg_end * hop).min(samples.len())));
                }
                in_speech = false;
                silent_run = 0;
            }
        }
    }
    if in_speech {
        let seg_end = frame_count.saturating_sub(silent_run);
        if seg_end > seg_start {
            islands.push((seg_start * hop, (seg_end * hop).min(samples.len())));
        }
    }
    if islands.is_empty() {
        islands.push((0, samples.len()));
    }

    // Compute cumulative voiced-sample timeline across all speech islands so silence pauses are skipped.
    let island_lengths: Vec<usize> = islands.iter().map(|(s, e)| e - s).collect();
    let total_voiced: usize = island_lengths.iter().sum::<usize>().max(1);

    let weights: Vec<f64> = words
        .iter()
        .map(|w| {
            let core = w.chars().filter(|c| c.is_alphanumeric()).count().max(1) as f64;
            let pause_weight = if w.ends_with(['.', '!', '?']) {
                1.35
            } else if w.ends_with([',', ';', ':']) {
                1.15
            } else {
                1.0
            };
            (core.sqrt() + 0.35 * core) * pause_weight
        })
        .collect();
    let total_weight: f64 = weights.iter().sum::<f64>().max(1.0);

    let map_voiced_pos = |pos: usize| -> usize {
        let mut rem = pos.min(total_voiced);
        for (&(s, _e), &len) in islands.iter().zip(&island_lengths) {
            if rem <= len {
                return s + rem;
            }
            rem -= len;
        }
        islands.last().map_or(samples.len(), |&(_, e)| e)
    };

    let mut aligned = Vec::with_capacity(words.len());
    let mut acc_weight = 0.0_f64;
    for (idx, (&word, &w)) in words.iter().zip(&weights).enumerate() {
        let v_start = ((acc_weight / total_weight) * total_voiced as f64).round() as usize;
        acc_weight += w;
        let v_end = if idx + 1 == words.len() {
            total_voiced
        } else {
            ((acc_weight / total_weight) * total_voiced as f64).round() as usize
        }
        .max(v_start + 1)
        .min(total_voiced);

        let local_s = map_voiced_pos(v_start);
        let local_e = map_voiced_pos(v_end).max(local_s + 1);
        let abs_s = start_offset_samples.saturating_add(local_s as u64);
        let abs_e = start_offset_samples.saturating_add(local_e as u64);
        aligned.push(AlignedWord {
            word: word.to_owned(),
            start: abs_s as f64 / sr,
            end: abs_e as f64 / sr,
            start_sample: abs_s,
            end_sample: abs_e,
        });
    }

    Ok(aligned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_filter_and_sidechain_ducking_stay_bounded() {
        let sr = 24_000_u32;
        let bed: Vec<f32> = (0..24_000)
            .map(|i| (TAU * 110.0 * i as f32 / sr as f32).sin() * 0.5)
            .collect();
        let mut voice = vec![0.0_f32; 24_000];
        for (i, v) in voice[6_000..18_000].iter_mut().enumerate() {
            *v = (TAU * 440.0 * i as f32 / sr as f32).sin() * 0.6;
        }
        let filtered = apply_voice_filter(&voice, sr, VoiceFilterMode::Radio, 7);
        assert_eq!(filtered.len(), voice.len());
        assert!(filtered.iter().all(|v| v.is_finite() && v.abs() <= 1.0));

        let ducked = apply_sidechain_ducking(&bed, &voice, sr, -12.0, 20.0, 120.0).unwrap();
        let quiet_rms: f32 = ducked[1_000..4_000].iter().map(|s| s * s).sum::<f32>() / 3000.0;
        let speech_rms: f32 = ducked[10_000..15_000].iter().map(|s| s * s).sum::<f32>() / 5000.0;
        assert!(speech_rms < quiet_rms * 0.35);
    }

    #[test]
    fn energy_word_aligner_skips_silence_and_orders_words() {
        let sr = 24_000_u32;
        let mut pcm = vec![0.0_f32; 48_000]; // 2.0 s
        for (i, s) in pcm[4_800..19_200].iter_mut().enumerate() {
            *s = (TAU * 320.0 * i as f32 / sr as f32).sin() * 0.5;
        }
        for (i, s) in pcm[28_800..43_200].iter_mut().enumerate() {
            *s = (TAU * 320.0 * i as f32 / sr as f32).sin() * 0.5;
        }
        let words = align_words_energy(&pcm, sr, "Saat uc on dort alarm caldi", 0).unwrap();
        assert_eq!(words.len(), 6);
        assert!(words[0].start >= 0.15);
        for pair in words.windows(2) {
            assert!(pair[0].end <= pair[1].end);
        }
    }
}
