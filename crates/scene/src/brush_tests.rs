use crate::*;
use serde_json::{Value, json};

#[test]
fn brush_schema_length_domains_exclude_zero_without_restricting_positive_fractions() {
    let schema = serde_json::to_value(schemars::schema_for!(BrushStroke)).unwrap();
    for field in ["width", "spacing"] {
        assert_eq!(schema["properties"][field]["exclusiveMinimum"], 0.0);
        assert!(schema["properties"][field].get("minimum").is_none());
    }
    assert_eq!(
        schema["$defs"]["BrushGrain"]["properties"]["cell_size"]["exclusiveMinimum"],
        0.0
    );
}

fn stroke() -> Value {
    json!({"source":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"line","to":[20,0]}]}},
        "width":4,"spacing":2,"tip":{"aspect":1,"angle_deg":0,"hardness":0.5},
        "opacity":0.5,"pigment_variation":0.2,"jitter":0.1,"grain":{"amount":0.2,"cell_size":1},"seed":7})
}
fn wire() -> Value {
    json!({"schema_version":13,"name":"brush contracts","width":32,"height":32,
        "fps":{"numerator":60,"denominator":1},"duration_frames":20,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"brush","content":{"type":"brush_stroke","stroke":stroke()},"color":[1,1,1,1]}]})
}
fn scene() -> Scene {
    serde_json::from_value(wire()).unwrap()
}
fn messages(scene: &Scene) -> Vec<ValidationError> {
    scene.validate().unwrap_err()
}
fn brush(scene: &mut Scene) -> &mut BrushStroke {
    let Content::BrushStroke { stroke } = &mut scene.layers[0].content else {
        panic!("brush fixture")
    };
    stroke
}

#[test]
fn brush_wire_is_strict_and_only_optional_tracks_default_to_identity() {
    scene().validate().unwrap();
    let original = wire();
    for pointer in [
        "/layers/0/content",
        "/layers/0/content/stroke",
        "/layers/0/content/stroke/source",
        "/layers/0/content/stroke/source/path",
        "/layers/0/content/stroke/source/path/commands/0",
        "/layers/0/content/stroke/tip",
        "/layers/0/content/stroke/grain",
    ] {
        let mut value = original.clone();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), json!(0));
        assert!(serde_json::from_value::<Scene>(value).is_err(), "{pointer}");
    }
    for field in [
        "source",
        "width",
        "spacing",
        "tip",
        "opacity",
        "pigment_variation",
        "jitter",
        "grain",
        "seed",
    ] {
        let mut value = original.clone();
        value["layers"][0]["content"]["stroke"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<Scene>(value).is_err(), "{field}");
    }
    let mut built = scene();
    assert_eq!(
        brush(&mut built).reveal_at(9),
        vector::RevealRange::default()
    );
    assert_eq!(brush(&mut built).morph_at(9), 0.0);
}

#[test]
fn every_legacy_version_rejects_source_mask_and_dormant_definition_brushes() {
    for version in 1..=12 {
        let mut value = wire();
        value["schema_version"] = json!(version);
        assert!(
            serde_json::from_value::<Scene>(value).is_err(),
            "source {version}"
        );
        let mut value = wire();
        value["schema_version"] = json!(version);
        value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
        value["layers"][0]["content"] = json!({"type":"circle","radius":1});
        assert!(
            serde_json::from_value::<Scene>(value).is_err(),
            "mask {version}"
        );
        let mut built = scene();
        built.schema_version = version;
        assert!(
            messages(&built)
                .iter()
                .any(|e| e.message.contains("brush strokes require schema v13"))
        );
        built.layers[0].mask = Some(
            serde_json::from_value(json!({"content":{"type":"brush_stroke","stroke":stroke()}}))
                .unwrap(),
        );
        built.layers[0].content = Content::Circle { radius: 1.0 };
        assert!(
            messages(&built)
                .iter()
                .any(|e| e.message.contains("brush strokes require schema v13"))
        );
        let mut value = wire();
        value["schema_version"] = json!(version);
        value["compositions"] = json!([{"id":"unused","width":32,"height":32,"duration_frames":20,"background":[0,0,0,0],"layers":value["layers"]}]);
        value["layers"] = json!([]);
        assert!(
            serde_json::from_value::<Scene>(value).is_err(),
            "dormant {version}"
        );
        let mut built = scene();
        built.compositions = vec![serde_json::from_value(json!({"id":"unused","width":32,"height":32,"duration_frames":20,"background":[0,0,0,0],"layers":wire()["layers"]})).unwrap()];
        built.layers.clear();
        built.schema_version = version;
        assert!(
            messages(&built)
                .iter()
                .any(|e| e.message.contains("brush strokes require schema v13"))
        );
    }
}

