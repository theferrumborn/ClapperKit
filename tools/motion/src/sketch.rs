//! Pure-Rust Rough.js-inspired hand-drawn sketch geometry generator for `rve motion`.
//!
//! Lowers any `rect`, `circle`, `ellipse`, or inline `vector` element carrying a `sketch`
//! block (`true` or `{ roughness, bowing, fill_style, hachure_angle, hachure_gap, stroke_width,
//! stroke_color, seed }`) into deterministic double-pass wobbly cubic-bezier ink outlines and
//! optional clipped `hachure` / `cross-hatch` / `solid` native vector fills.

use serde_json::{Map, Value, json};

const MAX_HACHURE_LINES: usize = 28;
const MAX_CROSS_HACHURE_LINES_PER_PASS: usize = 12;

#[derive(Clone, Debug)]
struct SketchConfig {
    roughness: f64,
    bowing: f64,
    fill_style: String,
    hachure_angle: f64,
    hachure_gap: f64,
    stroke_width: f64,
    stroke_color: Option<Value>,
    seed: u64,
}

impl SketchConfig {
    fn parse(val: &Value, id: &str) -> Result<Self, String> {
        let base_seed = fnv1a_str(id);
        if val.as_bool() == Some(true) {
            return Ok(Self {
                roughness: 1.25,
                bowing: 1.0,
                fill_style: "hachure".into(),
                hachure_angle: -41.0,
                hachure_gap: 10.0,
                stroke_width: 3.0,
                stroke_color: None,
                seed: base_seed,
            });
        }
        let obj = val
            .as_object()
            .ok_or("element `sketch` must be `true` or an object")?;
        let roughness = obj.get("roughness").and_then(Value::as_f64).unwrap_or(1.25);
        let bowing = obj.get("bowing").and_then(Value::as_f64).unwrap_or(1.0);
        let hachure_angle = obj
            .get("hachure_angle")
            .and_then(Value::as_f64)
            .unwrap_or(-41.0);
        let hachure_gap = obj
            .get("hachure_gap")
            .and_then(Value::as_f64)
            .unwrap_or(10.0);
        let stroke_width = obj
            .get("stroke_width")
            .and_then(Value::as_f64)
            .unwrap_or(3.0);
        let fill_style = obj
            .get("fill_style")
            .and_then(Value::as_str)
            .unwrap_or("hachure")
            .to_ascii_lowercase();
        let seed = obj
            .get("seed")
            .and_then(Value::as_u64)
            .map(|s| s ^ base_seed)
            .unwrap_or(base_seed);
        let stroke_color = obj.get("stroke_color").cloned();

        if !roughness.is_finite() || !(0.0..=10.0).contains(&roughness) {
            return Err("sketch `roughness` must be finite in 0..=10".into());
        }
        if !bowing.is_finite() || !(0.0..=10.0).contains(&bowing) {
            return Err("sketch `bowing` must be finite in 0..=10".into());
        }
        if !hachure_angle.is_finite() {
            return Err("sketch `hachure_angle` must be finite".into());
        }
        if !hachure_gap.is_finite() || !(2.0..=200.0).contains(&hachure_gap) {
            return Err("sketch `hachure_gap` must be finite in 2..=200".into());
        }
        if !stroke_width.is_finite() || !(0.5..=40.0).contains(&stroke_width) {
            return Err("sketch `stroke_width` must be finite in 0.5..=40".into());
        }
        if !matches!(
            fill_style.as_str(),
            "hachure" | "cross-hatch" | "solid" | "none"
        ) {
            return Err(format!(
                "unknown sketch `fill_style` `{fill_style}`; expected hachure, cross-hatch, solid, or none"
            ));
        }

        Ok(Self {
            roughness,
            bowing,
            fill_style,
            hachure_angle,
            hachure_gap,
            stroke_width,
            stroke_color,
            seed,
        })
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Deterministic float in `[-1.0, 1.0]`.
    fn signed(&mut self) -> f64 {
        let u = (self.next_u64() >> 11) as f64 / ((1_u64 << 53) as f64);
        u * 2.0 - 1.0
    }
}

fn fnv1a_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Clone, Copy)]
struct RoughStroke {
    roughness: f64,
    bowing: f64,
    overlay_scale: f64,
}

