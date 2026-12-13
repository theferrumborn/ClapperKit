//! Scene22 adds skinned indexed geometry without changing the frozen Scene21 reader.
use rve_scene::{SCHEMA_VERSION, Scene, migrate_to_v22, parse_scene_bytes};
use serde_json::{Value, json};

fn document(version: u64, skinned: bool) -> Value {
    // Start from the established valid native 3D scene so unrelated fields stay realistic.
    let mut scene: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene.json"
    ))
    .unwrap();
    scene["schema_version"] = json!(version);
    if skinned {
        scene["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
            "type": "skinned_indexed",
            "vertices": [
                {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
            ],
            "triangles": [[0,1,2]],
            "skin": {
                "joints": [{
                    "parent": null,
                    "transform": {"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                    "animations": {"translation":[],"scale":[],"rotation":[]},
                    "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
                }],
                "influences": [
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                    {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
                ]
            }
        });
    }
    scene
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn frozen_scene21_native_geometry_remains_valid_and_rejects_skinning() {
    let legacy = document(21, false);
    let parsed = parse_scene_bytes(&bytes(&legacy)).unwrap();
    assert!(parsed.validate().is_ok());

    let unsupported = document(21, true);
    assert!(parse_scene_bytes(&bytes(&unsupported)).is_err());

    // The in-memory API enforces the same version gate as the byte parser.
    let mut typed = parse_scene_bytes(&bytes(&document(22, true))).unwrap();
    typed.schema_version = 21;
    assert!(
        typed
            .validate()
            .unwrap_err()
            .iter()
            .any(|error| error.message.contains("schema v22"))
    );
}

#[test]
fn scene22_exact_parser_validates_skin_and_generic_serde_requires_bytes() {
    // Scene22 remains readable when a newer current scene version is introduced.
    const { assert!(SCHEMA_VERSION >= 22) };
    let encoded = bytes(&document(22, true));
    let parsed = parse_scene_bytes(&encoded).unwrap();
    assert_eq!(parsed.schema_version, 22);
    assert!(parsed.validate().is_ok());
    assert!(serde_json::from_slice::<Scene>(&encoded).is_err());

    let mut bad_weight = document(22, true);
    bad_weight["layers"][0]["content"]["scene"]["meshes"][0]["source"]["skin"]["influences"][0]["weights"] =
        json!([0, 0, 0, 0]);
    assert!(
        parse_scene_bytes(&bytes(&bad_weight))
            .unwrap()
            .validate()
            .is_err()
    );

    let mut cycle = document(22, true);
    cycle["layers"][0]["content"]["scene"]["meshes"][0]["source"]["skin"]["joints"] = json!([
        {"parent":1,"transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]},
        {"parent":0,"transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"scale":[],"rotation":[]},"inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}
    ]);
    assert!(
        parse_scene_bytes(&bytes(&cycle))
            .unwrap()
            .validate()
            .is_err()
    );
}

#[test]
fn explicit_migration_to_scene22_preserves_all_legacy_scene_values() {
    let original = parse_scene_bytes(&bytes(&document(21, false))).unwrap();
    let migrated = migrate_to_v22(&original).unwrap();
    let mut expected = original;
    expected.schema_version = 22;
    assert_eq!(migrated, expected);
}

#[test]
fn schema22_is_the_frozen_published_contract() {
    // Later scene vocabulary must not silently appear in the version-22 schema.
    let expected: Value =
        serde_json::from_str(include_str!("../../../schema/scene-v22.schema.json")).unwrap();
    let schema = rve_scene::schema_json_for_version(22).unwrap();
    assert_eq!(schema, expected);
    assert_eq!(schema["properties"]["schema_version"]["const"], 22);
    let variants: Vec<_> = schema["$defs"]["MeshSource3d"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| variant["properties"]["type"]["const"].as_str().unwrap())
        .collect();
    assert_eq!(
        variants,
        ["box", "plane", "uv_sphere", "indexed", "skinned_indexed"]
    );
}
