//! Root audio time, one-read exposure preparation and provider admission.
use super::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Provider {
    signature: blake3::Hash,
    calls: Arc<AtomicUsize>,
    window: u32,
    invalid: bool,
}
impl AudioEnvelopeProvider for Provider {
    fn identity(&self) -> blake3::Hash {
        blake3::hash(b"audio-driver-test-provider")
    }
    fn scene_signature(&self) -> blake3::Hash {
        self.signature
    }
    fn resident_bytes(&self) -> u64 {
        64
    }
    fn window_samples(&self) -> u32 {
        self.window
    }
    fn measure(&self) -> rve_scene::AudioEnvelopeMeasure {
        rve_scene::AudioEnvelopeMeasure::Peak
    }
    fn sample_frame(
        &self,
        _: rve_scene::FrameRate,
        sample: rve_scene::FrameSample,
    ) -> Result<f32, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.invalid {
            Ok(f32::NAN)
        } else {
            Ok(
                (sample.whole() as f32 + sample.numerator() as f32 / sample.denominator() as f32)
                    / 2.0,
            )
        }
    }
}

fn driver() -> Value {
    json!({"property":"x","measure":"peak","window_samples":100,"gain":8.0,"bias":0.0,"min":0.0,"max":12.0})
}
fn scene(layers: Vec<Value>, compositions: Vec<Value>) -> Scene {
    serde_json::from_value(json!({"schema_version":16,"name":"audio driver","width":16,"height":8,
        "fps":{"numerator":10,"denominator":1},"duration_frames":4,"background":[0,0,0,0],"fonts":[],
        "audio":{"sample_rate":1000,"channels":1,"assets":[],"tracks":[],"word_cues":[]},
        "layers":layers,"compositions":compositions})).unwrap()
}
fn rectangle(id: &str, y: f32) -> Value {
    json!({"id":id,"content":{"type":"rect","width":2.0,"height":2.0},"color":[0,1,0,1],
        "transform":{"y":y},"audio_driver":driver()})
}
fn inputs(scene: &Scene, calls: Arc<AtomicUsize>, window: u32, invalid: bool) -> RendererInputs {
    RendererInputs {
        audio_envelope: Some(Arc::new(Provider {
            signature: audio_scene_signature(scene).unwrap(),
            calls,
            window,
            invalid,
        })),
        ..Default::default()
    }
}
fn pixel(frame: &Frame, x: usize, y: usize) -> &[u8] {
    let offset = (y * frame.width as usize + x) * 4;
    &frame.rgba[offset..offset + 4]
}

#[test]
fn one_root_sample_drives_multiple_layers_and_rejects_changed_audio() {
    let scene = scene(vec![rectangle("a", 0.0), rectangle("b", 4.0)], vec![]);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        inputs(&scene, calls.clone(), 100, false),
        Backend::Cpu,
    )
    .unwrap();
    let prepared = renderer.prepare_frame(&scene, 1).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    let frame = renderer.render_prepared(&scene, &prepared).unwrap();
    assert_eq!(pixel(&frame, 4, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 4, 4), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 0]);
    let mut changed = scene.clone();
    changed.audio.as_mut().unwrap().sample_rate = 2000;
    assert!(renderer.prepare_frame(&changed, 1).is_err());
}

#[test]
fn missing_mismatched_or_nonfinite_provider_fails_before_render() {
    let scene = scene(vec![rectangle("a", 0.0)], vec![]);
    assert!(Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).is_err());
    assert!(
        Renderer::new_with_inputs(
            &scene,
            inputs(&scene, Arc::new(AtomicUsize::new(0)), 101, false),
            Backend::Cpu
        )
        .is_err()
    );
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        inputs(&scene, Arc::new(AtomicUsize::new(0)), 100, true),
        Backend::Cpu,
    )
    .unwrap();
    assert!(renderer.prepare_frame(&scene, 0).is_err());
}

#[test]
fn every_driven_property_matches_the_equivalent_static_transform() {
    for (property, value) in [
        ("x", 2.0),
        ("y", 2.0),
        ("scale_x", 2.0),
        ("scale_y", 2.0),
        ("rotation_degrees", 90.0),
        ("opacity", 0.5),
    ] {
        let mut driven_layer = rectangle("a", 0.0);
        driven_layer["transform"] = json!({"x":6.0,"y":4.0});
        driven_layer["audio_driver"] = json!({"property":property,"measure":"peak","window_samples":100,
            "gain":0.0,"bias":value,"min":0.0,"max":if property == "opacity" { 1.0 } else { 100.0 }});
        let driven = scene(vec![driven_layer.clone()], vec![]);
        driven_layer.as_object_mut().unwrap().remove("audio_driver");
        driven_layer["transform"][property] = json!(value);
        let reference = scene(vec![driven_layer], vec![]);
        let mut actual = Renderer::new_with_inputs(
            &driven,
            inputs(&driven, Arc::new(AtomicUsize::new(0)), 100, false),
            Backend::Cpu,
        )
        .unwrap();
        let mut expected =
            Renderer::new_with_inputs(&reference, RendererInputs::default(), Backend::Cpu).unwrap();
        assert_eq!(
            actual.render(&driven, 0).unwrap().rgba,
            expected.render(&reference, 0).unwrap().rgba,
            "property {property}"
        );
    }
}

