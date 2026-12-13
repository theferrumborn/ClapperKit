//! Streaming WAV PCM conversion and cancellable same-directory, no-clobber publication.

use crate::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock};
use serde::Serialize;
use std::{
    fs,
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

pub struct WavSource<R: Read + Seek> {
    reader: WavReader<R>,
    format: AudioFormat,
    next: u64,
    total: u64,
    seek_compatible: bool,
    failed: bool,
    limits: AudioLimits,
}

enum WavReader<R: Read + Seek> {
    // None means a failed recovery left this reader unusable rather than misaligned.
    Riff(Option<hound::WavReader<R>>),
    // RF64 input is deliberately restricted to the PCM16 format emitted by this engine.
    Rf64 { reader: R, data_start: u64 },
}

fn riff_data_extent<R: Read + Seek>(
    reader: &mut R,
    riff_end: u64,
) -> Result<(u64, u64), AudioError> {
    reader.seek(SeekFrom::Start(12))?;
    let mut saw_format = false;
    // Independently walk outer chunk boundaries; nested payload bytes are never headers.
    for _ in 0..65_536 {
        let position = reader.stream_position()?;
        if position.checked_add(8).ok_or(AudioError::Overflow)? > riff_end {
            return Err(AudioError::Invalid(
                "RIFF data chunk missing or truncated".into(),
            ));
        }
        let mut header = [0_u8; 8];
        reader.read_exact(&mut header)?;
        let size = u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap()));
        let start = reader.stream_position()?;
        let end = start.checked_add(size).ok_or(AudioError::Overflow)?;
        if end > riff_end {
            return Err(AudioError::Invalid(
                "RIFF chunk exceeds container extent".into(),
            ));
        }
        if &header[..4] == b"fmt " {
            if saw_format {
                return Err(AudioError::Invalid("duplicate RIFF fmt chunk".into()));
            }
            if size < 16 {
                return Err(AudioError::Invalid("truncated RIFF fmt chunk".into()));
            }
            let mut format = [0_u8; 16];
            reader.read_exact(&mut format)?;
            let channels = u16::from_le_bytes(format[2..4].try_into().unwrap());
            let alignment = u16::from_le_bytes(format[12..14].try_into().unwrap());
            // Hound divides block alignment by channels without checking the remainder.
            if channels == 0 || alignment == 0 || !alignment.is_multiple_of(channels) {
                return Err(AudioError::Invalid(
                    "invalid RIFF channel block alignment".into(),
                ));
            }
            saw_format = true;
        }
        if &header[..4] == b"data" {
            if !saw_format {
                return Err(AudioError::Invalid(
                    "RIFF fmt chunk missing before data".into(),
                ));
            }
            // The word-alignment pad belongs to RIFF even though it is not audio data.
            if end.checked_add(size & 1).ok_or(AudioError::Overflow)? > riff_end {
                return Err(AudioError::Invalid("RIFF data padding is truncated".into()));
            }
            return Ok((start, size));
        }
        // RIFF chunks are word-aligned; the pad byte is outside the declared payload.
        let next = end.checked_add(size & 1).ok_or(AudioError::Overflow)?;
        if next > riff_end {
            return Err(AudioError::Invalid(
                "RIFF chunk padding is truncated".into(),
            ));
        }
        reader.seek(SeekFrom::Start(next))?;
    }
    Err(AudioError::Limit(
        "RIFF header chunk budget exceeded".into(),
    ))
}

fn rf64_source<R: Read + Seek>(
    mut reader: R,
    bytes: u64,
    limits: &AudioLimits,
) -> Result<WavSource<R>, AudioError> {
    let mut head = [0u8; 48];
    reader.read_exact(&mut head)?;
    if &head[..4] != b"RF64"
        || head[4..8] != u32::MAX.to_le_bytes()
        || &head[8..16] != b"WAVEds64"
        || u32::from_le_bytes(head[16..20].try_into().unwrap()) != 28
        || u32::from_le_bytes(head[44..48].try_into().unwrap()) != 0
    {
        return Err(AudioError::Invalid(
            "unsupported RF64 header or ds64 table".into(),
        ));
    }
    let riff_size = u64::from_le_bytes(head[20..28].try_into().unwrap());
    let data_size = u64::from_le_bytes(head[28..36].try_into().unwrap());
    let total = u64::from_le_bytes(head[36..44].try_into().unwrap());
    let riff_end = riff_size.checked_add(8).ok_or(AudioError::Overflow)?;
    if riff_end > bytes || riff_end < 48 {
        return Err(AudioError::Invalid("truncated RF64 container".into()));
    }
    let mut format = None;
    // Bound header scanning independently of the 64-bit audio extent.
    for _ in 0..1024 {
        let position = reader.stream_position()?;
        if position > 1_048_576 || position.checked_add(8).ok_or(AudioError::Overflow)? > riff_end {
            return Err(AudioError::Invalid("RF64 header exceeds bounds".into()));
        }
        let mut chunk = [0u8; 8];
        reader.read_exact(&mut chunk)?;
        let size = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
        let start = reader.stream_position()?;
        // A second size table could otherwise give conflicting container interpretations.
        if &chunk[..4] == b"ds64" {
            return Err(AudioError::Invalid("duplicate RF64 ds64 chunk".into()));
        }
        if &chunk[..4] == b"data" {
            let format: AudioFormat =
                format.ok_or_else(|| AudioError::Invalid("RF64 fmt chunk missing".into()))?;
            let frame_bytes = u64::from(format.channels) * 2;
            if size != u32::MAX
                || !data_size.is_multiple_of(frame_bytes)
                || total != data_size / frame_bytes
                || start.checked_add(data_size).ok_or(AudioError::Overflow)? > riff_end
            {
                return Err(AudioError::Invalid(
                    "invalid or truncated RF64 data extent".into(),
                ));
            }
            return Ok(WavSource {
                reader: WavReader::Rf64 {
                    reader,
                    data_start: start,
                },
                format,
                next: 0,
                total,
                seek_compatible: true,
                failed: false,
                limits: limits.clone(),
            });
        }
        let end = start
            .checked_add(u64::from(size))
            .and_then(|n| n.checked_add(u64::from(size & 1)))
            .ok_or(AudioError::Overflow)?;
        if end > riff_end || end > 1_048_576 {
            return Err(AudioError::Invalid(
                "RF64 chunk exceeds header bounds".into(),
            ));
        }
        if &chunk[..4] == b"fmt " {
            if format.is_some() || !matches!(size, 16 | 40) {
                return Err(AudioError::Invalid("unsupported RF64 fmt chunk".into()));
            }
            let mut fmt = [0u8; 40];
            reader.read_exact(&mut fmt[..size as usize])?;
            let tag = u16::from_le_bytes(fmt[0..2].try_into().unwrap());
            let channels = u16::from_le_bytes(fmt[2..4].try_into().unwrap());
            let rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
            let byte_rate = u32::from_le_bytes(fmt[8..12].try_into().unwrap());
            let alignment = u16::from_le_bytes(fmt[12..14].try_into().unwrap());
            let bits = u16::from_le_bytes(fmt[14..16].try_into().unwrap());
            let pcm_guid = [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
            let valid_tag = (tag == 1 && size == 16)
                || (tag == 0xfffe
                    && size == 40
                    && u16::from_le_bytes(fmt[16..18].try_into().unwrap()) == 22
                    && u16::from_le_bytes(fmt[18..20].try_into().unwrap()) == 16
                    && fmt[24..40] == pcm_guid);
            let parsed = AudioFormat {
                sample_rate: rate,
                channels,
            };
            parsed.validate(limits)?;
            if !valid_tag
                || bits != 16
                || u32::from(alignment) != u32::from(channels) * 2
                || u32::from(alignment).checked_mul(rate) != Some(byte_rate)
            {
                return Err(AudioError::Invalid("unsupported RF64 PCM format".into()));
            }
            format = Some(parsed);
        }
        reader.seek(SeekFrom::Start(end))?;
    }
    Err(AudioError::Limit(
        "RF64 header chunk budget exceeded".into(),
    ))
}

impl<R: Read + Seek> WavSource<R> {
    pub fn new(reader: R, limits: &AudioLimits) -> Result<Self, AudioError> {
        Self::new_inner(reader, limits, false)
    }

    /// Opt into the bounded PCM16 RF64 subset; ordinary `new` retains its RIFF contract.
    pub fn new_with_rf64(reader: R, limits: &AudioLimits) -> Result<Self, AudioError> {
        Self::new_inner(reader, limits, true)
    }

    fn new_inner(
        mut reader: R,
        limits: &AudioLimits,
        allow_rf64: bool,
    ) -> Result<Self, AudioError> {
        let bytes = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;
        if bytes > limits.max_input_bytes {
            return Err(AudioError::Limit("WAV input byte budget exceeded".into()));
        }
        if allow_rf64 {
            let mut signature = [0u8; 4];
            reader.read_exact(&mut signature)?;
            reader.seek(SeekFrom::Start(0))?;
            if &signature == b"RF64" {
                return rf64_source(reader, bytes, limits);
            }
        }
        // Hound reads but does not enforce RIFF's declared container extent. Bound
        // its probe before chunk scanning, including when trailing file bytes exist.
        let mut header = [0_u8; 12];
        reader.read_exact(&mut header)?;
        if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
            return Err(AudioError::Invalid("invalid RIFF/WAVE header".into()));
        }
        let riff_end = u64::from(u32::from_le_bytes(header[4..8].try_into().unwrap())) + 8;
        if riff_end < 12 || riff_end > bytes {
            return Err(AudioError::Invalid(
                "invalid or truncated RIFF extent".into(),
            ));
        }
        let (expected_data_start, expected_data_size) = riff_data_extent(&mut reader, riff_end)?;
        reader.seek(SeekFrom::Start(0))?;
        // Inspect the data extent on this same reader before constructing the owning decoder.
        let (spec, scalar_samples) = {
            // Hound must not scan beyond the actual outer data header, even when
            // it misinterprets nested bytes in an extended metadata chunk.
            let mut bounded = (&mut reader).take(expected_data_start);
            let probe = hound::WavReader::new(&mut bounded)?;
            (probe.spec(), probe.len())
        };
        let data_start = reader.stream_position()?;
        if data_start != expected_data_start {
            return Err(AudioError::Invalid(
                "WAV decoder disagrees with RIFF chunk boundaries".into(),
            ));
        }
        reader.seek(SeekFrom::Start(
            data_start.checked_sub(4).ok_or(AudioError::Overflow)?,
        ))?;
        let mut data_size = [0u8; 4];
        reader.read_exact(&mut data_size)?;
        let data_size = u64::from(u32::from_le_bytes(data_size));
        if data_size != expected_data_size
            || data_start
                .checked_add(data_size)
                .ok_or(AudioError::Overflow)?
                > riff_end
        {
            return Err(AudioError::Invalid(
                "WAV data chunk exceeds RIFF extent".into(),
            ));
        }
        // Hound seek uses valid bits/8, which is wrong for padded PCM such as 24-in-32 storage.
        let seek_compatible = scalar_samples == 0
            || data_size / u64::from(scalar_samples) == u64::from(spec.bits_per_sample / 8);
        reader.seek(SeekFrom::Start(0))?;
        let reader = hound::WavReader::new(reader)?;
        let format = AudioFormat {
            sample_rate: spec.sample_rate,
            channels: spec.channels,
        };
        format.validate(limits)?;
        if !matches!(
            (spec.sample_format, spec.bits_per_sample),
            (hound::SampleFormat::Int, 8 | 16 | 24 | 32) | (hound::SampleFormat::Float, 32)
        ) {
            return Err(AudioError::Invalid(
                "only integer PCM 8/16/24/32 or float32 WAV supported".into(),
            ));
        }
        if !u64::from(reader.len()).is_multiple_of(u64::from(format.channels)) {
            return Err(AudioError::Invalid(
                "WAV channel frame is incomplete".into(),
            ));
        }
        let total = u64::from(reader.duration());
        Ok(Self {
            reader: WavReader::Riff(Some(reader)),
            format,
            next: 0,
            total,
            seek_compatible,
            failed: false,
            limits: limits.clone(),
        })
    }
    pub fn total_samples(&self) -> u64 {
        self.total
    }
    pub fn seek_sample(&mut self, sample: u64) -> Result<(), AudioError> {
        if self.failed {
            return Err(AudioError::Invalid(
                "WAV source cannot resume after failed recovery".into(),
            ));
        }
        // A custom Seek can move its cursor before unwinding; a caught panic
        // cannot make that cursor safe to reuse.
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if sample > self.total {
                return Err(AudioError::Invalid(
                    "WAV seek exceeds source sample length".into(),
                ));
            }
            if !self.seek_compatible {
                return Err(AudioError::Invalid(
                    "sample seeking of padded PCM storage is unsupported".into(),
                ));
            }
            match &mut self.reader {
                WavReader::Riff(reader) => {
                    let reader = reader.as_mut().ok_or_else(|| {
                        AudioError::Invalid("WAV source cannot resume after failed recovery".into())
                    })?;
                    let scalar = sample
                        .checked_mul(u64::from(self.format.channels))
                        .ok_or(AudioError::Overflow)?;
                    if scalar > u64::from(u32::MAX) {
                        return Err(AudioError::Overflow);
                    }
                    if let Err(error) =
                        reader.seek(u32::try_from(sample).map_err(|_| AudioError::Overflow)?)
                    {
                        // A failing Seek implementation is allowed to have moved its cursor.
                        self.failed = true;
                        return Err(error.into());
                    }
                }
                WavReader::Rf64 { reader, data_start } => {
                    let offset = sample
                        .checked_mul(u64::from(self.format.channels))
                        .and_then(|n| n.checked_mul(2))
                        .and_then(|n| data_start.checked_add(n))
                        .ok_or(AudioError::Overflow)?;
                    if let Err(error) = reader.seek(SeekFrom::Start(offset)) {
                        self.failed = true;
                        return Err(error.into());
                    }
                }
            }
            self.next = sample;
            Ok(())
        }));
        match attempt {
            Ok(result) => result,
            Err(payload) => {
                self.failed = true;
                std::panic::resume_unwind(payload)
            }
        }
    }
}

