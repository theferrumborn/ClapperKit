//! Declarative multi-clip layout blocks (`split_screen`, `pip`) for `rve motion`,
//! inspired by OpenMontage's multi-clip split-screen and Picture-in-Picture workflows.

use serde_json::{Map, Value, json};

const MAX_PANELS: usize = 9;
const MAX_DIMENSION: f64 = 7_680.0;

#[derive(Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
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

fn nonneg_f64(map: &Map<String, Value>, key: &str, default: f64, max: f64) -> Result<f64, String> {
    let v = match map.get(key) {
        None => default,
        Some(val) => val
            .as_f64()
            .ok_or_else(|| format!("{key} must be a number"))?,
    };
    if !v.is_finite() || v < 0.0 || v > max {
        return Err(format!("{key} must be in [0, {max}]"));
    }
    Ok(v)
}

#[derive(Clone, Copy)]
struct PanelStyle<'a> {
    radius: f64,
    border_width: f64,
    border_color: &'a Value,
    default_label_size: f64,
}

fn emit_panel(
    prefix: &str,
    panel: &Map<String, Value>,
    rect: Rect,
    style: PanelStyle<'_>,
    out: &mut Vec<Value>,
) -> Result<(), String> {
    let PanelStyle {
        radius,
        border_width,
        border_color,
        default_label_size,
    } = style;
    let panel_id = panel
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| prefix.to_owned());

    let kind = panel.get("kind").and_then(Value::as_str).unwrap_or("rect");
    let opacity = panel.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(format!("panel `{panel_id}` opacity must be in [0, 1]"));
    }

    if border_width > 0.0 {
        out.push(json!({
            "id": format!("{panel_id}-border"),
            "kind": "rect",
            "x": rect.x,
            "y": rect.y,
            "width": rect.w,
            "height": rect.h,
            "radius": radius,
            "color": border_color.clone(),
        }));
    }

    let inset = border_width;
    let inner = Rect {
        x: rect.x + inset,
        y: rect.y + inset,
        w: (rect.w - 2.0 * inset).max(1.0),
        h: (rect.h - 2.0 * inset).max(1.0),
    };
    let inner_radius = (radius - inset * 0.5).max(0.0);

    match kind {
        "rect" => {
            let color = panel
                .get("color")
                .cloned()
                .unwrap_or_else(|| json!([0.12, 0.14, 0.2, 1.0]));
            out.push(json!({
                "id": panel_id,
                "kind": "rect",
                "x": inner.x,
                "y": inner.y,
                "width": inner.w,
                "height": inner.h,
                "radius": inner_radius,
                "color": color,
                "opacity": opacity,
            }));
        }
        "image" | "svg" => {
            let asset = panel
                .get("asset")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("panel `{panel_id}` of kind `{kind}` needs `asset`"))?;
            let color = panel
                .get("color")
                .cloned()
                .unwrap_or_else(|| json!([1.0, 1.0, 1.0, 1.0]));
            let mut elem = json!({
                "id": panel_id,
                "kind": kind,
                "asset": asset,
                "x": inner.x,
                "y": inner.y,
                "width": inner.w,
                "height": inner.h,
                "color": color,
                "opacity": opacity,
            });
            if let Some(fit) = panel.get("fit") {
                elem["fit"] = fit.clone();
            }
            out.push(elem);
        }
        "video_clip" => {
            let asset = panel
                .get("asset")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("panel `{panel_id}` of kind `video_clip` needs `asset`"))?;
            let clip = panel
                .get("clip")
                .cloned()
                .ok_or_else(|| format!("panel `{panel_id}` of kind `video_clip` needs `clip`"))?;
            let color = panel
                .get("color")
                .cloned()
                .unwrap_or_else(|| json!([1.0, 1.0, 1.0, 1.0]));
            out.push(json!({
                "id": panel_id,
                "kind": "video_clip",
                "asset": asset,
                "clip": clip,
                "x": inner.x,
                "y": inner.y,
                "width": inner.w,
                "height": inner.h,
                "color": color,
                "opacity": opacity,
            }));
        }
        "component" => {
            let component = panel
                .get("component")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    format!("panel `{panel_id}` of kind `component` needs `component`")
                })?;
            let color = panel
                .get("color")
                .cloned()
                .unwrap_or_else(|| json!([1.0, 1.0, 1.0, 1.0]));
            let mut elem = json!({
                "id": panel_id,
                "kind": "component",
                "component": component,
                "x": inner.x,
                "y": inner.y,
                "color": color,
                "opacity": opacity,
            });
            if let Some(start) = panel.get("playback_start_frame") {
                elem["playback_start_frame"] = start.clone();
            }
            out.push(elem);
        }
        other => {
            return Err(format!(
                "panel `{panel_id}` uses unsupported kind `{other}` (expected `rect`, `image`, `svg`, `video_clip`, or `component`)"
            ));
        }
    }

    if let Some(label) = panel
        .get("label")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let label_size = panel
            .get("label_size")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 4.0)
            .unwrap_or(default_label_size);
        let pad_x = (label_size * 0.65).max(10.0);
        let pad_y = (label_size * 0.35).max(6.0);
        let est_text_w = (label.chars().count() as f64) * label_size * 0.56;
        let pill_w = (est_text_w + pad_x * 2.0).min((inner.w - 24.0).max(40.0));
        let pill_h = label_size + pad_y * 2.0;
        let pill_x = inner.x + 14.0;
        let pill_y = inner.y + 14.0;

        out.push(json!({
            "id": format!("{panel_id}-label-bg"),
            "kind": "rect",
            "x": pill_x,
            "y": pill_y,
            "width": pill_w,
            "height": pill_h,
            "radius": (pill_h * 0.35).min(12.0),
            "color": [0.05, 0.06, 0.09, 0.82],
        }));
        out.push(json!({
            "id": format!("{panel_id}-label"),
            "kind": "text",
            "text": label,
            "x": pill_x + pad_x,
            "y": pill_y + pad_y,
            "size": label_size,
            "color": [0.97, 0.98, 0.99, 1.0],
        }));
    }

    Ok(())
}

