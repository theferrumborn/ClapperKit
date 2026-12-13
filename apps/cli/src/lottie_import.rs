//! Pure-Rust general Lottie (Bodymovin `.json`) importer into native editable `rve-scene` JSON.
//!
//! Converts Lottie compositions, precomps, solids, parent hierarchies, shape layers
//! (cubic bezier paths, rectangles, ellipses, fills, strokes, trim paths), masks, and
//! keyframed transforms (including cubic-bezier and hold easings) into validated native scenes.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::PathBuf;

use clap::Args;
use serde_json::{Map, Value, json};

const MAX_LOTTIE_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const KAPPA: f64 = 0.552_284_749_8;

#[derive(Args)]
pub(crate) struct LottieImport {
    /// Input Lottie (.json) animation file path.
    pub(crate) input: PathBuf,
    /// New native scene JSON output path; existing files are never replaced.
    pub(crate) output: PathBuf,
    /// Optional background hex color (#RRGGBB or #RRGGBBAA); defaults to transparent.
    #[arg(long)]
    pub(crate) background: Option<String>,
    /// Validate and report imported structure without writing the output scene.
    #[arg(long)]
    pub(crate) dry_run: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct LottieImportReport {
    pub(crate) scene: Value,
    pub(crate) name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) duration_frames: u64,
    pub(crate) root_layers: usize,
    pub(crate) compositions: usize,
    pub(crate) keyframes: usize,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn run(args: LottieImport) -> Result<Value, Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(&args.input, MAX_LOTTIE_INPUT_BYTES)?;
    let background = match &args.background {
        Some(hex) => parse_hex_rgba(hex)?,
        None => [0.0, 0.0, 0.0, 0.0],
    };
    let report = import_lottie_bytes(&bytes, background)?;

    // Round-trip through the strict scene parser and validator before publishing.
    let serialized = serde_json::to_vec_pretty(&report.scene)?;
    let parsed = rve_scene::parse_scene_bytes(&serialized)?;
    parsed
        .validate()
        .map_err(|errors| format!("imported Lottie scene failed validation: {errors:?}"))?;

    if args.dry_run {
        Ok(json!({
            "dry_run": true,
            "proposed_output": args.output,
            "name": report.name,
            "width": report.width,
            "height": report.height,
            "duration_frames": report.duration_frames,
            "layers": report.root_layers,
            "compositions": report.compositions,
            "keyframes": report.keyframes,
            "warnings": report.warnings,
        }))
    } else {
        if let Some(parent) = args.output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        rve_project::atomic_write_new(&args.output, &serialized)?;
        Ok(json!({
            "output": args.output,
            "name": report.name,
            "width": report.width,
            "height": report.height,
            "duration_frames": report.duration_frames,
            "layers": report.root_layers,
            "compositions": report.compositions,
            "keyframes": report.keyframes,
            "warnings": report.warnings,
        }))
    }
}

pub(crate) fn import_lottie_bytes(
    bytes: &[u8],
    background: [f32; 4],
) -> Result<LottieImportReport, Box<dyn Error>> {
    let root: Value = serde_json::from_slice(bytes)?;
    let obj = root
        .as_object()
        .ok_or("Lottie input must be a JSON object")?;

    let width = obj
        .get("w")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(|v| v.round().clamp(1.0, 8192.0) as u32)
        .ok_or("Lottie JSON missing positive canvas width `w`")?;
    let height = obj
        .get("h")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(|v| v.round().clamp(1.0, 8192.0) as u32)
        .ok_or("Lottie JSON missing positive canvas height `h`")?;
    let fr = obj
        .get("fr")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(30.0);
    let ip = obj.get("ip").and_then(Value::as_f64).unwrap_or(0.0);
    let op = obj.get("op").and_then(Value::as_f64).unwrap_or(ip + fr);
    let duration_frames = (op - ip).round().max(1.0) as u64;
    let name = obj
        .get("nm")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("lottie-import")
        .to_owned();
    let (fps_num, fps_den) = rational_fps(fr);

    let mut warnings: Vec<String> = Vec::new();
    let mut total_keyframes = 0_usize;

    // 1. Convert precomp assets into native nested compositions.
    let mut comp_id_map: HashMap<String, String> = HashMap::new();
    let mut compositions: Vec<Value> = Vec::new();
    let mut used_comp_ids: HashSet<String> = HashSet::new();

    if let Some(assets) = obj.get("assets").and_then(Value::as_array) {
        for (idx, asset) in assets.iter().enumerate() {
            let Some(aobj) = asset.as_object() else {
                continue;
            };
            let raw_id = aobj.get("id").and_then(Value::as_str).unwrap_or("precomp");
            if let Some(layers) = aobj.get("layers").and_then(Value::as_array) {
                let comp_id = unique_id(
                    &format!("precomp-{}", sanitize_id(raw_id)),
                    idx,
                    &mut used_comp_ids,
                );
                let cw = aobj
                    .get("w")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 1.0)
                    .map(|v| v.round().clamp(1.0, 8192.0) as u32)
                    .unwrap_or(width);
                let ch = aobj
                    .get("h")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 1.0)
                    .map(|v| v.round().clamp(1.0, 8192.0) as u32)
                    .unwrap_or(height);
                comp_id_map.insert(raw_id.to_owned(), comp_id.clone());
                let comp_layers = convert_layer_list(
                    layers,
                    ip,
                    duration_frames,
                    &comp_id_map,
                    &mut total_keyframes,
                    &mut warnings,
                );
                compositions.push(json!({
                    "id": comp_id,
                    "width": cw,
                    "height": ch,
                    "duration_frames": duration_frames,
                    "background": [0.0, 0.0, 0.0, 0.0],
                    "layers": comp_layers,
                }));
            } else if aobj.get("p").is_some() {
                warnings.push(format!(
                    "image asset `{raw_id}` is not embedded into native layers automatically; attach via `rve project import-media`"
                ));
            }
        }
    }

    // 2. Convert root layers.
    let raw_layers = obj
        .get("layers")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let root_layers = convert_layer_list(
        raw_layers,
        ip,
        duration_frames,
        &comp_id_map,
        &mut total_keyframes,
        &mut warnings,
    );

    let mut scene = json!({
        "schema_version": rve_scene::SCHEMA_VERSION,
        "name": name,
        "width": width,
        "height": height,
        "fps": {"numerator": fps_num, "denominator": fps_den},
        "duration_frames": duration_frames,
        "background": background,
        "fonts": [],
        "layers": root_layers,
    });
    if !compositions.is_empty()
        && let Some(sobj) = scene.as_object_mut()
    {
        sobj.insert("compositions".into(), Value::Array(compositions.clone()));
    }

    Ok(LottieImportReport {
        scene,
        name,
        width,
        height,
        duration_frames,
        root_layers: root_layers.len(),
        compositions: compositions.len(),
        keyframes: total_keyframes,
        warnings,
    })
}

