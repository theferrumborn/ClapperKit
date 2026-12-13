use rve_compose::{
    dynamics::*,
    prelude::*,
    scene::{Asset, AssetKind, scene3d::DepthOfField3d},
};

#[test]
fn native_layers_survive_nested_clocks() -> Result<(), String> {
    let color = Color::rgb(0.4, 0.7, 0.9);
    let rig = limb_rig(
        [100., 80.],
        [40., 30.],
        1.,
        &[(0, [140., 90.]), (23, [135., 100.])],
    )?;
    let mut cloth = Cloth::pinned(6, 5, 7.)?;
    let mut film = Film::new(320, 180, 30, 24)
        .rig(rig)
        .add(Layer::rect("arm", 0., 0., 40., 4., color).attached("upper"))
        .add(Layer::rect("hand", 0., 0., 30., 4., color).attached("lower"))
        .add(burst("sparks", [50., 60.], 8, 16, 12, color))
        .add(liquid(
            "water",
            &[Drop {
                center: [80., 20.],
                velocity: [1., 0.],
                radius: 7.,
            }],
            0.42,
            110.,
            24,
            color,
        )?);
    for frame in 0..24 {
        film = film.add(
            cloth
                .silhouette(&format!("cloth-{frame}"), [190., 20.], color)
                .frames(frame, frame + 1),
        );
        cloth.step([0.4, 0.1])?;
    }
    let sequence = Film::sequence([film.clone(), film])?;
    let scene = sequence.validated_scene()?;
    assert_eq!(scene.compositions.len(), 2);
    assert_eq!(scene.compositions[0].rig.as_ref().unwrap().poses.len(), 2);
    assert_eq!(sequence.compile()?, sequence.compile()?);
    Ok(())
}

#[test]
fn orbit_and_environment_are_reusable() -> Result<(), String> {
    let stage = Stage::studio(320, 180)
        .terrain("hills", [5., 4.], 0.25, 7, Finish::Stone)
        .lens(
            40.,
            Some(DepthOfField3d {
                focus_distance: 6.,
                aperture_radius: 0.01,
                post_process: true,
            }),
        )
        .orbit([0.; 3], 6., 14., [160., 200.], 59)?;
    for pair in stage.0.camera.animations.rotation.windows(2) {
        let dot: f64 = pair[0]
            .value_xyzw
            .into_iter()
            .zip(pair[1].value_xyzw)
            .map(|(a, b)| a * b)
            .sum();
        assert!(dot > 0.99);
    }
    let make = |path: &str| {
        Film::new(320, 180, 30, 60)
            .asset(Asset {
                id: "probe".into(),
                kind: AssetKind::Hdr,
                path: path.into(),
            })
            .add(stage.clone().layer("land"))
    };
    let film = Film::parallel([make("a.hdr"), make("a.hdr")])?;
    assert_eq!(film.validated_scene()?.assets.len(), 1);
    assert!(
        Film::parallel([make("a.hdr"), make("b.hdr")])?
            .compile()
            .is_err()
    );
    Ok(())
}

#[test]
fn rejects_invalid_motion() {
    assert!(
        Stage::studio(64, 64)
            .camera_path(&[Shot {
                frame: 0,
                eye: [0.; 3],
                target: [0.; 3]
            }])
            .is_err()
    );
    assert!(Cloth::pinned(usize::MAX, 2, 1.).is_err());
    assert!(limb_rig([0.; 2], [0., 4.], 1., &[(0, [1.; 2])]).is_err());
    assert!(liquid("empty", &[], 1., 10., 30, Color::rgb(1., 1., 1.)).is_err());
}

