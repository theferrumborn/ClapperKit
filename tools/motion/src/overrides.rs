//! Non-destructive external overrides layer (`overrides_file` / `--overrides`) for `rve motion`,
//! inspired by ReelForge's human-override pattern.
//!
//! Lets editors or pipelines override element copy, coordinates, colors, timing, or scene
//! durations in a separate JSON file that survives re-generating `motion.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value};

use crate::Diagnostic;

const MAX_OVERRIDES_BYTES: u64 = 1_048_576;

const ALLOWED_ELEMENT_FIELDS: &[&str] = &[
    "text",
    "x",
    "y",
    "width",
    "height",
    "radius",
    "rx",
    "ry",
    "color",
    "opacity",
    "size",
    "max_width",
    "start_frame",
    "end_frame",
    "font",
    "screen_space",
];

const ALLOWED_SCENE_FIELDS: &[&str] = &[
    "duration_frames",
    "transition_frames",
    "transition",
    "transition_mode",
    "camera_drift",
];

#[derive(Default)]
struct OverridePatch {
    elements: BTreeMap<String, Map<String, Value>>,
    scenes: BTreeMap<String, Map<String, Value>>,
}

/// Remove an optional root `"overrides_file"` string from the motion document before variable
/// expansion or schema deserialization.
pub(crate) fn take_overrides_file(document: &mut Value) -> Result<Option<String>, String> {
    let Some(obj) = document.as_object_mut() else {
        return Ok(None);
    };
    let Some(raw) = obj.remove("overrides_file") else {
        return Ok(None);
    };
    let path = raw
        .as_str()
        .ok_or("`overrides_file` must be a project-relative path string")?
        .to_owned();
    if !rve_scene::safe_relative_path(&path) {
        return Err(format!(
            "`overrides_file` `{path}` must be a safe project-relative path"
        ));
    }
    Ok(Some(path))
}

fn merge_patch_bytes(
    target: &mut OverridePatch,
    bytes: &[u8],
    source_label: &str,
) -> Result<(), String> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|err| format!("invalid overrides file `{source_label}`: {err}"))?;
    let obj = root
        .as_object()
        .ok_or_else(|| format!("overrides file `{source_label}` must be a JSON object"))?;

    for (key, value) in obj {
        match key.as_str() {
            "elements" => {
                let map = value.as_object().ok_or_else(|| {
                    format!("overrides `{source_label}` field `elements` must be a JSON object")
                })?;
                for (elem_id, patch_val) in map {
                    let patch_obj = patch_val.as_object().ok_or_else(|| {
                        format!(
                            "overrides `{source_label}` `elements.{elem_id}` must be a JSON object"
                        )
                    })?;
                    for field in patch_obj.keys() {
                        if !ALLOWED_ELEMENT_FIELDS.contains(&field.as_str()) {
                            return Err(format!(
                                "overrides `{source_label}` `elements.{elem_id}` uses unsupported field `{field}` (allowed: {})",
                                ALLOWED_ELEMENT_FIELDS.join(", ")
                            ));
                        }
                    }
                    let entry = target.elements.entry(elem_id.clone()).or_default();
                    for (k, v) in patch_obj {
                        entry.insert(k.clone(), v.clone());
                    }
                }
            }
            "scenes" => {
                let map = value.as_object().ok_or_else(|| {
                    format!("overrides `{source_label}` field `scenes` must be a JSON object")
                })?;
                for (scene_id, patch_val) in map {
                    let patch_obj = patch_val.as_object().ok_or_else(|| {
                        format!(
                            "overrides `{source_label}` `scenes.{scene_id}` must be a JSON object"
                        )
                    })?;
                    for field in patch_obj.keys() {
                        if !ALLOWED_SCENE_FIELDS.contains(&field.as_str()) {
                            return Err(format!(
                                "overrides `{source_label}` `scenes.{scene_id}` uses unsupported field `{field}` (allowed: {})",
                                ALLOWED_SCENE_FIELDS.join(", ")
                            ));
                        }
                    }
                    let entry = target.scenes.entry(scene_id.clone()).or_default();
                    for (k, v) in patch_obj {
                        entry.insert(k.clone(), v.clone());
                    }
                }
            }
            other => {
                return Err(format!(
                    "overrides `{source_label}` contains unknown top-level key `{other}` (expected `elements` and/or `scenes`)"
                ));
            }
        }
    }
    Ok(())
}

