//! Independent frame-window and linear-light source-over checks for authored shots.
use rve_project::style::{RecipeRequest, StoryboardLayout, compile, prepare_storyboard};
use rve_render::Renderer;
use std::path::Path;

fn layout() -> StoryboardLayout {
    serde_json::from_slice(include_bytes!(
        "../../../examples/collage-recipes/storyboard.layout.json"
    ))
    .unwrap()
}
fn request() -> RecipeRequest {
    serde_json::from_slice(include_bytes!(
        "../../../examples/collage-recipes/storyboard.request.json"
    ))
    .unwrap()
}
fn code(linear: f64) -> u8 {
    // Independent analytic output transfer for the matte pixel, away from text/images.
    let encoded = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

#[test]
fn shots_keep_windows_fades_and_authored_overlap_compositing() {
    let definition = prepare_storyboard(&layout()).unwrap();
    let r = request();
    let scene = compile(&definition, &r).unwrap().scene;
    assert_eq!(scene.layers.len(), 3);
    for (i, (start, end)) in [(0, 24), (20, 44), (40, 60)].into_iter().enumerate() {
        assert_eq!(
            (scene.layers[i].start_frame, scene.layers[i].end_frame),
            (start, Some(end))
        );
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/collage-recipes");
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    for (frame, linear) in [
        (0, [0.0, 0.0, 0.0]),
        (2, [0.5, 0.0, 0.0]),
        (4, [1.0, 0.0, 0.0]),
        (22, [1.0 / 6.0, 0.0, 0.5]),
        (24, [0.0, 0.0, 1.0]),
        (44, [0.0, 1.0, 0.0]),
        (60, [0.0, 0.0, 0.0]),
    ] {
        let rendered = renderer.render(&scene, frame).unwrap();
        let pixel = &rendered.rgba[(100 * 640 + 600) * 4..(100 * 640 + 600) * 4 + 4];
        for channel in 0..3 {
            assert!(
                pixel[channel].abs_diff(code(linear[channel])) <= 1,
                "frame {frame}: {pixel:?}"
            );
        }
        assert_eq!(pixel[3], 255);
    }
    // The same shot's image and caption are visible, rather than only its matte.
    let first = renderer.render(&scene, 4).unwrap();
    let second = renderer.render(&scene, 24).unwrap();
    assert_ne!(first.rgba, second.rgba);
    let differs_from_matte = |x0: usize, x1: usize, y0: usize, y1: usize| {
        (y0..y1).any(|y| {
            (x0..x1).any(|x| first.rgba[(y * 640 + x) * 4..(y * 640 + x) * 4 + 3] != [255, 0, 0])
        })
    };
    assert!(differs_from_matte(64, 320, 28, 208), "missing image pixels");
    assert!(
        differs_from_matte(64, 576, 270, 350),
        "missing caption pixels"
    );
    let mut bad = r;
    bad.timeline.events.insert("b_enter".into(), 19);
    assert!(compile(&definition, &bad).is_err());
}

#[test]
fn counts_geometry_identifiers_and_missing_inputs_are_rejected() {
    let valid = layout();
    for count in [1, 16] {
        let mut l = valid.clone();
        l.shots = (0..count)
            .map(|i| {
                let mut s = valid.shots[0].clone();
                s.role = format!("shot_{i}");
                s
            })
            .collect();
        assert_eq!(
            compile(&prepare_storyboard(&l).unwrap(), &request())
                .unwrap()
                .scene
                .layers
                .len(),
            count
        );
    }
    for count in [0, 17] {
        let mut l = valid.clone();
        l.shots = vec![valid.shots[0].clone(); count];
        assert!(prepare_storyboard(&l).is_err());
    }
    let mut l = valid.clone();
    l.shots[1].role = l.shots[0].role.clone();
    assert!(prepare_storyboard(&l).is_err());
    let mut l = valid.clone();
    l.image[0] = f64::NAN;
    assert!(prepare_storyboard(&l).is_err());
    let mut l = valid.clone();
    l.image[2] = 0.0;
    assert!(prepare_storyboard(&l).is_err());
    let mut l = valid.clone();
    l.caption[0] = 0.9;
    assert!(prepare_storyboard(&l).is_err());
    let mut l = valid.clone();
    l.shots[0].end_event = l.shots[0].start_event.clone();
    assert!(prepare_storyboard(&l).is_err());
    let definition = prepare_storyboard(&valid).unwrap();
    let mut r = request();
    r.content.text.remove("change");
    assert!(compile(&definition, &r).is_err());
    let mut r = request();
    r.assets.remove(1);
    assert!(compile(&definition, &r).is_err());
}
