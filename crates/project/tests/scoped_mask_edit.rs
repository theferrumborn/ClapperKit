//! Whole-mask edits use the same owner and transaction boundaries as scoped layers.
use rve_project::scene_edit::{apply_edit_operations, parse_edit_request};
use serde_json::json;

fn fixture() -> rve_scene::Scene {
    let value = json!({"schema_version":5,"name":"mask","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],"layers":[
            {"id":"item","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]},
            {"id":"a","content":{"type":"composition","composition":"shared"},"color":[1,1,1,1]},
            {"id":"b","content":{"type":"composition","composition":"shared"},"color":[1,1,1,1]}],
        "compositions":[{"id":"shared","width":32,"height":32,"duration_frames":10,
            "background":[0,0,0,0],"layers":[{"id":"item","content":{"type":"rect","width":8,"height":8},"color":[1,0,0,1]}]}]});
    rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn mask_set_replace_remove_and_failures_are_owner_scoped() {
    let scene = fixture();
    let original = scene.clone();
    let set = br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","composition":"shared","id":"item","mask":{"content":{"type":"circle","radius":3}}}]}"#;
    let edited = apply_edit_operations(&scene, &parse_edit_request(set).unwrap()).unwrap();
    assert_eq!(scene, original);
    assert!(edited.layers[0].mask.is_none());
    // Each instance evaluates the same mask from its shared definition.
    for layer in &edited.evaluate_tree(0).unwrap().layers[1..] {
        assert!(layer.child.as_ref().unwrap().layers[0].layer.mask.is_some());
    }
    let replace = br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","composition":"shared","id":"item","mask":{"content":{"type":"rect","width":2,"height":2},"invert":true}}]}"#;
    let replaced = apply_edit_operations(&edited, &parse_edit_request(replace).unwrap()).unwrap();
    assert!(
        replaced.compositions[0].layers[0]
            .mask
            .as_ref()
            .unwrap()
            .invert
    );
    let remove = br#"{"version":1,"operations":[{"type":"remove_scoped_layer_mask","composition":"shared","id":"item"}]}"#;
    assert_eq!(
        apply_edit_operations(&replaced, &parse_edit_request(remove).unwrap()).unwrap(),
        original
    );
    assert!(apply_edit_operations(&scene, &parse_edit_request(remove).unwrap()).is_err());
    let root = br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","id":"item","mask":{"content":{"type":"circle","radius":3}}}]}"#;
    let root_edit = apply_edit_operations(&scene, &parse_edit_request(root).unwrap()).unwrap();
    assert!(root_edit.layers[0].mask.is_some());
    assert!(root_edit.compositions[0].layers[0].mask.is_none());
    for invalid in [
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","id":"item"}]}"#.as_slice(),
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","id":"item","mask":null}]}"#,
        br#"{"version":1,"operations":[{"type":"remove_scoped_layer_mask","id":"item","extra":1}]}"#,
    ] {
        assert!(parse_edit_request(invalid).is_err());
    }
    // Missing referenced assets and later failing operations reject the whole edit.
    for invalid in [
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","composition":"shared","id":"item","mask":{"content":{"type":"image","asset":"missing","width":4,"height":4}}}]}"#.as_slice(),
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","id":"item","mask":{"content":{"type":"circle","radius":3}}},{"type":"remove_scoped_layer_mask","id":"missing"}]}"#,
        br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","composition":"missing","id":"item","mask":{"content":{"type":"circle","radius":3}}}]}"#,
    ] {
        assert!(apply_edit_operations(&scene, &parse_edit_request(invalid).unwrap()).is_err());
        assert_eq!(scene, original);
    }
}

#[test]
fn mask_edit_respects_frozen_scene_version() {
    let value = json!({"schema_version":1,"name":"legacy","width":32,"height":32,
        "fps":{"numerator":30,"denominator":1},"duration_frames":10,
        "background":[0,0,0,1],"fonts":[],"layers":[
            {"id":"item","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]}]});
    let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
    let set = br#"{"version":1,"operations":[{"type":"set_scoped_layer_mask","id":"item","mask":{"content":{"type":"circle","radius":3}}}]}"#;
    assert!(apply_edit_operations(&scene, &parse_edit_request(set).unwrap()).is_err());
}

#[test]
fn managed_scene_rejects_generic_mask_edit() {
    use rve_project::style::{
        RecipeBuild, RecipeDefinition, RecipeRequest, RecipeSourceEnvelope, compile_managed_scene,
    };
    let definition: RecipeDefinition =
        serde_json::from_slice(include_bytes!("../../../presets/recipes/held-ink-v1.json"))
            .unwrap();
    let request: RecipeRequest = serde_json::from_slice(include_bytes!(
        "../../../examples/held-ink-recipes/harbor.request.json"
    ))
    .unwrap();
    let source = RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request,
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    });
    let hash = blake3::hash(&serde_json::to_vec(&source).unwrap())
        .to_hex()
        .to_string();
    let scene = compile_managed_scene(&source, &hash).unwrap();
    let request = serde_json::to_vec(&json!({"version":1,"operations":[{"type":"set_scoped_layer_mask","id":scene.layers[0].id,"mask":{"content":{"type":"circle","radius":3}}}]})).unwrap();
    assert!(apply_edit_operations(&scene, &parse_edit_request(&request).unwrap()).is_err());
}
