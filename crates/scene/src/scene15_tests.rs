// Scene15 wire, admission, and migration guards are independent of raster implementation.
use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

fn native_wire() -> Value {
    json!({"width":8,"height":8,"clear_rgba":[0.0,0.0,0.0,0.0],"samples":"center",
        "meshes":[],"materials":[],"objects":[],
        "camera":{"pose":{"translation":[0.0,0.0,0.0],"rotation_xyzw":[0.0,0.0,0.0,1.0]},
            "animations":{"translation":[],"rotation":[]},
            "projection":{"type":"orthographic","vertical_span":2.0},"near":1.0,"far":9.0},
        "ambient_rgb":[1.0,1.0,1.0],"lights":[]})
}

#[test]
fn scene15_schema_matches_its_versioned_contract() {
    // Detect any accidental widening or drift in the checked-in scene contract.
    let published: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v15.schema.json")).unwrap();
    assert_eq!(schema_json_for_version(15).unwrap(), published);
}

fn scene_wire() -> Value {
    json!({"schema_version":15,"name":"native wire","width":8,"height":8,
        "fps":{"numerator":30,"denominator":1},"duration_frames":20,
        "background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"native","content":{"type":"scene3d","scene":native_wire()},"color":[1,1,1,1]}]})
}

#[test]
fn compact_glb_is_validated_and_frozen_versions_reject_it() {
    let mut wire = scene_wire();
    wire["schema_version"] = json!(35);
    wire["assets"] = json!([{"id":"model","path":"models/cube.glb","kind":"glb"}]);
    wire["layers"][0]["content"] = json!({
        "type":"scene3d_asset","asset":"model","width":8,"height":8,"clear_rgba":[0.0,0.0,0.0,0.0]
    });
    let decode = |value: &Value| parse_scene_bytes(&serde_json::to_vec(value).unwrap());
    let scene = decode(&wire).unwrap();
    scene.validate().unwrap();
    let Content::Scene3dAsset(model) = &scene.layers[0].content else {
        panic!("expected compact native model")
    };
    assert!(!model.pbr);
    assert_eq!(model.animation, None);
    assert_eq!(
        serde_json::to_value(&scene).unwrap()["layers"][0]["content"],
        wire["layers"][0]["content"]
    );
    let mut pbr_wire = wire.clone();
    pbr_wire["layers"][0]["content"]["pbr"] = json!(true);
    let pbr = decode(&pbr_wire).unwrap();
    pbr.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&pbr).unwrap()["layers"][0]["content"]["pbr"],
        true
    );
    let mut animated_wire = wire.clone();
    animated_wire["layers"][0]["content"]["animation"] = json!(0);
    let animated = decode(&animated_wire).unwrap();
    assert_eq!(
        serde_json::to_value(&animated).unwrap()["layers"][0]["content"]["animation"],
        json!(0)
    );
    animated.validate().unwrap();
    animated_wire["layers"][0]["content"]["animation"] = json!(-1);
    assert!(decode(&animated_wire).is_err());
    animated_wire["layers"][0]["content"]["animation"] = json!(u64::from(u32::MAX) + 1);
    assert!(decode(&animated_wire).is_err());
    let mut strict = wire.clone();
    strict["output"] = json!({"pixel_canvas":strict_canvas()});
    assert!(
        decode(&strict)
            .unwrap()
            .validate()
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("strict") && error.path.contains("content"))
    );
    let mut invalid = wire.clone();
    invalid["layers"][0]["content"]["pbr"] = Value::Null;
    assert!(decode(&invalid).is_err());
    invalid = wire.clone();
    invalid["layers"][0]["content"]["unknown"] = json!(1);
    assert!(decode(&invalid).is_err());
    for (field, value) in [
        ("width", json!(0)),
        ("height", json!(4097)),
        ("width", json!(4097)),
        ("clear_rgba", json!([0, 0, 0, 1.1])),
        ("asset", json!("missing")),
    ] {
        invalid = wire.clone();
        invalid["layers"][0]["content"][field] = value;
        assert!(decode(&invalid).unwrap().validate().is_err(), "{field}");
    }
    invalid = wire.clone();
    invalid["assets"][0]["path"] = json!("../outside.glb");
    assert!(decode(&invalid).unwrap().validate().is_err());
    invalid["assets"][0]["path"] = json!("models/cube.png");
    assert!(decode(&invalid).unwrap().validate().is_err());
    invalid["assets"][0]["kind"] = json!("png");
    assert!(decode(&invalid).unwrap().validate().is_err());
    invalid = wire.clone();
    invalid["layers"][0]["content"]["width"] = json!(4096);
    invalid["layers"][0]["content"]["height"] = json!(2049);
    assert!(decode(&invalid).unwrap().validate().is_err());
    let mut masked = wire.clone();
    masked["layers"][0]["mask"] = json!({"content":wire["layers"][0]["content"]});
    masked["layers"][0]["content"] = json!({"type":"rect","width":8,"height":8});
    decode(&masked).unwrap().validate().unwrap();
    masked["layers"][0]["mask"]["content"]["asset"] = json!("missing");
    assert!(decode(&masked).unwrap().validate().is_err());
    // The variant is versioned even when it appears only as a mask.
    invalid = wire.clone();
    invalid["schema_version"] = json!(34);
    invalid["assets"] = json!([]);
    invalid["layers"][0]["mask"] = json!({"content":wire["layers"][0]["content"],"invert":false});
    invalid["layers"][0]["content"] = json!({"type":"rect","width":8,"height":8,"radius":0});
    assert!(decode(&invalid).is_err());
    invalid = wire.clone();
    invalid["schema_version"] = json!(34);
    assert!(decode(&invalid).is_err());
    invalid = wire.clone();
    invalid["schema_version"] = json!(34);
    invalid["layers"][0]["content"] = json!({"type":"rect","width":8,"height":8});
    assert!(decode(&invalid).is_err());
    let mut typed = scene.clone();
    typed.schema_version = 34;
    assert!(typed.validate().is_err());
    let mut nested = wire.clone();
    let native_layer = nested["layers"][0].clone();
    nested["layers"] = json!([]);
    nested["compositions"] = json!([{"id":"unused","width":8,"height":8,"duration_frames":20,
        "background":[0,0,0,0],"layers":[native_layer]}]);
    decode(&nested).unwrap().validate().unwrap();
    nested["compositions"][0]["layers"][0]["content"]["asset"] = json!("missing");
    assert!(decode(&nested).unwrap().validate().is_err());
    nested["schema_version"] = json!(34);
    nested["assets"] = json!([]);
    assert!(decode(&nested).is_err());
}

