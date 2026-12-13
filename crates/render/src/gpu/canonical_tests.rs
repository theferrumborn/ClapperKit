#[cfg(all(test, feature = "gpu-canonical-raster"))]
mod canonical_unused_attribute_tests {
    use crate::{Backend, Renderer, RendererInputs};
    use serde_json::{Value, json};

    #[test]
    fn unlit_masked_varying_color_matches_cpu() {
        let mut value: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/canonical-tie-mask-v1/red-green.json"
        ))
        .unwrap();
        // Retain the original mask cutoffs and interpolated vertex alpha while
        // forcing the compact no-light descriptor selection.
        value["layers"][0]["content"]["scene"]["lights"] = json!([]);
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
        let expected = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        let actual = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        assert!(expected.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
        assert!(
            actual
                .rgba
                .iter()
                .zip(&expected.rgba)
                .all(|(gpu, cpu)| gpu.abs_diff(*cpu) <= 1)
        );
    }

    #[test]
    fn dense_unlit_fixed4_admits_and_matches_cpu() {
        let mut value: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/scene21-clipping-v1/near.json"
        ))
        .unwrap();
        let native = &mut value["layers"][0]["content"]["scene"];
        // This source-valid dense mesh previously exceeded the shared metadata
        // budget with four full 312-byte descriptors per triangle.
        native["lights"] = json!([]);
        native["ambient_rgb"] = json!([1, 1, 1]);
        let mesh = native["meshes"][0].clone();
        native["meshes"] = json!([mesh]);
        native["meshes"][0]["source"]["vertices"] = json!([
            {"position":[-0.005,-0.005,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0.005,-0.005,-2],"normal":[0,0,1],"color":[1,1,1,1]},
            {"position":[0,0.005,-2],"normal":[0,0,1],"color":[1,1,1,1]}
        ]);
        native["meshes"][0]["source"]["triangles"] = json!(vec![[0, 1, 2]; 65_536]);
        let mut material = native["materials"][0].clone();
        material["base_rgba"] = json!([1, 0, 0, 1]);
        material["alpha"] = json!({"type":"opaque"});
        material["diffuse"] = json!(0);
        material["cull"] = json!("none");
        native["materials"] = json!([material]);
        let mut object = native["objects"][0].clone();
        object["animations"] = json!({"translation":[],"scale":[],"rotation":[]});
        object["casts_shadow"] = json!(false);
        object["receives_shadow"] = json!(false);
        native["objects"] = json!([object]);
        let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
        let expected = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        #[cfg(feature = "gpu-canonical-bands")]
        {
            // This dense workload exhausts the full band budget but can pay
            // for the bounded one-query conservative carrier rejection.
            assert!(!prepared.native3d_gpu_bands());
            assert!(prepared.native3d_gpu_empty_cull());
        }
        let actual = renderer.render_prepared(&scene, &prepared).unwrap();
        assert!(expected.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
        assert_eq!(actual.rgba, expected.rgba);
    }

    #[test]
    fn lit_and_unlit_blended_scene_match_cpu() {
        let input: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/scene21-clipping-v1/near.json"
        ))
        .unwrap();
        for unlit in [false, true] {
            let mut value = input.clone();
            if unlit {
                // Keep geometry, alpha and depth unchanged while making position
                // and normal interpolation unnecessary for this draw.
                value["layers"][0]["content"]["scene"]["lights"] = json!([]);
            }
            let scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&value).unwrap()).unwrap();
            let expected =
                Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)
                    .unwrap()
                    .render(&scene, 7)
                    .unwrap();
            let mut renderer =
                Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
            let adapter = renderer.gpu.as_ref().unwrap().adapter_info.clone();
            let actual = renderer.render(&scene, 7).unwrap();
            // Pinned baseline pixels verify exact old/new behavior on the measured
            // Metal device and OS; other adapters retain the CPU tolerance check.
            let pinned = adapter.contains("name: \"Apple M4\"")
                && adapter.contains("macOS=Version 27.0 (Build 26A428)");
            if std::env::var_os("RVE_REQUIRE_PINNED_CANONICAL_TEST").is_some() {
                // The evidence run must not silently skip the exact baseline assertion.
                assert!(pinned, "unexpected adapter for pinned baseline: {adapter}");
            }
            if pinned {
                let baseline = if unlit {
                    include_bytes!(
                        "../../../../fixtures/canonical-unused-attrs-v1/near-unlit-baseline.rgba8"
                    )
                } else {
                    include_bytes!(
                        "../../../../fixtures/canonical-unused-attrs-v1/near-baseline.rgba8"
                    )
                };
                assert_eq!(actual.rgba.as_slice(), baseline);
                println!("pinned canonical baseline matched: unlit={unlit}");
            }
            assert!(expected.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
            for (cpu, gpu) in expected
                .rgba
                .chunks_exact(4)
                .zip(actual.rgba.chunks_exact(4))
            {
                assert!(cpu.iter().zip(gpu).all(|(a, b)| a.abs_diff(*b) <= 8));
            }
        }
    }
}

