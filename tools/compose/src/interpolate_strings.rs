//! Bounded interpolation of matching numeric templates and CSS color literals.
//!
//! Color interpolation uses straight (unassociated) alpha and encoded sRGB
//! components independently; this does not claim general browser CSS semantics.

use super::interpolate::{Extrapolate, InterpolationOptions, OutputMapping, interpolate};

const MAX_VALUES: usize = 256;
const MAX_VALUE_BYTES: usize = 4096;
const MAX_COMPONENTS: usize = 64;

/// Explicitly choose between matching string templates and supported colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringInterpolationKind {
    Template,
    Color,
}

struct Template {
    literals: Vec<String>,
    values: Vec<f64>,
}

/// Interpolate bounded authored strings with the numeric interpolation clock.
///
/// Template values must have identical literal portions, including units. Color
/// values accept hex, `transparent`, and comma-separated `rgb()`/`rgba()`.
/// Strings have no unambiguous numeric identity extrapolation, so it is rejected.
pub fn interpolate_string(
    input: f64,
    input_range: &[f64],
    output_range: &[String],
    options: &InterpolationOptions,
    kind: StringInterpolationKind,
) -> Result<String, String> {
    if input_range.is_empty()
        || input_range.len() != output_range.len()
        || input_range.len() > MAX_VALUES
    {
        return Err("string interpolation requires matching ranges of 1..=256 values".into());
    }
    if output_range
        .iter()
        .any(|value| value.len() > MAX_VALUE_BYTES || value.chars().any(char::is_control))
    {
        return Err(
            "string interpolation value is oversized or contains control characters".into(),
        );
    }
    if options.left == Extrapolate::Identity || options.right == Extrapolate::Identity {
        return Err("identity extrapolation is not defined for string values".into());
    }
    if kind == StringInterpolationKind::Color && options.output != OutputMapping::Linear {
        return Err("color interpolation requires linear numeric channel mapping".into());
    }
    // Validate range, curves and quantization before any endpoint short circuit.
    interpolate(input, input_range, &vec![0.0; input_range.len()], options)?;

    match kind {
        StringInterpolationKind::Template => {
            let parsed = output_range
                .iter()
                .map(|value| parse_template(value))
                .collect::<Result<Vec<_>, _>>()?;
            let first = &parsed[0];
            if first.values.is_empty() || first.values.len() > MAX_COMPONENTS {
                return Err("numeric templates require 1..=64 numeric components".into());
            }
            if parsed.iter().any(|item| {
                item.literals != first.literals || item.values.len() != first.values.len()
            }) {
                return Err(
                    "numeric templates must have matching literal portions and units".into(),
                );
            }
            let mut components = Vec::with_capacity(first.values.len());
            for component in 0..first.values.len() {
                let values = parsed
                    .iter()
                    .map(|item| item.values[component])
                    .collect::<Vec<_>>();
                components.push(interpolate(input, input_range, &values, options)?);
            }
            // Numeric overflow must not be hidden by preserving an authored endpoint.
            if let Some(index) = authored_endpoint(input, input_range, options)? {
                return Ok(output_range[index].clone());
            }
            let mut output = String::new();
            for (component, value) in components.into_iter().enumerate() {
                output.push_str(&first.literals[component]);
                output.push_str(&format_number(value));
            }
            output.push_str(
                first
                    .literals
                    .last()
                    .expect("one literal follows each template"),
            );
            if output.len() > MAX_VALUE_BYTES * 2 {
                return Err("interpolated template exceeds output size limit".into());
            }
            Ok(output)
        }
        StringInterpolationKind::Color => {
            let parsed = output_range
                .iter()
                .map(|value| parse_color(value))
                .collect::<Result<Vec<_>, _>>()?;
            let mut result = [0.0; 4];
            for component in 0..4 {
                let values = parsed
                    .iter()
                    .map(|color| color[component])
                    .collect::<Vec<_>>();
                result[component] =
                    interpolate(input, input_range, &values, options)?.clamp(0.0, 1.0);
            }
            if let Some(index) = authored_endpoint(input, input_range, options)? {
                return Ok(output_range[index].clone());
            }
            Ok(format!(
                "rgba({}, {}, {}, {})",
                format_number(result[0] * 255.0),
                format_number(result[1] * 255.0),
                format_number(result[2] * 255.0),
                format_number(result[3])
            ))
        }
    }
}

fn format_number(value: f64) -> String {
    // Normalize negative zero without rounding intermediate channel values.
    if value == 0.0 {
        "0".into()
    } else {
        value.to_string()
    }
}

fn authored_endpoint(
    input: f64,
    range: &[f64],
    options: &InterpolationOptions,
) -> Result<Option<usize>, String> {
    let mut value = if let Some(step) = options.posterize {
        (input / step).floor() * step
    } else {
        input
    };
    if range.len() == 1 {
        return Ok(Some(0));
    }
    let first = range[0];
    let last = range[range.len() - 1];
    let mode = if value < first {
        Some(options.left)
    } else if value > last {
        Some(options.right)
    } else {
        None
    };
    value = match mode {
        Some(Extrapolate::Clamp) => value.clamp(first, last),
        Some(Extrapolate::Wrap) => first + (value - first).rem_euclid(last - first),
        _ => value,
    };
    if !value.is_finite() {
        return Err("string interpolation clock exceeds numerical bounds".into());
    }
    Ok(range.iter().position(|bound| *bound == value))
}

