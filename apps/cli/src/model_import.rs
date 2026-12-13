//! Convert a local glTF/GLB to a native scene and capture its texture sidecars.
//!
//! Embedded geometry remains the default; linked imports keep a captured GLB.

mod assets;
mod depth;
mod depth_exr;
#[cfg(test)]
mod fit;
mod project;
mod stage;

// Keep the native model workflow discoverable through both "help model" and "help 3d".
pub(super) const AUTHORING_HELP: &str =
    "Start with a local glTF or GLB and choose a project or a new output path.
  rve model inspect model.glb --clips
  rve model import model.glb --project . --name model
  rve model import model.glb --pbr --output model.scene.json
  rve model import model.glb --pbr --environment studio --agx --output studio.scene.json
  rve model import lit-room.glb --scene-lights --pbr --output room.scene.json
  rve model import model.glb --linked --output linked.scene.json
  rve model import model.glb --linked --animation 0 --output animated.scene.json
  rve model import model.glb --project . --name actor --animation 0
  rve preview model.scene.json --frame 0 --backend cpu --output preview.png

Find one field in the active or a historical scene schema.
  rve explain layers.content.scene.materials.pbr.roughness
  rve explain layers.content.scene.materials.pbr.emissive_rgb
  rve explain layers.content.scene.lights.emitter
  rve explain layers.content.scene.camera.depth_of_field.focus_distance
  rve explain layers.content.scene.environment_asset

Use the imported layer ID from the scene for a depth export.
  rve model depth model.scene.json --layer model --frame 0 --object-id --output model.exr
  rve model beauty model.scene.json --layer model --frame 0 --backend gpu --output model-linear.exr
  rve model depth model.scene.json --layer model --frame 0 --beauty --beauty-backend gpu --output model-aovs.exr";
pub(super) use depth::{BeautyArgs, DepthArgs, beauty, run as depth};
pub(super) use stage::{StageArgs, run as stage};

use rve_import3d::{
    ConvertLimits, GltfAnimationSelection, GltfConversion, GltfImportOptions,
    convert_gltf_with_options,
};
use rve_project::scene_edit::{EDIT_REQUEST_VERSION, EditOperation, EditRequest};
use rve_scene::{Asset, AssetKind, FrameRate, Scene};
use serde_json::{Value, json};
use std::error::Error;
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Input file path.
    file: PathBuf,
    /// New scene JSON in an existing directory.
    #[arg(long, required_unless_present = "project", conflicts_with = "project")]
    output: Option<PathBuf>,
    /// Replace the scene in this project after adding a linked model.
    #[arg(long, requires = "name", conflicts_with_all = ["width", "height", "frames", "fps", "rest_pose", "linked"])]
    project: Option<PathBuf>,
    /// Layer ID for a model added to an existing project.
    #[arg(long, requires = "project")]
    name: Option<String>,
    /// Viewport width in pixels.
    #[arg(long, default_value_t = 640)]
    width: u32,
    /// Viewport height in pixels.
    #[arg(long, default_value_t = 360)]
    height: u32,
    /// Scene length. Defaults to the selected animation's full grid, or one static frame.
    #[arg(long)]
    frames: Option<u64>,
    /// Native sampling rate, e.g. 30 or 30000/1001.
    #[arg(long, default_value = "30", value_parser = crate::animated_media::parse_fps)]
    fps: FrameRate,
    /// Select a zero-based glTF animation index. Expanded imports default to the first clip;
    /// linked imports require an explicit index.
    #[arg(long, conflicts_with = "rest_pose")]
    animation: Option<usize>,
    /// Import the model's rest pose without sampling animation.
    #[arg(long)]
    rest_pose: bool,
    /// Import metallic, roughness and linear emissive factors into native PBR materials.
    #[arg(long)]
    pbr: bool,
    /// Illuminate the scene with the model's KHR_lights_punctual instances.
    #[arg(long)]
    scene_lights: bool,
    /// Link a self-contained GLB; --animation selects an animated clip explicitly.
    #[arg(long)]
    linked: bool,
    /// Procedural studio HDRI lighting preset (`studio`, `warm_studio`, `cool_studio`, `sunset`).
    #[arg(long, conflicts_with_all = ["project", "linked"])]
    environment: Option<String>,
    /// Attach the built-in `agx-tonemap-v1` filmic tone-mapping kernel to the imported 3D layer.
    #[arg(long, conflicts_with = "project")]
    agx: bool,
    /// Byte limit for the source document and the captured external data.
    #[arg(long, default_value_t = rve_import3d::DEFAULT_MAX_BYTES)]
    max_bytes: u64,
}