#[derive(Clone, Debug)]
struct StaticTransform {
    px: f64,
    py: f64,
    ax: f64,
    ay: f64,
    sx: f64,
    sy: f64,
    rot: f64,
    opacity: f64,
}

impl Default for StaticTransform {
    fn default() -> Self {
        Self {
            px: 0.0,
            py: 0.0,
            ax: 0.0,
            ay: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot: 0.0,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
struct ParentNode {
    parent: Option<i64>,
    static_tr: StaticTransform,
    animated: bool,
}

fn convert_layer_list(
    raw_layers: &[Value],
    comp_ip: f64,
    comp_duration: u64,
    comp_id_map: &HashMap<String, String>,
    total_keyframes: &mut usize,
    warnings: &mut Vec<String>,
) -> Vec<Value> {
    let mut parent_map: HashMap<i64, ParentNode> = HashMap::new();
    for layer in raw_layers {
        let Some(lobj) = layer.as_object() else {
            continue;
        };
        let Some(ind) = lobj.get("ind").and_then(Value::as_i64) else {
            continue;
        };
        let ks = lobj.get("ks").and_then(Value::as_object);
        let (static_tr, animated) = ks
            .map(extract_static_transform)
            .unwrap_or_else(|| (StaticTransform::default(), false));
        parent_map.insert(
            ind,
            ParentNode {
                parent: lobj.get("parent").and_then(Value::as_i64),
                static_tr,
                animated,
            },
        );
    }

    let mut used_ids: HashSet<String> = HashSet::new();
    let mut out_layers: Vec<Value> = Vec::new();

    // Lottie stores layers top-to-bottom (index 0 on top); RVE renders bottom-to-top.
    for (rev_idx, layer) in raw_layers.iter().rev().enumerate() {
        let Some(lobj) = layer.as_object() else {
            continue;
        };
        if lobj.get("hd").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let ty = lobj.get("ty").and_then(Value::as_u64).unwrap_or(99);
        let nm = lobj.get("nm").and_then(Value::as_str).unwrap_or("layer");
        if lobj.get("ddd").and_then(Value::as_u64) == Some(1) {
            warnings.push(format!(
                "layer `{nm}` uses 3D transform (`ddd: 1`); projected to 2D"
            ));
        }

        // Null layers supply parent transforms only; no visual layer emitted.
        if ty == 3 {
            continue;
        }

        let lip = lobj.get("ip").and_then(Value::as_f64).unwrap_or(comp_ip);
        let lop = lobj
            .get("op")
            .and_then(Value::as_f64)
            .unwrap_or(comp_ip + comp_duration as f64);
        let start_frame = ((lip - comp_ip).round().max(0.0) as u64).min(comp_duration);
        let end_frame = ((lop - comp_ip).round().max(0.0) as u64).min(comp_duration);
        if end_frame <= start_frame {
            continue;
        }

        let (parent_offset_x, parent_offset_y, parent_sx, parent_sy, parent_rot, parent_animated) =
            resolve_parent_chain(lobj.get("parent").and_then(Value::as_i64), &parent_map);
        if parent_animated {
            warnings.push(format!(
                "layer `{nm}` inherits from an animated parent layer; initial parent transform was baked"
            ));
        }

        let ks = lobj.get("ks").and_then(Value::as_object);
        let (mut base_tr, mut animations) =
            extract_transform_and_tracks(ks, comp_ip, comp_duration, warnings, nm);
        // Apply parent offset/scale/rotation onto base transform and position tracks.
        if parent_offset_x != 0.0 || parent_offset_y != 0.0 {
            base_tr.px += parent_offset_x;
            base_tr.py += parent_offset_y;
            for track in &mut animations {
                if let Some(prop) = track.get("property").and_then(Value::as_str) {
                    let delta = match prop {
                        "x" => parent_offset_x,
                        "y" => parent_offset_y,
                        _ => 0.0,
                    };
                    if delta != 0.0
                        && let Some(keys) = track.get_mut("keyframes").and_then(Value::as_array_mut)
                    {
                        for k in keys.iter_mut() {
                            if let Some(v) = k.get("value").and_then(Value::as_f64) {
                                k["value"] = json!(v + delta);
                            }
                        }
                    }
                }
            }
        }
        base_tr.sx *= parent_sx;
        base_tr.sy *= parent_sy;
        base_tr.rot += parent_rot;

        let mask = extract_first_mask(lobj, warnings, nm);

        let transform_json = build_transform_json(&base_tr);
        let track_key_count: usize = animations
            .iter()
            .filter_map(|t| t.get("keyframes").and_then(Value::as_array).map(Vec::len))
            .sum();

        match ty {
            // Precomp layer
            0 => {
                let ref_id = lobj.get("refId").and_then(Value::as_str).unwrap_or("");
                if let Some(comp_id) = comp_id_map.get(ref_id) {
                    let id = unique_id(&sanitize_id(nm), rev_idx, &mut used_ids);
                    *total_keyframes += track_key_count;
                    out_layers.push(build_layer_json(
                        id,
                        json!({"type": "composition", "composition": comp_id}),
                        [1.0, 1.0, 1.0, 1.0],
                        transform_json,
                        animations,
                        start_frame,
                        end_frame,
                        mask,
                    ));
                } else {
                    warnings.push(format!(
                        "precomp layer `{nm}` references unknown asset `{ref_id}`"
                    ));
                }
            }
            // Solid color layer
            1 => {
                let sw = lobj.get("sw").and_then(Value::as_f64).unwrap_or(100.0).max(1.0);
                let sh = lobj.get("sh").and_then(Value::as_f64).unwrap_or(100.0).max(1.0);
                let color = lobj
                    .get("sc")
                    .and_then(Value::as_str)
                    .and_then(|hex| parse_hex_rgba(hex).ok())
                    .unwrap_or([1.0, 1.0, 1.0, 1.0]);
                let id = unique_id(&sanitize_id(nm), rev_idx, &mut used_ids);
                *total_keyframes += track_key_count;
                out_layers.push(build_layer_json(
                    id,
                    json!({"type": "rect", "width": sw, "height": sh, "radius": 0.0}),
                    color,
                    transform_json,
                    animations,
                    start_frame,
                    end_frame,
                    mask,
                ));
            }
            // Vector shape layer
            4 => {
                let shapes = lobj
                    .get("shapes")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut emitted = Vec::new();
                collect_shape_items(
                    shapes,
                    comp_ip,
                    comp_duration,
                    [0.0, 0.0],
                    [1.0, 1.0],
                    &mut emitted,
                    warnings,
                    nm,
                );
                for (sidx, shape_out) in emitted.into_iter().enumerate() {
                    let base_name = if sidx == 0 {
                        sanitize_id(nm)
                    } else {
                        format!("{}-s{sidx}", sanitize_id(nm))
                    };
                    let id = unique_id(&base_name, rev_idx * 100 + sidx, &mut used_ids);
                    *total_keyframes += track_key_count + shape_out.reveal_keyframes;
                    out_layers.push(build_layer_json(
                        id,
                        json!({"type": "vector", "shape": shape_out.shape}),
                        shape_out.color,
                        transform_json.clone(),
                        animations.clone(),
                        start_frame,
                        end_frame,
                        mask.clone(),
                    ));
                }
            }
            2 => warnings.push(format!(
                "image layer `{nm}` skipped (import external raster assets with `rve project import-media`)"
            )),
            5 => warnings.push(format!(
                "text layer `{nm}` skipped (Lottie text requires font registration; author text via `rve motion`)"
            )),
            other => warnings.push(format!(
                "layer `{nm}` with unsupported Lottie type `ty: {other}` skipped"
            )),
        }
    }

    out_layers
}

#[allow(clippy::too_many_arguments)]
fn build_layer_json(
    id: String,
    content: Value,
    color: [f32; 4],
    transform: Value,
    animations: Vec<Value>,
    start_frame: u64,
    end_frame: u64,
    mask: Option<Value>,
) -> Value {
    let mut layer = json!({
        "id": id,
        "content": content,
        "color": color,
        "transform": transform,
        "animations": animations,
        "start_frame": start_frame,
        "end_frame": end_frame,
    });
    if let Some(m) = mask
        && let Some(obj) = layer.as_object_mut()
    {
        obj.insert("mask".into(), m);
    }
    layer
}

fn build_transform_json(tr: &StaticTransform) -> Value {
    let mut obj = json!({
        "x": tr.px - tr.ax,
        "y": tr.py - tr.ay,
        "scale_x": tr.sx,
        "scale_y": tr.sy,
        "rotation_degrees": tr.rot,
        "opacity": tr.opacity.clamp(0.0, 1.0),
    });
    if (tr.ax != 0.0 || tr.ay != 0.0)
        && let Some(m) = obj.as_object_mut()
    {
        m.insert("anchor".into(), json!([tr.ax, tr.ay]));
    }
    obj
}

fn resolve_parent_chain(
    mut parent: Option<i64>,
    map: &HashMap<i64, ParentNode>,
) -> (f64, f64, f64, f64, f64, bool) {
    let mut ox = 0.0;
    let mut oy = 0.0;
    let mut sx = 1.0;
    let mut sy = 1.0;
    let mut rot = 0.0;
    let mut any_anim = false;
    let mut depth = 0_u8;
    while let Some(pid) = parent {
        if depth >= 32 {
            break;
        }
        depth += 1;
        let Some(node) = map.get(&pid) else {
            break;
        };
        ox += node.static_tr.px - node.static_tr.ax;
        oy += node.static_tr.py - node.static_tr.ay;
        sx *= node.static_tr.sx;
        sy *= node.static_tr.sy;
        rot += node.static_tr.rot;
        any_anim |= node.animated;
        parent = node.parent;
    }
    (ox, oy, sx, sy, rot, any_anim)
}

fn extract_static_transform(ks: &Map<String, Value>) -> (StaticTransform, bool) {
    let mut tr = StaticTransform::default();
    let mut anim = false;
    if let Some(a) = ks.get("a") {
        let v = static_vec2(a, [0.0, 0.0]);
        tr.ax = v[0];
        tr.ay = v[1];
        anim |= is_animated_prop(a);
    }
    if let Some(p) = ks.get("p") {
        if p.get("s").and_then(Value::as_bool) == Some(true) {
            if let Some(x) = p.get("x") {
                tr.px = static_scalar(x, 0.0);
                anim |= is_animated_prop(x);
            }
            if let Some(y) = p.get("y") {
                tr.py = static_scalar(y, 0.0);
                anim |= is_animated_prop(y);
            }
        } else {
            let v = static_vec2(p, [0.0, 0.0]);
            tr.px = v[0];
            tr.py = v[1];
            anim |= is_animated_prop(p);
        }
    }
    if let Some(s) = ks.get("s") {
        let v = static_vec2(s, [100.0, 100.0]);
        tr.sx = v[0] * 0.01;
        tr.sy = v[1] * 0.01;
        anim |= is_animated_prop(s);
    }
    if let Some(r) = ks.get("r") {
        tr.rot = static_scalar(r, 0.0);
        anim |= is_animated_prop(r);
    }
    if let Some(o) = ks.get("o") {
        tr.opacity = (static_scalar(o, 100.0) * 0.01).clamp(0.0, 1.0);
        anim |= is_animated_prop(o);
    }
    (tr, anim)
}

fn extract_transform_and_tracks(
    ks: Option<&Map<String, Value>>,
    comp_ip: f64,
    comp_duration: u64,
    warnings: &mut Vec<String>,
    layer_name: &str,
) -> (StaticTransform, Vec<Value>) {
    let Some(ks) = ks else {
        return (StaticTransform::default(), Vec::new());
    };
    let (tr, _) = extract_static_transform(ks);
    let mut tracks = Vec::new();

    for key in ["a", "p", "s", "r", "o"] {
        if ks
            .get(key)
            .and_then(|v| v.get("x"))
            .and_then(Value::as_str)
            .is_some()
        {
            warnings.push(format!(
                "layer `{layer_name}` property `{key}` contains a Lottie JS expression (expressions are not executed)"
            ));
        }
    }

    if let Some(p) = ks.get("p") {
        if p.get("s").and_then(Value::as_bool) == Some(true) {
            if let Some(x) = p.get("x")
                && let Some(t) = extract_scalar_track("x", x, comp_ip, comp_duration, 1.0, -tr.ax)
            {
                tracks.push(t);
            }
            if let Some(y) = p.get("y")
                && let Some(t) = extract_scalar_track("y", y, comp_ip, comp_duration, 1.0, -tr.ay)
            {
                tracks.push(t);
            }
        } else if is_animated_prop(p) {
            if let Some(tx) =
                extract_vec_component_track("x", p, 0, comp_ip, comp_duration, 1.0, -tr.ax)
            {
                tracks.push(tx);
            }
            if let Some(ty) =
                extract_vec_component_track("y", p, 1, comp_ip, comp_duration, 1.0, -tr.ay)
            {
                tracks.push(ty);
            }
        }
    }
    if let Some(s) = ks.get("s")
        && is_animated_prop(s)
    {
        if let Some(sx) =
            extract_vec_component_track("scale_x", s, 0, comp_ip, comp_duration, 0.01, 0.0)
        {
            tracks.push(sx);
        }
        if let Some(sy) =
            extract_vec_component_track("scale_y", s, 1, comp_ip, comp_duration, 0.01, 0.0)
        {
            tracks.push(sy);
        }
    }
    if let Some(r) = ks.get("r")
        && let Some(t) =
            extract_scalar_track("rotation_degrees", r, comp_ip, comp_duration, 1.0, 0.0)
    {
        tracks.push(t);
    }
    if let Some(o) = ks.get("o")
        && let Some(mut t) = extract_scalar_track("opacity", o, comp_ip, comp_duration, 0.01, 0.0)
    {
        if let Some(keys) = t.get_mut("keyframes").and_then(Value::as_array_mut) {
            for k in keys.iter_mut() {
                if let Some(v) = k.get("value").and_then(Value::as_f64) {
                    k["value"] = json!(v.clamp(0.0, 1.0));
                }
            }
        }
        tracks.push(t);
    }

    (tr, tracks)
}

fn is_animated_prop(prop: &Value) -> bool {
    prop.get("a").and_then(Value::as_u64) == Some(1)
        && prop
            .get("k")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

fn static_scalar(prop: &Value, default: f64) -> f64 {
    if is_animated_prop(prop)
        && let Some(first) = prop
            .get("k")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
    {
        return first_numeric_in(first.get("s")).unwrap_or(default);
    }
    first_numeric_in(prop.get("k")).unwrap_or(default)
}

fn static_vec2(prop: &Value, default: [f64; 2]) -> [f64; 2] {
    let source = if is_animated_prop(prop) {
        prop.get("k")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|f| f.get("s"))
    } else {
        prop.get("k")
    };
    if let Some(arr) = source.and_then(Value::as_array)
        && arr.len() >= 2
        && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
        && x.is_finite()
        && y.is_finite()
    {
        return [x, y];
    }
    default
}

fn first_numeric_in(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n);
    }
    if let Some(arr) = v.as_array() {
        return arr
            .first()
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
    }
    None
}

fn extract_scalar_track(
    property: &str,
    prop: &Value,
    comp_ip: f64,
    comp_duration: u64,
    scale: f64,
    offset: f64,
) -> Option<Value> {
    if !is_animated_prop(prop) {
        return None;
    }
    extract_vec_component_track(property, prop, 0, comp_ip, comp_duration, scale, offset)
}

fn extract_vec_component_track(
    property: &str,
    prop: &Value,
    axis: usize,
    comp_ip: f64,
    comp_duration: u64,
    scale: f64,
    offset: f64,
) -> Option<Value> {
    let raw_keys = prop.get("k").and_then(Value::as_array)?;
    let mut keys: Vec<(u64, f64, Value)> = Vec::new();
    for entry in raw_keys {
        let Some(t) = entry.get("t").and_then(Value::as_f64) else {
            continue;
        };
        let Some(val) = extract_axis_val(entry.get("s"), axis) else {
            continue;
        };
        let frame = ((t - comp_ip).round().max(0.0) as u64).min(comp_duration);
        let easing = lottie_keyframe_easing(entry);
        let mapped = val * scale + offset;
        if let Some(last) = keys.last_mut()
            && last.0 == frame
        {
            *last = (frame, mapped, easing);
        } else if keys.last().is_none_or(|last| frame > last.0) {
            keys.push((frame, mapped, easing));
        }
    }
    if keys.is_empty() {
        return None;
    }
    let keyframes: Vec<Value> = keys
        .into_iter()
        .map(|(frame, value, easing)| {
            json!({
                "frame": frame,
                "value": value,
                "easing": easing,
            })
        })
        .collect();
    Some(json!({
        "property": property,
        "keyframes": keyframes,
    }))
}

fn extract_axis_val(val: Option<&Value>, axis: usize) -> Option<f64> {
    let v = val?;
    if let Some(n) = v.as_f64() {
        return (axis == 0 && n.is_finite()).then_some(n);
    }
    v.as_array()
        .and_then(|arr| arr.get(axis))
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
}

fn lottie_keyframe_easing(entry: &Value) -> Value {
    if entry.get("h").and_then(Value::as_u64) == Some(1) {
        return json!({"type": "step"});
    }
    let out_x = entry.get("o").and_then(|o| first_numeric_in(o.get("x")));
    let out_y = entry.get("o").and_then(|o| first_numeric_in(o.get("y")));
    let in_x = entry.get("i").and_then(|i| first_numeric_in(i.get("x")));
    let in_y = entry.get("i").and_then(|i| first_numeric_in(i.get("y")));
    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (out_x, out_y, in_x, in_y) {
        return json!({
            "type": "cubic_bezier",
            "x1": x1.clamp(0.0, 1.0),
            "y1": y1.clamp(-4.0, 4.0),
            "x2": x2.clamp(0.0, 1.0),
            "y2": y2.clamp(-4.0, 4.0),
        });
    }
    json!({"type": "linear"})
}

struct EmittedShape {
    shape: Value,
    color: [f32; 4],
    reveal_keyframes: usize,
}

#[allow(clippy::too_many_arguments)]
fn collect_shape_items(
    items: &[Value],
    comp_ip: f64,
    comp_duration: u64,
    group_offset: [f64; 2],
    group_scale: [f64; 2],
    out: &mut Vec<EmittedShape>,
    warnings: &mut Vec<String>,
    layer_name: &str,
) {
    // First locate group transform `tr`, fill `fl`, stroke `st`, trim `tm` in this item list.
    let mut local_offset = group_offset;
    let mut local_scale = group_scale;
    for item in items {
        if item.get("ty").and_then(Value::as_str) == Some("tr") {
            let p = item
                .get("p")
                .map(|v| static_vec2(v, [0.0, 0.0]))
                .unwrap_or([0.0, 0.0]);
            let a = item
                .get("a")
                .map(|v| static_vec2(v, [0.0, 0.0]))
                .unwrap_or([0.0, 0.0]);
            let s = item
                .get("s")
                .map(|v| static_vec2(v, [100.0, 100.0]))
                .unwrap_or([100.0, 100.0]);
            local_offset[0] += (p[0] - a[0]) * group_scale[0];
            local_offset[1] += (p[1] - a[1]) * group_scale[1];
            local_scale[0] *= s[0] * 0.01;
            local_scale[1] *= s[1] * 0.01;
        }
    }

    let mut path_commands: Vec<Value> = Vec::new();
    let mut fill_color: Option<[f32; 4]> = None;
    let mut fill_rule = "non_zero";
    let mut stroke_info: Option<([f32; 4], Value)> = None;
    let mut reveal: Option<(Value, usize)> = None;

    for item in items {
        if item.get("hd").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let ty = item.get("ty").and_then(Value::as_str).unwrap_or("");
        match ty {
            "gr" => {
                if let Some(sub) = item.get("it").and_then(Value::as_array) {
                    collect_shape_items(
                        sub,
                        comp_ip,
                        comp_duration,
                        local_offset,
                        local_scale,
                        out,
                        warnings,
                        layer_name,
                    );
                }
            }
            "sh" => {
                if let Some(ks) = item.get("ks") {
                    let bez = if is_animated_prop(ks) {
                        ks.get("k")
                            .and_then(Value::as_array)
                            .and_then(|a| a.first())
                            .and_then(|k| k.get("s"))
                            .and_then(|s| if s.is_array() { s.get(0) } else { Some(s) })
                    } else {
                        ks.get("k")
                    };
                    if let Some(bez) = bez {
                        path_commands.extend(lottie_bezier_to_commands(
                            bez,
                            local_offset,
                            local_scale,
                        ));
                    }
                }
            }
            "rc" => {
                let p = item.get("p").map(|v| static_vec2(v, [0.0, 0.0])).unwrap_or([0.0, 0.0]);
                let s = item.get("s").map(|v| static_vec2(v, [100.0, 100.0])).unwrap_or([100.0, 100.0]);
                let r = item.get("r").map(|v| static_scalar(v, 0.0)).unwrap_or(0.0);
                path_commands.extend(rounded_rect_commands(
                    p[0] * local_scale[0] + local_offset[0],
                    p[1] * local_scale[1] + local_offset[1],
                    (s[0] * local_scale[0]).abs(),
                    (s[1] * local_scale[1]).abs(),
                    r.abs() * local_scale[0].abs().min(local_scale[1].abs()),
                ));
            }
            "el" => {
                let p = item.get("p").map(|v| static_vec2(v, [0.0, 0.0])).unwrap_or([0.0, 0.0]);
                let s = item.get("s").map(|v| static_vec2(v, [100.0, 100.0])).unwrap_or([100.0, 100.0]);
                path_commands.extend(ellipse_commands(
                    p[0] * local_scale[0] + local_offset[0],
                    p[1] * local_scale[1] + local_offset[1],
                    (s[0] * 0.5 * local_scale[0]).abs().max(0.1),
                    (s[1] * 0.5 * local_scale[1]).abs().max(0.1),
                ));
            }
            "fl" => {
                let mut c = extract_lottie_color(item.get("c"));
                let o = item.get("o").map(|v| static_scalar(v, 100.0)).unwrap_or(100.0) * 0.01;
                c[3] = (c[3] * o as f32).clamp(0.0, 1.0);
                fill_color = Some(c);
                if item.get("r").and_then(Value::as_u64) == Some(2) {
                    fill_rule = "even_odd";
                }
            }
            "st" => {
                let mut c = extract_lottie_color(item.get("c"));
                let o = item.get("o").map(|v| static_scalar(v, 100.0)).unwrap_or(100.0) * 0.01;
                c[3] = (c[3] * o as f32).clamp(0.0, 1.0);
                let width = item
                    .get("w")
                    .map(|v| static_scalar(v, 2.0))
                    .unwrap_or(2.0)
                    .max(0.1);
                let line_cap = match item.get("lc").and_then(Value::as_u64).unwrap_or(1) {
                    2 => "round",
                    3 => "square",
                    _ => "butt",
                };
                let line_join = match item.get("lj").and_then(Value::as_u64).unwrap_or(1) {
                    2 => "round",
                    3 => "bevel",
                    _ => "miter",
                };
                let miter_limit = item
                    .get("ml")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 1.0)
                    .unwrap_or(4.0);
                let mut dash_array: Vec<f64> = Vec::new();
                let mut dash_offset = 0.0_f64;
                if let Some(dashes) = item.get("d").and_then(Value::as_array) {
                    for d in dashes {
                        let n = d.get("n").and_then(Value::as_str).unwrap_or("");
                        let val = d.get("v").map(|v| static_scalar(v, 0.0)).unwrap_or(0.0);
                        if n == "o" {
                            dash_offset = val;
                        } else if val > 0.0 {
                            dash_array.push(val);
                        }
                    }
                }
                stroke_info = Some((
                    c,
                    json!({
                        "width": width,
                        "line_cap": line_cap,
                        "line_join": line_join,
                        "miter_limit": miter_limit,
                        "dash_array": dash_array,
                        "dash_offset": dash_offset,
                    }),
                ));
            }
            "tm" => {
                reveal = extract_trim_path_reveal(item, comp_ip, comp_duration);
            }
            "tr" => {}
            "gf" | "gs" => warnings.push(format!(
                "layer `{layer_name}` gradient shape `{ty}` not mapped directly; convert to solid fill/stroke"
            )),
            _ => {}
        }
    }

