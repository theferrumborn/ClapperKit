//! `docs/SCENE_REFERENCE.md` must name every field and tag of the current scene schema.

use serde_json::Value;
use std::collections::BTreeSet;

const REFERENCE: &str = include_str!("../../../docs/SCENE_REFERENCE.md");

/// Collect property names plus string `const`/`enum` values (variant tags and
/// enumerated choices) from everything reachable from `node`.
fn collect(root: &Value, node: &Value, seen: &mut BTreeSet<String>, names: &mut BTreeSet<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get("$ref")
                && seen.insert(reference.clone())
            {
                let target = reference.trim_start_matches('#');
                collect(
                    root,
                    root.pointer(target).expect("schema $ref resolves"),
                    seen,
                    names,
                );
            }
            if let Some(Value::Object(properties)) = map.get("properties") {
                names.extend(properties.keys().cloned());
            }
            if let Some(Value::String(tag)) = map.get("const") {
                names.insert(tag.clone());
            }
            if let Some(Value::Array(choices)) = map.get("enum") {
                names.extend(choices.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            for (key, child) in map {
                // `$defs` is only followed through `$ref`; defaults and descriptions are data.
                if !matches!(
                    key.as_str(),
                    "$defs" | "default" | "description" | "const" | "enum"
                ) {
                    collect(root, child, seen, names);
                }
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| collect(root, item, seen, names)),
        _ => {}
    }
}

#[test]
fn reference_names_every_schema_field_and_tag() {
    let schema = rve_scene::schema_json();
    let mut names = BTreeSet::new();
    collect(&schema, &schema, &mut BTreeSet::new(), &mut names);
    assert!(
        names.len() > 300,
        "schema walk found only {} names",
        names.len()
    );
    let missing: Vec<_> = names
        .iter()
        .filter(|name| !REFERENCE.contains(&format!("`{name}`")))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "docs/SCENE_REFERENCE.md does not mention {} of {} schema names: {}",
        missing.len(),
        names.len(),
        missing.join(", ")
    );
    let version = schema["properties"]["schema_version"]["const"].to_string();
    assert!(
        REFERENCE.contains(&format!("`schema_version` | `{version}`")),
        "docs/SCENE_REFERENCE.md does not state schema_version {version}"
    );
}

#[test]
fn documented_coordinate_and_ownership_fields_have_schema_descriptions() {
    let schema = rve_scene::schema_json();
    // These fields have semantics beyond their primitive JSON types.
    for pointer in [
        "/properties/width",
        "/properties/height",
        "/properties/fps",
        "/properties/authoring_instances",
        "/$defs/LiquidBlob/properties/center",
        "/$defs/ParticleEmitter/properties/origin",
        "/$defs/ParticleEmitter/properties/burst_count",
        "/$defs/AuthoringInstance/properties/owner_layer_id",
        "/$defs/AuthoringInstance/properties/subtree_digest",
    ] {
        let description = schema
            .pointer(pointer)
            .and_then(|field| field.get("description"));
        assert!(
            description
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty()),
            "missing description for {pointer}"
        );
    }
}
