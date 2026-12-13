//! Stateless scalar animation; integer frame subtraction precedes interpolation.
#![doc = include_str!("../README.md")]

// Cache consumers need the actual dependency sources, including local path overrides.
#[doc(hidden)]
pub mod fingerprint_sources;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

mod ik;
mod motion_path;
mod particles;
mod timeline;

pub use ik::{TwoBoneIkSolution, solve_two_bone_ik};
pub use motion_path::{Affine2, CompiledPath, MotionPath, PathLimits, PathSample, PathSegment};
pub use particles::{
    CompiledEmitter, Particle, ParticleEmitter, ParticleId, ParticleLimits, SampledParticle,
};
pub use timeline::{
    PlaybackDirection, TimelineChain, TimelineMapping, TimelineSample, TimelineSampleAt,
    TimelineStage,
};

/// Validation, checked arithmetic and explicit evaluation work limits share one error type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnimationError {
    Invalid(String),
    Overflow(&'static str),
    Numerical(&'static str),
    WorkLimit {
        resource: &'static str,
        requested: u128,
        limit: u128,
    },
}

impl std::fmt::Display for AnimationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Overflow(operation) => write!(f, "integer overflow while {operation}"),
            Self::Numerical(operation) => write!(f, "nonfinite numerical result while {operation}"),
            Self::WorkLimit {
                resource,
                requested,
                limit,
            } => {
                write!(f, "{resource} work limit exceeded: {requested} > {limit}")
            }
        }
    }
}

impl std::error::Error for AnimationError {}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema, Default)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Easing {
    #[default]
    Linear,
    Step,
    CubicBezier {
        /// First Bézier control point x coordinate.
        x1: f64,
        /// First Bézier control point y coordinate.
        y1: f64,
        /// Second Bézier control point x coordinate.
        x2: f64,
        /// Second Bézier control point y coordinate.
        y2: f64,
    },
    Spring {
        /// Spring mass parameter.
        mass: f64,
        /// Spring stiffness parameter.
        stiffness: f64,
        /// Spring damping parameter.
        damping: f64,
        /// Initial spring velocity.
        initial_velocity: f64,
    },
    Elastic,
    Bounce,
}

// Serde's internally tagged unit variants ignore extra fields; empty struct variants do not.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum StrictEasing {
    Linear {},
    Step {},
    CubicBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Spring {
        mass: f64,
        stiffness: f64,
        damping: f64,
        initial_velocity: f64,
    },
    Elastic {},
    Bounce {},
}