    if path_commands.is_empty() {
        return;
    }

    let path_json = json!({
        "commands": path_commands,
        "fill_rule": fill_rule,
    });

    match (fill_color, stroke_info) {
        (Some(fc), Some((sc, st))) => {
            if fc == sc {
                let mut shape = json!({
                    "source": {"type": "inline", "path": path_json},
                    "fill": true,
                    "stroke": st,
                });
                let rkeys = attach_reveal(&mut shape, reveal);
                out.push(EmittedShape {
                    shape,
                    color: fc,
                    reveal_keyframes: rkeys,
                });
            } else {
                // Separate fill and stroke native vector layers so distinct colors remain exact.
                out.push(EmittedShape {
                    shape: json!({
                        "source": {"type": "inline", "path": path_json.clone()},
                        "fill": true,
                    }),
                    color: fc,
                    reveal_keyframes: 0,
                });
                let mut stroke_shape = json!({
                    "source": {"type": "inline", "path": path_json},
                    "fill": false,
                    "stroke": st,
                });
                let rkeys = attach_reveal(&mut stroke_shape, reveal);
                out.push(EmittedShape {
                    shape: stroke_shape,
                    color: sc,
                    reveal_keyframes: rkeys,
                });
            }
        }
        (Some(fc), None) => {
            let mut shape = json!({
                "source": {"type": "inline", "path": path_json},
                "fill": true,
            });
            let rkeys = attach_reveal(&mut shape, reveal);
            out.push(EmittedShape {
                shape,
                color: fc,
                reveal_keyframes: rkeys,
            });
        }
        (None, Some((sc, st))) => {
            let mut shape = json!({
                "source": {"type": "inline", "path": path_json},
                "fill": false,
                "stroke": st,
            });
            let rkeys = attach_reveal(&mut shape, reveal);
            out.push(EmittedShape {
                shape,
                color: sc,
                reveal_keyframes: rkeys,
            });
        }
        (None, None) => {}
    }
}

