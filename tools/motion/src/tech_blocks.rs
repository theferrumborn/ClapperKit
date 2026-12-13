//! Pure-Rust technical explainer visual blocks (`diagram`, `terminal`, `code_diff`, `callout`)
//! for `rve motion`.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;

const MAX_NODES: usize = 20;
const MAX_EDGES: usize = 32;
const MAX_MERMAID_BYTES: u64 = 256 * 1024;
const MAX_TERMINAL_LINES: usize = 20;
const MAX_DIFF_LINES: usize = 24;

/// Conservative word-wrap line counter matching the embedded sans font's
/// average glyph advance (~0.58 * font_size) so multi-line cards, diagram
/// nodes, and edge labels never overlap or clip vertically.
pub(crate) fn estimate_wrapped_lines(text: &str, font_size: f64, max_width: f64) -> usize {
    if text.is_empty() || font_size <= 0.0 || max_width <= 0.0 {
        return 1;
    }
    let char_w = font_size * 0.58;
    let mut lines = 0usize;
    for raw_line in text.split('\n') {
        let mut cur_w = 0.0_f64;
        let mut line_count = 1usize;
        for word in raw_line.split_whitespace() {
            let word_w = word.chars().count() as f64 * char_w;
            if cur_w > 0.0 && cur_w + char_w + word_w > max_width {
                line_count += 1;
                cur_w = word_w;
            } else if cur_w > 0.0 {
                cur_w += char_w + word_w;
            } else {
                cur_w = word_w;
            }
            if word_w > max_width {
                let extra = ((word_w / max_width).ceil() as usize).saturating_sub(1);
                line_count += extra;
                cur_w = word_w % max_width;
            }
        }
        lines += line_count;
    }
    lines.max(1)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagramNode {
    id: String,
    label: String,
    #[serde(default)]
    sublabel: Option<String>,
    x: f64,
    y: f64,
    #[serde(default)]
    width: Option<f64>,
    #[serde(default)]
    height: Option<f64>,
    #[serde(default)]
    color: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiagramEdge {
    from: String,
    to: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    color: Option<Value>,
    #[serde(default)]
    start_frame: Option<u64>,
    #[serde(default)]
    draw_frames: Option<u64>,
}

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

pub(crate) fn build_diagram(
    object: &Map<String, Value>,
    duration: u64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 960.0, 4096.0)?;
    let height = positive_f64(object, "height", 420.0, 4096.0)?;
    let node_stagger = object
        .get("stagger_frames")
        .and_then(Value::as_u64)
        .unwrap_or(6)
        .min(60);
    let default_draw = object
        .get("draw_frames")
        .and_then(Value::as_u64)
        .unwrap_or(18)
        .clamp(1, duration.max(1));
    let accent = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let mermaid_src: Option<String> = if let Some(inline) = object.get("mermaid") {
        let text = inline
            .as_str()
            .ok_or("diagram `mermaid` must be a string")?;
        if text.len() as u64 > MAX_MERMAID_BYTES {
            return Err("diagram `mermaid` source exceeds 256 KiB limit".into());
        }
        Some(text.to_owned())
    } else if let Some(file_val) = object.get("mermaid_file") {
        let rel = file_val
            .as_str()
            .ok_or("diagram `mermaid_file` must be a project-relative path string")?;
        if !rve_scene::safe_relative_path(rel) {
            return Err(format!(
                "diagram `mermaid_file` `{rel}` must be a safe project-relative path"
            ));
        }
        let bytes = rve_graphics::read_project_asset(root, Path::new(rel), MAX_MERMAID_BYTES)
            .map_err(|e| format!("cannot read diagram `mermaid_file` `{rel}`: {e}"))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("diagram `mermaid_file` `{rel}` is not valid UTF-8: {e}"))?;
        Some(text)
    } else {
        None
    };

    let (nodes, edges): (Vec<DiagramNode>, Vec<DiagramEdge>) = if let Some(mmd) = mermaid_src {
        if object.contains_key("nodes") {
            return Err(
                "diagram cannot set both `mermaid`/`mermaid_file` and explicit `nodes`".into(),
            );
        }
        let (raw_nodes, raw_edges) = crate::mermaid::parse_mermaid_to_diagram(&mmd, width, height)?;
        let nodes = serde_json::from_value(Value::Array(raw_nodes))
            .map_err(|e| format!("invalid mermaid nodes: {e}"))?;
        let edges = serde_json::from_value(Value::Array(raw_edges))
            .map_err(|e| format!("invalid mermaid edges: {e}"))?;
        (nodes, edges)
    } else {
        let raw_nodes = object
            .get("nodes")
            .cloned()
            .ok_or("diagram requires a `nodes` array or `mermaid` / `mermaid_file`")?;
        let nodes: Vec<DiagramNode> =
            serde_json::from_value(raw_nodes).map_err(|e| format!("invalid diagram nodes: {e}"))?;
        let edges: Vec<DiagramEdge> = match object.get("edges") {
            None => Vec::new(),
            Some(raw) => serde_json::from_value(raw.clone())
                .map_err(|e| format!("invalid diagram edges: {e}"))?,
        };
        (nodes, edges)
    };
    if nodes.is_empty() || nodes.len() > MAX_NODES {
        return Err(format!("diagram requires 1..={MAX_NODES} nodes"));
    }
    if edges.len() > MAX_EDGES {
        return Err(format!("diagram supports at most {MAX_EDGES} edges"));
    }

    let mut boxes: HashMap<String, (f64, f64, f64, f64)> = HashMap::new();
    let mut elements = Vec::new();

    for (idx, node) in nodes.iter().enumerate() {
        let nw = node.width.unwrap_or(180.0);
        let nh = node.height.unwrap_or(76.0);
        if !node.x.is_finite()
            || !node.y.is_finite()
            || !nw.is_finite()
            || !nh.is_finite()
            || nw < 32.0
            || nh < 28.0
        {
            return Err(format!("diagram node `{}` has invalid geometry", node.id));
        }
        if boxes
            .insert(node.id.clone(), (node.x, node.y, nw, nh))
            .is_some()
        {
            return Err(format!("duplicate diagram node id `{}`", node.id));
        }
        let enter_delay = (idx as u64)
            .saturating_mul(node_stagger)
            .min(duration.saturating_sub(2));
        let enter_dur = 12_u64.min(duration.saturating_sub(enter_delay).max(1));
        let stroke_color = node.color.clone().unwrap_or_else(|| accent.clone());

        // Node outer frame (accent border) + inner card surface.
        elements.push(json!({
            "id": format!("node-border-{idx}"),
            "kind": "rect",
            "x": node.x,
            "y": node.y,
            "width": nw,
            "height": nh,
            "radius": 10.0,
            "color": stroke_color,
            "opacity": 0.24,
            "enter": {"kind": "scale_in", "delay_frames": enter_delay, "duration_frames": enter_dur, "easing": "back_out"}
        }));
        elements.push(json!({
            "id": format!("node-bar-{idx}"),
            "kind": "rect",
            "x": node.x,
            "y": node.y,
            "width": 5.0,
            "height": nh,
            "radius": 2.0,
            "color": stroke_color,
            "enter": {"kind": "fade", "delay_frames": enter_delay, "duration_frames": enter_dur}
        }));
        let node_text_max_w = (nw - 28.0).max(24.0);
        let base_label_size = match object.get("label_size").and_then(Value::as_f64) {
            Some(v) if v.is_finite() && v > 4.0 && v <= 96.0 => v,
            _ => (nh * 0.24).clamp(16.0, 32.0),
        };
        // Avoid mid-word splits inside compact diagram boxes by scaling the
        // auto font size down gently when a single word exceeds the box width.
        let longest_word_chars = node
            .label
            .split_whitespace()
            .map(|w| w.chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
        let label_size = if object.get("label_size").is_none()
            && (longest_word_chars as f64 * base_label_size * 0.60) > node_text_max_w
        {
            (node_text_max_w / (longest_word_chars as f64 * 0.60)).clamp(12.5, base_label_size)
        } else {
            base_label_size
        };
        let sub_size = match object.get("sublabel_size").and_then(Value::as_f64) {
            Some(v) if v.is_finite() && v > 4.0 && v <= 72.0 => v,
            _ => (nh * 0.17).clamp(12.0, 22.0),
        };
        let lbl_lines = estimate_wrapped_lines(&node.label, label_size, node_text_max_w);
        let lbl_h = lbl_lines as f64 * label_size * 1.22;
        let (label_y, sub_y) = if let Some(sub) = &node.sublabel {
            let sub_lines = estimate_wrapped_lines(sub, sub_size, node_text_max_w);
            let sub_h = sub_lines as f64 * sub_size * 1.22;
            let total_h = lbl_h + 6.0 + sub_h;
            let ly = node.y + (nh - total_h).max(6.0) * 0.48;
            (ly, ly + lbl_h + 6.0)
        } else {
            (node.y + (nh - lbl_h).max(4.0) * 0.48, 0.0)
        };
        elements.push(json!({
            "id": format!("node-label-{idx}"),
            "kind": "text",
            "x": node.x + 18.0,
            "y": label_y,
            "text": node.label,
            "size": label_size,
            "max_width": node_text_max_w,
            "color": "text",
            "enter": {"kind": "fade", "delay_frames": enter_delay, "duration_frames": enter_dur}
        }));
        if let Some(sub) = &node.sublabel {
            elements.push(json!({
                "id": format!("node-sub-{idx}"),
                "kind": "text",
                "x": node.x + 18.0,
                "y": sub_y,
                "text": sub,
                "size": sub_size,
                "max_width": node_text_max_w,
                "color": "muted",
                "enter": {"kind": "fade", "delay_frames": enter_delay, "duration_frames": enter_dur}
            }));
        }
    }

    for (idx, edge) in edges.iter().enumerate() {
        let &(fx, fy, fw, fh) = boxes.get(&edge.from).ok_or_else(|| {
            format!(
                "diagram edge references unknown `from` node `{}`",
                edge.from
            )
        })?;
        let &(tx, ty, tw, th) = boxes
            .get(&edge.to)
            .ok_or_else(|| format!("diagram edge references unknown `to` node `{}`", edge.to))?;
        let (fcx, fcy) = (fx + fw * 0.5, fy + fh * 0.5);
        let (tcx, tcy) = (tx + tw * 0.5, ty + th * 0.5);
        let (dx, dy) = (tcx - fcx, tcy - fcy);
        let (sx, sy, ex, ey) = if dx.abs() >= dy.abs() {
            if dx >= 0.0 {
                (fx + fw + 2.0, fcy, tx - 4.0, tcy)
            } else {
                (fx - 2.0, fcy, tx + tw + 4.0, tcy)
            }
        } else if dy >= 0.0 {
            (fcx, fy + fh + 2.0, tcx, ty - 4.0)
        } else {
            (fcx, fy - 2.0, tcx, ty + th + 4.0)
        };

        let seg_dx = ex - sx;
        let seg_dy = ey - sy;
        let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy).sqrt().max(1.0);
        let ux = seg_dx / seg_len;
        let uy = seg_dy / seg_len;
        let arrow = 10.0_f64.min(seg_len * 0.35);
        let px = -uy;
        let py = ux;
        let head1_x = ex - ux * arrow + px * (arrow * 0.55);
        let head1_y = ey - uy * arrow + py * (arrow * 0.55);
        let head2_x = ex - ux * arrow - px * (arrow * 0.55);
        let head2_y = ey - uy * arrow - py * (arrow * 0.55);

        let edge_start = edge.start_frame.unwrap_or_else(|| {
            ((nodes.len() as u64).saturating_mul(node_stagger) + (idx as u64) * 8)
                .min(duration.saturating_sub(2))
        });
        let draw = edge
            .draw_frames
            .unwrap_or(default_draw)
            .clamp(1, duration.saturating_sub(edge_start).max(1));
        let edge_end = (edge_start + draw).min(duration.saturating_sub(1).max(edge_start + 1));
        let edge_color = edge.color.clone().unwrap_or_else(|| accent.clone());

        elements.push(json!({
            "id": format!("edge-line-{idx}"),
            "kind": "vector",
            "x": 0.0,
            "y": 0.0,
            "color": edge_color,
            "shape": {
                "source": {
                    "type": "inline",
                    "path": {
                        "commands": [
                            {"type": "move", "to": [sx, sy]},
                            {"type": "line", "to": [ex, ey]},
                            {"type": "move", "to": [head1_x, head1_y]},
                            {"type": "line", "to": [ex, ey]},
                            {"type": "line", "to": [head2_x, head2_y]}
                        ]
                    }
                },
                "fill": false,
                "stroke": {"width": 3.0},
                "reveal": {
                    "keyframes": [
                        {"frame": edge_start, "range": {"start": 0.0, "end": 0.0}, "easing": {"type": "linear"}},
                        {"frame": edge_end, "range": {"start": 0.0, "end": 1.0}, "easing": {"type": "cubic_bezier", "x1": 0.22, "y1": 1.0, "x2": 0.36, "y2": 1.0}}
                    ]
                }
            }
        }));
        if let Some(label) = &edge.label {
            let base_sz = (height * 0.032).clamp(12.0, 18.0);
            if dy.abs() > dx.abs() {
                // Vertical arrow: place label cleanly to the right of the shaft.
                let est_w = (label.chars().count() as f64 * base_sz * 0.58).clamp(24.0, 180.0);
                let mx = ((sx + ex) * 0.5 + 14.0).clamp(4.0, (width - est_w).max(4.0));
                let my =
                    ((sy + ey) * 0.5 - base_sz * 0.6).clamp(4.0, (height - base_sz - 4.0).max(4.0));
                elements.push(json!({
                    "id": format!("edge-lbl-{idx}"),
                    "kind": "text",
                    "x": mx,
                    "y": my,
                    "text": label,
                    "size": base_sz,
                    "max_width": (width - mx - 4.0).max(36.0),
                    "color": "muted",
                    "enter": {"kind": "fade", "delay_frames": edge_start, "duration_frames": 8}
                }));
            } else {
                // Horizontal arrow: fit strictly inside the gap between nodes so
                // labels never spill over adjacent node boxes.
                let avail_gap = (seg_len - 8.0).max(40.0);
                let chars = label.chars().count().max(1) as f64;
                let raw_w = chars * base_sz * 0.58;
                let edge_sz = if raw_w <= avail_gap {
                    base_sz
                } else {
                    (avail_gap / (chars * 0.58)).clamp(11.0, base_sz)
                };
                let lines = estimate_wrapped_lines(label, edge_sz, avail_gap);
                let block_w = (chars * edge_sz * 0.58).min(avail_gap);
                let lbl_h = lines as f64 * edge_sz * 1.24;
                let gap_left = sx.min(ex) + 4.0;
                let mx = if lines > 1 {
                    gap_left.clamp(4.0, (width - avail_gap).max(4.0))
                } else {
                    ((sx + ex) * 0.5 - block_w * 0.5).clamp(gap_left, (width - block_w).max(4.0))
                };
                let my =
                    ((sy + ey) * 0.5 - lbl_h - 10.0).clamp(4.0, (height - lbl_h - 4.0).max(4.0));
                elements.push(json!({
                    "id": format!("edge-lbl-{idx}"),
                    "kind": "text",
                    "x": mx,
                    "y": my,
                    "text": label,
                    "size": edge_sz,
                    "max_width": avail_gap,
                    "color": "muted",
                    "enter": {"kind": "fade", "delay_frames": edge_start, "duration_frames": 8}
                }));
            }
        }
    }

    // Optional timed node spotlight steps (`focus_steps: [{ frame, target, color? }]`).
    if let Some(steps) = object.get("focus_steps").and_then(Value::as_array) {
        let mut parsed_steps: Vec<(u64, String, Value)> = Vec::new();
        for step in steps.iter().take(24) {
            let frame = step
                .get("frame")
                .and_then(Value::as_u64)
                .ok_or("diagram focus_steps entry requires `frame`")?;
            let target = step
                .get("target")
                .and_then(Value::as_str)
                .ok_or("diagram focus_steps entry requires node ID `target`")?;
            let col = step.get("color").cloned().unwrap_or_else(|| accent.clone());
            parsed_steps.push((
                frame.min(duration.saturating_sub(1)),
                target.to_owned(),
                col,
            ));
        }
        parsed_steps.sort_by_key(|(f, _, _)| *f);
        for (i, (sf, target, col)) in parsed_steps.iter().enumerate() {
            let &(nx, ny, nw, nh) = boxes
                .get(target)
                .ok_or_else(|| format!("diagram focus_steps references unknown node `{target}`"))?;
            let ef = parsed_steps
                .get(i + 1)
                .map(|(nf, _, _)| *nf)
                .unwrap_or(duration)
                .max(sf + 1)
                .min(duration);
            elements.push(json!({
                "id": format!("diag-focus-{i}"),
                "kind": "rect",
                "x": nx,
                "y": ny,
                "width": nw,
                "height": nh,
                "radius": 10.0,
                "color": col,
                "opacity": 0.28,
                "start_frame": sf,
                "end_frame": ef,
                "enter": {"kind": "fade", "duration_frames": 5},
                "exit": {"kind": "fade", "duration_frames": 5}
            }));
        }
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TerminalLineInput {
    Plain(String),
    Styled {
        text: String,
        #[serde(default)]
        color: Option<Value>,
    },
}

pub(crate) fn build_terminal(
    object: &Map<String, Value>,
    duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 820.0, 4096.0)?;
    let height = positive_f64(object, "height", 360.0, 4096.0)?;
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("rve — zsh");
    let prompt = object.get("prompt").and_then(Value::as_str).unwrap_or("$ ");
    let command = object
        .get("command")
        .and_then(Value::as_str)
        .ok_or("terminal requires a `command` string")?;
    let font_size = positive_f64(object, "size", 16.0, 48.0)?;
    let type_frames = object
        .get("type_frames")
        .and_then(Value::as_u64)
        .unwrap_or(24)
        .clamp(1, duration.max(1));
    let line_stagger = object
        .get("line_stagger_frames")
        .and_then(Value::as_u64)
        .unwrap_or(8)
        .clamp(1, 90);
    let accent = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let lines: Vec<TerminalLineInput> = match object.get("lines") {
        None => Vec::new(),
        Some(raw) => serde_json::from_value(raw.clone())
            .map_err(|e| format!("invalid terminal lines: {e}"))?,
    };
    if lines.len() > MAX_TERMINAL_LINES {
        return Err(format!(
            "terminal supports at most {MAX_TERMINAL_LINES} output lines"
        ));
    }

    let header_h = 34.0;
    let pad_x = 18.0;
    let line_h = (font_size * 1.55).max(20.0);
    let mut elements = Vec::new();

    // Terminal shell backdrop & header bar.
    elements.push(json!({
        "id": "term-bg",
        "kind": "rect",
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": height,
        "radius": 12.0,
        "color": [0.06, 0.07, 0.09, 0.96]
    }));
    elements.push(json!({
        "id": "term-hdr",
        "kind": "rect",
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": header_h,
        "radius": 12.0,
        "color": [0.12, 0.14, 0.18, 1.0]
    }));
    elements.push(json!({
        "id": "term-hdr-base",
        "kind": "rect",
        "x": 0.0,
        "y": header_h - 12.0,
        "width": width,
        "height": 12.0,
        "radius": 0.0,
        "color": [0.12, 0.14, 0.18, 1.0]
    }));
    for (idx, dot_color) in [
        json!([0.95, 0.36, 0.34, 1.0]),
        json!([0.96, 0.74, 0.24, 1.0]),
        json!([0.27, 0.78, 0.42, 1.0]),
    ]
    .into_iter()
    .enumerate()
    {
        elements.push(json!({
            "id": format!("term-dot-{idx}"),
            "kind": "circle",
            "x": 20.0 + idx as f64 * 18.0,
            "y": header_h * 0.5,
            "radius": 5.5,
            "color": dot_color
        }));
    }
    elements.push(json!({
        "id": "term-title",
        "kind": "text",
        "x": 82.0,
        "y": 9.0,
        "text": title,
        "size": 13.0,
        "color": [0.76, 0.80, 0.86, 1.0]
    }));

    // Command prompt line with typewriter reveal.
    let cmd_y = header_h + 16.0;
    let cmd_max_w = (width - pad_x * 2.0).max(40.0);
    let full_cmd = format!("{prompt}{command}");
    let cmd_lines = estimate_wrapped_lines(&full_cmd, font_size, cmd_max_w);
    let char_count = full_cmd.chars().count().max(1) as u64;
    let per_char = (type_frames / char_count).max(1);
    elements.push(json!({
        "id": "term-cmd",
        "kind": "text",
        "x": pad_x,
        "y": cmd_y,
        "text": full_cmd,
        "size": font_size,
        "max_width": cmd_max_w,
        "color": accent,
        "reveal": {
            "kind": "typewriter",
            "start_frame": 2,
            "stagger_frames": per_char,
            "duration_frames": 2
        }
    }));

    // Staggered output lines start below the wrapped command height so they never collide.
    let output_y0 = cmd_y + cmd_lines as f64 * line_h + 8.0;
    let output_start = (2 + type_frames + 4).min(duration.saturating_sub(2));
    for (idx, line) in lines.into_iter().enumerate() {
        let y = output_y0 + line_h * idx as f64;
        if y + font_size > height - 10.0 {
            break;
        }
        let (text, color) = match line {
            TerminalLineInput::Plain(s) => (s, json!([0.88, 0.91, 0.95, 1.0])),
            TerminalLineInput::Styled { text, color } => (
                text,
                color.unwrap_or_else(|| json!([0.88, 0.91, 0.95, 1.0])),
            ),
        };
        let delay = (output_start + (idx as u64) * line_stagger).min(duration.saturating_sub(1));
        elements.push(json!({
            "id": format!("term-line-{idx}"),
            "kind": "text",
            "x": pad_x,
            "y": y,
            "text": text,
            "size": font_size * 0.92,
            "max_width": cmd_max_w,
            "color": color,
            "start_frame": delay,
            "enter": {"kind": "fade", "duration_frames": 4}
        }));
    }

    // Blinking cursor indicator positioned cleanly after the command text (not pinned to far right edge).
    let last_cmd_line_len = full_cmd
        .lines()
        .last()
        .map(|s| s.chars().count())
        .unwrap_or(char_count as usize);
    let est_cmd_x = if cmd_lines == 1 {
        pad_x + last_cmd_line_len as f64 * font_size * 0.60 + 6.0
    } else {
        pad_x + ((last_cmd_line_len as f64 * font_size * 0.60) % cmd_max_w) + 6.0
    };
    let cursor_y =
        (cmd_y + (cmd_lines.saturating_sub(1)) as f64 * line_h + 1.0).min(height - font_size - 6.0);
    let cursor_x = est_cmd_x.clamp(pad_x, (width - pad_x - 10.0).max(pad_x));
    let mut blink_pts = Vec::new();
    let mut f = 0_u64;
    let mut on = true;
    while f < duration && blink_pts.len() < 32 {
        blink_pts.push(json!({"frame": f, "value": if on { 1.0 } else { 0.1 }, "easing": "step"}));
        f += 15;
        on = !on;
    }
    elements.push(json!({
        "id": "term-cursor",
        "kind": "rect",
        "x": cursor_x,
        "y": cursor_y,
        "width": 9.0,
        "height": font_size,
        "radius": 2.0,
        "color": accent,
        "keyframes": [{"property": "opacity", "points": blink_pts}]
    }));

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

pub(crate) fn build_code_diff(
    object: &Map<String, Value>,
    duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 860.0, 4096.0)?;
    let height = positive_f64(object, "height", 380.0, 4096.0)?;
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("diff --git");
    let font_size = positive_f64(object, "size", 15.0, 42.0)?;
    let stagger = object
        .get("stagger_frames")
        .and_then(Value::as_u64)
        .unwrap_or(4)
        .min(40);
    let raw_lines = object
        .get("lines")
        .and_then(Value::as_array)
        .ok_or("code_diff requires a `lines` array of diff strings")?;
    if raw_lines.is_empty() || raw_lines.len() > MAX_DIFF_LINES {
        return Err(format!("code_diff requires 1..={MAX_DIFF_LINES} lines"));
    }

    let header_h = 34.0;
    let pad_x = 14.0;
    let row_h = ((height - header_h - 16.0) / raw_lines.len() as f64)
        .clamp(font_size * 1.25, font_size * 2.1);

    let mut elements = Vec::new();
    elements.push(json!({
        "id": "diff-bg",
        "kind": "rect",
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": height,
        "radius": 12.0,
        "color": [0.07, 0.08, 0.11, 0.96]
    }));
    elements.push(json!({
        "id": "diff-hdr",
        "kind": "rect",
        "x": 0.0,
        "y": 0.0,
        "width": width,
        "height": header_h,
        "radius": 12.0,
        "color": [0.13, 0.15, 0.20, 1.0]
    }));
    elements.push(json!({
        "id": "diff-hdr-base",
        "kind": "rect",
        "x": 0.0,
        "y": header_h - 12.0,
        "width": width,
        "height": 12.0,
        "radius": 0.0,
        "color": [0.13, 0.15, 0.20, 1.0]
    }));
    elements.push(json!({
        "id": "diff-title",
        "kind": "text",
        "x": pad_x,
        "y": 9.0,
        "text": title,
        "size": 13.0,
        "color": [0.78, 0.83, 0.90, 1.0]
    }));

    for (idx, item) in raw_lines.iter().enumerate() {
        let line = item.as_str().ok_or("code_diff lines must be strings")?;
        let y = header_h + 8.0 + idx as f64 * row_h;
        if y + font_size > height - 6.0 {
            break;
        }
        let delay = (idx as u64)
            .saturating_mul(stagger)
            .min(duration.saturating_sub(2));
        let (band_color, bar_color, text_color) = if line.starts_with('+') {
            (
                Some(json!([0.14, 0.56, 0.30, 0.26])),
                Some(json!([0.28, 0.86, 0.48, 1.0])),
                json!([0.74, 0.98, 0.82, 1.0]),
            )
        } else if line.starts_with('-') {
            (
                Some(json!([0.64, 0.18, 0.20, 0.26])),
                Some(json!([0.95, 0.38, 0.40, 1.0])),
                json!([0.99, 0.76, 0.78, 1.0]),
            )
        } else if line.starts_with("@@") {
            (
                Some(json!([0.20, 0.34, 0.56, 0.24])),
                None,
                json!([0.62, 0.82, 0.99, 1.0]),
            )
        } else {
            (None, None, json!([0.84, 0.87, 0.92, 1.0]))
        };

        if let Some(bc) = band_color {
            elements.push(json!({
                "id": format!("diff-band-{idx}"),
                "kind": "rect",
                "x": 6.0,
                "y": y,
                "width": width - 12.0,
                "height": row_h - 1.0,
                "radius": 4.0,
                "color": bc,
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 6}
            }));
        }
        if let Some(bar) = bar_color {
            elements.push(json!({
                "id": format!("diff-bar-{idx}"),
                "kind": "rect",
                "x": 6.0,
                "y": y,
                "width": 4.0,
                "height": row_h - 1.0,
                "radius": 2.0,
                "color": bar,
                "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 6}
            }));
        }
        elements.push(json!({
            "id": format!("diff-txt-{idx}"),
            "kind": "text",
            "x": pad_x + 4.0,
            "y": y + ((row_h - font_size) * 0.42).max(1.0),
            "text": line,
            "size": font_size,
            "max_width": (width - pad_x * 2.0 - 8.0).max(40.0),
            "color": text_color,
            "enter": {"kind": "fade", "delay_frames": delay, "duration_frames": 6}
        }));
    }

    // Optional timed line spotlight (`focus_steps: [{ frame, line, color? }]`, 1-based line index).
    if let Some(steps) = object.get("focus_steps").and_then(Value::as_array) {
        let mut parsed_steps: Vec<(u64, usize, Value)> = Vec::new();
        for step in steps.iter().take(24) {
            let frame = step
                .get("frame")
                .and_then(Value::as_u64)
                .ok_or("code_diff focus_steps entry requires `frame`")?;
            let line_num = step
                .get("line")
                .and_then(Value::as_u64)
                .filter(|&n| n >= 1 && (n as usize) <= raw_lines.len())
                .ok_or("code_diff focus_steps `line` must be a 1-based line number")?
                as usize;
            let col = step
                .get("color")
                .cloned()
                .unwrap_or_else(|| json!("accent"));
            parsed_steps.push((frame.min(duration.saturating_sub(1)), line_num, col));
        }
        parsed_steps.sort_by_key(|(f, _, _)| *f);
        for (i, (sf, line_num, col)) in parsed_steps.iter().enumerate() {
            let y = header_h + 8.0 + (line_num - 1) as f64 * row_h;
            let ef = parsed_steps
                .get(i + 1)
                .map(|(nf, _, _)| *nf)
                .unwrap_or(duration)
                .max(sf + 1)
                .min(duration);
            elements.push(json!({
                "id": format!("diff-focus-{i}"),
                "kind": "rect",
                "x": 6.0,
                "y": y,
                "width": width - 12.0,
                "height": row_h - 1.0,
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

pub(crate) fn build_callout(
    object: &Map<String, Value>,
    duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 360.0, 4096.0)?;
    let height = positive_f64(object, "height", 140.0, 4096.0)?;
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .ok_or("callout requires a `text` string")?;
    let subtext = object.get("subtext").and_then(Value::as_str);
    let accent = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));
    let draw_frames = object
        .get("draw_frames")
        .and_then(Value::as_u64)
        .unwrap_or(16)
        .clamp(1, duration.max(1));

    let target = match object.get("target") {
        Some(Value::Array(arr)) if arr.len() == 2 => {
            let tx = arr[0]
                .as_f64()
                .ok_or("callout target[0] must be a number")?;
            let ty = arr[1]
                .as_f64()
                .ok_or("callout target[1] must be a number")?;
            if !tx.is_finite() || !ty.is_finite() {
                return Err("callout target coordinates must be finite".into());
            }
            [tx, ty]
        }
        None => [18.0, height - 18.0],
        _ => return Err("callout target must be a [x, y] pair".into()),
    };

    let label_size = match object.get("label_size").and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v > 4.0 && v <= 96.0 => v,
        _ => (height * 0.14).clamp(15.0, 32.0),
    };
    let sub_size = match object.get("sublabel_size").and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v > 4.0 && v <= 72.0 => v,
        _ => (label_size * 0.78).clamp(12.0, 24.0),
    };
    let box_w = (width * 0.66).clamp(150.0, width - 20.0);
    let text_max_w = (box_w - 28.0).max(24.0);
    let title_lines = estimate_wrapped_lines(text, label_size, text_max_w);
    let title_h = title_lines as f64 * label_size * 1.24;
    let sub_lines = subtext.map_or(0, |s| estimate_wrapped_lines(s, sub_size, text_max_w));
    let sub_h = sub_lines as f64 * sub_size * 1.24;
    let gap_v = if subtext.is_some() { 8.0 } else { 0.0 };
    let pad_v = 14.0;
    let content_h = title_h + gap_v + sub_h;
    let min_box_h = if subtext.is_some() { 68.0 } else { 44.0 };
    let box_h = (content_h + pad_v * 2.0).max(min_box_h);
    let box_pos = match object.get("box_pos") {
        Some(Value::Array(arr)) if arr.len() == 2 => [
            arr[0]
                .as_f64()
                .ok_or("callout box_pos[0] must be a number")?,
            arr[1]
                .as_f64()
                .ok_or("callout box_pos[1] must be a number")?,
        ],
        None => [width - box_w - 6.0, 6.0],
        _ => return Err("callout box_pos must be a [x, y] pair".into()),
    };

    // Route the leader line cleanly to the exterior card edge facing `target`
    // so it never cuts diagonally across the card text.
    let bx0 = box_pos[0];
    let by0 = box_pos[1];
    let bx1 = bx0 + box_w;
    let by1 = by0 + box_h;
    let bcy = by0 + box_h * 0.5;
    let (elbow, anchor) = if target[1] < by0 - 4.0 {
        let ax = target[0].clamp(bx0 + 18.0, bx1 - 18.0);
        ([ax, (target[1] + by0) * 0.5], [ax, by0])
    } else if target[1] > by1 + 4.0 {
        let ax = target[0].clamp(bx0 + 18.0, bx1 - 18.0);
        ([ax, (target[1] + by1) * 0.5], [ax, by1])
    } else if target[0] > bx1 {
        ([(target[0] + bx1) * 0.5, bcy], [bx1, bcy])
    } else {
        ([(target[0] + bx0) * 0.5, bcy], [bx0, bcy])
    };
    let end_frame = draw_frames.min(duration.saturating_sub(1).max(1));
    let text_y = by0 + (box_h - content_h).max(8.0) * 0.48;
    let sub_y = text_y + title_h + gap_v;

    let mut elements = vec![
        // Target pulsing ring + core dot.
        json!({
            "id": "callout-ring",
            "kind": "circle",
            "x": target[0],
            "y": target[1],
            "radius": 11.0,
            "color": accent,
            "opacity": 0.28,
            "enter": {"kind": "scale_in", "duration_frames": 10, "easing": "back_out"}
        }),
        json!({
            "id": "callout-dot",
            "kind": "circle",
            "x": target[0],
            "y": target[1],
            "radius": 5.0,
            "color": accent
        }),
        // Animated leader line.
        json!({
            "id": "callout-leader",
            "kind": "vector",
            "x": 0.0,
            "y": 0.0,
            "color": accent,
            "shape": {
                "source": {
                    "type": "inline",
                    "path": {
                        "commands": [
                            {"type": "move", "to": [target[0], target[1]]},
                            {"type": "line", "to": elbow},
                            {"type": "line", "to": anchor}
                        ]
                    }
                },
                "fill": false,
                "stroke": {"width": 2.5},
                "reveal": {
                    "keyframes": [
                        {"frame": 0, "range": {"start": 0.0, "end": 0.0}, "easing": {"type": "linear"}},
                        {"frame": end_frame, "range": {"start": 0.0, "end": 1.0}, "easing": {"type": "cubic_bezier", "x1": 0.22, "y1": 1.0, "x2": 0.36, "y2": 1.0}}
                    ]
                }
            }
        }),
        // Label card.
        json!({
            "id": "callout-card",
            "kind": "rect",
            "x": bx0,
            "y": by0,
            "width": box_w,
            "height": box_h,
            "radius": 8.0,
            "color": accent,
            "opacity": 0.22,
            "enter": {"kind": "fade", "delay_frames": end_frame / 2, "duration_frames": 8}
        }),
        json!({
            "id": "callout-bar",
            "kind": "rect",
            "x": bx0,
            "y": by0,
            "width": 4.0,
            "height": box_h,
            "radius": 2.0,
            "color": accent,
            "enter": {"kind": "fade", "delay_frames": end_frame / 2, "duration_frames": 8}
        }),
        json!({
            "id": "callout-text",
            "kind": "text",
            "x": bx0 + 16.0,
            "y": text_y,
            "text": text,
            "size": label_size,
            "max_width": text_max_w,
            "color": "text",
            "enter": {"kind": "fade", "delay_frames": end_frame / 2, "duration_frames": 8}
        }),
    ];

    if let Some(sub) = subtext {
        elements.push(json!({
            "id": "callout-sub",
            "kind": "text",
            "x": bx0 + 16.0,
            "y": sub_y,
            "text": sub,
            "size": sub_size,
            "max_width": text_max_w,
            "color": "muted",
            "enter": {"kind": "fade", "delay_frames": end_frame / 2, "duration_frames": 8}
        }));
    }

    let comp_w = width.max(bx1 + 12.0).max(target[0] + 18.0);
    let comp_h = height.max(by1 + 12.0).max(target[1] + 18.0);
    Ok((comp_w.ceil() as u32, comp_h.ceil() as u32, elements))
}
