//! Morph endpoints and the preserved hole are checked through actual rendered pixels.
use rve_project::style::{RecipeRequest, compile, parse_definition};
use rve_render::Renderer;
use rve_scene::{Content, Scene};
use std::path::Path;

fn static_mark(scene: &Scene, target: bool) -> Scene {
    let mut control = scene.clone();
    let Content::Vector { shape } = &mut control.layers[0].content else {
        panic!("expected mark vector");
    };
    let morph = shape.morph.take().unwrap();
    if target {
        shape.source = morph.target;
    }
    control
}

#[test]
fn two_contour_morph_keeps_endpoints_hole_and_repeatable_intermediate_frames() {
    let definition = parse_definition(include_bytes!(
        "../../../presets/recipes/morph-mark-v1.json"
    ))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/morph-mark");
    let mut themes = Vec::new();
    for bytes in [
        include_bytes!("../../../examples/morph-mark/tide.request.json").as_slice(),
        include_bytes!("../../../examples/morph-mark/ember.request.json").as_slice(),
    ] {
        let request: RecipeRequest = serde_json::from_slice(bytes).unwrap();
        let scene = compile(&definition, &request).unwrap().scene;
        let mut renderer = Renderer::new(&scene, &root).unwrap();
        let source = static_mark(&scene, false);
        let target = static_mark(&scene, true);
        let mut source_renderer = Renderer::new(&source, &root).unwrap();
        let mut target_renderer = Renderer::new(&target, &root).unwrap();
        // Endpoint geometry is exact, independent of other layers' clock-dependent state.
        for frame in [0, 47] {
            assert_eq!(
                renderer.render(&scene, frame).unwrap(),
                source_renderer.render(&source, frame).unwrap()
            );
        }
        assert_eq!(
            renderer.render(&scene, 23).unwrap(),
            target_renderer.render(&target, 23).unwrap()
        );
        let intermediate = renderer.render(&scene, 12).unwrap();
        assert_ne!(intermediate, source_renderer.render(&source, 12).unwrap());
        assert_ne!(intermediate, target_renderer.render(&target, 12).unwrap());
        assert_eq!(renderer.render(&scene, 12).unwrap(), intermediate);
        let scale = request.parameters["mark_scale"];
        let center = ((54.0 + 75.0 * scale) as usize * scene.width as usize
            + (37.0 + 75.0 * scale) as usize)
            * 4;
        let mut empty_mark = scene.clone();
        empty_mark.layers.remove(0);
        let background = Renderer::new(&empty_mark, &root)
            .unwrap()
            .render(&empty_mark, 12)
            .unwrap();
        assert_eq!(
            &intermediate.rgba[center..center + 4],
            &background.rgba[center..center + 4]
        );
        // An incompatible path must fail admission rather than guessing correspondence.
        let mut invalid = scene.clone();
        let Content::Vector { shape } = &mut invalid.layers[0].content else {
            unreachable!()
        };
        let rve_scene::vector::VectorSource::SvgPath { path_id, .. } =
            &mut shape.morph.as_mut().unwrap().target
        else {
            unreachable!()
        };
        *path_id = "triangle".into();
        assert!(
            Renderer::new(&invalid, &root)
                .and_then(|mut renderer| renderer.render(&invalid, 12))
                .is_err()
        );
        themes.push(intermediate);
        let mut invalid = request;
        invalid.timeline.events.remove("phase_peak");
        assert!(compile(&definition, &invalid).is_err());
    }
    assert_ne!(themes[0], themes[1]);
}
