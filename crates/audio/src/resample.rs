//! Fixed-rate anti-aliasing FFT resampling with bounded blocks and explicit delay/padding removal.

use crate::{AudioError, AudioFormat, AudioLimits, AudioSource, PcmBlock};
use rubato::{
    Fft, FixedSync, Indexing, Resampler, audioadapter_buffers::direct::SequentialSliceOfVecs,
};
use rve_core::FrameRate;
use std::collections::VecDeque;

pub struct BlockResampler {
    inner: Fft<f32>,
    input_format: AudioFormat,
    output_format: AudioFormat,
    input: Vec<Vec<f32>>,
    output: Vec<Vec<f32>>,
    input_frames: usize,
    output_frames: usize,
    ratio_input: u64,
    ratio_output: u64,
    delay: usize,
    initial_delay: usize,
    consumed: u64,
    emitted: u64,
    done: bool,
    limits: AudioLimits,
}

pub struct ResampledSource<S: AudioSource> {
    source: S,
    resampler: BlockResampler,
    pending: VecDeque<PcmBlock>,
    pending_offset: usize,
    finished: bool,
    failed: bool,
    limits: AudioLimits,
}

impl<S: AudioSource> ResampledSource<S> {
    pub fn new(
        source: S,
        output_rate: u32,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        Self::new_with_playback_rate(
            source,
            output_rate,
            FrameRate {
                numerator: 1,
                denominator: 1,
            },
            chunk_frames,
            limits,
        )
    }
    /// Change playback speed and pitch while retaining the physical output sample rate.
    pub fn new_with_playback_rate(
        source: S,
        output_rate: u32,
        rate: FrameRate,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        Ok(Self {
            resampler: BlockResampler::new_with_playback_rate(
                source.format(),
                output_rate,
                rate,
                chunk_frames,
                limits,
            )?,
            source,
            pending: VecDeque::new(),
            pending_offset: 0,
            finished: false,
            failed: false,
            limits: limits.clone(),
        })
    }
    pub fn startup_delay_samples(&self) -> usize {
        self.resampler.startup_delay_samples()
    }
}

impl<S: AudioSource> AudioSource for ResampledSource<S> {
    fn format(&self) -> AudioFormat {
        self.resampler.output_format()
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
                "resampled source cannot resume after failure".into(),
            ));
        }
        // A failed or unwinding pull can consume source samples before the
        // resampler accepts the chunk. Reopen only after a successful pull.
        self.failed = true;
        let result = (|| {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            if max_frames == 0 || max_frames > self.limits.max_block_frames {
                return Err(AudioError::Limit(
                    "resampled source block budget invalid".into(),
                ));
            }
            while self.pending.is_empty() && !self.finished {
                let required = self.resampler.required_input_frames();
                let format = self.resampler.input_format;
                // Pin the validated construction format before division or buffer allocation.
                if self.source.format() != format {
                    return Err(AudioError::Invalid(
                        "resampled source changed sample rate/channel count".into(),
                    ));
                }
                let channels = usize::from(format.channels);
                let start = self.resampler.consumed;
                let mut samples =
                    Vec::with_capacity(required.checked_mul(channels).ok_or(AudioError::Overflow)?);
                // A short source block is not EOF: fill one bounded resampling chunk across pulls.
                while samples.len() / channels < required {
                    let Some(input) = self
                        .source
                        .read_block_cancellable(required - samples.len() / channels, cancelled)?
                    else {
                        self.finished = true;
                        break;
                    };
                    input.validate(&self.limits)?;
                    let expected = start
                        .checked_add((samples.len() / channels) as u64)
                        .ok_or(AudioError::Overflow)?;
                    if input.format != format
                        || input.start_sample != expected
                        || input.frames() == 0
                        || input.frames() > required - samples.len() / channels
                    {
                        return Err(AudioError::Invalid(
                            "source must provide contiguous nonempty blocks within requested size"
                                .into(),
                        ));
                    }
                    samples.extend_from_slice(&input.samples);
                }
                let block = PcmBlock::new(start, format, samples, &self.limits)?;
                let pending = &mut self.pending;
                self.resampler.push(&block, self.finished, |output| {
                    if pending.len() >= 4 {
                        return Err(AudioError::Limit(
                            "resampler callback queue exceeded four blocks".into(),
                        ));
                    }
                    pending.push_back(output.clone());
                    Ok(())
                })?;
            }
            let Some(front) = self.pending.front() else {
                return Ok(None);
            };
            let frames = (front.frames() - self.pending_offset).min(max_frames);
            let channels = usize::from(front.format.channels);
            let begin = self.pending_offset * channels;
            // Preserve the previous end-clock overflow check even on the final pull.
            front
                .start_sample
                .checked_add((self.pending_offset + frames) as u64)
                .ok_or(AudioError::Overflow)?;
            // Retain the immutable block and advance a cursor: repeated small pulls must
            // not shift the entire remaining interleaved buffer on every read.
            let result = PcmBlock::new(
                front
                    .start_sample
                    .checked_add(self.pending_offset as u64)
                    .ok_or(AudioError::Overflow)?,
                front.format,
                front.samples[begin..begin + frames * channels].to_vec(),
                &self.limits,
            )?;
            self.pending_offset += frames;
            if self.pending_offset == front.frames() {
                self.pending.pop_front();
                self.pending_offset = 0;
            }
            Ok(Some(result))
        })();
        self.failed = result.is_err();
        result
    }
}

