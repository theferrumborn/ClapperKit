//! Caption timing is checked through compiled scenes and actual frame pixels.
use rve_project::style::{RecipeRequest, compile, parse_definition};
use rve_render::Renderer;
use std::path::Path;

#[test]
fn caption_windows_compile_and_render_with_independent_request_timing() {
    let definition = parse_definition(include_bytes!(
        "../../../presets/recipes/caption-sequence-v1.json"
    ))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/caption-sequence");
    let mut outputs = Vec::new();
    for bytes in [
        include_bytes!("../../../examples/caption-sequence/harbor.request.json").as_slice(),
        include_bytes!("../../../examples/caption-sequence/orbit.request.json").as_slice(),
    ] {
        let request: RecipeRequest = serde_json::from_slice(bytes).unwrap();
        let result = compile(&definition, &request).unwrap();
        assert_eq!(result.scene.layers.len(), 3);
        let mut renderer = Renderer::new(&result.scene, &root).unwrap();
        let blank = renderer.render(&result.scene, 0).unwrap();
        for (index, role) in ["one", "two", "three"].into_iter().enumerate() {
            let start = request.timeline.events[&format!("{role}_in")];
            let settle = request.timeline.events[&format!("{role}_settle")];
            let end = request.timeline.events[&format!("{role}_end")];
            assert_eq!(result.scene.layers[index].start_frame, start);
            assert_eq!(result.scene.layers[index].end_frame, Some(end));
            // Each window is transparent on entry and absent at its exclusive endpoint.
            assert_eq!(renderer.render(&result.scene, start).unwrap(), blank);
            assert_eq!(renderer.render(&result.scene, end).unwrap(), blank);
            let visible = renderer.render(&result.scene, settle).unwrap();
            assert_ne!(visible, blank);
            assert_eq!(renderer.render(&result.scene, settle).unwrap(), visible);
            outputs.push(visible.rgba);
        }
        let mut bad = request.clone();
        bad.timeline.events.remove("two_settle");
        assert!(compile(&definition, &bad).is_err());
        let mut bad = request;
        bad.timeline.events.insert("one_out".into(), 1);
        assert!(compile(&definition, &bad).is_err());
    }
    assert_ne!(outputs[0], outputs[3]);
}
