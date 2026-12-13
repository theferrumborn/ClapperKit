//! Inspect the self-contained GLB subset that can be stored as one immutable project source.
use crate::{ImportError, ImportReport, inspect_bytes};
use serde_json::Value;

pub const MAX_STAGED_GLB_BYTES: u64 = rve_scene::MAX_GLB_ASSET_BYTES;

fn has_extensions(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_extensions),
        Value::Object(fields) => fields.iter().any(|(key, child)| match key.as_str() {
            // Application metadata carries no glTF resources or extension semantics.
            "extras" => false,
            "extensions" => child.as_object().is_none_or(|v| !v.is_empty()),
            "extensionsUsed" | "extensionsRequired" => {
                child.as_array().is_none_or(|v| !v.is_empty())
            }
            _ => has_extensions(child),
        }),
        _ => false,
    }
}

pub fn inspect_embedded_glb(bytes: &[u8]) -> Result<ImportReport, ImportError> {
    inspect_embedded(bytes, false)
}

/// Admit the punctual-light extension only at glTF root and node extension slots.
pub fn inspect_embedded_glb_with_scene_lights(bytes: &[u8]) -> Result<ImportReport, ImportError> {
    inspect_embedded(bytes, true)
}

fn inspect_embedded(bytes: &[u8], scene_lights: bool) -> Result<ImportReport, ImportError> {
    if bytes.len() as u64 > MAX_STAGED_GLB_BYTES {
        return Err(ImportError::TooLarge {
            max: MAX_STAGED_GLB_BYTES,
        });
    }
    // Check length before passing bytes to the existing borrowed glTF container parser.
    let length = u32::try_from(bytes.len()).map_err(|e| ImportError::Parse(e.to_string()))?;
    if bytes.len() < 28 || bytes.get(8..12) != Some(&length.to_le_bytes()) {
        return Err(ImportError::Parse("invalid GLB container length".into()));
    }
    {
        let glb =
            gltf::binary::Glb::from_slice(bytes).map_err(|e| ImportError::Parse(e.to_string()))?;
        let bin = glb
            .bin
            .as_ref()
            .ok_or_else(|| ImportError::Unsupported("GLB requires an embedded BIN chunk".into()))?;
        if !glb.json.len().is_multiple_of(4)
            || !bin.len().is_multiple_of(4)
            || glb
                .json
                .len()
                .checked_add(bin.len())
                .and_then(|n| n.checked_add(28))
                != Some(bytes.len())
        {
            return Err(ImportError::Parse(
                "expected one aligned JSON chunk and one aligned BIN chunk".into(),
            ));
        }
        let mut doc: Value =
            serde_json::from_slice(&glb.json).map_err(|e| ImportError::Parse(e.to_string()))?;
        if scene_lights {
            // Retain recursive rejection inside each admitted payload before removing its outer key.
            fn remove_punctual_extensions(object: &mut Value) -> Result<(), ImportError> {
                if let Some(extensions) =
                    object.get_mut("extensions").and_then(Value::as_object_mut)
                    && let Some(punctual) = extensions.remove("KHR_lights_punctual")
                    && has_extensions(&punctual)
                {
                    return Err(ImportError::Unsupported(
                        "nested extension dependencies are outside single-file staging".into(),
                    ));
                }
                Ok(())
            }
            remove_punctual_extensions(&mut doc)?;
            if let Some(nodes) = doc.get_mut("nodes").and_then(Value::as_array_mut) {
                for node in nodes {
                    remove_punctual_extensions(node)?;
                }
            }
            for key in ["extensionsUsed", "extensionsRequired"] {
                if let Some(entries) = doc.get_mut(key).and_then(Value::as_array_mut) {
                    entries.retain(|entry| entry.as_str() != Some("KHR_lights_punctual"));
                }
            }
        }
        if has_extensions(&doc) {
            return Err(ImportError::Unsupported(
                "extension dependencies are outside single-file staging".into(),
            ));
        }
        for key in ["buffers", "images"] {
            if let Some(items) = doc.get(key) {
                let items = items
                    .as_array()
                    .ok_or_else(|| ImportError::Parse(format!("expected a {key} array")))?;
                if items.iter().any(|v| v.get("uri").is_some()) {
                    return Err(ImportError::Unsupported(
                        "URI dependencies are outside single-file staging".into(),
                    ));
                }
            }
        }
    }
    // Release the structural JSON tree before validating the model and hashing its original bytes.
    inspect_bytes(bytes)
}