#[test]
fn brush_parameter_boundaries_and_programmatic_nonfinite_values_fail_structurally() {
    for (pointer, values) in [
        ("/width", vec![0.0, -1.0, 1_000_000_001.0]),
        ("/spacing", vec![0.0, -1.0, 1_000_000_001.0]),
        ("/opacity", vec![-0.001, 1.001]),
        ("/pigment_variation", vec![-0.001, 1.001]),
        ("/jitter", vec![-0.001, 1.001]),
        ("/tip/aspect", vec![0.249, 4.001]),
        ("/tip/angle_deg", vec![-360.001, 360.001]),
        ("/tip/hardness", vec![-0.001, 1.001]),
        ("/grain/amount", vec![-0.001, 1.001]),
        ("/grain/cell_size", vec![0.0, -1.0, 1_000_000_001.0]),
    ] {
        for invalid in values {
            let mut value = wire();
            *value["layers"][0]["content"]["stroke"]
                .pointer_mut(pointer)
                .unwrap() = json!(invalid);
            let built: Scene = serde_json::from_value(value).unwrap();
            assert!(built.validate().is_err(), "{pointer} {invalid}");
        }
    }
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for field in 0..10 {
            let mut built = scene();
            let stroke = brush(&mut built);
            *match field {
                0 => &mut stroke.width,
                1 => &mut stroke.spacing,
                2 => &mut stroke.opacity,
                3 => &mut stroke.pigment_variation,
                4 => &mut stroke.jitter,
                5 => &mut stroke.tip.aspect,
                6 => &mut stroke.tip.angle_deg,
                7 => &mut stroke.tip.hardness,
                8 => &mut stroke.grain.amount,
                _ => &mut stroke.grain.cell_size,
            } = invalid;
            assert!(built.validate().is_err(), "nonfinite field {field}");
        }
    }
    let mut built = scene();
    let stroke = brush(&mut built);
    stroke.width = ResourceLimits::default().max_abs_coordinate;
    stroke.spacing = stroke.width;
    stroke.grain.cell_size = stroke.width;
    stroke.tip.aspect = 0.25;
    stroke.tip.angle_deg = -360.0;
    stroke.tip.hardness = 0.0;
    stroke.opacity = 0.0;
    stroke.pigment_variation = 1.0;
    stroke.jitter = 1.0;
    stroke.grain.amount = 0.0;
    built.validate().unwrap();
    let stroke = brush(&mut built);
    stroke.tip.aspect = 4.0;
    stroke.tip.angle_deg = 360.0;
    stroke.tip.hardness = 1.0;
    built.validate().unwrap();
}

