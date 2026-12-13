//! Captured PNG aspect and actual CPU paint remain inside the authored local box.
use rve_project::{
    Project,
    image_box::{prepare_static_image_box_for_owner, prepare_static_svg_box_for_owner},
    text_box::TextBoxAlign,
};
use rve_render::{Backend, Frame, Renderer};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);

fn svg_project(svg: &str) -> Project {
    let project = project();
    let mut scene = serde_json::to_value(&project.scene).unwrap();
    scene["assets"][0]["kind"] = json!("svg");
    scene["assets"][0]["path"] = json!("source.svg");
    scene["layers"][0]["content"]["type"] = json!("svg");
    fs::write(project.root.join("source.svg"), svg).unwrap();
    fs::write(
        project.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    Project::open(&project.root.join("scene.json")).unwrap()
}

#[test]
fn svg_fractional_viewport_preserves_aspect_and_captured_cpu_paint() {
    let project = svg_project(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="8.5" height="4.25" viewBox="0 0 8.5 4.25"><path d="M0 0H8.5V4.25H0Z" fill="#2878c8"/></svg>"##,
    );
    fs::remove_file(project.root.join("source.svg")).unwrap();
    let fitted = prepare_static_svg_box_for_owner(
        &project,
        None,
        "photo",
        [10.0, 10.0, 60.0, 60.0],
        [TextBoxAlign::Center; 2],
    )
    .unwrap();
    assert_eq!(fitted.source_viewport, [8.5, 4.25]);
    assert_eq!(fitted.fitted_rectangle, [10.0, 25.0, 60.0, 30.0]);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut painted = 0;
    for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            assert!((10..70).contains(&(index % 100)) && (25..55).contains(&(index / 100)));
        }
    }
    assert_eq!(painted, 60 * 30);
    fs::remove_dir_all(project.root).unwrap();
}

#[test]
fn svg_percent_defaults_follow_admitted_parser_and_unsupported_sources_reject() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" viewBox="0 0 30 10"><rect width="30" height="10"/></svg>"#;
    let mut project = svg_project(svg);
    let viewport = rve_graphics::prepare_svg_raster(svg.as_bytes(), 1, 1, &Default::default())
        .unwrap()
        .source_viewport_size();
    let fitted = prepare_static_svg_box_for_owner(
        &project,
        None,
        "photo",
        [0.0, 0.0, 60.0, 60.0],
        [TextBoxAlign::Start; 2],
    )
    .unwrap();
    // Percentage/default sizing is supplied by the rendering parser, rather
    // than a separate interpretation of root XML attributes in the editor.
    assert_eq!(fitted.source_viewport, viewport);
    assert!(
        (fitted.fitted_rectangle[2] / fitted.fitted_rectangle[3] - viewport[0] / viewport[1]).abs()
            < 1e-12
    );
    assert!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "photo",
            [0.0, 0.0, 60.0, 60.0],
            [TextBoxAlign::Start; 2]
        )
        .is_err()
    );
    let defaults = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 10"><rect width="30" height="10"/></svg>"#;
    let default_project = svg_project(defaults);
    let default_viewport =
        rve_graphics::prepare_svg_raster(defaults.as_bytes(), 1, 1, &Default::default())
            .unwrap()
            .source_viewport_size();
    let default_fitted = prepare_static_svg_box_for_owner(
        &default_project,
        None,
        "photo",
        [0.0, 0.0, 60.0, 60.0],
        [TextBoxAlign::Start; 2],
    )
    .unwrap();
    assert_eq!(default_fitted.source_viewport, default_viewport);
    fs::remove_dir_all(default_project.root).unwrap();
    for invalid in [
        r#"<svg xmlns="http://www.w3.org/2000/svg"><script>bad()</script></svg>"#,
        r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://invalid.example/remote.png" width="1" height="1"/></svg>"#,
        "<svg",
    ] {
        project
            .render_inputs
            .asset_bytes
            .insert("photo".into(), invalid.as_bytes().into());
        assert!(
            prepare_static_svg_box_for_owner(
                &project,
                None,
                "photo",
                [0.0, 0.0, 60.0, 60.0],
                [TextBoxAlign::Start; 2]
            )
            .is_err()
        );
    }
    fs::remove_dir_all(project.root).unwrap();
}

