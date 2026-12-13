//! Pure-Rust data-viz and atmospheric visual blocks (`donut_chart`, `table`, `waveform`,
//! `particles`) plus bounded CSV/JSON `data_file` loading for `rve motion`.

use rve_audio::{AudioLimits, AudioSource, WavSource};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::io::Cursor;
use std::path::Path;

const MAX_DATA_FILE_BYTES: u64 = 64 * 1024;
const MAX_WAV_SOURCE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SLICES: usize = 12;
const MAX_TABLE_ROWS: usize = 16;
const MAX_TABLE_COLS: usize = 8;
const MAX_WAVEFORM_BARS: usize = 48;
const MAX_PARTICLES: usize = 36;

const PALETTE_SWATCHES: [[f64; 4]; 8] = [
    [0.24, 0.72, 0.96, 1.0],
    [0.95, 0.45, 0.28, 1.0],
    [0.26, 0.80, 0.56, 1.0],
    [0.94, 0.75, 0.24, 1.0],
    [0.68, 0.46, 0.96, 1.0],
    [0.95, 0.36, 0.62, 1.0],
    [0.34, 0.84, 0.84, 1.0],
    [0.86, 0.58, 0.32, 1.0],
];

fn positive_f64(
    map: &Map<String, Value>,
    key: &str,
    default: f64,
    max: f64,
) -> Result<f64, String> {
    let v = match map.get(key) {
        None => default,
        Some(val) => val
            .as_f64()
            .ok_or_else(|| format!("{key} must be a number"))?,
    };
    if !v.is_finite() || v <= 0.0 || v > max {
        return Err(format!("{key} must be in (0, {max}]"));
    }
    Ok(v)
}

/// Read a safe project-relative CSV or JSON data file (<= 64 KiB) as rows of string cells.
pub(crate) fn load_csv_or_json_table(
    root: &Path,
    path: &str,
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    if !rve_scene::safe_relative_path(path) {
        return Err(format!(
            "data_file `{path}` must be a safe project-relative path"
        ));
    }
    let bytes = rve_graphics::read_project_asset(root, Path::new(path), MAX_DATA_FILE_BYTES)
        .map_err(|e| format!("cannot read data_file `{path}`: {e}"))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("data_file `{path}` must be valid UTF-8: {e}"))?;
    let trimmed = text.trim();
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        let val: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid JSON data_file `{path}`: {e}"))?;
        if let Some(obj) = val.as_object()
            && let (Some(h), Some(r)) = (
                obj.get("headers").and_then(Value::as_array),
                obj.get("rows").and_then(Value::as_array),
            )
        {
            let headers = h.iter().map(cell_to_string).collect();
            let rows = r
                .iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| cells.iter().map(cell_to_string).collect())
                        .unwrap_or_default()
                })
                .collect();
            return Ok((headers, rows));
        }
        if let Some(arr) = val.as_array()
            && let Some(first) = arr.first().and_then(Value::as_object)
        {
            let headers: Vec<String> = first.keys().cloned().collect();
            let rows = arr
                .iter()
                .map(|row| {
                    headers
                        .iter()
                        .map(|k| row.get(k).map(cell_to_string).unwrap_or_default())
                        .collect()
                })
                .collect();
            return Ok((headers, rows));
        }
        return Err(format!(
            "JSON data_file `{path}` must be an array of objects or {{\"headers\",\"rows\"}}"
        ));
    }

    // Simple RFC-4180-style bounded CSV parser (supports quoted fields).
    let mut all_rows: Vec<Vec<String>> = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        all_rows.push(parse_csv_line(line));
    }
    if all_rows.len() < 2 {
        return Err(format!(
            "CSV data_file `{path}` must contain a header row and at least one data row"
        ));
    }
    let headers = all_rows.remove(0);
    Ok((headers, all_rows))
}

fn cell_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            cells.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_owned());
    cells
}

/// Populate `bars` from a `data_file` if `bars` is omitted (column 0 = label, column 1 = value).
pub(crate) fn load_label_value_pairs(
    root: &Path,
    path: &str,
) -> Result<Vec<(String, f64)>, String> {
    let (_headers, rows) = load_csv_or_json_table(root, path)?;
    let mut out = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        if row.len() < 2 {
            return Err(format!(
                "data_file `{path}` row {} needs at least 2 columns (label, value)",
                idx + 1
            ));
        }
        let val: f64 = row[1].parse().map_err(|_| {
            format!(
                "data_file `{path}` row {} column 2 `{}` is not a finite number",
                idx + 1,
                row[1]
            )
        })?;
        if !val.is_finite() {
            return Err(format!(
                "data_file `{path}` row {} value must be finite",
                idx + 1
            ));
        }
        out.push((row[0].clone(), val));
    }
    Ok(out)
}

