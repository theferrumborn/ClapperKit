//! Hardware gate tests: clean status releases output; errors never do.
use super::*;
use crate::scene3d::{
    gpu::{GpuHeadroom3d, GpuNative3d, GpuViewport3d},
    gpu_footprint_pack::GpuFootprintPack3d,
    gpu_footprint_upload::{FootprintHeadroom3d, GpuFootprintUpload3d},
    prepare::{PreparationBudget3d, PreparedScene3d, footprint_tests::fixture},
};
use rve_core::FrameSample;
use rve_scene::{scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};

#[test]
fn gpu_status_gate_accepts_clean_and_rejects_error_without_exposing_output() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(descriptor);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter for footprint frame gate");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter is not GPU evidence");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: GPU device unavailable");
        return;
    };
    let (scene, bindings) = fixture("center");
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "gate",
    )
    .unwrap();
    let prepared = PreparedScene3d::prepare_with_texture_footprints(
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let pack = GpuFootprintPack3d::build(
        &prepared,
        device.limits().max_storage_buffer_binding_size,
        u64::MAX,
        u64::MAX,
    )
    .unwrap();
    let headroom = GateHeadroom3d {
        resource_bytes: 4100,
        metadata_bytes: 4096,
        work: 128,
    };
    assert_eq!(
        PendingFootprintFrame3d::<GpuViewport3d>::preflight(&device, headroom)
            .unwrap()
            .work,
        128
    );
    assert_eq!(
        PendingFootprintFrame3d::<GpuViewport3d>::preflight(
            &device,
            GateHeadroom3d {
                resource_bytes: 4099,
                ..headroom
            }
        ),
        Err(GateError3d::Budget)
    );
    assert_eq!(
        PendingFootprintFrame3d::<GpuViewport3d>::preflight(
            &device,
            GateHeadroom3d {
                metadata_bytes: 4095,
                ..headroom
            }
        ),
        Err(GateError3d::Budget)
    );
    assert_eq!(
        PendingFootprintFrame3d::<GpuViewport3d>::preflight(
            &device,
            GateHeadroom3d {
                work: 127,
                ..headroom
            }
        ),
        Err(GateError3d::Budget)
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gate-test-status"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var<storage, read_write> status: atomic<u32>;
@compute @workgroup_size(1) fn clean() { atomicOr(&status, 0u); }
@compute @workgroup_size(1) fn corrupt() { atomicOr(&status, 2u); }
"#
            .into(),
        ),
    });
    // Use the real native viewport owner so its attachments remain live through validation.
    let plain = PreparedScene3d::prepare(&state, PreparationBudget3d::default()).unwrap();
    let native = GpuNative3d::new(&device, &adapter).unwrap();
    for (entry, bad) in [("clean", false), ("corrupt", true)] {
        let upload = GpuFootprintUpload3d::create(
            &device,
            &pack,
            FootprintHeadroom3d {
                resource_bytes: 1 << 30,
                metadata_bytes: 1 << 27,
                work: 1_000_000_000,
            },
        )
        .unwrap();
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: upload.error_status().as_entire_binding(),
            }],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        // Submit the injected status first; the native draw and status copy follow in queue order.
        queue.submit([encoder.finish()]);
        let encoded = native
            .encode_prepared(
                &device,
                &plain,
                GpuHeadroom3d {
                    owned_bytes: 1 << 30,
                    metadata_bytes: 1 << 27,
                },
            )
            .unwrap();
        let pending = PendingFootprintFrame3d::new(
            &device,
            upload,
            encoded.viewport,
            encoded.commands,
            headroom,
        )
        .unwrap();
        let mut submitted = pending.submit(&device, &queue);
        // Ownership cannot be promoted before status verification, regardless of GPU speed.
        submitted = match submitted.into_verified() {
            Err(pending) => pending,
            Ok(_) => panic!("unchecked output escaped"),
        };
        let mut result = Ok(false);
        for _ in 0..4 {
            result = submitted.poll(&device, Duration::from_secs(30));
            if result != Ok(false) {
                break;
            }
        }
        if bad {
            assert_eq!(result, Err(GateError3d::Status));
            assert!(submitted.into_verified().is_err());
        } else {
            assert_eq!(result, Ok(true));
            let verified = match submitted.into_verified() {
                Ok(v) => v,
                Err(_) => panic!("verified output unavailable"),
            };
            assert_eq!(verified.frame().size(), [64, 64]);
            assert_eq!(verified.receipt().resource_bytes, 4100);
        }
    }
    eprintln!(
        "GPU footprint status gate tested on {:?}",
        adapter.get_info()
    );
}
