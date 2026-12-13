use crate::*;
use serde_json::{Value, json};
fn scene() -> Scene {
    serde_json::from_value(json!({"schema_version":9,"name":"effects","width":8,"height":8,"fps":{"numerator":60,"denominator":1},"duration_frames":100,"background":[0,0,0,0],"fonts":[],"layers":[{"id":"shape","color":[1,1,1,1],"content":{"type":"circle","radius":2}}]})).unwrap()
}
fn liquid() -> LiquidField {
    serde_json::from_value(
        json!({"blobs":[{"center":[0,0],"radius":2}],"smoothness":4,"soft_edge":1}),
    )
    .unwrap()
}
fn effects() -> Vec<Value> {
    vec![
        json!({"type":"drop_shadow","offset":[1,-2],"sigma":0,"color":[0,0,0,1]}),
        json!({"type":"bloom","threshold":0.5,"knee":0.1,"sigma":1,"intensity":1}),
        json!({"type":"grain","amount":0.1}),
        json!({"type":"displacement","amplitude_px":[2,3],"cell_size_px":4}),
        json!({"type":"kernel","kernel":"approved.test","parameters":[]}),
    ]
}
fn rejects(scene: &Scene, text: &str) {
    let errors = scene.validate().unwrap_err();
    assert!(
        errors.iter().any(|error| error.message.contains(text)),
        "{errors:?}"
    );
}
#[test]
fn legacy_presence_effects_masks_and_definitions_are_frozen() {
    let original = serde_json::to_value(scene()).unwrap();
    for version in 1..=8 {
        for field in ["output", "backdrop"] {
            for value in [Value::Null, json!({})] {
                let mut wire = original.clone();
                wire["schema_version"] = version.into();
                if field == "output" {
                    wire[field] = value;
                } else {
                    wire["layers"][0][field] = value;
                }
                assert!(serde_json::from_value::<Scene>(wire).is_err());
            }
        }
        for effect in effects() {
            let mut wire = original.clone();
            wire["schema_version"] = version.into();
            wire["layers"][0]["effects"] = json!([effect]);
            assert!(serde_json::from_value::<Scene>(wire).is_err());
        }
        for target in ["content", "mask"] {
            let mut wire = original.clone();
            wire["schema_version"] = version.into();
            let content = json!({"type":"liquid_field","field":liquid()});
            if target == "content" {
                wire["layers"][0]["content"] = content;
            } else {
                wire["layers"][0]["mask"] = json!({"content":content});
            }
            assert!(serde_json::from_value::<Scene>(wire).is_err());
        }
        let mut semantic = scene();
        semantic.schema_version = version;
        semantic.layers[0].effects = vec![serde_json::from_value(effects()[2].clone()).unwrap()];
        rejects(&semantic, "schema v9");
        semantic.layers[0].effects.clear();
        semantic.output = Some(OutputSettings {
            dither: None,
            temporal: None,
            pixel_canvas: None,
        });
        rejects(&semantic, "schema v9");
    }
    for value in [Value::Null, json!({"dither":null})] {
        let mut wire = original.clone();
        wire["compositions"] = json!([{"id":"child","width":8,"height":8,"duration_frames":100,"background":[0,0,0,0],"layers":[],"output":value}]);
        assert!(serde_json::from_value::<Scene>(wire).is_err());
    }
    let mut nested = original.clone();
    nested["schema_version"] = 8.into();
    nested["compositions"] = json!([{"id":"unused","width":8,"height":8,"duration_frames":100,"background":[0,0,0,0],"layers":[{"id":"shape","color":[1,1,1,1],"content":{"type":"circle","radius":1},"backdrop":null}]}]);
    assert!(serde_json::from_value::<Scene>(nested).is_err());
}
#[test]
fn strict_new_objects_defaults_bounds_and_migrations() {
    for wire in effects() {
        let effect: Effect = serde_json::from_value(wire.clone()).unwrap();
        let mut s = scene();
        s.layers[0].effects.push(effect);
        s.validate().unwrap();
        let mut unknown = wire;
        unknown["untrusted_shader"] = json!("text");
        assert!(serde_json::from_value::<Effect>(unknown).is_err());
    }
    let grain: Effect = serde_json::from_value(effects()[2].clone()).unwrap();
    assert!(matches!(
        grain,
        Effect::Grain {
            seed: 0,
            hold_frames: 1,
            clock: EffectClock::Owner,
            chromatic: false,
            ..
        }
    ));
    assert!(serde_json::from_value::<Effect>(json!({"type":"kernel","kernel":"test"})).is_err());
    assert!(
        serde_json::from_value::<OutputDither>(json!({"type":"ordered_bayer8","seed":0})).is_err()
    );
    for wire in [
        json!({"type":"grain","amount":2}),
        json!({"type":"grain","amount":0,"hold_frames":0}),
        json!({"type":"bloom","threshold":0,"knee":0,"sigma":65,"intensity":1}),
        json!({"type":"displacement","amplitude_px":[4097,0],"cell_size_px":1}),
        json!({"type":"displacement","amplitude_px":[0,0],"cell_size_px":0}),
        json!({"type":"drop_shadow","offset":[0,0],"sigma":0,"color":[0,0,0,2]}),
        json!({"type":"kernel","kernel":"../bad","parameters":[]}),
        json!({"type":"kernel","kernel":"ok","parameters":[1000001]}),
    ] {
        let mut s = scene();
        s.layers[0].effects = vec![serde_json::from_value(wire).unwrap()];
        assert!(s.validate().is_err());
    }
    let s = scene();
    assert!(migrate_to_v8(&s).is_err());
    assert!(migrate_to_v7(&s).is_err());
    assert_eq!(migrate_to_v9(&s).unwrap(), s);
    let mut old = s.clone();
    old.schema_version = 8;
    let migrated = migrate_to_v9(&old).unwrap();
    assert_eq!(migrated, s);
}
#[test]
fn work_costs_are_shared_and_weighted_by_native_dag_occurrences() {
    let shadow = Effect::DropShadow {
        offset: [0., 0.],
        sigma: 0.,
        color: [1.; 4],
    };
    assert_eq!(shadow.work(8, 8).unwrap(), 6 * 64);
    assert_eq!(
        Effect::DropShadow {
            offset: [0., 0.],
            sigma: 1.,
            color: [1.; 4]
        }
        .work(8, 8)
        .unwrap(),
        gaussian_filter_work(8, 8, 1.).unwrap() + 5 * 64
    );
    assert_eq!(
        Effect::Bloom {
            threshold: 0.,
            knee: 0.,
            sigma: 0.,
            intensity: 1.
        }
        .work(8, 8)
        .unwrap(),
        128
    );
    assert_eq!(
        Effect::Grain {
            amount: 1.,
            seed: 0,
            hold_frames: 1,
            clock: EffectClock::Owner,
            chromatic: true
        }
        .work(8, 8)
        .unwrap(),
        192
    );
    assert_eq!(
        Effect::Displacement {
            amplitude_px: [0., 0.],
            cell_size_px: 1.,
            seed: 0,
            hold_frames: 1,
            clock: EffectClock::Owner,
            edge: SampleEdge::Transparent
        }
        .work(8, 8)
        .unwrap(),
        0
    );
    assert!(shadow.work(u32::MAX, u32::MAX).is_err());
    let mut s = scene();
    s.layers[0].content = Content::LiquidField { field: liquid() };
    assert_eq!(liquid().work(8, 8).unwrap(), 256);
    let limits = ResourceLimits {
        max_liquid_work: 255,
        ..Default::default()
    };
    assert!(s.validate_with_limits(&limits).is_err());
    let child = Composition {
        font_scope: None,
        id: "child".into(),
        width: 8,
        height: 8,
        duration_frames: 100,
        seed: 0,
        background: [0.; 4],
        layers: s.layers.clone(),
        camera: None,
        rig: None,
        pixel_canvas: None,
    };
    s.compositions.push(child);
    s.layers[0].content = Content::Composition {
        composition: "child".into(),
    };
    let mut second = s.layers[0].clone();
    second.id = "second".into();
    s.layers.push(second);
    let limits = ResourceLimits {
        max_liquid_work: 256,
        ..Default::default()
    };
    assert!(s.validate_with_limits(&limits).is_err());
    s.layers.clear();
    s.validate_with_limits(&limits).unwrap();
    assert!(
        s.validate_with_limits(&ResourceLimits {
            max_liquid_work: 255,
            ..Default::default()
        })
        .is_err()
    );
    s.compositions[0].layers[0].content = Content::Circle { radius: 1. };
    s.compositions[0].layers[0].backdrop = Some(BackdropGlass {
        sigma: 0.,
        tint: [0.; 4],
        refraction: None,
    });
    assert_eq!(
        s.compositions[0].layers[0]
            .backdrop
            .as_ref()
            .unwrap()
            .work(8, 8)
            .unwrap(),
        960
    );
    assert!(
        s.validate_with_limits(&ResourceLimits {
            max_filter_work: 959,
            ..Default::default()
        })
        .is_err()
    );
}
#[test]
fn liquid_keys_errors_canonical_samples_owner_and_local_clocks() {
    let mut field = liquid();
    let start = (1_u64 << 53) + 3;
    field.blobs[0].animations = vec![LiquidTrack {
        property: LiquidProperty::X,
        keyframes: vec![
            Keyframe {
                frame: start,
                value: 2.,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: start + 2,
                value: 4.,
                easing: Easing::Linear,
            },
        ],
    }];
    assert_eq!(
        field.evaluate(start + 1, "field").unwrap().blobs[0].center[0],
        3.
    );
    let mut s = scene();
    field.blobs[0].animations[0].keyframes[0].frame = 0;
    field.blobs[0].animations[0].keyframes[1].frame = 10;
    s.layers[0].content = Content::LiquidField {
        field: field.clone(),
    };
    s.layers[0].mask = Some(Mask {
        content: Content::LiquidField { field },
        transform: Default::default(),
        animations: vec![],
        invert: false,
    });
    s.layers[0].timeline=Some(serde_json::from_value(json!({"stages":[{"mapping":{"start_frame":0,"duration_frames":11,"direction":"reverse","delay_frames":0,"stagger_frames":0,"iterations":1},"stagger_index":0}]})).unwrap());
    let tree = s.evaluate_tree(2).unwrap();
    assert_eq!(
        tree.layers[0].liquid.as_ref().unwrap().blobs[0].center[0],
        3.6
    );
    assert_eq!(
        tree.layers[0].mask_liquid.as_ref().unwrap().blobs[0].center[0],
        2.4
    );
    assert!(
        s.validate_with_limits(&ResourceLimits {
            max_keyframes: 3,
            ..Default::default()
        })
        .is_err()
    );
    let Content::LiquidField { field } = &mut s.layers[0].content else {
        unreachable!()
    };
    field.blobs[0].radius = f64::MIN_POSITIVE;
    s.validate().unwrap();
    let errors = s.evaluate_tree(2).unwrap_err();
    assert!(errors[0].path.ends_with("radius"));
    assert!(errors[0].message.contains("frame 8"));
    s.layers[0].transform.scale_x = 0.;
    let tree = s.evaluate_tree(2).unwrap();
    assert!(tree.layers[0].liquid.is_none());
    assert!(tree.layers[0].mask_liquid.is_none());
    let effect = Effect::Grain {
        amount: 1.,
        seed: u64::MAX,
        hold_frames: 3,
        clock: EffectClock::Layer,
        chromatic: false,
    };
    assert_eq!(effect.tick(0, u64::MAX), Some(u64::MAX / 3));
    assert_eq!(EffectClock::Owner.tick(start, start - 1, 1), start);
}
#[test]
fn liquid_validation_and_sampled_overshoot_keep_typed_paths_and_lazy_masks() {
    let mut s = scene();
    s.layers[0].content = Content::LiquidField { field: liquid() };
    for field in [
        json!({"blobs":[],"smoothness":0,"soft_edge":0}),
        json!({"blobs":[{"center":[0,0],"radius":0}],"smoothness":0,"soft_edge":0}),
        json!({"blobs":[{"center":[1000000001,0],"radius":1}],"smoothness":0,"soft_edge":0}),
        json!({"blobs":[{"center":[0,0],"radius":1}],"smoothness":4097,"soft_edge":0}),
        json!({"blobs":[{"center":[0,0],"radius":1}],"smoothness":0,"soft_edge":65}),
        json!({"blobs":[{"center":[0,0],"radius":1,"animations":[{"property":"radius","keyframes":[{"frame":0,"value":0}]}]}],"smoothness":0,"soft_edge":0}),
    ] {
        s.layers[0].content = Content::LiquidField {
            field: serde_json::from_value(field).unwrap(),
        };
        assert!(s.validate().is_err());
    }
    for field in [
        json!({"blobs":[{"center":[0,0],"radius":1,"extra":0}],"smoothness":0,"soft_edge":0}),
        json!({"blobs":[{"center":[0,0],"radius":1}],"smoothness":0,"soft_edge":0,"extra":0}),
        json!({"blobs":[{"center":[0,0],"radius":1,"animations":[{"property":"x","keyframes":[],"extra":0}]}],"smoothness":0,"soft_edge":0}),
    ] {
        assert!(serde_json::from_value::<LiquidField>(field).is_err());
    }
    let mut field = liquid();
    field.blobs[0].animations = vec![LiquidTrack {
        property: LiquidProperty::Radius,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 10.,
                easing: Easing::Elastic,
            },
            Keyframe {
                frame: 100,
                value: 0.1,
                easing: Easing::Linear,
            },
        ],
    }];
    s.duration_frames = 101;
    s.layers[0].content = Content::LiquidField {
        field: field.clone(),
    };
    s.validate().unwrap();
    let frame = (1..100)
        .find(|frame| field.evaluate(*frame, "field").is_err())
        .expect("elastic descending radius overshoots below zero");
    let errors = s.evaluate_tree(frame).unwrap_err();
    assert_eq!(errors[0].path, "layers[0].content.field.blobs[0].radius");
    assert!(errors[0].message.contains(&format!("frame {frame}")));
    // A zero-scale mask never asks an unused animated liquid field for raster metadata.
    s.layers[0].content = Content::Circle { radius: 2. };
    s.layers[0].mask = Some(Mask {
        content: Content::LiquidField { field },
        transform: Transform {
            scale_x: 0.,
            ..Default::default()
        },
        animations: vec![],
        invert: true,
    });
    let tree = s.evaluate_tree(frame).unwrap();
    assert!(tree.layers[0].mask_liquid.is_none());
    let mut invalid = liquid();
    invalid.blobs[0].center[0] = f64::MAX;
    assert!(invalid.evaluate(0, "field").is_err());
    let mut duplicate = liquid();
    let track = LiquidTrack {
        property: LiquidProperty::X,
        keyframes: vec![Keyframe {
            frame: 0,
            value: 0.,
            easing: Easing::Linear,
        }],
    };
    duplicate.blobs[0].animations = vec![track.clone(), track];
    s.layers[0].mask = None;
    s.layers[0].content = Content::LiquidField { field: duplicate };
    rejects(&s, "duplicate liquid");
}
#[test]
fn frozen_eight_and_nine_schema_exports_match_published_bytes() {
    let old: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v8.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(8).unwrap(), old);
    assert!(old["properties"].get("output").is_none());
    assert!(
        old["$defs"]["Layer"]["properties"]
            .get("backdrop")
            .is_none()
    );
    let current = schema_json_for_version(9).unwrap();
    let published: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v9.schema.json")).unwrap();
    assert_eq!(current, published);
    assert_eq!(current["properties"]["schema_version"]["const"], 9);
    assert!(current["properties"].get("output").is_some());
    assert!(
        current["$defs"]["Layer"]["properties"]
            .get("backdrop")
            .is_some()
    );
    assert!(
        current["$defs"]["Composition"]["properties"]
            .get("output")
            .is_none()
    );
}
#[test]
fn filter_budget_error_reports_the_true_peak_its_frame_and_the_largest_layer() {
    let mut s = scene();
    let glow = |sigma: f64| Effect::Glow {
        sigma,
        color: [1.; 4],
        intensity: 1.,
    };
    s.layers[0].effects = vec![glow(1.)];
    for (id, sigma, start) in [("wide", 3., 10), ("late", 2., 20)] {
        let mut layer = s.layers[0].clone();
        layer.id = id.into();
        layer.effects = vec![glow(sigma)];
        layer.start_frame = start;
        s.layers.push(layer);
    }
    // 8x8 owner pixels: G(1)=896, G(2)=1664, G(3)=2432; all three overlap from frame 20.
    let limits = |max_filter_work| ResourceLimits {
        max_filter_work,
        ..Default::default()
    };
    assert!(s.validate_with_limits(&limits(4_992)).is_ok());
    let errors = s.validate_with_limits(&limits(3_000)).unwrap_err();
    let message = &errors[0].message;
    assert!(
        message.starts_with(
            "peak active filter work exceeds per-frame resource budget: requested 4992, allowed 3000 in owner None; at frame 20 3 filtered layers are active and layer \"wide\" alone requests 2432."
        ),
        "{message}"
    );
    // A small layer is billed for the whole owner: the passes run over owner-sized buffers.
    s.layers[1].content = Content::Circle { radius: 0.5 };
    assert!(s.validate_with_limits(&limits(4_991)).is_err());
}
