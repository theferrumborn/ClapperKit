//! Independent pivot and held-pose checks for arbitrary-angle image cutouts.
use rve_project::style::{self, CutoutLayout, RecipeRequest};
use rve_render::Renderer;
use rve_scene::{Content, Property};
use std::path::Path;

fn layout() -> CutoutLayout {
    serde_json::from_str(include_str!(
        "../../../examples/collage-recipes/held.layout.json"
    ))
    .unwrap()
}
fn request() -> RecipeRequest {
    style::parse_request(include_bytes!(
        "../../../examples/collage-recipes/held.request.json"
    ))
    .unwrap()
}

#[test]
fn arbitrary_held_angles_keep_pivots_and_independent_event_boundaries() {
    let layout = layout();
    let request = request();
    let definition = style::prepare_cutout_recipe(&layout).unwrap();
    let scene = style::compile(&definition, &request).unwrap().scene;
    for cut in &layout.cutouts {
        let owner = scene
            .layers
            .iter()
            .find(|l| l.id == format!("r.held.{}", cut.role))
            .unwrap();
        let Content::Image { width, height, .. } = owner.content else {
            panic!("direct image required")
        };
        assert_eq!((width, height), (cut.width, cut.height));
        assert!(scene.compositions.is_empty());
        let track = |property| {
            owner
                .animations
                .iter()
                .find(|t| t.property == property)
                .unwrap()
        };
        for frame in 0..60 {
            let angle = track(Property::RotationDegrees)
                .evaluate(frame)
                .to_radians();
            let px = track(Property::X).evaluate(frame) + angle.cos() * cut.pivot_x
                - angle.sin() * cut.pivot_y;
            let py = track(Property::Y).evaluate(frame)
                + angle.sin() * cut.pivot_x
                + angle.cos() * cut.pivot_y;
            // The invariant is computed from evaluated scene tracks, independently
            // of the preparer's expression generation.
            assert!((px - (cut.x + cut.pivot_x)).abs() < 1e-9);
            assert!((py - (cut.y + cut.pivot_y)).abs() < 1e-9);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/collage-recipes");
    let mut renderer = Renderer::new(&scene, &root).unwrap();
    let pixels =
        [0, 9, 10, 17, 18, 34, 35, 44, 45, 59].map(|f| renderer.render(&scene, f).unwrap().rgba);
    assert_eq!(pixels[0], pixels[1]);
    assert_ne!(pixels[1], pixels[2]);
    assert_eq!(pixels[2], pixels[3]);
    assert_ne!(pixels[3], pixels[4]);
    assert_eq!(pixels[4], pixels[5]);
    assert_ne!(pixels[5], pixels[6]);
    assert_eq!(pixels[6], pixels[7]);
    assert_ne!(pixels[7], pixels[8]);
    assert_eq!(pixels[8], pixels[9]);
}

#[test]
fn cutout_limits_and_compiler_event_order_are_enforced() {
    let original = layout();
    let mut single = original.clone();
    single.cutouts.truncate(1);
    single.cutouts[0].poses.truncate(1);
    assert!(style::compile(&style::prepare_cutout_recipe(&single).unwrap(), &request()).is_ok());
    let mut invalid = original.clone();
    invalid.cutouts[0].pivot_x = 101.0;
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    invalid = original.clone();
    invalid.cutouts[0].poses[0].rotation_degrees = f64::NAN;
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    invalid = original.clone();
    invalid.cutouts[0].poses[0].rotation_degrees = 3601.0;
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    invalid = original.clone();
    invalid.cutouts[1].role = invalid.cutouts[0].role.clone();
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    invalid = original.clone();
    let duplicate = invalid.cutouts[0].poses[0].clone();
    invalid.cutouts[0].poses.push(duplicate);
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    let mut input: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../examples/collage-recipes/held.request.json"
    ))
    .unwrap();
    input["timeline"]["events"]["left_1"] = 50.into();
    assert!(
        style::compile(
            &style::prepare_cutout_recipe(&original).unwrap(),
            &serde_json::from_value(input).unwrap()
        )
        .is_err()
    );
    // Both admission extrema compile to the existing runtime graph.
    for count in [1, 8] {
        let mut l = original.clone();
        l.cutouts.truncate(1);
        let mut input: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../examples/collage-recipes/held.request.json"
        ))
        .unwrap();
        l.cutouts[0].poses = (0..32)
            .map(|i| {
                let event = format!("pose_{i}");
                input["timeline"]["events"][&event] = (i as u64).into();
                style::CutoutPose {
                    event,
                    rotation_degrees: i as f64 * 7.125,
                }
            })
            .collect();
        l.cutouts = (0..count)
            .map(|i| {
                let mut c = l.cutouts[0].clone();
                c.role = format!("part_{i}");
                c
            })
            .collect();
        assert!(
            style::compile(
                &style::prepare_cutout_recipe(&l).unwrap(),
                &serde_json::from_value(input).unwrap()
            )
            .is_ok()
        );
    }
    invalid = original.clone();
    invalid.cutouts = vec![original.cutouts[0].clone(); 9];
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
    invalid = original.clone();
    invalid.cutouts[0].poses = (0..33)
        .map(|i| style::CutoutPose {
            event: format!("pose_{i}"),
            rotation_degrees: 0.0,
        })
        .collect();
    assert!(style::prepare_cutout_recipe(&invalid).is_err());
}
