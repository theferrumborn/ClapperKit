//! Limited, fail-closed EffectCraft schema-2 composition importer.
//! Wire structure and tick rate are based on EffectCraft commit d6c9ad664342c19e1ed473b4356292647117be62.

use rve_scene::Scene;
use serde_json::{Value, json};

const TICKS_PER_SECOND: u128 = 254_016_000_000;
const MAX_INPUT: usize = 16 * 1024 * 1024;

fn object<'a>(v: &'a Value, what: &str) -> Result<&'a serde_json::Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} must be an object"))
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value, String> {
    object(v, "value")?
        .get(key)
        .ok_or_else(|| format!("missing {key}"))
}
fn u64_field(v: &Value, key: &str) -> Result<u64, String> {
    field(v, key)?
        .as_u64()
        .ok_or_else(|| format!("{key} must be a nonnegative integer"))
}
fn only(v: &Value, keys: &[&str], what: &str) -> Result<(), String> {
    for key in object(v, what)?.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("unsupported {what} field {key}"));
        }
    }
    Ok(())
}
fn value_is(v: &Value, key: &str, expected: Value) -> Result<(), String> {
    if let Some(actual) = object(v, "value")?.get(key)
        && actual != &expected
    {
        return Err(format!("unsupported {key}"));
    }
    Ok(())
}
fn exact_frame(ticks: u64, num: u64, den: u64) -> Result<u64, String> {
    let numerator = u128::from(ticks) * u128::from(num);
    let divisor = TICKS_PER_SECOND * u128::from(den);
    if divisor == 0 || numerator % divisor != 0 {
        return Err("EffectCraft time is not on a frame boundary".into());
    }
    u64::try_from(numerator / divisor)
        .map_err(|_| "EffectCraft time exceeds scene frame range".into())
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    field(v, key)?
        .as_array()
        .ok_or_else(|| format!("{key} must be an array"))
}
fn vector(v: &Value, kind: &str) -> Result<[f64; 3], String> {
    only(v, &["t", "v"], "property value")?;
    if field(v, "t")?.as_str() != Some(kind) {
        return Err(format!("expected {kind} value"));
    }
    let values = array(v, "v")?;
    if values.len() != 3 {
        return Err("expected three components".into());
    }
    let get = |i: usize| {
        values[i]
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| "nonfinite vector".to_string())
    };
    Ok([get(0)?, get(1)?, get(2)?])
}

// A static shape property must have no animation or expression before it is lowered.
fn static_shape_value(prop: &Value) -> Result<&Value, String> {
    only(
        prop,
        &[
            "node",
            "uid",
            "match",
            "name",
            "value",
            "keys",
            "expr",
            "ui",
            "spatial",
            "hold_only",
            "three_d_only",
            "two_d_only",
            "shown_dims",
            "static_only",
        ],
        "shape property",
    )?;
    if field(prop, "node")?.as_str() != Some("Prop") {
        return Err("invalid shape property".into());
    }
    if prop
        .get("keys")
        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        || prop.get("expr").is_some_and(|v| !v.is_null())
    {
        return Err("animated or expression-driven shape is unsupported".into());
    }
    field(prop, "value")
}

fn static_shape_props<'a>(
    group: &'a Value,
    expected_kind: &str,
) -> Result<std::collections::BTreeMap<&'a str, &'a Value>, String> {
    only(
        group,
        &[
            "node", "uid", "match", "name", "kind", "enabled", "label", "children",
        ],
        "shape group",
    )?;
    if field(group, "node")?.as_str() != Some("Group") {
        return Err("invalid shape group".into());
    }
    value_is(group, "enabled", json!(true))?;
    value_is(group, "kind", json!({"kind":expected_kind}))?;
    let mut result = std::collections::BTreeMap::new();
    for prop in array(group, "children")? {
        let name = field(prop, "match")?
            .as_str()
            .ok_or("invalid shape property name")?;
        if result.insert(name, static_shape_value(prop)?).is_some() {
            return Err("duplicate shape property".into());
        }
    }
    Ok(result)
}

fn shape_number(value: &Value, kind: &str) -> Result<f64, String> {
    only(value, &["t", "v"], "shape value")?;
    if field(value, "t")?.as_str() != Some(kind) {
        return Err(format!("expected shape {kind}"));
    }
    field(value, "v")?
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "invalid shape number".into())
}

fn shape_vec2(value: &Value) -> Result<[f64; 2], String> {
    only(value, &["t", "v"], "shape value")?;
    if field(value, "t")?.as_str() != Some("Vec2") {
        return Err("expected shape Vec2".into());
    }
    let values = array(value, "v")?;
    if values.len() != 2 {
        return Err("expected two shape coordinates".into());
    }
    let get = |i: usize| {
        values[i]
            .as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| "invalid shape coordinate".to_string())
    };
    Ok([get(0)?, get(1)?])
}

// Nested single-child groups are folded only when their linear transform is identity.
type ShapeGeometry = (f64, f64, f64, [f64; 4], [f64; 2]);

