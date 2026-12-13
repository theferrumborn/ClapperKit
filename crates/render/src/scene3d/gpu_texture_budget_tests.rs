//! GPU texture-work bounds for a subpixel triangle; no GPU device is required.

use super::*;
use crate::scene3d::raster::RasterTriangle3d;

fn vertex(clip: [f32; 4]) -> GpuVertex3d {
    GpuVertex3d {
        clip,
        view_position: [0.0, 0.0, -1.0, 0.0],
        view_normal: [0.0, 0.0, 1.0, 0.0],
        linear_vertex_rgba: [1.0; 4],
        shadow_clip: [0.0, 0.0, 0.5, 1.0],
    }
}

fn input<'a>(camera_passes: &'a [GpuPass3d<'a>]) -> GpuInput3d<'a> {
    GpuInput3d {
        lens_offsets: [[0.0; 2]; 4],
        post_process_dof: None,
        outline_strength: 0.0,
        atmosphere: None,
        environment: None,
        size: [4, 4],
        clear_linear_rgba: [0.0; 4],
        ambient_rgb: [0.0; 3],
        lights: &[],
        camera_passes,
        shadow: None,
    }
}

#[test]
fn texture_work_charges_gpu_bounds_even_without_cpu_pixel_centers() {
    // In a 4×4 viewport the vertices land inside screen [0.1, 0.2]².
    // No pixel center falls there, but conservative hardware bounds cover one pixel.
    let vertices = [
        vertex([-0.95, 0.95, 0.5, 1.0]),
        vertex([-0.90, 0.95, 0.5, 1.0]),
        vertex([-0.95, 0.90, 0.5, 1.0]),
    ];
    let raster = RasterTriangle3d::new(vertices.map(|v| v.raster_vertex()), [4, 4], false, false)
        .unwrap()
        .expect("nondegenerate triangle");
    assert_eq!(raster.candidate_samples(), 0);
    assert_eq!(triangle_candidate_count(&vertices, [4, 4]).unwrap(), 1);

    let draws = [GpuDraw3d {
        // This fixture contains one authored object. Zero is reserved for background.
        object_id: 1,
        first_vertex: 0,
        vertex_count: 3,
        material: GpuMaterial3d {
            pbr: None,
            emissive_rgb: [0.0; 3],
            normal_scale: 1.0,
            style: super::super::shading::DEFAULT_STYLE_3D,
            optics: super::super::shading::DEFAULT_OPTICS_3D,
            linear_base_rgba: [1.0; 4],
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 16.0,
            alpha: GpuAlpha3d::Opaque,
        },
        receives_shadow: false,
        winding_reversed: false,
        cull_back: false,
    }];
    let pass = GpuPass3d {
        vertices: &vertices,
        draws: &draws,
    };
    let one = [pass];
    let four = [pass; 4];
    // Include helper lanes even when no CPU pixel center hits this triangle.
    let estimate = texture_sampling_work(&input(&one), u64::MAX, |_, _| Ok(1)).unwrap();
    assert_eq!(estimate.host_scan, 3 * 16 + 4);
    let fragments = triangle_fragment_upper_bound(&vertices, [4, 4]).unwrap();
    if cfg!(feature = "gpu-canonical-raster") {
        assert_eq!(fragments, 1);
    } else {
        // The expanded rectangle is [0,3)²; it bounds both raster snap and helper lanes.
        assert_eq!(fragments, 9);
        let shifted = [
            vertex([-1.0, 1.0, 0.5, 1.0]),
            vertex([-0.45, 1.0, 0.5, 1.0]),
            vertex([-1.0, 0.45, 0.5, 1.0]),
        ];
        let shifted_raster =
            RasterTriangle3d::new(shifted.map(|v| v.raster_vertex()), [4, 4], false, false)
                .unwrap()
                .unwrap();
        // Each vertex moved at most one pixel, and the covered sample invokes
        // its complete 2x2 helper quad even though the original CPU count is zero.
        assert!(shifted_raster.sample(0, 0).is_some());
        assert!(fragments >= 4);
    }
    assert_eq!(estimate.fragment_sampling, fragments * 64);
    let single = estimate.total().unwrap();
    assert_eq!(single, 3 * 16 + 4 + fragments * 64);
    assert!(texture_sampling_work(&input(&one), single - 1, |_, _| Ok(1)).is_err());
    assert_eq!(
        texture_sampling_work(&input(&one), single, |_, _| Ok(1)).unwrap(),
        estimate
    );
    assert_eq!(
        texture_sampling_work(&input(&four), u64::MAX, |_, _| Ok(1))
            .unwrap()
            .total()
            .unwrap(),
        single * 4
    );
    // A draw with no binding never enters the texture pipeline. Multiple roles
    // still multiply sampling work even when they share the same PNG.
    let untextured = texture_sampling_work(&input(&one), u64::MAX, |_, _| Ok(0)).unwrap();
    assert_eq!(untextured.host_scan, estimate.host_scan);
    assert_eq!(untextured.fragment_sampling, 0);
    let three_roles = texture_sampling_work(&input(&one), u64::MAX, |_, _| Ok(3)).unwrap();
    assert_eq!(
        three_roles.fragment_sampling,
        estimate.fragment_sampling * 3
    );
    // Four texture samples plus TBN work exhaust the maximum valid draw cost.
    let four_with_tangent = texture_sampling_work(&input(&one), u64::MAX, |_, _| Ok(5)).unwrap();
    assert_eq!(
        four_with_tangent.fragment_sampling,
        5 * estimate.fragment_sampling
    );
    assert!(
        texture_sampling_work(
            &input(&one),
            four_with_tangent.total().unwrap() - 1,
            |_, _| Ok(5)
        )
        .is_err()
    );
    assert!(texture_sampling_work(&input(&one), u64::MAX, |_, _| Ok(6)).is_err());
    // The same triangles may be submitted by different material draws and passes.
    let paired_draws = [draws[0], draws[0]];
    let mixed_pass = GpuPass3d {
        vertices: &vertices,
        draws: &paired_draws,
    };
    let mixed = [mixed_pass; 2];
    let mixed_estimate = texture_sampling_work(&input(&mixed), u64::MAX, |pass, draw| {
        Ok(match (pass, draw) {
            (0, 0) => 0,
            (0, 1) => 1,
            (1, 0) => 2,
            (1, 1) => 3,
            _ => unreachable!(),
        })
    })
    .unwrap();
    assert_eq!(mixed_estimate.host_scan, 2 * (3 * 16 + 2 * 4));
    assert_eq!(mixed_estimate.fragment_sampling, 6 * fragments * 64);
    // Frame admission and encoding validate the geometry twice. Four mapping
    // walks cover both admissions, material packing, and lease creation.
    // Only the encoded viewport shades fragments or uploads a texture.
    let admission = TextureAdmission3d {
        sampling_work: estimate,
        mapping_work: 128 + 4,
        first_preflight_work: 11,
        resource_work: 11 + 7,
        resource_owned_bytes: 0,
        resource_metadata_bytes: 0,
    };
    let validation = texture_layout_validation_work(&input(&one)).unwrap();
    assert_eq!(validation, 4096 + (3 + 1) * 128);
    assert_eq!(
        texture_layout_validation_work(&input(&four)).unwrap(),
        4096 + 4 * (3 + 1) * 128
    );
    let frame = texture_frame_work(32 + 3 + 1, validation, admission).unwrap();
    assert_eq!(
        frame,
        (32 + 3 + 1)
            + 2 * validation
            + 2 * (3 * 16 + 4)
            + fragments * 64
            + 4 * (128 + 4)
            + 3 * 11
            + 7
    );
    assert_eq!(
        frame,
        if cfg!(feature = "gpu-canonical-raster") {
            9988
        } else {
            10500
        }
    );
    // A costly viewport pays its raster estimate once, so admission has room
    // for the actual repeated host scans without changing the work ceiling.
    let heavy_raster = 990_000_000;
    let heavy = texture_frame_work(heavy_raster, validation, admission).unwrap();
    assert_eq!(heavy - frame, heavy_raster - (32 + 3 + 1));
    assert!(heavy < MAX_MODEL_WORK);
    assert!(heavy_raster.checked_mul(2).unwrap() > MAX_MODEL_WORK);
    assert!(texture_frame_work(u64::MAX, validation, admission).is_err());
    assert!(texture_frame_work(0, u64::MAX, admission).is_err());

    // An HDR probe is validated in each layout, independently of its one upload.
    let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
    for _ in 0..4 {
        hdr.extend_from_slice(&[2, 2, 0, 8]);
        for channel in [128, 128, 128, 129] {
            hdr.extend_from_slice(&[136, channel]);
        }
    }
    let image = crate::scene3d::environment::LinearLatLong::from_rgbe(&hdr, 8192).unwrap();
    let probe = crate::scene3d::environment::EnvironmentProbe3d::world(
        image.diffuse_probe(),
        image
            .specular_radiance(crate::scene3d::environment::SpecularRadiance3d::BUILD_PEAK_BYTES)
            .unwrap(),
    );
    let mut lit = input(&one);
    lit.environment = Some(probe);
    assert_eq!(
        texture_layout_validation_work(&lit).unwrap(),
        validation + ENVIRONMENT_TEXELS as u64 * 8
    );
}