type BuiltModelScene = (Scene, Option<(Asset, Vec<u8>)>);

/// Assemble and validate a complete scene around a converted model.
fn build_scene(
    import: &mut GltfConversion,
    args: &Args,
) -> Result<BuiltModelScene, Box<dyn Error>> {
    let (width, height) = (args.width, args.height);
    let name = args
        .file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("model");
    let minimum = import
        .animation
        .as_ref()
        .map_or(1, |clip| clip.output_frames);
    let frames = args.frames.unwrap_or(minimum);
    if frames < minimum {
        return Err(format!(
            "--frames must cover all {minimum} frames in the imported pose or clip"
        )
        .into());
    }
    let background = [0.16, 0.17, 0.19, 1.0];
    // Geometry/animation arrays move into native content; sidecar bytes remain in import.
    let mut content = rve_import3d::placement::fitted_content(import, width, height, background)?;
    let mut env_asset: Option<(Asset, Vec<u8>)> = None;
    if let Some(env_name) = args.environment.as_deref() {
        let preset = rve_render::scene3d::environment::StudioEnvironmentPreset::parse(env_name)
            .ok_or_else(|| {
                format!(
                    "unknown --environment preset `{env_name}` (expected studio/warm_studio/cool_studio/sunset)"
                )
            })?;
        let hdr_bytes = rve_render::scene3d::environment::studio_environment_hdr(preset, 256)?;
        let id = format!("rve-studio-{}", preset.as_str());
        let file_name = format!(".{id}.hdr");
        if let rve_scene::Content::Scene3d { scene }
        | rve_scene::Content::Scene3dTextured { scene, .. } = &mut content
        {
            let s = std::sync::Arc::make_mut(scene);
            s.environment_asset = Some(id.clone());
            if !args.scene_lights {
                s.ambient_rgb = [0.04, 0.04, 0.04];
            }
        }
        env_asset = Some((
            Asset {
                id,
                kind: AssetKind::Hdr,
                path: file_name,
            },
            hdr_bytes,
        ));
    }
    let mut effects = Vec::new();
    if args.agx {
        effects.push(rve_scene::Effect::Kernel {
            kernel: "agx-tonemap-v1".into(),
            parameters: vec![0.35, 1.15, 1.18, 1.0],
            seed: 0,
            hold_frames: 1,
            clock: rve_scene::EffectClock::Owner,
        });
    }
    let layer = rve_scene::Layer {
        id: "model".into(),
        content,
        color: [1.0; 4],
        transform: Default::default(),
        animations: Vec::new(),
        start_frame: 0,
        end_frame: None,
        gradient: None,
        mask: None,
        effects,
        timeline: None,
        motion_path: None,
        depth: None,
        text_motion: None,
        text_layout: None,
        karaoke: None,
        rig_attachment: None,
        rig_playback: None,
        backdrop: None,
        geometry: None,
        sampling: None,
        audio_driver: None,
        clip_clock: None,
    };
    let mut scene = Scene {
        schema_version: rve_scene::SCHEMA_VERSION,
        name: name.into(),
        width,
        height,
        fps: args.fps,
        duration_frames: frames,
        seed: 0,
        background,
        fonts: Vec::new(),
        font_scope: None,
        assets: Vec::new(),
        audio: None,
        layers: vec![layer],
        compositions: Vec::new(),
        camera: None,
        rig: None,
        output: None,
        authoring: None,
        authoring_instances: Vec::new(),
    };
    scene.assets = import
        .asset_files
        .iter()
        .map(|image| Asset {
            id: image.id.clone(),
            kind: AssetKind::Png,
            path: assets::texture_path(&image.png),
        })
        .collect();
    if let Some((asset, _)) = &env_asset {
        scene.assets.push(asset.clone());
    }
    Ok((scene, env_asset))
}

