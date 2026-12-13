//! Peak receipts include temporary sampling and hierarchy allocations.
use rve_core::{
    FrameSample,
    math3d::Mat4,
    skinning::{SkinJoint, build_palette, build_palette_with_peak},
};
use rve_scene::{
    scene3d::{SourceLimits3d, Transform3d, TransformAnimation3d},
    scene3d_eval::{AnimatedSkinJoint3d, sample_skin_palette3d, sample_skin_palette3d_with_peak},
};

#[test]
fn palette_receipt_covers_output_and_hierarchy_scratch() {
    let joints = [SkinJoint {
        parent: None,
        local: Mat4::IDENTITY,
        inverse_bind: Mat4::IDENTITY,
    }];
    let (palette, peak) = build_palette_with_peak(&joints, 4096).unwrap();
    // The output matrix overlaps the hierarchy states and traversal index storage.
    assert!(
        peak >= palette.capacity() * std::mem::size_of::<Mat4>()
            + std::mem::size_of::<u8>()
            + std::mem::size_of::<usize>()
    );
    assert!(peak <= 4096);
    assert_eq!(palette, build_palette(&joints, 4096).unwrap());
    assert!(build_palette_with_peak(&joints, peak - 1).is_err());
}

#[test]
fn sampled_receipt_adds_joint_table_and_preserves_old_api_result() {
    let joints = [AnimatedSkinJoint3d {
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
    }];
    let limits = SourceLimits3d::default();
    let (palette, peak) =
        sample_skin_palette3d_with_peak(&joints, FrameSample::integer(0), 2, &limits, 4096, "skin")
            .unwrap();
    assert!(
        peak >= std::mem::size_of::<SkinJoint>()
            + palette.capacity() * std::mem::size_of::<Mat4>()
            + std::mem::size_of::<u8>()
            + std::mem::size_of::<usize>()
    );
    assert!(peak <= 4096);
    assert_eq!(
        palette,
        sample_skin_palette3d(&joints, FrameSample::integer(0), 2, &limits, 4096, "skin").unwrap()
    );
    assert!(
        sample_skin_palette3d_with_peak(
            &joints,
            FrameSample::integer(0),
            2,
            &limits,
            peak - 1,
            "skin"
        )
        .is_err()
    );
}
