use std::{
    error::Error,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rve_project::{
    Project,
    project_package::{CapturedPackageOptions, prepare_captured_declared_inputs},
};
use rve_scene::ResourceLimits;
use serde_json::{Value, json};

pub(crate) struct Arguments {
    pub scene: PathBuf,
    pub output: PathBuf,
    pub max_bytes: u64,
    pub scene_draft: Option<PathBuf>,
    pub extra: Vec<String>,
    pub max_extra_bytes: Option<u64>,
    pub include_managed: bool,
    pub max_managed_bytes: Option<u64>,
}

pub(crate) fn run(args: Arguments) -> Result<Value, Box<dyn Error>> {
    // JSON cannot represent an arbitrary native path; reject it before publishing anything.
    let output = args
        .output
        .to_str()
        .ok_or("output path must be valid UTF-8 for JSON")?
        .to_owned();
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = Arc::clone(&cancel);
    // The project load and archive writer share cooperative cancellation checkpoints.
    ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release))?;
    let cancelled = || cancel.load(Ordering::Acquire);
    let limits = ResourceLimits::default();
    let project = Project::open_with_limits_and_kernels_cancellable(
        &args.scene,
        &limits,
        rve_render::kernels::TrustedKernelRegistry::builtin(),
        cancelled,
    )?;
    let scene = if let Some(path) = &args.scene_draft {
        // Exact parsing preserves modern scene-number semantics across draft export.
        let bytes = rve_project::read_bounded_file(path, limits.max_scene_bytes)?;
        rve_scene::parse_scene_bytes_with_limit(&bytes, limits.max_scene_bytes)?
    } else {
        project.scene.clone()
    };
    let extras = if args.extra.is_empty() {
        None
    } else {
        Some((
            args.extra,
            args.max_extra_bytes.ok_or("extras require a byte budget")?,
        ))
    };
    let managed_source_budget = if args.include_managed {
        Some(
            args.max_managed_bytes
                .ok_or("managed sources require a byte budget")?,
        )
    } else {
        None
    };
    let (format, scope) = if managed_source_budget.is_some() {
        (
            "RVEDECL3",
            "declared-inputs-extras-and-managed-recipe-sources",
        )
    } else if extras.is_some() {
        (
            "RVEDECL2",
            "declared-scene-font-visual-audio-and-explicit-extras",
        )
    } else {
        ("RVEDECL1", "declared-scene-font-visual-audio-only")
    };
    let options = CapturedPackageOptions {
        archive_byte_budget: args.max_bytes,
        extras,
        managed_source_budget,
    };
    let prepared = prepare_captured_declared_inputs(
        &project,
        scene,
        &args.output,
        &limits,
        &options,
        cancelled,
    )?;
    let scene_hash = blake3::hash(prepared.scene_bytes()).to_hex().to_string();
    // Do not publish a staged archive after the user has cancelled the operation.
    if cancelled() {
        return Err("operation cancelled".into());
    }
    let bytes = prepared.publish_cancellable(cancelled)?;
    Ok(json!({
        "format": format,
        "scope": scope,
        "output": output,
        "bytes": bytes,
        "captured_project_content_hash": project.content_hash,
        "packaged_scene_blake3": scene_hash,
        "complete_project": false,
    }))
}
