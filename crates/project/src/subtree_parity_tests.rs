//! Independent rendered checks for recipe isolation; metadata equality alone cannot prove pixels.
use crate::style::{
    RecipeBuild, RecipeSourceEnvelope, attach_managed_instance, compile_managed_scene,
};
use rve_render::{Backend, RenderError, Renderer};
use rve_scene::Scene;
use serde_json::json;

fn source(temporal: bool, opaque_background: bool) -> RecipeSourceEnvelope {
    let definition = serde_json::from_value(json!({
        "authoring_version":1,"id":"isolated-parity","revision":1,"name":"Parity",
        "description":"Independent nested seeded and transparent geometry",
        "background":{"type":"token","name":"background"},
        "nodes":[{"type":"group","role":"outer","transform":{"x":{"type":"literal","value":3},"y":{"type":"literal","value":2}},
          "nodes":[{"type":"group","role":"inner","transform":{"x":{"type":"literal","value":4}},"nodes":[
            {"type":"layer","layer":{"role":"overlap","content":{"type":"rect","width":{"type":"literal","value":20},"height":{"type":"literal","value":15}},"color":{"type":"literal","value":[0.2,0.8,0.4,0.63]},
              "animations":[{"property":"x","keyframes":[{"at":{"type":"event","name":"start"},"value":{"type":"literal","value":1}},{"at":{"type":"end_before","frames":1},"value":{"type":"literal","value":12}}]}]}},
            {"type":"layer","layer":{"role":"particles","content":{"type":"particles","radius":{"type":"literal","value":1.5},"emitter":{"seed":91,"start_frame":0,"interval_frames":1,"burst_count":3,"lifetime_frames":7,"emissions":null,"origin":[22,20],"position_spread":[10,8],"velocity_min":[-0.5,-0.3],"velocity_max":[0.5,0.3],"acceleration":[0,0]}},"color":{"type":"literal","value":[0.9,0.2,0.6,0.37]}}}
          ]}]}]
    })).unwrap();
    let mut request = json!({"authoring_version":1,"recipe":{"id":"isolated-parity","revision":1},"instance_id":"parity",
      "name":"Independent parity fixture","canvas":{"width":64,"height":48,"fps":{"numerator":30,"denominator":1}},
      "timeline":{"duration_frames":12,"events":{"start":0}},"content":{"text":{},"items":{}},
      "theme":{"background":if opaque_background {[0.04,0.08,0.16,1.0]} else {[0.0,0.0,0.0,0.0]}},"seed":137,"fonts":[],"assets":[]});
    if temporal {
        request["output"] = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1}}});
    }
    RecipeSourceEnvelope::compiler1(RecipeBuild {
        definition,
        request: serde_json::from_value(request).unwrap(),
        timing: None,
        liquid_timing: None,
        liquid_timing_v2: None,
        boil: None,
    })
}

fn pair(temporal: bool, opaque_background: bool, rich: bool) -> (Scene, Scene) {
    let mut source = source(temporal, opaque_background);
    if rich {
        source.recipe.request.fonts.push(rve_scene::FontAsset {
            id: "sans".into(),
            path: "assets/fonts/NotoSans-Regular.ttf".into(),
            family: "Noto Sans".into(),
        });
        // These root siblings discriminate backdrop isolation and actual glyph rasterization.
        for node in [
            json!({"type":"layer","layer":{"role":"glass","content":{"type":"rect","width":{"type":"literal","value":38},"height":{"type":"literal","value":26}},"color":{"type":"literal","value":[0.1,0.2,0.9,0.07]},"transform":{"x":{"type":"literal","value":5},"y":{"type":"literal","value":4}},"backdrop":{"sigma":1,"tint":[0.3,0.5,0.8,0.1]}}}),
            json!({"type":"layer","layer":{"role":"label","content":{"type":"text","text":{"type":"literal","value":"RUST"},"font":"sans","size":{"type":"literal","value":10},"max_width":{"type":"literal","value":56}},"color":{"type":"literal","value":[0.9,0.95,0.8,0.8]},"transform":{"x":{"type":"literal","value":5},"y":{"type":"literal","value":33}}}}),
        ] {
            source
                .recipe
                .definition
                .nodes
                .push(serde_json::from_value(node).unwrap());
        }
    }
    let hash = blake3::hash(&serde_json::to_vec(&source).unwrap())
        .to_hex()
        .to_string();
    let standalone = compile_managed_scene(&source, &hash).unwrap();
    let mut host = standalone.clone();
    host.schema_version = 18;
    host.authoring = None;
    host.background = [0.0; 4];
    host.layers.clear();
    host.compositions.clear();
    // The different host seed discriminates the required root and nested seed compensation.
    host.seed = 0x1879_aa12;
    let wrapped = attach_managed_instance(&host, &source, &hash).unwrap();
    (standalone, wrapped)
}

