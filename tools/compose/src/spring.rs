//! Frame-driven analytic spring motion for code-first compositions.
//!
//! The model is a damped oscillator, not a promise of Remotion's discrete
//! solver or cross-platform bit-identical transcendental functions. Extremely
//! large phases can lose precision during floating-point argument reduction.

/// Physical spring values use seconds and output units, independent of FPS.
// Keep JSON authoring compatible with the defaults of the Rust API.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpringConfig {
    pub from: f64,
    pub to: f64,
    pub mass: f64,
    pub stiffness: f64,
    pub damping: f64,
    /// Initial output velocity in units per second, at the delay boundary.
    pub initial_velocity: f64,
    pub delay_frames: f64,
    /// Restrict the returned position to the interval between `from` and `to`.
    pub clamp_position: bool,
}

impl Default for SpringConfig {
    fn default() -> Self {
        Self {
            from: 0.0,
            to: 1.0,
            mass: 1.0,
            stiffness: 100.0,
            damping: 10.0,
            initial_velocity: 0.0,
            delay_frames: 0.0,
            clamp_position: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringSample {
    pub value: f64,
    /// Unclamped physical velocity in output units per second.
    pub velocity: f64,
}

/// A conservative continuous-time settlement bound, not the first sampled crossing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum SpringSettling {
    Settled { frame: u64 },
    NotSettledWithinLimit { max_frame: u64 },
    Unbounded,
}

/// Find a conservative frame after which displacement and physical velocity remain bounded.
///
/// The upper envelopes cover continuous time between frames. This may return a
/// later frame than the actual last threshold crossing. `clamp_position` is not
/// used to narrow the physical envelope; velocity always remains unclamped.
/// Undamped motion returns `Unbounded` unless its full envelopes already fit.
pub fn spring_settling_frame(
    config: &SpringConfig,
    fps_numerator: u32,
    fps_denominator: u32,
    position_tolerance: f64,
    velocity_tolerance: f64,
    max_frame: u64,
) -> Result<SpringSettling, String> {
    if !position_tolerance.is_finite()
        || position_tolerance <= 0.0
        || !velocity_tolerance.is_finite()
        || velocity_tolerance <= 0.0
    {
        return Err("settlement tolerances must be positive finite values".into());
    }
    if max_frame > 1_000_000_000 {
        return Err("settlement frame limit exceeds supported range".into());
    }
    // Reuse the evaluator's model and frame-rate admission rules.
    spring_at_frame(0.0, fps_numerator, fps_denominator, config)?;
    let displacement = config.from - config.to;
    let velocity = config.initial_velocity;
    if displacement == 0.0 && velocity == 0.0 {
        return Ok(SpringSettling::Settled { frame: 0 });
    }
    let alpha = config.damping / (2.0 * config.mass);
    let omega_squared = config.stiffness / config.mass;
    let omega = omega_squared.sqrt();
    let ratio = alpha / omega;
    let (position_a, position_b, speed_a, speed_b, decay) = if ratio < 1.0 {
        let frequency = omega * (1.0 - ratio * ratio).sqrt();
        let coefficient = (velocity + alpha * displacement) / frequency;
        let speed_coefficient = (-omega_squared * displacement - alpha * velocity) / frequency;
        (
            displacement.hypot(coefficient),
            0.0,
            velocity.hypot(speed_coefficient),
            0.0,
            alpha,
        )
    } else if ratio == 1.0 {
        let coefficient = velocity + alpha * displacement;
        (
            displacement.abs(),
            coefficient.abs(),
            velocity.abs(),
            (alpha * coefficient).abs(),
            alpha,
        )
    } else {
        let root = (1.0 - (omega / alpha).powi(2)).sqrt();
        let slow = -omega_squared / (alpha * (1.0 + root));
        let fast = -alpha * (1.0 + root);
        let a = (velocity - fast * displacement) / (slow - fast);
        let b = displacement - a;
        // Both terms are bounded by the slower decaying exponential.
        (
            a.abs() + b.abs(),
            0.0,
            (slow * a).abs() + (fast * b).abs(),
            0.0,
            -slow,
        )
    };
    if [position_a, position_b, speed_a, speed_b, decay]
        .iter()
        .any(|value| !value.is_finite())
    {
        return Err("settlement envelope exceeds numerical bounds".into());
    }
    if decay == 0.0 {
        return Ok(
            if position_a <= position_tolerance && speed_a <= velocity_tolerance {
                SpringSettling::Settled { frame: 0 }
            } else {
                SpringSettling::Unbounded
            },
        );
    }
    let activation = config.delay_frames.max(0.0).ceil();
    if activation > max_frame as f64 {
        return Ok(SpringSettling::NotSettledWithinLimit { max_frame });
    }
    // Before an envelope's peak use that peak, ensuring this bound covers all future times.
    let future_bound = |a: f64, b: f64, time: f64| {
        let peak = if b > 0.0 {
            (1.0 / decay - a / b).max(0.0)
        } else {
            0.0
        };
        let t = time.max(peak);
        (a + b * t) * (-decay * t).exp()
    };
    let settled = |frame: u64| {
        let time = ((frame as f64 - config.delay_frames).max(0.0) * f64::from(fps_denominator))
            / f64::from(fps_numerator);
        future_bound(position_a, position_b, time) <= position_tolerance
            && future_bound(speed_a, speed_b, time) <= velocity_tolerance
    };
    if !settled(max_frame) {
        return Ok(SpringSettling::NotSettledWithinLimit { max_frame });
    }
    let mut low = activation as u64;
    let mut high = max_frame;
    while low < high {
        let middle = low + (high - low) / 2;
        if settled(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Ok(SpringSettling::Settled { frame: low })
}

/// Evaluate at a fractional frame using an explicit rational frame rate.
///
/// Before the delay, position is `from` and velocity is zero. At the delay,
/// the configured initial velocity takes effect. Large or nonfinite inputs
/// are rejected instead of silently producing nonfinite scene parameters.
pub fn spring_at_frame(
    frame: f64,
    fps_numerator: u32,
    fps_denominator: u32,
    config: &SpringConfig,
) -> Result<SpringSample, String> {
    let parameters = [
        frame,
        config.from,
        config.to,
        config.mass,
        config.stiffness,
        config.damping,
        config.initial_velocity,
        config.delay_frames,
    ];
    if parameters.iter().any(|value| !value.is_finite())
        || fps_numerator == 0
        || fps_denominator == 0
    {
        return Err("spring requires finite parameters and a positive frame rate".into());
    }
    // Bound model parameters to avoid ill-conditioned overflow and unbounded phases.
    if !(1e-6..=1e6).contains(&config.mass)
        || !(1e-6..=1e6).contains(&config.stiffness)
        || !(0.0..=1e6).contains(&config.damping)
        || config.initial_velocity.abs() > 1e6
        || config.from.abs() > 1e9
        || config.to.abs() > 1e9
        || frame.abs() > 1e9
        || config.delay_frames.abs() > 1e9
    {
        return Err("spring parameters exceed supported bounds".into());
    }
    if frame < config.delay_frames {
        return Ok(SpringSample {
            value: config.from,
            velocity: 0.0,
        });
    }
    let time =
        (frame - config.delay_frames) * f64::from(fps_denominator) / f64::from(fps_numerator);
    let alpha = config.damping / (2.0 * config.mass);
    let omega_squared = config.stiffness / config.mass;
    let omega = omega_squared.sqrt();
    let initial = config.from - config.to;
    let velocity = config.initial_velocity;
    let ratio = alpha / omega;
    let delta = (omega_squared - alpha * alpha).abs().sqrt();
    let phase = delta * time;
    let (displacement, speed) = if ratio == 1.0 {
        // Only the exact critical system uses the critical solution.
        let coefficient = velocity + alpha * initial;
        let decay = (-alpha * time).exp();
        let position = initial + coefficient * time;
        (decay * position, decay * (coefficient - alpha * position))
    } else if (ratio - 1.0).abs() <= 1e-8 && phase <= 0.1 {
        // sinc/sinhc retain the actual near-critical parameters without dividing by a tiny root.
        let square = phase * phase;
        let coefficient = velocity + alpha * initial;
        let (cosine, cardinal, derivative_factor) = if ratio < 1.0 {
            (
                phase.cos(),
                1.0 - square / 6.0 + square * square / 120.0 - square * square * square / 5040.0,
                -delta * phase.sin(),
            )
        } else {
            (
                phase.cosh(),
                1.0 + square / 6.0 + square * square / 120.0 + square * square * square / 5040.0,
                delta * phase.sinh(),
            )
        };
        let position = initial * cosine + coefficient * time * cardinal;
        let derivative = initial * derivative_factor + coefficient * cosine;
        let decay = (-alpha * time).exp();
        (decay * position, decay * (derivative - alpha * position))
    } else if ratio < 1.0 {
        let frequency = omega * (1.0 - ratio * ratio).sqrt();
        let phase = frequency * time;
        let (sin, cos) = phase.sin_cos();
        let coefficient = (velocity + alpha * initial) / frequency;
        let decay = (-alpha * time).exp();
        let position = initial * cos + coefficient * sin;
        let derivative = -initial * frequency * sin + coefficient * frequency * cos;
        (decay * position, decay * (derivative - alpha * position))
    } else {
        // Reciprocal form preserves the slow root when damping is much larger than frequency.
        let root = (1.0 - (omega / alpha).powi(2)).sqrt();
        let slow = -omega_squared / (alpha * (1.0 + root));
        let fast = -alpha * (1.0 + root);
        let a = (velocity - fast * initial) / (slow - fast);
        let b = initial - a;
        let slow_term = a * (slow * time).exp();
        let fast_term = b * (fast * time).exp();
        (slow_term + fast_term, slow * slow_term + fast * fast_term)
    };
    let mut value = config.to + displacement;
    if !value.is_finite() || !speed.is_finite() {
        return Err("spring result exceeds numerical bounds".into());
    }
    if config.clamp_position {
        value = value.clamp(config.from.min(config.to), config.from.max(config.to));
    }
    Ok(SpringSample {
        value,
        velocity: speed,
    })
}
