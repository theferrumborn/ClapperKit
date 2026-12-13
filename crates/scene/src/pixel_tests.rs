use super::*;
use serde_json::{Value, json};

fn wire() -> Value {
    json!({"schema_version":12,"name":"Pixel contracts","width":24,"height":24,
        "fps":{"numerator":60,"denominator":1},"duration_frames":120,
        "background":[0,0,0,0],"fonts":[],"assets":[{"id":"tile","path":"tile.png","kind":"png"}],
        "layers":[{"id":"sprite","content":{"type":"image","asset":"tile","width":4,"height":4},"color":[1,1,1,1]}]})
}

fn canvas() -> Value {
    json!({"cell_px":[2,3],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}})
}

fn cycle() -> Value {
    json!({"start":0,"length":2,"rate_hz":{"numerator":12,"denominator":1}})
}

fn scene(value: Value) -> Scene {
    serde_json::from_value(value).unwrap()
}

#[test]
fn indexed_source_and_mask_charge_each_actual_nearest_or_bilinear_lookup() {
    let mut value = wire();
    let indexed = json!({"type":"indexed_image","asset":"tile","width":4,"height":4});
    value["layers"][0]["content"] = indexed.clone();
    value["layers"][0]["mask"] = json!({"content":indexed});
    let nearest = scene(value.clone());
    // Two roles, one lookup each, over a 24×24 owner: 1152 real index/palette selections.
    nearest
        .validate_with_limits(&ResourceLimits {
            max_filter_work: 1_152,
            ..Default::default()
        })
        .unwrap();
    assert!(
        nearest
            .validate_with_limits(&ResourceLimits {
                max_filter_work: 1_151,
                ..Default::default()
            })
            .is_err()
    );
    value["layers"][0]["sampling"] = json!({"source":"bilinear","mask":"bilinear"});
    let bilinear = scene(value);
    // Bilinear performs four premultiplied lookups per role; no nearest-cost admission shortcut.
    bilinear
        .validate_with_limits(&ResourceLimits {
            max_filter_work: 4_608,
            ..Default::default()
        })
        .unwrap();
    assert!(
        bilinear
            .validate_with_limits(&ResourceLimits {
                max_filter_work: 4_607,
                ..Default::default()
            })
            .is_err()
    );
}

#[test]
fn all_frozen_versions_reject_pixel_presence_content_and_effects() {
    for version in 1..=11 {
        let mut base = wire();
        base["schema_version"] = version.into();
        if version == 1 {
            base.as_object_mut().unwrap().remove("assets");
            base["layers"][0]["content"] = json!({"type":"circle","radius":1});
        }
        for sampling in [Value::Null, json!({}), json!({"source":"bilinear"})] {
            let mut value = base.clone();
            value["layers"][0]["sampling"] = sampling.clone();
            assert!(
                serde_json::from_value::<Scene>(value).is_err(),
                "version{version}"
            );
            if version >= 5 {
                let mut nested = base.clone();
                let mut layer = nested["layers"][0].clone();
                layer["sampling"] = sampling;
                nested["compositions"] = json!([{"id":"unused","width":24,"height":24,"duration_frames":120,"background":[0,0,0,0],"layers":[layer]}]);
                assert!(serde_json::from_value::<Scene>(nested).is_err());
            }
        }
        for pixel_canvas in [Value::Null, canvas()] {
            let mut value = base.clone();
            value["output"] = json!({"pixel_canvas":pixel_canvas.clone()});
            assert!(serde_json::from_value::<Scene>(value).is_err());
            if version >= 5 {
                let mut nested = base.clone();
                nested["compositions"] = json!([{"id":"unused","width":24,"height":24,"duration_frames":120,"background":[0,0,0,0],"layers":[],"pixel_canvas":pixel_canvas}]);
                assert!(serde_json::from_value::<Scene>(nested).is_err());
            }
        }
        for role in ["source", "mask"] {
            let mut value = base.clone();
            let content = json!({"type":"indexed_image","asset":"tile","width":4,"height":4});
            if role == "source" {
                value["layers"][0]["content"] = content;
            } else {
                value["layers"][0]["mask"] = json!({"content":content});
            }
            assert!(serde_json::from_value::<Scene>(value).is_err());
        }
        for effect in [
            json!({"type":"pixel_grid","cell_px":[1,1]}),
            json!({"type":"palette_quantize","palette":{"colors":[[0,0,0,255]]}}),
            json!({"type":"alpha_outline","radius_px":0,"color":[0,0,0,0]}),
        ] {
            let mut value = base.clone();
            value["layers"][0]["effects"] = json!([effect]);
            assert!(serde_json::from_value::<Scene>(value).is_err());
        }
    }
}