fn static_shape_rect(contents: &Value) -> Result<ShapeGeometry, String> {
    let mut contents = contents;
    let mut offset = [0.0_f64; 2];
    let mut group_opacity = 1.0_f64;
    let mut depth = 0;
    loop {
        only(
            contents,
            &[
                "node", "uid", "match", "name", "kind", "enabled", "label", "children",
            ],
            "contents",
        )?;
        value_is(contents, "kind", json!({"kind":"Plain"}))?;
        value_is(contents, "enabled", json!(true))?;
        let children = array(contents, "children")?;
        if children.len() != 1 || field(&children[0], "match")?.as_str() != Some("group") {
            break;
        }
        if depth >= 64 {
            return Err("shape group nesting exceeds supported depth".into());
        }
        depth += 1;
        let group = &children[0];
        only(
            group,
            &[
                "node", "uid", "match", "name", "kind", "enabled", "label", "children",
            ],
            "shape group",
        )?;
        if field(group, "node")?.as_str() != Some("Group") {
            return Err("invalid shape group".into());
        }
        if field(group, "kind")? != &json!({"kind":"Indexed"}) {
            return Err("unsupported shape group kind".into());
        }
        value_is(group, "enabled", json!(true))?;
        let parts = array(group, "children")?;
        if parts.len() != 3
            || field(&parts[0], "match")?.as_str() != Some("blend")
            || field(&parts[1], "match")?.as_str() != Some("contents")
            || field(&parts[2], "match")?.as_str() != Some("transform")
        {
            return Err("unsupported shape group structure".into());
        }
        if shape_number(static_shape_value(&parts[0])?, "Enum")? != 0.0 {
            return Err("unsupported shape group blend".into());
        }
        let transform = static_shape_props(&parts[2], "Plain")?;
        if transform.len() != 7
            || transform.keys().any(|key| {
                ![
                    "anchor", "position", "scale", "skew", "skewAxis", "rotation", "opacity",
                ]
                .contains(key)
            })
        {
            return Err("unsupported shape group transform".into());
        }
        let anchor = shape_vec2(transform.get("anchor").ok_or("missing group anchor")?)?;
        let position = shape_vec2(transform.get("position").ok_or("missing group position")?)?;
        let scale = shape_vec2(transform.get("scale").ok_or("missing group scale")?)?;
        let skew = shape_number(transform.get("skew").ok_or("missing group skew")?, "Scalar")?;
        let _axis = shape_number(
            transform.get("skewAxis").ok_or("missing group skew axis")?,
            "Scalar",
        )?;
        let rotation = shape_number(
            transform.get("rotation").ok_or("missing group rotation")?,
            "Scalar",
        )?;
        let opacity = shape_number(
            transform.get("opacity").ok_or("missing group opacity")?,
            "Scalar",
        )? / 100.0;
        if scale != [100.0, 100.0]
            || skew != 0.0
            || rotation != 0.0
            || !(0.0..=1.0).contains(&opacity)
        {
            return Err(
                "shape group scale, skew or rotation is unsupported, or opacity is invalid".into(),
            );
        }
        // With no rotation, scale or skew, nested group translations add in layer space.
        offset[0] += position[0] - anchor[0];
        offset[1] += position[1] - anchor[1];
        group_opacity *= opacity;
        if offset.iter().any(|v| !v.is_finite()) {
            return Err("shape group translation exceeds bounds".into());
        }
        contents = &parts[1];
    }
    let children = array(contents, "children")?;
    let shape_type = field(children.first().ok_or("missing shape")?, "match")?
        .as_str()
        .ok_or("invalid shape type")?;
    if children.len() != 2
        || !matches!(shape_type, "rect" | "ellipse")
        || field(&children[1], "match")?.as_str() != Some("fill")
    {
        return Err("only one rectangle or circular ellipse followed by one fill, optionally inside single-child groups, is supported".into());
    }
    let rect = static_shape_props(&children[0], "Indexed")?;
    if shape_type == "ellipse"
        && rect
            .keys()
            .any(|k| !["direction", "size", "position"].contains(k))
    {
        return Err("unsupported ellipse property".into());
    }
    if shape_type == "rect"
        && rect.keys().any(|k| {
            ![
                "direction",
                "size",
                "position",
                "roundness",
                "perCorner",
                "topLeftRoundness",
                "topRightRoundness",
                "bottomRightRoundness",
                "bottomLeftRoundness",
            ]
            .contains(k)
        })
    {
        return Err("unsupported rectangle property".into());
    }
    if let Some(value) = rect.get("perCorner")
        && **value != json!({"t":"Bool","v":false})
    {
        return Err("per-corner roundness is unsupported".into());
    }
    let size = shape_vec2(rect.get("size").ok_or("missing rectangle size")?)?;
    let position = shape_vec2(rect.get("position").ok_or("missing rectangle position")?)?;
    let (width, height) = (size[0].abs(), size[1].abs());
    if width == 0.0 || height == 0.0 {
        return Err("zero-size shape rectangle is unsupported".into());
    }
    // A negative sentinel selects centered native circle geometry without changing rectangle radii.
    let radius = if shape_type == "ellipse" {
        if width != height {
            return Err("non-circular ellipses are unsupported".into());
        }
        -1.0
    } else {
        shape_number(rect.get("roundness").ok_or("missing roundness")?, "Scalar")?
            .clamp(0.0, width.min(height) / 2.0)
    };
    let fill = static_shape_props(&children[1], "Indexed")?;
    if fill
        .keys()
        .any(|k| !["blend", "composite", "rule", "color", "opacity"].contains(k))
    {
        return Err("unsupported fill property".into());
    }
    for name in ["blend", "composite", "rule"] {
        if let Some(value) = fill.get(name)
            && shape_number(value, "Enum")? != 0.0
        {
            return Err(format!("unsupported fill {name}"));
        }
    }
    let color = fill.get("color").ok_or("missing fill color")?;
    only(color, &["t", "v"], "shape color")?;
    if field(color, "t")?.as_str() != Some("Color") {
        return Err("expected shape color".into());
    }
    let values = array(color, "v")?;
    if values.len() != 4 {
        return Err("shape color requires four channels".into());
    }
    let channel = |i: usize| {
        values[i]
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
            .ok_or_else(|| "invalid shape color".to_string())
    };
    let opacity =
        shape_number(fill.get("opacity").ok_or("missing fill opacity")?, "Scalar")? / 100.0;
    if !(0.0..=1.0).contains(&opacity) {
        return Err("invalid fill opacity".into());
    }
    // EffectCraft's fill replaces the stored color alpha with fill opacity.
    let origin = if radius < 0.0 {
        [position[0] + offset[0], position[1] + offset[1]]
    } else {
        [
            position[0] - width / 2.0 + offset[0],
            position[1] - height / 2.0 + offset[1],
        ]
    };
    Ok((
        width,
        height,
        radius,
        [
            channel(0)?,
            channel(1)?,
            channel(2)?,
            opacity * group_opacity,
        ],
        origin,
    ))
}
fn scalar(v: &Value) -> Result<f64, String> {
    only(v, &["t", "v"], "property value")?;
    if field(v, "t")?.as_str() != Some("Scalar") {
        return Err("expected scalar value".into());
    }
    field(v, "v")?
        .as_f64()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "nonfinite scalar".to_string())
}