#[test]
fn compact_animation_obeys_owner_duration_and_shared_key_budget() {
    let mut wire = scene_wire();
    wire["schema_version"] = json!(35);
    wire["assets"] = json!([{"id":"model","path":"models/cube.glb","kind":"glb"}]);
    let mut animated = native_wire();
    animated["camera"]["animations"]["translation"] = json!([{
        "axis":"x","keyframes":[{"frame":0,"value":0},{"frame":19,"value":1}]
    }]);
    let native: scene3d::Scene3d = serde_json::from_value(animated).unwrap();
    let native = Arc::new(native);
    wire["layers"][0]["content"] = json!({
        "type":"scene3d_asset","asset":"model","width":8,"height":8,
        "clear_rgba":[0,0,0,0],"animation":0
    });
    let mut scene = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    let mut resolve = |_model: &scene3d::Scene3dAsset| {
        Ok(ResolvedScene3d {
            scene: Arc::clone(&native),
            textures: None,
            animation_frames: Some(20),
        })
    };
    scene
        .validate_with_resolved_models(&ResourceLimits::default(), &mut resolve)
        .unwrap();
    // A constant tail still counts toward the selected source clip's full duration.
    let mut long_tail = |_model: &scene3d::Scene3dAsset| {
        Ok(ResolvedScene3d {
            scene: Arc::clone(&native),
            textures: None,
            animation_frames: Some(21),
        })
    };
    assert!(
        scene
            .validate_with_resolved_models(&ResourceLimits::default(), &mut long_tail)
            .is_err()
    );
    let mut missing_duration = |_model: &scene3d::Scene3dAsset| {
        Ok(ResolvedScene3d {
            scene: Arc::clone(&native),
            textures: None,
            animation_frames: None,
        })
    };
    assert!(
        scene
            .validate_with_resolved_models(&ResourceLimits::default(), &mut missing_duration)
            .is_err()
    );

    // Static model placements still reject a provider that returns keyed geometry.
    let Content::Scene3dAsset(model) = &mut scene.layers[0].content else {
        panic!("model")
    };
    model.animation = None;
    assert!(
        scene
            .validate_with_resolved_models(&ResourceLimits::default(), &mut resolve)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("must not contain animation keys"))
    );
    let Content::Scene3dAsset(model) = &mut scene.layers[0].content else {
        panic!("model")
    };
    model.animation = Some(0);
    let mut second = scene.layers[0].clone();
    second.id = "second".into();
    scene.layers.push(second);
    let limited = ResourceLimits {
        max_keyframes: 3,
        ..ResourceLimits::default()
    };
    assert!(
        scene
            .validate_with_resolved_models(&limited, &mut resolve)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("keys exceed resource budget"))
    );

    // A mask in a shorter composition must use that composition's own duration.
    let mut mask_layer = scene.layers.pop().unwrap();
    mask_layer.mask = Some(Mask {
        content: mask_layer.content.clone(),
        transform: Transform::default(),
        animations: Vec::new(),
        invert: false,
    });
    mask_layer.content = Content::Rect {
        width: 8.0,
        height: 8.0,
        radius: 0.0,
    };
    scene.compositions.push(Composition {
        id: "child".into(),
        width: 8,
        height: 8,
        duration_frames: 10,
        seed: 0,
        background: [0.0; 4],
        font_scope: None,
        layers: vec![mask_layer],
        camera: None,
        rig: None,
        pixel_canvas: None,
    });
    assert!(
        scene
            .validate_with_resolved_models(&ResourceLimits::default(), &mut resolve)
            .unwrap_err()
            .iter()
            .any(|error| error
                .path
                .contains("compositions[0].layers[0].mask.content")
                && error.message.contains("owner duration"))
    );
}