/// Apply non-destructive overrides from `overrides_file` (relative to `base`) and/or an explicit
/// CLI `--overrides` file path (which merges on top of `overrides_file`).
///
/// Returns warning diagnostics (`code: "unused_override"`) for any override ID that does not match
/// an element or scene in the document.
pub(crate) fn apply(
    document: &mut Value,
    base: &Path,
    doc_overrides_rel: Option<&str>,
    explicit_overrides: Option<&Path>,
) -> Result<Vec<Diagnostic>, String> {
    if doc_overrides_rel.is_none() && explicit_overrides.is_none() {
        return Ok(Vec::new());
    }

    let mut patch = OverridePatch::default();
    if let Some(rel) = doc_overrides_rel {
        let bytes = rve_graphics::read_project_asset(base, Path::new(rel), MAX_OVERRIDES_BYTES)
            .map_err(|err| format!("cannot read overrides_file `{rel}`: {err}"))?;
        merge_patch_bytes(&mut patch, &bytes, rel)?;
    }
    if let Some(path) = explicit_overrides {
        let bytes = rve_project::read_bounded_file(path, MAX_OVERRIDES_BYTES)
            .map_err(|err| format!("cannot read overrides file `{}`: {err}", path.display()))?;
        merge_patch_bytes(&mut patch, &bytes, &path.display().to_string())?;
    }

    let mut matched_elements = BTreeSet::new();
    let mut matched_scenes = BTreeSet::new();

    if let Some(scenes) = document.get_mut("scenes").and_then(Value::as_array_mut) {
        for scene in scenes {
            let Some(scene_obj) = scene.as_object_mut() else {
                continue;
            };
            if let Some(scene_id) = scene_obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                && let Some(scene_patch) = patch.scenes.get(&scene_id)
            {
                matched_scenes.insert(scene_id);
                for (k, v) in scene_patch {
                    scene_obj.insert(k.clone(), v.clone());
                }
            }
            apply_element_patches(scene_obj, &patch.elements, &mut matched_elements);
        }
    }

    if let Some(components) = document.get_mut("components").and_then(Value::as_array_mut) {
        for comp in components {
            if let Some(comp_obj) = comp.as_object_mut() {
                apply_element_patches(comp_obj, &patch.elements, &mut matched_elements);
            }
        }
    }

    let mut diagnostics = Vec::new();
    for scene_id in patch.scenes.keys() {
        if !matched_scenes.contains(scene_id) {
            diagnostics.push(Diagnostic {
                severity: "warning".into(),
                code: "unused_override".into(),
                message: format!(
                    "override targets unknown scene `{scene_id}` (no scene with that id exists)"
                ),
            });
        }
    }
    for elem_id in patch.elements.keys() {
        if !matched_elements.contains(elem_id) {
            diagnostics.push(Diagnostic {
                severity: "warning".into(),
                code: "unused_override".into(),
                message: format!(
                    "override targets unknown element `{elem_id}` (no element with that id exists)"
                ),
            });
        }
    }

    Ok(diagnostics)
}

fn apply_element_patches(
    owner: &mut Map<String, Value>,
    element_patches: &BTreeMap<String, Map<String, Value>>,
    matched_elements: &mut BTreeSet<String>,
) {
    if element_patches.is_empty() {
        return;
    }
    let Some(elements) = owner.get_mut("elements").and_then(Value::as_array_mut) else {
        return;
    };
    for elem in elements {
        let Some(elem_obj) = elem.as_object_mut() else {
            continue;
        };
        let Some(id) = elem_obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        if let Some(elem_patch) = element_patches.get(&id) {
            matched_elements.insert(id);
            for (k, v) in elem_patch {
                elem_obj.insert(k.clone(), v.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("rve-motion-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn overrides_patch_element_and_scene_and_warn_on_unknown_id() {
        let dir = TestDir::new("ov1");
        let ov_path = dir.path().join("overrides.json");
        std::fs::write(
            &ov_path,
            serde_json::to_vec_pretty(&json!({
                "elements": {
                    "headline": {
                        "text": "Human Edited Title",
                        "x": 240.0,
                        "color": "accent"
                    },
                    "ghost-elem": {
                        "opacity": 0.5
                    }
                },
                "scenes": {
                    "intro": {
                        "duration_frames": 120
                    },
                    "missing-scene": {
                        "duration_frames": 60
                    }
                }
            }))
            .expect("serialize overrides"),
        )
        .expect("write overrides");

        let mut doc = json!({
            "overrides_file": "overrides.json",
            "scenes": [
                {
                    "id": "intro",
                    "duration_frames": 90,
                    "elements": [
                        { "id": "headline", "kind": "text", "text": "Original", "x": 100.0, "y": 200.0 }
                    ]
                }
            ]
        });

        let rel = take_overrides_file(&mut doc).expect("take overrides_file");
        assert_eq!(rel.as_deref(), Some("overrides.json"));
        assert!(doc.get("overrides_file").is_none());

        let diags = apply(&mut doc, dir.path(), rel.as_deref(), None).expect("apply overrides");
        assert_eq!(doc["scenes"][0]["duration_frames"], json!(120));
        assert_eq!(
            doc["scenes"][0]["elements"][0]["text"],
            json!("Human Edited Title")
        );
        assert_eq!(doc["scenes"][0]["elements"][0]["x"], json!(240.0));
        assert_eq!(doc["scenes"][0]["elements"][0]["color"], json!("accent"));
        assert_eq!(diags.len(), 2);
        assert!(diags.iter().all(|d| d.code == "unused_override"));
    }

    #[test]
    fn cli_overrides_merge_over_document_overrides_file() {
        let dir = TestDir::new("ov2");
        std::fs::write(
            dir.path().join("base.overrides.json"),
            r#"{"elements":{"title":{"text":"From File","x":100}}}"#,
        )
        .expect("write base overrides");
        let cli_ov = dir.path().join("cli.overrides.json");
        std::fs::write(&cli_ov, r#"{"elements":{"title":{"text":"From CLI"}}}"#)
            .expect("write cli overrides");

        let mut doc = json!({
            "scenes": [{
                "id": "s1",
                "duration_frames": 60,
                "elements": [{ "id": "title", "kind": "text", "text": "Orig", "x": 10 }]
            }]
        });

        let diags = apply(
            &mut doc,
            dir.path(),
            Some("base.overrides.json"),
            Some(&cli_ov),
        )
        .expect("apply layered overrides");
        assert!(diags.is_empty());
        assert_eq!(doc["scenes"][0]["elements"][0]["text"], json!("From CLI"));
        assert_eq!(doc["scenes"][0]["elements"][0]["x"], json!(100));
    }
}
