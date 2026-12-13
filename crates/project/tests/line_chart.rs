//! Check chart mapping and reveal timing against independent geometry and pixels.
use rve_project::style::{self, LineChartLayout, RecipeRequest};
use rve_render::Renderer;
use std::path::Path;
fn layout() -> LineChartLayout {
    serde_json::from_slice(include_bytes!("../../../examples/line-chart/layout.json")).unwrap()
}
fn request() -> RecipeRequest {
    style::parse_request(include_bytes!("../../../examples/line-chart/request.json")).unwrap()
}
#[test]
fn mapped_vertices_markers_and_reveal_are_independently_verified() {
    let l = layout();
    let definition = style::prepare_line_chart(&l).unwrap();
    let json = serde_json::to_value(&definition).unwrap();
    let expected = [
        [40.0, 160.0],
        [120.0, 200.0 / 3.0],
        [200.0, 340.0 / 3.0],
        [280.0, 20.0],
    ];
    for (i, p) in expected.iter().enumerate() {
        let command =
            &json["nodes"][1]["layer"]["content"]["shape"]["source"]["path"]["commands"][i];
        for axis in 0..2 {
            assert!((command["to"][axis].as_f64().unwrap() - p[axis]).abs() < 1e-9);
        }
    }
    let scene = style::compile(&definition, &request()).unwrap().scene;
    let segments: Vec<f64> = expected
        .windows(2)
        .map(|p| (p[1][0] - p[0][0]).hypot(p[1][1] - p[0][1]))
        .collect();
    let total: f64 = segments.iter().sum();
    let mut distance = 0.0;
    for (i, layer) in scene.layers[2..].iter().enumerate() {
        if i > 0 {
            distance += segments[i - 1];
        }
        let expected_frame = if i == expected.len() - 1 {
            70
        } else {
            10 + (60.0 * distance / total).ceil() as u64
        };
        assert_eq!(layer.start_frame, expected_frame);
    }
    let mut renderer = Renderer::new(&scene, Path::new(".")).unwrap();
    for (point, layer) in expected.iter().zip(&scene.layers[2..]) {
        let at = ((point[1].round() as usize) * 320 + point[0].round() as usize) * 4;
        let before = renderer.render(&scene, layer.start_frame - 1).unwrap();
        let visible = renderer.render(&scene, layer.start_frame).unwrap();
        assert_ne!(&before.rgba[at..at + 4], &[0, 255, 0, 255]);
        assert_eq!(&visible.rgba[at..at + 4], &[0, 255, 0, 255]);
    }
    let first = renderer.render(&scene, 0).unwrap();
    let mid = renderer.render(&scene, 40).unwrap();
    let before = renderer.render(&scene, 69).unwrap();
    let final_frame = renderer.render(&scene, 70).unwrap();
    assert_ne!(first, mid);
    assert_ne!(mid, final_frame);
    assert_eq!(final_frame, renderer.render(&scene, 89).unwrap());
    let at = (20 * 320 + 280) * 4;
    assert_ne!(&before.rgba[at..at + 4], &[0, 255, 0, 255]);
    assert_eq!(&final_frame.rgba[at..at + 4], &[0, 255, 0, 255]);
    // The first point is hidden before its reveal frame and is exactly green afterward.
    let at = (160 * 320 + 40) * 4;
    assert_ne!(&first.rgba[at..at + 4], &[0, 255, 0, 255]);
    assert_eq!(
        &renderer.render(&scene, 10).unwrap().rgba[at..at + 4],
        &[0, 255, 0, 255]
    );
}
#[test]
fn domain_order_geometry_limits_and_count_extrema_are_enforced() {
    let valid = layout();
    for n in [2, 128] {
        let mut l = valid.clone();
        l.points = (0..n)
            .map(|i| [3.0 * i as f64 / (n - 1) as f64, 1.5])
            .collect();
        assert!(style::compile(&style::prepare_line_chart(&l).unwrap(), &request()).is_ok());
    }
    for n in [0, 1, 129] {
        let mut l = valid.clone();
        l.points = vec![[0.0, 0.0]; n];
        assert!(style::prepare_line_chart(&l).is_err());
    }
    let mut l = valid.clone();
    l.points[1][0] = 0.0;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.points[1][1] = 4.0;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.x_domain = [3.0, 3.0];
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.marker_radius = f64::NAN;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.plot[2] = 0.0;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.reveal_end_frame = l.reveal_start_frame;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.x_domain = [0.0, 1e9];
    l.points = vec![[0.0, 1.0], [f64::from_bits(1), 1.0]];
    // The data is ordered but its entire mapped path collapses under rounding.
    assert!(style::prepare_line_chart(&l).is_err());
    l.marker_radius = 0.0;
    assert!(style::prepare_line_chart(&l).is_err());
    let mut l = valid.clone();
    l.marker_radius = 0.0;
    assert_eq!(
        style::compile(&style::prepare_line_chart(&l).unwrap(), &request())
            .unwrap()
            .scene
            .layers
            .len(),
        2
    );
}