impl<'de> Deserialize<'de> for Easing {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match StrictEasing::deserialize(deserializer)? {
            StrictEasing::Linear {} => Self::Linear,
            StrictEasing::Step {} => Self::Step,
            StrictEasing::CubicBezier { x1, y1, x2, y2 } => Self::CubicBezier { x1, y1, x2, y2 },
            StrictEasing::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => Self::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            },
            StrictEasing::Elastic {} => Self::Elastic,
            StrictEasing::Bounce {} => Self::Bounce,
        })
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Property {
    X,
    Y,
    ScaleX,
    ScaleY,
    RotationDegrees,
    Opacity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Keyframe {
    /// Frame at which this value is reached.
    pub frame: u64,
    /// Property value at the key frame.
    pub value: f64,
    #[serde(default)]
    /// Interpolation from this key to the next.
    pub easing: Easing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// Transform property controlled by this track.
    pub property: Property,
    /// Ordered property keys in the track’s sampling clock.
    pub keyframes: Vec<Keyframe>,
}

impl Easing {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::CubicBezier { x1, y1, x2, y2 } => {
                if ![x1, y1, x2, y2].iter().all(|v| v.is_finite()) {
                    return Err("Bézier controls must be finite".into());
                }
                if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                    return Err("Bézier x controls must be in [0,1]".into());
                }
            }
            Self::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => {
                if ![mass, stiffness, damping, initial_velocity]
                    .iter()
                    .all(|v| v.is_finite())
                    || mass <= 0.0
                    || stiffness <= 0.0
                    || damping < 0.0
                {
                    return Err("spring requires finite positive mass/stiffness, nonnegative damping and finite velocity".into());
                }
                let frequency = stiffness.sqrt() / mass.sqrt();
                let decay = (damping / mass) * 0.5;
                if !frequency.is_finite()
                    || frequency == 0.0
                    || !decay.is_finite()
                    || !(decay - initial_velocity).is_finite()
                    || !(2.0 * decay).is_finite()
                {
                    return Err("spring parameters exceed numerical range".into());
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn evaluate(self, progress: f64) -> f64 {
        let t = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Self::Linear => t,
            Self::Step => 0.0,
            Self::CubicBezier { x1, y1, x2, y2 } => {
                let subnormal_target = t < f64::MIN_POSITIVE;
                let target = if subnormal_target {
                    t * 18_014_398_509_481_984.0
                } else {
                    t
                };
                let x_at = |u: f64| {
                    if subnormal_target {
                        // Scale the positive X polynomial before products can
                        // underflow; [0,1] controls keep every term finite.
                        let inverse = 1.0 - u;
                        let scaled_u = u * 18_014_398_509_481_984.0; // 2^54
                        3.0 * inverse * inverse * scaled_u * x1
                            + 3.0 * inverse * scaled_u * u * x2
                            + scaled_u * u * u
                    } else {
                        bezier(u, x1, x2)
                    }
                };
                // At valid nonnegative X controls, X(u) includes the positive u^3
                // term. For target <= 2^-180, all first 60 dyadic midpoints
                // u=2^-k have X(u)>=2^-180, including equality at k=60.
                // The subnormal-target branch scales both sides by exact 2^54;
                // these dyadic cube terms remain exactly representable there.
                // Their exact legacy bracket is therefore [0,2^-60]. Keep the
                // public unvalidated-control behavior on the established path.
                let skip_dyadic_prefix = t <= f64::from_bits(843_u64 << 52)
                    && (0.0..=1.0).contains(&x1)
                    && (0.0..=1.0).contains(&x2);
                // Bisection also handles flat tangents where Newton's method stalls.
                let (mut lo, mut hi) = (
                    0.0,
                    if skip_dyadic_prefix {
                        f64::from_bits(963_u64 << 52)
                    } else {
                        1.0
                    },
                );
                for _ in 0..if skip_dyadic_prefix { 0 } else { 60 } {
                    let u = (lo + hi) * 0.5;
                    if x_at(u) < target {
                        lo = u;
                    } else {
                        hi = u;
                    }
                }
                let mut u = (lo + hi) * 0.5;
                if hi - lo > hi * (8.0 * f64::EPSILON) {
                    // Fixed absolute bisection cannot resolve a root close to zero.
                    // Positive f64 bit patterns are ordered: at most 62 further
                    // comparisons find adjacent representable parameters in [0,1].
                    let (mut low_bits, mut high_bits) = (lo.to_bits(), hi.to_bits());
                    while high_bits - low_bits > 1 {
                        let middle = low_bits + (high_bits - low_bits) / 2;
                        if x_at(f64::from_bits(middle)) < target {
                            low_bits = middle;
                        } else {
                            high_bits = middle;
                        }
                    }
                    let low = f64::from_bits(low_bits);
                    let high = f64::from_bits(high_bits);
                    // A midpoint could underflow between zero and the first
                    // subnormal; choose the endpoint with the smaller X residual.
                    u = if target - x_at(low) <= x_at(high) - target {
                        low
                    } else {
                        high
                    };
                }
                bezier(u, y1, y2)
            }
            Self::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity,
            } => {
                let omega = stiffness.sqrt() / mass.sqrt();
                let alpha = (damping / mass) * 0.5;
                let response = |time: f64| spring_response(time, omega, alpha, initial_velocity);
                // A smooth endpoint correction preserves the requested initial velocity.
                response(t) + t * t * (3.0 - 2.0 * t) * (1.0 - response(1.0))
            }
            Self::Elastic => {
                2.0f64.powf(-10.0 * t) * ((10.0 * t - 0.75) * (2.0 * PI / 3.0)).sin() + 1.0
            }
            Self::Bounce => bounce_out(t),
        }
    }
}