/// Expand `kind: "split_screen"` into a bounded reusable component arranging 2..=9 panels
/// horizontally, vertically, or in a grid with consistent gaps, borders, and optional labels.
pub(crate) fn build_split_screen(
    object: &Map<String, Value>,
    _duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 1600.0, MAX_DIMENSION)?;
    let height = positive_f64(object, "height", 900.0, MAX_DIMENSION)?;
    let gap = nonneg_f64(object, "gap", 16.0, width.min(height) * 0.25)?;
    let radius = nonneg_f64(object, "radius", 14.0, 200.0)?;
    let border_width = nonneg_f64(object, "border_width", 3.0, 32.0)?;
    let border_color = object
        .get("border_color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));
    let default_label_size = positive_f64(object, "label_size", 22.0, 120.0)?;

    let direction = object
        .get("direction")
        .and_then(Value::as_str)
        .unwrap_or("horizontal");
    if !matches!(direction, "horizontal" | "vertical" | "grid") {
        return Err(format!(
            "split_screen `direction` must be `horizontal`, `vertical`, or `grid` (got `{direction}`)"
        ));
    }

    let panels = object
        .get("panels")
        .and_then(Value::as_array)
        .ok_or("split_screen requires a `panels` array of 2..=9 panel objects")?;
    if panels.len() < 2 || panels.len() > MAX_PANELS {
        return Err(format!(
            "split_screen `panels` must contain 2..={MAX_PANELS} entries (got {})",
            panels.len()
        ));
    }

    let mut panel_maps = Vec::with_capacity(panels.len());
    let mut weights = Vec::with_capacity(panels.len());
    for (idx, p) in panels.iter().enumerate() {
        let map = p
            .as_object()
            .ok_or_else(|| format!("split_screen panel[{idx}] must be a JSON object"))?;
        let w = map.get("ratio").and_then(Value::as_f64).unwrap_or(1.0);
        if !w.is_finite() || w <= 0.0 || w > 100.0 {
            return Err(format!(
                "split_screen panel[{idx}] `ratio` must be in (0, 100]"
            ));
        }
        panel_maps.push(map);
        weights.push(w);
    }

    let n = panel_maps.len();
    let mut rects = Vec::with_capacity(n);
    match direction {
        "horizontal" => {
            let total_gap = gap * (n - 1) as f64;
            let avail_w = (width - total_gap).max(n as f64);
            let weight_sum: f64 = weights.iter().sum();
            let mut cursor_x = 0.0;
            for &w in &weights {
                let cell_w = avail_w * (w / weight_sum);
                rects.push(Rect {
                    x: cursor_x,
                    y: 0.0,
                    w: cell_w,
                    h: height,
                });
                cursor_x += cell_w + gap;
            }
        }
        "vertical" => {
            let total_gap = gap * (n - 1) as f64;
            let avail_h = (height - total_gap).max(n as f64);
            let weight_sum: f64 = weights.iter().sum();
            let mut cursor_y = 0.0;
            for &w in &weights {
                let cell_h = avail_h * (w / weight_sum);
                rects.push(Rect {
                    x: 0.0,
                    y: cursor_y,
                    w: width,
                    h: cell_h,
                });
                cursor_y += cell_h + gap;
            }
        }
        "grid" => {
            let cols = (n as f64).sqrt().ceil() as usize;
            let rows = n.div_ceil(cols);
            let cell_w = ((width - gap * (cols - 1) as f64) / cols as f64).max(1.0);
            let cell_h = ((height - gap * (rows - 1) as f64) / rows as f64).max(1.0);
            for i in 0..n {
                let col = i % cols;
                let row = i / cols;
                rects.push(Rect {
                    x: col as f64 * (cell_w + gap),
                    y: row as f64 * (cell_h + gap),
                    w: cell_w,
                    h: cell_h,
                });
            }
        }
        _ => unreachable!(),
    }

    let panel_style = PanelStyle {
        radius,
        border_width,
        border_color: &border_color,
        default_label_size,
    };
    let mut elements = Vec::new();
    for (idx, (panel, rect)) in panel_maps.into_iter().zip(rects).enumerate() {
        emit_panel(
            &format!("split-panel-{idx}"),
            panel,
            rect,
            panel_style,
            &mut elements,
        )?;
    }

    Ok((width.round() as u32, height.round() as u32, elements))
}

