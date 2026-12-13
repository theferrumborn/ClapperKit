//! Versioned streaming peak-threshold transient suggestions, not musical beat inference.

use crate::{AudioError, AudioFormat, AudioLimits, PcmBlock, Rounding, SampleClock};
use rve_core::FrameRate;
use serde::Serialize;

const MAX_EVENTS: usize = 16_384;
const MAX_SAMPLE_CHANNEL_WORK: u64 = 16_000_000_000;
/// Identifies this threshold-crossing algorithm independently from the v1 FFT report.
pub const TRANSIENT_ANALYSIS_VERSION: u32 = 2;

/// Thresholds apply to the largest absolute sample among channels, before any downmix.
#[derive(Debug, Clone, Copy)]
pub struct TransientConfig {
    pub threshold: f32,
    pub release_threshold: f32,
    pub refractory_samples: u64,
    pub max_frames: u64,
    pub max_events: usize,
}

/// The first sample that crossed the threshold after rearming and the measured channel peak.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TransientEvent {
    pub sample: u64,
    pub peak: f32,
}

/// The exact signed frame-minus-sample quantization error is magnitude / denominator samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSuggestion {
    pub sample: u64,
    pub frame: u64,
    pub error_negative: bool,
    pub error_numerator: u128,
    pub error_denominator: u32,
}

impl TransientEvent {
    pub fn suggest_frame(
        self,
        clock: SampleClock,
        fps: FrameRate,
        rounding: Rounding,
    ) -> Result<FrameSuggestion, AudioError> {
        if clock.sample_rate == 0 {
            return Err(AudioError::Invalid("sample rate must be positive".into()));
        }
        let frame = clock.sample_to_frame(fps, self.sample, rounding)?;
        let frame_ticks = u128::from(frame)
            .checked_mul(u128::from(fps.denominator))
            .and_then(|n| n.checked_mul(u128::from(clock.sample_rate)))
            .ok_or(AudioError::Overflow)?;
        let sample_ticks = u128::from(self.sample) * u128::from(fps.numerator);
        Ok(FrameSuggestion {
            sample: self.sample,
            frame,
            error_negative: frame_ticks < sample_ticks,
            error_numerator: frame_ticks.abs_diff(sample_ticks),
            error_denominator: fps.numerator,
        })
    }
}

/// Stateful v2 detector with bounded work and storage; it processes samples in order.
pub struct TransientDetector {
    format: AudioFormat,
    limits: AudioLimits,
    config: TransientConfig,
    next_sample: u64,
    frames: u64,
    armed: bool,
    last_event: Option<u64>,
    total_events: u64,
    events: Vec<TransientEvent>,
}

impl TransientDetector {
    pub fn new(
        format: AudioFormat,
        start_sample: u64,
        config: TransientConfig,
        limits: &AudioLimits,
    ) -> Result<Self, AudioError> {
        format.validate(limits)?;
        let work = config.max_frames.checked_mul(u64::from(format.channels));
        if !config.threshold.is_finite()
            || !config.release_threshold.is_finite()
            || config.threshold <= 0.0
            || config.release_threshold < 0.0
            || config.release_threshold >= config.threshold
            || config.max_frames == 0
            || work.is_none_or(|n| n > MAX_SAMPLE_CHANNEL_WORK)
            || config.max_events > MAX_EVENTS
            || config.max_events > limits.max_cues
        {
            return Err(AudioError::Limit(
                "invalid transient thresholds or work/storage limits".into(),
            ));
        }
        start_sample
            .checked_add(config.max_frames)
            .ok_or(AudioError::Overflow)?;
        Ok(Self {
            format,
            limits: limits.clone(),
            config,
            next_sample: start_sample,
            frames: 0,
            armed: true,
            last_event: None,
            total_events: 0,
            events: Vec::new(),
        })
    }