fn renderer(scene: &Scene, backend: Backend) -> Result<Renderer, RenderError> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Renderer::new_with_backend(scene, &root, backend)
}

#[test]
fn standalone_and_owned_nested_cpu_pixels_match_with_seed_alpha_and_temporal_sampling() {
    for (temporal, opaque, rich) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
    ] {
        let (standalone, wrapped) = pair(temporal, opaque, rich);
        let mut direct = renderer(&standalone, Backend::Cpu).unwrap();
        let mut isolated = renderer(&wrapped, Backend::Cpu).unwrap();
        let mut prior = None;
        for index in [0, 5, 11, 2, 5] {
            let expected = direct.render(&standalone, index).unwrap();
            let actual = isolated.render(&wrapped, index).unwrap();
            assert_eq!(
                expected.rgba, actual.rgba,
                "CPU temporal={temporal} opaque={opaque} frame={index}"
            );
            if index == 5 {
                if let Some(prior) = &prior {
                    assert_eq!(prior, &actual.rgba);
                }
                prior = Some(actual.rgba);
            }
        }
        // A changed owned nested seed must visibly change the seeded fixture.
        let mut wrong = wrapped.clone();
        for composition in &mut wrong.compositions {
            composition.seed ^= 0x55aa;
        }
        let wrong = renderer(&wrong, Backend::Cpu)
            .unwrap()
            .render(&wrong, 5)
            .unwrap();
        assert_ne!(prior.unwrap(), wrong.rgba, "seed oracle must discriminate");
    }
}

#[test]
fn standalone_and_owned_gpu_visible_pixels_respect_existing_code_bound() {
    run_gpu_parity(false);
}

#[test]
#[ignore = "diagnostic metrics only; does not assert standalone/wrapped equality"]
fn diagnose_standalone_and_owned_gpu_pixel_differences() {
    run_gpu_parity(true);
}