/// Expand `kind: "pip"` (Picture-in-Picture) into a full-frame `main` panel plus a framed
/// corner `inset` panel with optional drop shadow and labels.
pub(crate) fn build_pip(
    object: &Map<String, Value>,
    _duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 1920.0, MAX_DIMENSION)?;
    let height = positive_f64(object, "height", 1080.0, MAX_DIMENSION)?;
    let inset_scale = positive_f64(object, "inset_scale", 0.30, 0.65)?;
    if inset_scale < 0.1 {
        return Err("pip `inset_scale` must be in [0.1, 0.65]".into());
    }
    let margin = nonneg_f64(object, "margin", 28.0, width.min(height) * 0.3)?;
    let radius = nonneg_f64(object, "radius", 16.0, 200.0)?;
    let border_width = nonneg_f64(object, "border_width", 4.0, 32.0)?;
    let border_color = object
        .get("border_color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));
    let default_label_size = positive_f64(object, "label_size", 22.0, 120.0)?;
    let shadow = object
        .get("shadow")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let corner = object
        .get("corner")
        .and_then(Value::as_str)
        .unwrap_or("bottom_right");
    if !matches!(
        corner,
        "bottom_right" | "bottom_left" | "top_right" | "top_left"
    ) {
        return Err(format!(
            "pip `corner` must be `bottom_right`, `bottom_left`, `top_right`, or `top_left` (got `{corner}`)"
        ));
    }

    let main_panel = object
        .get("main")
        .and_then(Value::as_object)
        .ok_or("pip requires a `main` panel object")?;
    let inset_panel = object
        .get("inset")
        .and_then(Value::as_object)
        .ok_or("pip requires an `inset` panel object")?;

    let main_rect = Rect {
        x: 0.0,
        y: 0.0,
        w: width,
        h: height,
    };
    let inset_w = (width * inset_scale).max(40.0);
    let inset_h = (height * inset_scale).max(40.0);
    let (inset_x, inset_y) = match corner {
        "top_left" => (margin, margin),
        "top_right" => ((width - margin - inset_w).max(0.0), margin),
        "bottom_left" => (margin, (height - margin - inset_h).max(0.0)),
        "bottom_right" => (
            (width - margin - inset_w).max(0.0),
            (height - margin - inset_h).max(0.0),
        ),
        _ => unreachable!(),
    };
    let inset_rect = Rect {
        x: inset_x,
        y: inset_y,
        w: inset_w,
        h: inset_h,
    };

    let mut elements = Vec::new();
    emit_panel(
        "pip-main",
        main_panel,
        main_rect,
        PanelStyle {
            radius: 0.0,
            border_width: 0.0,
            border_color: &border_color,
            default_label_size,
        },
        &mut elements,
    )?;

    if shadow {
        elements.push(json!({
            "id": "pip-inset-shadow",
            "kind": "rect",
            "x": inset_rect.x + 6.0,
            "y": inset_rect.y + 10.0,
            "width": inset_rect.w,
            "height": inset_rect.h,
            "radius": radius,
            "color": [0.0, 0.0, 0.0, 0.42],
        }));
    }

    emit_panel(
        "pip-inset",
        inset_panel,
        inset_rect,
        PanelStyle {
            radius,
            border_width,
            border_color: &border_color,
            default_label_size: (default_label_size * 0.85).max(14.0),
        },
        &mut elements,
    )?;

    Ok((width.round() as u32, height.round() as u32, elements))
}

