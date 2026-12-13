//! Expand typed component parameters into bounded, deterministic native definitions.
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const MAX_EXPANDED_BYTES: usize = 8 * 1024 * 1024;

// Production retains the resolved contexts; this convenience wrapper is test-only.
#[cfg(test)]
pub(crate) fn expand(document: Value) -> Result<Value, String> {
    expand_with_contexts(document).map(|(document, _)| document)
}

/// Retain each variant's resolved local variables for scoped signal bindings.
pub(crate) fn expand_with_contexts(
    mut document: Value,
) -> Result<(Value, super::signals::ComponentContexts), String> {
    let components = document
        .get("components")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_parameters = components.iter().any(|c| {
        c.get("variables").is_some() || c.get("bindings").is_some() || has_params(c.get("elements"))
    }) || document
        .get("scenes")
        .and_then(Value::as_array)
        .is_some_and(|scenes| scenes.iter().any(|s| has_params(s.get("elements"))));
    if !has_parameters {
        let mut contexts = BTreeMap::new();
        for component in &components {
            let id = component
                .get("id")
                .and_then(Value::as_str)
                .ok_or("component needs an id")?;
            if contexts
                .insert(
                    id.to_owned(),
                    super::signals::ComponentContext {
                        original_id: id.to_owned(),
                        variables: Map::new(),
                    },
                )
                .is_some()
            {
                return Err(format!("duplicate component id `{id}`"));
            }
        }
        return Ok((document, contexts));
    }
    let mut definitions = BTreeMap::new();
    for component in components {
        let id = component
            .get("id")
            .and_then(Value::as_str)
            .ok_or("component needs an id")?
            .to_owned();
        if id.is_empty()
            || id.len() > 100
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(format!("invalid component id `{id}`"));
        }
        if definitions.insert(id.clone(), component).is_some() {
            return Err(format!("duplicate component id `{id}`"));
        }
    }
    let mut expansion = Expansion {
        definitions,
        variants: Vec::new(),
        cache: BTreeMap::new(),
        stack: Vec::new(),
        bytes: 0,
        contexts: BTreeMap::new(),
    };
    let scenes = document
        .get_mut("scenes")
        .and_then(Value::as_array_mut)
        .ok_or("composition needs scenes")?;
    for scene in scenes {
        expansion.elements(scene.get_mut("elements"))?;
    }
    // Validate and preserve even unused definitions, including their default variants.
    for id in expansion.definitions.keys().cloned().collect::<Vec<_>>() {
        expansion.variant(&id, &Map::new())?;
    }
    document["components"] = Value::Array(expansion.variants);
    Ok((document, expansion.contexts))
}

fn has_params(elements: Option<&Value>) -> bool {
    elements
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.get("params").is_some()))
}

struct Expansion {
    definitions: BTreeMap<String, Value>,
    variants: Vec<Value>,
    cache: BTreeMap<(String, String), String>,
    stack: Vec<String>,
    bytes: usize,
    contexts: super::signals::ComponentContexts,
}

impl Expansion {
    fn elements(&mut self, elements: Option<&mut Value>) -> Result<(), String> {
        let elements = elements
            .and_then(Value::as_array_mut)
            .ok_or("component or scene needs elements")?;
        for element in elements {
            let object = element
                .as_object_mut()
                .ok_or("component element must be an object")?;
            let params = object.remove("params");
            if object.get("kind").and_then(Value::as_str) != Some("component") {
                if params.is_some() {
                    return Err("params require a component element".into());
                }
                continue;
            }
            let id = object
                .get("component")
                .and_then(Value::as_str)
                .ok_or("component element needs a component id")?
                .to_owned();
            let overrides = match params {
                None => Map::new(),
                Some(Value::Object(value)) => value,
                Some(_) => return Err("component params must be an object".into()),
            };
            let variant = self.variant(&id, &overrides)?;
            object.insert("component".into(), Value::String(variant));
        }
        Ok(())
    }

