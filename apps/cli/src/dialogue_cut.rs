//! Analyze WAV audio into a reviewable sample-accurate edit decision list.

use clap::Args;
use rve_audio::{
    AudioError, AudioFormat, AudioLimits, AudioSource, Pcm16Quantization, PcmBlock, WavSource,
    export_wav_exact_with_quantization,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug, Args)]
pub struct DialogueCutArgs {
    /// WAV file whose sample clock defines every returned interval.
    pub audio: PathBuf,
    /// RMS silence threshold in dBFS, inclusive.
    #[arg(long, default_value_t = -36.0, allow_hyphen_values = true)]
    pub threshold_db: f64,
    /// Analysis window in milliseconds.
    #[arg(long, default_value_t = 10)]
    pub window_ms: u32,
    /// A quiet run must last at least this many milliseconds before it is considered.
    #[arg(long, default_value_t = 700)]
    pub min_silence_ms: u32,
    /// Keep this much audio at each end of each eligible silent run.
    #[arg(long, default_value_t = 200)]
    pub margin_ms: u32,
    /// Preserve a half-open range in seconds; may be repeated: --protect 1.5:3.2.
    #[arg(long, value_name = "START:END")]
    pub protect: Vec<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(super) struct Interval {
    pub(super) start_sample: u64,
    pub(super) end_sample: u64,
}

fn samples_for_ms(ms: u32, sample_rate: u32) -> u64 {
    (u64::from(ms) * u64::from(sample_rate)).div_ceil(1000)
}

fn protected_intervals(
    inputs: &[String],
    sample_rate: u32,
    total_samples: u64,
) -> Result<Vec<Interval>, Box<dyn Error>> {
    if inputs.len() > 100_000 {
        return Err("protected interval count exceeds 100000".into());
    }
    let mut ranges = Vec::new();
    for input in inputs {
        let (start, end) = input
            .split_once(':')
            .ok_or("protected interval requires START:END in seconds")?;
        let start: crate::preview_time::PreviewTime = start.parse()?;
        let end: crate::preview_time::PreviewTime = end.parse()?;
        if u128::from(start.numerator) * u128::from(end.denominator)
            >= u128::from(end.numerator) * u128::from(start.denominator)
        {
            return Err("protected interval must have 0 <= start < end".into());
        }
        // Rational arithmetic rounds outward without losing exact sample boundaries.
        let start_product = u128::from(start.numerator) * u128::from(sample_rate);
        let end_product = u128::from(end.numerator) * u128::from(sample_rate);
        let start_sample = start_product / u128::from(start.denominator);
        let end_sample = end_product.div_ceil(u128::from(end.denominator));
        if end_product > u128::from(total_samples) * u128::from(end.denominator)
            || start_sample >= u128::from(total_samples)
        {
            return Err("protected interval exceeds WAV duration".into());
        }
        ranges.push(Interval {
            start_sample: start_sample as u64,
            end_sample: end_sample as u64,
        });
    }
    ranges.sort_by_key(|range| range.start_sample);
    let mut merged: Vec<Interval> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start_sample <= last.end_sample
        {
            last.end_sample = last.end_sample.max(range.end_sample);
        } else {
            merged.push(range);
        }
    }
    Ok(merged)
}

fn add_removable(
    quiet: Interval,
    min_silence: u64,
    margin: u64,
    protected: &[Interval],
    removed: &mut Vec<Interval>,
) -> Result<(), Box<dyn Error>> {
    if quiet.end_sample - quiet.start_sample < min_silence {
        return Ok(());
    }
    let mut start = quiet.start_sample.saturating_add(margin);
    let end = quiet.end_sample.saturating_sub(margin);
    if start >= end {
        return Ok(());
    }
    // Subtract protected reaction and vote ranges before producing candidate cuts.
    let first = protected.partition_point(|guard| guard.end_sample <= start);
    for guard in &protected[first..] {
        if guard.start_sample >= end {
            break;
        }
        if start < guard.start_sample {
            removed.push(Interval {
                start_sample: start,
                end_sample: guard.start_sample,
            });
        }
        start = start.max(guard.end_sample);
        if start >= end {
            break;
        }
    }
    if start < end {
        removed.push(Interval {
            start_sample: start,
            end_sample: end,
        });
    }
    if removed.len() > 100_000 {
        return Err("edit decision count exceeds 100000".into());
    }
    Ok(())
}

