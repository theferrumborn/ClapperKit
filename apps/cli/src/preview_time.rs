//! Exact CLI timestamp selection for integer-frame previews.

use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreviewTime {
    pub numerator: u64,
    pub denominator: u64,
}

impl FromStr for PreviewTime {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = || {
            "time must be nonnegative integer/decimal seconds or NUMERATOR/DENOMINATOR (u64 terms, positive denominator)".to_owned()
        };
        if value.is_empty() || value.len() > 64 {
            return Err(invalid());
        }
        let unsigned = |part: &str| -> Result<u64, String> {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid());
            }
            part.parse().map_err(|_| invalid())
        };
        let (numerator, denominator) = if let Some((left, right)) = value.split_once('/') {
            (unsigned(left)?, unsigned(right)?)
        } else if let Some((whole, fraction)) = value.split_once('.') {
            let whole = unsigned(whole)?;
            let fractional = unsigned(fraction)?;
            let digits = u32::try_from(fraction.len()).map_err(|_| invalid())?;
            let denominator = 10_u64.checked_pow(digits).ok_or_else(invalid)?;
            let numerator = whole
                .checked_mul(denominator)
                .and_then(|n| n.checked_add(fractional))
                .ok_or_else(invalid)?;
            (numerator, denominator)
        } else {
            (unsigned(value)?, 1)
        };
        if denominator == 0 {
            return Err(invalid());
        }
        let mut a = numerator;
        let mut b = denominator;
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self {
            numerator: numerator / a,
            denominator: denominator / a,
        })
    }
}

impl PreviewTime {
    pub fn frame(
        self,
        fps_numerator: u32,
        fps_denominator: u32,
        duration: u64,
    ) -> Result<u64, String> {
        if fps_numerator == 0 || fps_denominator == 0 || self.denominator == 0 {
            return Err("preview frame rate must be positive".into());
        }
        // Each product is u64 × u32 and therefore fits u128 without rounding.
        let numerator = u128::from(self.numerator) * u128::from(fps_numerator);
        let denominator = u128::from(self.denominator) * u128::from(fps_denominator);
        let frame = numerator / denominator;
        if frame >= u128::from(duration) {
            return Err("preview time is outside the scene's half-open duration".into());
        }
        u64::try_from(frame).map_err(|_| "preview frame overflow".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractional_boundaries_and_scene_end_are_exact() {
        let frame = |value: &str| {
            value
                .parse::<PreviewTime>()
                .unwrap()
                .frame(30_000, 1001, 60)
        };
        assert_eq!(frame("1001/30000"), Ok(1));
        assert_eq!(frame("0.033366"), Ok(0));
        assert_eq!(frame("0.033367"), Ok(1));
        assert_eq!(frame("2.001999"), Ok(59));
        assert!(frame("2.002").is_err());
        assert!(frame("2.003").is_err());
        assert_eq!("0/19".parse::<PreviewTime>().unwrap().denominator, 1);
    }

    #[test]
    fn malformed_and_unrepresentable_timestamps_fail() {
        for value in [
            "",
            "-1",
            "+1",
            "NaN",
            "inf",
            "1e2",
            "1/0",
            "1/2/3",
            ".5",
            "1.",
            " 1",
            "1.2.3",
            "18446744073709551616",
            "1.00000000000000000000",
        ] {
            assert!(value.parse::<PreviewTime>().is_err(), "{value}");
        }
        // Large valid terms remain exact even when u64 intermediate multiplication would overflow.
        let maximum = "18446744073709551615/18446744073709551614"
            .parse::<PreviewTime>()
            .unwrap();
        assert_eq!(
            maximum.frame(u32::MAX, 1, u64::MAX),
            Ok(u64::from(u32::MAX))
        );
        assert!(
            "18446744073709551615"
                .parse::<PreviewTime>()
                .unwrap()
                .frame(u32::MAX, 1, u64::MAX)
                .is_err()
        );
    }
}
