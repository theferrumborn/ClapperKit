//! Deterministic pure-Rust procedural SFX synthesizer for motion graphics and video foley.
//!
//! Generates bounded 16-bit PCM WAV waveforms (`whoosh`, `pop`, `click`, `keystroke`, `chime`,
//! `riser`, `sub_impact`, `tick`) either as single hits or as a sample-accurate frame-synced
//! multi-cue track.

use crate::{AudioError, AudioFormat, AudioLimits, PcmBlock, WavSink, WavStats};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::io::{Seek, Write};

pub const MAX_SFX_DURATION_MS: u32 = 300_000;
pub const MAX_SINGLE_HIT_MS: u32 = 15_000;
pub const MAX_SFX_CUES: usize = 256;
pub const DEFAULT_SFX_SAMPLE_RATE: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SfxPreset {
    Whoosh,
    Pop,
    Click,
    Keystroke,
    Chime,
    Riser,
    SubImpact,
    Tick,
    Footstep,
    Wind,
    Fire,
    Water,
    Impact,
    Creak,
    Retro,
    Coin,
}

impl SfxPreset {
    pub const ALL: &'static [(&'static str, Self)] = &[
        ("whoosh", Self::Whoosh),
        ("pop", Self::Pop),
        ("click", Self::Click),
        ("keystroke", Self::Keystroke),
        ("chime", Self::Chime),
        ("riser", Self::Riser),
        ("sub_impact", Self::SubImpact),
        ("tick", Self::Tick),
        ("footstep", Self::Footstep),
        ("wind", Self::Wind),
        ("fire", Self::Fire),
        ("water", Self::Water),
        ("impact", Self::Impact),
        ("creak", Self::Creak),
        ("retro", Self::Retro),
        ("coin", Self::Coin),
    ];

    pub fn parse(name: &str) -> Result<Self, AudioError> {
        let normalized = name.trim().to_ascii_lowercase().replace('-', "_");
        Self::ALL
            .iter()
            .find(|(id, _)| *id == normalized)
            .map(|(_, preset)| *preset)
            .ok_or_else(|| {
                let choices = Self::ALL
                    .iter()
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>()
                    .join(", ");
                AudioError::Invalid(format!(
                    "unknown SFX preset `{name}`; expected one of: {choices}"
                ))
            })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Whoosh => "whoosh",
            Self::Pop => "pop",
            Self::Click => "click",
            Self::Keystroke => "keystroke",
            Self::Chime => "chime",
            Self::Riser => "riser",
            Self::SubImpact => "sub_impact",
            Self::Tick => "tick",
            Self::Footstep => "footstep",
            Self::Wind => "wind",
            Self::Fire => "fire",
            Self::Water => "water",
            Self::Impact => "impact",
            Self::Creak => "creak",
            Self::Retro => "retro",
            Self::Coin => "coin",
        }
    }

    pub fn default_duration_ms(self) -> u32 {
        match self {
            Self::Whoosh => 360,
            Self::Pop => 130,
            Self::Click => 45,
            Self::Keystroke => 55,
            Self::Chime => 650,
            Self::Riser => 900,
            Self::SubImpact => 520,
            Self::Tick => 40,
            Self::Footstep => 180,
            Self::Wind => 2400,
            Self::Fire => 2400,
            Self::Water => 2400,
            Self::Impact => 320,
            Self::Creak => 680,
            Self::Retro => 220,
            Self::Coin => 340,
        }
    }

    pub fn default_pitch_hz(self) -> f32 {
        match self {
            Self::Whoosh => 420.0,
            Self::Pop => 520.0,
            Self::Click => 1800.0,
            Self::Keystroke => 1250.0,
            Self::Chime => 880.0,
            Self::Riser => 240.0,
            Self::SubImpact => 115.0,
            Self::Tick => 2200.0,
            Self::Footstep => 180.0,
            Self::Wind => 340.0,
            Self::Fire => 160.0,
            Self::Water => 480.0,
            Self::Impact => 95.0,
            Self::Creak => 290.0,
            Self::Retro => 660.0,
            Self::Coin => 2120.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SfxHitSpec {
    pub preset: SfxPreset,
    #[serde(default)]
    pub duration_ms: Option<u32>,
    #[serde(default)]
    pub pitch_hz: Option<f32>,
    #[serde(default = "default_gain")]
    pub gain: f32,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SfxCue {
    pub frame: u64,
    pub preset: SfxPreset,
    #[serde(default)]
    pub duration_ms: Option<u32>,
    #[serde(default)]
    pub pitch_hz: Option<f32>,
    #[serde(default)]
    pub pitch_end_hz: Option<f32>,
    #[serde(default = "default_gain")]
    pub gain: f32,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub pan: Option<f32>,
    #[serde(default)]
    pub distance: Option<f32>,
    #[serde(default)]
    pub reverb: Option<f32>,
    #[serde(default)]
    pub repeat: Option<u32>,
    #[serde(default)]
    pub repeat_gap_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SfxCueSheet {
    #[serde(default = "default_fps")]
    pub fps: f64,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default)]
    pub channels: Option<u16>,
    #[serde(default)]
    pub total_frames: Option<u64>,
    #[serde(default = "default_seed")]
    pub seed: u64,
    pub cues: Vec<SfxCue>,
}

/// Spatial mixing parameters for stereo pan, distance attenuation, and room reverb send.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialMix {
    /// Stereo pan in `[-1.0, 1.0]` (`-1.0` = hard left, `0.0` = center, `1.0` = hard right).
    pub pan: f32,
    /// Virtual source distance in meters (`0.1..=20.0`, `1.0` = reference close mic).
    pub distance: f32,
    /// Wet stereo Schroeder room reverb send in `[0.0, 1.0]`.
    pub reverb: f32,
}

impl Default for SpatialMix {
    fn default() -> Self {
        Self {
            pan: 0.0,
            distance: 1.0,
            reverb: 0.0,
        }
    }
}

fn default_gain() -> f32 {
    0.85
}

fn default_seed() -> u64 {
    1
}

fn default_sample_rate() -> u32 {
    DEFAULT_SFX_SAMPLE_RATE
}

fn default_fps() -> f64 {
    30.0
}

fn validate_sample_rate(sample_rate: u32) -> Result<(), AudioError> {
    if !(8_000..=192_000).contains(&sample_rate) {
        return Err(AudioError::Limit(format!(
            "SFX sample_rate {sample_rate} must be between 8000 and 192000 Hz"
        )));
    }
    Ok(())
}

fn validate_pitch(pitch_hz: f32, sample_rate: u32) -> Result<f32, AudioError> {
    let nyquist = sample_rate as f32 * 0.45;
    if !pitch_hz.is_finite() || pitch_hz < 20.0 || pitch_hz > nyquist {
        return Err(AudioError::Invalid(format!(
            "SFX pitch_hz {pitch_hz} must be finite and within 20..={nyquist:.1} Hz"
        )));
    }
    Ok(pitch_hz)
}

fn validate_gain(gain: f32) -> Result<f32, AudioError> {
    if !gain.is_finite() || !(0.0..=2.0).contains(&gain) {
        return Err(AudioError::Invalid(format!(
            "SFX gain {gain} must be finite and within 0.0..=2.0"
        )));
    }
    Ok(gain)
}

/// Deterministic xorshift64* PRNG yielding floats in `[-1.0, 1.0]`.
struct DeterministicRng(u64);

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        if x == 0 {
            x = 0x2545_f491_4f6c_dd1d;
        }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn next_signed(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        (bits as f32 / 8_388_607.5) - 1.0
    }
}