#[test]
fn resolved_compact_and_embedded_sources_share_aggregate_limits() {
    let mut wire = scene_wire();
    wire["schema_version"] = json!(35);
    wire["assets"] = json!([{"id":"model","path":"model.glb","kind":"glb"}]);
    wire["layers"][0]["content"]["scene"]["meshes"] = json!([{
        "id":"triangle", "source":{"type":"indexed",
            "vertices":[
                {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
            ],"triangles":[[0,1,2]]}
    }]);
    let mut scene = parse_scene_bytes(&serde_json::to_vec(&wire).unwrap()).unwrap();
    let Content::Scene3d { scene: original } = &scene.layers[0].content else {
        panic!("expected embedded native scene")
    };
    let original = Arc::clone(original);
    let compact = Content::Scene3dAsset(scene3d::Scene3dAsset {
        scene_lights: false,
        animation: None,
        asset: "model".into(),
        width: 8,
        height: 8,
        clear_rgba: [0.0; 4],
        pbr: false,
    });
    for id in ["first", "second"] {
        let mut layer = scene.layers[0].clone();
        layer.id = id.into();
        layer.content = compact.clone();
        scene.layers.push(layer);
    }
    let resolved = Arc::new((*original).clone());
    let mut resolver = |_model: &scene3d::Scene3dAsset| {
        Ok(ResolvedScene3d {
            scene: Arc::clone(&resolved),
            textures: None,
            animation_frames: None,
        })
    };
    scene
        .validate_with_resolved_models(&ResourceLimits::default(), &mut resolver)
        .unwrap();
    let limits = ResourceLimits {
        max_total_scene3d_vertices: 8,
        ..ResourceLimits::default()
    };
    // Authored validation sees only the embedded three vertices; resolved admission sees nine.
    scene.validate_with_limits(&limits).unwrap();
    assert!(
        scene
            .validate_with_resolved_models(&limits, &mut resolver)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("vertices"))
    );
    let limits = ResourceLimits {
        max_total_scene3d_triangles: 2,
        ..ResourceLimits::default()
    };
    assert!(
        scene
            .validate_with_resolved_models(&limits, &mut resolver)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("triangles"))
    );
    scene.layers[2].content = Content::Rect {
        width: 8.0,
        height: 8.0,
        radius: 0.0,
    };
    scene.layers[2].mask = Some(Mask {
        content: compact,
        transform: Transform::default(),
        animations: Vec::new(),
        invert: false,
    });
    let nested = scene.layers.pop().unwrap();
    scene.compositions.push(Composition {
        id: "nested".into(),
        width: 8,
        height: 8,
        duration_frames: 20,
        seed: 0,
        background: [0.0; 4],
        font_scope: None,
        layers: vec![nested],
        camera: None,
        rig: None,
        pixel_canvas: None,
    });
    assert!(scene.validate_with_resolved_models(&limits, &mut resolver).unwrap_err()
        .iter().any(|error| error.message.contains("triangles") && error.path.contains("mask.content")));
    let one = scene3d_memory::source_owned_bytes(&original, "test").unwrap()
        + (2 * std::mem::size_of::<usize>() + std::mem::align_of::<scene3d::Scene3d>()) as u64;
    let limits = ResourceLimits {
        max_scene3d_source_bytes: one + 1,
        ..ResourceLimits::default()
    };
    assert!(
        scene
            .validate_with_resolved_models(&limits, &mut resolver)
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("capacities"))
    );
    scene.layers.truncate(1);
    scene.compositions.clear();
    // Legacy scenes do not need to invoke the resolver and keep their previous result.
    let mut no_models = |_model: &scene3d::Scene3dAsset| -> Result<ResolvedScene3d, String> {
        panic!("legacy source must not resolve a model")
    };
    assert_eq!(
        scene.validate_with_limits(&limits),
        scene.validate_with_resolved_models(&limits, &mut no_models)
    );
}

