use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use rve_motion::registry::{BatchRequests, Registry};

fn same_bytes(path: &Path, expected: &[u8]) -> Result<bool, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() != expected.len() as u64 {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buffer = [0u8; 65536];
    for chunk in expected.chunks(buffer.len()) {
        file.read_exact(&mut buffer[..chunk.len()])
            .map_err(|e| e.to_string())?;
        if buffer[..chunk.len()] != *chunk {
            return Ok(false);
        }
    }
    Ok(file.read(&mut buffer[..1]).map_err(|e| e.to_string())? == 0)
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let resume = args.last().is_some_and(|a| a == "--resume");
    let args = if resume {
        &args[..args.len() - 1]
    } else {
        args
    };
    if args.len() != 2 || args.iter().any(|arg| arg.starts_with("--")) {
        return Err("registry-batch needs REGISTRY REQUEST".into());
    }
    let registry_bytes = super::read_registry(&args[0])?;
    let request_bytes = super::read_registry(&args[1])?;
    let registry = Registry::parse(&registry_bytes)?;
    let requests: BatchRequests = serde_json::from_slice(&request_bytes)
        .map_err(|error| format!("batch request JSON: {error}"))?;
    let registry_path = Path::new(&args[0]);
    let root = registry_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let root = root
        .canonicalize()
        .map_err(|error| format!("registry directory: {error}"))?;
    let prepared = if resume {
        registry.prepare_batch_resume(&root, &registry_bytes, &requests)?
    } else {
        registry.prepare_batch(&root, &registry_bytes, &requests)?
    };
    if prepared.plan.jobs.len() != prepared.scenes.len() {
        return Err("prepared batch scene count mismatch".into());
    }
    let mut outputs: Vec<PathBuf> = Vec::with_capacity(prepared.scenes.len());
    let mut seen = HashSet::new();
    let mut reuse = Vec::new();
    // Every scene must stay beside its source so project-relative assets still resolve.
    for (job, scene) in prepared.plan.jobs.iter().zip(&prepared.scenes) {
        if rve_project::import_source::hash_bytes(scene) != job.scene_blake3 {
            return Err(format!(
                "scene hash mismatch for variant `{}`",
                job.variant_id
            ));
        }
        let name = Path::new(&job.scene_file);
        if !matches!(
            (name.components().next(), name.components().nth(1)),
            (Some(Component::Normal(_)), None)
        ) {
            return Err("batch scene destination must be a filename".into());
        }
        let source_root = root
            .join(&job.source_root)
            .canonicalize()
            .map_err(|error| format!("source directory: {error}"))?;
        if !source_root.starts_with(&root) || !source_root.is_dir() {
            return Err("source directory escapes registry root or is not a directory".into());
        }
        let output = source_root.join(name);
        let output_text = output.to_str().ok_or("scene destination is not UTF-8")?;
        if !seen.insert(output_text.to_lowercase()) {
            return Err(format!("duplicate scene destination: {output_text}"));
        }
        let existing = match std::fs::symlink_metadata(&output) {
            Ok(_) if resume && same_bytes(&output, scene)? => true,
            Ok(_) => return Err(format!("scene destination already exists: {output_text}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("scene destination metadata: {error}")),
        };
        reuse.push(existing);
        outputs.push(output);
    }
    // Serialize the success receipt before publication; no output is rendered here.
    let receipt = serde_json::to_string(&serde_json::json!({
        "status": "complete",
        "published": outputs.iter().enumerate().filter(|(i, _)| !reuse[*i]).map(|(_, p)| p).collect::<Vec<_>>(),
        "reused": outputs.iter().enumerate().filter(|(i, _)| reuse[*i]).map(|(_, p)| p).collect::<Vec<_>>(),
        "plan": &prepared.plan,
    })).map_err(|error| format!("batch receipt serialization: {error}"))?;
    for (index, (output, scene)) in outputs.iter().zip(&prepared.scenes).enumerate() {
        let result = if reuse[index] {
            // Check again at use; a plan is not an immutable filesystem snapshot.
            same_bytes(output, scene).and_then(|same| {
                if same {
                    Ok(())
                } else {
                    Err("existing scene changed".into())
                }
            })
        } else {
            rve_project::atomic_write_new(output, scene).map_err(|e| e.to_string())
        };
        // Atomic per-file no-replace publication prevents overwriting another writer.
        if let Err(error) = result {
            let partial = serde_json::json!({
                "status": "partial",
                "published": outputs[..index].iter().enumerate().filter(|(i, _)| !reuse[*i]).map(|(_, p)| p).collect::<Vec<_>>(),
                "reused": outputs[..index].iter().enumerate().filter(|(i, _)| reuse[*i]).map(|(_, p)| p).collect::<Vec<_>>(),
                "failed": output,
                "remaining": &outputs[index + 1..],
                "error": error.to_string(),
            });
            return Err(format!("batch publication: {partial}"));
        }
    }
    println!("{receipt}");
    Ok(())
}
