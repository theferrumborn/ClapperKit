//! Cover geometry is resolved from immutable, fully validated source pixels.
use rve_project::{
    Project,
    style::{self, RecipeRequest, StoryboardMotionLayout},
};
use rve_render::{Backend, Frame, Renderer};
use rve_scene::Content;
use std::{fs, path::Path, sync::Arc};

#[test]
fn captured_png_dimensions_drive_cover_after_source_file_changes() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (index, size) in [[7, 13], [13, 7], [5, 5]].into_iter().enumerate() {
        let root = base
            .join(".tmp")
            .join(format!("story-source-{}-{index}", std::process::id()));
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::copy(
            base.join("assets/fonts/NotoSans-Regular.ttf"),
            root.join("assets/NotoSans-Regular.ttf"),
        )
        .unwrap();
        Frame {
            width: size[0],
            height: size[1],
            rgba: [40, 120, 200, 255].repeat((size[0] * size[1]) as usize),
        }
        .save_png(root.join("assets/photo.png"))
        .unwrap();
        let mut layout: StoryboardMotionLayout = serde_json::from_slice(include_bytes!(
            "../../../examples/storyboard-motion/layout.json"
        ))
        .unwrap();
        let request: RecipeRequest = style::parse_request(include_bytes!(
            "../../../examples/storyboard-motion/request.json"
        ))
        .unwrap();
        let scene = style::compile(
            &style::prepare_storyboard_motion(&layout).unwrap(),
            &request,
        )
        .unwrap()
        .scene;
        fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
        let mut project = Project::open(&root.join("scene.json")).unwrap();
        let captured = project.render_inputs.asset_bytes["photo"].clone();
        fs::remove_file(root.join("assets/photo.png")).unwrap();
        // Source hints may be placeholders; captured decoded dimensions replace them.
        layout.shots[0].source_size = [0, 0];
        let prepared = style::prepare_storyboard_motion_from_project(&project, &layout).unwrap();
        assert_eq!(prepared.layout.shots[0].source_size, size);
        assert_eq!(prepared.sources.len(), 1);
        assert_eq!(
            prepared.sources[0].blake3,
            blake3::hash(&captured).to_hex().to_string()
        );
        let scene = style::compile(&prepared.definition, &request)
            .unwrap()
            .scene;
        let Content::Image { width, height, .. } = scene.compositions[0].layers[1].content else {
            panic!("image")
        };
        assert!((width / height - f64::from(size[0]) / f64::from(size[1])).abs() < 1e-12);
        let mut renderer =
            Renderer::new_with_inputs(&scene, project.render_inputs.clone(), Backend::Cpu).unwrap();
        let rendered = renderer.render(&scene, 30).unwrap();
        for (x, y) in [(0, 0), (159, 0), (0, 119), (159, 119)] {
            let pixel = &rendered.rgba[((y * 160 + x) * 4)..((y * 160 + x) * 4 + 4)];
            assert_eq!(pixel, [40, 120, 200, 255]);
        }
        let mut corrected = layout.clone();
        corrected.shots[0].source_size = size;
        let eased = style::StoryboardEasedMotionLayout {
            version: 3,
            motion: layout.clone(),
            easing: vec![style::StoryboardMotionEasing::EaseInOut],
        };
        let mut expected_eased = eased.clone();
        expected_eased.motion = corrected.clone();
        let result = style::prepare_storyboard_eased_motion_from_project(&project, &eased).unwrap();
        assert_eq!(
            result.definition,
            style::prepare_storyboard_eased_motion(&expected_eased).unwrap()
        );
        let mut eased_request = request.clone();
        eased_request.recipe.revision = 3;
        assert_cover(&result, &eased_request, &project, 30);

        // Reuse the same captured asset in two linked shots. Source resolution
        // must retain v4 fading and v5 directional motion, with one receipt.
        let mut first = layout.shots[0].clone();
        first.poses[1].frame = 10;
        first.poses[2].frame = 20;
        first.shot.exit_start_event = "transition_start".into();
        first.shot.end_event = "transition_end".into();
        let mut second = first.clone();
        second.shot.role = "second".into();
        second.shot.start_event = "transition_start".into();
        second.shot.enter_end_event = "transition_end".into();
        second.shot.exit_start_event = "second_exit".into();
        second.shot.end_event = "second_end".into();
        let mut linked = eased.clone();
        linked.motion.shots = vec![first, second];
        linked.easing.push(style::StoryboardMotionEasing::Linear);
        let cross = style::StoryboardCrossfadeMotionLayout {
            version: 4,
            eased: linked,
        };
        let mut expected_cross = cross.clone();
        for shot in &mut expected_cross.eased.motion.shots {
            shot.source_size = size;
        }
        let result =
            style::prepare_storyboard_crossfade_motion_from_project(&project, &cross).unwrap();
        assert_eq!(
            result.definition,
            style::prepare_storyboard_crossfade_motion(&expected_cross).unwrap()
        );
        let mut linked_request = request.clone();
        linked_request.recipe.revision = 4;
        linked_request.timeline.duration_frames = 100;
        for (key, frame) in [
            ("transition_start", 30),
            ("transition_end", 40),
            ("second_exit", 90),
            ("second_end", 94),
        ] {
            linked_request.timeline.events.insert(key.into(), frame);
        }
        assert_cover(&result, &linked_request, &project, 44);
        let slide = style::StoryboardSlideMotionLayout {
            version: 5,
            eased: cross.eased.clone(),
            direction: style::StoryboardSlideDirection::Up,
        };
        let expected_slide = style::StoryboardSlideMotionLayout {
            version: 5,
            eased: expected_cross.eased,
            direction: style::StoryboardSlideDirection::Up,
        };
        let result = style::prepare_storyboard_slide_motion_from_project(&project, &slide).unwrap();
        assert_eq!(
            result.definition,
            style::prepare_storyboard_slide_motion(&expected_slide).unwrap()
        );
        linked_request.recipe.revision = 5;
        assert_cover(&result, &linked_request, &project, 44);
        let mut missing = layout.clone();
        missing.shots[0].shot.asset = "missing".into();
        assert!(style::prepare_storyboard_motion_from_project(&project, &missing).is_err());
        project
            .render_inputs
            .asset_bytes
            .insert("photo".into(), Arc::from(b"not a PNG".as_slice()));
        assert!(style::prepare_storyboard_motion_from_project(&project, &layout).is_err());
        project.render_inputs.asset_bytes.remove("photo");
        assert!(style::prepare_storyboard_motion_from_project(&project, &layout).is_err());
        project.scene.assets[0].kind = rve_scene::AssetKind::Svg;
        assert!(style::prepare_storyboard_motion_from_project(&project, &layout).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

fn assert_cover(
    prepared: &style::PreparedStoryboardSources,
    request: &RecipeRequest,
    project: &Project,
    frame: u64,
) {
    assert_eq!(prepared.sources.len(), 1);
    let scene = style::compile(&prepared.definition, request).unwrap().scene;
    let mut renderer =
        Renderer::new_with_inputs(&scene, project.render_inputs.clone(), Backend::Cpu).unwrap();
    let image = renderer.render(&scene, frame).unwrap();
    for (x, y) in [(0, 0), (159, 0), (0, 119), (159, 119)] {
        assert_eq!(
            &image.rgba[(y * 160 + x) * 4..(y * 160 + x) * 4 + 4],
            [40, 120, 200, 255]
        );
    }
}