// EffectCraft falls back to a zero-speed, one-sixth-influence ease for missing sides.
fn temporal_ease(key: &Value, side: &str) -> Result<(f64, f64), String> {
    let Some(eases) = key.get(side) else {
        return Ok((0.0, 1.0 / 6.0));
    };
    let eases = eases.as_array().ok_or_else(|| format!("invalid {side}"))?;
    let Some(ease) = eases.first() else {
        return Ok((0.0, 1.0 / 6.0));
    };
    only(ease, &["speed", "influence"], "temporal ease")?;
    let speed = field(ease, "speed")?
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or("invalid ease speed")?;
    let influence = field(ease, "influence")?
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or("invalid ease influence")?;
    Ok((speed, influence.clamp(0.0, 1.0)))
}

// Convert scalar keys whose exact layer-local times map to integral frames.
// Explicit temporal Bézier handles lower to the native evaluator.
fn scalar_track(
    keys: &[Value],
    property: &str,
    layer_start: i64,
    num: u64,
    den: u64,
    divisor: f64,
) -> Result<Value, String> {
    let mut result = Vec::with_capacity(keys.len());
    let mut previous = None;
    for (index, key) in keys.iter().enumerate() {
        only(
            key,
            &[
                "time",
                "value",
                "in_interp",
                "out_interp",
                "in_ease",
                "out_ease",
                "continuous",
                "auto_bezier",
                "spatial_in",
                "spatial_out",
                "spatial_auto",
                "spatial_continuous",
                "roving",
                "label",
                "muted",
            ],
            "keyframe",
        )?;
        for flag in ["auto_bezier", "roving", "muted"] {
            value_is(key, flag, json!(false))?;
        }
        let interp = |name: &str| -> Result<&str, String> {
            match key.get(name) {
                None => Ok("Linear"),
                Some(value) => value.as_str().ok_or_else(|| format!("invalid {name}")),
            }
        };
        let incoming = interp("in_interp")?;
        let outgoing = interp("out_interp")?;
        if !matches!(incoming, "Linear" | "Hold" | "Bezier")
            || !matches!(outgoing, "Linear" | "Hold" | "Bezier")
        {
            return Err("unsupported scalar key interpolation".into());
        }
        let tick = field(key, "time")?
            .as_i64()
            .ok_or("invalid keyframe time")?;
        let comp_tick = i128::from(layer_start) + i128::from(tick);
        let comp_tick =
            u64::try_from(comp_tick).map_err(|_| "keyframe is before composition start")?;
        let frame = exact_frame(comp_tick, num, den)?;
        if previous.is_some_and(|value| frame <= value) {
            return Err("keyframes must have strictly increasing frames".into());
        }
        previous = Some(frame);
        let value = scalar(field(key, "value")?)? / divisor;
        if property == "opacity" && !(0.0..=1.0).contains(&value) {
            return Err("opacity key must be between 0 and 100".into());
        }
        let easing = if outgoing == "Hold" {
            json!({"type":"step"})
        } else if let Some(next) = keys.get(index + 1) {
            let next_in = match next.get("in_interp") {
                None => "Linear",
                Some(v) => v.as_str().ok_or("invalid in_interp")?,
            };
            if !matches!(next_in, "Linear" | "Hold" | "Bezier") {
                return Err("unsupported scalar key interpolation".into());
            }
            if outgoing == "Bezier" || next_in == "Bezier" {
                let next_tick = field(next, "time")?
                    .as_i64()
                    .ok_or("invalid keyframe time")?;
                let delta_ticks = i128::from(next_tick) - i128::from(tick);
                if delta_ticks <= 0 {
                    return Err("keyframes must have strictly increasing times".into());
                }
                let duration = delta_ticks as f64 / TICKS_PER_SECOND as f64;
                let raw_start = scalar(field(key, "value")?)?;
                let raw_end = scalar(field(next, "value")?)?;
                let delta = raw_end - raw_start;
                if !duration.is_finite() || !delta.is_finite() {
                    return Err("temporal Bézier segment exceeds numerical bounds".into());
                }
                let (out_speed, out_inf) = if outgoing == "Bezier" {
                    temporal_ease(key, "out_ease")?
                } else {
                    (0.0, 1.0 / 6.0)
                };
                let (in_speed, in_inf) = if next_in == "Bezier" {
                    temporal_ease(next, "in_ease")?
                } else {
                    (0.0, 1.0 / 6.0)
                };
                let (x1, x2) = (out_inf, 1.0 - in_inf);
                let (out_delta, in_delta) =
                    (out_speed * out_inf * duration, in_speed * in_inf * duration);
                if !out_delta.is_finite() || !in_delta.is_finite() {
                    return Err("temporal Bézier handle exceeds numerical bounds".into());
                }
                // Equal endpoints cannot represent a nonconstant excursion in RVE's normalized track.
                if delta == 0.0 && (out_delta != 0.0 || in_delta != 0.0) {
                    return Err("flat temporal Bézier with nonzero handles is unsupported".into());
                }
                let y1 = if outgoing != "Bezier" {
                    x1
                } else if delta == 0.0 {
                    0.0
                } else {
                    out_delta / delta
                };
                let y2 = if next_in != "Bezier" {
                    x2
                } else if delta == 0.0 {
                    1.0
                } else {
                    1.0 - in_delta / delta
                };
                if !y1.is_finite() || !y2.is_finite() {
                    return Err("temporal Bézier controls exceed numerical bounds".into());
                }
                json!({"type":"cubic_bezier","x1":x1,"y1":y1,"x2":x2,"y2":y2})
            } else {
                json!({"type":"linear"})
            }
        } else {
            json!({"type":"linear"})
        };
        result.push(json!({"frame":frame,"value":value,"easing":easing}));
    }
    Ok(json!({"property":property,"keyframes":result}))
}

