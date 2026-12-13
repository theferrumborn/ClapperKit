//! Lower bounded notation nodes into native components without changing their owner tracks.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) struct NodeBody {
    pub width: u32,
    pub height: u32,
    pub elements: Vec<Value>,
}

#[derive(Clone, Copy)]
pub(crate) struct LineMetrics {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub baseline: f64,
}

struct TextMeasurer<'a> {
    root: &'a Path,
    font: Value,
    renderer: Option<rve_render::Renderer>,
    cache: BTreeMap<(String, u32), LineMetrics>,
}

impl TextMeasurer<'_> {
    fn measure(&mut self, text: &str, size: f64) -> Result<LineMetrics, String> {
        // Generated motion text stores sizes as f32, so measure the exact size it will render.
        let size = size as f32;
        if text.is_empty() || !size.is_finite() || size <= 0.0 {
            return Err("notation text requires a nonempty string and positive finite size".into());
        }
        let key = (text.to_owned(), size.to_bits());
        if let Some(metrics) = self.cache.get(&key) {
            return Ok(*metrics);
        }
        let probe = json!({
            "schema_version":18, "name":"notation text measurement",
            "width":1, "height":1, "fps":{"numerator":30,"denominator":1},
            "duration_frames":1, "background":[0,0,0,0],
            "fonts":[{"id":"motion-font","path":self.font["path"],"family":self.font["family"]}],
            "layers":[{"id":"probe","content":{"type":"text","text":text,"font":"motion-font",
                "size":size,"max_width":1_000_000.0},"color":[1,1,1,1]}]
        });
        let scene: rve_scene::Scene =
            serde_json::from_value(probe).map_err(|error| format!("notation text: {error}"))?;
        if self.renderer.is_none() {
            self.renderer = Some(
                rve_render::Renderer::new(&scene, self.root)
                    .map_err(|error| format!("notation font: {error}"))?,
            );
        }
        let renderer = self
            .renderer
            .as_mut()
            .ok_or("notation renderer unavailable")?;
        let (layout, baseline) = renderer
            .measure_text_layout_with_baseline(&scene.layers[0])
            .map_err(|error| format!("notation text: {error}"))?;
        let bounds = layout.bounds;
        if layout.visual_lines != 1 {
            return Err("notation measurement requires one shaped line".into());
        }
        let metrics = LineMetrics {
            left: bounds.left,
            top: bounds.top,
            right: bounds.right,
            bottom: bounds.bottom,
            baseline: baseline.ok_or("notation text has no shaped baseline")?,
        };
        self.cache.insert(key, metrics);
        Ok(metrics)
    }
}

