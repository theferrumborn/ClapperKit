//! Retained skin source accounting includes capacities without counting owner headers twice.
use rve_animation::{Easing, Keyframe};
use rve_core::math3d::Mat4;
use rve_scene::{
    scene3d::{Axis3d, AxisTrack3d, QuaternionKeyframe3d, Transform3d, TransformAnimation3d},
    scene3d_eval::AnimatedSkinJoint3d,
    skin3d::{SkinBinding3d, SkinInfluence3d, skin_binding_heap_bytes, skin_binding_owned_bytes},
};

fn joint() -> AnimatedSkinJoint3d {
    AnimatedSkinJoint3d {
        parent: None,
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

#[test]
fn empty_binding_counts_only_its_inline_owner() {
    let binding = SkinBinding3d {
        joints: vec![],
        influences: vec![],
    };
    // Accounting is independent of admission: even an empty invalid source has retained storage.
    assert_eq!(skin_binding_heap_bytes(&binding, "skin").unwrap(), 0);
    assert_eq!(
        skin_binding_owned_bytes(&binding, "skin").unwrap(),
        size_of::<SkinBinding3d>() as u64
    );
}

#[test]
fn nested_animation_and_spare_capacity_are_counted_once() {
    let mut binding = SkinBinding3d {
        joints: Vec::with_capacity(4),
        influences: Vec::with_capacity(11),
    };
    let mut animated = joint();
    animated.animations.translation = Vec::with_capacity(3);
    let mut translation_keys = Vec::with_capacity(9);
    translation_keys.push(Keyframe {
        frame: 0,
        value: 0.0,
        easing: Easing::Linear,
    });
    animated.animations.translation.push(AxisTrack3d {
        axis: Axis3d::X,
        keyframes: translation_keys,
    });
    animated.animations.scale = Vec::with_capacity(2);
    let mut scale_keys = Vec::with_capacity(5);
    scale_keys.push(Keyframe {
        frame: 0,
        value: 1.0,
        easing: Easing::Linear,
    });
    animated.animations.scale.push(AxisTrack3d {
        axis: Axis3d::Y,
        keyframes: scale_keys,
    });
    animated.animations.rotation = Vec::with_capacity(7);
    animated.animations.rotation.push(QuaternionKeyframe3d {
        frame: 0,
        value_xyzw: [0.0, 0.0, 0.0, 1.0],
        easing: Easing::Linear,
    });
    binding.joints.push(animated);
    binding.influences.push(SkinInfluence3d {
        joints: [0; 4],
        weights: [1.0, 0.0, 0.0, 0.0],
    });

    // Independently sum each allocation's actual capacity; inline headers are in the owner/table sizes.
    let joint = &binding.joints[0];
    let expected = binding.joints.capacity() * size_of::<AnimatedSkinJoint3d>()
        + binding.influences.capacity() * size_of::<SkinInfluence3d>()
        + joint.animations.translation.capacity() * size_of::<AxisTrack3d>()
        + joint.animations.translation[0].keyframes.capacity() * size_of::<Keyframe>()
        + joint.animations.scale.capacity() * size_of::<AxisTrack3d>()
        + joint.animations.scale[0].keyframes.capacity() * size_of::<Keyframe>()
        + joint.animations.rotation.capacity() * size_of::<QuaternionKeyframe3d>();
    let heap = skin_binding_heap_bytes(&binding, "skin").unwrap();
    assert_eq!(heap, expected as u64);
    assert_eq!(
        skin_binding_owned_bytes(&binding, "skin").unwrap(),
        heap + size_of::<SkinBinding3d>() as u64
    );
}

#[test]
fn cleared_nested_vectors_keep_their_retained_capacity_charge() {
    let mut binding = SkinBinding3d {
        joints: vec![joint()],
        influences: vec![],
    };
    let mut keys = Vec::<Keyframe>::with_capacity(13);
    keys.push(Keyframe {
        frame: 0,
        value: 0.0,
        easing: Easing::Linear,
    });
    binding.joints[0].animations.translation.push(AxisTrack3d {
        axis: Axis3d::Z,
        keyframes: keys,
    });
    let before = skin_binding_heap_bytes(&binding, "skin").unwrap();
    // An empty key vector still owns its allocation until the containing track is dropped.
    binding.joints[0].animations.translation[0]
        .keyframes
        .clear();
    assert_eq!(skin_binding_heap_bytes(&binding, "skin").unwrap(), before);
    let key_capacity = binding.joints[0].animations.translation[0]
        .keyframes
        .capacity();
    binding.joints[0].animations.translation.clear();
    assert_eq!(
        skin_binding_heap_bytes(&binding, "skin").unwrap(),
        before - (key_capacity * size_of::<Keyframe>()) as u64
    );
}