fn strict_canvas() -> Value {
    json!({"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}})
}

#[test]
fn scene15_native_wire_roundtrips_without_wrapper_metadata() {
    let scene: Scene = serde_json::from_value(scene_wire()).unwrap();
    scene.validate().unwrap();
    let encoded = serde_json::to_value(&scene).unwrap();
    assert_eq!(
        encoded["layers"][0]["content"],
        scene_wire()["layers"][0]["content"]
    );
    let decoded: Scene = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded, scene);
}

#[test]
fn native_arc_is_transparent_to_wire_and_shared_by_content_clone() {
    let scene: Scene = serde_json::from_value(scene_wire()).unwrap();
    let content = scene.layers[0].content.clone();
    let Content::Scene3d { scene: original } = &scene.layers[0].content else {
        panic!("fixture");
    };
    let Content::Scene3d { scene: cloned } = &content else {
        panic!("fixture");
    };
    assert!(Arc::ptr_eq(original, cloned));
    // Equality remains structural for independently deserialized content, not pointer identity.
    let separately_decoded: Content =
        serde_json::from_value(serde_json::to_value(content).unwrap()).unwrap();
    assert_eq!(separately_decoded, scene.layers[0].content);
}

#[test]
fn native_wire_keeps_every_field_required_and_rejects_unknown_fields() {
    for pointer in [
        "/layers/0/content",
        "/layers/0/content/scene",
        "/layers/0/content/scene/camera",
        "/layers/0/content/scene/camera/pose",
        "/layers/0/content/scene/camera/projection",
    ] {
        let mut value = scene_wire();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), json!(0));
        assert!(serde_json::from_value::<Scene>(value).is_err(), "{pointer}");
    }
    for field in [
        "width",
        "height",
        "clear_rgba",
        "samples",
        "meshes",
        "materials",
        "objects",
        "camera",
        "ambient_rgb",
        "lights",
    ] {
        let mut value = scene_wire();
        value["layers"][0]["content"]["scene"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<Scene>(value).is_err(), "{field}");
    }
    let mut null = scene_wire();
    null["layers"][0]["content"]["scene"] = Value::Null;
    assert!(serde_json::from_value::<Scene>(null).is_err());
}

