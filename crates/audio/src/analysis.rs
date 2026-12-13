//! Bounded waveform/FFT features and an explicitly heuristic onset-interval beat estimator.

use crate::{AudioError, AudioLimits, PcmBlock};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use serde::Serialize;
use std::{collections::VecDeque, sync::Arc};

#[derive(Debug, Clone, Serialize)]
pub struct WaveformStats {
    pub frames: usize,
    pub rms: Vec<f64>,
    pub peak: Vec<f32>,
}

pub fn waveform(block: &PcmBlock, limits: &AudioLimits) -> Result<WaveformStats, AudioError> {
    block.validate(limits)?;
    let channels = usize::from(block.format.channels);
    let mut rms = vec![0.0f64; channels];
    let mut peak = vec![0.0f32; channels];
    for frame in block.samples.chunks_exact(channels) {
        for (channel, sample) in frame.iter().enumerate() {
            rms[channel] += f64::from(*sample).powi(2);
            peak[channel] = peak[channel].max(sample.abs());
        }
    }
    if block.frames() != 0 {
        for value in &mut rms {
            *value = libm::sqrt(*value / block.frames() as f64);
        }
    }
    Ok(WaveformStats {
        frames: block.frames(),
        rms,
        peak,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct SpectralFrame {
    pub start_sample: u64,
    pub peak_frequency_hz: f64,
    pub peak_magnitude: f32,
    pub centroid_hz: f64,
    pub spectral_flux: f64,
    pub onset: bool,
}

pub struct SpectrumAnalyzer {
    rate: u32,
    size: usize,
    fft: Arc<dyn Fft<f32>>,
    buffer: Vec<Complex32>,
    scratch: Vec<Complex32>,
    previous: Vec<f32>,
    window: Vec<f32>,
    window_sum: f32,
    average_flux: f64,
    last_start: Option<u64>,
    last_onset: Option<u64>,
}

impl SpectrumAnalyzer {
    pub fn new(sample_rate: u32, size: usize, limits: &AudioLimits) -> Result<Self, AudioError> {
        if sample_rate == 0
            || sample_rate > limits.max_sample_rate
            || !(16..=limits.max_fft_size).contains(&size)
            || !size.is_power_of_two()
        {
            return Err(AudioError::Limit(
                "FFT requires bounded positive sample rate and power-of-two size >=16".into(),
            ));
        }
        let fft = FftPlanner::<f32>::new().plan_fft_forward(size);
        let window: Vec<f32> = (0..size)
            .map(|index| {
                (0.5 - 0.5 * libm::cos(std::f64::consts::TAU * index as f64 / (size - 1) as f64))
                    as f32
            })
            .collect();
        let window_sum = window.iter().sum();
        Ok(Self {
            rate: sample_rate,
            size,
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            buffer: vec![Complex32::default(); size],
            previous: vec![0.0; size / 2 + 1],
            window,
            window_sum,
            average_flux: 0.0,
            last_start: None,
            last_onset: None,
        })
    }
    /// Rejects invalid or overflowing windows without advancing the spectral history.
    pub fn analyze_mono(
        &mut self,
        samples: &[f32],
        start_sample: u64,
    ) -> Result<SpectralFrame, AudioError> {
        if samples.is_empty()
            || samples.len() > self.size
            || samples.iter().any(|value| !value.is_finite())
            || self.last_start.is_some_and(|last| start_sample <= last)
        {
            return Err(AudioError::Invalid(
                "FFT samples must be finite, bounded and in increasing time order".into(),
            ));
        }
        start_sample
            .checked_add(samples.len() as u64)
            .ok_or(AudioError::Overflow)?;
        for (index, value) in self.buffer.iter_mut().enumerate() {
            *value = Complex32::new(
                samples.get(index).copied().unwrap_or(0.0) * self.window[index],
                0.0,
            );
        }
        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);
        let mut peak = (0, 0.0f32);
        let (mut energy, mut weighted, mut flux) = (0.0f64, 0.0f64, 0.0f64);
        for (bin, previous) in self.previous.iter().enumerate() {
            let normalization = if bin == 0 || bin == self.size / 2 {
                1.0
            } else {
                2.0
            } / self.window_sum;
            let magnitude = libm::hypotf(self.buffer[bin].re, self.buffer[bin].im) * normalization;
            if !magnitude.is_finite() {
                return Err(AudioError::Invalid("FFT magnitude overflow".into()));
            }
            if magnitude > peak.1 {
                peak = (bin, magnitude);
            }
            energy += f64::from(magnitude);
            weighted += f64::from(magnitude) * bin as f64 * f64::from(self.rate) / self.size as f64;
            flux += f64::from((magnitude - *previous).max(0.0));
            // Stage magnitudes in the now-consumed FFT buffer until every bin is valid.
            self.buffer[bin].re = magnitude;
        }
        // An overflow rejects the entire window without corrupting the next comparison.
        for (previous, staged) in self.previous.iter_mut().zip(&self.buffer) {
            *previous = staged.re;
        }
        flux /= self.previous.len() as f64;
        let onset = flux > (2.0 * self.average_flux).max(1e-5)
            && self
                .last_onset
                .is_none_or(|last| start_sample.saturating_sub(last) >= u64::from(self.rate) / 8);
        self.average_flux = 0.9 * self.average_flux + 0.1 * flux;
        self.last_start = Some(start_sample);
        if onset {
            self.last_onset = Some(start_sample);
        }
        Ok(SpectralFrame {
            start_sample,
            peak_frequency_hz: peak.0 as f64 * f64::from(self.rate) / self.size as f64,
            peak_magnitude: peak.1,
            centroid_hz: if energy > 0.0 { weighted / energy } else { 0.0 },
            spectral_flux: flux,
            onset,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BeatEstimate {
    pub bpm: f64,
    pub confidence: f64,
    pub interval_samples: u64,
    pub intervals: usize,
}

pub struct BeatEstimator {
    rate: u32,
    onsets: VecDeque<u64>,
}

impl BeatEstimator {
    pub fn new(sample_rate: u32) -> Result<Self, AudioError> {
        if sample_rate == 0 {
            return Err(AudioError::Invalid(
                "beat sample rate must be positive".into(),
            ));
        }
        Ok(Self {
            rate: sample_rate,
            onsets: VecDeque::with_capacity(64),
        })
    }
    pub fn push_onset(&mut self, sample: u64) -> Result<(), AudioError> {
        if self.onsets.back().is_some_and(|last| sample <= *last) {
            return Err(AudioError::Invalid(
                "onset sample indices must increase".into(),
            ));
        }
        if self.onsets.len() == 64 {
            self.onsets.pop_front();
        }
        self.onsets.push_back(sample);
        Ok(())
    }
    pub fn estimate(&self) -> Option<BeatEstimate> {
        // A median anchors outlier rejection; the inlier mean reduces window quantization bias.
        let mut intervals: Vec<u64> = self
            .onsets
            .iter()
            .zip(self.onsets.iter().skip(1))
            .map(|(a, b)| b - a)
            // Round up so an indivisible sample rate cannot admit a tempo above 240 BPM.
            .filter(|delta| {
                *delta >= u64::from(self.rate).div_ceil(4) && *delta <= u64::from(self.rate)
            })
            .collect();
        if intervals.len() < 3 {
            return None;
        }
        intervals.sort_unstable();
        let median = intervals[intervals.len() / 2];
        let inliers: Vec<u64> = intervals
            .iter()
            .filter(|value| value.abs_diff(median) <= median / 10)
            .copied()
            .collect();
        // At most 63 bounded intervals are retained, and the sum is exact before conversion.
        let total: u128 = inliers.iter().map(|value| u128::from(*value)).sum();
        let count = inliers.len() as u128;
        let rounded_interval = ((total + count / 2) / count) as u64;
        Some(BeatEstimate {
            bpm: 60.0 * f64::from(self.rate) * inliers.len() as f64 / total as f64,
            confidence: inliers.len() as f64 / intervals.len() as f64,
            interval_samples: rounded_interval,
            intervals: intervals.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AudioFormat;
    #[test]
    fn tone_peak_and_rms_match_numeric_reference() {
        let limits = AudioLimits::default();
        let samples: Vec<f32> = (0..2048)
            .map(|index| (std::f64::consts::TAU * 1500.0 * index as f64 / 48_000.0).sin() as f32)
            .collect();
        let block = PcmBlock::new(
            0,
            AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            samples.clone(),
            &limits,
        )
        .unwrap();
        let stats = waveform(&block, &limits).unwrap();
        assert!((stats.rms[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        let mut analyzer = SpectrumAnalyzer::new(48_000, 2048, &limits).unwrap();
        let spectrum = analyzer.analyze_mono(&samples, 0).unwrap();
        assert_eq!(spectrum.peak_frequency_hz, 1500.0);
        assert!((spectrum.peak_magnitude - 1.0).abs() < 0.001);
        assert!(analyzer.analyze_mono(&[f32::NAN], 2048).is_err());
    }
    #[test]
    fn novelty_detects_attack_and_beat_hypothesis_is_bounded() {
        let mut analyzer = SpectrumAnalyzer::new(48_000, 1024, &Default::default()).unwrap();
        assert!(!analyzer.analyze_mono(&[0.0; 1024], 0).unwrap().onset);
        let mut attack = vec![0.0; 1024];
        attack[512] = 1.0;
        assert!(analyzer.analyze_mono(&attack, 24_000).unwrap().onset);
        let mut beat = BeatEstimator::new(48_000).unwrap();
        for index in 0..100 {
            beat.push_onset(index * 24_000).unwrap();
        }
        let estimate = beat.estimate().unwrap();
        assert_eq!(estimate.bpm, 120.0);
        assert_eq!(estimate.confidence, 1.0);
        assert_eq!(estimate.intervals, 63);
    }

    #[test]
    fn quantized_regular_attacks_use_the_long_run_average() {
        // Independent grid quantization simulates nonoverlapping FFT window timestamps.
        for bpm in [90_u64, 120, 160, 180] {
            let rate = 44_100_u64;
            let mut estimator = BeatEstimator::new(rate as u32).unwrap();
            for beat in 0..20_u64 {
                let exact = beat * 60 * rate / bpm;
                estimator.push_onset(exact / 1024 * 1024).unwrap();
            }
            let result = estimator.estimate().unwrap();
            assert!((result.bpm - bpm as f64).abs() < 0.5, "{bpm}: {result:?}");
            assert_eq!(result.intervals, 19);
            assert_eq!(result.confidence, 1.0);
        }
    }

    #[test]
    fn beat_interval_respects_bpm_bounds_for_nondivisible_sample_rates() {
        // A non-divisible rate makes floor(rate / 4) exceed the 240 BPM limit.
        for rate in [44_101_u32, 48_001, 48_002, 48_003] {
            let floor = u64::from(rate) / 4;
            let mut too_fast = BeatEstimator::new(rate).unwrap();
            let mut at_bound = BeatEstimator::new(rate).unwrap();
            for n in 0..4_u64 {
                too_fast.push_onset(n * floor).unwrap();
                at_bound.push_onset(n * (floor + 1)).unwrap();
            }
            assert!(too_fast.estimate().is_none(), "rate {rate}");
            let estimate = at_bound.estimate().unwrap();
            assert!((60.0..=240.0).contains(&estimate.bpm));
            assert_eq!(estimate.interval_samples, floor + 1);
        }
        // An exactly divisible rate still admits the exact 240 BPM boundary.
        let mut exact = BeatEstimator::new(48_000).unwrap();
        for n in 0..4_u64 {
            exact.push_onset(n * 12_000).unwrap();
        }
        assert_eq!(exact.estimate().unwrap().bpm, 240.0);
        // The lower bound includes one second and excludes any longer interval.
        let mut slow_boundary = BeatEstimator::new(48_001).unwrap();
        let mut too_slow = BeatEstimator::new(48_001).unwrap();
        for n in 0..4_u64 {
            slow_boundary.push_onset(n * 48_001).unwrap();
            too_slow.push_onset(n * 48_002).unwrap();
        }
        assert_eq!(slow_boundary.estimate().unwrap().bpm, 60.0);
        assert!(too_slow.estimate().is_none());
    }

    #[test]
    fn synthetic_tone_and_attacks_flow_through_fft_to_tempo() {
        // Generate attack timing from rational sample positions, independently of the FFT hop.
        let rate = 44_100_u64;
        for target_bpm in [90_u64, 120, 160, 180] {
            let mut analyzer =
                SpectrumAnalyzer::new(rate as u32, 1024, &Default::default()).unwrap();
            let mut estimator = BeatEstimator::new(rate as u32).unwrap();
            let mut buffer = [0.0_f32; 1024];
            for window in 0..(rate * 12 / 1024) {
                let start = window * 1024;
                for (offset, value) in buffer.iter_mut().enumerate() {
                    let sample = start + offset as u64;
                    let time = sample as f64 / rate as f64;
                    let phase = (sample * target_bpm) % (60 * rate);
                    let since_attack = phase as f64 / (target_bpm * rate) as f64;
                    *value = (0.12 * libm::sin(std::f64::consts::TAU * 440.0 * time)
                        + 0.5
                            * libm::exp(-95.0 * since_attack)
                            * libm::sin(std::f64::consts::TAU * 2100.0 * time))
                        as f32;
                }
                let frame = analyzer.analyze_mono(&buffer, start).unwrap();
                if frame.onset {
                    estimator.push_onset(frame.start_sample).unwrap();
                }
            }
            let result = estimator.estimate().unwrap();
            assert!(
                (result.bpm - target_bpm as f64).abs() < 0.7,
                "{target_bpm}: {result:?}"
            );
        }
    }

    #[test]
    fn outliers_do_not_pull_the_tempo_and_high_indices_do_not_overflow() {
        let mut estimator = BeatEstimator::new(48_000).unwrap();
        let mut sample = u64::MAX - 400_000;
        estimator.push_onset(sample).unwrap();
        for interval in [24_000, 24_000, 24_000, 32_000, 24_000, 24_000] {
            sample += interval;
            estimator.push_onset(sample).unwrap();
        }
        let result = estimator.estimate().unwrap();
        assert_eq!(result.bpm, 120.0);
        assert_eq!(result.interval_samples, 24_000);
        assert_eq!(result.intervals, 6);
        assert_eq!(result.confidence, 5.0 / 6.0);
        assert!(estimator.push_onset(sample).is_err());
    }

    #[test]
    fn rejected_overflow_does_not_change_the_next_spectral_result() {
        let mut retried = SpectrumAnalyzer::new(48_000, 1024, &Default::default()).unwrap();
        let mut reference = SpectrumAnalyzer::new(48_000, 1024, &Default::default()).unwrap();
        let warmup: Vec<f32> = (0..1024)
            .map(|i| (std::f64::consts::TAU * 12.0 * i as f64 / 1024.0).sin() as f32)
            .collect();
        retried.analyze_mono(&warmup, 0).unwrap();
        reference.analyze_mono(&warmup, 0).unwrap();
        // Finite near-Nyquist input overflows later FFT bins after earlier bins were visited.
        let extreme: Vec<f32> = (0..1024)
            .map(|i| if i % 2 == 0 { 1e36 } else { -1e36 })
            .collect();
        assert!(retried.analyze_mono(&extreme, 1024).is_err());
        let actual = retried.analyze_mono(&warmup, 1024).unwrap();
        let expected = reference.analyze_mono(&warmup, 1024).unwrap();
        assert_eq!(actual.spectral_flux, expected.spectral_flux);
        assert_eq!(actual.onset, expected.onset);
    }
}
