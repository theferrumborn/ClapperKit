//! Streaming sample-domain envelopes with bounded storage and random-access reads.
//!
//! Project integration can use these values in audio-reactive scene evaluation.
use crate::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock};
use rve_core::{FrameRate, FrameSample};
use std::io::{Read, Seek, SeekFrom, Write};

const MAGIC: [u8; 8] = *b"RVEENV01";
const HEADER: u64 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeMeasure {
    /// Root mean square across all channels and sample frames in each window.
    Rms,
    /// Largest absolute sample across all channels in each window.
    Peak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeSpec {
    pub format: AudioFormat,
    pub total_samples: u64,
    pub window_samples: u32,
    pub measure: EnvelopeMeasure,
}

impl EnvelopeSpec {
    /// Exact fixed-record size, checked before a caller reserves disk space.
    pub fn storage_bytes(self, limits: &AudioLimits, max_bytes: u64) -> Result<u64, AudioError> {
        self.validate(limits, max_bytes).map(|(_, bytes)| bytes)
    }

    fn validate(self, limits: &AudioLimits, max_bytes: u64) -> Result<(u64, u64), AudioError> {
        self.format.validate(limits)?;
        if self.total_samples == 0 || self.window_samples == 0 {
            return Err(AudioError::Invalid(
                "envelope duration and window must be positive".into(),
            ));
        }
        let window = u64::from(self.window_samples);
        let count =
            self.total_samples / window + u64::from(!self.total_samples.is_multiple_of(window));
        let bytes = count
            .checked_mul(4)
            .and_then(|n| n.checked_add(HEADER))
            .ok_or(AudioError::Overflow)?;
        if bytes > max_bytes {
            return Err(AudioError::Limit(
                "envelope storage byte budget exceeded".into(),
            ));
        }
        Ok((count, bytes))
    }
}

/// Writes one envelope sequentially to an empty output without retaining duration-sized arrays.
pub struct EnvelopeWriter<W> {
    output: W,
    spec: EnvelopeSpec,
    limits: AudioLimits,
    next: u64,
    frames: u32,
    sum_squares: f64,
    peak: f32,
    failed: bool,
}

impl<W: Write> EnvelopeWriter<W> {
    pub fn new(
        mut output: W,
        spec: EnvelopeSpec,
        limits: &AudioLimits,
        max_bytes: u64,
    ) -> Result<Self, AudioError> {
        let (count, _) = spec.validate(limits, max_bytes)?;
        let mut header = [0u8; HEADER as usize];
        header[..8].copy_from_slice(&MAGIC);
        header[8..12].copy_from_slice(&spec.format.sample_rate.to_le_bytes());
        header[12..14].copy_from_slice(&spec.format.channels.to_le_bytes());
        header[14] = match spec.measure {
            EnvelopeMeasure::Rms => 0,
            EnvelopeMeasure::Peak => 1,
        };
        header[16..20].copy_from_slice(&spec.window_samples.to_le_bytes());
        header[24..32].copy_from_slice(&spec.total_samples.to_le_bytes());
        header[32..40].copy_from_slice(&count.to_le_bytes());
        output.write_all(&header)?;
        Ok(Self {
            output,
            spec,
            limits: limits.clone(),
            next: 0,
            frames: 0,
            sum_squares: 0.0,
            peak: 0.0,
            failed: false,
        })
    }

    pub fn push(&mut self, block: &PcmBlock) -> Result<(), AudioError> {
        if self.failed {
            return Err(AudioError::Invalid("envelope writer is poisoned".into()));
        }
        // A sink can publish part of a record and unwind before returning an error.
        // Only a completed push can safely make the writer reusable.
        self.failed = true;
        let result = self.push_inner(block);
        self.failed = result.is_err();
        result
    }

    fn push_inner(&mut self, block: &PcmBlock) -> Result<(), AudioError> {
        block.validate(&self.limits)?;
        let end = self
            .next
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        if block.format != self.spec.format
            || block.start_sample != self.next
            || end > self.spec.total_samples
        {
            return Err(AudioError::Invalid(
                "envelope PCM must be contiguous and match the declared format and duration".into(),
            ));
        }
        for frame in block
            .samples
            .chunks_exact(usize::from(self.spec.format.channels))
        {
            for sample in frame {
                let sample = f64::from(*sample);
                self.sum_squares += sample * sample;
                self.peak = self.peak.max(sample.abs() as f32);
            }
            self.frames += 1;
            self.next += 1;
            if self.frames == self.spec.window_samples {
                self.flush_window()?;
            }
        }
        Ok(())
    }

    fn flush_window(&mut self) -> Result<(), AudioError> {
        let value = match self.spec.measure {
            EnvelopeMeasure::Rms => libm::sqrt(
                self.sum_squares / (f64::from(self.frames) * f64::from(self.spec.format.channels)),
            ) as f32,
            EnvelopeMeasure::Peak => self.peak,
        };
        if !value.is_finite() {
            return Err(AudioError::Invalid("nonfinite envelope value".into()));
        }
        self.output.write_all(&value.to_le_bytes())?;
        self.frames = 0;
        self.sum_squares = 0.0;
        self.peak = 0.0;
        Ok(())
    }

    pub fn finish(mut self) -> Result<W, AudioError> {
        if self.failed || self.next != self.spec.total_samples {
            return Err(AudioError::Invalid(
                "incomplete or poisoned envelope writer".into(),
            ));
        }
        if self.frames != 0 {
            self.flush_window()?;
        }
        self.output.flush()?;
        Ok(self.output)
    }
}

/// Consumes a sequential audio source in bounded blocks; callers own publication of the output.
pub fn write_source<W: Write>(
    output: W,
    spec: EnvelopeSpec,
    source: &mut dyn AudioSource,
    limits: &AudioLimits,
    max_bytes: u64,
) -> Result<W, AudioError> {
    write_source_cancellable(output, spec, source, limits, max_bytes, || false)
}

/// Checks cancellation before each bounded source pull and before completing the writer.
pub fn write_source_cancellable<W: Write>(
    output: W,
    spec: EnvelopeSpec,
    source: &mut dyn AudioSource,
    limits: &AudioLimits,
    max_bytes: u64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<W, AudioError> {
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    if limits.max_block_frames == 0 || source.format() != spec.format {
        return Err(AudioError::Invalid(
            "envelope source format or block limit is invalid".into(),
        ));
    }
    let mut writer = EnvelopeWriter::new(output, spec, limits, max_bytes)?;
    loop {
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        if source.format() != spec.format {
            return Err(AudioError::Invalid("envelope source changed format".into()));
        }
        let Some(block) = source.read_block_cancellable(limits.max_block_frames, &mut cancelled)?
        else {
            break;
        };
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        // An empty successful block could otherwise make an untrusted source spin forever.
        if block.frames() == 0 {
            return Err(AudioError::Invalid(
                "envelope source returned an empty block".into(),
            ));
        }
        writer.push(&block)?;
    }
    if cancelled() {
        return Err(AudioError::Cancelled);
    }
    writer.finish()
}

/// The caller must pin the underlying bytes; each query reads at most two scalar values.
pub struct EnvelopeReader<R> {
    input: R,
    spec: EnvelopeSpec,
    count: u64,
}

impl<R: Read + Seek> EnvelopeReader<R> {
    pub fn open(mut input: R, limits: &AudioLimits, max_bytes: u64) -> Result<Self, AudioError> {
        input.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; HEADER as usize];
        input.read_exact(&mut header)?;
        if header[..8] != MAGIC || header[15] != 0 || header[20..24] != [0; 4] {
            return Err(AudioError::Invalid("invalid envelope header".into()));
        }
        let measure = match header[14] {
            0 => EnvelopeMeasure::Rms,
            1 => EnvelopeMeasure::Peak,
            _ => return Err(AudioError::Invalid("unknown envelope measure".into())),
        };
        let spec = EnvelopeSpec {
            format: AudioFormat {
                sample_rate: u32::from_le_bytes(header[8..12].try_into().unwrap()),
                channels: u16::from_le_bytes(header[12..14].try_into().unwrap()),
            },
            window_samples: u32::from_le_bytes(header[16..20].try_into().unwrap()),
            total_samples: u64::from_le_bytes(header[24..32].try_into().unwrap()),
            measure,
        };
        let stored_count = u64::from_le_bytes(header[32..40].try_into().unwrap());
        let (count, bytes) = spec.validate(limits, max_bytes)?;
        if stored_count != count || input.seek(SeekFrom::End(0))? != bytes {
            return Err(AudioError::Invalid(
                "envelope length or count mismatch".into(),
            ));
        }
        Ok(Self { input, spec, count })
    }

    pub fn spec(&self) -> EnvelopeSpec {
        self.spec
    }

    /// Linear interpolation at an exact rational sample position; last window holds to duration.
    pub fn sample(&mut self, numerator: u128, denominator: u128) -> Result<f32, AudioError> {
        if denominator == 0 {
            return Err(AudioError::Invalid("zero sample denominator".into()));
        }
        let whole = u64::try_from(numerator / denominator).map_err(|_| AudioError::Overflow)?;
        self.sample_parts(whole, numerator % denominator, denominator)
    }

    /// Converts an exact video sample to the root audio clock without rounding to an integer sample.
    pub fn sample_frame(&mut self, fps: FrameRate, frame: FrameSample) -> Result<f32, AudioError> {
        fps.validate()
            .map_err(|cause| AudioError::Invalid(cause.to_string()))?;
        let factor = u128::from(fps.denominator) * u128::from(self.spec.format.sample_rate);
        let absolute = u128::from(frame.whole())
            .checked_mul(factor)
            .ok_or(AudioError::Overflow)?;
        let divisor = u128::from(fps.numerator);
        let fraction_denominator = u128::from(frame.denominator());
        // Divide the large whole-frame term first so high clocks retain their fractional position.
        let fractional = (absolute % divisor)
            .checked_mul(fraction_denominator)
            .and_then(|n| {
                u128::from(frame.numerator())
                    .checked_mul(factor)?
                    .checked_add(n)
            })
            .ok_or(AudioError::Overflow)?;
        let denominator = divisor
            .checked_mul(fraction_denominator)
            .ok_or(AudioError::Overflow)?;
        let whole = (absolute / divisor)
            .checked_add(fractional / denominator)
            .ok_or(AudioError::Overflow)?;
        self.sample_parts(
            u64::try_from(whole).map_err(|_| AudioError::Overflow)?,
            fractional % denominator,
            denominator,
        )
    }

    fn sample_parts(
        &mut self,
        whole: u64,
        remainder: u128,
        denominator: u128,
    ) -> Result<f32, AudioError> {
        if whole >= self.spec.total_samples {
            return Err(AudioError::Invalid(
                "envelope sample outside duration".into(),
            ));
        }
        let window = u64::from(self.spec.window_samples);
        let index = whole / window;
        let first = self.read_value(index)?;
        if index + 1 >= self.count {
            return Ok(first);
        }
        let next = self.read_value(index + 1)?;
        // Prefer the original integer ratio when it fits, but valid u128 fractions
        // must not fail just because multiplying the denominator by the window overflows.
        let exact = u128::from(self.spec.window_samples)
            .checked_mul(denominator)
            .and_then(|divisor| {
                u128::from(whole % window)
                    .checked_mul(denominator)
                    .and_then(|n| n.checked_add(remainder))
                    .map(|position| position as f64 / divisor as f64)
            });
        let weight = exact.unwrap_or_else(|| {
            ((whole % window) as f64 + remainder as f64 / denominator as f64) / window as f64
        });
        Ok((f64::from(first) + (f64::from(next) - f64::from(first)) * weight) as f32)
    }

    fn read_value(&mut self, index: u64) -> Result<f32, AudioError> {
        let offset = index
            .checked_mul(4)
            .and_then(|n| n.checked_add(HEADER))
            .ok_or(AudioError::Overflow)?;
        self.input.seek(SeekFrom::Start(offset))?;
        let mut bytes = [0; 4];
        self.input.read_exact(&mut bytes)?;
        let value = f32::from_le_bytes(bytes);
        if !value.is_finite() || value < 0.0 {
            return Err(AudioError::Invalid("invalid stored envelope value".into()));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn spec(measure: EnvelopeMeasure) -> EnvelopeSpec {
        EnvelopeSpec {
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 2,
            },
            total_samples: 5,
            window_samples: 2,
            measure,
        }
    }

    fn build(measure: EnvelopeMeasure, chunks: &[usize]) -> Vec<u8> {
        let limits = AudioLimits::default();
        let source = [1.0, -1.0, 0.0, 0.0, 0.5, -0.5, 0.5, -0.5, 0.25, -0.25];
        let mut writer = EnvelopeWriter::new(Vec::new(), spec(measure), &limits, 1024).unwrap();
        let mut position = 0;
        for frames in chunks {
            let block = PcmBlock::new(
                position as u64,
                spec(measure).format,
                source[position * 2..(position + frames) * 2].to_vec(),
                &limits,
            )
            .unwrap();
            writer.push(&block).unwrap();
            position += frames;
        }
        writer.finish().unwrap()
    }

    #[test]
    fn stereo_rms_partial_window_and_chunking_have_exact_sample_positions() {
        let bytes = build(EnvelopeMeasure::Rms, &[1, 3, 1]);
        assert_eq!(bytes, build(EnvelopeMeasure::Rms, &[5]));
        let mut reader =
            EnvelopeReader::open(Cursor::new(bytes), &AudioLimits::default(), 1024).unwrap();
        assert!((reader.sample(0, 1).unwrap() - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(reader.sample(2, 1).unwrap(), 0.5);
        assert_eq!(reader.sample(4, 1).unwrap(), 0.25);
        assert_eq!(reader.sample(9, 2).unwrap(), 0.25);
        assert!(
            (reader.sample(1, 1).unwrap() - ((std::f32::consts::FRAC_1_SQRT_2 + 0.5) / 2.0)).abs()
                < 1e-6
        );
        // This NTSC subframe maps to an exact 1.001 audio-sample position.
        let ntsc = reader
            .sample_frame(
                FrameRate::new(30_000, 1001).unwrap(),
                FrameSample::new(0, 1, 1600).unwrap(),
            )
            .unwrap();
        let expected =
            std::f64::consts::FRAC_1_SQRT_2 + (0.5 - std::f64::consts::FRAC_1_SQRT_2) * 0.5005;
        assert!((f64::from(ntsc) - expected).abs() < 1e-6);
        assert!(reader.sample(5, 1).is_err());
        assert!(reader.sample(0, 0).is_err());
    }

    #[test]
    fn peak_writer_rejects_discontinuous_or_incomplete_streams() {
        let bytes = build(EnvelopeMeasure::Peak, &[2, 2, 1]);
        let mut reader =
            EnvelopeReader::open(Cursor::new(bytes), &AudioLimits::default(), 1024).unwrap();
        assert_eq!(reader.sample(0, 1).unwrap(), 1.0);
        assert_eq!(reader.sample(2, 1).unwrap(), 0.5);
        assert_eq!(reader.sample(4, 1).unwrap(), 0.25);
        let limits = AudioLimits::default();
        let mut writer =
            EnvelopeWriter::new(Vec::new(), spec(EnvelopeMeasure::Peak), &limits, 1024).unwrap();
        let wrong = PcmBlock::new(
            1,
            spec(EnvelopeMeasure::Peak).format,
            vec![0.0, 0.0],
            &limits,
        )
        .unwrap();
        assert!(writer.push(&wrong).is_err());
        assert!(writer.finish().is_err());
        assert!(EnvelopeWriter::new(Vec::new(), spec(EnvelopeMeasure::Peak), &limits, 51).is_err());
    }

    #[test]
    fn valid_extreme_fraction_denominators_do_not_overflow_interpolation() {
        let bytes = build(EnvelopeMeasure::Peak, &[2, 2, 1]);
        let mut reader =
            EnvelopeReader::open(Cursor::new(bytes), &AudioLimits::default(), 1024).unwrap();
        // Both fractions are exactly representable in the public input domain, while
        // multiplying their denominator by the two-sample window exceeds u128.
        assert_eq!(reader.sample(0, u128::MAX).unwrap(), 1.0);
        assert_eq!(reader.sample(u128::MAX / 2, u128::MAX).unwrap(), 0.875);
        assert_eq!(reader.sample(u128::MAX, u128::MAX).unwrap(), 0.75);
        assert_eq!(
            reader.sample_parts(1, u128::MAX / 2, u128::MAX).unwrap(),
            0.625
        );
        // A held final window needs no interpolation at all.
        assert_eq!(reader.sample_parts(4, 0, u128::MAX).unwrap(), 0.25);
    }

    #[test]
    fn truncated_corrupted_and_poisoned_values_are_rejected_on_read() {
        let original = build(EnvelopeMeasure::Peak, &[5]);
        let limits = AudioLimits::default();
        let mut short = original.clone();
        short.pop();
        assert!(EnvelopeReader::open(Cursor::new(short), &limits, 1024).is_err());
        let mut bad_header = original.clone();
        bad_header[20] = 1;
        assert!(EnvelopeReader::open(Cursor::new(bad_header), &limits, 1024).is_err());
        let mut bad_value = original;
        bad_value[40..44].copy_from_slice(&f32::NAN.to_le_bytes());
        let mut reader = EnvelopeReader::open(Cursor::new(bad_value), &limits, 1024).unwrap();
        assert!(reader.sample(0, 1).is_err());
    }

    #[test]
    fn streaming_source_cannot_spin_on_empty_blocks() {
        struct Empty(AudioFormat);
        impl AudioSource for Empty {
            fn format(&self) -> AudioFormat {
                self.0
            }
            fn read_block(&mut self, _max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
                Ok(Some(PcmBlock {
                    start_sample: 0,
                    format: self.0,
                    samples: Vec::new(),
                }))
            }
        }
        let config = spec(EnvelopeMeasure::Peak);
        assert!(
            write_source(
                Vec::new(),
                config,
                &mut Empty(config.format),
                &AudioLimits::default(),
                1024
            )
            .is_err()
        );
    }

    #[test]
    fn output_failure_poisoning_prevents_successful_finish() {
        struct FailingSink(usize);
        impl Write for FailingSink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.0 >= HEADER as usize {
                    return Err(std::io::Error::other("full"));
                }
                self.0 += bytes.len();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let limits = AudioLimits::default();
        let config = spec(EnvelopeMeasure::Peak);
        let mut writer = EnvelopeWriter::new(FailingSink(0), config, &limits, 1024).unwrap();
        let block = PcmBlock::new(0, config.format, vec![0.0; 4], &limits).unwrap();
        assert!(writer.push(&block).is_err());
        assert!(writer.finish().is_err());
    }

    #[test]
    fn unwinding_after_partial_envelope_record_poison_writer() {
        struct PanicSink {
            bytes: Vec<u8>,
            panicked: bool,
        }
        impl Write for PanicSink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.bytes.len() >= HEADER as usize && !self.panicked {
                    // Simulate a sink that publishes part of a record before unwinding.
                    self.bytes.extend_from_slice(&bytes[..2]);
                    self.panicked = true;
                    panic!("injected partial envelope write");
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let limits = AudioLimits::default();
        let config = spec(EnvelopeMeasure::Peak);
        let mut writer = EnvelopeWriter::new(
            PanicSink {
                bytes: Vec::new(),
                panicked: false,
            },
            config,
            &limits,
            1024,
        )
        .unwrap();
        let first = PcmBlock::new(0, config.format, vec![0.5; 4], &limits).unwrap();
        let next = PcmBlock::new(2, config.format, vec![0.5; 6], &limits).unwrap();
        let failure =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| writer.push(&first)));
        assert!(failure.is_err());
        assert_eq!(writer.output.bytes.len(), HEADER as usize + 2);
        // A caught panic must not allow a subsequent push or a successful finish.
        assert!(
            matches!(writer.push(&next), Err(AudioError::Invalid(message))
            if message == "envelope writer is poisoned")
        );
        assert!(writer.finish().is_err());
    }

    #[test]
    fn real_file_supports_shuffled_random_access() {
        use std::{
            fs::OpenOptions,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        struct Temporary(std::path::PathBuf);
        impl Drop for Temporary {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
        std::fs::create_dir_all(&directory).unwrap();
        let path = Temporary(directory.join(format!(
            "envelope-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path.0)
            .unwrap();
        let limits = AudioLimits::default();
        let config = spec(EnvelopeMeasure::Peak);
        let mut writer = EnvelopeWriter::new(file, config, &limits, 1024).unwrap();
        let block = PcmBlock::new(
            0,
            config.format,
            vec![1.0, -1.0, 0.0, 0.0, 0.5, -0.5, 0.5, -0.5, 0.25, -0.25],
            &limits,
        )
        .unwrap();
        writer.push(&block).unwrap();
        let file = writer.finish().unwrap();
        let mut reader = EnvelopeReader::open(file, &limits, 1024).unwrap();
        // Random seeks do not depend on prior read order or a frame-sized cache.
        for (position, expected) in [(4, 0.25), (0, 1.0), (2, 0.5), (4, 0.25)] {
            assert_eq!(reader.sample(position, 1).unwrap(), expected);
        }
    }

    #[test]
    fn large_rational_positions_read_only_two_neighbor_values() {
        struct SparseEnvelope {
            header: Vec<u8>,
            length: u64,
            position: u64,
            wanted: u64,
            reads: usize,
        }
        impl Read for SparseEnvelope {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                if self.position == 0 && out.len() == self.header.len() {
                    out.copy_from_slice(&self.header);
                } else {
                    let index = (self.position - HEADER) / 4;
                    assert!(index == self.wanted || index == self.wanted + 1);
                    assert_eq!(out.len(), 4);
                    let value = if index == self.wanted { 1.0f32 } else { 3.0f32 };
                    out.copy_from_slice(&value.to_le_bytes());
                    self.reads += 1;
                }
                self.position += out.len() as u64;
                Ok(out.len())
            }
        }
        impl Seek for SparseEnvelope {
            fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
                let next = match from {
                    SeekFrom::Start(n) => i128::from(n),
                    SeekFrom::End(n) => i128::from(self.length) + i128::from(n),
                    SeekFrom::Current(n) => i128::from(self.position) + i128::from(n),
                };
                self.position =
                    u64::try_from(next).map_err(|_| std::io::ErrorKind::InvalidInput)?;
                Ok(self.position)
            }
        }
        let index = (1u64 << 53) + 1;
        let huge = EnvelopeSpec {
            total_samples: index + 3,
            window_samples: 1,
            ..spec(EnvelopeMeasure::Peak)
        };
        let limits = AudioLimits::default();
        // Only the fixed header is materialized; the fake backing file exposes two requested values.
        let header = EnvelopeWriter::new(Vec::new(), huge, &limits, u64::MAX)
            .unwrap()
            .output;
        let backing = SparseEnvelope {
            header,
            length: HEADER + 4 * huge.total_samples,
            position: 0,
            wanted: index,
            reads: 0,
        };
        let mut reader = EnvelopeReader::open(backing, &limits, u64::MAX).unwrap();
        assert_eq!(reader.sample(u128::from(index) * 2 + 1, 2).unwrap(), 2.0);
        assert_eq!(reader.input.reads, 2);
        assert_eq!(
            reader
                .sample_frame(
                    FrameRate::new(48_000, 1).unwrap(),
                    FrameSample::new(index, 1, 2).unwrap()
                )
                .unwrap(),
            2.0
        );
        assert_eq!(reader.input.reads, 4);
    }
}