/// External buffers: a plain file name next to the model, nothing else.
fn read_sibling(base: &Path, uri: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    // ponytail: no percent-decoding; a URI with '%' is refused instead of guessed at.
    if uri.is_empty() || uri == "." || uri == ".." || uri.contains(['/', '\\', '%', ':', '\0']) {
        return Err("only a plain sibling file name is accepted".into());
    }
    rve_project::read_bounded_regular_nofollow(&base.join(uri), max_bytes)
        .map_err(|error| error.to_string())
}

pub(super) fn run(args: &Args) -> Result<Value, Box<dyn Error>> {
    if args.project.is_some() {
        return project::run(args);
    }
    let (file, max_bytes) = (&args.file, args.max_bytes);
    let output = args
        .output
        .as_ref()
        .ok_or("model import requires --output or --project")?;
    if !(1..=4096).contains(&args.width) || !(1..=4096).contains(&args.height) {
        return Err("model viewport dimensions must be in 1..=4096".into());
    }
    if args.linked {
        return run_linked(args);
    }
    let bytes = rve_project::read_bounded_file(file, max_bytes)?;
    let base = match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let limits = ConvertLimits {
        max_bytes,
        max_buffer_bytes: max_bytes,
        ..ConvertLimits::default()
    };
    let options = GltfImportOptions {
        metallic_roughness_pbr: args.pbr,
        scene_lights: args.scene_lights,
        animation: if args.rest_pose {
            GltfAnimationSelection::Rest
        } else {
            args.animation
                .map_or(GltfAnimationSelection::First, GltfAnimationSelection::Index)
        },
        fps: args.fps,
        ..GltfImportOptions::default()
    };
    let mut import = convert_gltf_with_options(
        &bytes,
        &limits,
        &mut |uri| read_sibling(base, uri, max_bytes),
        &options,
    )?;
    let mut report = json!({
        "output": output,
        "source": file,
        "meshes": import.model.meshes.len(),
        "materials": import.model.materials.len(),
        "material_model": if args.pbr { "metallic_roughness" } else { "legacy" },
        "objects": import.model.objects.len(),
        "textures": import.asset_files.len(),
        "world_bounds": import.model.world_bounds,
        "animation": import.animation,
        "warnings": import.warnings,
    });
    if let Some(lights) = &import.scene_lights {
        // The ordinary fitted-light import retains its existing report.
        report["source_light_count"] = json!(lights.len());
    }
    let (scene, env_asset) = build_scene(&mut import, args)?;
    let pngs: Vec<_> = import
        .asset_files
        .iter()
        .map(|image| (image.id.as_str(), image.png.as_slice()))
        .collect();
    if let Some((asset, hdr_bytes)) = &env_asset {
        let out_dir = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::write(out_dir.join(&asset.path), hdr_bytes)?;
    }
    assets::publish(&scene, output, &pngs)?;
    Ok(report)
}

