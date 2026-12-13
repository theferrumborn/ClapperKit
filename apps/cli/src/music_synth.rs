//! Pure-Rust procedural music synthesizer (`rve music-synth`) and structured WAV audio
//! analyzer (`rve audio-analyze`) CLI handlers.

use clap::Args;
use rve_audio::audio_report::analyze_wav_bytes;
use rve_audio::music::{
    MUSIC_SAMPLE_RATE, MusicMood, MusicParams, parse_key, synthesize_music_stereo,
};
use serde_json::{Value, json};
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub(crate) struct MusicSynthArgs {
    /// Music mood preset: ambient_pad, lofi_pulse, cinematic_drone, tech_arp, or tension_ostinato.
    #[arg(long)]
    pub(crate) mood: String,
    /// Destination WAV file path (refuses to overwrite existing files).
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Tempo in beats per minute (40..=220, default 96).
    #[arg(long, default_value_t = 96.0)]
    pub(crate) bpm: f64,
    /// Musical key (C, Cm, D, Dm, E, Em, F, Fm, G, Gm, A, Am; default Am).
    #[arg(long, default_value = "Am")]
    pub(crate) key: String,
    /// Duration in seconds (0.5..=120.0, default 12.0).
    #[arg(long, default_value_t = 12.0)]
    pub(crate) duration: f64,
    /// Deterministic PRNG seed (default 1).
    #[arg(long, default_value_t = 1)]
    pub(crate) seed: u64,
    /// Apply equal-power seam crossfade for seamless looping.
    #[arg(long = "loop")]
    pub(crate) seamless_loop: bool,
}

#[derive(Args)]
pub(crate) struct AudioAnalyzeArgs {
    /// Input WAV file path to analyze.
    pub(crate) input: PathBuf,
    /// Target video frame rate used to compute beat_frames and section frame boundaries (default 30).
    #[arg(long, default_value_t = 30.0)]
    pub(crate) fps: f64,
}

fn write_stereo_pcm16_wav_new(path: &Path, samples: &[f32]) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let data_bytes = u32::try_from(samples.len() * 2)?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + data_bytes).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?; // PCM
    file.write_all(&2u16.to_le_bytes())?; // stereo
    file.write_all(&MUSIC_SAMPLE_RATE.to_le_bytes())?;
    file.write_all(&(MUSIC_SAMPLE_RATE * 4).to_le_bytes())?;
    file.write_all(&4u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data_bytes.to_le_bytes())?;
    let mut chunk = Vec::with_capacity(8192);
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        chunk.extend_from_slice(&q.to_le_bytes());
        if chunk.len() >= 8192 {
            file.write_all(&chunk)?;
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        file.write_all(&chunk)?;
    }
    Ok(())
}

pub(crate) fn run_music_synth(args: MusicSynthArgs) -> Result<Value, Box<dyn Error>> {
    let mood = MusicMood::parse(&args.mood)?;
    let (root_midi, minor) = parse_key(&args.key)?;
    let samples = synthesize_music_stereo(MusicParams {
        mood,
        bpm: args.bpm,
        root_midi,
        minor,
        duration_sec: args.duration,
        seed: args.seed,
        seamless_loop: args.seamless_loop,
    })?;
    write_stereo_pcm16_wav_new(&args.output, &samples)?;
    Ok(json!({
        "mood": mood.slug(),
        "bpm": args.bpm,
        "key": args.key,
        "duration_sec": args.duration,
        "sample_rate": MUSIC_SAMPLE_RATE,
        "channels": 2,
        "seamless_loop": args.seamless_loop,
        "output": args.output.display().to_string(),
    }))
}

pub(crate) fn run_audio_analyze(args: AudioAnalyzeArgs) -> Result<Value, Box<dyn Error>> {
    let bytes = fs::read(&args.input)?;
    let report = analyze_wav_bytes(&bytes, args.fps)?;
    Ok(serde_json::to_value(report)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_synth_writes_new_wav_and_audio_analyze_reads_it() {
        let dir = std::env::temp_dir().join(format!("rve-musicsynth-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = dir.join("bed.wav");
        run_music_synth(MusicSynthArgs {
            mood: "tech_arp".into(),
            output: out.clone(),
            bpm: 120.0,
            key: "Am".into(),
            duration: 2.0,
            seed: 5,
            seamless_loop: true,
        })
        .unwrap();
        // Second call must refuse overwrite.
        assert!(
            run_music_synth(MusicSynthArgs {
                mood: "tech_arp".into(),
                output: out.clone(),
                bpm: 120.0,
                key: "Am".into(),
                duration: 2.0,
                seed: 5,
                seamless_loop: true,
            })
            .is_err()
        );
        let analysis = run_audio_analyze(AudioAnalyzeArgs {
            input: out,
            fps: 30.0,
        })
        .unwrap();
        assert_eq!(analysis["sample_rate"].as_u64(), Some(48_000));
        assert!(analysis["estimated_bpm"].as_f64().unwrap() >= 60.0);
        let _ = fs::remove_dir_all(&dir);
    }
}