/// Populate `points` (`[x, y]`) from a `data_file` (column 0 = x, column 1 = y).
pub(crate) fn load_xy_points(root: &Path, path: &str) -> Result<Vec<[f64; 2]>, String> {
    let (_headers, rows) = load_csv_or_json_table(root, path)?;
    let mut out = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        if row.len() < 2 {
            return Err(format!(
                "data_file `{path}` row {} needs 2 numeric columns",
                idx + 1
            ));
        }
        let x: f64 = row[0]
            .parse()
            .map_err(|_| format!("data_file `{path}` row {} invalid x `{}`", idx + 1, row[0]))?;
        let y: f64 = row[1]
            .parse()
            .map_err(|_| format!("data_file `{path}` row {} invalid y `{}`", idx + 1, row[1]))?;
        if !x.is_finite() || !y.is_finite() {
            return Err(format!(
                "data_file `{path}` row {} has non-finite coordinate",
                idx + 1
            ));
        }
        out.push([x, y]);
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DonutSlice {
    label: String,
    value: f64,
    #[serde(default)]
    color: Option<Value>,
}

fn circular_arc_cubic_commands(
    cx: f64,
    cy: f64,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
) -> Vec<Value> {
    let sweep = end_angle - start_angle;
    if sweep.abs() <= 1e-6 {
        return Vec::new();
    }
    // Split into <= 45 degree circular cubic Bezier segments so tangents are
    // radially exact (zero butt-cap wedge gap) and radial error is < 2e-6 * R.
    let segs = ((sweep.abs() / (FRAC_PI_2 * 0.5)).ceil() as usize).clamp(1, 16);
    let mut cmds = Vec::with_capacity(segs + 1);
    for s in 0..segs {
        let a0 = start_angle + sweep * (s as f64 / segs as f64);
        let a1 = start_angle + sweep * ((s + 1) as f64 / segs as f64);
        let dtheta = a1 - a0;
        let k = (4.0 / 3.0) * (dtheta * 0.25).tan();
        let (sin0, cos0) = a0.sin_cos();
        let (sin1, cos1) = a1.sin_cos();
        let p0 = [cx + radius * cos0, cy + radius * sin0];
        let p3 = [cx + radius * cos1, cy + radius * sin1];
        let c1 = [p0[0] - k * radius * sin0, p0[1] + k * radius * cos0];
        let c2 = [p3[0] + k * radius * sin1, p3[1] - k * radius * cos1];
        if s == 0 {
            cmds.push(json!({"type": "move", "to": p0}));
        }
        cmds.push(json!({
            "type": "cubic",
            "control1": c1,
            "control2": c2,
            "to": p3
        }));
    }
    cmds
}

pub(crate) fn build_donut_chart(
    object: &Map<String, Value>,
    duration: u64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 520.0, 4096.0)?;
    let height = positive_f64(object, "height", 280.0, 4096.0)?;
    let draw_frames = object
        .get("draw_frames")
        .and_then(Value::as_u64)
        .unwrap_or(28)
        .clamp(1, duration.max(1));
    let show_legend = object
        .get("legend")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let center_text = object.get("center_text").and_then(Value::as_str);

    let slices: Vec<DonutSlice> = if let Some(raw) = object.get("slices") {
        serde_json::from_value(raw.clone())
            .map_err(|e| format!("invalid donut_chart slices: {e}"))?
    } else if let Some(df) = object.get("data_file").and_then(Value::as_str) {
        load_label_value_pairs(root, df)?
            .into_iter()
            .map(|(label, value)| DonutSlice {
                label,
                value,
                color: None,
            })
            .collect()
    } else {
        return Err("donut_chart requires `slices` or `data_file`".into());
    };
    if slices.is_empty() || slices.len() > MAX_SLICES {
        return Err(format!("donut_chart requires 1..={MAX_SLICES} slices"));
    }
    let total: f64 = slices.iter().map(|s| s.value).sum();
    if !total.is_finite()
        || total <= 0.0
        || slices.iter().any(|s| !s.value.is_finite() || s.value < 0.0)
    {
        return Err(
            "donut_chart slice values must be finite non-negative numbers with positive sum".into(),
        );
    }

    let outer_r = if show_legend {
        (height * 0.44).min(width * 0.25)
    } else {
        (height.min(width)) * 0.44
    }
    .max(24.0);
    let inner_ratio = object
        .get("inner_radius")
        .and_then(Value::as_f64)
        .unwrap_or(0.58)
        .clamp(0.0, 0.85);
    let stroke_w = (outer_r * (1.0 - inner_ratio)).max(4.0);
    let ring_r = (outer_r - stroke_w * 0.5).max(6.0);
    let cx = if show_legend {
        outer_r + 16.0
    } else {
        width * 0.5
    };
    let cy = height * 0.5;

    let mut elements = Vec::new();
    let mut angle = -FRAC_PI_2;
    let legend_x = cx + outer_r + 28.0;

    // Identify visible slices so tiny seam underlaps tuck cleanly beneath the
    // neighbor painted on top (eliminating anti-aliasing hairlines without
    // shifting any visible slice angle).
    let visible_indices: Vec<usize> = slices
        .iter()
        .enumerate()
        .filter(|(_, s)| (s.value / total) * TAU > 1e-4)
        .map(|(i, _)| i)
        .collect();
    let first_visible = visible_indices.first().copied();
    let last_visible = visible_indices.last().copied();
    let seam_pad = (0.9 / ring_r).clamp(0.005, 0.025);

    // Pre-layout legend rows using wrapped line heights so multi-line labels never collide.
    let legend_visible = show_legend && legend_x + 40.0 < width;
    let base_legend_size = match object.get("label_size").and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v > 4.0 && v <= 72.0 => v,
        _ => (height * 0.068).clamp(12.5, 26.0),
    };
    let mut legend_size = base_legend_size;
    let legend_texts: Vec<String> = slices
        .iter()
        .map(|s| {
            format!(
                "{} {}%",
                s.label,
                ((s.value / total) * 100.0).round() as i64
            )
        })
        .collect();
    let compute_legend_rows = |sz: f64| -> (f64, f64, Vec<f64>, f64) {
        let sw = (sz * 0.78).clamp(10.0, 20.0);
        let max_w = (width - legend_x - sw - 14.0).max(32.0);
        let row_gap = (sz * 0.45).clamp(6.0, 14.0);
        let heights: Vec<f64> = legend_texts
            .iter()
            .map(|t| {
                let lines = super::tech_blocks::estimate_wrapped_lines(t, sz, max_w);
                (lines as f64 * sz * 1.24).max(sw)
            })
            .collect();
        let total_h: f64 =
            heights.iter().sum::<f64>() + row_gap * heights.len().saturating_sub(1) as f64;
        (sw, row_gap, heights, total_h)
    };
    let (mut legend_sw, mut legend_gap, mut legend_row_hs, mut legend_total_h) =
        compute_legend_rows(legend_size);
    if legend_visible && legend_total_h > height - 16.0 && legend_size > 11.0 {
        for _ in 0..8 {
            let scale = ((height - 20.0) / legend_total_h.max(1.0)).clamp(0.65, 0.96);
            legend_size = (legend_size * scale).max(11.0);
            let res = compute_legend_rows(legend_size);
            legend_sw = res.0;
            legend_gap = res.1;
            legend_row_hs = res.2;
            legend_total_h = res.3;
            if legend_total_h <= height - 16.0 || legend_size <= 11.0 {
                break;
            }
        }
    }
    let mut cur_legend_y = ((height - legend_total_h) * 0.5).max(8.0);

    for (idx, slice) in slices.iter().enumerate() {
        let frac = slice.value / total;
        let sweep = frac * TAU;
        let color = slice
            .color
            .clone()
            .unwrap_or_else(|| json!(PALETTE_SWATCHES[idx % PALETTE_SWATCHES.len()]));

        if sweep > 1e-4 {
            let pad_start = if visible_indices.len() > 1 && Some(idx) == first_visible {
                seam_pad.min(sweep * 0.25)
            } else {
                0.0
            };
            let pad_end = if visible_indices.len() == 1 {
                seam_pad
            } else if Some(idx) != last_visible {
                seam_pad.min(sweep * 0.25)
            } else {
                0.0
            };
            let cmds = circular_arc_cubic_commands(
                cx,
                cy,
                ring_r,
                angle - pad_start,
                angle + sweep + pad_end,
            );
            let s_start = ((idx as f64 / slices.len() as f64) * (draw_frames as f64 * 0.45)) as u64;
            let s_end = (s_start + (draw_frames as f64 * 0.65).ceil() as u64)
                .min(duration.saturating_sub(1).max(s_start + 1));
            elements.push(json!({
                "id": format!("donut-arc-{idx}"),
                "kind": "vector",
                "x": 0.0,
                "y": 0.0,
                "color": color,
                "shape": {
                    "source": {"type": "inline", "path": {"commands": cmds}},
                    "fill": false,
                    "stroke": {"width": stroke_w},
                    "reveal": {
                        "keyframes": [
                            {"frame": s_start, "range": {"start": 0.0, "end": 0.0}, "easing": {"type": "linear"}},
                            {"frame": s_end, "range": {"start": 0.0, "end": 1.0}, "easing": {"type": "cubic_bezier", "x1": 0.22, "y1": 1.0, "x2": 0.36, "y2": 1.0}}
                        ]
                    }
                }
            }));
        }
        angle += sweep;

        if legend_visible {
            let ly = cur_legend_y;
            let row_h = legend_row_hs[idx];
            cur_legend_y += row_h + legend_gap;
            let delay = (idx as u64 * 4).min(duration.saturating_sub(2));
            elements.push(json!({
                "id": format!("donut-sw-{idx}"),
                "kind": "rect",
                "x": legend_x,
                "y": ly + (legend_size - legend_sw).max(0.0) * 0.5 + 2.0,
                "width": legend_sw,
                "height": legend_sw,
                "radius": (legend_sw * 0.25).min(5.0),
                "color": color,
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 8}
            }));
            elements.push(json!({
                "id": format!("donut-lbl-{idx}"),
                "kind": "text",
                "x": legend_x + legend_sw + 10.0,
                "y": ly,
                "text": legend_texts[idx],
                "size": legend_size,
                "max_width": (width - legend_x - legend_sw - 14.0).max(32.0),
                "color": "text",
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 8}
            }));
        }
    }

    if let Some(ct) = center_text {
        let desired_sz = match object.get("center_size").and_then(Value::as_f64) {
            Some(v) if v.is_finite() && v > 6.0 && v <= 96.0 => v,
            _ => (outer_r * 0.30).clamp(18.0, 42.0),
        };
        let trimmed = ct.trim();
        let mut lines: Vec<String> = if trimmed.contains('\n') {
            trimmed
                .split('\n')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        } else if trimmed.chars().count() > 7 && trimmed.contains(' ') {
            // Split a multi-word center label (e.g. "97.2% Rust") into two balanced lines.
            let words: Vec<&str> = trimmed.split_whitespace().collect();
            let total_chars: usize = words.iter().map(|w| w.chars().count()).sum();
            let mut best_split = 1usize;
            let mut best_diff = usize::MAX;
            let mut left_len = 0usize;
            for i in 1..words.len() {
                left_len += words[i - 1].chars().count();
                let right_len = total_chars.saturating_sub(left_len);
                let diff = left_len.abs_diff(right_len);
                if diff < best_diff {
                    best_diff = diff;
                    best_split = i;
                }
            }
            vec![words[..best_split].join(" "), words[best_split..].join(" ")]
        } else {
            vec![trimmed.to_owned()]
        };
        if lines.is_empty() {
            lines.push(trimmed.to_owned());
        }

        // Fit every line comfortably inside the inner hole chord so nothing clips or shifts off-center.
        let inner_r = outer_r * inner_ratio;
        let safe_w = (inner_r * 1.66).max(36.0);
        let numeric_hero = lines.len() == 2
            && !trimmed.contains('\n')
            && lines[0]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '$' | '+' | '-' | '~'));
        let mut line_sizes: Vec<f64> = lines
            .iter()
            .enumerate()
            .map(|(i, _)| {
                if numeric_hero && i > 0 {
                    (desired_sz * 0.74).max(12.0)
                } else {
                    desired_sz
                }
            })
            .collect();
        let mut scale = 1.0_f64;
        for (line, &sz) in lines.iter().zip(line_sizes.iter()) {
            let est_w = line.chars().count().max(1) as f64 * sz * 0.58;
            if est_w > safe_w {
                scale = scale.min(safe_w / est_w);
            }
        }
        for sz in &mut line_sizes {
            *sz = (*sz * scale).max(11.0);
        }

        let line_gap = 4.0_f64;
        let total_h: f64 =
            line_sizes.iter().sum::<f64>() + line_gap * lines.len().saturating_sub(1) as f64;
        let mut cur_y = cy - total_h * 0.5;
        for (idx, (line, sz)) in lines.into_iter().zip(line_sizes).enumerate() {
            let est_w = (line.chars().count() as f64 * sz * 0.56).min(safe_w);
            let lx = (cx - est_w * 0.5).clamp(4.0, (width - est_w).max(4.0));
            let id = if idx == 0 {
                "donut-center".to_owned()
            } else {
                format!("donut-center-{idx}")
            };
            elements.push(json!({
                "id": id,
                "kind": "text",
                "x": lx,
                "y": cur_y,
                "text": line,
                "size": sz,
                "max_width": safe_w + 16.0,
                "color": if numeric_hero && idx > 0 { "muted" } else { "text" },
                "enter": {"kind": "fade", "delay_frames": 6, "duration_frames": 10}
            }));
            cur_y += sz + line_gap;
        }
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

