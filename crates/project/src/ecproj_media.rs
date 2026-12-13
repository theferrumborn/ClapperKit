//! Admission of a narrowly supported EffectCraft still-footage source.
//!
//! Source structure is based on EffectCraft revision
//! d6c9ad664342c19e1ed473b4356292647117be62. Admission does not read files.

use rve_scene::{Asset, AssetKind};
use serde_json::{Map, Value};

/// Still-image metadata for the native image layer and its project asset.
#[derive(Debug, Clone)]
pub struct StillFootage {
    pub asset: Asset,
    pub width: f64,
    pub height: f64,
}

fn object<'a>(value: &'a Value, name: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("EffectCraft {name} must be an object"))
}

fn known_fields(value: &Map<String, Value>, allowed: &[&str], name: &str) -> Result<(), String> {
    for key in value.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unsupported EffectCraft {name} field {key}"));
        }
    }
    Ok(())
}

fn require_default(value: &Map<String, Value>, key: &str, expected: Value) -> Result<(), String> {
    if value.get(key).is_some_and(|actual| actual != &expected) {
        return Err(format!(
            "unsupported EffectCraft footage interpretation {key}"
        ));
    }
    Ok(())
}

/// Resolve a `Footage` layer source to a plain project-relative PNG asset.
///
/// Callers must capture and validate the referenced file under the source
/// project root and verify that the scene's eventual root is the same before
/// publishing or rendering. This function does not follow paths, decode PNGs,
/// or establish colour/pixel equivalence with EffectCraft.
pub fn import_still_footage(
    items: &Map<String, Value>,
    source: &Value,
) -> Result<StillFootage, String> {
    let source = object(source, "layer source")?;
    known_fields(source, &["type", "item"], "layer source")?;
    if source.get("type").and_then(Value::as_str) != Some("Footage") {
        return Err("EffectCraft layer source is not footage".into());
    }
    let id = source
        .get("item")
        .and_then(Value::as_u64)
        .ok_or("invalid EffectCraft footage item id")?;
    let item = object(
        items
            .get(&id.to_string())
            .ok_or("EffectCraft footage item not found")?,
        "item",
    )?;
    known_fields(
        item,
        &["id", "name", "label", "comment", "parent", "kind", "proxy"],
        "item",
    )?;
    if item.get("id").and_then(Value::as_u64) != Some(id) {
        return Err("EffectCraft footage id does not match item key".into());
    }
    require_default(item, "proxy", Value::Null)?;
    let footage = object(
        item.get("kind").ok_or("missing EffectCraft footage kind")?,
        "footage",
    )?;
    known_fields(
        footage,
        &[
            "type",
            "path",
            "kind",
            "width",
            "height",
            "pixel_aspect",
            "frame_rate",
            "native_rate",
            "duration",
            "has_video",
            "has_audio",
            "alpha",
            "premul_color",
            "loop_count",
            "codec",
            "missing",
            "sequence",
            "color_profile",
            "layer",
            "fields",
            "invert_alpha",
            "linear_light",
            "preserve_rgb",
            "cineon",
            "data",
            "page",
            "alphabetical",
            "start_timecode",
            "file_timecode",
            "markers",
            "placed_page",
        ],
        "footage",
    )?;
    if footage.get("type").and_then(Value::as_str) != Some("Footage")
        || footage.get("kind").and_then(Value::as_str) != Some("Still")
    {
        return Err("only EffectCraft still footage is supported".into());
    }
    if footage.get("has_video").and_then(Value::as_bool) != Some(true)
        || footage.get("has_audio").and_then(Value::as_bool) != Some(false)
    {
        return Err("EffectCraft still footage must have image data and no audio".into());
    }
    if footage.get("pixel_aspect").and_then(Value::as_f64) != Some(1.0) {
        return Err("non-square EffectCraft footage is unsupported".into());
    }
    // The source's explicit alpha mode controls how the PNG is composited.
    if footage.get("alpha").and_then(Value::as_str) != Some("Straight") {
        return Err("only straight-alpha EffectCraft still footage is supported".into());
    }
    for (key, expected) in [
        ("alpha", Value::String("Straight".into())),
        ("missing", Value::Bool(false)),
        ("invert_alpha", Value::Bool(false)),
        ("linear_light", Value::Bool(false)),
        ("preserve_rgb", Value::Bool(false)),
        ("alphabetical", Value::Bool(false)),
        ("placed_page", Value::Bool(false)),
        ("fields", Value::String("Off".into())),
        ("page", Value::from(0)),
        ("loop_count", Value::from(1)),
        ("color_profile", Value::Null),
        ("layer", Value::Null),
        ("data", Value::Null),
    ] {
        require_default(footage, key, expected)?;
    }
    if footage
        .get("sequence")
        .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
    {
        return Err("EffectCraft image sequences are unsupported".into());
    }
    // Cineon settings are meaningful for other formats; reject them rather than assuming defaults.
    if footage.contains_key("cineon") {
        return Err("explicit EffectCraft Cineon interpretation is unsupported".into());
    }
    let width = footage
        .get("width")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0 && *v <= u64::from(u32::MAX))
        .ok_or("invalid EffectCraft footage width")?;
    let height = footage
        .get("height")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0 && *v <= u64::from(u32::MAX))
        .ok_or("invalid EffectCraft footage height")?;
    let path = footage
        .get("path")
        .and_then(Value::as_str)
        .ok_or("missing EffectCraft footage path")?;
    // URLs, control bytes, encoded traversal and absolute paths cannot name captured project assets.
    if !rve_scene::safe_relative_path(path)
        || path.trim() != path
        || path
            .chars()
            .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
        || !path.to_ascii_lowercase().ends_with(".png")
    {
        return Err("EffectCraft still path must be a plain project-relative PNG".into());
    }
    Ok(StillFootage {
        asset: Asset {
            id: format!("ec_footage_{id}"),
            path: path.into(),
            kind: AssetKind::Png,
        },
        width: width as f64,
        height: height as f64,
    })
}