fn project() -> Project {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "image-box-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
    fs::create_dir_all(&root).unwrap();
    Frame {
        width: 8,
        height: 4,
        rgba: [40, 120, 200, 255].repeat(32),
    }
    .save_png(root.join("source.png"))
    .unwrap();
    let scene = json!({"schema_version":20,"name":"image fit","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"photo","kind":"png","path":"source.png"}],
        "layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":"image","asset":"photo","width":5,"height":19}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    Project::open(&root.join("scene.json")).unwrap()
}

#[test]
fn indexed_fit_preserves_palette_cycle_and_captured_cpu_paint() {
    let initial = project();
    // Reuse an actual indexed asset with transparent pixels and a cycling palette.
    fs::write(
        initial.root.join("source.png"),
        include_bytes!("../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"),
    )
    .unwrap();
    let mut scene = serde_json::to_value(&initial.scene).unwrap();
    scene["layers"][0]["content"] = json!({"type":"indexed_image","asset":"photo",
        "width":5,"height":19,"palette":{"type":"embedded","cycle":{
        "start":2,"length":4,"rate_hz":{"numerator":30,"denominator":1},
        "phase_offset":0,"direction":"forward","clock":"owner"}}});
    fs::write(
        initial.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    let project = Project::open(&initial.root.join("scene.json")).unwrap();
    fs::remove_file(project.root.join("source.png")).unwrap();
    let fitted = prepare_static_image_box_for_owner(
        &project,
        None,
        "photo",
        [10.0, 10.0, 60.0, 40.0],
        [TextBoxAlign::Center; 2],
    )
    .unwrap();
    assert_eq!(fitted.source_size, [32, 32]);
    // The receipt identifies the same captured bytes even after the source file is removed.
    assert_eq!(
        fitted.source_blake3,
        blake3::hash(include_bytes!(
            "../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"
        ))
        .to_hex()
        .to_string()
    );
    assert_eq!(fitted.fitted_rectangle, [20.0, 10.0, 40.0, 40.0]);
    let actual = serde_json::to_value(&fitted.scene).unwrap();
    assert_eq!(
        actual["layers"][0]["content"]["palette"],
        scene["layers"][0]["content"]["palette"]
    );
    assert_eq!(actual["layers"][0]["content"]["type"], "indexed_image");
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let first = renderer.render(&fitted.scene, 0).unwrap();
    let second = renderer.render(&fitted.scene, 1).unwrap();
    assert!(
        first.rgba != second.rgba,
        "palette cycle must change the image"
    );
    let mut painted = 0;
    for (index, pixel) in first.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            assert!((20..60).contains(&(index % 100)) && (10..50).contains(&(index / 100)));
        }
    }
    assert!(painted > 0);
    fs::remove_dir_all(project.root).unwrap();
}

#[test]
fn indexed_fit_rejects_nonindexed_captured_png_without_mutation() {
    let initial = project();
    let mut scene = serde_json::to_value(&initial.scene).unwrap();
    scene["layers"][0]["content"] = json!({"type":"indexed_image","asset":"photo",
        "width":5,"height":19});
    fs::write(
        initial.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    let project = Project::open(&initial.root.join("scene.json")).unwrap();
    let before = serde_json::to_vec(&project.scene).unwrap();
    // An RGBA PNG is not a valid source for indexed-image placement.
    assert!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "photo",
            [10.0, 10.0, 60.0, 40.0],
            [TextBoxAlign::Center; 2],
        )
        .is_err()
    );
    assert_eq!(serde_json::to_vec(&project.scene).unwrap(), before);
    fs::remove_dir_all(project.root).unwrap();
}

