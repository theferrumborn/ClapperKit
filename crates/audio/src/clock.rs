//! Exact mappings between per-channel audio sample indices and rational video frame indices.

use crate::{AudioError, AudioLimits};
use rve_core::{FrameRate, FrameSample};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Rounding {
    Floor,
    Nearest,
}

#[derive(Debug, Clone, Copy)]
pub struct SampleClock {
    pub sample_rate: u32,
}

impl SampleClock {
    pub fn sample_position_to_sample(
        self,
        fps: FrameRate,
        sample: FrameSample,
        rounding: Rounding,
    ) -> Result<u64, AudioError> {
        if self.sample_rate == 0 {
            return Err(AudioError::Invalid("sample rate must be positive".into()));
        }
        let result = match rounding {
            Rounding::Floor => fps.sample_ticks_floor(sample, self.sample_rate),
            Rounding::Nearest => fps.sample_ticks_nearest(sample, self.sample_rate),
        };
        result.map_err(|error| match error {
            rve_core::TimeError::Overflow => AudioError::Overflow,
            other => AudioError::Invalid(other.to_string()),
        })
    }
    pub fn new(sample_rate: u32) -> Result<Self, AudioError> {
        if sample_rate == 0 {
            return Err(AudioError::Invalid("sample rate must be positive".into()));
        }
        Ok(Self { sample_rate })
    }
    pub fn frame_to_sample(
        self,
        fps: FrameRate,
        frame: u64,
        rounding: Rounding,
    ) -> Result<u64, AudioError> {
        if self.sample_rate == 0 {
            return Err(AudioError::Invalid("sample rate must be positive".into()));
        }
        fps.validate()
            .map_err(|error| AudioError::Invalid(error.to_string()))?;
        if rounding == Rounding::Floor {
            return fps
                .frame_ticks_floor(frame, self.sample_rate)
                .map_err(|error| match error {
                    rve_core::TimeError::Overflow => AudioError::Overflow,
                    other => AudioError::Invalid(other.to_string()),
                });
        }
        let numerator = u128::from(frame)
            .checked_mul(u128::from(fps.denominator))
            .and_then(|value| value.checked_mul(u128::from(self.sample_rate)))
            .ok_or(AudioError::Overflow)?;
        rounded_ratio(numerator, u128::from(fps.numerator), rounding)
    }
    pub fn sample_to_frame(
        self,
        fps: FrameRate,
        sample: u64,
        rounding: Rounding,
    ) -> Result<u64, AudioError> {
        fps.validate()
            .map_err(|error| AudioError::Invalid(error.to_string()))?;
        rounded_ratio(
            u128::from(sample) * u128::from(fps.numerator),
            u128::from(self.sample_rate) * u128::from(fps.denominator),
            rounding,
        )
    }
    /// First video frame whose timestamp is at or after the sample boundary.
    pub fn sample_to_frame_ceil(self, fps: FrameRate, sample: u64) -> Result<u64, AudioError> {
        if self.sample_rate == 0 {
            return Err(AudioError::Invalid("sample rate must be positive".into()));
        }
        fps.validate()
            .map_err(|error| AudioError::Invalid(error.to_string()))?;
        let numerator = u128::from(sample) * u128::from(fps.numerator);
        let denominator = u128::from(self.sample_rate) * u128::from(fps.denominator);
        // Round the exact ratio before narrowing to the public u64 frame domain.
        u64::try_from(numerator.div_ceil(denominator)).map_err(|_| AudioError::Overflow)
    }
    pub fn rescale(
        self,
        sample: u64,
        output_rate: u32,
        rounding: Rounding,
    ) -> Result<u64, AudioError> {
        if self.sample_rate == 0 || output_rate == 0 {
            return Err(AudioError::Invalid("sample rates must be positive".into()));
        }
        rounded_ratio(
            u128::from(sample) * u128::from(output_rate),
            u128::from(self.sample_rate),
            rounding,
        )
    }
}

