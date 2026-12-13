//! Typed edits for Scene22 native skin joints.

use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{Content, Scene, scene3d::MeshSource3d, scene3d_eval::AnimatedSkinJoint3d};
use std::sync::Arc;

fn fixture() -> Scene {
    // Exercise the checked-in articulated Scene22 scene through the public parser.
    rve_scene::parse_scene_bytes(include_bytes!(
        "../../../examples/kinetic-bloom/scene22-fixture.json"
    ))
    .unwrap()
}

fn request(operations: Vec<EditOperation>) -> EditRequest {
    EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    }
}

fn native(scene: &Scene) -> &Arc<rve_scene::scene3d::Scene3d> {
    let Content::Scene3d { scene } = &scene
        .layers
        .iter()
        .find(|layer| layer.id == "sculpture")
        .expect("Scene22 fixture contains the sculpture layer")
        .content
    else {
        panic!("sculpture layer is not native 3D content")
    };
    scene
}

fn bloom_joint(scene: &Scene, joint_index: usize) -> &AnimatedSkinJoint3d {
    let mesh = native(scene)
        .meshes
        .iter()
        .find(|mesh| mesh.id == "bloom")
        .expect("fixture contains bloom mesh");
    let MeshSource3d::SkinnedIndexed { skin, .. } = &mesh.source else {
        panic!("bloom mesh is not skinned")
    };
    &skin.joints[joint_index]
}

fn replace_joint(joint: AnimatedSkinJoint3d) -> EditOperation {
    EditOperation::ReplaceNativeSkinJoint {
        id: "sculpture".into(),
        mesh_id: "bloom".into(),
        joint_index: 1,
        joint: Box::new(joint),
    }
}

#[test]
fn replacing_a_skin_joint_preserves_schema_and_uses_copy_on_write() {
    let scene = fixture();
    let snapshot = scene.clone();
    let original_native = native(&scene).clone();
    let mut joint = bloom_joint(&scene, 1).clone();
    joint.transform.translation[0] += 0.125;
    let expected = joint.clone();

    let edited = apply_edit_operations(&scene, &request(vec![replace_joint(joint)])).unwrap();

    assert_eq!(edited.schema_version, 22);
    assert_eq!(bloom_joint(&edited, 1), &expected);
    assert_ne!(bloom_joint(&edited, 1), bloom_joint(&scene, 1));
    assert!(Arc::ptr_eq(native(&scene), native(&snapshot)));
    assert!(!Arc::ptr_eq(native(&scene), native(&edited)));
    assert_eq!(native(&scene).as_ref(), original_native.as_ref());
    assert_eq!(scene, snapshot);
}

#[test]
fn invalid_skin_joint_edits_roll_back_the_candidate() {
    let scene = fixture();
    let snapshot = scene.clone();
    let valid_joint = bloom_joint(&scene, 1).clone();

    // Each request first makes a valid candidate change, then fails and publishes nothing.
    let mut invalid_parent = valid_joint.clone();
    invalid_parent.parent = Some(999);
    let invalid_operations = [
        EditOperation::ReplaceNativeSkinJoint {
            id: "sculpture".into(),
            mesh_id: "missing-mesh".into(),
            joint_index: 1,
            joint: Box::new(valid_joint.clone()),
        },
        EditOperation::ReplaceNativeSkinJoint {
            id: "sculpture".into(),
            mesh_id: "bloom".into(),
            joint_index: 999,
            joint: Box::new(valid_joint.clone()),
        },
        EditOperation::ReplaceNativeSkinJoint {
            id: "sculpture".into(),
            mesh_id: "seed".into(),
            joint_index: 0,
            joint: Box::new(valid_joint.clone()),
        },
        replace_joint(invalid_parent),
    ];

    for invalid in invalid_operations {
        let mut first_change = valid_joint.clone();
        first_change.transform.translation[0] += 0.25;
        assert!(
            apply_edit_operations(&scene, &request(vec![replace_joint(first_change), invalid]),)
                .is_err()
        );
        assert_eq!(bloom_joint(&scene, 1), bloom_joint(&snapshot, 1));
        assert!(Arc::ptr_eq(native(&scene), native(&snapshot)));
    }
}
