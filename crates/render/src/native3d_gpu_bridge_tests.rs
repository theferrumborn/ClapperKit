//! Test-only bridge from actual 3D GPU output into the existing 2D float painter and mask passes.
use super::brush_gpu_tests::{read_float_target, test_float_targets};
use super::*;
use crate::scene3d::gpu::{
    GpuAlpha3d, GpuDraw3d, GpuHeadroom3d, GpuInput3d, GpuMaterial3d, GpuNative3d, GpuPass3d,
    GpuVertex3d,
};

fn bridge_vertex(x: f32, y: f32) -> GpuVertex3d {
    GpuVertex3d {
        clip: [x, y, 0.5, 1.0],
        view_position: [0.0, 0.0, -1.0, 0.0],
        view_normal: [0.0, 0.0, 1.0, 0.0],
        linear_vertex_rgba: [1.0; 4],
        shadow_clip: [0.0, 0.0, 0.0, 1.0],
    }
}

fn bridge_parameters(inverse: [f32; 4], translation: [f32; 2]) -> Parameters {
    let mut params = Parameters::new(8, 8);
    params.color(0, [1.0; 4]);
    params.u32(24, 4);
    params.u32(28, 4);
    params.color(32, inverse);
    params.f32(48, translation[0]);
    params.f32(52, translation[1]);
    params.f32(56, 4.0);
    params.f32(60, 4.0);
    params.u32(92, 1);
    params
}

fn bridge_assert(actual: [f32; 4], expected: [f32; 4]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!(
            (actual - expected).abs() <= 0.000_002,
            "{actual} != {expected}"
        );
    }
}