pub(crate) fn build_table(
    object: &Map<String, Value>,
    duration: u64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 860.0, 4096.0)?;
    let height = positive_f64(object, "height", 320.0, 4096.0)?;
    let font_size = positive_f64(object, "size", 15.0, 40.0)?;
    let stagger = object
        .get("stagger_frames")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .min(45);
    let accent = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let (headers, rows): (Vec<String>, Vec<Vec<String>>) =
        if let Some(df) = object.get("data_file").and_then(Value::as_str) {
            load_csv_or_json_table(root, df)?
        } else {
            let h = object
                .get("headers")
                .and_then(Value::as_array)
                .ok_or("table requires `headers` or `data_file`")?
                .iter()
                .map(cell_to_string)
                .collect();
            let r = object
                .get("rows")
                .and_then(Value::as_array)
                .ok_or("table requires `rows` or `data_file`")?
                .iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| cells.iter().map(cell_to_string).collect())
                        .ok_or_else(|| "table rows must be arrays of cells".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            (h, r)
        };

    if headers.is_empty() || headers.len() > MAX_TABLE_COLS {
        return Err(format!("table requires 1..={MAX_TABLE_COLS} columns"));
    }
    if rows.is_empty() || rows.len() > MAX_TABLE_ROWS {
        return Err(format!("table requires 1..={MAX_TABLE_ROWS} rows"));
    }

    let highlight_rows: Vec<usize> = object
        .get("highlight_rows")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_u64().map(|n| n as usize))
                .collect()
        })
        .unwrap_or_default();

    let cols = headers.len();
    let col_w = width / cols as f64;
    let cell_max_w = (col_w - 20.0).max(20.0);

    // Compute per-row wrapped heights and auto-fit font size when rows would overflow `height`.
    let compute_table_layout = |fs: f64| -> (f64, Vec<f64>, f64) {
        let hdr_lines = headers
            .iter()
            .map(|h| super::tech_blocks::estimate_wrapped_lines(h, fs, cell_max_w))
            .max()
            .unwrap_or(1);
        let hdr_h = (hdr_lines as f64 * fs * 1.24 + 14.0).max(fs * 1.6);
        let data_fs = fs * 0.94;
        let mut row_hs = Vec::with_capacity(rows.len());
        for row in &rows {
            let max_lines = row
                .iter()
                .take(cols)
                .map(|c| super::tech_blocks::estimate_wrapped_lines(c, data_fs, cell_max_w))
                .max()
                .unwrap_or(1);
            let rh = (max_lines as f64 * data_fs * 1.24 + 12.0).max(fs * 1.5);
            row_hs.push(rh);
        }
        let total_h = hdr_h + row_hs.iter().sum::<f64>();
        (hdr_h, row_hs, total_h)
    };

    let mut eff_font_size = font_size;
    let (mut hdr_h, mut row_hs, mut natural_h) = compute_table_layout(eff_font_size);
    if natural_h > height && eff_font_size > 10.5 {
        for _ in 0..8 {
            let scale = (height / natural_h.max(1.0)).clamp(0.65, 0.96);
            eff_font_size = (eff_font_size * scale).max(10.5);
            let res = compute_table_layout(eff_font_size);
            hdr_h = res.0;
            row_hs = res.1;
            natural_h = res.2;
            if natural_h <= height || eff_font_size <= 10.5 {
                break;
            }
        }
    }
    // Distribute any remaining spare height proportionally (capped at 64px per row) or
    // scale down strictly so the table never overflows `height`.
    if natural_h < height {
        let extra_per_row = ((height - natural_h) / (rows.len() + 1) as f64).min(24.0);
        hdr_h = (hdr_h + extra_per_row).min(64.0);
        for rh in &mut row_hs {
            *rh = (*rh + extra_per_row).min(64.0);
        }
    } else if natural_h > height {
        let shrink = height / natural_h.max(1.0);
        hdr_h *= shrink;
        for rh in &mut row_hs {
            *rh *= shrink;
        }
    }

    let mut row_ys = Vec::with_capacity(rows.len());
    let mut cur_y = hdr_h;
    for &rh in &row_hs {
        row_ys.push(cur_y);
        cur_y += rh;
    }

    let mut elements = Vec::new();

    // Header strip.
    elements.push(json!({
        "id": "tbl-hdr-bg",
        "kind": "rect",
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": hdr_h,
        "radius": 6.0,
        "color": accent,
        "opacity": 0.25
    }));
    for (c, head) in headers.iter().enumerate() {
        let h_lines = super::tech_blocks::estimate_wrapped_lines(head, eff_font_size, cell_max_w);
        let h_text_h = h_lines as f64 * eff_font_size * 1.24;
        elements.push(json!({
            "id": format!("tbl-h-{c}"),
            "kind": "text",
            "x": c as f64 * col_w + 12.0,
            "y": ((hdr_h - h_text_h) * 0.48).max(2.0),
            "text": head,
            "size": eff_font_size,
            "max_width": cell_max_w,
            "color": "text"
        }));
    }

    let data_font_size = eff_font_size * 0.94;
    for (r_idx, row) in rows.iter().enumerate() {
        let y = row_ys[r_idx];
        let rh = row_hs[r_idx];
        let delay = ((r_idx as u64 + 1) * stagger).min(duration.saturating_sub(2));
        let highlighted = highlight_rows.contains(&(r_idx + 1));
        if highlighted || r_idx % 2 == 1 {
            elements.push(json!({
                "id": format!("tbl-rbg-{r_idx}"),
                "kind": "rect",
                "x": 0.0,
                "y": y,
                "width": width,
                "height": (rh - 2.0).max(2.0),
                "radius": 4.0,
                "color": if highlighted { accent.clone() } else { json!("muted") },
                "opacity": if highlighted { 0.20 } else { 0.09 },
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 8}
            }));
        }
        if highlighted {
            elements.push(json!({
                "id": format!("tbl-rbar-{r_idx}"),
                "kind": "rect",
                "x": 0.0,
                "y": y,
                "width": 4.0,
                "height": (rh - 2.0).max(2.0),
                "radius": 2.0,
                "color": accent.clone(),
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 8}
            }));
        }
        for (c, cell) in row.iter().take(cols).enumerate() {
            let c_lines =
                super::tech_blocks::estimate_wrapped_lines(cell, data_font_size, cell_max_w);
            let c_text_h = c_lines as f64 * data_font_size * 1.24;
            elements.push(json!({
                "id": format!("tbl-c-{r_idx}-{c}"),
                "kind": "text",
                "x": c as f64 * col_w + 12.0,
                "y": y + ((rh - c_text_h) * 0.48).max(2.0),
                "text": cell,
                "size": data_font_size,
                "max_width": cell_max_w,
                "color": "text",
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 8}
            }));
        }
    }

    // Optional timed row spotlight (`focus_steps: [{ frame, row, color? }]`, 1-based data row).
    if let Some(steps) = object.get("focus_steps").and_then(Value::as_array) {
        let mut parsed_steps: Vec<(u64, usize, Value)> = Vec::new();
        for step in steps.iter().take(24) {
            let frame = step
                .get("frame")
                .and_then(Value::as_u64)
                .ok_or("table focus_steps entry requires `frame`")?;
            let row_num = step
                .get("row")
                .and_then(Value::as_u64)
                .filter(|&n| n >= 1 && (n as usize) <= rows.len())
                .ok_or("table focus_steps `row` must be a 1-based row number")?
                as usize;
            let col = step.get("color").cloned().unwrap_or_else(|| accent.clone());
            parsed_steps.push((frame.min(duration.saturating_sub(1)), row_num, col));
        }
        parsed_steps.sort_by_key(|(f, _, _)| *f);
        for (i, (sf, row_num, col)) in parsed_steps.iter().enumerate() {
            let y = row_ys[row_num - 1];
            let rh = row_hs[row_num - 1];
            let ef = parsed_steps
                .get(i + 1)
                .map(|(nf, _, _)| *nf)
                .unwrap_or(duration)
                .max(sf + 1)
                .min(duration);
            elements.push(json!({
                "id": format!("tbl-focus-{i}"),
                "kind": "rect",
                "x": 0.0,
                "y": y,
                "width": width,
                "height": (rh - 2.0).max(2.0),
                "radius": 4.0,
                "color": col,
                "opacity": 0.22,
                "start_frame": sf,
                "end_frame": ef,
                "enter": {"kind": "fade", "duration_frames": 4},
                "exit": {"kind": "fade", "duration_frames": 4}
            }));
        }
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

pub(crate) fn build_waveform(
    object: &Map<String, Value>,
    duration: u64,
    fps: f64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 800.0, 4096.0)?;
    let height = positive_f64(object, "height", 140.0, 4096.0)?;
    let bars = object.get("bars").and_then(Value::as_u64).unwrap_or(28) as usize;
    if !(4..=MAX_WAVEFORM_BARS).contains(&bars) {
        return Err(format!("waveform bars must be in 4..={MAX_WAVEFORM_BARS}"));
    }
    let gap = object
        .get("gap")
        .and_then(Value::as_f64)
        .unwrap_or(6.0)
        .clamp(0.0, 32.0);
    let radius = object
        .get("radius")
        .and_then(Value::as_f64)
        .unwrap_or(4.0)
        .clamp(0.0, 24.0);
    let style = object
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or("mirror");
    if !matches!(style, "bars" | "mirror") {
        return Err("waveform style must be `bars` or `mirror`".into());
    }
    let seed = object.get("seed").and_then(Value::as_u64).unwrap_or(7);
    let accent = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let bar_w = ((width - gap * (bars.saturating_sub(1)) as f64) / bars as f64).max(2.0);
    let radius = radius.min(bar_w * 0.48).min(height * 0.48);

    // Sample keyframes every `step` frames so keyframe budget stays lean even on 10s+ scenes.
    let step = (duration / 28).clamp(2, 6);
    let mut sample_frames: Vec<u64> = (0..duration).step_by(step as usize).collect();
    let last_frame = duration.saturating_sub(1);
    if sample_frames.last().copied() != Some(last_frame) {
        sample_frames.push(last_frame);
    }

    // Optional real WAV envelope sampling.
    let wav_envelopes = if let Some(src) = object.get("source").and_then(Value::as_str) {
        if !rve_scene::safe_relative_path(src) {
            return Err(format!(
                "waveform source `{src}` must be a safe project-relative path"
            ));
        }
        let bytes = rve_graphics::read_project_asset(root, Path::new(src), MAX_WAV_SOURCE_BYTES)
            .map_err(|e| format!("cannot read waveform WAV `{src}`: {e}"))?;
        Some(sample_wav_envelopes(&bytes, fps, &sample_frames, bars)?)
    } else {
        None
    };

    let mut elements = Vec::with_capacity(bars);
    for b in 0..bars {
        let bx = b as f64 * (bar_w + gap);
        let center_weight = 1.0 - ((b as f64 / (bars - 1) as f64) * 2.0 - 1.0).abs() * 0.45;
        let mut scale_pts = Vec::with_capacity(sample_frames.len());
        let mut y_pts = Vec::with_capacity(sample_frames.len());
        for (fi, &frame) in sample_frames.iter().enumerate() {
            let amp = if let Some(ref env) = wav_envelopes {
                env[fi][b]
            } else {
                let t = frame as f64 / fps.max(1.0);
                let phase = b as f64 * 0.47 + (seed as f64 * 0.31);
                let w1 = (t * 5.2 + phase).sin() * 0.5 + 0.5;
                let w2 = (t * 9.7 - phase * 1.3).cos() * 0.5 + 0.5;
                (0.14 + (0.52 * w1 + 0.34 * w2) * center_weight).clamp(0.10, 0.98)
            };
            scale_pts.push(json!({"frame": frame, "value": amp}));
            let y_val = if style == "mirror" {
                (height * (1.0 - amp)) * 0.5
            } else {
                height * (1.0 - amp)
            };
            y_pts.push(json!({"frame": frame, "value": y_val}));
        }
        elements.push(json!({
            "id": format!("wf-bar-{b}"),
            "kind": "rect",
            "x": bx,
            "y": 0.0,
            "width": bar_w,
            "height": height,
            "radius": radius,
            "color": accent,
            "keyframes": [
                {"property": "scale_y", "points": scale_pts},
                {"property": "y", "points": y_pts}
            ]
        }));
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

fn sample_wav_envelopes(
    wav_bytes: &[u8],
    fps: f64,
    sample_frames: &[u64],
    bars: usize,
) -> Result<Vec<Vec<f64>>, String> {
    let limits = AudioLimits::default();
    let mut source = WavSource::new(Cursor::new(wav_bytes), &limits)
        .map_err(|e| format!("invalid waveform WAV: {e}"))?;
    let format = source.format();
    let channels = usize::from(format.channels).max(1);
    let sr = format.sample_rate as f64;

    // Decode into mono buffer (bounded to max 60s to keep compile fast).
    let max_frames = (format.sample_rate as usize).saturating_mul(60);
    let mut mono = Vec::new();
    while mono.len() < max_frames {
        let Some(block) = source
            .read_block(4096)
            .map_err(|e| format!("WAV read failed: {e}"))?
        else {
            break;
        };
        for frame in block.samples.chunks_exact(channels) {
            let avg = frame.iter().copied().sum::<f32>() / channels as f32;
            mono.push(avg as f64);
            if mono.len() >= max_frames {
                break;
            }
        }
    }

    let window = (sr / fps.max(1.0)).round().max(64.0) as usize;
    let sub_win = (window / bars).max(8);
    let mut result = Vec::with_capacity(sample_frames.len());
    for &frame in sample_frames {
        let center = ((frame as f64 / fps.max(1.0)) * sr).round() as usize;
        let mut row = Vec::with_capacity(bars);
        for b in 0..bars {
            let start = center.saturating_add(b * sub_win);
            let end = (start + sub_win).min(mono.len());
            let rms = if start < end {
                let sum_sq: f64 = mono[start..end].iter().map(|s| s * s).sum();
                (sum_sq / (end - start) as f64).sqrt()
            } else {
                0.0
            };
            row.push((0.10 + (rms * 2.4).min(0.88)).clamp(0.10, 0.98));
        }
        result.push(row);
    }
    Ok(result)
}

pub(crate) fn build_particles(
    object: &Map<String, Value>,
    duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 1280.0, 4096.0)?;
    let height = positive_f64(object, "height", 720.0, 4096.0)?;
    let preset = object
        .get("preset")
        .and_then(Value::as_str)
        .unwrap_or("confetti");
    if !matches!(
        preset,
        "confetti" | "snow" | "bokeh" | "sparks" | "rain" | "ripples" | "embers"
    ) {
        return Err(
            "particles preset must be `confetti`, `snow`, `bokeh`, `sparks`, `rain`, `ripples`, or `embers`"
                .into(),
        );
    }
    let count = object.get("count").and_then(Value::as_u64).unwrap_or(20) as usize;
    if !(1..=MAX_PARTICLES).contains(&count) {
        return Err(format!("particles count must be in 1..={MAX_PARTICLES}"));
    }
    let seed = object.get("seed").and_then(Value::as_u64).unwrap_or(11);
    let speed = positive_f64(object, "speed", 1.0, 5.0)?;
    let palette: Vec<Value> = match object.get("colors").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => arr.clone(),
        _ => PALETTE_SWATCHES.iter().map(|c| json!(c)).collect(),
    };

    let mut state = seed ^ 0x517c_c1b7_2722_0a95;
    let mut next_unit = || -> f64 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 11) as f64) / ((1_u64 << 53) as f64)
    };

    let end_f = duration.saturating_sub(1).max(1);
    let mut elements = Vec::with_capacity(count);
    for idx in 0..count {
        let u0 = next_unit();
        let u1 = next_unit();
        let u2 = next_unit();
        let u3 = next_unit();
        let color = palette[idx % palette.len()].clone();

        match preset {
            "confetti" => {
                let x0 = u0 * width;
                let x1 = (x0 + (u1 - 0.5) * 180.0).clamp(0.0, width);
                let y0 = -20.0 - u2 * 140.0;
                let y1 = height + 30.0 + u3 * 80.0 * speed;
                let rot1 = (u1 - 0.5) * 720.0 * speed;
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "rect",
                    "x": x0,
                    "y": y0,
                    "width": 10.0 + u2 * 8.0,
                    "height": 6.0 + u3 * 5.0,
                    "radius": 2.0,
                    "color": color,
                    "pivot": "center",
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f},
                        {"property": "rotation_degrees", "from": 0.0, "to": rot1, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
            "snow" => {
                let x0 = u0 * width;
                let x1 = (x0 + (u1 - 0.5) * 90.0).clamp(0.0, width);
                let y0 = -10.0 - u2 * height * 0.4;
                let y1 = height + 20.0 * speed;
                let r = 2.5 + u3 * 4.5;
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "circle",
                    "x": x0,
                    "y": y0,
                    "radius": r,
                    "color": [0.95, 0.97, 1.0, 0.72],
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
            "bokeh" => {
                let x0 = u0 * width;
                let y0 = u1 * height;
                let x1 = (x0 + (u2 - 0.5) * 120.0 * speed).clamp(0.0, width);
                let y1 = (y0 - (20.0 + u3 * 90.0) * speed).clamp(0.0, height);
                let r = 14.0 + u2 * 28.0;
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "circle",
                    "x": x0,
                    "y": y0,
                    "radius": r,
                    "color": color,
                    "opacity": 0.14 + u3 * 0.14,
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
            "rain" => {
                // Fast angled rain streaks sweeping downward across the viewport.
                let x0 = u0 * (width + 180.0) - 90.0;
                let x1 = x0 - 110.0 * speed;
                let y0 = -60.0 - u2 * height * 0.65;
                let y1 = height + 80.0 + u3 * 160.0 * speed;
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "rect",
                    "x": x0,
                    "y": y0,
                    "width": 2.0 + u3 * 1.2,
                    "height": 28.0 + u2 * 26.0,
                    "radius": 1.0,
                    "rotation_degrees": 11.0,
                    "color": [0.78, 0.88, 1.0, 0.36 + u1 * 0.24],
                    "pivot": "center",
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
            "ripples" => {
                // Expanding concentric water rings on the lower reflective plane.
                let cx = width * (0.08 + u0 * 0.84);
                let cy = height * (0.64 + u1 * 0.30);
                let span = ((end_f as f64) / speed.max(0.5)).round().max(6.0) as u64;
                let start_f = ((u2 * (end_f.saturating_sub(span / 2) as f64)).round() as u64)
                    .min(end_f.saturating_sub(1));
                let stop_f = (start_f + span).min(end_f).max(start_f + 1);
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "circle",
                    "x": cx,
                    "y": cy,
                    "radius": 10.0 + u3 * 18.0,
                    "color": [0.80, 0.90, 1.0, 0.0],
                    "stroke_color": [0.82, 0.92, 1.0, 0.58],
                    "stroke_width": 1.8,
                    "pivot": "center",
                    "animate": [
                        {"property": "scale_x", "from": 0.25, "to": 2.2, "start_frame": start_f, "end_frame": stop_f, "easing": "ease_out"},
                        {"property": "scale_y", "from": 0.12, "to": 0.72, "start_frame": start_f, "end_frame": stop_f, "easing": "ease_out"},
                        {"property": "opacity", "from": 0.65, "to": 0.0, "start_frame": start_f, "end_frame": stop_f}
                    ]
                }));
            }
            "embers" => {
                // Warm drifting embers rising lazily with soft sway and glow fade.
                let x0 = width * (0.06 + u0 * 0.88);
                let x1 = (x0 + (u2 - 0.5) * 180.0 * speed).clamp(0.0, width);
                let y0 = height * (0.72 + u1 * 0.30);
                let y1 = (y0 - (180.0 + u3 * height * 0.65) * speed).max(-30.0);
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "circle",
                    "x": x0,
                    "y": y0,
                    "radius": 2.0 + u3 * 3.8,
                    "color": [1.0, 0.48 + u2 * 0.34, 0.12, 0.92],
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f, "easing": "ease_in_out"},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f, "easing": "ease_out"},
                        {"property": "opacity", "from": 0.92, "to": 0.0, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
            _ => {
                // sparks: rise rapidly and fade out.
                let x0 = width * 0.2 + u0 * width * 0.6;
                let y0 = height * 0.85 + u1 * height * 0.15;
                let x1 = (x0 + (u2 - 0.5) * 260.0 * speed).clamp(0.0, width);
                let y1 = (y0 - (140.0 + u3 * height * 0.65) * speed).max(-20.0);
                elements.push(json!({
                    "id": format!("pt-{idx}"),
                    "kind": "circle",
                    "x": x0,
                    "y": y0,
                    "radius": 2.5 + u2 * 3.0,
                    "color": color,
                    "animate": [
                        {"property": "x", "from": x0, "to": x1, "start_frame": 0, "end_frame": end_f, "easing": "ease_out"},
                        {"property": "y", "from": y0, "to": y1, "start_frame": 0, "end_frame": end_f, "easing": "ease_out"},
                        {"property": "opacity", "from": 0.95, "to": 0.0, "start_frame": 0, "end_frame": end_f}
                    ]
                }));
            }
        }
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

/// Optional root-level `beat_sync: { audio, threshold?, max_snap_frames? }` pass:
/// detects audio energy onsets from a project-relative WAV file via `rve_audio::WavSource`
/// and snaps scene cut boundaries within `±max_snap_frames` to the nearest beat onset.
pub(crate) fn apply_beat_sync(document: &mut Value, base: &Path) -> Result<(), String> {
    let Some(root) = document.as_object_mut() else {
        return Ok(());
    };
    let Some(spec) = root.remove("beat_sync") else {
        return Ok(());
    };
    let Some(spec_obj) = spec.as_object() else {
        return Err("`beat_sync` must be an object with `audio`".into());
    };
    let audio_rel = spec_obj
        .get("audio")
        .and_then(Value::as_str)
        .ok_or("`beat_sync.audio` must be a project-relative WAV path")?;
    if !rve_scene::safe_relative_path(audio_rel) {
        return Err(format!(
            "beat_sync audio `{audio_rel}` must be a safe project-relative path"
        ));
    }
    let bytes = rve_graphics::read_project_asset(base, Path::new(audio_rel), MAX_WAV_SOURCE_BYTES)
        .map_err(|e| format!("cannot read beat_sync WAV `{audio_rel}`: {e}"))?;
    let threshold = spec_obj
        .get("threshold")
        .and_then(Value::as_f64)
        .unwrap_or(1.6)
        .clamp(1.05, 8.0);
    let max_snap = spec_obj
        .get("max_snap_frames")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .min(60) as i64;

    let fps_num = root
        .get("fps")
        .and_then(|f| f.get("numerator"))
        .and_then(Value::as_f64)
        .unwrap_or(30.0);
    let fps_den = root
        .get("fps")
        .and_then(|f| f.get("denominator"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .max(1.0);
    let fps = (fps_num / fps_den).max(1.0);

    let limits = AudioLimits::default();
    let mut source = WavSource::new(Cursor::new(&bytes), &limits)
        .map_err(|e| format!("invalid beat_sync WAV `{audio_rel}`: {e}"))?;
    let format = source.format();
    let sr = format.sample_rate.max(1);
    let win_frames = ((sr as f64) * 0.02).round().max(64.0) as usize;
    let mut onset_frames: Vec<i64> = Vec::new();
    let mut prev_rms = 0.0_f64;
    let mut win_idx: usize = 0;

    while let Some(block) = source
        .read_block(win_frames)
        .map_err(|e| format!("beat_sync WAV read error: {e}"))?
    {
        if block.samples.is_empty() {
            break;
        }
        let samples = block.samples.len();
        let sum_sq: f64 = block
            .samples
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum();
        let rms = (sum_sq / samples as f64).sqrt();
        if rms > 0.05 && (prev_rms < 1e-4 || rms > prev_rms * threshold) {
            let t_sec = (win_idx * win_frames) as f64 / (sr as f64);
            let frame = (t_sec * fps).round() as i64;
            if onset_frames.last().is_none_or(|&prev| frame - prev >= 3) {
                onset_frames.push(frame);
            }
        }
        prev_rms = prev_rms * 0.7 + rms * 0.3;
        win_idx += 1;
    }

    if onset_frames.is_empty() {
        return Ok(());
    }
    let Some(scenes) = root.get_mut("scenes").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    if scenes.len() < 2 {
        return Ok(());
    }

    let mut cursor: i64 = 0;
    for i in 0..(scenes.len() - 1) {
        let Some(dur) = scenes[i].get("duration_frames").and_then(Value::as_u64) else {
            continue;
        };
        let cut = cursor + (dur as i64);
        if let Some(&nearest) = onset_frames
            .iter()
            .min_by_key(|&&f| (f - cut).abs())
            .filter(|&&f| (f - cut).abs() <= max_snap)
        {
            let new_dur = (nearest - cursor).max(1) as u64;
            if let Some(obj) = scenes[i].as_object_mut() {
                obj.insert("duration_frames".into(), json!(new_dur));
            }
            cursor += new_dur as i64;
        } else {
            cursor = cut;
        }
    }
    Ok(())
}

/// Expand optional element-level `physics: { kind: "pendulum"|"spring_pop", property, base, amplitude, frequency, damping, phase, start_frame, end_frame }`
/// into deterministic sampled `keyframes` tracks before serde deserialization.
pub(crate) fn apply_secondary_physics(document: &mut Value) -> Result<(), String> {
    let fps_num = document
        .get("fps")
        .and_then(|f| f.get("numerator"))
        .and_then(Value::as_f64)
        .unwrap_or(30.0);
    let fps_den = document
        .get("fps")
        .and_then(|f| f.get("denominator"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .max(1.0);
    let fps = (fps_num / fps_den).max(1.0);

    for owner_key in ["scenes", "components"] {
        let Some(owners) = document.get_mut(owner_key).and_then(Value::as_array_mut) else {
            continue;
        };
        for owner in owners {
            let dur = owner
                .get("duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .max(2);
            let Some(elements) = owner.get_mut("elements").and_then(Value::as_array_mut) else {
                continue;
            };
            for el in elements {
                let Some(obj) = el.as_object_mut() else {
                    continue;
                };
                let Some(phys) = obj.remove("physics") else {
                    continue;
                };
                let Some(pmap) = phys.as_object() else {
                    return Err("element `physics` must be an object".into());
                };
                let kind = pmap
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("pendulum");
                if !matches!(kind, "pendulum" | "spring_pop") {
                    return Err(format!(
                        "unsupported physics kind `{kind}` (expected pendulum or spring_pop)"
                    ));
                }
                let property = pmap
                    .get("property")
                    .and_then(Value::as_str)
                    .unwrap_or(if kind == "pendulum" {
                        "rotation_degrees"
                    } else {
                        "scale_x"
                    })
                    .to_owned();
                let base_val = pmap
                    .get("base")
                    .and_then(Value::as_f64)
                    .unwrap_or(if kind == "spring_pop" { 1.0 } else { 0.0 });
                let amplitude = pmap
                    .get("amplitude")
                    .and_then(Value::as_f64)
                    .unwrap_or(if kind == "pendulum" { 10.0 } else { 0.35 });
                let frequency = pmap
                    .get("frequency")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.5)
                    .clamp(0.05, 16.0);
                let damping = pmap
                    .get("damping")
                    .and_then(Value::as_f64)
                    .unwrap_or(if kind == "pendulum" { 0.25 } else { 3.5 })
                    .clamp(0.0, 20.0);
                let phase = pmap.get("phase").and_then(Value::as_f64).unwrap_or(0.0);
                let start_f = pmap
                    .get("start_frame")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(dur.saturating_sub(2));
                let end_f = pmap
                    .get("end_frame")
                    .and_then(Value::as_u64)
                    .unwrap_or(dur.saturating_sub(1))
                    .min(dur.saturating_sub(1))
                    .max(start_f + 1);

                let span = end_f - start_f;
                let step = (span / 32).max(2);
                let mut points = Vec::new();
                let mut f = start_f;
                loop {
                    let t = (f - start_f) as f64 / fps;
                    let env = (-damping * t).exp();
                    let val = if kind == "pendulum" {
                        base_val
                            + amplitude
                                * env
                                * (std::f64::consts::TAU * frequency * t + phase).sin()
                    } else {
                        base_val
                            - amplitude
                                * env
                                * (std::f64::consts::TAU * frequency * t + phase).cos()
                    };
                    points.push(json!({
                        "frame": f,
                        "value": (val * 10000.0).round() / 10000.0
                    }));
                    if f >= end_f {
                        break;
                    }
                    f = (f + step).min(end_f);
                }
                let kfs = obj
                    .entry("keyframes".to_owned())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = kfs.as_array_mut() {
                    arr.push(json!({
                        "property": property,
                        "points": points
                    }));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atmospheric_particle_presets_rain_ripples_and_embers_build_deterministically() {
        for preset in ["rain", "ripples", "embers"] {
            let mut obj = Map::new();
            obj.insert("preset".into(), json!(preset));
            obj.insert("count".into(), json!(12));
            obj.insert("seed".into(), json!(42));
            let (w, h, els_a) = build_particles(&obj, 60).unwrap();
            let (_, _, els_b) = build_particles(&obj, 60).unwrap();
            assert_eq!((w, h), (1280, 720));
            assert_eq!(els_a.len(), 12);
            assert_eq!(els_a, els_b);
        }
    }

    #[test]
    fn beat_sync_snaps_scene_cut_to_nearest_wav_onset() {
        let dir = std::env::temp_dir().join(format!("rve-beatsync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Write a 2-second 48 kHz mono 16-bit PCM WAV with a loud transient at 1.00s (frame 30 @ 30fps).
        let sr: u32 = 48_000;
        let total = (sr * 2) as usize;
        let mut pcm = vec![0i16; total];
        for (i, sample) in pcm.iter_mut().enumerate().take(49_500).skip(48_000) {
            let phase = (i as f32) * 0.08;
            *sample = (phase.sin() * 28_000.0) as i16;
        }
        let data_bytes = (total * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for s in pcm {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(dir.join("beat.wav"), &wav).unwrap();

        let mut doc = json!({
            "fps": { "numerator": 30, "denominator": 1 },
            "beat_sync": { "audio": "beat.wav", "max_snap_frames": 6 },
            "scenes": [
                { "id": "s1", "duration_frames": 27, "elements": [] },
                { "id": "s2", "duration_frames": 30, "elements": [] }
            ]
        });
        apply_beat_sync(&mut doc, &dir).unwrap();
        assert!(doc.get("beat_sync").is_none());
        assert_eq!(doc["scenes"][0]["duration_frames"].as_u64(), Some(30));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn secondary_physics_lowers_pendulum_and_spring_pop_to_keyframes() {
        let mut doc = json!({
            "fps": { "numerator": 30, "denominator": 1 },
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [
                    {
                        "id": "lamp",
                        "kind": "rect",
                        "physics": { "kind": "pendulum", "property": "rotation_degrees", "amplitude": 12.0, "frequency": 1.2, "damping": 0.4 }
                    },
                    {
                        "id": "badge",
                        "kind": "rect",
                        "physics": { "kind": "spring_pop", "property": "scale_x", "base": 1.0, "amplitude": 0.5, "frequency": 2.0, "damping": 3.0 }
                    }
                ]
            }]
        });
        apply_secondary_physics(&mut doc).unwrap();
        let els = doc["scenes"][0]["elements"].as_array().unwrap();
        assert!(els[0].get("physics").is_none());
        assert_eq!(els[0]["keyframes"][0]["property"], "rotation_degrees");
        assert!(els[0]["keyframes"][0]["points"].as_array().unwrap().len() >= 10);
        assert_eq!(els[1]["keyframes"][0]["property"], "scale_x");
    }
}
