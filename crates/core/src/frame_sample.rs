//! Canonical frame-domain fractions keep absolute clocks out of floating-point arithmetic.
use crate::TimeError;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    num::{NonZeroU32, NonZeroU64},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct FrameSample {
    whole: u64,
    numerator: u32,
    denominator: NonZeroU32,
}

impl FrameSample {
    pub const fn integer(whole: u64) -> Self {
        Self {
            whole,
            numerator: 0,
            denominator: NonZeroU32::MIN,
        }
    }

    pub fn new(whole: u64, numerator: u32, denominator: u32) -> Result<Self, TimeError> {
        if denominator == 0 {
            return Err(TimeError::InvalidFrameSample);
        }
        let carry = numerator / denominator;
        let whole = whole
            .checked_add(u64::from(carry))
            .ok_or(TimeError::Overflow)?;
        Self::wide_fraction(
            whole,
            u128::from(numerator % denominator),
            u128::from(denominator),
        )
    }

    fn wide_fraction(whole: u64, numerator: u128, denominator: u128) -> Result<Self, TimeError> {
        if numerator == 0 {
            return Ok(Self::integer(whole));
        }
        let divisor = crate::gcd(numerator, denominator);
        let numerator = u32::try_from(numerator / divisor).map_err(|_| TimeError::Overflow)?;
        let denominator = u32::try_from(denominator / divisor).map_err(|_| TimeError::Overflow)?;
        Ok(Self {
            whole,
            numerator,
            denominator: NonZeroU32::new(denominator).ok_or(TimeError::InvalidFrameSample)?,
        })
    }

    pub const fn whole(self) -> u64 {
        self.whole
    }
    pub const fn floor(self) -> u64 {
        self.whole
    }
    pub const fn numerator(self) -> u32 {
        self.numerator
    }
    pub const fn denominator(self) -> u32 {
        self.denominator.get()
    }
    pub const fn fraction(self) -> (u32, u32) {
        (self.numerator, self.denominator.get())
    }
    pub const fn is_integral(self) -> bool {
        self.numerator == 0
    }

    pub fn checked_add_integer(self, frames: u64) -> Result<Self, TimeError> {
        Ok(Self {
            whole: self.whole.checked_add(frames).ok_or(TimeError::Overflow)?,
            ..self
        })
    }

    /// Scale an absolute or relative sample by an exact nonnegative rational rate.
    pub fn checked_scale_ratio(self, numerator: u32, denominator: u32) -> Result<Self, TimeError> {
        if denominator == 0 {
            return Err(TimeError::InvalidFrameSample);
        }
        // Wide integer arithmetic avoids converting long-running clocks through f64.
        let source =
            u128::from(self.whole) * u128::from(self.denominator()) + u128::from(self.numerator);
        let scaled = source
            .checked_mul(u128::from(numerator))
            .ok_or(TimeError::Overflow)?;
        let divisor = u128::from(self.denominator()) * u128::from(denominator);
        let whole = u64::try_from(scaled / divisor).map_err(|_| TimeError::Overflow)?;
        Self::wide_fraction(whole, scaled % divisor, divisor)
    }
    pub fn checked_sub_integer(self, frames: u64) -> Result<Self, TimeError> {
        Ok(Self {
            whole: self
                .whole
                .checked_sub(frames)
                .ok_or(TimeError::NegativeFrameSample)?,
            ..self
        })
    }
    pub fn saturating_sub_integer(self, frames: u64) -> Self {
        if self.whole < frames {
            Self::integer(0)
        } else {
            Self {
                whole: self.whole - frames,
                ..self
            }
        }
    }
    pub fn checked_difference(self, earlier: Self) -> Result<Self, TimeError> {
        if self < earlier {
            return Err(TimeError::NegativeFrameSample);
        }
        let mut whole = self.whole - earlier.whole;
        let denominator = u128::from(self.denominator()) * u128::from(earlier.denominator());
        let a = u128::from(self.numerator) * u128::from(earlier.denominator());
        let b = u128::from(earlier.numerator) * u128::from(self.denominator());
        let numerator = if a >= b {
            a - b
        } else {
            whole = whole.checked_sub(1).ok_or(TimeError::NegativeFrameSample)?;
            denominator - (b - a)
        };
        // Reduce before narrowing: coprime denominators can exceed u32 before cancellation.
        Self::wide_fraction(whole, numerator, denominator)
    }
    pub fn checked_add(self, other: Self) -> Result<Self, TimeError> {
        let denominator = u128::from(self.denominator()) * u128::from(other.denominator());
        let numerator = u128::from(self.numerator) * u128::from(other.denominator())
            + u128::from(other.numerator) * u128::from(self.denominator());
        let whole = self
            .whole
            .checked_add(other.whole)
            .and_then(|value| value.checked_add((numerator / denominator) as u64))
            .ok_or(TimeError::Overflow)?;
        Self::wide_fraction(whole, numerator % denominator, denominator)
    }
    pub fn checked_reverse_about(self, last: u64) -> Result<Self, TimeError> {
        Self::integer(last).checked_difference(self)
    }
    pub fn remainder_integer(self, duration: NonZeroU64) -> Self {
        Self {
            whole: self.whole % duration,
            ..self
        }
    }
    pub fn held_tick(self, hold_frames: NonZeroU64) -> u64 {
        self.whole / hold_frames
    }

