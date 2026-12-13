//! CLI handler for `rve sfx-synth` — deterministic pure-Rust procedural SFX WAV synthesis.

use clap::Args;
use rve_audio::sfx::{
    AmbientBedSpec, AmbientBedStyle, DEFAULT_SFX_SAMPLE_RATE, SfxCueSheet, SfxHitSpec, SfxPreset,
    SpatialMix, apply_pitch_bend, apply_seamless_loop, spatialize_mono_to_stereo,
    synthesize_ambient_bed, synthesize_cue_sheet_audio, synthesize_hit_takes, write_wav,
};
use serde_json::{Value, json};
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

const MAX_CUE_SHEET_BYTES: u64 = 512 * 1024;

#[derive(Args)]
pub struct SfxSynth {
    /// Procedural SFX preset name: whoosh, pop, click, keystroke, chime, riser, sub_impact, tick, footstep, wind, fire, water, impact, creak, retro, coin.
    #[arg(long, conflicts_with_all = ["cues", "bed"])]
    pub preset: Option<String>,
    /// Procedural ambient music/tension bed style: tension_drone, tech_pulse, warm_ambient, deep_sub.
    #[arg(long, conflicts_with_all = ["preset", "cues"])]
    pub bed: Option<String>,
    /// UTF-8 JSON cue-sheet file scheduling multiple frame-synced SFX hits onto one timeline.
    #[arg(long, conflicts_with_all = ["preset", "bed"])]
    pub cues: Option<PathBuf>,
    /// New PCM16 WAV destination; existing files are never replaced (when --takes > 1, writes <stem>_01..<N>.<ext>).
    #[arg(long)]
    pub output: PathBuf,
    /// Optional duration in milliseconds (single hit: 1..=15000; ambient bed: 250..=300000).
    #[arg(long)]
    pub duration_ms: Option<u32>,
    /// Optional fundamental pitch in Hz.
    #[arg(long)]
    pub pitch_hz: Option<f32>,
    /// Optional end pitch in Hz for continuous Doppler / pitch-bend sweeps (preset mode).
    #[arg(long)]
    pub pitch_end_hz: Option<f32>,
    /// Linear output gain for single-hit or ambient-bed synthesis (0.0..=2.0).
    #[arg(long)]
    pub gain: Option<f32>,
    /// Deterministic PRNG seed.
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
    /// Output WAV sample rate in Hz (8000..=192000).
    #[arg(long, default_value_t = DEFAULT_SFX_SAMPLE_RATE)]
    pub sample_rate: u32,
    /// Number of deterministic variation takes to render for a preset (1..=32).
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=32))]
    pub takes: u32,
    /// Apply an equal-power seam crossfade so the rendered WAV loops seamlessly without clicks.
    #[arg(long = "loop")]
    pub seamless_loop: bool,
    /// Output 2-channel stereo WAV (also enabled automatically when --pan or --reverb is non-zero).
    #[arg(long)]
    pub stereo: bool,
    /// Stereo pan position in [-1.0, 1.0] (-1.0 left, 0.0 center, 1.0 right).
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pub pan: f32,
    /// Virtual source distance in meters (0.1..=20.0) for attenuation and air damping.
    #[arg(long, default_value_t = 1.0)]
    pub distance: f32,
    /// Schroeder stereo room reverb send in [0.0, 1.0].
    #[arg(long, default_value_t = 0.0)]
    pub reverb: f32,
}

