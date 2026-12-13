//! Explicit channel matrices and sample-position fades; no hidden limiter or time accumulator.

use crate::{AudioError, AudioFormat, AudioLimits, PcmBlock};

#[derive(Debug, Clone)]
pub struct ChannelMap {
    pub weights: Vec<Vec<f32>>,
}

impl ChannelMap {
    pub fn identity(channels: u16, limits: &AudioLimits) -> Result<Self, AudioError> {
        if channels == 0 || channels > limits.max_channels {
            return Err(AudioError::Limit(
                "identity matrix channel budget invalid".into(),
            ));
        }
        Ok(Self {
            weights: (0..channels)
                .map(|output| {
                    (0..channels)
                        .map(|input| if input == output { 1.0 } else { 0.0 })
                        .collect()
                })
                .collect(),
        })
    }
    pub fn validate(&self, inputs: u16, outputs: u16) -> Result<(), AudioError> {
        if self.weights.len() != usize::from(outputs)
            || self.weights.iter().any(|row| {
                row.len() != usize::from(inputs)
                    || row
                        .iter()
                        .any(|value| !value.is_finite() || value.abs() > 16.0)
            })
        {
            return Err(AudioError::Invalid(
                "channel matrix dimensions or finite weight range invalid".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Fade {
    pub start_sample: u64,
    pub end_sample: u64,
    pub fade_in_samples: u64,
    pub fade_out_samples: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionFade {
    pub fade_in: Option<SampleRange>,
    pub fade_out: Option<SampleRange>,
}

impl Fade {
    pub fn validate(self) -> Result<(), AudioError> {
        if self.start_sample >= self.end_sample
            || self.fade_in_samples > self.end_sample - self.start_sample
            || self.fade_out_samples > self.end_sample - self.start_sample
        {
            return Err(AudioError::Invalid("fade window/length invalid".into()));
        }
        Ok(())
    }
    pub fn gain_at(self, sample: u64) -> f64 {
        if sample < self.start_sample || sample >= self.end_sample {
            return 0.0;
        }
        // Subtract integer sample positions before converting, preserving precision on long timelines.
        let fade_in = if self.fade_in_samples == 0 {
            1.0
        } else {
            ((sample - self.start_sample) as f64 / self.fade_in_samples as f64).min(1.0)
        };
        let fade_out = if self.fade_out_samples == 0 {
            1.0
        } else {
            ((self.end_sample - 1 - sample) as f64 / self.fade_out_samples as f64).min(1.0)
        };
        fade_in * fade_out
    }
}

impl TransitionFade {
    pub fn validate(self) -> Result<(), AudioError> {
        if [self.fade_in, self.fade_out]
            .into_iter()
            .flatten()
            .any(|range| range.start >= range.end)
        {
            return Err(AudioError::Invalid(
                "transition fade window must be nonempty".into(),
            ));
        }
        Ok(())
    }
    pub fn gain_at(self, sample: u64) -> f64 {
        let incoming = self.fade_in.map_or(1.0, |range| {
            if range.start >= range.end {
                return 0.0;
            }
            sample
                .saturating_sub(range.start)
                .min(range.end - range.start) as f64
                / (range.end - range.start) as f64
        });
        let outgoing = self.fade_out.map_or(1.0, |range| {
            if range.start >= range.end {
                return 0.0;
            }
            range
                .end
                .saturating_sub(sample)
                .min(range.end - range.start) as f64
                / (range.end - range.start) as f64
        });
        incoming * outgoing
    }
}

pub struct MixInput<'a> {
    pub block: &'a PcmBlock,
    pub gain: f32,
    pub fade: Fade,
    pub channel_map: &'a ChannelMap,
}

pub fn mix_block(
    format: AudioFormat,
    start_sample: u64,
    frames: usize,
    inputs: &[MixInput<'_>],
    limits: &AudioLimits,
) -> Result<PcmBlock, AudioError> {
    mix_block_with_transitions(format, start_sample, frames, inputs, None, limits)
}

// Keep the public Fade and MixInput contracts intact for existing callers.
pub(crate) fn mix_block_with_transitions(
    format: AudioFormat,
    start_sample: u64,
    frames: usize,
    inputs: &[MixInput<'_>],
    transitions: Option<&[Option<TransitionFade>]>,
    limits: &AudioLimits,
) -> Result<PcmBlock, AudioError> {
    format.validate(limits)?;
    if frames > limits.max_block_frames || inputs.len() > 256 {
        return Err(AudioError::Limit("mix block/track budget exceeded".into()));
    }
    start_sample
        .checked_add(frames as u64)
        .ok_or(AudioError::Overflow)?;
    let mut samples = vec![
        0.0;
        frames
            .checked_mul(usize::from(format.channels))
            .ok_or(AudioError::Overflow)?
    ];
    for input in inputs {
        input.block.validate(limits)?;
        input.fade.validate()?;
        input
            .channel_map
            .validate(input.block.format.channels, format.channels)?;
        if input.block.format.sample_rate != format.sample_rate
            || !input.gain.is_finite()
            || input.gain.abs() > 16.0
        {
            return Err(AudioError::Invalid(
                "mix rates or gain invalid; resample explicitly before mixing".into(),
            ));
        }
    }
    if let Some(transitions) = transitions {
        if transitions.len() != inputs.len() {
            return Err(AudioError::Invalid(
                "transition count must match mix inputs".into(),
            ));
        }
        for transition in transitions.iter().flatten() {
            transition.validate()?;
        }
    }
    for frame in 0..frames {
        let position = start_sample + frame as u64;
        for channel in 0..usize::from(format.channels) {
            let mut sum = 0.0f64;
            for (index, input) in inputs.iter().enumerate() {
                let Some(offset) = position
                    .checked_sub(input.block.start_sample)
                    .and_then(|value| usize::try_from(value).ok())
                    .filter(|offset| *offset < input.block.frames())
                else {
                    continue;
                };
                let transition = transitions
                    .and_then(|items| items[index])
                    .map_or(1.0, |fade| fade.gain_at(position));
                let gain = f64::from(input.gain) * input.fade.gain_at(position) * transition;
                for (source, weight) in input.channel_map.weights[channel].iter().enumerate() {
                    sum += f64::from(
                        input.block.samples
                            [offset * usize::from(input.block.format.channels) + source],
                    ) * f64::from(*weight)
                        * gain;
                }
            }
            let value = sum as f32;
            if !value.is_finite() {
                return Err(AudioError::Invalid("mix amplitude overflow".into()));
            }
            samples[frame * usize::from(format.channels) + channel] = value;
        }
    }
    PcmBlock::new(start_sample, format, samples, limits)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matrix_mix_and_fades_are_sample_accurate_across_block_boundaries() {
        let limits = AudioLimits::default();
        let input = PcmBlock::new(
            0,
            AudioFormat {
                sample_rate: 48_000,
                channels: 1,
            },
            vec![1.0; 8],
            &limits,
        )
        .unwrap();
        let map = ChannelMap {
            weights: vec![vec![1.0], vec![-0.5]],
        };
        let fade = Fade {
            start_sample: 0,
            end_sample: 8,
            fade_in_samples: 2,
            fade_out_samples: 2,
        };
        let mix = || MixInput {
            block: &input,
            gain: 0.5,
            fade,
            channel_map: &map,
        };
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let full = mix_block(format, 0, 8, &[mix()], &limits).unwrap();
        let a = mix_block(format, 0, 3, &[mix()], &limits).unwrap();
        let b = mix_block(format, 3, 5, &[mix()], &limits).unwrap();
        assert_eq!([a.samples, b.samples].concat(), full.samples);
        assert_eq!(&full.samples[..2], &[0.0, 0.0]);
        assert_eq!(&full.samples[4..6], &[0.5, -0.25]);
        assert_eq!(&full.samples[14..], &[0.0, 0.0]);
        assert!(mix_block(format, u64::MAX, 2, &[], &limits).is_err());
    }

    #[test]
    fn absolute_transition_windows_preserve_partial_progress_and_multiply() {
        let base = TransitionFade {
            fade_in: Some(SampleRange { start: 4, end: 12 }),
            fade_out: Some(SampleRange { start: 8, end: 16 }),
        };
        base.validate().unwrap();
        for sample in 6..14 {
            let incoming = ((sample - 4).min(8) as f64) / 8.0;
            let outgoing = ((16u64 - sample).min(8) as f64) / 8.0;
            assert_eq!(base.gain_at(sample), incoming * outgoing);
        }
        assert_eq!(base.gain_at(6), 0.25);
        let outgoing = TransitionFade {
            fade_in: None,
            fade_out: Some(SampleRange { start: 4, end: 12 }),
        };
        let incoming = TransitionFade {
            fade_in: Some(SampleRange { start: 4, end: 12 }),
            fade_out: None,
        };
        // Linear envelopes sum to unity across the whole exclusive overlap.
        for sample in 4..12 {
            assert_eq!(incoming.gain_at(sample) + outgoing.gain_at(sample), 1.0);
        }
        let invalid = TransitionFade {
            fade_in: Some(SampleRange { start: 9, end: 9 }),
            fade_out: None,
        };
        assert!(invalid.validate().is_err());
        assert_eq!(invalid.gain_at(10), 0.0);
    }
}