#[cfg(test)]
mod native3d_gpu_budget_tests {
    use super::super::{RenderError, charge_native3d_gpu_work};
    use crate::{Backend, Renderer, RendererInputs, Scene};
    use serde_json::json;

    #[test]
    fn gpu_model_excess_shares_one_exposure_budget() {
        // Two individually admitted viewports can together exhaust the headroom.
        let mut total = 999_999_970;
        charge_native3d_gpu_work(&mut total, 50, 60, 1_000_000_000).unwrap();
        charge_native3d_gpu_work(&mut total, 90, 110, 1_000_000_000).unwrap();
        assert_eq!(total, 1_000_000_000);
        assert!(charge_native3d_gpu_work(&mut total, 5, 6, 1_000_000_000).is_err());
        // A smaller GPU estimate never refunds already admitted preparation work.
        charge_native3d_gpu_work(&mut total, 100, 50, 1_000_000_000).unwrap();
        assert_eq!(total, 1_000_000_000);
        let mut overflow = u64::MAX;
        assert!(charge_native3d_gpu_work(&mut overflow, 0, 1, 1_000_000_000).is_err());
    }

    #[test]
    fn gpu_preflight_sums_real_native_plans_across_exposure_samples() {
        let triangles = vec![[0, 1, 2]; 100];
        let native = json!({"width":256,"height":256,"clear_rgba":[0,0,0,0],"samples":"center",
            "meshes":[{"id":"mesh","source":{"type":"indexed","vertices":[
                {"position":[-0.2177734375,1.0,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[-0.2158203125,1.0,-2.0],"normal":[0,0,1],"color":[1,1,1,1]},
                {"position":[-0.2177734375,-1.0,-2.0],"normal":[0,0,1],"color":[1,1,1,1]}],"triangles":triangles}}],
            "materials":[{"id":"mat","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},
                "diffuse":1.0,"specular_rgb":[0,0,0],"shininess":1.0,"cull":"none"}],
            "objects":[{"id":"obj","mesh":"mesh","material":"mat",
                "transform":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},
                "animations":{"translation":[],"scale":[],"rotation":[]},"casts_shadow":false,"receives_shadow":false}],
            "camera":{"pose":{"translation":[0,0,0],"rotation_xyzw":[0,0,0,1]},
                "animations":{"translation":[],"rotation":[]},
                "projection":{"type":"orthographic","vertical_span":2.0},"near":1.0,"far":9.0},
            "ambient_rgb":[1,1,1],"lights":[]});
        let scene: Scene = serde_json::from_value(json!({"schema_version":15,"name":"native budget",
            "width":256,"height":256,"fps":{"numerator":30,"denominator":1},"duration_frames":4,
            "background":[0,0,0,0],"fonts":[],
            "output":{"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1}}},
            "layers":[{"id":"a","content":{"type":"scene3d","scene":native},"color":[1,1,1,1]},
                {"id":"b","content":{"type":"scene3d","scene":native},"color":[1,1,1,1]}]})).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 1).unwrap();
        let gpu = renderer.gpu.as_mut().unwrap();
        let native_gpu = gpu.native3d.as_ref().unwrap();
        let mut total = prepared.native3d_shared_work().unwrap();
        let base = total;
        let mut visits = 0;
        for plan in prepared.native3d_plans() {
            let (_, gpu_work) = native_gpu
                .preflight_prepared_with_work(
                    plan,
                    crate::scene3d::gpu::GpuHeadroom3d {
                        owned_bytes: crate::gpu::MAX_OWNED_GPU_BYTES,
                        metadata_bytes: (128 * 1024 * 1024_u64)
                            .saturating_sub(prepared.metadata_bytes() as u64),
                    },
                )
                .unwrap();
            total += gpu_work.saturating_sub(plan.stats().model_work);
            visits += 1;
        }
        // The two layers are separately charged in both temporal samples.
        assert_eq!(visits, 4);
        assert!(total > base);
        #[cfg(feature = "gpu-canonical-bands")]
        let band_extra: u64 = prepared
            .native3d_plans()
            .map(|plan| native_gpu.band_extra_for_prepared(plan).unwrap())
            .sum();
        #[cfg(feature = "gpu-canonical-bands")]
        let cull_extra: u64 = prepared
            .native3d_plans()
            .map(|plan| native_gpu.empty_carrier_extra_for_prepared(plan).unwrap())
            .sum();
        assert!(gpu.preflight_native3d_limit(&prepared, total).is_ok());
        assert!(matches!(
            gpu.preflight_native3d_limit(&prepared, total - 1),
            Err(RenderError::ResourceLimit(_))
        ));
        #[cfg(feature = "gpu-canonical-bands")]
        {
            // The same full frame uses bands only when every plan's added work
            // fits; one unit less retains the old admitted rectangle path.
            assert!(
                gpu.preflight_native3d_limit(&prepared, total + band_extra)
                    .unwrap()
                    .1
            );
            assert!(
                !gpu.preflight_native3d_limit(&prepared, total + band_extra - 1)
                    .unwrap()
                    .1
            );
            // The cheaper conservative rejection has its own frame-wide
            // budget and cannot spend the same headroom once per layer.
            assert!(
                !gpu.preflight_native3d_limit(&prepared, total + cull_extra - 1)
                    .unwrap()
                    .2
            );
            assert!(
                gpu.preflight_native3d_limit(&prepared, total + cull_extra)
                    .unwrap()
                    .2
            );
        }
    }
}

