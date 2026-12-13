//! Reusable diffuse-light and glass composition exercised through real CPU pixels.
use rve_project::style::{RecipeRequest, compile, parse_definition};
use rve_render::Renderer;
use std::path::Path;

#[test]
fn themed_light_motion_and_backdrop_are_observable_and_repeatable() {
    let definition = parse_definition(include_bytes!(
        "../../../presets/recipes/aurora-glass-v1.json"
    ))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/aurora-glass");
    let mut themes = Vec::new();
    for bytes in [
        include_bytes!("../../../examples/aurora-glass/north.request.json").as_slice(),
        include_bytes!("../../../examples/aurora-glass/dusk.request.json").as_slice(),
    ] {
        let request: RecipeRequest = serde_json::from_slice(bytes).unwrap();
        let result = compile(&definition, &request).unwrap();
        assert_eq!(result.scene.layers.len(), 7);
        let mut renderer = Renderer::new(&result.scene, &root).unwrap();
        let beginning = renderer.render(&result.scene, 0).unwrap();
        let moving = renderer.render(&result.scene, 12).unwrap();
        assert_ne!(beginning, moving);
        assert_eq!(renderer.render(&result.scene, 12).unwrap(), moving);
        // Remove the actual material while retaining the authored translucent panel.
        let mut control = result.scene.clone();
        assert!(control.layers[3].backdrop.take().is_some());
        let without = Renderer::new(&control, &root)
            .unwrap()
            .render(&control, 12)
            .unwrap();
        assert_ne!(without, moving);
        themes.push(moving);
        let mut invalid = request;
        invalid.timeline.events.remove("flow_turn");
        assert!(compile(&definition, &invalid).is_err());
    }
    assert_ne!(themes[0], themes[1]);
}