fn attach_reveal(shape: &mut Value, reveal: Option<(Value, usize)>) -> usize {
    if let Some((rev, count)) = reveal
        && let Some(obj) = shape.as_object_mut()
    {
        obj.insert("reveal".into(), rev);
        return count;
    }
    0
}

fn extract_trim_path_reveal(
    item: &Value,
    comp_ip: f64,
    comp_duration: u64,
) -> Option<(Value, usize)> {
    let s_prop = item.get("s");
    let e_prop = item.get("e");
    let s_anim = s_prop.is_some_and(is_animated_prop);
    let e_anim = e_prop.is_some_and(is_animated_prop);

    let mut frame_set: Vec<u64> = Vec::new();
    let mut collect_frames = |prop: Option<&Value>| {
        if let Some(arr) = prop.and_then(|p| p.get("k")).and_then(Value::as_array) {
            for entry in arr {
                if let Some(t) = entry.get("t").and_then(Value::as_f64) {
                    let f = ((t - comp_ip).round().max(0.0) as u64).min(comp_duration);
                    frame_set.push(f);
                }
            }
        }
    };
    if s_anim {
        collect_frames(s_prop);
    }
    if e_anim {
        collect_frames(e_prop);
    }
    frame_set.sort_unstable();
    frame_set.dedup();

    if frame_set.is_empty() {
        let s = (s_prop.map(|v| static_scalar(v, 0.0)).unwrap_or(0.0) * 0.01).clamp(0.0, 1.0);
        let e = (e_prop.map(|v| static_scalar(v, 100.0)).unwrap_or(100.0) * 0.01).clamp(0.0, 1.0);
        let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
        if (lo - 0.0).abs() < 1e-6 && (hi - 1.0).abs() < 1e-6 {
            return None;
        }
        return Some((
            json!({
                "keyframes": [
                    {"frame": 0, "range": {"start": lo, "end": hi}, "easing": {"type": "linear"}}
                ]
            }),
            1,
        ));
    }

    let eval_at = |prop: Option<&Value>, frame: u64, default: f64| -> (f64, Value) {
        let Some(p) = prop else {
            return (default, json!({"type": "linear"}));
        };
        if !is_animated_prop(p) {
            return (static_scalar(p, default), json!({"type": "linear"}));
        }
        let Some(arr) = p.get("k").and_then(Value::as_array) else {
            return (default, json!({"type": "linear"}));
        };
        let mut pts: Vec<(u64, f64, Value)> = Vec::new();
        for entry in arr {
            if let (Some(t), Some(v)) = (
                entry.get("t").and_then(Value::as_f64),
                first_numeric_in(entry.get("s")),
            ) {
                let f = ((t - comp_ip).round().max(0.0) as u64).min(comp_duration);
                pts.push((f, v, lottie_keyframe_easing(entry)));
            }
        }
        if pts.is_empty() {
            return (default, json!({"type": "linear"}));
        }
        if frame <= pts[0].0 {
            return (pts[0].1, pts[0].2.clone());
        }
        for pair in pts.windows(2) {
            if frame == pair[0].0 {
                return (pair[0].1, pair[0].2.clone());
            }
            if frame < pair[1].0 {
                let span = (pair[1].0 - pair[0].0).max(1) as f64;
                let t = (frame - pair[0].0) as f64 / span;
                return (pair[0].1 + (pair[1].1 - pair[0].1) * t, pair[0].2.clone());
            }
        }
        let last = pts.last().unwrap();
        (last.1, last.2.clone())
    };

    let mut keyframes = Vec::with_capacity(frame_set.len());
    for f in frame_set {
        let (sv, se) = eval_at(s_prop, f, 0.0);
        let (ev, ee) = eval_at(e_prop, f, 100.0);
        let s = (sv * 0.01).clamp(0.0, 1.0);
        let e = (ev * 0.01).clamp(0.0, 1.0);
        let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
        let easing = if e_anim { ee } else { se };
        keyframes.push(json!({
            "frame": f,
            "range": {"start": lo, "end": hi},
            "easing": easing,
        }));
    }
    let count = keyframes.len();
    Some((json!({"keyframes": keyframes}), count))
}

