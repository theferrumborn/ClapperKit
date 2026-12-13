//! CLI for editable Motion composition registrations and variant plans.
use std::{
    error::Error,
    io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use rve_motion::registry::{BatchRequests, Registry};
use serde_json::{Map, Value, json};

#[derive(Subcommand)]
pub enum Command {
    /// List registered composition IDs and their input property declarations.
    /// Effect: reports only.
    List {
        /// Composition registry path.
        registry: PathBuf,
    },
    /// Resolve props and report the actual compiled metadata without writing a scene.
    /// Effect: reports only.
    Inspect {
        /// Input composition registry path.
        registry: PathBuf,
        /// Composition identifier.
        composition: String,
        /// JSON path with composition property overrides.
        #[arg(long)]
        props: Option<PathBuf>,
        /// Expected source content hash.
        #[arg(long)]
        expected_source_hash: Option<String>,
        /// Expected expanded composition hash.
        #[arg(long)]
        expected_expanded_hash: Option<String>,
    },
    /// Compile one variant to a new editable native scene JSON file.
    /// Effect: writes a new scene.
    Compile {
        /// Input composition registry path.
        registry: PathBuf,
        /// Composition identifier.
        composition: String,
        /// New output file path.
        #[arg(long)]
        output: PathBuf,
        /// JSON path with composition property overrides.
        #[arg(long)]
        props: Option<PathBuf>,
        /// Expected source content hash.
        #[arg(long)]
        expected_source_hash: Option<String>,
        /// Expected expanded composition hash.
        #[arg(long)]
        expected_expanded_hash: Option<String>,
        /// Expected compiled scene hash.
        #[arg(long)]
        expected_scene_hash: Option<String>,
    },
    /// Validate a bounded set of variants and optionally publish its job plan.
    /// Effect: reports; --output writes a new job plan.
    Plan {
        /// Input composition registry path.
        registry: PathBuf,
        /// Input batch requests path.
        requests: PathBuf,
        /// Optional new output file path.
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

fn read_registry(path: &Path) -> Result<(Registry, Vec<u8>, PathBuf), Box<dyn Error>> {
    let bytes = rve_project::read_bounded_file(path, 1024 * 1024)?;
    let registry = Registry::parse(&bytes).map_err(io::Error::other)?;
    let root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|error| io::Error::other(format!("registry directory: {error}")))?;
    Ok((registry, bytes, root))
}

fn read_props(path: Option<&Path>) -> Result<Map<String, Value>, Box<dyn Error>> {
    let Some(path) = path else {
        return Ok(Map::new());
    };
    let bytes = rve_project::read_bounded_file(path, 1024 * 1024)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::other(format!("props must be a JSON object: {error}")).into())
}

fn parent(path: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(parent
        .canonicalize()
        .map_err(|error| io::Error::other(format!("output directory: {error}")))?)
}

fn output_filename(path: &Path) -> Result<&str, Box<dyn Error>> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("output needs a UTF-8 filename"))?;
    if !name.to_ascii_lowercase().ends_with(".json")
        || !rve_scene::safe_relative_path(name)
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#' | '%'))
    {
        return Err(io::Error::other("output needs a plain .json filename").into());
    }
    Ok(name)
}

/// Dispatch without creating a video or invoking a renderer.
pub fn run(command: Command) -> Result<Value, Box<dyn Error>> {
    match command {
        Command::List { registry } => {
            let (registry, bytes, _) = read_registry(&registry)?;
            Ok(
                json!({"registry_blake3":rve_project::import_source::hash_bytes(&bytes),"registry":registry.list()}),
            )
        }
        Command::Inspect {
            registry,
            composition,
            props,
            expected_source_hash,
            expected_expanded_hash,
        } => {
            let (registry, _, root) = read_registry(&registry)?;
            let values = read_props(props.as_deref())?;
            let compiled = registry
                .compile(
                    &root,
                    &composition,
                    &values,
                    expected_source_hash.as_deref(),
                    expected_expanded_hash.as_deref(),
                )
                .map_err(io::Error::other)?;
            Ok(
                json!({"composition_id":composition,"props":compiled.props,"metadata":compiled.metadata,"summary":compiled.summary,
                "source_root":compiled.relative_source_root,"source_blake3":compiled.source_blake3,
                "expanded_source_blake3":compiled.expanded_source_blake3,"scene_blake3":compiled.scene_blake3,
                "analysis_inputs":compiled.analysis_inputs,"external_media_captured":false}),
            )
        }
        Command::Compile {
            registry,
            composition,
            output,
            props,
            expected_source_hash,
            expected_expanded_hash,
            expected_scene_hash,
        } => {
            let (registry, _, root) = read_registry(&registry)?;
            let values = read_props(props.as_deref())?;
            let compiled = registry
                .compile(
                    &root,
                    &composition,
                    &values,
                    expected_source_hash.as_deref(),
                    expected_expanded_hash.as_deref(),
                )
                .map_err(io::Error::other)?;
            let _ = output_filename(&output)?;
            // The native scene retains relative media paths, so it must share their source root.
            if parent(&output)? != compiled.source_root {
                return Err(io::Error::other("scene output must be inside the Motion source directory so asset paths remain valid").into());
            }
            if expected_scene_hash
                .as_deref()
                .is_some_and(|expected| expected != compiled.scene_blake3)
            {
                return Err(io::Error::other(
                    "compiled scene hash does not match the expected snapshot",
                )
                .into());
            }
            let bytes = serde_json::to_vec_pretty(&compiled.scene)?;
            if rve_project::import_source::hash_bytes(&bytes) != compiled.scene_blake3 {
                return Err(io::Error::other("compiled scene changed before publication").into());
            }
            rve_project::atomic_write_new(&output, &bytes)?;
            Ok(
                json!({"composition_id":composition,"scene":output,"props":compiled.props,"metadata":compiled.metadata,
                "summary":compiled.summary,"source_blake3":compiled.source_blake3,"expanded_source_blake3":compiled.expanded_source_blake3,
                "scene_blake3":compiled.scene_blake3,"analysis_inputs":compiled.analysis_inputs,"external_media_captured":false}),
            )
        }
        Command::Plan {
            registry,
            requests,
            output,
        } => {
            let (registry, registry_bytes, root) = read_registry(&registry)?;
            let bytes = rve_project::read_bounded_file(&requests, 1024 * 1024)?;
            let requests: BatchRequests = serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::other(format!("batch requests JSON: {error}")))?;
            let plan = registry
                .plan(&root, &registry_bytes, &requests)
                .map_err(io::Error::other)?;
            if let Some(output) = output {
                let name = output_filename(&output)?;
                let destination = parent(&output)?.join(name).to_string_lossy().to_lowercase();
                for job in &plan.jobs {
                    let job_root = root
                        .join(&job.source_root)
                        .canonicalize()
                        .map_err(|error| io::Error::other(format!("job source root: {error}")))?;
                    if [
                        job_root.join(&job.scene_file),
                        job_root.join(&job.video_file),
                    ]
                    .iter()
                    .any(|path| path.to_string_lossy().to_lowercase() == destination)
                    {
                        return Err(io::Error::other(
                            "plan output collides with a planned scene or video",
                        )
                        .into());
                    }
                }
                rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&plan)?)?;
                Ok(
                    json!({"plan":output,"job_count":plan.jobs.len(),"registry_blake3":plan.registry_blake3,
                    "long_render_authorization_jobs":plan.jobs.iter().filter(|job| job.metadata.requires_long_render_authorization).count(),
                    "external_media_captured":false}),
                )
            } else {
                Ok(serde_json::to_value(plan)?)
            }
        }
    }
}