// Rate and layer offset together define the source composition clock.
struct TrackClock {
    layer_start: i64,
    num: u64,
    den: u64,
}

// Convert straight Vec3 paths only; curved spatial paths require native motion-path mapping.
fn vector_tracks(
    keys: &[Value],
    properties: [&str; 2],
    clock: TrackClock,
    divisor: f64,
    offset: [f64; 2],
    expected_z: f64,
    spatial: bool,
) -> Result<[Value; 2], String> {
    let mut x = Vec::with_capacity(keys.len());
    let mut y = Vec::with_capacity(keys.len());
    let mut previous = None;
    for key in keys {
        only(
            key,
            &[
                "time",
                "value",
                "in_interp",
                "out_interp",
                "in_ease",
                "out_ease",
                "continuous",
                "auto_bezier",
                "spatial_in",
                "spatial_out",
                "spatial_auto",
                "spatial_continuous",
                "roving",
                "label",
                "muted",
            ],
            "keyframe",
        )?;
        for flag in ["auto_bezier", "roving", "muted"] {
            value_is(key, flag, json!(false))?;
        }
        let interp = |name: &str| -> Result<&str, String> {
            match key.get(name) {
                None => Ok("Linear"),
                Some(value) => value.as_str().ok_or_else(|| format!("invalid {name}")),
            }
        };
        let (incoming, outgoing) = (interp("in_interp")?, interp("out_interp")?);
        if !matches!(incoming, "Linear" | "Hold") || !matches!(outgoing, "Linear" | "Hold") {
            return Err("only linear and hold vector keys are supported".into());
        }
        if spatial {
            // Auto tangents for two keys lie on the chord; longer paths can curve.
            let auto = match key.get("spatial_auto") {
                None => true,
                Some(v) => v.as_bool().ok_or("invalid spatial_auto")?,
            };
            if auto && keys.len() > 2 {
                return Err(
                    "automatic spatial paths with more than two keys are unsupported".into(),
                );
            }
            if !auto {
                for tangent in ["spatial_in", "spatial_out"] {
                    if let Some(value) = key.get(tangent)
                        && value != &json!([0.0, 0.0, 0.0])
                    {
                        return Err("nonzero spatial tangents are unsupported".into());
                    }
                }
            }
        }
        let tick = field(key, "time")?
            .as_i64()
            .ok_or("invalid keyframe time")?;
        let comp_tick = u64::try_from(i128::from(clock.layer_start) + i128::from(tick))
            .map_err(|_| "keyframe is before composition start")?;
        let frame = exact_frame(comp_tick, clock.num, clock.den)?;
        if previous.is_some_and(|value| frame <= value) {
            return Err("keyframes must have strictly increasing frames".into());
        }
        previous = Some(frame);
        let value = vector(field(key, "value")?, "Vec3")?;
        if value[2] != expected_z {
            return Err("animated Z component is unsupported".into());
        }
        let a = value[0] / divisor + offset[0];
        let b = value[1] / divisor + offset[1];
        if !a.is_finite() || !b.is_finite() {
            return Err("vector key exceeds numerical bounds".into());
        }
        let easing = if outgoing == "Hold" { "step" } else { "linear" };
        x.push(json!({"frame":frame,"value":a,"easing":{"type":easing}}));
        y.push(json!({"frame":frame,"value":b,"easing":{"type":easing}}));
    }
    Ok([
        json!({"property":properties[0],"keyframes":x}),
        json!({"property":properties[1],"keyframes":y}),
    ])
}

