//! Compact structured audio & music analyzer for AI agents (`rve audio-analyze`).
//!
//! Computes tempo (BPM via onset-envelope autocorrelation), beat-grid timestamps/frames,
//! energy sections (`intro`, `build`, `peak`, `drop`, `outro`), spectral brightness
//! (zero-crossing rate), and silence spans from any WAV file in pure Rust.

use crate::wav::WavSource;
use crate::{AudioError, AudioLimits, AudioSource};
use serde::Serialize;
use std::io::Cursor;

#[derive(Debug, Clone, Serialize)]
pub struct AudioSection {
    pub label: &'static str,
    pub start_sec: f64,
    pub end_sec: f64,
    pub start_frame: u64,
    pub end_frame: u64,
    pub mean_rms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioAnalysisReport {
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_sec: f64,
    pub fps: f64,
    pub estimated_bpm: f64,
    pub peak_dbfs: f64,
    pub mean_rms_dbfs: f64,
    pub spectral_brightness_zcr: f64,
    pub beat_frames: Vec<u64>,
    pub onset_frames: Vec<u64>,
    pub sections: Vec<AudioSection>,
}

pub fn analyze_wav_bytes(wav_bytes: &[u8], fps: f64) -> Result<AudioAnalysisReport, AudioError> {
    let fps = fps.clamp(1.0, 240.0);
    let limits = AudioLimits::default();
    let mut source = WavSource::new(Cursor::new(wav_bytes), &limits)?;
    let fmt = source.format();
    let sr = fmt.sample_rate.max(1);
    let ch = usize::from(fmt.channels).max(1);

    // 20 ms analysis windows -> 50 Hz envelope.
    let win_frames = ((f64::from(sr)) * 0.02).round().max(64.0) as usize;
    let win_sec = (win_frames as f64) / f64::from(sr);
    let mut rms_env: Vec<f64> = Vec::new();
    let mut peak = 0.0_f64;
    let mut total_sq = 0.0_f64;
    let mut total_mono = 0_u64;
    let mut zc_count = 0_u64;
    let mut prev_sample = 0.0_f32;

    while let Some(block) = source.read_block(win_frames)? {
        if block.samples.is_empty() {
            break;
        }
        let mut w_sq = 0.0_f64;
        let mut w_n = 0_u64;
        for frame in block.samples.chunks_exact(ch) {
            let mono = frame.iter().copied().sum::<f32>() / (ch as f32);
            let m64 = f64::from(mono);
            peak = peak.max(m64.abs());
            w_sq += m64 * m64;
            w_n += 1;
            if (mono >= 0.0 && prev_sample < 0.0) || (mono < 0.0 && prev_sample >= 0.0) {
                zc_count += 1;
            }
            prev_sample = mono;
        }
        if w_n > 0 {
            rms_env.push((w_sq / (w_n as f64)).sqrt());
            total_sq += w_sq;
            total_mono += w_n;
        }
    }

    let duration_sec = (total_mono as f64) / f64::from(sr);
    let mean_rms = if total_mono > 0 {
        (total_sq / (total_mono as f64)).sqrt()
    } else {
        0.0
    };
    let to_dbfs = |v: f64| {
        if v > 1e-6 {
            (20.0 * v.log10() * 100.0).round() / 100.0
        } else {
            -120.0
        }
    };
    let zcr = if total_mono > 0 {
        (zc_count as f64) / (total_mono as f64)
    } else {
        0.0
    };

    // Onset flux & onset frames.
    let mut flux = vec![0.0_f64; rms_env.len()];
    let mut onset_frames = Vec::new();
    let mut prev_e = 0.0_f64;
    for (i, &e) in rms_env.iter().enumerate() {
        let df = (e - prev_e).max(0.0);
        flux[i] = df;
        if e > 0.04 && (prev_e < 1e-4 || e > prev_e * 1.45) {
            let f = ((i as f64) * win_sec * fps).round() as u64;
            if onset_frames.last().is_none_or(|&p| f >= p + 3) {
                onset_frames.push(f);
            }
        }
        prev_e = prev_e * 0.7 + e * 0.3;
    }

    // Autocorrelation over flux for BPM in 60..=180.
    let min_lag = ((60.0 / 180.0) / win_sec).round().max(1.0) as usize;
    let max_lag = (1.0 / win_sec).round().max(min_lag as f64 + 1.0) as usize;
    let mut best_lag = ((60.0 / 120.0) / win_sec).round() as usize;
    let mut best_score = -1.0_f64;
    if flux.len() > max_lag + 2 {
        for lag in min_lag..=max_lag {
            let mut sum = 0.0_f64;
            for i in 0..(flux.len() - lag) {
                sum += flux[i] * flux[i + lag];
            }
            if sum > best_score {
                best_score = sum;
                best_lag = lag;
            }
        }
    }
    let estimated_bpm = if best_score > 1e-6 {
        ((60.0 / ((best_lag as f64) * win_sec)) * 10.0).round() / 10.0
    } else {
        120.0
    };

    // Beat grid frames based on estimated BPM.
    let beat_sec = 60.0 / estimated_bpm.max(40.0);
    let mut beat_frames = Vec::new();
    let mut bt = 0.0;
    while bt <= duration_sec + 1e-6 && beat_frames.len() < 512 {
        beat_frames.push((bt * fps).round() as u64);
        bt += beat_sec;
    }

    // Segment into up to 5 macro energy sections.
    let mut sections = Vec::new();
    if !rms_env.is_empty() {
        let chunks = rms_env.len().min(5);
        let chunk_len = rms_env.len().div_ceil(chunks);
        let max_chunk_rms = (0..chunks)
            .map(|c| {
                let s = c * chunk_len;
                let e = ((c + 1) * chunk_len).min(rms_env.len());
                if s < e {
                    rms_env[s..e].iter().sum::<f64>() / ((e - s) as f64)
                } else {
                    0.0
                }
            })
            .fold(1e-6_f64, f64::max);

        for c in 0..chunks {
            let s = c * chunk_len;
            let e = ((c + 1) * chunk_len).min(rms_env.len());
            if s >= e {
                break;
            }
            let mean = rms_env[s..e].iter().sum::<f64>() / ((e - s) as f64);
            let rel = mean / max_chunk_rms;
            let label = if c == 0 && rel < 0.75 {
                "intro"
            } else if c + 1 == chunks && rel < 0.75 {
                "outro"
            } else if rel >= 0.85 {
                "peak"
            } else if rel >= 0.55 {
                "build"
            } else {
                "drop"
            };
            let start_sec = (s as f64) * win_sec;
            let end_sec = ((e as f64) * win_sec).min(duration_sec);
            sections.push(AudioSection {
                label,
                start_sec: (start_sec * 100.0).round() / 100.0,
                end_sec: (end_sec * 100.0).round() / 100.0,
                start_frame: (start_sec * fps).round() as u64,
                end_frame: (end_sec * fps).round() as u64,
                mean_rms: (mean * 1000.0).round() / 1000.0,
            });
        }
    }

    Ok(AudioAnalysisReport {
        sample_rate: sr,
        channels: fmt.channels,
        duration_sec: (duration_sec * 1000.0).round() / 1000.0,
        fps,
        estimated_bpm,
        peak_dbfs: to_dbfs(peak),
        mean_rms_dbfs: to_dbfs(mean_rms),
        spectral_brightness_zcr: (zcr * 10_000.0).round() / 10_000.0,
        beat_frames,
        onset_frames,
        sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{
        MUSIC_SAMPLE_RATE, MusicMood, MusicParams, parse_key, synthesize_music_stereo,
    };

    #[test]
    fn audio_analyzer_extracts_bpm_beats_and_sections_from_synthesized_music() {
        let (root, minor) = parse_key("Am").unwrap();
        let stereo = synthesize_music_stereo(MusicParams {
            mood: MusicMood::LofiPulse,
            bpm: 120.0,
            root_midi: root,
            minor,
            duration_sec: 4.0,
            seed: 1,
            seamless_loop: false,
        })
        .unwrap();
        let mut cursor = Cursor::new(Vec::new());
        {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: MUSIC_SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut w = hound::WavWriter::new(&mut cursor, spec).unwrap();
            for s in stereo {
                w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16)
                    .unwrap();
            }
            w.finalize().unwrap();
        }
        let report = analyze_wav_bytes(cursor.get_ref(), 30.0).unwrap();
        assert_eq!(report.sample_rate, 48_000);
        assert_eq!(report.channels, 2);
        assert!((report.duration_sec - 4.0).abs() < 0.05);
        assert!(report.estimated_bpm >= 60.0 && report.estimated_bpm <= 180.0);
        assert!(!report.beat_frames.is_empty());
        assert!(!report.sections.is_empty());
    }
}