#[test]
fn old_wire_versions_reject_native_sources_and_inactive_masks() {
    for version in 1..=14 {
        let mut source = scene_wire();
        source["schema_version"] = json!(version);
        source["layers"][0]["start_frame"] = json!(19);
        let error = serde_json::from_value::<Scene>(source)
            .unwrap_err()
            .to_string();
        assert!(error.contains("schema v15"), "v{version}: {error}");

        let mut masked = scene_wire();
        masked["schema_version"] = json!(version);
        masked["layers"][0]["content"] = json!({"type":"rect","width":2,"height":2});
        masked["layers"][0]["mask"] = json!({"content":{"type":"scene3d","scene":native_wire()}});
        assert!(
            serde_json::from_value::<Scene>(masked).is_err(),
            "v{version} mask"
        );
    }
}

#[test]
fn old_versions_reject_native_in_unused_composition_library() {
    for version in 5..=14 {
        let mut value = scene_wire();
        let native_layer = value["layers"][0].clone();
        value["schema_version"] = json!(version);
        value["layers"] = json!([]);
        value["compositions"] = json!([{"id":"unused","width":8,"height":8,"duration_frames":20,
            "background":[0,0,0,0],"layers":[native_layer]}]);
        let error = serde_json::from_value::<Scene>(value)
            .unwrap_err()
            .to_string();
        assert!(error.contains("schema v15"), "v{version}: {error}");
    }
}

#[test]
fn typed_old_version_cannot_bypass_wire_gate_or_source_admission() {
    let mut scene: Scene = serde_json::from_value(scene_wire()).unwrap();
    scene.schema_version = 14;
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("schema v15"))
    );

    let mut invalid = scene_wire();
    invalid["layers"][0]["start_frame"] = json!(19);
    invalid["layers"][0]["content"]["scene"]["meshes"] = json!([{"id":"unused",
        "source":{"type":"indexed","vertices":[{"position":[0,0,0],"normal":[0,0,0],"color":[1,1,1,1]}],"triangles":[[0,0,0]]}}]);
    let scene: Scene = serde_json::from_value(invalid).unwrap();
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.contains("meshes[0]") && e.path.contains("normal"))
    );
}

#[test]
fn strict_owners_reject_native_source_mask_and_unused_native_definition() {
    let mut value = scene_wire();
    value["output"] = json!({"pixel_canvas":strict_canvas()});
    value["layers"][0]["start_frame"] = json!(19);
    let scene: Scene = serde_json::from_value(value).unwrap();
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.message.contains("strict") && e.path.contains("content"))
    );

    let mut value = scene_wire();
    value["output"] = json!({"pixel_canvas":strict_canvas()});
    value["layers"][0]["content"] = json!({"type":"rect","width":2,"height":2});
    value["layers"][0]["mask"] = json!({"content":{"type":"scene3d","scene":native_wire()}});
    let scene: Scene = serde_json::from_value(value).unwrap();
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.contains("mask.content"))
    );

    let mut value = scene_wire();
    let native_layer = value["layers"][0].clone();
    value["layers"] = json!([]);
    value["compositions"] = json!([{"id":"unused","width":8,"height":8,"duration_frames":20,
        "background":[0,0,0,0],"pixel_canvas":strict_canvas(),"layers":[native_layer]}]);
    let scene: Scene = serde_json::from_value(value).unwrap();
    assert!(
        scene
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.path.contains("compositions[0]") && e.path.contains("content"))
    );
}

#[test]
fn explicit_migration_enables_no_native_content_and_is_idempotent() {
    let mut old = scene_wire();
    old["schema_version"] = json!(14);
    old["layers"][0]["content"] = json!({"type":"rect","width":2,"height":2});
    let original: Scene = serde_json::from_value(old).unwrap();
    let migrated = migrate_to_v15(&original).unwrap();
    let mut expected = serde_json::to_value(&original).unwrap();
    expected["schema_version"] = json!(15);
    assert_eq!(serde_json::to_value(&migrated).unwrap(), expected);
    assert_eq!(migrate_to_v15(&migrated).unwrap(), migrated);
    // V14 must become a true non-downgrading migration when V15 exists.
    assert!(migrate_to_v14(&migrated).is_err());
}

