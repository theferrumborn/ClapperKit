//! Multi-series geometry and reveal use a common coordinate system.
use rve_project::style::{self, MultiLineChartLayout, MultiLineChartSeries};
use rve_render::Renderer;
use serde_json::{Value, json};
use std::path::Path;

fn layout() -> MultiLineChartLayout {
    MultiLineChartLayout {
        version: 1,
        series: vec![
            MultiLineChartSeries {
                points: vec![[0.0, 0.5], [3.0, 0.5]],
                reveal_start_frame: 10,
                reveal_end_frame: 30,
            },
            MultiLineChartSeries {
                points: vec![[0.0, 2.0], [3.0, 2.0]],
                reveal_start_frame: 40,
                reveal_end_frame: 60,
            },
        ],
        x_domain: [0.0, 3.0],
        y_domain: [0.0, 3.0],
        plot: [40.0, 20.0, 240.0, 140.0],
        stroke_width: 2.0,
        marker_radius: 4.0,
    }
}

fn request() -> style::RecipeRequest {
    let mut value: Value =
        serde_json::from_slice(include_bytes!("../../../examples/line-chart/request.json"))
            .unwrap();
    value["recipe"]["id"] = json!("data-multi-line-chart");
    value["theme"]["series-0"] = json!([1, 0, 0, 1]);
    value["theme"]["marker-0"] = json!([1, 0, 0, 1]);
    value["theme"]["series-1"] = json!([0, 1, 0, 1]);
    value["theme"]["marker-1"] = json!([0, 1, 0, 1]);
    style::parse_request(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn shared_axes_independent_reveals_and_pixels_are_preserved() {
    let result = style::prepare_multi_line_chart(&layout()).unwrap();
    let value = serde_json::to_value(&result).unwrap();
    assert_eq!(value["nodes"].as_array().unwrap().len(), 7);
    assert_eq!(value["nodes"][1]["layer"]["role"], "series-0");
    assert_eq!(value["nodes"][4]["layer"]["role"], "series-1");
    let scene = style::compile(&result, &request()).unwrap().scene;
    let mut renderer = Renderer::new(&scene, Path::new(".")).unwrap();
    // Red and green series share the same x-domain while y increases upward.
    let red = ((137 * 320 + 160) * 4) as usize;
    let green = ((67 * 320 + 160) * 4) as usize;
    let early = renderer.render(&scene, 30).unwrap();
    let late = renderer.render(&scene, 60).unwrap();
    assert!(early.rgba[red] > 180 && early.rgba[red + 1] < 40);
    assert!(early.rgba[green + 1] < 40);
    assert!(late.rgba[green + 1] > 180 && late.rgba[green] < 40);
    assert_eq!(&early.rgba[red..red + 4], &late.rgba[red..red + 4]);
}

#[test]
fn bounds_domains_and_each_series_are_validated() {
    let valid = layout();
    // The documented maximum remains usable with markers, not just parsable.
    let mut maximum = valid.clone();
    maximum.series = (0..8)
        .map(|index| MultiLineChartSeries {
            points: (0..16)
                .map(|i| [3.0 * i as f64 / 15.0, (index as f64 + 1.0) / 3.0])
                .collect(),
            reveal_start_frame: 10,
            reveal_end_frame: 60,
        })
        .collect();
    let definition = style::prepare_multi_line_chart(&maximum).unwrap();
    let mut max_request = request();
    for index in 2..8 {
        max_request
            .theme
            .insert(format!("series-{index}"), [1.0, 1.0, 1.0, 1.0]);
        max_request
            .theme
            .insert(format!("marker-{index}"), [1.0, 1.0, 1.0, 1.0]);
    }
    assert_eq!(
        style::compile(&definition, &max_request)
            .unwrap()
            .scene
            .layers
            .len(),
        137
    );
    for count in [0, 1, 9] {
        let mut invalid = valid.clone();
        invalid.series = vec![valid.series[0].clone(); count];
        assert!(style::prepare_multi_line_chart(&invalid).is_err());
    }
    let mut invalid = valid.clone();
    invalid.series[1].points[1][0] = 0.0;
    assert!(style::prepare_multi_line_chart(&invalid).is_err());
    let mut invalid = valid.clone();
    invalid.series[1].points[0][1] = 4.0;
    assert!(style::prepare_multi_line_chart(&invalid).is_err());
    let mut invalid = valid.clone();
    invalid.series[1].reveal_end_frame = invalid.series[1].reveal_start_frame;
    assert!(style::prepare_multi_line_chart(&invalid).is_err());
    let mut invalid = valid.clone();
    invalid.x_domain = [0.0, f64::INFINITY];
    assert!(style::prepare_multi_line_chart(&invalid).is_err());
    let mut invalid = valid.clone();
    invalid.series[0].points = (0..127).map(|i| [3.0 * i as f64 / 126.0, 0.5]).collect();
    assert!(style::prepare_multi_line_chart(&invalid).is_err());
    let mut valid_no_markers = valid;
    valid_no_markers.marker_radius = 0.0;
    assert_eq!(
        style::prepare_multi_line_chart(&valid_no_markers)
            .unwrap()
            .nodes
            .len(),
        3
    );
}