/// Import one explicitly selected schema-2 composition as a validated native scene.
/// Import supported 2D solid, PNG footage and bounded rectangle-shape layers.
pub fn import_ecproj(input: &[u8], composition_id: u64) -> Result<Scene, String> {
    if input.len() > MAX_INPUT {
        return Err("EffectCraft document exceeds 16 MiB".into());
    }
    let root: Value =
        rve_scene::parse_exact_typed_json(input, MAX_INPUT as u64).map_err(|e| e.to_string())?;
    only(
        &root,
        &[
            "schema",
            "settings",
            "items",
            "next_id",
            "render_queue",
            "render_templates",
            "render_prefs",
        ],
        "project",
    )?;
    if u64_field(&root, "schema")? != 2 {
        return Err("only EffectCraft schema 2 is supported".into());
    }
    let settings = field(&root, "settings")?;
    only(
        settings,
        &[
            "bit_depth",
            "linearize",
            "working_space",
            "blend_linear",
            "time_display",
            "frame_start",
            "audio_sample_rate",
            "gpu_acceleration",
            "comment",
            "color_engine",
            "hdr",
            "output_space",
            "working_gamma",
        ],
        "project settings",
    )?;
    for (key, expected) in [
        ("bit_depth", json!("Bpc8")),
        ("linearize", json!(false)),
        ("working_space", Value::Null),
        ("blend_linear", json!(false)),
        ("output_space", Value::Null),
        ("color_engine", json!("Adobe")),
        ("hdr", json!("Clip")),
        ("working_gamma", json!(2.2)),
    ] {
        value_is(settings, key, expected)?;
    }
    let items = object(field(&root, "items")?, "items")?;
    let item = items
        .get(&composition_id.to_string())
        .ok_or("EffectCraft composition id not found")?;
    only(
        item,
        &["id", "name", "label", "comment", "parent", "kind", "proxy"],
        "item",
    )?;
    if u64_field(item, "id")? != composition_id {
        return Err("composition id does not match item key".into());
    }
    value_is(item, "proxy", Value::Null)?;
    let comp = field(item, "kind")?;
    if field(comp, "type")?.as_str() != Some("Comp") {
        return Err("selected item is not a composition".into());
    }
    only(
        comp,
        &[
            "type",
            "width",
            "height",
            "pixel_aspect",
            "frame_rate",
            "duration",
            "display_start",
            "background",
            "work_area",
            "layers",
            "markers",
            "shutter_angle",
            "shutter_phase",
            "motion_blur_samples",
            "motion_blur_adaptive_limit",
            "renderer",
            "hide_shy",
            "enable_motion_blur",
            "enable_frame_blending",
            "draft_3d",
            "preserve_frame_rate",
            "preserve_resolution",
            "poster_time",
            "global_light",
            "guides",
            "essential",
            "resolution",
        ],
        "composition",
    )?;
    value_is(comp, "pixel_aspect", json!(1.0))?;
    value_is(comp, "renderer", json!("Classic3D"))?;
    value_is(comp, "essential", Value::Null)?;
    let rate = field(comp, "frame_rate")?;
    only(rate, &["num", "den"], "frame rate")?;
    let (num, den) = (u64_field(rate, "num")?, u64_field(rate, "den")?);
    let duration = exact_frame(u64_field(comp, "duration")?, num, den)?;
    let bg = array(comp, "background")?;
    if bg.len() != 3 {
        return Err("composition background must have three channels".into());
    }
    let layers = array(comp, "layers")?;
    if layers.len() > 4096 {
        return Err("too many EffectCraft layers".into());
    }
    let mut output = Vec::with_capacity(layers.len());
    let mut assets = std::collections::BTreeMap::<String, rve_scene::Asset>::new();
    for layer in layers.iter().rev() {
        only(
            layer,
            &[
                "id",
                "name",
                "name_follows_text",
                "source",
                "label",
                "comment",
                "start_time",
                "in_point",
                "out_point",
                "stretch",
                "switches",
                "blend_mode",
                "preserve_transparency",
                "track_matte",
                "parent",
                "markers",
                "markers_locked",
                "auto_orient",
                "environment",
                "environment_background",
                "props",
            ],
            "layer",
        )?;
        for (key, expected) in [
            ("stretch", json!(100.0)),
            ("blend_mode", json!("Normal")),
            ("preserve_transparency", json!(false)),
            ("track_matte", Value::Null),
            ("parent", Value::Null),
            ("auto_orient", json!("Off")),
            ("environment", json!(false)),
            ("environment_background", json!(false)),
        ] {
            value_is(layer, key, expected)?;
        }
        let switches = field(layer, "switches")?;
        only(
            switches,
            &[
                "video",
                "audio",
                "solo",
                "locked",
                "shy",
                "collapse",
                "quality",
                "sampling",
                "effects",
                "frame_blend",
                "motion_blur",
                "adjustment",
                "three_d",
                "guide",
            ],
            "switches",
        )?;
        for (key, expected) in [
            ("video", json!(true)),
            ("solo", json!(false)),
            ("collapse", json!(false)),
            ("quality", json!("Best")),
            ("sampling", json!("Bilinear")),
            ("frame_blend", json!("Off")),
            ("motion_blur", json!(false)),
            ("adjustment", json!(false)),
            ("three_d", json!(false)),
            ("guide", json!(false)),
        ] {
            value_is(switches, key, expected)?;
        }
        let source = field(layer, "source")?;
        only(source, &["type", "item"], "source")?;
        let source_type = field(source, "type")?
            .as_str()
            .ok_or("invalid layer source")?;
        let mut image_asset: Option<String> = None;
        let mut geometry = match source_type {
            "Solid" => {
                let solid_id = u64_field(source, "item")?;
                let solid = items.get(&solid_id.to_string()).ok_or("missing solid item")?;
                only(solid, &["id", "name", "label", "comment", "parent", "kind", "proxy"], "solid item")?;
                if u64_field(solid, "id")? != solid_id { return Err("solid id does not match item key".into()); }
                value_is(solid, "proxy", Value::Null)?;
                let kind = field(solid, "kind")?;
                only(kind, &["type", "width", "height", "color", "pixel_aspect"], "solid")?;
                if field(kind, "type")?.as_str() != Some("Solid") { return Err("layer source is not a solid".into()); }
                value_is(kind, "pixel_aspect", json!(1.0))?;
                let (w, h) = (u64_field(kind, "width")? as f64, u64_field(kind, "height")? as f64);
                let color = array(kind, "color")?;
                if color.len() != 3 { return Err("solid color must have three channels".into()); }
                let channel = |i: usize| color[i].as_f64().filter(|v| v.is_finite()).ok_or_else(|| "invalid solid color".to_string());
                Some((w, h, 0.0, [channel(0)?, channel(1)?, channel(2)?, 1.0], [0.0, 0.0]))
            }
            "Footage" => {
                // A still can be represented as a native image only after strict metadata admission.
                let still = crate::ecproj_media::import_still_footage(items, source)?;
                let id = still.asset.id.clone();
                if let Some(existing) = assets.get(&id) {
                    if existing != &still.asset { return Err("inconsistent footage asset identity".into()); }
                } else {
                    assets.insert(id.clone(), still.asset);
                }
                image_asset = Some(id);
                Some((still.width, still.height, 0.0, [1.0, 1.0, 1.0, 1.0], [0.0, 0.0]))
            }
            "Shape" if source.get("item").is_none() => None,
            _ => return Err("only solid, admitted PNG footage and supported rectangle shape layers are supported".into()),
        };
        let mut anchor = None;
        let mut position = None;
        let mut scale = None;
        let mut rotation = None;
        let mut opacity = None;
        let mut rotation_keys: Option<Vec<Value>> = None;
        let mut opacity_keys: Option<Vec<Value>> = None;
        let mut position_keys: Option<Vec<Value>> = None;
        let mut position_spatial = false;
        let mut scale_keys: Option<Vec<Value>> = None;
        let props = field(layer, "props")?;
        only(
            props,
            &[
                "uid", "match", "name", "kind", "enabled", "label", "children",
            ],
            "property root",
        )?;
        value_is(props, "kind", json!({"kind":"Plain"}))?;
        value_is(props, "enabled", json!(true))?;
        let mut seen = std::collections::BTreeSet::new();
        for group in array(props, "children")? {
            only(
                group,
                &[
                    "node", "uid", "match", "name", "kind", "enabled", "label", "children",
                ],
                "property group",
            )?;
            if field(group, "node")?.as_str() != Some("Group") {
                return Err("invalid property group".into());
            }
            value_is(group, "kind", json!({"kind":"Plain"}))?;
            value_is(group, "enabled", json!(true))?;
            let group_name = field(group, "match")?.as_str().ok_or("invalid group")?;
            if !seen.insert(group_name) {
                return Err("duplicate property group".into());
            }
            match group_name {
                "masks" | "effects" if array(group, "children")?.is_empty() => {}
                "contents" if source_type == "Shape" && geometry.is_none() => {
                    geometry = Some(static_shape_rect(group)?)
                }
                "materialOptions" => {
                    // Upstream emits these defaults even for 2D solids; reject modified material semantics.
                    let mut material = std::collections::BTreeSet::new();
                    for prop in array(group, "children")? {
                        only(
                            prop,
                            &[
                                "node",
                                "uid",
                                "match",
                                "name",
                                "value",
                                "keys",
                                "expr",
                                "ui",
                                "spatial",
                                "hold_only",
                                "three_d_only",
                                "two_d_only",
                                "shown_dims",
                                "static_only",
                            ],
                            "material property",
                        )?;
                        if field(prop, "node")?.as_str() != Some("Prop") {
                            return Err("invalid material property".into());
                        }
                        let name = field(prop, "match")?
                            .as_str()
                            .ok_or("invalid material property name")?;
                        if !material.insert(name) {
                            return Err("duplicate material property".into());
                        }
                        if let Some(keys) = prop.get("keys")
                            && !keys.as_array().is_some_and(Vec::is_empty)
                        {
                            return Err("animated material is unsupported".into());
                        }
                        if prop.get("expr").is_some_and(|v| !v.is_null()) {
                            return Err("material expression is unsupported".into());
                        }
                        let expected = match name {
                            "castsShadows" => json!({"t":"Enum","v":0}),
                            "acceptsShadows" => json!({"t":"Enum","v":1}),
                            "acceptsLights" => json!({"t":"Bool","v":true}),
                            "lightTransmission" => json!({"t":"Scalar","v":0.0}),
                            "ambient" | "metal" => json!({"t":"Scalar","v":100.0}),
                            "diffuse" | "specularIntensity" => json!({"t":"Scalar","v":50.0}),
                            "specularShininess" => json!({"t":"Scalar","v":5.0}),
                            _ => return Err(format!("unsupported material property {name}")),
                        };
                        if field(prop, "value")? != &expected {
                            return Err(format!("unsupported material value {name}"));
                        }
                    }
                    if material.len() != 9 {
                        return Err("incomplete material options".into());
                    }
                }
                "transform" => {
                    let mut properties = std::collections::BTreeSet::new();
                    for prop in array(group, "children")? {
                        only(
                            prop,
                            &[
                                "node",
                                "uid",
                                "match",
                                "name",
                                "value",
                                "keys",
                                "expr",
                                "ui",
                                "spatial",
                                "hold_only",
                                "three_d_only",
                                "two_d_only",
                                "shown_dims",
                                "static_only",
                            ],
                            "transform property",
                        )?;
                        if field(prop, "node")?.as_str() != Some("Prop") {
                            return Err("invalid transform property node".into());
                        }
                        let name = field(prop, "match")?
                            .as_str()
                            .ok_or("invalid transform property")?;
                        if !properties.insert(name) {
                            return Err("duplicate transform property".into());
                        }
                        if let Some(keys) = prop.get("keys") {
                            let keys = keys.as_array().ok_or("invalid property keys")?;
                            if !keys.is_empty() {
                                match name {
                                    "rotation" => rotation_keys = Some(keys.clone()),
                                    "opacity" => opacity_keys = Some(keys.clone()),
                                    "position" => {
                                        position_keys = Some(keys.clone());
                                        position_spatial = match prop.get("spatial") {
                                            None => false,
                                            Some(v) => v
                                                .as_bool()
                                                .ok_or("invalid position spatial flag")?,
                                        };
                                    }
                                    "scale" => scale_keys = Some(keys.clone()),
                                    _ => {
                                        return Err(format!(
                                            "animated property {name} is unsupported"
                                        ));
                                    }
                                }
                            }
                        }
                        if prop.get("expr").is_some_and(|v| !v.is_null()) {
                            return Err("expression-driven properties are unsupported".into());
                        }
                        let val = field(prop, "value")?;
                        only(val, &["t", "v"], "property value")?;
                        match name {
                            "anchor" if anchor.is_none() => anchor = Some(vector(val, "Vec3")?),
                            "position" if position.is_none() => {
                                position = Some(vector(val, "Vec3")?)
                            }
                            "scale" => scale = Some(vector(val, "Vec3")?),
                            "orientation" if vector(val, "Vec3")? == [0.0, 0.0, 0.0] => {}
                            "rotation" => rotation = Some(scalar(val)?),
                            "rotationX" | "rotationY" if scalar(val)? == 0.0 => {}
                            "opacity" => opacity = Some(scalar(val)?),
                            _ => return Err(format!("unsupported transform property {name}")),
                        }
                    }
                    // Requiring all built-in transform channels prevents guessing missing semantics.
                    for name in [
                        "anchor",
                        "position",
                        "scale",
                        "orientation",
                        "rotation",
                        "rotationX",
                        "rotationY",
                        "opacity",
                    ] {
                        if !properties.contains(name) {
                            return Err(format!("missing transform property {name}"));
                        }
                    }
                }
                _ => return Err(format!("unsupported layer group {group_name}")),
            }
        }
        if !seen.contains("transform") {
            return Err("missing transform group".into());
        }
        let (mut a, p) = (
            anchor.ok_or("missing anchor")?,
            position.ok_or("missing position")?,
        );
        let (w, h, radius, color, origin) = geometry.ok_or("missing supported shape contents")?;
        if a[2] != 0.0 || p[2] != 0.0 {
            return Err("3D transforms are unsupported".into());
        }
        // The native rectangle begins at its top-left; EffectCraft shape paths use layer-local coordinates.
        a[0] -= origin[0];
        a[1] -= origin[1];
        let scale = scale.ok_or("missing scale")?;
        if scale[2] != 100.0 {
            return Err("nondefault Z scale is unsupported".into());
        }
        let rotation = rotation.ok_or("missing rotation")?;
        let opacity = opacity.ok_or("missing opacity")? / 100.0;
        if !(0.0..=1.0).contains(&opacity) {
            return Err("opacity must be between 0 and 100".into());
        }
        let (sx, sy) = (scale[0] / 100.0, scale[1] / 100.0);
        // Animated transforms retain their source pivot without altering static placement.
        let use_anchor =
            (a[0] != 0.0 || a[1] != 0.0) && (rotation_keys.is_some() || scale_keys.is_some());
        let (x, y) = if use_anchor {
            (p[0] - a[0], p[1] - a[1])
        } else {
            let (sin, cos) = rotation.to_radians().sin_cos();
            (
                p[0] - (cos * sx * a[0] - sin * sy * a[1]),
                p[1] - (sin * sx * a[0] + cos * sy * a[1]),
            )
        };
        if !x.is_finite() || !y.is_finite() {
            return Err("transform exceeds numerical bounds".into());
        }
        let start = exact_frame(u64_field(layer, "in_point")?, num, den)?;
        let end = exact_frame(u64_field(layer, "out_point")?, num, den)?;
        let mut tracks = Vec::new();
        if rotation_keys.is_some()
            || opacity_keys.is_some()
            || position_keys.is_some()
            || scale_keys.is_some()
        {
            let layer_start = field(layer, "start_time")?
                .as_i64()
                .ok_or("invalid layer start time")?;
            if let Some(keys) = rotation_keys {
                tracks.push(scalar_track(
                    &keys,
                    "rotation_degrees",
                    layer_start,
                    num,
                    den,
                    1.0,
                )?);
            }
            if let Some(keys) = opacity_keys {
                tracks.push(scalar_track(
                    &keys,
                    "opacity",
                    layer_start,
                    num,
                    den,
                    100.0,
                )?);
            }
            if let Some(keys) = position_keys {
                tracks.extend(vector_tracks(
                    &keys,
                    ["x", "y"],
                    TrackClock {
                        layer_start,
                        num,
                        den,
                    },
                    1.0,
                    // Retain the local offset even when the base position is much larger.
                    if use_anchor {
                        [-a[0], -a[1]]
                    } else {
                        [x - p[0], y - p[1]]
                    },
                    0.0,
                    position_spatial,
                )?);
            }
            if let Some(keys) = scale_keys {
                tracks.extend(vector_tracks(
                    &keys,
                    ["scale_x", "scale_y"],
                    TrackClock {
                        layer_start,
                        num,
                        den,
                    },
                    100.0,
                    [0.0, 0.0],
                    100.0,
                    false,
                )?);
            }
        }
        let content = if let Some(asset) = image_asset {
            json!({"type":"image","asset":asset,"width":w,"height":h})
        } else if radius < 0.0 {
            json!({"type":"circle","radius":w / 2.0})
        } else {
            json!({"type":"rect","width":w,"height":h,"radius":radius})
        };
        let mut imported = json!({"id":format!("ec_{}", u64_field(layer, "id")?), "content":content, "color":color, "transform":{"x":x,"y":y,"scale_x":sx,"scale_y":sy,"rotation_degrees":rotation,"opacity":opacity}, "animations":tracks,"start_frame":start,"end_frame":end});
        if use_anchor {
            imported["transform"]["anchor"] = json!([a[0], a[1]]);
        }
        output.push(imported);
    }
    // EffectCraft orders its topmost layer first; native scenes draw the last layer on top.
    // EffectCraft comp frames are transparent; its background color is viewer metadata.
    // Newly converted documents use the current native scene contract.
    let mut scene = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":field(item,"name")?,"width":u64_field(comp,"width")?,"height":u64_field(comp,"height")?,"fps":{"numerator":num,"denominator":den},"duration_frames":duration,"background":[0.0,0.0,0.0,0.0],"fonts":[],"layers":output});
    if !assets.is_empty() {
        // Asset bytes are captured by the caller.
        scene["assets"] = json!(assets.into_values().collect::<Vec<_>>());
    }
    // Scene20 and later require the exact-number byte parser, including generated values.
    let bytes = serde_json::to_vec(&scene).map_err(|e| format!("imported scene: {e}"))?;
    let scene = rve_scene::parse_scene_bytes(&bytes).map_err(|e| format!("imported scene: {e}"))?;
    scene
        .validate()
        .map_err(|e| format!("imported scene validation: {e:?}"))?;
    Ok(scene)
}

