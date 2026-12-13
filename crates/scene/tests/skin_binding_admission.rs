//! Skin bindings are bounded, deterministic source data with atomic admission.
use rve_animation::{Easing, Keyframe};
use rve_core::math3d::Mat4;
use rve_scene::{
    scene3d::{
        Axis3d, AxisTrack3d, SourceAdmission3d, SourceLimits3d, Transform3d, TransformAnimation3d,
    },
    scene3d_eval::AnimatedSkinJoint3d,
    skin3d::{SkinBinding3d, SkinInfluence3d, validate_skin_binding},
};

fn joint(parent: Option<usize>) -> AnimatedSkinJoint3d {
    AnimatedSkinJoint3d {
        parent,
        transform: Transform3d {
            translation: [0.0; 3],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        },
        animations: TransformAnimation3d {
            translation: vec![],
            scale: vec![],
            rotation: vec![],
        },
        inverse_bind: Mat4::IDENTITY.to_columns(),
    }
}

fn influence() -> SkinInfluence3d {
    SkinInfluence3d {
        joints: [0, 65_535, 65_535, 65_535],
        weights: [1.0, 0.0, 0.0, 0.0],
    }
}

fn binding(joints: Vec<AnimatedSkinJoint3d>) -> SkinBinding3d {
    SkinBinding3d {
        joints,
        influences: vec![influence(); 3],
    }
}

fn validate(
    value: &SkinBinding3d,
    admitted: &mut SourceAdmission3d,
    limits: &SourceLimits3d,
) -> bool {
    validate_skin_binding(value, 3, 8, limits, admitted, "mesh.skin").is_ok()
}

#[test]
fn valid_unsorted_hierarchy_and_zero_weight_indices_are_admitted_and_roundtrip() {
    // Child index 0 names its parent at index 1; zero-weight out-of-range slots are ignored.
    let value = binding(vec![joint(Some(1)), joint(None)]);
    let encoded = serde_json::to_value(&value).unwrap();
    let decoded: SkinBinding3d = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded, value);
    let mut admitted = SourceAdmission3d::default();
    assert!(validate(
        &decoded,
        &mut admitted,
        &SourceLimits3d::default()
    ));
    assert_eq!(admitted.animation_keys, 0);
}

#[test]
fn malformed_hierarchy_influences_and_matrix_are_rejected_atomically() {
    let mut cyclic = binding(vec![joint(Some(1)), joint(Some(0))]);
    let bad_parent = binding(vec![joint(Some(9))]);
    let mut bad_index = binding(vec![joint(None)]);
    bad_index.influences[0].joints[0] = 1;
    let mut no_weights = binding(vec![joint(None)]);
    no_weights.influences[0].weights = [0.0; 4];
    let mut negative = binding(vec![joint(None)]);
    negative.influences[0].weights = [-0.1, 1.0, 0.0, 0.0];
    let mut nonfinite_weight = binding(vec![joint(None)]);
    nonfinite_weight.influences[0].weights[0] = f64::NAN;
    let mut lost_tiny_weight = binding(vec![joint(None)]);
    lost_tiny_weight.influences[0].weights = [1e-300, 1e300, 0.0, 0.0];
    let mut nonaffine = binding(vec![joint(None)]);
    nonaffine.joints[0].inverse_bind[3] = 0.25;
    let mut nonfinite_matrix = binding(vec![joint(None)]);
    nonfinite_matrix.joints[0].inverse_bind[12] = f64::INFINITY;

    for candidate in [
        &mut cyclic,
        &mut bad_index,
        &mut no_weights,
        &mut negative,
        &mut nonfinite_weight,
        &mut lost_tiny_weight,
        &mut nonaffine,
        &mut nonfinite_matrix,
    ] {
        let mut admitted = SourceAdmission3d {
            animation_keys: 7,
            ..SourceAdmission3d::default()
        };
        let original = admitted;
        assert!(!validate(
            candidate,
            &mut admitted,
            &SourceLimits3d::default()
        ));
        assert_eq!(admitted, original);
    }
    let mut admitted = SourceAdmission3d::default();
    assert!(!validate(
        &bad_parent,
        &mut admitted,
        &SourceLimits3d::default()
    ));
}

#[test]
fn influence_count_and_aggregate_key_budget_are_enforced_without_partial_admission() {
    let mut mismatch = binding(vec![joint(None)]);
    mismatch.influences.pop();
    let mut admitted = SourceAdmission3d::default();
    assert!(!validate(
        &mismatch,
        &mut admitted,
        &SourceLimits3d::default()
    ));

    let mut animated = joint(None);
    animated.animations.translation.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: vec![
            Keyframe {
                frame: 0,
                value: 0.0,
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 1,
                value: 1.0,
                easing: Easing::Linear,
            },
        ],
    });
    let value = binding(vec![animated.clone(), animated]);
    let limits = SourceLimits3d {
        max_animation_keys: 3,
        ..Default::default()
    };
    let mut admitted = SourceAdmission3d {
        animation_keys: 1,
        ..SourceAdmission3d::default()
    };
    let original = admitted;
    assert!(!validate(&value, &mut admitted, &limits));
    assert_eq!(admitted, original);
}

#[test]
fn unknown_binding_and_influence_fields_are_rejected() {
    let value = serde_json::to_value(binding(vec![joint(None)])).unwrap();
    let mut unknown_binding = value.clone();
    unknown_binding["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<SkinBinding3d>(unknown_binding).is_err());
    let mut unknown_influence = value;
    unknown_influence["influences"][0]["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<SkinBinding3d>(unknown_influence).is_err());
    // Root parent is explicit null; accidentally omitting it is malformed source.
    let mut missing_parent = serde_json::to_value(binding(vec![joint(None)])).unwrap();
    missing_parent["joints"][0]
        .as_object_mut()
        .unwrap()
        .remove("parent");
    assert!(serde_json::from_value::<SkinBinding3d>(missing_parent).is_err());
    let schema = serde_json::to_value(schemars::schema_for!(AnimatedSkinJoint3d)).unwrap();
    assert!(
        schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "parent")
    );
    assert!(
        schema["properties"]["parent"]["type"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind == "null")
    );
}
