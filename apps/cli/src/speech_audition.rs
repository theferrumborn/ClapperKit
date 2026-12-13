//! Build a level-matched listening comparison from two local WAV takes.
use clap::Args;
use rve_audio::{
    AudioError, AudioFormat, AudioLimits, AudioSource, Pcm16Quantization, PcmBlock, WavSource,
    export_wav_exact_with_quantization,
};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Args)]
pub struct SpeechAudition {
    /// First candidate WAV.
    pub first: PathBuf,
    /// Second candidate WAV with matching sample rate and channel count.
    pub second: PathBuf,
    /// Fresh destination for the level-matched WAV.
    #[arg(long)]
    pub output: PathBuf,
    /// Silence between candidates in milliseconds.
    #[arg(long, default_value_t = 1200)]
    pub gap_ms: u32,
}

type Source = WavSource<BufReader<File>>;

struct Candidate {
    source: Source,
    rms: f64,
    peak: f64,
    frames: u64,
}

fn candidate(path: &Path, limits: &AudioLimits) -> Result<Candidate, Box<dyn Error>> {
    let file = crate::dialogue_cut::open_audio(path)?;
    let mut source = WavSource::new(BufReader::new(file), limits)?;
    let frames = source.total_samples();
    let channels = usize::from(source.format().channels);
    // A 20 ms gate excludes long pauses while preserving every sample in the output.
    let window = ((u64::from(source.format().sample_rate) * 20) / 1000).max(1) as usize;
    let window = window.min(limits.max_block_frames);
    let mut active_energy = 0.0;
    let mut active_samples = 0_u64;
    let mut peak = 0.0_f64;
    while let Some(block) = source.read_block(window)? {
        let mut energy = 0.0;
        for sample in &block.samples {
            let value = f64::from(*sample);
            peak = peak.max(value.abs());
            energy += value * value;
        }
        if energy / block.samples.len() as f64 >= 0.00001 {
            active_energy += energy;
            active_samples += block.samples.len() as u64;
        }
    }
    if active_samples < channels as u64 || peak == 0.0 || frames == 0 {
        return Err("candidate has no audio above the -50 dBFS activity gate".into());
    }
    source.seek_sample(0)?;
    Ok(Candidate {
        source,
        rms: (active_energy / active_samples as f64).sqrt(),
        peak,
        frames,
    })
}

enum Segment {
    Audio(Source, f64),
    Silence(u64),
}

struct Audition {
    format: AudioFormat,
    segments: std::collections::VecDeque<Segment>,
    position: u64,
    limits: AudioLimits,
}

impl AudioSource for Audition {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        loop {
            let Some(segment) = self.segments.front_mut() else {
                return Ok(None);
            };
            match segment {
                Segment::Audio(source, gain) => {
                    if let Some(mut block) = source.read_block(max_frames)? {
                        for sample in &mut block.samples {
                            *sample *= *gain as f32;
                        }
                        block.start_sample = self.position;
                        self.position += block.frames() as u64;
                        return Ok(Some(block));
                    }
                    self.segments.pop_front();
                }
                Segment::Silence(remaining) => {
                    if *remaining == 0 {
                        self.segments.pop_front();
                        continue;
                    }
                    let frames = (*remaining).min(max_frames as u64) as usize;
                    *remaining -= frames as u64;
                    let samples = vec![0.0; frames * usize::from(self.format.channels)];
                    let block = PcmBlock::new(self.position, self.format, samples, &self.limits)?;
                    self.position += frames as u64;
                    return Ok(Some(block));
                }
            }
        }
    }
}

pub fn run(args: SpeechAudition) -> Result<Value, Box<dyn Error>> {
    if args.gap_ms > 30_000 {
        return Err("gap must be at most 30000 milliseconds".into());
    }
    let limits = AudioLimits::default();
    let a = candidate(&args.first, &limits)?;
    let b = candidate(&args.second, &limits)?;
    let format = a.source.format();
    if b.source.format() != format {
        return Err("candidates must share sample rate and channel count".into());
    }
    let gap = u64::from(args.gap_ms) * u64::from(format.sample_rate) / 1000;
    let b_start = a.frames.checked_add(gap).ok_or("sample clock overflow")?;
    let end = b_start
        .checked_add(b.frames)
        .ok_or("sample clock overflow")?;

    // Match active RMS at the lower candidate level, then use the same headroom scale.
    let target = a.rms.min(b.rms);
    let raw_a = target / a.rms;
    let raw_b = target / b.rms;
    let ceiling = 0.891_250_938_133_745_6_f64;
    let peak = (a.peak * raw_a).max(b.peak * raw_b);
    let common = (ceiling / peak).min(1.0);
    let gain_a = raw_a * common;
    let gain_b = raw_b * common;
    let mut source = Audition {
        format,
        segments: std::collections::VecDeque::from([
            Segment::Audio(a.source, gain_a),
            Segment::Silence(gap),
            Segment::Audio(b.source, gain_b),
        ]),
        position: 0,
        limits: limits.clone(),
    };
    export_wav_exact_with_quantization(
        &args.output,
        &mut source,
        end,
        4096,
        &AtomicBool::new(false),
        &limits,
        Pcm16Quantization::ExactCodes,
    )?;
    Ok(json!({
        "output":args.output,
        "sample_rate":format.sample_rate,
        "channels":format.channels,
        "method":"20 ms blocks above -50 dBFS, equal active RMS, common -1 dBFS sample-peak ceiling",
        "a":{"start_sample":0,"end_sample":a.frames,"input_active_rms":a.rms,"input_peak":a.peak,"gain":gain_a},
        "b":{"start_sample":b_start,"end_sample":end,"input_active_rms":b.rms,"input_peak":b.peak,"gain":gain_b},
        "common_headroom_gain":common
    }))
}