#[test]
fn programmatic_old_scenes_cannot_bypass_new_wire_gates() {
    let mut value = wire();
    value["layers"][0]["sampling"] = json!({"source":"nearest"});
    let source = scene(value);
    for version in 1..=11 {
        let mut old = source.clone();
        old.schema_version = version;
        assert!(
            old.validate()
                .unwrap_err()
                .iter()
                .any(|error| error.message.contains("schema v12"))
        );
    }
    let mut value = wire();
    value["output"] = json!({"pixel_canvas":canvas()});
    let mut old = scene(value);
    old.schema_version = 11;
    assert!(
        old.validate()
            .unwrap_err()
            .iter()
            .any(|error| error.path == "output.pixel_canvas")
    );
}

#[test]
fn samplers_require_nonempty_matching_raster_roles() {
    for sampling in [json!({}), json!({"mask":"nearest"})] {
        let mut value = wire();
        value["layers"][0]["sampling"] = sampling;
        assert!(scene(value).validate().is_err());
    }
    let mut value = wire();
    value["layers"][0]["sampling"] = json!({"source":"nearest","mask":"bilinear"});
    value["layers"][0]["mask"] =
        json!({"content":{"type":"image","asset":"tile","width":4,"height":4}});
    let valid = scene(value.clone());
    valid.validate().unwrap();
    assert_eq!(scene(serde_json::to_value(&valid).unwrap()), valid);
    value["layers"][0]["content"] = json!({"type":"circle","radius":1});
    assert!(scene(value).validate().is_err());
}

