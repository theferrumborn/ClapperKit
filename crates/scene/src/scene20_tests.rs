//! Exact-decimal Scene20 byte admission and frozen older wire contracts.

use super::*;

fn precision_scene() -> Scene {
    let mut scene: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/float-impact-v1/scene-positive.json"
    ))
    .unwrap();
    // The legacy JSON parser moves this valid camera-relative coordinate by one ULP.
    scene.layers[0].transform.x = f64::from_bits(0x4197_d783_ffff_ffff);
    scene.schema_version = 20;
    scene
}

#[test]
fn exact_bytes_preserve_legacy_counterexample_and_reject_generic_serde() {
    let scene = precision_scene();
    scene.validate().unwrap();
    let bytes = serde_json::to_vec(&scene).unwrap();
    let exact = parse_scene_bytes(&bytes).unwrap();
    assert_eq!(
        exact.layers[0].transform.x.to_bits(),
        scene.layers[0].transform.x.to_bits()
    );
    // No intermediate Value or generic Serde route may silently admit Scene20.
    assert!(serde_json::from_slice::<Scene>(&bytes).is_err());
    assert!(serde_json::from_str::<Scene>(std::str::from_utf8(&bytes).unwrap()).is_err());
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(serde_json::from_value::<Scene>(value).is_err());
    let exact_bytes = serde_json::to_vec(&exact).unwrap();
    assert_eq!(exact_bytes, bytes);
}

#[test]
fn exact_policy_keeps_signed_zero_subnormal_f32_and_full_width_seed() {
    let mut scene = precision_scene();
    scene.layers[0].transform.x = f64::from_bits(1);
    scene.layers[0].transform.y = -0.0;
    scene.layers[0].color[0] = f32::from_bits(0x3d13_ae83);
    scene.seed = u64::MAX;
    let bytes = serde_json::to_vec(&scene).unwrap();
    let reopened = parse_scene_bytes(&bytes).unwrap();
    assert_eq!(reopened.layers[0].transform.x.to_bits(), 1);
    assert_eq!(
        reopened.layers[0].transform.y.to_bits(),
        (-0.0_f64).to_bits()
    );
    assert_eq!(reopened.layers[0].color[0].to_bits(), 0x3d13_ae83);
    assert_eq!(reopened.seed, u64::MAX);
    assert_eq!(serde_json::to_vec(&reopened).unwrap(), bytes);
}

#[test]
fn tagged_f32_decimal_midpoint_rounds_directly_without_changing_f64() {
    let decimal = "0.500000029802322387695312500000000001";
    let direct = decimal.parse::<f32>().unwrap();
    assert_eq!(direct.to_bits(), 0x3f00_0001);
    let mut value = serde_json::to_value(precision_scene()).unwrap();
    // A true f64 field can itself sit exactly at an f32 rounding midpoint.
    let midpoint = 0.5000000298023224_f64;
    value["layers"][0]["transform"]["x"] = serde_json::json!(midpoint);
    value["name"] = serde_json::json!("quoted \\\"0.5000000298023224\\\" stays text");
    value["seed"] = serde_json::json!(u64::MAX);
    value["layers"][0]["effects"] = serde_json::json!([{
        "type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1.0,1.0,1.0,1.0]
    }]);
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{decimal}"));
    let scene = parse_scene_bytes(wire.as_bytes()).unwrap();
    let Effect::AlphaOutline { threshold, .. } = scene.layers[0].effects[0] else {
        panic!("expected outline");
    };
    // Scene20 repairs Serde's intermediate f64 double-rounding for tagged f32.
    assert_eq!(threshold.to_bits(), direct.to_bits());
    assert_eq!(scene.layers[0].transform.x.to_bits(), midpoint.to_bits());
    assert_eq!(scene.seed, u64::MAX);
    assert_eq!(scene.name, "quoted \\\"0.5000000298023224\\\" stays text");

    // The other tie direction must choose the lower odd f32 instead of the even upper one.
    let below = "0.500000089406967163085937499999999999";
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{below}"));
    let scene = parse_scene_bytes(wire.as_bytes()).unwrap();
    let Effect::AlphaOutline { threshold, .. } = scene.layers[0].effects[0] else {
        panic!("expected outline");
    };
    assert_eq!(threshold.to_bits(), below.parse::<f32>().unwrap().to_bits());
}

#[test]
fn nested_tags_preserve_direct_f32_subnormal_rounding() {
    let mut value = serde_json::to_value(precision_scene()).unwrap();
    value["layers"][0]["effects"] = serde_json::json!([{
        "type":"palette_quantize",
        "palette":{"colors":[[0,0,0,255],[255,255,255,255]]},
        "alpha":{"type":"binary","threshold":0.5}
    }]);
    // Add an epsilon beyond the exact midpoint between +0 and the smallest f32.
    let midpoint = f64::from(f32::from_bits(1)) / 2.0;
    let text = format!("{midpoint:.160e}");
    let (mantissa, exponent) = text.split_once('e').unwrap();
    let decimal = format!("{mantissa}1e{exponent}");
    let direct = decimal.parse::<f32>().unwrap();
    assert_eq!(direct.to_bits(), 1);
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{decimal}"));
    let scene = parse_scene_bytes(wire.as_bytes()).unwrap();
    let Effect::PaletteQuantize {
        alpha: PaletteAlpha::Binary { threshold },
        ..
    } = scene.layers[0].effects[0]
    else {
        panic!("expected nested binary palette alpha");
    };
    assert_eq!(threshold.to_bits(), direct.to_bits());
}

