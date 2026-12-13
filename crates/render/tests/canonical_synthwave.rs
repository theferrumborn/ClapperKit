//! Selected native-grid Synthwave previews remain within the CPU/GPU byte bound.
#![cfg(all(feature = "gpu-canonical-bands", target_os = "macos"))]

use rve_render::{Backend, Renderer, RendererInputs};
use std::path::Path;

#[test]
fn canonical_synthwave_native_grid_matches_cpu_on_selected_frames() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/synthwave-native");
    for theme in ["violet", "copper"] {
        let path = root.join(format!("{theme}-native3d.scene.json"));
        let scene = rve_scene::parse_scene_bytes(&std::fs::read(&path).expect("scene fixture"))
            .expect("valid native-grid scene");
        // A stale or replaced fixture must not pass after removing the native 3D layer.
        assert!(
            scene
                .layers
                .iter()
                .any(|layer| matches!(&layer.content, rve_scene::Content::Scene3d { .. })),
            "{theme}: native 3D content is required"
        );
        let inputs = RendererInputs::load(&scene, &root).expect("captured font inputs");
        let mut cpu =
            Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).expect("CPU renderer");
        let mut gpu = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu)
            .expect("canonical GPU renderer");
        let mut frame_90 = None;
        for frame in [0, 90, 210] {
            let expected = cpu.render(&scene, frame).expect("CPU frame");
            let actual = gpu.render(&scene, frame).expect("GPU frame");
            assert_eq!(
                (expected.width, expected.height),
                (actual.width, actual.height)
            );
            assert_eq!(expected.rgba.len(), actual.rgba.len());
            // Keep the complete stored-RGBA bound; hidden RGB is not silently excluded.
            for (offset, (&left, &right)) in expected.rgba.iter().zip(&actual.rgba).enumerate() {
                assert!(
                    left.abs_diff(right) <= 8,
                    "{theme} frame {frame} byte {offset}: CPU {left}, GPU {right}"
                );
            }
            if frame == 90 {
                frame_90 = Some(expected.rgba);
            } else if frame == 210 {
                assert_ne!(
                    frame_90.as_deref(),
                    Some(expected.rgba.as_slice()),
                    "{theme}: scene motion"
                );
            }
        }
    }
}
