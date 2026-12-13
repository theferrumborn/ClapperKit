//! Live hot-reload watcher (`rve watch`) for rapid local motion/scene authoring.
//!
//! Watches a `motion.json` (plus its referenced `brand_file`, `overrides_file`, `component_files`,
//! `mermaid_file`, `data_file`, and explicit `--overrides`/`--variables`) or a direct `scene.json`.
//! On every save, recompiles if needed and atomically updates a single-frame PNG (`--frame` /
//! `--time`) or a bounded contact-sheet PNG (`--range` + `--count`) without re-rendering the
//! entire video.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::Args;
use rve_project::Project;
use rve_render::{Backend, Renderer};
use serde_json::{Value, json};

use crate::cli_args::BackendChoice;
use crate::{preview_sheet, preview_time};

#[derive(Args)]
pub(crate) struct Watch {
    /// Input `motion.json` or native `scene.json` file to watch.
    pub(crate) input: PathBuf,
    /// Destination PNG path; atomically replaced on every detected change.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Optional compiled scene path when watching a `motion.json` (defaults to `<input>.scene.json`).
    #[arg(long)]
    pub(crate) scene: Option<PathBuf>,
    /// Optional JSON file of declared variable overrides when watching a `motion.json`.
    #[arg(long)]
    pub(crate) variables: Option<PathBuf>,
    /// Optional non-destructive overrides JSON (`elements` / `scenes`) when watching a `motion.json`.
    #[arg(long)]
    pub(crate) overrides: Option<PathBuf>,
    /// Single frame index to render on each change (default `0` when neither `--time` nor `--range` is set).
    #[arg(long, conflicts_with_all = ["time", "range"])]
    pub(crate) frame: Option<u64>,
    /// Exact decimal or rational seconds to render on each change (for example `30.0` or `901/30`).
    #[arg(long, conflicts_with_all = ["frame", "range"])]
    pub(crate) time: Option<preview_time::PreviewTime>,
    /// Frame range `START..END` or `START..=END` for a live contact sheet (requires `--count`).
    #[arg(long, requires = "count", conflicts_with_all = ["frame", "time"])]
    pub(crate) range: Option<String>,
    /// Number of evenly spaced frames for `--range` (1..=16).
    #[arg(long, requires = "range")]
    pub(crate) count: Option<usize>,
    /// Number of columns for `--range` contact sheets (defaults to `--count`, capped at 4).
    #[arg(long, requires = "range")]
    pub(crate) columns: Option<u32>,
    /// Rendering backend (`auto`, `cpu`, or `gpu`).
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    pub(crate) backend: BackendChoice,
    /// Polling interval in milliseconds between filesystem checks (50..=10000).
    #[arg(long, default_value_t = 250, value_parser = clap::value_parser!(u64).range(50..=10_000))]
    pub(crate) interval_ms: u64,
    /// Optional maximum number of render cycles before exiting cleanly (0 = watch until Ctrl+C).
    #[arg(long, default_value_t = 0)]
    pub(crate) max_cycles: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_nanos: u128,
}

fn stamp_file(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(FileStamp {
        len: meta.len(),
        modified_nanos,
    })
}

fn is_motion_document(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    val.get("format_version").is_some() && val.get("scenes").is_some()
}

