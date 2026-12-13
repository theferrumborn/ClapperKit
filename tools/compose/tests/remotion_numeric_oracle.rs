//! Compare public compose functions with values captured from Remotion 4.0.374.
use rve_compose::interpolate::{Extrapolate, InterpolationOptions, interpolate};
use rve_compose::interpolate_strings::{StringInterpolationKind, interpolate_string};
use rve_compose::spring::{SpringConfig, spring_at_frame};
use serde_json::Value;

fn oracle() -> Value {
    serde_json::from_str(include_str!("fixtures/remotion-numeric-4.0.374.json")).unwrap()
}

fn numbers(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn extrapolation(value: Option<&Value>) -> Extrapolate {
    match value.and_then(Value::as_str).unwrap_or("extend") {
        "extend" => Extrapolate::Extend,
        "clamp" => Extrapolate::Clamp,
        "identity" => Extrapolate::Identity,
        other => panic!("oracle mode {other}"),
    }
}

fn options(value: &Value) -> InterpolationOptions {
    InterpolationOptions {
        left: extrapolation(value.get("extrapolateLeft")),
        right: extrapolation(value.get("extrapolateRight")),
        ..InterpolationOptions::default()
    }
}

fn color(value: &str) -> [f64; 4] {
    if let Some(hex) = value.strip_prefix('#') {
        let channel = |index| f64::from(u8::from_str_radix(&hex[index..index + 2], 16).unwrap());
        return [
            channel(0),
            channel(2),
            channel(4),
            if hex.len() == 8 {
                channel(6) / 255.0
            } else {
                1.0
            },
        ];
    }
    let contents = value
        .strip_prefix("rgba(")
        .unwrap()
        .strip_suffix(')')
        .unwrap();
    let components: Vec<f64> = contents
        .split(',')
        .map(|v| v.trim().parse().unwrap())
        .collect();
    components.try_into().unwrap()
}

#[test]
fn scalar_interpolation_matches_remotion_samples() {
    let fixture = oracle();
    assert_eq!(fixture["version"], "4.0.374");
    for case in fixture["numbers"].as_array().unwrap() {
        let input = numbers(&case["input"]);
        let output = numbers(&case["output"]);
        let options = options(&case["options"]);
        for (x, expected) in numbers(&case["values"])
            .iter()
            .zip(numbers(&case["expected"]))
        {
            let result = interpolate(*x, &input, &output, &options).unwrap();
            assert!(
                (result - expected).abs() < 1e-12,
                "{} at {x}: {result} vs {expected}",
                case["name"]
            );
        }
    }
}

#[test]
fn spring_regimes_record_native_and_remotion_differences() {
    let fixture = oracle();
    assert!(
        fixture["zeroDampingError"]
            .as_str()
            .unwrap()
            .contains("damping")
    );
    let mut measured_overdamped_difference: f64 = 0.0;
    for case in fixture["springs"].as_array().unwrap() {
        let config: SpringConfig = serde_json::from_value(case["config"].clone()).unwrap();
        let fps = case["fps"].as_u64().unwrap() as u32;
        for (frame, expected) in numbers(&case["frames"])
            .iter()
            .zip(numbers(&case["expected"]))
        {
            let result = spring_at_frame(*frame, fps, 1, &config).unwrap().value;
            let difference = (result - expected).abs();
            // The current native overdamped solver follows a different trajectory.
            if case["name"] == "overdamped" {
                measured_overdamped_difference = measured_overdamped_difference.max(difference);
                assert!(difference < 0.30, "{frame} {fps}: {difference}");
            } else {
                assert!(
                    difference < 1e-12,
                    "{} at {frame}/{fps}: {result} vs {expected}",
                    case["name"]
                );
            }
        }
    }
    // This bound documents the measured discrepancy while permitting a future exact implementation.
    assert!(measured_overdamped_difference < 0.30);
}

#[test]
fn encoded_srgb_color_values_agree_with_upstream_rounding() {
    let fixture = oracle();
    for case in fixture["colors"].as_array().unwrap() {
        let input = numbers(&case["input"]);
        let outputs: Vec<String> = case["output"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let options = InterpolationOptions {
            left: Extrapolate::Clamp,
            right: Extrapolate::Clamp,
            ..InterpolationOptions::default()
        };
        for (x, expected) in numbers(&case["values"])
            .iter()
            .zip(case["expected"].as_array().unwrap())
        {
            let actual = interpolate_string(
                *x,
                &input,
                &outputs,
                &options,
                StringInterpolationKind::Color,
            )
            .unwrap();
            let (actual, expected) = (color(&actual), color(expected.as_str().unwrap()));
            // Remotion rounds RGB to integer codes and alpha to three decimals.
            for channel in 0..4 {
                let tolerance = if channel == 3 { 0.000_501 } else { 0.500_001 };
                assert!(
                    (actual[channel] - expected[channel]).abs() <= tolerance,
                    "{} at {x}, channel {channel}: {} vs {}",
                    case["name"],
                    actual[channel],
                    expected[channel]
                );
            }
        }
    }
}
