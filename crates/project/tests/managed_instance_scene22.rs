//! Managed recipe edits preserve unrelated Scene22 skinned native geometry.
use rve_project::style::{
    RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, attach_managed_instance,
    compile_managed_scene, detach_managed_instance, recompose_managed_instance,
    verify_managed_instance,
};
use rve_scene::{Scene, parse_scene_bytes};
use serde_json::{Value, json};

fn source() -> RecipeSourceEnvelope {
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let mut request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    request.instance_id = "managed-overlay".into();
    RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    })
}

fn hash(source: &RecipeSourceEnvelope) -> String {
    blake3::hash(&serde_json::to_vec(source).unwrap())
        .to_hex()
        .to_string()
}

fn host(source: &RecipeSourceEnvelope) -> Scene {
    // Use the compiled recipe's exact canvas/clock contract while keeping its content unrelated.
    let mut host = compile_managed_scene(source, &hash(source)).unwrap();
    host.authoring = None;
    host.authoring_instances.clear();
    host.layers.clear();
    host.compositions.clear();
    host.schema_version = 22;
    let mut native: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/native3d-orbit/scene15-fixture.json"
    ))
    .unwrap();
    native["schema_version"] = json!(22);
    native["layers"][0]["content"]["scene"]["meshes"][0]["source"] = json!({
        "type":"skinned_indexed",
        "vertices":[
            {"position":[-0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0.5,-0.5,0],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.5,0],"normal":[0,0,1],"color":[1,1,1,1]}
        ],
        "triangles":[[0,1,2]],
        "skin":{
            "joints":[{
                "parent":null,
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[{"axis":"x","keyframes":[{"frame":0,"value":0},{"frame":299,"value":0.25}]}],"scale":[],"rotation":[]},
                "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
            }],
            "influences":[
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]},
                {"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}
            ]
        }
    });
    let native = parse_scene_bytes(&serde_json::to_vec(&native).unwrap()).unwrap();
    host.layers.push(native.layers[0].clone());
    host.validate().unwrap();
    host
}

fn roundtrip(scene: &Scene) -> Scene {
    let decoded = parse_scene_bytes(&serde_json::to_vec(scene).unwrap()).unwrap();
    assert_eq!(decoded, *scene);
    decoded
}

#[test]
fn scene22_instance_lifecycle_preserves_unrelated_skin_and_roundtrips() {
    let original_source = source();
    let original_hash = hash(&original_source);
    let host = host(&original_source);
    let native = host.layers[0].clone();
    let native_bytes = serde_json::to_vec(&native).unwrap();
    let attached = attach_managed_instance(&host, &original_source, &original_hash).unwrap();
    assert_eq!(attached.schema_version, 22);
    assert_eq!(attached.layers[0], native);
    assert!(host.authoring_instances.is_empty());
    let attached = roundtrip(&attached);
    verify_managed_instance(
        &attached,
        "managed-overlay",
        &original_source,
        &original_hash,
    )
    .unwrap();

    let mut replacement_source = original_source.clone();
    replacement_source
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "REVISED OVERLAY".into());
    let replacement_hash = hash(&replacement_source);
    let recomposed = recompose_managed_instance(
        &attached,
        "managed-overlay",
        &original_source,
        &original_hash,
        &replacement_source,
        &replacement_hash,
    )
    .unwrap();
    let recomposed = roundtrip(&recomposed);
    assert_eq!(recomposed.layers[0], native);
    assert_eq!(
        serde_json::to_vec(&recomposed.layers[0]).unwrap(),
        native_bytes
    );
    assert_ne!(recomposed.authoring_instances, attached.authoring_instances);
    verify_managed_instance(
        &recomposed,
        "managed-overlay",
        &replacement_source,
        &replacement_hash,
    )
    .unwrap();
    // The old source can no longer authorize edits to the recomposed owned graph.
    assert!(
        verify_managed_instance(
            &recomposed,
            "managed-overlay",
            &original_source,
            &original_hash
        )
        .is_err()
    );

    let detached = detach_managed_instance(&recomposed, "managed-overlay").unwrap();
    let detached = roundtrip(&detached);
    assert!(detached.authoring_instances.is_empty());
    assert_eq!(detached.layers, recomposed.layers);
    assert_eq!(detached.compositions, recomposed.compositions);
    assert_eq!(
        serde_json::to_vec(&detached.layers[0]).unwrap(),
        native_bytes
    );
}

#[test]
fn scene22_verification_rejects_tampered_source_receipt_and_owned_graph() {
    let source = source();
    let digest = hash(&source);
    let attached = attach_managed_instance(&host(&source), &source, &digest).unwrap();
    let original = attached.clone();
    assert!(
        verify_managed_instance(&attached, "managed-overlay", &source, &"0".repeat(64)).is_err()
    );

    let mut changed_source = source.clone();
    changed_source
        .recipe
        .request
        .content
        .text
        .insert("title".into(), "UNAUTHORIZED".into());
    assert!(
        verify_managed_instance(
            &attached,
            "managed-overlay",
            &changed_source,
            &hash(&changed_source)
        )
        .is_err()
    );

    let mut receipt_changed = attached.clone();
    receipt_changed.authoring_instances[0].storage_hash = "0".repeat(64);
    assert!(
        verify_managed_instance(&receipt_changed, "managed-overlay", &source, &digest).is_err()
    );

    let mut graph_changed = attached.clone();
    let owner_id = graph_changed.authoring_instances[0].owner_layer_id.clone();
    graph_changed
        .layers
        .iter_mut()
        .find(|layer| layer.id == owner_id)
        .unwrap()
        .transform
        .x += 1.0;
    assert!(verify_managed_instance(&graph_changed, "managed-overlay", &source, &digest).is_err());
    // Every rejected verification is read-only and leaves the original unrelated geometry intact.
    assert_eq!(attached, original);
}
