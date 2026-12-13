//! Bounded data-to-polyline preparation for ordinary Compiler1 vector sources.
use super::RecipeDefinition;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineChartLayout {
    pub version: u32,
    pub points: Vec<[f64; 2]>,
    pub x_domain: [f64; 2],
    pub y_domain: [f64; 2],
    pub plot: [f64; 4],
    pub stroke_width: f64,
    pub marker_radius: f64,
    pub reveal_start_frame: u64,
    pub reveal_end_frame: u64,
}

/// Independent series share one plot and data-domain coordinate system.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MultiLineChartLayout {
    pub version: u32,
    pub series: Vec<MultiLineChartSeries>,
    pub x_domain: [f64; 2],
    pub y_domain: [f64; 2],
    pub plot: [f64; 4],
    pub stroke_width: f64,
    pub marker_radius: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MultiLineChartSeries {
    pub points: Vec<[f64; 2]>,
    pub reveal_start_frame: u64,
    pub reveal_end_frame: u64,
}

/// Build a comparison chart while reusing the single-series geometry contract.
pub fn prepare_multi_line_chart(layout: &MultiLineChartLayout) -> Result<RecipeDefinition, String> {
    if layout.version != 1 || !(2..=8).contains(&layout.series.len()) {
        return Err("multi-line chart needs version 1 and 2..=8 series".into());
    }
    // Bound both generated markers and preparation work before cloning data.
    let total = layout
        .series
        .iter()
        .try_fold(0usize, |sum, series| sum.checked_add(series.points.len()));
    if total.is_none_or(|count| count > 128) {
        return Err("multi-line chart exceeds 128 total points".into());
    }
    let mut result = None;
    for (index, series) in layout.series.iter().enumerate() {
        let single = LineChartLayout {
            version: 1,
            points: series.points.clone(),
            x_domain: layout.x_domain,
            y_domain: layout.y_domain,
            plot: layout.plot,
            stroke_width: layout.stroke_width,
            marker_radius: layout.marker_radius,
            reveal_start_frame: series.reveal_start_frame,
            reveal_end_frame: series.reveal_end_frame,
        };
        let mut chart = prepare_line_chart(&single)?;
        // Retain a single shared set of axes and give every series distinct
        // role and theme identifiers without changing either mapped geometry.
        let axis = chart.nodes.remove(0);
        for node in &mut chart.nodes {
            let super::RecipeNode::Layer { layer } = node else {
                return Err("unexpected generated chart node".into());
            };
            let marker = layer.role.starts_with("point-");
            layer.role = if marker {
                format!("series-{index}-{}", layer.role)
            } else {
                format!("series-{index}")
            };
            layer.color = super::ColorExpr::Token {
                name: format!("{}-{index}", if marker { "marker" } else { "series" }),
            };
        }
        match &mut result {
            Some(combined) => {
                let combined: &mut RecipeDefinition = combined;
                combined.nodes.extend(chart.nodes);
            }
            None => {
                chart.nodes.insert(0, axis);
                chart.id = "data-multi-line-chart".into();
                chart.name = "Data Multi-Line Chart".into();
                chart.description =
                    "Shared-domain polylines with independent linear reveals and markers.".into();
                result = Some(chart);
            }
        }
    }
    let mut result = result.expect("at least two series were validated");
    // As in the single-series preparer, preserve the compiler's canonical
    // roundtrip constraint for every generated coordinate.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("multi-line chart coordinates did not stabilize in canonical JSON".into())
}

