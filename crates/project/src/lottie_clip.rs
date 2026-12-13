//! Bounded, self-contained Lottie vector clips lowered to native compositions.
use serde_json::{Value, json};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_LAYERS: usize = 128;
const MAX_KEYS: usize = 4096;

// The flag records whether the source keyframe holds its value until the next key.
type PropertyKey = (u64, Vec<f64>, bool);
type Property = (Vec<f64>, Vec<PropertyKey>);

fn object<'a>(v: &'a Value, name: &str) -> Result<&'a serde_json::Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{name} must be an object"))
}

fn fields(v: &Value, allowed: &[&str], name: &str) -> Result<(), String> {
    for key in object(v, name)?.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unsupported {name} field {key}"));
        }
    }
    Ok(())
}

fn num(v: &Value, name: &str) -> Result<f64, String> {
    v.as_f64()
        .filter(|x| x.is_finite() && x.abs() <= 1_000_000.0)
        .ok_or_else(|| format!("{name} must be a bounded finite number"))
}

fn whole(v: &Value, name: &str) -> Result<u64, String> {
    let n = num(v, name)?;
    if n < 0.0 || n.fract() != 0.0 {
        return Err(format!("{name} must be a nonnegative whole frame"));
    }
    Ok(n as u64)
}

fn arr(v: &Value, size: usize, name: &str) -> Result<Vec<f64>, String> {
    if size == 1 && v.is_number() {
        return Ok(vec![num(v, name)?]);
    }
    let values = v
        .as_array()
        .ok_or_else(|| format!("{name} must be an array"))?;
    // Bodymovin emits an unused neutral Z axis on ordinary two-dimensional layer transforms.
    let neutral_z = match name {
        "anchor" | "p" => Some(0.0),
        "s" => Some(100.0),
        _ => None,
    };
    if let Some(neutral_z) = neutral_z
        && values.len() == 3
        && size == 2
    {
        if num(&values[2], name)? != neutral_z {
            return Err(format!("{name} has unsupported non-neutral Z component"));
        }
        return values[..2].iter().map(|value| num(value, name)).collect();
    }
    if values.len() != size {
        return Err(format!("{name} needs {size} components"));
    }
    values.iter().map(|v| num(v, name)).collect()
}

// Animated inputs are kept on the original frame grid; off-grid keys cannot be represented exactly.
fn property(v: &Value, size: usize, start: u64, end: u64, name: &str) -> Result<Property, String> {
    fields(v, &["a", "k", "ix", "l"], name)?;
    let data = v.get("k").ok_or_else(|| format!("{name} lacks k"))?;
    let animated = match v.get("a") {
        None => 0,
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("{name} invalid animation flag"))?,
    };
    if animated == 0 {
        return Ok((arr(data, size, name)?, Vec::new()));
    }
    if animated != 1 {
        return Err(format!("{name} has unsupported animation flag"));
    }
    let keys = data
        .as_array()
        .ok_or_else(|| format!("{name} keyframes must be an array"))?;
    if keys.is_empty() || keys.len() > MAX_KEYS {
        return Err(format!("{name} keyframe count exceeds budget"));
    }
    let mut result = Vec::with_capacity(keys.len());
    let mut previous_end: Option<Vec<f64>> = None;
    for (i, key) in keys.iter().enumerate() {
        fields(key, &["t", "s", "e", "h", "i", "o"], "keyframe")?;
        let t = whole(key.get("t").ok_or("keyframe lacks t")?, "keyframe time")?;
        if t < start
            || t > end
            || result
                .last()
                .is_some_and(|last: &PropertyKey| last.0 >= t - start)
        {
            return Err(format!("{name} keyframe time is outside or not increasing"));
        }
        let val = arr(key.get("s").ok_or("keyframe lacks s")?, size, name)?;
        if previous_end.as_ref().is_some_and(|end| end != &val) {
            return Err(format!(
                "{name} discontinuous keyframe values are unsupported"
            ));
        }
        let hold = match key.get("h") {
            None => false,
            Some(Value::Number(n)) if n.as_u64() == Some(1) => true,
            Some(Value::Number(n)) if n.as_u64() == Some(0) => false,
            _ => return Err(format!("{name} invalid hold flag")),
        };
        // Equal Bézier x/y controls define a linear scalar mapping, including per-axis controls.
        if !hold && i + 1 < keys.len() {
            for handle in ["i", "o"] {
                let h = key
                    .get(handle)
                    .ok_or_else(|| format!("{name} needs explicit linear easing handles"))?;
                fields(h, &["x", "y"], "easing handle")?;
                let x = h.get("x").ok_or("missing easing x")?;
                let y = h.get("y").ok_or("missing easing y")?;
                if x != y {
                    return Err(format!("{name} nonlinear easing is unsupported"));
                }
                let values = if let Some(a) = x.as_array() {
                    a.clone()
                } else {
                    vec![x.clone()]
                };
                let max_components = if size == 2 && matches!(name, "p" | "s") {
                    3
                } else {
                    size
                };
                if values.is_empty()
                    || values.len() > max_components
                    || values.iter().any(|x| num(x, "easing").is_err())
                {
                    return Err(format!("{name} invalid easing handle"));
                }
            }
        }
        previous_end = if hold {
            None
        } else {
            key.get("e").map(|v| arr(v, size, name)).transpose()?
        };
        result.push((t - start, val, hold));
    }
    Ok((result[0].1.clone(), result))
}

