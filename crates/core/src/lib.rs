//! Exact rational time and checked geometry shared by the engine's interfaces and renderers.

// Cache consumers need the actual dependency sources, including local path overrides.
#[doc(hidden)]
pub mod fingerprint_sources;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;
mod affine;
mod frame_sample;
// Clip timing is shared by media admission and renderer sampling.
pub mod clip_timeline;
pub mod math3d;
pub mod palette;
pub mod skinning;
pub mod vector;
pub use affine::{Affine2D, AffineError};
pub use frame_sample::FrameSample;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameRate {
    #[schemars(range(min = 1))]
    /// Positive numerator of the rational rate.
    pub numerator: u32,
    #[schemars(range(min = 1))]
    /// Positive denominator of the rational rate.
    pub denominator: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RationalTime {
    pub numerator: u128,
    pub denominator: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TimeError {
    #[error("frame-rate numerator and denominator must both be positive")]
    InvalidFrameRate,
    #[error("frame-sample denominator must be positive")]
    InvalidFrameSample,
    #[error("frame-sample arithmetic would precede frame zero")]
    NegativeFrameSample,
    #[error("timestamp arithmetic overflow")]
    Overflow,
    #[error("timestamp is not exactly representable in the requested timescale")]
    InexactTimescale,
}

impl FrameRate {
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, TimeError> {
        let value = Self {
            numerator,
            denominator,
        };
        value.validate()?;
        let divisor = gcd(u128::from(numerator), u128::from(denominator)) as u32;
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    pub fn validate(self) -> Result<(), TimeError> {
        if self.numerator == 0 || self.denominator == 0 {
            Err(TimeError::InvalidFrameRate)
        } else {
            Ok(())
        }
    }

    pub fn frame_timestamp(self, frame: u64) -> Result<RationalTime, TimeError> {
        self.validate()?;
        // A wide intermediate preserves every bit even at u64::MAX frames.
        let numerator = u128::from(frame)
            .checked_mul(u128::from(self.denominator))
            .ok_or(TimeError::Overflow)?;
        RationalTime::new(numerator, u128::from(self.numerator))
    }

    pub fn frame_ticks(self, frame: u64, timescale: u32) -> Result<u64, TimeError> {
        if timescale == 0 {
            return Err(TimeError::InexactTimescale);
        }
        let time = self.frame_timestamp(frame)?;
        let scaled = time
            .numerator
            .checked_mul(u128::from(timescale))
            .ok_or(TimeError::Overflow)?;
        if scaled % time.denominator != 0 {
            return Err(TimeError::InexactTimescale);
        }
        u64::try_from(scaled / time.denominator).map_err(|_| TimeError::Overflow)
    }

    pub fn frame_ticks_floor(self, frame: u64, timescale: u32) -> Result<u64, TimeError> {
        if timescale == 0 {
            return Err(TimeError::InexactTimescale);
        }
        let time = self.frame_timestamp(frame)?;
        // Floor each absolute boundary once, so adjacent audio intervals tile without drift.
        let scaled = time
            .numerator
            .checked_mul(u128::from(timescale))
            .ok_or(TimeError::Overflow)?;
        u64::try_from(scaled / time.denominator).map_err(|_| TimeError::Overflow)
    }

    pub fn sample_ticks_floor(self, sample: FrameSample, timescale: u32) -> Result<u64, TimeError> {
        let (whole, _, _) = self.sample_tick_parts(sample, timescale)?;
        u64::try_from(whole).map_err(|_| TimeError::Overflow)
    }

    /// Floor an exact frame sample into a positive rational number of ticks per second.
    ///
    /// The caller supplies the already resolved owner-local sample. The full phase can exceed
    /// u64; keep its u128 value for hashing rather than narrowing it or converting it through f64.
    pub fn sample_ticks_floor_rational(
        self,
        sample: FrameSample,
        drawing_rate_hz: FrameRate,
    ) -> Result<u128, TimeError> {
        self.validate()?;
        drawing_rate_hz.validate()?;
        let factor = u128::from(self.denominator)
            .checked_mul(u128::from(drawing_rate_hz.numerator))
            .ok_or(TimeError::Overflow)?;
        let divisor = u128::from(self.numerator)
            .checked_mul(u128::from(drawing_rate_hz.denominator))
            .ok_or(TimeError::Overflow)?;
        let absolute = u128::from(sample.whole())
            .checked_mul(factor)
            .ok_or(TimeError::Overflow)?;
        let fraction_denominator = u128::from(sample.denominator());
        // Divide the absolute term first: multiplying it by the fraction denominator could overflow.
        let fractional = (absolute % divisor)
            .checked_mul(fraction_denominator)
            .and_then(|value| {
                u128::from(sample.numerator())
                    .checked_mul(factor)?
                    .checked_add(value)
            })
            .ok_or(TimeError::Overflow)?;
        let denominator = divisor
            .checked_mul(fraction_denominator)
            .ok_or(TimeError::Overflow)?;
        // u64 whole frames and u32 rates/fractions fit every intermediate and the final u128 phase.
        (absolute / divisor)
            .checked_add(fractional / denominator)
            .ok_or(TimeError::Overflow)
    }

    pub fn sample_ticks_nearest(
        self,
        sample: FrameSample,
        timescale: u32,
    ) -> Result<u64, TimeError> {
        let (mut whole, remainder, denominator) = self.sample_tick_parts(sample, timescale)?;
        // Half-up rounding compares remainders rather than overflowing a doubled numerator.
        if remainder >= denominator - remainder {
            whole = whole.checked_add(1).ok_or(TimeError::Overflow)?;
        }
        u64::try_from(whole).map_err(|_| TimeError::Overflow)
    }

    fn sample_tick_parts(
        self,
        sample: FrameSample,
        timescale: u32,
    ) -> Result<(u128, u128, u128), TimeError> {
        self.validate()?;
        if timescale == 0 {
            return Err(TimeError::InexactTimescale);
        }
        let factor = u128::from(self.denominator) * u128::from(timescale);
        let absolute = u128::from(sample.whole())
            .checked_mul(factor)
            .ok_or(TimeError::Overflow)?;
        let divisor = u128::from(self.numerator);
        let fraction_denominator = u128::from(sample.denominator());
        // Split the huge absolute term before introducing the fraction denominator.
        let fractional = (absolute % divisor)
            .checked_mul(fraction_denominator)
            .and_then(|value| {
                u128::from(sample.numerator())
                    .checked_mul(factor)?
                    .checked_add(value)
            })
            .ok_or(TimeError::Overflow)?;
        let denominator = divisor * fraction_denominator;
        let whole = (absolute / divisor)
            .checked_add(fractional / denominator)
            .ok_or(TimeError::Overflow)?;
        Ok((whole, fractional % denominator, denominator))
    }
}

impl RationalTime {
    pub fn new(numerator: u128, denominator: u128) -> Result<Self, TimeError> {
        if denominator == 0 {
            return Err(TimeError::InvalidFrameRate);
        }
        let divisor = gcd(numerator, denominator);
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    pub fn as_seconds_f64(self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn reduction_and_exact_ticks() {
        assert_eq!(
            FrameRate::new(120, 2).unwrap(),
            FrameRate {
                numerator: 60,
                denominator: 1
            }
        );
        let fps = FrameRate::new(30_000, 1_001).unwrap();
        assert_eq!(fps.frame_ticks(1, 90_000), Ok(3_003));
        assert_eq!(fps.frame_ticks(1, 1_000), Err(TimeError::InexactTimescale));
        assert_eq!(fps.frame_ticks_floor(1, 48_000), Ok(1_601));
        assert_eq!(fps.frame_ticks_floor(30_000, 48_000), Ok(48_048_000));
        assert_eq!(FrameRate::new(0, 1), Err(TimeError::InvalidFrameRate));
        assert_eq!(FrameRate::new(1, 0), Err(TimeError::InvalidFrameRate));
        assert_eq!(
            fps.frame_ticks(u64::MAX, u32::MAX),
            Err(TimeError::InexactTimescale)
        );
        assert_eq!(
            FrameRate::new(1, u32::MAX)
                .unwrap()
                .frame_ticks(u64::MAX, 1),
            Err(TimeError::Overflow)
        );
    }

    #[test]
    fn fractional_tick_rounding_is_exact_at_ntsc_and_final_u64_boundaries() {
        let fps = FrameRate::new(30_000, 1001).unwrap();
        assert_eq!(
            fps.sample_ticks_floor(FrameSample::new(0, 1, 2).unwrap(), 48_000),
            Ok(800)
        );
        assert_eq!(
            fps.sample_ticks_nearest(FrameSample::new(0, 1, 2).unwrap(), 48_000),
            Ok(801)
        );
        assert_eq!(
            fps.sample_ticks_floor(FrameSample::new(1, 1, 4).unwrap(), 48_000),
            Ok(2002)
        );
        let one = FrameRate::new(1, 1).unwrap();
        assert_eq!(
            one.sample_ticks_floor(FrameSample::new(u64::MAX, 3, 4).unwrap(), 1),
            Ok(u64::MAX)
        );
        assert_eq!(
            one.sample_ticks_nearest(FrameSample::new(u64::MAX, 3, 4).unwrap(), 1),
            Err(TimeError::Overflow)
        );
        let unreduced = FrameRate {
            numerator: u32::MAX,
            denominator: u32::MAX,
        };
        assert_eq!(
            unreduced.sample_ticks_nearest(FrameSample::new(u64::MAX - 1, 1, 2).unwrap(), 1),
            Ok(u64::MAX)
        );
        assert_eq!(
            one.sample_ticks_floor(FrameSample::integer(0), 0),
            Err(TimeError::InexactTimescale)
        );
    }

    #[test]
    fn rational_drawing_phase_keeps_fractional_knots_at_wide_frame_positions() {
        let fps = FrameRate::new(30, 1).unwrap();
        let drawings = FrameRate::new(12, 1).unwrap();
        for whole in [2, 1_u64 << 53, u64::MAX - 3] {
            // Each whole value is 2 modulo 5; its half-frame lies exactly on the next 12 Hz knot.
            assert_eq!(whole % 5, 2);
            let preceding_phase = u128::from(whole / 5) * 2;
            for (numerator, denominator, expected) in [
                (49, 100, preceding_phase),
                (1, 2, preceding_phase + 1),
                (51, 100, preceding_phase + 1),
            ] {
                assert_eq!(
                    fps.sample_ticks_floor_rational(
                        FrameSample::new(whole, numerator, denominator).unwrap(),
                        drawings,
                    ),
                    Ok(expected)
                );
            }
        }
    }

    #[test]
    fn rational_drawing_rate_is_independent_of_output_fps_and_rate_reduction() {
        let twelve_hz = FrameRate::new(12, 1).unwrap();
        for (fps, sample) in [
            (FrameRate::new(30, 1).unwrap(), FrameSample::integer(75)),
            (FrameRate::new(60, 1).unwrap(), FrameSample::integer(150)),
            (
                FrameRate::new(30_000, 1_001).unwrap(),
                FrameSample::new(74, 926, 1_001).unwrap(),
            ),
        ] {
            // All three samples represent exactly 5/2 seconds, hence 30 drawings at 12 Hz.
            assert_eq!(fps.sample_ticks_floor_rational(sample, twelve_hz), Ok(30));
            assert_eq!(
                fps.sample_ticks_floor_rational(
                    sample,
                    FrameRate {
                        numerator: 24,
                        denominator: 2,
                    },
                ),
                Ok(30)
            );
            assert_eq!(
                fps.sample_ticks_floor_rational(sample, FrameRate::new(5, 2).unwrap()),
                Ok(6)
            );
        }
    }

    #[test]
    fn rational_drawing_phase_retains_all_u128_bits_without_a_u64_duration_limit() {
        assert_eq!(
            FrameRate::new(1, 1).unwrap().sample_ticks_floor_rational(
                FrameSample::new(u64::MAX, 3, 4).unwrap(),
                FrameRate::new(2, 1).unwrap(),
            ),
            Ok((1_u128 << 65) - 1)
        );
        assert_eq!(
            FrameRate::new(1, u32::MAX)
                .unwrap()
                .sample_ticks_floor_rational(
                    FrameSample::new(u64::MAX, u32::MAX - 1, u32::MAX).unwrap(),
                    FrameRate::new(u32::MAX, 1).unwrap(),
                ),
            // At this extreme the answer is 2^64 * (2^32 - 1)^2 - (2^32 - 1).
            Ok(0xffff_fffe_0000_0000_ffff_ffff_0000_0001_u128)
        );
    }

    #[test]
    fn rational_drawing_phase_uses_the_supplied_local_or_reversed_sample() {
        let fps = FrameRate::new(30, 1).unwrap();
        let drawings = FrameRate::new(12, 1).unwrap();
        let root = FrameSample::new(12, 1, 2).unwrap();
        let local = root.checked_sub_integer(10).unwrap();
        let reversed = local.checked_reverse_about(15).unwrap();
        assert_eq!(fps.sample_ticks_floor_rational(root, drawings), Ok(5));
        assert_eq!(fps.sample_ticks_floor_rational(local, drawings), Ok(1));
        assert_eq!(fps.sample_ticks_floor_rational(reversed, drawings), Ok(5));
        // Seeking in another order cannot alter a stateless held phase.
        for sample in [reversed, local, root, local] {
            let expected = if sample == local { 1 } else { 5 };
            assert_eq!(
                fps.sample_ticks_floor_rational(sample, drawings),
                Ok(expected)
            );
        }
    }

    #[test]
    fn rational_drawing_phase_rejects_invalid_output_and_drawing_rates() {
        let valid = FrameRate::new(30, 1).unwrap();
        let sample = FrameSample::integer(0);
        for invalid in [
            FrameRate {
                numerator: 0,
                denominator: 1,
            },
            FrameRate {
                numerator: 1,
                denominator: 0,
            },
            FrameRate {
                numerator: 0,
                denominator: 0,
            },
        ] {
            assert_eq!(
                invalid.sample_ticks_floor_rational(sample, valid),
                Err(TimeError::InvalidFrameRate)
            );
            assert_eq!(
                valid.sample_ticks_floor_rational(sample, invalid),
                Err(TimeError::InvalidFrameRate)
            );
        }
    }

    proptest! {
        #[test]
        fn rational_drawing_phase_matches_independent_bounded_fraction(
            frame in any::<u64>(), fraction in any::<u32>(), den in 1u32..=1024,
            fps_num in 1u32..=65_535, fps_den in 1u32..=65_535,
            rate_num in 1u32..=65_535, rate_den in 1u32..=65_535,
        ) {
            let remainder = fraction % den;
            let sample = FrameSample::new(frame, remainder, den).unwrap();
            // The one-shot reference is independent and bounded below 107 bits for its numerator.
            let numerator = (u128::from(frame) * u128::from(den) + u128::from(remainder))
                * u128::from(fps_den) * u128::from(rate_num);
            let denominator = u128::from(den) * u128::from(fps_num) * u128::from(rate_den);
            let fps = FrameRate { numerator: fps_num, denominator: fps_den };
            let rate = FrameRate { numerator: rate_num, denominator: rate_den };
            prop_assert_eq!(fps.sample_ticks_floor_rational(sample, rate), Ok(numerator / denominator));
        }

        #[test]
        fn rational_integer_rate_agrees_with_unchanged_legacy_floor(
            frame in any::<u64>(), fraction in any::<u32>(), den in 1u32..=1024,
            fps_num in 1u32..=u32::MAX, fps_den in 1u32..=u32::MAX,
            ticks in 1u32..=u32::MAX,
        ) {
            let fps = FrameRate { numerator: fps_num, denominator: fps_den };
            let sample = FrameSample::new(frame, fraction % den, den).unwrap();
            let wide = fps.sample_ticks_floor_rational(sample, FrameRate { numerator: ticks, denominator: 1 }).unwrap();
            let narrowed = u64::try_from(wide).map_err(|_| TimeError::Overflow);
            prop_assert_eq!(fps.sample_ticks_floor(sample, ticks), narrowed);
        }

        #[test]
        fn sampled_ticks_match_exact_bounded_reference(frame in any::<u64>(),fraction in any::<u32>(),den in 1u32..=1024,n in 1u32..=1_000_000,d in 1u32..=10_000,scale in 1u32..=48_000) {
            let sample=FrameSample::new(frame,fraction%den,den).unwrap();
            let numerator=(u128::from(frame)*u128::from(den)+u128::from(fraction%den))*u128::from(d)*u128::from(scale);
            let denominator=u128::from(n)*u128::from(den);
            let fps=FrameRate {numerator:n,denominator:d};
            let floor=u64::try_from(numerator/denominator).map_err(|_|TimeError::Overflow);
            prop_assert_eq!(fps.sample_ticks_floor(sample,scale),floor);
            let rem=numerator%denominator;
            let nearest=u64::try_from(numerator/denominator+u128::from(rem>=denominator-rem)).map_err(|_|TimeError::Overflow);
            prop_assert_eq!(fps.sample_ticks_nearest(sample,scale),nearest);
        }
        #[test]
        fn exact_rational_timestamps(frame in any::<u64>(), n in 1u32..=u32::MAX, d in 1u32..=u32::MAX) {
            let time = FrameRate::new(n, d).unwrap().frame_timestamp(frame).unwrap();
            prop_assert_eq!(time.numerator * u128::from(n), u128::from(frame) * u128::from(d) * time.denominator);
            prop_assert_eq!(gcd(time.numerator, time.denominator), 1);
        }
    }
}
