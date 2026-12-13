//! Pure-Rust brand-kit loader and visual block expanders (`plot`, `bar_chart`) for `rve motion`.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::Path;

const MAX_BRAND_BYTES: u64 = 64 * 1024;
const MAX_PLOT_SAMPLES: usize = 512;
const MAX_EXPR_BYTES: usize = 256;
const MAX_EXPR_DEPTH: usize = 32;
const MAX_BARS: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrandFile {
    background: Option<Value>,
    theme: Option<Map<String, Value>>,
    font: Option<Value>,
    fonts: Option<Map<String, Value>>,
}

/// Merge defaults from a safe project-relative `brand_file` into the motion document.
/// Explicit fields authored directly in the composition override brand defaults.
pub(crate) fn apply_brand_file(mut document: Value, root: &Path) -> Result<Value, String> {
    let object = document
        .as_object_mut()
        .ok_or("motion composition must be a JSON object")?;
    let Some(raw_path) = object.remove("brand_file") else {
        return Ok(document);
    };
    let path = raw_path
        .as_str()
        .ok_or("brand_file must be a project-relative path string")?;
    if !rve_scene::safe_relative_path(path) {
        return Err(format!(
            "brand_file `{path}` must be a safe project-relative path"
        ));
    }
    let bytes = rve_graphics::read_project_asset(root, Path::new(path), MAX_BRAND_BYTES)
        .map_err(|e| format!("cannot read brand_file `{path}`: {e}"))?;
    let brand: BrandFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("invalid brand_file `{path}`: {e}"))?;

    if !object.contains_key("background")
        && let Some(bg) = brand.background
    {
        object.insert("background".into(), bg);
    }
    if !object.contains_key("font")
        && let Some(font) = brand.font
    {
        object.insert("font".into(), font);
    }
    if let Some(brand_fonts) = brand.fonts {
        let entry = object
            .entry("fonts")
            .or_insert_with(|| Value::Object(Map::new()));
        let target = entry
            .as_object_mut()
            .ok_or("composition `fonts` must be a JSON object")?;
        for (key, value) in brand_fonts {
            target.entry(key).or_insert(value);
        }
    }
    if let Some(brand_theme) = brand.theme {
        let entry = object
            .entry("theme")
            .or_insert_with(|| Value::Object(Map::new()));
        let target = entry
            .as_object_mut()
            .ok_or("composition theme must be a JSON object")?;
        for (key, value) in brand_theme {
            if let Some(Value::Object(brand_map)) = Some(&value)
                && matches!(key.as_str(), "colors" | "durations" | "easings")
            {
                let sub = target
                    .entry(key)
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .ok_or("theme token map must be a JSON object")?;
                for (tk, tv) in brand_map {
                    sub.entry(tk.clone()).or_insert_with(|| tv.clone());
                }
            } else {
                target.entry(key).or_insert(value);
            }
        }
    }
    Ok(document)
}

/// Resolve Motion-Canvas-style named scene `events` (`"@reveal"`, `"@reveal+12"`,
/// `"@cta-0.2s"`) and Remotion-style `duration_frames: "auto"` before authoring and
/// visual-block expansion.
pub(crate) fn resolve_named_events_and_auto_duration(
    document: &mut Value,
    root: &Path,
) -> Result<(), String> {
    let fps = document
        .get("fps")
        .and_then(|v| {
            if let Some(n) = v.as_f64() {
                Some(n)
            } else {
                let num = v.get("numerator").and_then(Value::as_f64)?;
                let den = v.get("denominator").and_then(Value::as_f64).unwrap_or(1.0);
                (den > 0.0).then_some(num / den)
            }
        })
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(30.0);

    for key in ["scenes", "components"] {
        let Some(owners) = document.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for owner in owners {
            let Some(obj) = owner.as_object_mut() else {
                continue;
            };
            let mut events: std::collections::BTreeMap<String, u64> =
                std::collections::BTreeMap::new();
            if let Some(ev_val) = obj.remove("events") {
                let ev_map = ev_val.as_object().ok_or(
                    "scene `events` must be a JSON object mapping names to frames or \"<sec>s\"",
                )?;
                for (name, raw) in ev_map {
                    if name.trim().is_empty() {
                        return Err("scene `events` keys must be non-empty".into());
                    }
                    let frame = parse_event_frame_value(raw, fps)?;
                    events.insert(name.clone(), frame);
                }
            }
            if !events.is_empty() {
                if let Some(elems) = obj.get_mut("elements") {
                    resolve_event_refs_in_value(elems, &events, fps)?;
                }
                if let Some(caps) = obj.get_mut("captions") {
                    resolve_event_refs_in_value(caps, &events, fps)?;
                }
            }

            let auto_tail = obj
                .remove("auto_duration_tail_frames")
                .and_then(|v| v.as_u64())
                .unwrap_or(15)
                .min(300);
            let is_auto = obj
                .get("duration_frames")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("auto"));
            if is_auto {
                let max_ev = events.values().copied().max().unwrap_or(0);
                let computed = compute_auto_duration(obj, root, fps, max_ev, auto_tail)?;
                obj.insert("duration_frames".into(), json!(computed));
            }
        }
    }
    Ok(())
}

fn parse_event_frame_value(val: &Value, fps: f64) -> Result<u64, String> {
    if let Some(n) = val.as_u64() {
        return Ok(n);
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if let Some(secs_str) = trimmed.strip_suffix('s') {
            let secs: f64 = secs_str
                .trim()
                .parse()
                .map_err(|_| format!("invalid seconds value `{s}` in scene events"))?;
            if !secs.is_finite() || secs < 0.0 {
                return Err(format!("event time `{s}` must be non-negative and finite"));
            }
            return Ok((secs * fps).round() as u64);
        }
        return trimmed
            .parse::<u64>()
            .map_err(|_| format!("invalid frame value `{s}` in scene events"));
    }
    Err("scene `events` values must be non-negative integers or \"<seconds>s\" strings".into())
}

fn parse_event_offset(raw: &str, fps: f64) -> Result<i64, String> {
    let trimmed = raw.trim();
    if let Some(secs_str) = trimmed.strip_suffix('s') {
        let secs: f64 = secs_str
            .trim()
            .parse()
            .map_err(|_| format!("invalid event offset `{raw}`"))?;
        if !secs.is_finite() {
            return Err(format!("event offset `{raw}` must be finite"));
        }
        return Ok((secs * fps).round() as i64);
    }
    trimmed
        .parse::<i64>()
        .map_err(|_| format!("invalid integer event offset `{raw}`"))
}

fn resolve_event_string(
    raw: &str,
    events: &std::collections::BTreeMap<String, u64>,
    fps: f64,
) -> Result<Option<u64>, String> {
    let Some(expr) = raw.trim().strip_prefix('@') else {
        return Ok(None);
    };
    let (name, delta) = if let Some((n, off)) = expr.split_once('+') {
        (n.trim(), parse_event_offset(off, fps)?)
    } else if let Some((n, off)) = expr.split_once('-') {
        (n.trim(), -parse_event_offset(off, fps)?)
    } else {
        (expr.trim(), 0_i64)
    };
    let Some(&base) = events.get(name) else {
        let declared: Vec<&str> = events.keys().map(String::as_str).collect();
        return Err(format!(
            "unknown scene event `@{name}` (declared: {})",
            declared.join(", ")
        ));
    };
    let resolved = (base as i128) + i128::from(delta);
    if resolved < 0 {
        return Err(format!(
            "event expression `{raw}` resolves to negative frame {resolved}"
        ));
    }
    Ok(Some(resolved as u64))
}

fn is_frame_key(key: &str) -> bool {
    matches!(
        key,
        "frame"
            | "start_frame"
            | "end_frame"
            | "delay_frames"
            | "playback_start_frame"
            | "source_start_frame"
    )
}