impl Track {
    pub fn evaluate(&self, frame: u64) -> f64 {
        evaluate_keyframes(&self.keyframes, frame)
    }
    pub fn evaluate_sample(&self, sample: rve_core::FrameSample) -> f64 {
        evaluate_keyframes_sample(&self.keyframes, sample)
    }
}

pub fn evaluate_keyframes_sample(keyframes: &[Keyframe], sample: rve_core::FrameSample) -> f64 {
    // Integer entry points keep their original expression order and numerical bits.
    if sample.is_integral() {
        return evaluate_keyframes(keyframes, sample.whole());
    }
    let Some(first) = keyframes.first() else {
        return 0.0;
    };
    if sample <= rve_core::FrameSample::integer(first.frame) {
        return first.value;
    }
    let next = keyframes.partition_point(|key| rve_core::FrameSample::integer(key.frame) <= sample);
    if next == keyframes.len() {
        return keyframes[next - 1].value;
    }
    let (a, b) = (&keyframes[next - 1], &keyframes[next]);
    // A constant finite channel must not drift or overflow when easing overshoots.
    if a.value.is_finite() && a.value.to_bits() == b.value.to_bits() {
        return a.value;
    }
    if matches!(a.easing, Easing::Step) {
        // A rounded f64 ratio must not move an exact step before its right-hand key.
        return a.value;
    }
    let eased = a.easing.evaluate(sample.ratio_between(a.frame, b.frame));
    interpolate_values(a.value, b.value, eased)
}

/// Random-access interpolation shared by transform, camera and depth channels.
pub fn evaluate_keyframes(keyframes: &[Keyframe], frame: u64) -> f64 {
    let Some(first) = keyframes.first() else {
        return 0.0;
    };
    if frame <= first.frame {
        return first.value;
    }
    let next = keyframes.partition_point(|key| key.frame <= frame);
    if next == keyframes.len() {
        return keyframes[next - 1].value;
    }
    let (a, b) = (&keyframes[next - 1], &keyframes[next]);
    // Preserve the authored constant exactly, including its signed-zero encoding.
    if a.value.is_finite() && a.value.to_bits() == b.value.to_bits() {
        return a.value;
    }
    if matches!(a.easing, Easing::Step) {
        return a.value;
    }
    // Do not convert absolute frame indices to f64: adjacent indices above 2^53 collapse.
    let progress = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
    let eased = a.easing.evaluate(progress);
    interpolate_values(a.value, b.value, eased)
}

fn interpolate_values(a: f64, b: f64, eased: f64) -> f64 {
    let weighted = a * (1.0 - eased) + b * eased;
    if !weighted.is_finite() && a.is_finite() && b.is_finite() && eased.is_finite() {
        // Overshoot can overflow an individual weight even when the animated
        // value is representable. Same-sign endpoints have a finite difference;
        // recover that result without changing normal interpolation's bits.
        let difference = b - a;
        if difference.is_finite() {
            let recovered = a + difference * eased;
            if recovered.is_finite() {
                return recovered;
            }
            // The delta product itself may overflow before cancellation with
            // the starting value. Halving both terms preserves this range;
            // keep normal interpolation and the first fallback unchanged.
            let half = a * 0.5 + (difference * 0.5) * eased;
            let recovered = half * 2.0;
            if recovered.is_finite() {
                return recovered;
            }
        }
    }
    weighted
}