fn lottie_bezier_to_commands(bez: &Value, offset: [f64; 2], scale: [f64; 2]) -> Vec<Value> {
    let Some(verts) = bez.get("v").and_then(Value::as_array) else {
        return Vec::new();
    };
    if verts.is_empty() {
        return Vec::new();
    }
    let in_t = bez.get("i").and_then(Value::as_array);
    let out_t = bez.get("o").and_then(Value::as_array);
    let closed = bez.get("c").and_then(Value::as_bool).unwrap_or(false);

    let pt = |arr: Option<&Vec<Value>>, idx: usize| -> [f64; 2] {
        arr.and_then(|a| a.get(idx))
            .and_then(Value::as_array)
            .filter(|p| p.len() >= 2)
            .and_then(|p| Some([p[0].as_f64()?, p[1].as_f64()?]))
            .filter(|[x, y]| x.is_finite() && y.is_finite())
            .unwrap_or([0.0, 0.0])
    };
    let map =
        |p: [f64; 2]| -> [f64; 2] { [p[0] * scale[0] + offset[0], p[1] * scale[1] + offset[1]] };

    let v0 = map(pt(Some(verts), 0));
    let mut cmds = vec![json!({"type": "move", "to": v0})];
    let seg_count = if closed {
        verts.len()
    } else {
        verts.len().saturating_sub(1)
    };
    for idx in 0..seg_count {
        let next = (idx + 1) % verts.len();
        let p0 = pt(Some(verts), idx);
        let p1 = pt(Some(verts), next);
        let o0 = pt(out_t, idx);
        let i1 = pt(in_t, next);
        let c1 = map([p0[0] + o0[0], p0[1] + o0[1]]);
        let c2 = map([p1[0] + i1[0], p1[1] + i1[1]]);
        let to = map(p1);
        if o0 == [0.0, 0.0] && i1 == [0.0, 0.0] {
            cmds.push(json!({"type": "line", "to": to}));
        } else {
            cmds.push(json!({"type": "cubic", "control1": c1, "control2": c2, "to": to}));
        }
    }
    if closed {
        cmds.push(json!({"type": "close"}));
    }
    cmds
}