fn parse_template(input: &str) -> Result<Template, String> {
    let bytes = input.as_bytes();
    let mut at = 0;
    let mut literal_start = 0;
    let mut literals = Vec::new();
    let mut values = Vec::new();
    while at < bytes.len() {
        let boundary = at == 0 || !is_identifier_byte(bytes[at - 1]);
        if !boundary || !starts_number(bytes, at) {
            at += 1;
            continue;
        }
        let start = at;
        if matches!(bytes[at], b'+' | b'-') {
            at += 1;
        }
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
        }
        if at < bytes.len() && bytes[at] == b'.' {
            at += 1;
            while at < bytes.len() && bytes[at].is_ascii_digit() {
                at += 1;
            }
        }
        if at < bytes.len() && matches!(bytes[at], b'e' | b'E') {
            let exponent = at;
            let mut after = at + 1;
            if after < bytes.len() && matches!(bytes[after], b'+' | b'-') {
                after += 1;
            }
            let digits = after;
            while after < bytes.len() && bytes[after].is_ascii_digit() {
                after += 1;
            }
            if after > digits {
                at = after;
            } else {
                at = exponent;
            }
        }
        let value = input[start..at]
            .parse::<f64>()
            .map_err(|_| "invalid numeric template component")?;
        if !value.is_finite() || values.len() >= MAX_COMPONENTS {
            return Err("numeric template component exceeds limits".into());
        }
        // Numeric starts are ASCII boundaries; Unicode literal bytes are preserved exactly.
        literals.push(input[literal_start..start].to_owned());
        values.push(value);
        literal_start = at;
    }
    literals.push(input[literal_start..].to_owned());
    Ok(Template { literals, values })
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'#' | b'.' | b'-') || byte >= 0x80
}

fn starts_number(bytes: &[u8], index: usize) -> bool {
    let mut at = index;
    if matches!(bytes[at], b'+' | b'-') {
        at += 1;
    }
    if at >= bytes.len() {
        return false;
    }
    bytes[at].is_ascii_digit()
        || (bytes[at] == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit))
}

fn parse_color(input: &str) -> Result<[f64; 4], String> {
    let value = input.trim();
    if value.eq_ignore_ascii_case("transparent") {
        return Ok([0.0, 0.0, 0.0, 0.0]);
    }
    if let Some(hex) = value.strip_prefix('#') {
        let digits = hex.as_bytes();
        if !matches!(digits.len(), 3 | 4 | 6 | 8) || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err("color hex must have 3, 4, 6 or 8 hexadecimal digits".into());
        }
        let nibble = |byte: u8| (byte as char).to_digit(16).expect("hex digits checked") as u8;
        let mut rgba = [0.0, 0.0, 0.0, 1.0];
        if digits.len() <= 4 {
            for (index, digit) in digits.iter().enumerate() {
                rgba[index] = f64::from(nibble(*digit) * 17) / 255.0;
            }
        } else {
            for (index, pair) in digits.as_chunks::<2>().0.iter().enumerate() {
                rgba[index] = f64::from(nibble(pair[0]) * 16 + nibble(pair[1])) / 255.0;
            }
        }
        return Ok(rgba);
    }
    let (name, rest) = value.split_once('(').ok_or("unsupported color literal")?;
    let body = rest
        .strip_suffix(')')
        .ok_or("unterminated color function")?;
    let expected = if name.eq_ignore_ascii_case("rgb") {
        3
    } else if name.eq_ignore_ascii_case("rgba") {
        4
    } else {
        return Err("only comma-separated rgb() and rgba() colors are supported".into());
    };
    let parts = body.split(',').map(str::trim).collect::<Vec<_>>();
    if parts.len() != expected || parts.iter().any(|part| part.is_empty()) {
        return Err("color function has invalid channel count".into());
    }
    let percent = parts[0].ends_with('%');
    if parts[..3].iter().any(|part| part.ends_with('%') != percent) {
        return Err("rgb color channels must all use percentages or all use numbers".into());
    }
    let channel = |part: &str, scale: f64| -> Result<f64, String> {
        let raw = part.strip_suffix('%').unwrap_or(part);
        if !is_css_number(raw) {
            return Err("invalid CSS color channel number".into());
        }
        let number = raw.parse::<f64>().map_err(|_| "invalid color channel")?;
        if !number.is_finite() {
            return Err("color channels must be finite".into());
        }
        Ok((number / scale).clamp(0.0, 1.0))
    };
    let scale = if percent { 100.0 } else { 255.0 };
    let alpha = if expected == 4 {
        channel(parts[3], if parts[3].ends_with('%') { 100.0 } else { 1.0 })?
    } else {
        1.0
    };
    Ok([
        channel(parts[0], scale)?,
        channel(parts[1], scale)?,
        channel(parts[2], scale)?,
        alpha,
    ])
}

// CSS number tokens require digits after a decimal point and after an exponent marker.
fn is_css_number(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut at = 0;
    if matches!(bytes.get(at).copied(), Some(b'+' | b'-')) {
        at += 1;
    }
    let start = at;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    let integer_digits = at - start;
    let mut fraction_digits = 0;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        let fraction_start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        fraction_digits = at - fraction_start;
        if fraction_digits == 0 {
            return false;
        }
    }
    if integer_digits == 0 && fraction_digits == 0 {
        return false;
    }
    if matches!(bytes.get(at).copied(), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at).copied(), Some(b'+' | b'-')) {
            at += 1;
        }
        let exponent_start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == exponent_start {
            return false;
        }
    }
    at == bytes.len()
}
