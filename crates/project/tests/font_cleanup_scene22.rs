//! Scene22 font cleanup preserves skinned native 3D scene data.

use rve_project::font_cleanup::prune_unused_fonts;
use rve_scene::parse_scene_bytes;
use serde_json::{Value, json};

fn scene22() -> rve_scene::Scene {
    // Start with the real native orbit fixture so the cleanup covers a complete native scene.
    let mut document: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    document["schema_version"] = json!(22);
    document["fonts"] = json!([
        {"id":"fallback","path":"unused-by-this-structural-test/fallback.ttf","family":"Fallback"},
        {"id":"unused","path":"unused-by-this-structural-test/unused.ttf","family":"Unused"}
    ]);
    document["font_scope"] = json!(["fallback"]);
    // Use valid Scene22 skin data on the fixture's first native mesh.
    document["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
        "type":"skinned_indexed",
        "vertices":[
            {"position":[0,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[1,0,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,1,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],
        "triangles":[[0,1,2]],
        "skin":{
            "joints":[{
                "parent":null,
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
            }],
            "influences":[
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
            ]
        }
    });
    // A real font reference demonstrates that the fallback declaration remains reachable.
    document["layers"].as_array_mut().unwrap().push(json!({
        "id":"fallback-proof",
        "content":{"type":"text","text":"Fallback","font":"fallback","size":12,"max_width":160},
        "color":[1,1,1,1]
    }));
    parse_scene_bytes(&serde_json::to_vec(&document).unwrap()).unwrap()
}

#[test]
fn scene22_prune_keeps_fallback_and_skinned_native_scene_and_is_idempotent() {
    let input = scene22();
    let input_layers = input.layers.clone();
    let output = prune_unused_fonts(&input).unwrap();

    assert_eq!(output.removed_ids, ["unused"]);
    assert_eq!(output.scene.schema_version, 22);
    assert_eq!(output.scene.layers, input_layers);
    assert_eq!(
        output
            .scene
            .fonts
            .iter()
            .map(|font| font.id.as_str())
            .collect::<Vec<_>>(),
        ["fallback"]
    );
    assert_eq!(output.scene.font_scope, input.font_scope);
    output.scene.validate().unwrap();

    // Running the structural edit again leaves the valid Scene22 document unchanged.
    let second = prune_unused_fonts(&output.scene).unwrap();
    assert!(second.removed_ids.is_empty());
    assert_eq!(second.scene, output.scene);
}
