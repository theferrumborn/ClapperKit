//! Deterministic pure-Rust procedural background music synthesizer (`rve music-synth`).
//!
//! Synthesizes royalty-free 48 kHz stereo PCM music beds from chord progressions,
//! BPM tempo grids, musical keys, and 5 mood presets (`ambient_pad`, `lofi_pulse`,
//! `cinematic_drone`, `tech_arp`, `tension_ostinato`) with optional equal-power
//! seamless looping and zero external audio samples.

use std::f64::consts::TAU;

pub const MUSIC_SAMPLE_RATE: u32 = 48_000;
const MAX_DURATION_SEC: f64 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicMood {
    AmbientPad,
    LofiPulse,
    CinematicDrone,
    TechArp,
    TensionOstinato,
}

impl MusicMood {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ambient_pad" => Ok(Self::AmbientPad),
            "lofi_pulse" => Ok(Self::LofiPulse),
            "cinematic_drone" => Ok(Self::CinematicDrone),
            "tech_arp" => Ok(Self::TechArp),
            "tension_ostinato" => Ok(Self::TensionOstinato),
            other => Err(format!(
                "unsupported music mood `{other}` (expected ambient_pad, lofi_pulse, cinematic_drone, tech_arp, tension_ostinato)"
            )),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::AmbientPad => "ambient_pad",
            Self::LofiPulse => "lofi_pulse",
            Self::CinematicDrone => "cinematic_drone",
            Self::TechArp => "tech_arp",
            Self::TensionOstinato => "tension_ostinato",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MusicParams {
    pub mood: MusicMood,
    pub bpm: f64,
    pub root_midi: i32,
    pub minor: bool,
    pub duration_sec: f64,
    pub seed: u64,
    pub seamless_loop: bool,
}

pub fn parse_key(key: &str) -> Result<(i32, bool), String> {
    match key.trim() {
        "C" => Ok((48, false)),
        "Cm" => Ok((48, true)),
        "D" => Ok((50, false)),
        "Dm" => Ok((50, true)),
        "E" => Ok((52, false)),
        "Em" => Ok((52, true)),
        "F" => Ok((53, false)),
        "Fm" => Ok((53, true)),
        "G" => Ok((55, false)),
        "Gm" => Ok((55, true)),
        "A" => Ok((57, false)),
        "Am" => Ok((57, true)),
        other => Err(format!(
            "unsupported key `{other}` (expected C, Cm, D, Dm, E, Em, F, Fm, G, Gm, A, Am)"
        )),
    }
}

fn midi_hz(midi: f64) -> f64 {
    440.0 * 2.0_f64.powf((midi - 69.0) / 12.0)
}

fn soft_clip(x: f64) -> f64 {
    (x * 0.85).tanh()
}

/// Synthesize interleaved stereo f32 PCM at 48 kHz.
pub fn synthesize_music_stereo(params: MusicParams) -> Result<Vec<f32>, String> {
    if !params.bpm.is_finite() || !(40.0..=220.0).contains(&params.bpm) {
        return Err("bpm must be in 40..=220".into());
    }
    if !params.duration_sec.is_finite() || !(0.5..=MAX_DURATION_SEC).contains(&params.duration_sec)
    {
        return Err(format!("duration_sec must be in 0.5..={MAX_DURATION_SEC}"));
    }

    let sr = f64::from(MUSIC_SAMPLE_RATE);
    let total_frames = (params.duration_sec * sr).round() as usize;
    let beat_sec = 60.0 / params.bpm;
    let bar_sec = beat_sec * 4.0;

    // 4-bar chord progressions in semitone offsets from root.
    let prog: [[i32; 4]; 4] = if params.minor {
        // i - VI - III - VII
        [[0, 3, 7, 12], [-4, 0, 3, 8], [3, 7, 10, 15], [-2, 2, 5, 10]]
    } else {
        // I - V - vi - IV
        [[0, 4, 7, 12], [-5, -1, 2, 7], [-3, 0, 4, 9], [-7, -3, 0, 5]]
    };

    let seed_phase = ((params.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f64) * 1e-6;
    let mut stereo = vec![0.0_f32; total_frames * 2];

    for i in 0..total_frames {
        let t = (i as f64) / sr;
        let bar_idx = ((t / bar_sec).floor() as usize) % prog.len();
        let chord = prog[bar_idx];
        let beat_pos = (t / beat_sec).fract();
        let sixteenth_idx = ((t / (beat_sec * 0.25)).floor() as usize) % 4;
        let sixteenth_pos = (t / (beat_sec * 0.25)).fract();

        let (mut left, mut right) = (0.0_f64, 0.0_f64);

        match params.mood {
            MusicMood::AmbientPad => {
                let lfo = 0.5 + 0.5 * (TAU * 0.18 * t + seed_phase).sin();
                for (vi, &semi) in chord.iter().enumerate() {
                    let f = midi_hz(f64::from(params.root_midi + semi));
                    let detune = 1.0 + ((vi as f64) - 1.5) * 0.0022;
                    let w1 = (TAU * f * detune * t).sin();
                    let w2 = (TAU * f * 2.0 * t + 0.4).sin() * (0.18 * lfo);
                    let s = (w1 + w2) * 0.16;
                    let pan = 0.3 + 0.4 * ((vi as f64) / 3.0);
                    left += s * (1.0 - pan * 0.4);
                    right += s * (0.6 + pan * 0.4);
                }
            }
            MusicMood::LofiPulse => {
                // Warm electric-piano chords + subtle kick pulse on beats 0 & 2.
                let duck = 0.65 + 0.35 * (beat_pos * 4.0).min(1.0);
                for (vi, &semi) in chord.iter().enumerate() {
                    let f = midi_hz(f64::from(params.root_midi + semi));
                    let s = ((TAU * f * t).sin() + 0.22 * (TAU * f * 2.0 * t).sin()) * 0.14 * duck;
                    if vi % 2 == 0 {
                        left += s * 1.1;
                        right += s * 0.9;
                    } else {
                        left += s * 0.9;
                        right += s * 1.1;
                    }
                }
                let kick_env = (-beat_pos * 14.0).exp();
                let kick_f = 48.0 + 70.0 * (-beat_pos * 28.0).exp();
                let kick = (TAU * kick_f * beat_pos * beat_sec).sin() * kick_env * 0.32;
                left += kick;
                right += kick;
            }
            MusicMood::CinematicDrone => {
                let sub_f = midi_hz(f64::from(params.root_midi - 12 + chord[0]));
                let fifth_f = midi_hz(f64::from(params.root_midi - 5 + chord[0]));
                let swell = 0.6 + 0.4 * (TAU * (0.25 / bar_sec) * t).sin();
                let sub = (TAU * sub_f * t).sin() * 0.34;
                let fifth = ((TAU * fifth_f * t).sin() + 0.3 * (TAU * fifth_f * 1.003 * t).sin())
                    * 0.20
                    * swell;
                let shimmer_f = midi_hz(f64::from(params.root_midi + 12 + chord[2]));
                let shimmer = (TAU * shimmer_f * t).sin() * 0.08 * swell;
                left = sub + fifth * 1.08 + shimmer * 0.7;
                right = sub + fifth * 0.92 + shimmer * 1.3;
            }
            MusicMood::TechArp => {
                let arp_semi = chord[sixteenth_idx];
                let arp_f = midi_hz(f64::from(params.root_midi + 12 + arp_semi));
                let pluck = (-sixteenth_pos * 9.0).exp();
                let arp =
                    ((TAU * arp_f * t).sin() + 0.35 * (TAU * arp_f * 2.0 * t).sin()) * pluck * 0.28;
                let bass_f = midi_hz(f64::from(params.root_midi - 12 + chord[0]));
                let bass = (TAU * bass_f * t).sin() * 0.24;
                let pan_l = if sixteenth_idx.is_multiple_of(2) {
                    1.15
                } else {
                    0.85
                };
                let pan_r = 2.0 - pan_l;
                left = bass + arp * pan_l;
                right = bass + arp * pan_r;
            }
            MusicMood::TensionOstinato => {
                let pulse_f = midi_hz(f64::from(params.root_midi + chord[sixteenth_idx % 2]));
                let env = (-sixteenth_pos * 12.0).exp();
                let ost = ((TAU * pulse_f * t).sin() + 0.45 * (TAU * pulse_f * 3.0 * t).sin())
                    * env
                    * 0.24;
                let sub_f = midi_hz(f64::from(params.root_midi - 12));
                let sub = (TAU * sub_f * t).sin() * 0.26;
                left = sub + ost * 1.05;
                right = sub + ost * 0.95;
            }
        }

        // Gentle fade-in / fade-out unless seamless_loop applies crossfade.
        let env_edge = if params.seamless_loop {
            1.0
        } else {
            let fi = (t / 0.15).min(1.0);
            let fo = ((params.duration_sec - t) / 0.25).clamp(0.0, 1.0);
            fi * fo
        };
        stereo[i * 2] = soft_clip(left * env_edge) as f32;
        stereo[i * 2 + 1] = soft_clip(right * env_edge) as f32;
    }

    if params.seamless_loop {
        let xf = (MUSIC_SAMPLE_RATE as usize / 8).min(total_frames / 4);
        for k in 0..xf {
            let t = (k as f64) / (xf as f64);
            let a = (t * std::f64::consts::FRAC_PI_2).sin() as f32;
            let b = (t * std::f64::consts::FRAC_PI_2).cos() as f32;
            let tail = total_frames - xf + k;
            for ch in 0..2 {
                let head_s = stereo[k * 2 + ch];
                let tail_s = stereo[tail * 2 + ch];
                let mixed = head_s * a + tail_s * b;
                stereo[k * 2 + ch] = mixed;
            }
        }
    }

    Ok(stereo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_music_moods_synthesize_deterministically_within_headroom() {
        for mood_name in [
            "ambient_pad",
            "lofi_pulse",
            "cinematic_drone",
            "tech_arp",
            "tension_ostinato",
        ] {
            let mood = MusicMood::parse(mood_name).unwrap();
            let (root_midi, minor) = parse_key("Am").unwrap();
            let p = MusicParams {
                mood,
                bpm: 110.0,
                root_midi,
                minor,
                duration_sec: 1.5,
                seed: 42,
                seamless_loop: true,
            };
            let a = synthesize_music_stereo(p).unwrap();
            let b = synthesize_music_stereo(p).unwrap();
            assert_eq!(a, b);
            assert_eq!(a.len(), (1.5 * 48_000.0) as usize * 2);
            let peak = a.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
            assert!(peak > 0.05 && peak <= 1.0, "{mood_name} peak={peak}");
        }
    }
}
