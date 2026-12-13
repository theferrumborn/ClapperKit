//! Every property in the current schema carries a reader-facing description.
use serde_json::Value;

fn missing_descriptions(node: &Value, path: &str, missing: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(properties) = map.get("properties").and_then(Value::as_object) {
                for (name, property) in properties {
                    let property_path = format!("{path}/properties/{name}");
                    if !property
                        .get("description")
                        .and_then(Value::as_str)
                        .is_some_and(|description| !description.trim().is_empty())
                    {
                        missing.push(property_path);
                    }
                }
            }
            // Defaults are user data, not nested schema declarations.
            for (name, child) in map {
                if name != "default" {
                    missing_descriptions(child, &format!("{path}/{name}"), missing);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                missing_descriptions(item, &format!("{path}/{index}"), missing);
            }
        }
        _ => {}
    }
}

#[test]
fn every_current_schema_property_has_a_description() {
    let schema = rve_scene::schema_json();
    let mut missing = Vec::new();
    missing_descriptions(&schema, "", &mut missing);
    assert!(
        missing.is_empty(),
        "current schema has {} properties without descriptions:\n{}",
        missing.len(),
        missing.join("\n")
    );
}

#[test]
fn description_guard_checks_nested_and_referenced_schema_properties() {
    let schema = serde_json::json!({
        "$defs": {"Example": {"properties": {"named": {"type":"number"}}}},
        "properties": {"outer": {"$ref":"#/$defs/Example", "description":"Example object."}}
    });
    let mut missing = Vec::new();
    missing_descriptions(&schema, "", &mut missing);
    assert_eq!(missing, ["/$defs/Example/properties/named"]);
}

#[test]
fn generated_variant_discriminators_identify_the_selected_variant() {
    let schema = rve_scene::schema_json();
    let variants = schema["$defs"]["Content"]["oneOf"]
        .as_array()
        .expect("content has tagged variants");
    let rectangle = variants
        .iter()
        .find(|branch| branch["properties"]["type"]["const"] == "rect")
        .expect("rectangle variant exists");
    assert_eq!(
        rectangle["properties"]["type"]["description"],
        "Selects the rect variant."
    );
}
