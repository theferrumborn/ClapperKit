//! Deterministic frame/value interpolation for code-first compositions.
//!
//! Inspired by Remotion's numeric interpolation API; CSS strings and browser
//! semantics are outside this module's scope.
//!
//! Additional easing equations are adapted from motion-canvas-rs at commit
//! 276ff552b6111921df36846d9a7866e21c111d04. Its MIT notice is retained in
//! docs/THIRD_PARTY_MOTION_CANVAS_RS.md.

/// Behavior outside either end of the authored input range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Extrapolate {
    #[default]
    Extend,
    Clamp,
    Wrap,
    Identity,
}

/// Curves are evaluated independently for each segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Linear,
    InQuad,
    OutQuad,
    InOutQuad,
    InCubic,
    OutCubic,
    InOutCubic,
    InQuart,
    OutQuart,
    InOutQuart,
    InQuint,
    OutQuint,
    InOutQuint,
    InSine,
    OutSine,
    InOutSine,
    InExpo,
    OutExpo,
    InOutExpo,
    InCirc,
    OutCirc,
    InOutCirc,
    InBack,
    OutBack,
    InOutBack,
    InElastic,
    OutElastic,
    InOutElastic,
    InBounce,
    OutBounce,
    InOutBounce,
    Step,
}

impl Curve {
    fn evaluate(self, t: f64) -> f64 {
        match self {
            Self::Linear => t,
            Self::InQuad => t * t,
            Self::OutQuad => t * (2.0 - t),
            Self::InOutQuad if t < 0.5 => 2.0 * t * t,
            Self::InOutQuad => 1.0 - 2.0 * (1.0 - t) * (1.0 - t),
            Self::InCubic => t.powi(3),
            Self::OutCubic => (t - 1.0).powi(3) + 1.0,
            Self::InOutCubic if t < 0.5 => 4.0 * t.powi(3),
            Self::InOutCubic => 0.5 * (2.0 * t - 2.0).powi(3) + 1.0,
            Self::InQuart => t.powi(4),
            Self::OutQuart => 1.0 - (t - 1.0).powi(4),
            Self::InOutQuart if t < 0.5 => 8.0 * t.powi(4),
            Self::InOutQuart => 1.0 - 8.0 * (t - 1.0).powi(4),
            Self::InQuint => t.powi(5),
            Self::OutQuint => 1.0 + (t - 1.0).powi(5),
            Self::InOutQuint if t < 0.5 => 16.0 * t.powi(5),
            Self::InOutQuint => 1.0 + 16.0 * (t - 1.0).powi(5),
            Self::InSine => 1.0 - (t * std::f64::consts::FRAC_PI_2).cos(),
            Self::OutSine => (t * std::f64::consts::FRAC_PI_2).sin(),
            Self::InOutSine => 0.5 * (1.0 - (std::f64::consts::PI * t).cos()),
            // Preserve exact authored endpoints for exponential and elastic curves.
            Self::InExpo if t == 0.0 => 0.0,
            Self::InExpo => 2.0_f64.powf(10.0 * t - 10.0),
            Self::OutExpo if t == 1.0 => 1.0,
            Self::OutExpo => 1.0 - 2.0_f64.powf(-10.0 * t),
            Self::InOutExpo if t == 0.0 || t == 1.0 => t,
            Self::InOutExpo if t < 0.5 => 0.5 * 2.0_f64.powf(20.0 * t - 10.0),
            Self::InOutExpo => 1.0 - 0.5 * 2.0_f64.powf(-20.0 * t + 10.0),
            Self::InCirc => 1.0 - (1.0 - t * t).sqrt(),
            Self::OutCirc => (1.0 - (t - 1.0).powi(2)).sqrt(),
            Self::InOutCirc if t < 0.5 => 0.5 * (1.0 - (1.0 - (2.0 * t).powi(2)).sqrt()),
            Self::InOutCirc => 0.5 * ((1.0 - (2.0 * t - 2.0).powi(2)).sqrt() + 1.0),
            Self::InBack => t * t * (2.70158 * t - 1.70158),
            Self::OutBack => (t - 1.0).powi(2) * (2.70158 * (t - 1.0) + 1.70158) + 1.0,
            Self::InOutBack if t < 0.5 => {
                let s = 1.70158 * 1.525;
                0.5 * (2.0 * t).powi(2) * ((s + 1.0) * 2.0 * t - s)
            }
            Self::InOutBack => {
                let s = 1.70158 * 1.525;
                0.5 * ((2.0 * t - 2.0).powi(2) * ((s + 1.0) * (2.0 * t - 2.0) + s) + 2.0)
            }
            Self::InElastic | Self::OutElastic | Self::InOutElastic if t == 0.0 || t == 1.0 => t,
            Self::InElastic => {
                -2.0_f64.powf(10.0 * (t - 1.0)) * ((t - 1.1) * 5.0 * std::f64::consts::PI).sin()
            }
            Self::OutElastic => {
                2.0_f64.powf(-10.0 * t) * ((t - 0.1) * 5.0 * std::f64::consts::PI).sin() + 1.0
            }
            Self::InOutElastic if t < 0.5 => {
                -0.5 * 2.0_f64.powf(10.0 * (2.0 * t - 1.0))
                    * ((2.0 * t - 1.1) * 5.0 * std::f64::consts::PI).sin()
            }
            Self::InOutElastic => {
                0.5 * 2.0_f64.powf(-10.0 * (2.0 * t - 1.0))
                    * ((2.0 * t - 1.1) * 5.0 * std::f64::consts::PI).sin()
                    + 1.0
            }
            Self::InBounce => 1.0 - bounce_out(1.0 - t),
            Self::OutBounce => bounce_out(t),
            Self::InOutBounce if t < 0.5 => 0.5 * (1.0 - bounce_out(1.0 - 2.0 * t)),
            Self::InOutBounce => 0.5 * bounce_out(2.0 * t - 1.0) + 0.5,
            Self::Step => {
                if t < 1.0 {
                    0.0
                } else {
                    1.0
                }
            }
        }
    }
}