pub fn prepare_line_chart(layout: &LineChartLayout) -> Result<RecipeDefinition, String> {
    let l = layout;
    let domain =
        |d: [f64; 2]| d.into_iter().all(|v| v.is_finite() && v.abs() <= 1e9) && d[0] < d[1];
    if l.version != 1
        || !(2..=128).contains(&l.points.len())
        || !domain(l.x_domain)
        || !domain(l.y_domain)
        || !l.plot.into_iter().all(f64::is_finite)
        || l.plot[0].abs() > 4096.0
        || l.plot[1].abs() > 4096.0
        || !(1.0..=4096.0).contains(&l.plot[2])
        || !(1.0..=4096.0).contains(&l.plot[3])
        || !l.stroke_width.is_finite()
        || !(0.25..=32.0).contains(&l.stroke_width)
        || !l.marker_radius.is_finite()
        || !(0.0..=32.0).contains(&l.marker_radius)
        || l.reveal_start_frame >= l.reveal_end_frame
        || l.reveal_end_frame > 1_000_000
        || l.points.iter().any(|p| {
            !p.iter().all(|v| v.is_finite())
                || !(l.x_domain[0]..=l.x_domain[1]).contains(&p[0])
                || !(l.y_domain[0]..=l.y_domain[1]).contains(&p[1])
        })
        || l.points.windows(2).any(|p| p[0][0] >= p[1][0])
    {
        return Err(
            "line chart requires bounded geometry, domains and 2..128 increasing in-domain points"
                .into(),
        );
    }
    let [x, y, w, h] = l.plot;
    let positions: Vec<_> = l
        .points
        .iter()
        .map(|p| {
            [
                x + (p[0] - l.x_domain[0]) / (l.x_domain[1] - l.x_domain[0]) * w,
                y + h - (p[1] - l.y_domain[0]) / (l.y_domain[1] - l.y_domain[0]) * h,
            ]
        })
        .collect();
    let mut lengths = vec![0.0];
    for pair in positions.windows(2) {
        lengths.push(
            lengths.last().unwrap() + (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]),
        );
    }
    let total = *lengths.last().unwrap();
    // Distinct source x values can collapse when projected onto a large offset.
    if !total.is_finite() || total <= 0.0 {
        return Err("line chart has no representable mapped path length".into());
    }
    let mut commands = vec![json!({"type":"move","to":positions[0]})];
    commands.extend(positions[1..].iter().map(|p| json!({"type":"line","to":p})));
    let mut nodes = vec![
        json!({"type":"layer","layer":{"role":"axes","content":{"type":"vector","shape":{
            "source":{"type":"inline","path":{"commands":[{"type":"move","to":[x,y]},{"type":"line","to":[x,y+h]},{"type":"line","to":[x+w,y+h]}]}},
            "fill":false,"stroke":{"width":l.stroke_width,"line_cap":"butt","line_join":"miter"}}},"color":{"type":"token","name":"axes"},"animations":[]}}),
        json!({"type":"layer","layer":{"role":"series","content":{"type":"vector","shape":{
            "source":{"type":"inline","path":{"commands":commands}},"fill":false,
            "stroke":{"width":l.stroke_width,"line_cap":"round","line_join":"round"},
            "reveal":{"keyframes":[{"frame":l.reveal_start_frame,"range":{"start":0,"end":0}},{"frame":l.reveal_end_frame,"range":{"start":0,"end":1}}]}}},
            "color":{"type":"token","name":"series"},"animations":[]}}),
    ];
    if l.marker_radius > 0.0 {
        for (i, p) in positions.iter().enumerate() {
            // Markers appear when the linear arc-length reveal reaches each vertex.
            let at = if i == 0 {
                l.reveal_start_frame
            } else if i + 1 == positions.len() {
                // Authored endpoints remain exact despite floating-point arc lengths.
                l.reveal_end_frame
            } else {
                l.reveal_start_frame
                    + ((lengths[i] / total) * (l.reveal_end_frame - l.reveal_start_frame) as f64)
                        .ceil() as u64
            };
            nodes.push(json!({"type":"layer","layer":{"role":format!("point-{i}"),"content":{"type":"circle","radius":{"type":"literal","value":l.marker_radius}},
                "color":{"type":"token","name":"marker"},"transform":{"x":{"type":"literal","value":p[0]},"y":{"type":"literal","value":p[1]}},
                "window":{"start":{"type":"frame","frame":at}},"animations":[]}}));
        }
    }
    let mut result: RecipeDefinition = serde_json::from_value(json!({"authoring_version":1,"id":"data-line-chart","revision":1,
        "name":"Data Line Chart","description":"Bounded data-domain polyline with linear arc-length reveal and timed markers.","parameters":{},
        "required_capabilities":["vectors","shapes","color_tokens"],"background":{"type":"token","name":"background"},"nodes":nodes})).map_err(|e|e.to_string())?;
    // Preserve the frozen compiler's exact canonical readback guard for generated floats.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("line chart coordinates did not stabilize in canonical JSON".into())
}
