//! Differential decimal tests for versioned numeric admission.

use rve_scene::{Effect, Scene, parse_scene_bytes};

// Adjacent positive f32 values have exact f64 midpoints. Appending a decimal
// digit beyond a long exact expansion creates a value infinitesimally above it.
fn neighboring_decimal(midpoint: f64, above: bool) -> String {
    // 170 places also represent the smallest f32 subnormal midpoint exactly.
    let mut text = format!("{midpoint:.170}");
    if above {
        text.push('1');
    } else {
        // Borrow one at the final decimal place to move just below the midpoint.
        let mut bytes = text.into_bytes();
        let mut cursor = bytes.len() - 1;
        loop {
            if bytes[cursor] == b'.' {
                cursor -= 1;
                continue;
            }
            if bytes[cursor] > b'0' {
                bytes[cursor] -= 1;
                break;
            }
            bytes[cursor] = b'9';
            cursor -= 1;
        }
        text = String::from_utf8(bytes).unwrap();
    }
    text
}

#[test]
fn tagged_f32_midpoint_decimals_match_direct_rounding_across_many_values() {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/float-impact-v1/scene-positive.json"
    ))
    .unwrap();
    value["schema_version"] = 20.into();
    value["name"] = "escaped \\\"123.4500\\\" and 0.5 stay text".into();
    value["seed"] = u64::MAX.into();
    value["layers"][0]["effects"] = serde_json::json!([{
        "type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1,1,1,1]
    }]);
    let template = serde_json::to_string(&value).unwrap();
    assert_eq!(template.matches("\"threshold\":0.5").count(), 1);
    let mut state = 0x9e37_79b9_u32;
    for index in 0..512 {
        // Exercise the zero/subnormal and subnormal/normal boundaries explicitly.
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let lower = match index {
            0 => 0,
            1 => 0x007f_ffff,
            _ => state % 0x3f7f_ffff,
        };
        let midpoint =
            (f64::from(f32::from_bits(lower)) + f64::from(f32::from_bits(lower + 1))) / 2.0;
        for above in [false, true] {
            for negative in [false, true] {
                // Parsing and semantic validation are deliberately separate APIs.
                let decimal = format!(
                    "{}{}",
                    if negative { "-" } else { "" },
                    neighboring_decimal(midpoint, above)
                );
                let expected = decimal.parse::<f32>().unwrap();
                let wire =
                    template.replace("\"threshold\":0.5", &format!("\"threshold\":{decimal}"));
                let scene = parse_scene_bytes(wire.as_bytes()).unwrap();
                let Effect::AlphaOutline { threshold, .. } = scene.layers[0].effects[0] else {
                    panic!("expected tagged alpha outline");
                };
                assert_eq!(threshold.to_bits(), expected.to_bits(), "{decimal}");
                assert_eq!(scene.seed, u64::MAX);
                assert_eq!(scene.name, value["name"].as_str().unwrap());
            }
        }
    }
}

#[test]
fn finite_f64_serialized_values_roundtrip_across_exponents() {
    let mut scene: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/float-impact-v1/scene-positive.json"
    ))
    .unwrap();
    scene.schema_version = 20;
    let mut state = 0xfeed_0123_4567_89ab_u64;
    let mut checked = 0;
    while checked < 4096 {
        // All finite magnitudes here satisfy the existing scene coordinate bound.
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let value = f64::from_bits(state);
        if !value.is_finite() || value.abs() > 1_000_000_000.0 {
            continue;
        }
        scene.layers[0].transform.x = value;
        let encoded = serde_json::to_vec(&scene).unwrap();
        let result = parse_scene_bytes(&encoded).unwrap();
        assert_eq!(result.layers[0].transform.x.to_bits(), value.to_bits());
        checked += 1;
    }
}
