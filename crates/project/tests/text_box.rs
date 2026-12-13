//! Applied text fits use captured shaping and keep painted pixels inside the authored box.
use rve_project::{Project, text_box::prepare_static_text_box};
use rve_render::{Backend, Renderer};
use rve_scene::Content;
use serde_json::json;
use std::{fs, path::PathBuf};

fn project() -> Project {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!(
            "text-box-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let scene = json!({"schema_version":20,"name":"Fit text","width":200,"height":140,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[{"id":"body","path":"font.ttf","family":"Noto Sans"}],"layers":[
        {"id":"title","color":[1,1,1,1],"transform":{"x":3,"y":4},
        "content":{"type":"text","text":"Many words\n\nfit here","font":"body","size":48,"max_width":190}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    Project::open(&root.join("scene.json")).unwrap()
}

#[test]
fn fitted_static_text_uses_line_boxes_and_places_actual_pixels_inside_canvas_box() {
    let project = project();
    let before = project.scene.clone();
    let fitted =
        prepare_static_text_box(&project, "title", [30.0, 20.0, 120.0, 70.0], 8.0, 40.0, 17)
            .unwrap();
    assert_eq!(project.scene, before);
    let Content::Text {
        size, max_width, ..
    } = fitted.scene.layers[0].content
    else {
        panic!("text");
    };
    assert_eq!(size, fitted.fit.font_size);
    assert_eq!(max_width, 120.0);
    assert!(size < 40.0);
    assert!(fitted.fit.layout.visual_lines >= 3);
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut painted = 0;
    for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            let x = index % 200;
            let y = index / 200;
            assert!((30..150).contains(&x) && (20..90).contains(&y), "{x},{y}");
        }
    }
    assert!(painted > 30);
    assert!(
        prepare_static_text_box(&project, "title", [0.0, 0.0, 10.0, 1.0], 20.0, 40.0, 3).is_err()
    );
    assert!(
        prepare_static_text_box(&project, "title", [195.0, 0.0, 10.0, 20.0], 8.0, 40.0, 3).is_err()
    );
    assert!(
        prepare_static_text_box(&project, "missing", [0.0, 0.0, 100.0, 30.0], 8.0, 40.0, 3)
            .is_err()
    );
    let mut animated = project;
    animated.scene.layers[0].transform.scale_x = 2.0;
    assert!(
        prepare_static_text_box(&animated, "title", [0.0, 0.0, 100.0, 30.0], 8.0, 40.0, 3).is_err()
    );
    animated.scene.layers[0].transform.scale_x = 1.0;
    animated.scene.authoring = Some(rve_scene::AuthoringReceipt {
        recipe_id: "owned".into(),
        recipe_revision: 1,
        instance_id: "instance".into(),
        compiler_version: "rve-recipe-1".into(),
        storage_hash: "0".repeat(64),
        compiler_source_hash: "0".repeat(64),
        compiler_generated_digest: "0".repeat(64),
        managed_scene_digest: "0".repeat(64),
        bindings: vec![],
    });
    assert!(
        prepare_static_text_box(&animated, "title", [0.0, 0.0, 100.0, 30.0], 8.0, 40.0, 3).is_err()
    );
    fs::remove_dir_all(&animated.root).unwrap();
}

