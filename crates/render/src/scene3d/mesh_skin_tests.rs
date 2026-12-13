use super::*;
use rve_core::math3d::Mat4;
use rve_core::skinning::SkinVertex;
use rve_scene::scene3d::Vertex3d;

const ROOM: u64 = 32 * 1024 * 1024;

fn indexed_source() -> MeshSource3d {
    MeshSource3d::Indexed {
        vertices: vec![
            Vertex3d {
                position: [1.0, 2.0, 3.0],
                normal: [0.0, 0.0, 1.0],
                color: [1.0, 0.1, 0.2, 1.0],
            },
            Vertex3d {
                position: [-2.0, 0.5, 1.0],
                normal: [0.0, 1.0, 0.0],
                color: [0.2, 0.8, 0.3, 0.75],
            },
            Vertex3d {
                position: [0.0, -1.0, 2.0],
                normal: [1.0, 0.0, 0.0],
                color: [0.3, 0.4, 0.9, 0.5],
            },
        ],
        triangles: vec![[2, 0, 1]],
    }
}

fn identity_influences(source: &MeshSource3d) -> Vec<SkinVertex> {
    let MeshSource3d::Indexed { vertices, .. } = source else {
        panic!("test helper expects an indexed mesh");
    };
    vertices
        .iter()
        .map(|vertex| SkinVertex {
            position: vertex.position,
            joints: [0; 4],
            weights: [1.0, 0.0, 0.0, 0.0],
        })
        .collect()
}

fn scale_then_translate(scale: [f64; 3], translation: [f64; 3]) -> Mat4 {
    let mut columns = Mat4::IDENTITY.to_columns();
    columns[0] = scale[0];
    columns[5] = scale[1];
    columns[10] = scale[2];
    columns[12..15].copy_from_slice(&translation);
    Mat4::from_columns(columns).unwrap()
}

fn assert_vec_near(actual: [f64; 3], expected: [f64; 3]) {
    for axis in 0..3 {
        assert!(
            (actual[axis] - expected[axis]).abs() <= 2.0e-12,
            "{actual:?} != {expected:?}"
        );
    }
}

#[test]
fn skinned_tangents_use_weighted_forward_matrix_and_reflection_sign() {
    let binding: rve_scene::skin3d::SkinBinding3d = serde_json::from_value(serde_json::json!({
        "joints": [{"parent": null,
            "transform": {"translation":[100,200,300],"rotation_xyzw":[0,0,0,1],"scale":[-2,3,1]},
            "animations":{"translation":[],"scale":[],"rotation":[]},
            "inverse_bind":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}],
        "influences":[{"joints":[0,65535,65535,65535],"weights":[1,0,0,0]}]
    }))
    .unwrap();
    let (tangents, peak) = deform_skinned_tangents_with_peak(
        &binding,
        &[[1.0, 1.0, 0.0, -1.0]],
        rve_core::FrameSample::integer(0),
        1,
        ROOM,
    )
    .unwrap();
    let length = 13.0_f64.sqrt();
    assert_vec_near(
        [tangents[0][0], tangents[0][1], tangents[0][2]],
        [-2.0 / length, 3.0 / length, 0.0],
    );
    assert_eq!(tangents[0][3], 1.0);
    assert!(peak >= std::mem::size_of::<[f64; 4]>() as u64);
    assert!(
        deform_skinned_tangents_with_peak(
            &binding,
            &[],
            rve_core::FrameSample::integer(0),
            1,
            ROOM
        )
        .is_err()
    );
    assert!(
        deform_skinned_tangents_with_peak(
            &binding,
            &[[1.0, 0.0, 0.0, 1.0]],
            rve_core::FrameSample::integer(0),
            1,
            0
        )
        .is_err()
    );
}

