use crate::*;
use serde_json::{Value, json};

fn field_wire() -> Value {
    json!({"glyph":{"text":"AKIŞ","font":"body","size":24,"max_width":80,
        "alpha_threshold":128,"texel_size":1,"distance_range":32},
        "blobs":[{"center":[12,16],"radius":6}],"operation":"union",
        "smoothness":12,"soft_edge":4})
}

fn wire() -> Value {
    json!({"schema_version":14,"name":"glyph field contracts","width":64,"height":48,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"fonts/body.ttf","family":"Fixture"}],
        "layers":[{"id":"word","content":{"type":"glyph_field","field":field_wire()},"color":[1,1,1,1]}]})
}

fn scene() -> Scene {
    serde_json::from_value(wire()).unwrap()
}

fn glyph(scene: &mut Scene) -> &mut GlyphField {
    let Content::GlyphField { field } = &mut scene.layers[0].content else {
        panic!("glyph fixture")
    };
    field
}

fn rejects(scene: &Scene, path: &str, message: &str) {
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|error| error.path.contains(path) && error.message.contains(message)),
        "missing {path} / {message} diagnostic"
    );
}

fn x_track(first: u64, last: u64, a: f64, b: f64) -> LiquidTrack {
    LiquidTrack {
        property: LiquidProperty::X,
        keyframes: vec![
            Keyframe {
                frame: first,
                value: a,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: last,
                value: b,
                easing: Easing::Linear,
            },
        ],
    }
}

#[test]
fn glyph_field_wire_is_strict_and_all_source_material_fields_are_required() {
    scene().validate().unwrap();
    let original = wire();
    for pointer in [
        "/layers/0/content",
        "/layers/0/content/field",
        "/layers/0/content/field/glyph",
        "/layers/0/content/field/blobs/0",
    ] {
        let mut value = original.clone();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), json!(0));
        assert!(serde_json::from_value::<Scene>(value).is_err(), "{pointer}");
    }
    for (pointer, fields) in [
        (
            "/layers/0/content/field",
            vec!["glyph", "blobs", "operation", "smoothness", "soft_edge"],
        ),
        (
            "/layers/0/content/field/glyph",
            vec![
                "text",
                "font",
                "size",
                "max_width",
                "alpha_threshold",
                "texel_size",
                "distance_range",
            ],
        ),
    ] {
        for field in fields {
            let mut value = original.clone();
            value
                .pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(serde_json::from_value::<Scene>(value).is_err(), "{field}");
        }
    }
    let mut value = original.clone();
    value["layers"][0]["content"]["field"]["operation"] = "xor".into();
    assert!(serde_json::from_value::<Scene>(value).is_err());
    for threshold in [json!(-1), json!(256), json!(128.5)] {
        let mut value = original.clone();
        value["layers"][0]["content"]["field"]["glyph"]["alpha_threshold"] = threshold;
        assert!(serde_json::from_value::<Scene>(value).is_err());
    }
    let mut no_blobs = scene();
    glyph(&mut no_blobs).blobs.clear();
    for operation in [
        GlyphFieldOperation::Union,
        GlyphFieldOperation::Intersection,
    ] {
        glyph(&mut no_blobs).operation = operation;
        no_blobs.validate().unwrap();
        let evaluated = glyph(&mut no_blobs).evaluate(0, "field").unwrap();
        assert!(evaluated.blobs.is_empty());
        assert_eq!(evaluated.operation, operation);
    }
}