    /// Convert a relative age/difference only; never use this for absolute clock comparisons.
    pub fn relative_as_f64(self) -> f64 {
        self.whole as f64 + f64::from(self.numerator) / f64::from(self.denominator())
    }

    pub fn ratio_between(self, start: u64, end: u64) -> f64 {
        if end <= start {
            return if self >= Self::integer(end) { 1.0 } else { 0.0 };
        }
        if self <= Self::integer(start) {
            return 0.0;
        }
        if self >= Self::integer(end) {
            return 1.0;
        }
        let relative = self.whole - start;
        // Continuous interpolation keeps nearest floating precision. Exact step/cut decisions
        // must use sample comparisons; an epsilon bias can become visible after compensation.
        if self.is_integral() {
            relative as f64 / (end - start) as f64
        } else {
            let numerator =
                u128::from(relative) * u128::from(self.denominator()) + u128::from(self.numerator);
            let denominator = u128::from(end - start) * u128::from(self.denominator());
            numerator as f64 / denominator as f64
        }
    }
}

impl Ord for FrameSample {
    fn cmp(&self, other: &Self) -> Ordering {
        self.whole.cmp(&other.whole).then_with(|| {
            (u64::from(self.numerator) * u64::from(other.denominator()))
                .cmp(&(u64::from(other.numerator) * u64::from(self.denominator())))
        })
    }
}
impl PartialOrd for FrameSample {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl From<u64> for FrameSample {
    fn from(value: u64) -> Self {
        Self::integer(value)
    }
}
impl Default for FrameSample {
    fn default() -> Self {
        Self::integer(0)
    }
}
impl std::fmt::Display for FrameSample {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_integral() {
            write!(formatter, "{}", self.whole)
        } else {
            write!(
                formatter,
                "{}+{}/{}",
                self.whole, self.numerator, self.denominator
            )
        }
    }
}
impl<'de> Deserialize<'de> for FrameSample {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            whole: u64,
            numerator: u32,
            denominator: u32,
        }
        let value = Wire::deserialize(deserializer)?;
        Self::new(value.whole, value.numerator, value.denominator).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn rational_scale_preserves_exact_samples_and_checked_bounds() {
        let sample = FrameSample::new(10, 1, 2).unwrap();
        assert_eq!(
            sample.checked_scale_ratio(3, 2).unwrap(),
            FrameSample::new(15, 3, 4).unwrap()
        );
        assert_eq!(
            sample.checked_scale_ratio(0, 3).unwrap(),
            FrameSample::integer(0)
        );
        assert_eq!(
            sample.checked_scale_ratio(1, 0),
            Err(TimeError::InvalidFrameSample)
        );
        assert_eq!(
            FrameSample::integer(u64::MAX)
                .checked_scale_ratio(u32::MAX, u32::MAX)
                .unwrap(),
            FrameSample::integer(u64::MAX)
        );
        assert_eq!(
            FrameSample::integer(u64::MAX).checked_scale_ratio(2, 1),
            Err(TimeError::Overflow)
        );
        // A mathematically valid result may be unrepresentable in the published u32 denominator.
        assert_eq!(
            FrameSample::new(0, 1, u32::MAX)
                .unwrap()
                .checked_scale_ratio(1, u32::MAX),
            Err(TimeError::Overflow)
        );
    }
    #[test]
    fn canonical_carry_fractional_borrow_reverse_and_overflow() {
        assert_eq!(
            FrameSample::new(4, 6, 4).unwrap(),
            FrameSample::new(5, 1, 2).unwrap()
        );
        assert_eq!(FrameSample::new(4, 0, 13).unwrap(), FrameSample::integer(4));
        assert_eq!(FrameSample::new(u64::MAX, 1, 1), Err(TimeError::Overflow));
        assert_eq!(
            FrameSample::new(0, 1, 0),
            Err(TimeError::InvalidFrameSample)
        );
        let sample = FrameSample::new(8, 1, 4).unwrap();
        assert_eq!(
            sample.checked_reverse_about(10).unwrap(),
            FrameSample::new(1, 3, 4).unwrap()
        );
        assert_eq!(
            sample
                .checked_difference(FrameSample::new(7, 3, 4).unwrap())
                .unwrap(),
            FrameSample::new(0, 1, 2).unwrap()
        );
        assert_eq!(sample.saturating_sub_integer(9), FrameSample::integer(0));
        assert_eq!(
            sample.checked_sub_integer(9),
            Err(TimeError::NegativeFrameSample)
        );
    }
    #[test]
    fn relative_progress_distinguishes_neighboring_high_clock_knots() {
        for start in [(1 << 53) + 37, u64::MAX - 8] {
            let sample = FrameSample::new(start + 1, 1, 2).unwrap();
            assert_eq!(sample.ratio_between(start, start + 2), 0.75);
            assert_eq!(
                sample.checked_sub_integer(start).unwrap(),
                FrameSample::new(1, 1, 2).unwrap()
            );
            assert!(sample < FrameSample::integer(start + 2));
        }
        let interior = FrameSample::new(u64::MAX - 1, 1, 2).unwrap();
        assert!(interior < FrameSample::integer(u64::MAX));
        assert_eq!(interior.ratio_between(0, u64::MAX), 1.0);
        assert_eq!(
            FrameSample::integer(u64::MAX).ratio_between(0, u64::MAX),
            1.0
        );
    }

    #[test]
    fn continuous_ratio_does_not_invent_visible_motion_after_large_compensation() {
        let sample = FrameSample::new(u64::MAX - 2, 1, 2).unwrap();
        let ratio = sample.ratio_between(0, u64::MAX);
        let local = 1e9 * ratio;
        // A nextDown(1) bias previously moved this compensated placement by128 output pixels.
        assert_eq!(1e9 * local - 1e18, 0.0);
        assert!(sample < FrameSample::integer(u64::MAX));
    }
    #[test]
    fn canonical_wire_and_general_fraction_operations_keep_invariants() {
        let a = FrameSample::new(2, 2, 4).unwrap();
        assert_eq!(
            serde_json::to_value(a).unwrap(),
            serde_json::json!({"whole":2,"numerator":1,"denominator":2})
        );
        assert_eq!(
            serde_json::from_value::<FrameSample>(
                serde_json::json!({"whole":1,"numerator":6,"denominator":4})
            )
            .unwrap(),
            a
        );
        assert!(
            serde_json::from_value::<FrameSample>(
                serde_json::json!({"whole":1,"numerator":1,"denominator":0})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<FrameSample>(
                serde_json::json!({"whole":1,"numerator":1,"denominator":2,"extra":0})
            )
            .is_err()
        );
        assert_eq!(
            FrameSample::new(0, 1, 3)
                .unwrap()
                .checked_add(FrameSample::new(0, 2, 3).unwrap())
                .unwrap(),
            FrameSample::integer(1)
        );
        let first = FrameSample::new(0, 1, u32::MAX).unwrap();
        let second = FrameSample::new(0, 1, u32::MAX - 1).unwrap();
        assert_eq!(second.checked_difference(first), Err(TimeError::Overflow));
        assert_eq!(
            FrameSample::integer(u64::MAX).checked_add_integer(1),
            Err(TimeError::Overflow)
        );
        assert_eq!(
            FrameSample::new(u64::MAX, 3, 4)
                .unwrap()
                .held_tick(NonZeroU64::new(2).unwrap()),
            u64::MAX / 2
        );
    }
    proptest! {
        #[test]
        fn scaled_sample_matches_exact_fraction(whole in 0u64..1_000_000, part in 0u32..1024, base in 1u32..1024, num in 0u32..1024, den in 1u32..1024) {
            let sample = FrameSample::new(whole, part % base, base).unwrap();
            let scaled = sample.checked_scale_ratio(num, den).unwrap();
            let left = (u128::from(scaled.whole()) * u128::from(scaled.denominator()) + u128::from(scaled.numerator())) * u128::from(sample.denominator()) * u128::from(den);
            let right = (u128::from(sample.whole()) * u128::from(sample.denominator()) + u128::from(sample.numerator())) * u128::from(num) * u128::from(scaled.denominator());
            prop_assert_eq!(left, right);
        }
        #[test]
        fn order_and_reduction_match_exact_reference(whole in any::<u64>(),a in any::<u32>(),ad in 1u32..=u32::MAX,b in any::<u32>(),bd in 1u32..=u32::MAX) {
            let a=FrameSample::new(whole,a%ad,ad).unwrap();
            let b=FrameSample::new(whole,b%bd,bd).unwrap();
            prop_assert_eq!(a.cmp(&b),(u128::from(a.numerator())*u128::from(b.denominator())).cmp(&(u128::from(b.numerator())*u128::from(a.denominator()))));
            prop_assert_eq!(crate::gcd(u128::from(a.numerator()),u128::from(a.denominator())),1);
            prop_assert_eq!(a.checked_add_integer(0).unwrap(),a);
            prop_assert_eq!(a.checked_difference(a).unwrap(),FrameSample::integer(0));
        }
    }
}