// The scheduler must reserve exactly the sample count that synthesis returns.
fn hit_samples(spec: &SfxHitSpec) -> Result<usize, AudioError> {
    validate_sample_rate(spec.sample_rate)?;
    let duration_ms = spec
        .duration_ms
        .unwrap_or_else(|| spec.preset.default_duration_ms());
    if duration_ms == 0 || duration_ms > MAX_SINGLE_HIT_MS {
        return Err(AudioError::Limit(format!(
            "SFX duration_ms {duration_ms} must be within 1..={MAX_SINGLE_HIT_MS}"
        )));
    }
    Ok((u64::from(spec.sample_rate) * u64::from(duration_ms) / 1000) as usize)
}

/// Synthesize a single deterministic mono SFX hit in `[-1.0, 1.0]`.
pub fn synthesize_hit(spec: &SfxHitSpec) -> Result<Vec<f32>, AudioError> {
    let total_samples = hit_samples(spec)?;
    let pitch = validate_pitch(
        spec.pitch_hz
            .unwrap_or_else(|| spec.preset.default_pitch_hz()),
        spec.sample_rate,
    )?;
    let gain = validate_gain(spec.gain)?;
    let sr = spec.sample_rate as f32;
    let dur_s = total_samples as f32 / sr;
    let mut rng = DeterministicRng::new(spec.seed);
    let mut out = vec![0.0_f32; total_samples];

    match spec.preset {
        SfxPreset::Whoosh => {
            // Swept 2-pole resonant low-pass noise + soft sub swell.
            let mut lp1 = 0.0_f32;
            let mut lp2 = 0.0_f32;
            let mut phase = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let bell = (std::f32::consts::PI * u).sin().powf(1.35);
                let cutoff = (pitch * (0.35 + 2.8 * bell)).min(sr * 0.42);
                let alpha = (TAU * cutoff / sr).clamp(0.01, 0.92);
                let noise = rng.next_signed();
                lp1 += alpha * (noise - lp1);
                lp2 += alpha * (lp1 - lp2);
                let band = lp1 - lp2;
                let sub_freq = (pitch * 0.25) * (0.7 + 0.6 * bell);
                phase = (phase + TAU * sub_freq / sr) % TAU;
                let val = (band * 2.1 + phase.sin() * 0.22) * bell;
                *sample = soft_limit(val * gain);
            }
        }
        SfxPreset::Pop => {
            let mut phase = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let t = i as f32 / sr;
                let u = i as f32 / total_samples as f32;
                let attack = (u / 0.05).min(1.0);
                let decay = (-t * (11.0 / dur_s.max(0.04))).exp();
                let freq = pitch * (0.42 + 1.35 * (-u * 7.5).exp());
                phase = (phase + TAU * freq / sr) % TAU;
                let body = phase.sin() + 0.25 * (phase * 2.0).sin() * (-u * 10.0).exp();
                *sample = soft_limit(body * attack * decay * gain);
            }
        }
        SfxPreset::Click => {
            let mut prev = 0.0_f32;
            let mut phase = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let env = (-u * 14.0).exp() * (u / 0.03).min(1.0);
                let noise = rng.next_signed();
                let hp = noise - prev * 0.85;
                prev = noise;
                phase = (phase + TAU * pitch * (1.2 - 0.5 * u) / sr) % TAU;
                let val = (phase.sin() * 0.65 + hp * 0.45) * env;
                *sample = soft_limit(val * gain);
            }
        }
        SfxPreset::Keystroke => {
            let jitter = 1.0 + 0.06 * rng.next_signed();
            let base = pitch * jitter;
            let mut lp = 0.0_f32;
            let mut p1 = 0.0_f32;
            let mut p2 = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let transient = (-u * 26.0).exp();
                let bottom_out = if u > 0.22 {
                    (-((u - 0.22) * 18.0)).exp() * 0.55
                } else {
                    0.0
                };
                let noise = rng.next_signed();
                lp += 0.35 * (noise - lp);
                let hp = noise - lp;
                p1 = (p1 + TAU * base / sr) % TAU;
                p2 = (p2 + TAU * (base * 0.48) / sr) % TAU;
                let val = (hp * 0.7 + p1.sin() * 0.45) * transient + p2.sin() * bottom_out * 0.5;
                *sample = soft_limit(val * gain);
            }
        }
        SfxPreset::Coin => {
            // A single tabletop strike. Leave subsequent rebounds to the
            // visual contact clock rather than baking a second hit into it.
            let mut modes = [
                (1.0, 0.43, 0.064),
                (1.57, 0.28, 0.040),
                (2.31, 0.17, 0.023),
                (3.79, 0.095, 0.012),
            ]
            .map(|(ratio, amplitude, decay)| {
                let hz = pitch * ratio;
                let level = if hz <= sr * 0.45 { amplitude } else { 0. };
                (
                    TAU * hz / sr,
                    level,
                    (-1.0_f32 / (sr * decay)).exp(),
                    0.0_f32,
                )
            });
            let mut previous = 0.;
            let mut tap = 1.;
            let tap_decay = (-1.0 / (0.003 * sr)).exp();
            let fade = (0.008 * sr).min(total_samples as f32 * 0.25);
            for (i, sample) in out.iter_mut().enumerate() {
                let noise = rng.next_signed();
                let mut value = (noise - previous) * 0.16 * tap;
                previous = noise;
                tap *= tap_decay;
                for (step, amp, decay, phase) in &mut modes {
                    // Skip out-of-band modes and inaudible tails.
                    if *amp < 1e-10 {
                        continue;
                    }
                    *phase += *step;
                    if *phase >= TAU {
                        *phase -= TAU;
                    }
                    value += *amp * phase.sin();
                    *amp *= *decay;
                }
                let attack = ((i + 1) as f32 / (sr * 0.00025)).min(1.);
                let release = ((total_samples - 1 - i) as f32 / fade).min(1.);
                *sample = soft_limit(value * gain * attack * release);
            }
        }
        SfxPreset::Chime => {
            // Warm harmonic triad/bell partials (1.0, 1.5, 2.0, 3.01) with shimmer decay.
            let ratios = [
                (1.0_f32, 0.58_f32, 4.5_f32),
                (1.5, 0.28, 5.5),
                (2.0, 0.22, 6.8),
                (3.01, 0.12, 9.5),
            ];
            for (i, sample) in out.iter_mut().enumerate() {
                let t = i as f32 / sr;
                let u = i as f32 / total_samples as f32;
                let attack = (t / 0.004).min(1.0);
                let tail_fade = (1.0 - ((u - 0.92) / 0.08).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let mut acc = 0.0_f32;
                for (ratio, amp, rate) in ratios {
                    let env = (-u * rate).exp();
                    acc += (TAU * pitch * ratio * t).sin() * amp * env;
                }
                *sample = soft_limit(acc * attack * tail_fade * gain);
            }
        }
        SfxPreset::Riser => {
            let mut lp = 0.0_f32;
            let mut phase = 0.0_f32;
            let mut sub_phase = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let rise = u * u;
                let tail_cut = (1.0 - ((u - 0.95) / 0.05).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let freq = (pitch * (0.65 + 3.2 * rise)).min(sr * 0.42);
                phase = (phase + TAU * freq / sr) % TAU;
                sub_phase = (sub_phase + TAU * (freq * 0.5) / sr) % TAU;
                let alpha = (0.03 + 0.55 * rise).clamp(0.02, 0.85);
                let noise = rng.next_signed();
                lp += alpha * (noise - lp);
                let val = (phase.sin() * 0.45 + sub_phase.sin() * 0.3 + lp * 0.7)
                    * (0.12 + 0.88 * rise)
                    * tail_cut;
                *sample = soft_limit(val * gain);
            }
        }
        SfxPreset::SubImpact => {
            let mut phase = 0.0_f32;
            let mut lp = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let attack = (u / 0.015).min(1.0);
                let decay = (-u * 5.2).exp();
                let tail_fade = (1.0 - ((u - 0.92) / 0.08).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let freq = (pitch * 0.32) + (pitch * 1.15) * (-u * 12.0).exp();
                phase = (phase + TAU * freq / sr) % TAU;
                let noise = rng.next_signed();
                lp += 0.14 * (noise - lp);
                let punch = lp * (-u * 18.0).exp() * 0.6;
                let sub = (phase.sin() * 1.25).tanh() * 0.85;
                *sample = soft_limit((sub + punch) * attack * decay * tail_fade * gain);
            }
        }
        SfxPreset::Tick => {
            let mut phase = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let env = (-u * 22.0).exp() * (u / 0.02).min(1.0);
                phase = (phase + TAU * pitch / sr) % TAU;
                let val = (phase.sin() + 0.35 * (phase * 2.5).sin()) * env;
                *sample = soft_limit(val * gain);
            }
        }
        SfxPreset::Footstep => {
            // Two-stage heel impact + surface grit/gravel crunch burst.
            let mut phase = 0.0_f32;
            let mut lp1 = 0.0_f32;
            let mut lp2 = 0.0_f32;
            let grit_cut = (pitch * 6.5).min(sr * 0.42);
            let grit_alpha = (TAU * grit_cut / sr).clamp(0.03, 0.90);
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let heel_env = (u / 0.025).min(1.0) * (-u * 14.0).exp();
                let toe_u = ((u - 0.22) / 0.78).max(0.0);
                let toe_env = if u >= 0.22 {
                    (toe_u / 0.06).min(1.0) * (-toe_u * 8.0).exp()
                } else {
                    0.0
                };
                let freq = pitch * (0.55 + 0.85 * (-u * 16.0).exp());
                phase = (phase + TAU * freq / sr) % TAU;
                let thud = phase.sin() * heel_env * 0.65;
                let n = rng.next_signed();
                lp1 += grit_alpha * (n - lp1);
                lp2 += (grit_alpha * 0.35) * (lp1 - lp2);
                let crunch = (lp1 - lp2) * (heel_env * 0.9 + toe_env * 1.15);
                let tail_fade = (1.0 - ((u - 0.88) / 0.12).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                *sample = soft_limit((thud + crunch * 1.65) * tail_fade * gain);
            }
        }
        SfxPreset::Wind => {
            // Modulated bandpass filtered noise with slow gust LFOs.
            let mut lp1 = 0.0_f32;
            let mut lp2 = 0.0_f32;
            let mut sub_lp = 0.0_f32;
            let fade = ((total_samples as f32 * 0.08) as usize).max(1);
            for (i, sample) in out.iter_mut().enumerate() {
                let t = i as f32 / sr;
                let fi = (i as f32 / fade as f32).min(1.0);
                let fo = ((total_samples - 1 - i) as f32 / fade as f32).min(1.0);
                let env = fi * fo;
                let gust =
                    0.55 + 0.30 * (TAU * 0.27 * t).sin() + 0.15 * (TAU * 0.61 * t + 1.2).sin();
                let cut = (pitch * (0.55 + 1.65 * gust)).min(sr * 0.38);
                let a = (TAU * cut / sr).clamp(0.008, 0.85);
                let n = rng.next_signed();
                lp1 += a * (n - lp1);
                lp2 += (a * 0.45) * (lp1 - lp2);
                sub_lp += 0.02 * (n - sub_lp);
                let band = (lp1 - lp2) * 2.4 + sub_lp * 0.45;
                *sample = soft_limit(band * gust * env * gain);
            }
        }
        SfxPreset::Fire => {
            // Warm hearth low-pass roar + deterministic stochastic ember crackle pops.
            let mut roar_lp = 0.0_f32;
            let mut crackle_env = 0.0_f32;
            let mut crackle_hp = 0.0_f32;
            let mut prev_n = 0.0_f32;
            let fade = ((total_samples as f32 * 0.06) as usize).max(1);
            let roar_alpha = (TAU * (pitch * 1.1).min(sr * 0.25) / sr).clamp(0.006, 0.45);
            for (i, sample) in out.iter_mut().enumerate() {
                let t = i as f32 / sr;
                let fi = (i as f32 / fade as f32).min(1.0);
                let fo = ((total_samples - 1 - i) as f32 / fade as f32).min(1.0);
                let env = fi * fo;
                let n = rng.next_signed();
                roar_lp += roar_alpha * (n - roar_lp);
                let flicker = 0.72 + 0.28 * (TAU * 1.9 * t).sin() * (TAU * 0.43 * t + 0.8).cos();
                let roll = rng.next_signed().abs();
                if roll > 0.9975 {
                    crackle_env = (0.55 + 0.45 * rng.next_signed().abs()).min(1.0);
                }
                crackle_hp = 0.82 * (crackle_hp + n - prev_n);
                prev_n = n;
                let crackle = crackle_hp * crackle_env * 1.35;
                crackle_env *= 0.965;
                *sample = soft_limit((roar_lp * 2.1 * flicker + crackle) * env * gain);
            }
        }
        SfxPreset::Water => {
            // Layered stream/surf bandpass swells + subtle resonant droplet pings.
            let mut lp1 = 0.0_f32;
            let mut lp2 = 0.0_f32;
            let mut drop_env = 0.0_f32;
            let mut drop_phase = 0.0_f32;
            let mut drop_freq = pitch * 2.2;
            let fade = ((total_samples as f32 * 0.08) as usize).max(1);
            for (i, sample) in out.iter_mut().enumerate() {
                let t = i as f32 / sr;
                let fi = (i as f32 / fade as f32).min(1.0);
                let fo = ((total_samples - 1 - i) as f32 / fade as f32).min(1.0);
                let env = fi * fo;
                let swell = 0.62 + 0.38 * (TAU * 0.35 * t).sin();
                let cut = (pitch * (0.7 + 1.3 * swell)).min(sr * 0.40);
                let a = (TAU * cut / sr).clamp(0.01, 0.85);
                let n = rng.next_signed();
                lp1 += a * (n - lp1);
                lp2 += (a * 0.5) * (lp1 - lp2);
                if rng.next_signed().abs() > 0.9985 {
                    drop_env = 0.32;
                    drop_freq = (pitch * (1.8 + 1.4 * rng.next_signed().abs())).min(sr * 0.38);
                }
                drop_phase = (drop_phase + TAU * drop_freq / sr) % TAU;
                drop_freq *= 1.00025;
                let drop = drop_phase.sin() * drop_env;
                drop_env *= 0.996;
                *sample = soft_limit(((lp1 - lp2) * 2.2 * swell + drop) * env * gain);
            }
        }
        SfxPreset::Impact => {
            // Punchy body thud + mid debris crunch + crisp transient crack.
            let mut phase = 0.0_f32;
            let mut lp = 0.0_f32;
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let attack = (u / 0.008).min(1.0);
                let tail_fade = (1.0 - ((u - 0.90) / 0.10).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                let freq = pitch * (0.42 + 1.6 * (-u * 18.0).exp());
                phase = (phase + TAU * freq / sr) % TAU;
                let body = (phase.sin() * 1.4).tanh() * (-u * 7.5).exp() * 0.80;
                let n = rng.next_signed();
                lp += 0.28 * (n - lp);
                let crack = n * (-u * 42.0).exp() * 0.65;
                let crunch = lp * (-u * 10.5).exp() * 0.95;
                *sample = soft_limit((body + crack + crunch) * attack * tail_fade * gain);
            }
        }
        SfxPreset::Creak => {
            // Stick-slip FM wood/door groan with irregular pulse cadence.
            let mut carrier = 0.0_f32;
            let mut lp = 0.0_f32;
            let cut = (pitch * 3.2).min(sr * 0.40);
            let a = (TAU * cut / sr).clamp(0.02, 0.85);
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let env = (std::f32::consts::PI * u).sin().powf(0.85);
                let slip_rate = 14.0 + 28.0 * (1.0 - u) + 6.0 * (TAU * 3.1 * u).sin();
                let slip = (0.5 + 0.5 * (TAU * slip_rate * u * dur_s).sin()).powf(3.0);
                let freq = pitch * (0.85 + 0.35 * slip - 0.18 * u);
                carrier = (carrier + TAU * freq / sr) % TAU;
                let raw =
                    (carrier.sin() + 0.5 * (carrier * 2.02).sin() + 0.25 * (carrier * 3.05).sin())
                        * (0.3 + 0.7 * slip);
                lp += a * (raw + rng.next_signed() * 0.08 - lp);
                *sample = soft_limit(lp * env * gain);
            }
        }
        SfxPreset::Retro => {
            // Classic 8-bit square/pulse arpeggio-laser sweep.
            let mut phase = 0.0_f32;
            let steps = [1.0_f32, 1.25, 1.5, 2.0];
            for (i, sample) in out.iter_mut().enumerate() {
                let u = i as f32 / total_samples as f32;
                let step = steps[((u * 4.0) as usize).min(steps.len() - 1)];
                let freq = (pitch * step * (1.0 - 0.35 * u)).clamp(40.0, sr * 0.42);
                phase = (phase + TAU * freq / sr) % TAU;
                let duty = if phase < TAU * 0.25 { 1.0 } else { -1.0 };
                let env = (u / 0.015).min(1.0) * (1.0 - ((u - 0.82) / 0.18).clamp(0.0, 1.0));
                *sample = soft_limit(duty * 0.62 * env * gain);
            }
        }
    }

    Ok(out)
}