fn expand_owner(
    owner: &mut Value,
    generated: &mut Vec<Value>,
    ids: &mut BTreeSet<String>,
    next_id: &mut usize,
    text_color: &Value,
    measurer: &mut TextMeasurer<'_>,
    total_layers: &mut usize,
) -> Result<(), String> {
    let duration = owner
        .get("duration_frames")
        .and_then(Value::as_u64)
        .ok_or("notation owner needs duration_frames")?;
    let elements = owner
        .get_mut("elements")
        .and_then(Value::as_array_mut)
        .ok_or("notation owner needs elements")?;
    for item in elements {
        let object = item
            .as_object_mut()
            .ok_or("motion element must be an object")?;
        let kind = object.get("kind").and_then(Value::as_str).unwrap_or("");
        if !matches!(kind, "code" | "latex") {
            continue;
        }
        let kind = kind.to_owned();
        let allowed_outer = [
            "id",
            "kind",
            "x",
            "y",
            "start_frame",
            "end_frame",
            "opacity",
            "color",
            "enter",
            "exit",
            "animate",
            "keyframes",
            "pivot",
            "effects",
            "reactive",
            "repeat",
            "depth",
            "text",
            "size",
        ];
        let allowed_code = [
            "language",
            "cell_width",
            "line_height",
            "padding",
            "tab_width",
            "line_numbers",
            "syntax_palette",
            "highlight_lines",
            "highlight_color",
        ];
        for field in object.keys() {
            // Code panels also accept typography and syntax-highlighting options.
            let supported = allowed_outer.contains(&field.as_str())
                || kind == "code" && allowed_code.contains(&field.as_str());
            if !supported {
                return Err(format!("{kind} node has unsupported field `{field}`"));
            }
        }
        let color = object.get("color").unwrap_or(text_color).clone();
        let mut body = if kind == "code" {
            super::code_node::build(object, &color, &mut |text, size| {
                measurer.measure(text, size)
            })?
        } else {
            super::latex_node::build(object, &color, &mut |text, size| {
                measurer.measure(text, size)
            })?
        };
        if body.elements.is_empty() {
            // Whitespace-only code is a valid transparent panel with a measurable footprint.
            body.elements
                .push(json!({"id":"empty","kind":"rect","x":0,"y":0,
                "width":1,"height":1,"color":[0,0,0,0]}));
        }
        *total_layers = total_layers
            .checked_add(body.elements.len())
            .ok_or("notation layer overflow")?;
        let limits = rve_scene::ResourceLimits::default();
        if *total_layers > limits.max_layers || generated.len() >= limits.max_compositions {
            return Err("notation expansion exceeds the scene resource budget".into());
        }
        let component_id = loop {
            let id = format!("notation-{}", *next_id);
            *next_id = next_id.checked_add(1).ok_or("notation ID overflow")?;
            if ids.insert(id.clone()) {
                break id;
            }
        };
        let component = json!({"id":component_id,"width":body.width,"height":body.height,
            "duration_frames":duration,"elements":body.elements});
        // Fail before retaining expansion beyond the normal scene budget.
        super::bounded_json_bytes(&component, false, limits.max_scene_bytes as usize)?;
        generated.push(component);
        for field in [
            "text",
            "size",
            "language",
            "cell_width",
            "line_height",
            "padding",
            "tab_width",
            "line_numbers",
            "syntax_palette",
            "highlight_lines",
            "highlight_color",
        ] {
            object.remove(field);
        }
        object.insert("kind".into(), json!("component"));
        object.insert("component".into(), json!(component_id));
        // Child glyphs already carry their own colors, including syntax highlighting.
        object.insert("color".into(), json!([1.0, 1.0, 1.0, 1.0]));
    }
    Ok(())
}

pub(crate) fn apply(document: &mut Value, root: &Path) -> Result<(), String> {
    let font = document
        .get("font")
        .cloned()
        .ok_or("motion composition needs font")?;
    let text_color = document
        .get("theme")
        .and_then(|theme| theme.get("text"))
        .cloned()
        .ok_or("motion composition needs theme text")?;
    let mut components = document
        .get_mut("components")
        .map(std::mem::take)
        .unwrap_or_else(|| json!([]));
    let components = components
        .as_array_mut()
        .ok_or("components must be an array")?;
    let mut ids = BTreeSet::new();
    for item in components.iter() {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            ids.insert(id.to_owned());
        }
    }
    let mut generated = Vec::new();
    let mut next_id = 0;
    let mut total_layers = 0;
    let mut measurer = TextMeasurer {
        root,
        font,
        renderer: None,
        cache: BTreeMap::new(),
    };
    for owner in components.iter_mut() {
        expand_owner(
            owner,
            &mut generated,
            &mut ids,
            &mut next_id,
            &text_color,
            &mut measurer,
            &mut total_layers,
        )?;
    }
    let scenes = document
        .get_mut("scenes")
        .and_then(Value::as_array_mut)
        .ok_or("composition needs scenes")?;
    for owner in scenes {
        expand_owner(
            owner,
            &mut generated,
            &mut ids,
            &mut next_id,
            &text_color,
            &mut measurer,
            &mut total_layers,
        )?;
    }
    if components
        .len()
        .checked_add(generated.len())
        .is_none_or(|count| count > rve_scene::ResourceLimits::default().max_compositions)
    {
        return Err("notation component count exceeds scene limit".into());
    }
    components.extend(generated);
    document["components"] = Value::Array(std::mem::take(components));
    Ok(())
}