fn run_linked(args: &Args) -> Result<Value, Box<dyn Error>> {
    let output = args
        .output
        .as_ref()
        .ok_or("linked import requires --output")?;
    let animation = args
        .animation
        .map(u32::try_from)
        .transpose()
        .map_err(|_| "animation index exceeds u32")?;
    if !args
        .file
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
    {
        return Err("linked model must be a self-contained .glb file".into());
    }
    // Read once, validate that snapshot and publish precisely those bytes.
    let max_bytes = args.max_bytes.min(rve_import3d::MAX_STAGED_GLB_BYTES);
    let bytes = rve_project::read_bounded_regular_nofollow(&args.file, max_bytes)?;
    let options = GltfImportOptions {
        metallic_roughness_pbr: args.pbr,
        scene_lights: args.scene_lights,
        animation: animation.map_or(GltfAnimationSelection::Rest, |index| {
            GltfAnimationSelection::Index(index as usize)
        }),
        fps: args.fps,
        max_frames: 4096,
    };
    let limits = ConvertLimits {
        max_bytes,
        max_buffer_bytes: max_bytes,
        ..ConvertLimits::default()
    };
    // The selected clip is explicit; omission retains the static import contract.
    let cache = rve_import3d::prepared::PreparedModelCache::new(0, 0);
    let captured = if animation.is_some() {
        cache.prepare_animated_embedded_textured_glb(bytes.into(), &limits, &options)?
    } else {
        cache.prepare_static_embedded_textured_glb(bytes.into(), &limits, &options)?
    }
    .into_owned();
    let source_path = format!("rve-model-{}.glb", captured.report.blake3);
    let meshes = captured.conversion.model.meshes.len();
    let materials = captured.conversion.model.materials.len();
    let objects = captured.conversion.model.objects.len();
    let textures = captured.conversion.asset_files.len();
    let bounds = captured.conversion.model.world_bounds;
    let mut conversion = captured.conversion;
    let animation_report = conversion.animation.clone();
    // The conversion report has already collected the model's warnings.
    let warnings = conversion.warnings.clone();
    let light_count = conversion.scene_lights.as_ref().map(Vec::len);
    let (mut scene, _) = build_scene(&mut conversion, args)?;
    // Validate the fitted native geometry before replacing it with a compact reference.
    // This applies the same source limits as an embedded import before publishing files.
    rve_project::validate(&scene)?;
    let asset = "model-source".to_owned();
    scene.layers[0].content = rve_scene::Content::Scene3dAsset(rve_scene::scene3d::Scene3dAsset {
        asset: asset.clone(),
        width: args.width,
        height: args.height,
        clear_rgba: scene.background,
        pbr: args.pbr,
        scene_lights: args.scene_lights,
        animation,
    });
    // The GLB owns its PNG bytes. Its internal image IDs never enter the project namespace.
    scene.assets = vec![Asset {
        id: asset,
        path: source_path,
        kind: AssetKind::Glb,
    }];
    // Return the same typed operations consumed by "rve edit" in a sibling scene.
    let edit_request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations: vec![
            EditOperation::AddAsset {
                asset: scene.assets[0].clone(),
            },
            EditOperation::AddLayer {
                layer: Box::new(scene.layers[0].clone()),
                index: None,
            },
        ],
    };
    let edit_request = serde_json::to_value(edit_request)?;
    let reused = assets::publish_linked(&scene, output, &captured.source)?;
    let mut report = json!({
        "output": args.output,
        "source": args.file,
        "source_asset": scene.assets[0].path,
        "source_blake3": captured.report.blake3,
        "source_reused": reused,
        "edit_request": edit_request,
        "meshes": meshes,
        "materials": materials,
        "objects": objects,
        "textures": textures,
        "world_bounds": bounds,
        "material_model": if args.pbr { "metallic_roughness" } else { "legacy" },
        "scope": if animation.is_some() { "linked_animated_glb" } else if textures == 0 { "linked_static_untextured_glb" } else { "linked_static_textured_glb" },
        "animation": animation_report,
        "warnings": warnings,
    });
    if let Some(count) = light_count {
        report["source_light_count"] = json!(count);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_LINKED_TEST: AtomicU64 = AtomicU64::new(0);

    fn linked_fixture() -> (PathBuf, Args) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = root.join(".tmp").join(format!(
            "linked-cli-{}-{}",
            std::process::id(),
            NEXT_LINKED_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let args = Args {
            file: root.join("fixtures/models/untextured-cube.glb"),
            output: Some(dir.join("linked.json")),
            project: None,
            name: None,
            width: 160,
            height: 90,
            fps: FrameRate {
                numerator: 30,
                denominator: 1,
            },
            frames: Some(3),
            animation: None,
            rest_pose: false,
            pbr: false,
            scene_lights: false,
            linked: true,
            environment: None,
            agx: false,
            max_bytes: rve_import3d::DEFAULT_MAX_BYTES,
        };
        (dir, args)
    }

    #[test]
    fn linked_import_reopens_and_matches_embedded_cpu_output() {
        let (dir, mut args) = linked_fixture();
        let report = run(&args).unwrap();
        assert_eq!(report["source_reused"], false);
        let asset = dir.join(report["source_asset"].as_str().unwrap());
        assert_eq!(
            std::fs::read(&asset).unwrap(),
            std::fs::read(&args.file).unwrap()
        );
        let original = std::fs::read(args.output.as_ref().unwrap()).unwrap();
        let linked = rve_project::Project::open(args.output.as_ref().unwrap()).unwrap();
        assert!(matches!(
            linked.scene.layers[0].content,
            rve_scene::Content::Scene3dAsset(_)
        ));
        // A caller can replay the advertised edit transaction without expanding a single mesh.
        let mut empty = linked.scene.clone();
        empty.assets.clear();
        empty.layers.clear();
        let request = rve_project::scene_edit::parse_edit_request(
            &serde_json::to_vec(&report["edit_request"]).unwrap(),
        )
        .unwrap();
        let replay = rve_project::scene_edit::apply_edit_operations(&empty, &request).unwrap();
        assert_eq!(replay, linked.scene);
        assert!(rve_project::scene_edit::apply_edit_operations(&replay, &request).is_err());
        args.output = Some(dir.join("second.json"));
        assert_eq!(run(&args).unwrap()["source_reused"], true);
        args.output = Some(dir.join("embedded.json"));
        args.linked = false;
        run(&args).unwrap();
        let embedded = rve_project::Project::open(args.output.as_ref().unwrap()).unwrap();
        let render = |project: &rve_project::Project| {
            let mut renderer = rve_render::Renderer::new_with_inputs(
                &project.scene,
                project.render_inputs.clone(),
                rve_render::Backend::Cpu,
            )
            .unwrap();
            renderer.render(&project.scene, 0).unwrap().rgba
        };
        assert_eq!(render(&linked), render(&embedded));
        assert_eq!(std::fs::read(dir.join("linked.json")).unwrap(), original);
        // An existing scene must never be replaced, even when its source can be reused.
        args.linked = true;
        args.output = Some(dir.join("linked.json"));
        assert!(run(&args).is_err());
        assert_eq!(
            std::fs::read(args.output.as_ref().unwrap()).unwrap(),
            original
        );

        args.pbr = true;
        args.output = Some(dir.join("linked-pbr.json"));
        run(&args).unwrap();
        let linked_pbr = rve_project::Project::open(args.output.as_ref().unwrap()).unwrap();
        args.output = Some(dir.join("embedded-pbr.json"));
        args.linked = false;
        run(&args).unwrap();
        let embedded_pbr = rve_project::Project::open(args.output.as_ref().unwrap()).unwrap();
        assert_eq!(render(&linked_pbr), render(&embedded_pbr));
    }

    #[test]
    fn linked_import_refuses_conflicts_and_nonstatic_input() {
        let (dir, mut args) = linked_fixture();
        let original = std::fs::read(&args.file).unwrap();
        let asset = dir.join(format!(
            "rve-model-{}.glb",
            blake3::hash(&original).to_hex()
        ));
        std::fs::write(&asset, b"pre-existing wrong bytes").unwrap();
        assert!(run(&args).is_err());
        assert!(!args.output.as_ref().unwrap().exists());
        assert_eq!(std::fs::read(&asset).unwrap(), b"pre-existing wrong bytes");
        args.file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/models/quad.glb");
        assert!(run(&args).is_err());
        assert!(!args.output.as_ref().unwrap().exists());
    }

    #[test]
    fn linked_animation_requires_explicit_clip_and_full_duration() {
        let (dir, mut args) = linked_fixture();
        args.file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/horseback-3d/assets/quaternius-horse.glb");
        args.frames = None;
        // A skinned source cannot silently turn into a static linked placement.
        assert!(run(&args).is_err());
        assert!(!args.output.as_ref().unwrap().exists());
        args.animation = Some(0);
        args.frames = Some(30);
        assert!(run(&args).is_err());
        assert!(!args.output.as_ref().unwrap().exists());
        args.frames = None;
        let report = run(&args).unwrap();
        assert_eq!(report["scope"], "linked_animated_glb");
        assert_eq!(report["animation"]["output_frames"], 31);
        assert_eq!(report["warnings"].as_array().unwrap().len(), 2);
        let opened = rve_project::Project::open(args.output.as_ref().unwrap()).unwrap();
        assert_eq!(opened.scene.duration_frames, 31);
        let rve_scene::Content::Scene3dAsset(model) = &opened.scene.layers[0].content else {
            panic!("expected linked model")
        };
        assert_eq!(model.animation, Some(0));
        args.output = Some(dir.join("hold.json"));
        args.frames = Some(40);
        assert_eq!(run(&args).unwrap()["animation"]["output_frames"], 31);
        assert_eq!(
            rve_project::Project::open(args.output.as_ref().unwrap())
                .unwrap()
                .scene
                .duration_frames,
            40
        );
    }

    #[test]
    fn three_d_help_reaches_the_model_commands_and_field_examples() {
        // Full CLI parsing needs the normal process stack; test threads are smaller on macOS.
        std::thread::Builder::new()
            .name("cli-help-test".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                use clap::Parser;
                let error = crate::Cli::try_parse_from(["rve", "help", "3d"])
                    .err()
                    .unwrap();
                assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
                let help = error.to_string();
                for term in [
                    "inspect",
                    "stage",
                    "import",
                    "depth",
                    "rve explain",
                    "focus_distance",
                    "emissive_rgb",
                    "--scene-lights",
                    "lights.emitter",
                    "--linked",
                ] {
                    assert!(help.contains(term), "{help}");
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn cube_fixture_converts_to_a_valid_scene() {
        let bytes = include_bytes!("../../../examples/gltf-import/cube.gltf");
        let options = GltfImportOptions::default();
        let mut import = convert_gltf_with_options(
            bytes,
            &ConvertLimits::default(),
            &mut |uri| Err(format!("unexpected external read of {uri}")),
            &options,
        )
        .unwrap();
        let model = &import.model;
        assert_eq!((model.meshes.len(), model.objects.len()), (1, 1));
        assert!(model.warnings.is_empty(), "{:?}", model.warnings);
        let args = Args {
            pbr: false,
            scene_lights: false,
            linked: false,
            environment: None,
            agx: false,
            file: "cube.gltf".into(),
            output: Some("cube.scene.json".into()),
            project: None,
            name: None,
            width: 320,
            height: 180,
            fps: options.fps,
            frames: None,
            rest_pose: false,
            animation: None,
            max_bytes: rve_import3d::DEFAULT_MAX_BYTES,
        };
        let (scene, _) = build_scene(&mut import, &args).unwrap();
        rve_project::validate(&scene).unwrap();
        assert_eq!(scene.layers.len(), 1);
        // The camera's local +Z must point from the model toward the eye.
        let (rotation, toward) = fit::aim(30.0, 25.0);
        let [x, y, z, w] = rotation;
        let forward = [
            2.0 * (x * z + w * y),
            2.0 * (y * z - w * x),
            1.0 - 2.0 * (x * x + y * y),
        ];
        for axis in 0..3 {
            assert!((forward[axis] - toward[axis]).abs() < 1.0e-12);
        }
    }

    #[test]
    fn external_buffers_must_be_plain_sibling_files() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        for uri in [
            "",
            "..",
            "../Cargo.toml",
            "/etc/passwd",
            "src/main.rs",
            "a%2Fb",
            "c:x",
        ] {
            assert!(read_sibling(base, uri, 1 << 20).is_err(), "{uri}");
        }
        assert!(read_sibling(base, "src", 1 << 20).is_err()); // a directory
        assert!(read_sibling(base, "Cargo.toml", 1 << 20).is_ok());
        assert!(read_sibling(base, "Cargo.toml", 4).is_err());
    }
}