/// Apply an optional continuous pitch bend / Doppler sweep to a mono hit (`pitch_start -> pitch_end`).
pub fn apply_pitch_bend(
    samples: &[f32],
    pitch_start_hz: f32,
    pitch_end_hz: f32,
    sample_rate: u32,
) -> Result<Vec<f32>, AudioError> {
    let start = validate_pitch(pitch_start_hz, sample_rate)?;
    let end = validate_pitch(pitch_end_hz, sample_rate)?;
    if samples.len() < 4 || (start - end).abs() < 0.01 {
        return Ok(samples.to_vec());
    }
    let ratio_end = (end / start).clamp(0.25, 4.0);
    let len = samples.len();
    let mut out = vec![0.0_f32; len];
    let mut read_pos = 0.0_f64;
    for (i, dst) in out.iter_mut().enumerate() {
        let u = i as f64 / (len - 1).max(1) as f64;
        let step = 1.0 + (f64::from(ratio_end) - 1.0) * u;
        let idx = read_pos.floor() as usize;
        if idx + 1 >= len {
            break;
        }
        let frac = (read_pos - idx as f64) as f32;
        *dst = samples[idx] * (1.0 - frac) + samples[idx + 1] * frac;
        read_pos += step;
    }
    // Smooth final 8 ms to avoid any truncation click.
    let fade = ((sample_rate as usize * 8) / 1000).min(len / 4).max(1);
    for k in 0..fade {
        let w = (fade - 1 - k) as f32 / fade as f32;
        out[len - fade + k] *= w;
    }
    Ok(out)
}