    pub fn next_sample(&self) -> u64 {
        self.next_sample
    }
    pub fn events(&self) -> &[TransientEvent] {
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

    /// On cancellation the consumed prefix remains committed; resume at `next_sample()`.
    pub fn push_cancellable(
        &mut self,
        block: &PcmBlock,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), AudioError> {
        block.validate(&self.limits)?;
        if block.format != self.format || block.start_sample != self.next_sample {
            return Err(AudioError::Invalid(
                "transient blocks must be contiguous and keep their format".into(),
            ));
        }
        let block_frames = u64::try_from(block.frames()).map_err(|_| AudioError::Overflow)?;
        if self
            .frames
            .checked_add(block_frames)
            .is_none_or(|n| n > self.config.max_frames)
        {
            return Err(AudioError::Limit("transient frame budget exceeded".into()));
        }
        if cancelled() {
            return Err(AudioError::Cancelled);
        }
        for samples in block
            .samples
            .chunks_exact(usize::from(self.format.channels))
        {
            if cancelled() {
                return Err(AudioError::Cancelled);
            }
            let peak = samples
                .iter()
                .fold(0.0_f32, |peak, value| peak.max(value.abs()));
            if peak <= self.config.release_threshold {
                self.armed = true;
            }
            if self.armed && peak >= self.config.threshold {
                // Hysteresis requires a release even when a trigger falls inside the refractory gap.
                self.armed = false;
                if self
                    .last_event
                    .is_none_or(|last| self.next_sample - last >= self.config.refractory_samples)
                {
                    let event = TransientEvent {
                        sample: self.next_sample,
                        peak,
                    };
                    self.total_events = self
                        .total_events
                        .checked_add(1)
                        .ok_or(AudioError::Overflow)?;
                    if self.events.len() < self.config.max_events {
                        self.events.push(event);
                    }
                    self.last_event = Some(self.next_sample);
                }
            }
            self.next_sample = self
                .next_sample
                .checked_add(1)
                .ok_or(AudioError::Overflow)?;
            self.frames += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpectrumAnalyzer;

    fn format(channels: u16) -> AudioFormat {
        AudioFormat {
            sample_rate: 48_000,
            channels,
        }
    }
    fn config() -> TransientConfig {
        TransientConfig {
            threshold: 0.5,
            release_threshold: 0.2,
            refractory_samples: 2,
            max_frames: 1_000,
            max_events: 16,
        }
    }
    fn block(start: u64, channels: u16, samples: Vec<f32>) -> PcmBlock {
        PcmBlock::new(start, format(channels), samples, &AudioLimits::default()).unwrap()
    }

    #[test]
    fn legacy_nonoverlap_hann_loses_boundary_impulse_and_mono_cancels_antiphase() {
        let limits = AudioLimits::default();
        let mut boundary = SpectrumAnalyzer::new(48_000, 16, &limits).unwrap();
        let mut first = [0.0; 16];
        let mut second = [0.0; 16];
        second[0] = 1.0;
        assert!(!boundary.analyze_mono(&first, 0).unwrap().onset);
        assert!(!boundary.analyze_mono(&second, 16).unwrap().onset);
        first[8] = 1.0;
        assert!(
            SpectrumAnalyzer::new(48_000, 16, &limits)
                .unwrap()
                .analyze_mono(&first, 0)
                .unwrap()
                .onset
        );
        // V1's documented arithmetic channel average cancels this stereo pair.
        let stereo = [1.0_f32, -1.0];
        let mut mono = [0.0; 16];
        mono[8] = (stereo[0] + stereo[1]) / 2.0;
        assert!(
            !SpectrumAnalyzer::new(48_000, 16, &limits)
                .unwrap()
                .analyze_mono(&mono, 0)
                .unwrap()
                .onset
        );
    }

    #[test]
    fn all_legacy_window_phases_and_antiphase_are_detected_at_actual_sample() {
        for phase in 0..16 {
            let mut detector =
                TransientDetector::new(format(2), 0, config(), &AudioLimits::default()).unwrap();
            let mut samples = vec![0.0; 64];
            samples[2 * (16 + phase)] = 0.9;
            samples[2 * (16 + phase) + 1] = -0.9;
            detector.push(&block(0, 2, samples)).unwrap();
            assert_eq!(
                detector.events(),
                &[TransientEvent {
                    sample: (16 + phase) as u64,
                    peak: 0.9
                }]
            );
        }
    }

    #[test]
    fn arbitrary_chunks_hysteresis_noise_dc_and_slow_attack_have_defined_results() {
        let samples = vec![
            0.0, 0.1, -0.49, 0.5, 0.8, 0.4, 0.21, 0.19, 0.6, 0.0, 0.9, 0.0, 0.1, 0.2, 0.3, 0.4,
            0.5, 0.7,
        ];
        let limits = AudioLimits::default();
        let mut whole = TransientDetector::new(format(1), 100, config(), &limits).unwrap();
        whole.push(&block(100, 1, samples.clone())).unwrap();
        let mut chunked = TransientDetector::new(format(1), 100, config(), &limits).unwrap();
        for (index, value) in samples.into_iter().enumerate() {
            chunked
                .push(&block(100 + index as u64, 1, vec![value]))
                .unwrap();
        }
        assert_eq!(whole.events(), chunked.events());
        assert_eq!(
            whole
                .events()
                .iter()
                .map(|event| event.sample)
                .collect::<Vec<_>>(),
            vec![103, 108, 110, 116]
        );
        // Constant DC above threshold emits one crossing, not a series of beats.
        let mut dc = TransientDetector::new(format(1), 0, config(), &limits).unwrap();
        dc.push(&block(0, 1, vec![-0.7; 64])).unwrap();
        assert_eq!(dc.total_events(), 1);
        let mut silence = TransientDetector::new(format(1), 0, config(), &limits).unwrap();
        silence.push(&block(0, 1, vec![0.0; 64])).unwrap();
        assert_eq!(silence.total_events(), 0);
        // A steady oscillating tone can retrigger; threshold crossings are not beat claims.
        let mut tone = TransientDetector::new(format(1), 0, config(), &limits).unwrap();
        tone.push(&block(0, 1, vec![0.0, 0.8, 0.0, -0.8, 0.0, 0.8]))
            .unwrap();
        assert_eq!(tone.total_events(), 3);
    }

    #[test]
    fn capped_events_limits_and_partial_cancellation_are_explicit() {
        let limits = AudioLimits::default();
        let mut cfg = config();
        cfg.max_events = 1;
        let mut detector = TransientDetector::new(format(1), 0, cfg, &limits).unwrap();
        let data = vec![0.0, 0.8, 0.0, -0.8, 0.0, 0.9];
        let mut calls = 0;
        assert!(matches!(
            detector.push_cancellable(&block(0, 1, data.clone()), &mut || {
                calls += 1;
                calls == 5
            }),
            Err(AudioError::Cancelled)
        ));
        assert_eq!(detector.next_sample(), 3);
        detector.push(&block(3, 1, data[3..].to_vec())).unwrap();
        assert_eq!(detector.total_events(), 3);
        assert_eq!(detector.events().len(), 1);
        assert!(detector.truncated());
        assert!(detector.push(&block(0, 1, vec![0.])).is_err());
        let mut bad = config();
        bad.threshold = f32::NAN;
        assert!(TransientDetector::new(format(1), 0, bad, &limits).is_err());
        bad = config();
        bad.max_events = MAX_EVENTS + 1;
        assert!(TransientDetector::new(format(1), 0, bad, &limits).is_err());
        bad = config();
        bad.max_frames = MAX_SAMPLE_CHANNEL_WORK + 1;
        assert!(TransientDetector::new(format(1), 0, bad, &limits).is_err());
        let mut bounded = config();
        bounded.max_frames = 2;
        let mut exact = TransientDetector::new(format(1), 0, bounded, &limits).unwrap();
        assert!(exact.push(&block(0, 1, vec![0.0, 0.8, 0.0])).is_err());
        assert_eq!(exact.next_sample(), 0);
        exact.push(&block(0, 1, vec![0.0, 0.8])).unwrap();
        assert!(exact.push(&block(2, 1, vec![0.0])).is_err());
        assert_eq!(exact.next_sample(), 2);
    }

    #[test]
    fn fractional_frame_suggestion_keeps_exact_signed_sample_error() {
        let event = TransientEvent {
            sample: 1602,
            peak: 1.0,
        };
        let fps = FrameRate::new(30_000, 1001).unwrap();
        let result = event
            .suggest_frame(SampleClock::new(48_000).unwrap(), fps, Rounding::Nearest)
            .unwrap();
        assert_eq!(result.frame, 1);
        assert!(result.error_negative);
        assert_eq!(
            (result.error_numerator, result.error_denominator),
            (12_000, 30_000)
        );
        assert!(
            event
                .suggest_frame(SampleClock { sample_rate: 0 }, fps, Rounding::Floor)
                .is_err()
        );
    }
}