#[test]
fn glyph_material_domains_and_truncation_band_are_admitted_at_exact_boundaries() {
    for (name, value) in [
        ("size", 0.0),
        ("size", f64::INFINITY),
        ("size", 1_000_000_001.0),
        ("max_width", -1.0),
        ("max_width", f64::NAN),
        ("texel_size", 0.499),
        ("texel_size", 4.001),
        ("distance_range", 1.999),
        ("distance_range", 128.001),
        ("smoothness", -0.001),
        ("smoothness", 128.001),
        ("soft_edge", -0.001),
        ("soft_edge", 64.001),
    ] {
        let mut built = scene();
        let field = glyph(&mut built);
        match name {
            "size" => field.glyph.size = value,
            "max_width" => field.glyph.max_width = value,
            "texel_size" => field.glyph.texel_size = value,
            "distance_range" => field.glyph.distance_range = value,
            "smoothness" => field.smoothness = value,
            "soft_edge" => field.soft_edge = value,
            _ => unreachable!(),
        }
        rejects(&built, name, "finite");
    }
    let mut built = scene();
    glyph(&mut built).glyph.alpha_threshold = 0;
    rejects(&built, "alpha_threshold", "[1,255]");

    // This equality belongs to semantic admission; ordinary JSON Schema cannot express the sum.
    glyph(&mut built).glyph.alpha_threshold = 255;
    glyph(&mut built).glyph.distance_range = 16.0;
    built.validate().unwrap();
    glyph(&mut built).glyph.distance_range = f64::from_bits(16.0_f64.to_bits() - 1);
    rejects(&built, "distance_range", "smoothness + soft_edge/2");
    for h in [0.5, 4.0] {
        glyph(&mut built).glyph.texel_size = h;
        glyph(&mut built).glyph.distance_range = 128.0;
        glyph(&mut built).smoothness = 0.0;
        glyph(&mut built).soft_edge = 0.0;
        glyph(&mut built).glyph.size = 0.125;
        glyph(&mut built).glyph.max_width = 0.25;
        built.validate().unwrap();
    }
}

#[test]
fn glyph_text_font_and_aggregate_bytes_include_masks_and_unused_definitions() {
    let mut value = wire();
    value["layers"][0]["mask"] = json!({"content":{"type":"glyph_field","field":field_wire()}});
    value["layers"][0]["mask"]["content"]["field"]["glyph"]["text"] = "SU".into();
    let mut unused = value["layers"][0].clone();
    unused.as_object_mut().unwrap().remove("mask");
    unused["content"]["field"]["glyph"]["text"] = "İZ".into();
    value["compositions"] = json!([{"id":"unused","width":64,"height":48,"duration_frames":20,
        "background":[0,0,0,0],"layers":[unused]}]);
    let built: Scene = serde_json::from_value(value.clone()).unwrap();
    let total = "AKIŞ".len() + "SU".len() + "İZ".len();
    built
        .validate_with_limits(&ResourceLimits {
            max_text_bytes: total,
            ..Default::default()
        })
        .unwrap();
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_text_bytes: total - 1,
                ..Default::default()
            })
            .is_err()
    );
    value["compositions"][0]["layers"][0]["content"]["field"]["glyph"]["font"] = "missing".into();
    rejects(
        &serde_json::from_value(value).unwrap(),
        "compositions[0]",
        "unknown font",
    );
    let mut built = scene();
    glyph(&mut built).glyph.text.clear();
    rejects(&built, "glyph.text", "must not be empty");
    // Whitespace and a high threshold can legitimately produce empty ink during preprocessing.
    glyph(&mut built).glyph.text = " \n\t".into();
    glyph(&mut built).glyph.alpha_threshold = 255;
    built.validate().unwrap();
}