#[test]
fn extreme_ambiguous_f32_overflow_fails_closed_and_integer_tokens_survive() {
    let mut value = serde_json::to_value(precision_scene()).unwrap();
    value["layers"][0]["effects"] = serde_json::json!([{
        "type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1.0,1.0,1.0,1.0]
    }]);
    // This lies just above the midpoint between finite f32::MAX and infinity.
    let midpoint = f64::from(f32::MAX) + 2_f64.powi(103);
    let text = format!("{midpoint:.160e}");
    let (mantissa, exponent) = text.split_once('e').unwrap();
    let decimal = format!("{mantissa}1e{exponent}");
    assert!(decimal.parse::<f32>().unwrap().is_infinite());
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{decimal}"));
    // Overflow must never become an admitted valid scene; validation is separate
    // from the public parser, which also supports inspecting invalid documents.
    if let Ok(scene) = parse_scene_bytes(wire.as_bytes()) {
        assert!(scene.validate().is_err());
    }
    // A midpoint rounded to infinity in Serde's buffer must never be accepted
    // as a valid tagged f32, even when direct rounding yields finite f32::MAX.
    let below = "340282356779733661637539395458142568447.999999999999999999999";
    assert_eq!(below.parse::<f32>().unwrap(), f32::MAX);
    assert!((below.parse::<f64>().unwrap() as f32).is_infinite());
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"threshold\":0.5", &format!("\"threshold\":{below}"));
    if let Ok(scene) = parse_scene_bytes(wire.as_bytes()) {
        assert!(scene.validate().is_err());
    }
    // An f64 field is still preserved even when the same token overflows f32.
    value["layers"][0]["effects"] = serde_json::json!([]);
    value["layers"][0]["transform"]["x"] = serde_json::json!(0.5);
    let wire = serde_json::to_string(&value)
        .unwrap()
        .replace("\"x\":0.5", &format!("\"x\":{decimal}"));
    let parsed = parse_scene_bytes(wire.as_bytes()).unwrap();
    assert_eq!(
        parsed.layers[0].transform.x.to_bits(),
        decimal.parse::<f64>().unwrap().to_bits()
    );
    // Preserve full-width JSON integers through the unmodified integer path.
    let mut scene = precision_scene();
    scene.seed = u64::MAX;
    scene.duration_frames = u64::MAX;
    let bytes = serde_json::to_vec(&scene).unwrap();
    let parsed = parse_scene_bytes(&bytes).unwrap();
    assert_eq!(parsed.seed, u64::MAX);
    assert_eq!(parsed.duration_frames, u64::MAX);
}

#[test]
fn emitted_f32_and_f64_values_roundtrip_across_deterministic_bit_samples() {
    let mut scene = precision_scene();
    scene.layers[0].effects = vec![
        serde_json::from_value(serde_json::json!({
            "type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1.0,1.0,1.0,1.0]
        }))
        .unwrap(),
    ];
    let mut state = 0x76a5_03cd_20a1_945b_u64;
    for _ in 0..2048 {
        // Deterministic bit patterns cover many exponents and both serialization paths.
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let expected_f64 = f64::from_bits(0x3fe0_0000_0000_0000 | (state & 0x000f_ffff_ffff_ffff));
        let expected_f32 = f32::from_bits((state as u32) % 0x3f80_0001);
        scene.layers[0].transform.x = expected_f64;
        scene.layers[0].color[0] = expected_f32;
        let Effect::AlphaOutline { threshold, .. } = &mut scene.layers[0].effects[0] else {
            unreachable!()
        };
        *threshold = expected_f32;
        let bytes = serde_json::to_vec(&scene).unwrap();
        let parsed = parse_scene_bytes(&bytes).unwrap();
        assert_eq!(
            parsed.layers[0].transform.x.to_bits(),
            expected_f64.to_bits()
        );
        assert_eq!(parsed.layers[0].color[0].to_bits(), expected_f32.to_bits());
        let Effect::AlphaOutline { threshold, .. } = &parsed.layers[0].effects[0] else {
            unreachable!()
        };
        assert_eq!(threshold.to_bits(), expected_f32.to_bits());
    }
}

#[test]
fn legacy_policy_schema_and_version_probe_remain_strict() {
    let mut scene = precision_scene();
    scene.schema_version = 19;
    let bytes = serde_json::to_vec(&scene).unwrap();
    let historical: Scene = serde_json::from_slice(&bytes).unwrap();
    let admitted = parse_scene_bytes(&bytes).unwrap();
    assert_eq!(
        admitted.layers[0].transform.x.to_bits(),
        historical.layers[0].transform.x.to_bits()
    );
    assert_ne!(
        admitted.layers[0].transform.x.to_bits(),
        scene.layers[0].transform.x.to_bits()
    );
    assert!(parse_scene_bytes_with_limit(&bytes, bytes.len() as u64 - 1).is_err());
    let duplicate = br#"{"schema_version":20,"schema_version":19}"#;
    assert!(parse_scene_bytes(duplicate).is_err());
    let frozen: serde_json::Value =
        serde_json::from_str(include_str!("../../../schema/scene-v19.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(19).unwrap(), frozen);
}