#[test]
fn palettes_cycles_and_inactive_parameters_are_strictly_validated() {
    assert!(
        serde_json::from_value::<PaletteAlpha>(json!({"type":"preserve","unknown":null})).is_err()
    );
    assert!(
        serde_json::from_value::<PaletteAlpha>(
            json!({"type":"binary","threshold":0.5,"unknown":null})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<IndexedPalette>(json!({"type":"embedded","unknown":null}))
            .is_err()
    );
    for colors in [vec![], vec![[0, 0, 0, 255]; 257], vec![[0, 0, 0, 254]]] {
        let mut value = wire();
        value["layers"][0]["effects"] =
            json!([{"type":"palette_quantize","palette":{"colors":colors}}]);
        assert!(scene(value).validate().is_err());
    }
    for invalid in [
        json!({"start":0,"length":1,"rate_hz":{"numerator":12,"denominator":1}}),
        json!({"start":1,"length":2,"rate_hz":{"numerator":12,"denominator":1}}),
        json!({"start":0,"length":2,"phase_offset":2,"rate_hz":{"numerator":12,"denominator":1}}),
        json!({"start":0,"length":2,"rate_hz":{"numerator":0,"denominator":1}}),
        json!({"start":0,"length":2,"rate_hz":{"numerator":12,"denominator":0}}),
    ] {
        let mut value = wire();
        value["layers"][0]["effects"] = json!([{"type":"palette_quantize","palette":{"colors":[[0,0,0,255],[255,255,255,255]],"cycle":invalid}}]);
        assert!(scene(value).validate().is_err());
    }
    for threshold in [0.0, -0.1, 1.01] {
        let mut value = wire();
        value["layers"][0]["effects"] =
            json!([{"type":"alpha_outline","radius_px":0,"threshold":threshold,"color":[0,0,0,0]}]);
        assert!(scene(value).validate().is_err());
    }
    let mut invalid = scene(wire());
    invalid.layers[0].effects = vec![Effect::AlphaOutline {
        radius_px: 0,
        threshold: f32::NAN,
        color: [0.; 4],
        placement: OutlinePlacement::Outside,
    }];
    assert!(invalid.validate().is_err());
    for cell in [[0, 1], [1, 4097]] {
        invalid.layers[0].effects = vec![Effect::PixelGrid {
            cell_px: cell,
            origin_px: [0, 0],
            edge: SampleEdge::Clamp,
        }];
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn indexed_bindings_allow_alpha_and_duplicates_without_inferring_indices() {
    let mut value = wire();
    value["layers"][0]["content"] = json!({"type":"indexed_image","asset":"tile","width":4,"height":4,
        "palette":{"type":"override","palette":{"colors":[[20,30,40,128],[20,30,40,128]],"cycle":cycle()}}});
    scene(value.clone()).validate().unwrap();
    value["assets"][0]["kind"] = "svg".into();
    assert!(scene(value).validate().is_err());
    let mut embedded = wire();
    embedded["layers"][0]["content"] = json!({"type":"indexed_image","asset":"tile","width":4,"height":4,
        "palette":{"type":"embedded","cycle":{"start":255,"length":2,"rate_hz":{"numerator":1,"denominator":1}}}});
    assert!(scene(embedded).validate().is_err());
}

#[test]
fn exact_discrete_outline_and_palette_work_has_shared_exposure_limits() {
    // The r1/r2 neighborhoods contain five and thirteen integer sites independently by geometry.
    assert_eq!(outline_disk_taps(0), 1);
    assert_eq!(outline_disk_taps(1), 5);
    assert_eq!(outline_disk_taps(2), 13);
    assert_eq!(outline_disk_taps(4), 49);
    assert_eq!(outline_disk_taps(8), 197);
    assert_eq!(outline_disk_taps(32), 3209);
    let outline = Effect::AlphaOutline {
        radius_px: 4,
        threshold: 0.5,
        color: [1.; 4],
        placement: OutlinePlacement::Both,
    };
    assert_eq!(outline.work(1920, 1080).unwrap(), 126_489_600);
    let mut value = wire();
    value["width"] = 1920.into();
    value["height"] = 1080.into();
    let mut valid = scene(value);
    valid.layers[0].effects = vec![outline];
    valid.validate().unwrap();
    valid.output = Some(OutputSettings {
        dither: None,
        pixel_canvas: None,
        temporal: Some(TemporalOutput::MotionBlur {
            samples: 8,
            shutter: ShutterFraction {
                numerator: 1,
                denominator: 1,
            },
            boundary: TemporalBoundary::Clamp,
        }),
    });
    // Eight exposure samples multiply the work to 1,011,916,800; pin the budget the case was sized for.
    let eight_outlines = ResourceLimits {
        max_filter_work: 1_000_000_000,
        ..Default::default()
    };
    assert!(valid.validate_with_limits(&eight_outlines).is_err());
    valid.validate().unwrap();
    valid.output.as_mut().unwrap().temporal = Some(TemporalOutput::MotionBlur {
        samples: 8,
        shutter: ShutterFraction {
            numerator: 0,
            denominator: 1,
        },
        boundary: TemporalBoundary::Clamp,
    });
    valid.validate().unwrap();
    valid.layers[0].effects = vec![Effect::PixelGrid {
        cell_px: [1, 1],
        origin_px: [i32::MIN, i32::MAX],
        edge: SampleEdge::Transparent,
    }];
    assert_eq!(valid.layers[0].effects[0].work(1920, 1080).unwrap(), 0);
}

#[test]
fn pixel_canvas_dimensions_palette_clock_and_schema_boundaries_are_explicit() {
    let mut value = wire();
    value["output"] = json!({"pixel_canvas":canvas()});
    let mut valid = scene(value);
    // Declaration-only validation is supplemented by renderer-native raster lattice admission.
    valid.layers.clear();
    valid.validate().unwrap();
    valid.width = 23;
    assert!(valid.validate().is_err());
    valid.width = 24;
    let config = valid
        .output
        .as_mut()
        .unwrap()
        .pixel_canvas
        .as_mut()
        .unwrap();
    config.palette.cycle = Some(PaletteCycle {
        start: 0,
        length: 2,
        rate_hz: FrameRate::new(1, 1).unwrap(),
        phase_offset: 0,
        direction: CycleDirection::Forward,
        clock: EffectClock::Layer,
    });
    assert!(valid.validate().is_err());
    assert_eq!(
        schema_json_for_version(11).unwrap(),
        serde_json::from_str::<Value>(include_str!("../../../schema/scene-v11.schema.json"))
            .unwrap()
    );
    let current = schema_json_for_version(12).unwrap();
    assert_eq!(
        current,
        serde_json::from_str::<Value>(include_str!("../../../schema/scene-v12.schema.json"))
            .unwrap()
    );
    assert_eq!(current["properties"]["schema_version"]["const"], 12);
    assert!(current["$defs"]["Layer"]["properties"]["sampling"].is_object());
}

#[test]
fn migration_preserves_legacy_bytes_and_rejects_downgrade() {
    let mut value = wire();
    value["schema_version"] = 11.into();
    let old = scene(value);
    let migrated = migrate_to_v12(&old).unwrap();
    let mut restored = migrated.clone();
    restored.schema_version = 11;
    assert_eq!(
        serde_json::to_vec(&restored).unwrap(),
        serde_json::to_vec(&old).unwrap()
    );
    assert!(migrate_to_v11(&migrated).is_err());
}

#[test]
fn final_owner_work_counts_each_native_instance_before_expansion() {
    let mut value = wire();
    let final_canvas =
        json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}});
    value["output"] = json!({"pixel_canvas":final_canvas});
    value["compositions"] = json!([{"id":"child","width":8,"height":8,"duration_frames":120,"background":[0,0,0,0],"layers":[],"pixel_canvas":final_canvas}]);
    value["layers"] = json!([
        {"id":"one","color":[1,1,1,1],"content":{"type":"composition","composition":"child"}},
        {"id":"two","color":[1,1,1,1],"content":{"type":"composition","composition":"child"}}
    ]);
    let valid = scene(value);
    // (24*24 + 2*8*8) * (2 candidates + 32 resolve + 2 snapshot/grid units) = 25,344.
    valid
        .validate_with_limits(&ResourceLimits {
            max_filter_work: 25_344,
            ..Default::default()
        })
        .unwrap();
    let errors = valid
        .validate_with_limits(&ResourceLimits {
            max_filter_work: 25_343,
            ..Default::default()
        })
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("requested 25344, allowed 25343")),
        "{errors:?}"
    );
    let config = valid
        .output
        .as_ref()
        .unwrap()
        .pixel_canvas
        .as_ref()
        .unwrap();
    assert!(config.work(u32::MAX, u32::MAX).is_err());
}