fn resolve_event_refs_in_value(
    value: &mut Value,
    events: &std::collections::BTreeMap<String, u64>,
    fps: f64,
) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_frame_key(k)
                    && let Some(s) = v.as_str()
                    && let Some(resolved) = resolve_event_string(s, events, fps)?
                {
                    *v = json!(resolved);
                    continue;
                }
                resolve_event_refs_in_value(v, events, fps)?;
            }
        }
        Value::Array(arr) => {
            for item in arr {
                resolve_event_refs_in_value(item, events, fps)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn compute_auto_duration(
    scene_obj: &Map<String, Value>,
    root: &Path,
    fps: f64,
    max_event_frame: u64,
    tail_frames: u64,
) -> Result<u64, String> {
    let mut max_frame = max_event_frame;
    if let Some(elems) = scene_obj.get("elements").and_then(Value::as_array) {
        for elem in elems {
            let Some(obj) = elem.as_object() else {
                continue;
            };
            let start = obj.get("start_frame").and_then(Value::as_u64).unwrap_or(0);
            max_frame = max_frame.max(start);
            if let Some(end) = obj.get("end_frame").and_then(Value::as_u64) {
                max_frame = max_frame.max(end);
            }
            if let Some(enter) = obj.get("enter").and_then(Value::as_object) {
                let d = enter
                    .get("delay_frames")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let dur = enter
                    .get("duration_frames")
                    .and_then(Value::as_u64)
                    .unwrap_or(16);
                max_frame = max_frame.max(start.saturating_add(d).saturating_add(dur));
            }
            if let Some(anims) = obj.get("animate").and_then(Value::as_array) {
                for a in anims {
                    if let Some(e) = a.get("end_frame").and_then(Value::as_u64) {
                        max_frame = max_frame.max(e);
                    }
                }
            }
            if let Some(kfs) = obj.get("keyframes").and_then(Value::as_array) {
                for kf in kfs {
                    if let Some(pts) = kf.get("points").and_then(Value::as_array) {
                        for pt in pts {
                            if let Some(f) = pt.get("frame").and_then(Value::as_u64) {
                                max_frame = max_frame.max(f);
                            }
                        }
                    }
                }
            }
            if let Some(steps) = obj.get("focus_steps").and_then(Value::as_array) {
                for st in steps {
                    if let Some(f) = st.get("frame").and_then(Value::as_u64) {
                        max_frame = max_frame.max(f);
                    }
                }
            }
            // If a captions element references an `align-words` JSON, read its last word end time.
            if obj.get("kind").and_then(Value::as_str) == Some("captions")
                && let Some(src) = obj.get("source").and_then(Value::as_str)
                && let Ok(bytes) = std::fs::read(root.join(src))
                && let Ok(parsed) = serde_json::from_slice::<Value>(&bytes)
                && let Some(words) = parsed.get("words").and_then(Value::as_array)
            {
                for w in words {
                    if let Some(end_s) = w.get("end_seconds").and_then(Value::as_f64)
                        && end_s.is_finite()
                        && end_s > 0.0
                    {
                        max_frame = max_frame.max((end_s * fps).ceil() as u64);
                    }
                }
            }
            // If a waveform references a local WAV file, read its exact duration via `rve_audio`.
            if obj.get("kind").and_then(Value::as_str) == Some("waveform")
                && let Some(src) = obj.get("source").and_then(Value::as_str)
                && let Ok(bytes) = std::fs::read(root.join(src))
                && let Ok(mut wav) = rve_audio::WavSource::new(
                    std::io::Cursor::new(bytes.as_slice()),
                    &rve_audio::AudioLimits::default(),
                )
            {
                use rve_audio::AudioSource;
                let fmt = wav.format();
                let ch = usize::from(fmt.channels).max(1);
                let sr = f64::from(fmt.sample_rate.max(1));
                let max_samples = u64::from(fmt.sample_rate.max(1)).saturating_mul(300);
                let mut total_samples = 0_u64;
                while total_samples < max_samples {
                    match wav.read_block(4096) {
                        Ok(Some(block)) => {
                            total_samples =
                                total_samples.saturating_add((block.samples.len() / ch) as u64);
                        }
                        _ => break,
                    }
                }
                let dur_frames = ((total_samples as f64 / sr) * fps).ceil() as u64;
                max_frame = max_frame.max(dur_frames);
            }
        }
    }
    if let Some(caps) = scene_obj.get("captions").and_then(Value::as_array) {
        for c in caps {
            if let Some(e) = c.get("end_frame").and_then(Value::as_u64) {
                max_frame = max_frame.max(e);
            }
        }
    }
    let total = max_frame.saturating_add(tail_frames).clamp(30, 9000);
    Ok(total)
}

/// Expand visual blocks (`plot`, `bar_chart`, `diagram`, `terminal`, `code_diff`, `callout`,
/// `donut_chart`, `table`, `waveform`, `particles`) into bounded reusable native components.
pub(crate) fn expand(document: &mut Value, root: &Path) -> Result<(), String> {
    let fps = document
        .get("fps")
        .and_then(|v| {
            if let Some(n) = v.as_f64() {
                Some(n)
            } else {
                let num = v.get("numerator").and_then(Value::as_f64)?;
                let den = v.get("denominator").and_then(Value::as_f64).unwrap_or(1.0);
                (den > 0.0).then_some(num / den)
            }
        })
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(30.0);
    let mut ids = BTreeSet::new();
    if let Some(components) = document.get("components").and_then(Value::as_array) {
        for comp in components {
            if let Some(id) = comp.get("id").and_then(Value::as_str) {
                ids.insert(id.to_owned());
            }
        }
    }
    let doc_w = document
        .get("width")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1920.0);
    let doc_h = document
        .get("height")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1080.0);
    let mut generated = Vec::new();
    let mut next_id = 0_usize;
    let mut total_layers = 0_usize;

    for key in ["scenes", "components"] {
        if let Some(owners) = document.get_mut(key).and_then(Value::as_array_mut) {
            for owner in owners {
                let owner_w = owner
                    .get("width")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(doc_w);
                let owner_h = owner
                    .get("height")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(doc_h);
                expand_owner(
                    owner,
                    owner_w,
                    owner_h,
                    fps,
                    root,
                    &mut generated,
                    &mut ids,
                    &mut next_id,
                    &mut total_layers,
                )?;
            }
        }
    }
    if !generated.is_empty() {
        let has_mono_font = document
            .get("fonts")
            .and_then(Value::as_object)
            .is_some_and(|fonts| fonts.contains_key("mono"));
        if has_mono_font {
            for comp in &mut generated {
                if let Some(elems) = comp.get_mut("elements").and_then(Value::as_array_mut) {
                    let is_code_like = elems.iter().any(|e| {
                        e.get("id")
                            .and_then(Value::as_str)
                            .is_some_and(|id| id.starts_with("term-") || id.starts_with("diff-"))
                    });
                    if is_code_like {
                        for elem in elems {
                            if elem.get("kind").and_then(Value::as_str) == Some("text")
                                && let Some(obj) = elem.as_object_mut()
                            {
                                obj.entry("font".to_owned())
                                    .or_insert_with(|| json!("mono"));
                            }
                        }
                    }
                }
            }
        }
        let object = document
            .as_object_mut()
            .ok_or("motion composition must be a JSON object")?;
        let components = object
            .entry("components")
            .or_insert_with(|| Value::Array(Vec::new()));
        components
            .as_array_mut()
            .ok_or("components must be an array")?
            .extend(generated);
    }
    Ok(())
}