/// Apply an equal-power tail-over-head crossfade so a mono buffer loops seamlessly without clicks.
pub fn apply_seamless_loop(samples: &mut Vec<f32>) {
    let len = samples.len();
    if len < 32 {
        return;
    }
    let xf = (len / 10).clamp(16, len / 3);
    let body_len = len - xf;
    for i in 0..xf {
        let u = i as f32 / xf as f32;
        let fade_in = (u * std::f32::consts::FRAC_PI_2).sin();
        let fade_out = (u * std::f32::consts::FRAC_PI_2).cos();
        samples[i] = soft_limit(samples[i] * fade_in + samples[body_len + i] * fade_out);
    }
    samples.truncate(body_len);
}

/// Synthesize `1..=32` deterministic variations of an SFX hit with subtle pitch/duration jitter
/// to avoid repetitive "machine-gun" foley.
pub fn synthesize_hit_takes(spec: &SfxHitSpec, takes: u32) -> Result<Vec<Vec<f32>>, AudioError> {
    if !(1..=32).contains(&takes) {
        return Err(AudioError::Limit(format!(
            "SFX takes {takes} must be within 1..=32"
        )));
    }
    // Share variation math with the streaming mixer, including seed order.
    (0..takes)
        .map(|i| synthesize_hit(&take_spec(spec, i)))
        .collect()
}