#[test]
fn indexed_fit_preserves_override_palette_in_rendered_output() {
    let initial = project();
    fs::write(
        initial.root.join("source.png"),
        include_bytes!("../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"),
    )
    .unwrap();
    let mut scene = serde_json::to_value(&initial.scene).unwrap();
    // Nine entries cover the fixture's indices, including its original transparent index.
    let colors = vec![[255_u8, 0, 0, 255]; 9];
    let palette = json!({"type":"override","palette":{"colors":colors}});
    scene["layers"][0]["content"] = json!({"type":"indexed_image","asset":"photo",
        "width":5,"height":19,"palette":palette});
    fs::write(
        initial.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    let project = Project::open(&initial.root.join("scene.json")).unwrap();
    let fitted = prepare_static_image_box_for_owner(
        &project,
        None,
        "photo",
        [10.0, 10.0, 60.0, 40.0],
        [TextBoxAlign::Center; 2],
    )
    .unwrap();
    let saved = serde_json::to_value(&fitted.scene).unwrap();
    assert_eq!(saved["layers"][0]["content"]["palette"], palette);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let pixel = |x: usize, y: usize| &frame.rgba[(y * 100 + x) * 4..][..4];
    assert_eq!(pixel(40, 30), &[255, 0, 0, 255]);
    assert_eq!(pixel(5, 5), &[0, 0, 0, 0]);
    fs::remove_dir_all(project.root).unwrap();
}

#[test]
fn indexed_fit_rejects_palette_that_cannot_cover_source_indices() {
    let initial = project();
    fs::write(
        initial.root.join("source.png"),
        include_bytes!("../../../examples/pixel-workshop/assets/alternate-rover-0-pose-0.png"),
    )
    .unwrap();
    let mut scene = serde_json::to_value(&initial.scene).unwrap();
    // The fixture includes index 8, beyond this structurally valid two-color palette.
    scene["layers"][0]["content"] = json!({"type":"indexed_image","asset":"photo",
        "width":5,"height":19,"palette":{"type":"override","palette":{
        "colors":[[0,0,0,0],[255,0,0,255]]}}});
    fs::write(
        initial.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    let project = Project::open(&initial.root.join("scene.json")).unwrap();
    let before = serde_json::to_vec(&project.scene).unwrap();
    let error = prepare_static_image_box_for_owner(
        &project,
        None,
        "photo",
        [10.0, 10.0, 60.0, 40.0],
        [TextBoxAlign::Center; 2],
    )
    .err()
    .expect("undersized palette must be rejected");
    assert!(error.to_string().contains("override palette length"));
    assert_eq!(serde_json::to_vec(&project.scene).unwrap(), before);
    // The embedded cycle must also fit the source palette's actual entry count.
    scene["layers"][0]["content"]["palette"] = json!({"type":"embedded","cycle":{
        "start":8,"length":2,"rate_hz":{"numerator":30,"denominator":1},
        "phase_offset":0,"direction":"forward","clock":"owner"}});
    fs::write(
        initial.root.join("scene.json"),
        serde_json::to_vec(&scene).unwrap(),
    )
    .unwrap();
    let invalid_cycle = Project::open(&initial.root.join("scene.json")).unwrap();
    let error = prepare_static_image_box_for_owner(
        &invalid_cycle,
        None,
        "photo",
        [10.0, 10.0, 60.0, 40.0],
        [TextBoxAlign::Center; 2],
    )
    .err()
    .expect("cycle beyond embedded palette must be rejected");
    assert!(error.to_string().contains("cycle exceeds source palette"));
    fs::remove_dir_all(project.root).unwrap();
}

#[test]
fn captured_source_aspect_and_alignment_bound_cpu_paint_after_file_removal() {
    let project = project();
    let original = project.scene.clone();
    fs::remove_file(project.root.join("source.png")).unwrap();
    let fitted = prepare_static_image_box_for_owner(
        &project,
        None,
        "photo",
        [10.0, 10.0, 60.0, 60.0],
        [TextBoxAlign::Center; 2],
    )
    .unwrap();
    assert_eq!(fitted.source_size, [8, 4]);
    assert_eq!(
        fitted.source_blake3,
        blake3::hash(&project.render_inputs.asset_bytes["photo"])
            .to_hex()
            .to_string()
    );
    assert_eq!(fitted.fitted_rectangle, [10.0, 25.0, 60.0, 30.0]);
    assert_eq!(project.scene, original);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut painted = 0;
    for (i, pixel) in frame.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            assert!((10..70).contains(&(i % 100)) && (25..55).contains(&(i / 100)));
        }
    }
    assert_eq!(painted, 60 * 30);
    assert_eq!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "photo",
            [10.0, 10.0, 20.0, 60.0],
            [TextBoxAlign::End; 2]
        )
        .unwrap()
        .fitted_rectangle,
        [10.0, 60.0, 20.0, 10.0]
    );
    fs::remove_dir_all(&project.root).unwrap();
}

#[test]
fn invalid_box_and_modified_geometry_reject_without_editing_scene() {
    let mut project = project();
    assert!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "photo",
            [90.0, 0.0, 20.0, 20.0],
            [TextBoxAlign::Start; 2]
        )
        .is_err()
    );
    assert!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "missing",
            [0.0, 0.0, 20.0, 20.0],
            [TextBoxAlign::Start; 2]
        )
        .is_err()
    );
    project.scene.layers[0].transform.rotation_degrees = 10.0;
    assert!(
        prepare_static_image_box_for_owner(
            &project,
            None,
            "photo",
            [0.0, 0.0, 20.0, 20.0],
            [TextBoxAlign::Start; 2]
        )
        .is_err()
    );
    fs::remove_dir_all(&project.root).unwrap();
}

#[test]
fn shared_definition_fit_changes_both_instances_in_local_coordinates() {
    let mut project = project();
    let mut scene = serde_json::to_value(&project.scene).unwrap();
    let image = scene["layers"][0].clone();
    scene["layers"] = json!([
        {"id":"left","color":[1,1,1,1],"content":{"type":"composition","composition":"card"}},
        {"id":"right","color":[1,1,1,1],"content":{"type":"composition","composition":"card"},"transform":{"x":50}}
    ]);
    scene["compositions"] = json!([{ "id":"card","width":50,"height":40,
        "duration_frames":2,"background":[0,0,0,0],"layers":[image]}]);
    project.scene = rve_scene::parse_scene_bytes(&serde_json::to_vec(&scene).unwrap()).unwrap();
    let before = project.scene.clone();
    let fitted = prepare_static_image_box_for_owner(
        &project,
        Some("card"),
        "photo",
        [5.0, 5.0, 40.0, 30.0],
        [TextBoxAlign::Start; 2],
    )
    .unwrap();
    assert_eq!(fitted.scene.layers, before.layers);
    assert_eq!(fitted.fitted_rectangle, [5.0, 5.0, 40.0, 20.0]);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut painted = 0;
    for (i, pixel) in frame.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            let (x, y) = (i % 100, i / 100);
            assert!(((5..45).contains(&x) || (55..95).contains(&x)) && (5..25).contains(&y));
        }
    }
    assert_eq!(painted, 1600);
    fs::remove_dir_all(&project.root).unwrap();
}