// Piecewise bounce follows the original motion-canvas-rs easing equations.
fn bounce_out(mut t: f64) -> f64 {
    let n = 7.5625;
    let d = 2.75;
    if t < 1.0 / d {
        return n * t * t;
    }
    if t < 2.0 / d {
        t -= 1.5 / d;
        return n * t * t + 0.75;
    }
    if t < 2.5 / d {
        t -= 2.25 / d;
        return n * t * t + 0.9375;
    }
    t -= 2.625 / d;
    n * t * t + 0.984375
}

/// Optional signed-area scale interpolation instead of direct scalar values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputMapping {
    #[default]
    Linear,
    PerceptualScale,
}

#[derive(Clone, Debug, Default)]
pub struct InterpolationOptions {
    pub left: Extrapolate,
    pub right: Extrapolate,
    /// No entries means linear, one entry applies globally, otherwise one per segment.
    pub curves: Vec<Curve>,
    pub output: OutputMapping,
    /// Positive step quantizes input before segment lookup.
    pub posterize: Option<f64>,
}

/// Map a finite value through matching ordered scalar ranges.
pub fn interpolate(
    input: f64,
    input_range: &[f64],
    output_range: &[f64],
    options: &InterpolationOptions,
) -> Result<f64, String> {
    if !input.is_finite()
        || input_range.is_empty()
        || input_range.len() != output_range.len()
        || input_range.len() > 4096
    {
        return Err(
            "interpolation requires a finite input and equally sized ranges of 1..=4096 values"
                .into(),
        );
    }
    if input_range
        .iter()
        .chain(output_range)
        .any(|number| !number.is_finite())
        || input_range.windows(2).any(|window| window[0] >= window[1])
    {
        return Err(
            "interpolation inputs must increase strictly and all range values must be finite"
                .into(),
        );
    }
    if !(options.curves.is_empty()
        || options.curves.len() == 1
        || options.curves.len() == input_range.len() - 1)
    {
        return Err("easing count must be one or match the segment count".into());
    }
    let value = if let Some(step) = options.posterize {
        if !step.is_finite() || step <= 0.0 {
            return Err("posterize step must be positive and finite".into());
        }
        let quantized = (input / step).floor() * step;
        if !quantized.is_finite() {
            return Err("posterized value exceeds numerical bounds".into());
        }
        quantized
    } else {
        input
    };
    if input_range.len() == 1 {
        return Ok(output_range[0]);
    }
    let first = input_range[0];
    let last = input_range[input_range.len() - 1];
    let mode = if value < first {
        Some(options.left)
    } else if value > last {
        Some(options.right)
    } else {
        None
    };
    let value = match mode {
        Some(Extrapolate::Identity) => return Ok(value),
        Some(Extrapolate::Clamp) => value.clamp(first, last),
        Some(Extrapolate::Wrap) => {
            let span = last - first;
            if !span.is_finite() || span <= 0.0 {
                return Err("interpolation range exceeds numerical bounds".into());
            }
            let wrapped = first + (value - first).rem_euclid(span);
            if !wrapped.is_finite() {
                return Err("wrapped input exceeds numerical bounds".into());
            }
            wrapped
        }
        _ => value,
    };
    // Interior keyframes belong to the preceding segment, matching Remotion's boundary choice.
    let segment = input_range
        .partition_point(|bound| *bound < value)
        .saturating_sub(1)
        .min(input_range.len() - 2);
    let (left, right) = (input_range[segment], input_range[segment + 1]);
    let width = right - left;
    let progress = (value - left) / width;
    if !width.is_finite() || !progress.is_finite() {
        return Err("interpolation progress exceeds numerical bounds".into());
    }
    let curve = if options.curves.is_empty() {
        Curve::Linear
    } else if options.curves.len() == 1 {
        options.curves[0]
    } else {
        options.curves[segment]
    };
    let eased = curve.evaluate(progress);
    let map = |v: f64| match options.output {
        OutputMapping::Linear => v,
        OutputMapping::PerceptualScale => v.signum() * v * v,
    };
    let a = map(output_range[segment]);
    let b = map(output_range[segment + 1]);
    let mapped = a * (1.0 - eased) + b * eased;
    let output = match options.output {
        OutputMapping::Linear => mapped,
        OutputMapping::PerceptualScale => mapped.signum() * mapped.abs().sqrt(),
    };
    if !output.is_finite() {
        return Err("interpolation result exceeds numerical bounds".into());
    }
    Ok(output)
}