impl BlockResampler {
    pub fn new(
        format: AudioFormat,
        output_rate: u32,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        Self::new_with_playback_rate(
            format,
            output_rate,
            FrameRate {
                numerator: 1,
                denominator: 1,
            },
            chunk_frames,
            limits,
        )
    }
    /// Construct a bounded resampler with an exact, positive rational playback speed.
    pub fn new_with_playback_rate(
        format: AudioFormat,
        output_rate: u32,
        rate: FrameRate,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        let (input_frames, output_frames, ratio_input, ratio_output) =
            Self::checked_sizes(format, output_rate, rate, chunk_frames, limits)?;
        let output_format = AudioFormat {
            sample_rate: output_rate,
            channels: format.channels,
        };
        let inner = Fft::<f32>::new(
            usize::try_from(ratio_input).map_err(|_| AudioError::Overflow)?,
            usize::try_from(ratio_output).map_err(|_| AudioError::Overflow)?,
            input_frames,
            usize::from(format.channels),
            FixedSync::Both,
        )
        .map_err(|error| AudioError::Resample(error.to_string()))?;
        if inner.input_frames_next() != input_frames || inner.output_frames_max() != output_frames {
            return Err(AudioError::Resample(
                "upstream fixed-block sizing changed".into(),
            ));
        }
        let initial_delay = inner.output_delay();
        Ok(Self {
            inner,
            input_format: format,
            output_format,
            input: vec![vec![0.0; input_frames]; usize::from(format.channels)],
            output: vec![vec![0.0; output_frames]; usize::from(format.channels)],
            input_frames,
            output_frames,
            ratio_input,
            ratio_output,
            delay: initial_delay,
            initial_delay,
            consumed: 0,
            emitted: 0,
            done: false,
            limits: limits.clone(),
        })
    }
    pub fn validate_configuration(
        format: AudioFormat,
        output_rate: u32,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<(), AudioError> {
        Self::validate_configuration_with_playback_rate(
            format,
            output_rate,
            FrameRate {
                numerator: 1,
                denominator: 1,
            },
            chunk_frames,
            limits,
        )
    }
    /// Check FFT resource bounds before allocating a playback-rate resampler.
    pub fn validate_configuration_with_playback_rate(
        format: AudioFormat,
        output_rate: u32,
        rate: FrameRate,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<(), AudioError> {
        Self::checked_sizes(format, output_rate, rate, chunk_frames, limits).map(|_| ())
    }
    fn checked_sizes(
        format: AudioFormat,
        output_rate: u32,
        rate: FrameRate,
        chunk_frames: usize,
        limits: &AudioLimits,
    ) -> Result<(usize, usize, u64, u64), AudioError> {
        format.validate(limits)?;
        let output_format = AudioFormat {
            sample_rate: output_rate,
            channels: format.channels,
        };
        output_format.validate(limits)?;
        if chunk_frames == 0 || chunk_frames > limits.max_block_frames {
            return Err(AudioError::Limit("resampling chunk budget invalid".into()));
        }
        rate.validate()
            .map_err(|error| AudioError::Invalid(error.to_string()))?;
        let ratio_input = u64::from(format.sample_rate) * u64::from(rate.numerator);
        let ratio_output = u64::from(output_rate) * u64::from(rate.denominator);
        let mut a = ratio_input;
        let mut b = ratio_output;
        while b != 0 {
            (a, b) = (b, a % b);
        }
        // Audit the actual GCD-rounded Both-mode sizes before rubato allocates plans/scratch.
        let ratio_input = ratio_input / a;
        let ratio_output = ratio_output / a;
        let minimum_input = usize::try_from(ratio_input).map_err(|_| AudioError::Overflow)?;
        let minimum_output = usize::try_from(ratio_output).map_err(|_| AudioError::Overflow)?;
        let multiples = chunk_frames.div_ceil(minimum_input);
        // Rubato centers its FIR at floor(input_fft/2), but exposes floor(output_fft/2)
        // as the removable delay. Unequal-rate odd FFT blocks leave a fractional
        // phase advance/delay. Even GCD multiples make both centers integral.
        let multiples = if ratio_input != ratio_output && !multiples.is_multiple_of(2) {
            multiples.checked_add(1).ok_or(AudioError::Overflow)?
        } else {
            multiples
        };
        let input_frames = multiples
            .checked_mul(minimum_input)
            .ok_or(AudioError::Overflow)?;
        let output_frames = multiples
            .checked_mul(minimum_output)
            .ok_or(AudioError::Overflow)?;
        if input_frames > limits.max_block_frames
            || output_frames > limits.max_block_frames
            || input_frames
                .max(output_frames)
                .checked_mul(2)
                .is_none_or(|size| size > limits.max_fft_size)
        {
            return Err(AudioError::Limit(
                "GCD-rounded resampling blocks/FFT exceed resource budget".into(),
            ));
        }
        Ok((input_frames, output_frames, ratio_input, ratio_output))
    }
    pub fn required_input_frames(&self) -> usize {
        self.input_frames
    }
    pub fn output_format(&self) -> AudioFormat {
        self.output_format
    }
    pub fn startup_delay_samples(&self) -> usize {
        self.initial_delay
    }
    pub fn output_samples(&self) -> u64 {
        self.emitted
    }

    pub fn push(
        &mut self,
        block: &PcmBlock,
        final_block: bool,
        emit: impl FnMut(&PcmBlock) -> Result<(), AudioError>,
    ) -> Result<(), AudioError> {
        if self.done {
            return Err(AudioError::Invalid(
                "resampler requires contiguous full blocks until one final partial block".into(),
            ));
        }
        // Mark the stream terminal before FIR work or caller callbacks can unwind.
        // Only a successful nonfinal push may reopen the advanced state.
        self.done = true;
        let result = self.push_inner(block, final_block, emit);
        if result.is_ok() {
            self.done = final_block;
        }
        result
    }
    fn push_inner(
        &mut self,
        block: &PcmBlock,
        final_block: bool,
        mut emit: impl FnMut(&PcmBlock) -> Result<(), AudioError>,
    ) -> Result<(), AudioError> {
        block.validate(&self.limits)?;
        if block.format != self.input_format
            || block.start_sample != self.consumed
            || block.frames() > self.input_frames
            || (!final_block && block.frames() != self.input_frames)
        {
            return Err(AudioError::Invalid(
                "resampler requires contiguous full blocks until one final partial block".into(),
            ));
        }
        self.consumed = self
            .consumed
            .checked_add(block.frames() as u64)
            .ok_or(AudioError::Overflow)?;
        let target = if final_block {
            // Round the exact rate-adjusted output clock without overflowing a half-divisor addition.
            let numerator = u128::from(self.consumed) * u128::from(self.ratio_output);
            let denominator = u128::from(self.ratio_input);
            let quotient = numerator / denominator;
            let remainder = numerator % denominator;
            let rounded = quotient + u128::from(remainder >= denominator - remainder);
            Some(u64::try_from(rounded).map_err(|_| AudioError::Overflow)?)
        } else {
            None
        };
        for channel in &mut self.input {
            channel.fill(0.0);
        }
        for (frame, samples) in block
            .samples
            .chunks_exact(usize::from(self.input_format.channels))
            .enumerate()
        {
            for (channel, sample) in samples.iter().enumerate() {
                self.input[channel][frame] = *sample;
            }
        }
        if self.consumed != 0 {
            self.process(block.frames(), target, &mut emit)?;
        }
        if let Some(target) = target {
            // Only bounded zero padding is needed to flush the fixed FIR overlap/startup delay.
            let maximum_flushes = self.initial_delay.div_ceil(self.output_frames) + 3;
            for _ in 0..maximum_flushes {
                if self.emitted == target {
                    break;
                }
                for channel in &mut self.input {
                    channel.fill(0.0);
                }
                self.process(0, Some(target), &mut emit)?;
            }
            self.done = true;
            if self.emitted != target {
                return Err(AudioError::Resample(
                    "resampler did not flush exact rounded output length".into(),
                ));
            }
        }
        Ok(())
    }

    fn process(
        &mut self,
        valid_frames: usize,
        target: Option<u64>,
        emit: &mut impl FnMut(&PcmBlock) -> Result<(), AudioError>,
    ) -> Result<(), AudioError> {
        let channels = usize::from(self.input_format.channels);
        let input = SequentialSliceOfVecs::new(&self.input, channels, self.input_frames)
            .map_err(|error| AudioError::Resample(error.to_string()))?;
        let mut output =
            SequentialSliceOfVecs::new_mut(&mut self.output, channels, self.output_frames)
                .map_err(|error| AudioError::Resample(error.to_string()))?;
        let (_, written) = self
            .inner
            .process_into_buffer(
                &input,
                &mut output,
                Some(&Indexing::new().partial_len(valid_frames)),
            )
            .map_err(|error| AudioError::Resample(error.to_string()))?;
        let skip = self.delay.min(written);
        self.delay -= skip;
        let mut count = written - skip;
        if let Some(target) = target {
            count = count.min(
                usize::try_from(target.checked_sub(self.emitted).ok_or_else(|| {
                    AudioError::Resample("output ran beyond final length".into())
                })?)
                .unwrap_or(usize::MAX),
            );
        }
        if count == 0 {
            return Ok(());
        }
        let mut samples = Vec::with_capacity(count * channels);
        for frame in skip..skip + count {
            for channel in &self.output {
                samples.push(channel[frame]);
            }
        }
        let block = PcmBlock::new(self.emitted, self.output_format, samples, &self.limits)?;
        if let Err(error) = emit(&block) {
            self.done = true;
            return Err(error);
        }
        self.emitted = self
            .emitted
            .checked_add(count as u64)
            .ok_or(AudioError::Overflow)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwinding_partial_source_pulls_leave_adapter_terminal() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct ShortSource {
            calls: Arc<AtomicUsize>,
            panic_in_source: bool,
        }
        impl AudioSource for ShortSource {
            fn format(&self) -> AudioFormat {
                AudioFormat {
                    sample_rate: 48_000,
                    channels: 1,
                }
            }
            fn read_block(&mut self, _: usize) -> Result<Option<PcmBlock>, AudioError> {
                let position = self.calls.fetch_add(1, Ordering::SeqCst);
                if self.panic_in_source && position == 3 {
                    panic!("injected source panic");
                }
                Ok(Some(PcmBlock::new(
                    position as u64,
                    self.format(),
                    vec![0.25],
                    &AudioLimits::default(),
                )?))
            }
        }
        for panic_in_source in [true, false] {
            let calls = Arc::new(AtomicUsize::new(0));
            let mut source = ResampledSource::new(
                ShortSource {
                    calls: calls.clone(),
                    panic_in_source,
                },
                24_000,
                256,
                &AudioLimits::default(),
            )
            .unwrap();
            let mut checks = 0;
            let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = source.read_block_cancellable(1, &mut || {
                    checks += 1;
                    if !panic_in_source && checks == 8 {
                        panic!("injected cancellation callback panic");
                    }
                    false
                });
            }));
            assert!(failure.is_err());
            let before = calls.load(Ordering::SeqCst);
            assert!(before > 0);
            // Catching an unwind cannot restore the discarded partial input chunk.
            assert!(matches!(
                source.read_block_cancellable(1, &mut || panic!("must not check cancellation")),
                Err(AudioError::Invalid(_))
            ));
            assert_eq!(calls.load(Ordering::SeqCst), before);
        }
    }

    #[test]
    fn panicking_resampler_callback_leaves_stream_terminal() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut resampler = BlockResampler::new(format, 24_000, 256, &limits).unwrap();
        let frames = resampler.required_input_frames();
        let block = PcmBlock::new(0, format, vec![0.25; frames], &limits).unwrap();
        let mut called = false;
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = resampler.push(&block, false, |_| {
                called = true;
                panic!("injected audio consumer panic");
            });
        }));
        assert!(failure.is_err());
        assert!(called);
        assert_eq!(resampler.output_samples(), 0);
        // The caller can catch the panic, but must reconstruct the FIR stream.
        let next = PcmBlock::new(frames as u64, format, vec![0.25; frames], &limits).unwrap();
        assert!(
            resampler
                .push(&next, false, |_| panic!("must not emit"))
                .is_err()
        );
        assert_eq!(resampler.output_samples(), 0);
    }

    #[test]
    fn cancelled_partial_resampler_pull_cannot_resume_with_lost_input() {
        struct ShortSource {
            consumed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl AudioSource for ShortSource {
            fn format(&self) -> AudioFormat {
                AudioFormat {
                    sample_rate: 48_000,
                    channels: 1,
                }
            }
            fn read_block(&mut self, _: usize) -> Result<Option<PcmBlock>, AudioError> {
                let position = self
                    .consumed
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(Some(PcmBlock::new(
                    position as u64,
                    self.format(),
                    vec![0.25],
                    &Default::default(),
                )?))
            }
        }
        let consumed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut source = ResampledSource::new(
            ShortSource {
                consumed: consumed.clone(),
            },
            24_000,
            256,
            &Default::default(),
        )
        .unwrap();
        let mut checks = 0;
        // Cancel after several short blocks have been consumed but before the chunk is submitted.
        let result = source.read_block_cancellable(1, &mut || {
            checks += 1;
            checks >= 8
        });
        assert!(matches!(result, Err(AudioError::Cancelled)));
        let before = consumed.load(std::sync::atomic::Ordering::SeqCst);
        assert!(before > 0);
        assert!(matches!(source.read_block(1), Err(AudioError::Invalid(_))));
        assert_eq!(consumed.load(std::sync::atomic::Ordering::SeqCst), before);
    }
    fn resampled(input: &[f32], input_rate: u32, output_rate: u32) -> Vec<f32> {
        resampled_at_chunk(input, input_rate, output_rate, 512)
    }
    #[test]
    fn playback_rate_preserves_physical_format_and_exact_signal_clock() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let input: Vec<f32> = (0..12_001)
            .map(|n| (std::f64::consts::TAU * 440.0 * f64::from(n) / 48_000.0).sin() as f32)
            .collect();
        for (num, den) in [(1, 1), (1, 2), (2, 1), (3, 2)] {
            let rate = FrameRate::new(num, den).unwrap();
            let mut filter =
                BlockResampler::new_with_playback_rate(format, 48_000, rate, 512, &limits).unwrap();
            let chunk = filter.required_input_frames();
            let mut output = Vec::new();
            for (part, samples) in input.chunks(chunk).enumerate() {
                let block = PcmBlock::new((part * chunk) as u64, format, samples.to_vec(), &limits)
                    .unwrap();
                filter
                    .push(&block, (part + 1) * chunk >= input.len(), |result| {
                        assert_eq!(result.format, format);
                        output.extend_from_slice(&result.samples);
                        Ok(())
                    })
                    .unwrap();
            }
            // The output is rounded from the exact source-clock ratio, not accumulated time.
            let expected =
                (input.len() as u64 * u64::from(den) * 2 + u64::from(num)) / (2 * u64::from(num));
            assert_eq!(output.len() as u64, expected, "{num}/{den}");
            let mut squared_error = 0.0f64;
            let mut count = 0;
            for (index, &sample) in output
                .iter()
                .enumerate()
                .skip(1000)
                .take(output.len().saturating_sub(2000))
            {
                let angle = std::f64::consts::TAU * 440.0 * index as f64 * f64::from(num)
                    / (48_000.0 * f64::from(den));
                squared_error += (f64::from(sample) - angle.sin()).powi(2);
                count += 1;
            }
            assert!(
                (squared_error / f64::from(count)).sqrt() < 0.01,
                "rate {num}/{den}"
            );
        }
        let invalid = FrameRate {
            numerator: 0,
            denominator: 1,
        };
        assert!(
            BlockResampler::new_with_playback_rate(format, 48_000, invalid, 512, &limits).is_err()
        );
        // A coprime ratio that needs enormous exact FFT blocks must fail before allocation.
        let huge = FrameRate {
            numerator: u32::MAX,
            denominator: u32::MAX - 1,
        };
        assert!(
            BlockResampler::new_with_playback_rate(format, 48_000, huge, 512, &limits).is_err()
        );
    }
    #[test]
    fn playback_rate_streaming_is_independent_of_pull_sizes() {
        struct Samples {
            data: Vec<f32>,
            position: usize,
            format: AudioFormat,
        }
        impl AudioSource for Samples {
            fn format(&self) -> AudioFormat {
                self.format
            }
            fn read_block(&mut self, maximum: usize) -> Result<Option<PcmBlock>, AudioError> {
                if self.position == self.data.len() {
                    return Ok(None);
                }
                let end = (self.position + maximum).min(self.data.len());
                let block = PcmBlock::new(
                    self.position as u64,
                    self.format,
                    self.data[self.position..end].to_vec(),
                    &AudioLimits::default(),
                )?;
                self.position = end;
                Ok(Some(block))
            }
        }
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let data: Vec<f32> = (0..12_001)
            .map(|n| (std::f64::consts::TAU * 440.0 * f64::from(n) / 48_000.0).sin() as f32)
            .collect();
        let collect = |size| {
            let source = Samples {
                data: data.clone(),
                position: 0,
                format,
            };
            let mut source = ResampledSource::new_with_playback_rate(
                source,
                44_100,
                FrameRate::new(3, 2).unwrap(),
                512,
                &AudioLimits::default(),
            )
            .unwrap();
            let mut output = Vec::new();
            while let Some(block) = source.read_block(size).unwrap() {
                assert_eq!(block.format.sample_rate, 44_100);
                assert_eq!(block.start_sample as usize, output.len());
                output.extend(block.samples);
            }
            output
        };
        let reference = collect(4096);
        assert_eq!(reference.len(), 7351);
        // Pull boundaries may not affect phase, sample positions or the finite EOF.
        assert_eq!(collect(1), reference);
        assert_eq!(collect(31), reference);
    }
    #[test]
    fn accelerated_playback_filters_frequencies_above_output_nyquist() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut filter = BlockResampler::new_with_playback_rate(
            format,
            48_000,
            FrameRate::new(2, 1).unwrap(),
            512,
            &limits,
        )
        .unwrap();
        let chunk = filter.required_input_frames();
        // After 2x playback, a 16 kHz source tone would alias into the output without filtering.
        let input: Vec<f32> = (0..48_000)
            .map(|n| (std::f64::consts::TAU * 16_000.0 * f64::from(n) / 48_000.0).sin() as f32)
            .collect();
        let mut output = Vec::new();
        for (part, samples) in input.chunks(chunk).enumerate() {
            let block =
                PcmBlock::new((part * chunk) as u64, format, samples.to_vec(), &limits).unwrap();
            filter
                .push(&block, (part + 1) * chunk >= input.len(), |result| {
                    output.extend_from_slice(&result.samples);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(output.len(), 24_000);
        let interior = &output[1000..23_000];
        let rms = (interior
            .iter()
            .map(|sample| f64::from(*sample).powi(2))
            .sum::<f64>()
            / interior.len() as f64)
            .sqrt();
        assert!(rms < 0.01, "alias RMS {rms}");
    }
    fn resampled_at_chunk(
        input: &[f32],
        input_rate: u32,
        output_rate: u32,
        chunk: usize,
    ) -> Vec<f32> {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: input_rate,
            channels: 1,
        };
        let mut resampler = BlockResampler::new(format, output_rate, chunk, &limits).unwrap();
        let chunk = resampler.required_input_frames();
        let mut result = Vec::new();
        let mut position = 0;
        while position < input.len() {
            let end = (position + chunk).min(input.len());
            let block = PcmBlock::new(
                position as u64,
                format,
                input[position..end].to_vec(),
                &limits,
            )
            .unwrap();
            resampler
                .push(&block, end == input.len(), |output| {
                    result.extend_from_slice(&output.samples);
                    Ok(())
                })
                .unwrap();
            position = end;
        }
        result
    }
    #[test]
    fn rational_fft_blocks_preserve_analytic_tone_phase() {
        let mut failures = Vec::new();
        for (input_rate, output_rate) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (8_000, 16_000),
            (16_000, 8_000),
            (44_100, 32_000),
            (32_000, 44_100),
            (48_000, 48_000),
        ] {
            let frequency = 997.0;
            let input: Vec<_> = (0..input_rate)
                .map(|n| {
                    (std::f64::consts::TAU * frequency * f64::from(n) / f64::from(input_rate)).sin()
                        as f32
                })
                .collect();
            let output = resampled_at_chunk(&input, input_rate, output_rate, 1024);
            assert_eq!(output.len(), output_rate as usize);
            // Independently fit sin/cos coefficients against the authored continuous clock.
            // Solving the two-column normal equations avoids assuming an integer-cycle window.
            let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for (index, &value) in output
                .iter()
                .enumerate()
                .skip(2000)
                .take(output.len() - 4000)
            {
                let angle =
                    std::f64::consts::TAU * frequency * index as f64 / f64::from(output_rate);
                let (s, c) = angle.sin_cos();
                ss += s * s;
                cc += c * c;
                sc += s * c;
                ys += f64::from(value) * s;
                yc += f64::from(value) * c;
            }
            let determinant = ss * cc - sc * sc;
            let a = (ys * cc - yc * sc) / determinant;
            let b = (yc * ss - ys * sc) / determinant;
            let advance = b.atan2(a) * f64::from(output_rate) / (std::f64::consts::TAU * frequency);
            eprintln!("{input_rate}->{output_rate}: analytic advance {advance} output samples");
            if advance.abs() >= 0.02 {
                failures.push((input_rate, output_rate, advance));
            }
        }
        assert!(
            failures.is_empty(),
            "nonzero analytic phase advances: {failures:?}"
        );
    }
    #[test]
    fn integral_delay_blocks_keep_impulses_and_resource_admission_exact() {
        for (input_rate, output_rate) in [(44_100, 48_000), (48_000, 44_100), (44_100, 32_000)] {
            let mut input = vec![0.0; input_rate as usize];
            input[input_rate as usize / 2] = 1.0;
            let output = resampled_at_chunk(&input, input_rate, output_rate, 1024);
            let peak = output
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
                .unwrap()
                .0;
            assert_eq!(peak, output_rate as usize / 2);
        }
        let format = AudioFormat {
            sample_rate: 44_100,
            channels: 2,
        };
        let limits = AudioLimits::default();
        let resampler = BlockResampler::new(format, 48_000, 1024, &limits).unwrap();
        assert_eq!(resampler.required_input_frames(), 1176);
        assert_eq!(resampler.startup_delay_samples(), 640);
        // Validate the enlarged actual FFT blocks before any upstream allocation.
        let tight_block = AudioLimits {
            max_block_frames: 1200,
            ..limits.clone()
        };
        assert!(matches!(
            BlockResampler::new(format, 48_000, 1024, &tight_block),
            Err(AudioError::Limit(_))
        ));
        let tight_fft = AudioLimits {
            max_fft_size: 2400,
            ..limits.clone()
        };
        assert!(matches!(
            BlockResampler::new(format, 48_000, 1024, &tight_fft),
            Err(AudioError::Limit(_))
        ));
        // Equal rates have no fractional-center mismatch and keep one-frame admission.
        let single = AudioLimits {
            max_block_frames: 1,
            ..limits
        };
        assert!(
            BlockResampler::new(
                AudioFormat {
                    sample_rate: 8000,
                    channels: 1
                },
                8000,
                1,
                &single
            )
            .is_ok()
        );
    }
    #[test]
    fn exact_count_delay_trim_and_antialiasing_are_measured() {
        let mut impulse = vec![0.0; 48_000];
        impulse[24_000] = 1.0;
        let output = resampled(&impulse, 48_000, 44_100);
        assert_eq!(output.len(), 44_100);
        let peak = output
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
            .unwrap()
            .0;
        assert!(peak.abs_diff(22_050) <= 1, "peak {peak}");
        let tone = |hz: f64| {
            (0..48_000)
                .map(|index| (std::f64::consts::TAU * hz * index as f64 / 48_000.0).sin() as f32)
                .collect::<Vec<_>>()
        };
        let low = resampled(&tone(1000.0), 48_000, 16_000);
        let high = resampled(&tone(18_000.0), 48_000, 16_000);
        let rms = |samples: &[f32]| {
            (samples[1000..samples.len() - 1000]
                .iter()
                .map(|value| f64::from(*value).powi(2))
                .sum::<f64>()
                / (samples.len() - 2000) as f64)
                .sqrt()
        };
        assert_eq!(high.len(), 16_000);
        assert!(rms(&low) > 0.65);
        assert!(rms(&high) < 0.01, "stopband RMS {}", rms(&high));
        assert_eq!(resampled(&[0.25; 17], 48_000, 44_100).len(), 16);
    }
    #[test]
    fn resampling_rejects_unbounded_rates_and_poisoned_sink() {
        let format = AudioFormat {
            sample_rate: 384_000,
            channels: 1,
        };
        assert!(BlockResampler::new(format, 383_999, 512, &Default::default()).is_err());
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut resampler = BlockResampler::new(format, 48_000, 512, &Default::default()).unwrap();
        let block = PcmBlock::new(0, format, vec![0.0; 512], &Default::default()).unwrap();
        assert!(matches!(
            resampler.push(&block, true, |_| Err(AudioError::Cancelled)),
            Err(AudioError::Cancelled)
        ));
        assert!(resampler.push(&block, true, |_| Ok(())).is_err());
    }
    #[test]
    fn pull_adapter_preserves_short_source_blocks_and_exact_final_count() {
        struct ShortSource {
            next: u64,
        }
        impl AudioSource for ShortSource {
            fn format(&self) -> AudioFormat {
                AudioFormat {
                    sample_rate: 48_000,
                    channels: 1,
                }
            }
            fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
                if self.next == 3333 {
                    return Ok(None);
                }
                let frames = max.min(7).min((3333 - self.next) as usize);
                let block = PcmBlock::new(
                    self.next,
                    self.format(),
                    vec![0.25; frames],
                    &Default::default(),
                )?;
                self.next += frames as u64;
                Ok(Some(block))
            }
        }
        let mut source =
            ResampledSource::new(ShortSource { next: 0 }, 44_100, 512, &Default::default())
                .unwrap();
        let mut count = 0;
        let mut first = Vec::new();
        while let Some(block) = source.read_block(31).unwrap() {
            assert_eq!(block.start_sample, count);
            assert!(block.frames() <= 31);
            count += block.frames() as u64;
            first.extend_from_slice(&block.samples);
        }
        assert_eq!(count, 3062);
        let mut source =
            ResampledSource::new(ShortSource { next: 0 }, 44_100, 512, &Default::default())
                .unwrap();
        let mut second = Vec::new();
        while let Some(block) = source.read_block(777).unwrap() {
            second.extend_from_slice(&block.samples);
        }
        assert_eq!(
            first, second,
            "downstream pull sizes must not change sample values"
        );
        let mut source =
            ResampledSource::new(ShortSource { next: 0 }, 44_100, 512, &Default::default())
                .unwrap();
        let mut single_frames = Vec::new();
        while let Some(block) = source.read_block(1).unwrap() {
            assert_eq!(block.start_sample, single_frames.len() as u64);
            assert_eq!(block.frames(), 1);
            single_frames.extend_from_slice(&block.samples);
        }
        assert_eq!(first, single_frames);
    }

    #[test]
    fn pull_adapter_rejects_changed_formats_before_allocating_or_dividing() {
        struct ChangingSource {
            format: AudioFormat,
            next: u64,
            changed_channels: u16,
        }
        impl AudioSource for ChangingSource {
            fn format(&self) -> AudioFormat {
                self.format
            }
            fn read_block(&mut self, max: usize) -> Result<Option<PcmBlock>, AudioError> {
                let block =
                    PcmBlock::new(self.next, self.format, vec![0.25; max], &Default::default())?;
                self.next += max as u64;
                self.format.channels = self.changed_channels;
                Ok(Some(block))
            }
        }
        // Exercise invalid and otherwise valid channel changes after a real input block.
        for channels in [0, 2, u16::MAX] {
            let mut source = ResampledSource::new(
                ChangingSource {
                    format: AudioFormat {
                        sample_rate: 48_000,
                        channels: 1,
                    },
                    next: 0,
                    changed_channels: channels,
                },
                44_100,
                512,
                &Default::default(),
            )
            .unwrap();
            assert!(source.read_block(16_384).unwrap().is_some());
            assert!(matches!(
                source.read_block(16_384),
                Err(AudioError::Invalid(_))
            ));
        }
    }
}