#[test]
fn borrowed_path_validation_covers_dormant_morph_topology_assets_and_aggregate_budgets() {
    let mut value = wire();
    value["layers"][0]["content"]["stroke"]["morph"] = json!({"target":{"type":"inline","path":{"commands":[{"type":"move","to":[0,0]},{"type":"move","to":[20,0]}]}},"keyframes":[{"frame":0,"progress":0}]});
    assert!(
        serde_json::from_value::<Scene>(value.clone())
            .unwrap()
            .validate()
            .is_err()
    );
    value["layers"][0]["content"]["stroke"]["morph"]["target"] =
        json!({"type":"svg_path","asset":"missing","path_id":"bad id"});
    assert!(
        serde_json::from_value::<Scene>(value)
            .unwrap()
            .validate()
            .is_err()
    );
    let mut built = scene();
    let source = brush(&mut built).source.clone();
    brush(&mut built).morph = Some(VectorMorph {
        target: source,
        keyframes: vec![VectorMorphKeyframe {
            frame: 0,
            progress: 0.0,
            easing: Easing::Linear,
        }],
    });
    built.validate().unwrap();
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_total_vector_commands: 3,
                ..ResourceLimits::default()
            })
            .is_err()
    );
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                vector: vector::VectorLimits {
                    max_commands: 1,
                    ..vector::VectorLimits::default()
                },
                ..ResourceLimits::default()
            })
            .is_err()
    );
    brush(&mut built).reveal = Some(VectorReveal {
        keyframes: vec![VectorRevealKeyframe {
            frame: 0,
            range: vector::RevealRange::default(),
            easing: Easing::Linear,
        }],
    });
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_keyframes: 1,
                ..ResourceLimits::default()
            })
            .is_err()
    );
    brush(&mut built).reveal.as_mut().unwrap().keyframes[0].frame = 20;
    assert!(built.validate().is_err());
}

#[test]
fn brush_clock_uses_exact_large_fractional_boundaries_and_shared_vector_semantics() {
    let mut built = scene();
    let stroke = brush(&mut built);
    let base = (1u64 << 53) + 1;
    stroke.reveal = Some(VectorReveal {
        keyframes: vec![
            VectorRevealKeyframe {
                frame: base,
                range: vector::RevealRange {
                    start: 0.0,
                    end: 0.0,
                },
                easing: Easing::Linear,
            },
            VectorRevealKeyframe {
                frame: base + 2,
                range: vector::RevealRange::default(),
                easing: Easing::Linear,
            },
        ],
    });
    stroke.morph = Some(VectorMorph {
        target: stroke.source.clone(),
        keyframes: vec![
            VectorMorphKeyframe {
                frame: base,
                progress: 0.0,
                easing: Easing::Step,
            },
            VectorMorphKeyframe {
                frame: base + 2,
                progress: 1.0,
                easing: Easing::Linear,
            },
        ],
    });
    let shape = VectorShape {
        source: stroke.source.clone(),
        fill: false,
        stroke: Some(vector::StrokeStyle {
            width: 1.0,
            ..Default::default()
        }),
        reveal: stroke.reveal.clone(),
        morph: stroke.morph.clone(),
    };
    for (whole, n, d, end) in [
        (base, 1, 2, 0.25),
        (base + 1, 1, 2, 0.75),
        (base, 0, 1, 0.0),
        (base + 2, 0, 1, 1.0),
        (base, 1, 2, 0.25),
    ] {
        let sample = FrameSample::new(whole, n, d).unwrap();
        assert_eq!(stroke.reveal_at_sample(sample).end, end);
        assert_eq!(
            stroke.morph_at_sample(sample),
            if whole >= base + 2 { 1.0 } else { 0.0 }
        );
        assert_eq!(
            stroke.reveal_at_sample(sample),
            shape.reveal_at_sample(sample)
        );
        assert_eq!(
            stroke.morph_at_sample(sample),
            shape.morph_at_sample(sample)
        );
    }
    let final_frame = u64::MAX - 1;
    stroke.reveal.as_mut().unwrap().keyframes[0].frame = final_frame - 1;
    stroke.reveal.as_mut().unwrap().keyframes[1].frame = final_frame;
    assert_eq!(
        stroke
            .reveal_at_sample(FrameSample::new(final_frame - 1, 3, 4).unwrap())
            .end,
        0.75
    );
}

#[test]
fn line_boil_accepts_source_and_mask_brushes_and_checks_control_aliases() {
    let mut value = wire();
    let boil = json!({"path_id":"centerline","drawing_rate_hz":{"numerator":12,"denominator":1},"amplitude":[1,1],"seed":9,"point_ids":["start","end"]});
    value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
    value["layers"][0]["geometry"] = json!({"source_boil":boil,"mask_boil":boil});
    serde_json::from_value::<Scene>(value.clone())
        .unwrap()
        .validate()
        .unwrap();
    value["layers"][0]["geometry"]["mask_boil"]["point_ids"] = json!(["same", "same"]);
    let errors = serde_json::from_value::<Scene>(value)
        .unwrap()
        .validate()
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.path.ends_with("mask_boil") && e.message.contains("aliased"))
    );
}