fn bezier(t: f64, p1: f64, p2: f64) -> f64 {
    let inverse = 1.0 - t;
    3.0 * inverse * inverse * t * p1 + 3.0 * inverse * t * t * p2 + t * t * t
}

fn spring_response(t: f64, omega: f64, alpha: f64, velocity: f64) -> f64 {
    if alpha < 1e-6 && omega < 1e-6 {
        // Avoid cancellation between nearly equal exponentials when the spring is
        // close to free motion. The hyperbolic argument stays below 1e-6 here.
        if alpha == 0.0 && omega == 0.0 {
            // Public evaluation may be called before parameter validation.
            return velocity * t;
        }
        let decay = (-alpha * t).exp();
        let decay_loss = -(-alpha * t).exp_m1();
        if alpha >= omega {
            let ratio = omega / alpha;
            let phase = alpha * (1.0 - ratio * ratio).sqrt() * t;
            let sinhc = if phase == 0.0 {
                1.0
            } else {
                phase.sinh() / phase
            };
            let cosh_minus_one = 2.0 * (phase * 0.5).sinh().powi(2);
            return decay_loss - decay * (cosh_minus_one + (alpha - velocity) * t * sinhc);
        }
        let ratio = alpha / omega;
        let phase = omega * (1.0 - ratio * ratio).sqrt() * t;
        let sinc = if phase == 0.0 {
            1.0
        } else {
            phase.sin() / phase
        };
        let one_minus_cos = 2.0 * (phase * 0.5).sin().powi(2);
        return decay_loss + decay * (one_minus_cos - (alpha - velocity) * t * sinc);
    }
    let ratio = alpha / omega;
    if (ratio - 1.0).abs() < 1e-6 {
        1.0 - (-alpha * t).exp() * (1.0 + (alpha - velocity) * t)
    } else if ratio < 1.0 {
        let damped = omega * (1.0 - ratio * ratio).sqrt();
        let phase = damped * t;
        let sinc = if phase.abs() < 1e-6 {
            1.0 - phase * phase / 6.0
        } else {
            phase.sin() / phase
        };
        1.0 - (-alpha * t).exp() * (phase.cos() + (alpha - velocity) * t * sinc)
    } else {
        // The reciprocal form avoids subtracting two nearly equal large roots.
        let root = (1.0 - (omega / alpha).powi(2)).sqrt();
        let slow = -(omega / alpha) * omega / (1.0 + root);
        let fast = -alpha * (1.0 + root);
        let coefficient = (velocity + fast) / (slow - fast);
        if !coefficient.is_finite() {
            // The equivalent exponential-difference form avoids the overflowing
            // coefficient while retaining the finite, heavily damped response.
            let phase = (fast - slow) * t;
            let exp_relative = if phase == 0.0 {
                1.0
            } else {
                phase.exp_m1() / phase
            };
            return -(slow * t).exp_m1() + (velocity + slow) * t * (slow * t).exp() * exp_relative;
        }
        1.0 + coefficient * (slow * t).exp() + (-1.0 - coefficient) * (fast * t).exp()
    }
}

