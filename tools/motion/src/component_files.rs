//! Load reusable component definitions from bounded, project-rooted JSON files.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 128;
const MAX_DEPTH: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentFile {
    #[serde(default)]
    component_files: Vec<String>,
    components: Vec<Value>,
}

pub(crate) fn load(document: Value, root: &Path) -> Result<Value, String> {
    load_with_evidence(document, root).map(|(document, _)| document)
}

// Capture the bytes actually parsed, including nested imports, without rereading files.
pub(crate) fn load_with_evidence(
    mut document: Value,
    root: &Path,
) -> Result<(Value, Vec<(String, String)>), String> {
    let object = document
        .as_object_mut()
        .ok_or("motion composition must be a JSON object")?;
    let Some(files) = object.remove("component_files") else {
        return Ok((document, Vec::new()));
    };
    let files: Vec<String> =
        serde_json::from_value(files).map_err(|e| format!("invalid component_files: {e}"))?;
    let mut loader = Loader {
        root,
        visited: BTreeSet::new(),
        active: BTreeSet::new(),
        total: 0,
        definitions: Vec::new(),
        evidence: Vec::new(),
    };
    for path in files {
        loader.visit(&path, 0)?;
    }
    let object = document
        .as_object_mut()
        .ok_or("motion composition must be a JSON object")?;
    let components = object
        .entry("components")
        .or_insert_with(|| Value::Array(Vec::new()));
    components
        .as_array_mut()
        .ok_or("components must be an array")?
        .extend(loader.definitions);
    Ok((document, loader.evidence))
}

struct Loader<'a> {
    root: &'a Path,
    visited: BTreeSet<String>,
    active: BTreeSet<String>,
    total: usize,
    definitions: Vec<Value>,
    evidence: Vec<(String, String)>,
}

impl Loader<'_> {
    fn visit(&mut self, path: &str, depth: usize) -> Result<(), String> {
        if !rve_scene::safe_relative_path(path) {
            return Err(format!(
                "component file `{path}` must be a safe project-relative path"
            ));
        }
        if self.active.contains(path) {
            return Err(format!("component file cycle at `{path}`"));
        }
        if self.visited.contains(path) {
            return Ok(());
        }
        if depth >= MAX_DEPTH || self.visited.len() + self.active.len() >= MAX_FILES {
            return Err("component file depth or count limit exceeded".into());
        }
        // Resolve every import from the top-level composition root with the existing confined reader.
        let bytes = rve_graphics::read_project_asset(self.root, Path::new(path), MAX_FILE_BYTES)
            .map_err(|e| format!("cannot read component file `{path}`: {e}"))?;
        self.evidence.push((
            path.to_owned(),
            rve_project::import_source::hash_bytes(&bytes),
        ));
        self.total = self
            .total
            .checked_add(bytes.len())
            .ok_or("component file byte count overflow")?;
        if self.total > MAX_TOTAL_BYTES {
            return Err("component files exceed aggregate byte limit".into());
        }
        let file: ComponentFile = serde_json::from_slice(&bytes)
            .map_err(|e| format!("invalid component file `{path}`: {e}"))?;
        self.active.insert(path.to_owned());
        for child in file.component_files {
            self.visit(&child, depth + 1)?;
        }
        self.active.remove(path);
        self.visited.insert(path.to_owned());
        self.definitions.extend(file.components);
        if self.definitions.len() > rve_scene::ResourceLimits::default().max_compositions {
            return Err("component file definitions exceed scene limit".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    fn root() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!("component-files-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }
    fn put(root: &Path, path: &str, value: Value) {
        fs::write(root.join(path), serde_json::to_vec(&value).unwrap()).unwrap();
    }
    #[test]
    fn imports_nested_files_once_from_project_root() {
        let root = root();
        put(&root, "child.json", json!({"components":[{"id":"child"}]}));
        put(
            &root,
            "parent.json",
            json!({"component_files":["child.json"],"components":[{"id":"parent"}]}),
        );
        let document =
            json!({"components":[{"id":"inline"}],"component_files":["parent.json","child.json"]});
        let result = load(document, &root).unwrap();
        assert_eq!(
            result["components"],
            json!([{"id":"inline"},{"id":"child"},{"id":"parent"}])
        );
        assert!(result.get("component_files").is_none());
    }
    #[test]
    fn rejects_cycles_escapes_and_invalid_files() {
        let root = root();
        put(
            &root,
            "a.json",
            json!({"component_files":["b.json"],"components":[]}),
        );
        put(
            &root,
            "b.json",
            json!({"component_files":["a.json"],"components":[]}),
        );
        assert!(
            load(json!({"component_files":["a.json"]}), &root)
                .unwrap_err()
                .contains("cycle")
        );
        assert!(
            load(json!({"component_files":["../escape.json"]}), &root)
                .unwrap_err()
                .contains("safe")
        );
        put(&root, "bad.json", json!({"components":[],"unknown":true}));
        assert!(
            load(json!({"component_files":["bad.json"]}), &root)
                .unwrap_err()
                .contains("invalid component file")
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", root.join("escape.json")).unwrap();
            assert!(load(json!({"component_files":["escape.json"]}), &root).is_err());
        }
    }
}
