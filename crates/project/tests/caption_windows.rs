//! Independent timing and raster checks for variable-count caption preparation.
use rve_project::style::{CaptionSequenceLayout, RecipeRequest, compile, prepare_caption_sequence};
use rve_render::Renderer;
use serde_json::json;
use std::path::Path;

fn layout() -> CaptionSequenceLayout {
    serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.layout.json"
    ))
    .unwrap()
}
fn request() -> RecipeRequest {
    serde_json::from_slice(include_bytes!(
        "../../../examples/caption-sequence/windows.request.json"
    ))
    .unwrap()
}

#[test]
fn independent_windows_obey_authored_timing_and_panel_geometry() {
    let layout = layout();
    let request = request();
    let definition = prepare_caption_sequence(&layout).unwrap();
    let value = serde_json::to_value(&definition).unwrap();
    assert_eq!(value["nodes"].as_array().unwrap().len(), 4);
    let scene = compile(&definition, &request).unwrap().scene;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/caption-sequence");
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    let blank = renderer.render(&scene, 0).unwrap();
    let mut images = Vec::new();
    for (i, prefix) in ["a", "b", "c", "d"].into_iter().enumerate() {
        let start = request.timeline.events[&format!("{prefix}_in")];
        let settle = request.timeline.events[&format!("{prefix}_settle")];
        let end = request.timeline.events[&format!("{prefix}_end")];
        assert_eq!(scene.layers[i].start_frame, start);
        assert_eq!(scene.layers[i].end_frame, Some(end));
        assert_eq!(renderer.render(&scene, start).unwrap(), blank);
        assert_eq!(renderer.render(&scene, end).unwrap(), blank);
        let visible = renderer.render(&scene, settle).unwrap();
        assert_ne!(visible, blank);
        // All differing pixels must lie within the authored panel at its settled pose.
        // A one-pixel filtering allowance covers antialiasing at the rectangle edge.
        for (pixel, (a, b)) in visible
            .rgba
            .chunks_exact(4)
            .zip(blank.rgba.chunks_exact(4))
            .enumerate()
        {
            if a != b {
                let x = pixel % 640;
                let y = pixel / 640;
                assert!(
                    (50..=590).contains(&x) && (233..=314).contains(&y),
                    "{x},{y}"
                );
            }
        }
        images.push(visible.rgba);
    }
    assert!(images.windows(2).all(|pair| pair[0] != pair[1]));
    let mut bad = request;
    bad.timeline.events.insert("b_out".into(), 31);
    assert!(compile(&definition, &bad).is_err());
}

#[test]
fn bounds_identifiers_counts_and_missing_inputs_are_rejected() {
    let valid = layout();
    for count in [0, 17] {
        let mut l = valid.clone();
        l.captions = (0..count).map(|_| valid.captions[0].clone()).collect();
        assert!(prepare_caption_sequence(&l).is_err());
    }
    let mut l = valid.clone();
    l.captions[1].role = l.captions[0].role.clone();
    assert!(prepare_caption_sequence(&l).is_err());
    let mut l = valid.clone();
    l.font_size = f64::NAN;
    assert!(prepare_caption_sequence(&l).is_err());
    let mut l = valid.clone();
    l.captions = (0..16)
        .map(|i| {
            let mut c = valid.captions[0].clone();
            c.role = format!("caption_{i}");
            c
        })
        .collect();
    // The admitted upper count compiles even when windows intentionally overlap.
    assert_eq!(
        compile(&prepare_caption_sequence(&l).unwrap(), &request())
            .unwrap()
            .scene
            .layers
            .len(),
        16
    );
    for field in [
        "width",
        "height",
        "font_size",
        "padding_x",
        "y",
        "entrance_distance",
    ] {
        let mut value = serde_json::to_value(&valid).unwrap();
        value[field] = json!(
            if field == "width" || field == "height" || field == "font_size" {
                0.0
            } else {
                1.0
            }
        );
        assert!(prepare_caption_sequence(&serde_json::from_value(value).unwrap()).is_err());
    }
    let definition = prepare_caption_sequence(&valid).unwrap();
    let mut r = request();
    r.content.text.remove("c");
    assert!(compile(&definition, &r).is_err());
    let mut r = request();
    r.timeline.events.remove("d_settle");
    assert!(compile(&definition, &r).is_err());
    // One entry is also valid and requires no placeholder captions.
    let mut l = valid;
    l.captions.truncate(1);
    assert_eq!(
        compile(&prepare_caption_sequence(&l).unwrap(), &request())
            .unwrap()
            .scene
            .layers
            .len(),
        1
    );
}
