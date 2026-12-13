//! Analytic coverage guards the internal mask namespace against ordinary child layer IDs.

use crate::{Backend, Frame, Renderer, RendererInputs, Scene};
use serde_json::{Value, json};

fn vector_rect(width: u32, height: u32) -> Value {
    json!({"type":"vector","shape":{"source":{"type":"inline","path":{
        "fill_rule":"non_zero","commands":[{"type":"move","to":[0,0]},
        {"type":"line","to":[width,0]},{"type":"line","to":[width,height]},
        {"type":"line","to":[0,height]},{"type":"close"}]}}}})
}

fn masked_instance(vector_child: bool) -> Scene {
    let child = if vector_child {
        vector_rect(32, 32)
    } else {
        json!({"type":"rect","width":32,"height":32})
    };
    serde_json::from_value(
        json!({"schema_version":10,"name":"Independent namespace coverage",
        "width":32,"height":32,"fps":{"numerator":30,"denominator":1},
        "duration_frames":1,"seed":9,"background":[0,0,0,0],"fonts":[],
        "layers":[{"id":"instance","content":{"type":"composition","composition":"child"},
            "color":[1,1,1,1],"mask":{"content":vector_rect(16,32),"transform":{"x":16}}}],
        "compositions":[{"id":"child","width":32,"height":32,"duration_frames":1,
            "background":[0,0,0,0],"layers":[{"id":"mask","content":child,"color":[1,0,0,1]}]}]}),
    )
    .unwrap()
}

fn assert_half(frame: &Frame, right: bool) {
    // Integer rectangle boundaries have exact pixel coverage, independent of renderer helpers.
    assert_eq!((frame.width, frame.height), (32, 32));
    for y in 0..32 {
        for x in 0..32 {
            let offset = ((y * 32 + x) * 4) as usize;
            let expected = if (x >= 16) == right {
                [255, 0, 0, 255]
            } else {
                [0; 4]
            };
            assert_eq!(&frame.rgba[offset..offset + 4], &expected, "({x},{y})");
        }
    }
}

fn check_backend(backend: Backend) {
    for vector_child in [false, true] {
        let mut scene = masked_instance(vector_child);
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), backend).unwrap();
        let first = renderer.render(&scene, 0).unwrap();
        assert_half(&first, true);
        if matches!(backend, Backend::Gpu) {
            assert!(renderer.gpu_adapter_info().unwrap().contains("Metal"));
            assert_eq!(renderer.last_render_diagnostics().unwrap().gpu_readbacks, 1);
        }
        scene.layers[0].mask.as_mut().unwrap().transform.x = 0.0;
        assert_half(&renderer.render(&scene, 0).unwrap(), false);
        // The child name has no semantic effect on mask coverage or retained geometry.
        scene.compositions[0].layers[0].id = "content".into();
        assert_half(&renderer.render(&scene, 0).unwrap(), false);
    }
}

#[test]
fn cpu_mask_plan_cannot_alias_a_child_named_mask() {
    check_backend(Backend::Cpu);
}

#[cfg(feature = "gpu")]
#[test]
fn metal_mask_plan_cannot_alias_a_child_named_mask() {
    check_backend(Backend::Gpu);
}

#[test]
fn mask_namespace_is_disjoint_from_all_length_prefixed_layer_names() {
    for path in ["root", "", "m0:", "3:abc4:mask", "unicode-λ"] {
        let parent = crate::scoped_layer_key(path, "instance");
        let mask = crate::scoped_mask_key(&parent);
        for name in ["mask", "content", "m0:", "", "4:mask", "m999:fake"] {
            assert_ne!(mask, crate::scoped_layer_key(&parent, name));
        }
        assert_ne!(mask, crate::scoped_mask_key(&format!("{parent}x")));
    }
}