fn collect_motion_deps(input: &Path, out: &mut Vec<PathBuf>) {
    let base = input
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(bytes) = fs::read(input) else {
        return;
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    for key in ["brand_file", "overrides_file"] {
        if let Some(rel) = val.get(key).and_then(Value::as_str)
            && rve_scene::safe_relative_path(rel)
        {
            out.push(base.join(rel));
        }
    }
    if let Some(files) = val.get("component_files").and_then(Value::as_array) {
        for item in files {
            if let Some(rel) = item.as_str()
                && rve_scene::safe_relative_path(rel)
            {
                out.push(base.join(rel));
            }
        }
    }
    for owner_key in ["scenes", "components"] {
        if let Some(owners) = val.get(owner_key).and_then(Value::as_array) {
            for owner in owners {
                if let Some(elems) = owner.get("elements").and_then(Value::as_array) {
                    for elem in elems {
                        for dep_key in ["mermaid_file", "data_file", "source"] {
                            if let Some(rel) = elem.get(dep_key).and_then(Value::as_str)
                                && rve_scene::safe_relative_path(rel)
                            {
                                out.push(base.join(rel));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn snapshot_watched_files(args: &Watch) -> BTreeMap<PathBuf, Option<FileStamp>> {
    let mut paths = vec![args.input.clone()];
    if let Some(v) = &args.variables {
        paths.push(v.clone());
    }
    if let Some(o) = &args.overrides {
        paths.push(o.clone());
    }
    if is_motion_document(&args.input) {
        collect_motion_deps(&args.input, &mut paths);
    }
    let mut map = BTreeMap::new();
    for p in paths {
        let stamp = stamp_file(&p);
        map.insert(p, stamp);
    }
    map
}

fn atomic_save_png(frame: &rve_render::Frame, output: &Path) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("preview");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{stem}.watch.{}.{nanos}.png", std::process::id()));
    let res = frame.save_png(&tmp);
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    if let Err(err) = fs::rename(&tmp, output) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn render_cycle(
    args: &Watch,
    render_backend: Backend,
    cycle: u64,
    changed: &[String],
) -> Result<Value, Box<dyn Error>> {
    let started = Instant::now();
    let (scene_path, compiled_diagnostics) = if is_motion_document(&args.input) {
        let target_scene = args.scene.clone().unwrap_or_else(|| {
            let mut name = args.input.clone();
            name.set_extension("scene.json");
            name
        });
        let compiled = rve_motion::compile_file_with_options(
            &args.input,
            &target_scene,
            args.variables.as_deref(),
            args.overrides.as_deref(),
        )?;
        let diags = compiled["summary"]["diagnostics"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);
        (target_scene, diags)
    } else {
        (args.input.clone(), 0)
    };

    let project = Project::open(&scene_path)?;
    let mut renderer = Renderer::new_with_inputs(
        &project.scene,
        project.render_inputs.clone(),
        render_backend,
    )?;
    let gpu_adapter = renderer.gpu_adapter_info().map(str::to_owned);

    let (mode, frames_rendered, width, height) = if let Some(range) = &args.range {
        let count = args.count.ok_or("--range requires --count")?;
        let frames = preview_sheet::spaced_frames(range, count)?;
        let cols = args
            .columns
            .unwrap_or_else(|| (frames.len() as u32).clamp(1, 4));
        let layout = preview_sheet::layout(&project.scene, &frames, cols)?;
        let sheet = preview_sheet::render(&project.scene, &mut renderer, &frames, layout)?;
        let (w, h) = (sheet.width, sheet.height);
        atomic_save_png(&sheet, &args.output)?;
        ("sheet", frames, w, h)
    } else {
        let frame_idx = if let Some(time) = args.time {
            time.frame(
                project.scene.fps.numerator,
                project.scene.fps.denominator,
                project.scene.duration_frames,
            )?
        } else {
            let requested = args.frame.unwrap_or(0);
            if requested >= project.scene.duration_frames {
                project.scene.duration_frames.saturating_sub(1)
            } else {
                requested
            }
        };
        let frame = renderer.render(&project.scene, frame_idx)?;
        let (w, h) = (frame.width, frame.height);
        atomic_save_png(&frame, &args.output)?;
        ("frame", vec![frame_idx], w, h)
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(json!({
        "event": "rendered",
        "cycle": cycle,
        "mode": mode,
        "frames": frames_rendered,
        "width": width,
        "height": height,
        "backend": BackendChoice::cache_tag_for(render_backend),
        "gpu_adapter": gpu_adapter,
        "diagnostics_count": compiled_diagnostics,
        "changed_files": changed,
        "elapsed_ms": elapsed_ms,
        "scene": fs::canonicalize(&scene_path).unwrap_or(scene_path),
        "output": fs::canonicalize(&args.output).unwrap_or_else(|_| args.output.clone()),
    }))
}

pub(crate) fn run(args: Watch) -> Result<Value, Box<dyn Error>> {
    let render_backend = args.backend.engine()?;
    let cancel = Arc::new(AtomicBool::new(false));
    if args.max_cycles == 0 {
        let signal_cancel = Arc::clone(&cancel);
        let _ = ctrlc::set_handler(move || signal_cancel.store(true, Ordering::Release));
    }

    let mut stamps = snapshot_watched_files(&args);
    let mut cycle = 1_u64;
    let initial = render_cycle(&args, render_backend, cycle, &["initial".into()])?;
    if args.max_cycles == 1 {
        return Ok(initial);
    }
    eprintln!("{}", initial);

    let mut last_event = initial;
    let poll_interval = Duration::from_millis(args.interval_ms);

    while !cancel.load(Ordering::Acquire) {
        if args.max_cycles > 0 && cycle >= args.max_cycles {
            break;
        }
        thread::sleep(poll_interval);
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let next_stamps = snapshot_watched_files(&args);
        let mut changed = Vec::new();
        for (path, next_stamp) in &next_stamps {
            if stamps.get(path) != Some(next_stamp) {
                changed.push(path.display().to_string());
            }
        }
        for path in stamps.keys() {
            if !next_stamps.contains_key(path) {
                changed.push(path.display().to_string());
            }
        }
        if changed.is_empty() {
            continue;
        }
        stamps = next_stamps;
        cycle += 1;
        match render_cycle(&args, render_backend, cycle, &changed) {
            Ok(event) => {
                eprintln!("{}", event);
                last_event = event;
            }
            Err(err) => {
                let err_event = json!({
                    "event": "error",
                    "cycle": cycle,
                    "changed_files": changed,
                    "message": err.to_string(),
                });
                eprintln!("{}", err_event);
                last_event = err_event;
            }
        }
    }

    Ok(json!({
        "event": "stopped",
        "cycles_completed": cycle,
        "last": last_event,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("rve-watch-{tag}-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&dir).expect("create test dir");
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn watch_single_cycle_compiles_motion_with_overrides_and_writes_png() {
        let dir = TestDir::new("single-cycle");
        let motion_path = rve_motion::init_template_with_style(dir.path(), "title", "blueprint")
            .expect("init template");
        let ov_path = dir.path().join("ov.json");
        fs::write(&ov_path, r#"{"scenes":{}}"#).expect("write overrides");
        let out_png = dir.path().join("live.png");

        let report = run(Watch {
            input: motion_path,
            output: out_png.clone(),
            scene: None,
            variables: None,
            overrides: Some(ov_path),
            frame: Some(5),
            time: None,
            range: None,
            count: None,
            columns: None,
            backend: BackendChoice::Cpu,
            interval_ms: 50,
            max_cycles: 1,
        })
        .expect("watch single cycle");

        assert_eq!(report["event"], json!("rendered"));
        assert_eq!(report["cycle"], json!(1));
        assert_eq!(report["frames"], json!([5]));
        assert!(out_png.exists());
        let png_bytes = fs::read(&out_png).expect("read png");
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");
    }
}
