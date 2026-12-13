//! Deterministic CLI-only substitutions for explicitly declared variables.
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const MAX_VARIABLES: usize = 256;
const MAX_BINDINGS: usize = 4096;
const MAX_BOUND_VALUE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    id: String,
    #[serde(rename = "type")]
    kind: Kind,
    default: Value,
    #[serde(default)]
    options: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    String,
    Color,
    Number,
    Boolean,
    Enum,
    Font,
    Image,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    pointer: String,
    variable: String,
    #[serde(default)]
    field: Option<String>,
}

fn validate_value(decl: &Declaration, value: &Value) -> Result<(), String> {
    let valid = match decl.kind {
        Kind::String | Kind::Color => value.is_string(),
        Kind::Number => value.as_f64().is_some_and(f64::is_finite),
        Kind::Boolean => value.is_boolean(),
        Kind::Enum => value
            .as_str()
            .is_some_and(|s| decl.options.iter().any(|o| o == s)),
        // Font strings are family fallbacks; object sources are local project paths.
        Kind::Font => {
            value.as_str().is_some_and(|s| !s.is_empty())
                || value.as_object().is_some_and(|object| {
                    object
                        .get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                        && object
                            .get("source")
                            .and_then(Value::as_str)
                            .is_some_and(rve_scene::safe_relative_path)
                })
        }
        // Image paths stay rooted; fit is bound explicitly to a visual element.
        Kind::Image => {
            value.as_str().is_some_and(rve_scene::safe_relative_path)
                || value.as_object().is_some_and(|object| {
                    object
                        .get("url")
                        .and_then(Value::as_str)
                        .is_some_and(rve_scene::safe_relative_path)
                        && object.get("alt").is_none_or(Value::is_string)
                        && object.get("fit").is_none_or(|fit| {
                            matches!(
                                fit.as_str(),
                                Some("fill" | "contain" | "cover" | "none" | "scale-down")
                            )
                        })
                })
        }
    };
    if valid {
        Ok(())
    } else {
        Err(format!(
            "variable `{}` has an invalid value for its declared type",
            decl.id
        ))
    }
}

fn binding_value<'a>(
    decl: &Declaration,
    value: &'a Value,
    field: Option<&str>,
) -> Result<&'a Value, String> {
    match decl.kind {
        Kind::Font | Kind::Image => {
            let default_field = if matches!(decl.kind, Kind::Font) {
                "name"
            } else {
                "url"
            };
            let field = field.unwrap_or(default_field);
            let allowed = if matches!(decl.kind, Kind::Font) {
                matches!(field, "name" | "source")
            } else {
                matches!(field, "url" | "alt" | "fit")
            };
            if !allowed {
                return Err(format!(
                    "variable `{}` does not expose field `{field}`",
                    decl.id
                ));
            }
            if value.is_string() && field == default_field {
                return Ok(value);
            }
            if matches!(decl.kind, Kind::Image) && field == "fit" && value.get("fit").is_none() {
                // A string or object without fit retains the historical fill default.
                static FILL: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
                return Ok(FILL.get_or_init(|| Value::String("fill".into())));
            }
            value
                .get(field)
                .ok_or_else(|| format!("variable `{}` has no `{field}` field", decl.id))
        }
        _ if field.is_none() => Ok(value),
        _ => Err(format!(
            "scalar variable `{}` does not expose fields",
            decl.id
        )),
    }
}

/// Resolve declared defaults and explicit overrides before applying any bindings.
// Production also retains the values for signal evaluation.
#[cfg(test)]
pub(crate) fn resolve(document: Value, overrides: &Map<String, Value>) -> Result<Value, String> {
    resolve_with_values(document, overrides).map(|(document, _)| document)
}