#[cfg(all(test, feature = "gpu-canonical-bands", target_os = "macos"))]
mod canonical_band_parity_tests {
    use crate::{Backend, Renderer, RendererInputs};

    #[test]
    fn real_metal_bands_match_full_carriers_on_shadow_blend_and_ties() {
        assert_eq!(
            crate::native_3d_gpu_raster_mode(),
            Some("canonical-binary64-bands-v1")
        );
        let fixtures: &[(&[u8], u64, &[u8])] = &[
            (
                include_bytes!("../../../../fixtures/scene21-clipping-v1/near.json"),
                7,
                include_bytes!("../../../../fixtures/gpu-bands-nov16/near-baseline.png"),
            ),
            (
                include_bytes!("../../../../fixtures/canonical-shadow-v1/scene.json"),
                75,
                include_bytes!("../../../../fixtures/gpu-bands-nov16/shadow-baseline.png"),
            ),
            (
                include_bytes!(
                    "../../../../fixtures/canonical-tie-mask-v1/red-green.json"
                ),
                0,
                include_bytes!(
                    "../../../../fixtures/gpu-bands-nov16/red-green-baseline.png"
                ),
            ),
            (
                include_bytes!(
                    "../../../../fixtures/canonical-tie-mask-v1/green-red.json"
                ),
                0,
                include_bytes!(
                    "../../../../fixtures/gpu-bands-nov16/green-red-baseline.png"
                ),
            ),
        ];
        for &(bytes, frame, old_png) in fixtures {
            let scene = rve_scene::parse_scene_bytes(bytes).unwrap();
            let mut renderer =
                Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
            let adapter = renderer.gpu.as_ref().unwrap().adapter_info.clone();
            let pinned = adapter.contains("name: \"Apple M4\"")
                && adapter.contains("macOS=Version 27.0 (Build 26A428)");
            if std::env::var_os("RVE_REQUIRE_PINNED_CANONICAL_BAND_TEST").is_some() {
                assert!(pinned, "unexpected adapter for pinned baseline: {adapter}");
            }
            let mut prepared = renderer.prepare_frame(&scene, frame).unwrap();
            assert!(
                prepared.native3d_gpu_bands(),
                "fixture did not exercise bands"
            );
            let band = renderer.render_prepared(&scene, &prepared).unwrap();
            prepared.force_full_native3d_carriers_for_test();
            let full = renderer.render_prepared(&scene, &prepared).unwrap();
            assert_eq!(band.rgba, full.rgba, "frame {frame}");
            if pinned {
                // A separately built, earlier canonical CLI captured these PNGs;
                // compare its entire image, not only the same-shader fallback.
                let decoder = png::Decoder::new(std::io::Cursor::new(old_png));
                let mut reader = decoder.read_info().unwrap();
                let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
                let info = reader.next_frame(&mut pixels).unwrap();
                assert_eq!(info.color_type, png::ColorType::Rgba);
                assert_eq!(info.bit_depth, png::BitDepth::Eight);
                pixels.truncate(info.buffer_size());
                assert_eq!(band.rgba, pixels, "pinned old CLI, frame {frame}");
                println!("pinned canonical CLI baseline matched: frame={frame}");
            }
        }
    }
}