fn take_spec(spec: &SfxHitSpec, i: u32) -> SfxHitSpec {
    if i == 0 {
        return spec.clone();
    }
    let base_dur = spec
        .duration_ms
        .unwrap_or_else(|| spec.preset.default_duration_ms());
    let base_pitch = spec
        .pitch_hz
        .unwrap_or_else(|| spec.preset.default_pitch_hz());
    let nyquist = spec.sample_rate as f32 * 0.45;
    let take_seed = spec.seed.wrapping_add((i as u64).wrapping_mul(0x9e37_79b9));
    let mut rng = DeterministicRng::new(take_seed ^ 0x517c_c1b7);
    let pitch_scale = 1.0 + rng.next_signed() * 0.06;
    let dur_scale = 1.0 + rng.next_signed() * 0.08;
    let mut varied = spec.clone();
    varied.seed = take_seed;
    varied.pitch_hz = Some((base_pitch * pitch_scale).clamp(20.0, nyquist));
    varied.duration_ms =
        Some(((base_dur as f32 * dur_scale).round() as u32).clamp(1, MAX_SINGLE_HIT_MS));
    varied
}

/// Spatialize a mono buffer into interleaved stereo (`[L, R, ...]`) using equal-power pan,
/// inverse-distance attenuation + air damping, and an optional deterministic Schroeder room reverb.
pub fn spatialize_mono_to_stereo(
    mono: &[f32],
    sample_rate: u32,
    spatial: SpatialMix,
) -> Result<Vec<f32>, AudioError> {
    validate_sample_rate(sample_rate)?;
    if !spatial.pan.is_finite() || !(-1.0..=1.0).contains(&spatial.pan) {
        return Err(AudioError::Invalid(format!(
            "SFX pan {} must be finite and within -1.0..=1.0",
            spatial.pan
        )));
    }
    if !spatial.distance.is_finite() || !(0.1..=20.0).contains(&spatial.distance) {
        return Err(AudioError::Invalid(format!(
            "SFX distance {} must be finite and within 0.1..=20.0",
            spatial.distance
        )));
    }
    if !spatial.reverb.is_finite() || !(0.0..=1.0).contains(&spatial.reverb) {
        return Err(AudioError::Invalid(format!(
            "SFX reverb {} must be finite and within 0.0..=1.0",
            spatial.reverb
        )));
    }
    let atten = 1.0 / (1.0 + (spatial.distance - 1.0).max(0.0) * 0.45);
    let angle = (spatial.pan + 1.0) * 0.5 * std::f32::consts::FRAC_PI_2;
    let gain_l = angle.cos() * atten;
    let gain_r = angle.sin() * atten;
    // High-frequency air absorption at larger distances.
    let air_alpha = (1.0 / (1.0 + (spatial.distance - 1.0).max(0.0) * 0.35)).clamp(0.12, 1.0);
    let mut lp = 0.0_f32;
    // Consume the low-pass output directly, with no second mono allocation.
    let filtered = mono.iter().map(|&s| {
        lp += air_alpha * (s - lp);
        lp
    });

    let mut stereo = Vec::with_capacity(mono.len() * 2);
    if spatial.reverb <= 1e-4 {
        for s in filtered {
            stereo.push(soft_limit(s * gain_l));
            stereo.push(soft_limit(s * gain_r));
        }
        return Ok(stereo);
    }

    // Deterministic 4-comb Schroeder stereo room reverb (23–41 ms prime delays, L/R decorrelated).
    let scale = sample_rate as f32 / 48_000.0;
    let delays_l = [
        (1117.0 * scale) as usize,
        (1361.0 * scale) as usize,
        (1613.0 * scale) as usize,
        (1907.0 * scale) as usize,
    ];
    let delays_r = [
        (1153.0 * scale) as usize,
        (1409.0 * scale) as usize,
        (1663.0 * scale) as usize,
        (1951.0 * scale) as usize,
    ];
    let fb = 0.72_f32;
    let mut combs_l: [Vec<f32>; 4] = std::array::from_fn(|k| vec![0.0; delays_l[k].max(8)]);
    let mut combs_r: [Vec<f32>; 4] = std::array::from_fn(|k| vec![0.0; delays_r[k].max(8)]);
    let mut pos_l = [0_usize; 4];
    let mut pos_r = [0_usize; 4];
    let wet = spatial.reverb * 0.55;
    let dry = 1.0 - spatial.reverb * 0.25;
    for s in filtered {
        let mut wl = 0.0_f32;
        let mut wr = 0.0_f32;
        for k in 0..4 {
            let yl = combs_l[k][pos_l[k]];
            combs_l[k][pos_l[k]] = s * 0.35 + yl * fb;
            pos_l[k] = (pos_l[k] + 1) % combs_l[k].len();
            wl += yl;

            let yr = combs_r[k][pos_r[k]];
            combs_r[k][pos_r[k]] = s * 0.35 + yr * fb;
            pos_r[k] = (pos_r[k] + 1) % combs_r[k].len();
            wr += yr;
        }
        stereo.push(soft_limit(s * gain_l * dry + wl * 0.25 * wet * atten));
        stereo.push(soft_limit(s * gain_r * dry + wr * 0.25 * wet * atten));
    }
    Ok(stereo)
}

/// Mix a frame-timed cue sheet into a single bounded mono PCM timeline.
pub fn synthesize_cue_sheet(sheet: &SfxCueSheet) -> Result<Vec<f32>, AudioError> {
    let (channels, samples) = synthesize_cue_sheet_audio(sheet)?;
    if channels == 1 {
        Ok(samples)
    } else {
        Ok(samples
            .chunks_exact(2)
            .map(|lr| soft_limit(0.5 * (lr[0] + lr[1])))
            .collect())
    }
}

