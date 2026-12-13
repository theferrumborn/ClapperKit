//! Shared mip-chain ownership, source isolation and exact admission boundaries.
use super::*;
use crate::{
    Backend, Renderer,
    scene3d::{
        cpu::CpuViewport3d,
        prepare::PreparationBudget3d,
        prepared_texture::{PreparedTextureOwner3d, tests::fixture},
    },
};
use rve_core::FrameSample;
use rve_scene::{scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};

#[test]
fn repeated_snapshot_shares_one_chain_with_bounded_views() {
    let (scene, root, bindings, inputs) = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "shared mip",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let owner = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let set = MipChainSet3d::build(owner.textures(), u64::MAX, u64::MAX).unwrap();
    assert_eq!(set.unique_count(), 1);
    let (value, receipt) = owner
        .with_mip_chains(
            PreparationBudget3d::default(),
            |geometry, textures, chains, receipt| {
                assert!(std::ptr::eq(geometry, owner.footprint_geometry()));
                assert!(receipt.model_work >= owner.model_work());
                assert_eq!(textures.len(), 2);
                assert!(std::ptr::eq(chains[0], chains[1]));
                chains[0].sample([0.5, 0.5], 0.0).unwrap()
            },
        )
        .unwrap();
    assert_eq!(value, [1.0, 0.0, 0.0, 1.0]);
    // Exercise the same scoped chains through the real CPU reference renderer.
    let (rendered, _) = owner
        .with_mip_chains(
            PreparationBudget3d::default(),
            |geometry, textures, chains, receipt| {
                CpuViewport3d::render_filtered(
                    geometry,
                    &bindings,
                    textures,
                    chains,
                    &inputs,
                    PreparationBudget3d::default().remaining_bytes - receipt.peak_bytes,
                    PreparationBudget3d::default().remaining_model_work - receipt.model_work,
                )
            },
        )
        .unwrap();
    let rendered = rendered.unwrap();
    assert_eq!(
        rendered.linear_premultiplied().len(),
        (rendered.size()[0] * rendered.size()[1]) as usize
    );
    let exact = PreparationBudget3d {
        remaining_bytes: receipt.peak_bytes,
        remaining_model_work: receipt.model_work,
    };
    assert!(owner.with_mip_chains(exact, |_, _, _, _| ()).is_ok());
    let mut invoked = false;
    let low_bytes = PreparationBudget3d {
        remaining_bytes: receipt.peak_bytes - 1,
        ..exact
    };
    assert!(
        owner
            .with_mip_chains(low_bytes, |_, _, _, _| {
                invoked = true;
            })
            .is_err()
    );
    let low_work = PreparationBudget3d {
        remaining_model_work: receipt.model_work - 1,
        ..exact
    };
    assert!(
        owner
            .with_mip_chains(low_work, |_, _, _, _| {
                invoked = true;
            })
            .is_err()
    );
    assert!(!invoked);
    let plan = MipChainSet3d::preflight(owner.textures(), u64::MAX, u64::MAX).unwrap();
    assert_eq!(plan.unique_count, set.unique_count());
    assert_eq!(plan.build_work, set.build_work());
    assert_eq!(plan.view_work, set.view_work());
    assert!(plan.nominal_peak_bytes <= set.peak_bytes());
    let total_work = plan.preflight_work + plan.build_work + plan.view_work;
    assert!(
        MipChainSet3d::preflight(owner.textures(), plan.nominal_peak_bytes, total_work).is_ok()
    );
    assert!(
        MipChainSet3d::preflight(owner.textures(), plan.nominal_peak_bytes - 1, total_work)
            .is_err()
    );
    assert!(
        MipChainSet3d::preflight(owner.textures(), plan.nominal_peak_bytes, total_work - 1)
            .is_err()
    );
    set.with_chains(set.view_work(), |chains| {
        assert_eq!(chains.len(), 2);
        assert!(std::ptr::eq(chains[0], chains[1]));
        assert_eq!(
            chains[0].sample([0.5, 0.5], 0.0).unwrap(),
            [1.0, 0.0, 0.0, 1.0]
        );
    })
    .unwrap();
    assert!(matches!(
        set.with_chains(set.view_work() - 1, |_| ()),
        Err(MipSetError3d::Budget)
    ));
    let exact_work = set.build_work() + set.view_work();
    let exact = MipChainSet3d::build(owner.textures(), set.peak_bytes(), exact_work).unwrap();
    assert_eq!(exact.peak_bytes(), set.peak_bytes());
    assert_eq!(exact.retained_bytes(), set.retained_bytes());
    assert!(MipChainSet3d::build(owner.textures(), set.peak_bytes() - 1, exact_work).is_err());
    assert!(MipChainSet3d::build(owner.textures(), set.peak_bytes(), exact_work - 1).is_err());
}

