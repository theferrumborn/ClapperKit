//! CLI handlers for `rve audio-fx` (radio/telephone voice filter, sidechain ducking, mono mix)
//! and `rve align-words` (pure-Rust energy/pause word alignment for captions and karaoke).

use clap::Args;
use rve_audio::fx::{
    AlignedWord, VoiceFilterMode, align_words_energy, apply_sidechain_ducking, apply_voice_filter,
    mix_mono, read_mono_wav,
};
use rve_audio::sfx::write_mono_wav;
use serde::Deserialize;
use serde_json::{Value, json};
use std::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::BufReader;
use std::path::PathBuf;

const MAX_TEXT_BYTES: u64 = 512 * 1024;

#[derive(Args)]
pub struct AudioFx {
    /// Input PCM WAV file path.
    pub input: PathBuf,
    /// New PCM16 WAV destination; existing files are never replaced.
    #[arg(long)]
    pub output: PathBuf,
    /// Optional voice communications filter: none, radio, or telephone.
    #[arg(long, default_value = "none")]
    pub filter: String,
    /// Optional guide voice WAV used for sidechain ducking of the input audio.
    #[arg(long)]
    pub duck_by: Option<PathBuf>,
    /// Attenuation in decibels applied while guide voice is active (-48.0..=0.0).
    #[arg(long, default_value_t = -12.0)]
    pub duck_db: f32,
    /// Ducking attack time in milliseconds.
    #[arg(long, default_value_t = 35.0)]
    pub attack_ms: f32,
    /// Ducking release time in milliseconds.
    #[arg(long, default_value_t = 220.0)]
    pub release_ms: f32,
    /// Optional second same-rate WAV to mix into the processed output.
    #[arg(long)]
    pub mix: Option<PathBuf>,
    /// Linear gain applied to the primary input when mixing.
    #[arg(long, default_value_t = 1.0)]
    pub input_gain: f32,
    /// Linear gain applied to `--mix` WAV when mixing.
    #[arg(long, default_value_t = 0.4)]
    pub mix_gain: f32,
    /// Deterministic PRNG seed for radio micro-static floor.
    #[arg(long, default_value_t = 1)]
    pub seed: u64,
}

pub fn run_audio_fx(args: AudioFx) -> Result<Value, Box<dyn Error>> {
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let filter_mode = VoiceFilterMode::parse(&args.filter)?;
    let (sample_rate, mut samples) = read_mono_wav(BufReader::new(File::open(&args.input)?))?;

    if !matches!(filter_mode, VoiceFilterMode::None) {
        samples = apply_voice_filter(&samples, sample_rate, filter_mode, args.seed);
    }

    if let Some(guide_path) = &args.duck_by {
        let (guide_sr, guide_samples) = read_mono_wav(BufReader::new(File::open(guide_path)?))?;
        if guide_sr != sample_rate {
            return Err(format!(
                "duck guide sample rate ({guide_sr} Hz) must match input sample rate ({sample_rate} Hz)"
            )
            .into());
        }
        samples = apply_sidechain_ducking(
            &samples,
            &guide_samples,
            sample_rate,
            args.duck_db,
            args.attack_ms,
            args.release_ms,
        )?;
    }

    if let Some(mix_path) = &args.mix {
        let (mix_sr, mix_samples) = read_mono_wav(BufReader::new(File::open(mix_path)?))?;
        if mix_sr != sample_rate {
            return Err(format!(
                "mix WAV sample rate ({mix_sr} Hz) must match input sample rate ({sample_rate} Hz)"
            )
            .into());
        }
        samples = mix_mono(&samples, args.input_gain, &mix_samples, args.mix_gain)?;
    } else if (args.input_gain - 1.0).abs() > 1e-6 {
        samples = mix_mono(&samples, args.input_gain, &[], 0.0)?;
    }

    let peak = samples.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&args.output)?;
    let stats = write_mono_wav(file, sample_rate, &samples)?;

    Ok(json!({
        "status": "ok",
        "output": args.output,
        "sample_rate": sample_rate,
        "channels": 1,
        "frames": stats.sample_frames,
        "duration_ms": ((stats.sample_frames as f64 / sample_rate as f64) * 1000.0).round() as u64,
        "peak": peak,
        "clipped_samples": stats.clipped_samples,
        "filter": args.filter,
        "ducked": args.duck_by.is_some(),
        "mixed": args.mix.is_some(),
    }))
}

#[derive(Args)]
pub struct AlignWords {
    /// Input spoken WAV file path.
    pub audio: PathBuf,
    /// Inline UTF-8 transcript text to align against the whole WAV.
    #[arg(long, conflicts_with = "receipt")]
    pub text: Option<String>,
    /// Speech-assemble receipt JSON containing per-take sample spans and spoken text.
    #[arg(long, conflicts_with = "text")]
    pub receipt: Option<PathBuf>,
    /// Optional new JSON destination file; when omitted, reports JSON on stdout only.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

#[derive(Deserialize)]
struct AssembleReceipt {
    sample_rate: u32,
    cues: Vec<ReceiptCue>,
}

#[derive(Deserialize)]
struct ReceiptCue {
    start_sample: u64,
    end_sample: u64,
    text: String,
    #[serde(default)]
    speaker: Option<String>,
}

pub fn run_align_words(args: AlignWords) -> Result<Value, Box<dyn Error>> {
    let (sample_rate, samples) = read_mono_wav(BufReader::new(File::open(&args.audio)?))?;
    let mut all_words: Vec<Value> = Vec::new();

    match (&args.text, &args.receipt) {
        (Some(text), None) => {
            let aligned = align_words_energy(&samples, sample_rate, text, 0)?;
            for w in aligned {
                all_words.push(word_json(&w, None));
            }
        }
        (None, Some(receipt_path)) => {
            let meta = fs::metadata(receipt_path)?;
            if meta.len() > MAX_TEXT_BYTES {
                return Err(format!("receipt exceeds {MAX_TEXT_BYTES} bytes limit").into());
            }
            let raw = fs::read_to_string(receipt_path)?;
            let receipt: AssembleReceipt = serde_json::from_str(&raw)?;
            if receipt.sample_rate != sample_rate {
                return Err(format!(
                    "receipt sample_rate ({}) does not match WAV ({sample_rate})",
                    receipt.sample_rate
                )
                .into());
            }
            for cue in &receipt.cues {
                let s = (cue.start_sample as usize).min(samples.len());
                let e = (cue.end_sample as usize).min(samples.len());
                if e <= s {
                    continue;
                }
                let aligned =
                    align_words_energy(&samples[s..e], sample_rate, &cue.text, cue.start_sample)?;
                for w in aligned {
                    all_words.push(word_json(&w, cue.speaker.as_deref()));
                }
            }
        }
        _ => {
            return Err("provide either --text <transcript> or --receipt <take-spans.json>".into());
        }
    }

    let report = json!({
        "status": "ok",
        "sample_rate": sample_rate,
        "word_count": all_words.len(),
        "words": all_words,
    });

    if let Some(out_path) = &args.output {
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out_path)?;
        serde_json::to_writer_pretty(file, &report)?;
    }

    Ok(report)
}

fn word_json(w: &AlignedWord, speaker: Option<&str>) -> Value {
    let mut obj = json!({
        "word": w.word,
        "start": w.start,
        "end": w.end,
        "start_sample": w.start_sample,
        "end_sample": w.end_sample,
    });
    if let Some(spk) = speaker {
        obj["speaker"] = json!(spk);
    }
    obj
}