fn ellipse_commands(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<Value> {
    let kx = KAPPA * rx;
    let ky = KAPPA * ry;
    vec![
        json!({"type": "move", "to": [cx, cy - ry]}),
        json!({"type": "cubic", "control1": [cx + kx, cy - ry], "control2": [cx + rx, cy - ky], "to": [cx + rx, cy]}),
        json!({"type": "cubic", "control1": [cx + rx, cy + ky], "control2": [cx + kx, cy + ry], "to": [cx, cy + ry]}),
        json!({"type": "cubic", "control1": [cx - kx, cy + ry], "control2": [cx - rx, cy + ky], "to": [cx - rx, cy]}),
        json!({"type": "cubic", "control1": [cx - rx, cy - ky], "control2": [cx - kx, cy - ry], "to": [cx, cy - ry]}),
        json!({"type": "close"}),
    ]
}

fn rounded_rect_commands(cx: f64, cy: f64, w: f64, h: f64, r: f64) -> Vec<Value> {
    let hw = w * 0.5;
    let hh = h * 0.5;
    let rad = r.clamp(0.0, hw.min(hh));
    let x0 = cx - hw;
    let y0 = cy - hh;
    let x1 = cx + hw;
    let y1 = cy + hh;
    if rad <= 1e-4 {
        return vec![
            json!({"type": "move", "to": [x0, y0]}),
            json!({"type": "line", "to": [x1, y0]}),
            json!({"type": "line", "to": [x1, y1]}),
            json!({"type": "line", "to": [x0, y1]}),
            json!({"type": "close"}),
        ];
    }
    let k = rad * (1.0 - KAPPA);
    vec![
        json!({"type": "move", "to": [x0 + rad, y0]}),
        json!({"type": "line", "to": [x1 - rad, y0]}),
        json!({"type": "cubic", "control1": [x1 - k, y0], "control2": [x1, y0 + k], "to": [x1, y0 + rad]}),
        json!({"type": "line", "to": [x1, y1 - rad]}),
        json!({"type": "cubic", "control1": [x1, y1 - k], "control2": [x1 - k, y1], "to": [x1 - rad, y1]}),
        json!({"type": "line", "to": [x0 + rad, y1]}),
        json!({"type": "cubic", "control1": [x0 + k, y1], "control2": [x0, y1 - k], "to": [x0, y1 - rad]}),
        json!({"type": "line", "to": [x0, y0 + rad]}),
        json!({"type": "cubic", "control1": [x0, y0 + k], "control2": [x0 + k, y0], "to": [x0 + rad, y0]}),
        json!({"type": "close"}),
    ]
}

fn extract_first_mask(
    lobj: &Map<String, Value>,
    warnings: &mut Vec<String>,
    layer_name: &str,
) -> Option<Value> {
    let masks = lobj.get("masksProperties").and_then(Value::as_array)?;
    if masks.len() > 1 {
        warnings.push(format!(
            "layer `{layer_name}` defines {} masks; only the first active mask is imported",
            masks.len()
        ));
    }
    for m in masks {
        let mode = m.get("mode").and_then(Value::as_str).unwrap_or("a");
        if mode == "n" {
            continue;
        }
        let invert = m.get("inv").and_then(Value::as_bool).unwrap_or(false) || mode == "s";
        let Some(pt) = m.get("pt") else {
            continue;
        };
        let bez = if is_animated_prop(pt) {
            pt.get("k")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|k| k.get("s"))
                .and_then(|s| if s.is_array() { s.get(0) } else { Some(s) })
        } else {
            pt.get("k")
        };
        let Some(bez) = bez else {
            continue;
        };
        let cmds = lottie_bezier_to_commands(bez, [0.0, 0.0], [1.0, 1.0]);
        if cmds.is_empty() {
            continue;
        }
        return Some(json!({
            "content": {
                "type": "vector",
                "shape": {
                    "source": {
                        "type": "inline",
                        "path": {
                            "commands": cmds,
                            "fill_rule": "non_zero"
                        }
                    },
                    "fill": true
                }
            },
            "invert": invert
        }));
    }
    None
}

