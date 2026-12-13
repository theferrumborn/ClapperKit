//! Pure-Rust `model_3d` visual block expander for `rve motion`.
//!
//! Imports project-relative `.glb`/`.gltf` models via `rve-import3d`, fits
//! camera framing (static or smooth orbital turntable), optionally generates
//! procedural studio HDRI environments and soft PCF3x3 key shadows, attaches
//! optional `agx-tonemap-v1` filmic grading, and lowers into native Scene35
//! `scene3d` / `scene3d_textured` layer content.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use rve_import3d::{
    ConvertLimits, GltfAnimationSelection, GltfImportOptions, convert_gltf_with_options, fit,
    placement::fitted_content,
};
use rve_render::scene3d::environment::{StudioEnvironmentPreset, studio_environment_hdr};
use rve_scene::scene3d::{
    AlphaMode3d, Atmosphere3d, Axis3d, AxisTrack3d, CullMode3d, DepthOfField3d, DirectionalLight3d,
    Material3d, Mesh3d, MeshSource3d, Object3d, PbrMaterial3d, PoseAnimation3d, Projection3d,
    QuaternionKeyframe3d, Shadow3d, ShadowFilter3d, SpatialSamples3d, Transform3d,
    TransformAnimation3d, Vertex3d,
};
use rve_scene::{Content, Easing, FrameRate, Keyframe};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraSpec {
    #[serde(default = "default_yaw")]
    yaw_deg: f64,
    #[serde(default = "default_elevation")]
    elevation_deg: f64,
    #[serde(default = "default_fov")]
    fov_deg: f64,
    #[serde(default = "default_one")]
    distance_scale: f64,
    #[serde(default = "default_projection")]
    projection: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraWaypointSpec {
    frame: u32,
    yaw_deg: f64,
    #[serde(default = "default_elevation")]
    elevation_deg: f64,
    #[serde(default = "default_one")]
    distance_scale: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraPathSpec {
    waypoints: Vec<CameraWaypointSpec>,
    #[serde(default = "default_fov")]
    fov_deg: f64,
    #[serde(default = "default_orbit_easing")]
    easing: String,
    steps_per_segment: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DofSpec {
    aperture: f64,
    focus_distance: Option<f64>,
    focus_object: Option<String>,
    #[serde(default)]
    post_process: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialStyleSpec {
    sheen: Option<f32>,
    bump_strength: Option<f32>,
    bump_scale: Option<f32>,
    toon_bands: Option<u32>,
    outline: Option<f32>,
    transmission: Option<f32>,
    ior: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AtmosphereSpec {
    #[serde(default)]
    fog_density: f32,
    #[serde(default)]
    fog_start: f32,
    fog_color_rgb: Option<[f32; 3]>,
    #[serde(default)]
    ground_reflection: f32,
    ground_horizon: Option<f32>,
    #[serde(default)]
    ssao_strength: f32,
    ssao_radius: Option<f32>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BloomSpec {
    Enabled(bool),
    Config {
        #[serde(default = "default_bloom_threshold")]
        threshold: f64,
        #[serde(default = "default_bloom_knee")]
        knee: f64,
        #[serde(default = "default_bloom_sigma")]
        sigma: f64,
        #[serde(default = "default_bloom_intensity")]
        intensity: f64,
    },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum CycloramaSpec {
    Enabled(bool),
    Config {
        #[serde(default = "default_cyclorama_color")]
        color: [f32; 3],
        #[serde(default = "default_cyclorama_scale")]
        scale: f64,
        #[serde(default = "default_cyclorama_height")]
        height: f64,
        #[serde(default)]
        y_offset: f64,
    },
}

fn default_bloom_threshold() -> f64 {
    0.88
}
fn default_bloom_knee() -> f64 {
    0.25
}
fn default_bloom_sigma() -> f64 {
    10.0
}
fn default_bloom_intensity() -> f64 {
    0.40
}
fn default_cyclorama_color() -> [f32; 3] {
    [0.09, 0.11, 0.16]
}
fn default_cyclorama_scale() -> f64 {
    2.6
}
fn default_cyclorama_height() -> f64 {
    2.2
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GroundShadowSpec {
    Enabled(bool),
    Config {
        #[serde(default = "default_ground_color")]
        color: [f32; 3],
        #[serde(default = "default_ground_opacity")]
        opacity: f32,
        #[serde(default = "default_ground_scale")]
        scale: f64,
        #[serde(default = "default_ground_roughness")]
        roughness: f32,
        #[serde(default)]
        y_offset: f64,
    },
}

fn default_projection() -> String {
    "perspective".into()
}
fn default_ground_color() -> [f32; 3] {
    [0.08, 0.10, 0.14]
}
fn default_ground_opacity() -> f32 {
    0.52
}
fn default_ground_scale() -> f64 {
    1.9
}
fn default_ground_roughness() -> f32 {
    0.88
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraOrbitSpec {
    from_deg: f64,
    to_deg: f64,
    #[serde(default = "default_elevation")]
    elevation_deg: f64,
    #[serde(default = "default_fov")]
    fov_deg: f64,
    #[serde(default = "default_one")]
    distance_scale: f64,
    start_frame: Option<u32>,
    end_frame: Option<u32>,
    steps: Option<usize>,
    #[serde(default = "default_orbit_easing")]
    easing: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TonemapSpec {
    Preset(String),
    Config {
        #[serde(default = "default_agx_kind")]
        kind: String,
        #[serde(default = "default_agx_exposure")]
        exposure: f32,
        #[serde(default = "default_agx_contrast")]
        contrast: f32,
        #[serde(default = "default_agx_saturation")]
        saturation: f32,
        #[serde(default = "default_agx_mix")]
        mix: f32,
    },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AmbientSpec {
    Scalar(f32),
    Rgb([f32; 3]),
}

fn default_yaw() -> f64 {
    30.0
}
fn default_elevation() -> f64 {
    20.0
}
fn default_fov() -> f64 {
    38.0
}
fn default_one() -> f64 {
    1.0
}
fn default_orbit_easing() -> String {
    "linear".into()
}
fn default_agx_kind() -> String {
    "agx".into()
}
fn default_agx_exposure() -> f32 {
    0.35
}
fn default_agx_contrast() -> f32 {
    1.15
}
fn default_agx_saturation() -> f32 {
    1.18
}
fn default_agx_mix() -> f32 {
    1.0
}

pub(crate) fn sanitize_asset_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "model".into() } else { out }
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create asset directory {}: {e}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub(crate) fn ensure_asset_registered(
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
    id: &str,
    path: &str,
    kind: &str,
) {
    if registered_ids.insert(id.to_owned()) {
        assets.push(json!({
            "id": id,
            "path": path,
            "kind": kind,
        }));
    }
}

fn parse_fps(document: &Value) -> FrameRate {
    let default = FrameRate {
        numerator: 30,
        denominator: 1,
    };
    let Some(fps) = document.get("fps") else {
        return default;
    };
    if let Some(n) = fps.as_u64().filter(|&v| v > 0 && v <= u32::MAX as u64) {
        return FrameRate {
            numerator: n as u32,
            denominator: 1,
        };
    }
    let num = fps
        .get("numerator")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0 && v <= u32::MAX as u64);
    let den = fps
        .get("denominator")
        .and_then(Value::as_u64)
        .filter(|&v| v > 0 && v <= u32::MAX as u64);
    match (num, den) {
        (Some(n), Some(d)) => FrameRate {
            numerator: n as u32,
            denominator: d as u32,
        },
        _ => default,
    }
}

fn scene_transition_frames(scene: &Value) -> u32 {
    scene
        .get("transition")
        .and_then(|t| t.get("frames"))
        .and_then(Value::as_u64)
        .or_else(|| scene.get("transition_frames").and_then(Value::as_u64))
        .unwrap_or(0) as u32
}

pub(crate) fn compute_scene_windows(scenes: &[Value]) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(scenes.len());
    let mut cursor = 0u32;
    for (i, scene) in scenes.iter().enumerate() {
        let dur = scene
            .get("duration_frames")
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        if i > 0 {
            let tr = scene_transition_frames(scene);
            cursor = cursor.saturating_sub(tr);
        }
        let start = cursor;
        let end = start.saturating_add(dur);
        out.push((start, end));
        cursor = end;
    }
    out
}

fn orbit_progress(t: f64, easing: &str) -> Result<f64, String> {
    let t = t.clamp(0.0, 1.0);
    match easing {
        "linear" => Ok(t),
        "ease_in_out" => Ok(t * t * (3.0 - 2.0 * t)),
        "ease_out" => Ok(1.0 - (1.0 - t).powi(3)),
        "ease_in" => Ok(t.powi(3)),
        other => Err(format!(
            "unsupported model_3d camera_orbit easing `{other}` (linear/ease_in_out/ease_out/ease_in)"
        )),
    }
}

fn tonemap_kernel_effect(spec: TonemapSpec, el_id: &str) -> Result<Option<Value>, String> {
    match spec {
        TonemapSpec::Preset(name) => match name.as_str() {
            "none" => Ok(None),
            "agx" => Ok(Some(json!({
                "type": "kernel",
                "kernel": "agx-tonemap-v1",
                "parameters": [0.35, 1.15, 1.18, 1.0]
            }))),
            "agx_neutral" => Ok(Some(json!({
                "type": "kernel",
                "kernel": "agx-tonemap-v1",
                "parameters": [0.25, 1.0, 1.0, 1.0]
            }))),
            other => Err(format!(
                "model_3d `{el_id}` has unknown tonemap `{other}` (agx/agx_neutral/none)"
            )),
        },
        TonemapSpec::Config {
            kind,
            exposure,
            contrast,
            saturation,
            mix,
        } => {
            if kind != "agx" {
                return Err(format!(
                    "model_3d `{el_id}` has unknown tonemap kind `{kind}` (expected `agx`)"
                ));
            }
            if !(-4.0..=4.0).contains(&exposure)
                || !(0.5..=2.0).contains(&contrast)
                || !(0.0..=2.0).contains(&saturation)
                || !(0.0..=1.0).contains(&mix)
            {
                return Err(format!(
                    "model_3d `{el_id}` agx tonemap parameters out of range (exposure -4..4, contrast 0.5..2, saturation 0..2, mix 0..1)"
                ));
            }
            Ok(Some(json!({
                "type": "kernel",
                "kernel": "agx-tonemap-v1",
                "parameters": [exposure, contrast, saturation, mix]
            })))
        }
    }
}

struct ExpandContext<'a> {
    base: &'a Path,
    asset_root: &'a Path,
    comp_width: u32,
    comp_height: u32,
    fps: FrameRate,
    scene_start: u32,
    scene_duration: u32,
}

fn expand_model3d_element(
    obj: &mut Map<String, Value>,
    ctx: &ExpandContext<'_>,
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let base = ctx.base;
    let asset_root = ctx.asset_root;
    let comp_width = ctx.comp_width;
    let comp_height = ctx.comp_height;
    let fps = ctx.fps;
    let scene_start = ctx.scene_start;
    let scene_duration = ctx.scene_duration;
    let el_id = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or("model_3d element requires string `id`")?
        .to_owned();
    let safe_id = sanitize_asset_stem(&el_id);

    let source_raw = obj
        .remove("source")
        .ok_or_else(|| format!("model_3d `{el_id}` requires `source` path to a .glb/.gltf file"))?;
    let source = source_raw
        .as_str()
        .ok_or_else(|| format!("model_3d `{el_id}` `source` must be a string"))?;
    if !rve_scene::safe_relative_path(source) {
        return Err(format!(
            "model_3d `{el_id}` source `{source}` must be a safe project-relative path"
        ));
    }

    let pbr = obj
        .remove("pbr")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("model_3d `{el_id}` `pbr` must be boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    let scene_lights = obj
        .remove("scene_lights")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("model_3d `{el_id}` `scene_lights` must be boolean"))
        })
        .transpose()?
        .unwrap_or(false);
    let animation_opt = obj
        .remove("animation")
        .map(|v| -> Result<GltfAnimationSelection, String> {
            if let Some(s) = v.as_str() {
                match s {
                    "rest" | "none" => Ok(GltfAnimationSelection::Rest),
                    "first" => Ok(GltfAnimationSelection::First),
                    other => Err(format!(
                        "model_3d `{el_id}` `animation` string `{other}` must be `first` or `rest`"
                    )),
                }
            } else if let Some(idx) = v.as_u64() {
                Ok(GltfAnimationSelection::Index(idx as usize))
            } else {
                Err(format!(
                    "model_3d `{el_id}` `animation` must be a non-negative integer index, `first`, or `rest`"
                ))
            }
        })
        .transpose()?
        .unwrap_or(GltfAnimationSelection::First);
    let clear_rgba: [f32; 4] = obj
        .remove("background")
        .map(serde_json::from_value::<[f32; 4]>)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `background`: {e}"))?
        .unwrap_or([0.0, 0.0, 0.0, 0.0]);

    // Default x/y/width/height to full canvas when omitted.
    obj.entry("x".to_owned()).or_insert_with(|| json!(0.0));
    obj.entry("y".to_owned()).or_insert_with(|| json!(0.0));
    let width = obj
        .get("width")
        .and_then(Value::as_f64)
        .map(|v| v.round() as u32)
        .unwrap_or(comp_width);
    let height = obj
        .get("height")
        .and_then(Value::as_f64)
        .map(|v| v.round() as u32)
        .unwrap_or(comp_height);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return Err(format!(
            "model_3d `{el_id}` width and height must be in 1..=4096"
        ));
    }
    obj.insert("width".into(), json!(width));
    obj.insert("height".into(), json!(height));

    // Read & convert glTF / GLB model through `rve-import3d`.
    let source_path = base.join(source);
    let source_parent = source_path.parent().unwrap_or(base);
    let limits = ConvertLimits::default();
    let gltf_bytes = rve_import3d::read_bounded(&source_path, limits.max_bytes)
        .map_err(|e| format!("model_3d `{el_id}` cannot read `{source}`: {e}"))?;
    let options = GltfImportOptions {
        metallic_roughness_pbr: pbr,
        scene_lights,
        animation: animation_opt,
        fps,
        max_frames: u64::from(scene_duration.max(1)).max(300),
    };
    let mut read_external = |uri: &str| -> Result<Vec<u8>, String> {
        if !rve_scene::safe_relative_path(uri) {
            return Err(format!("unsafe external glTF URI `{uri}`"));
        }
        rve_import3d::read_bounded(&source_parent.join(uri), limits.max_buffer_bytes)
            .map_err(|e| format!("cannot read external glTF buffer `{uri}`: {e}"))
    };
    let mut imported =
        convert_gltf_with_options(&gltf_bytes, &limits, &mut read_external, &options).map_err(
            |e| format!("model_3d `{el_id}` glTF conversion failed for `{source}`: {e}"),
        )?;

    let bounds = imported
        .model
        .world_bounds
        .ok_or_else(|| format!("model_3d `{el_id}` model `{source}` has no geometry bounds"))?;

    // Prefix sidecar PNG texture IDs to avoid collisions across multiple model_3d elements.
    let prefix = format!("{safe_id}-");
    for binding in imported
        .texture_materials
        .iter_mut()
        .chain(imported.texture_metallic_roughness.iter_mut())
        .chain(imported.texture_emissive.iter_mut())
        .chain(imported.texture_normal_maps.iter_mut())
    {
        binding.asset = format!("{prefix}{}", binding.asset);
    }
    for image in &imported.asset_files {
        let asset_id = format!("{prefix}{}", image.id);
        let file_name = format!(".rve-model3d-{}.png", sanitize_asset_stem(&asset_id));
        write_if_changed(&asset_root.join(&file_name), &image.png)?;
        ensure_asset_registered(assets, registered_ids, &asset_id, &file_name, "png");
    }

    // Assemble typed Scene3d / Scene3dTextured content via `rve_import3d::placement::fitted_content`.
    let content = fitted_content(&mut imported, width, height, clear_rgba)
        .map_err(|e| format!("model_3d `{el_id}` framing failed: {e}"))?;

    finalize_studio_scene3d(
        &el_id,
        obj,
        content,
        bounds,
        pbr,
        scene_lights,
        width,
        height,
        scene_start,
        scene_duration,
        asset_root,
        assets,
        registered_ids,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_studio_scene3d(
    el_id: &str,
    obj: &mut Map<String, Value>,
    mut content: Content,
    bounds: rve_import3d::Bounds3,
    pbr: bool,
    scene_lights: bool,
    width: u32,
    height: u32,
    scene_start: u32,
    scene_duration: u32,
    asset_root: &Path,
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let safe_id = sanitize_asset_stem(el_id);
    let env_raw = obj.remove("environment");
    let tonemap_raw = obj.remove("tonemap");
    let shadow_enabled = obj
        .remove("shadow")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("model_3d `{el_id}` `shadow` must be boolean"))
        })
        .transpose()?
        .unwrap_or(!scene_lights);
    let explicit_samples = obj
        .remove("samples")
        .map(|v| -> Result<SpatialSamples3d, String> {
            match v.as_str() {
                Some("fixed4") => Ok(SpatialSamples3d::Fixed4),
                Some("center") => Ok(SpatialSamples3d::Center),
                _ => Err(format!(
                    "model_3d `{el_id}` `samples` must be `fixed4` or `center`"
                )),
            }
        })
        .transpose()?;
    let ambient_override: Option<[f32; 3]> = obj
        .remove("ambient")
        .map(serde_json::from_value::<AmbientSpec>)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `ambient`: {e}"))?
        .map(|spec| match spec {
            AmbientSpec::Scalar(v) => [v, v, v],
            AmbientSpec::Rgb(rgb) => rgb,
        });
    let key_intensity = obj
        .remove("key_intensity")
        .map(|v| {
            v.as_f64()
                .filter(|f| f.is_finite() && (0.0..=64.0).contains(f))
                .ok_or_else(|| {
                    format!("model_3d `{el_id}` `key_intensity` must be a finite number in 0..=64")
                })
        })
        .transpose()?;
    let key_yaw_deg = obj
        .remove("key_yaw_deg")
        .map(|v| {
            v.as_f64()
                .filter(|f| f.is_finite())
                .ok_or_else(|| format!("model_3d `{el_id}` `key_yaw_deg` must be finite"))
        })
        .transpose()?
        .unwrap_or(55.0);
    let key_elevation_deg = obj
        .remove("key_elevation_deg")
        .map(|v| {
            v.as_f64()
                .filter(|f| f.is_finite() && (-85.0..=85.0).contains(f))
                .ok_or_else(|| {
                    format!("model_3d `{el_id}` `key_elevation_deg` must be in -85..=85")
                })
        })
        .transpose()?
        .unwrap_or(40.0);
    let lighting_preset = obj
        .remove("lighting")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("model_3d `{el_id}` `lighting` must be a string"))
        })
        .transpose()?
        .unwrap_or_else(|| "key".into());
    if !matches!(lighting_preset.as_str(), "key" | "three_point") {
        return Err(format!(
            "model_3d `{el_id}` `lighting` `{lighting_preset}` must be `key` or `three_point`"
        ));
    }
    let shadow_resolution = obj
        .remove("shadow_resolution")
        .map(|v| {
            v.as_u64()
                .filter(|&r| (64..=2048).contains(&r))
                .map(|r| r as u32)
                .ok_or_else(|| {
                    format!(
                        "model_3d `{el_id}` `shadow_resolution` must be an integer in 64..=2048"
                    )
                })
        })
        .transpose()?
        .unwrap_or(1024);
    let shadow_bias = obj
        .remove("shadow_bias")
        .map(|v| {
            v.as_f64()
                .filter(|f| f.is_finite() && (0.0..=0.05).contains(f))
                .ok_or_else(|| {
                    format!("model_3d `{el_id}` `shadow_bias` must be finite in 0..=0.05")
                })
        })
        .transpose()?
        .unwrap_or(0.004);
    let ground_shadow: Option<GroundShadowSpec> = obj
        .remove("ground_shadow")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `ground_shadow`: {e}"))?;
    let cyclorama: Option<CycloramaSpec> = obj
        .remove("cyclorama")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `cyclorama`: {e}"))?;
    let bloom_spec: Option<BloomSpec> = obj
        .remove("bloom")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `bloom`: {e}"))?;
    let dof_spec: Option<DofSpec> = obj
        .remove("dof")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `dof`: {e}"))?;
    let material_style: Option<MaterialStyleSpec> = obj
        .remove("material_style")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `material_style`: {e}"))?;
    let atmosphere_spec: Option<AtmosphereSpec> = obj
        .remove("atmosphere")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `atmosphere`: {e}"))?;
    let camera_spec: Option<CameraSpec> = obj
        .remove("camera")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `camera`: {e}"))?;
    let orbit_spec: Option<CameraOrbitSpec> = obj
        .remove("camera_orbit")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `camera_orbit`: {e}"))?;
    let camera_path_spec: Option<CameraPathSpec> = obj
        .remove("camera_path")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("model_3d `{el_id}` invalid `camera_path`: {e}"))?;

    // Resolve optional HDR environment (built-in procedural studio preset or project-relative .hdr).
    let env_asset_id: Option<String> = match env_raw {
        None => None,
        Some(v) => {
            let env_str = v
                .as_str()
                .ok_or_else(|| format!("model_3d `{el_id}` `environment` must be a string"))?;
            if let Some(preset) = StudioEnvironmentPreset::parse(env_str) {
                let id = format!("rve-studio-{}", preset.as_str());
                let file_name = format!(".{id}.hdr");
                let hdr_bytes = studio_environment_hdr(preset, 256)?;
                write_if_changed(&asset_root.join(&file_name), &hdr_bytes)?;
                ensure_asset_registered(assets, registered_ids, &id, &file_name, "hdr");
                Some(id)
            } else if rve_scene::safe_relative_path(env_str) {
                let id = format!("{safe_id}-env");
                ensure_asset_registered(assets, registered_ids, &id, env_str, "hdr");
                Some(id)
            } else {
                return Err(format!(
                    "model_3d `{el_id}` `environment` `{env_str}` must be a studio preset (studio/warm_studio/cool_studio/sunset) or a safe relative .hdr path"
                ));
            }
        }
    };

    // Mutate the freshly created Scene3d to apply studio environment, shadows, lights, and camera orbit.
    let scene_arc = match &mut content {
        Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => scene,
        _ => return Err(format!("model_3d `{el_id}` unexpected native content kind")),
    };
    let scene3d = Arc::make_mut(scene_arc);
    // At 1080p/4K with HDRI IBL (and without DOF), default to single-pass Center sampling so
    // studio 3D scenes stay comfortably within the 1B CPU/GPU parity work budget unless Fixed4 is requested.
    let samples_mode = explicit_samples.unwrap_or_else(|| {
        let viewport_pixels = u64::from(scene3d.width).saturating_mul(u64::from(scene3d.height));
        if dof_spec.is_none() && env_asset_id.is_some() && viewport_pixels >= 1_500_000 {
            SpatialSamples3d::Center
        } else {
            SpatialSamples3d::Fixed4
        }
    });
    scene3d.samples = samples_mode;
    scene3d.environment_asset = env_asset_id.clone();

    if let Some(style) = material_style {
        if let Some(s) = style.sheen
            && (!s.is_finite() || !(0.0..=1.0).contains(&s))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.sheen must be finite in 0..=1"
            ));
        }
        if let Some(b) = style.bump_strength
            && (!b.is_finite() || !(0.0..=1.0).contains(&b))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.bump_strength must be finite in 0..=1"
            ));
        }
        if let Some(sc) = style.bump_scale
            && (!sc.is_finite() || !(0.1..=256.0).contains(&sc))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.bump_scale must be finite in 0.1..=256"
            ));
        }
        if let Some(tb) = style.toon_bands
            && tb != 0
            && !(2..=16).contains(&tb)
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.toon_bands must be 0 or 2..=16"
            ));
        }
        if let Some(o) = style.outline
            && (!o.is_finite() || !(0.0..=1.0).contains(&o))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.outline must be finite in 0..=1"
            ));
        }
        if let Some(t) = style.transmission
            && (!t.is_finite() || !(0.0..=1.0).contains(&t))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.transmission must be finite in 0..=1"
            ));
        }
        if let Some(ior) = style.ior
            && (!ior.is_finite() || !(1.0..=2.5).contains(&ior))
        {
            return Err(format!(
                "model_3d `{el_id}` material_style.ior must be finite in 1.0..=2.5"
            ));
        }
        for mat in &mut scene3d.materials {
            let pbr = mat.pbr.get_or_insert_with(PbrMaterial3d::default);
            if let Some(s) = style.sheen {
                pbr.sheen = s;
            }
            if let Some(b) = style.bump_strength {
                pbr.bump_strength = b;
            }
            if let Some(sc) = style.bump_scale {
                pbr.bump_scale = sc;
            }
            if let Some(tb) = style.toon_bands {
                pbr.toon_bands = tb;
            }
            if let Some(o) = style.outline {
                pbr.outline = o;
            }
            if let Some(t) = style.transmission {
                pbr.transmission = t;
                if t > 0.0 {
                    mat.alpha = AlphaMode3d::Blend {};
                }
            }
            if let Some(ior) = style.ior {
                pbr.ior = ior;
            }
        }
    }

    if let Some(ambient) = ambient_override {
        scene3d.ambient_rgb = ambient;
    } else if env_asset_id.is_some() && !scene_lights {
        // Let the studio HDRI carry diffuse wrap rather than flattening with high flat ambient.
        scene3d.ambient_rgb = [0.04, 0.04, 0.04];
    }

    let bounds_min = bounds.min.map(f64::from);
    let bounds_max = bounds.max.map(f64::from);
    let center = [0, 1, 2].map(|i| (bounds_min[i] + bounds_max[i]) * 0.5);
    let half = [0, 1, 2].map(|i| (bounds_max[i] - bounds_min[i]) * 0.5);
    let radius = (half[0] * half[0] + half[1] * half[1] + half[2] * half[2])
        .sqrt()
        .max(1e-3);

    // Optional radial-feathered ground shadow-receiving disc placed directly beneath the model.
    let ground_cfg = match ground_shadow {
        Some(GroundShadowSpec::Enabled(true)) => Some((
            default_ground_color(),
            default_ground_opacity(),
            default_ground_scale(),
            default_ground_roughness(),
            0.0_f64,
        )),
        Some(GroundShadowSpec::Config {
            color,
            opacity,
            scale,
            roughness,
            y_offset,
        }) => {
            if !opacity.is_finite()
                || !(0.0..=1.0).contains(&opacity)
                || !scale.is_finite()
                || !(0.5..=20.0).contains(&scale)
                || !roughness.is_finite()
                || !(0.05..=1.0).contains(&roughness)
                || !y_offset.is_finite()
            {
                return Err(format!(
                    "model_3d `{el_id}` ground_shadow parameters out of range"
                ));
            }
            Some((color, opacity, scale, roughness, y_offset))
        }
        _ => None,
    };
    let mut has_ground = ground_cfg.is_some();
    if let Some((g_color, g_opacity, g_scale, g_roughness, y_offset)) = ground_cfg {
        let outer_r = (radius * g_scale).max(0.1);
        let inner_r = outer_r * 0.55;
        let segs: u32 = 32;
        let mut vertices = Vec::with_capacity((1 + segs * 2) as usize);
        let mut triangles = Vec::with_capacity((segs * 3) as usize);
        vertices.push(Vertex3d {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
        });
        for i in 0..segs {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(segs);
            let (s, c) = a.sin_cos();
            vertices.push(Vertex3d {
                position: [inner_r * c, 0.0, inner_r * s],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
        for i in 0..segs {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(segs);
            let (s, c) = a.sin_cos();
            vertices.push(Vertex3d {
                position: [outer_r * c, 0.0, outer_r * s],
                normal: [0.0, 1.0, 0.0],
                color: [1.0, 1.0, 1.0, 0.0],
            });
        }
        for i in 0..segs {
            let next = (i + 1) % segs;
            let in0 = 1 + i;
            let in1 = 1 + next;
            let out0 = 1 + segs + i;
            let out1 = 1 + segs + next;
            // Counter-clockwise winding viewed from +Y.
            triangles.push([0, in1, in0]);
            triangles.push([in0, in1, out1]);
            triangles.push([in0, out1, out0]);
        }
        let mesh_id = format!("{safe_id}-ground-mesh");
        let mat_id = format!("{safe_id}-ground-mat");
        scene3d.meshes.push(Mesh3d {
            id: mesh_id.clone(),
            source: MeshSource3d::Indexed {
                vertices,
                triangles,
            },
        });
        scene3d.materials.push(Material3d {
            id: mat_id.clone(),
            base_rgba: [g_color[0], g_color[1], g_color[2], g_opacity],
            alpha: AlphaMode3d::Blend {},
            diffuse: 1.0,
            specular_rgb: [0.0; 3],
            shininess: 8.0,
            cull: CullMode3d::Back,
            // Matte shadow-catcher floors (roughness >= 0.85) stay on the diffuse
            // path so they receive crisp PCF shadows without charging 160x specular
            // IBL work across the whole floor disc. Lower roughness (< 0.85) enables
            // glossy PBR studio floor reflections.
            pbr: (pbr && g_roughness < 0.85).then_some(PbrMaterial3d {
                metallic: 0.0,
                roughness: g_roughness,
                emissive_rgb: [0.0; 3],
                normal_scale: 1.0,
                ..Default::default()
            }),
        });
        scene3d.objects.push(Object3d {
            id: format!("{safe_id}-ground"),
            mesh: mesh_id,
            material: mat_id,
            transform: Transform3d {
                translation: [center[0], bounds_min[1] - y_offset, center[2]],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
            animations: TransformAnimation3d {
                translation: Vec::new(),
                scale: Vec::new(),
                rotation: Vec::new(),
            },
            casts_shadow: false,
            receives_shadow: true,
        });
    }

    // Optional 3D curved studio cyclorama (infinity cove) backdrop receiving soft shadows.
    if let Some(cyc) = cyclorama {
        let cyc_cfg = match cyc {
            CycloramaSpec::Enabled(false) => None,
            CycloramaSpec::Enabled(true) => Some((
                default_cyclorama_color(),
                default_cyclorama_scale(),
                default_cyclorama_height(),
                0.0_f64,
            )),
            CycloramaSpec::Config {
                color,
                scale,
                height,
                y_offset,
            } => Some((color, scale, height, y_offset)),
        };
        if let Some((c_color, c_scale, c_height, c_y_offset)) = cyc_cfg {
            if c_color
                .iter()
                .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
                || !(1.0..=8.0).contains(&c_scale)
                || !(0.5..=8.0).contains(&c_height)
            {
                return Err(format!(
                    "model_3d `{el_id}` cyclorama parameters out of range"
                ));
            }
            let half_w = (radius * c_scale * 1.4).max(0.25);
            let floor_front = (radius * c_scale * 0.9).max(0.2);
            let cove_r = (radius * c_scale * 0.45).max(0.1);
            let back_z = -(radius * c_scale * 0.75).max(0.2);
            let wall_h = (radius * c_height * 1.8).max(cove_r + 0.1);
            // Profile points (y, z, ny, nz) from front floor (+Y normal) -> quarter-circle cove -> top of rear wall (+Z normal).
            let mut profile: Vec<(f64, f64, f64, f64)> = Vec::new();
            profile.push((0.0, floor_front, 1.0, 0.0));
            let cove_start_z = back_z + cove_r;
            let cove_segs = 4usize;
            for i in 0..=cove_segs {
                let angle = (i as f64 / cove_segs as f64) * std::f64::consts::FRAC_PI_2;
                let y = cove_r * (1.0 - angle.cos());
                let z = cove_start_z - cove_r * angle.sin();
                let ny = angle.cos();
                let nz = angle.sin();
                profile.push((y, z, ny, nz));
            }
            profile.push((wall_h, back_z, 0.0, 1.0));
            // Subdivide across X so angled camera views have tight triangle bounding boxes (avoids 1080p/4K bbox work blowup).
            let x_segs = 6usize;
            let cols = x_segs + 1;
            let mut vertices = Vec::with_capacity(profile.len() * cols);
            let mut triangles = Vec::with_capacity((profile.len() - 1) * x_segs * 2);
            for &(py, pz, ny, nz) in &profile {
                for xi in 0..cols {
                    let frac = xi as f64 / x_segs as f64;
                    let px = -half_w + 2.0 * half_w * frac;
                    vertices.push(Vertex3d {
                        position: [px, py, pz],
                        normal: [0.0, ny, nz],
                        color: [1.0, 1.0, 1.0, 1.0],
                    });
                }
            }
            for i in 0..(profile.len() - 1) {
                let row0 = (i * cols) as u32;
                let row1 = ((i + 1) * cols) as u32;
                for xi in 0..x_segs as u32 {
                    let a = row0 + xi;
                    let b = a + 1;
                    let c = row1 + xi;
                    let d = c + 1;
                    triangles.push([a, b, d]);
                    triangles.push([a, d, c]);
                }
            }
            let mesh_id = format!("{safe_id}-cyclorama-mesh");
            let mat_id = format!("{safe_id}-cyclorama-mat");
            scene3d.meshes.push(Mesh3d {
                id: mesh_id.clone(),
                source: MeshSource3d::Indexed {
                    vertices,
                    triangles,
                },
            });
            scene3d.materials.push(Material3d {
                id: mat_id.clone(),
                base_rgba: [c_color[0], c_color[1], c_color[2], 1.0],
                alpha: AlphaMode3d::Opaque {},
                diffuse: 1.0,
                specular_rgb: [0.0; 3],
                shininess: 8.0,
                cull: CullMode3d::Back,
                pbr: None,
            });
            scene3d.objects.push(Object3d {
                id: format!("{safe_id}-cyclorama"),
                mesh: mesh_id,
                material: mat_id,
                transform: Transform3d {
                    translation: [center[0], bounds_min[1] - c_y_offset, center[2]],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                animations: TransformAnimation3d {
                    translation: Vec::new(),
                    scale: Vec::new(),
                    rotation: Vec::new(),
                },
                casts_shadow: false,
                receives_shadow: true,
            });
            has_ground = true;
        }
    }

    // Configure key light direction, intensity, three-point studio rig, and tight PCF3x3 shadow map.
    if !scene_lights && let Some(key) = scene3d.lights.first_mut() {
        let (light_rot, toward_light) = fit::aim(key_yaw_deg, key_elevation_deg);
        key.rotation_xyzw = light_rot;
        key.intensity = key_intensity.unwrap_or(if env_asset_id.is_some() { 1.15 } else { 1.0 });
        if shadow_enabled {
            let shadow_span = if has_ground {
                radius * 3.8
            } else {
                radius * 2.6
            };
            let origin = [0, 1, 2].map(|i| center[i] + toward_light[i] * (radius * 2.8));
            key.shadow = Shadow3d::Orthographic {
                origin,
                origin_translation_tracks: Vec::new(),
                vertical_span: shadow_span.max(0.01),
                near: (radius * 0.2).max(1e-4),
                far: (radius * 6.0).max(0.05),
                resolution: shadow_resolution,
                bias_ndc: shadow_bias,
                filter: ShadowFilter3d::Pcf3x3,
            };
            let blend_materials: BTreeSet<&str> = scene3d
                .materials
                .iter()
                .filter(|m| matches!(m.alpha, AlphaMode3d::Blend {}))
                .map(|m| m.id.as_str())
                .collect();
            for object in &mut scene3d.objects {
                object.casts_shadow = !blend_materials.contains(object.material.as_str());
                object.receives_shadow = true;
            }
        }
        if lighting_preset == "three_point" && scene3d.lights.len() < 8 {
            let (fill_rot, _) = fit::aim(key_yaw_deg - 105.0, 22.0);
            let (rim_rot, _) = fit::aim(key_yaw_deg + 165.0, 36.0);
            scene3d.lights.push(DirectionalLight3d {
                id: "fill".into(),
                rotation_xyzw: fill_rot,
                rotation_keys: Vec::new(),
                position_tracks: Vec::new(),
                linear_rgb: [0.78, 0.88, 1.0],
                intensity: 0.42,
                intensity_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter: None,
            });
            scene3d.lights.push(DirectionalLight3d {
                id: "rim".into(),
                rotation_xyzw: rim_rot,
                rotation_keys: Vec::new(),
                position_tracks: Vec::new(),
                linear_rgb: [1.0, 0.96, 0.90],
                intensity: 0.85,
                intensity_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter: None,
            });
        }
    }

    let mut focus_default_distance = [0, 1, 2]
        .map(|a| scene3d.camera.pose.translation[a] - center[a])
        .iter()
        .map(|v| v * v)
        .sum::<f64>()
        .sqrt()
        .max(radius * 0.5);

    // Apply custom waypoint camera_path, circular camera_orbit, or static camera override.
    if let Some(path) = camera_path_spec {
        if path.waypoints.len() < 2 || !(10.0..=120.0).contains(&path.fov_deg) {
            return Err(format!(
                "model_3d `{el_id}` camera_path needs at least 2 waypoints and fov_deg in 10..=120"
            ));
        }
        for pair in path.waypoints.windows(2) {
            if pair[1].frame <= pair[0].frame {
                return Err(format!(
                    "model_3d `{el_id}` camera_path waypoint frames must strictly increase"
                ));
            }
        }
        for wp in &path.waypoints {
            if !wp.yaw_deg.is_finite()
                || !(-82.0..=82.0).contains(&wp.elevation_deg)
                || !(0.25..=10.0).contains(&wp.distance_scale)
            {
                return Err(format!(
                    "model_3d `{el_id}` camera_path waypoint parameters out of range"
                ));
            }
        }
        let seg_steps = path.steps_per_segment.unwrap_or(10).clamp(2, 48);
        let mut tx_keys = Vec::new();
        let mut ty_keys = Vec::new();
        let mut tz_keys = Vec::new();
        let mut rot_keys = Vec::new();
        let mut prev_q: Option<[f64; 4]> = None;
        let mut last_frame = None;
        let mut max_dist = 0.0_f64;
        let mut min_dist = f64::INFINITY;

        for seg in path.waypoints.windows(2) {
            let a = &seg[0];
            let b = &seg[1];
            let span = b.frame - a.frame;
            for i in 0..=seg_steps {
                let frac = i as f64 / seg_steps as f64;
                let frame = u64::from(scene_start)
                    + u64::from(a.frame)
                    + (f64::from(span) * frac).round() as u64;
                if last_frame == Some(frame) {
                    continue;
                }
                last_frame = Some(frame);
                let p = orbit_progress(frac, &path.easing)?;
                let yaw = a.yaw_deg + (b.yaw_deg - a.yaw_deg) * p;
                let elev = a.elevation_deg + (b.elevation_deg - a.elevation_deg) * p;
                let scale = a.distance_scale + (b.distance_scale - a.distance_scale) * p;
                let (mut q, toward) = fit::aim(yaw, elev);
                let fitted = fit::perspective(bounds, width, height, path.fov_deg, toward)?;
                let base_d = [0, 1, 2]
                    .map(|k| fitted.eye[k] - center[k])
                    .iter()
                    .map(|v| v * v)
                    .sum::<f64>()
                    .sqrt();
                let dist = (base_d * scale).max(radius * 1.15);
                max_dist = max_dist.max(dist);
                min_dist = min_dist.min(dist);
                if let Some(prev) = prev_q
                    && prev[0] * q[0] + prev[1] * q[1] + prev[2] * q[2] + prev[3] * q[3] < 0.0
                {
                    q = [-q[0], -q[1], -q[2], -q[3]];
                }
                prev_q = Some(q);
                let eye = [0, 1, 2].map(|k| center[k] + toward[k] * dist);
                tx_keys.push(Keyframe {
                    frame,
                    value: eye[0],
                    easing: Easing::Linear,
                });
                ty_keys.push(Keyframe {
                    frame,
                    value: eye[1],
                    easing: Easing::Linear,
                });
                tz_keys.push(Keyframe {
                    frame,
                    value: eye[2],
                    easing: Easing::Linear,
                });
                rot_keys.push(QuaternionKeyframe3d {
                    frame,
                    value_xyzw: q,
                    easing: Easing::Linear,
                });
            }
        }
        scene3d.camera.pose.translation = [tx_keys[0].value, ty_keys[0].value, tz_keys[0].value];
        scene3d.camera.pose.rotation_xyzw = rot_keys[0].value_xyzw;
        scene3d.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: path.fov_deg,
        };
        scene3d.camera.near = (min_dist - radius).max(radius * 0.05) * 0.5;
        scene3d.camera.far = (max_dist + radius * 3.0) * 2.5;
        focus_default_distance = (min_dist + max_dist) * 0.5;
        scene3d.camera.animations = PoseAnimation3d {
            translation: vec![
                AxisTrack3d {
                    axis: Axis3d::X,
                    keyframes: tx_keys,
                },
                AxisTrack3d {
                    axis: Axis3d::Y,
                    keyframes: ty_keys,
                },
                AxisTrack3d {
                    axis: Axis3d::Z,
                    keyframes: tz_keys,
                },
            ],
            rotation: rot_keys,
        };
    } else if let Some(orbit) = orbit_spec {
        if !(0.25..=10.0).contains(&orbit.distance_scale)
            || !orbit.from_deg.is_finite()
            || !orbit.to_deg.is_finite()
            || !(-82.0..=82.0).contains(&orbit.elevation_deg)
            || !(10.0..=120.0).contains(&orbit.fov_deg)
        {
            return Err(format!(
                "model_3d `{el_id}` camera_orbit parameters out of range"
            ));
        }
        let el_start = obj.get("start_frame").and_then(Value::as_u64).unwrap_or(0) as u32;
        let el_end = obj
            .get("end_frame")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(scene_duration);
        let local_start = orbit.start_frame.unwrap_or(el_start);
        let local_end = orbit.end_frame.unwrap_or(el_end);
        if local_end <= local_start {
            return Err(format!(
                "model_3d `{el_id}` camera_orbit end_frame must be greater than start_frame"
            ));
        }
        let span = (local_end - local_start) as usize;
        let steps = orbit
            .steps
            .unwrap_or_else(|| (span / 4).clamp(8, 48))
            .clamp(2, 120);

        // Find the maximum camera fit distance across the orbit so the model stays framed at every angle.
        let mut max_distance = 0.0_f64;
        for i in 0..=steps {
            let p = orbit_progress(i as f64 / steps as f64, &orbit.easing)?;
            let yaw = orbit.from_deg + (orbit.to_deg - orbit.from_deg) * p;
            let (_, toward) = fit::aim(yaw, orbit.elevation_deg);
            let fitted = fit::perspective(bounds, width, height, orbit.fov_deg, toward)?;
            let d = [0, 1, 2]
                .map(|a| fitted.eye[a] - center[a])
                .iter()
                .map(|v| v * v)
                .sum::<f64>()
                .sqrt();
            max_distance = max_distance.max(d);
        }
        let orbit_dist = (max_distance * orbit.distance_scale).max(radius * 1.15);

        let mut tx_keys = Vec::with_capacity(steps + 1);
        let mut ty_keys = Vec::with_capacity(steps + 1);
        let mut tz_keys = Vec::with_capacity(steps + 1);
        let mut rot_keys = Vec::with_capacity(steps + 1);
        let mut prev_q: Option<[f64; 4]> = None;
        let mut last_frame = None;

        for i in 0..=steps {
            let frac = i as f64 / steps as f64;
            let frame = u64::from(scene_start)
                + u64::from(local_start)
                + (f64::from(local_end - local_start) * frac).round() as u64;
            if last_frame == Some(frame) {
                continue;
            }
            last_frame = Some(frame);
            let p = orbit_progress(frac, &orbit.easing)?;
            let yaw = orbit.from_deg + (orbit.to_deg - orbit.from_deg) * p;
            let (mut q, toward) = fit::aim(yaw, orbit.elevation_deg);
            // Keep consecutive quaternions in the same hemisphere so slerp always takes the shortest arc.
            if let Some(prev) = prev_q
                && prev[0] * q[0] + prev[1] * q[1] + prev[2] * q[2] + prev[3] * q[3] < 0.0
            {
                q = [-q[0], -q[1], -q[2], -q[3]];
            }
            prev_q = Some(q);
            let eye = [0, 1, 2].map(|a| center[a] + toward[a] * orbit_dist);
            tx_keys.push(Keyframe {
                frame,
                value: eye[0],
                easing: Easing::Linear,
            });
            ty_keys.push(Keyframe {
                frame,
                value: eye[1],
                easing: Easing::Linear,
            });
            tz_keys.push(Keyframe {
                frame,
                value: eye[2],
                easing: Easing::Linear,
            });
            rot_keys.push(QuaternionKeyframe3d {
                frame,
                value_xyzw: q,
                easing: Easing::Linear,
            });
        }

        let (start_rot, start_toward) = fit::aim(orbit.from_deg, orbit.elevation_deg);
        scene3d.camera.pose.translation =
            [0, 1, 2].map(|a| center[a] + start_toward[a] * orbit_dist);
        scene3d.camera.pose.rotation_xyzw = start_rot;
        scene3d.camera.projection = Projection3d::Perspective {
            vertical_fov_degrees: orbit.fov_deg,
        };
        scene3d.camera.near = (orbit_dist - radius).max(radius * 0.05) * 0.5;
        scene3d.camera.far = (orbit_dist + radius * 3.0) * 2.5;
        focus_default_distance = orbit_dist;
        scene3d.camera.animations = PoseAnimation3d {
            translation: vec![
                AxisTrack3d {
                    axis: Axis3d::X,
                    keyframes: tx_keys,
                },
                AxisTrack3d {
                    axis: Axis3d::Y,
                    keyframes: ty_keys,
                },
                AxisTrack3d {
                    axis: Axis3d::Z,
                    keyframes: tz_keys,
                },
            ],
            rotation: rot_keys,
        };
    } else if let Some(cam) = camera_spec {
        if !(0.25..=10.0).contains(&cam.distance_scale)
            || !cam.yaw_deg.is_finite()
            || !(-82.0..=82.0).contains(&cam.elevation_deg)
            || !(10.0..=120.0).contains(&cam.fov_deg)
        {
            return Err(format!("model_3d `{el_id}` camera parameters out of range"));
        }
        let (rot, toward) = fit::aim(cam.yaw_deg, cam.elevation_deg);
        let fitted = fit::perspective(bounds, width, height, cam.fov_deg, toward)?;
        let base_dist = [0, 1, 2]
            .map(|a| fitted.eye[a] - center[a])
            .iter()
            .map(|v| v * v)
            .sum::<f64>()
            .sqrt();
        let dist = (base_dist * cam.distance_scale).max(radius * 1.15);
        scene3d.camera.pose.translation = [0, 1, 2].map(|a| center[a] + toward[a] * dist);
        scene3d.camera.pose.rotation_xyzw = rot;
        scene3d.camera.projection = match cam.projection.as_str() {
            "perspective" => Projection3d::Perspective {
                vertical_fov_degrees: cam.fov_deg,
            },
            "orthographic" => Projection3d::Orthographic {
                vertical_span: (radius * 2.35 * cam.distance_scale).max(0.05),
            },
            other => {
                return Err(format!(
                    "model_3d `{el_id}` camera.projection `{other}` must be `perspective` or `orthographic`"
                ));
            }
        };
        scene3d.camera.near = (dist - radius).max(radius * 0.05) * 0.5;
        scene3d.camera.far = (dist + radius * 3.0) * 2.5;
        focus_default_distance = dist;
    }

    // Optional thin-lens Depth of Field and focus target object.
    if let Some(dof) = dof_spec {
        if !dof.aperture.is_finite() || dof.aperture <= 0.0 || dof.aperture > radius * 2.0 {
            return Err(format!(
                "model_3d `{el_id}` dof.aperture must be finite and positive"
            ));
        }
        let focus_distance = dof.focus_distance.unwrap_or(focus_default_distance);
        if !focus_distance.is_finite() || focus_distance <= 0.0 {
            return Err(format!(
                "model_3d `{el_id}` dof.focus_distance must be finite and positive"
            ));
        }
        scene3d.camera.depth_of_field = Some(DepthOfField3d {
            aperture_radius: dof.aperture,
            focus_distance,
            post_process: dof.post_process,
        });
        scene3d.camera.focus_object = dof.focus_object;
        // Scene35 thin-lens DOF uses the four camera passes as aperture samples and requires Center sampling.
        scene3d.samples = SpatialSamples3d::Center;
    }

    if let Some(atmo) = atmosphere_spec {
        let mut cfg = Atmosphere3d {
            fog_density: atmo.fog_density,
            fog_start: atmo.fog_start,
            ground_reflection: atmo.ground_reflection,
            ssao_strength: atmo.ssao_strength,
            ..Default::default()
        };
        if let Some(rgb) = atmo.fog_color_rgb {
            cfg.fog_color_rgb = rgb;
        }
        if let Some(h) = atmo.ground_horizon {
            cfg.ground_horizon = h;
        }
        if let Some(r) = atmo.ssao_radius {
            cfg.ssao_radius = r;
        }
        scene3d.camera.atmosphere = Some(cfg);
    }

    // Optionally attach HDR Bloom BEFORE AgX so overbright emissive/specular highlights glow cleanly.
    if let Some(bloom) = bloom_spec {
        let cfg = match bloom {
            BloomSpec::Enabled(false) => None,
            BloomSpec::Enabled(true) => Some((
                default_bloom_threshold(),
                default_bloom_knee(),
                default_bloom_sigma(),
                default_bloom_intensity(),
            )),
            BloomSpec::Config {
                threshold,
                knee,
                sigma,
                intensity,
            } => Some((threshold, knee, sigma, intensity)),
        };
        if let Some((threshold, knee, sigma, intensity)) = cfg {
            if !(0.0..=1.0).contains(&threshold)
                || !(0.0..=1.0).contains(&knee)
                || !(0.0..=64.0).contains(&sigma)
                || !(0.0..=16.0).contains(&intensity)
            {
                return Err(format!("model_3d `{el_id}` bloom parameters out of range"));
            }
            let effects = obj
                .entry("effects".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            let arr = effects
                .as_array_mut()
                .ok_or_else(|| format!("model_3d `{el_id}` `effects` must be an array"))?;
            arr.push(json!({
                "type": "bloom",
                "threshold": threshold,
                "knee": knee,
                "sigma": sigma,
                "intensity": intensity,
            }));
        }
    }

    // Optionally attach AgX filmic tone mapping kernel to the layer's effect chain.
    if let Some(raw_tm) = tonemap_raw {
        let parsed: TonemapSpec = serde_json::from_value(raw_tm)
            .map_err(|e| format!("model_3d `{el_id}` invalid `tonemap`: {e}"))?;
        if let Some(effect) = tonemap_kernel_effect(parsed, el_id)? {
            let effects = obj
                .entry("effects".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            let arr = effects
                .as_array_mut()
                .ok_or_else(|| format!("model_3d `{el_id}` `effects` must be an array"))?;
            arr.push(effect);
        }
    }

    let content_value = serde_json::to_value(&content)
        .map_err(|e| format!("model_3d `{el_id}` failed to serialize scene3d content: {e}"))?;
    obj.insert("kind".into(), json!("scene3d"));
    obj.insert("scene3d".into(), content_value);
    Ok(())
}

/// Expand all `kind: "model_3d"` elements across scenes and components into native
/// `kind: "scene3d"` elements while writing sidecar PNG/HDR assets under `asset_root`.
pub(crate) fn apply(document: &mut Value, base: &Path, asset_root: &Path) -> Result<(), String> {
    let comp_width = document
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(1280) as u32;
    let comp_height = document
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(720) as u32;
    let fps = parse_fps(document);

    // Quick check so compositions without `model_3d` do zero work.
    let has_model3d = ["scenes", "components"].iter().any(|key| {
        document
            .get(*key)
            .and_then(Value::as_array)
            .is_some_and(|owners| {
                owners.iter().any(|owner| {
                    owner
                        .get("elements")
                        .and_then(Value::as_array)
                        .is_some_and(|els| {
                            els.iter().any(|el| {
                                el.get("kind").and_then(Value::as_str) == Some("model_3d")
                            })
                        })
                })
            })
    });
    if !has_model3d {
        return Ok(());
    }

    let mut assets = document
        .get("assets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut registered_ids: BTreeSet<String> = assets
        .iter()
        .filter_map(|a| a.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();

    if let Some(scenes) = document.get_mut("scenes").and_then(Value::as_array_mut) {
        let windows = compute_scene_windows(scenes);
        for (scene, (scene_start, scene_end)) in scenes.iter_mut().zip(windows) {
            let scene_dur = scene_end.saturating_sub(scene_start).max(1);
            let Some(elements) = scene.get_mut("elements").and_then(Value::as_array_mut) else {
                continue;
            };
            for el in elements {
                if el.get("kind").and_then(Value::as_str) == Some("model_3d")
                    && let Some(obj) = el.as_object_mut()
                {
                    let ctx = ExpandContext {
                        base,
                        asset_root,
                        comp_width,
                        comp_height,
                        fps,
                        scene_start,
                        scene_duration: scene_dur,
                    };
                    expand_model3d_element(obj, &ctx, &mut assets, &mut registered_ids)?;
                }
            }
        }
    }

    if let Some(components) = document.get_mut("components").and_then(Value::as_array_mut) {
        for comp in components {
            let cw = comp
                .get("width")
                .and_then(Value::as_u64)
                .unwrap_or(u64::from(comp_width)) as u32;
            let ch = comp
                .get("height")
                .and_then(Value::as_u64)
                .unwrap_or(u64::from(comp_height)) as u32;
            let dur = comp
                .get("duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(60) as u32;
            let Some(elements) = comp.get_mut("elements").and_then(Value::as_array_mut) else {
                continue;
            };
            for el in elements {
                if el.get("kind").and_then(Value::as_str) == Some("model_3d")
                    && let Some(obj) = el.as_object_mut()
                {
                    let ctx = ExpandContext {
                        base,
                        asset_root,
                        comp_width: cw,
                        comp_height: ch,
                        fps,
                        scene_start: 0,
                        scene_duration: dur,
                    };
                    expand_model3d_element(obj, &ctx, &mut assets, &mut registered_ids)?;
                }
            }
        }
    }

    if let Some(root_obj) = document.as_object_mut() {
        root_obj.insert("assets".into(), Value::Array(assets));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::json;

    #[test]
    fn model_3d_compiles_glb_with_studio_hdri_agx_and_camera_orbit() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let glb_src = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/gltf-import/emissive-signal-panel.glb");
        assert!(glb_src.exists(), "fixture missing: {}", glb_src.display());

        let unique = format!(
            "rve-model3d-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(&glb_src, dir.join("panel.glb")).unwrap();

        let font_src = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("assets/fonts/NotoSans-Regular.ttf");
        fs::copy(&font_src, dir.join("font.ttf")).unwrap();

        let motion = json!({
            "format_version": 1,
            "name": "model3d-unit-test",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#0d1117",
            "theme": {"text": "#ffffff", "accent": "#58a6ff", "muted": "#8b949e"},
            "font": {"path": "font.ttf", "family": "Noto Sans"},
            "scenes": [{
                "id": "hero",
                "duration_frames": 60,
                "elements": [{
                    "id": "panel",
                    "kind": "model_3d",
                    "source": "panel.glb",
                    "x": 0,
                    "y": 0,
                    "width": 640,
                    "height": 360,
                    "pbr": true,
                    "environment": "studio",
                    "tonemap": "agx",
                    "shadow": true,
                    "camera_orbit": {
                        "from_deg": -25.0,
                        "to_deg": 35.0,
                        "elevation_deg": 18.0,
                        "distance_scale": 1.1,
                        "easing": "ease_in_out"
                    }
                }]
            }]
        });

        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&motion_path, serde_json::to_vec_pretty(&motion).unwrap()).unwrap();
        crate::compile_file(&motion_path, &scene_path).expect("compile model_3d motion");

        let compiled_bytes = fs::read(&scene_path).unwrap();
        let scene = rve_scene::parse_scene_bytes(&compiled_bytes).expect("parse compiled Scene35");
        scene.validate().expect("validate compiled Scene35");

        assert!(dir.join(".rve-studio-studio.hdr").exists());
        assert!(
            scene
                .assets
                .iter()
                .any(|a| a.id == "rve-studio-studio" && a.kind == rve_scene::AssetKind::Hdr)
        );
        let layer = &scene.layers[0];
        assert!(layer.effects.iter().any(
            |e| matches!(e, rve_scene::Effect::Kernel { kernel, .. } if kernel == "agx-tonemap-v1")
        ));
        match &layer.content {
            rve_scene::Content::Scene3d { scene: s3d }
            | rve_scene::Content::Scene3dTextured { scene: s3d, .. } => {
                assert_eq!(s3d.environment_asset.as_deref(), Some("rve-studio-studio"));
                assert!(!s3d.camera.animations.rotation.is_empty());
                assert_eq!(s3d.camera.animations.translation.len(), 3);
            }
            other => panic!("expected Scene3d content, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_3d_supports_ground_shadow_three_point_dof_and_camera_path() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let glb_src = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples/gltf-import/emissive-signal-panel.glb");
        let font_src = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("assets/fonts/NotoSans-Regular.ttf");

        let unique = format!(
            "rve-model3d-pro-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).unwrap();
        fs::copy(&glb_src, dir.join("panel.glb")).unwrap();
        fs::copy(&font_src, dir.join("font.ttf")).unwrap();

        let motion = json!({
            "format_version": 1,
            "name": "model3d-pro-test",
            "width": 640,
            "height": 360,
            "fps": {"numerator": 30, "denominator": 1},
            "background": "#0b0e14",
            "theme": {"text": "#ffffff", "accent": "#58a6ff", "muted": "#8b949e"},
            "font": {"path": "font.ttf", "family": "Noto Sans"},
            "scenes": [{
                "id": "pro",
                "duration_frames": 60,
                "elements": [{
                    "id": "hero",
                    "kind": "model_3d",
                    "source": "panel.glb",
                    "width": 640,
                    "height": 360,
                    "pbr": true,
                    "environment": "warm_studio",
                    "lighting": "three_point",
                    "ground_shadow": true,
                    "shadow": true,
                    "shadow_resolution": 1024,
                    "dof": { "aperture": 0.03, "post_process": true },
                    "material_style": { "sheen": 0.6, "bump_strength": 0.35, "bump_scale": 12.0, "toon_bands": 3, "outline": 0.75 },
                    "atmosphere": { "fog_density": 0.14, "fog_start": 1.0, "fog_color_rgb": [0.16, 0.14, 0.12], "ground_reflection": 0.7, "ground_horizon": 0.56 },
                    "tonemap": "agx",
                    "camera_path": {
                        "easing": "ease_in_out",
                        "waypoints": [
                            {"frame": 0, "yaw_deg": -35.0, "elevation_deg": 12.0, "distance_scale": 1.2},
                            {"frame": 30, "yaw_deg": 0.0, "elevation_deg": 24.0, "distance_scale": 0.95},
                            {"frame": 60, "yaw_deg": 35.0, "elevation_deg": 16.0, "distance_scale": 1.1}
                        ]
                    }
                }]
            }]
        });

        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&motion_path, serde_json::to_vec_pretty(&motion).unwrap()).unwrap();
        crate::compile_file(&motion_path, &scene_path).expect("compile pro model_3d");
        let scene =
            rve_scene::parse_scene_bytes(&fs::read(&scene_path).unwrap()).expect("parse Scene35");
        scene.validate().expect("validate Scene35");

        match &scene.layers[0].content {
            rve_scene::Content::Scene3d { scene: s3d }
            | rve_scene::Content::Scene3dTextured { scene: s3d, .. } => {
                assert_eq!(s3d.lights.len(), 3, "three_point rig adds key+fill+rim");
                assert!(s3d.camera.depth_of_field.is_some());
                assert!(s3d.camera.depth_of_field.unwrap().post_process);
                let atmo = s3d.camera.atmosphere.expect("atmosphere should be set");
                assert!((atmo.fog_density - 0.14).abs() < 1e-6);
                assert!((atmo.ground_reflection - 0.7).abs() < 1e-6);
                assert!(
                    s3d.materials
                        .iter()
                        .any(|m| m.pbr.is_some_and(|p| p.sheen == 0.6
                            && p.bump_strength == 0.35
                            && p.toon_bands == 3
                            && p.outline == 0.75))
                );
                assert!(s3d.objects.iter().any(|o| o.id == "hero-ground"));
                assert!(s3d.camera.animations.rotation.len() >= 10);
            }
            other => panic!("expected Scene3d, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