pub fn run(args: DialogueCutArgs) -> Result<Value, Box<dyn Error>> {
    if !args.threshold_db.is_finite() || !(-120.0..=0.0).contains(&args.threshold_db) {
        return Err("threshold-db must be between -120 and 0 dBFS".into());
    }
    if !(1..=1000).contains(&args.window_ms) || args.min_silence_ms == 0 {
        return Err("window-ms must be 1..=1000 and min-silence-ms must be positive".into());
    }

    let limits = AudioLimits::default();
    // Pin the opened inode so a path replacement cannot change what gets hashed.
    let mut file = open_audio(&args.audio)?;
    if file.metadata()?.len() > limits.max_input_bytes {
        return Err("WAV exceeds the input byte budget".into());
    }
    let digest = source_hash(&mut file)?;
    let mut verify_file = file.try_clone()?;
    let mut source = WavSource::new(BufReader::new(file), &limits)?;
    let format = source.format();
    let total = source.total_samples();
    let protected = protected_intervals(&args.protect, format.sample_rate, total)?;
    let window_size = samples_for_ms(args.window_ms, format.sample_rate).max(1);
    let min_silence = samples_for_ms(args.min_silence_ms, format.sample_rate);
    let margin = samples_for_ms(args.margin_ms, format.sample_rate);
    let threshold_squared = 10_f64.powf(args.threshold_db / 10.0);
    let channels = usize::from(format.channels);
    let mut power = vec![0.0; channels];
    let mut window_count = 0_u64;
    let mut cursor = 0_u64;
    let mut quiet_start = None;
    let mut removed = Vec::new();

    // Compute RMS separately per channel so a quiet channel cannot hide a loud one.
    while let Some(block) = source.read_block(limits.max_block_frames)? {
        for frame in block.samples.chunks_exact(channels) {
            for (sum, sample) in power.iter_mut().zip(frame) {
                *sum += f64::from(*sample) * f64::from(*sample);
            }
            window_count += 1;
            cursor += 1;
            if window_count == window_size || cursor == total {
                let quiet = power
                    .iter()
                    .all(|sum| sum / window_count as f64 <= threshold_squared);
                let window_start = cursor - window_count;
                if quiet {
                    quiet_start.get_or_insert(window_start);
                } else if let Some(start_sample) = quiet_start.take() {
                    add_removable(
                        Interval {
                            start_sample,
                            end_sample: window_start,
                        },
                        min_silence,
                        margin,
                        &protected,
                        &mut removed,
                    )?;
                }
                power.fill(0.0);
                window_count = 0;
            }
        }
    }
    if let Some(start_sample) = quiet_start {
        add_removable(
            Interval {
                start_sample,
                end_sample: total,
            },
            min_silence,
            margin,
            &protected,
            &mut removed,
        )?;
    }
    let mut retained = Vec::new();
    let mut previous = 0;
    for interval in &removed {
        if previous < interval.start_sample {
            retained.push(Interval {
                start_sample: previous,
                end_sample: interval.start_sample,
            });
        }
        previous = interval.end_sample;
    }
    if previous < total {
        retained.push(Interval {
            start_sample: previous,
            end_sample: total,
        });
    }
    // A changed input is never recorded under the earlier fingerprint.
    if source_hash(&mut verify_file)? != digest {
        return Err("WAV changed during analysis".into());
    }

    Ok(json!({
        "version": 1,
        "source": {"path": args.audio, "blake3": digest,
                   "sample_rate": format.sample_rate, "channels": format.channels,
                   "total_samples": total},
        "analysis": {"algorithm": "per-channel-window-rms",
                     "threshold_db": args.threshold_db, "window_ms": args.window_ms,
                     "min_silence_ms": args.min_silence_ms, "margin_ms": args.margin_ms},
        "protected": protected,
        "remove": removed,
        "keep": retained,
        "unit": "sample_frames",
        "ranges": "half_open",
        "status": "proposals_only"
    }))
}

