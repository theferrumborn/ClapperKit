//! Verify source-aware fit geometry and actual CPU clipping without creating images.
use rve_project::{
    Project,
    image_box::{ImageFit, prepare_static_image_box_for_owner_with_fit},
    text_box::TextBoxAlign,
};
use rve_render::{Backend, Renderer};
use serde_json::json;
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn project() -> Project {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("image-fit-modes-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // Copy a checked-in source instead of generating a new image.
    fs::copy(
        base.join("examples/native3d-textured/pattern.png"),
        root.join("source.png"),
    )
    .unwrap();
    let scene = json!({"schema_version":20,"name":"fit modes","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"photo","kind":"png","path":"source.png"}],
        "layers":[{"id":"photo","color":[1,1,1,1],"content":{"type":"image","asset":"photo","width":5,"height":19}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    Project::open(&root.join("scene.json")).unwrap()
}

#[test]
fn modes_preserve_geometry_and_clip_only_when_needed() {
    let project = project();
    let rectangle = [20.0, 20.0, 40.0, 20.0];
    for (mode, expected, clipped) in [
        (ImageFit::Contain, [30.0, 20.0, 20.0, 20.0], false),
        (ImageFit::Cover, [20.0, 10.0, 40.0, 40.0], true),
        (ImageFit::Fill, [20.0, 20.0, 40.0, 20.0], false),
        (ImageFit::None, [8.0, -2.0, 64.0, 64.0], true),
        (ImageFit::ScaleDown, [30.0, 20.0, 20.0, 20.0], false),
    ] {
        let result = prepare_static_image_box_for_owner_with_fit(
            &project,
            None,
            "photo",
            rectangle,
            [TextBoxAlign::Center; 2],
            mode,
        )
        .unwrap();
        assert_eq!(result.source_size, [64, 64]);
        assert_eq!(result.fitted_rectangle, expected, "{mode:?}");
        assert_eq!(result.scene.layers[0].mask.is_some(), clipped, "{mode:?}");
        rve_project::validate(&result.scene).unwrap();
    }
    let cover_end = prepare_static_image_box_for_owner_with_fit(
        &project,
        None,
        "photo",
        rectangle,
        [TextBoxAlign::End; 2],
        ImageFit::Cover,
    )
    .unwrap();
    assert_eq!(cover_end.fitted_rectangle, [20.0, 0.0, 40.0, 40.0]);
    let down = prepare_static_image_box_for_owner_with_fit(
        &project,
        None,
        "photo",
        [0.0, 0.0, 100.0, 80.0],
        [TextBoxAlign::Center; 2],
        ImageFit::ScaleDown,
    )
    .unwrap();
    assert_eq!(down.fitted_rectangle, [18.0, 8.0, 64.0, 64.0]);
}

#[test]
fn cover_mask_clips_cpu_pixels_without_altering_interior() {
    let project = project();
    let result = prepare_static_image_box_for_owner_with_fit(
        &project,
        None,
        "photo",
        [20.0, 20.0, 40.0, 20.0],
        [TextBoxAlign::Center; 2],
        ImageFit::Cover,
    )
    .unwrap();
    let mut unmasked = result.scene.clone();
    unmasked.layers[0].mask = None;
    let mut a =
        Renderer::new_with_inputs(&result.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut b =
        Renderer::new_with_inputs(&unmasked, project.render_inputs.clone(), Backend::Cpu).unwrap();
    let actual = a.render(&result.scene, 0).unwrap();
    let reference = b.render(&unmasked, 0).unwrap();
    let mut visible = 0;
    for y in 0..80 {
        for x in 0..100 {
            let i = (y * 100 + x) * 4;
            let pixel = &actual.rgba[i..i + 4];
            if !(20..60).contains(&x) || !(20..40).contains(&y) {
                assert_eq!(pixel[3], 0, "outside box ({x},{y})");
            }
            if (21..59).contains(&x) && (21..39).contains(&y) {
                assert_eq!(pixel, &reference.rgba[i..i + 4], "inside box ({x},{y})");
                if pixel[3] != 0 {
                    visible += 1;
                }
            }
        }
    }
    assert!(visible > 0);
}

#[test]
fn svg_cover_uses_fractional_centered_geometry() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = base
        .join(".tmp")
        .join(format!("svg-fit-modes-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::copy(
        base.join("examples/vector-original.svg"),
        root.join("source.svg"),
    )
    .unwrap();
    let scene = json!({"schema_version":20,"name":"svg fit","width":100,"height":80,
        "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
        "fonts":[],"assets":[{"id":"art","kind":"svg","path":"source.svg"}],
        "layers":[{"id":"art","color":[1,1,1,1],"content":{"type":"svg","asset":"art","width":5,"height":19}}]});
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
    let project = Project::open(&root.join("scene.json")).unwrap();
    let fitted = rve_project::image_box::prepare_static_svg_box_for_owner_with_fit(
        &project,
        None,
        "art",
        [20.0, 20.0, 40.0, 20.0],
        [TextBoxAlign::Center; 2],
        ImageFit::Cover,
    )
    .unwrap();
    assert_eq!(fitted.source_viewport, [256.0, 160.0]);
    assert_eq!(fitted.fitted_rectangle, [20.0, 17.5, 40.0, 25.0]);
    assert!(fitted.scene.layers[0].mask.is_some());
    rve_project::validate(&fitted.scene).unwrap();
    let mut renderer =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let frame = renderer.render(&fitted.scene, 0).unwrap();
    let mut visible = 0;
    for y in 0..80 {
        for x in 0..100 {
            let alpha = frame.rgba[(y * 100 + x) * 4 + 3];
            if !(20..60).contains(&x) || !(20..40).contains(&y) {
                assert_eq!(alpha, 0, "outside SVG box ({x},{y})");
            } else if alpha > 0 {
                visible += 1;
            }
        }
    }
    assert!(visible > 0);
}

#[test]
fn cover_rejects_existing_masks_and_rotated_layers_without_mutation() {
    let mut project = project();
    let fitted = prepare_static_image_box_for_owner_with_fit(
        &project,
        None,
        "photo",
        [20.0, 20.0, 40.0, 20.0],
        [TextBoxAlign::Center; 2],
        ImageFit::Cover,
    )
    .unwrap();
    project.scene.layers[0].mask = fitted.scene.layers[0].mask.clone();
    let before = serde_json::to_vec(&project.scene).unwrap();
    assert!(
        prepare_static_image_box_for_owner_with_fit(
            &project,
            None,
            "photo",
            [20.0, 20.0, 40.0, 20.0],
            [TextBoxAlign::Center; 2],
            ImageFit::Cover
        )
        .is_err()
    );
    assert_eq!(serde_json::to_vec(&project.scene).unwrap(), before);
    project.scene.layers[0].mask = None;
    project.scene.layers[0].transform.rotation_degrees = 10.0;
    let before = serde_json::to_vec(&project.scene).unwrap();
    assert!(
        prepare_static_image_box_for_owner_with_fit(
            &project,
            None,
            "photo",
            [20.0, 20.0, 40.0, 20.0],
            [TextBoxAlign::Center; 2],
            ImageFit::Cover
        )
        .is_err()
    );
    assert_eq!(serde_json::to_vec(&project.scene).unwrap(), before);
}

#[test]
#[ignore = "requires a GPU-enabled build and an actual GPU adapter"]
fn selected_gpu_cover_matches_cpu_when_explicitly_enabled() {
    let project = project();
    let fitted = prepare_static_image_box_for_owner_with_fit(
        &project,
        None,
        "photo",
        [20.0, 20.0, 40.0, 20.0],
        [TextBoxAlign::Center; 2],
        ImageFit::Cover,
    )
    .unwrap();
    let mut cpu =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Cpu)
            .unwrap();
    let mut gpu =
        Renderer::new_with_inputs(&fitted.scene, project.render_inputs.clone(), Backend::Gpu)
            .unwrap();
    // Record the actual adapter instead of attributing results to a presumed device.
    eprintln!(
        "GPU adapter: {}",
        gpu.gpu_adapter_info().unwrap_or("unreported")
    );
    let a = cpu.render(&fitted.scene, 0).unwrap();
    let b = gpu.render(&fitted.scene, 0).unwrap();
    let max_delta = a
        .rgba
        .iter()
        .zip(&b.rgba)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap();
    eprintln!("CPU/GPU maximum channel delta: {max_delta}");
    assert!(
        max_delta <= 3,
        "CPU/GPU maximum channel difference: {max_delta}"
    );
}