#[test]
fn scene_workflows_stay_rust_only() {
    // Guard active authoring surfaces without walking historical research or user output.
    fn check(dir: &std::path::Path) {
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                check(&path);
            } else {
                assert!(
                    !matches!(
                        path.extension().and_then(|ext| ext.to_str()),
                        Some("py" | "pyw")
                    ),
                    "Unexpected Python authoring script {}",
                    path.display()
                );
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for dir in [
        "examples",
        "skills",
        "tools/compose/examples",
        "crates/import3d/examples",
    ] {
        check(&root.join(dir));
    }
}

#[test]
fn moving_body_keeps_planted_feet_level() -> Result<(), String> {
    let start = BodyKey {
        frame: 0,
        pelvis: [100., 100.],
        wrists: [[70., 90.], [130., 90.]],
        ankles: [[88., 145.], [112., 145.]],
        head_degrees: 0.,
    };
    let end = BodyKey {
        frame: 12,
        pelvis: [107., 105.],
        head_degrees: 12.,
        ..start
    };
    let rig = body_rig(100., &[start, end])?;
    assert_eq!(rig.bones.len(), 15);
    for pose in &rig.poses {
        for side in ["left", "right"] {
            let mut point = [if side == "left" { -6. } else { 6. }, 0.];
            let mut angle = 0_f64;
            for joint in ["pelvis", "thigh", "shin", "foot"] {
                let name = if joint == "pelvis" {
                    joint.into()
                } else {
                    format!("{side}-{joint}")
                };
                let delta = &pose.bones.iter().find(|p| p.bone == name).unwrap().delta;
                angle += delta.rotation_degrees;
                let length = match joint {
                    "thigh" => 24.5,
                    "shin" => 23.5,
                    _ => 0.,
                };
                point[0] += delta.x + length * angle.to_radians().cos();
                point[1] += delta.y + length * angle.to_radians().sin();
            }
            assert!(angle.abs() < 1e-8);
            assert!((point[0] - if side == "left" { 88. } else { 112. }).abs() < 1e-8);
            assert!((point[1] - 145.).abs() < 1e-8);
        }
    }
    assert!(body_rig(100., &[end, start]).is_err());
    Film::new(200, 200, 30, 13)
        .rig(rig)
        .add(Layer::rect("boot", 0., 0., 10., 4., Color::rgb(0.1, 0.1, 0.2)).attached("left-foot"))
        .validated_scene()?;
    Ok(())
}

#[test]
fn held_item_tracks_both_wrists_at_every_rendered_frame() -> Result<(), String> {
    let first = BodyKey {
        frame: 0,
        pelvis: [100., 100.],
        wrists: [[70., 90.], [130., 90.]],
        ankles: [[88., 145.], [112., 145.]],
        head_degrees: 0.,
    };
    let last = BodyKey {
        frame: 24,
        wrists: [[64., 60.], [136., 60.]],
        pelvis: [102., 98.],
        ..first
    };
    for (side, arm) in [(0, Arm::Left), (1, Arm::Right)] {
        let rig = carrying_rig(100., &[first, last], arm, [7., 2.], &[-30., 42.])?;
        let scene = Film::new(200, 200, 30, 25)
            .rig(rig)
            .add(Layer::rect("item", 0., 0., 20., 4., Color::rgb(1., 0., 0.)).attached("held-item"))
            .add(
                Layer::rect("palm", 0., 0., 4., 4., Color::rgb(0., 1., 0.))
                    .attached(["left-hand", "right-hand"][side]),
            )
            .validated_scene()?;
        for f in 0..=24 {
            // Test the actual native affine after pose interpolation and attachment.
            let tree = scene.evaluate_tree(f).map_err(|e| format!("{e:?}"))?;
            let matrix = |name| {
                tree.layers
                    .iter()
                    .find(|l| l.layer.id == name)
                    .unwrap()
                    .rig
                    .unwrap()
                    .source
                    .matrix
            };
            let palm = matrix("palm").point(0., 0.);
            let item = matrix("item");
            for (a, b) in palm.into_iter().zip(item.point(7., 2.)) {
                assert!((a - b).abs() < 1e-8);
            }
            let [x, y] = item.point(8., 2.);
            let angle = (-30. + 3. * f as f64).to_radians();
            assert!(
                (x - palm[0] - angle.cos()).abs() < 1e-8
                    && (y - palm[1] - angle.sin()).abs() < 1e-8
            );
            if f == 0 || f == 24 {
                let target = if f == 0 { first } else { last }.wrists[side];
                assert!((palm[0] - target[0]).hypot(palm[1] - target[1]) < 1e-7);
            }
        }
    }
    assert!(carrying_rig(100., &[first], Arm::Left, [0.; 2], &[]).is_err());
    assert!(carrying_rig(100., &[first], Arm::Left, [0.; 2], &[f64::NAN]).is_err());
    Ok(())
}

#[test]
fn dialogue_axis_and_hard_cuts_survive_native_sampling() -> Result<(), String> {
    use rve_compose::scene::{FrameSample, scene3d_eval::sample_scene3d};
    use rve_compose::studio::Coverage::*;
    let cuts = [
        (0, Wide),
        (12, OnFirst),
        (24, OnSecond),
        (36, Insert([0., 0., -2.])),
    ];
    for reverse in [false, true] {
        for angle in [0_f64, 0.5, 2., std::f64::consts::PI, 4.6] {
            let (z, x) = angle.sin_cos();
            let eyes = [[-x, 1.4, -z], [x, 1.6, z]];
            let stage = Stage::studio(360, 640)
                .terrain("ground", [5., 4.], 0.1, 3, Finish::Stone)
                .dialogue_cuts(eyes, reverse, &cuts)?;
            let board = stage.dialogue_board(eyes, 48)?;
            assert_eq!(board.views().len(), 4);
            for (i, view) in board.views().iter().enumerate() {
                assert_eq!((view.start, view.end), (12 * i as u32, 12 * (i as u32 + 1)));
                assert!(!view.axis_break);
                if i < 3 {
                    let [a, b] = view.screen.map(Option::unwrap);
                    assert_eq!(a[0] < b[0], !reverse);
                    if i > 0 {
                        let centered = [a, b][i - 1];
                        assert!(centered.iter().all(|p| (p - 0.5).abs() < 1e-8));
                    }
                }
            }
            let pose = |f, n| {
                sample_scene3d(
                    &stage.0,
                    FrameSample::new(f, n, 100).unwrap(),
                    48,
                    &Default::default(),
                    "test",
                )
                .unwrap()
                .camera()
                .pose
            };
            for start in [0, 12, 24, 36] {
                let current = pose(start, 0);
                assert_eq!(
                    board.views()[start as usize / 12].camera,
                    current.translation
                );
                assert_eq!(current, pose(start + 11, 99));
                if start > 0 {
                    assert_ne!(current, pose(start - 1, 99));
                }
                let [cx, _, cz] = current.translation;
                assert!((x * cz - z * cx) * if reverse { -1. } else { 1. } > 0.);
            }
            Film::new(360, 640, 30, 48)
                .add(stage.layer("room"))
                .validated_scene()?;
        }
    }
    assert!(
        Stage::studio(360, 640)
            .dialogue_cuts([[0.; 3]; 2], false, &cuts)
            .is_err()
    );
    Ok(())
}

#[test]
fn board_detects_a_post_edit_crossing_and_keeps_correct_cut_ranges() -> Result<(), String> {
    use rve_compose::studio::Coverage::*;
    let eyes = [[-1., 1., 0.], [1., 1., 0.]];
    let mut stage = Stage::studio(360, 640)
        .pedestal("table", 0.55, 0.4, Finish::Walnut)
        .dialogue_cuts(eyes, false, &[(0, Wide), (12, OnFirst), (24, OnSecond)])?;
    // Insert a translation-only cut with no matching rotation key.
    let keys = &mut stage.0.camera.animations.translation[2].keyframes;
    let mut extra = keys[1].clone();
    extra.frame = 18;
    extra.value = -extra.value;
    keys.insert(2, extra);
    let board = stage.dialogue_board(eyes, 36)?;
    assert_eq!(
        board
            .views()
            .iter()
            .map(|v| (v.start, v.end, v.axis_break))
            .collect::<Vec<_>>(),
        [
            (0, 12, false),
            (12, 18, false),
            (18, 24, true),
            (24, 36, false)
        ]
    );
    let mut film = Film::new(360, 640, 30, 36).add(stage.clone().layer("room"));
    for layer in board.overlay("plan", [12., 12., 336., 224.])? {
        film = film.add(layer);
    }
    let scene = film.validated_scene()?;
    for f in 0..36 {
        assert_eq!(
            scene
                .layers
                .iter()
                .filter(|l| l.id.starts_with("plan-camera-")
                    && l.start_frame <= f
                    && f < l.end_frame.unwrap())
                .count(),
            1
        );
    }
    stage.0.camera.animations.translation[2].keyframes[0].easing =
        rve_compose::scene::Easing::Linear;
    assert!(stage.dialogue_board(eyes, 36).is_err());
    Ok(())
}

#[cfg(feature = "text-fit")]
#[test]
fn dialogue_projections_match_rendered_eye_marks() -> Result<(), String> {
    use rve_compose::{scene::scene3d::MeshSource3d, studio::Coverage::*};
    let eyes = [[-1., 1.4, -0.36], [1., 1.7, 0.36]];
    for (w, h) in [(180, 320), (320, 180)] {
        for reverse in [false, true] {
            let mut stage = Stage::studio(w, h).dialogue_cuts(
                eyes,
                reverse,
                &[(0, Wide), (1, OnFirst), (2, OnSecond)],
            )?;
            stage.0.clear_rgba = [0.; 4];
            // Use distinct colors at known world coordinates and sample actual renderer pixels.
            for (index, mark) in eyes.into_iter().enumerate() {
                stage = stage.object(
                    format!("mark{index}"),
                    MeshSource3d::Box { size: [0.08; 3] },
                    Finish::Fabric,
                    mark,
                );
                stage.0.materials[index].base_rgba = if index == 0 {
                    [1., 0., 0., 1.]
                } else {
                    [0., 1., 0., 1.]
                };
                stage.0.materials[index].specular_rgb = [0.; 3];
            }
            let board = stage.dialogue_board(eyes, 3)?;
            let scene = Film::new(w, h, 30, 3)
                .add(stage.layer("marks"))
                .validated_scene()?;
            let mut renderer = rve_render::Renderer::new(&scene, std::path::Path::new("."))
                .map_err(|e| e.to_string())?;
            for view in board.views() {
                let image = renderer
                    .render(&scene, view.start.into())
                    .map_err(|e| e.to_string())?;
                for (i, p) in view.screen.iter().enumerate() {
                    if view.start != 0 && view.start as usize != i + 1 {
                        continue;
                    }
                    let [u, v] = p.unwrap();
                    let x = (u * f64::from(w)) as usize;
                    let y = (v * f64::from(h)) as usize;
                    let idx = 4 * (y * w as usize + x);
                    let rgba = &image.rgba[idx..idx + 4];
                    assert!(rgba[i] > rgba[1 - i] && rgba[3] > 0, "{view:?} {rgba:?}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn caption_keeps_utf8_spans_and_sample_clock_across_styles() -> Result<(), String> {
    use rve_compose::scene::KaraokeMode;
    let build = |text: &str, mode| {
        Film::new(540, 960, 30, 60)
            .font(Font::new(
                "sans",
                "assets/NotoSans-Regular.ttf",
                "Noto Sans",
            ))
            .audio(
                rve_compose::Audio::new(48000, 1)
                    .word("Önce", 0, 8000)
                    .word("İki", 8001, 21000)
                    .word("İki", 23000, 41000)
                    .word("gün!", 42000, 84000),
            )
            .add(
                Layer::text("line", text, 60., 750., 34., Color::rgb(1., 1., 1.), "sans")
                    .max_width(420.)
                    .highlight_words(1, Color::rgb(1., 0.5, 0.), mode),
            )
    };
    let text = "İki İki\ngün!";
    for mode in [KaraokeMode::Step, KaraokeMode::ClusterSweep] {
        let scene = build(text, mode).validated_scene()?;
        let audio = scene.audio.unwrap();
        let line = scene.layers[0].karaoke.as_ref().unwrap();
        assert_eq!(line.mode, mode);
        assert_eq!(line.bindings.len(), 3);
        assert_eq!(line.before_color, line.after_color);
        // Leave spaces and the hard line break outside the highlight.
        for (i, b) in line.bindings.iter().enumerate() {
            assert_eq!(b.cue_index as usize, i + 1);
            assert_eq!(
                text.get(b.byte_start as usize..b.byte_end as usize),
                Some(audio.word_cues[i + 1].text.as_str())
            );
        }
        assert_eq!(audio.word_cues[1].start_sample, 8001);
    }
    assert!(build("İki üç", KaraokeMode::Step).compile().is_err());
    Ok(())
}

#[test]
fn performer_orders_item_between_palm_and_fingers() -> Result<(), String> {
    use rve_compose::library::{ActingKey, HeldItem, LookKey, Performance};
    let color = Color::rgb(0.5, 0.3, 0.2);
    let look = [
        LookKey {
            frame: 0,
            gaze: [-1., 0.],
            brows: [0., 1.],
        },
        LookKey {
            frame: 12,
            gaze: [1., 0.],
            brows: [1., 0.],
        },
    ];
    for arm in [Arm::Left, Arm::Right] {
        let side = match arm {
            Arm::Left => "left",
            Arm::Right => "right",
        };
        let actor = Performance {
            look: &look,
            hair: color,
            item: Some(HeldItem {
                arm,
                handle: [3., 5.],
                degrees: &[0.],
                layers: vec![Layer::rect("ticket", 0., 0., 30., 15., color)],
            }),
        }
        .perform(
            Film::new(200, 200, 30, 13),
            150.,
            &[BodyKey {
                frame: 0,
                pelvis: [100., 100.],
                wrists: [[55., 65.], [145., 65.]],
                ankles: [[88., 170.], [112., 170.]],
                head_degrees: 0.,
            }],
            &[ActingKey {
                frame: 0,
                grip: 1.,
                smile: 0.,
                blink: 0.,
                jaw: 0.,
            }],
            color,
            color,
        )?;
        let scene = actor.validated_scene()?;
        assert!(
            actor
                .clone()
                .dialogue_facing(1., &[(2, 6), (5, 10)])
                .is_err()
        );
        let turned = actor
            .dialogue_facing(if side == "left" { -1. } else { 1. }, &[(2, 6), (9, 13)])?
            .validated_scene()?;
        for frame in 0..13 {
            let tree = turned.evaluate_tree(frame).unwrap();
            let visible = |id: &str| {
                tree.layers
                    .iter()
                    .find(|l| l.layer.id == id)
                    .unwrap()
                    .rig
                    .unwrap()
                    .source
                    .opacity
                    > 0.
            };
            let back = (2..6).contains(&frame) || frame >= 9;
            for id in ["shirt", "lapel", "placket", "button-0", "button-3"] {
                assert_eq!(visible(id), !back);
            }
            assert_eq!(visible("rear-collar"), back);
            assert_eq!(visible("rear-hair"), back);
            assert!(visible("ticket"));
        }
        let index = |name: &str| scene.layers.iter().position(|x| x.id == name).unwrap();
        assert!(index(&format!("{side}-hand")) < index("ticket"));
        assert!(index("ticket") < index(&format!("{side}-finger-0")));
        // Check the renderer's sampled eye position, independent of head placement.
        let eye = |frame| {
            scene.evaluate_tree(frame).unwrap().layers[index("eye-0")]
                .rig
                .unwrap()
                .source
                .matrix
                .point(0., 0.)
        };
        assert!(eye(0)[0] < eye(12)[0]);
    }
    Ok(())
}

#[test]
fn alternatives_replay_independently_and_count_down() -> Result<(), String> {
    let setup = Film::new(540, 960, 30, 12);
    let branch = |id| {
        Film::new(540, 960, 30, 60).add(Layer::circle(id, 120., 120., 22., Color::rgb(1., 0., 0.)))
    };
    let branches = [branch("open"), branch("return")];
    let font = Font::new("sans", "font.ttf", "Noto Sans");
    let reel = setup.clone().choice_reel(
        branches.clone(),
        ["Aç", "Geri ver"],
        "Kararın?",
        font.clone(),
        2,
    )?;
    let scene = reel.validated_scene()?;
    assert_eq!(scene.duration_frames, 192);
    // No child state or time from the preceding branch may enter the next one.
    for (f, expected) in [(12, "open"), (72, "return")] {
        let frame = scene.evaluate_tree(f).unwrap();
        let take = frame.layers[0].child.as_ref().unwrap();
        let shot = take.layers[0].child.as_ref().unwrap();
        assert_eq!(shot.frame, 0);
        assert_eq!(shot.layers[0].layer.id, expected);
    }
    for offset in [0, 29, 30, 59] {
        let frame = scene.evaluate_tree(132 + offset).unwrap();
        let vote = frame.layers[0].child.as_ref().unwrap();
        let views: Vec<_> = vote
            .layers
            .iter()
            .filter_map(|l| l.child.as_ref())
            .collect();
        assert_eq!(views.len(), 2);
        for (view, id) in views.iter().zip(["open", "return"]) {
            assert_eq!(view.frame, offset);
            assert_eq!(view.layers[0].layer.id, id);
        }
        assert!(
            vote.layers
                .iter()
                .any(|l| l.layer.id == format!("count-{}", offset / 30))
        );
    }
    assert!(
        setup
            .choice_reel(branches, ["A", "B"], "?", font, 3)
            .is_err()
    );
    Ok(())
}

#[test]
fn paper_cast_tracks_depth_and_clips() -> Result<(), String> {
    use rve_compose::scene::scene3d::Projection3d;
    use rve_compose::studio::{Billboard, WorldMark};
    let back = || Stage::studio(360, 640).terrain("hill", [5., 4.], 0.1, 3, Finish::Stone);
    let actor = |name: &str, z: f64| Billboard {
        artwork: Film::new(100, 120, 30, 11).add(Layer::circle(
            name,
            50.,
            60.,
            10.,
            Color::rgb(1., 0., 0.),
        )),
        anchor: [50., 60.],
        units_per_pixel: 0.01,
        path: vec![
            WorldMark {
                frame: 0,
                point: [0., 0., z],
            },
            WorldMark {
                frame: 10,
                point: [0., 0., -z],
            },
        ],
    };
    let scene = back()
        .paper_cast(vec![actor("left", -1.), actor("right", 1.)], None)?
        .validated_scene()?;
    // A crossing must change paint order without a scale pop at the tie.
    for (frame, name) in [(0, "left"), (5, "left"), (10, "right")] {
        let tree = scene.evaluate_tree(frame).unwrap();
        let cast = &tree.layers[1].child.as_ref().unwrap().layers;
        assert_eq!(cast[0].child.as_ref().unwrap().layers[0].layer.id, name);
        assert_eq!(cast[0].depth, if frame == 5 { 6. } else { 7. });
        assert!(cast[0].projection.unwrap().scale <= cast[1].projection.unwrap().scale);
    }
    let mut stage = back();
    stage.0.camera.projection = Projection3d::Orthographic { vertical_span: 4. };
    let scene = stage
        .paper_cast(vec![actor("pilot", 7.)], None)?
        .validated_scene()?;
    for frame in [0, 10] {
        let tree = scene.evaluate_tree(frame).unwrap();
        let cast = &tree.layers[1].child.as_ref().unwrap().layers;
        if frame == 0 {
            assert!(cast.is_empty());
        } else {
            assert_eq!(cast[0].projection.unwrap().scale, 160.);
        }
    }
    let mut bad = actor("bad", 0.);
    bad.path[1].frame = 0;
    assert!(back().paper_cast(vec![bad], None).is_err());
    assert!(
        back()
            .paper_cast(vec![actor("bad", 0.)], Some(Stage::studio(40, 40)))
            .is_err()
    );
    Ok(())
}

#[test]
fn tracked_jump_keeps_actor_and_assembly_registered() -> Result<(), String> {
    use rve_compose::scene::{FrameSample, scene3d_eval::sample_scene3d};
    use rve_compose::studio::{Billboard, WorldMark};
    let start = WorldMark {
        frame: 0,
        point: [-2., 0., 1.],
    };
    let end = WorldMark {
        frame: 12,
        point: [4., 3., -2.],
    };
    let path = start.jump(end, 1.)?;
    for (v, expected) in path[8].point.into_iter().zip([2., 4., -1.]) {
        assert!((v - expected).abs() < 1e-12);
    }
    assert_eq!(path[12].point, end.point);
    assert!(end.jump(start, 1.).is_err());
    let stage = Stage::studio(360, 640)
        .pedestal("lift", 1., 0.2, Finish::Walnut)
        .pedestal("base", 0.5, 0.8, Finish::Steel)
        .travel(&["lift", "base"], &path)?
        .follow(&path, [3., 0., 4.], [0.; 3])?;
    assert!(stage.clone().travel(&["base"], &path).is_err());
    // Check world offsets through the native evaluator and screen anchoring independently.
    for mark in &path {
        let state = sample_scene3d(
            &stage.0,
            FrameSample::integer(mark.frame.into()),
            13,
            &Default::default(),
            "jump",
        )
        .unwrap();
        for (obj, offset) in state.objects().iter().zip([0.1, 0.4]) {
            let [x, y, z] = obj.transform.pose.translation;
            assert_eq!([x, z], [mark.point[0], mark.point[2]]);
            assert!((y + offset - mark.point[1]).abs() < 1e-9);
        }
    }
    let actor = Billboard {
        artwork: Film::new(100, 120, 30, 13).add(Layer::circle(
            "face",
            50.,
            60.,
            10.,
            Color::rgb(1., 0., 0.),
        )),
        anchor: [50., 60.],
        units_per_pixel: 0.01,
        path,
    };
    let scene = stage.paper_cast(vec![actor], None)?.validated_scene()?;
    for frame in 0..13 {
        let tree = scene.evaluate_tree(frame).unwrap();
        let actor = &tree.layers[1].child.as_ref().unwrap().layers[0];
        let t = actor.layer.evaluated_transform(frame);
        assert!((t.x + 50. * t.scale_x).abs() < 1e-9 && (t.y + 60. * t.scale_y).abs() < 1e-9);
        assert!((actor.depth - 5.).abs() < 1e-9);
    }
    Ok(())
}

#[test]
fn three_rows_keep_their_child_ids_and_spacing() -> Result<(), String> {
    use rve_compose::studio::{Billboard, WorldMark};
    let path = [
        WorldMark {
            frame: 0,
            point: [0.; 3],
        },
        WorldMark {
            frame: 10,
            point: [0., 0., 2.],
        },
    ];
    let draw = |r, c| {
        Ok((
            Film::new(50, 60, 30, 11).add(Layer::circle(
                format!("actor_{r}_{c}"),
                25.,
                20.,
                10.,
                Color::rgb(1., 0., 0.),
            )),
            [25., 60.],
            0.01,
        ))
    };
    let cast = Billboard::formation(3, 3, [0.5, 2.], &path, draw)?;
    assert_eq!(cast[6].path[1].point, [-0.5, 0., -2.]);
    assert!(Billboard::formation(u32::MAX, 3, [0.5, 2.], &path, draw).is_err());
    let scene = Stage::studio(360, 640)
        .terrain("hill", [5., 4.], 0.1, 3, Finish::Stone)
        .paper_cast(cast, None)?
        .validated_scene()?;
    for f in 0..11 {
        let tree = scene.evaluate_tree(f).unwrap();
        for (i, l) in tree.layers[1]
            .child
            .as_ref()
            .unwrap()
            .layers
            .iter()
            .enumerate()
        {
            let row = 2 - i / 3;
            assert_eq!(
                l.child.as_ref().unwrap().layers[0].layer.id,
                format!("actor_{row}_{}", i % 3)
            );
            assert!((l.depth - (6. + 2. * row as f64 - 0.2 * f as f64)).abs() < 1e-9);
        }
    }
    Ok(())
}

#[test]
fn whip_preserves_overlay_and_surface_spacing() -> Result<(), String> {
    let shot = || {
        Film::new(360, 640, 30, 20).add(Layer::circle(
            "face",
            180.,
            200.,
            80.,
            Color::rgb(1., 0., 0.),
        ))
    };
    for (direction, sign) in [(Transition::WhipLeft, -1.), (Transition::WhipRight, 1.)] {
        let film = Film::transition(shot(), shot(), direction, 8)?.add(Layer::circle(
            "hud",
            45.,
            30.,
            10.,
            Color::rgb(1., 1., 1.),
        ));
        assert!(film.compile_exposed(1, 1, 2).is_err());
        let doc = film.compile_exposed(8, 1, 2)?;
        let scene =
            rve_compose::scene::parse_scene_bytes(&serde_json::to_vec(&doc).unwrap()).unwrap();
        for f in 12..20 {
            let sample = rve_compose::scene::FrameSample::new(f, 1, 2).unwrap();
            let x = |i: usize| scene.layers[i].evaluated_transform_sample(sample).x;
            assert!((x(0) - x(1) - sign * 360.).abs() < 0.01);
            assert_eq!(x(2), 45.);
            if f == 12 {
                assert!(x(0).abs() < 10.);
            }
        }
    }
    Ok(())
}

#[test]
fn contact_schedules_sound_and_reaction_together() -> Result<(), String> {
    use rve_compose::{Audio, AudioTrack};
    let sound = AudioTrack {
        id: "coin".into(),
        asset: "change".into(),
        start_frame: 0,
        end_frame: 9,
        source_start_sample: 0,
        source_end_sample: 14400,
        gain: 0.7,
        fade_in_samples: 0,
        fade_out_samples: 80,
        channel_map: vec![vec![1.]],
        looped: false,
    };
    let film = Film::new(360, 640, 30, 30);
    assert!(film.clone().cue(5, 9, vec![], vec![sound.clone()]).is_err());
    let film = film.audio(Audio::new(48000, 1).asset("change", "coin.wav"));
    assert!(
        film.clone()
            .cue(25, 29, vec![], vec![sound.clone()])
            .is_err()
    );
    let layer = Layer::circle("blink", 100., 80., 12., Color::rgb(1., 0., 0.))
        .animate(Animation::linear("x", [(0, 100.), (4, 180.)]));
    let scene = film
        .cue(10, 15, vec![layer], vec![sound])?
        .validated_scene()?;
    let track = &scene.audio.as_ref().unwrap().tracks[0];
    assert_eq!((track.start_frame, track.end_frame), (10, 19));
    assert!(scene.evaluate_tree(9).unwrap().layers.is_empty());
    assert_eq!(scene.layers[0].evaluated_transform(12).x, 140.);
    assert!(scene.evaluate_tree(15).unwrap().layers.is_empty());
    Ok(())
}

#[test]
fn handoff_requires_matched_solved_contact_and_single_owner() -> Result<(), String> {
    use rve_compose::scene::FrameSample;
    let make = |giver: bool, shift: f64, rotation: f64, extra: bool| -> Result<Film, String> {
        let x = if giver { 62. } else { 138. + shift };
        let key = BodyKey {
            frame: 0,
            pelvis: [x, 100.],
            wrists: [[x - 28., 80.], [x + 28., 80.]],
            ankles: [[x - 6., 147.], [x + 6., 147.]],
            head_degrees: 0.,
        };
        let mut keys = vec![key];
        if extra {
            keys.push(BodyKey { frame: 5, ..key });
        }
        let arm = if giver { Arm::Right } else { Arm::Left };
        let rig = carrying_rig(
            100.,
            &keys,
            arm,
            [if giver { 0. } else { 20. }, 0.],
            &vec![rotation; keys.len()],
        )?;
        Ok(Film::new(200, 200, 30, 10).rig(rig).add(
            Layer::rect("pass", 0., 0., 20., 8., Color::rgb(1., 0., 0.)).attached("held-item"),
        ))
    };
    let giver = make(true, 0., 0., false)?;
    for (dx, yaw) in [(2., 0.), (0., 10.)] {
        assert!(
            giver
                .clone()
                .handoff(make(false, dx, yaw, false)?, 5)
                .unwrap_err()
                .contains("misalignment")
        );
    }
    let other = make(false, 0., 0., false)?.redraw(Layer::circle(
        "pass",
        0.,
        0.,
        8.,
        Color::rgb(1., 0., 0.),
    ))?;
    assert!(
        giver
            .clone()
            .handoff(other, 5)
            .unwrap_err()
            .contains("artwork")
    );
    for extra in [false, true] {
        let scene = giver
            .clone()
            .handoff(make(false, 0., 0., extra)?, 5)?
            .validated_scene()?;
        // Exercise the common-clock fast path and independently timed child rigs.
        for tick in 0..40 {
            let sample = FrameSample::new(tick / 4, (tick % 4) as u32, 4).unwrap();
            let tree = scene.evaluate_tree_sample(sample).unwrap();
            let visible: Vec<_> = if extra {
                tree.layers
                    .iter()
                    .flat_map(|g| g.child.as_ref().unwrap().layers.iter())
                    .collect()
            } else {
                tree.layers.iter().collect()
            };
            assert_eq!(visible.len(), 1);
            let [x, y] = visible[0].rig.unwrap().source.matrix.point(0., 0.);
            assert!((x - 90.).abs() < 1e-8 && (y - 80.).abs() < 1e-8);
            if !extra {
                assert_eq!(
                    visible[0].layer.id,
                    if tick < 20 { "pass" } else { "receiver-pass" }
                );
            }
        }
    }
    Ok(())
}

#[test]
fn compound_paths_respect_overlap_clock_and_paint_barriers() -> Result<(), String> {
    use rve_compose::design::Pen;
    let pane = |id: &str, x: f64, color: Color| {
        Pen::default()
            .start([x, 0.])
            .line([x + 8., 0.])
            .line([x + 8., 8.])
            .line([x, 8.])
            .close()
            .draw(id, color, true, None)
    };
    let red = Color::rgb(1., 0., 0.);
    let blue = Color::rgb(0., 0., 1.);
    let film = Film::new(1080, 1920, 30, 12).add(pane("a", 0., red));
    let original = film
        .clone()
        .add(pane("b", 16., blue))
        .add(pane("c", 8., red));
    let batched = original.clone().batch_static()?.validated_scene()?;
    assert_eq!(batched.layers.len(), 2);
    assert_eq!(original.validated_scene()?.layers.len(), 3);
    for blocker in [
        pane("b", 10., blue),
        pane("b", 40., blue).opacity(0.9),
        pane("b", 40., blue).animate(Animation::linear("x", [(0, 0.), (8, 1.)])),
    ] {
        assert_eq!(
            film.clone()
                .add(blocker)
                .add(pane("c", 8., red))
                .batch_static()?
                .validated_scene()?
                .layers
                .len(),
            3
        );
    }
    for other in [
        pane("b", 7., red),
        pane("b", 8., red).frames(3, 9),
        pane("b", 10., blue),
    ] {
        assert_eq!(
            film.clone()
                .add(other)
                .batch_static()?
                .validated_scene()?
                .layers
                .len(),
            2
        );
    }
    assert!(
        film.clone()
            .add(pane("a", 30., red))
            .batch_static()
            .is_err()
    );
    // The 129th layer hits the original work limit. Only disjoint paints can compact.
    let mut many = Film::new(1080, 1920, 30, 12);
    for i in 0..129 {
        many = many.add(pane(&format!("win{i}"), f64::from(i) * 8., red));
    }
    assert!(many.validated_scene().unwrap_err().contains("pixel work"));
    let merged = many.batch_static()?.validated_scene()?;
    assert_eq!(merged.layers.len(), 1);
    let rve_compose::scene::Content::Vector { shape } = &merged.layers[0].content else {
        panic!("expected vector")
    };
    let rve_compose::scene::vector::VectorSource::Inline { path } = &shape.source else {
        panic!("expected path")
    };
    assert_eq!(path.commands.len(), 129 * 5);
    Ok(())
}

#[cfg(feature = "text-fit")]
#[test]
fn list_uses_font_geometry_and_shared_word_clock() -> Result<(), String> {
    use rve_compose::cues::CueList;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let mut audio = rve_compose::Audio::new(48000, 1);
    let mut rows = vec![];
    for (i, phrase) in [
        "İlk çizgi",
        "Bakış ve hareket",
        "Gölge ile derinlik",
        "Karakterin yüz ifadesini değiştir",
        "Son dokunuş",
    ]
    .into_iter()
    .enumerate()
    {
        let start = rows
            .iter()
            .map(|(r, _): &(std::ops::Range<u32>, Vec<Layer>)| r.end)
            .next_back()
            .unwrap_or(0);
        let mut end = start;
        for word in phrase.split_whitespace() {
            let t = 1601 + u64::from(end) * 8000;
            audio = audio.word(word, t, t + 7800);
            end += 1;
        }
        rows.push((
            start..end,
            vec![Layer::circle(
                format!("example{i}"),
                100.,
                70.,
                20.,
                Color::rgb(1., 0., 0.),
            )],
        ));
    }
    let style = |min| CueList {
        id: "list".into(),
        font: "sans".into(),
        origin: [20., 160.],
        width: 320.,
        row_height: 74.,
        sizes: [min, 36.],
        base: Color::rgb(1., 1., 1.),
        accent: Color::rgb(1., 0.6, 0.),
    };
    let build = || {
        Film::new(360, 640, 30, 100)
            .background(Color::rgba(0., 0., 0., 0.))
            .font(Font::new("sans", "NotoSans-Regular.ttf", "Noto Sans"))
            .audio(audio.clone())
    };
    assert!(
        build()
            .spoken_list(&root, style(36.), rows.clone())
            .unwrap_err()
            .contains("does not fit")
    );
    let scene = build()
        .spoken_list(&root, style(16.), rows)?
        .validated_scene()?;
    let mut renderer = rve_render::Renderer::new(&scene, &root).map_err(|e| e.to_string())?;
    for i in 0..5 {
        let label = &scene.layers[i];
        let b = renderer
            .measure_text_layout(label)
            .map_err(|e| e.to_string())?
            .bounds;
        assert!(label.transform.x + b.left >= 20. && label.transform.x + b.right <= 340.);
        let top = 160. + i as f64 * 74.;
        assert!(label.transform.y + b.top >= top && label.transform.y + b.bottom <= top + 74.);
        let art = &scene.layers[6 + i * 2];
        let marker = &scene.layers[5 + i * 2];
        assert_eq!(
            (art.start_frame, art.end_frame),
            (marker.start_frame, marker.end_frame)
        );
        let first = label.karaoke.as_ref().unwrap().bindings[0].cue_index;
        assert_eq!(art.start_frame, 2 + 5 * u64::from(first));
    }
    // Inspect actual pixels through every change of word, including a reverse seek.
    // Exclude the moving marker from the alpha comparison, but check it separately.
    let idle = renderer.render(&scene, 0).map_err(|e| e.to_string())?;
    let words = scene.audio.as_ref().unwrap().word_cues.len() as u32;
    for word in (0..words).chain([0]) {
        let frame = renderer
            .render(&scene, 2 + u64::from(word) * 5)
            .map_err(|e| e.to_string())?;
        let active = scene.layers[..5]
            .iter()
            .position(|l| {
                l.karaoke
                    .as_ref()
                    .unwrap()
                    .bindings
                    .iter()
                    .any(|b| b.cue_index == word)
            })
            .unwrap();
        for row in 0..5 {
            let mut accent = false;
            let mut marker = false;
            for y in 160 + row * 74..160 + (row + 1) * 74 {
                for x in 20..340 {
                    let i = (y * 360 + x) * 4;
                    let pixel = &frame.rgba[i..i + 4];
                    if x < 28 {
                        marker |= pixel[3] > 128;
                    } else {
                        assert_eq!(pixel[3], idle.rgba[i + 3], "word {word} at {x},{y}");
                        accent |= pixel[3] > 128 && pixel[0] > 200 && pixel[2] < 40;
                    }
                }
            }
            assert_eq!(
                (accent, marker),
                (row == active, row == active),
                "word {word} row {row}"
            );
        }
    }
    Ok(())
}

#[test]
fn moving_board_detects_both_crossings_and_matches_the_native_camera() -> Result<(), String> {
    use rve_compose::{
        scene::{FrameSample, scene3d_eval::sample_scene3d},
        studio::WorldMark,
    };
    let a = [WorldMark {
        frame: 0,
        point: [-1., 1., 0.],
    }];
    let b = [WorldMark {
        frame: 0,
        point: [1., 1., 0.],
    }];
    let stage = Stage::studio(320, 180)
        .pedestal("table", 0.7, 0.4, Finish::Walnut)
        .orbit([0., 1., 0.], 4., 0., [0., 360.], 288)?;
    let board = stage.moving_dialogue_board([&a, &b], 289)?;
    assert_eq!(board.views().len(), 289);
    assert_eq!(board.axis_breaks(), &[[72, 217]]);
    let layers = board.overlay("map", [0., 0., 320., 180.])?;
    // The same two camera markers carry all 289 poses, including two exact edge-on frames.
    assert_eq!(layers.len(), 6);
    let scene = layers
        .into_iter()
        .fold(Film::new(320, 180, 24, 289), Film::add)
        .validated_scene()?;
    let mut renderer_positions = Vec::new();
    for (frame, view) in board.views().iter().enumerate() {
        let pose = sample_scene3d(
            &stage.0,
            FrameSample::integer(frame as u64),
            289,
            &Default::default(),
            "stage",
        )
        .map_err(|e| e.to_string())?
        .camera()
        .pose;
        assert_eq!(pose.translation, view.camera);
        let active: Vec<_> = scene.layers[4..]
            .iter()
            .filter_map(|l| {
                let t = l.evaluated_transform(frame as u64);
                (t.opacity > 0.).then_some((l.id.as_str(), t))
            })
            .collect();
        assert_eq!(active.len(), 1);
        let (id, t) = active[0];
        assert_eq!(id == "map-camera-1-0", (72..=216).contains(&frame));
        // Four world units correspond to 63 px on the shared panel scale.
        assert!((t.x - 160. - pose.translation[0] * 15.75).abs() < 1e-7);
        assert!((t.y - 90. - pose.translation[2] * 15.75).abs() < 1e-7);
        let (sin, cos) = t.rotation_degrees.to_radians().sin_cos();
        assert!((cos - view.forward[0]).abs() < 1e-7 && (sin - view.forward[2]).abs() < 1e-7);
        renderer_positions.push(t);
    }
    assert!((renderer_positions[0].x - renderer_positions[288].x).abs() < 1e-7);
    Ok(())
}

#[test]
fn moving_board_tracks_walking_speakers_and_rejects_collapsed_axes() -> Result<(), String> {
    use rve_compose::studio::WorldMark;
    let mark = |frame, x, z| WorldMark {
        frame,
        point: [x, 1., z],
    };
    let stage = Stage::studio(320, 180).pedestal("table", 0.7, 0.4, Finish::Walnut);
    let a = [mark(0, -1., 0.), mark(10, -1., 8.), mark(20, -1., 0.)];
    let b = [mark(0, 1., 0.), mark(10, 1., 8.), mark(20, 1., 0.)];
    let board = stage.moving_dialogue_board([&a, &b], 25)?;
    assert_eq!(board.axis_breaks(), &[[8, 13]]);
    assert_eq!(board.views()[10].screen, [None, None]);
    let layers = board.overlay("map", [0., 0., 320., 180.])?;
    let scene = layers
        .into_iter()
        .fold(Film::new(320, 180, 24, 25), Film::add)
        .validated_scene()?;
    for frame in 0..25 {
        let actor = scene.layers[2].evaluated_transform(frame);
        let other = scene.layers[3].evaluated_transform(frame);
        let line = scene.layers[1].evaluated_transform(frame);
        assert_eq!([actor.x, actor.y], [line.x, line.y]);
        assert!((line.scale_x - (other.x - actor.x)).abs() < 1e-7);
        let depth = 0.8 * (10. - (frame as f64 - 10.).abs()).max(0.);
        assert!((actor.y - 27. - depth * 15.75).abs() < 1e-7);
    }
    let cross = [mark(0, 1., 0.), mark(10, -3., 8.)];
    assert!(
        stage
            .moving_dialogue_board([&a, &cross], 25)
            .unwrap_err()
            .contains("frame 5")
    );
    assert!(stage.moving_dialogue_board([&[], &b], 25).is_err());
    assert!(stage.moving_dialogue_board([&a, &b], 36_001).is_err());
    Ok(())
}

#[cfg(feature = "text-fit")]
#[test]
fn rotating_axis_colors_warning_pixels_and_holds_during_seeks() -> Result<(), String> {
    use rve_compose::studio::WorldMark;
    let mark = |frame, x, z| WorldMark {
        frame,
        point: [x, 1., z],
    };
    // Both speakers turn around the center. They never coincide in XZ.
    let a = [mark(0, -1., 0.), mark(6, 0., -1.), mark(12, 1., 0.)];
    let b = [mark(0, 1., 0.), mark(6, 0., 1.), mark(12, -1., 0.)];
    let stage = Stage::studio(320, 180).pedestal("table", 0.7, 0.4, Finish::Walnut);
    let board = stage.moving_dialogue_board([&a, &b], 13)?;
    assert_eq!(board.axis_breaks(), &[[6, 13]]);
    let film = board
        .overlay("test", [0., 0., 320., 180.])?
        .into_iter()
        .fold(Film::new(320, 180, 24, 13), Film::add);
    let scene = film.validated_scene()?;
    let mut renderer =
        rve_render::Renderer::new(&scene, std::path::Path::new(".")).map_err(|e| e.to_string())?;
    let mut saved = None;
    for frame in [0, 5, 6, 9, 12, 5] {
        let image = renderer.render(&scene, frame).map_err(|e| e.to_string())?;
        let sample = |x: usize, y: usize| &image.rgba[(320 * y + x) * 4..(320 * y + x + 1) * 4];
        // The map spans Z=-1..6. Its arrow starts at (160,153) and points up.
        let pixel = sample(160, 147);
        assert!(pixel[0] > 200);
        assert_eq!(pixel[1] < 100, frame >= 6);
        let line = scene.layers[1].evaluated_transform(frame);
        let other = scene.layers[3].evaluated_transform(frame);
        let (sin, cos) = line.rotation_degrees.to_radians().sin_cos();
        assert!((line.x + line.scale_x * cos - other.x).abs() < 1e-7);
        assert!((line.y + line.scale_x * sin - other.y).abs() < 1e-7);
        if frame == 5 {
            if let Some(first) = &saved {
                assert!(first == &image.rgba);
            }
            saved = Some(image.rgba);
        }
    }
    Ok(())
}

#[cfg(feature = "text-fit")]
#[test]
fn roster_tracks_names_and_counts_without_restarting_the_clock() -> Result<(), String> {
    use rve_compose::studio::{Billboard, WorldMark};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let white = Color::rgb(1., 1., 1.);
    let mark = |frame, x, z| WorldMark {
        frame,
        point: [x, 0., z],
    };
    let stage = || Stage::studio(320, 180).terrain("hill", [4., 3.], 0.1, 4, Finish::Stone);
    let moving = || {
        stage().follow(
            &[mark(0, -0.4, 0.), mark(11, 0.4, 0.)],
            [0., 0., 6.],
            [0.; 3],
        )
    };
    let mut cast = Billboard::formation(
        3,
        1,
        [1., 1.],
        &[mark(0, 0., 0.), mark(5, 0.25, 0.)],
        |r, _| {
            let name = ["Ece", "Can", "Ada"][r as usize];
            Ok((
                Film::new(72, 72, 30, 12)
                    .font(Font::new("sans", "NotoSans-Regular.ttf", "Noto Sans"))
                    .add(Layer::text(
                        format!("label_{name}"),
                        name,
                        4.,
                        1.,
                        18.,
                        white,
                        "sans",
                    ))
                    .add(
                        Layer::circle(format!("body_{name}"), 22., 49., 9., Color::rgb(1., 0., 0.))
                            .animate(Animation::new(
                                "x",
                                vec![Keyframe::linear(0, 22.), Keyframe::linear(11, 48.)],
                            )),
                    ),
                [36., 36.],
                0.025,
            ))
        },
    )?;
    for (i, a) in cast.iter_mut().enumerate() {
        for m in &mut a.path {
            m.point[0] += (i as f64 - 1.) * 2.;
        }
    }
    cast[0].path.push(mark(9, -1.75, -3.));
    let counter = |n: usize, f: u32| {
        vec![Layer::text(
            format!("total_{f}"),
            format!("Kadro {n}"),
            6.,
            6.,
            16.,
            white,
            "sans",
        )]
    };
    let windows = vec![vec![1..3, 6..11], vec![3..10, 11..12], vec![7..10]];
    let mut runs = Vec::new();
    let scene = moving()?
        .roster_cast(
            cast.iter().cloned().zip(windows.clone()).collect(),
            None,
            |n, f| {
                runs.push((n, f));
                counter(n, f)
            },
        )?
        .validated_scene()?;
    assert_eq!(runs, [(0, 0), (1, 1), (2, 6), (3, 7), (1, 10)]);
    let mut renderer = rve_render::Renderer::new(&scene, &root).map_err(|e| e.to_string())?;
    // Build a fresh dense reference with only the actors present on this frame.
    for frame in [9, 0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 9] {
        let active: Vec<_> = cast
            .iter()
            .zip(&windows)
            .filter(|(_, w)| w.iter().any(|s| s.contains(&frame)))
            .map(|(a, _)| a.clone())
            .collect();
        let n = active.len();
        // Invisible actors must be absent before child plans and GPU targets.
        let tree = scene.evaluate_tree(frame.into()).unwrap();
        let scheduled = &tree.layers[1].child.as_ref().unwrap().layers;
        assert_eq!(scheduled.len(), n, "expanded absent actors at {frame}");
        assert!(scheduled.iter().all(|actor| actor.child.is_some()));
        let reference = if n == 0 {
            Film::new(320, 180, 30, 12)
                .font(Font::new("sans", "NotoSans-Regular.ttf", "Noto Sans"))
                .add(moving()?.layer("backdrop"))
        } else {
            moving()?.paper_cast(active, None)?
        };
        let reference = reference.add(counter(n, 0).remove(0)).validated_scene()?;
        let mut dense = rve_render::Renderer::new(&reference, &root).map_err(|e| e.to_string())?;
        let expected = dense
            .render(&reference, frame.into())
            .map_err(|e| e.to_string())?;
        let actual = renderer
            .render(&scene, frame.into())
            .map_err(|e| e.to_string())?;
        assert!(actual.rgba == expected.rgba, "roster mismatch at {frame}");
    }
    // A late arrival must use the final path mark with a static camera.
    let late = stage()
        .roster_cast(
            vec![(cast[2].clone(), std::iter::once(8..12).collect())],
            None,
            |_, _| vec![],
        )?
        .validated_scene()?;
    let tree = late.evaluate_tree(8).unwrap();
    let t = tree.layers[1].child.as_ref().unwrap().layers[0]
        .layer
        .evaluated_transform(8);
    assert!((t.x - (2.25 - 36. * 0.025)).abs() < 1e-9);
    for bad in [
        vec![],
        vec![1..4, 3..5],
        vec![1..3, 3..4],
        vec![2..5, 6..13],
        vec![1..2, 4..4],
    ] {
        assert!(
            stage()
                .roster_cast(vec![(cast[0].clone(), bad)], None, |_, _| vec![])
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn jump_route_leads_the_foot_and_checks_between_frames() -> Result<(), String> {
    use rve_compose::scene::{FrameSample, scene3d_eval::sample_scene3d};
    use rve_compose::studio::{JumpRoute, PlatformStop, WorldMark};
    let stop = |frame, takeoff, point| PlatformStop {
        arrival: WorldMark { frame, point },
        takeoff,
        half_xz: [0.5, 0.5],
    };
    let stops = [
        stop(0, 8, [-2., 0., 1.]),
        stop(20, 29, [0., 0.4, 0.]),
        stop(43, 49, [2., -0.1, 0.]),
    ];
    let route = JumpRoute::plan(&stops, [0.2; 2], 1., 6)?;
    assert_eq!(route.landings, [20, 43]);
    let s = Stage::studio(360, 640)
        .pedestal("sole", 0.2, 0.2, Finish::Stone)
        .travel(&["sole"], &route.feet)?
        .follow(&route.camera, [0., 2., 6.], [0., 0.5, 0.])?;
    // Check all planted frames through the actual native interpolation.
    for (i, p) in stops.iter().enumerate() {
        for f in p.arrival.frame..=p.takeoff {
            let sample = sample_scene3d(
                &s.0,
                FrameSample::integer(f.into()),
                50,
                &Default::default(),
                "hop",
            )
            .unwrap();
            let [x, y, z] = sample.objects()[0].transform.pose.translation;
            assert_eq!([x, z], [p.arrival.point[0], p.arrival.point[2]]);
            assert!((y + 0.1 - p.arrival.point[1]).abs() < 1e-10);
            if i < 2 && f == p.takeoff {
                let cam = route.camera.iter().find(|m| m.frame == f).unwrap();
                assert!(cam.point[0] > x && cam.point[0] < stops[i + 1].arrival.point[0]);
            }
        }
    }
    assert!(JumpRoute::plan(&stops, [0.51; 2], 1., 6).is_err());
    assert!(JumpRoute::plan(&stops, [0.1; 2], 1., 9).is_err());
    // A narrow future tower sits between samples 2 and 3 on the first jump.
    let tunnel = [
        stop(0, 2, [0.; 3]),
        stop(4, 6, [8., 0., 0.]),
        stop(10, 12, [2., 2., 0.]),
    ];
    let err = JumpRoute::plan(&tunnel, [0.1; 2], 1., 1).unwrap_err();
    assert!(err.contains("platform 2 between frames 2 and 3"), "{err}");
    Ok(())
}

#[test]
fn bounced_origin_matches_only_the_declared_contact_frames() -> Result<(), String> {
    let route = BounceTrack::falling(4, 16, 88., 262., 0.4, 2)?;
    assert_eq!(
        route.contacts,
        vec![(16, 1.), (26, 10. / 24.), (30, 4. / 24.)]
    );
    let scene = Film::new(360, 360, 30, 56)
        .add(Layer::circle("coin", 180., 88., 40., Color::rgb(1., 0., 0.)).animate(route.vertical))
        .validated_scene()?;
    for frame in 0..56 {
        let y = scene.layers[0].evaluated_transform(frame).y;
        assert!(y <= 262.);
        assert_eq!(y == 262., matches!(frame, 16 | 26 | 30..));
        if frame <= 4 {
            assert_eq!(y, 88.);
        }
    }
    assert_eq!(
        BounceTrack::falling(0, 4, 0., 10., 0.1, 20)?.contacts.len(),
        1
    );
    assert!(BounceTrack::falling(0, 0, 0., 1., 0.5, 1).is_err());
    assert!(BounceTrack::falling(0, 4, 4., 1., 0.5, 1).is_err());
    assert!(BounceTrack::falling(u32::MAX - 8, u32::MAX, 0., 10., 0.5, 1).is_err());
    Ok(())
}