#[test]
fn old_schema_lookup_keeps_all_fourteen_frozen_documents() {
    for version in 1..=14 {
        let path = format!(
            "{}/../../schema/scene-v{version}.schema.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let frozen: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(schema_json_for_version(version).unwrap(), frozen);
    }
    assert!(
        schema_json_for_version(14).unwrap()["$defs"]["Content"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["properties"]["type"]["const"] != "scene3d")
    );
    assert_eq!(
        schema_json_for_version(15).unwrap()["properties"]["schema_version"]["const"],
        json!(15)
    );
}

#[test]
fn native_source_counts_span_inactive_masks_and_unused_definitions() {
    let mut value = scene_wire();
    let mesh = json!({"id":"mesh","source":{"type":"box","size":[1,1,1]}});
    value["layers"][0]["content"]["scene"]["meshes"] = json!([mesh]);
    let native = value["layers"][0]["content"].clone();
    value["layers"][0]["mask"] = json!({"content":native});
    value["layers"][0]["start_frame"] = json!(19);
    let scene: Scene = serde_json::from_value(value).unwrap();
    scene.validate().unwrap();
    // Two box declarations charge 48 source vertices and 24 triangles, even with no objects.
    let exact = ResourceLimits {
        max_total_scene3d_vertices: 48,
        max_total_scene3d_triangles: 24,
        ..ResourceLimits::default()
    };
    scene.validate_with_limits(&exact).unwrap();
    assert!(
        scene
            .validate_with_limits(&ResourceLimits {
                max_total_scene3d_vertices: 47,
                ..exact.clone()
            })
            .is_err()
    );
    assert!(
        scene
            .validate_with_limits(&ResourceLimits {
                max_total_scene3d_triangles: 23,
                ..exact
            })
            .is_err()
    );
}

#[test]
fn shared_native_owner_bytes_are_counted_once_but_declarations_and_keys_are_not() {
    let mut value = scene_wire();
    value["layers"][0]["content"]["scene"]["meshes"] =
        json!([{"id":"mesh","source":{"type":"box","size":[1,1,1]}}]);
    value["layers"][0]["content"]["scene"]["camera"]["animations"]["translation"] = json!([
        {"axis":"x","keyframes":[{"frame":0,"value":0},{"frame":20,"value":1}]}]);
    let mut scene: Scene = serde_json::from_value(value).unwrap();
    let Content::Scene3d { scene: source } = &scene.layers[0].content else {
        panic!("fixture")
    };
    let bytes = crate::scene3d_memory::source_owned_bytes(source, "native").unwrap()
        + (2 * std::mem::size_of::<usize>() + std::mem::align_of::<scene3d::Scene3d>()) as u64;
    let mut second = scene.layers[0].clone();
    second.id = "shared".into();
    scene.layers.push(second);
    let exact = ResourceLimits {
        max_scene3d_source_bytes: bytes,
        max_keyframes: 4,
        ..ResourceLimits::default()
    };
    scene.validate_with_limits(&exact).unwrap();
    assert!(
        scene
            .validate_with_limits(&ResourceLimits {
                max_scene3d_source_bytes: bytes - 1,
                ..exact.clone()
            })
            .is_err()
    );
    assert!(
        scene
            .validate_with_limits(&ResourceLimits {
                max_keyframes: 3,
                ..exact.clone()
            })
            .is_err()
    );
    // Replacing the second shared owner by independently decoded equal data retains another allocation.
    let Content::Scene3d { scene: source } = &scene.layers[0].content else {
        panic!("fixture")
    };
    scene.layers[1].content = Content::Scene3d {
        scene: Arc::new(source.as_ref().clone()),
    };
    assert!(scene.validate_with_limits(&exact).is_err());
}

#[test]
fn shared_source_still_validates_each_owner_duration() {
    let mut value = scene_wire();
    value["layers"][0]["content"]["scene"]["camera"]["animations"]["translation"] = json!([
        {"axis":"x","keyframes":[{"frame":0,"value":0},{"frame":20,"value":1}]}]);
    let mut scene: Scene = serde_json::from_value(value).unwrap();
    let source = scene.layers[0].clone();
    scene.compositions.push(Composition {
        font_scope: None,
        id: "short_unused".into(),
        width: 8,
        height: 8,
        duration_frames: 10,
        seed: 0,
        background: [0.0; 4],
        layers: vec![source],
        camera: None,
        rig: None,
        pixel_canvas: None,
    });
    let errors = scene.validate().unwrap_err();
    assert!(errors.iter().any(|error| error.path.contains("compositions[0]") && error.path.contains("keyframes")));
}