#[test]
fn nested_reverse_timeline_keeps_audio_on_root_clock() {
    let child = json!({"id":"child","width":16,"height":8,"duration_frames":4,
        "background":[0,0,0,0],"layers":[rectangle("driven",0.0)]});
    let parent = json!({"id":"parent","content":{"type":"composition","composition":"child"},"color":[1,1,1,1],
        "timeline":{"stages":[{"stagger_index":0,"mapping":{"start_frame":0,"delay_frames":0,
        "stagger_frames":0,"duration_frames":4,"iterations":null,"direction":"reverse"}}]}});
    let scene = scene(vec![parent], vec![child]);
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        inputs(&scene, Arc::new(AtomicUsize::new(0)), 100, false),
        Backend::Cpu,
    )
    .unwrap();
    let first = renderer.render(&scene, 0).unwrap();
    let last = renderer.render(&scene, 3).unwrap();
    assert_eq!(pixel(&first, 0, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&last, 12, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&last, 0, 0), [0, 0, 0, 0]);
}

#[test]
fn audio_driven_source_does_not_move_its_owner_space_mask() {
    let mut layer = rectangle("masked", 0.0);
    layer["mask"] = json!({"content":{"type":"rect","width":5.0,"height":2.0}});
    let scene = scene(vec![layer], vec![]);
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        inputs(&scene, Arc::new(AtomicUsize::new(0)), 100, false),
        Backend::Cpu,
    )
    .unwrap();
    let frame = renderer.render(&scene, 1).unwrap();
    // Source moves to x=4, while the unanimated owner-space mask still ends at x=5.
    assert_eq!(pixel(&frame, 4, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 5, 0), [0, 0, 0, 0]);
}

#[test]
fn shutter_samples_read_audio_once_per_root_subframe() {
    let mut wire = serde_json::to_value(scene(
        vec![rectangle("a", 0.0), rectangle("b", 4.0)],
        vec![],
    ))
    .unwrap();
    wire["output"] = json!({"temporal":{"type":"motion_blur","samples":4,"shutter":{"numerator":1,"denominator":1}}});
    let scene: Scene = serde_json::from_value(wire).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut renderer = Renderer::new_with_inputs(
        &scene,
        inputs(&scene, calls.clone(), 100, false),
        Backend::Cpu,
    )
    .unwrap();
    let prepared = renderer.prepare_frame(&scene, 1).unwrap();
    assert_eq!(prepared.samples().len(), 4);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    let graph = crate::graph::RenderGraph::for_frame(&scene, 1).unwrap();
    graph.validate().unwrap();
    for index in 0..4 {
        let sample = graph
            .passes
            .iter()
            .position(|pass| {
                pass.sample_index == index
                    && pass.kind == crate::graph::PassKind::AudioEnvelopeSample
            })
            .unwrap();
        let placement = graph
            .passes
            .iter()
            .position(|pass| {
                pass.sample_index == index
                    && pass.kind == crate::graph::PassKind::AudioDriverPlacement
            })
            .unwrap();
        assert!(graph.passes[placement].dependencies.contains(&sample));
    }
    let frame = renderer.render_prepared(&scene, &prepared).unwrap();
    assert!(
        frame
            .rgba
            .chunks_exact(4)
            .any(|pixel| pixel[3] > 0 && pixel[3] < 255)
    );
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_and_cpu_use_the_same_audio_driven_placement() {
    let scene = scene(vec![rectangle("a", 0.0)], vec![]);
    let make = |backend| {
        Renderer::new_with_inputs(
            &scene,
            inputs(&scene, Arc::new(AtomicUsize::new(0)), 100, false),
            backend,
        )
        .unwrap()
        .render(&scene, 1)
        .unwrap()
    };
    let cpu = make(Backend::Cpu);
    let gpu = make(Backend::Gpu);
    for x in [0, 4, 5, 8] {
        for (a, b) in pixel(&cpu, x, 0).iter().zip(pixel(&gpu, x, 0)) {
            assert!(a.abs_diff(*b) <= 1, "CPU and GPU differ at x={x}");
        }
    }
}
