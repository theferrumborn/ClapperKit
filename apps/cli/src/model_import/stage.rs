//! Stage an immutable, self-contained GLB source for subsequent native import.
use serde_json::{Value, json};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
};

// Match the native source/capture budget; conversion and rendering have separate limits.
const MAX_SOURCE_BYTES: u64 = rve_import3d::MAX_STAGED_GLB_BYTES;

#[derive(clap::Args)]
pub(crate) struct StageArgs {
    /// Self-contained GLB; external/data URIs and extensions are not admitted.
    source: PathBuf,
    /// Existing project directory or scene JSON; the GLB is placed beside the scene.
    #[arg(long)]
    project: PathBuf,
    /// Tighten the 16 MiB source limit.
    #[arg(long, default_value_t = MAX_SOURCE_BYTES)]
    max_bytes: u64,
}

fn resolve_root(project: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let canonical = fs::canonicalize(project)?;
    let root = if canonical.is_dir() {
        canonical
    } else if canonical.is_file() {
        // Reuse normal project admission before staging beside an existing scene.
        rve_project::Project::open(&canonical)?.root
    } else {
        return Err("project must be an existing directory or scene".into());
    };
    if rve_project::contains_internal_component(&root) {
        return Err("project directory uses reserved engine storage".into());
    }
    Ok(root)
}

pub(crate) fn run(args: StageArgs) -> Result<Value, Box<dyn Error>> {
    if args.max_bytes == 0 {
        return Err("max-bytes must be positive".into());
    }
    let limit = args.max_bytes.min(MAX_SOURCE_BYTES);
    let root = resolve_root(&args.project)?;
    let bytes = rve_project::read_bounded_regular_nofollow(&args.source, limit)?;
    let report = rve_import3d::inspect_embedded_glb(&bytes)?;
    let hash = &report.blake3;
    let name = format!("rve-model-{hash}.glb");
    let path = root.join(&name);
    // Staging and texture publication use the same streaming identity check.
    let reused = if super::assets::verified_existing(&path, &bytes)? {
        true
    } else {
        match rve_project::atomic_write_new(&path, &bytes) {
            Ok(()) => false,
            Err(_) if super::assets::verified_existing(&path, &bytes)? => true,
            Err(error) => return Err(error.into()),
        }
    };
    if !super::assets::verified_existing(&path, &bytes)? {
        return Err("staged model disappeared before publication completed".into());
    }
    Ok(
        json!({"source":args.source,"project_root":root,"relative_path":name,"digest_algorithm":"blake3","digest":hash,"bytes":bytes.len(),"reused":reused,"inspect":report,
        "scope":"immutable_source_copy",
        "next_step":"Use rve model import with the staged path and a new scene output; imported scenes currently embed their native geometry."}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn temp() -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp")
            .join(format!(
                "model-stage-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        path
    }
    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/models/quad.glb")
    }
    fn args(source: PathBuf, project: PathBuf) -> StageArgs {
        StageArgs {
            source,
            project,
            max_bytes: MAX_SOURCE_BYTES,
        }
    }
    #[test]
    fn copies_exact_bytes_and_reuses_without_clobber() {
        let root = temp();
        let first = run(args(fixture(), root.clone())).unwrap();
        let staged = root.join(first["relative_path"].as_str().unwrap());
        assert_eq!(fs::read(&staged).unwrap(), fs::read(fixture()).unwrap());
        assert_eq!(first["digest_algorithm"], "blake3");
        assert_eq!(first["reused"], false);
        assert_eq!(run(args(fixture(), root.clone())).unwrap()["reused"], true);
        fs::write(&staged, b"changed").unwrap();
        assert!(run(args(fixture(), root)).is_err());
        assert_eq!(fs::read(staged).unwrap(), b"changed");
    }
    #[test]
    fn bad_sources_leave_no_staged_files() {
        let root = temp();
        let bad = root.join("bad.glb");
        fs::write(&bad, b"invalid").unwrap();
        assert!(run(args(bad.clone(), root.clone())).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert!(
            run(StageArgs {
                source: fixture(),
                project: root.clone(),
                max_bytes: 1
            })
            .is_err()
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    }
    #[test]
    fn uri_and_extension_are_rejected() {
        let root = temp();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        for (index, value) in [
            json!({"buffers":[{"uri":"../outside.bin"}]}),
            json!({"images":[{"uri":"data:image/png;base64,AA=="}]}),
            json!({"extensionsUsed":["KHR_foo"]}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut json = serde_json::to_vec(&value).unwrap();
            while json.len() % 4 != 0 {
                json.push(b' ');
            }
            let mut glb = b"glTF".to_vec();
            glb.extend(2_u32.to_le_bytes());
            glb.extend((28_u32 + json.len() as u32).to_le_bytes());
            glb.extend((json.len() as u32).to_le_bytes());
            glb.extend(0x4e4f534a_u32.to_le_bytes());
            glb.extend(json);
            glb.extend(0_u32.to_le_bytes());
            glb.extend(0x004e4942_u32.to_le_bytes());
            let input = root.join(format!("bad-{index}.glb"));
            fs::write(&input, &glb).unwrap();
            let error = run(args(input, project.clone())).unwrap_err().to_string();
            assert!(
                error.contains("URI") || error.contains("extension"),
                "{error}"
            );
            assert_eq!(fs::read_dir(&project).unwrap().count(), 0);
        }
    }
}