#[test]
fn native_gpu_pbr_emits_without_light_and_preserves_alpha() {
    let mut gpu = GpuRenderer::new().unwrap();
    test_float_targets(&mut gpu, [8, 8]);
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(gpu.device.adapter_info().name, adapter.get_info().name);
    let native = GpuNative3d::new(&gpu.device, &adapter).unwrap();
    let vertices = [
        bridge_vertex(-1.0, -1.0),
        bridge_vertex(1.0, -1.0),
        bridge_vertex(-1.0, 1.0),
        bridge_vertex(1.0, -1.0),
        bridge_vertex(1.0, 1.0),
        bridge_vertex(-1.0, 1.0),
    ];
    let draws = [GpuDraw3d {
        object_id: 1,
        first_vertex: 0,
        vertex_count: 6,
        material: GpuMaterial3d {
            normal_scale: 1.0,
            pbr: Some([1.0, 0.5]),
            emissive_rgb: [0.5, 0.25, 0.75],
            style: crate::scene3d::shading::DEFAULT_STYLE_3D,
            optics: crate::scene3d::shading::DEFAULT_OPTICS_3D,
            linear_base_rgba: [0.0, 0.0, 0.0, 0.5],
            alpha: GpuAlpha3d::Blend,
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
        },
        receives_shadow: false,
        winding_reversed: false,
        cull_back: true,
    }];
    let passes = [GpuPass3d {
        vertices: &vertices,
        draws: &draws,
    }];
    let encoded = native
        .encode(
            &gpu.device,
            &GpuInput3d {
                lens_offsets: [[0.0; 2]; 4],
                post_process_dof: None,
                outline_strength: 0.0,
                atmosphere: None,
                environment: None,
                size: [4, 4],
                clear_linear_rgba: [0.0; 4],
                ambient_rgb: [0.0; 3],
                lights: &[],
                camera_passes: &passes,
                shadow: None,
            },
            GpuHeadroom3d {
                owned_bytes: 64 * 1024 * 1024,
                metadata_bytes: 1024 * 1024,
            },
        )
        .unwrap();
    gpu.queue.submit([encoded.commands]);
    gpu.dispatch_with_asset(
        "paint",
        &bridge_parameters([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
        encoded.viewport.output(),
    )
    .unwrap();
    let pixels = read_float_target(&gpu, false);
    // A black, unlit PBR material retains its emission and blend premultiplication.
    bridge_assert(pixels[0], [0.25, 0.125, 0.375, 0.5]);
}

#[test]
fn native_3d_gpu_buffer_is_sampled_by_ordinary_2d_paint_and_mask() {
    let mut gpu = GpuRenderer::new().unwrap();
    test_float_targets(&mut gpu, [8, 8]);

    // The current renderer does not retain Adapter. Match the device's adapter identity before using
    // a separately requested adapter solely for format queries; every resource below uses gpu.device.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .unwrap();
    let actual = gpu.device.adapter_info();
    let queried = adapter.get_info();
    assert_eq!(actual.name, queried.name);
    assert_eq!(actual.backend, queried.backend);
    assert_eq!(actual.vendor, queried.vendor);
    assert_eq!(actual.device, queried.device);
    let native = GpuNative3d::new(&gpu.device, &adapter).unwrap();
    let vertices = [
        bridge_vertex(-1.0, -1.0),
        bridge_vertex(1.0, -1.0),
        bridge_vertex(-1.0, 1.0),
        bridge_vertex(1.0, -1.0),
        bridge_vertex(1.0, 1.0),
        bridge_vertex(-1.0, 1.0),
    ];
    let draws = [GpuDraw3d {
        // This fixture contains one authored object. Zero is reserved for background.
        object_id: 1,
        first_vertex: 0,
        vertex_count: 6,
        material: GpuMaterial3d {
            normal_scale: 1.0,
            pbr: None,
            emissive_rgb: [0.0; 3],
            style: crate::scene3d::shading::DEFAULT_STYLE_3D,
            optics: crate::scene3d::shading::DEFAULT_OPTICS_3D,
            linear_base_rgba: [0.5, 0.25, 1.0, 1.0],
            alpha: GpuAlpha3d::Opaque,
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
        },
        receives_shadow: false,
        winding_reversed: false,
        cull_back: true,
    }];
    let passes = [GpuPass3d {
        vertices: &vertices,
        draws: &draws,
    }];
    let encoded = native
        .encode(
            &gpu.device,
            &GpuInput3d {
                lens_offsets: [[0.0; 2]; 4],
                post_process_dof: None,
                outline_strength: 0.0,
                atmosphere: None,
                environment: None,
                size: [4, 4],
                clear_linear_rgba: [0.0; 4],
                ambient_rgb: [1.0; 3],
                lights: &[],
                camera_passes: &passes,
                shadow: None,
            },
            GpuHeadroom3d {
                owned_bytes: 64 * 1024 * 1024,
                metadata_bytes: 1024 * 1024,
            },
        )
        .unwrap();
    // Ordered submission makes the GPU-produced float buffer available to later 2D compute passes.
    // There is no CPU readback or color/depth image upload between the two renderer stages.
    gpu.queue.submit([encoded.commands]);
    let viewport = encoded.viewport;

    let identity = bridge_parameters([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]);
    gpu.dispatch_with_asset("paint", &identity, viewport.output())
        .unwrap();
    // Only these final float-target inspections read pixels back, as explicit test diagnostics.
    let pixels = read_float_target(&gpu, false);
    for y in 0..8 {
        for x in 0..8 {
            bridge_assert(
                pixels[y * 8 + x],
                if x < 4 && y < 4 {
                    [0.5, 0.25, 1.0, 1.0]
                } else {
                    [0.0; 4]
                },
            );
        }
    }

    // A 2x horizontal scale and +2 vertical placement use the ordinary inverse raster mapping.
    let mut placed = bridge_parameters([0.5, 0.0, 0.0, 1.0], [0.0, -2.0]);
    placed.color(0, [0.5, 1.0, 0.25, 1.0]);
    placed
        .gradient_scaled(
            &rve_scene::Gradient::Linear {
                start: [0.0, 0.0],
                end: [4.0, 0.0],
                stops: vec![
                    rve_scene::GradientStop {
                        offset: 0.0,
                        color: [0.0, 0.0, 0.0, 1.0],
                    },
                    rve_scene::GradientStop {
                        offset: 1.0,
                        color: [1.0; 4],
                    },
                ],
            },
            1.0,
            [0.0, 0.0], // This bridge fixture paints in viewport-local coordinates.
        )
        .unwrap();
    gpu.dispatch_with_asset("paint", &placed, viewport.output())
        .unwrap();
    let pixels = read_float_target(&gpu, false);
    for y in 0..8 {
        for x in 0..8 {
            let g = (x as f32 + 0.5) / 8.0;
            bridge_assert(
                pixels[y * 8 + x],
                if (2..6).contains(&y) {
                    [0.25 * g, 0.25 * g, 0.25 * g, 1.0]
                } else {
                    [0.0; 4]
                },
            );
        }
    }

    // The same native buffer can be independently placed as a mask source without touching its depth.
    let mask = bridge_parameters([1.0, 0.0, 0.0, 1.0], [-2.0, 0.0]);
    gpu.dispatch_with_asset("paint_mask", &mask, viewport.output())
        .unwrap();
    let pixels = read_float_target(&gpu, true);
    for y in 0..8 {
        for x in 0..8 {
            bridge_assert(
                pixels[y * 8 + x],
                if (2..6).contains(&x) && y < 4 {
                    [0.5, 0.25, 1.0, 1.0]
                } else {
                    [0.0; 4]
                },
            );
        }
    }
    let mut apply = Parameters::new(8, 8);
    apply.f32(96, 0.5);
    gpu.dispatch("apply_mask", &apply).unwrap();
    let pixels = read_float_target(&gpu, false);
    for y in 0..8 {
        for x in 0..8 {
            let g = (x as f32 + 0.5) / 8.0;
            bridge_assert(
                pixels[y * 8 + x],
                if (2..6).contains(&x) && (2..4).contains(&y) {
                    [0.125 * g, 0.125 * g, 0.125 * g, 0.5]
                } else {
                    [0.0; 4]
                },
            );
        }
    }
}

#[test]
fn native_3d_edge_precision_sweep_compares_real_metal_with_math_reference() {
    use crate::scene3d::raster::{RasterTriangle3d, RasterVertex3d};
    let mut gpu = GpuRenderer::new().unwrap();
    test_float_targets(&mut gpu, [8, 8]);
    // Query the same Metal adapter identity used for the real native triangle pipeline.
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(gpu.device.adapter_info().name, adapter.get_info().name);
    let native = GpuNative3d::new(&gpu.device, &adapter).unwrap();
    let draw = [GpuDraw3d {
        // This fixture contains one authored object. Zero is reserved for background.
        object_id: 1,
        first_vertex: 0,
        vertex_count: 3,
        material: GpuMaterial3d {
            normal_scale: 1.0,
            pbr: None,
            emissive_rgb: [0.0; 3],
            style: crate::scene3d::shading::DEFAULT_STYLE_3D,
            optics: crate::scene3d::shading::DEFAULT_OPTICS_3D,
            linear_base_rgba: [1.0; 4],
            alpha: GpuAlpha3d::Opaque,
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 1.0,
        },
        receives_shadow: false,
        winding_reversed: false,
        cull_back: false,
    }];
    let mut disagreements = Vec::new();
    let mut seen = [false; 2];
    // Sweep a vertical edge across one center using exact binary offsets in clip space.
    for step in [-512_i32].into_iter().chain(-64..=64).chain([512]) {
        let edge = -0.25 + step as f32 / 8192.0;
        let vertices = [
            bridge_vertex(edge, -1.0),
            bridge_vertex(1.0, -1.0),
            bridge_vertex(edge, 1.0),
        ];
        let cpu = RasterTriangle3d::new(
            vertices.map(|v| RasterVertex3d::<0> {
                clip: v.clip,
                attributes: [],
            }),
            [4, 4],
            false,
            false,
        )
        .unwrap()
        .unwrap()
        .sample(1, 1)
        .is_some();
        let passes = [GpuPass3d {
            vertices: &vertices,
            draws: &draw,
        }];
        let encoded = native
            .encode(
                &gpu.device,
                &GpuInput3d {
                    lens_offsets: [[0.0; 2]; 4],
                    post_process_dof: None,
                    outline_strength: 0.0,
                    atmosphere: None,
                    environment: None,
                    size: [4, 4],
                    clear_linear_rgba: [0.0; 4],
                    ambient_rgb: [1.0; 3],
                    lights: &[],
                    camera_passes: &passes,
                    shadow: None,
                },
                GpuHeadroom3d {
                    owned_bytes: 64 * 1024 * 1024,
                    metadata_bytes: 1024 * 1024,
                },
            )
            .unwrap();
        gpu.queue.submit([encoded.commands]);
        gpu.dispatch_with_asset(
            "paint",
            &bridge_parameters([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
            encoded.viewport.output(),
        )
        .unwrap();
        let rgba = read_float_target(&gpu, false)[9];
        let metal = rgba[3] > 0.5;
        seen[usize::from(metal)] = true;
        if cpu != metal {
            disagreements.push((step, cpu, metal));
        }
        // Well-separated samples must agree; near-edge rounding is measured rather than prescribed.
        if step.abs() >= 512 {
            assert_eq!(cpu, metal, "step {step}, pixel {rgba:?}");
        }
    }
    assert_eq!(seen, [true, true]);
    eprintln!(
        "native3d edge sweep adapter={:?} step_unit_clip=1/8192 disagreements={disagreements:?}",
        adapter.get_info()
    );
}
