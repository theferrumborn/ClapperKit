//! Public scene edit operations preserve ordering and only return validated copies.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{AuthoringInstance, AuthoringReceipt, Easing, Keyframe, Property, Scene, Track};

fn fixture() -> Scene {
    // Parse the repository's real scene through the schema-aware public parser.
    rve_scene::parse_scene_bytes(include_bytes!("../../../examples/rig-cue/scene.json")).unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn copied_layer(scene: &Scene, id: &str) -> rve_scene::Layer {
    let mut layer = scene.layers[0].clone();
    layer.id = id.to_owned();
    // The fixture's actor is attached to a rig bone; independent copies should not reuse it.
    layer.rig_attachment = None;
    layer
}

fn x_track(value: f64) -> Track {
    Track {
        property: Property::X,
        keyframes: vec![Keyframe {
            frame: 0,
            value,
            easing: Easing::Linear,
        }],
    }
}

#[test]
fn add_move_remove_layers_run_in_order_and_leave_source_unchanged() {
    let scene = fixture();
    let original = scene.clone();
    let edited = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::AddLayer {
                layer: Box::new(copied_layer(&scene, "middle")),
                index: None,
            },
            EditOperation::AddLayer {
                layer: Box::new(copied_layer(&scene, "last")),
                index: None,
            },
            // Moving the last layer to the front changes its position in the actual sequence.
            EditOperation::MoveLayer {
                id: "last".into(),
                index: 0,
            },
            EditOperation::RemoveLayer {
                id: "middle".into(),
            },
        ]),
    )
    .unwrap();

    assert_eq!(
        edited
            .layers
            .iter()
            .map(|layer| layer.id.as_str())
            .collect::<Vec<_>>(),
        ["last", "actor"]
    );
    assert_eq!(scene, original);
}

#[test]
fn tracks_can_be_added_replaced_and_removed_on_a_layer() {
    let scene = fixture();
    let original = scene.clone();
    let id = scene.layers[0].id.clone();
    let edited = apply_edit_operations(
        &scene,
        &request(vec![
            EditOperation::AddTrack {
                id: id.clone(),
                track: x_track(12.0),
            },
            EditOperation::ReplaceTrack {
                id: id.clone(),
                track: x_track(24.0),
            },
        ]),
    )
    .unwrap();

    assert_eq!(edited.layers[0].animations.len(), 1);
    assert_eq!(edited.layers[0].animations[0].keyframes[0].value, 24.0);
    assert!(scene.layers[0].animations.is_empty());
    assert_eq!(scene, original);

    let removed = apply_edit_operations(
        &edited,
        &request(vec![EditOperation::RemoveTrack {
            id,
            property: Property::X,
        }]),
    )
    .unwrap();
    assert!(removed.layers[0].animations.is_empty());
}

#[test]
fn duplicate_and_missing_track_operations_are_rejected() {
    let scene = fixture();
    let id = scene.layers[0].id.clone();
    let duplicate = request(vec![
        EditOperation::AddTrack {
            id: id.clone(),
            track: x_track(1.0),
        },
        EditOperation::AddTrack {
            id: id.clone(),
            track: x_track(2.0),
        },
    ]);
    assert!(apply_edit_operations(&scene, &duplicate).is_err());

    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![EditOperation::ReplaceTrack {
                id: id.clone(),
                track: x_track(3.0),
            }]),
        )
        .is_err()
    );
    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![EditOperation::RemoveTrack {
                id,
                property: Property::X,
            }]),
        )
        .is_err()
    );
}

#[test]
fn generic_edits_reject_scenes_with_whole_scene_authoring_ownership() {
    let mut scene = fixture();
    scene.schema_version = 21;
    scene.authoring = Some(AuthoringReceipt {
        recipe_id: "owned-recipe".into(),
        recipe_revision: 1,
        instance_id: "owned-instance".into(),
        compiler_version: "rve-recipe-1".into(),
        storage_hash: "0".repeat(64),
        compiler_source_hash: "1".repeat(64),
        compiler_generated_digest: "2".repeat(64),
        managed_scene_digest: "3".repeat(64),
        bindings: Vec::new(),
    });
    let original = scene.clone();

    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![EditOperation::RemoveLayer { id: "actor".into() }]),
        )
        .is_err()
    );
    assert_eq!(scene, original);
}

#[test]
fn generic_edits_reject_scenes_with_owned_authoring_instances() {
    let mut scene = fixture();
    scene.schema_version = 21;
    scene.authoring_instances.push(AuthoringInstance {
        version: 1,
        recipe_id: "owned-recipe".into(),
        recipe_revision: 1,
        instance_id: "owned-instance".into(),
        compiler_version: "rve-recipe-1".into(),
        storage_hash: "0".repeat(64),
        compiler_source_hash: "1".repeat(64),
        compiler_generated_digest: "2".repeat(64),
        subtree_digest: "3".repeat(64),
        owner_layer_id: "owner".into(),
        root_composition_id: "root".into(),
        composition_ids: vec!["root".into()],
        bindings: Vec::new(),
    });
    let original = scene.clone();

    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![EditOperation::SetLayerColor {
                id: "actor".into(),
                color: [0.0, 1.0, 0.0, 1.0],
            }]),
        )
        .is_err()
    );
    assert_eq!(scene, original);
}

#[test]
fn invalid_final_scene_is_rejected_without_changing_the_input() {
    let scene = fixture();
    let original = scene.clone();
    let mut invalid_transform = scene.layers[0].transform;
    invalid_transform.scale_x = f64::NAN;

    assert!(
        apply_edit_operations(
            &scene,
            &request(vec![
                EditOperation::SetLayerColor {
                    id: "actor".into(),
                    color: [0.0, 1.0, 0.0, 1.0],
                },
                EditOperation::SetLayerTransform {
                    id: "actor".into(),
                    transform: invalid_transform,
                },
            ]),
        )
        .is_err()
    );
    assert_eq!(scene, original);
}