fn push_rough_segment_lines(
    cmds: &mut Vec<Value>,
    p0: [f64; 2],
    p1: [f64; 2],
    stroke: RoughStroke,
    rng: &mut Rng,
    start_new_subpath: bool,
) {
    let RoughStroke {
        roughness,
        bowing,
        overlay_scale,
    } = stroke;
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if len < 1e-4 {
        return;
    }
    let scale = if len < 200.0 {
        1.0
    } else if len > 500.0 {
        0.4
    } else {
        1.0 - (len - 200.0) / 500.0
    };
    let max_off = (roughness * 2.0 * scale * overlay_scale).min(len * 0.25);
    let bow_off = (bowing * roughness * len / 200.0).min(len * 0.12);
    let nx = -dy / len;
    let ny = dx / len;
    let bow = bow_off * rng.signed();

    let s = [
        p0[0] + rng.signed() * max_off,
        p0[1] + rng.signed() * max_off,
    ];
    let m = [
        p0[0] + dx * (0.5 + rng.signed() * 0.08) + nx * bow + rng.signed() * max_off * 0.5,
        p0[1] + dy * (0.5 + rng.signed() * 0.08) + ny * bow + rng.signed() * max_off * 0.5,
    ];
    let e = [
        p1[0] + rng.signed() * max_off,
        p1[1] + rng.signed() * max_off,
    ];
    if start_new_subpath {
        cmds.push(json!({"type": "move", "to": s}));
    }
    cmds.push(json!({"type": "line", "to": m}));
    cmds.push(json!({"type": "line", "to": e}));
}

fn sketch_polyline(
    pts: &[[f64; 2]],
    closed: bool,
    cfg: &SketchConfig,
    rng: &mut Rng,
) -> Vec<Value> {
    let mut cmds = Vec::new();
    if pts.len() < 2 {
        return cmds;
    }
    let segs = if closed { pts.len() } else { pts.len() - 1 };
    let passes = if cfg.roughness > 0.05 { 2 } else { 1 };
    for pass in 0..passes {
        let stroke = RoughStroke {
            roughness: cfg.roughness,
            bowing: cfg.bowing,
            overlay_scale: if pass == 0 { 1.0 } else { 1.45 },
        };
        for i in 0..segs {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % pts.len()];
            push_rough_segment_lines(&mut cmds, p0, p1, stroke, rng, i == 0);
        }
    }
    cmds
}

fn sketch_ellipse_outline(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    cfg: &SketchConfig,
    rng: &mut Rng,
) -> Vec<Value> {
    let mut cmds = Vec::new();
    let steps = 16_usize;
    let passes = if cfg.roughness > 0.05 { 2 } else { 1 };
    for pass in 0..passes {
        let jitter = cfg.roughness * (if pass == 0 { 1.4 } else { 2.1 });
        let rx_j = (rx + rng.signed() * jitter * 0.4).max(1.0);
        let ry_j = (ry + rng.signed() * jitter * 0.4).max(1.0);
        let start_ang = rng.signed() * 0.35;
        let overlap = if pass == 0 { 0.14 } else { 0.24 };
        let mut pts = Vec::with_capacity(steps + 2);
        for i in 0..=steps {
            let t = (i as f64 / steps as f64) * (std::f64::consts::TAU + overlap) + start_ang;
            pts.push([
                cx + rx_j * t.cos() + rng.signed() * jitter,
                cy + ry_j * t.sin() + rng.signed() * jitter,
            ]);
        }
        // Smooth Catmull-Rom to cubic bezier curve through the jittered perimeter points.
        cmds.push(json!({"type": "move", "to": pts[0]}));
        for i in 0..pts.len() - 1 {
            let p0 = if i == 0 { pts[0] } else { pts[i - 1] };
            let p1 = pts[i];
            let p2 = pts[i + 1];
            let p3 = if i + 2 < pts.len() {
                pts[i + 2]
            } else {
                pts[pts.len() - 1]
            };
            let c1 = [p1[0] + (p2[0] - p0[0]) / 6.0, p1[1] + (p2[1] - p0[1]) / 6.0];
            let c2 = [p2[0] - (p3[0] - p1[0]) / 6.0, p2[1] - (p3[1] - p1[1]) / 6.0];
            cmds.push(json!({"type": "cubic", "control1": c1, "control2": c2, "to": p2}));
        }
    }
    cmds
}