#[test]
fn identity_skinning_matches_regular_mesh_and_preserves_triangle_and_colors() {
    let source = indexed_source();
    let limits = SourceLimits3d::default();
    let regular = generate_mesh(&source, &limits, ROOM, "mesh").unwrap();
    let skinned = generate_skinned_mesh(
        &source,
        &identity_influences(&source),
        &[Mat4::IDENTITY],
        &limits,
        ROOM,
        "mesh",
    )
    .unwrap();

    assert_eq!(skinned.counts(), (3, 1));
    assert_eq!(skinned.triangles(), &[[2, 0, 1]]);
    assert_eq!(skinned.vertices(), regular.vertices());
    // Keep authored colors byte-for-byte in the renderer-facing vertices.
    assert_eq!(
        skinned
            .vertices()
            .iter()
            .map(|vertex| vertex.color)
            .collect::<Vec<_>>(),
        regular
            .vertices()
            .iter()
            .map(|vertex| vertex.color)
            .collect::<Vec<_>>()
    );
}

#[test]
fn weighted_skinning_transforms_position_and_normal_and_keeps_topology() {
    let mut source = indexed_source();
    let MeshSource3d::Indexed { vertices, .. } = &mut source else {
        unreachable!();
    };
    vertices[0].normal = [1.0, 1.0, 1.0];
    let mut influences = identity_influences(&source);
    influences[0].joints = [0, 1, 0, 0];
    influences[0].weights = [0.25, 0.75, 0.0, 0.0];
    let palette = [
        scale_then_translate([2.0, 3.0, 4.0], [0.0, 0.0, 0.0]),
        scale_then_translate([2.0, 3.0, 4.0], [4.0, -2.0, 6.0]),
    ];

    let result = generate_skinned_mesh(
        &source,
        &influences,
        &palette,
        &SourceLimits3d::default(),
        ROOM,
        "mesh",
    )
    .unwrap();

    // The shared linear part scales [1, 2, 3], while weighted translation is [3, -1.5, 4.5].
    assert_vec_near(result.vertices()[0].position, [5.0, 4.5, 16.5]);
    // Inverse-transpose scaling of [1, 1, 1] normalizes to [6, 4, 3] / sqrt(61).
    let normal_scale = 61.0_f64.sqrt();
    assert_vec_near(
        result.vertices()[0].normal,
        [6.0 / normal_scale, 4.0 / normal_scale, 3.0 / normal_scale],
    );
    assert_eq!(result.triangles(), &[[2, 0, 1]]);
    assert_eq!(result.vertices()[0].color, [1.0, 0.1, 0.2, 1.0]);
}

#[test]
fn rejects_influence_length_position_and_skinning_data_errors() {
    let source = indexed_source();
    let limits = SourceLimits3d::default();
    let valid = identity_influences(&source);

    assert!(
        generate_skinned_mesh(
            &source,
            &valid[..2],
            &[Mat4::IDENTITY],
            &limits,
            ROOM,
            "mesh",
        )
        .is_err()
    );

    let mut mismatched = valid.clone();
    mismatched[1].position[0] += 1.0;
    assert!(
        generate_skinned_mesh(
            &source,
            &mismatched,
            &[Mat4::IDENTITY],
            &limits,
            ROOM,
            "mesh",
        )
        .is_err()
    );

    let mut malformed = valid;
    malformed[0].weights = [0.0; 4];
    assert!(
        generate_skinned_mesh(
            &source,
            &malformed,
            &[Mat4::IDENTITY],
            &limits,
            ROOM,
            "mesh",
        )
        .is_err()
    );
}

#[test]
fn rejects_nonindexed_sources_tight_admission_and_insufficient_owned_budget() {
    let limits = SourceLimits3d::default();
    let nonindexed = MeshSource3d::Box {
        size: [1.0, 1.0, 1.0],
    };
    assert!(
        generate_skinned_mesh(&nonindexed, &[], &[Mat4::IDENTITY], &limits, ROOM, "mesh",).is_err()
    );

    let source = indexed_source();
    let influences = identity_influences(&source);
    assert!(
        generate_skinned_mesh(&source, &influences, &[Mat4::IDENTITY], &limits, 0, "mesh",)
            .is_err()
    );

    let mut tight_limits = limits;
    tight_limits.max_declared_vertices = 2;
    assert!(
        generate_skinned_mesh(
            &source,
            &influences,
            &[Mat4::IDENTITY],
            &tight_limits,
            ROOM,
            "mesh",
        )
        .is_err()
    );
}
