//! Optional conservative Symphonia 0.6 decoder; compressed-codec corpus coverage is separate.
use crate::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock, WavSource};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};
use symphonia::core::{
    codecs::audio::{
        AudioDecoder, AudioDecoderOptions,
        well_known::{CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_VORBIS},
    },
    common::Limit,
    formats::{FormatOptions, FormatReader, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
};

pub struct SymphoniaSource {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    format: AudioFormat,
    pending: Vec<f32>,
    offset: usize,
    next: u64,
    expected_frames: Option<u64>,
    failed: bool,
    limits: AudioLimits,
}

// Preserve a caller-owned seekable snapshot and its measured length for the demuxer.
struct MeasuredReader<R> {
    inner: Mutex<R>,
    bytes: u64,
}
impl<R: Read> Read for MeasuredReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.inner
            .get_mut()
            .map_err(|_| std::io::Error::other("audio reader lock poisoned"))?
            .read(buffer)
    }
}
impl<R: Seek> Seek for MeasuredReader<R> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.inner
            .get_mut()
            .map_err(|_| std::io::Error::other("audio reader lock poisoned"))?
            .seek(position)
    }
}
impl<R: Read + Seek + Send> MediaSource for MeasuredReader<R> {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.bytes)
    }
}

impl SymphoniaSource {
    pub fn open(path: &Path, limits: &AudioLimits) -> Result<Self, AudioError> {
        Self::open_reader(File::open(path)?, limits)
    }

