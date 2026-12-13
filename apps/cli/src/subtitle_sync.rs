//! Estimate a single SRT offset by matching caption windows to audio activity.
//!
//! This uses RMS activity rather than speech recognition. Music and other sounds
//! can contribute to the result, so the returned suggestion needs review.
use clap::Args;
use rve_audio::{AudioLimits, AudioSource, WavSource};
use rve_project::subtitle_cues::parse_srt_cues;
use rve_scene::AudioWordCue;
use serde_json::{Value, json};
use std::{error::Error, io::BufReader, path::PathBuf};

const STEP_MS: u64 = 20;
const MAX_DURATION_MS: u64 = 600_000;
const MAX_OFFSET_MS: u32 = 10_000;

#[derive(Args)]
pub(crate) struct SubtitleSync {
    /// PCM WAV with dialogue and silence.
    pub audio: PathBuf,
    /// UTF-8 plain-text SRT whose timestamps refer to the WAV clock.
    pub srt: PathBuf,
    /// Search this many milliseconds either side of the current timings.
    #[arg(long, default_value_t = 5000)]
    pub max_offset_ms: u32,
    /// Per-channel RMS activity threshold in dBFS.
    #[arg(long, default_value_t = -36.0, allow_hyphen_values = true)]
    pub threshold_db: f64,
    /// Optionally write a new SRT after a confident match; never replaces files.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

// Compare activity against unioned subtitle intervals over a fixed clock so
// searching an edge cannot gain an advantage by hiding silent audio.
fn estimate(
    activity: &[bool],
    cues: &[AudioWordCue],
    search_ms: u32,
) -> Result<(i64, f64, f64), Box<dyn Error>> {
    if cues.len() < 3 {
        return Err("at least three subtitle cues are needed for an offset estimate".into());
    }
    let active = activity.iter().filter(|&&v| v).count();
    if active < 50 || active * 100 > activity.len() * 85 {
        return Err("audio activity is too sparse or continuous for a reliable estimate".into());
    }
    let mut mask = vec![false; activity.len()];
    for cue in cues {
        let from = (cue.start_sample / STEP_MS) as usize;
        let to = cue.end_sample.div_ceil(STEP_MS) as usize;
        if to > mask.len() || from >= to {
            return Err("subtitle cues must fit inside the audio duration".into());
        }
        mask[from..to].fill(true);
    }
    let caption_bins = mask.iter().filter(|&&v| v).count();
    if caption_bins < 50 {
        return Err("caption activity is too short for a reliable estimate".into());
    }
    // Prefix sums permit each shifted subtitle interval to be scored in O(1).
    let mut prefix = Vec::with_capacity(activity.len() + 1);
    prefix.push(0u32);
    for &value in activity {
        prefix.push(prefix.last().copied().unwrap() + u32::from(value));
    }
    let mut runs = Vec::new();
    let mut i = 0usize;
    while i < mask.len() {
        if !mask[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < mask.len() && mask[i] {
            i += 1;
        }
        runs.push((start, i));
    }
    let radius = (search_ms as u64 / STEP_MS) as i64;
    if runs
        .len()
        .saturating_mul((radius as usize).saturating_mul(2) + 1)
        > 15_000_000
    {
        return Err("subtitle alignment exceeds the search work limit".into());
    }
    let mut scores = Vec::with_capacity((radius as usize) * 2 + 1);
    for shift in -radius..=radius {
        // Ignore offsets that would move even one authored cue out of bounds.
        if runs
            .iter()
            .any(|&(a, b)| a as i64 + shift < 0 || b as i64 + shift > mask.len() as i64)
        {
            continue;
        }
        let overlap: u32 = runs
            .iter()
            .map(|&(a, b)| {
                prefix[(b as i64 + shift) as usize] - prefix[(a as i64 + shift) as usize]
            })
            .sum();
        let score = overlap as f64 / ((active + caption_bins) as f64 - f64::from(overlap));
        scores.push((shift, score));
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.abs().cmp(&b.0.abs())));
    let &(shift, best) = scores
        .first()
        .ok_or("no offset keeps all captions in the audio")?;
    // Compare separated alternatives, not adjacent bins from the same peak.
    let runner = scores
        .iter()
        .find(|&&(candidate, _)| (candidate - shift).abs() >= 25)
        .map(|x| x.1)
        .ok_or("not enough distinct valid offsets to assess ambiguity")?;
    if best < 0.55 || best - runner < 0.05 {
        return Err("audio activity alignment is ambiguous or weak; no SRT was written".into());
    }
    Ok((shift * STEP_MS as i64, best, runner))
}

fn timestamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub(crate) fn run(args: SubtitleSync) -> Result<Value, Box<dyn Error>> {
    if args.max_offset_ms > MAX_OFFSET_MS || args.max_offset_ms < 500 {
        return Err("max-offset-ms must be between 500 and 10000".into());
    }
    if !args.threshold_db.is_finite() || !(-120.0..=0.0).contains(&args.threshold_db) {
        return Err("threshold-db must be between -120 and 0 dBFS".into());
    }
    let bytes = crate::read_bounded_file(&args.srt, 1024 * 1024)?;
    let cues = parse_srt_cues(&bytes, 1000)?;
    let file = crate::dialogue_cut::open_audio(&args.audio)?;
    let limits = AudioLimits::default();
    if file.metadata()?.len() > limits.max_input_bytes {
        return Err("WAV exceeds its input byte limit".into());
    }
    let mut source = WavSource::new(BufReader::new(file), &limits)?;
    let format = source.format();
    let total = source.total_samples();
    if format.sample_rate < 50 {
        return Err("WAV sample rate must be at least 50 Hz for 20 ms analysis".into());
    }
    if u128::from(total) * 1000 > u128::from(format.sample_rate) * u128::from(MAX_DURATION_MS) {
        return Err("audio exceeds the 600-second alignment limit".into());
    }
    if cues.iter().any(|cue| {
        u128::from(cue.end_sample) * u128::from(format.sample_rate) > u128::from(total) * 1000
    }) {
        return Err("subtitle cues must fit inside the audio duration".into());
    }
    let channels = usize::from(format.channels);
    let threshold = 10_f64.powf(args.threshold_db / 10.0);
    let mut activity = Vec::new();
    let mut power = vec![0.0; channels];
    let mut count = 0u64;
    let mut cursor = 0u64;
    let rate = u64::from(format.sample_rate);
    let mut next_end = rate.div_ceil(50);
    while let Some(block) = source.read_block(limits.max_block_frames)? {
        for samples in block.samples.chunks_exact(channels) {
            for (sum, value) in power.iter_mut().zip(samples) {
                *sum += f64::from(*value) * f64::from(*value);
            }
            count += 1;
            cursor += 1;
            if cursor == next_end || cursor == total {
                activity.push(power.iter().any(|sum| sum / count as f64 > threshold));
                power.fill(0.0);
                count = 0;
                next_end = ((activity.len() as u64 + 1) * rate).div_ceil(50);
            }
        }
    }
    let (offset, score, runner_up) = estimate(&activity, &cues, args.max_offset_ms)?;
    if cues.iter().any(|cue| {
        cue.end_sample.checked_add_signed(offset).is_none_or(|end| {
            u128::from(end) * u128::from(format.sample_rate) > u128::from(total) * 1000
        })
    }) {
        return Err("shifted subtitle cues exceed the audio duration".into());
    }
    // Keep every cue and its text intact; only an explicitly requested file is created.
    if let Some(path) = &args.output {
        let mut output = String::new();
        for (i, cue) in cues.iter().enumerate() {
            let a = cue
                .start_sample
                .checked_add_signed(offset)
                .ok_or("shift before zero")?;
            let b = cue
                .end_sample
                .checked_add_signed(offset)
                .ok_or("shift before zero")?;
            output.push_str(&format!(
                "{}
{} --> {}
{}

",
                i + 1,
                timestamp(a),
                timestamp(b),
                cue.text
            ));
        }
        rve_project::atomic_write_new(path, output.as_bytes())?;
    }
    Ok(
        json!({"offset_ms":offset,"score":score,"runner_up_score":runner_up,
        "resolution_ms":STEP_MS,"audio_activity":"per_channel_rms",
        "scope":"global offset only; activity is not speech recognition",
        "output":args.output}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_activity_finds_offset_and_rejects_ambiguous_or_silent_audio() {
        let mut activity = vec![false; 600];
        let intervals = [(40, 90), (160, 230), (370, 440)];
        let cues: Vec<_> = intervals
            .iter()
            .map(|&(a, b)| AudioWordCue {
                text: "line".into(),
                start_sample: (a * 20) as u64,
                end_sample: (b * 20) as u64,
            })
            .collect();
        for (a, b) in intervals {
            activity[a + 30..b + 30].fill(true);
        }
        let (offset, _, _) = estimate(&activity, &cues, 2000).unwrap();
        assert_eq!(offset, 600);
        assert!(estimate(&vec![false; 600], &cues, 2000).is_err());
        assert!(estimate(&vec![true; 600], &cues, 2000).is_err());
        let mut repeated = vec![false; 1000];
        for (a, b) in intervals {
            repeated[a + 30..b + 30].fill(true);
            repeated[a + 130..b + 130].fill(true);
        }
        assert!(estimate(&repeated, &cues, 4000).is_err());
    }
}