#[test]
fn different_asset_id_is_not_shared_even_with_identical_bytes() {
    let (scene, mut root, mut bindings, mut inputs) = fixture();
    let mut second = root.assets[0].clone();
    second.id = "image2".into();
    root.assets.push(second);
    inputs
        .asset_bytes
        .insert("image2".into(), inputs.asset_bytes["image"].clone());
    bindings.materials[1].asset = "image2".into();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "distinct mip",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs, Backend::Cpu).unwrap();
    let owner = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        &root,
        &state,
        &bindings,
        PreparationBudget3d::default(),
    )
    .unwrap();
    let set = MipChainSet3d::build(owner.textures(), u64::MAX, u64::MAX).unwrap();
    assert_eq!(set.unique_count(), 2);
    assert_eq!(
        MipChainSet3d::preflight(owner.textures(), u64::MAX, u64::MAX)
            .unwrap()
            .unique_count,
        2
    );
    set.with_chains(set.view_work(), |chains| {
        assert!(!std::ptr::eq(chains[0], chains[1]))
    })
    .unwrap();
    let empty = MipChainSet3d::build(&[], u64::MAX, u64::MAX).unwrap();
    empty
        .with_chains(empty.view_work(), |chains| assert!(chains.is_empty()))
        .unwrap();
}

#[test]
fn combined_cpu_admission_charges_preflight_rebuild_and_draw() {
    let (scene, root, bindings, inputs) = fixture();
    let state = sample_scene3d(
        &scene,
        FrameSample::integer(0),
        1,
        &SourceLimits3d::default(),
        "combined CPU admission",
    )
    .unwrap();
    let mut renderer = Renderer::new_with_inputs(&root, inputs.clone(), Backend::Cpu).unwrap();
    let preparation = PreparationBudget3d::default();
    let owner = PreparedTextureOwner3d::prepare_filtered(
        &mut renderer,
        &root,
        &state,
        &bindings,
        preparation,
    )
    .unwrap();
    let admission = owner
        .preflight_cpu_filtered(&bindings, &inputs, preparation, u64::MAX, u64::MAX)
        .unwrap();
    // Work admission, preparation and draw preflight separately; draw rebuilds again.
    assert!(admission.rebuild_work > 0);
    assert!(admission.validation_work > 0);
    assert_eq!(admission.estimation_work, admission.validation_work);
    assert!(admission.draw_work > admission.validation_work / 3);
    assert_eq!(
        admission.rebuild_work,
        3 * (admission.preparation_work - owner.model_work())
    );
    assert_eq!(
        admission.total_work,
        admission.preparation_work
            + admission.rebuild_work
            + admission.estimation_work
            + admission.validation_work
            + admission.draw_work
    );
    // Omitting one actual preflight must not pass the combined work limit.
    let old_single_preflight = admission.total_work
        - admission.rebuild_work / 3
        - admission.estimation_work / 3
        - admission.validation_work / 3;
    assert!(old_single_preflight < admission.total_work);
    assert!(
        owner
            .preflight_cpu_filtered(
                &bindings,
                &inputs,
                preparation,
                u64::MAX,
                old_single_preflight
            )
            .is_err()
    );
    assert!(
        owner
            .preflight_cpu_filtered(
                &bindings,
                &inputs,
                preparation,
                admission.nominal_peak_bytes,
                admission.total_work
            )
            .is_ok()
    );
    assert!(
        owner
            .preflight_cpu_filtered(
                &bindings,
                &inputs,
                preparation,
                admission.nominal_peak_bytes - 1,
                admission.total_work
            )
            .is_err()
    );
    assert!(
        owner
            .preflight_cpu_filtered(
                &bindings,
                &inputs,
                preparation,
                admission.nominal_peak_bytes,
                admission.total_work - 1
            )
            .is_err()
    );
    let mut stale = inputs.clone();
    let mut changed = stale.asset_bytes["image"].to_vec();
    changed[0] ^= 1;
    stale.asset_bytes.insert("image".into(), changed.into());
    assert!(
        owner
            .preflight_cpu_filtered(&bindings, &stale, preparation, u64::MAX, u64::MAX)
            .is_err()
    );
    // Confirm that the admitted owner can be used by the existing CPU draw path.
    let (rendered, _) = owner
        .with_mip_chains(preparation, |geometry, textures, chains, receipt| {
            CpuViewport3d::render_filtered(
                geometry,
                &bindings,
                textures,
                chains,
                &inputs,
                admission.nominal_peak_bytes - receipt.peak_bytes,
                admission.draw_work,
            )
        })
        .unwrap();
    let rendered = rendered.unwrap();
    assert_eq!(
        rendered.linear_premultiplied().len(),
        (rendered.size()[0] * rendered.size()[1]) as usize
    );
}