fn metrics(left: &[u8], right: &[u8]) -> serde_json::Value {
    let mut raw_max = 0_u8;
    let mut visible_max = 0_u8;
    let mut alpha_max = 0_u8;
    let mut hidden_changed_channels = 0_u64;
    let mut changed_pixels = 0_u64;
    let mut premul_max = 0_f64;
    let mut squared = 0_f64;
    let linear = |code: u8| {
        let value = f64::from(code) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    for (a, b) in left.chunks_exact(4).zip(right.chunks_exact(4)) {
        if a != b {
            changed_pixels += 1;
        }
        alpha_max = alpha_max.max(a[3].abs_diff(b[3]));
        for channel in 0..3 {
            let difference = a[channel].abs_diff(b[channel]);
            raw_max = raw_max.max(difference);
            if a[3] > 0 || b[3] > 0 {
                visible_max = visible_max.max(difference);
            } else if difference > 0 {
                hidden_changed_channels += 1;
            }
            let delta = linear(a[channel]) * f64::from(a[3]) / 255.0
                - linear(b[channel]) * f64::from(b[3]) / 255.0;
            premul_max = premul_max.max(delta.abs());
            squared += delta * delta;
        }
    }
    json!({"raw_rgb_max":raw_max,"visible_rgb_max":visible_max,"alpha_max":alpha_max,"hidden_changed_channels":hidden_changed_channels,"changed_pixels":changed_pixels,"premultiplied_linear_rgb_max":premul_max,"premultiplied_linear_rgb_rmse":(squared/(left.len()/4*3) as f64).sqrt()})
}

fn run_gpu_parity(diagnostic: bool) {
    let require = diagnostic || std::env::var_os("RVE_REQUIRE_SUBTREE_GPU").is_some();
    for (temporal, opaque, rich) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
    ] {
        let (standalone, wrapped) = pair(temporal, opaque, rich);
        let mut direct = match renderer(&standalone, Backend::Gpu) {
            Ok(renderer) => renderer,
            Err(RenderError::GpuFeatureDisabled) if !require => return,
            Err(error) => panic!("actual GPU required: {error}"),
        };
        let adapter = direct
            .gpu_adapter_info()
            .expect("GPU adapter must be reported");
        eprintln!("subtree parity actual adapter: {adapter}");
        #[cfg(target_os = "macos")]
        assert!(
            adapter.contains("Metal"),
            "expected actual Metal: {adapter}"
        );
        let mut isolated = renderer(&wrapped, Backend::Gpu).unwrap();
        let mut cpu = renderer(&standalone, Backend::Cpu).unwrap();
        for index in [0, 5, 11, 2, 5] {
            let expected = direct.render(&standalone, index).unwrap();
            let actual = isolated.render(&wrapped, index).unwrap();
            if expected.rgba != actual.rgba {
                let max = expected
                    .rgba
                    .iter()
                    .zip(&actual.rgba)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                let changed = expected
                    .rgba
                    .iter()
                    .zip(&actual.rgba)
                    .filter(|(a, b)| a != b)
                    .count();
                let alpha_max = expected
                    .rgba
                    .chunks_exact(4)
                    .zip(actual.rgba.chunks_exact(4))
                    .map(|(a, b)| a[3].abs_diff(b[3]))
                    .max()
                    .unwrap();
                let first: Vec<_> = expected
                    .rgba
                    .chunks_exact(4)
                    .zip(actual.rgba.chunks_exact(4))
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                    .take(3)
                    .map(|(i, (a, b))| (i % 64, i / 64, a.to_vec(), b.to_vec()))
                    .collect();
                let summary = format!(
                    "temporal={temporal} opaque={opaque} rich={rich} frame={index} max={max} alpha_max={alpha_max} changed_channels={changed} first={first:?}"
                );
                eprintln!("subtree GPU byte difference: {summary}");
            }
            let reference = cpu.render(&standalone, index).unwrap();
            let isolated_metrics = metrics(&expected.rgba, &actual.rgba);
            let reference_metrics = metrics(&reference.rgba, &actual.rgba);
            if diagnostic {
                eprintln!(
                    "SUBTREE_PARITY_METRICS {}",
                    json!({"temporal":temporal,"opaque":opaque,"rich":rich,"frame":index,"standalone_gpu_vs_wrapped_gpu":isolated_metrics,"standalone_cpu_vs_wrapped_gpu":reference_metrics})
                );
            }
            if !diagnostic {
                // Nondithered encoding intentionally retains RGB at quantized alpha zero.
                // Record those bytes separately; these visible/premultiplied assertions
                // do not establish the distinct all-channel raw RGBA acceptance gate.
                for observed in [&isolated_metrics, &reference_metrics] {
                    assert!(
                        observed["visible_rgb_max"].as_u64().unwrap() <= 8,
                        "visible RGB bound exceeded: {observed}"
                    );
                    assert!(
                        observed["alpha_max"].as_u64().unwrap() <= 8,
                        "alpha bound exceeded: {observed}"
                    );
                    assert!(
                        observed["premultiplied_linear_rgb_max"].as_f64().unwrap() <= 8.0 / 255.0,
                        "premultiplied linear RGB bound exceeded: {observed}"
                    );
                }
            }
            assert_eq!(isolated.last_render_diagnostics().unwrap().gpu_readbacks, 1);
        }
    }
}
