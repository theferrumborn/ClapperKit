//! Packing contracts for clipped fans, empty passes and exact admission.
use super::*;
use crate::scene3d::prepare::{PreparationBudget3d, PreparedScene3d, footprint_tests::fixture};
use rve_core::FrameSample;
use rve_scene::{scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};

#[test]
fn per_pass_packing_preserves_fans_untextured_sentinels_and_exact_budgets() {
    let (scene, bindings) = fixture("fixed4");
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "packing",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let packed = GpuFootprintPack3d::build(&prepared, u64::MAX, u64::MAX, u64::MAX).unwrap();
    assert_eq!(packed.source(), prepared.digest());
    for i in 0..4 {
        let (map, planes) = packed.pass(i).unwrap();
        assert_eq!(map, &[0, 0, NO_PLANE, NO_PLANE, 1, 1]);
        assert_eq!(planes.len(), 6);
        let expected = prepared.planes(i).unwrap();
        for (plane, rows) in expected.iter().zip(planes.chunks_exact(3)) {
            for (row, gpu) in plane.gpu_coefficients().unwrap().iter().zip(rows) {
                assert_eq!(*row, [gpu[0], gpu[1], gpu[2]]);
                assert_eq!(gpu[3], 0.0);
            }
        }
    }
    assert!(packed.pass(4).is_none());
    let exact = GpuFootprintPack3d::build(&prepared, 96, packed.bytes(), packed.work()).unwrap();
    assert_eq!(exact.bytes(), packed.bytes());
    assert!(matches!(
        GpuFootprintPack3d::build(&prepared, 95, packed.bytes(), packed.work()),
        Err(PackError3d::Budget)
    ));
    assert!(matches!(
        GpuFootprintPack3d::build(&prepared, 96, packed.bytes() - 1, packed.work()),
        Err(PackError3d::Budget)
    ));
    assert!(matches!(
        GpuFootprintPack3d::build(&prepared, 96, packed.bytes(), packed.work() - 1),
        Err(PackError3d::Budget)
    ));
}

#[test]
fn empty_geometry_uses_nonzero_bindable_arrays() {
    let (mut scene, bindings) = fixture("center");
    scene.objects.clear();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "empty packing",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let packed = GpuFootprintPack3d::build(&prepared, 48, u64::MAX, u64::MAX).unwrap();
    let (map, planes) = packed.pass(0).unwrap();
    assert_eq!(map, &[NO_PLANE]);
    assert_eq!(planes, &[[0.0; 4]; 3]);
    assert!(matches!(
        GpuFootprintPack3d::build(&prepared, 47, u64::MAX, u64::MAX),
        Err(PackError3d::Budget)
    ));
}