/// Mix a frame-timed cue sheet into either mono (`channels == 1`) or interleaved stereo (`channels == 2`).
/// Automatically upgrades to stereo when `sheet.channels == Some(2)` or any cue specifies `pan` or `reverb`.
pub fn synthesize_cue_sheet_audio(sheet: &SfxCueSheet) -> Result<(u16, Vec<f32>), AudioError> {
    validate_sample_rate(sheet.sample_rate)?;
    if !sheet.fps.is_finite() || sheet.fps <= 0.0 || sheet.fps > 240.0 {
        return Err(AudioError::Invalid(format!(
            "SFX cue sheet fps {} must be finite and within (0, 240]",
            sheet.fps
        )));
    }
    if sheet.cues.is_empty() || sheet.cues.len() > MAX_SFX_CUES {
        return Err(AudioError::Limit(format!(
            "SFX cue sheet must contain 1..={MAX_SFX_CUES} cues"
        )));
    }
    let requested_channels = sheet.channels.unwrap_or(1);
    if requested_channels != 1 && requested_channels != 2 {
        return Err(AudioError::Invalid(format!(
            "SFX cue sheet channels {requested_channels} must be 1 or 2"
        )));
    }
    let stereo = requested_channels == 2
        || sheet
            .cues
            .iter()
            .any(|c| c.pan.is_some() || c.reverb.is_some());
    let channels: u16 = if stereo { 2 } else { 1 };
    let max_frames = ((sheet.sample_rate as u64 * MAX_SFX_DURATION_MS as u64) / 1000) as usize;
    let mut schedule = Vec::with_capacity(sheet.cues.len());
    let mut needed_frames = sheet
        .total_frames
        .map(|frames| ((frames as f64 / sheet.fps) * sheet.sample_rate as f64).ceil() as usize)
        .unwrap_or(0);

    for (idx, cue) in sheet.cues.iter().enumerate() {
        let base_start =
            ((cue.frame as f64 / sheet.fps) * sheet.sample_rate as f64).round() as usize;
        let repeats = cue.repeat.unwrap_or(1);
        if !(1..=32).contains(&repeats) {
            return Err(AudioError::Limit(format!(
                "SFX cue repeat {repeats} must be within 1..=32"
            )));
        }
        let gap_frames = ((sheet.sample_rate as u64 * u64::from(cue.repeat_gap_ms.unwrap_or(180)))
            / 1000) as usize;
        let base_spec = SfxHitSpec {
            preset: cue.preset,
            duration_ms: cue.duration_ms,
            pitch_hz: cue.pitch_hz,
            gain: cue.gain,
            seed: cue
                .seed
                .unwrap_or_else(|| sheet.seed.wrapping_add(idx as u64 + 1)),
            sample_rate: sheet.sample_rate,
        };
        validate_pitch(
            base_spec
                .pitch_hz
                .unwrap_or_else(|| cue.preset.default_pitch_hz()),
            sheet.sample_rate,
        )?;
        let spatial = SpatialMix {
            pan: cue.pan.unwrap_or(0.0),
            distance: cue.distance.unwrap_or(1.0),
            reverb: cue.reverb.unwrap_or(0.0),
        };
        for rep in 0..repeats {
            let spec = take_spec(&base_spec, rep);
            let clip_frames = hit_samples(&spec)?;
            let start_frame = base_start
                .checked_add((rep as usize).saturating_mul(gap_frames))
                .ok_or(AudioError::Overflow)?;
            let end = start_frame
                .checked_add(clip_frames)
                .ok_or(AudioError::Overflow)?;
            if end > max_frames {
                return Err(AudioError::Limit(format!(
                    "SFX cue sheet exceeds the {} s output duration cap",
                    MAX_SFX_DURATION_MS / 1000
                )));
            }
            needed_frames = needed_frames.max(end);
            schedule.push((start_frame, spec, spatial, idx));
        }
    }
    if needed_frames == 0 || needed_frames > max_frames {
        return Err(AudioError::Limit(format!(
            "SFX cue sheet total length exceeds the {} s cap",
            MAX_SFX_DURATION_MS / 1000
        )));
    }

    let stride = channels as usize;
    let mut mix = vec![0.0_f32; needed_frames * stride];
    // Preserve summation order and release each take before rendering the next.
    for (start_frame, spec, spatial, idx) in schedule {
        let mut hit = synthesize_hit(&spec)?;
        let cue = &sheet.cues[idx];
        if let Some(end_hz) = cue.pitch_end_hz {
            let start_hz = cue
                .pitch_hz
                .unwrap_or_else(|| cue.preset.default_pitch_hz());
            hit = apply_pitch_bend(&hit, start_hz, end_hz, sheet.sample_rate)?;
        }
        let payload = if stereo {
            spatialize_mono_to_stereo(&hit, sheet.sample_rate, spatial)?
        } else {
            hit
        };
        let base = start_frame * stride;
        for (offset, val) in payload.into_iter().enumerate() {
            mix[base + offset] += val;
        }
    }
    for sample in &mut mix {
        *sample = soft_limit(*sample);
    }
    Ok((channels, mix))
}

/// Write mono or stereo interleaved float samples into a 16-bit PCM WAV stream using `WavSink`.
pub fn write_wav<W: Write + Seek>(
    writer: W,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) -> Result<WavStats, AudioError> {
    validate_sample_rate(sample_rate)?;
    if channels != 1 && channels != 2 {
        return Err(AudioError::Invalid(format!(
            "WAV channels {channels} must be 1 or 2"
        )));
    }
    let stride = channels as usize;
    if !samples.len().is_multiple_of(stride) {
        return Err(AudioError::Invalid(
            "interleaved WAV buffer length must be a multiple of channels".into(),
        ));
    }
    let limits = AudioLimits::default();
    let format = AudioFormat {
        sample_rate,
        channels,
    };
    let mut sink = WavSink::new(writer, format, &limits)?;
    let chunk_frames = limits.max_block_frames.min(4096);
    let mut start = 0_u64;
    for chunk in samples.chunks(chunk_frames * stride) {
        let frames = (chunk.len() / stride) as u64;
        let block = PcmBlock::new(start, format, chunk.to_vec(), &limits)?;
        sink.write_block(&block)?;
        start = start.checked_add(frames).ok_or(AudioError::Overflow)?;
    }
    sink.finalize()
}