    /// Open an independent seekable reader of caller-owned, stable input bytes.
    pub fn open_reader<R: Read + Seek + Send + 'static>(
        mut file: R,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        let input_bytes = file.seek(SeekFrom::End(0))?;
        if input_bytes > limits.max_input_bytes {
            return Err(AudioError::Limit(
                "decoder input byte budget exceeded".into(),
            ));
        }
        // Measure independently of the caller's position, then inspect from byte zero.
        file.seek(SeekFrom::Start(0))?;
        // The verified PCM WAV path uses strict header framing and its exact declared sample count.
        // Probe the same open file before Symphonia buffers it; cloned file handles share offsets.
        let mut signature = [0; 12];
        let wav_info = if input_bytes >= signature.len() as u64 {
            file.read_exact(&mut signature)?;
            file.seek(SeekFrom::Start(0))?;
            if &signature[..4] == b"RIFF" && &signature[8..] == b"WAVE" {
                let source = WavSource::new(&mut file, limits)?;
                Some((source.format(), source.total_samples()))
            } else {
                None
            }
        } else {
            None
        };
        file.seek(SeekFrom::Start(0))?;
        let stream = MediaSourceStream::new(
            Box::new(MeasuredReader {
                inner: Mutex::new(file),
                bytes: input_bytes,
            }),
            Default::default(),
        );
        let metadata = MetadataOptions::default()
            .limit_tag_bytes(Limit::Maximum(16_384))
            .limit_visual_bytes(Limit::Maximum(0));
        let reader = symphonia::default::get_probe()
            .probe(&Hint::new(), stream, FormatOptions::default(), metadata)
            .map_err(decode_error)?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| AudioError::Decode("no default audio track".into()))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|params| params.audio())
            .ok_or_else(|| AudioError::Decode("missing audio codec parameters".into()))?;
        let format = AudioFormat {
            sample_rate: params.sample_rate.ok_or_else(|| {
                AudioError::Decode("sample rate must be declared before decoding".into())
            })?,
            channels: u16::try_from(
                params
                    .channels
                    .as_ref()
                    .ok_or_else(|| {
                        AudioError::Decode("channels must be declared before decoding".into())
                    })?
                    .count(),
            )
            .map_err(|_| AudioError::Overflow)?,
        };
        format.validate(limits)?;
        if wav_info.is_some_and(|(expected, _)| expected != format) {
            return Err(AudioError::Invalid(
                "WAV decoders disagree on declared sample format".into(),
            ));
        }
        // FLAC demuxing exposes its 34-byte STREAMINFO as extra data but omits the packet bound.
        // Its decoder allocates using the big-endian maximum block size at bytes 2..4 of that data.
        let flac_bound = (params.codec == CODEC_ID_FLAC)
            .then_some(params.extra_data.as_deref())
            .flatten()
            .filter(|data| data.len() == 34)
            .map(|data| u64::from(u16::from_be_bytes([data[2], data[3]])));
        // For FLAC the actual decoder allocation follows STREAMINFO even if another bound exists.
        let packet_bound = if params.codec == CODEC_ID_FLAC {
            flac_bound
        } else if params.codec == CODEC_ID_MP3 {
            // Symphonia 0.6.1's MPEG audio decoder allocates a fixed 1152-frame buffer.
            Some(1152)
        } else if params.codec == CODEC_ID_VORBIS {
            // Ogg supplies the identification packet first; its long-block exponent sizes the buffer.
            params.extra_data.as_deref().and_then(|data| {
                let header = data.get(..30)?;
                let small = header[28] & 15;
                let large = header[28] >> 4;
                let rate = u32::from_le_bytes(header[12..16].try_into().ok()?);
                (header.starts_with(b"\x01vorbis")
                    && header[7..11] == [0; 4]
                    && u16::from(header[11]) == format.channels
                    && rate == format.sample_rate
                    && (6..=13).contains(&small)
                    && (small..=13).contains(&large)
                    && header[29] == 1)
                    .then_some(1u64 << large)
            })
        } else {
            params.max_frames_per_packet
        };
        if packet_bound
            .is_none_or(|frames| frames == 0 || frames > limits.max_decode_packet_frames as u64)
        {
            return Err(AudioError::Limit(
                "decoder requires a bounded maximum packet frame count".into(),
            ));
        }
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(decode_error)?;
        // Native FLAC exposes an exact stream sample count when its STREAMINFO declares one.
        let expected_frames = wav_info
            .map(|(_, frames)| frames)
            .or_else(|| {
                (signature.starts_with(b"fLaC") && params.codec == CODEC_ID_FLAC)
                    .then_some(track.num_frames)
                    .flatten()
            })
            .or_else(|| {
                // In this pinned demuxer both gapless fields occur only with a parsed Xing/LAME tag;
                // its frame count is declared, unlike the untagged bitrate-based estimate.
                (params.codec == CODEC_ID_MP3 && track.delay.is_some() && track.padding.is_some())
                    .then_some(track.num_frames)
                    .flatten()
            });
        let track = track.id;
        Ok(Self {
            reader,
            decoder,
            track,
            format,
            pending: vec![],
            offset: 0,
            next: 0,
            // Other compressed formats may have unknown lengths or codec delay/padding.
            expected_frames,
            failed: false,
            limits: limits.clone(),
        })
    }
}
fn decode_error(error: symphonia::core::errors::Error) -> AudioError {
    AudioError::Decode(error.to_string())
}
impl AudioSource for SymphoniaSource {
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
                "decoder source cannot resume after failure".into(),
            ));
        }
        // Decode, reader and cancellation callbacks may unwind after consuming
        // input. Reopen only after a successful pull so a caught panic cannot
        // silently resume partially advanced demuxer or codec state.
        self.failed = true;
        let result = (|| {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            if max_frames == 0 || max_frames > self.limits.max_block_frames {
                return Err(AudioError::Limit("decoder block budget invalid".into()));
            }
            while self.offset == self.pending.len() {
                if cancelled() {
                    return Err(AudioError::Cancelled);
                }
                let Some(packet) = self.reader.next_packet().map_err(decode_error)? else {
                    if self
                        .expected_frames
                        .is_some_and(|frames| frames != self.next)
                    {
                        return Err(AudioError::Invalid(
                            "decoded audio ended before its declared sample-frame count".into(),
                        ));
                    }
                    return Ok(None);
                };
                if packet.track_id != self.track {
                    continue;
                }
                if packet.data.len() > self.limits.max_decode_packet_bytes {
                    return Err(AudioError::Limit(
                        "encoded packet byte budget exceeded".into(),
                    ));
                }
                let audio = self.decoder.decode(&packet).map_err(decode_error)?;
                if audio.spec().rate() != self.format.sample_rate
                    || audio.spec().channels().count() != usize::from(self.format.channels)
                {
                    return Err(AudioError::Invalid(
                        "midstream rate/channel changes are unsupported".into(),
                    ));
                }
                if audio.capacity() > self.limits.max_decode_packet_frames
                    || audio.frames() > self.limits.max_decode_packet_frames
                {
                    return Err(AudioError::Limit(
                        "decoded packet frame budget exceeded".into(),
                    ));
                }
                let decoded_end = self
                    .next
                    .checked_add(audio.frames() as u64)
                    .ok_or(AudioError::Overflow)?;
                if self
                    .expected_frames
                    .is_some_and(|frames| decoded_end > frames)
                {
                    return Err(AudioError::Invalid(
                        "decoded audio exceeds its declared sample-frame count".into(),
                    ));
                }
                self.pending.resize(audio.samples_interleaved(), 0.0);
                audio.copy_to_slice_interleaved(&mut self.pending);
                if self.pending.iter().any(|sample| !sample.is_finite()) {
                    return Err(AudioError::Invalid("nonfinite decoded sample".into()));
                }
                self.offset = 0;
            }
            let channels = usize::from(self.format.channels);
            let requested = max_frames
                .checked_mul(channels)
                .and_then(|count| self.offset.checked_add(count))
                .ok_or(AudioError::Overflow)?;
            let end = self.pending.len().min(requested);
            let block = PcmBlock::new(
                self.next,
                self.format,
                self.pending[self.offset..end].to_vec(),
                &self.limits,
            )?;
            self.offset = end;
            self.next = self
                .next
                .checked_add(block.frames() as u64)
                .ok_or(AudioError::Overflow)?;
            Ok(Some(block))
        })();
        self.failed = result.is_err();
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwinding_reader_or_cancellation_keeps_decoder_terminal() {
        use std::io::Cursor;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        struct PanicReader {
            cursor: Cursor<Vec<u8>>,
            armed: Arc<AtomicBool>,
            reads: Arc<AtomicUsize>,
        }
        impl Read for PanicReader {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                self.reads.fetch_add(1, Ordering::SeqCst);
                let count = bytes.len().min(4096);
                let result = self.cursor.read(&mut bytes[..count]);
                // Simulate a caller reader advancing its cursor before unwinding.
                assert!(!self.armed.load(Ordering::SeqCst), "injected reader panic");
                result
            }
        }
        impl Seek for PanicReader {
            fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
                self.cursor.seek(position)
            }
        }
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = hound::WavWriter::new(
                &mut cursor,
                hound::WavSpec {
                    channels: 2,
                    sample_rate: 48_000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )
            .unwrap();
            // Exceed the demuxer's initial read-ahead, so a later pull must read.
            for sample in 0..200_000 {
                writer.write_sample((sample % 4096) as i16).unwrap();
            }
            writer.finalize().unwrap();
        }
        let armed = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicUsize::new(0));
        let mut source = SymphoniaSource::open_reader(
            PanicReader {
                cursor: Cursor::new(cursor.into_inner()),
                armed: armed.clone(),
                reads: reads.clone(),
            },
            &AudioLimits::default(),
        )
        .unwrap();
        assert!(source.read_block(32).unwrap().is_some());
        armed.store(true, Ordering::SeqCst);
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while source.read_block(1024).unwrap().is_some() {}
        }));
        assert!(failure.is_err());
        let before = reads.load(Ordering::SeqCst);
        assert!(matches!(
            source.read_block_cancellable(32, &mut || panic!("must not call cancellation")),
            Err(AudioError::Invalid(_))
        ));
        assert_eq!(reads.load(Ordering::SeqCst), before);

        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed/tone.flac");
        let mut source = SymphoniaSource::open(&path, &AudioLimits::default()).unwrap();
        assert!(source.read_block(32).unwrap().is_some());
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ =
                source.read_block_cancellable(32, &mut || panic!("injected cancellation panic"));
        }));
        assert!(failure.is_err());
        assert!(matches!(source.read_block(32), Err(AudioError::Invalid(_))));
    }

    #[test]
    fn consumed_packet_failure_does_not_allow_silent_resume() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed/tone.flac");
        let limits = AudioLimits::default();
        let mut source = SymphoniaSource::open(&path, &limits).unwrap();
        // The packet is already read before its encoded-byte limit is checked.
        source.limits.max_decode_packet_bytes = 0;
        assert!(matches!(source.read_block(32), Err(AudioError::Limit(_))));
        source.limits.max_decode_packet_bytes = limits.max_decode_packet_bytes;
        assert!(matches!(source.read_block(32), Err(AudioError::Invalid(_))));

        // A cancellation is terminal too, so callers need not guess whether the
        // decoder has observed or consumed a packet when cancellation arrives.
        let mut cancelled = SymphoniaSource::open(&path, &limits).unwrap();
        assert!(matches!(
            cancelled.read_block_cancellable(32, &mut || true),
            Err(AudioError::Cancelled)
        ));
        assert!(matches!(
            cancelled.read_block(32),
            Err(AudioError::Invalid(_))
        ));
    }
    #[test]
    fn caller_owned_seekable_snapshots_match_file_decoding_and_enforce_byte_budget() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        for name in ["source.wav", "tone.flac", "tone.mp3", "tone-reference.ogg"] {
            let path = dir.join(name);
            let bytes = std::fs::read(&path).unwrap();
            let mut cursor = std::io::Cursor::new(bytes.clone());
            cursor.set_position(7);
            // Timeline factories provide Send readers that need not themselves implement Sync.
            let reader: crate::TimelineReader = Box::new(cursor);
            let mut readers = [
                SymphoniaSource::open(&path, &Default::default()).unwrap(),
                SymphoniaSource::open_reader(reader, &Default::default()).unwrap(),
            ];
            assert_eq!(readers[0].format(), readers[1].format());
            loop {
                let left = readers[0].read_block(333).unwrap();
                let right = readers[1].read_block(333).unwrap();
                match (left, right) {
                    (Some(left), Some(right)) => {
                        assert_eq!(left.start_sample, right.start_sample, "{name}");
                        assert_eq!(left.samples, right.samples, "{name}");
                    }
                    (None, None) => break,
                    _ => panic!("reader ended early: {name}"),
                }
            }
            // Input admission uses the full extent, not the reader's initial cursor position.
            let limits = AudioLimits {
                max_input_bytes: bytes.len() as u64 - 1,
                ..Default::default()
            };
            assert!(
                matches!(
                    SymphoniaSource::open_reader(std::io::Cursor::new(bytes), &limits),
                    Err(AudioError::Limit(_))
                ),
                "{name}"
            );
        }
    }
    #[test]
    fn mp3_fixture_has_gapless_stereo_samples_and_bounded_packets() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        let mut wav = hound::WavReader::open(dir.join("source.wav")).unwrap();
        let expected = wav.samples::<i16>().map(Result::unwrap).collect::<Vec<_>>();
        let mut source = SymphoniaSource::open(&dir.join("tone.mp3"), &Default::default()).unwrap();
        assert_eq!(source.expected_frames, Some(12_000));
        assert_eq!(
            source.format(),
            AudioFormat {
                sample_rate: 48_000,
                channels: 2
            }
        );
        let mut actual = Vec::new();
        while let Some(block) = source.read_block(127).unwrap() {
            assert_eq!(block.start_sample as usize * 2, actual.len());
            actual.extend(block.samples);
        }
        assert_eq!(actual.len(), expected.len(), "decoded scalar sample count");
        // Different caller pull sizes must preserve every decoded sample and timestamp.
        for pull in [1, 4096] {
            let mut repeat =
                SymphoniaSource::open(&dir.join("tone.mp3"), &Default::default()).unwrap();
            let mut samples = Vec::new();
            while let Some(block) = repeat.read_block(pull).unwrap() {
                assert_eq!(block.start_sample as usize * 2, samples.len());
                samples.extend(block.samples);
            }
            assert_eq!(samples, actual);
        }
        let mut square_error = [0.0f64; 2];
        for (index, (decoded, sample)) in actual.iter().zip(expected).enumerate() {
            let error = f64::from(*decoded) - f64::from(sample) / 32768.0;
            square_error[index % 2] += error * error;
        }
        // Compare each distinct channel against its aligned source, including encoder delay trimming.
        for error in square_error {
            assert!(
                (error / 12000.0).sqrt() < 0.03,
                "MP3 RMS error: {}",
                (error / 12000.0).sqrt()
            );
        }
        let limits = AudioLimits {
            max_decode_packet_frames: 1151,
            ..Default::default()
        };
        assert!(matches!(
            SymphoniaSource::open(&dir.join("tone.mp3"), &limits),
            Err(AudioError::Limit(_))
        ));
    }

    #[test]
    fn tagged_mp3_truncation_fails_without_trusting_untagged_estimates() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        let bytes = std::fs::read(dir.join("tone.mp3")).unwrap();
        for cut in [1, 100, 1000] {
            let reader = std::io::Cursor::new(bytes[..bytes.len() - cut].to_vec());
            let result = (|| -> Result<(), AudioError> {
                let mut source = SymphoniaSource::open_reader(reader, &Default::default())?;
                while source.read_block(127)?.is_some() {}
                Ok(())
            })();
            assert!(
                result.is_err(),
                "accepted tagged MP3 truncated by {cut} bytes"
            );
        }
        // A bitrate-derived frame estimate is not an exact length contract for untagged streams.
        let mut source =
            SymphoniaSource::open(&dir.join("tone-untagged.mp3"), &Default::default()).unwrap();
        assert_eq!(source.expected_frames, None);
        let mut frames = 0u64;
        while let Some(block) = source.read_block(127).unwrap() {
            frames += block.frames() as u64;
        }
        assert!(frames > 0);
    }
    #[test]
    fn flac_fixture_matches_stereo_pcm_and_enforces_stream_bound_and_length() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        let mut wav = hound::WavReader::open(dir.join("source.wav")).unwrap();
        let expected = wav.samples::<i16>().map(Result::unwrap).collect::<Vec<_>>();
        let mut source =
            SymphoniaSource::open(&dir.join("tone.flac"), &Default::default()).unwrap();
        assert_eq!(
            source.format(),
            AudioFormat {
                sample_rate: 48_000,
                channels: 2
            }
        );
        let mut actual = Vec::new();
        while let Some(block) = source.read_block(127).unwrap() {
            assert_eq!(block.start_sample as usize * 2, actual.len());
            actual.extend(block.samples);
        }
        assert_eq!(actual.len(), expected.len());
        for (decoded, sample) in actual.iter().zip(expected) {
            assert_eq!(*decoded, f32::from(sample) / 32768.0);
        }
        // The fixture declares 4096 samples per block; reject a smaller allocation budget.
        let limits = AudioLimits {
            max_decode_packet_frames: 4095,
            ..Default::default()
        };
        assert!(matches!(
            SymphoniaSource::open(&dir.join("tone.flac"), &limits),
            Err(AudioError::Limit(_))
        ));
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("flac-truncated-{}.flac", std::process::id()));
        let bytes = std::fs::read(dir.join("tone.flac")).unwrap();
        for cut in [1, bytes.len() / 3] {
            std::fs::write(&path, &bytes[..bytes.len() - cut]).unwrap();
            let result = (|| -> Result<(), AudioError> {
                let mut source = SymphoniaSource::open(&path, &Default::default())?;
                while source.read_block(127)?.is_some() {}
                Ok(())
            })();
            assert!(result.is_err(), "accepted FLAC truncated by {cut} bytes");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn vorbis_fixture_has_aligned_stereo_samples_and_bounded_packets() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compressed");
        let mut wav = hound::WavReader::open(dir.join("source.wav")).unwrap();
        let expected = wav.samples::<i16>().map(Result::unwrap).collect::<Vec<_>>();
        let mut source =
            SymphoniaSource::open(&dir.join("tone-reference.ogg"), &Default::default()).unwrap();
        assert_eq!(
            source.format(),
            AudioFormat {
                sample_rate: 48_000,
                channels: 2
            }
        );
        let mut actual = Vec::new();
        while let Some(block) = source.read_block(127).unwrap() {
            assert_eq!(block.start_sample as usize * 2, actual.len());
            actual.extend(block.samples);
        }
        assert_eq!(actual.len(), expected.len(), "decoded scalar sample count");
        // Packet boundaries must not change the stream when the caller changes pull size.
        for pull in [1, 4096] {
            let mut repeat =
                SymphoniaSource::open(&dir.join("tone-reference.ogg"), &Default::default())
                    .unwrap();
            let mut samples = Vec::new();
            while let Some(block) = repeat.read_block(pull).unwrap() {
                assert_eq!(block.start_sample as usize * 2, samples.len());
                samples.extend(block.samples);
            }
            assert_eq!(samples, actual);
        }
        let mut square_error = [0.0f64; 2];
        for (index, (decoded, sample)) in actual.iter().zip(expected).enumerate() {
            let error = f64::from(*decoded) - f64::from(sample) / 32768.0;
            square_error[index % 2] += error * error;
        }
        // Compare the two distinct channels to their unshifted source signals.
        for error in square_error {
            assert!(
                (error / 12000.0).sqrt() < 0.03,
                "Vorbis RMS error: {}",
                (error / 12000.0).sqrt()
            );
        }
        let limits = AudioLimits {
            max_decode_packet_frames: 2047,
            ..Default::default()
        };
        assert!(matches!(
            SymphoniaSource::open(&dir.join("tone-reference.ogg"), &limits),
            Err(AudioError::Limit(_))
        ));
        let exact_limit = AudioLimits {
            max_decode_packet_frames: 2048,
            ..Default::default()
        };
        assert!(SymphoniaSource::open(&dir.join("tone-reference.ogg"), &exact_limit).is_ok());
    }

    #[test]
    fn actual_pcm_wav_decode_has_exact_count_and_values() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
        let path = dir.join(format!("audio-decode-{}.wav", std::process::id()));
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for sample in 0..3333 {
            writer.write_sample((sample - 1666) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let mut source = SymphoniaSource::open(&path, &Default::default()).unwrap();
        let mut count = 0;
        while let Some(block) = source.read_block(77).unwrap() {
            assert_eq!(block.start_sample, count);
            for sample in block.samples {
                assert!((sample - (count as f32 - 1666.0) / 32768.0).abs() < 1e-7);
                count += 1;
            }
        }
        assert_eq!(count, 3333);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pcm_wav_truncation_and_incomplete_sample_headers_are_rejected() {
        let limits = AudioLimits::default();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "audio-decode-truncation-{}.wav",
                std::process::id()
            ));
        let mut bytes = std::io::Cursor::new(Vec::new());
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut sink = crate::WavSink::new(&mut bytes, format, &limits).unwrap();
        sink.write_block(&PcmBlock::new(0, format, vec![0.25; 3333], &limits).unwrap())
            .unwrap();
        sink.finalize().unwrap();
        let bytes = bytes.into_inner();
        for removed in [1, 2, 32] {
            // Removing one byte previously let Symphonia report successful EOF after 3332 frames.
            std::fs::write(&path, &bytes[..bytes.len() - removed]).unwrap();
            let result = (|| -> Result<(), AudioError> {
                let mut source = SymphoniaSource::open(&path, &limits)?;
                while source.read_block(777)?.is_some() {}
                Ok(())
            })();
            assert!(result.is_err(), "accepted WAV truncated by {removed} bytes");
        }
        let mut malformed = bytes;
        // A declared odd PCM16 byte count must fail even when the physical file has enough bytes.
        malformed[40..44].copy_from_slice(&6665u32.to_le_bytes());
        std::fs::write(&path, malformed).unwrap();
        assert!(SymphoniaSource::open(&path, &limits).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