impl<R: Read + Seek> AudioSource for WavSource<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }
    fn read_block(&mut self, max_frames: usize) -> Result<Option<PcmBlock>, AudioError> {
        self.read_block_cancellable(max_frames, &mut || false)
    }

    fn read_block_cancellable(
        &mut self,
        max_frames: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PcmBlock>, AudioError> {
        if self.failed {
            return Err(AudioError::Invalid(
                "WAV source cannot resume after failed recovery".into(),
            ));
        }
        // A caller can catch a reader/callback panic, but unwinding cannot
        // restore a partially consumed decoder cursor. Keep normal error retry
        // recovery intact while making the unwound source terminal.
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            if max_frames == 0 || max_frames > self.limits.max_block_frames {
                return Err(AudioError::Limit("WAV block frame budget invalid".into()));
            }
            if self.next == self.total {
                return Ok(None);
            }
            let frames = (self.total - self.next).min(max_frames as u64) as usize;
            let count = frames
                .checked_mul(usize::from(self.format.channels))
                .ok_or(AudioError::Overflow)?;
            let mut samples = Vec::with_capacity(count);
            if let WavReader::Rf64 { reader, data_start } = &mut self.reader {
                // Decode fixed-size PCM chunks instead of allocating a second block-sized buffer.
                let mut bytes = [0u8; 8192];
                let mut remaining = count;
                let block_start = self
                    .next
                    .checked_mul(u64::from(self.format.channels))
                    .and_then(|samples| samples.checked_mul(2))
                    .and_then(|offset| data_start.checked_add(offset))
                    .ok_or(AudioError::Overflow)?;
                while remaining != 0 {
                    if cancelled() {
                        // A cancelled partial block must not advance the next retry's input cursor.
                        if let Err(error) = reader.seek(SeekFrom::Start(block_start)) {
                            self.failed = true;
                            return Err(error.into());
                        }
                        return Err(AudioError::Cancelled);
                    }
                    let scalars = remaining.min(bytes.len() / 2);
                    let chunk = &mut bytes[..scalars * 2];
                    if let Err(error) = reader.read_exact(chunk) {
                        // Seekable inputs can be retried after a transient short read or I/O failure.
                        if let Err(recovery) = reader.seek(SeekFrom::Start(block_start)) {
                            self.failed = true;
                            return Err(recovery.into());
                        }
                        return Err(error.into());
                    }
                    samples.extend(
                        chunk
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0),
                    );
                    remaining -= scalars;
                }
                if cancelled() {
                    // A cancellation arriving during the last chunk also leaves a retryable cursor.
                    if let Err(error) = reader.seek(SeekFrom::Start(block_start)) {
                        self.failed = true;
                        return Err(error.into());
                    }
                    return Err(AudioError::Cancelled);
                }
            } else if let WavReader::Riff(reader) = &mut self.reader {
                let mut attempted_read = false;
                let result = (|| -> Result<(), AudioError> {
                    let source = reader.as_mut().ok_or_else(|| {
                        AudioError::Invalid("WAV source cannot resume after failed recovery".into())
                    })?;
                    if source.spec().sample_format == hound::SampleFormat::Float {
                        let mut values = source.samples::<f32>();
                        for index in 0..count {
                            // Poll at bounded intervals, including before the first scalar sample.
                            if index % 1024 == 0 && cancelled() {
                                return Err(AudioError::Cancelled);
                            }
                            attempted_read = true;
                            samples.push(values.next().ok_or_else(|| {
                                AudioError::Invalid("truncated WAV sample data".into())
                            })??);
                        }
                    } else {
                        let divisor = (1u64 << (source.spec().bits_per_sample - 1)) as f64;
                        let mut values = source.samples::<i32>();
                        for index in 0..count {
                            if index % 1024 == 0 && cancelled() {
                                return Err(AudioError::Cancelled);
                            }
                            attempted_read = true;
                            samples.push(
                                (f64::from(values.next().ok_or_else(|| {
                                    AudioError::Invalid("truncated WAV sample data".into())
                                })??)
                                    / divisor) as f32,
                            );
                        }
                    }
                    if cancelled() {
                        return Err(AudioError::Cancelled);
                    }
                    if samples.iter().any(|value| !value.is_finite()) {
                        return Err(AudioError::Invalid("nonfinite PCM sample".into()));
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    // Hound increments its logical sample counter even on partial I/O errors.
                    // Reopen from byte zero before seeking; a relative seek alone is unsafe.
                    if attempted_read
                        && let Some(old) = reader.take().filter(|_| self.seek_compatible)
                    {
                        let mut underlying = old.into_inner();
                        let restored = (|| -> Result<_, AudioError> {
                            underlying.seek(SeekFrom::Start(0))?;
                            let mut reopened = hound::WavReader::new(underlying)?;
                            reopened.seek(
                                u32::try_from(self.next).map_err(|_| AudioError::Overflow)?,
                            )?;
                            Ok(reopened)
                        })();
                        if let Ok(reopened) = restored {
                            *reader = Some(reopened);
                        }
                    }
                    return Err(error);
                }
            }
            let block = PcmBlock::new(self.next, self.format, samples, &self.limits)?;
            self.next = self
                .next
                .checked_add(frames as u64)
                .ok_or(AudioError::Overflow)?;
            Ok(Some(block))
        }));
        match attempt {
            Ok(result) => result,
            Err(payload) => {
                self.failed = true;
                std::panic::resume_unwind(payload)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WavStats {
    pub sample_frames: u64,
    pub channels: u16,
    pub sample_rate: u32,
    pub clipped_samples: u64,
    pub data_bytes: u64,
}

pub fn pcm16_wav_data_bytes(
    format: AudioFormat,
    total_samples: u64,
    limits: &AudioLimits,
) -> Result<u64, AudioError> {
    format.validate(limits)?;
    let bytes = total_samples
        .checked_mul(u64::from(format.channels))
        .and_then(|value| value.checked_mul(2))
        .ok_or(AudioError::Overflow)?;
    check_riff_size(format.channels, bytes)?;
    Ok(bytes)
}

/// Calculate PCM payload size without imposing RIFF's 32-bit container limit.
pub fn pcm16_wave_data_bytes(
    format: AudioFormat,
    total_samples: u64,
    limits: &AudioLimits,
) -> Result<u64, AudioError> {
    format.validate(limits)?;
    let bytes = total_samples
        .checked_mul(u64::from(format.channels))
        .and_then(|value| value.checked_mul(2))
        .ok_or(AudioError::Overflow)?;
    // The longer multichannel RF64 header has 104 bytes, including RIFF's first eight.
    bytes.checked_add(104).ok_or(AudioError::Overflow)?;
    Ok(bytes)
}
fn check_riff_size(channels: u16, bytes: u64) -> Result<(), AudioError> {
    // RIFF includes the 44/68-byte PCM16 header except its initial eight-byte chunk tag/size.
    let riff_overhead = if channels <= 2 { 36 } else { 60 };
    if bytes > u64::from(u32::MAX) - riff_overhead {
        return Err(AudioError::Limit(
            "RIFF/WAV 32-bit chunk size exhausted; use exact-length export for RF64".into(),
        ));
    }
    Ok(())
}

fn requires_rf64(
    format: AudioFormat,
    frames: u64,
    limits: &AudioLimits,
) -> Result<bool, AudioError> {
    let bytes = pcm16_wave_data_bytes(format, frames, limits)?;
    Ok(check_riff_size(format.channels, bytes).is_err())
}

pub struct WavSink<W: Write + Seek> {
    writer: hound::WavWriter<BufWriter<W>>,
    format: AudioFormat,
    limits: AudioLimits,
    stats: WavStats,
    quantization: Pcm16Quantization,
}

/// PCM16 float-to-integer mapping. The default preserves historical export bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pcm16Quantization {
    #[default]
    Legacy,
    /// Full signed PCM scaling; every decoded PCM16 code re-encodes exactly.
    ExactCodes,
}

/// Public single-sample mapping used by PCM-in-MP4 exporters.
pub fn quantize_pcm16_sample(sample: f32, mode: Pcm16Quantization) -> i16 {
    quantize_pcm16(sample, mode)
}

fn quantize_pcm16(sample: f32, mode: Pcm16Quantization) -> i16 {
    // Input blocks validate finiteness before reaching either sink.
    if sample <= -1.0 {
        return i16::MIN;
    }
    let scale = match mode {
        Pcm16Quantization::Legacy => f32::from(i16::MAX),
        Pcm16Quantization::ExactCodes => 32768.0,
    };
    (sample.clamp(-1.0, 1.0) * scale)
        .round()
        .clamp(-32768.0, 32767.0) as i16
}

// RF64 is used only when a known payload cannot fit RIFF; short WAV bytes stay unchanged.
struct Rf64Sink<W: Write + Seek> {
    writer: BufWriter<W>,
    format: AudioFormat,
    limits: AudioLimits,
    stats: WavStats,
    header_bytes: u64,
    quantization: Pcm16Quantization,
}

impl<W: Write + Seek> Rf64Sink<W> {
    fn new(writer: W, format: AudioFormat, limits: &AudioLimits) -> Result<Self, AudioError> {
        Self::new_with_quantization(writer, format, limits, Pcm16Quantization::Legacy)
    }

    fn new_with_quantization(
        writer: W,
        format: AudioFormat,
        limits: &AudioLimits,
        quantization: Pcm16Quantization,
    ) -> Result<Self, AudioError> {
        format.validate(limits)?;
        // Reuse hound's established mono/stereo and extensible multichannel fmt chunks.
        let mut ordinary = std::io::Cursor::new(Vec::new());
        hound::WavWriter::new(
            &mut ordinary,
            hound::WavSpec {
                sample_rate: format.sample_rate,
                channels: format.channels,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?
        .finalize()?;
        let ordinary = ordinary.into_inner();
        let mut writer = BufWriter::with_capacity(65_536, writer);
        // EBU Tech 3306 requires ds64 immediately after the RF64/WAVE form header.
        writer.write_all(b"RF64")?;
        writer.write_all(&u32::MAX.to_le_bytes())?;
        writer.write_all(b"WAVEds64")?;
        writer.write_all(&28u32.to_le_bytes())?;
        writer.write_all(&[0u8; 28])?;
        writer.write_all(&ordinary[12..ordinary.len() - 4])?;
        writer.write_all(&u32::MAX.to_le_bytes())?;
        let header_bytes = u64::try_from(ordinary.len()).map_err(|_| AudioError::Overflow)? + 36;
        Ok(Self {
            writer,
            format,
            limits: limits.clone(),
            stats: WavStats {
                sample_frames: 0,
                channels: format.channels,
                sample_rate: format.sample_rate,
                clipped_samples: 0,
                data_bytes: 0,
            },
            header_bytes,
            quantization,
        })
    }

    fn write_block(&mut self, block: &PcmBlock) -> Result<(), AudioError> {
        block.validate(&self.limits)?;
        if block.format != self.format || block.start_sample != self.stats.sample_frames {
            return Err(AudioError::Invalid(
                "WAV blocks must have one format and contiguous sample indices".into(),
            ));
        }
        let bytes = (block.samples.len() as u64)
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(self.stats.data_bytes))
            .ok_or(AudioError::Overflow)?;
        self.header_bytes
            .checked_add(bytes)
            .ok_or(AudioError::Overflow)?;
        let frames = self
            .stats
            .sample_frames
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        for sample in &block.samples {
            if !(-1.0..=1.0).contains(sample) {
                self.stats.clipped_samples = self
                    .stats
                    .clipped_samples
                    .checked_add(1)
                    .ok_or(AudioError::Overflow)?;
            }
            // Match the existing PCM16 clamp and rounding exactly.
            let value = quantize_pcm16(*sample, self.quantization);
            self.writer.write_all(&value.to_le_bytes())?;
        }
        self.stats.data_bytes = bytes;
        self.stats.sample_frames = frames;
        Ok(())
    }

    fn finalize(mut self) -> Result<WavStats, AudioError> {
        let riff = self
            .header_bytes
            .checked_add(self.stats.data_bytes)
            .and_then(|size| size.checked_sub(8))
            .ok_or(AudioError::Overflow)?;
        // Patching happens only after all sample writes; failed seeks/flushes prevent publication.
        self.writer.seek(SeekFrom::Start(20))?;
        self.writer.write_all(&riff.to_le_bytes())?;
        self.writer
            .write_all(&self.stats.data_bytes.to_le_bytes())?;
        self.writer
            .write_all(&self.stats.sample_frames.to_le_bytes())?;
        self.writer.flush()?;
        Ok(self.stats)
    }
}

impl<W: Write + Seek> WavSink<W> {
    pub fn new(writer: W, format: AudioFormat, limits: &AudioLimits) -> Result<Self, AudioError> {
        Self::new_with_quantization(writer, format, limits, Pcm16Quantization::Legacy)
    }
    pub fn new_with_quantization(
        writer: W,
        format: AudioFormat,
        limits: &AudioLimits,
        quantization: Pcm16Quantization,
    ) -> Result<Self, AudioError> {
        format.validate(limits)?;
        let writer = hound::WavWriter::new(
            // Scalar PCM16 writes stay in a fixed buffer rather than issuing two-byte OS writes.
            // Hound finalize explicitly flushes this writer and returns any failure before publication.
            BufWriter::with_capacity(65_536, writer),
            hound::WavSpec {
                sample_rate: format.sample_rate,
                channels: format.channels,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        Ok(Self {
            writer,
            format,
            limits: limits.clone(),
            quantization,
            stats: WavStats {
                sample_frames: 0,
                channels: format.channels,
                sample_rate: format.sample_rate,
                clipped_samples: 0,
                data_bytes: 0,
            },
        })
    }
    pub fn write_block(&mut self, block: &PcmBlock) -> Result<(), AudioError> {
        block.validate(&self.limits)?;
        if block.format != self.format || block.start_sample != self.stats.sample_frames {
            return Err(AudioError::Invalid(
                "WAV blocks must have one format and contiguous sample indices".into(),
            ));
        }
        let bytes = (block.samples.len() as u64)
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(self.stats.data_bytes))
            .ok_or(AudioError::Overflow)?;
        check_riff_size(self.format.channels, bytes)?;
        for sample in &block.samples {
            if !(-1.0..=1.0).contains(sample) {
                self.stats.clipped_samples = self
                    .stats
                    .clipped_samples
                    .checked_add(1)
                    .ok_or(AudioError::Overflow)?;
            }
            // Explicit PCM16 quantization clips here; upstream floating DSP retains headroom.
            let quantized = quantize_pcm16(*sample, self.quantization);
            self.writer.write_sample(quantized)?;
        }
        self.stats.data_bytes = bytes;
        self.stats.sample_frames = self
            .stats
            .sample_frames
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        Ok(())
    }
    pub fn finalize(self) -> Result<WavStats, AudioError> {
        self.writer.finalize()?;
        Ok(self.stats)
    }
}

static TEMP: AtomicU64 = AtomicU64::new(0);
struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn export_wav(
    path: &Path,
    source: &mut dyn AudioSource,
    block_frames: usize,
    cancel: &AtomicBool,
    limits: &AudioLimits,
) -> Result<WavStats, AudioError> {
    export_wav_internal(
        path,
        source,
        block_frames,
        cancel,
        limits,
        None,
        Pcm16Quantization::Legacy,
    )
}

/// Export a known-length PCM stream, selecting RF64 only when RIFF cannot hold it.
pub fn export_wav_exact(
    path: &Path,
    source: &mut dyn AudioSource,
    expected_frames: u64,
    block_frames: usize,
    cancel: &AtomicBool,
    limits: &AudioLimits,
) -> Result<WavStats, AudioError> {
    export_wav_exact_with_quantization(
        path,
        source,
        expected_frames,
        block_frames,
        cancel,
        limits,
        Pcm16Quantization::Legacy,
    )
}

/// Export known-length PCM using an explicit integer mapping, including RF64 when needed.
pub fn export_wav_exact_with_quantization(
    path: &Path,
    source: &mut dyn AudioSource,
    expected_frames: u64,
    block_frames: usize,
    cancel: &AtomicBool,
    limits: &AudioLimits,
    quantization: Pcm16Quantization,
) -> Result<WavStats, AudioError> {
    pcm16_wave_data_bytes(source.format(), expected_frames, limits)?;
    export_wav_internal(
        path,
        source,
        block_frames,
        cancel,
        limits,
        Some(expected_frames),
        quantization,
    )
}

fn export_wav_internal(
    path: &Path,
    source: &mut dyn AudioSource,
    block_frames: usize,
    cancel: &AtomicBool,
    limits: &AudioLimits,
    expected_frames: Option<u64>,
    quantization: Pcm16Quantization,
) -> Result<WavStats, AudioError> {
    if block_frames == 0 || block_frames > limits.max_block_frames {
        return Err(AudioError::Limit("WAV export block size invalid".into()));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(AudioError::Cancelled);
    }
    let name = path
        .file_name()
        .ok_or_else(|| AudioError::Invalid("WAV output filename required".into()))?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(
        ".{name}.audio-{}-{}.partial",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let guard = Temporary(temporary);
    let sync = file.try_clone()?;
    let format = source.format();
    let rf64 = match expected_frames {
        Some(frames) => requires_rf64(format, frames, limits)?,
        None => false,
    };
    enum Output<W: Write + Seek> {
        Riff(WavSink<W>),
        Rf64(Rf64Sink<W>),
    }
    let mut sink = if rf64 {
        Output::Rf64(if quantization == Pcm16Quantization::Legacy {
            Rf64Sink::new(file, format, limits)?
        } else {
            Rf64Sink::new_with_quantization(file, format, limits, quantization)?
        })
    } else {
        Output::Riff(WavSink::new_with_quantization(
            file,
            format,
            limits,
            quantization,
        )?)
    };
    let mut seen = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(AudioError::Cancelled);
        }
        let Some(block) =
            source.read_block_cancellable(block_frames, &mut || cancel.load(Ordering::Acquire))?
        else {
            break;
        };
        if cancel.load(Ordering::Acquire) {
            return Err(AudioError::Cancelled);
        }
        if block.frames() == 0 {
            return Err(AudioError::Invalid(
                "audio source returned a zero-length nonterminal block".into(),
            ));
        }
        seen = seen
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        if expected_frames.is_some_and(|expected| seen > expected) {
            return Err(AudioError::Invalid(
                "WAV source exceeds expected frame count".into(),
            ));
        }
        match &mut sink {
            Output::Riff(sink) => sink.write_block(&block)?,
            Output::Rf64(sink) => sink.write_block(&block)?,
        }
    }
    if expected_frames.is_some_and(|expected| seen != expected) {
        return Err(AudioError::Invalid(
            "WAV source has fewer frames than expected".into(),
        ));
    }
    let stats = match sink {
        Output::Riff(sink) => sink.finalize()?,
        Output::Rf64(sink) => sink.finalize()?,
    };
    sync.sync_all()?;
    if cancel.load(Ordering::Acquire) {
        return Err(AudioError::Cancelled);
    }
    // Hard-link publication refuses an existing/racing destination without truncating it.
    fs::hard_link(&guard.0, path)?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn riff_data_must_end_on_a_complete_pcm_frame() {
        // Construct the chunk directly so malformed payloads reach the decoder unchanged.
        fn fixture(channels: u16, bits: u16, data: &[u8]) -> Vec<u8> {
            let alignment = channels * (bits / 8);
            let mut wav = Vec::from(&b"RIFF\0\0\0\0WAVEfmt "[..]);
            wav.extend_from_slice(&16_u32.to_le_bytes());
            wav.extend_from_slice(&1_u16.to_le_bytes());
            wav.extend_from_slice(&channels.to_le_bytes());
            wav.extend_from_slice(&48_000_u32.to_le_bytes());
            wav.extend_from_slice(&(48_000_u32 * u32::from(alignment)).to_le_bytes());
            wav.extend_from_slice(&alignment.to_le_bytes());
            wav.extend_from_slice(&bits.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
            wav.extend_from_slice(data);
            if !data.len().is_multiple_of(2) {
                wav.push(0); // RIFF padding is outside the data chunk length.
            }
            let size = (wav.len() - 8) as u32;
            wav[4..8].copy_from_slice(&size.to_le_bytes());
            wav
        }
        let limits = AudioLimits::default();
        for (channels, bits, data) in [(1, 16, vec![0, 0, 7]), (2, 16, vec![0, 0, 0, 0, 7, 0])] {
            assert!(WavSource::new(Cursor::new(fixture(channels, bits, &data)), &limits).is_err());
        }
        // An odd-sized 8-bit mono data chunk contains three whole samples.
        let mut source =
            WavSource::new(Cursor::new(fixture(1, 8, &[128, 129, 127])), &limits).unwrap();
        assert_eq!(source.total_samples(), 3);
        assert_eq!(source.read_block(3).unwrap().unwrap().frames(), 3);

        // A byte outside the declared RIFF extent cannot supply the required data padding.
        let mut missing_pad = fixture(1, 8, &[128, 129, 127]);
        let unpadded_riff_size = (missing_pad.len() - 9) as u32;
        missing_pad[4..8].copy_from_slice(&unpadded_riff_size.to_le_bytes());
        assert!(WavSource::new(Cursor::new(missing_pad.clone()), &limits).is_err());
        missing_pad.pop();
        assert!(WavSource::new(Cursor::new(missing_pad), &limits).is_err());
    }

    #[test]
    fn riff_nested_data_header_cannot_escape_its_containing_chunk() {
        let mut wav = Vec::from(&b"RIFF\0\0\0\0WAVEfmt "[..]);
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
        wav.extend_from_slice(&48_000_u32.to_le_bytes());
        wav.extend_from_slice(&96_000_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        // This fake data header is inside a 16-byte fact payload, not a RIFF chunk.
        wav.extend_from_slice(b"fact");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&0_u32.to_le_bytes());
        wav.extend_from_slice(b"data\x04\0\0\0\x11\x22\x33\x44");
        wav.extend_from_slice(b"data\x04\0\0\0\x00\x00\x00\x00");
        let size = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&size.to_le_bytes());
        let mut source = WavSource::new(Cursor::new(wav.clone()), &AudioLimits::default()).unwrap();
        // Decode the genuine top-level data, not the nonzero bytes nested in fact.
        assert_eq!(source.read_block(2).unwrap().unwrap().samples, [0.0, 0.0]);

        // A conventional four-byte fact chunk and genuine top-level data remain supported.
        let mut valid = wav[..36].to_vec();
        valid.extend_from_slice(b"fact\x04\0\0\0\0\0\0\0data\x04\0\0\0\0\0\0\0");
        let size = (valid.len() - 8) as u32;
        valid[4..8].copy_from_slice(&size.to_le_bytes());
        let mut source =
            WavSource::new(Cursor::new(valid.clone()), &AudioLimits::default()).unwrap();
        assert_eq!(source.read_block(2).unwrap().unwrap().samples, [0.0, 0.0]);

        // Hound truncates 5 bytes / 2 channels to 2 bytes per sample; reject the inconsistent header.
        let mut invalid_alignment = valid;
        invalid_alignment[22..24].copy_from_slice(&2_u16.to_le_bytes());
        invalid_alignment[28..32].copy_from_slice(&240_000_u32.to_le_bytes());
        invalid_alignment[32..34].copy_from_slice(&5_u16.to_le_bytes());
        assert!(hound::WavReader::new(Cursor::new(invalid_alignment.clone())).is_err());
        assert!(WavSource::new(Cursor::new(invalid_alignment), &AudioLimits::default()).is_err());

        // Valid odd metadata padding is skipped consistently by both parsers.
        let mut odd = wav[..36].to_vec();
        odd.extend_from_slice(b"JUNK\x01\0\0\0X\0data\x04\0\0\0\0\0\0\0");
        let size = (odd.len() - 8) as u32;
        odd[4..8].copy_from_slice(&size.to_le_bytes());
        let mut reader = Cursor::new(odd.clone());
        assert_eq!(
            riff_data_extent(&mut reader, odd.len() as u64).unwrap(),
            (54, 4)
        );
        let mut source = WavSource::new(Cursor::new(odd), &AudioLimits::default()).unwrap();
        assert_eq!(source.read_block(2).unwrap().unwrap().samples, [0.0, 0.0]);

        let mut duplicate = wav[..36].to_vec();
        duplicate.extend_from_slice(&wav[12..36]);
        duplicate.extend_from_slice(b"data\x04\0\0\0\0\0\0\0");
        let size = (duplicate.len() - 8) as u32;
        duplicate[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(WavSource::new(Cursor::new(duplicate), &AudioLimits::default()).is_err());
    }

    #[test]
    fn riff_declared_container_bounds_are_enforced_independently_of_file_size() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut cursor = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut cursor, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![0.25, -0.25], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        let bytes = cursor.into_inner();
        assert!(WavSource::new(Cursor::new(bytes.clone()), &limits).is_ok());
        // Physical trailing bytes outside a complete RIFF container are not audio data.
        let mut trailing = bytes.clone();
        trailing.extend_from_slice(b"trailing");
        assert!(WavSource::new(Cursor::new(trailing), &limits).is_ok());
        for declared in [4_u32, (bytes.len() as u32) - 9, (bytes.len() as u32) + 8] {
            let mut malformed = bytes.clone();
            malformed[4..8].copy_from_slice(&declared.to_le_bytes());
            assert!(
                WavSource::new(Cursor::new(malformed), &limits).is_err(),
                "declared RIFF size {declared}"
            );
        }
        struct ReadBound {
            inner: Cursor<Vec<u8>>,
            max_read_end: std::sync::Arc<AtomicU64>,
        }
        impl Read for ReadBound {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                let n = self.inner.read(output)?;
                self.max_read_end
                    .fetch_max(self.inner.position(), Ordering::Relaxed);
                Ok(n)
            }
        }
        impl Seek for ReadBound {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(position)
            }
        }
        let max_read_end = std::sync::Arc::new(AtomicU64::new(0));
        let mut outside = bytes;
        outside[4..8].copy_from_slice(&4_u32.to_le_bytes());
        // The probe must not consume physically present bytes outside the RIFF extent.
        assert!(
            WavSource::new(
                ReadBound {
                    inner: Cursor::new(outside),
                    max_read_end: max_read_end.clone()
                },
                &limits
            )
            .is_err()
        );
        assert_eq!(max_read_end.load(Ordering::Relaxed), 12);
    }

    #[test]
    fn riff_chunk_scan_has_a_fixed_header_count_limit() {
        let mut bytes = Vec::from(&b"RIFF\0\0\0\0WAVE"[..]);
        // Empty legal-looking chunks must not force an unbounded header walk.
        for _ in 0..65_536 {
            bytes.extend_from_slice(b"JUNK\0\0\0\0");
        }
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(matches!(
            WavSource::new(Cursor::new(bytes), &AudioLimits::default()),
            Err(AudioError::Limit(_))
        ));
    }

    #[test]
    fn extensible_riff_format_skips_declared_extra_bytes() {
        let mut wav = Vec::from(&b"RIFF\0\0\0\0WAVEfmt "[..]);
        wav.extend_from_slice(&44_u32.to_le_bytes());
        wav.extend_from_slice(&0xfffe_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&48_000_u32.to_le_bytes());
        wav.extend_from_slice(&96_000_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(&26_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(&0_u32.to_le_bytes());
        // WAVE_FORMAT_EXTENSIBLE PCM subformat GUID, followed by an extension tail.
        wav.extend_from_slice(&[1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
        wav.extend_from_slice(b"tail");
        wav.extend_from_slice(b"data\x04\0\0\0\0\0\0\0");
        let size = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&size.to_le_bytes());
        let mut source = WavSource::new(Cursor::new(wav), &AudioLimits::default()).unwrap();
        assert_eq!(source.read_block(2).unwrap().unwrap().samples, [0.0, 0.0]);
    }

    #[test]
    fn explicit_exact_code_quantization_roundtrips_every_pcm16_value() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let samples: Vec<f32> = (i16::MIN..=i16::MAX)
            .map(|value| f32::from(value) / 32768.0)
            .collect();
        // The default retains the previous arithmetic for every PCM16 code.
        for &sample in &samples {
            let legacy = if sample <= -1.0 {
                i16::MIN
            } else {
                (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
            };
            assert_eq!(quantize_pcm16(sample, Pcm16Quantization::Legacy), legacy);
        }
        let mut riff = Cursor::new(Vec::new());
        {
            let mut sink = WavSink::new_with_quantization(
                &mut riff,
                format,
                &limits,
                Pcm16Quantization::ExactCodes,
            )
            .unwrap();
            for (index, chunk) in samples.chunks(16_384).enumerate() {
                sink.write_block(
                    &PcmBlock::new((index * 16_384) as u64, format, chunk.to_vec(), &limits)
                        .unwrap(),
                )
                .unwrap();
            }
            sink.finalize().unwrap();
        }
        let riff_bytes = riff.into_inner();
        // Inspect the PCM payload bytes directly, independent of the WAV decoder.
        let expected_bytes: Vec<u8> = (i16::MIN..=i16::MAX).flat_map(i16::to_le_bytes).collect();
        assert_eq!(
            &riff_bytes[riff_bytes.len() - expected_bytes.len()..],
            expected_bytes
        );
        let decoded: Vec<i16> = hound::WavReader::new(Cursor::new(riff_bytes))
            .unwrap()
            .samples::<i16>()
            .map(Result::unwrap)
            .collect();
        assert_eq!(decoded, (i16::MIN..=i16::MAX).collect::<Vec<_>>());

        // Exercise the same mapping and header through the actual RF64 reader and writer.
        let mut rf64 = Cursor::new(Vec::new());
        {
            let mut sink = Rf64Sink::new_with_quantization(
                &mut rf64,
                format,
                &limits,
                Pcm16Quantization::ExactCodes,
            )
            .unwrap();
            for (index, chunk) in samples.chunks(16_384).enumerate() {
                sink.write_block(
                    &PcmBlock::new((index * 16_384) as u64, format, chunk.to_vec(), &limits)
                        .unwrap(),
                )
                .unwrap();
            }
            sink.finalize().unwrap();
        }
        let mut reader = WavSource::new_with_rf64(Cursor::new(rf64.into_inner()), &limits).unwrap();
        let mut restored = Vec::new();
        while let Some(block) = reader.read_block(16_384).unwrap() {
            restored.extend(block.samples);
        }
        assert_eq!(restored, samples);
        // The compatibility mode retains its historical non-identity mapping.
        assert_eq!(
            quantize_pcm16(20_000.0 / 32768.0, Pcm16Quantization::Legacy),
            19_999
        );
        assert_eq!(
            quantize_pcm16(20_000.0 / 32768.0, Pcm16Quantization::ExactCodes),
            20_000
        );
        for (value, expected) in [
            (-2.0, i16::MIN),
            (-1.0, i16::MIN),
            (0.0, 0),
            (32767.0 / 32768.0, i16::MAX),
            (1.0, i16::MAX),
            (2.0, i16::MAX),
        ] {
            assert_eq!(
                quantize_pcm16(value, Pcm16Quantization::ExactCodes),
                expected
            );
        }
        let mut clipped = Cursor::new(Vec::new());
        let mut sink = WavSink::new_with_quantization(
            &mut clipped,
            format,
            &limits,
            Pcm16Quantization::ExactCodes,
        )
        .unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![-2.0, -1.0, 1.0, 2.0], &limits).unwrap())
            .unwrap();
        assert_eq!(sink.finalize().unwrap().clipped_samples, 2);
    }

    #[test]
    fn failing_sample_seek_poisoned_when_reader_moves_before_error() {
        struct MoveThenFail {
            source: Cursor<Vec<u8>>,
            armed: std::sync::Arc<AtomicBool>,
        }
        impl Read for MoveThenFail {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.source.read(out)
            }
        }
        impl Seek for MoveThenFail {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                if self.armed.swap(false, Ordering::SeqCst) {
                    // A valid failing implementation can alter the physical position first.
                    self.source.seek(SeekFrom::Start(0))?;
                    return Err(std::io::Error::other("injected moving seek failure"));
                }
                self.source.seek(position)
            }
        }
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let samples = PcmBlock::new(0, format, vec![0.125; 8], &limits).unwrap();
        for rf64 in [false, true] {
            let mut bytes = Cursor::new(Vec::new());
            if rf64 {
                let mut sink = Rf64Sink::new(&mut bytes, format, &limits).unwrap();
                sink.write_block(&samples).unwrap();
                sink.finalize().unwrap();
            } else {
                let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
                sink.write_block(&samples).unwrap();
                sink.finalize().unwrap();
            }
            let armed = std::sync::Arc::new(AtomicBool::new(false));
            let reader = MoveThenFail {
                source: Cursor::new(bytes.into_inner()),
                armed: armed.clone(),
            };
            let mut source = if rf64 {
                WavSource::new_with_rf64(reader, &limits).unwrap()
            } else {
                WavSource::new(reader, &limits).unwrap()
            };
            armed.store(true, Ordering::SeqCst);
            assert!(source.seek_sample(3).is_err());
            assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
            assert!(matches!(source.seek_sample(0), Err(AudioError::Invalid(_))));
        }
    }

    #[test]
    fn wav_pull_unwinds_make_partial_decoder_state_terminal() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        struct PanicAfterRead {
            source: Cursor<Vec<u8>>,
            armed: Arc<AtomicBool>,
            calls: Arc<AtomicUsize>,
            consumed: usize,
            panic_on_seek: bool,
        }
        impl Read for PanicAfterRead {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if self.armed.load(Ordering::SeqCst) && self.consumed >= 4096 {
                    panic!("injected reader panic after partial PCM");
                }
                let count = self.source.read(out)?;
                if self.armed.load(Ordering::SeqCst) {
                    self.consumed += count;
                }
                Ok(count)
            }
        }
        impl Seek for PanicAfterRead {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                let result = self.source.seek(position)?;
                assert!(
                    !(self.panic_on_seek && self.armed.load(Ordering::SeqCst)),
                    "injected moved seek panic"
                );
                Ok(result)
            }
        }
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let samples = PcmBlock::new(
            0,
            format,
            (0..12_000)
                .map(|i| ((i % 101) as f32 - 50.0) / 64.0)
                .collect(),
            &limits,
        )
        .unwrap();
        for rf64 in [false, true] {
            let mut bytes = Cursor::new(Vec::new());
            if rf64 {
                let mut sink = Rf64Sink::new(&mut bytes, format, &limits).unwrap();
                sink.write_block(&samples).unwrap();
                sink.finalize().unwrap();
            } else {
                let mut sink = WavSink::new(&mut bytes, format, &limits).unwrap();
                sink.write_block(&samples).unwrap();
                sink.finalize().unwrap();
            }
            for reader_panic in [false, true] {
                let armed = Arc::new(AtomicBool::new(false));
                let calls = Arc::new(AtomicUsize::new(0));
                let reader = PanicAfterRead {
                    source: Cursor::new(bytes.get_ref().clone()),
                    armed: armed.clone(),
                    calls: calls.clone(),
                    consumed: 0,
                    panic_on_seek: false,
                };
                let mut source = if rf64 {
                    WavSource::new_with_rf64(reader, &limits).unwrap()
                } else {
                    WavSource::new(reader, &limits).unwrap()
                };
                armed.store(reader_panic, Ordering::SeqCst);
                let before = calls.load(Ordering::SeqCst);
                let mut polls = 0;
                let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = source.read_block_cancellable(5000, &mut || {
                        polls += 1;
                        // RIFF has consumed 1024 scalars; RF64 has consumed its first chunk.
                        assert!(
                            reader_panic || polls != 3,
                            "injected cancellation callback panic"
                        );
                        false
                    });
                }));
                assert!(failure.is_err());
                assert!(calls.load(Ordering::SeqCst) > before);
                let after = calls.load(Ordering::SeqCst);
                // Neither pull nor seek may reuse the advanced cursor after caught unwind.
                assert!(matches!(
                    source.read_block_cancellable(1, &mut || panic!("must not poll")),
                    Err(AudioError::Invalid(_))
                ));
                assert!(matches!(source.seek_sample(0), Err(AudioError::Invalid(_))));
                assert_eq!(calls.load(Ordering::SeqCst), after);
            }
            let armed = Arc::new(AtomicBool::new(false));
            let reader = PanicAfterRead {
                source: Cursor::new(bytes.get_ref().clone()),
                armed: armed.clone(),
                calls: Arc::new(AtomicUsize::new(0)),
                consumed: 0,
                panic_on_seek: true,
            };
            let mut source = if rf64 {
                WavSource::new_with_rf64(reader, &limits).unwrap()
            } else {
                WavSource::new(reader, &limits).unwrap()
            };
            armed.store(true, Ordering::SeqCst);
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = source.seek_sample(3);
            }));
            assert!(failure.is_err());
            assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
            assert!(matches!(source.seek_sample(0), Err(AudioError::Invalid(_))));
        }
    }

    #[test]
    fn riff_cancel_and_partial_sample_io_restore_the_exact_block_start() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let input: Vec<f32> = (0..10_000)
            .map(|n| ((n % 101) as f32 - 50.0) / 64.0)
            .collect();
        let mut file = Cursor::new(Vec::new());
        {
            let mut sink = WavSink::new(&mut file, format, &limits).unwrap();
            sink.write_block(&PcmBlock::new(0, format, input, &limits).unwrap())
                .unwrap();
            sink.finalize().unwrap();
        }
        let data = file.into_inner();
        struct PartialOnce {
            source: Cursor<Vec<u8>>,
            stage: u8,
        }
        impl Read for PartialOnce {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                // Fail after one byte of a 16-bit sample, exercising Hound's counter/cursor mismatch.
                if self.source.position() >= 44 + 2048 && self.stage == 0 {
                    self.stage = 1;
                    let count = out.len().min(1);
                    return self.source.read(&mut out[..count]);
                }
                if self.stage == 1 {
                    self.stage = 2;
                    return Err(std::io::Error::other("injected partial sample"));
                }
                self.source.read(out)
            }
        }
        impl Seek for PartialOnce {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.source.seek(position)
            }
        }
        let mut expected = WavSource::new(Cursor::new(data.clone()), &limits).unwrap();
        let mut cancelled_source = WavSource::new(Cursor::new(data.clone()), &limits).unwrap();
        cancelled_source.seek_sample(5).unwrap();
        let mut polls = 0;
        // The third poll occurs after 1024 scalar samples, inside the requested block.
        assert!(matches!(
            cancelled_source.read_block_cancellable(2_000, &mut || {
                polls += 1;
                polls == 3
            }),
            Err(AudioError::Cancelled)
        ));
        let mut cancellation_reference =
            WavSource::new(Cursor::new(data.clone()), &limits).unwrap();
        cancellation_reference.seek_sample(5).unwrap();
        assert_eq!(
            cancelled_source.read_block(2_000).unwrap(),
            cancellation_reference.read_block(2_000).unwrap()
        );
        let mut actual = WavSource::new(
            PartialOnce {
                source: Cursor::new(data),
                stage: 0,
            },
            &limits,
        )
        .unwrap();
        expected.seek_sample(5).unwrap();
        actual.seek_sample(5).unwrap();
        let mut polls = 0;
        assert!(matches!(
            actual.read_block_cancellable(500, &mut || {
                polls += 1;
                polls == 3
            }),
            Err(AudioError::Cancelled)
        ));
        assert!(actual.read_block(2_000).is_err());
        let reference = expected.read_block(2_000).unwrap().unwrap();
        let retry = actual.read_block(2_000).unwrap().unwrap();
        assert_eq!(retry.start_sample, 5);
        assert_eq!(retry.samples, reference.samples);
    }

    #[test]
    fn rf64_chunked_multichannel_reads_match_riff_across_boundaries() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 3,
        };
        let values: Vec<f32> = (0..15_003)
            .map(|i| ((i % 201) as f32 - 100.0) / 100.0)
            .collect();
        let block = PcmBlock::new(0, format, values, &limits).unwrap();
        let mut riff = Cursor::new(Vec::new());
        let mut rf64 = Cursor::new(Vec::new());
        {
            let mut sink = WavSink::new(&mut riff, format, &limits).unwrap();
            sink.write_block(&block).unwrap();
            sink.finalize().unwrap();
            let mut sink = Rf64Sink::new(&mut rf64, format, &limits).unwrap();
            sink.write_block(&block).unwrap();
            sink.finalize().unwrap();
        }
        let rf64_bytes = rf64.into_inner();
        let mut a = WavSource::new(Cursor::new(riff.into_inner()), &limits).unwrap();
        let mut b = WavSource::new_with_rf64(Cursor::new(rf64_bytes.clone()), &limits).unwrap();
        let mut polls = 0;
        // Cancellation after the last chunk is observed before the block is committed.
        assert!(matches!(
            b.read_block_cancellable(17, &mut || {
                polls += 1;
                polls == 3
            }),
            Err(AudioError::Cancelled)
        ));
        polls = 0;
        // Cancel after one full PCM chunk, then confirm that retry starts at sample zero.
        assert!(matches!(
            b.read_block_cancellable(5001, &mut || {
                polls += 1;
                polls == 3
            }),
            Err(AudioError::Cancelled)
        ));
        // 5001 three-channel frames cross multiple 8192-byte chunk boundaries.
        assert_eq!(
            a.read_block(5001).unwrap().unwrap().samples,
            b.read_block(5001).unwrap().unwrap().samples
        );
        assert!(b.read_block(1).unwrap().is_none());
        a.seek_sample(4095).unwrap();
        b.seek_sample(4095).unwrap();
        assert_eq!(
            a.read_block(17).unwrap().unwrap().samples,
            b.read_block(17).unwrap().unwrap().samples
        );
        struct FailRollback(Cursor<Vec<u8>>);
        impl Read for FailRollback {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(output)
            }
        }
        impl Seek for FailRollback {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                if self.0.position() >= 104 + 8192 && position == SeekFrom::Start(104) {
                    return Err(std::io::Error::other("injected rollback failure"));
                }
                self.0.seek(position)
            }
        }
        let mut poisoned =
            WavSource::new_with_rf64(FailRollback(Cursor::new(rf64_bytes.clone())), &limits)
                .unwrap();
        let mut polls = 0;
        // Failed rollback must never allow a later block from the advanced cursor.
        assert!(
            poisoned
                .read_block_cancellable(5001, &mut || {
                    polls += 1;
                    polls == 3
                })
                .is_err()
        );
        assert!(matches!(
            poisoned.read_block(1),
            Err(AudioError::Invalid(_))
        ));
        assert!(matches!(
            poisoned.seek_sample(0),
            Err(AudioError::Invalid(_))
        ));
        // An injected read error after a complete chunk must leave the next attempt aligned.
        struct FailOnce {
            data: Cursor<Vec<u8>>,
            failed: bool,
        }
        impl Read for FailOnce {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                if !self.failed && self.data.position() >= 104 + 8192 {
                    self.failed = true;
                    return Err(std::io::Error::other("injected read failure"));
                }
                self.data.read(output)
            }
        }
        impl Seek for FailOnce {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.data.seek(position)
            }
        }
        let mut retry = WavSource::new_with_rf64(
            FailOnce {
                data: Cursor::new(rf64_bytes),
                failed: false,
            },
            &limits,
        )
        .unwrap();
        assert!(retry.read_block(5001).is_err());
        a.seek_sample(0).unwrap();
        assert_eq!(
            retry.read_block(5001).unwrap().unwrap().samples,
            a.read_block(5001).unwrap().unwrap().samples
        );
    }

    #[test]
    fn rf64_headers_store_64_bit_sizes_and_preserve_pcm16_conversion() {
        let limits = AudioLimits::default();
        for channels in [1u16, 2, 3] {
            let format = AudioFormat {
                sample_rate: 48_000,
                channels,
            };
            let mut cursor = Cursor::new(Vec::new());
            let mut sink = Rf64Sink::new(&mut cursor, format, &limits).unwrap();
            let mut values = vec![0.0; usize::from(channels) * 2];
            values[0] = -1.0;
            values[1] = 0.5;
            sink.write_block(&PcmBlock::new(0, format, values, &limits).unwrap())
                .unwrap();
            let stats = sink.finalize().unwrap();
            let bytes = cursor.into_inner();
            assert_eq!(&bytes[..4], b"RF64");
            assert_eq!(&bytes[4..8], &u32::MAX.to_le_bytes());
            assert_eq!(&bytes[8..16], b"WAVEds64");
            assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 28);
            assert_eq!(
                u64::from_le_bytes(bytes[20..28].try_into().unwrap()),
                bytes.len() as u64 - 8
            );
            assert_eq!(
                u64::from_le_bytes(bytes[28..36].try_into().unwrap()),
                stats.data_bytes
            );
            assert_eq!(u64::from_le_bytes(bytes[36..44].try_into().unwrap()), 2);
            assert_eq!(u32::from_le_bytes(bytes[44..48].try_into().unwrap()), 0);
            let offset = if channels <= 2 { 80 } else { 104 };
            assert_eq!(&bytes[offset - 8..offset - 4], b"data");
            assert_eq!(&bytes[offset - 4..offset], &u32::MAX.to_le_bytes());
            assert_eq!(&bytes[offset..offset + 4], &[0x00, 0x80, 0x00, 0x40]);
            assert_eq!(bytes.len() as u64, offset as u64 + stats.data_bytes);
            // Read our own RF64 output through the public bounded source path.
            assert!(WavSource::new(Cursor::new(bytes.clone()), &limits).is_err());
            let mut source = WavSource::new_with_rf64(Cursor::new(bytes.clone()), &limits).unwrap();
            assert_eq!(source.total_samples(), 2);
            let block = source.read_block(2).unwrap().unwrap();
            assert_eq!(block.samples[0], -1.0);
            assert_eq!(block.samples[1], 0.5);
            source.seek_sample(1).unwrap();
            assert_eq!(source.read_block(1).unwrap().unwrap().start_sample, 1);
            for index in [4, 16, 20, 28, 36, 44, offset - 4] {
                let mut damaged = bytes.clone();
                damaged[index] ^= 1;
                assert!(
                    WavSource::new_with_rf64(Cursor::new(damaged), &limits).is_err(),
                    "damaged byte {index}"
                );
            }
            for start in [20, 28, 36] {
                let mut overflow = bytes.clone();
                overflow[start..start + 8].copy_from_slice(&u64::MAX.to_le_bytes());
                assert!(WavSource::new_with_rf64(Cursor::new(overflow), &limits).is_err());
            }
            assert!(
                WavSource::new_with_rf64(Cursor::new(bytes[..bytes.len() - 1].to_vec()), &limits)
                    .is_err()
            );
            let mut duplicate = bytes.clone();
            duplicate[48..52].copy_from_slice(b"ds64");
            assert!(WavSource::new_with_rf64(Cursor::new(duplicate), &limits).is_err());
        }
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let boundary = (u64::from(u32::MAX) - 36) / 4;
        assert!(!requires_rf64(format, boundary, &limits).unwrap());
        assert!(requires_rf64(format, boundary + 1, &limits).unwrap());
        assert!(pcm16_wave_data_bytes(format, u64::MAX, &limits).is_err());
    }

    #[test]
    fn rf64_sparse_extent_carries_real_64_bit_lengths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "rf64-sparse-{}-{}",
                std::process::id(),
                TEMP.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&root).unwrap();
        let path = root.join("large.wav");
        let mut file = fs::File::create(&path).unwrap();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut sink = Rf64Sink::new(&mut file, format, &AudioLimits::default()).unwrap();
        // A sparse extent exercises >4 GiB header arithmetic without allocating a 4 GiB buffer.
        let data_bytes = 1u64 << 32;
        sink.writer.flush().unwrap();
        sink.writer
            .get_mut()
            .set_len(sink.header_bytes + data_bytes - 4)
            .unwrap();
        // Write the last frame through the RF64 sink across the 4 GiB boundary.
        sink.writer
            .get_mut()
            .seek(SeekFrom::Start(sink.header_bytes))
            .unwrap();
        sink.writer
            .get_mut()
            .write_all(&[0x00, 0x40, 0x00, 0xc0])
            .unwrap();
        sink.writer
            .seek(SeekFrom::Start(sink.header_bytes + data_bytes - 4))
            .unwrap();
        sink.stats.data_bytes = data_bytes - 4;
        sink.stats.sample_frames = (data_bytes - 4) / 4;
        sink.write_block(
            &PcmBlock::new(
                sink.stats.sample_frames,
                format,
                vec![0.25, -0.25],
                &AudioLimits::default(),
            )
            .unwrap(),
        )
        .unwrap();
        sink.finalize().unwrap();
        file.sync_all().unwrap();
        let mut header = [0u8; 80];
        let mut file = fs::File::open(&path).unwrap();
        file.read_exact(&mut header).unwrap();
        assert_eq!(file.metadata().unwrap().len(), data_bytes + 80);
        assert_eq!(
            u64::from_le_bytes(header[20..28].try_into().unwrap()),
            data_bytes + 72
        );
        assert_eq!(
            u64::from_le_bytes(header[28..36].try_into().unwrap()),
            data_bytes
        );
        assert_eq!(
            u64::from_le_bytes(header[36..44].try_into().unwrap()),
            data_bytes / 4
        );
        // Default input policy rejects this extent; explicit caller budget permits bounded seeks.
        assert!(
            WavSource::new_with_rf64(fs::File::open(&path).unwrap(), &AudioLimits::default())
                .is_err()
        );
        let large_limits = AudioLimits {
            max_input_bytes: data_bytes + 80,
            ..AudioLimits::default()
        };
        let mut source =
            WavSource::new_with_rf64(fs::File::open(&path).unwrap(), &large_limits).unwrap();
        assert_eq!(source.total_samples(), data_bytes / 4);
        assert_eq!(source.read_block(1).unwrap().unwrap().samples, [0.5, -0.5]);
        source.seek_sample(data_bytes / 4 - 1).unwrap();
        assert_eq!(
            source.read_block(1).unwrap().unwrap().samples,
            [0.25, -0.25]
        );
        assert!(source.read_block(1).unwrap().is_none());
        #[cfg(target_os = "macos")]
        if std::env::var_os("RVE_VERIFY_RF64_AFINFO").is_some() {
            // Optional independent native format inspection; the sparse body is not decoded.
            let output = std::process::Command::new("/usr/bin/afinfo")
                .arg(&path)
                .output()
                .unwrap();
            eprintln!("{}", String::from_utf8_lossy(&output.stdout));
            eprintln!("{}", String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success(), "native RF64 inspection failed");
        }
        if std::env::var_os("RVE_KEEP_RF64_SAMPLE").is_some() {
            eprintln!("RF64_SPARSE_SAMPLE={}", path.display());
        } else {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn exact_export_preserves_short_riff_and_rejects_mismatched_source_lengths() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "wav-exact-{}-{}",
                std::process::id(),
                TEMP.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&root).unwrap();
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut input = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut input, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![0.0, 0.5, -1.0, 1.0], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        let input = input.into_inner();
        // RF64 opt-in must retain the existing RIFF decoder path as well.
        let mut opt_in_riff =
            WavSource::new_with_rf64(Cursor::new(input.clone()), &limits).unwrap();
        assert_eq!(
            opt_in_riff.read_block(2).unwrap().unwrap().samples,
            [0.0, 0.5, -1.0, 32767.0 / 32768.0]
        );
        let mut source = WavSource::new(Cursor::new(input.clone()), &limits).unwrap();
        let path = root.join("exact.wav");
        let stats =
            export_wav_exact(&path, &mut source, 2, 64, &AtomicBool::new(false), &limits).unwrap();
        assert_eq!(stats.sample_frames, 2);
        let mut source = WavSource::new(Cursor::new(input.clone()), &limits).unwrap();
        let legacy = root.join("legacy.wav");
        export_wav(&legacy, &mut source, 64, &AtomicBool::new(false), &limits).unwrap();
        let encoded = fs::read(&path).unwrap();
        assert_eq!(encoded, fs::read(&legacy).unwrap());
        let mut source = WavSource::new(Cursor::new(input.clone()), &limits).unwrap();
        assert!(
            export_wav_exact(&path, &mut source, 2, 64, &AtomicBool::new(false), &limits).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), encoded);
        let mut source = WavSource::new(Cursor::new(input.clone()), &limits).unwrap();
        let cancelled = root.join("cancelled.wav");
        assert!(matches!(
            export_wav_exact(
                &cancelled,
                &mut source,
                2,
                64,
                &AtomicBool::new(true),
                &limits
            ),
            Err(AudioError::Cancelled)
        ));
        assert!(!cancelled.exists());
        for expected in [1, 3, u64::from(u32::MAX)] {
            let mut source = WavSource::new(Cursor::new(input.clone()), &limits).unwrap();
            let rejected = root.join(format!("rejected-{expected}.wav"));
            assert!(
                export_wav_exact(
                    &rejected,
                    &mut source,
                    expected,
                    64,
                    &AtomicBool::new(false),
                    &limits
                )
                .is_err()
            );
            assert!(!rejected.exists());
        }
        struct Interrupted<'a> {
            cancel: &'a AtomicBool,
            format: AudioFormat,
        }
        impl AudioSource for Interrupted<'_> {
            fn format(&self) -> AudioFormat {
                self.format
            }
            fn read_block(&mut self, _: usize) -> Result<Option<PcmBlock>, AudioError> {
                self.cancel.store(true, Ordering::Release);
                Ok(Some(PcmBlock::new(
                    0,
                    self.format,
                    vec![0.0, 0.0],
                    &AudioLimits::default(),
                )?))
            }
        }
        let cancel = AtomicBool::new(false);
        let interrupted = root.join("interrupted-rf64.wav");
        assert!(matches!(
            export_wav_exact(
                &interrupted,
                &mut Interrupted {
                    cancel: &cancel,
                    format
                },
                u64::from(u32::MAX),
                64,
                &cancel,
                &limits
            ),
            Err(AudioError::Cancelled)
        ));
        assert!(!interrupted.exists());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn file_style_sink_batches_scalar_writes_and_propagates_final_flush_failure() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct Observed {
            inner: Cursor<Vec<u8>>,
            writes: Arc<AtomicUsize>,
            fail_flush: bool,
        }
        impl Write for Observed {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.writes.fetch_add(1, Ordering::SeqCst);
                self.inner.write(bytes)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.fail_flush {
                    Err(std::io::Error::other("injected final flush failure"))
                } else {
                    Ok(())
                }
            }
        }
        impl Seek for Observed {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.inner.seek(position)
            }
        }
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let limits = AudioLimits::default();
        let block = PcmBlock::new(0, format, vec![0.25; 32000], &limits).unwrap();
        let writes = Arc::new(AtomicUsize::new(0));
        let mut sink = WavSink::new(
            Observed {
                inner: Cursor::new(Vec::new()),
                writes: writes.clone(),
                fail_flush: false,
            },
            format,
            &limits,
        )
        .unwrap();
        sink.write_block(&block).unwrap();
        let stats = sink.finalize().unwrap();
        assert_eq!(stats.sample_frames, 16000);
        assert!(
            writes.load(Ordering::SeqCst) < 16,
            "32000 scalars should issue only bounded bulk/header writes"
        );
        let mut sink = WavSink::new(
            Observed {
                inner: Cursor::new(Vec::new()),
                writes,
                fail_flush: true,
            },
            format,
            &limits,
        )
        .unwrap();
        sink.write_block(&block).unwrap();
        assert!(
            sink.finalize().is_err(),
            "flush errors must prevent a successful finalization"
        );
        let mut rf64 = Rf64Sink::new(
            Observed {
                inner: Cursor::new(Vec::new()),
                writes: Arc::new(AtomicUsize::new(0)),
                fail_flush: true,
            },
            format,
            &limits,
        )
        .unwrap();
        rf64.write_block(&block).unwrap();
        assert!(
            rf64.finalize().is_err(),
            "RF64 flush failures must be returned"
        );
    }
    #[test]
    fn streaming_pcm16_roundtrip_and_truncation_are_checked() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut cursor = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut cursor, format, &limits).unwrap();
        sink.write_block(
            &PcmBlock::new(0, format, vec![0.0, 0.5, -1.0, 1.0, 2.0, -2.0], &limits).unwrap(),
        )
        .unwrap();
        let stats = sink.finalize().unwrap();
        assert_eq!(stats.sample_frames, 3);
        assert_eq!(stats.clipped_samples, 2);
        let bytes = cursor.into_inner();
        let mut source = WavSource::new(Cursor::new(bytes.clone()), &limits).unwrap();
        assert_eq!(source.total_samples(), 3);
        assert_eq!(source.read_block(2).unwrap().unwrap().frames(), 2);
        assert_eq!(source.read_block(2).unwrap().unwrap().frames(), 1);
        assert!(source.read_block(2).unwrap().is_none());
        assert!(WavSource::new(Cursor::new(bytes[..bytes.len() - 2].to_vec()), &limits).is_err());
        assert!(WavSource::new(Cursor::new(b"not WAV".to_vec()), &limits).is_err());
    }
    #[test]
    fn riff_real_size_limit_is_checked_before_writing_samples() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        assert_eq!(
            pcm16_wav_data_bytes(format, 48_000, &Default::default()).unwrap(),
            192_000
        );
        assert!(pcm16_wav_data_bytes(format, u64::MAX, &Default::default()).is_err());
        let mut cursor = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut cursor, format, &Default::default()).unwrap();
        sink.stats.data_bytes = u64::from(u32::MAX) - 36 - 1;
        let block = PcmBlock::new(0, format, vec![0.0, 0.0], &Default::default()).unwrap();
        assert!(matches!(
            sink.write_block(&block),
            Err(AudioError::Limit(_))
        ));
        sink.stats.data_bytes = 0;
        sink.finalize().unwrap();
        assert_eq!(cursor.get_ref().len(), 44);
        let mut cursor = Cursor::new(Vec::new());
        WavSink::new(
            &mut cursor,
            AudioFormat {
                channels: 3,
                ..format
            },
            &Default::default(),
        )
        .unwrap()
        .finalize()
        .unwrap();
        assert_eq!(cursor.get_ref().len(), 68);
    }
    #[test]
    fn cancelled_export_removes_partial_and_preserves_existing_output() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "audio-cancel-{}-{}",
                std::process::id(),
                TEMP.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&root).unwrap();
        struct CancelSource<'a> {
            cancel: &'a AtomicBool,
            next: u64,
        }
        impl AudioSource for CancelSource<'_> {
            fn format(&self) -> AudioFormat {
                AudioFormat {
                    sample_rate: 48_000,
                    channels: 1,
                }
            }
            fn read_block(&mut self, _: usize) -> Result<Option<PcmBlock>, AudioError> {
                if self.next == 12 {
                    self.cancel.store(true, Ordering::Release);
                }
                let block =
                    PcmBlock::new(self.next, self.format(), vec![0.0; 4], &Default::default())?;
                self.next += 4;
                Ok(Some(block))
            }
        }
        let cancel = AtomicBool::new(false);
        assert!(matches!(
            export_wav(
                &root.join("out.wav"),
                &mut CancelSource {
                    cancel: &cancel,
                    next: 0
                },
                4,
                &cancel,
                &Default::default()
            ),
            Err(AudioError::Cancelled)
        ));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::write(root.join("out.wav"), b"existing").unwrap();
        let mut source = WavSource::new(
            Cursor::new({
                let mut c = Cursor::new(Vec::new());
                WavSink::new(
                    &mut c,
                    AudioFormat {
                        sample_rate: 48_000,
                        channels: 1,
                    },
                    &Default::default(),
                )
                .unwrap()
                .finalize()
                .unwrap();
                c.into_inner()
            }),
            &Default::default(),
        )
        .unwrap();
        assert!(
            export_wav(
                &root.join("out.wav"),
                &mut source,
                4,
                &AtomicBool::new(false),
                &Default::default()
            )
            .is_err()
        );
        assert_eq!(fs::read(root.join("out.wav")).unwrap(), b"existing");
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod seek_tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn sample_seeks_are_channel_aware_and_padded_layouts_reject_explicitly() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut cursor = Cursor::new(Vec::new());
        let mut sink = WavSink::new(&mut cursor, format, &limits).unwrap();
        sink.write_block(
            &PcmBlock::new(0, format, vec![0.0, 0.5, -1.0, 1.0, 0.25, -0.25], &limits).unwrap(),
        )
        .unwrap();
        sink.finalize().unwrap();
        let mut source = WavSource::new(Cursor::new(cursor.into_inner()), &limits).unwrap();
        source.seek_sample(1).unwrap();
        let block = source.read_block(1).unwrap().unwrap();
        assert_eq!(block.start_sample, 1);
        assert_eq!(block.samples[0], -1.0);
        source.seek_sample(0).unwrap();
        assert_eq!(source.read_block(1).unwrap().unwrap().samples[0], 0.0);
        source.seek_sample(3).unwrap();
        assert!(source.read_block(1).unwrap().is_none());
        assert!(source.seek_sample(4).is_err());
        // Hound accepts 24 valid bits in four-byte PCM storage, but its seek uses three bytes.
        let mut padded = Vec::new();
        padded.extend_from_slice(b"RIFF");
        padded.extend(44u32.to_le_bytes());
        padded.extend_from_slice(b"WAVEfmt ");
        padded.extend(16u32.to_le_bytes());
        padded.extend(1u16.to_le_bytes());
        padded.extend(1u16.to_le_bytes());
        padded.extend(48_000u32.to_le_bytes());
        padded.extend(192_000u32.to_le_bytes());
        padded.extend(4u16.to_le_bytes());
        padded.extend(24u16.to_le_bytes());
        padded.extend_from_slice(b"data");
        padded.extend(8u32.to_le_bytes());
        padded.extend([0u8; 8]);
        let mut source = WavSource::new(Cursor::new(padded.clone()), &limits).unwrap();
        assert_eq!(source.total_samples(), 2);
        assert!(source.seek_sample(1).is_err());
        assert_eq!(source.read_block(2).unwrap().unwrap().frames(), 2);
        let mut source = WavSource::new(Cursor::new(padded), &limits).unwrap();
        let mut polls = 0;
        // A cancellation before reading is harmless even when padding prevents seeking.
        assert!(matches!(
            source.read_block_cancellable(1, &mut || {
                polls += 1;
                polls == 2
            }),
            Err(AudioError::Cancelled)
        ));
        let mut polls = 0;
        // After consuming a padded sample, reject retries rather than return shifted audio.
        assert!(matches!(
            source.read_block_cancellable(1, &mut || {
                polls += 1;
                polls == 3
            }),
            Err(AudioError::Cancelled)
        ));
        assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
    }
}