fn required<'a>(v: &'a Value, field: &str) -> Result<&'a Value, String> {
    v.get(field).ok_or_else(|| format!("missing {field}"))
}

fn zero_flag(v: &Value, key: &str) -> Result<bool, String> {
    match v.get(key) {
        None => Ok(true),
        Some(value) => value
            .as_u64()
            .map(|value| value == 0)
            .ok_or_else(|| format!("{key} must be an integer")),
    }
}

fn visible(v: &Value) -> Result<bool, String> {
    match v.get("hd") {
        None => Ok(true),
        Some(value) => value
            .as_bool()
            .map(|hidden| !hidden)
            .ok_or_else(|| "hd must be a boolean".into()),
    }
}

fn static_prop(
    v: &Value,
    size: usize,
    start: u64,
    end: u64,
    name: &str,
) -> Result<Vec<f64>, String> {
    let (value, keys) = property(v, size, start, end, name)?;
    // A constant anchor track is equivalent to the static pivot, even with explicit keyframes.
    if !(keys.is_empty()
        || name == "anchor" && keys.iter().all(|(_, current, _)| *current == value))
    {
        return Err(format!("animated {name} is unsupported"));
    }
    Ok(value)
}

fn frame_rate(value: &Value) -> Result<(u32, u32), String> {
    let n = value
        .as_number()
        .ok_or("fr must be a decimal frame rate")?
        .to_string();
    if n.contains(['e', 'E', '-']) {
        return Err("fr exponent and negative values are unsupported".into());
    }
    let (whole, fraction) = n.split_once('.').unwrap_or((&n, ""));
    if fraction.len() > 6 {
        return Err("fr has more than six decimal places".into());
    }
    let den = 10_u32.pow(fraction.len() as u32);
    let mut numerator = whole
        .parse::<u32>()
        .ok()
        .and_then(|n| n.checked_mul(den))
        .ok_or("fr overflow")?;
    numerator = numerator
        .checked_add(if fraction.is_empty() {
            0
        } else {
            fraction.parse().map_err(|_| "invalid fr")?
        })
        .ok_or("fr overflow")?;
    if numerator == 0 || numerator > 240 * den {
        return Err("fr must be in (0, 240]".into());
    }
    let (mut a, mut b) = (numerator, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Ok((numerator / a, den / a))
}

fn color(v: &Value, start: u64, end: u64) -> Result<Vec<f64>, String> {
    let c = static_prop(v, 4, start, end, "fill color")?;
    if c.iter().any(|x| !(0.0..=1.0).contains(x)) {
        return Err("fill colors must be in [0,1]".into());
    }
    Ok(c)
}

fn shape(item: &Value, start: u64, end: u64, width: u32, height: u32) -> Result<Value, String> {
    fields(
        item,
        &["ty", "it", "nm", "np", "cix", "ix", "mn", "hd", "bm"],
        "shape group",
    )?;
    if item.get("ty").and_then(Value::as_str) != Some("gr")
        || !visible(item)?
        || !zero_flag(item, "bm")?
    {
        return Err("only visible normal shape groups are supported".into());
    }
    let items = required(item, "it")?
        .as_array()
        .ok_or("shape items must be an array")?;
    let mut geometry: Option<Value> = None;
    let mut fill: Option<Vec<f64>> = None;
    let mut seen_transform = false;
    for item in items {
        let typ = required(item, "ty")?.as_str().ok_or("invalid shape type")?;
        match typ {
            "sh" => {
                if geometry.is_some() || fill.is_some() || seen_transform || !visible(item)? {
                    return Err("each group needs one visible geometry".into());
                }
                let content = super::lottie_path::shape(item, width, height)?;
                geometry = Some(json!({"content": content}));
            }
            "rc" | "el" => {
                fields(
                    item,
                    &["ty", "d", "s", "p", "r", "nm", "mn", "hd", "ix"],
                    "geometry",
                )?;
                if geometry.is_some() || fill.is_some() || seen_transform || !visible(item)? {
                    return Err("each group needs one visible geometry".into());
                }
                let size = static_prop(required(item, "s")?, 2, start, end, "shape size")?;
                let pos = static_prop(required(item, "p")?, 2, start, end, "shape position")?;
                if size.iter().any(|v| *v <= 0.0)
                    || pos[0] - size[0] / 2.0 < 0.0
                    || pos[1] - size[1] / 2.0 < 0.0
                    || pos[0] + size[0] / 2.0 > f64::from(width)
                    || pos[1] + size[1] / 2.0 > f64::from(height)
                {
                    return Err("geometry must fit inside the layer surface".into());
                }
                geometry = Some(if typ == "rc" {
                    let radius = match item.get("r") {
                        Some(v) => static_prop(v, 1, start, end, "corner radius")?[0],
                        None => 0.0,
                    };
                    if radius < 0.0 || radius > size[0].min(size[1]) / 2.0 {
                        return Err("invalid corner radius".into());
                    }
                    let origin = [pos[0] - size[0] / 2.0, pos[1] - size[1] / 2.0];
                    json!({
                        "content": {"type":"rect","width":size[0],"height":size[1],"radius":radius},
                        "transform": {"x":origin[0],"y":origin[1]}
                    })
                } else {
                    let scale = [size[0] / 2.0, size[1] / 2.0];
                    json!({
                        "content": {"type":"circle","radius":1.0},
                        "transform": {"x":pos[0],"y":pos[1],"scale_x":scale[0],"scale_y":scale[1]}
                    })
                });
            }
            "fl" => {
                fields(
                    item,
                    &["ty", "c", "o", "r", "nm", "mn", "hd", "ix", "bm"],
                    "fill",
                )?;
                if geometry.is_none()
                    || fill.is_some()
                    || seen_transform
                    || !visible(item)?
                    || !zero_flag(item, "bm")?
                {
                    return Err("unsupported fill".into());
                }
                let rule = item.get("r").map_or(Some(1), Value::as_u64);
                match rule {
                    Some(1) => {}
                    Some(2) => {
                        let geometry = geometry.as_mut().ok_or("fill lacks geometry")?;
                        if geometry["content"]["type"] == "vector" {
                            let rule = geometry
                                .pointer_mut("/content/shape/source/path/fill_rule")
                                .ok_or("vector path lacks a fill rule")?;
                            *rule = json!("even_odd");
                        }
                    }
                    _ => return Err("unsupported fill rule".into()),
                }
                let mut c = color(required(item, "c")?, start, end)?;
                let opacity = static_prop(required(item, "o")?, 1, start, end, "fill opacity")?[0];
                if !(0.0..=100.0).contains(&opacity) {
                    return Err("invalid fill opacity".into());
                }
                c[3] *= opacity / 100.0;
                fill = Some(c);
            }
            "tr" => {
                if seen_transform || fill.is_none() {
                    return Err("shape transform must follow its single fill".into());
                }
                seen_transform = true;
                fields(
                    item,
                    &["ty", "p", "a", "s", "r", "o", "sk", "sa", "nm", "mn", "ix"],
                    "group transform",
                )?;
                for (key, expected) in [
                    ("p", vec![0.0, 0.0]),
                    ("a", vec![0.0, 0.0]),
                    ("s", vec![100.0, 100.0]),
                    ("r", vec![0.0]),
                    ("o", vec![100.0]),
                    ("sk", vec![0.0]),
                    ("sa", vec![0.0]),
                ] {
                    if let Some(v) = item.get(key)
                        && static_prop(v, expected.len(), start, end, "group transform")?
                            != expected
                    {
                        return Err("nonidentity shape-group transforms are unsupported".into());
                    }
                }
            }
            _ => return Err(format!("unsupported shape type {typ}")),
        }
    }
    let mut layer = geometry.ok_or("shape group lacks geometry")?;
    layer["color"] = json!(fill.ok_or("shape group lacks fill")?);
    Ok(layer)
}

pub(crate) fn compile(bytes: &[u8]) -> Result<rve_scene::Scene, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Lottie input exceeds 4 MiB".into());
    }
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid Lottie JSON: {e}"))?;
    fields(
        &root,
        &[
            "v", "fr", "ip", "op", "w", "h", "nm", "ddd", "assets", "layers", "markers", "meta",
        ],
        "Lottie",
    )?;
    if !zero_flag(&root, "ddd")? {
        return Err("3D Lottie is unsupported".into());
    }
    for key in ["assets", "markers"] {
        if root
            .get(key)
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(format!("Lottie {key} are unsupported"));
        }
    }
    let width =
        u32::try_from(whole(required(&root, "w")?, "width")?).map_err(|_| "width overflow")?;
    let height =
        u32::try_from(whole(required(&root, "h")?, "height")?).map_err(|_| "height overflow")?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_777_216 {
        return Err("Lottie dimensions exceed budget".into());
    }
    let start = whole(required(&root, "ip")?, "in point")?;
    let end = whole(required(&root, "op")?, "out point")?;
    let duration = end
        .checked_sub(start)
        .filter(|x| *x > 0 && *x <= 1_000_000)
        .ok_or("invalid Lottie duration")?;
    let (fps_numerator, fps_denominator) = frame_rate(required(&root, "fr")?)?;
    let source = required(&root, "layers")?
        .as_array()
        .ok_or("layers must be an array")?;
    if source.len() > MAX_LAYERS {
        return Err("Lottie layer count exceeds budget".into());
    }
    let mut layers = Vec::new();
    let mut compositions = Vec::new();
    for (index, layer) in source.iter().enumerate().rev() {
        fields(
            layer,
            &[
                "ty", "ind", "nm", "ddd", "ks", "ao", "ip", "op", "st", "sr", "bm", "sw", "sh",
                "sc", "shapes", "hd",
            ],
            "layer",
        )?;
        if !zero_flag(layer, "ddd")?
            || !zero_flag(layer, "ao")?
            || !zero_flag(layer, "bm")?
            || !visible(layer)?
            || layer
                .get("st")
                .map(|v| num(v, "start time"))
                .transpose()?
                .unwrap_or(0.0)
                != 0.0
            || layer
                .get("sr")
                .map(|v| num(v, "stretch"))
                .transpose()?
                .unwrap_or(1.0)
                != 1.0
        {
            return Err("unsupported Lottie layer options".into());
        }
        let layer_start = whole(required(layer, "ip")?, "layer in")?.max(start);
        let layer_end = whole(required(layer, "op")?, "layer out")?.min(end);
        if layer_start >= layer_end {
            continue;
        }
        let kind = required(layer, "ty")?
            .as_u64()
            .ok_or("invalid Lottie layer type")?;
        let mut children = Vec::new();
        match kind {
            1 => {
                let sw = num(required(layer, "sw")?, "solid width")?;
                let sh = num(required(layer, "sh")?, "solid height")?;
                if sw <= 0.0 || sh <= 0.0 || sw > f64::from(width) || sh > f64::from(height) {
                    return Err("solid exceeds layer surface".into());
                }
                let hex = required(layer, "sc")?
                    .as_str()
                    .and_then(|v| v.strip_prefix('#'))
                    .ok_or("invalid solid color")?;
                if hex.len() != 6 || !hex.is_ascii() {
                    return Err("solid color must be #rrggbb".into());
                }
                let rgb = (0..3)
                    .map(|i| {
                        u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                            .map(|v| f64::from(v) / 255.0)
                            .map_err(|_| "invalid solid color")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                children.push(json!({
                    "id": "shape-0",
                    "content": {"type": "rect", "width": sw, "height": sh},
                    "color": [rgb[0], rgb[1], rgb[2], 1.0]
                }));
            }
            4 => {
                let shapes = required(layer, "shapes")?
                    .as_array()
                    .ok_or("shapes must be an array")?;
                if shapes.len() > 128 {
                    return Err("shape count exceeds budget".into());
                }
                for (i, item) in shapes.iter().enumerate().rev() {
                    let mut s = shape(item, start, end, width, height)?;
                    s["id"] = json!(format!("shape-{i}"));
                    children.push(s);
                }
            }
            _ => return Err(format!("unsupported Lottie layer type {kind}")),
        }
        let ks = required(layer, "ks")?;
        fields(
            ks,
            &["p", "a", "s", "r", "o", "rx", "ry", "rz", "or", "sk", "sa"],
            "layer transform",
        )?;
        for key in ["rx", "ry", "rz", "or", "sk", "sa"] {
            if ks.get(key).is_some() {
                return Err(format!("unsupported transform {key}"));
            }
        }
        let anchor = static_prop(required(ks, "a")?, 2, start, end, "anchor")?;
        let mut transform = json!({"anchor":[anchor[0],anchor[1]]});
        let mut tracks = Vec::new();
        for (key, names, scale) in [
            ("p", vec!["x", "y"], 1.0),
            ("s", vec!["scale_x", "scale_y"], 0.01),
            ("r", vec!["rotation_degrees"], 1.0),
            ("o", vec!["opacity"], 0.01),
        ] {
            let (values, keys) = property(required(ks, key)?, names.len(), start, end, key)?;
            for (i, name) in names.iter().enumerate() {
                let offset = if key == "p" { anchor[i] } else { 0.0 };
                transform[*name] = json!(values[i] * scale - offset);
                if !keys.is_empty() {
                    let keyframes: Vec<_> = keys
                        .iter()
                        .map(|(frame, value, hold)| {
                            let easing = if *hold { "step" } else { "linear" };
                            json!({
                                "frame": frame,
                                "value": value[i] * scale - offset,
                                "easing": {"type": easing}
                            })
                        })
                        .collect();
                    tracks.push(json!({"property": name, "keyframes": keyframes}));
                }
            }
        }
        let id = format!("lottie-{index}");
        compositions.push(json!({
            "id": id, "width": width, "height": height,
            "duration_frames": duration, "background": [0, 0, 0, 0],
            "layers": children
        }));
        layers.push(json!({
            "id": format!("layer-{index}"),
            "content": {"type": "composition", "composition": id},
            "color": [1, 1, 1, 1],
            "transform": transform, "animations": tracks,
            "start_frame": layer_start - start, "end_frame": layer_end - start
        }));
    }
    let scene = json!({
        // Generated clips always use the current native scene contract.
        "schema_version": rve_scene::SCHEMA_VERSION, "name": "Lottie clip",
        "width": width, "height": height,
        "fps": {"numerator": fps_numerator, "denominator": fps_denominator},
        "duration_frames": duration, "background": [0, 0, 0, 0],
        "fonts": [], "layers": layers, "compositions": compositions
    });
    let encoded = serde_json::to_vec(&scene).map_err(|e| e.to_string())?;
    let scene = rve_scene::parse_scene_bytes(&encoded).map_err(|e| e.to_string())?;
    scene
        .validate()
        .map_err(|e| format!("Lottie scene validation failed: {e:?}"))?;
    Ok(scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn clip() -> Value {
        json!({"v":"5.9.0","fr":29.97,"ip":10,"op":30,"w":64,"h":64,"assets":[],"layers":[
            {"ty":1,"ind":1,"ip":10,"op":30,"st":0,"sw":30,"sh":20,"sc":"#ff0000",
             "ks":{"a":{"a":0,"k":[5,6]},"p":{"a":1,"k":[
                {"t":10,"s":[10,20],"e":[30,40],"o":{"x":0,"y":0},"i":{"x":1,"y":1}},
                {"t":20,"s":[30,40],"h":1},{"t":30,"s":[20,10]}]},
                "s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":100}}},
            {"ty":1,"ind":2,"ip":10,"op":30,"st":0,"sw":20,"sh":20,"sc":"#0000ff",
             "ks":{"a":{"a":0,"k":[0,0]},"p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":50}}}
        ]})
    }
    #[test]
    fn lottie_frame_clock_anchor_and_order_are_preserved() {
        let scene = compile(&serde_json::to_vec(&clip()).unwrap()).unwrap();
        assert_eq!(scene.schema_version, rve_scene::SCHEMA_VERSION);
        assert_eq!((scene.fps.numerator, scene.fps.denominator), (2997, 100));
        assert_eq!(scene.duration_frames, 20);
        assert_eq!(scene.layers[0].id, "layer-1");
        let layer = &scene.layers[1];
        assert_eq!(layer.transform.anchor, Some([5.0, 6.0]));
        assert_eq!((layer.transform.x, layer.transform.y), (5.0, 14.0));
        assert_eq!(layer.evaluated_transform(5).x, 15.0);
        assert_eq!(layer.evaluated_transform(15).x, 25.0);
    }
    #[test]
    fn unsupported_visual_fields_are_rejected() {
        for (field, value) in [
            ("masksProperties", json!([])),
            ("ef", json!([])),
            ("parent", json!(1)),
            ("ty", json!(2)),
        ] {
            let mut v = clip();
            v["layers"][0][field] = value;
            assert!(
                compile(&serde_json::to_vec(&v).unwrap()).is_err(),
                "{field}"
            );
        }
        let mut v = clip();
        v["layers"][0]["ks"]["p"]["k"][0]["o"]["y"] = json!(0.5);
        assert!(compile(&serde_json::to_vec(&v).unwrap()).is_err());
    }

    #[test]
    fn shape_groups_respect_paint_order_and_layer_alpha() {
        let mut v = clip();
        let layer = &mut v["layers"][0];
        layer["ty"] = json!(4);
        for key in ["sw", "sh", "sc"] {
            layer.as_object_mut().unwrap().remove(key);
        }
        layer["ks"]["a"] = json!({"a":0,"k":[0,0]});
        layer["ks"]["p"] = json!({"a":0,"k":[0,0]});
        layer["ks"]["o"] = json!({"a":0,"k":50});
        let group = |color: [f64; 4], typ: &str| {
            json!({
                "ty":"gr",
                "it":[
                    {"ty":typ,"p":{"a":0,"k":[20,20]},"s":{"a":0,"k":[16,16]}},
                    {"ty":"fl","c":{"a":0,"k":color},"o":{"a":0,"k":100}},
                    {"ty":"tr","p":{"a":0,"k":[0,0]},"a":{"a":0,"k":[0,0]},
                     "s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":100}}
                ]
            })
        };
        layer["shapes"] = json!([
            group([1.0, 0.0, 0.0, 1.0], "rc"),
            group([0.0, 0.0, 1.0, 1.0], "el")
        ]);
        v["layers"].as_array_mut().unwrap().truncate(1);
        let scene = compile(&serde_json::to_vec(&v).unwrap()).unwrap();
        let mut renderer = rve_render::Renderer::new(&scene, std::path::Path::new(".")).unwrap();
        let frame = renderer.render(&scene, 1).unwrap();
        let offset = (20 * 64 + 20) * 4;
        assert_eq!(&frame.rgba[offset..offset + 4], &[255, 0, 0, 128]);
    }

    #[test]
    fn neutral_z_is_accepted_in_static_and_animated_2d_transforms() {
        let mut input = clip();
        let transform = &mut input["layers"][0]["ks"];
        transform["a"] = json!({"a": 0, "k": [5, 6, 0]});
        transform["s"] = json!({"a": 1, "k": [
            {"t": 10, "s": [100, 100, 100], "e": [200, 50, 100],
             "o": {"x": [0, 0, 0], "y": [0, 0, 0]},
             "i": {"x": [1, 1, 1], "y": [1, 1, 1]}},
            {"t": 20, "s": [200, 50, 100], "h": 1},
            {"t": 30, "s": [50, 50, 100]}
        ]});
        transform["p"]["k"][0]["s"] = json!([10, 20, 0]);
        transform["p"]["k"][0]["e"] = json!([30, 40, 0]);
        transform["p"]["k"][1]["s"] = json!([30, 40, 0]);
        transform["p"]["k"][2]["s"] = json!([20, 10, 0]);
        let scene = compile(&serde_json::to_vec(&input).unwrap()).unwrap();
        let layer = &scene.layers[1];
        assert_eq!(layer.transform.anchor, Some([5.0, 6.0]));
        let middle = layer.evaluated_transform(5);
        assert_eq!((middle.x, middle.y), (15.0, 24.0));
        assert_eq!((middle.scale_x, middle.scale_y), (1.5, 0.75));
        assert_eq!(layer.evaluated_transform(15).scale_x, 2.0);

        for (field, value) in [
            ("a", json!({"a":0,"k":[5,6,1]})),
            ("p", json!({"a":0,"k":[10,20,1]})),
            ("s", json!({"a":0,"k":[100,100,101]})),
        ] {
            let mut bad = input.clone();
            bad["layers"][0]["ks"][field] = value;
            assert!(
                compile(&serde_json::to_vec(&bad).unwrap()).is_err(),
                "{field}"
            );
        }
        let mut bad = input.clone();
        bad["layers"][0]["ks"]["s"]["k"][0]["e"][2] = json!(101);
        assert!(compile(&serde_json::to_vec(&bad).unwrap()).is_err());
        bad = input.clone();
        bad["layers"][0]["ks"]["p"]["k"][1]["s"][2] = json!(1);
        assert!(compile(&serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn constant_animated_anchor_is_preserved_and_moving_anchor_is_rejected() {
        let mut input = clip();
        input["layers"][0]["ks"]["a"] = json!({"a":1,"k":[
            {"t":10,"s":[5,6,0],"e":[5,6,0],
             "o":{"x":0,"y":0},"i":{"x":1,"y":1}},
            {"t":20,"s":[5,6,0]}
        ]});
        let scene = compile(&serde_json::to_vec(&input).unwrap()).unwrap();
        assert_eq!(scene.layers[1].transform.anchor, Some([5.0, 6.0]));
        input["layers"][0]["ks"]["a"]["k"][0]["e"] = json!([7, 6, 0]);
        input["layers"][0]["ks"]["a"]["k"][1]["s"] = json!([7, 6, 0]);
        assert!(compile(&serde_json::to_vec(&input).unwrap()).is_err());
    }

    #[test]
    fn layer_visibility_does_not_shift_transform_keyframe_clock() {
        let mut input = clip();
        input["layers"].as_array_mut().unwrap().truncate(1);
        input["layers"][0]["ip"] = json!(12);
        let scene = compile(&serde_json::to_vec(&input).unwrap()).unwrap();
        assert_eq!(scene.layers[0].start_frame, 2);
        assert_eq!(scene.layers[0].evaluated_transform(5).x, 15.0);
        let mut renderer = rve_render::Renderer::new(&scene, std::path::Path::new(".")).unwrap();
        let before = renderer.render(&scene, 1).unwrap();
        assert_eq!(&before.rgba[(25 * 64 + 16) * 4..][..4], &[0, 0, 0, 0]);
        let active = renderer.render(&scene, 5).unwrap();
        assert_eq!(&active.rgba[(25 * 64 + 16) * 4..][..4], &[255, 0, 0, 255]);
        assert_eq!(&active.rgba[(25 * 64 + 11) * 4..][..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn srgb_midtones_and_opacity_match_direct_pixel_reference() {
        let mut input = clip();
        input["layers"].as_array_mut().unwrap().truncate(1);
        let layer = &mut input["layers"][0];
        layer["sc"] = json!("#8040bf");
        layer["ks"]["a"] = json!({"a":0,"k":[0,0,0]});
        layer["ks"]["p"] = json!({"a":0,"k":[0,0,0]});
        layer["ks"]["s"] = json!({"a":0,"k":[100,100,100]});
        layer["ks"]["o"] = json!({"a":0,"k":50});
        let scene = compile(&serde_json::to_vec(&input).unwrap()).unwrap();
        let mut renderer = rve_render::Renderer::new(&scene, std::path::Path::new(".")).unwrap();
        let image = renderer.render(&scene, 0).unwrap();
        let pixel = &image.rgba[(10 * 64 + 10) * 4..][..4];
        for (actual, reference) in pixel.iter().zip([128_u8, 64, 191, 128]) {
            assert!(actual.abs_diff(reference) <= 1, "{pixel:?}");
        }
    }

    #[test]
    fn static_bezier_group_preserves_fill_rule() {
        let path = json!({
            "ty":"sh",
            "ks":{"a":0,"k":{
                "v":[[4,4],[20,4],[20,20]],
                "o":[[5,0],[0,5],[0,0]],
                "i":[[0,0],[-5,0],[0,-5]],"c":true
            }}
        });
        let mut group = json!({
            "ty":"gr","it":[path, {
                "ty":"fl","c":{"a":0,"k":[0.5,0.25,0.75,1]},
                "o":{"a":0,"k":100},"r":2
            }]
        });
        let layer = shape(&group, 0, 3, 24, 24).unwrap();
        assert_eq!(
            layer["content"]["shape"]["source"]["path"]["fill_rule"],
            "even_odd"
        );
        group["it"][1]["r"] = json!(3);
        assert!(shape(&group, 0, 3, 24, 24).is_err());
    }
}
