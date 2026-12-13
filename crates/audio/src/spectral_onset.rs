//! Bounded overlapping spectral-flux suggestions; these are not a beat grid.

use crate::{AudioError, AudioFormat, AudioLimits, PcmBlock};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use serde::Serialize;
use std::{collections::VecDeque, sync::Arc};

const MAX_EVENTS: usize = 16_384;
const MAX_WORK: u64 = 2_000_000_000;
pub const SPECTRAL_ONSET_VERSION: u32 = 3;

#[derive(Debug, Clone, Copy)]
pub struct SpectralOnsetConfig {
    pub fft_size: usize,
    pub threshold: f64,
    pub refractory_samples: u64,
    pub max_frames: u64,
    pub max_events: usize,
}

/// A window-center suggestion, not a sample-exact onset or a musical beat.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SpectralOnset {
    pub sample: u64,
    pub strength: f64,
}

/// Select local maxima from a bounded ordered list of window-center suggestions.
///
/// A suggestion is selected if no stronger suggestion lies within `radius_samples`.
/// Equal-strength plateaus retain their earliest suggestion. This operates only on
/// the supplied list, so callers must disclose truncated or refractory-filtered input.
pub fn spectral_local_peaks(
    events: &[SpectralOnset],
    radius_samples: u64,
) -> Result<Vec<SpectralOnset>, AudioError> {
    if events.len() > MAX_EVENTS
        || events
            .iter()
            .any(|event| !event.strength.is_finite() || event.strength < 0.0)
        || events
            .windows(2)
            .any(|pair| pair[0].sample >= pair[1].sample)
    {
        return Err(AudioError::Invalid(
            "spectral peaks require ordered, finite bounded events".into(),
        ));
    }
    let mut window: VecDeque<usize> = VecDeque::new();
    let mut right = 0usize;
    let mut peaks = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let end = event.sample.saturating_add(radius_samples);
        while right < events.len() && events[right].sample <= end {
            // Retain equal entries so the oldest plateau sample wins deterministically.
            while window
                .back()
                .is_some_and(|&old| events[old].strength < events[right].strength)
            {
                window.pop_back();
            }
            window.push_back(right);
            right += 1;
        }
        let start = event.sample.saturating_sub(radius_samples);
        while window
            .front()
            .is_some_and(|&old| events[old].sample < start)
        {
            window.pop_front();
        }
        if window.front() == Some(&index) {
            peaks.push(*event);
        }
    }
    Ok(peaks)
}

pub struct SpectralOnsetDetector {
    format: AudioFormat,
    limits: AudioLimits,
    config: SpectralOnsetConfig,
    fft: Arc<dyn Fft<f32>>,
    buffer: Vec<Complex32>,
    scratch: Vec<Complex32>,
    window: Vec<f32>,
    window_sum: f32,
    ring: Vec<f32>,
    previous: Vec<f32>,
    start: u64,
    frames: u64,
    pending: usize,
    position: usize,
    windows: u64,
    last_event: Option<u64>,
    total_events: u64,
    events: Vec<SpectralOnset>,
    finished: bool,
    failed: bool,
}

