//! Bounded easing subset for HyperFrames-compatible two-source transition timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    In,
    Out,
    InOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitionEase {
    Linear,
    Power { exponent: u8, direction: Direction },
    Sine { direction: Direction },
    Expo { direction: Direction },
    Circ { direction: Direction },
}

impl TransitionEase {
    pub fn parse(name: &str) -> Result<Self, String> {
        if matches!(name, "none" | "linear") {
            return Ok(Self::Linear);
        }
        let (family, direction) = name.split_once('.').unwrap_or((name, "out"));
        let direction = match direction {
            "in" => Direction::In,
            "out" => Direction::Out,
            "inOut" => Direction::InOut,
            _ => return Err(format!("unsupported transition ease `{name}`")),
        };
        let exponent = match family {
            "power0" => 1,
            "power1" | "quad" => 2,
            "power2" | "cubic" => 3,
            "power3" | "quart" => 4,
            "power4" | "quint" | "strong" => 5,
            "sine" => return Ok(Self::Sine { direction }),
            "expo" => return Ok(Self::Expo { direction }),
            "circ" => return Ok(Self::Circ { direction }),
            _ => return Err(format!("unsupported transition ease `{name}`")),
        };
        Ok(Self::Power {
            exponent,
            direction,
        })
    }

    pub fn evaluate(self, t: f64) -> f64 {
        // Frame-derived inputs are inside [0,1]; retain exact mathematical endpoints.
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        let direction = match self {
            Self::Linear => return t,
            Self::Power { direction, .. }
            | Self::Sine { direction }
            | Self::Expo { direction }
            | Self::Circ { direction } => direction,
        };
        let inner = |x: f64| match self {
            Self::Linear => x,
            Self::Power { exponent, .. } => x.powi(i32::from(exponent)),
            Self::Sine { .. } => 1.0 - (x * std::f64::consts::FRAC_PI_2).cos(),
            // Match GSAP's endpoint-adjusted curve, not a bare power of two.
            Self::Expo { .. } => (2.0_f64).powf(10.0 * (x - 1.0)) * x + x.powi(7) * (1.0 - x),
            Self::Circ { .. } => 1.0 - (1.0 - x * x).sqrt(),
        };
        match direction {
            Direction::In => inner(t),
            Direction::Out => 1.0 - inner(1.0 - t),
            Direction::InOut if t < 0.5 => inner(t * 2.0) * 0.5,
            Direction::InOut => 1.0 - inner((1.0 - t) * 2.0) * 0.5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsap_power_and_sine_curves_match_analytical_values() {
        for (name, p, expected) in [
            ("power2.inOut", 0.25, 0.0625),
            ("power2.inOut", 0.75, 0.9375),
            ("power3.in", 0.5, 0.0625),
            ("power1.out", 0.25, 0.4375),
            ("power4", 0.5, 0.96875),
            ("sine.inOut", 0.5, 0.5),
            ("sine.in", 0.5, 1.0 - std::f64::consts::FRAC_1_SQRT_2),
            ("sine.out", 0.5, std::f64::consts::FRAC_1_SQRT_2),
            ("expo.in", 0.5, 0.01953125),
            ("expo.inOut", 0.5, 0.5),
            ("circ.inOut", 0.25, (1.0 - 0.75_f64.sqrt()) * 0.5),
            ("none", 0.3, 0.3),
        ] {
            let ease = TransitionEase::parse(name).unwrap();
            assert!((ease.evaluate(p) - expected).abs() < 1e-14, "{name}");
            assert_eq!(ease.evaluate(0.0), 0.0);
            assert_eq!(ease.evaluate(1.0), 1.0);
        }
        assert_eq!(
            TransitionEase::parse("cubic.inOut"),
            TransitionEase::parse("power2.inOut")
        );
        assert!(TransitionEase::parse("power5.inOut").is_err());
        assert!(TransitionEase::parse("sine.inOut.extra").is_err());
        assert!(TransitionEase::parse("elastic.out").is_err());
    }
}