/// Apply CLI-only scene helpers:
/// - `transition_mode: "preserve_duration"` converts an incoming scene transition into a
///   non-shortening top veil/flash so `audio_timeline` frame synchronization never drifts.
/// - `camera_drift: { zoom_from?, zoom_to?, pan_x?, pan_y? }` synthesizes smooth per-scene
///   root camera keyframes when no explicit root `camera` is authored.
pub(crate) fn apply_scene_helpers(document: &mut Value) -> Result<(), String> {
    let width = document
        .get("width")
        .and_then(Value::as_f64)
        .unwrap_or(1920.0);
    let height = document
        .get("height")
        .and_then(Value::as_f64)
        .unwrap_or(1080.0);
    let bg_color = document
        .get("background")
        .cloned()
        .unwrap_or_else(|| json!([0.0, 0.0, 0.0, 1.0]));
    let has_manual_camera = document.get("camera").is_some();

    struct DriftSpec {
        start: u64,
        end: u64,
        /// [z0, z1, start_x, start_y, end_x, end_y]
        drift: Option<[f64; 6]>,
    }
    let mut drift_specs: Vec<DriftSpec> = Vec::new();
    let mut cursor = 0_u64;
    let default_cx = width * 0.5;
    let default_cy = height * 0.5;

    if let Some(scenes) = document.get_mut("scenes").and_then(Value::as_array_mut) {
        for (idx, scene) in scenes.iter_mut().enumerate() {
            let obj = scene
                .as_object_mut()
                .ok_or("scene entry must be a JSON object")?;
            let duration = obj
                .get("duration_frames")
                .and_then(Value::as_u64)
                .ok_or("scene needs duration_frames")?;

            // 1. Duration-preserving transitions (`transition_mode: "preserve_duration"`).
            if let Some(mode_val) = obj.remove("transition_mode") {
                let mode = mode_val
                    .as_str()
                    .ok_or("scene `transition_mode` must be a string")?;
                match mode {
                    "overlap" => {}
                    "preserve_duration" => {
                        let trans_obj = obj.remove("transition");
                        let trans_frames_field = obj
                            .remove("transition_frames")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let frames = trans_obj
                            .as_ref()
                            .and_then(|t| t.get("frames").and_then(Value::as_u64))
                            .unwrap_or(trans_frames_field);
                        let veil_color = trans_obj
                            .as_ref()
                            .and_then(|t| t.get("accent").cloned())
                            .unwrap_or_else(|| bg_color.clone());
                        if idx > 0 && frames > 0 && duration > 1 {
                            let end_f = frames.min(duration.saturating_sub(1)).max(1);
                            if let Some(elems) =
                                obj.get_mut("elements").and_then(Value::as_array_mut)
                            {
                                elems.push(json!({
                                    "id": format!("preserve-transition-veil-{idx}"),
                                    "kind": "rect",
                                    "x": 0.0,
                                    "y": 0.0,
                                    "width": width,
                                    "height": height,
                                    "radius": 0.0,
                                    "color": veil_color,
                                    "start_frame": 0,
                                    "end_frame": end_f + 1,
                                    "animate": [{
                                        "property": "opacity",
                                        "from": 0.88,
                                        "to": 0.0,
                                        "start_frame": 0,
                                        "end_frame": end_f,
                                        "easing": "cubic_out"
                                    }]
                                }));
                            }
                        }
                    }
                    other => {
                        return Err(format!(
                            "unknown scene transition_mode `{other}`; expected `overlap` or `preserve_duration`"
                        ));
                    }
                }
            }

            // Compute global scene window accounting for any remaining overlap transition.
            let overlap = if idx > 0 {
                obj.get("transition")
                    .and_then(|t| t.get("frames").and_then(Value::as_u64))
                    .or_else(|| obj.get("transition_frames").and_then(Value::as_u64))
                    .unwrap_or(0)
            } else {
                0
            };
            let start = cursor.saturating_sub(overlap);
            let end = start.saturating_add(duration);
            cursor = end;

            // 2. Per-scene camera framing & drift (`camera_drift`).
            // Supports optional `focus: [x, y]`, `pan_from_x`/`pan_from_y`, `pan_x`/`pan_y`,
            // `zoom_from`, and `zoom_to` for close-up / portrait shot framing + smooth motion.
            let drift = if let Some(raw_drift) = obj.remove("camera_drift") {
                if has_manual_camera {
                    return Err(
                        "scene `camera_drift` cannot be combined with a manual root `camera`"
                            .into(),
                    );
                }
                let dm = raw_drift
                    .as_object()
                    .ok_or("scene `camera_drift` must be a JSON object")?;
                let z0 = dm.get("zoom_from").and_then(Value::as_f64).unwrap_or(1.0);
                let z1 = dm.get("zoom_to").and_then(Value::as_f64).unwrap_or(1.04);
                let (base_x, base_y) = if let Some(focus_val) = dm.get("focus") {
                    let arr = focus_val
                        .as_array()
                        .filter(|a| a.len() == 2)
                        .ok_or("scene `camera_drift.focus` must be a 2-number array [x, y]")?;
                    let fx = arr[0]
                        .as_f64()
                        .ok_or("scene `camera_drift.focus[0]` must be numeric")?;
                    let fy = arr[1]
                        .as_f64()
                        .ok_or("scene `camera_drift.focus[1]` must be numeric")?;
                    (fx, fy)
                } else {
                    (default_cx, default_cy)
                };
                let pfx = dm.get("pan_from_x").and_then(Value::as_f64).unwrap_or(0.0);
                let pfy = dm.get("pan_from_y").and_then(Value::as_f64).unwrap_or(0.0);
                let px = dm.get("pan_x").and_then(Value::as_f64).unwrap_or(0.0);
                let py = dm.get("pan_y").and_then(Value::as_f64).unwrap_or(0.0);
                if !z0.is_finite()
                    || !z1.is_finite()
                    || z0 <= 0.1
                    || z1 <= 0.1
                    || z0 > 6.0
                    || z1 > 6.0
                    || !base_x.is_finite()
                    || !base_y.is_finite()
                    || !pfx.is_finite()
                    || !pfy.is_finite()
                    || !px.is_finite()
                    || !py.is_finite()
                {
                    return Err(
                        "scene `camera_drift` values must be finite with zoom in (0.1, 6.0]".into(),
                    );
                }
                Some([z0, z1, base_x + pfx, base_y + pfy, base_x + px, base_y + py])
            } else {
                None
            };
            drift_specs.push(DriftSpec { start, end, drift });
        }
    }

    if drift_specs.iter().any(|spec| spec.drift.is_some()) {
        let mut x_pts: Vec<Value> = Vec::new();
        let mut y_pts: Vec<Value> = Vec::new();
        let mut z_pts: Vec<Value> = Vec::new();
        let mut last_frame_pushed: Option<u64> = None;

        for DriftSpec { start, end, drift } in drift_specs {
            let [z0, z1, sx, sy, ex, ey] =
                drift.unwrap_or([1.0, 1.0, default_cx, default_cy, default_cx, default_cy]);
            let s_frame = match last_frame_pushed {
                Some(prev) if start <= prev => prev + 1,
                _ => start,
            };
            let e_frame = end.saturating_sub(1);
            if s_frame > e_frame {
                continue;
            }
            let start_ease = if x_pts.is_empty() { "linear" } else { "step" };
            x_pts.push(json!({"frame": s_frame, "value": sx, "easing": start_ease}));
            y_pts.push(json!({"frame": s_frame, "value": sy, "easing": start_ease}));
            z_pts.push(json!({"frame": s_frame, "value": z0, "easing": start_ease}));
            last_frame_pushed = Some(s_frame);

            if e_frame > s_frame {
                x_pts.push(json!({"frame": e_frame, "value": ex, "easing": "ease_in_out"}));
                y_pts.push(json!({"frame": e_frame, "value": ey, "easing": "ease_in_out"}));
                z_pts.push(json!({"frame": e_frame, "value": z1, "easing": "ease_in_out"}));
                last_frame_pushed = Some(e_frame);
            }
        }
        if let Some(root_obj) = document.as_object_mut() {
            root_obj.insert(
                "camera".into(),
                json!({
                    "x": default_cx,
                    "y": default_cy,
                    "zoom": 1.0,
                    "keyframes": [
                        {"property": "x", "points": x_pts},
                        {"property": "y", "points": y_pts},
                        {"property": "zoom", "points": z_pts}
                    ]
                }),
            );
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn expand_owner(
    owner: &mut Value,
    owner_w: f64,
    owner_h: f64,
    fps: f64,
    root: &Path,
    generated: &mut Vec<Value>,
    ids: &mut BTreeSet<String>,
    next_id: &mut usize,
    total_layers: &mut usize,
) -> Result<(), String> {
    let duration = owner
        .get("duration_frames")
        .and_then(Value::as_u64)
        .ok_or("visual block owner needs duration_frames")?;
    let elements = owner
        .get_mut("elements")
        .and_then(Value::as_array_mut)
        .ok_or("visual block owner needs elements")?;
    let limits = rve_scene::ResourceLimits::default();

    for item in elements {
        let object = item
            .as_object_mut()
            .ok_or("motion element must be an object")?;
        let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            kind,
            "plot"
                | "bar_chart"
                | "diagram"
                | "terminal"
                | "code_diff"
                | "callout"
                | "donut_chart"
                | "table"
                | "waveform"
                | "particles"
                | "split_screen"
                | "pip"
                | "before_after"
        ) {
            maybe_wrap_local_warp_element(
                object,
                duration,
                owner_w,
                owner_h,
                generated,
                ids,
                next_id,
                total_layers,
                &limits,
            )?;
            continue;
        }
        let kind = kind.to_owned();
        let elem_start = object
            .get("start_frame")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(duration.saturating_sub(1));
        let elem_end = object
            .get("end_frame")
            .and_then(Value::as_u64)
            .unwrap_or(duration)
            .min(duration);
        let block_duration = elem_end.saturating_sub(elem_start).max(1);
        let (width, height, body_elements) = match kind.as_str() {
            "plot" => build_plot(object, block_duration, root)?,
            "bar_chart" => build_bar_chart(object, block_duration, root)?,
            "diagram" => super::tech_blocks::build_diagram(object, block_duration, root)?,
            "terminal" => super::tech_blocks::build_terminal(object, block_duration)?,
            "code_diff" => super::tech_blocks::build_code_diff(object, block_duration)?,
            "callout" => super::tech_blocks::build_callout(object, block_duration)?,
            "donut_chart" => super::data_blocks::build_donut_chart(object, block_duration, root)?,
            "table" => super::data_blocks::build_table(object, block_duration, root)?,
            "waveform" => super::data_blocks::build_waveform(object, block_duration, fps, root)?,
            "particles" => super::data_blocks::build_particles(object, block_duration)?,
            "split_screen" => super::layout_blocks::build_split_screen(object, block_duration)?,
            "pip" => super::layout_blocks::build_pip(object, block_duration)?,
            "before_after" => super::layout_blocks::build_before_after(object, block_duration)?,
            _ => unreachable!(),
        };
        *total_layers = total_layers
            .checked_add(body_elements.len())
            .ok_or("visual block layer count overflow")?;
        if *total_layers > limits.max_layers || generated.len() >= limits.max_compositions {
            return Err("visual block expansion exceeds the scene resource budget".into());
        }
        let component_id = loop {
            let id = format!("vblock-{}", *next_id);
            *next_id = next_id.checked_add(1).ok_or("visual block ID overflow")?;
            if ids.insert(id.clone()) {
                break id;
            }
        };
        let component = json!({
            "id": component_id,
            "width": width,
            "height": height,
            "duration_frames": block_duration,
            "elements": body_elements,
        });
        super::bounded_json_bytes(&component, false, limits.max_scene_bytes as usize)?;
        generated.push(component);

        for field in [
            "width",
            "height",
            "x_range",
            "y_range",
            "function",
            "points",
            "samples",
            "axes",
            "grid",
            "stroke_width",
            "draw_frames",
            "bars",
            "max_value",
            "stagger_frames",
            "duration_frames",
            "easing",
            "prefix",
            "suffix",
            "label_size",
            "sublabel_size",
            "center_size",
            "focus_steps",
            "data_file",
            "nodes",
            "edges",
            "title",
            "prompt",
            "command",
            "type_frames",
            "lines",
            "line_stagger_frames",
            "size",
            "target",
            "box_pos",
            "text",
            "subtext",
            "slices",
            "inner_radius",
            "center_text",
            "legend",
            "headers",
            "rows",
            "highlight_rows",
            "source",
            "gap",
            "radius",
            "style",
            "seed",
            "preset",
            "count",
            "colors",
            "speed",
            "direction",
            "panels",
            "border_color",
            "border_width",
            "main",
            "inset",
            "corner",
            "inset_scale",
            "margin",
            "shadow",
        ] {
            object.remove(field);
        }
        object.insert("kind".into(), json!("component"));
        object.insert("component".into(), json!(component_id));
        object.insert("color".into(), json!([1.0, 1.0, 1.0, 1.0]));
    }
    Ok(())
}

fn is_local_warp_kernel(effect: &Value) -> Option<&str> {
    if effect.get("type").and_then(Value::as_str) != Some("kernel") {
        return None;
    }
    let name = effect.get("kernel").and_then(Value::as_str)?;
    matches!(name, "perspective-tilt-v1" | "page-curl-v1").then_some(name)
}

fn shift_motion_xy(object: &mut Map<String, Value>, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    if let Some(kfs) = object.get_mut("keyframes").and_then(Value::as_array_mut) {
        for kf in kfs {
            let prop = kf.get("property").and_then(Value::as_str).unwrap_or("");
            let delta = match prop {
                "x" => dx,
                "y" => dy,
                _ => continue,
            };
            if let Some(pts) = kf.get_mut("points").and_then(Value::as_array_mut) {
                for pt in pts {
                    if let Some(v) = pt.get("value").and_then(Value::as_f64)
                        && let Some(m) = pt.as_object_mut()
                    {
                        m.insert("value".into(), json!(v + delta));
                    }
                }
            }
        }
    }
    if let Some(anims) = object.get_mut("animate").and_then(Value::as_array_mut) {
        for anim in anims {
            let prop = anim.get("property").and_then(Value::as_str).unwrap_or("");
            let delta = match prop {
                "x" => dx,
                "y" => dy,
                _ => continue,
            };
            if let Some(m) = anim.as_object_mut() {
                for field in ["from", "to"] {
                    if let Some(v) = m.get(field).and_then(Value::as_f64) {
                        m.insert(field.into(), json!(v + delta));
                    }
                }
            }
        }
    }
}

/// Automatically isolate sub-canvas elements carrying `perspective-tilt-v1` or
/// `page-curl-v1` into a local-sized inline component so the warp kernel always
/// projects around the element's own bounding box (with generous padding for
/// 3D tilt) instead of the full scene canvas center.
#[allow(clippy::too_many_arguments)]
fn maybe_wrap_local_warp_element(
    object: &mut Map<String, Value>,
    duration: u64,
    owner_w: f64,
    owner_h: f64,
    generated: &mut Vec<Value>,
    ids: &mut BTreeSet<String>,
    next_id: &mut usize,
    total_layers: &mut usize,
    limits: &rve_scene::ResourceLimits,
) -> Result<(), String> {
    let Some(effects) = object.get("effects").and_then(Value::as_array) else {
        return Ok(());
    };
    let Some(last_warp_idx) = effects
        .iter()
        .rposition(|eff| is_local_warp_kernel(eff).is_some())
    else {
        return Ok(());
    };
    let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
    let (is_circle, elem_w, elem_h, circle_r) = match kind {
        "rect" | "image" | "svg" | "video_clip" => {
            let Some(w) = object
                .get("width")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
            else {
                return Ok(());
            };
            let Some(h) = object
                .get("height")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
            else {
                return Ok(());
            };
            (false, w, h, 0.0)
        }
        "circle" => {
            let Some(r) = object
                .get("radius")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
            else {
                return Ok(());
            };
            (true, r * 2.0, r * 2.0, r)
        }
        _ => return Ok(()),
    };
    // Full-screen elements already share the canvas center; no wrapping needed.
    if elem_w >= owner_w * 0.92 && elem_h >= owner_h * 0.92 {
        return Ok(());
    }
    let has_tilt = effects[..=last_warp_idx]
        .iter()
        .any(|eff| is_local_warp_kernel(eff) == Some("perspective-tilt-v1"));
    let pad = if has_tilt {
        (elem_w.max(elem_h) * 0.22).clamp(48.0, 220.0).round()
    } else {
        0.0
    };
    let comp_w = (elem_w + pad * 2.0).ceil();
    let comp_h = (elem_h + pad * 2.0).ceil();
    if comp_w > 4096.0 || comp_h > 4096.0 {
        return Ok(());
    }

    let inner_effects = effects[..=last_warp_idx].to_vec();
    let outer_effects = effects[last_warp_idx + 1..].to_vec();

    let mut child = object.clone();
    let orig_id = object
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("element")
        .to_owned();
    child.insert("id".into(), json!(format!("{orig_id}-warp-body")));
    if is_circle {
        child.insert("x".into(), json!(pad + circle_r));
        child.insert("y".into(), json!(pad + circle_r));
    } else {
        child.insert("x".into(), json!(pad));
        child.insert("y".into(), json!(pad));
    }
    child.insert("effects".into(), Value::Array(inner_effects));
    for outer_only in [
        "start_frame",
        "end_frame",
        "enter",
        "exit",
        "keyframes",
        "animate",
        "depth",
        "mask",
        "track_matte",
        "blend",
        "opacity",
        "scale",
        "scale_x",
        "scale_y",
        "rotation",
        "anchor",
        "repeat",
        "repeat_every_frames",
        "repeat_offset",
    ] {
        child.remove(outer_only);
    }

    *total_layers = total_layers
        .checked_add(1)
        .ok_or("local warp layer count overflow")?;
    if *total_layers > limits.max_layers || generated.len() >= limits.max_compositions {
        return Err("local warp isolation exceeds the scene resource budget".into());
    }
    let component_id = loop {
        let id = format!("vblock-{}", *next_id);
        *next_id = next_id.checked_add(1).ok_or("visual block ID overflow")?;
        if ids.insert(id.clone()) {
            break id;
        }
    };
    let component = json!({
        "id": component_id,
        "width": comp_w as u32,
        "height": comp_h as u32,
        "duration_frames": duration,
        "elements": [Value::Object(child)],
    });
    super::bounded_json_bytes(&component, false, limits.max_scene_bytes as usize)?;
    generated.push(component);

    let dx = if is_circle { -(circle_r + pad) } else { -pad };
    let dy = dx;
    let orig_x = object.get("x").and_then(Value::as_f64).unwrap_or(0.0);
    let orig_y = object.get("y").and_then(Value::as_f64).unwrap_or(0.0);
    object.insert("x".into(), json!(orig_x + dx));
    object.insert("y".into(), json!(orig_y + dy));
    shift_motion_xy(object, dx, dy);

    for shape_only in [
        "width", "height", "radius", "gradient", "source", "path", "fit", "stroke", "fill",
    ] {
        object.remove(shape_only);
    }
    object.insert("kind".into(), json!("component"));
    object.insert("component".into(), json!(component_id));
    object.insert("color".into(), json!([1.0, 1.0, 1.0, 1.0]));
    if outer_effects.is_empty() {
        object.remove("effects");
    } else {
        object.insert("effects".into(), Value::Array(outer_effects));
    }
    Ok(())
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

fn range_pair(map: &Map<String, Value>, key: &str, default: [f64; 2]) -> Result<[f64; 2], String> {
    let Some(raw) = map.get(key) else {
        return Ok(default);
    };
    let arr = raw
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| format!("{key} must be a [min, max] array"))?;
    let lo = arr[0]
        .as_f64()
        .ok_or_else(|| format!("{key}[0] must be a number"))?;
    let hi = arr[1]
        .as_f64()
        .ok_or_else(|| format!("{key}[1] must be a number"))?;
    if !lo.is_finite() || !hi.is_finite() || lo >= hi {
        return Err(format!("{key} must be finite with min < max"));
    }
    Ok([lo, hi])
}

fn build_plot(
    object: &Map<String, Value>,
    duration: u64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 480.0, 4096.0)?;
    let height = positive_f64(object, "height", 260.0, 4096.0)?;
    let x_range = range_pair(
        object,
        "x_range",
        [-std::f64::consts::PI, std::f64::consts::PI],
    )?;
    let y_range = range_pair(object, "y_range", [-1.5, 1.5])?;
    let axes = object.get("axes").and_then(Value::as_bool).unwrap_or(true);
    let grid = object.get("grid").and_then(Value::as_bool).unwrap_or(true);
    let stroke_width = positive_f64(object, "stroke_width", 4.0, 32.0)?;
    let curve_color = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let sampled: Vec<[f64; 2]> = if let Some(raw_points) = object.get("points") {
        let arr = raw_points
            .as_array()
            .ok_or("plot points must be an array of [x, y] pairs")?;
        if arr.len() < 2 || arr.len() > MAX_PLOT_SAMPLES {
            return Err(format!("plot points length must be 2..={MAX_PLOT_SAMPLES}"));
        }
        let mut out = Vec::with_capacity(arr.len());
        for pair in arr {
            let p = pair
                .as_array()
                .filter(|a| a.len() == 2)
                .ok_or("each plot point must be [x, y]")?;
            let x = p[0].as_f64().ok_or("plot point x must be numeric")?;
            let y = p[1].as_f64().ok_or("plot point y must be numeric")?;
            if !x.is_finite() || !y.is_finite() {
                return Err("plot points must be finite".into());
            }
            out.push([x, y]);
        }
        out
    } else if let Some(df) = object.get("data_file").and_then(Value::as_str) {
        let pts = super::data_blocks::load_xy_points(root, df)?;
        if pts.len() < 2 || pts.len() > MAX_PLOT_SAMPLES {
            return Err(format!(
                "plot data_file length must be 2..={MAX_PLOT_SAMPLES}"
            ));
        }
        pts
    } else if let Some(expr) = object.get("function").and_then(Value::as_str) {
        let samples = object.get("samples").and_then(Value::as_u64).unwrap_or(96) as usize;
        if !(2..=MAX_PLOT_SAMPLES).contains(&samples) {
            return Err(format!("plot samples must be 2..={MAX_PLOT_SAMPLES}"));
        }
        let ast = parse_math_expr(expr)?;
        let mut out = Vec::with_capacity(samples);
        for i in 0..samples {
            let t = i as f64 / (samples - 1) as f64;
            let x = x_range[0] + t * (x_range[1] - x_range[0]);
            let y = eval_math_expr(&ast, x);
            if y.is_finite() {
                out.push([x, y]);
            }
        }
        if out.len() < 2 {
            return Err("plot function produced fewer than two finite samples".into());
        }
        out
    } else {
        return Err("plot element requires either `function` or `points`".into());
    };

    let map_x = |x: f64| ((x - x_range[0]) / (x_range[1] - x_range[0])) * width;
    let map_y = |y: f64| (1.0 - (y - y_range[0]) / (y_range[1] - y_range[0])) * height;

    let mut elements = Vec::new();
    if grid {
        for i in 1..4 {
            let gx = width * (i as f64 / 4.0);
            let gy = height * (i as f64 / 4.0);
            elements.push(json!({
                "id": format!("grid-v-{i}"), "kind": "rect",
                "x": gx, "y": 0.0, "width": 1.0, "height": height, "radius": 0.0,
                "color": "muted", "opacity": 0.2
            }));
            elements.push(json!({
                "id": format!("grid-h-{i}"), "kind": "rect",
                "x": 0.0, "y": gy, "width": width, "height": 1.0, "radius": 0.0,
                "color": "muted", "opacity": 0.2
            }));
        }
    }
    if axes {
        let axis_y = if y_range[0] <= 0.0 && y_range[1] >= 0.0 {
            map_y(0.0)
        } else {
            height - 2.0
        };
        let axis_x = if x_range[0] <= 0.0 && x_range[1] >= 0.0 {
            map_x(0.0)
        } else {
            0.0
        };
        elements.push(json!({
            "id": "axis-x", "kind": "rect",
            "x": 0.0, "y": axis_y.clamp(0.0, height - 2.0),
            "width": width, "height": 2.0, "radius": 0.0,
            "color": "muted", "opacity": 0.65
        }));
        elements.push(json!({
            "id": "axis-y", "kind": "rect",
            "x": axis_x.clamp(0.0, width - 2.0), "y": 0.0,
            "width": 2.0, "height": height, "radius": 0.0,
            "color": "muted", "opacity": 0.65
        }));
    }

    let mut commands = Vec::with_capacity(sampled.len());
    for (idx, [x, y]) in sampled.iter().enumerate() {
        let px = map_x(*x);
        let py = map_y(*y).clamp(-height, height * 2.0);
        if idx == 0 {
            commands.push(json!({"type": "move", "to": [px, py]}));
        } else {
            commands.push(json!({"type": "line", "to": [px, py]}));
        }
    }
    let mut shape = json!({
        "source": {"type": "inline", "path": {"commands": commands}},
        "fill": false,
        "stroke": {"width": stroke_width, "line_cap": "round", "line_join": "round"}
    });
    if let Some(draw_frames) = object.get("draw_frames").and_then(Value::as_u64) {
        let end = draw_frames.max(1).min(duration.saturating_sub(1).max(1));
        shape["reveal"] = json!({
            "keyframes": [
                {"frame": 0, "range": {"start": 0.0, "end": 0.0}, "easing": {"type": "linear"}},
                {"frame": end, "range": {"start": 0.0, "end": 1.0}, "easing": {"type": "cubic_bezier", "x1": 0.22, "y1": 1.0, "x2": 0.36, "y2": 1.0}}
            ]
        });
    }
    elements.push(json!({
        "id": "plot-curve",
        "kind": "vector",
        "x": 0.0,
        "y": 0.0,
        "color": curve_color,
        "shape": shape
    }));

    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

fn build_bar_chart(
    object: &Map<String, Value>,
    duration: u64,
    root: &Path,
) -> Result<(u32, u32, Vec<Value>), String> {
    let width = positive_f64(object, "width", 520.0, 4096.0)?;
    let height = positive_f64(object, "height", 260.0, 4096.0)?;
    let loaded_from_file: Option<Vec<Value>> = if object.get("bars").is_none() {
        if let Some(df) = object.get("data_file").and_then(Value::as_str) {
            Some(
                super::data_blocks::load_label_value_pairs(root, df)?
                    .into_iter()
                    .map(|(label, value)| json!({"label": label, "value": value}))
                    .collect(),
            )
        } else {
            None
        }
    } else {
        None
    };
    let bars = if let Some(ref loaded) = loaded_from_file {
        loaded.as_slice()
    } else {
        object
            .get("bars")
            .and_then(Value::as_array)
            .ok_or("bar_chart requires a nonempty `bars` array or `data_file`")?
            .as_slice()
    };
    if bars.is_empty() || bars.len() > MAX_BARS {
        return Err(format!("bar_chart bars count must be 1..={MAX_BARS}"));
    }
    let stagger = object
        .get("stagger_frames")
        .and_then(Value::as_u64)
        .unwrap_or(6);
    let anim_dur = object
        .get("duration_frames")
        .and_then(Value::as_u64)
        .unwrap_or(18)
        .max(1);
    let easing = object
        .get("easing")
        .and_then(Value::as_str)
        .unwrap_or("cubic_out");
    let prefix = object.get("prefix").and_then(Value::as_str).unwrap_or("");
    let suffix = object.get("suffix").and_then(Value::as_str).unwrap_or("");
    let label_size = positive_f64(object, "label_size", 16.0, 96.0)?;
    let default_bar_color = object
        .get("color")
        .cloned()
        .unwrap_or_else(|| json!("accent"));

    let mut parsed = Vec::with_capacity(bars.len());
    let mut peak = 0.0_f64;
    for (idx, item) in bars.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("bar_chart bars[{idx}] must be an object"))?;
        let label = obj
            .get("label")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("bar_chart bars[{idx}] needs nonempty label"))?;
        let value = obj
            .get("value")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| format!("bar_chart bars[{idx}] needs nonnegative finite value"))?;
        let color = obj
            .get("color")
            .cloned()
            .unwrap_or_else(|| default_bar_color.clone());
        peak = peak.max(value);
        parsed.push((label.to_owned(), value, color));
    }
    let max_val = match object.get("max_value") {
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && *n > 0.0)
            .ok_or("bar_chart max_value must be positive and finite")?,
        None => peak.max(1.0),
    };

    let n = parsed.len() as f64;
    let row_h = height / n;
    let formatted_values: Vec<String> = parsed
        .iter()
        .map(|(_, value, _)| {
            if (*value - value.round()).abs() < 1e-6 {
                format!("{prefix}{}{suffix}", value.round() as i64)
            } else {
                format!("{prefix}{value:.1}{suffix}")
            }
        })
        .collect();
    let max_label_chars = parsed
        .iter()
        .map(|(l, _, _)| l.chars().count())
        .max()
        .unwrap_or(6);
    let ideal_label_w = max_label_chars as f64 * label_size * 0.58 + 16.0;
    let label_w = ideal_label_w.clamp((width * 0.20).max(72.0), (width * 0.36).max(180.0));
    let max_val_chars = formatted_values
        .iter()
        .map(|v| v.chars().count())
        .max()
        .unwrap_or(4);
    let ideal_val_w = max_val_chars as f64 * label_size * 0.58 + 12.0;
    let value_w = ideal_val_w.clamp((width * 0.10).max(52.0), (width * 0.22).max(110.0));
    let track_x = label_w + 14.0;
    let track_w = (width - track_x - value_w - 14.0).max(40.0);
    let bar_h = (row_h * 0.56).clamp(8.0, 48.0);
    let last_frame = duration.saturating_sub(1).max(1);

    let mut elements = Vec::with_capacity(parsed.len() * 4);
    for (idx, ((label, value, color), formatted)) in
        parsed.into_iter().zip(formatted_values).enumerate()
    {
        let row_y = idx as f64 * row_h;
        let bar_y = row_y + (row_h - bar_h) * 0.5;
        let wrapped_lines = super::tech_blocks::estimate_wrapped_lines(&label, label_size, label_w);
        let label_block_h = wrapped_lines as f64 * label_size * 1.22;
        let label_text_y = row_y + (row_h - label_block_h).max(2.0) * 0.48;
        let val_text_y = row_y + (row_h - label_size).max(2.0) * 0.46;
        let ratio = if value <= 0.0 {
            0.0
        } else {
            (value / max_val).clamp(0.005, 1.0)
        };
        let target_w = if ratio <= 0.0 {
            0.0
        } else {
            (track_w * ratio).max(4.0)
        };
        let start = (idx as u64 * stagger).min(last_frame.saturating_sub(1));
        let end = (start + anim_dur).min(last_frame).max(start + 1);

        elements.push(json!({
            "id": format!("bar-label-{idx}"),
            "kind": "text",
            "text": label,
            "x": 0.0,
            "y": label_text_y,
            "size": label_size,
            "max_width": label_w,
            "color": "text"
        }));
        elements.push(json!({
            "id": format!("bar-track-{idx}"),
            "kind": "rect",
            "x": track_x,
            "y": bar_y,
            "width": track_w,
            "height": bar_h,
            "radius": (bar_h * 0.22).min(8.0),
            "color": "muted",
            "opacity": 0.16
        }));
        if target_w > 0.0 {
            elements.push(json!({
                "id": format!("bar-fill-{idx}"),
                "kind": "rect",
                "x": track_x,
                "y": bar_y,
                "width": target_w,
                "height": bar_h,
                "radius": (bar_h * 0.22).min(8.0).min(target_w * 0.48),
                "color": color,
                "animate": [{
                    "property": "scale_x",
                    "from": 0.02,
                    "to": 1.0,
                    "start_frame": start,
                    "end_frame": end,
                    "easing": easing
                }]
            }));
        }
        elements.push(json!({
            "id": format!("bar-val-{idx}"),
            "kind": "text",
            "text": formatted,
            "x": track_x + track_w + 12.0,
            "y": val_text_y,
            "size": label_size,
            "max_width": value_w,
            "color": "muted",
            "enter": {"kind": "fade", "delay_frames": start, "duration_frames": 10}
        }));
    }
    Ok((width.ceil() as u32, height.ceil() as u32, elements))
}