pub(super) fn open_audio(path: &Path) -> Result<File, Box<dyn Error>> {
    // Open without blocking on a FIFO, then check the opened handle's type.
    #[cfg(unix)]
    let flags =
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_NONBLOCK | nix::fcntl::OFlag::O_CLOEXEC;
    #[cfg(all(unix, not(target_os = "redox")))]
    let flags = flags | nix::fcntl::OFlag::O_NOCTTY;
    #[cfg(unix)]
    let file = File::from(nix::fcntl::open(
        path,
        flags,
        nix::sys::stat::Mode::empty(),
    )?);
    #[cfg(not(unix))]
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > AudioLimits::default().max_input_bytes {
        return Err("WAV must be a regular file within the input byte budget".into());
    }
    Ok(file)
}

fn source_hash(input: &mut File) -> Result<String, Box<dyn Error>> {
    input.seek(SeekFrom::Start(0))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 65536];
    let mut bytes = 0_u64;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or("WAV byte counter overflow")?;
        if bytes > AudioLimits::default().max_input_bytes {
            return Err("WAV exceeds the input byte budget".into());
        }
        hasher.update(&buffer[..count]);
    }
    input.seek(SeekFrom::Start(0))?;
    Ok(hasher.finalize().to_hex().to_string())
}

#[derive(Debug, Args)]
pub struct ApplyDialogueCutArgs {
    /// Original WAV audio whose content must match the decision list.
    pub audio: PathBuf,
    /// JSON decision list produced by dialogue-cut.
    #[arg(long)]
    pub edl: PathBuf,
    /// New PCM16 WAV; an existing file is never overwritten.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Deserialize)]
pub(super) struct EditSource {
    pub(super) blake3: String,
    pub(super) sample_rate: u32,
    pub(super) channels: u16,
    pub(super) total_samples: u64,
}

#[derive(Deserialize)]
pub(super) struct EditList {
    version: u32,
    pub(super) source: EditSource,
    unit: String,
    ranges: String,
    pub(super) keep: Vec<Interval>,
    pub(super) protected: Vec<Interval>,
    remove: Vec<Interval>,
}

impl EditList {
    pub(super) fn read(path: &Path) -> Result<Self, Box<dyn Error>> {
        let bytes = crate::read_bounded_file(path, 16 * 1024 * 1024)?;
        let list: Self = serde_json::from_slice(&bytes)?;
        if list.version != 1 || list.unit != "sample_frames" || list.ranges != "half_open" {
            return Err("unsupported edit decision list format".into());
        }
        list.validate_kept()?;
        Ok(list)
    }

