//! Look up one field of the scene schema by a dotted path, for agents that need a
//! single field's contract without reading the whole schema.
use serde_json::{Map, Value, json};

const MAX_REF_HOPS: usize = 32;

fn resolve<'a>(root: &'a Value, mut node: &'a Value) -> Result<&'a Value, String> {
    // Published schemas are acyclic at the `$ref` level here, but never trust that.
    for _ in 0..MAX_REF_HOPS {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return Ok(node);
        };
        let pointer = reference
            .strip_prefix('#')
            .ok_or("schema uses a non-local $ref")?;
        node = root
            .pointer(pointer)
            .ok_or_else(|| format!("dangling schema reference {reference}"))?;
    }
    Err("schema reference chain is too deep".into())
}

/// Every schema that can describe `node`'s value: itself, array items and union branches.
fn candidates<'a>(
    root: &'a Value,
    node: &'a Value,
    out: &mut Vec<&'a Value>,
    depth: usize,
) -> Result<(), String> {
    let node = resolve(root, node)?;
    out.push(node);
    if depth == 0 {
        return Ok(());
    }
    if let Some(items) = node.get("items") {
        candidates(root, items, out, depth - 1)?;
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        for branch in node
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            candidates(root, branch, out, depth - 1)?;
        }
    }
    Ok(())
}

fn properties(node: &Value) -> Option<&Map<String, Value>> {
    node.get("properties").and_then(Value::as_object)
}

/// Describe the field at `path` (for example `layers.transform.x` or `layers.content`).
pub(crate) fn explain(root: &Value, path: &str) -> Result<Value, String> {
    // Field paths come from CLI input and also appear in error reports.
    if path.len() > 1024 {
        return Err("schema field paths are limited to 1024 bytes".into());
    }
    let mut node = root;
    for segment in path.split('.').filter(|segment| !segment.is_empty()) {
        let mut options = Vec::new();
        candidates(root, node, &mut options, 4)?;
        let found = options
            .iter()
            .find_map(|option| properties(option)?.get(segment));
        node = match found {
            Some(next) => next,
            None => {
                let mut known: Vec<&str> = options
                    .iter()
                    .filter_map(|option| properties(option))
                    .flat_map(|map| map.keys().map(String::as_str))
                    .collect();
                known.sort_unstable();
                known.dedup();
                return Err(format!(
                    "no field `{segment}` in `{path}`; fields here: {}",
                    known.join(", ")
                ));
            }
        };
    }
    let mut options = Vec::new();
    candidates(root, node, &mut options, 4)?;
    let first = options[0];
    let mut fields: Vec<&str> = options
        .iter()
        .filter_map(|option| properties(option))
        .flat_map(|map| map.keys().map(String::as_str))
        .collect();
    fields.sort_unstable();
    fields.dedup();
    // Tagged unions carry their tag as a `type` property with a constant value.
    let mut variants: Vec<&Value> = options
        .iter()
        .filter_map(|option| properties(option)?.get("type"))
        .filter_map(|tag| tag.get("const").or_else(|| tag.get("enum")?.get(0)))
        .collect();
    variants.dedup();
    let mut report = json!({"path": path, "fields": fields});
    for key in [
        "description",
        "type",
        "enum",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
        "default",
        "required",
    ] {
        if let Some(value) = first.get(key) {
            report[key] = value.clone();
        }
    }
    // A property can document its own meaning next to a reference; prefer that
    // context over the referenced type's more general description.
    if let Some(description) = node.get("description") {
        report["description"] = description.clone();
    }
    if let Some(items) = first.get("items") {
        let items = resolve(root, items)?;
        // Include channel bounds for colours and vectors without expanding whole layer schemas.
        if matches!(
            items.get("type").and_then(Value::as_str),
            Some("number" | "integer")
        ) {
            report["items"] = items.clone();
        }
    }
    if !variants.is_empty() {
        report["variants"] = json!(variants);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::explain;
    use serde_json::json;

    #[test]
    fn camera_field_lookups_report_exclusive_bounds_from_the_selected_version() {
        let path = "layers.content.scene.camera.depth_of_field.focus_distance";
        let schema = rve_scene::schema_json_for_version(35).unwrap();
        assert_eq!(explain(&schema, path).unwrap()["exclusiveMinimum"], 0.0);
        assert!(explain(&rve_scene::schema_json_for_version(34).unwrap(), path).is_err());
        // An invalid, oversized path must not be copied into the error.
        assert!(explain(&schema, &"z".repeat(2048)).unwrap_err().len() < 100);
    }

    #[test]
    fn emissive_field_reports_the_number_and_range_of_channels() {
        let path = "layers.content.scene.materials.pbr.emissive_rgb";
        let result = explain(&rve_scene::schema_json_for_version(35).unwrap(), path).unwrap();
        assert_eq!(
            (result["minItems"].as_u64(), result["maxItems"].as_u64()),
            (Some(3), Some(3))
        );
        assert_eq!(result["items"]["type"], "number");
        assert_eq!(result["items"]["minimum"], 0.0);
        assert_eq!(result["items"]["maximum"], 1.0);
        assert!(explain(&rve_scene::schema_json_for_version(34).unwrap(), path).is_err());
    }

    #[test]
    fn reports_descriptions_for_scalar_and_referenced_scene_fields() {
        let schema = rve_scene::schema_json();
        assert_eq!(
            explain(&schema, "width").unwrap()["description"],
            "Canvas width in pixels."
        );
        assert_eq!(
            explain(&schema, "fps").unwrap()["description"],
            "Frame rate as positive numerator and denominator."
        );
    }

    #[test]
    fn walks_refs_arrays_and_tagged_unions() {
        let schema = json!({
            "properties": {"layers": {"type": "array", "items": {"$ref": "#/$defs/Layer"}}},
            "$defs": {
                "Layer": {"properties": {
                    "id": {"type": "string", "description": "Unique layer name."},
                    "content": {"$ref": "#/$defs/Content", "description": "Layer drawing."}}},
                "Content": {"description": "Generic drawing.", "oneOf": [
                    {"properties": {"type": {"const": "rect"}, "width": {"type": "number", "minimum": 0}}},
                    {"properties": {"type": {"const": "text"}, "text": {"type": "string"}}}]}
            }
        });
        let id = explain(&schema, "layers.id").unwrap();
        assert_eq!(id["description"], "Unique layer name.");
        let content = explain(&schema, "layers.content").unwrap();
        assert_eq!(content["description"], "Layer drawing.");
        assert_eq!(content["variants"], json!(["rect", "text"]));
        assert_eq!(content["fields"], json!(["text", "type", "width"]));
        assert_eq!(
            explain(&schema, "layers.content.width").unwrap()["minimum"],
            0
        );
        let error = explain(&schema, "layers.nope").unwrap_err();
        assert!(error.contains("content") && error.contains("id"), "{error}");
        assert_eq!(explain(&schema, "").unwrap()["fields"], json!(["layers"]));
    }
}