#[cfg(test)]
mod anchor_tests {
    use super::*;
    use rve_render::{Backend, Renderer, RendererInputs};

    fn property(name: &str, kind: &str, value: Value) -> Value {
        json!({"node":"Prop","match":name,"value":{"t":kind,"v":value}})
    }

    fn group(name: &str, kind: &str, children: Vec<Value>) -> Value {
        json!({"node":"Group","match":name,"kind":{"kind":kind},"enabled":true,"children":children})
    }

    fn fixture() -> Value {
        let tick = TICKS_PER_SECOND as u64;
        let key = |time, kind, value| json!({"time":time,"value":{"t":kind,"v":value}});
        let mut position = property("position", "Vec3", json!([50.0, 60.0, 0.0]));
        position["keys"] = json!([
            key(0, "Vec3", json!([50.0, 60.0, 0.0])),
            key(tick, "Vec3", json!([60.0, 80.0, 0.0]))
        ]);
        let mut scale = property("scale", "Vec3", json!([100.0, 100.0, 100.0]));
        scale["keys"] = json!([
            key(0, "Vec3", json!([100.0, 100.0, 100.0])),
            key(tick, "Vec3", json!([200.0, 50.0, 100.0]))
        ]);
        let mut rotation = property("rotation", "Scalar", json!(0.0));
        rotation["keys"] = json!([
            key(0, "Scalar", json!(0.0)),
            key(tick, "Scalar", json!(90.0))
        ]);
        let transform = group(
            "transform",
            "Plain",
            vec![
                property("anchor", "Vec3", json!([8.0, 7.0, 0.0])),
                position,
                scale,
                property("orientation", "Vec3", json!([0.0, 0.0, 0.0])),
                rotation,
                property("rotationX", "Scalar", json!(0.0)),
                property("rotationY", "Scalar", json!(0.0)),
                property("opacity", "Scalar", json!(100.0)),
            ],
        );
        // The rectangle's local origin is (20,15), independent of the layer anchor.
        let rect = group(
            "rect",
            "Indexed",
            vec![
                property("size", "Vec2", json!([40.0, 20.0])),
                property("position", "Vec2", json!([40.0, 25.0])),
                property("roundness", "Scalar", json!(0.0)),
            ],
        );
        let fill = group(
            "fill",
            "Indexed",
            vec![
                property("color", "Color", json!([1.0, 1.0, 1.0, 1.0])),
                property("opacity", "Scalar", json!(100.0)),
            ],
        );
        let contents = group("contents", "Plain", vec![rect, fill]);
        json!({
            "schema":2,"settings":{},"items":{"1":{
                "id":1,"name":"pivot fixture","kind":{
                    "type":"Comp","width":160,"height":160,
                    "frame_rate":{"num":10,"den":1},"duration":2*tick,
                    "background":[0,0,0],"layers":[{
                        "id":3,"name":"plate","source":{"type":"Shape"},
                        "start_time":0,"in_point":0,"out_point":2*tick,
                        // PropGroup is untagged at the layer root; only child Nodes have a tag.
                        "switches":{},"props":{"match":"layer","kind":{"kind":"Plain"},
                            "enabled":true,"children":[contents,transform]}
                    }]
                }
            }}
        })
    }