fn extract_lottie_color(prop: Option<&Value>) -> [f32; 4] {
    let source = prop.and_then(|p| {
        if is_animated_prop(p) {
            p.get("k")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|k| k.get("s"))
        } else {
            p.get("k")
        }
    });
    let Some(arr) = source.and_then(Value::as_array) else {
        return [1.0, 1.0, 1.0, 1.0];
    };
    let mut c = [0.0_f64; 4];
    c[3] = 1.0;
    for (i, slot) in c.iter_mut().enumerate() {
        if let Some(v) = arr.get(i).and_then(Value::as_f64)
            && v.is_finite()
        {
            *slot = v;
        }
    }
    // Some legacy Lottie exporters write 0..255 RGB channels instead of 0..1.
    let scale = if c[0] > 1.0 || c[1] > 1.0 || c[2] > 1.0 {
        1.0 / 255.0
    } else {
        1.0
    };
    [
        (c[0] * scale).clamp(0.0, 1.0) as f32,
        (c[1] * scale).clamp(0.0, 1.0) as f32,
        (c[2] * scale).clamp(0.0, 1.0) as f32,
        c[3].clamp(0.0, 1.0) as f32,
    ]
}

fn parse_hex_rgba(hex: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let trimmed = hex.trim().trim_start_matches('#');
    let parse_byte =
        |s: &str| -> Result<f32, Box<dyn Error>> { Ok(u8::from_str_radix(s, 16)? as f32 / 255.0) };
    match trimmed.len() {
        6 => Ok([
            parse_byte(&trimmed[0..2])?,
            parse_byte(&trimmed[2..4])?,
            parse_byte(&trimmed[4..6])?,
            1.0,
        ]),
        8 => Ok([
            parse_byte(&trimmed[0..2])?,
            parse_byte(&trimmed[2..4])?,
            parse_byte(&trimmed[4..6])?,
            parse_byte(&trimmed[6..8])?,
        ]),
        _ => Err(format!("invalid hex color `{hex}`; expected #RRGGBB or #RRGGBBAA").into()),
    }
}