#[test]
fn composition_fit_uses_local_canvas_and_font_scope_for_every_instance() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tmp")
        .join(format!("composition-text-box-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("font.ttf"),
        include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf"),
    )
    .unwrap();
    let source = json!({"schema_version":20,"name":"Shared owner fit","width":240,"height":160,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[{"id":"child-font","path":"font.ttf","family":"Noto Sans"}],"font_scope":[],
        "layers":[
            {"id":"instance-a","content":{"type":"composition","composition":"card"},"color":[1,1,1,1],"transform":{"x":10,"y":10}},
            {"id":"instance-b","content":{"type":"composition","composition":"card"},"color":[1,1,1,1],"transform":{"x":130,"y":60}}],
        "compositions":[{"id":"card","width":100,"height":80,"duration_frames":2,"background":[0,0,0,0],"font_scope":["child-font"],
            "layers":[{"id":"title","content":{"type":"text","text":"Owner text\n\nwraps here","font":"child-font","size":36,"max_width":95},"color":[1,1,1,1]}]}]});
    fs::write(
        root.join("scene.json"),
        serde_json::to_vec(&source).unwrap(),
    )
    .unwrap();
    let mut project = Project::open(&root.join("scene.json")).unwrap();
    let before = project.scene.clone();
    let fitted = rve_project::text_box::prepare_static_text_box_for_owner(
        &project,
        Some("card"),
        "title",
        [10.0, 8.0, 75.0, 50.0],
        6.0,
        28.0,
        23,
    )
    .unwrap();
    assert_eq!(project.scene, before);
    assert_eq!(fitted.scene.layers, before.layers);
    assert_eq!(fitted.scene.font_scope, before.font_scope);
    assert_eq!(
        fitted.scene.compositions[0].font_scope,
        before.compositions[0].font_scope
    );
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut counts = [0usize; 2];
    for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            let (x, y) = (index % 240, index / 240);
            // Independent instance translations turn the local target into two root boxes.
            let a = (20..95).contains(&x) && (18..68).contains(&y);
            let b = (140..215).contains(&x) && (68..118).contains(&y);
            assert!(a || b, "paint outside translated owner box: {x},{y}");
            counts[usize::from(b)] += 1;
        }
    }
    assert!(counts.into_iter().all(|n| n > 20));
    for owner in [Some("missing"), None] {
        assert!(
            rve_project::text_box::prepare_static_text_box_for_owner(
                &project,
                owner,
                "title",
                [10.0, 8.0, 75.0, 50.0],
                6.0,
                28.0,
                23,
            )
            .is_err()
        );
    }
    // A box fitting the root may still exceed the selected definition's local canvas.
    assert!(
        rve_project::text_box::prepare_static_text_box_for_owner(
            &project,
            Some("card"),
            "title",
            [80.0, 8.0, 75.0, 50.0],
            6.0,
            28.0,
            23,
        )
        .is_err()
    );
    project.scene.compositions[0].camera = Some(
        serde_json::from_value(json!({"position":[0,0,10],
        "projection":{"type":"orthographic","pixels_per_unit":1},"near":0.1,"far":100}))
        .unwrap(),
    );
    assert!(
        rve_project::text_box::prepare_static_text_box_for_owner(
            &project,
            Some("card"),
            "title",
            [10.0, 8.0, 75.0, 50.0],
            6.0,
            28.0,
            23,
        )
        .is_err()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn aligned_block_uses_remaining_space_and_keeps_paint_inside_box() {
    use rve_project::text_box::{TextBoxAlign, prepare_aligned_static_text_box_for_owner};
    let mut project = project();
    // A short fixed-size title leaves measurable space on both axes.
    if let Content::Text { text, .. } = &mut project.scene.layers[0].content {
        *text = "Title".into();
    }
    let rectangle = [20.0, 10.0, 160.0, 110.0];
    for (alignment, fraction) in [
        (TextBoxAlign::Start, 0.0),
        (TextBoxAlign::Center, 0.5),
        (TextBoxAlign::End, 1.0),
    ] {
        let fitted = prepare_aligned_static_text_box_for_owner(
            &project,
            None,
            "title",
            rectangle,
            18.0,
            18.0,
            2,
            [alignment; 2],
        )
        .unwrap();
        let b = fitted.fit.layout.bounds;
        let t = &fitted.scene.layers[0].transform;
        assert!((t.x + b.left - (20.0 + (160.0 - (b.right - b.left)) * fraction)).abs() < 1e-8);
        assert!((t.y + b.top - (10.0 + (110.0 - (b.bottom - b.top)) * fraction)).abs() < 1e-8);
        let mut renderer =
            Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
                .unwrap();
        let frame = renderer.render(&fitted.scene, 0).unwrap();
        let mut painted = 0;
        for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                painted += 1;
                assert!((20..180).contains(&(index % 200)) && (10..120).contains(&(index / 200)));
            }
        }
        assert!(painted > 30);
    }
    fs::remove_dir_all(&project.root).unwrap();
}

#[test]
fn opacity_only_animation_preserves_fit_while_position_animation_is_rejected() {
    let mut project = project();
    project.scene.layers[0].animations = serde_json::from_value(json!([
        {"property":"opacity","keyframes":[{"frame":0,"value":0},{"frame":1,"value":1}]}
    ]))
    .unwrap();
    let original = project.scene.clone();
    let fitted =
        prepare_static_text_box(&project, "title", [30.0, 20.0, 120.0, 70.0], 8.0, 40.0, 17)
            .unwrap();
    assert_eq!(project.scene, original);
    assert_eq!(
        fitted.scene.layers[0].animations,
        original.layers[0].animations
    );
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let hidden = renderer.render(&fitted.scene, 0).unwrap();
    let visible = renderer.render(&fitted.scene, 1).unwrap();
    assert!(hidden.rgba.chunks_exact(4).all(|pixel| pixel[3] == 0));
    let mut painted = 0;
    for (index, pixel) in visible.rgba.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            painted += 1;
            // Opacity cannot expand the measured glyph bounds at any visible frame.
            assert!((30..150).contains(&(index % 200)) && (20..90).contains(&(index / 200)));
        }
    }
    assert!(painted > 30);
    project.scene.layers[0].animations = serde_json::from_value(json!([
        {"property":"x","keyframes":[{"frame":0,"value":0},{"frame":1,"value":40}]}
    ]))
    .unwrap();
    assert!(
        prepare_static_text_box(&project, "title", [30.0, 20.0, 120.0, 70.0], 8.0, 40.0, 17)
            .is_err()
    );
    fs::remove_dir_all(&project.root).unwrap();
}
