//! Regression coverage for animated clipped translucent native 3D scenes.
#![cfg(all(feature = "gpu-canonical-raster", target_os = "macos"))]

use rve_render::{Backend, Renderer, RendererInputs};
use rve_scene::{Scene, parse_scene_bytes};

fn parse_fixture(bytes: &[u8]) -> Scene {
    parse_scene_bytes(bytes).expect("valid bounded clipping fixture")
}

fn render(scene: &Scene, backend: Backend, frame: u64) -> Vec<u8> {
    Renderer::new_with_inputs(scene, RendererInputs::default(), backend)
        .expect("renderer creation")
        .render(scene, frame)
        .expect("clipping control render")
        .rgba
}

#[test]
fn canonical_gpu_tracks_cpu_for_animated_clipped_translucent_geometry() {
    let fixtures: [(&str, &[u8], &str, f64); 2] = [
        (
            "near",
            include_bytes!("fixtures/clipped-motion/near.json"),
            "near",
            0.02,
        ),
        (
            "far-side",
            include_bytes!("fixtures/clipped-motion/far-side.json"),
            "far",
            12.0,
        ),
    ];
    for (name, bytes, plane, control) in fixtures {
        let scene = parse_fixture(bytes);
        assert_eq!(
            (scene.width, scene.height, scene.duration_frames),
            (128, 128, 8)
        );
        // Change one camera plane only, so the control verifies actual clipping.
        let mut changed: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        changed["layers"][0]["content"]["scene"]["camera"][plane] = control.into();
        let control_scene = parse_fixture(&serde_json::to_vec(&changed).unwrap());
        let mut cpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        let mut gpu =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu).unwrap();
        let first = cpu.render(&scene, 0).unwrap().rgba;
        assert_ne!(
            first,
            render(&control_scene, Backend::Cpu, 0),
            "{name}: clipping control"
        );
        let mut last = Vec::new();
        for frame in 0..scene.duration_frames {
            let reference = cpu.render(&scene, frame).unwrap().rgba;
            let actual = gpu.render(&scene, frame).unwrap().rgba;
            assert_eq!(reference.len(), actual.len());
            for (offset, (&left, &right)) in reference.iter().zip(&actual).enumerate() {
                assert!(
                    left.abs_diff(right) <= 8,
                    "{name} frame {frame} byte {offset}: CPU {left}, GPU {right}"
                );
            }
            last = reference;
        }
        assert_ne!(first, last, "{name}: expected visible motion");
        // Seek backwards on both retained renderers to catch stale frame state.
        assert_eq!(
            cpu.render(&scene, 0).unwrap().rgba,
            first,
            "{name}: CPU seek"
        );
        let again = gpu.render(&scene, 0).unwrap().rgba;
        assert!(
            first.iter().zip(&again).all(|(&a, &b)| a.abs_diff(b) <= 8),
            "{name}: GPU seek"
        );
    }
}
