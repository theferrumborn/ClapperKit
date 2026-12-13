//! Attach a captured GLB to an existing editable scene.
use super::Args;
use rve_project::{Project, scene_writer::SceneWriterLease};
use rve_scene::ResourceLimits;
use serde_json::{Value, json};
use std::{error::Error, fs};

pub(super) fn run(args: &Args) -> Result<Value, Box<dyn Error>> {
    let requested = args.project.as_ref().ok_or("missing project path")?;
    let name = args.name.as_deref().ok_or("--project requires --name")?;
    let path = if requested.is_dir() {
        requested.join("scene.json")
    } else {
        requested.clone()
    };
    if rve_project::contains_internal_component(&path) {
        return Err("scene uses reserved engine storage".into());
    }
    let parent = path
        .parent()
        .filter(|part| !part.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let root = fs::canonicalize(parent)?;
    let scene_path = root.join(path.file_name().ok_or("scene requires a filename")?);
    if rve_project::contains_internal_component(&scene_path) {
        return Err("scene uses reserved engine storage".into());
    }
    let limits = ResourceLimits::default();
    // Reject invalid paths and documents before creating the writer lock directory.
    let admission =
        rve_project::read_bounded_regular_nofollow(&scene_path, limits.max_scene_bytes)?;
    let admission = rve_scene::parse_scene_bytes(&admission)?;
    rve_project::validate(&admission)?;
    let _lease = SceneWriterLease::try_acquire(&root)?.ok_or("another scene writer is active")?;
    let (project, original) =
        Project::open_with_scene_snapshot(&scene_path, &limits, limits.max_scene_bytes)?;
    if project.scene.layers.iter().any(|layer| layer.id == name) {
        return Err("layer ID is already in use".into());
    }
    // Resolve CLI source paths from the caller's working directory, not the project.
    let source = if args.file.is_absolute() {
        args.file.clone()
    } else {
        std::env::current_dir()?.join(&args.file)
    };
    // The linked content first appeared in Scene35. The migration rejects managed
    // scenes, and the project snapshot rechecks any version-dependent inputs.
    let schema_before = project.scene.schema_version;
    let migrated = rve_scene::migrate_to_v35(&project.scene)
        .map_err(|errors| format!("cannot migrate scene to version 35: {errors:?}"))?;
    let animation = args
        .animation
        .map(u32::try_from)
        .transpose()
        .map_err(|_| "animation index exceeds u32")?;
    let prepared = if let Some(index) = animation {
        project.prepare_linked_animated_model_import_bounded(
            migrated,
            &source,
            args.pbr,
            args.scene_lights,
            index,
            args.max_bytes,
        )?
    } else {
        project.prepare_linked_model_import_bounded(
            migrated,
            &source,
            args.pbr,
            args.scene_lights,
            args.max_bytes,
        )?
    };
    let mut scene = prepared.candidate().scene.clone();
    let layer = scene
        .layers
        .last_mut()
        .ok_or("model import did not create a layer")?;
    let asset_id = match &layer.content {
        rve_scene::Content::Scene3dAsset(model) => model.asset.clone(),
        _ => return Err("model import did not create a linked model".into()),
    };
    // Check the admitted snapshot, so a changing source cannot bypass the caller's limit.
    let bytes = prepared
        .candidate()
        .render_inputs
        .asset_bytes
        .get(&asset_id)
        .ok_or("model source was not captured")?;
    if bytes.len() as u64 > args.max_bytes {
        return Err("model source exceeds --max-bytes".into());
    }
    layer.id = name.to_owned();
    let prepared = prepared.with_scene(scene)?;
    let scene_bytes = super::super::scene_file_bytes(&prepared.candidate().scene)?;
    rve_scene::parse_scene_bytes(&scene_bytes)?;
    let relative_path = prepared.relative_path().to_owned();
    let reused = prepared.reuses_existing();
    let content_hash = prepared.candidate().content_hash.clone();
    let animation_report = prepared.animation().cloned();
    let warnings = prepared.animation_warnings().to_vec();
    let same_scene = || -> Result<bool, Box<dyn Error>> {
        Ok(
            rve_project::read_bounded_regular_nofollow(&scene_path, limits.max_scene_bytes)?
                == original,
        )
    };
    if !same_scene()? {
        return Err("scene changed during model import".into());
    }
    let _published = prepared.publish()?;
    if !same_scene()? {
        return Err("scene changed during model publication".into());
    }
    // Participating writers hold the lease through publication and replacement.
    rve_project::atomic_write(&scene_path, &scene_bytes)?;
    Ok(json!({
        "scene": scene_path,
        "source": args.file,
        "source_asset": relative_path,
        "source_asset_id": asset_id,
        "source_reused": reused,
        "layer": name,
        "content_hash": content_hash,
        "schema_version_before": schema_before,
        "schema_version_after": rve_scene::SCHEMA_VERSION,
        "scope": if animation.is_some() { "linked_animated_glb" } else { "linked_static_glb" },
        "animation_index": animation,
        "animation": animation_report,
        "warnings": warnings,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::FrameRate;
    use std::{
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn fixture() -> (std::path::PathBuf, Args) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = root.join(".tmp").join(format!(
            "project-model-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        // Version 15 proves the project uses the ordinary migration path.
        fs::copy(
            root.join("examples/native3d-orbit/scene15-fixture.json"),
            dir.join("scene.json"),
        )
        .unwrap();
        let args = Args {
            file: root.join("fixtures/models/untextured-cube.glb"),
            output: None,
            project: Some(dir.clone()),
            name: Some("chair".into()),
            width: 640,
            height: 360,
            frames: None,
            fps: FrameRate {
                numerator: 30,
                denominator: 1,
            },
            animation: None,
            rest_pose: false,
            pbr: false,
            scene_lights: false,
            linked: false,
            environment: None,
            agx: false,
            max_bytes: rve_import3d::DEFAULT_MAX_BYTES,
        };
        (dir, args)
    }

    #[test]
    fn adds_named_layers_reuses_source_and_preserves_host() {
        let (dir, mut args) = fixture();
        let path = dir.join("scene.json");
        let before = Project::open(&path).unwrap().scene;
        let first = run(&args).unwrap();
        let reopened = Project::open(&path).unwrap();
        assert_eq!(first["content_hash"], reopened.content_hash);
        let first_scene = reopened.scene;
        assert_eq!(first["schema_version_before"], 15);
        assert_eq!(first["schema_version_after"], 35);
        assert_eq!(
            (
                first_scene.width,
                first_scene.height,
                first_scene.fps,
                first_scene.duration_frames
            ),
            (
                before.width,
                before.height,
                before.fps,
                before.duration_frames
            )
        );
        assert_eq!(&first_scene.layers[..before.layers.len()], &before.layers);
        let model = &first_scene.layers.last().unwrap();
        assert_eq!(model.id, "chair");
        let rve_scene::Content::Scene3dAsset(content) = &model.content else {
            panic!("expected linked model");
        };
        assert_eq!(
            (content.width, content.height, content.clear_rgba),
            (before.width, before.height, [0.0; 4])
        );
        assert!(!first["source_reused"].as_bool().unwrap());

        let saved = fs::read(&path).unwrap();
        assert!(run(&args).is_err());
        assert_eq!(saved, fs::read(&path).unwrap());
        args.project = Some(path.clone());
        args.name = Some("chair-two".into());
        let second = run(&args).unwrap();
        let reopened = Project::open(&path).unwrap().scene;
        assert!(second["source_reused"].as_bool().unwrap());
        assert_eq!(first["source_asset_id"], second["source_asset_id"]);
        assert_eq!(reopened.assets.len(), first_scene.assets.len());
        assert_eq!(reopened.layers.last().unwrap().id, "chair-two");
    }

    #[test]
    fn rejects_small_limits_without_changing_scene() {
        let (dir, mut args) = fixture();
        let path = dir.join("scene.json");
        let before = fs::read(&path).unwrap();
        args.max_bytes = 1;
        assert!(run(&args).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn animated_model_requires_a_project_long_enough_for_its_clip() {
        let (dir, mut args) = fixture();
        let path = dir.join("scene.json");
        args.file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/horseback-3d/assets/quaternius-horse.glb");
        args.animation = Some(0);
        let mut short: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        short["layers"] = serde_json::json!([]);
        short["duration_frames"] = serde_json::json!(30);
        fs::write(&path, serde_json::to_vec(&short).unwrap()).unwrap();
        let before = fs::read(&path).unwrap();
        assert!(run(&args).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        short["duration_frames"] = serde_json::json!(40);
        fs::write(&path, serde_json::to_vec(&short).unwrap()).unwrap();
        let report = run(&args).unwrap();
        assert_eq!(report["animation"]["output_frames"], 31);
        assert!(!report["warnings"].as_array().unwrap().is_empty());
        let reopened = Project::open(&path).unwrap().scene;
        assert_eq!(reopened.duration_frames, 40);
        let rve_scene::Content::Scene3dAsset(model) = &reopened.layers[0].content else {
            panic!("expected linked model")
        };
        assert_eq!(model.animation, Some(0));
    }

    #[test]
    fn command_arguments_require_a_name_and_reject_incompatible_project_options() {
        use clap::Parser;
        // The complete CLI needs a larger stack than the default test thread.
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                assert!(
                    crate::Cli::try_parse_from([
                        "rve",
                        "model",
                        "import",
                        "chair.glb",
                        "--project",
                        ".",
                        "--name",
                        "chair"
                    ])
                    .is_ok()
                );
                for extra in [
                    vec!["--project", "."],
                    vec!["--project", ".", "--name", "chair", "--output", "new.json"],
                    vec!["--project", ".", "--name", "chair", "--width", "640"],
                    vec!["--project", ".", "--name", "chair", "--fps", "30"],
                    vec![
                        "--project",
                        ".",
                        "--name",
                        "chair",
                        "--animation",
                        "0",
                        "--rest-pose",
                    ],
                ] {
                    let mut argv = vec!["rve", "model", "import", "chair.glb"];
                    argv.extend(extra);
                    assert!(crate::Cli::try_parse_from(argv).is_err());
                }
                assert!(
                    crate::Cli::try_parse_from([
                        "rve",
                        "model",
                        "import",
                        "chair.glb",
                        "--output",
                        "new.json"
                    ])
                    .is_ok()
                );
                assert!(
                    crate::Cli::try_parse_from([
                        "rve",
                        "model",
                        "import",
                        "actor.glb",
                        "--project",
                        ".",
                        "--name",
                        "actor",
                        "--animation",
                        "0"
                    ])
                    .is_ok()
                );
                assert!(
                    crate::Cli::try_parse_from([
                        "rve",
                        "model",
                        "import",
                        "actor.glb",
                        "--output",
                        "actor.json",
                        "--linked",
                        "--animation",
                        "0"
                    ])
                    .is_ok()
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_scene_symlink_without_changing_target() {
        use std::os::unix::fs::symlink;
        let (dir, mut args) = fixture();
        let path = dir.join("scene.json");
        let alias = dir.join("alias.json");
        symlink(&path, &alias).unwrap();
        args.project = Some(alias);
        let before = fs::read(&path).unwrap();
        assert!(run(&args).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