#[test]
fn strict_pixel_owners_reject_brush_source_mask_and_dormant_children_explicitly() {
    let canvas = json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}});
    let mut value = wire();
    value["output"] = json!({"pixel_canvas":canvas});
    assert!(
        serde_json::from_value::<Scene>(value.clone())
            .unwrap()
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.ends_with(".content") && e.message.contains("brush"))
    );
    value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
    value["layers"][0]["content"] = json!({"type":"circle","radius":1});
    assert!(
        serde_json::from_value::<Scene>(value)
            .unwrap()
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.ends_with("mask.content") && e.message.contains("brush"))
    );
    let mut value = wire();
    value["compositions"] = json!([{"id":"unused","width":32,"height":32,"duration_frames":20,"background":[0,0,0,0],"pixel_canvas":canvas,"layers":value["layers"]}]);
    value["layers"] = json!([]);
    assert!(
        serde_json::from_value::<Scene>(value)
            .unwrap()
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.starts_with("compositions[0]") && e.message.contains("brush"))
    );
}

#[test]
fn scene13_migration_and_schema_preserve_all_legacy_published_contracts() {
    for version in 1..=12 {
        let frozen = schema_json_for_version(version).unwrap();
        assert!(
            !serde_json::to_string(&frozen)
                .unwrap()
                .contains("brush_stroke")
        );
        assert_eq!(frozen["properties"]["schema_version"]["const"], version);
        let mut built = scene();
        built.layers[0].content = Content::Circle { radius: 1.0 };
        built.schema_version = version;
        let migrated = migrate_to_v13(&built).unwrap();
        let mut restored = migrated.clone();
        restored.schema_version = version;
        assert_eq!(restored, built);
        assert_eq!(migrate_to_v13(&migrated).unwrap(), migrated);
        assert!(migrate_to_v12(&migrated).is_err());
    }
    let generated = schema_json_for_version(13).unwrap();
    // A separately published file catches accidental widening when current Rust types change.
    let published: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v13.schema.json")).unwrap();
    assert_eq!(generated, published);
    assert_eq!(generated["properties"]["schema_version"]["const"], 13);
    assert!(
        serde_json::to_string(&generated)
            .unwrap()
            .contains("brush_stroke")
    );
    assert_eq!(
        schema_json_for_version(12).unwrap(),
        serde_json::from_str::<Value>(include_str!("../../../schema/scene-v12.schema.json"))
            .unwrap()
    );
}

#[test]
fn authored_brush_work_counts_source_mask_instances_and_exposure_without_guessing_dab_pixels() {
    let mut value = wire();
    let mut child_layer = value["layers"][0].clone();
    child_layer["mask"] = json!({"content":child_layer["content"]});
    value["compositions"] = json!([{"id":"child","width":32,"height":32,"duration_frames":20,
        "background":[0,0,0,0],"layers":[child_layer]}]);
    value["layers"] = json!([
        {"id":"first","content":{"type":"composition","composition":"child"},"color":[1,1,1,1]},
        {"id":"second","content":{"type":"composition","composition":"child"},"color":[1,1,1,1]}
    ]);
    let built: Scene = serde_json::from_value(value.clone()).unwrap();
    // Four declared commands become eight visits through the two instances.
    built
        .validate_with_limits(&ResourceLimits {
            max_total_vector_commands: 8,
            ..ResourceLimits::default()
        })
        .unwrap();
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_total_vector_commands: 7,
                ..ResourceLimits::default()
            })
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("expanded vector commands"))
    );
    value["output"] = json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1},"boundary":"clamp"}});
    let built: Scene = serde_json::from_value(value).unwrap();
    built
        .validate_with_limits(&ResourceLimits {
            max_total_vector_commands: 16,
            ..ResourceLimits::default()
        })
        .unwrap();
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_total_vector_commands: 15,
                ..ResourceLimits::default()
            })
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("expanded vector commands"))
    );
}