fn hachure_polygon_pass(
    poly: &[[f64; 2]],
    angle_deg: f64,
    gap: f64,
    stroke: RoughStroke,
    max_lines: usize,
    rng: &mut Rng,
    cmds: &mut Vec<Value>,
) {
    if poly.len() < 3 {
        return;
    }
    let rad = angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let rot_to = |[x, y]: [f64; 2]| -> [f64; 2] { [x * c + y * s, -x * s + y * c] };
    let rot_back = |[x, y]: [f64; 2]| -> [f64; 2] { [x * c - y * s, x * s + y * c] };

    let rpoly: Vec<[f64; 2]> = poly.iter().copied().map(rot_to).collect();
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &rpoly {
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    if !min_y.is_finite() || max_y - min_y < 1.0 {
        return;
    }

    let eff_gap = gap.max((max_y - min_y) / (max_lines as f64));
    let mut y = min_y + eff_gap * 0.5;
    let mut count = 0_usize;
    let mut intersections = Vec::new();
    while y < max_y && count < max_lines {
        intersections.clear();
        for i in 0..rpoly.len() {
            let a = rpoly[i];
            let b = rpoly[(i + 1) % rpoly.len()];
            if (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y) {
                let t = (y - a[1]) / (b[1] - a[1]);
                intersections.push(a[0] + t * (b[0] - a[0]));
            }
        }
        intersections.sort_by(|a, b| a.total_cmp(b));
        for pair in intersections.chunks_exact(2) {
            if (pair[1] - pair[0]) > 1.0 {
                let p0 = rot_back([pair[0], y]);
                let p1 = rot_back([pair[1], y]);
                push_rough_segment_lines(cmds, p0, p1, stroke, rng, true);
                count += 1;
                if count >= max_lines {
                    break;
                }
            }
        }
        y += eff_gap;
    }
}

fn rect_polygon(w: f64, h: f64, r: f64) -> Vec<[f64; 2]> {
    let rad = r.clamp(0.0, (w * 0.5).min(h * 0.5));
    if rad <= 1.0 {
        return vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
    }
    let mut pts = Vec::with_capacity(12);
    let corners = [
        (w - rad, rad, -std::f64::consts::FRAC_PI_2, 0.0),
        (w - rad, h - rad, 0.0, std::f64::consts::FRAC_PI_2),
        (
            rad,
            h - rad,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        ),
        (rad, rad, std::f64::consts::PI, 1.5 * std::f64::consts::PI),
    ];
    for (cx, cy, a0, a1) in corners {
        for step in 0..=2 {
            let a = a0 + (a1 - a0) * (step as f64 / 2.0);
            pts.push([cx + rad * a.cos(), cy + rad * a.sin()]);
        }
    }
    pts
}

fn sample_ellipse_polygon(cx: f64, cy: f64, rx: f64, ry: f64, steps: usize) -> Vec<[f64; 2]> {
    (0..steps)
        .map(|i| {
            let a = (i as f64 / steps as f64) * std::f64::consts::TAU;
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

fn extract_inline_polylines(cmds: &[Value]) -> Vec<(Vec<[f64; 2]>, bool)> {
    let mut subpaths: Vec<(Vec<[f64; 2]>, bool)> = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();
    let read_pt = |cmd: &Value, key: &str| -> Option<[f64; 2]> {
        let arr = cmd.get(key)?.as_array()?;
        (arr.len() == 2).then(|| {
            [
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
            ]
        })
    };
    for cmd in cmds {
        let ty = cmd.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "move" => {
                if cur.len() >= 2 {
                    subpaths.push((std::mem::take(&mut cur), false));
                } else {
                    cur.clear();
                }
                if let Some(to) = read_pt(cmd, "to") {
                    cur.push(to);
                }
            }
            "line" => {
                if let Some(to) = read_pt(cmd, "to") {
                    cur.push(to);
                }
            }
            "cubic" => {
                if let (Some(&p0), Some(c1), Some(c2), Some(p3)) = (
                    cur.last(),
                    read_pt(cmd, "control1"),
                    read_pt(cmd, "control2"),
                    read_pt(cmd, "to"),
                ) {
                    let samples = 6_usize;
                    for s in 1..=samples {
                        let t = s as f64 / samples as f64;
                        let mt = 1.0 - t;
                        let x = mt * mt * mt * p0[0]
                            + 3.0 * mt * mt * t * c1[0]
                            + 3.0 * mt * t * t * c2[0]
                            + t * t * t * p3[0];
                        let y = mt * mt * mt * p0[1]
                            + 3.0 * mt * mt * t * c1[1]
                            + 3.0 * mt * t * t * c2[1]
                            + t * t * t * p3[1];
                        cur.push([x, y]);
                    }
                }
            }
            "close" => {
                if cur.len() >= 2 {
                    subpaths.push((std::mem::take(&mut cur), true));
                } else {
                    cur.clear();
                }
            }
            _ => {}
        }
    }
    if cur.len() >= 2 {
        subpaths.push((cur, false));
    }
    subpaths
}

fn stroke_style_json(width: f64) -> Value {
    json!({
        "width": width,
        "line_cap": "butt",
        "line_join": "bevel",
        "miter_limit": 4.0,
        "dash_array": [],
        "dash_offset": 0.0
    })
}

pub(crate) struct SketchExpansion {
    pub(crate) elements: Vec<Value>,
    pub(crate) fill_sibling: Option<String>,
}

struct SketchGeometry {
    outline_cmds: Vec<Value>,
    fill_polys: Vec<Vec<[f64; 2]>>,
    solid_cmds: Option<Vec<Value>>,
}

/// If `obj` carries a `"sketch"` field, expand it into 1..=2 native `vector` elements
/// (optional hachure/cross-hatch/solid fill + double-pass sketchy ink stroke).
pub(crate) fn expand_sketch_element(
    obj: &mut Map<String, Value>,
) -> Result<Option<SketchExpansion>, String> {
    let Some(sketch_val) = obj.remove("sketch") else {
        return Ok(None);
    };
    if sketch_val.as_bool() == Some(false) || sketch_val.is_null() {
        return Ok(None);
    }

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("sketch")
        .to_owned();
    let cfg = SketchConfig::parse(&sketch_val, &id)?;
    let mut rng = Rng::new(cfg.seed);

    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let SketchGeometry {
        outline_cmds,
        fill_polys,
        solid_cmds,
    } = match kind.as_str() {
        "rect" => {
            let w = obj
                .get("width")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("sketch rect requires positive `width`")?;
            let h = obj
                .get("height")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("sketch rect requires positive `height`")?;
            let r = obj.remove("radius").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let poly = rect_polygon(w, h, r);
            let outline = sketch_polyline(&poly, true, &cfg, &mut rng);
            let solid = polygon_to_commands(&poly);
            SketchGeometry {
                outline_cmds: outline,
                fill_polys: vec![poly],
                solid_cmds: Some(solid),
            }
        }
        "circle" => {
            let r = obj
                .remove("radius")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("sketch circle requires positive `radius`")?;
            // Circle sketch geometry is centered at local origin (0, 0), so
            // `pivot: "center"` is already the local origin (anchor [0, 0]).
            if obj.get("pivot").and_then(Value::as_str) == Some("center") {
                obj.remove("pivot");
            }
            let outline = sketch_ellipse_outline(0.0, 0.0, r, r, &cfg, &mut rng);
            let poly = sample_ellipse_polygon(0.0, 0.0, r, r, 32);
            let solid = polygon_to_commands(&poly);
            SketchGeometry {
                outline_cmds: outline,
                fill_polys: vec![poly],
                solid_cmds: Some(solid),
            }
        }
        "ellipse" => {
            let rx = obj
                .remove("rx")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    obj.remove("width")
                        .and_then(|v| v.as_f64())
                        .map(|w| w * 0.5)
                })
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("sketch ellipse requires positive `rx` (or `width`)")?;
            let ry = obj
                .remove("ry")
                .and_then(|v| v.as_f64())
                .or_else(|| {
                    obj.remove("height")
                        .and_then(|v| v.as_f64())
                        .map(|h| h * 0.5)
                })
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or("sketch ellipse requires positive `ry` (or `height`)")?;
            // Ellipse sketch geometry is centered at local origin (0, 0).
            if obj.get("pivot").and_then(Value::as_str) == Some("center") {
                obj.remove("pivot");
            }
            let outline = sketch_ellipse_outline(0.0, 0.0, rx, ry, &cfg, &mut rng);
            let poly = sample_ellipse_polygon(0.0, 0.0, rx, ry, 32);
            let solid = polygon_to_commands(&poly);
            SketchGeometry {
                outline_cmds: outline,
                fill_polys: vec![poly],
                solid_cmds: Some(solid),
            }
        }
        "vector" => {
            let cmds = obj
                .get("shape")
                .and_then(|s| s.get("source"))
                .and_then(|s| s.get("path"))
                .and_then(|p| p.get("commands"))
                .and_then(Value::as_array)
                .cloned()
                .ok_or("sketch on `vector` requires an inline `shape.source.path.commands`")?;
            let subpaths = extract_inline_polylines(&cmds);
            let mut outline = Vec::new();
            let mut polys = Vec::new();
            for (pts, closed) in subpaths {
                outline.extend(sketch_polyline(&pts, closed, &cfg, &mut rng));
                if closed && pts.len() >= 3 {
                    polys.push(pts);
                }
            }
            SketchGeometry {
                outline_cmds: outline,
                fill_polys: polys,
                solid_cmds: Some(cmds),
            }
        }
        other => {
            return Err(format!(
                "`sketch` is supported on rect, circle, ellipse, and inline vector elements (got `{other}`)"
            ));
        }
    };

    // Strip any `outline` field since `sketch` owns the ink contour.
    obj.remove("outline");
    let fill_color = obj.get("color").cloned().unwrap_or_else(|| json!("accent"));
    let stroke_color = cfg
        .stroke_color
        .clone()
        .unwrap_or_else(|| fill_color.clone());

    let mut emitted = Vec::with_capacity(2);
    let mut fill_sibling_id: Option<String> = None;

    // 1. Optional interior fill (`hachure`, `cross-hatch`, or `solid`).
    match cfg.fill_style.as_str() {
        "hachure" | "cross-hatch" if !fill_polys.is_empty() => {
            let mut hachure_cmds = Vec::new();
            let per_pass = if cfg.fill_style == "cross-hatch" {
                MAX_CROSS_HACHURE_LINES_PER_PASS
            } else {
                MAX_HACHURE_LINES
            };
            let hatch_stroke = RoughStroke {
                roughness: cfg.roughness * 0.8,
                bowing: cfg.bowing * 0.7,
                overlay_scale: 0.9,
            };
            for poly in &fill_polys {
                hachure_polygon_pass(
                    poly,
                    cfg.hachure_angle,
                    cfg.hachure_gap,
                    hatch_stroke,
                    per_pass,
                    &mut rng,
                    &mut hachure_cmds,
                );
                if cfg.fill_style == "cross-hatch" {
                    hachure_polygon_pass(
                        poly,
                        cfg.hachure_angle + 90.0,
                        cfg.hachure_gap,
                        hatch_stroke,
                        per_pass,
                        &mut rng,
                        &mut hachure_cmds,
                    );
                }
            }
            if !hachure_cmds.is_empty() {
                let mut fill_el = obj.clone();
                let fid = format!("{id}-sketch-fill");
                fill_el.insert("id".into(), json!(fid));
                fill_el.insert("kind".into(), json!("vector"));
                fill_el.insert("color".into(), fill_color);
                fill_el.insert(
                    "shape".into(),
                    json!({
                        "source": {
                            "type": "inline",
                            "path": {
                                "commands": hachure_cmds,
                                "fill_rule": "non_zero"
                            }
                        },
                        "fill": false,
                        "stroke": stroke_style_json((cfg.stroke_width * 0.65).max(1.0))
                    }),
                );
                fill_sibling_id = Some(fid);
                emitted.push(Value::Object(fill_el));
            }
        }
        "solid" => {
            if let Some(scmds) = solid_cmds
                && !scmds.is_empty()
            {
                let mut fill_el = obj.clone();
                let fid = format!("{id}-sketch-fill");
                fill_el.insert("id".into(), json!(fid));
                fill_el.insert("kind".into(), json!("vector"));
                fill_el.insert("color".into(), fill_color);
                fill_el.insert(
                    "shape".into(),
                    json!({
                        "source": {
                            "type": "inline",
                            "path": {
                                "commands": scmds,
                                "fill_rule": "non_zero"
                            }
                        },
                        "fill": true
                    }),
                );
                fill_sibling_id = Some(fid);
                emitted.push(Value::Object(fill_el));
            }
        }
        _ => {}
    }

    // 2. Primary double-pass hand-drawn ink outline keeps the element's original ID.
    let mut ink_el = obj.clone();
    ink_el.insert("kind".into(), json!("vector"));
    ink_el.insert("color".into(), stroke_color);
    ink_el.remove("gradient");
    ink_el.insert(
        "shape".into(),
        json!({
            "source": {
                "type": "inline",
                "path": {
                    "commands": outline_cmds,
                    "fill_rule": "non_zero"
                }
            },
            "fill": false,
            "stroke": stroke_style_json(cfg.stroke_width)
        }),
    );
    emitted.push(Value::Object(ink_el));

    Ok(Some(SketchExpansion {
        elements: emitted,
        fill_sibling: fill_sibling_id,
    }))
}

fn polygon_to_commands(poly: &[[f64; 2]]) -> Vec<Value> {
    if poly.is_empty() {
        return Vec::new();
    }
    let mut cmds = Vec::with_capacity(poly.len() + 1);
    cmds.push(json!({"type": "move", "to": poly[0]}));
    for pt in &poly[1..] {
        cmds.push(json!({"type": "line", "to": pt}));
    }
    cmds.push(json!({"type": "close"}));
    cmds
}