/// Expand `kind: "before_after"` into a comparison wipe component with animated divider and labels.
pub(crate) fn build_before_after(
    object: &Map<String, Value>,
    duration: u64,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 1280.0, MAX_DIMENSION)?;
    let height = positive_f64(object, "height", 720.0, MAX_DIMENSION)?;
    let before = object
        .get("before")
        .and_then(Value::as_object)
        .ok_or("before_after requires a `before` panel object")?;
    let after = object
        .get("after")
        .and_then(Value::as_object)
        .ok_or("before_after requires an `after` panel object")?;

    let from_x = object.get("from_x").and_then(Value::as_f64).unwrap_or(0.15);
    let to_x = object.get("to_x").and_then(Value::as_f64).unwrap_or(0.85);
    if !from_x.is_finite()
        || !to_x.is_finite()
        || !(0.0..=1.0).contains(&from_x)
        || !(0.0..=1.0).contains(&to_x)
    {
        return Err("before_after `from_x` and `to_x` must be in [0, 1]".into());
    }
    let divider_width = nonneg_f64(object, "divider_width", 4.0, 64.0)?;
    let divider_color = object
        .get("divider_color")
        .cloned()
        .unwrap_or_else(|| json!([1.0, 1.0, 1.0, 0.95]));
    let radius = nonneg_f64(object, "radius", 0.0, 128.0)?;
    let border_width = nonneg_f64(object, "border_width", 0.0, 32.0)?;
    let border_color = object
        .get("border_color")
        .cloned()
        .unwrap_or_else(|| json!([1.0, 1.0, 1.0, 0.16]));

    let end_f = duration.saturating_sub(1).max(1);
    let wipe_start = object
        .get("wipe_start_frame")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(end_f.saturating_sub(1));
    let wipe_end = object
        .get("wipe_end_frame")
        .and_then(Value::as_u64)
        .unwrap_or(end_f)
        .min(end_f)
        .max(wipe_start + 1);

    let full = Rect {
        x: 0.0,
        y: 0.0,
        w: width,
        h: height,
    };
    let style = PanelStyle {
        radius,
        border_width,
        border_color: &border_color,
        default_label_size: 22.0,
    };

    let mut elements = Vec::new();
    emit_panel("before", before, full, style, &mut elements)?;

    let split_from = width * from_x;
    let split_to = width * to_x;
    let after_start_idx = elements.len();
    emit_panel("after", after, full, style, &mut elements)?;
    for el in &mut elements[after_start_idx..] {
        if let Some(map) = el.as_object_mut() {
            map.insert("x".into(), json!(split_from));
            let anim = map.entry("animate".to_owned()).or_insert_with(|| json!([]));
            if let Some(arr) = anim.as_array_mut() {
                arr.push(json!({
                    "property": "x",
                    "from": split_from,
                    "to": split_to,
                    "start_frame": wipe_start,
                    "end_frame": wipe_end,
                    "easing": "ease_in_out"
                }));
            }
        }
    }

    if divider_width > 0.0 {
        let half = divider_width * 0.5;
        elements.push(json!({
            "id": "ba-divider",
            "kind": "rect",
            "x": split_from - half,
            "y": 0.0,
            "width": divider_width,
            "height": height,
            "color": divider_color,
            "animate": [
                {
                    "property": "x",
                    "from": split_from - half,
                    "to": split_to - half,
                    "start_frame": wipe_start,
                    "end_frame": wipe_end,
                    "easing": "ease_in_out"
                }
            ]
        }));
    }

    if let Some(label) = object.get("from_label").and_then(Value::as_str)
        && !label.is_empty()
    {
        elements.push(json!({
            "id": "ba-from-label",
            "kind": "text",
            "text": label,
            "x": 24.0,
            "y": 24.0,
            "size": 24.0,
            "color": [1.0, 1.0, 1.0, 0.92]
        }));
    }
    if let Some(label) = object.get("to_label").and_then(Value::as_str)
        && !label.is_empty()
    {
        elements.push(json!({
            "id": "ba-to-label",
            "kind": "text",
            "text": label,
            "x": (width - 180.0).max(24.0),
            "y": 24.0,
            "size": 24.0,
            "color": [1.0, 1.0, 1.0, 0.92]
        }));
    }

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("rve-motion-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn split_screen_and_pip_compile_into_valid_native_scene() {
        let dir = TestDir::new("layout-blocks");
        let seed_path = crate::init_template_with_style(dir.path(), "title", "blueprint")
            .expect("init template");
        let seed_doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&seed_path).expect("read seed"))
                .expect("parse seed");
        let font = seed_doc["font"].clone();

        let motion = json!({
            "format_version": 1,
            "name": "layout-blocks-test",
            "width": 1280,
            "height": 720,
            "fps": { "numerator": 30, "denominator": 1 },
            "background": "#0b1020",
            "theme": {
                "text": "#f8fafc",
                "accent": "#38bdf8",
                "muted": "#94a3b8"
            },
            "font": font,
            "scenes": [
                {
                    "id": "split",
                    "duration_frames": 30,
                    "elements": [
                        {
                            "id": "compare",
                            "kind": "split_screen",
                            "x": 40,
                            "y": 40,
                            "width": 1200,
                            "height": 640,
                            "direction": "horizontal",
                            "gap": 20,
                            "radius": 12,
                            "panels": [
                                { "id": "before", "kind": "rect", "color": "#1e293b", "label": "Before", "ratio": 1.0 },
                                { "id": "after", "kind": "rect", "color": "#0f766e", "label": "After", "ratio": 2.0 }
                            ]
                        }
                    ]
                },
                {
                    "id": "pip-scene",
                    "duration_frames": 30,
                    "elements": [
                        {
                            "id": "presenter",
                            "kind": "pip",
                            "x": 0,
                            "y": 0,
                            "width": 1280,
                            "height": 720,
                            "corner": "bottom_right",
                            "inset_scale": 0.28,
                            "margin": 24,
                            "main": { "id": "slides", "kind": "rect", "color": "#111827", "label": "Demo" },
                            "inset": { "id": "cam", "kind": "rect", "color": "#1d4ed8", "label": "Speaker" }
                        }
                    ]
                }
            ]
        });

        let motion_path = dir.path().join("motion.json");
        let scene_path = dir.path().join("out.scene.json");
        std::fs::write(
            &motion_path,
            serde_json::to_vec_pretty(&motion).expect("serialize motion"),
        )
        .expect("write motion");

        let result = crate::compile_file(&motion_path, &scene_path).expect("compile motion");
        assert!(scene_path.exists());
        assert_eq!(result["summary"]["duration_frames"], json!(60));

        let scene_bytes = std::fs::read(&scene_path).expect("read scene");
        let parsed = rve_scene::parse_scene_bytes(&scene_bytes).expect("valid native scene");
        assert_eq!(parsed.compositions.len(), 2);
    }

    #[test]
    fn before_after_builds_animated_divider_and_labels() {
        let spec = json!({
            "width": 1080,
            "height": 1920,
            "from_x": 0.2,
            "to_x": 0.8,
            "from_label": "RAW",
            "to_label": "FINAL",
            "before": { "id": "b", "kind": "rect", "color": "#111827" },
            "after": { "id": "a", "kind": "rect", "color": "#1d4ed8" }
        });
        let (w, h, els) = super::build_before_after(spec.as_object().unwrap(), 60).unwrap();
        assert_eq!((w, h), (1080, 1920));
        assert!(els.iter().any(|e| e["id"] == "ba-divider"));
        assert!(els.iter().any(|e| e["id"] == "ba-from-label"));
        assert!(els.iter().any(|e| e["id"] == "ba-to-label"));
    }
}