#[test]
fn glyph_blob_tracks_share_bounded_validation_without_admitting_empty_legacy_liquid() {
    let mut built = scene();
    let blob = glyph(&mut built).blobs[0].clone();
    glyph(&mut built).blobs = vec![blob.clone(); 32];
    built.validate().unwrap();
    glyph(&mut built).blobs.push(blob.clone());
    rejects(&built, ".blobs", "at most 32");
    assert!(glyph(&mut built).evaluate(0, "field").is_err());
    glyph(&mut built).blobs = vec![blob];
    glyph(&mut built).blobs[0].radius = 0.0;
    rejects(&built, "radius", "positive");
    glyph(&mut built).blobs[0].radius = 6.0;
    let track = x_track(0, 20, 0.0, 20.0);
    glyph(&mut built).blobs[0].animations = vec![track.clone(), track];
    rejects(&built, "property", "duplicate liquid");
    glyph(&mut built).blobs[0].animations.pop();
    glyph(&mut built).blobs[0].animations[0].keyframes[1].frame = 21;
    rejects(&built, "keyframes[1].frame", "beyond project duration");
    glyph(&mut built).blobs[0].animations[0].keyframes[1].frame = 0;
    rejects(&built, "keyframes[1].frame", "strictly increasing");
    glyph(&mut built).blobs[0].animations.clear();
    built.layers[0].content = Content::LiquidField {
        field: LiquidField {
            blobs: vec![],
            smoothness: 0.0,
            soft_edge: 0.0,
        },
    };
    rejects(&built, ".blobs", "1–32");

    let mut value = wire();
    let keys =
        json!([{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":20,"value":20}]}]);
    value["layers"][0]["content"]["field"]["blobs"][0]["animations"] = keys;
    value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
    let mut child = value["layers"][0].clone();
    child.as_object_mut().unwrap().remove("mask");
    value["compositions"] = json!([{"id":"unused","width":64,"height":48,"duration_frames":20,
        "background":[0,0,0,0],"layers":[child]}]);
    let built: Scene = serde_json::from_value(value).unwrap();
    built
        .validate_with_limits(&ResourceLimits {
            max_keyframes: 6,
            ..Default::default()
        })
        .unwrap();
    assert!(
        built
            .validate_with_limits(&ResourceLimits {
                max_keyframes: 5,
                ..Default::default()
            })
            .is_err()
    );
}

#[test]
fn all_older_versions_reject_glyph_sources_masks_and_dormant_programmatic_content() {
    for version in 1..=13 {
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
        let mut value = wire();
        value["schema_version"] = json!(version);
        value["compositions"] = json!([{"id":"unused","width":64,"height":48,"duration_frames":20,
            "background":[0,0,0,0],"layers":value["layers"]}]);
        value["layers"] = json!([]);
        assert!(
            serde_json::from_value::<Scene>(value).is_err(),
            "unused {version}"
        );
        let mut built = scene();
        built.schema_version = version;
        rejects(&built, "layers[0]", "require schema v14");
        let mut value = wire();
        value["compositions"] = json!([{"id":"unused","width":64,"height":48,"duration_frames":20,
            "background":[0,0,0,0],"layers":value["layers"]}]);
        value["layers"] = json!([]);
        let mut built: Scene = serde_json::from_value(value).unwrap();
        built.schema_version = version;
        rejects(&built, "compositions[0]", "require schema v14");
    }
}

#[test]
fn scene14_schema_and_explicit_migration_keep_all_sixteen_previous_contracts_frozen() {
    for version in 1..=13 {
        let source = std::fs::read_to_string(format!(
            "{}/../../schema/scene-v{version}.schema.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let frozen: Value = serde_json::from_str(&source).unwrap();
        assert_eq!(schema_json_for_version(version).unwrap(), frozen);
        assert!(!source.contains("\"glyph_field\""));
        let mut old = scene();
        old.layers[0].content = Content::Circle { radius: 1.0 };
        old.schema_version = version;
        let migrated = migrate_to_v14(&old).unwrap();
        let mut restored = migrated.clone();
        restored.schema_version = version;
        assert_eq!(restored, old);
        assert_eq!(migrate_to_v14(&migrated).unwrap(), migrated);
        assert!(migrate_to_v13(&migrated).is_err());
    }
    for source in [
        include_str!("../../../schema/recipe-definition-v1.schema.json"),
        include_str!("../../../schema/recipe-request-v1.schema.json"),
        include_str!("../../../schema/styles-catalogue-v2.schema.json"),
    ] {
        serde_json::from_str::<Value>(source).unwrap();
        assert!(!source.contains("\"glyph_field\""));
    }
    let current = schema_json_for_version(14).unwrap();
    // Scene14 remains bound to its independent published contract after later versions ship.
    let published: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v14.schema.json")).unwrap();
    assert_eq!(current, published, "published Scene14 contract changed");
    assert_eq!(current["properties"]["schema_version"]["const"], 14);
    let field = &current["$defs"]["GlyphField"];
    assert_eq!(field["additionalProperties"], false);
    assert_eq!(field["required"].as_array().unwrap().len(), 5);
    assert_eq!(field["properties"]["blobs"]["maxItems"], 32);
    let source = &current["$defs"]["GlyphFieldSource"];
    assert_eq!(source["additionalProperties"], false);
    assert_eq!(source["required"].as_array().unwrap().len(), 7);
    for name in ["size", "max_width"] {
        assert_eq!(source["properties"][name]["exclusiveMinimum"], 0.0);
    }
    assert_eq!(
        source["properties"]["alpha_threshold"]["minimum"].as_f64(),
        Some(1.0)
    );
    assert_eq!(
        source["properties"]["alpha_threshold"]["maximum"].as_f64(),
        Some(255.0)
    );
    assert_eq!(
        source["properties"]["texel_size"]["minimum"].as_f64(),
        Some(0.5)
    );
    assert_eq!(
        source["properties"]["texel_size"]["maximum"].as_f64(),
        Some(4.0)
    );
    let previous = schema_json_for_version(13).unwrap();
    for name in ["LiquidField", "LiquidBlob", "LiquidTrack", "LiquidProperty"] {
        assert_eq!(current["$defs"][name], previous["$defs"][name], "{name}");
    }
    let mut invalid = scene();
    invalid.schema_version = 13;
    assert!(migrate_to_v14(&invalid).is_err());
}

#[test]
fn glyph_sampling_retains_f64_translation_and_exact_fractional_extreme_clocks() {
    let mut built = scene();
    let field = glyph(&mut built);
    field.blobs[0].center = [999_999_999.75, -999_999_999.125];
    field.blobs[0].radius = 1e-300;
    let sampled = field.evaluate(0, "field").unwrap();
    assert_eq!(sampled.blobs[0].center, field.blobs[0].center);
    assert_eq!(sampled.blobs[0].radius, 1e-300);
    assert_ne!(
        sampled.blobs[0].center[0],
        f64::from(sampled.blobs[0].center[0] as f32)
    );
    for first in [(1_u64 << 53) + 17, u64::MAX - 3] {
        field.blobs[0].animations = vec![x_track(first, first + 3, 2.0, 8.0)];
        let half = FrameSample::new(first + 1, 1, 2).unwrap();
        assert_eq!(
            field.evaluate_sample(half, "field").unwrap().blobs[0].center[0],
            5.0
        );
        for frame in [first, first + 1, first + 3] {
            assert_eq!(
                field.evaluate(frame, "field").unwrap(),
                field
                    .evaluate_sample(FrameSample::integer(frame), "field")
                    .unwrap()
            );
        }
    }
    field.blobs[0].animations.clear();
    field.blobs[0].center = [-0.0, -0.0];
    assert_eq!(
        field.evaluate(0, "field").unwrap().blobs[0].center[0].to_bits(),
        0.0_f64.to_bits()
    );
    let legacy = LiquidField {
        blobs: field.blobs.clone(),
        smoothness: 12.0,
        soft_edge: 4.0,
    };
    // Legacy liquid still rejects a positive f64 radius which rounds to f32 zero.
    assert!(
        legacy
            .evaluate(0, "legacy")
            .unwrap_err()
            .message
            .contains("finite f32 and positive")
    );
    field.blobs[0].radius = f64::NAN;
    assert_eq!(
        field.evaluate(0, "word").unwrap_err().path,
        "word.blobs[0].radius"
    );
}

#[test]
fn glyph_source_mask_clocks_and_lazy_collapsed_coverage_follow_liquid_semantics() {
    let mut built = scene();
    glyph(&mut built).blobs[0].animations = vec![x_track(0, 20, 0.0, 20.0)];
    built.layers[0].mask = Some(Mask {
        content: built.layers[0].content.clone(),
        transform: Default::default(),
        animations: vec![],
        invert: false,
    });
    built.layers[0].start_frame = 5;
    let tree = built.evaluate_tree(6).unwrap();
    assert_eq!(
        tree.layers[0].glyph_field.as_ref().unwrap().blobs[0].center[0],
        6.0
    );
    assert_eq!(
        tree.layers[0].mask_glyph_field.as_ref().unwrap().blobs[0].center[0],
        6.0
    );
    built.layers[0].start_frame = 0;
    // The source mapping has only eleven local frames; x(t)=t remains unchanged on that domain.
    glyph(&mut built).blobs[0].animations = vec![x_track(0, 10, 0.0, 10.0)];
    built.layers[0].timeline = Some(serde_json::from_value(json!({"stages":[{"mapping":{"start_frame":0,"duration_frames":11,"direction":"reverse","delay_frames":0,"stagger_frames":0,"iterations":1},"stagger_index":0}]})).unwrap());
    let tree = built
        .evaluate_tree_sample(FrameSample::new(2, 1, 2).unwrap())
        .unwrap();
    assert_eq!(
        tree.layers[0].glyph_field.as_ref().unwrap().blobs[0].center[0],
        7.5
    );
    assert_eq!(
        tree.layers[0].mask_glyph_field.as_ref().unwrap().blobs[0].center[0],
        2.5
    );
    built.layers[0].transform.scale_x = 0.0;
    let tree = built.evaluate_tree(2).unwrap();
    assert!(tree.layers[0].glyph_field.is_none());
    assert!(tree.layers[0].mask_glyph_field.is_none());
    built.layers[0].transform.scale_x = 1.0;
    built.layers[0].mask.as_mut().unwrap().transform.scale_y = 0.0;
    assert!(
        built.evaluate_tree(2).unwrap().layers[0]
            .mask_glyph_field
            .is_none()
    );
}

#[test]
fn glyph_sampled_radius_overshoot_has_a_typed_path_without_evaluating_collapsed_masks() {
    let mut built = scene();
    built.duration_frames = 101;
    glyph(&mut built).blobs[0].animations = vec![LiquidTrack {
        property: LiquidProperty::Radius,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 10.0,
                easing: Easing::Elastic,
            },
            Keyframe {
                frame: 100,
                value: 0.1,
                easing: Easing::Linear,
            },
        ],
    }];
    built.validate().unwrap();
    let field = glyph(&mut built).clone();
    let frame = (1..100)
        .find(|&frame| field.evaluate(frame, "field").is_err())
        .unwrap();
    let error = built.evaluate_tree(frame).unwrap_err().remove(0);
    assert_eq!(error.path, "layers[0].content.field.blobs[0].radius");
    assert!(error.message.contains(&format!("frame {frame}")));
    built.layers[0].content = Content::Circle { radius: 2.0 };
    built.layers[0].mask = Some(Mask {
        content: Content::GlyphField { field },
        transform: Transform {
            scale_x: 0.0,
            ..Default::default()
        },
        animations: vec![],
        invert: true,
    });
    assert!(
        built.evaluate_tree(frame).unwrap().layers[0]
            .mask_glyph_field
            .is_none()
    );
}

#[test]
fn strict_pixel_and_text_motion_contracts_reject_glyph_geometry_in_all_declarations() {
    let canvas = json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}});
    let mut value = wire();
    value["output"] = json!({"pixel_canvas":canvas});
    rejects(
        &serde_json::from_value(value.clone()).unwrap(),
        ".content",
        "glyph distance",
    );
    value["layers"][0]["mask"] = json!({"content":value["layers"][0]["content"]});
    value["layers"][0]["content"] = json!({"type":"circle","radius":1});
    rejects(
        &serde_json::from_value(value).unwrap(),
        "mask.content",
        "glyph distance",
    );
    let mut value = wire();
    value["compositions"] = json!([{"id":"unused","width":64,"height":48,"duration_frames":20,
        "background":[0,0,0,0],"pixel_canvas":canvas,"layers":value["layers"]}]);
    value["layers"] = json!([]);
    rejects(
        &serde_json::from_value(value).unwrap(),
        "compositions[0]",
        "glyph distance",
    );
    let mut value = wire();
    value["layers"][0]["text_motion"] = json!({"unit":"shaped_cluster","anchor":"ink_center","order":"logical","stagger_frames":0,"tracks":[]});
    let mut built: Scene = serde_json::from_value(value).unwrap();
    rejects(&built, "layers[0]", "require text layer content");
    built.layers[0].text_motion = None;
    built.layers[0].karaoke = Some(Karaoke {
        clock: KaraokeClock::RootAudioWordCues {},
        bindings: vec![WordBinding {
            cue_index: 0,
            byte_start: 0,
            byte_end: 1,
        }],
        mode: KaraokeMode::Step,
        before_color: [1.0; 4],
        active_color: [1.0; 4],
        after_color: [1.0; 4],
    });
    rejects(&built, "layers[0]", "require text layer content");
}