impl SpectralOnsetDetector {
    pub fn new(
        format: AudioFormat,
        start: u64,
        config: SpectralOnsetConfig,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        format.validate(limits)?;
        let n = config.fft_size;
        if !(16..=limits.max_fft_size.min(8192)).contains(&n)
            || !n.is_power_of_two()
            || !config.threshold.is_finite()
            || config.threshold <= 0.0
            || config.max_frames == 0
            || config.max_events > MAX_EVENTS
            || config.max_events > limits.max_cues
        {
            return Err(AudioError::Limit(
                "invalid spectral onset configuration".into(),
            ));
        }
        start
            .checked_add(config.max_frames)
            .ok_or(AudioError::Overflow)?;
        // Bound FFT and channel work before allocating the detector or consuming audio.
        let windows = config.max_frames / (n as u64 / 2) + 2;
        let channels = u64::from(format.channels);
        let work = windows
            .checked_mul(n as u64)
            .and_then(|v| v.checked_mul(channels))
            .and_then(|v| v.checked_mul(u64::from(n.ilog2())))
            .and_then(|v| v.checked_add(config.max_frames.checked_mul(channels)?))
            .ok_or(AudioError::Overflow)?;
        if work > MAX_WORK {
            return Err(AudioError::Limit("spectral onset work budget".into()));
        }
        let fft = FftPlanner::<f32>::new().plan_fft_forward(n);
        let window: Vec<f32> = (0..n)
            .map(|i| {
                (0.5 - 0.5 * libm::cos(std::f64::consts::TAU * i as f64 / (n - 1) as f64)) as f32
            })
            .collect();
        let window_sum = window.iter().sum();
        Ok(Self {
            format,
            limits: limits.clone(),
            config,
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            buffer: vec![Complex32::default(); n],
            window,
            window_sum,
            ring: vec![0.0; n * usize::from(format.channels)],
            previous: vec![0.0; (n / 2 + 1) * usize::from(format.channels)],
            start,
            frames: 0,
            pending: 0,
            position: n / 2,
            windows: 0,
            last_event: None,
            total_events: 0,
            events: Vec::new(),
            finished: false,
            failed: false,
        })
    }
    pub fn next_sample(&self) -> u64 {
        self.start + self.frames
    }
    pub fn events(&self) -> &[SpectralOnset] {
        &self.events
    }
    pub fn total_events(&self) -> u64 {
        self.total_events
    }
    pub fn truncated(&self) -> bool {
        self.total_events > self.events.len() as u64
    }
    pub fn push(&mut self, block: &PcmBlock) -> Result<(), AudioError> {
        self.push_cancellable(block, &mut || false)
    }
    /// Cancellation retains the completed prefix; resume at `next_sample()`.
    pub fn push_cancellable(
        &mut self,
        block: &PcmBlock,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), AudioError> {
        if self.finished || self.failed {
            return Err(AudioError::Invalid("spectral detector is closed".into()));
        }
        block.validate(&self.limits)?;
        if block.format != self.format || block.start_sample != self.next_sample() {
            return Err(AudioError::Invalid(
                "spectral blocks must be contiguous and keep their format".into(),
            ));
        }
        if self
            .frames
            .checked_add(block.frames() as u64)
            .is_none_or(|n| n > self.config.max_frames)
        {
            return Err(AudioError::Limit("spectral frame budget exceeded".into()));
        }
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        let channels = usize::from(self.format.channels);
        for samples in block.samples.chunks_exact(channels) {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            for (ch, sample) in samples.iter().enumerate() {
                self.ring[ch * self.config.fft_size + self.position] = *sample;
            }
            self.position = (self.position + 1) % self.config.fft_size;
            self.frames += 1;
            self.pending += 1;
            if self.pending == self.config.fft_size / 2 {
                self.pending = 0;
                if let Err(error) = self.evaluate() {
                    self.failed = true;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    /// Zero-pad the tail to evaluate the final overlapping window exactly once.
    pub fn finish(&mut self) -> Result<(), AudioError> {
        if self.finished || self.failed {
            return Err(AudioError::Invalid("spectral detector is closed".into()));
        }
        if self.frames != 0 {
            let n = self.config.fft_size;
            for _ in 0..n / 2 {
                for ch in 0..usize::from(self.format.channels) {
                    self.ring[ch * n + self.position] = 0.0;
                }
                self.position = (self.position + 1) % n;
                self.pending += 1;
                if self.pending == n / 2 {
                    self.pending = 0;
                    if let Err(error) = self.evaluate() {
                        self.failed = true;
                        return Err(error);
                    }
                }
            }
        }
        self.finished = true;
        Ok(())
    }
    fn evaluate(&mut self) -> Result<(), AudioError> {
        let n = self.config.fft_size;
        let bins = n / 2 + 1;
        let mut strength = 0.0_f64;
        for ch in 0..usize::from(self.format.channels) {
            for i in 0..n {
                self.buffer[i] = Complex32::new(
                    self.ring[ch * n + (self.position + i) % n] * self.window[i],
                    0.0,
                );
            }
            self.fft
                .process_with_scratch(&mut self.buffer, &mut self.scratch);
            let mut flux = 0.0_f64;
            for bin in 0..bins {
                let magnitude =
                    libm::hypotf(self.buffer[bin].re, self.buffer[bin].im) / self.window_sum;
                if !magnitude.is_finite() {
                    return Err(AudioError::Invalid("spectral magnitude overflow".into()));
                }
                let previous = &mut self.previous[ch * bins + bin];
                flux += f64::from((magnitude - *previous).max(0.0));
                *previous = magnitude;
            }
            strength = strength.max(flux / bins as f64);
        }
        // Initial half-window is zero padded; clamp the final center into the observed prefix.
        let relative = self
            .windows
            .checked_mul((n / 2) as u64)
            .ok_or(AudioError::Overflow)?
            .min(self.frames - 1);
        let sample = self
            .start
            .checked_add(relative)
            .ok_or(AudioError::Overflow)?;
        self.windows = self.windows.checked_add(1).ok_or(AudioError::Overflow)?;
        if strength >= self.config.threshold
            && self
                .last_event
                .is_none_or(|last| sample.saturating_sub(last) >= self.config.refractory_samples)
        {
            self.total_events = self
                .total_events
                .checked_add(1)
                .ok_or(AudioError::Overflow)?;
            if self.events.len() < self.config.max_events {
                self.events.push(SpectralOnset { sample, strength });
            }
            self.last_event = Some(sample);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rounding, SampleClock, TransientEvent};
    use rve_core::FrameRate;

    #[test]
    fn local_peaks_match_a_direct_window_oracle_with_ties_and_large_clocks() {
        let mut state = 7u64;
        for radius in [0, 1, 9, 17, u64::MAX] {
            let events: Vec<_> = (0..200)
                .map(|i| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    SpectralOnset {
                        sample: u64::MAX - 1000 + i * 4,
                        strength: ((state >> 32) % 7) as f64,
                    }
                })
                .collect();
            let reference: Vec<_> = events
                .iter()
                .enumerate()
                .filter(|(i, event)| {
                    !events.iter().enumerate().any(|(j, other)| {
                        other.sample.abs_diff(event.sample) <= radius
                            && (other.strength > event.strength
                                || (other.strength == event.strength && j < *i))
                    })
                })
                .map(|(_, event)| *event)
                .collect();
            assert_eq!(spectral_local_peaks(&events, radius).unwrap(), reference);
        }
        assert!(
            spectral_local_peaks(
                &[SpectralOnset {
                    sample: 1,
                    strength: f64::NAN
                }],
                1
            )
            .is_err()
        );
        assert!(
            spectral_local_peaks(
                &[SpectralOnset {
                    sample: 2,
                    strength: 1.0
                }; 2],
                1
            )
            .is_err()
        );
    }

    fn cfg() -> SpectralOnsetConfig {
        SpectralOnsetConfig {
            fft_size: 16,
            threshold: 0.0001,
            refractory_samples: 16,
            max_frames: 256,
            max_events: 64,
        }
    }
    fn run(samples: &[f32], channels: u16, chunk: usize) -> SpectralOnsetDetector {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels,
        };
        let mut detector = SpectralOnsetDetector::new(format, 0, cfg(), &limits).unwrap();
        for (index, part) in samples.chunks(chunk * channels as usize).enumerate() {
            let block =
                PcmBlock::new((index * chunk) as u64, format, part.to_vec(), &limits).unwrap();
            detector.push(&block).unwrap();
        }
        detector.finish().unwrap();
        detector
    }

    #[test]
    fn every_window_phase_and_antiphase_stereo_are_detected() {
        for phase in 0..16 {
            let mut mono = vec![0.0; 64];
            mono[16 + phase] = 1.0;
            let observed = run(&mono, 1, 7);
            assert!(!observed.events().is_empty(), "phase {phase}");
            let mut stereo = vec![0.0; 128];
            stereo[2 * (16 + phase)] = 1.0;
            stereo[2 * (16 + phase) + 1] = -1.0;
            let opposite = run(&stereo, 2, 5);
            assert_eq!(observed.events(), opposite.events());
        }
    }

    #[test]
    fn chunking_tail_silence_dc_and_threshold_are_explicit() {
        let silence = vec![0.0; 55];
        assert!(run(&silence, 1, 3).events().is_empty());
        let mut impulses = silence;
        impulses[0] = 0.8;
        impulses[16] = 0.9;
        impulses[54] = 1.0;
        let whole = run(&impulses, 1, 55);
        let pieces = run(&impulses, 1, 1);
        assert_eq!(whole.events(), pieces.events());
        assert!(whole.events().iter().any(|event| event.sample >= 48));
        assert!(run(&[0.2; 55], 1, 8).events().len() <= 2);
        let mut tiny = vec![0.0; 32];
        tiny[16] = 1e-8;
        assert!(run(&tiny, 1, 8).events().is_empty());
    }

    #[test]
    fn bounded_cancel_resume_caps_and_fractional_clock() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut bad = cfg();
        bad.max_frames = u64::MAX;
        assert!(SpectralOnsetDetector::new(format, 0, bad, &limits).is_err());
        let mut c = cfg();
        c.max_events = 0;
        c.refractory_samples = 0;
        let mut detector = SpectralOnsetDetector::new(format, 0, c, &limits).unwrap();
        let mut samples = vec![0.0; 48];
        samples[16] = 1.0;
        let block = PcmBlock::new(0, format, samples.clone(), &limits).unwrap();
        let mut calls = 0;
        assert!(matches!(
            detector.push_cancellable(&block, &mut || {
                calls += 1;
                calls == 15
            }),
            Err(AudioError::Cancelled)
        ));
        let next = detector.next_sample() as usize;
        let rest = PcmBlock::new(next as u64, format, samples[next..].to_vec(), &limits).unwrap();
        detector.push(&rest).unwrap();
        detector.finish().unwrap();
        assert!(
            detector.total_events() > 0 && detector.events().is_empty() && detector.truncated()
        );
        let event = TransientEvent {
            sample: 1602,
            peak: 1.0,
        };
        let fps = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        let frame = event
            .suggest_frame(SampleClock::new(48_000).unwrap(), fps, Rounding::Nearest)
            .unwrap();
        assert_eq!(frame.frame, 1);
        assert_eq!(
            (
                frame.error_negative,
                frame.error_numerator,
                frame.error_denominator
            ),
            (true, 12_000, 30_000)
        );
    }

    #[test]
    fn refractory_and_threshold_negative_controls_are_deterministic() {
        let limits = AudioLimits::default();
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 1,
        };
        let mut samples = vec![0.0; 64];
        samples[8] = 1.0;
        samples[40] = 1.0;
        let block = PcmBlock::new(0, format, samples, &limits).unwrap();
        let mut disabled = cfg();
        disabled.threshold = 1e9;
        let mut detector = SpectralOnsetDetector::new(format, 0, disabled, &limits).unwrap();
        detector.push(&block).unwrap();
        detector.finish().unwrap();
        assert_eq!(detector.total_events(), 0);
        let mut enabled = cfg();
        enabled.refractory_samples = 64;
        let mut detector = SpectralOnsetDetector::new(format, 0, enabled, &limits).unwrap();
        detector.push(&block).unwrap();
        detector.finish().unwrap();
        assert_eq!(detector.total_events(), 1);
    }
}
