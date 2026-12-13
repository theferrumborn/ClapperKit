//! GPU mip resource sharing preserves asset identity and admission receipts.
use super::*;
use crate::scene3d::{
    mip_set::MipChainSet3d,
    prepare::PreparationBudget3d,
    prepared_texture::{PreparedTextureOwner3d, tests::fixture},
};
use crate::{Backend, Renderer, RendererInputs};
use rve_core::FrameSample;
use rve_scene::{
    Scene,
    scene3d::{Scene3d, SourceLimits3d},
    scene3d_eval::sample_scene3d,
    texture3d::TextureBindings3d,
};

#[allow(clippy::too_many_arguments)]
fn exercise(
    device: &wgpu::Device,
    adapter: &wgpu::Adapter,
    queue: &wgpu::Queue,
    scene: &Scene3d,
    root: &Scene,
    bindings: &TextureBindings3d,
    inputs: &RendererInputs,
    shared: bool,
) -> FilteredReceipt3d {
    let state = sample_scene3d(
        scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "mip sharing",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(root, inputs.clone(), Backend::Cpu).unwrap();
    let owner = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        root,
        &state,
        bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let prepared = owner.footprint_geometry();
    let chains = MipChainSet3d::build(owner.textures(), u64::MAX, u64::MAX).unwrap();
    assert_eq!(chains.unique_count(), if shared { 1 } else { 2 });
    chains
        .with_chains(chains.view_work(), |chain_views| {
            let packed = GpuFootprintPack3d::build(
                prepared,
                device.limits().max_storage_buffer_binding_size,
                u64::MAX,
                u64::MAX,
            )
            .unwrap();
            let sources = FilteredSources3d {
                textures: GpuTextureSources3d {
                    prepared: owner.geometry(),
                    bindings,
                    textures: owner.textures(),
                    inputs,
                },
                footprint: prepared,
                packed: &packed,
                chains: chain_views,
            };
            let generous = FilteredHeadroom3d {
                resource_bytes: 1 << 30,
                metadata_bytes: 1 << 27,
                work: 1_000_000_000,
            };
            let receipt =
                GpuFilteredResources3d::preflight(device, adapter, sources, generous).unwrap();
            let exact = FilteredHeadroom3d {
                resource_bytes: receipt.resource_bytes,
                metadata_bytes: receipt.metadata_bytes,
                work: receipt.work,
            };
            assert!(
                GpuFilteredResources3d::preflight(
                    device,
                    adapter,
                    sources,
                    FilteredHeadroom3d {
                        resource_bytes: exact.resource_bytes - 1,
                        ..exact
                    }
                )
                .is_err()
            );
            assert!(
                GpuFilteredResources3d::preflight(
                    device,
                    adapter,
                    sources,
                    FilteredHeadroom3d {
                        metadata_bytes: exact.metadata_bytes - 1,
                        ..exact
                    }
                )
                .is_err()
            );
            assert!(
                GpuFilteredResources3d::preflight(
                    device,
                    adapter,
                    sources,
                    FilteredHeadroom3d {
                        work: exact.work - 1,
                        ..exact
                    }
                )
                .is_err()
            );
            let mut commands =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            let resources =
                GpuFilteredResources3d::encode(device, adapter, &mut commands, sources, exact)
                    .unwrap();
            assert_eq!(resources.receipt(), receipt);
            assert_eq!(
                std::ptr::eq(resources.view(0).unwrap(), resources.view(1).unwrap()),
                shared
            );
            assert!(resources.view(2).is_none());
            // Real texture copies complete while the owner remains live.
            let submission = queue.submit([commands.finish()]);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(std::time::Duration::from_secs(30)),
                })
                .unwrap();
            drop(resources);
            receipt
        })
        .unwrap()
}

#[test]
fn identical_captured_asset_shares_upload_but_distinct_ids_do_not() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        eprintln!("SKIP: software adapter");
        return;
    }
    if !adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE)
    {
        eprintln!("SKIP: fragment storage unsupported");
        return;
    }
    let Ok((device, queue)) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        eprintln!("SKIP: device unavailable");
        return;
    };
    let (scene, mut root, mut bindings, mut inputs) = fixture();
    let shared = exercise(
        &device, &adapter, &queue, &scene, &root, &bindings, &inputs, true,
    );
    // Identical PNG bytes with a different asset identity remain distinct resources.
    let mut asset = root.assets[0].clone();
    asset.id = "image2".into();
    root.assets.push(asset);
    inputs
        .asset_bytes
        .insert("image2".into(), inputs.asset_bytes["image"].clone());
    bindings.materials[1].asset = "image2".into();
    let distinct = exercise(
        &device, &adapter, &queue, &scene, &root, &bindings, &inputs, false,
    );
    assert!(shared.resource_bytes < distinct.resource_bytes);
    assert!(shared.metadata_bytes < distinct.metadata_bytes);
    assert!(shared.work < distinct.work);
    eprintln!(
        "filtered mip sharing on {:?}: shared={shared:?}, distinct={distinct:?}",
        adapter.get_info()
    );
}
