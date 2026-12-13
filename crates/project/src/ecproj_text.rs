//! Inspect static EffectCraft text font requirements without claiming layout equivalence.
//!
//! Based on EffectCraft schema 2 at d6c9ad664342c19e1ed473b4356292647117be62.
//! EffectCraft resolves system fonts by family and style, whereas RVE requires
//! explicit, project-relative font assets. This module does not resolve files.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LAYERS: usize = 4096;
const MAX_RUNS: usize = 4096;

/// A requested face and the selected composition's layers which refer to it.
#[derive(Debug, Clone, Serialize)]
pub struct TextFontRequirement {
    pub family: String,
    pub style: String,
    pub layer_ids: Vec<u64>,
}

fn face(doc: &Value) -> Result<(String, String), String> {
    let obj = doc.as_object().ok_or("text style must be an object")?;
    // These are the upstream TextDoc / CharStyle serde defaults.
    let family = obj
        .get("font")
        .map(|v| v.as_str().ok_or("invalid text font"))
        .transpose()?
        .unwrap_or("Inter");
    let style = obj
        .get("style")
        .map(|v| v.as_str().ok_or("invalid text style"))
        .transpose()?
        .unwrap_or("Regular");
    if family.is_empty()
        || style.is_empty()
        || family.len() > 256
        || style.len() > 256
        || family.chars().chain(style.chars()).any(char::is_control)
    {
        return Err("text font family or style is invalid".into());
    }
    Ok((family.to_owned(), style.to_owned()))
}

/// List authored faces for static text in one EffectCraft composition.
///
/// Animated or expression-driven source text is rejected rather than reporting
/// an incomplete set. Renderer fallbacks, glyph coverage, font file identity,
/// rich-text layout and render equivalence are not established by this report.
pub fn inspect_text_fonts(
    input: &[u8],
    composition_id: u64,
) -> Result<Vec<TextFontRequirement>, String> {
    if input.len() as u64 > MAX_BYTES {
        return Err("EffectCraft document exceeds 16 MiB".into());
    }
    let root: Value =
        rve_scene::parse_exact_typed_json(input, MAX_BYTES).map_err(|e| e.to_string())?;
    if root.get("schema").and_then(Value::as_u64) != Some(2) {
        return Err("only EffectCraft schema 2 is supported".into());
    }
    let items = root
        .get("items")
        .and_then(Value::as_object)
        .ok_or("missing project items")?;
    let item = items
        .get(&composition_id.to_string())
        .ok_or("composition id not found")?;
    if item.get("id").and_then(Value::as_u64) != Some(composition_id) {
        return Err("composition id does not match item key".into());
    }
    let kind = item.get("kind").ok_or("composition kind missing")?;
    if kind.get("type").and_then(Value::as_str) != Some("Comp") {
        return Err("selected item is not a composition".into());
    }
    let layers = kind
        .get("layers")
        .and_then(Value::as_array)
        .ok_or("composition layers missing")?;
    if layers.len() > MAX_LAYERS {
        return Err("too many composition layers".into());
    }
    let mut requirements: BTreeMap<(String, String), BTreeSet<u64>> = BTreeMap::new();
    for layer in layers {
        if layer
            .get("source")
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            != Some("Text")
        {
            continue;
        }
        let id = layer
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("text layer id missing")?;
        let children = layer
            .get("props")
            .and_then(|p| p.get("children"))
            .and_then(Value::as_array)
            .ok_or("text layer properties missing")?;
        let mut groups = children
            .iter()
            .filter(|v| v.get("match").and_then(Value::as_str) == Some("text"));
        let group = groups.next().ok_or("text group missing")?;
        if groups.next().is_some() {
            return Err("duplicate text group".into());
        }
        let children = group
            .get("children")
            .and_then(Value::as_array)
            .ok_or("text group properties missing")?;
        let mut sources = children
            .iter()
            .filter(|v| v.get("match").and_then(Value::as_str) == Some("sourceText"));
        let source = sources.next().ok_or("sourceText missing")?;
        if sources.next().is_some() {
            return Err("duplicate sourceText".into());
        }
        if source
            .get("keys")
            .is_some_and(|keys| !keys.as_array().is_some_and(Vec::is_empty))
            || source.get("expr").is_some_and(|expr| !expr.is_null())
        {
            return Err(format!(
                "text layer {id} has animated or expression-driven source text"
            ));
        }
        let value = source.get("value").ok_or("sourceText value missing")?;
        let default_doc = serde_json::json!({});
        let doc = match value.get("t").and_then(Value::as_str) {
            Some("Text") => value.get("v").ok_or("text document missing")?,
            Some("Str") if value.get("v").and_then(Value::as_str).is_some() => &default_doc,
            _ => return Err("unsupported sourceText value".into()),
        };
        requirements.entry(face(doc)?).or_default().insert(id);
        if let Some(runs) = doc.get("runs") {
            let runs = runs.as_array().ok_or("invalid text style runs")?;
            if runs.len() > MAX_RUNS {
                return Err("too many text style runs".into());
            }
            for run in runs {
                let style = run.get("style").ok_or("text run style missing")?;
                requirements.entry(face(style)?).or_default().insert(id);
            }
        }
    }
    Ok(requirements
        .into_iter()
        .map(|((family, style), ids)| TextFontRequirement {
            family,
            style,
            layer_ids: ids.into_iter().collect(),
        })
        .collect())
}