fn bounce_out(mut t: f64) -> f64 {
    if t < 1.0 / 2.75 {
        7.5625 * t * t
    } else if t < 2.0 / 2.75 {
        t -= 1.5 / 2.75;
        7.5625 * t * t + 0.75
    } else if t < 2.5 / 2.75 {
        t -= 2.25 / 2.75;
        7.5625 * t * t + 0.9375
    } else {
        t -= 2.625 / 2.75;
        7.5625 * t * t + 0.984375
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn overshooting_keyframes_recover_finite_large_values() {
        let easing = Easing::CubicBezier {
            x1: 0.0,
            y1: 2.5,
            x2: 1.0,
            y2: 2.5,
        };
        assert_eq!(easing.evaluate(0.5), 2.0);
        for sign in [1.0, -1.0] {
            // These dyadic values make the reference exact: 1.5 - 2*0.25 = 1.
            let a = sign * f64::from_bits(0x7fe8_0000_0000_0000);
            let b = sign * f64::from_bits(0x7fe4_0000_0000_0000);
            let expected = sign * f64::from_bits(0x7fe0_0000_0000_0000);
            assert!(!(-a + b * 2.0).is_finite());
            for (end, sample) in [
                (2, rve_core::FrameSample::integer(1)),
                (3, rve_core::FrameSample::new(1, 1, 2).unwrap()),
            ] {
                let keys = [
                    Keyframe {
                        frame: 0,
                        value: a,
                        easing,
                    },
                    Keyframe {
                        frame: end,
                        value: b,
                        easing: Easing::Linear,
                    },
                ];
                assert_eq!(
                    evaluate_keyframes_sample(&keys, sample).to_bits(),
                    expected.to_bits()
                );
                if sample.is_integral() {
                    // Exercise the public integer evaluator independently of sample dispatch.
                    assert_eq!(evaluate_keyframes(&keys, 1).to_bits(), expected.to_bits());
                }
                assert_eq!(evaluate_keyframes(&keys, 0).to_bits(), a.to_bits());
                assert_eq!(evaluate_keyframes(&keys, end).to_bits(), b.to_bits());
            }
        }
        // Truly unrepresentable overshoot must remain visible to validation.
        assert!(!interpolate_values(f64::MAX * 0.75, f64::MAX, 2.0).is_finite());
    }

    #[test]
    fn overshoot_recovers_when_delta_product_also_overflows() {
        let easing = Easing::CubicBezier {
            x1: 0.0,
            y1: 6.5,
            x2: 1.0,
            y2: 6.5,
        };
        assert_eq!(easing.evaluate(0.5), 5.0);
        for sign in [1.0, -1.0] {
            // Exact powers of two give (-1 + 5/2) * 2^1023 = 1.5 * 2^1023.
            let base = f64::from_bits(0x7fe0_0000_0000_0000);
            let a = -sign * base;
            let b = -sign * (base * 0.5);
            let expected = sign * (base * 1.5);
            assert!(!((b - a) * 5.0).is_finite());
            let keys = [
                Keyframe {
                    frame: 0,
                    value: a,
                    easing,
                },
                Keyframe {
                    frame: 2,
                    value: b,
                    easing: Easing::Linear,
                },
            ];
            assert_eq!(evaluate_keyframes(&keys, 1).to_bits(), expected.to_bits());
            assert_eq!(
                evaluate_keyframes_sample(&keys, rve_core::FrameSample::integer(1)).to_bits(),
                expected.to_bits()
            );
        }
        // The scaled calculation must not turn an actual overflow into a finite result.
        assert!(!interpolate_values(-f64::MAX, 0.0, 3.0).is_finite());
    }

    #[test]
    fn constant_keyframes_remain_exact_under_overshooting_easing() {
        let overshoot = Easing::Elastic.evaluate(0.2);
        assert!(overshoot > 1.0);
        // The former expression overflows despite the mathematically constant result.
        assert!(!(f64::MAX * (1.0 - overshoot) + f64::MAX * overshoot).is_finite());
        for value in [f64::MAX, -f64::MAX, 0.1, -0.1, 0.0, -0.0] {
            let track = Track {
                property: Property::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value,
                        easing: Easing::Elastic,
                    },
                    Keyframe {
                        frame: 100,
                        value,
                        easing: Easing::Linear,
                    },
                ],
            };
            for frame in 1..100 {
                // Equal endpoints represent a constant independently of easing overshoot.
                assert_eq!(track.evaluate(frame).to_bits(), value.to_bits());
                assert_eq!(
                    track
                        .evaluate_sample(rve_core::FrameSample::new(frame, 1, 2).unwrap())
                        .to_bits(),
                    value.to_bits()
                );
            }
        }
    }

    #[test]
    fn cubic_bezier_resolves_tiny_progress_without_an_absolute_time_floor() {
        let identity = Easing::CubicBezier {
            x1: 1.0 / 3.0,
            y1: 1.0 / 3.0,
            x2: 2.0 / 3.0,
            y2: 2.0 / 3.0,
        };
        for t in [
            2.0_f64.powi(-32),
            2.0_f64.powi(-64),
            2.0_f64.powi(-96),
            f64::MIN_POSITIVE,
            f64::from_bits(1),
        ] {
            let actual = identity.evaluate(t);
            // Equal X/Y curves describe the identity independently of their parameterization.
            assert!(
                (actual - t).abs() <= t * 1e-12,
                "identity at {t:e}: {actual:e}"
            );
        }
        let t = 2.0_f64.powi(-64);
        let eased = Easing::CubicBezier {
            x1: 1.0,
            y1: 0.0,
            x2: 1.0,
            y2: 0.0,
        }
        .evaluate(t);
        // x(u)=3u+O(u^2), y(u)=u^3; the neglected relative term is below 2^-62 here.
        let expected = (t / 3.0).powi(3);
        assert!((eased / expected - 1.0).abs() < 1e-12);
        let track = Track {
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 0.0,
                    easing: identity,
                },
                Keyframe {
                    frame: u64::MAX,
                    value: 1.0,
                    easing: Easing::Linear,
                },
            ],
        };
        let expected = 1.0 / u64::MAX as f64;
        assert!((track.evaluate(1) / expected - 1.0).abs() < 1e-12);

        for (t, root) in [
            (2.0_f64.powi(-96), 2.0_f64.powi(-32)),
            (f64::from_bits(1), 2.0_f64.powi(-358)),
        ] {
            // X(u)=u^3 has an independent exact power-of-two inverse.
            let actual = Easing::CubicBezier {
                x1: 0.0,
                y1: 1.0 / 3.0,
                x2: 0.0,
                y2: 2.0 / 3.0,
            }
            .evaluate(t);
            assert!(
                (actual / root - 1.0).abs() < 1e-14,
                "cube inverse at {t:e}: {actual:e}"
            );
        }
        // X(u)=u^2 checks the other flat-at-zero polynomial at a subnormal target.
        let square = Easing::CubicBezier {
            x1: 0.0,
            y1: 1.0 / 3.0,
            x2: 1.0 / 3.0,
            y2: 2.0 / 3.0,
        };
        assert!((square.evaluate(f64::from_bits(1)) / 2.0_f64.powi(-537) - 1.0).abs() < 1e-14);
    }

    #[test]
    fn cubic_bezier_keeps_resolved_legacy_bits_and_flat_tangent_bounds() {
        let legacy = |t: f64, x1: f64, y1: f64, x2: f64, y2: f64| {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..60 {
                let u = (lo + hi) * 0.5;
                if bezier(u, x1, x2) < t {
                    lo = u;
                } else {
                    hi = u;
                }
            }
            bezier((lo + hi) * 0.5, y1, y2)
        };
        for (x1, x2) in [(0.0, 0.0), (0.25, 0.75), (1.0, 1.0), (1.0, 0.0)] {
            let curve = Easing::CubicBezier {
                x1,
                y1: -0.5,
                x2,
                y2: 1.5,
            };
            for t in [0.01, 0.1, 0.25, 0.5, 0.75, 0.9, 0.99] {
                assert_eq!(
                    curve.evaluate(t).to_bits(),
                    legacy(t, x1, -0.5, x2, 1.5).to_bits()
                );
            }
        }
        let flat = Easing::CubicBezier {
            x1: 1.0,
            y1: 0.0,
            x2: 0.0,
            y2: 1.0,
        };
        let left = flat.evaluate(0.5 - 2.0_f64.powi(-20));
        let right = flat.evaluate(0.5 + 2.0_f64.powi(-20));
        assert!(left.is_finite() && right.is_finite() && left < right);
        assert!((0.0..=1.0).contains(&left) && (0.0..=1.0).contains(&right));
        // The old absolute-resolution floor is an explicit negative control.
        let t = 2.0_f64.powi(-64);
        assert!(legacy(t, 1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0) > 2.0 * t);
    }

    fn track(start: u64) -> Track {
        Track {
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    frame: start,
                    value: 10.0,
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: start + 10,
                    value: 20.0,
                    easing: Easing::Linear,
                },
            ],
        }
    }

    #[test]
    fn fractional_keyframes_preserve_high_clock_knots_and_step_boundaries() {
        use rve_core::FrameSample;
        for start in [0, (1 << 53) + 17, u64::MAX - 10] {
            let mut value = track(start);
            assert_eq!(
                value.evaluate_sample(FrameSample::new(start + 2, 1, 2).unwrap()),
                12.5
            );
            value.keyframes[0].easing = Easing::Step;
            assert_eq!(
                value.evaluate_sample(FrameSample::new(start + 9, 3, 4).unwrap()),
                10.0
            );
            assert_eq!(
                value.evaluate_sample(FrameSample::integer(start + 10)),
                20.0
            );
            for frame in [start, start + 2, start + 9, start + 10] {
                assert_eq!(
                    value.evaluate_sample(FrameSample::integer(frame)).to_bits(),
                    value.evaluate(frame).to_bits()
                );
            }
        }
        let wide = Track {
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 2.0,
                    easing: Easing::Step,
                },
                Keyframe {
                    frame: u64::MAX,
                    value: 7.0,
                    easing: Easing::Linear,
                },
            ],
        };
        assert_eq!(wide.evaluate(u64::MAX - 1), 2.0);
        assert_eq!(
            wide.evaluate_sample(FrameSample::new(u64::MAX - 1, 1, 2).unwrap()),
            2.0
        );
        assert_eq!(wide.evaluate(u64::MAX), 7.0);
    }

    #[test]
    fn fractional_easing_profiles_use_the_actual_subframe_ratio() {
        use rve_core::FrameSample;
        let mut value = track(0);
        value.keyframes[0].value = 0.0;
        value.keyframes[1].value = 1.0;
        let quarter = FrameSample::new(2, 1, 2).unwrap();
        for (easing, expected) in [
            (Easing::Linear, 0.25),
            (Easing::Step, 0.0),
            (Easing::Bounce, 0.47265625),
            (Easing::Elastic, 0.9116116523516815),
            (
                Easing::CubicBezier {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 1.0,
                    y2: 1.0,
                },
                0.25,
            ),
        ] {
            value.keyframes[0].easing = easing;
            assert!((value.evaluate_sample(quarter) - expected).abs() < 1e-14);
        }
        value.keyframes[0].easing = Easing::Spring {
            mass: 1.0,
            stiffness: 100.0,
            damping: 20.0,
            initial_velocity: 0.0,
        };
        let fractional = value.evaluate_sample(quarter);
        assert!(
            fractional.is_finite()
                && fractional > value.evaluate(2)
                && fractional < value.evaluate(3)
        );
    }

    #[test]
    fn nearly_free_springs_preserve_initial_velocity_and_finite_results() {
        // Tiny valid coefficients previously canceled exponentials even though
        // the requested result is finite.
        for (mass, stiffness, damping) in [
            (1.0, 1e-24, 2e-10),
            (1.0, 1e-24, 2e-12),
            (1.0, 1e-24, 0.0),
            (1e300, 1e-320, 2e-5),
        ] {
            let easing = Easing::Spring {
                mass,
                stiffness,
                damping,
                initial_velocity: 1.0,
            };
            assert!(easing.validate().is_ok());
            for t in [0.125, 0.25, 0.5, 0.75, 0.875] {
                let actual = easing.evaluate(t);
                assert!(
                    actual.is_finite() && (actual - t).abs() < 1e-9,
                    "{stiffness} {damping} {t}: {actual}"
                );
            }
        }
        // The private helper also retains the finite free-motion limit at zero.
        assert_eq!(spring_response(0.25, 0.0, 0.0, 1.0), 0.25);
    }

    #[test]
    fn overdamped_extreme_velocity_remains_finite() {
        // The physical response approaches -1 after an extremely short transient.
        let easing = Easing::Spring {
            mass: 1.0,
            stiffness: 1.0,
            damping: 1e308,
            initial_velocity: -1e308,
        };
        assert!(easing.validate().is_ok());
        for t in [0.25, 0.5, 0.75] {
            let expected = -1.0 + 2.0 * t * t * (3.0 - 2.0 * t);
            let actual = easing.evaluate(t);
            assert!(
                actual.is_finite() && (actual - expected).abs() < 1e-12,
                "{t}: {actual}"
            );
        }
    }

    #[test]
    fn endpoints_and_invalid_parameters() {
        for easing in [
            Easing::Linear,
            Easing::Step,
            Easing::Elastic,
            Easing::Bounce,
            Easing::CubicBezier {
                x1: 0.7,
                y1: 0.0,
                x2: 0.2,
                y2: 1.0,
            },
            Easing::Spring {
                mass: 1.0,
                stiffness: 100.0,
                damping: 10.0,
                initial_velocity: 0.0,
            },
            Easing::Spring {
                mass: 1.0,
                stiffness: 100.0,
                damping: 20.0,
                initial_velocity: 0.0,
            },
            Easing::Spring {
                mass: 1.0,
                stiffness: 100.0,
                damping: 30.0,
                initial_velocity: 0.0,
            },
        ] {
            assert!(easing.validate().is_ok());
            assert_eq!(easing.evaluate(0.0), 0.0);
            assert_eq!(easing.evaluate(1.0), 1.0);
            for i in 0..101 {
                assert!(easing.evaluate(f64::from(i) / 100.0).is_finite());
            }
        }
        assert!(
            Easing::CubicBezier {
                x1: -0.1,
                y1: 0.0,
                x2: 0.2,
                y2: 1.0
            }
            .validate()
            .is_err()
        );
        assert!(
            Easing::Spring {
                mass: 0.0,
                stiffness: 1.0,
                damping: 1.0,
                initial_velocity: 0.0
            }
            .validate()
            .is_err()
        );
        assert!(
            Easing::Spring {
                mass: 1.0,
                stiffness: 1.0,
                damping: f64::NAN,
                initial_velocity: 0.0
            }
            .validate()
            .is_err()
        );
        for name in ["linear", "step", "elastic", "bounce"] {
            let valid = format!(r#"{{"type":"{name}"}}"#);
            assert!(serde_json::from_str::<Easing>(&valid).is_ok());
            let unknown = format!(r#"{{"type":"{name}","extra":true}}"#);
            assert!(serde_json::from_str::<Easing>(&unknown).is_err(), "{name}");
        }
    }

    #[test]
    fn huge_indices_and_step_hold() {
        let mut value = track(u64::MAX - 10);
        assert_eq!(value.evaluate(u64::MAX - 5), 15.0);
        assert_eq!(value.evaluate(0), 10.0);
        assert_eq!(value.evaluate(u64::MAX), 20.0);
        value.keyframes[0].easing = Easing::Step;
        assert_eq!(value.evaluate(u64::MAX - 1), 10.0);
        assert_eq!(value.evaluate(u64::MAX), 20.0);
    }

    proptest! {
        #[test]
        fn random_access_is_independent(start in 0u64..u64::MAX-10, offset in 0u64..=10) {
            let value = track(start);
            let expected = value.evaluate(start + offset);
            let _ = value.evaluate(start + 10);
            let _ = value.evaluate(0);
            prop_assert_eq!(value.evaluate(start + offset), expected);
            prop_assert!((expected - (10.0 + offset as f64)).abs() < 1e-10);
        }
    }
}