    fn variant(&mut self, id: &str, overrides: &Map<String, Value>) -> Result<String, String> {
        let key = (
            id.to_owned(),
            serde_json::to_string(overrides).map_err(|e| e.to_string())?,
        );
        if self.stack.iter().any(|entry| entry == id) {
            return Err(format!("component cycle at `{id}`"));
        }
        if let Some(value) = self.cache.get(&key) {
            return Ok(value.clone());
        }
        let limits = rve_scene::ResourceLimits::default();
        if self.stack.len() >= limits.max_composition_depth
            || self.variants.len() + self.stack.len() >= limits.max_compositions
        {
            return Err("component variant count or nesting exceeds scene limit".into());
        }
        let original = self
            .definitions
            .get(id)
            .ok_or_else(|| format!("unknown component `{id}`"))?;
        let size = serde_json::to_vec(original)
            .map_err(|e| e.to_string())?
            .len();
        self.bytes = self
            .bytes
            .checked_add(size)
            .ok_or("component expansion byte overflow")?;
        if self.bytes > MAX_EXPANDED_BYTES {
            return Err("component expansion exceeds 8 MiB".into());
        }
        let (mut value, variables) =
            super::variables::resolve_with_values(original.clone(), overrides)
                .map_err(|e| format!("component `{id}`: {e}"))?;
        let resolved_size = serde_json::to_vec(&value).map_err(|e| e.to_string())?.len();
        self.bytes = self
            .bytes
            .checked_add(resolved_size.saturating_sub(size))
            .ok_or("component expansion byte overflow")?;
        if self.bytes > MAX_EXPANDED_BYTES {
            return Err("component expansion exceeds 8 MiB".into());
        }
        self.stack.push(id.to_owned());
        self.elements(value.get_mut("elements"))?;
        self.stack.pop();
        // Output names are independent of author names and cannot collide with fit IDs.
        let name = format!("variant-{}", self.variants.len());
        value["id"] = Value::String(name.clone());
        self.contexts.insert(
            name.clone(),
            super::signals::ComponentContext {
                original_id: id.to_owned(),
                variables,
            },
        );
        self.variants.push(value);
        self.cache.insert(key, name.clone());
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"components":[{"id":"badge","width":10,"height":10,"duration_frames":10,
          "variables":[{"id":"paint","type":"color","default":"#ffffff"}],
          "bindings":[{"pointer":"/elements/0/color","variable":"paint"}],
          "elements":[{"id":"tile","kind":"rect","x":0,"y":0,"width":10,"height":10,"color":"#ffffff"}]}],
          "scenes":[{"elements":[{"id":"a","kind":"component","component":"badge","params":{"paint":"#ff0000"}},
                                   {"id":"b","kind":"component","component":"badge","params":{"paint":"#0000ff"}}]}]})
    }
    #[test]
    fn expands_typed_variants_and_preserves_old_documents() {
        let input = fixture();
        let result = expand(input.clone()).unwrap();
        assert_eq!(result, expand(input).unwrap());
        assert_ne!(
            result["scenes"][0]["elements"][0]["component"],
            result["scenes"][0]["elements"][1]["component"]
        );
        assert_eq!(result["components"][0]["elements"][0]["color"], "#ff0000");
        assert_eq!(result["components"][1]["elements"][0]["color"], "#0000ff");
        let old = json!({"components":[{"id":"old","elements":[]}],"scenes":[]});
        assert_eq!(expand(old.clone()).unwrap(), old);
    }
    #[test]
    fn rejects_unknown_and_wrong_type_and_nested_cycles() {
        let mut input = fixture();
        input["scenes"][0]["elements"][0]["params"] = json!({"unknown":2});
        assert!(expand(input.clone()).unwrap_err().contains("undeclared"));
        input["scenes"][0]["elements"][0]["params"] = json!({"paint":3});
        assert!(expand(input.clone()).unwrap_err().contains("invalid value"));
        input["scenes"][0]["elements"][0]["params"] = json!({});
        input["components"][0]["elements"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"nested","kind":"component","component":"badge"}));
        assert!(expand(input).unwrap_err().contains("cycle"));
    }

    #[test]
    fn rejects_variant_expansion_above_native_composition_budget() {
        let mut input = fixture();
        input["components"][0]["variables"][0] =
            json!({"id":"paint","type":"string","default":"white"});
        let count = rve_scene::ResourceLimits::default().max_compositions + 1;
        input["scenes"][0]["elements"] = Value::Array((0..count).map(|i|
            json!({"id":format!("e{i}"),"kind":"component","component":"badge","params":{"paint":format!("v{i}")}})
        ).collect());
        assert!(expand(input).unwrap_err().contains("scene limit"));
    }
}
