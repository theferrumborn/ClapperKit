//! Independent aspect/coverage and owner-local animation checks for moving stills.
use rve_project::style::{self, RecipeRequest, StoryboardMotionLayout};
use rve_render::{Frame, Renderer};
use rve_scene::{Content, FrameSample};
use std::{fs, path::Path};

fn layout() -> StoryboardMotionLayout {
    serde_json::from_slice(include_bytes!(
        "../../../examples/storyboard-motion/layout.json"
    ))
    .unwrap()
}
fn request() -> RecipeRequest {
    style::parse_request(include_bytes!(
        "../../../examples/storyboard-motion/request.json"
    ))
    .unwrap()
}

#[test]
fn motion_preserves_source_aspect_and_covers_every_interpolated_canvas() {
    let def = style::prepare_storyboard_motion(&layout()).unwrap();
    for source_size in [[16, 8], [13, 7], [7, 13]] {
        let mut motion = layout();
        motion.shots[0].source_size = source_size;
        let fitted = style::prepare_storyboard_motion(&motion).unwrap();
        for [width, height] in [[160, 120], [120, 160], [200, 80]] {
            let mut request = request();
            request.canvas.width = width;
            request.canvas.height = height;
            let scene = style::compile(&fitted, &request).unwrap().scene;
            assert_eq!(scene.layers[0].start_frame, 10);
            let image = &scene.compositions[0].layers[1];
            let Content::Image {
                width: w,
                height: h,
                ..
            } = image.content
            else {
                panic!("image")
            };
            assert!((w / h - f64::from(source_size[0]) / f64::from(source_size[1])).abs() < 1e-12);
            // Linear endpoint rectangles and scale are a convex cover for all local samples.
            for half in 0..=80 {
                let t = image.evaluated_transform_sample(
                    FrameSample::new(half / 2, (half % 2) as u32, 2).unwrap(),
                );
                assert_eq!(t.scale_x, t.scale_y);
                assert!(t.x <= 1e-9 && t.y <= 1e-9);
                assert!(t.x + w * t.scale_x >= f64::from(width) - 1e-9);
                assert!(t.y + h * t.scale_y >= f64::from(height) - 1e-9);
            }
            let initial = image.evaluated_transform(0);
            let middle = image.evaluated_transform(20);
            assert_eq!(initial.scale_x, 1.0);
            assert_eq!(middle.scale_x, 1.5);
            assert!((middle.x - (f64::from(width) - w * 1.5)).abs() < 1e-9);
            assert!((middle.y - (f64::from(height) - h * 1.5)).abs() < 1e-9);
        }
    }
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = base
        .join(".tmp")
        .join(format!("story-motion-{}", std::process::id()));
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::copy(
        base.join("examples/collage-recipes/assets/fonts/NotoSans-Regular.ttf"),
        root.join("assets/NotoSans-Regular.ttf"),
    )
    .unwrap();
    // Original opaque two-dimensional color grid makes crop/zoom changes observable.
    let rgba = (0..128)
        .flat_map(|i| [(i % 16 * 12 + 20) as u8, (i / 16 * 20 + 20) as u8, 100, 255])
        .collect();
    Frame {
        width: 16,
        height: 8,
        rgba,
    }
    .save_png(root.join("assets/photo.png"))
    .unwrap();
    let scene = style::compile(&def, &request()).unwrap().scene;
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    let before = renderer.render(&scene, 9).unwrap();
    assert!(before.rgba.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
    let a = renderer.render(&scene, 14).unwrap();
    let b = renderer.render(&scene, 30).unwrap();
    assert_ne!(a, b);
    // A settled opaque full-canvas image hides the magenta matte, including edges.
    for frame in [14, 20, 30, 40, 49] {
        let rendered = renderer.render(&scene, frame).unwrap();
        for (x, y) in [(0, 0), (159, 0), (0, 119), (159, 119), (80, 60)] {
            let p = &rendered.rgba[(y * 160 + x) * 4..(y * 160 + x) * 4 + 4];
            assert_ne!(p, [255, 0, 255, 255], "frame {frame}: {x},{y}");
            assert_eq!(p[3], 255);
        }
    }
    assert_eq!(renderer.render(&scene, 54).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn motion_limits_are_explicit() {
    let original = layout();
    for count in [2, 16] {
        let mut l = original.clone();
        l.shots[0].poses = (0..count)
            .map(|i| style::StoryboardPose {
                frame: i as u64,
                zoom: 1.0,
                alignment: [0.5, 0.5],
            })
            .collect();
        assert!(style::compile(&style::prepare_storyboard_motion(&l).unwrap(), &request()).is_ok());
    }
    for count in [0, 1, 17] {
        let mut l = original.clone();
        l.shots[0].poses = vec![original.shots[0].poses[0].clone(); count];
        assert!(style::prepare_storyboard_motion(&l).is_err());
    }
    for invalid in [0.5, f64::NAN, 9.0] {
        let mut l = original.clone();
        l.shots[0].poses[0].zoom = invalid;
        assert!(style::prepare_storyboard_motion(&l).is_err());
    }
    let mut l = original.clone();
    l.shots[0].poses[1].frame = 0;
    assert!(style::prepare_storyboard_motion(&l).is_err());
    l = original.clone();
    l.shots[0].poses[0].alignment[0] = 1.01;
    assert!(style::prepare_storyboard_motion(&l).is_err());
    l = original.clone();
    l.shots[0].source_size = [0, 8];
    assert!(style::prepare_storyboard_motion(&l).is_err());
}

#[test]
fn eased_motion_preserves_cover_and_has_slower_endpoints() {
    use style::{StoryboardEasedMotionLayout, StoryboardMotionEasing};
    let eased = StoryboardEasedMotionLayout {
        version: 3,
        motion: layout(),
        easing: vec![StoryboardMotionEasing::EaseInOut],
    };
    let definition = style::prepare_storyboard_eased_motion(&eased).unwrap();
    for [width, height] in [[160, 120], [120, 160], [200, 80]] {
        let mut input = request();
        input.recipe.revision = 3;
        input.canvas.width = width;
        input.canvas.height = height;
        let scene = style::compile(&definition, &input).unwrap().scene;
        let image = &scene.compositions[0].layers[1];
        let Content::Image {
            width: w,
            height: h,
            ..
        } = image.content
        else {
            panic!("image")
        };
        // Every half-frame must retain coverage even while panning and zooming together.
        for half in 0..=80 {
            let t = image.evaluated_transform_sample(
                FrameSample::new(half / 2, (half % 2) as u32, 2).unwrap(),
            );
            assert!((t.scale_x - t.scale_y).abs() < 1e-12);
            assert!(t.x <= 1e-9 && t.y <= 1e-9);
            assert!(t.x + w * t.scale_x >= f64::from(width) - 1e-9);
            assert!(t.y + h * t.scale_y >= f64::from(height) - 1e-9);
        }
        // A quarter-way sample moves less than its linear counterpart.
        let quarter = image.evaluated_transform(5);
        assert!(quarter.scale_x > 1.0 && quarter.scale_x < 1.125);
        assert_eq!(image.evaluated_transform(20).scale_x, 1.5);
    }
    let mut invalid = eased.clone();
    invalid.easing.clear();
    assert!(style::prepare_storyboard_eased_motion(&invalid).is_err());
    invalid = eased;
    invalid.motion.version = 1;
    assert!(style::prepare_storyboard_eased_motion(&invalid).is_err());
}

#[test]
fn crossfade_requires_linked_adjacent_events() {
    use style::{
        StoryboardCrossfadeMotionLayout, StoryboardEasedMotionLayout, StoryboardMotionEasing,
    };
    let mut first = layout().shots.remove(0);
    first.shot.exit_start_event = "transition_start".into();
    first.shot.end_event = "transition_end".into();
    let mut second = first.clone();
    second.shot.role = "second".into();
    second.shot.start_event = "transition_start".into();
    second.shot.enter_end_event = "transition_end".into();
    second.shot.exit_start_event = "second_exit".into();
    second.shot.end_event = "second_end".into();
    let mut motion = layout();
    motion.shots = vec![first, second];
    let mut cross = StoryboardCrossfadeMotionLayout {
        version: 4,
        eased: StoryboardEasedMotionLayout {
            version: 3,
            motion,
            easing: vec![StoryboardMotionEasing::Linear; 2],
        },
    };
    let definition = style::prepare_storyboard_crossfade_motion(&cross).unwrap();
    let source = serde_json::to_value(definition).unwrap();
    // Only intermediate shots stay opaque; the final shot retains its authored fade-out.
    assert_eq!(
        source["nodes"][0]["animations"][0]["keyframes"][3]["value"]["value"],
        1.0
    );
    assert_eq!(
        source["nodes"][1]["animations"][0]["keyframes"][3]["value"]["value"],
        0.0
    );
    // Both start and end identities are required, rather than guessing from order.
    cross.eased.motion.shots[1].shot.enter_end_event = "not_shared".into();
    assert!(style::prepare_storyboard_crossfade_motion(&cross).is_err());
    cross.eased.motion.shots.pop();
    cross.eased.easing.pop();
    assert!(style::prepare_storyboard_crossfade_motion(&cross).is_err());
}