    fn import(document: &Value) -> Scene {
        import_ecproj(&serde_json::to_vec(document).unwrap(), 1).unwrap()
    }

    #[test]
    fn animated_shape_anchor_preserves_source_matrix_and_pixels() {
        let scene = import(&fixture());
        assert_eq!(scene.schema_version, rve_scene::SCHEMA_VERSION);
        assert_eq!(scene.layers[0].transform.anchor, Some([-12.0, -8.0]));
        let mut renderer =
            Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu).unwrap();
        for frame in [0, 5, 10] {
            let progress = frame as f64 / 10.0;
            let position = [50.0 + 10.0 * progress, 60.0 + 20.0 * progress];
            let scale = [1.0 + progress, 1.0 - 0.5 * progress];
            let angle = (90.0 * progress).to_radians();
            let (sin, cos) = angle.sin_cos();
            let transform = scene.layers[0].evaluated_transform(frame);
            let anchor = transform.anchor.unwrap();
            for local in [[0.0, 0.0], [20.0, 10.0], [40.0, 20.0]] {
                let effectcraft = [local[0] + 20.0 - 8.0, local[1] + 15.0 - 7.0];
                let expected = [
                    position[0] + cos * scale[0] * effectcraft[0] - sin * scale[1] * effectcraft[1],
                    position[1] + sin * scale[0] * effectcraft[0] + cos * scale[1] * effectcraft[1],
                ];
                let local = [local[0] - anchor[0], local[1] - anchor[1]];
                let actual = [
                    transform.x + anchor[0] + cos * transform.scale_x * local[0]
                        - sin * transform.scale_y * local[1],
                    transform.y
                        + anchor[1]
                        + sin * transform.scale_x * local[0]
                        + cos * transform.scale_y * local[1],
                ];
                assert!((actual[0] - expected[0]).abs() < 1e-9);
                assert!((actual[1] - expected[1]).abs() < 1e-9);
                if local == [32.0, 18.0] {
                    let image = renderer.render(&scene, frame).unwrap();
                    let offset = ((expected[1].floor() as u32 * image.width
                        + expected[0].floor() as u32)
                        * 4) as usize;
                    assert_eq!(&image.rgba[offset..offset + 4], &[255, 255, 255, 255]);
                }
            }
        }
    }

    #[test]
    fn static_anchor_uses_current_scene_and_vector_beziers_still_reject() {
        let mut document = fixture();
        let properties =
            document["items"]["1"]["kind"]["layers"][0]["props"]["children"][1]["children"]
                .as_array_mut()
                .unwrap();
        properties[2].as_object_mut().unwrap().remove("keys");
        properties[4].as_object_mut().unwrap().remove("keys");
        assert_eq!(import(&document).schema_version, rve_scene::SCHEMA_VERSION);
        let properties =
            document["items"]["1"]["kind"]["layers"][0]["props"]["children"][1]["children"]
                .as_array_mut()
                .unwrap();
        properties[1]["keys"][0]["out_interp"] = json!("Bezier");
        assert!(
            import_ecproj(&serde_json::to_vec(&document).unwrap(), 1)
                .unwrap_err()
                .contains("only linear and hold vector")
        );
    }
}
