//! Scene23 textured native content retains the frozen older contracts.
use rve_scene::{
    Content, ResourceLimits, Scene, migrate_to_v22, migrate_to_v23, parse_scene_bytes,
};
use serde_json::{Value, json};

fn document(version: u32) -> Value {
    let mut root: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    root["schema_version"] = json!(version);
    root["assets"] = json!([{"id":"tex","path":"tex.png","kind":"png"}]);
    let content = &mut root["layers"][0]["content"];
    content["type"] = json!("scene3d_textured");
    content["scene"]["meshes"][0]["source"] = json!({"type":"indexed","vertices":[
        {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
        {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
        {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}],"triangles":[[0,1,2]]});
    content["textures"] = json!({"mesh_uvs":[{"mesh":"orb","uv":[[0.125,0.0],[1.0,0.0],[0.0,1.0]]}],"materials":[{"material":"coral","asset":"tex"}]});
    root
}
fn parse(value: &Value) -> Scene {
    parse_scene_bytes(&serde_json::to_vec(value).unwrap()).unwrap()
}

#[test]
fn textured_version_admission_and_bound_assets_are_checked() {
    let scene = parse(&document(23));
    assert!(scene.validate().is_ok());
    assert!(serde_json::from_slice::<Scene>(&serde_json::to_vec(&document(23)).unwrap()).is_err());
    assert!(parse_scene_bytes(&serde_json::to_vec(&document(22)).unwrap()).is_err());
    let mut older = scene.clone();
    older.schema_version = 22;
    assert!(older.validate().is_err());
    assert!(migrate_to_v22(&scene).is_err());
    let mut wrong = document(23);
    wrong["assets"][0]["kind"] = json!("svg");
    assert!(parse(&wrong).validate().is_err());
    wrong = document(23);
    wrong["layers"][0]["content"]["textures"]["mesh_uvs"][0]["uv"] = json!([[0, 0]]);
    assert!(parse(&wrong).validate().is_err());
    let limits = ResourceLimits {
        max_scene3d_source_bytes: 1,
        ..Default::default()
    };
    assert!(scene.validate_with_limits(&limits).is_err());
}

#[test]
fn exact_uv_rounding_and_migration_preserve_values() {
    // This decimal lies just above the midpoint between adjacent f32 values.
    let token = "1.0000000596046447753906250000000000000001";
    let encoded = serde_json::to_string(&document(23))
        .unwrap()
        .replace("\"uv\":[[0.125,0.0]", &format!("\"uv\":[[{token},0.0]"));
    assert!(encoded.contains(token));
    let scene = parse_scene_bytes(encoded.as_bytes()).unwrap();
    let Content::Scene3dTextured { textures, .. } = &scene.layers[0].content else {
        panic!("expected textured content")
    };
    assert_eq!(
        textures.mesh_uvs[0].uv[0][0].to_bits(),
        token.parse::<f32>().unwrap().to_bits()
    );
    assert_eq!(migrate_to_v23(&scene).unwrap(), scene);
}

#[test]
fn latest_schema_matches_its_typed_contract() {
    // The current schema publishes the typed Scene vocabulary plus its explicit non-null guards.
    let published = rve_scene::schema_json_for_version(rve_scene::SCHEMA_VERSION).unwrap();
    let raw = serde_json::to_value(schemars::schema_for!(Scene)).unwrap();
    assert_eq!(
        published["properties"]["schema_version"]["const"],
        rve_scene::SCHEMA_VERSION
    );
    assert_eq!(
        published["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        raw["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
    assert_eq!(
        published["$defs"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        raw["$defs"].as_object().unwrap().keys().collect::<Vec<_>>()
    );
    assert_eq!(published["required"], raw["required"]);
    assert!(
        published["$defs"]["Transform"]["properties"]["anchor"]
            .get("default")
            .is_none()
    );
    assert_eq!(
        published["$defs"]["Material3d"]["properties"]["pbr"]["$ref"],
        "#/$defs/PbrMaterial3d"
    );
    assert_eq!(
        published["$defs"]["Camera3d"]["properties"]["depth_of_field"]["$ref"],
        "#/$defs/DepthOfField3d"
    );
    assert_eq!(
        published["$defs"]["Camera3d"]["properties"]["focus_object"]["type"],
        "string"
    );
    assert_eq!(
        rve_scene::schema_json_for_version(23).unwrap()["properties"]["schema_version"]["const"],
        23
    );
    assert_eq!(
        rve_scene::schema_json_for_version(22).unwrap()["properties"]["schema_version"]["const"],
        22
    );
}

#[test]
fn older_versions_cannot_hide_textured_content_in_masks_or_dormant_compositions() {
    let mut source = document(22);
    let textured = source["layers"][0]["content"].clone();
    source["layers"][0]["content"]["type"] = json!("scene3d");
    source["layers"][0]["content"]
        .as_object_mut()
        .unwrap()
        .remove("textures");
    assert!(parse_scene_bytes(&serde_json::to_vec(&source).unwrap()).is_ok());
    let mut mask = source.clone();
    mask["layers"][0]["mask"] = json!({"content":textured.clone()});
    assert!(parse_scene_bytes(&serde_json::to_vec(&mask).unwrap()).is_err());
    source["compositions"] = json!([{"id":"unused","width":100,"height":100,"duration_frames":1,"background":[0,0,0,0],"layers":[source["layers"][0].clone()]}]);
    source["compositions"][0]["layers"][0]["content"] = textured;
    let error = parse_scene_bytes(&serde_json::to_vec(&source).unwrap()).unwrap_err();
    assert!(error.to_string().contains("requires schema v23"));
}