/// Keep validated defaults/overrides available to deterministic CLI signal evaluation.
pub(crate) fn resolve_with_values(
    mut document: Value,
    overrides: &Map<String, Value>,
) -> Result<(Value, Map<String, Value>), String> {
    let root = document
        .as_object_mut()
        .ok_or("motion composition must be a JSON object")?;
    let declarations: Vec<Declaration> = serde_json::from_value(
        root.remove("variables")
            .unwrap_or_else(|| Value::Array(vec![])),
    )
    .map_err(|e| format!("invalid variables: {e}"))?;
    let bindings: Vec<Binding> = serde_json::from_value(
        root.remove("bindings")
            .unwrap_or_else(|| Value::Array(vec![])),
    )
    .map_err(|e| format!("invalid bindings: {e}"))?;
    if declarations.len() > MAX_VARIABLES || bindings.len() > MAX_BINDINGS {
        return Err("variable or binding count exceeds the allowed limit".into());
    }
    let mut values = BTreeMap::new();
    for decl in &declarations {
        // Restrict IDs to stable ASCII names so errors and agent input remain unambiguous.
        if decl.id.is_empty()
            || decl.id.len() > 128
            || !decl
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(format!("invalid variable id `{}`", decl.id));
        }
        if matches!(decl.kind, Kind::Enum)
            && (decl.options.is_empty()
                || decl.options.len() > 256
                || decl.options.iter().collect::<BTreeSet<_>>().len() != decl.options.len())
        {
            return Err(format!(
                "enum variable `{}` needs unique, nonempty options",
                decl.id
            ));
        }
        if !matches!(decl.kind, Kind::Enum) && !decl.options.is_empty() {
            return Err(format!(
                "non-enum variable `{}` cannot declare options",
                decl.id
            ));
        }
        validate_value(decl, &decl.default)?;
        let value = overrides.get(&decl.id).unwrap_or(&decl.default);
        validate_value(decl, value)?;
        if values.insert(decl.id.as_str(), (decl, value)).is_some() {
            return Err(format!("duplicate variable `{}`", decl.id));
        }
    }
    if let Some(id) = overrides
        .keys()
        .find(|id| !values.contains_key(id.as_str()))
    {
        return Err(format!("override for undeclared variable `{id}`"));
    }
    let mut used = BTreeSet::new();
    let mut bound_bytes = 0_usize;
    for binding in &bindings {
        if binding.pointer.len() > 4096
            || !binding.pointer.starts_with('/')
            || !used.insert(binding.pointer.as_str())
        {
            return Err(format!(
                "invalid or duplicate binding pointer `{}`",
                binding.pointer
            ));
        }
        let (decl, value) = values.get(binding.variable.as_str()).ok_or_else(|| {
            format!(
                "binding references undeclared variable `{}`",
                binding.variable
            )
        })?;
        let value = binding_value(decl, value, binding.field.as_deref())?;
        // Only existing scalar leaves may be replaced; object structure and array sizes stay fixed.
        let target = document
            .pointer(&binding.pointer)
            .ok_or_else(|| format!("binding target `{}` does not exist", binding.pointer))?;
        let compatible = (target.is_string() && value.is_string())
            || (target.is_number() && value.is_number())
            || (target.is_boolean() && value.is_boolean());
        if !compatible {
            return Err(format!(
                "binding target `{}` has an incompatible type",
                binding.pointer
            ));
        }
        // Charge each replacement, not just each declaration, before cloning values.
        bound_bytes = bound_bytes
            .checked_add(value.as_str().map_or(16, str::len))
            .ok_or("variable binding byte count overflow")?;
        if bound_bytes > MAX_BOUND_VALUE_BYTES {
            return Err("variable bindings exceed 8 MiB of replacement data".into());
        }
    }
    for binding in &bindings {
        let (decl, value) = values
            .get(binding.variable.as_str())
            .ok_or("variable disappeared")?;
        let value = binding_value(decl, value, binding.field.as_deref())?;
        let target = document
            .pointer_mut(&binding.pointer)
            .ok_or("binding target disappeared")?;
        *target = value.clone();
    }
    for (decl, value) in values.values() {
        if !matches!(decl.kind, Kind::Image)
            || value
                .get("fit")
                .and_then(Value::as_str)
                .is_none_or(|fit| fit == "fill")
        {
            continue;
        }
        let expected_path = binding_value(decl, value, Some("url"))?
            .as_str()
            .ok_or("invalid image URL")?;
        let mut applied = false;
        for binding in bindings
            .iter()
            .filter(|b| b.variable == decl.id && b.field.as_deref() == Some("fit"))
        {
            let parts: Vec<_> = binding.pointer.split('/').collect();
            if parts.len() != 6
                || parts[1] != "scenes"
                || parts[2].parse::<usize>().is_err()
                || parts[3] != "elements"
                || parts[4].parse::<usize>().is_err()
                || parts[5] != "fit"
            {
                return Err("image fit binding must target a scene element fit".into());
            }
            let parent = binding
                .pointer
                .strip_suffix("/fit")
                .and_then(|p| document.pointer(p))
                .ok_or("image fit binding must target an element fit")?;
            let id = parent
                .get("asset")
                .and_then(Value::as_str)
                .ok_or("image fit binding requires an image asset")?;
            let asset_matches = document
                .get("assets")
                .and_then(Value::as_array)
                .is_some_and(|assets| {
                    assets.iter().any(|asset| {
                        asset.get("id").and_then(Value::as_str) == Some(id)
                            && asset.get("kind").and_then(Value::as_str) == Some("png")
                            && asset.get("path").and_then(Value::as_str) == Some(expected_path)
                    })
                });
            if parent.get("kind").and_then(Value::as_str) != Some("image") || !asset_matches {
                return Err(format!(
                    "image variable `{}` fit must target its bound image asset",
                    decl.id
                ));
            }
            applied = true;
        }
        if !applied {
            return Err(format!(
                "image variable `{}` requires an explicit fit binding",
                decl.id
            ));
        }
    }
    let resolved = values
        .into_iter()
        .map(|(id, (_, value))| (id.to_owned(), value.clone()))
        .collect();
    Ok((document, resolved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn image_fit_binding_is_applied_only_to_its_real_asset() {
        let input = json!({
            "variables":[{"id":"picture","type":"image","default":{"url":"assets/a.png","fit":"cover"}}],
            "bindings":[
                {"pointer":"/assets/0/path","variable":"picture","field":"url"},
                {"pointer":"/scenes/0/elements/0/fit","variable":"picture","field":"fit"}
            ],
            "assets":[{"id":"photo","kind":"png","path":"assets/old.png"}],
            "scenes":[{"elements":[{"kind":"image","asset":"photo","fit":"fill"}]}]
        });
        let result = resolve(input.clone(), &Map::new()).unwrap();
        assert_eq!(result["scenes"][0]["elements"][0]["fit"], "cover");
        let result = resolve(
            input.clone(),
            json!({"picture":"assets/b.png"}).as_object().unwrap(),
        )
        .unwrap();
        assert_eq!(result["scenes"][0]["elements"][0]["fit"], "fill");
        let mut unbound = input.clone();
        unbound["bindings"].as_array_mut().unwrap().pop();
        assert!(
            resolve(unbound, &Map::new())
                .unwrap_err()
                .contains("explicit fit binding")
        );
        let mut wrong_asset = input;
        wrong_asset["scenes"][0]["elements"][0]["asset"] = json!("other");
        assert!(
            resolve(wrong_asset, &Map::new())
                .unwrap_err()
                .contains("bound image asset")
        );
    }

    fn fixture() -> Value {
        json!({
            "variables": [
                {"id":"headline", "type":"string", "default":"Hello"},
                {"id":"width", "type":"number", "default":20},
                {"id":"enabled", "type":"boolean", "default":true},
                {"id":"theme", "type":"enum", "default":"dark", "options":["dark","light"]},
                {"id":"color", "type":"color", "default":"#ffffff"}
            ],
            "bindings": [
                {"pointer":"/text", "variable":"headline"},
                {"pointer":"/layers/0/width", "variable":"width"},
                {"pointer":"/visible", "variable":"enabled"},
                {"pointer":"/theme", "variable":"theme"},
                {"pointer":"/color", "variable":"color"}
            ],
            "text":"placeholder", "layers":[{"width":10}], "visible":false, "theme":"placeholder", "color":"#000000"
        })
    }

    #[test]
    fn defaults_and_overrides_replace_only_declared_scalar_leaves() {
        let defaults = resolve(fixture(), &Map::new()).unwrap();
        assert_eq!(defaults["text"], "Hello");
        assert_eq!(defaults["layers"][0]["width"], 20);
        assert_eq!(defaults["color"], "#ffffff");
        let overrides = json!({"headline":"Merhaba", "width":42, "enabled":false, "theme":"light"})
            .as_object()
            .unwrap()
            .clone();
        let actual = resolve(fixture(), &overrides).unwrap();
        assert_eq!(actual["text"], "Merhaba");
        assert_eq!(actual["layers"][0]["width"], 42);
        assert_eq!(actual["visible"], false);
        assert_eq!(actual["theme"], "light");
        assert!(actual.get("variables").is_none());
    }

    #[test]
    fn rejects_unknown_wrong_type_and_invalid_enum_values() {
        for input in [
            json!({"missing":1}),
            json!({"width":"large"}),
            json!({"theme":"other"}),
            json!({"color":5}),
        ] {
            assert!(resolve(fixture(), input.as_object().unwrap()).is_err());
        }
    }

    #[test]
    fn rejects_missing_duplicate_and_non_scalar_binding_targets() {
        for pointer in ["/missing", "/layers", "/variables/0/default", ""] {
            let mut value = fixture();
            value["bindings"][0]["pointer"] = json!(pointer);
            assert!(resolve(value, &Map::new()).is_err(), "{pointer}");
        }
        let mut value = fixture();
        value["bindings"]
            .as_array_mut()
            .unwrap()
            .push(json!({"pointer":"/text","variable":"headline"}));
        assert!(
            resolve(value, &Map::new())
                .unwrap_err()
                .contains("duplicate")
        );
    }

    #[test]
    fn rejects_duplicate_names_and_invalid_defaults_even_if_overridden() {
        let mut value = fixture();
        value["variables"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"width","type":"number","default":1}));
        assert!(
            resolve(value, &Map::new())
                .unwrap_err()
                .contains("duplicate")
        );
        let mut value = fixture();
        value["variables"][1]["default"] = json!("bad");
        assert!(resolve(value, json!({"width":5}).as_object().unwrap()).is_err());
    }

    #[test]
    fn rejects_repeated_values_that_exceed_the_binding_budget() {
        let mut value = fixture();
        value["variables"][0]["default"] = json!("x".repeat(MAX_BOUND_VALUE_BYTES + 1));
        assert!(resolve(value, &Map::new()).unwrap_err().contains("8 MiB"));
    }

    #[test]
    fn asset_variable_objects_bind_local_paths_and_family_names() {
        let input = json!({
            "variables": [
                {"id":"font", "type":"font", "default":{"name":"Noto Sans", "source":"assets/font.ttf"}},
                {"id":"image", "type":"image", "default":{"url":"assets/photo.png", "alt":"Portrait", "fit":"fill"}}
            ],
            "bindings": [
                {"pointer":"/font/family", "variable":"font", "field":"name"},
                {"pointer":"/font/path", "variable":"font", "field":"source"},
                {"pointer":"/assets/0/path", "variable":"image", "field":"url"},
                {"pointer":"/caption", "variable":"image", "field":"alt"}
            ],
            "font":{"family":"old", "path":"old.ttf"},
            "assets":[{"path":"old.png"}], "caption":"old"
        });
        let result = resolve(input.clone(), &Map::new()).unwrap();
        assert_eq!(result["font"]["family"], "Noto Sans");
        assert_eq!(result["font"]["path"], "assets/font.ttf");
        assert_eq!(result["assets"][0]["path"], "assets/photo.png");
        assert_eq!(result["caption"], "Portrait");
        let values = json!({"font":{"name":"Serif","source":"fonts/serif.ttf"}, "image":{"url":"assets/other.png", "alt":"Other"}});
        let result = resolve(input, values.as_object().unwrap()).unwrap();
        assert_eq!(result["font"]["path"], "fonts/serif.ttf");
        assert_eq!(result["assets"][0]["path"], "assets/other.png");
    }

    #[test]
    fn asset_variable_fallbacks_and_rejections_are_explicit() {
        let input = json!({
            "variables": [{"id":"f","type":"font","default":"Sans"}, {"id":"i","type":"image","default":"assets/photo.png"}],
            "bindings": [{"pointer":"/family","variable":"f"},{"pointer":"/image","variable":"i"}],
            "family":"old", "image":"old"
        });
        let result = resolve(input.clone(), &Map::new()).unwrap();
        assert_eq!(result["family"], "Sans");
        assert_eq!(result["image"], "assets/photo.png");
        for bad in [
            json!({"i":"../secret.png"}),
            json!({"i":"https://example.com/a.png"}),
            json!({"i":{"url":"assets/a.png","fit":"cover"}}),
            json!({"i":{"url":"assets/a.png","alt":5}}),
            json!({"f":{"name":"Font","source":"../font.ttf"}}),
            json!({"f":{"name":"Font"}}),
        ] {
            assert!(
                resolve(input.clone(), bad.as_object().unwrap()).is_err(),
                "{bad}"
            );
        }
        let mut missing = input.clone();
        missing["bindings"][0]["field"] = json!("source");
        assert!(
            resolve(missing, &Map::new())
                .unwrap_err()
                .contains("no `source`")
        );
        let mut scalar_field = fixture();
        scalar_field["bindings"][0]["field"] = json!("name");
        assert!(
            resolve(scalar_field, &Map::new())
                .unwrap_err()
                .contains("does not expose")
        );
    }
}