fn rounded_ratio(
    numerator: u128,
    denominator: u128,
    rounding: Rounding,
) -> Result<u64, AudioError> {
    if denominator == 0 {
        return Err(AudioError::Invalid(
            "sample-clock denominator is zero".into(),
        ));
    }
    let mut result = numerator / denominator;
    let remainder = numerator % denominator;
    // Compare remainders without adding half a divisor to a near-limit numerator.
    if rounding == Rounding::Nearest && remainder >= denominator - remainder {
        result = result.checked_add(1).ok_or(AudioError::Overflow)?;
    }
    u64::try_from(result).map_err(|_| AudioError::Overflow)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordCue {
    pub text: String,
    pub start_sample: u64,
    pub end_sample: u64,
}

pub fn validate_word_cues(
    cues: &[WordCue],
    total_samples: u64,
    limits: &AudioLimits,
) -> Result<(), AudioError> {
    if cues.len() > limits.max_cues {
        return Err(AudioError::Limit("word cue count exceeded".into()));
    }
    let mut end = 0;
    let mut bytes = 0usize;
    for cue in cues {
        bytes = bytes
            .checked_add(cue.text.len())
            .ok_or(AudioError::Overflow)?;
        if cue.text.trim().is_empty()
            || cue.text.len() > 1_024
            || cue.start_sample < end
            || cue.start_sample >= cue.end_sample
            || cue.end_sample > total_samples
        {
            return Err(AudioError::Invalid("word cues require nonblank UTF-8, ordered nonoverlapping positive sample intervals within the track".into()));
        }
        end = cue.end_sample;
    }
    if bytes > limits.max_cue_text_bytes {
        return Err(AudioError::Limit(
            "word cue UTF-8 byte budget exceeded".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rational_clock_results_are_nearest_or_floor_at_extreme_boundaries() {
        // Cross-products test the returned point against its neighbors without floating time.
        fn check(
            result: Result<u64, AudioError>,
            numerator: u128,
            denominator: u128,
            rounding: Rounding,
        ) {
            match result {
                Ok(value) => {
                    let point = u128::from(value) * denominator;
                    match rounding {
                        Rounding::Floor => {
                            assert!(point <= numerator);
                            assert!(numerator - point < denominator);
                        }
                        Rounding::Nearest => {
                            let error = point.abs_diff(numerator);
                            if value > 0 {
                                // Equal-distance ties must select the later sample or frame.
                                assert!(error <= (point - denominator).abs_diff(numerator));
                            }
                            assert!(error < (point + denominator).abs_diff(numerator));
                        }
                    }
                }
                Err(AudioError::Overflow) => {
                    // Only a ratio beyond the last representable output can overflow.
                    assert!(numerator > u128::from(u64::MAX) * denominator);
                }
                Err(error) => panic!("unexpected valid-clock error: {error}"),
            }
        }

        for rate in [1, 2, 44_100, 48_000, u32::MAX] {
            let clock = SampleClock::new(rate).unwrap();
            for fps in [
                FrameRate::new(30_000, 1001).unwrap(),
                FrameRate::new(60_000, 1001).unwrap(),
                FrameRate::new(1, 1).unwrap(),
                FrameRate::new(2, 1).unwrap(),
                FrameRate::new(1, u32::MAX).unwrap(),
                FrameRate::new(u32::MAX, 1).unwrap(),
            ] {
                for position in [0, 1, 2, 1001, (1_u64 << 53) + 1, u64::MAX] {
                    for rounding in [Rounding::Floor, Rounding::Nearest] {
                        check(
                            clock.frame_to_sample(fps, position, rounding),
                            u128::from(position) * u128::from(fps.denominator) * u128::from(rate),
                            u128::from(fps.numerator),
                            rounding,
                        );
                        check(
                            clock.sample_to_frame(fps, position, rounding),
                            u128::from(position) * u128::from(fps.numerator),
                            u128::from(rate) * u128::from(fps.denominator),
                            rounding,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn ceiling_sample_clock_selects_the_first_nonanticipating_frame() {
        let clock = SampleClock::new(48_000).unwrap();
        let ntsc = FrameRate::new(30_000, 1001).unwrap();
        assert_eq!(clock.sample_to_frame_ceil(ntsc, 0).unwrap(), 0);
        assert_eq!(clock.sample_to_frame_ceil(ntsc, 1).unwrap(), 1);
        assert_eq!(clock.sample_to_frame_ceil(ntsc, 1601).unwrap(), 1);
        assert_eq!(clock.sample_to_frame_ceil(ntsc, 1602).unwrap(), 2);
        for rate in [1, 44_100, 48_000, u32::MAX] {
            for fps in [
                ntsc,
                FrameRate::new(1, u32::MAX).unwrap(),
                FrameRate::new(u32::MAX, 1).unwrap(),
            ] {
                for sample in [0, 1, 800, 1601, 1602, (1u64 << 53) + 1, u64::MAX] {
                    let numerator = u128::from(sample) * u128::from(fps.numerator);
                    let divisor = u128::from(rate) * u128::from(fps.denominator);
                    let result = SampleClock::new(rate)
                        .unwrap()
                        .sample_to_frame_ceil(fps, sample);
                    if numerator > u128::from(u64::MAX) * divisor {
                        assert!(matches!(result, Err(AudioError::Overflow)));
                    } else {
                        let frame = u128::from(result.unwrap());
                        // Cross products independently establish non-anticipation
                        // and minimality without rounding a floating timestamp.
                        assert!(frame * divisor >= numerator);
                        assert!(frame == 0 || (frame - 1) * divisor < numerator);
                    }
                }
            }
        }
        assert!(
            SampleClock { sample_rate: 0 }
                .sample_to_frame_ceil(ntsc, 1)
                .is_err()
        );
        assert!(
            clock
                .sample_to_frame_ceil(
                    FrameRate {
                        numerator: 0,
                        denominator: 1
                    },
                    1
                )
                .is_err()
        );
    }

    #[test]
    fn subframe_audio_clock_has_exact_ntsc_floor_nearest_and_high_frame_arithmetic() {
        let clock = SampleClock::new(48_000).unwrap();
        let fps = FrameRate::new(30_000, 1001).unwrap();
        assert_eq!(
            clock
                .sample_position_to_sample(fps, FrameSample::new(0, 1, 2).unwrap(), Rounding::Floor)
                .unwrap(),
            800
        );
        assert_eq!(
            clock
                .sample_position_to_sample(
                    fps,
                    FrameSample::new(0, 1, 2).unwrap(),
                    Rounding::Nearest
                )
                .unwrap(),
            801
        );
        let high = (1_u64 << 53) + 3;
        let at = FrameSample::new(high, 7, 8).unwrap();
        let numerator = (u128::from(high) * 8 + 7) * 1001 * 48_000;
        let denominator = 8 * 30_000;
        assert_eq!(
            clock
                .sample_position_to_sample(fps, at, Rounding::Floor)
                .unwrap(),
            (numerator / denominator) as u64
        );
        for frame in [0, 1, 30_000, high] {
            for rounding in [Rounding::Floor, Rounding::Nearest] {
                assert_eq!(
                    clock
                        .sample_position_to_sample(fps, FrameSample::integer(frame), rounding)
                        .unwrap(),
                    clock.frame_to_sample(fps, frame, rounding).unwrap()
                );
            }
        }
    }
    #[test]
    fn fractional_clock_has_explicit_rounding_and_no_accumulator_drift() {
        let clock = SampleClock::new(48_000).unwrap();
        let fps = FrameRate::new(60_000, 1_001).unwrap();
        assert_eq!(clock.frame_to_sample(fps, 1, Rounding::Floor).unwrap(), 800);
        assert_eq!(
            clock.frame_to_sample(fps, 1, Rounding::Nearest).unwrap(),
            801
        );
        assert_eq!(
            clock.frame_to_sample(fps, 60_000, Rounding::Floor).unwrap(),
            48_048_000
        );
        assert_eq!(
            clock
                .sample_to_frame(fps, 48_048_000, Rounding::Floor)
                .unwrap(),
            60_000
        );
        assert!(
            clock
                .frame_to_sample(
                    FrameRate::new(1, u32::MAX).unwrap(),
                    u64::MAX,
                    Rounding::Nearest
                )
                .is_err()
        );
        assert!(
            SampleClock { sample_rate: 0 }
                .sample_to_frame(fps, 1, Rounding::Floor)
                .is_err()
        );
    }
    #[test]
    fn cues_keep_utf8_and_integer_boundaries() {
        let cues = vec![
            WordCue {
                text: "Türkçe".into(),
                start_sample: 0,
                end_sample: 24_000,
            },
            WordCue {
                text: "مرحبا".into(),
                start_sample: 24_000,
                end_sample: 48_000,
            },
        ];
        assert!(validate_word_cues(&cues, 48_000, &Default::default()).is_ok());
        let mut invalid = cues;
        invalid[1].start_sample -= 1;
        assert!(validate_word_cues(&invalid, 48_000, &Default::default()).is_err());
    }
}