fn rational_fps(fr: f64) -> (u32, u32) {
    if (fr - 23.976).abs() < 0.01 {
        return (24_000, 1_001);
    }
    if (fr - 29.97).abs() < 0.01 {
        return (30_000, 1_001);
    }
    if (fr - 59.94).abs() < 0.01 {
        return (60_000, 1_001);
    }
    let rounded = fr.round();
    if (fr - rounded).abs() < 1e-4 {
        return (rounded.clamp(1.0, 240.0) as u32, 1);
    }
    let num = (fr * 1000.0).round().clamp(1000.0, 240_000.0) as u32;
    (num, 1_000)
}

fn sanitize_id(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if out.is_empty() {
        out.push_str("layer");
    }
    out
}

fn unique_id(base: &str, fallback_idx: usize, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    for n in 1..10_000 {
        let candidate = format!("{base}-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    let fallback = format!("layer-{fallback_idx}");
    used.insert(fallback.clone());
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_shape_keyframes_trim_path_solid_precomp_and_mask_into_valid_scene() {
        let lottie = json!({
            "v": "5.12.2",
            "fr": 30,
            "ip": 0,
            "op": 60,
            "w": 640,
            "h": 360,
            "nm": "demo-lottie",
            "assets": [{
                "id": "comp_0",
                "w": 200,
                "h": 200,
                "layers": [{
                    "ind": 1,
                    "ty": 1,
                    "nm": "inner-solid",
                    "sc": "#ff5500",
                    "sw": 120,
                    "sh": 80,
                    "ip": 0,
                    "op": 60,
                    "ks": {
                        "p": {"a": 0, "k": [100, 100]},
                        "a": {"a": 0, "k": [60, 40]},
                        "s": {"a": 0, "k": [100, 100]},
                        "r": {"a": 0, "k": 0},
                        "o": {"a": 0, "k": 100}
                    }
                }]
            }],
            "layers": [
                {
                    "ind": 1,
                    "ty": 4,
                    "nm": "animated-circle",
                    "parent": 2,
                    "ip": 0,
                    "op": 60,
                    "ks": {
                        "a": {"a": 0, "k": [0, 0]},
                        "p": {
                            "a": 1,
                            "k": [
                                {"t": 0, "s": [100, 120], "o": {"x": [0.25], "y": [0.1]}, "i": {"x": [0.25], "y": [1.0]}},
                                {"t": 30, "s": [300, 180]}
                            ]
                        },
                        "s": {"a": 0, "k": [100, 100]},
                        "r": {"a": 0, "k": 0},
                        "o": {"a": 0, "k": 100}
                    },
                    "shapes": [{
                        "ty": "gr",
                        "it": [
                            {"ty": "el", "p": {"a": 0, "k": [0, 0]}, "s": {"a": 0, "k": [80, 80]}},
                            {"ty": "fl", "c": {"a": 0, "k": [0.2, 0.6, 0.9, 1.0]}, "o": {"a": 0, "k": 100}},
                            {"ty": "st", "c": {"a": 0, "k": [1.0, 1.0, 1.0, 1.0]}, "w": {"a": 0, "k": 4}, "o": {"a": 0, "k": 100}, "lc": 2, "lj": 2},
                            {"ty": "tm", "s": {"a": 0, "k": 0}, "e": {"a": 1, "k": [{"t": 0, "s": [0]}, {"t": 30, "s": [100]}]}}
                        ]
                    }],
                    "masksProperties": [{
                        "mode": "a",
                        "inv": false,
                        "pt": {"a": 0, "k": {
                            "c": true,
                            "v": [[0, 0], [640, 0], [640, 360], [0, 360]],
                            "i": [[0, 0], [0, 0], [0, 0], [0, 0]],
                            "o": [[0, 0], [0, 0], [0, 0], [0, 0]]
                        }}
                    }]
                },
                {
                    "ind": 2,
                    "ty": 3,
                    "nm": "parent-null",
                    "ip": 0,
                    "op": 60,
                    "ks": {
                        "p": {"a": 0, "k": [20, 10]},
                        "a": {"a": 0, "k": [0, 0]},
                        "s": {"a": 0, "k": [100, 100]},
                        "r": {"a": 0, "k": 0},
                        "o": {"a": 0, "k": 100}
                    }
                },
                {
                    "ind": 3,
                    "ty": 0,
                    "nm": "badge-precomp",
                    "refId": "comp_0",
                    "ip": 0,
                    "op": 60,
                    "ks": {
                        "p": {"a": 0, "k": [50, 50]},
                        "a": {"a": 0, "k": [0, 0]},
                        "s": {"a": 0, "k": [100, 100]},
                        "r": {"a": 0, "k": 0},
                        "o": {"a": 0, "k": 100}
                    }
                }
            ]
        });

        let bytes = serde_json::to_vec(&lottie).unwrap();
        let report = import_lottie_bytes(&bytes, [0.05, 0.05, 0.08, 1.0]).unwrap();
        assert_eq!(report.width, 640);
        assert_eq!(report.height, 360);
        assert_eq!(report.duration_frames, 60);
        assert_eq!(report.compositions, 1);
        assert!(report.root_layers >= 3);

        // Ensure the emitted scene passes strict rve-scene parsing & validation.
        let serialized = serde_json::to_vec(&report.scene).unwrap();
        let scene = rve_scene::parse_scene_bytes(&serialized).unwrap();
        assert!(scene.validate().is_ok(), "{:?}", scene.validate());
    }
}