// --- Bounded pure-Rust recursive-descent math expression evaluator for `plot.function` ---

#[derive(Debug, Clone)]
enum Expr {
    Num(f64),
    VarX,
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(MathFn, Box<Expr>),
}

#[derive(Debug, Clone, Copy)]
enum MathFn {
    Sin,
    Cos,
    Tan,
    Exp,
    Ln,
    Sqrt,
    Abs,
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_add(&mut self, depth: usize) -> Result<Expr, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("plot function expression nesting exceeds limit".into());
        }
        let mut left = self.parse_mul(depth + 1)?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.pos += 1;
            let right = self.parse_mul(depth + 1)?;
            left = Expr::Bin(op as char, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_mul(&mut self, depth: usize) -> Result<Expr, String> {
        let mut left = self.parse_pow(depth + 1)?;
        while let Some(op @ (b'*' | b'/')) = self.peek() {
            self.pos += 1;
            let right = self.parse_pow(depth + 1)?;
            left = Expr::Bin(op as char, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_pow(&mut self, depth: usize) -> Result<Expr, String> {
        let base = self.parse_unary(depth + 1)?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_pow(depth + 1)?;
            Ok(Expr::Bin('^', Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Expr, String> {
        if depth > MAX_EXPR_DEPTH {
            return Err("plot function expression nesting exceeds limit".into());
        }
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Ok(Expr::Neg(Box::new(self.parse_unary(depth + 1)?)))
            }
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary(depth + 1)
            }
            _ => self.parse_primary(depth + 1),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Expr, String> {
        let Some(ch) = self.peek() else {
            return Err("unexpected end of plot function expression".into());
        };
        if ch == b'(' {
            self.pos += 1;
            let inner = self.parse_add(depth + 1)?;
            if self.peek() != Some(b')') {
                return Err("missing closing `)` in plot function".into());
            }
            self.pos += 1;
            return Ok(inner);
        }
        if ch.is_ascii_digit() || ch == b'.' {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
            {
                self.pos += 1;
            }
            let text = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "invalid UTF-8 in plot function")?;
            let n = text
                .parse::<f64>()
                .map_err(|_| format!("invalid number `{text}` in plot function"))?;
            return Ok(Expr::Num(n));
        }
        if ch.is_ascii_alphabetic() {
            let start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
                self.pos += 1;
            }
            let ident = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "invalid UTF-8 in plot function")?;
            match ident {
                "x" => return Ok(Expr::VarX),
                "pi" => return Ok(Expr::Num(std::f64::consts::PI)),
                "e" => return Ok(Expr::Num(std::f64::consts::E)),
                _ => {
                    let func = match ident {
                        "sin" => MathFn::Sin,
                        "cos" => MathFn::Cos,
                        "tan" => MathFn::Tan,
                        "exp" => MathFn::Exp,
                        "ln" => MathFn::Ln,
                        "sqrt" => MathFn::Sqrt,
                        "abs" => MathFn::Abs,
                        _ => {
                            return Err(format!(
                                "unsupported identifier `{ident}` in plot function"
                            ));
                        }
                    };
                    if self.peek() != Some(b'(') {
                        return Err(format!("expected `(` after `{ident}`"));
                    }
                    self.pos += 1;
                    let arg = self.parse_add(depth + 1)?;
                    if self.peek() != Some(b')') {
                        return Err(format!("missing `)` after `{ident}(...)`"));
                    }
                    self.pos += 1;
                    return Ok(Expr::Call(func, Box::new(arg)));
                }
            }
        }
        Err(format!(
            "unexpected character `{}` in plot function",
            ch as char
        ))
    }
}

fn parse_math_expr(input: &str) -> Result<Expr, String> {
    if input.len() > MAX_EXPR_BYTES || !input.is_ascii() {
        return Err("plot function must be ASCII and at most 256 bytes".into());
    }
    let mut parser = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let expr = parser.parse_add(0)?;
    if parser.peek().is_some() {
        return Err("unexpected trailing tokens in plot function".into());
    }
    Ok(expr)
}

fn eval_math_expr(expr: &Expr, x: f64) -> f64 {
    match expr {
        Expr::Num(v) => *v,
        Expr::VarX => x,
        Expr::Neg(a) => -eval_math_expr(a, x),
        Expr::Bin('+', a, b) => eval_math_expr(a, x) + eval_math_expr(b, x),
        Expr::Bin('-', a, b) => eval_math_expr(a, x) - eval_math_expr(b, x),
        Expr::Bin('*', a, b) => eval_math_expr(a, x) * eval_math_expr(b, x),
        Expr::Bin('/', a, b) => eval_math_expr(a, x) / eval_math_expr(b, x),
        Expr::Bin('^', a, b) => eval_math_expr(a, x).powf(eval_math_expr(b, x)),
        Expr::Bin(_, _, _) => f64::NAN,
        Expr::Call(f, a) => {
            let v = eval_math_expr(a, x);
            match f {
                MathFn::Sin => v.sin(),
                MathFn::Cos => v.cos(),
                MathFn::Tan => v.tan(),
                MathFn::Exp => v.exp(),
                MathFn::Ln => v.ln(),
                MathFn::Sqrt => v.sqrt(),
                MathFn::Abs => v.abs(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_expr_evaluates_functions_and_precedence() {
        let expr = parse_math_expr("sin(x) + 0.25 * cos(2 * x) - x^2 / 10").unwrap();
        let x = 1.2_f64;
        let expected = x.sin() + 0.25 * (2.0 * x).cos() - x.powi(2) / 10.0;
        assert!((eval_math_expr(&expr, x) - expected).abs() < 1e-12);
        assert!(parse_math_expr("evil_fn(x)").is_err());
        assert!(parse_math_expr("sin(x").is_err());
    }

    #[test]
    fn brand_file_supplies_defaults_while_composition_overrides() {
        let dir = std::env::temp_dir().join(format!("rve-brand-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("brand.json"),
            br##"{
                "background": "#101820",
                "theme": {"text": "#ffffff", "accent": "#00d4ff", "muted": "#8899aa"},
                "font": {"path": "assets/NotoSans-Regular.ttf", "family": "Noto Sans"}
            }"##,
        )
        .unwrap();
        let doc = json!({
            "format_version": 1,
            "name": "branded",
            "brand_file": "brand.json",
            "theme": {"accent": "#ff5500"}
        });
        let merged = apply_brand_file(doc, &dir).unwrap();
        assert_eq!(merged["background"], "#101820");
        assert_eq!(merged["theme"]["text"], "#ffffff");
        assert_eq!(merged["theme"]["accent"], "#ff5500");
        assert_eq!(merged["font"]["family"], "Noto Sans");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn csv_data_file_and_wav_waveform_expand_into_valid_components() {
        let dir = std::env::temp_dir().join(format!("rve-vblocks-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("metrics.csv"),
            "Engine,FPS\nSerial,9.4\nParallel,68.9\n",
        )
        .unwrap();
        let wav_samples = rve_audio::sfx::synthesize_hit(&rve_audio::sfx::SfxHitSpec {
            preset: rve_audio::sfx::SfxPreset::Whoosh,
            duration_ms: Some(500),
            pitch_hz: None,
            gain: 0.9,
            seed: 3,
            sample_rate: 48_000,
        })
        .unwrap();
        let wav_file = std::fs::File::create(dir.join("voice.wav")).unwrap();
        rve_audio::sfx::write_mono_wav(wav_file, 48_000, &wav_samples).unwrap();

        let mut doc = json!({
            "format_version": 1,
            "name": "data-audio",
            "fps": {"numerator": 30, "denominator": 1},
            "scenes": [{
                "id": "s1",
                "duration_frames": 30,
                "elements": [
                    {"id": "bars", "kind": "bar_chart", "x": 0.0, "y": 0.0, "width": 400.0, "height": 180.0, "data_file": "metrics.csv"},
                    {"id": "tbl", "kind": "table", "x": 0.0, "y": 190.0, "width": 400.0, "height": 120.0, "data_file": "metrics.csv"},
                    {"id": "wf", "kind": "waveform", "x": 0.0, "y": 320.0, "width": 400.0, "height": 80.0, "bars": 12, "source": "voice.wav"}
                ]
            }]
        });
        expand(&mut doc, &dir).unwrap();
        let comps = doc["components"].as_array().unwrap();
        assert_eq!(comps.len(), 3);
        let elems = doc["scenes"][0]["elements"].as_array().unwrap();
        assert!(elems.iter().all(|e| e["kind"] == "component"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn callout_multiline_expands_card_without_text_overlap_and_routes_top_leader() {
        let obj = json!({
            "width": 700.0,
            "height": 180.0,
            "target": [350.0, 20.0],
            "box_pos": [100.0, 90.0],
            "text": "Zero-Unsafe GPU + Pipelined FrameCache Engine",
            "subtext": "Unchanged frames load from cache; changed frames stream over a 2-frame channel",
            "label_size": 26.0,
            "sublabel_size": 19.0
        });
        let (_w, h, elems) =
            crate::tech_blocks::build_callout(obj.as_object().unwrap(), 60).unwrap();
        let card = elems.iter().find(|e| e["id"] == "callout-card").unwrap();
        let title = elems.iter().find(|e| e["id"] == "callout-text").unwrap();
        let sub = elems.iter().find(|e| e["id"] == "callout-sub").unwrap();
        let leader = elems.iter().find(|e| e["id"] == "callout-leader").unwrap();

        let title_y = title["y"].as_f64().unwrap();
        let sub_y = sub["y"].as_f64().unwrap();
        let card_y = card["y"].as_f64().unwrap();
        let card_h = card["height"].as_f64().unwrap();
        // Title wraps to 2 lines -> subtext must start strictly below 2 lines of title.
        assert!(
            sub_y >= title_y + 26.0 * 2.0,
            "sub_y={sub_y}, title_y={title_y}"
        );
        // Component height must expand to contain the entire auto-sized card.
        assert!(f64::from(h) >= card_y + card_h);
        // Leader must anchor to the top edge of the card (y == card_y), not cross through the interior.
        let cmds = leader["shape"]["source"]["path"]["commands"]
            .as_array()
            .unwrap();
        let anchor = cmds.last().unwrap()["to"].as_array().unwrap();
        assert!((anchor[1].as_f64().unwrap() - card_y).abs() < 1e-6);
    }

    #[test]
    fn diagram_edge_labels_fit_between_nodes_and_donut_center_splits_and_centers() {
        let diag = json!({
            "width": 1680.0,
            "height": 340.0,
            "mermaid": "graph LR\nA[Motion JSON] -->|compile| B[Scene35 IR]\nB -->|wgpu + vello| C[Metal / DX12 GPU]\nC -->|FrameCache + pipe| D[HW H.264 / AV1]\n"
        });
        let (_dw, _dh, delems) =
            crate::tech_blocks::build_diagram(diag.as_object().unwrap(), 90, Path::new("."))
                .unwrap();
        for e in delems
            .iter()
            .filter(|e| e["id"].as_str().unwrap_or("").starts_with("edge-lbl-"))
        {
            assert!(
                e.get("max_width").and_then(Value::as_f64).unwrap_or(0.0) > 0.0,
                "horizontal edge label must carry explicit max_width"
            );
        }

        let donut = json!({
            "width": 600.0,
            "height": 420.0,
            "center_text": "97.2% Rust",
            "slices": [
                {"label": "Rust", "value": 97.2},
                {"label": "WGSL", "value": 2.0},
                {"label": "Other", "value": 0.8}
            ]
        });
        let (_w, _h, elems) =
            crate::data_blocks::build_donut_chart(donut.as_object().unwrap(), 60, Path::new("."))
                .unwrap();
        let line0 = elems.iter().find(|e| e["id"] == "donut-center").unwrap();
        let line1 = elems.iter().find(|e| e["id"] == "donut-center-1").unwrap();
        assert_eq!(line0["text"], "97.2%");
        assert_eq!(line1["text"], "Rust");
        // For 600x420 with legend, outer_r = 150 and cx = 166; both lines must center symmetrically around cx.
        let cx = 166.0_f64;
        let x0 = line0["x"].as_f64().unwrap();
        let x1 = line1["x"].as_f64().unwrap();
        assert!(x0 > cx - 70.0 && x0 < cx - 30.0, "x0={x0} around cx={cx}");
        assert!(
            x1 > x0,
            "shorter second line x1={x1} should start right of x0={x0}"
        );
    }

    #[test]
    fn bar_chart_sizes_label_column_dynamically_for_wide_charts() {
        let chart = json!({
            "width": 1020.0,
            "height": 540.0,
            "label_size": 24.0,
            "bars": [
                {"label": "CPU AV1 (speed 10)", "value": 10.5},
                {"label": "Auto GPU + H.264 HW", "value": 25.7}
            ]
        });
        let (_w, _h, elems) =
            build_bar_chart(chart.as_object().unwrap(), 90, Path::new(".")).unwrap();
        let lbl = elems.iter().find(|e| e["id"] == "bar-label-0").unwrap();
        assert!(
            lbl["max_width"].as_f64().unwrap() > 260.0,
            "label column should expand past 220px on wide charts"
        );
    }

    #[test]
    fn perspective_tilt_and_page_curl_wrap_subcanvas_elements_in_local_components() {
        let mut doc = json!({
            "format_version": 1,
            "name": "local-warps",
            "width": 1920,
            "height": 1080,
            "fps": {"numerator": 30, "denominator": 1},
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [
                    {
                        "id": "tilt-card",
                        "kind": "rect",
                        "x": 160.0,
                        "y": 310.0,
                        "width": 1000.0,
                        "height": 420.0,
                        "radius": 24.0,
                        "color": "#111827",
                        "effects": [
                            {"type": "kernel", "kernel": "perspective-tilt-v1", "parameters": [-12.0, 14.0, 42.0, 1.0]},
                            {"type": "drop_shadow", "offset": [0.0, 12.0], "sigma": 12.0, "color": [0.0, 0.0, 0.0, 0.45]}
                        ]
                    },
                    {
                        "id": "curl-card",
                        "kind": "rect",
                        "x": 100.0,
                        "y": 200.0,
                        "width": 640.0,
                        "height": 400.0,
                        "color": "#1e293b",
                        "effects": [
                            {"type": "kernel", "kernel": "page-curl-v1", "parameters": [0.4, 38.0, 60.0, 0.4]}
                        ]
                    }
                ]
            }]
        });
        expand(&mut doc, Path::new(".")).unwrap();
        let comps = doc["components"].as_array().unwrap();
        assert_eq!(comps.len(), 2);
        // Perspective-tilt gets generous padding; page-curl stays exact-bound.
        let tilt_comp = &comps[0];
        assert!(tilt_comp["width"].as_u64().unwrap() > 1000);
        assert!(tilt_comp["height"].as_u64().unwrap() > 420);
        let curl_comp = &comps[1];
        assert_eq!(curl_comp["width"].as_u64().unwrap(), 640);
        assert_eq!(curl_comp["height"].as_u64().unwrap(), 400);

        // Drop shadow stays on the outer component instance; warp kernel runs inside the local component.
        let elems = doc["scenes"][0]["elements"].as_array().unwrap();
        assert_eq!(elems[0]["kind"], "component");
        assert!(elems[0]["x"].as_f64().unwrap() < 160.0);
        assert_eq!(elems[0]["effects"].as_array().unwrap().len(), 1);
        assert_eq!(elems[0]["effects"][0]["type"], "drop_shadow");
        assert_eq!(elems[1]["kind"], "component");
        assert_eq!(elems[1]["x"].as_f64().unwrap(), 100.0);
    }

    #[test]
    fn named_scene_events_and_auto_duration_resolve_cleanly() {
        let mut doc = json!({
            "format_version": 1,
            "name": "events-auto-dur",
            "fps": {"numerator": 30, "denominator": 1},
            "scenes": [{
                "id": "s1",
                "duration_frames": "auto",
                "auto_duration_tail_frames": 20,
                "events": {
                    "hook": 0,
                    "reveal": "1.5s",
                    "payoff": 90
                },
                "elements": [
                    {
                        "id": "title",
                        "kind": "text",
                        "text": "Hello",
                        "x": 40.0,
                        "y": 40.0,
                        "start_frame": "@hook",
                        "enter": {"kind": "fade", "delay_frames": "@reveal-0.2s", "duration_frames": 12}
                    },
                    {
                        "id": "cta",
                        "kind": "rect",
                        "x": 40.0,
                        "y": 120.0,
                        "width": 200.0,
                        "height": 60.0,
                        "start_frame": "@payoff+10",
                        "end_frame": "@payoff+40"
                    }
                ]
            }]
        });
        resolve_named_events_and_auto_duration(&mut doc, Path::new(".")).unwrap();
        let scene = &doc["scenes"][0];
        assert!(scene.get("events").is_none());
        // payoff(90) + 40 = 130 + 20 tail = 150 frames!
        assert_eq!(scene["duration_frames"], 150);
        assert_eq!(scene["elements"][0]["start_frame"], 0);
        // 1.5s * 30 = 45, minus 0.2s * 30 = 6 -> 39
        assert_eq!(scene["elements"][0]["enter"]["delay_frames"], 39);
        assert_eq!(scene["elements"][1]["start_frame"], 100);
        assert_eq!(scene["elements"][1]["end_frame"], 130);
    }

    #[test]
    fn donut_uses_smooth_cubic_arcs_and_spaced_wrapped_legend_rows() {
        let donut = json!({
            "width": 440.0,
            "height": 420.0,
            "inner_radius": 0.58,
            "label_size": 20.0,
            "legend": true,
            "slices": [
                {"label": "Very Long Wrapped Slice Name", "value": 30.0},
                {"label": "Second Slice Label", "value": 15.0},
                {"label": "Third Slice Label", "value": 55.0}
            ]
        });
        let (_w, _h, elems) =
            crate::data_blocks::build_donut_chart(donut.as_object().unwrap(), 90, Path::new("."))
                .unwrap();
        let arc0 = elems.iter().find(|e| e["id"] == "donut-arc-0").unwrap();
        let cmds = arc0["shape"]["source"]["path"]["commands"]
            .as_array()
            .unwrap();
        assert_eq!(cmds[0]["type"], "move");
        assert!(cmds[1..].iter().all(|c| c["type"] == "cubic"));
        assert!(!cmds.iter().any(|c| c["type"] == "line"));

        // Wrapped legend row 0 must push row 1 down by more than a single line height.
        let lbl0 = elems.iter().find(|e| e["id"] == "donut-lbl-0").unwrap();
        let lbl1 = elems.iter().find(|e| e["id"] == "donut-lbl-1").unwrap();
        let sz = lbl0["size"].as_f64().unwrap();
        let dy = lbl1["y"].as_f64().unwrap() - lbl0["y"].as_f64().unwrap();
        assert!(
            dy > sz * 2.0,
            "wrapped legend row 0 must clear row 1 (dy={dy}, sz={sz})"
        );
    }

    #[test]
    fn table_fits_within_height_and_bar_chart_omits_zero_bar_and_plot_uses_round_join() {
        let tbl = json!({
            "width": 520.0,
            "height": 220.0,
            "size": 24.0,
            "headers": ["Feature", "Detailed Description Column"],
            "rows": [
                ["Alpha", "Long multi word description that wraps cleanly"],
                ["Beta", "Another long row value"],
                ["Gamma", "Third row value"],
                ["Delta", "Fourth row value"],
                ["Epsilon", "Fifth row value"]
            ]
        });
        let (_w, h, elems) =
            crate::data_blocks::build_table(tbl.as_object().unwrap(), 60, Path::new(".")).unwrap();
        for el in &elems {
            if el["kind"] == "rect" {
                let bottom = el["y"].as_f64().unwrap() + el["height"].as_f64().unwrap();
                assert!(
                    bottom <= f64::from(h) + 1.0,
                    "table row rect `{}` overflows height {h}: bottom={bottom}",
                    el["id"]
                );
            }
        }

        let bars = json!({
            "width": 500.0,
            "height": 200.0,
            "bars": [
                {"label": "Zero", "value": 0.0},
                {"label": "Full", "value": 100.0}
            ]
        });
        let (_bw, _bh, bar_elems) =
            build_bar_chart(bars.as_object().unwrap(), 60, Path::new(".")).unwrap();
        assert!(bar_elems.iter().all(|e| e["id"] != "bar-fill-0"));
        assert!(bar_elems.iter().any(|e| e["id"] == "bar-fill-1"));

        let plot = json!({
            "width": 400.0,
            "height": 240.0,
            "function": "sin(x)"
        });
        let (_pw, _ph, plot_elems) =
            build_plot(plot.as_object().unwrap(), 60, Path::new(".")).unwrap();
        let curve = plot_elems.iter().find(|e| e["id"] == "plot-curve").unwrap();
        assert_eq!(curve["shape"]["stroke"]["line_cap"], "round");
        assert_eq!(curve["shape"]["stroke"]["line_join"], "round");
    }

    #[test]
    fn visual_block_uses_active_window_duration_and_terminal_clears_wrapped_cmd() {
        let mut doc = json!({
            "format_version": 1,
            "name": "window-and-term",
            "width": 1280,
            "height": 720,
            "fps": {"numerator": 30, "denominator": 1},
            "scenes": [{
                "id": "s1",
                "duration_frames": 180,
                "elements": [{
                    "id": "term",
                    "kind": "terminal",
                    "x": 40.0,
                    "y": 40.0,
                    "width": 420.0,
                    "height": 260.0,
                    "start_frame": 100,
                    "end_frame": 160,
                    "size": 16.0,
                    "command": "rve render artifacts/very-long-project-path/scene.json --output final.mp4",
                    "lines": ["done"]
                }]
            }]
        });
        expand(&mut doc, Path::new(".")).unwrap();
        let comp = &doc["components"][0];
        assert_eq!(comp["duration_frames"], 60);
        let elems = comp["elements"].as_array().unwrap();
        let cmd = elems.iter().find(|e| e["id"] == "term-cmd").unwrap();
        let line0 = elems.iter().find(|e| e["id"] == "term-line-0").unwrap();
        let cursor = elems.iter().find(|e| e["id"] == "term-cursor").unwrap();
        // Wrapped 2+ line command must push output line down by at least 2 line heights.
        assert!(line0["y"].as_f64().unwrap() >= cmd["y"].as_f64().unwrap() + 48.0);
        // Cursor sits on the last wrapped command line, not pinned to width - 28.
        assert!(cursor["y"].as_f64().unwrap() > cmd["y"].as_f64().unwrap());
    }

    #[test]
    fn sketch_center_pivot_and_split_screen_pill_contrast_work() {
        let mut circle = json!({
            "id": "ring",
            "kind": "circle",
            "x": 200.0,
            "y": 200.0,
            "radius": 60.0,
            "pivot": "center",
            "color": "#ede5d5",
            "sketch": true
        });
        let exp = crate::sketch::expand_sketch_element(circle.as_object_mut().unwrap())
            .unwrap()
            .unwrap();
        // Circle sketch origin is already centered, so center pivot is stripped cleanly.
        assert!(exp.elements.iter().all(|e| e.get("pivot").is_none()));

        let mut rect = json!({
            "id": "card",
            "kind": "rect",
            "x": 100.0,
            "y": 100.0,
            "width": 200.0,
            "height": 120.0,
            "pivot": "center",
            "color": "#ede5d5",
            "sketch": true
        });
        let rexp = crate::sketch::expand_sketch_element(rect.as_object_mut().unwrap())
            .unwrap()
            .unwrap();
        // Rect sketch preserves width/height so center pivot resolves to [w/2, h/2].
        assert!(
            rexp.elements
                .iter()
                .all(|e| e["width"] == 200.0 && e["height"] == 120.0)
        );

        let split = json!({
            "width": 800.0,
            "height": 400.0,
            "panels": [
                {"id": "a", "kind": "rect", "color": "#ffffff", "label": "Light Theme"},
                {"id": "b", "kind": "rect", "color": "#f6f1e7", "label": "Editorial"}
            ]
        });
        let (_w, _h, pelems) =
            crate::layout_blocks::build_split_screen(split.as_object().unwrap(), 60).unwrap();
        let lbl = pelems.iter().find(|e| e["id"] == "a-label").unwrap();
        assert!(
            lbl["color"].is_array(),
            "dark pill label must use fixed light RGBA, not theme `text`"
        );
    }
}