    pub(super) fn validate_kept(&self) -> Result<u64, Box<dyn Error>> {
        if self.keep.len() > 100_000
            || self.protected.len() > 100_000
            || self.remove.len() > 100_000
        {
            return Err("edit decision list exceeds interval budget".into());
        }
        let total = self.source.total_samples;
        let mut previous = 0;
        let mut expected = 0_u64;
        let mut expected_remove = Vec::new();
        for range in &self.keep {
            if range.start_sample < previous
                || range.end_sample <= range.start_sample
                || range.end_sample > total
            {
                return Err(
                    "retained ranges must be sorted, disjoint, nonempty and within source".into(),
                );
            }
            if previous < range.start_sample {
                expected_remove.push(Interval {
                    start_sample: previous,
                    end_sample: range.start_sample,
                });
            }
            previous = range.end_sample;
            expected = expected
                .checked_add(range.end_sample - range.start_sample)
                .ok_or("retained sample count overflow")?;
        }
        if previous < total {
            expected_remove.push(Interval {
                start_sample: previous,
                end_sample: total,
            });
        }
        if self.remove.len() != expected_remove.len()
            || self
                .remove
                .iter()
                .zip(&expected_remove)
                .any(|(a, b)| a.start_sample != b.start_sample || a.end_sample != b.end_sample)
        {
            return Err("remove ranges must exactly complement keep ranges".into());
        }
        let mut protected_end = 0;
        for range in &self.protected {
            if range.start_sample < protected_end
                || range.end_sample <= range.start_sample
                || range.end_sample > total
            {
                return Err("protected ranges must be sorted, disjoint and within source".into());
            }
            protected_end = range.end_sample;
            let mut cursor = range.start_sample;
            let first = self.keep.partition_point(|keep| keep.end_sample <= cursor);
            for keep in &self.keep[first..] {
                if keep.start_sample > cursor {
                    break;
                }
                cursor = cursor.max(keep.end_sample);
                if cursor >= range.end_sample {
                    break;
                }
            }
            if cursor < range.end_sample {
                return Err("retained ranges do not cover a protected interval".into());
            }
        }
        Ok(expected)
    }
}

struct CutSource {
    source: WavSource<BufReader<File>>,
    keep: Vec<Interval>,
    range: usize,
    input_cursor: u64,
    output_cursor: u64,
    needs_seek: bool,
}

impl AudioSource for CutSource {
    fn format(&self) -> AudioFormat {
        self.source.format()
    }

    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        while self.range < self.keep.len() {
            let interval = self.keep[self.range];
            if self.needs_seek {
                self.source.seek_sample(interval.start_sample)?;
                self.input_cursor = interval.start_sample;
                self.needs_seek = false;
            }
            if self.input_cursor == interval.end_sample {
                self.range += 1;
                self.needs_seek = true;
                continue;
            }
            let count = (interval.end_sample - self.input_cursor).min(max_frames as u64) as usize;
            let mut block = self
                .source
                .read_block(count)?
                .ok_or_else(|| AudioError::Invalid("WAV ended before the retained range".into()))?;
            self.input_cursor += block.frames() as u64;
            block.start_sample = self.output_cursor;
            self.output_cursor += block.frames() as u64;
            return Ok(Some(block));
        }
        Ok(None)
    }
}

static SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

struct AudioSnapshot(PathBuf);
impl Drop for AudioSnapshot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn apply(args: ApplyDialogueCutArgs) -> Result<Value, Box<dyn Error>> {
    let list = EditList::read(&args.edl)?;
    let expected = list.validate_kept()?;
    let limits = AudioLimits::default();
    // Materialize and hash the same private copy that the exporter will decode.
    let input = open_audio(&args.audio)?;
    if input.metadata()?.len() > limits.max_input_bytes {
        return Err("WAV exceeds the input byte budget".into());
    }
    let name = args
        .output
        .file_name()
        .ok_or("output filename required")?
        .to_string_lossy();
    let temporary = args.output.with_file_name(format!(
        ".{name}.input-{}-{}.partial",
        std::process::id(),
        SNAPSHOT_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut copied = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let _snapshot = AudioSnapshot(temporary);
    let copied_bytes = io::copy(&mut input.take(limits.max_input_bytes + 1), &mut copied)?;
    if copied_bytes > limits.max_input_bytes {
        return Err("WAV exceeds the input byte budget".into());
    }
    let digest = source_hash(&mut copied)?;
    let source = WavSource::new(BufReader::new(copied), &limits)?;
    let format = source.format();
    if list.source.sample_rate != format.sample_rate
        || list.source.channels != format.channels
        || list.source.total_samples != source.total_samples()
        || list.source.blake3 != digest
    {
        return Err("edit decision list does not match WAV source".into());
    }
    let mut cut = CutSource {
        source,
        keep: list.keep,
        range: 0,
        input_cursor: 0,
        output_cursor: 0,
        needs_seek: true,
    };
    let stats = export_wav_exact_with_quantization(
        &args.output,
        &mut cut,
        expected,
        limits.max_block_frames,
        &AtomicBool::new(false),
        &limits,
        Pcm16Quantization::ExactCodes,
    )?;
    // WAV export publishes atomically without overwriting a pre-existing destination.
    let bytes = fs::metadata(&args.output)?.len();
    Ok(json!({"output": args.output, "format":"pcm16_wav",
        "sample_frames": stats.sample_frames, "sample_rate": stats.sample_rate,
        "channels": stats.channels, "bytes": bytes,
        "scope": "audio_only"}))
}