fn take_output_path(base: &Path, take_index: u32, total_takes: u32) -> PathBuf {
    if total_takes <= 1 {
        return base.to_path_buf();
    }
    let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("sfx");
    let ext = base.extension().and_then(|s| s.to_str()).unwrap_or("wav");
    let file_name = format!("{stem}_{:02}.{ext}", take_index + 1);
    match base.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

pub fn run(args: SfxSynth) -> Result<Value, Box<dyn Error>> {
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let want_stereo = args.stereo || args.pan.abs() > 1e-4 || args.reverb > 1e-4;
    let spatial = SpatialMix {
        pan: args.pan,
        distance: args.distance,
        reverb: args.reverb,
    };

    match (&args.preset, &args.bed, &args.cues) {
        (Some(name), None, None) => {
            let preset = SfxPreset::parse(name)?;
            let spec = SfxHitSpec {
                preset,
                duration_ms: args.duration_ms,
                pitch_hz: args.pitch_hz,
                gain: args.gain.unwrap_or(0.85),
                seed: args.seed,
                sample_rate: args.sample_rate,
            };
            let raw_takes = synthesize_hit_takes(&spec, args.takes)?;
            let channels: u16 = if want_stereo { 2 } else { 1 };
            let mut outputs = Vec::with_capacity(raw_takes.len());
            let mut last_frames = 0_u64;
            let mut last_peak = 0.0_f32;
            let mut last_clipped = 0_u64;
            for (idx, mut mono) in raw_takes.into_iter().enumerate() {
                if let Some(end_hz) = args.pitch_end_hz {
                    let start_hz = args.pitch_hz.unwrap_or_else(|| preset.default_pitch_hz());
                    mono = apply_pitch_bend(&mono, start_hz, end_hz, args.sample_rate)?;
                }
                if args.seamless_loop {
                    apply_seamless_loop(&mut mono);
                }
                let payload = if want_stereo {
                    spatialize_mono_to_stereo(&mono, args.sample_rate, spatial)?
                } else {
                    mono
                };
                let peak = payload.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
                let out_path = take_output_path(&args.output, idx as u32, args.takes);
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&out_path)?;
                let stats = write_wav(file, args.sample_rate, channels, &payload)?;
                last_frames = stats.sample_frames;
                last_peak = peak;
                last_clipped = stats.clipped_samples;
                outputs.push(out_path);
            }
            let detail = json!({
                "preset": preset.name(),
                "seed": args.seed,
                "takes": args.takes,
                "loop": args.seamless_loop,
                "pan": args.pan,
                "distance": args.distance,
                "reverb": args.reverb,
            });
            if outputs.len() == 1 {
                Ok(json!({
                    "status": "ok",
                    "mode": "preset",
                    "output": outputs[0],
                    "sample_rate": args.sample_rate,
                    "channels": channels,
                    "frames": last_frames,
                    "duration_ms": ((last_frames as f64 / args.sample_rate as f64) * 1000.0).round() as u64,
                    "peak": last_peak,
                    "clipped_samples": last_clipped,
                    "detail": detail,
                }))
            } else {
                Ok(json!({
                    "status": "ok",
                    "mode": "preset_takes",
                    "outputs": outputs,
                    "sample_rate": args.sample_rate,
                    "channels": channels,
                    "detail": detail,
                }))
            }
        }
        (None, Some(bed_name), None) => {
            if args.takes > 1 {
                return Err("--takes > 1 is only supported with --preset".into());
            }
            let style = AmbientBedStyle::parse(bed_name)?;
            let duration_ms = args.duration_ms.unwrap_or(15_000);
            let mut mono = synthesize_ambient_bed(&AmbientBedSpec {
                style,
                duration_ms,
                pitch_hz: args.pitch_hz,
                gain: args.gain.unwrap_or(0.35),
                seed: args.seed,
                sample_rate: args.sample_rate,
            })?;
            if args.seamless_loop {
                apply_seamless_loop(&mut mono);
            }
            let channels: u16 = if want_stereo { 2 } else { 1 };
            let samples = if want_stereo {
                spatialize_mono_to_stereo(&mono, args.sample_rate, spatial)?
            } else {
                mono
            };
            let peak = samples.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&args.output)?;
            let stats = write_wav(file, args.sample_rate, channels, &samples)?;
            Ok(json!({
                "status": "ok",
                "mode": "ambient_bed",
                "output": args.output,
                "sample_rate": args.sample_rate,
                "channels": channels,
                "frames": stats.sample_frames,
                "duration_ms": ((stats.sample_frames as f64 / args.sample_rate as f64) * 1000.0).round() as u64,
                "peak": peak,
                "clipped_samples": stats.clipped_samples,
                "detail": { "bed": style.name(), "duration_ms": duration_ms, "seed": args.seed, "loop": args.seamless_loop },
            }))
        }
        (None, None, Some(cues_path)) => {
            if args.takes > 1 {
                return Err("--takes > 1 is only supported with --preset".into());
            }
            let meta = fs::metadata(cues_path)?;
            if meta.len() > MAX_CUE_SHEET_BYTES {
                return Err(
                    format!("SFX cue sheet exceeds {} bytes limit", MAX_CUE_SHEET_BYTES).into(),
                );
            }
            let raw = fs::read_to_string(cues_path)?;
            let sheet: SfxCueSheet = serde_json::from_str(&raw)?;
            let cue_count = sheet.cues.len();
            let fps = sheet.fps;
            let sr = sheet.sample_rate;
            let (channels, samples) = synthesize_cue_sheet_audio(&sheet)?;
            let peak = samples.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&args.output)?;
            let stats = write_wav(file, sr, channels, &samples)?;
            Ok(json!({
                "status": "ok",
                "mode": "cue_sheet",
                "output": args.output,
                "sample_rate": sr,
                "channels": channels,
                "frames": stats.sample_frames,
                "duration_ms": ((stats.sample_frames as f64 / sr as f64) * 1000.0).round() as u64,
                "peak": peak,
                "clipped_samples": stats.clipped_samples,
                "detail": { "cues": cue_count, "fps": fps },
            }))
        }
        _ => Err(
            "provide exactly one of --preset <name>, --bed <style>, or --cues <cues.json>".into(),
        ),
    }
}
