use crate::{AnimationError, TimelineSample, TimelineSampleAt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Column-vector affine coefficients [a,b,c,d,tx,ty]: x'=ax+cy+tx, y'=bx+dy+ty.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Affine2 {
    /// Six affine coefficients [a, b, c, d, x, y].
    pub matrix: [f64; 6],
}

impl Default for Affine2 {
    fn default() -> Self {
        Self {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }
    }
}

impl Affine2 {
    fn apply(self, point: [f64; 2]) -> Result<[f64; 2], AnimationError> {
        let [a, b, c, d, x, y] = self.matrix;
        finite(
            [
                a * point[0] + c * point[1] + x,
                b * point[0] + d * point[1] + y,
            ],
            "transforming path coordinates",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PathSegment {
    Line {
        /// Line start in path-local coordinates.
        start: [f64; 2],
        /// Line end in path-local coordinates.
        end: [f64; 2],
    },
    CubicBezier {
        /// Curve start in path-local coordinates.
        start: [f64; 2],
        /// First cubic control point in path-local coordinates.
        control1: [f64; 2],
        /// Second cubic control point in path-local coordinates.
        control2: [f64; 2],
        /// Curve end in path-local coordinates.
        end: [f64; 2],
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MotionPath {
    /// Ordered line and cubic path segments.
    pub segments: Vec<PathSegment>,
    #[serde(default)]
    /// Affine transform applied to the path.
    pub transform: Affine2,
}

/// Lookup resolution controls approximation quality and work, independently of video duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathLimits {
    pub max_segments: usize,
    /// Cubics use at least three intervals to avoid aliasing a nonconstant closed curve to a point.
    pub samples_per_curve: u32,
    pub max_lookup_entries: usize,
}

impl PathLimits {
    /// Number of cubic lookup intervals charged by admission; zero remains an invalid request.
    pub const fn effective_curve_steps(&self) -> u32 {
        if self.samples_per_curve < 3 {
            3
        } else {
            self.samples_per_curve
        }
    }
}

impl Default for PathLimits {
    fn default() -> Self {
        Self {
            max_segments: 4096,
            samples_per_curve: 64,
            max_lookup_entries: 262_145,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathSample {
    pub position: [f64; 2],
    /// Unit forward tangent in transformed coordinates; [0,0] at a stationary derivative.
    pub tangent: [f64; 2],
    pub angle_degrees: f64,
}

#[derive(Debug, Clone)]
pub struct CompiledPath {
    segments: Vec<PathSegment>,
    lookup: Vec<Lookup>,
    length: f64,
}

#[derive(Debug, Clone, Copy)]
struct Lookup {
    distance: f64,
    segment: usize,
    t: f64,
}

impl MotionPath {
    pub fn compile(&self, limits: &PathLimits) -> Result<CompiledPath, AnimationError> {
        if self.segments.is_empty() || limits.samples_per_curve == 0 {
            return Err(AnimationError::Invalid(
                "path requires segments and positive curve sampling".into(),
            ));
        }
        if !self.transform.matrix.iter().all(|v| v.is_finite()) {
            return Err(AnimationError::Invalid(
                "path transform must be finite".into(),
            ));
        }
        check_work(
            "path segments",
            self.segments.len() as u128,
            limits.max_segments as u128,
        )?;
        // A cubic can coincide at its endpoints and midpoint while moving between them.
        // Three intervals provide four distinct samples, preventing that exact polynomial alias.
        let curve_steps = limits.effective_curve_steps();
        let entries = self.segments.iter().try_fold(1u128, |count, segment| {
            count
                .checked_add(match segment {
                    PathSegment::Line { .. } => 1,
                    PathSegment::CubicBezier { .. } => u128::from(curve_steps),
                })
                .ok_or(AnimationError::Overflow("counting path lookup entries"))
        })?;
        check_work(
            "path lookup entries",
            entries,
            limits.max_lookup_entries as u128,
        )?;
        let mut segments = Vec::new();
        let mut lookup = Vec::new();
        segments
            .try_reserve_exact(self.segments.len())
            .map_err(|_| {
                AnimationError::Invalid("cannot allocate compiled path segments".into())
            })?;
        lookup
            .try_reserve_exact(entries as usize)
            .map_err(|_| AnimationError::Invalid("cannot allocate path lookup table".into()))?;
        let mut previous_end = None;
        let mut distance = 0.0;
        for (index, original) in self.segments.iter().enumerate() {
            let transformed = original.transformed(self.transform)?;
            let start = transformed.position(0.0)?;
            if previous_end.is_some_and(|previous| previous != start) {
                return Err(AnimationError::Invalid(
                    "motion path segments must be connected in order".into(),
                ));
            }
            if index == 0 {
                lookup.push(Lookup {
                    distance: 0.0,
                    segment: 0,
                    t: 0.0,
                });
            }
            let steps = match transformed {
                PathSegment::Line { .. } => 1,
                PathSegment::CubicBezier { .. } => curve_steps,
            };
            let mut previous = start;
            for step in 1..=steps {
                let t = f64::from(step) / f64::from(steps);
                let point = transformed.position(t)?;
                distance += (point[0] - previous[0]).hypot(point[1] - previous[1]);
                if !distance.is_finite() {
                    return Err(AnimationError::Numerical(
                        "accumulating transformed path length",
                    ));
                }
                lookup.push(Lookup {
                    distance,
                    segment: index,
                    t,
                });
                previous = point;
            }
            // Check derivative arithmetic before publishing an otherwise valid compiled path.
            transformed.validate_derivatives()?;
            previous_end = Some(previous);
            segments.push(transformed);
        }
        Ok(CompiledPath {
            segments,
            lookup,
            length: distance,
        })
    }
}

impl CompiledPath {
    pub fn approximate_length(&self) -> f64 {
        self.length
    }

    pub fn lookup_entries(&self) -> usize {
        self.lookup.len()
    }

    /// Progress is clamped to endpoints; chord-length lookup approximates constant speed.
    pub fn sample(&self, progress: f64) -> Result<PathSample, AnimationError> {
        if !progress.is_finite() {
            return Err(AnimationError::Invalid(
                "path progress must be finite".into(),
            ));
        }
        let progress = progress.clamp(0.0, 1.0);
        let target = self.length * progress;
        // A subnormal length*progress can underflow to zero: do not index before the first entry.
        let (index, t) = if target == 0.0 {
            (0, 0.0)
        } else if progress == 1.0 {
            (self.segments.len() - 1, 1.0)
        } else {
            let upper = self.lookup.partition_point(|entry| entry.distance < target);
            let a = self.lookup[upper - 1];
            let b = self.lookup[upper];
            let ratio = (target - a.distance) / (b.distance - a.distance);
            let start_t = if a.segment == b.segment { a.t } else { 0.0 };
            (b.segment, start_t * (1.0 - ratio) + b.t * ratio)
        };
        let segment = &self.segments[index];
        let derivative = segment.direction_derivative(t)?;
        let magnitude = derivative[0].hypot(derivative[1]);
        let tangent = if magnitude == 0.0 {
            [0.0, 0.0]
        } else if !magnitude.is_finite() || magnitude < f64::MIN_POSITIVE {
            // Normalize extreme finite derivatives at unit scale: hypot may
            // overflow, or round a subnormal length too coarsely for division.
            let scale = derivative[0].abs().max(derivative[1].abs());
            let scaled = [derivative[0] / scale, derivative[1] / scale];
            let length = scaled[0].hypot(scaled[1]);
            [scaled[0] / length, scaled[1] / length]
        } else {
            [derivative[0] / magnitude, derivative[1] / magnitude]
        };
        Ok(PathSample {
            position: segment.position(t)?,
            tangent,
            angle_degrees: tangent[1].atan2(tangent[0]).to_degrees(),
        })
    }

    /// Reverse timeline orientation reverses the tangent as well as position traversal.
    pub fn sample_timeline(&self, sample: TimelineSample) -> Result<PathSample, AnimationError> {
        let mut result = self.sample(sample.progress)?;
        if sample.reversed && result.tangent != [0.0, 0.0] {
            result.tangent = [-result.tangent[0], -result.tangent[1]];
            result.angle_degrees = result.tangent[1].atan2(result.tangent[0]).to_degrees();
        }
        Ok(result)
    }

    pub fn sample_timeline_at(
        &self,
        sample: TimelineSampleAt,
    ) -> Result<PathSample, AnimationError> {
        let mut result = self.sample(sample.progress)?;
        if sample.reversed && result.tangent != [0.0, 0.0] {
            result.tangent = [-result.tangent[0], -result.tangent[1]];
            result.angle_degrees = result.tangent[1].atan2(result.tangent[0]).to_degrees();
        }
        Ok(result)
    }
}

impl PathSegment {
    fn transformed(&self, transform: Affine2) -> Result<Self, AnimationError> {
        let apply = |point: [f64; 2]| {
            if !point.iter().all(|v| v.is_finite()) {
                return Err(AnimationError::Invalid(
                    "path controls must be finite".into(),
                ));
            }
            transform.apply(point)
        };
        Ok(match *self {
            Self::Line { start, end } => Self::Line {
                start: apply(start)?,
                end: apply(end)?,
            },
            Self::CubicBezier {
                start,
                control1,
                control2,
                end,
            } => Self::CubicBezier {
                start: apply(start)?,
                control1: apply(control1)?,
                control2: apply(control2)?,
                end: apply(end)?,
            },
        })
    }

    fn position(&self, t: f64) -> Result<[f64; 2], AnimationError> {
        let scalar = |a: f64, b: f64| {
            // Constant coordinates must not lose subnormal bits or jitter from
            // two separately rounded weights; retain authored endpoint bits too.
            if t == 0.0 || a.to_bits() == b.to_bits() {
                a
            } else if t == 1.0 {
                b
            } else if a.abs().max(b.abs()) < f64::MIN_POSITIVE {
                // Weight subnormal coordinates at normal scale, then round once
                // on return: separately rounded products can shift a midpoint.
                const SCALE: f64 = 18_014_398_509_481_984.0; // 2^54
                ((a * SCALE) * (1.0 - t) + (b * SCALE) * t) / SCALE
            } else {
                a * (1.0 - t) + b * t
            }
        };
        let lerp = |a: [f64; 2], b: [f64; 2]| [scalar(a[0], b[0]), scalar(a[1], b[1])];
        // de Casteljau avoids power-basis cancellation and preserves exact endpoint coordinates.
        finite(
            match *self {
                Self::Line { start, end } => lerp(start, end),
                Self::CubicBezier {
                    start,
                    control1,
                    control2,
                    end,
                } => {
                    let a = lerp(start, control1);
                    let b = lerp(control1, control2);
                    let c = lerp(control2, end);
                    lerp(lerp(a, b), lerp(b, c))
                }
            },
            "evaluating path position",
        )
    }

    fn direction_derivative(&self, t: f64) -> Result<[f64; 2], AnimationError> {
        let delta = |a: [f64; 2], b: [f64; 2]| [b[0] - a[0], b[1] - a[1]];
        finite(
            match *self {
                Self::Line { start, end } => delta(start, end),
                Self::CubicBezier {
                    start,
                    control1,
                    control2,
                    end,
                } => {
                    let a = delta(start, control1);
                    let b = delta(control1, control2);
                    let c = delta(control2, end);
                    let scale = [a, b, c]
                        .iter()
                        .flatten()
                        .fold(0.0_f64, |scale, value| scale.max(value.abs()));
                    if scale > 0.0 && scale < f64::MIN_POSITIVE {
                        // Only direction is needed here. Normalize before weighting so
                        // subnormal cubic controls cannot vanish in intermediate products.
                        let [a, b, c] = [a, b, c].map(|point| point.map(|value| value / scale));
                        let u = 1.0 - t;
                        return finite(
                            [
                                a[0] * u * u + 2.0 * b[0] * u * t + c[0] * t * t,
                                a[1] * u * u + 2.0 * b[1] * u * t + c[1] * t * t,
                            ],
                            "evaluating scaled path direction",
                        );
                    }
                    let u = 1.0 - t;
                    [
                        3.0 * (a[0] * u * u + 2.0 * b[0] * u * t + c[0] * t * t),
                        3.0 * (a[1] * u * u + 2.0 * b[1] * u * t + c[1] * t * t),
                    ]
                }
            },
            "evaluating path derivative",
        )
    }

    fn validate_derivatives(&self) -> Result<(), AnimationError> {
        match *self {
            Self::Line { .. } => {
                self.direction_derivative(0.0)?;
            }
            Self::CubicBezier {
                start,
                control1,
                control2,
                end,
            } => {
                for (a, b) in [(start, control1), (control1, control2), (control2, end)] {
                    finite(
                        [3.0 * (b[0] - a[0]), 3.0 * (b[1] - a[1])],
                        "validating path derivative controls",
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn finite(point: [f64; 2], operation: &'static str) -> Result<[f64; 2], AnimationError> {
    if point.iter().all(|v| v.is_finite()) {
        Ok(point)
    } else {
        Err(AnimationError::Numerical(operation))
    }
}

fn check_work(resource: &'static str, requested: u128, limit: u128) -> Result<(), AnimationError> {
    if requested > limit {
        Err(AnimationError::WorkLimit {
            resource,
            requested,
            limit,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subnormal_line_midpoints_round_after_weighted_sum() {
        let tiny = f64::from_bits(1);
        for sign in [1.0, -1.0] {
            let path = MotionPath {
                segments: vec![PathSegment::Line {
                    start: [sign * tiny, 0.0],
                    end: [sign * (2.0 * tiny), 2.0],
                }],
                transform: Affine2::default(),
            }
            .compile(&PathLimits::default())
            .unwrap();
            // The normal Y span makes the midpoint parameter exactly one half.
            // 1.5 minimum subnormal units rounds to the even significand two.
            let midpoint = path.sample(0.5).unwrap();
            assert_eq!(midpoint.position, [sign * (2.0 * tiny), 1.0]);
            assert_eq!(path.sample(0.0).unwrap().position, [sign * tiny, 0.0]);
            assert_eq!(
                path.sample(1.0).unwrap().position,
                [sign * (2.0 * tiny), 2.0]
            );
        }
    }
    use crate::{PlaybackDirection, TimelineMapping};
    use proptest::prelude::*;

    #[test]
    fn horizontal_paths_preserve_constant_coordinate_bits() {
        for y in [f64::from_bits(1), 0.1] {
            for segment in [
                PathSegment::Line {
                    start: [0.0, y],
                    end: [1.0, y],
                },
                PathSegment::CubicBezier {
                    start: [0.0, y],
                    control1: [0.25, y],
                    control2: [0.75, y],
                    end: [1.0, y],
                },
            ] {
                let compiled = MotionPath {
                    segments: vec![segment],
                    transform: Affine2::default(),
                }
                .compile(&PathLimits::default())
                .unwrap();
                // A horizontal path has one exact y coordinate at every point,
                // independently of lookup interpolation or cubic subdivision.
                for progress in [0.0, 0.125, 0.5, 0.875, 1.0] {
                    let sample = compiled.sample(progress).unwrap();
                    assert_eq!(sample.position[1].to_bits(), y.to_bits());
                    assert_eq!(sample.tangent, [1.0, 0.0]);
                }
            }
        }
        let segment = PathSegment::Line {
            start: [-0.0, 2.0],
            end: [0.0, 3.0],
        };
        assert_eq!(
            segment.position(0.0).unwrap()[0].to_bits(),
            (-0.0f64).to_bits()
        );
        assert_eq!(
            segment.position(1.0).unwrap()[0].to_bits(),
            0.0f64.to_bits()
        );
    }

    #[test]
    fn extreme_finite_derivatives_keep_unit_tangents() {
        let tiny = f64::from_bits(1);
        let large = f64::from_bits(0x7fd0_0000_0000_0000);
        let paths = [
            MotionPath {
                segments: vec![PathSegment::Line {
                    start: [0.0; 2],
                    end: [tiny; 2],
                }],
                transform: Affine2::default(),
            },
            MotionPath {
                segments: vec![PathSegment::CubicBezier {
                    start: [0.0; 2],
                    control1: [large; 2],
                    control2: [large; 2],
                    end: [large; 2],
                }],
                transform: Affine2::default(),
            },
        ];
        for path in paths {
            let compiled = path.compile(&PathLimits::default()).unwrap();
            assert!(compiled.approximate_length().is_finite());
            let sample = compiled.sample(0.0).unwrap();
            // Both analytic derivatives point exactly along the positive diagonal.
            for component in sample.tangent {
                assert!((component - std::f64::consts::FRAC_1_SQRT_2).abs() < 2.0 * f64::EPSILON);
            }
            assert!((sample.tangent[0].hypot(sample.tangent[1]) - 1.0).abs() < 2.0 * f64::EPSILON);
            assert_eq!(sample.angle_degrees, 45.0);
            let reversed = compiled
                .sample_timeline(TimelineSample {
                    local_frame: 0,
                    iteration: 0,
                    reversed: true,
                    progress: 0.0,
                })
                .unwrap();
            assert_eq!(reversed.tangent, [-sample.tangent[0], -sample.tangent[1]]);
            assert_eq!(reversed.angle_degrees, -135.0);
        }
    }

    #[test]
    fn subnormal_cubic_controls_keep_their_analytic_direction() {
        let tiny = f64::from_bits(1);
        let path = MotionPath {
            segments: vec![PathSegment::CubicBezier {
                start: [0.0, 0.0],
                control1: [tiny, 2.0 * tiny],
                control2: [2.0 * tiny, 4.0 * tiny],
                end: [3.0 * tiny, 6.0 * tiny],
            }],
            transform: Affine2::default(),
        }
        .compile(&PathLimits::default())
        .unwrap();
        // Equally spaced collinear controls have constant derivative direction
        // [1, 2] at every parameter, independently of the arc-length lookup.
        let expected = [1.0 / 5.0_f64.sqrt(), 2.0 / 5.0_f64.sqrt()];
        for progress in [0.0, 0.125, 0.5, 0.875, 1.0] {
            let sample = path.sample(progress).unwrap();
            for (actual, expected) in sample.tangent.into_iter().zip(expected) {
                assert!((actual - expected).abs() <= 2.0 * f64::EPSILON);
            }
        }
    }

    fn line() -> MotionPath {
        MotionPath {
            segments: vec![PathSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            }],
            transform: Affine2::default(),
        }
    }

    #[test]
    fn closed_cubic_cannot_alias_to_zero_length_at_low_requested_resolution() {
        // The endpoints and midpoint coincide, despite nonzero motion between them.
        let path = MotionPath {
            segments: vec![PathSegment::CubicBezier {
                start: [0.0, 0.0],
                control1: [1.0, 0.0],
                control2: [-1.0, 0.0],
                end: [0.0, 0.0],
            }],
            transform: Affine2::default(),
        };
        for requested_steps in [1, 2] {
            let limits = PathLimits {
                samples_per_curve: requested_steps,
                ..PathLimits::default()
            };
            let compiled = path.compile(&limits).unwrap();
            assert_eq!(compiled.lookup_entries(), 4);
            assert!(compiled.approximate_length() > 0.8);
            assert!(compiled.sample(0.25).unwrap().position[0] > 0.0);
            assert_eq!(compiled.sample(0.0).unwrap().tangent, [1.0, 0.0]);
            assert_eq!(compiled.sample(1.0).unwrap().tangent, [1.0, 0.0]);
            // The effective minimum must be charged before allocating the table.
            assert!(matches!(
                path.compile(&PathLimits {
                    max_lookup_entries: 3,
                    ..limits
                }),
                Err(AnimationError::WorkLimit { .. })
            ));
        }
    }

    #[test]
    fn transformed_lines_arc_lengths_and_reverse_tangents() {
        let mut path = line();
        path.segments.push(PathSegment::Line {
            start: [10.0, 0.0],
            end: [10.0, 10.0],
        });
        path.transform.matrix = [0.0, 2.0, -1.0, 0.0, 5.0, 3.0];
        let compiled = path.compile(&PathLimits::default()).unwrap();
        assert_eq!(compiled.approximate_length(), 30.0);
        assert_eq!(compiled.sample(0.5).unwrap().position, [5.0, 18.0]);
        assert_eq!(compiled.sample(1.0).unwrap().position, [-5.0, 23.0]);
        let mapping = TimelineMapping {
            start_frame: u64::MAX - 2,
            delay_frames: 0,
            stagger_frames: 0,
            duration_frames: 3,
            iterations: Some(1),
            direction: PlaybackDirection::Reverse,
        };
        let sample = compiled
            .sample_timeline(mapping.map(u64::MAX, 0).unwrap().unwrap())
            .unwrap();
        assert_eq!(sample.position, [5.0, 3.0]);
        assert_eq!(sample.tangent, [-0.0, -1.0]);
        assert_eq!(sample.angle_degrees, -90.0);
    }

    #[test]
    fn cubic_midpoint_stationary_and_work_bounds() {
        let mut path = MotionPath {
            segments: vec![PathSegment::CubicBezier {
                start: [0.0, 0.0],
                control1: [0.0, 10.0],
                control2: [10.0, 10.0],
                end: [10.0, 0.0],
            }],
            transform: Affine2::default(),
        };
        let compiled = path.compile(&PathLimits::default()).unwrap();
        let midpoint = compiled.sample(0.5).unwrap();
        assert!((midpoint.position[0] - 5.0).abs() < 1e-12);
        assert!((midpoint.position[1] - 7.5).abs() < 1e-12);
        assert!((midpoint.tangent[0] - 1.0).abs() < 1e-12);
        assert!((compiled.approximate_length() - 20.0).abs() < 0.01);
        assert!(
            path.compile(&PathLimits {
                max_lookup_entries: 64,
                ..PathLimits::default()
            })
            .is_err()
        );
        assert!(
            path.compile(&PathLimits {
                samples_per_curve: u32::MAX,
                ..PathLimits::default()
            })
            .is_err()
        );
        path.segments = vec![PathSegment::Line {
            start: [2.0, 3.0],
            end: [2.0, 3.0],
        }];
        assert_eq!(
            path.compile(&PathLimits::default())
                .unwrap()
                .sample(0.4)
                .unwrap()
                .tangent,
            [0.0, 0.0]
        );
    }

    #[test]
    fn sampled_timeline_path_uses_fractional_progress_and_exact_reverse_orientation() {
        let path = MotionPath {
            segments: vec![PathSegment::Line {
                start: [0.0, 0.0],
                end: [10.0, 0.0],
            }],
            transform: Affine2::default(),
        };
        let compiled = path.compile(&PathLimits::default()).unwrap();
        let sample = TimelineSampleAt {
            local: rve_core::FrameSample::new(0, 1, 4).unwrap(),
            iteration: 0,
            reversed: true,
            progress: 0.25,
        };
        let result = compiled.sample_timeline_at(sample).unwrap();
        assert_eq!(result.position, [2.5, 0.0]);
        assert_eq!(result.tangent, [-1.0, -0.0]);
        assert_eq!(result.angle_degrees.abs(), 180.0);
    }

    #[test]
    fn invalid_and_overflowing_geometry_returns_errors() {
        let mut path = line();
        path.transform.matrix[0] = f64::MAX;
        assert!(path.compile(&PathLimits::default()).is_err());
        path = line();
        path.segments.push(PathSegment::Line {
            start: [11.0, 0.0],
            end: [12.0, 0.0],
        });
        assert!(path.compile(&PathLimits::default()).is_err());
        path = line();
        path.transform.matrix[0] = f64::NAN;
        assert!(path.compile(&PathLimits::default()).is_err());
        assert!(
            line()
                .compile(&PathLimits::default())
                .unwrap()
                .sample(f64::INFINITY)
                .is_err()
        );
        assert!(serde_json::from_str::<MotionPath>(r#"{"segments":[],"extra":1}"#).is_err());
    }

    #[test]
    fn subnormal_lengths_and_nonuniform_cubic_parameterization() {
        let mut path = line();
        path.segments = vec![PathSegment::Line {
            start: [0.0, 0.0],
            end: [f64::from_bits(1), 0.0],
        }];
        let compiled = path.compile(&PathLimits::default()).unwrap();
        assert_eq!(compiled.sample(0.1).unwrap().position, [0.0, 0.0]);
        assert_eq!(
            compiled.sample(1.0).unwrap().position,
            [f64::from_bits(1), 0.0]
        );
        path.segments = vec![PathSegment::CubicBezier {
            start: [0.0, 0.0],
            control1: [0.0, 0.0],
            control2: [0.0, 0.0],
            end: [10.0, 0.0],
        }];
        // Raw parameter t=.5 gives x=1.25; arc-length lookup instead approaches x=5.
        let compiled = path.compile(&PathLimits::default()).unwrap();
        assert!((compiled.sample(0.5).unwrap().position[0] - 5.0).abs() < 0.003);
    }

    proptest! {
        #[test]
        fn random_access_line_and_reverse_positions(progress in 0.0f64..1.0, x in -1000.0f64..1000.0, scale in 0.01f64..100.0) {
            let mut path = line();
            path.transform.matrix = [scale, 0.0, 0.0, 1.0, x, 0.0];
            let compiled = path.compile(&PathLimits::default()).unwrap();
            let before = compiled.sample(progress).unwrap();
            let _ = compiled.sample(1.0).unwrap();
            prop_assert_eq!(before, compiled.sample(progress).unwrap());
            prop_assert!((before.position[0] - (x + 10.0 * scale * progress)).abs() < 1e-9);
            let reverse = compiled.sample(1.0 - progress).unwrap();
            prop_assert!((before.position[0] + reverse.position[0] - (2.0 * x + 10.0 * scale)).abs() < 1e-9);
        }

        #[test]
        fn cubic_symmetry_and_tangent_unit_length(progress in 0.001f64..0.999, width in 1.0f64..1000.0, height in 1.0f64..1000.0) {
            let path = MotionPath { segments: vec![PathSegment::CubicBezier {
                start: [0.0, 0.0], control1: [0.0, height], control2: [width, height], end: [width, 0.0],
            }], transform: Affine2::default() };
            let compiled = path.compile(&PathLimits::default()).unwrap();
            let a = compiled.sample(progress).unwrap();
            let b = compiled.sample(1.0 - progress).unwrap();
            prop_assert!((a.position[0] + b.position[0] - width).abs() < 1e-8);
            prop_assert!((a.position[1] - b.position[1]).abs() < 1e-8);
            prop_assert!((a.tangent[0].hypot(a.tangent[1]) - 1.0).abs() < 1e-12);
        }
    }
}