/// Write mono float samples into a 16-bit PCM WAV stream using the engine's `WavSink`.
pub fn write_mono_wav<W: Write + Seek>(
    writer: W,
    sample_rate: u32,
    samples: &[f32],
) -> Result<WavStats, AudioError> {
    write_wav(writer, sample_rate, 1, samples)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbientBedStyle {
    TensionDrone,
    TechPulse,
    WarmAmbient,
    DeepSub,
}

impl AmbientBedStyle {
    pub const ALL: &'static [(&'static str, Self)] = &[
        ("tension_drone", Self::TensionDrone),
        ("tech_pulse", Self::TechPulse),
        ("warm_ambient", Self::WarmAmbient),
        ("deep_sub", Self::DeepSub),
    ];

    pub fn parse(name: &str) -> Result<Self, AudioError> {
        let normalized = name.trim().to_ascii_lowercase().replace('-', "_");
        Self::ALL
            .iter()
            .find(|(id, _)| *id == normalized)
            .map(|(_, style)| *style)
            .ok_or_else(|| {
                let choices = Self::ALL
                    .iter()
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>()
                    .join(", ");
                AudioError::Invalid(format!(
                    "unknown ambient bed style `{name}`; expected one of: {choices}"
                ))
            })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TensionDrone => "tension_drone",
            Self::TechPulse => "tech_pulse",
            Self::WarmAmbient => "warm_ambient",
            Self::DeepSub => "deep_sub",
        }
    }

    pub fn default_pitch_hz(self) -> f32 {
        match self {
            Self::TensionDrone => 55.0,
            Self::TechPulse => 110.0,
            Self::WarmAmbient => 130.81,
            Self::DeepSub => 43.65,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmbientBedSpec {
    pub style: AmbientBedStyle,
    pub duration_ms: u32,
    #[serde(default)]
    pub pitch_hz: Option<f32>,
    #[serde(default = "default_bed_gain")]
    pub gain: f32,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
}

fn default_bed_gain() -> f32 {
    0.35
}

/// Synthesize a continuous procedural ambient music / documentary tension bed (up to 300 s).
pub fn synthesize_ambient_bed(spec: &AmbientBedSpec) -> Result<Vec<f32>, AudioError> {
    validate_sample_rate(spec.sample_rate)?;
    if spec.duration_ms < 250 || spec.duration_ms > MAX_SFX_DURATION_MS {
        return Err(AudioError::Limit(format!(
            "ambient bed duration_ms {} must be within 250..={MAX_SFX_DURATION_MS}",
            spec.duration_ms
        )));
    }
    let root_hz = validate_pitch(
        spec.pitch_hz
            .unwrap_or_else(|| spec.style.default_pitch_hz()),
        spec.sample_rate,
    )?;
    let gain = validate_gain(spec.gain)?;
    let total_samples =
        ((spec.sample_rate as u64 * spec.duration_ms as u64) / 1000).max(1) as usize;
    let sr = spec.sample_rate as f32;
    let fade_samples = ((sr * 0.65) as usize).min(total_samples / 4).max(1);
    let mut rng = DeterministicRng::new(spec.seed ^ 0xA5A5_5A5A);
    let mut out = vec![0.0_f32; total_samples];

    let mut lp1 = 0.0_f32;
    let mut lp2 = 0.0_f32;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / sr;
        let fade_in = (i as f32 / fade_samples as f32).min(1.0);
        let fade_out = ((total_samples - 1 - i) as f32 / fade_samples as f32).min(1.0);
        let env = fade_in * fade_out;

        let raw = match spec.style {
            AmbientBedStyle::TensionDrone => {
                // Dark detuned minor-fifth drone + slow breathing LFO + subtle 1 Hz heartbeat.
                let lfo = 0.5 + 0.5 * (TAU * 0.09 * t).sin();
                let beat = (-(t.fract() * 7.5)).exp() * 0.28;
                let osc = (TAU * root_hz * t).sin() * 0.52
                    + (TAU * (root_hz * 1.006) * t).sin() * 0.32
                    + (TAU * (root_hz * 1.498) * t).sin() * 0.24
                    + (TAU * (root_hz * 2.378) * t).sin() * 0.14 * lfo;
                let air = rng.next_signed() * 0.06;
                let cutoff = (140.0 + 380.0 * lfo).min(sr * 0.35);
                let alpha = (TAU * cutoff / sr).clamp(0.005, 0.75);
                lp1 += alpha * (osc + air - lp1);
                lp2 += alpha * (lp1 - lp2);
                lp2 * 1.35 + (TAU * root_hz * t).sin() * beat
            }
            AmbientBedStyle::TechPulse => {
                // Crisp 120 BPM (0.5 s) rhythmic arpeggio pulse + subtle warm pad.
                let step = (t * 2.0) as usize;
                let step_u = (t * 2.0).fract();
                let ratios = [1.0_f32, 1.189, 1.498, 1.782, 1.498, 1.189];
                let r = ratios[step % ratios.len()];
                let pluck_env = (-step_u * 8.5).exp() * (step_u / 0.015).min(1.0);
                let pluck = (TAU * root_hz * 2.0 * r * t).sin() * 0.36 * pluck_env;
                let pad =
                    (TAU * root_hz * t).sin() * 0.34 + (TAU * (root_hz * 1.5) * t).sin() * 0.22;
                let cutoff = (260.0 + 240.0 * (0.5 + 0.5 * (TAU * 0.12 * t).sin())).min(sr * 0.35);
                let alpha = (TAU * cutoff / sr).clamp(0.01, 0.8);
                lp1 += alpha * (pad + pluck - lp1);
                lp1 * 1.2
            }
            AmbientBedStyle::WarmAmbient => {
                // Lush major-9th drifting harmonic chord pad.
                let lfo1 = 0.5 + 0.5 * (TAU * 0.07 * t).sin();
                let lfo2 = 0.5 + 0.5 * (TAU * 0.11 * t + 1.4).sin();
                let chord = (TAU * root_hz * t).sin() * 0.36
                    + (TAU * (root_hz * 1.25) * t).sin() * 0.26 * (0.6 + 0.4 * lfo1)
                    + (TAU * (root_hz * 1.5) * t).sin() * 0.24
                    + (TAU * (root_hz * 2.25) * t).sin() * 0.16 * (0.5 + 0.5 * lfo2);
                let alpha = (TAU * (240.0 + 360.0 * lfo1) / sr).clamp(0.01, 0.75);
                lp1 += alpha * (chord - lp1);
                lp1 * 1.25
            }
            AmbientBedStyle::DeepSub => {
                // Ultra-clean sub-bass swell with slow harmonic overtone drift.
                let lfo = 0.5 + 0.5 * (TAU * 0.06 * t).sin();
                (TAU * root_hz * t).sin() * 0.68
                    + (TAU * (root_hz * 2.0) * t).sin() * 0.22 * lfo
                    + (TAU * (root_hz * 3.0) * t).sin() * 0.08 * (1.0 - lfo)
            }
        };

        *sample = soft_limit(raw * env * gain);
    }

    Ok(out)
}

fn soft_limit(sample: f32) -> f32 {
    if !sample.is_finite() {
        return 0.0;
    }
    if sample.abs() <= 0.90 {
        sample
    } else {
        let sign = sample.signum();
        let excess = (sample.abs() - 0.90) / 0.10;
        sign * (0.90 + 0.095 * excess.tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn coin_strike_starts_on_contact_and_fades_to_zero() {
        for rate in [8000, 44100, 48000, 192000] {
            let sheet: SfxCueSheet = serde_json::from_value(serde_json::json!({
                "fps":30,"sample_rate":rate,"channels":2,"total_frames":30,
                "cues":[{"preset":"coin","frame":9,"pan":-0.4,"seed":7}]
            }))
            .unwrap();
            let (channels, audio) = synthesize_cue_sheet_audio(&sheet).unwrap();
            let start = rate * 9 / 30 * 2;
            let end = start + rate * 340 / 1000 * 2;
            assert_eq!(channels, 2);
            assert_eq!(audio.len(), rate * 2);
            assert!(audio[..start].iter().all(|s| *s == 0.));
            assert!(audio[start].abs() > 1. / 32768.);
            assert!(audio[end - 2..].iter().all(|s| *s == 0.));
            assert_eq!(audio, synthesize_cue_sheet_audio(&sheet).unwrap().1);
        }
    }

    #[test]
    fn cue_repeats_match_independent_takes_with_overlap_and_bend() {
        let sheet: SfxCueSheet = serde_json::from_value(serde_json::json!({
            "fps":60,"sample_rate":48000,
            "cues":[{"preset":"coin","frame":7,"pitch_end_hz":1600,"repeat":4,
                     "repeat_gap_ms":45,"seed":13,"gain":0.75,"pan":0.3,"reverb":0.2}]
        }))
        .unwrap();
        let takes = synthesize_hit_takes(
            &SfxHitSpec {
                preset: SfxPreset::Coin,
                sample_rate: 48000,
                seed: 13,
                pitch_hz: None,
                duration_ms: None,
                gain: 0.75,
            },
            4,
        )
        .unwrap();
        let mut reference = Vec::new();
        for (i, samples) in takes.into_iter().enumerate() {
            let bent = apply_pitch_bend(&samples, 2120., 1600., 48000).unwrap();
            let stereo = spatialize_mono_to_stereo(
                &bent,
                48000,
                SpatialMix {
                    pan: 0.3,
                    distance: 1.,
                    reverb: 0.2,
                },
            )
            .unwrap();
            let start = (7 * 800 + i * 2160) * 2;
            reference.resize(reference.len().max(start + stereo.len()), 0.);
            for (dst, src) in reference[start..].iter_mut().zip(stereo) {
                *dst += src;
            }
        }
        let (_, actual) = synthesize_cue_sheet_audio(&sheet).unwrap();
        assert!(actual.into_iter().eq(reference.into_iter().map(soft_limit)));
    }

    #[test]
    fn all_presets_synthesize_finite_bounded_audio() {
        for (name, preset) in SfxPreset::ALL {
            assert_eq!(SfxPreset::parse(name).unwrap(), *preset);
            let samples = synthesize_hit(&SfxHitSpec {
                preset: *preset,
                duration_ms: None,
                pitch_hz: None,
                gain: 0.85,
                seed: 7,
                sample_rate: 48_000,
            })
            .unwrap();
            assert!(!samples.is_empty(), "{name} must produce samples");
            let peak = samples.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            assert!(
                peak > 0.05 && peak <= 1.0,
                "{name} peak out of range: {peak}"
            );
            assert!(samples.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn cue_sheet_mixes_and_writes_valid_wav() {
        let sheet = SfxCueSheet {
            fps: 30.0,
            sample_rate: 48_000,
            channels: None,
            total_frames: Some(60),
            seed: 42,
            cues: vec![
                SfxCue {
                    frame: 0,
                    preset: SfxPreset::Whoosh,
                    duration_ms: Some(300),
                    pitch_hz: None,
                    pitch_end_hz: None,
                    gain: 0.8,
                    seed: None,
                    pan: None,
                    distance: None,
                    reverb: None,
                    repeat: None,
                    repeat_gap_ms: None,
                },
                SfxCue {
                    frame: 15,
                    preset: SfxPreset::Pop,
                    duration_ms: Some(120),
                    pitch_hz: Some(600.0),
                    pitch_end_hz: None,
                    gain: 0.9,
                    seed: None,
                    pan: None,
                    distance: None,
                    reverb: None,
                    repeat: None,
                    repeat_gap_ms: None,
                },
                SfxCue {
                    frame: 30,
                    preset: SfxPreset::Chime,
                    duration_ms: Some(450),
                    pitch_hz: None,
                    pitch_end_hz: None,
                    gain: 0.75,
                    seed: None,
                    pan: None,
                    distance: None,
                    reverb: None,
                    repeat: None,
                    repeat_gap_ms: None,
                },
            ],
        };
        let samples = synthesize_cue_sheet(&sheet).unwrap();
        assert_eq!(samples.len(), 96_000);
        let mut cursor = Cursor::new(Vec::new());
        let stats = write_mono_wav(&mut cursor, 48_000, &samples).unwrap();
        assert_eq!(stats.sample_frames, 96_000);
        assert!(cursor.into_inner().starts_with(b"RIFF"));
    }

    #[test]
    fn foley_takes_seamless_loop_and_stereo_spatial_mix_work() {
        let spec = SfxHitSpec {
            preset: SfxPreset::Footstep,
            duration_ms: Some(180),
            pitch_hz: Some(190.0),
            gain: 0.85,
            seed: 11,
            sample_rate: 48_000,
        };
        let takes = synthesize_hit_takes(&spec, 4).unwrap();
        assert_eq!(takes.len(), 4);
        assert_ne!(takes[0], takes[1]);
        assert_ne!(takes[1], takes[2]);

        let mut wind = synthesize_hit(&SfxHitSpec {
            preset: SfxPreset::Wind,
            duration_ms: Some(1200),
            pitch_hz: None,
            gain: 0.7,
            seed: 5,
            sample_rate: 48_000,
        })
        .unwrap();
        let before_len = wind.len();
        apply_seamless_loop(&mut wind);
        assert!(wind.len() < before_len);
        assert!((wind[0] - wind[wind.len() - 1]).abs() < 0.25);

        let stereo = spatialize_mono_to_stereo(
            &takes[0],
            48_000,
            SpatialMix {
                pan: -0.8,
                distance: 2.0,
                reverb: 0.4,
            },
        )
        .unwrap();
        assert_eq!(stereo.len(), takes[0].len() * 2);
        let energy_l: f32 = stereo.chunks_exact(2).map(|lr| lr[0] * lr[0]).sum();
        let energy_r: f32 = stereo.chunks_exact(2).map(|lr| lr[1] * lr[1]).sum();
        assert!(
            energy_l > energy_r * 2.0,
            "hard-left pan must favor L channel"
        );
        let mut cursor = Cursor::new(Vec::new());
        let stats = write_wav(&mut cursor, 48_000, 2, &stereo).unwrap();
        assert_eq!(stats.sample_frames, takes[0].len() as u64);
    }
}
