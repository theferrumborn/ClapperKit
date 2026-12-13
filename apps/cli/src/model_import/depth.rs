//! Layer-local native 3D depth AOV; this does not apply outer 2D compositing.
use std::error::Error;
use std::io::{self, Write};
use std::path::PathBuf;

use crate::BackendChoice;
use rve_render::scene3d::{
    NormalMapSource3d,
    cpu::CpuViewport3d,
    prepare::{PreparationBudget3d, PreparedMotion3d, PreparedScene3d},
};
use rve_render::{Backend, Renderer};
use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
use serde::{Serialize, Serializer, ser::SerializeSeq};
use serde_json::{Value, json};

// Account for prepared state, execution and the bounded encoded output independently.
const TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const PREPARED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 80 * 1024 * 1024;

#[derive(clap::Args)]
pub(crate) struct DepthArgs {
    /// Existing native RVE scene; depth is local to the selected 3D layer.
    scene: PathBuf,
    /// Root native 3D layer ID. Supports solid, masked and opaque-textured geometry.
    #[arg(long)]
    layer: String,
    /// Integer scene frame. Outer 2D effects, transforms and temporal blur are not applied.
    #[arg(long)]
    frame: u64,
    /// New 16-bit grayscale+alpha PNG or floating-point OpenEXR (.png or .exr).
    #[arg(long)]
    output: PathBuf,
    /// Add a UINT object.ID plane and authored ID table to OpenEXR output.
    #[arg(long)]
    object_id: bool,
    /// Add camera-space normal.X/Y/Z FLOAT planes to OpenEXR output.
    #[arg(long)]
    view_normal: bool,
    /// Include spatially averaged, linear emission.R/G/B in OpenEXR output.
    #[arg(long)]
    emission: bool,
    /// Add FLOAT motion.X/Y planes with forward pixel displacement to OpenEXR.
    #[arg(long)]
    motion: bool,
    /// Include scene-linear premultiplied beauty.A/B/G/R in OpenEXR.
    #[arg(long)]
    beauty: bool,
    /// Rendering backend for the optional beauty channels. Other AOVs use CPU.
    #[arg(long, value_enum, requires = "beauty")]
    beauty_backend: Option<BackendChoice>,
    /// Add a FLOAT shadow.Catcher matte for this authored 3D receiver to OpenEXR.
    #[arg(long, value_name = "OBJECT")]
    shadow_catcher: Option<String>,
    /// Losslessly compress each OpenEXR scanline with run-length encoding.
    #[arg(long)]
    exr_rle: bool,
}

/// Export a single native viewport as scene-linear premultiplied EXR.
#[derive(clap::Args)]
pub(crate) struct BeautyArgs {
    /// Existing native RVE scene.
    scene: PathBuf,
    /// Root native 3D layer ID.
    #[arg(long)]
    layer: String,
    /// Integer scene frame on the owning composition timeline.
    #[arg(long)]
    frame: u64,
    /// New floating-point OpenEXR output.
    #[arg(long)]
    output: PathBuf,
    /// Rendering backend for the native 3D viewport.
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
    backend: BackendChoice,
    /// Losslessly compress each OpenEXR scanline.
    #[arg(long)]
    exr_rle: bool,
}

pub(crate) fn beauty(args: BeautyArgs) -> Result<Value, Box<dyn Error>> {
    run_mode(
        DepthArgs {
            scene: args.scene,
            layer: args.layer,
            frame: args.frame,
            output: args.output,
            object_id: false,
            view_normal: false,
            emission: false,
            motion: false,
            beauty: true,
            beauty_backend: Some(args.backend),
            shadow_catcher: None,
            exr_rle: args.exr_rle,
        },
        true,
    )
}

impl DepthArgs {
    // Geometry alone suffices when none of the requested channels reads a texture.
    fn needs_texture_samples(&self, bindings: &rve_scene::texture3d::TextureBindings3d) -> bool {
        self.view_normal && !bindings.normal_maps.is_empty()
            || self.emission && !bindings.emissive.is_empty()
    }
}

struct BoundedOutput {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for BoundedOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let required = self
            .bytes
            .len()
            .checked_add(data.len())
            .filter(|n| *n <= self.limit)
            .ok_or_else(|| io::Error::other("depth image exceeds output byte limit"))?;
        if required > self.bytes.capacity() {
            // Limit spare capacity when the encoder submits many small writes.
            let target = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(required)
                .min(self.limit);
            self.bytes
                .try_reserve_exact(target - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Serialize borrowed object names directly into the capped metadata buffer.
struct ObjectTable<'a>(&'a [rve_scene::scene3d::Object3d]);
#[derive(Serialize)]
struct ObjectEntry<'a> {
    id: usize,
    name: &'a str,
}
impl Serialize for ObjectTable<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for (index, object) in self.0.iter().enumerate() {
            seq.serialize_element(&ObjectEntry {
                id: index + 1,
                name: &object.id,
            })?;
        }
        seq.end()
    }
}

pub(crate) fn run(args: DepthArgs) -> Result<Value, Box<dyn Error>> {
    run_mode(args, false)
}

fn run_mode(args: DepthArgs, beauty_only: bool) -> Result<Value, Box<dyn Error>> {
    if !args.beauty && args.beauty_backend.is_some() {
        return Err("--beauty-backend requires --beauty".into());
    }
    let extension = args
        .output
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let exr = extension.eq_ignore_ascii_case("exr");
    if !exr && !extension.eq_ignore_ascii_case("png") {
        return Err("depth output needs a .png or .exr extension".into());
    }
    if args.exr_rle && !exr {
        return Err("--exr-rle requires .exr output".into());
    }
    if (args.object_id
        || args.view_normal
        || args.emission
        || args.motion
        || args.beauty
        || args.shadow_catcher.is_some())
        && !exr
    {
        return Err("additional AOV channels require .exr output".into());
    }
    let project = rve_project::Project::open(&args.scene)?;
    project.check_output(&args.output)?;
    let scene = &project.scene;
    let layer = scene
        .layers
        .iter()
        .find(|layer| layer.id == args.layer)
        .ok_or("root layer not found")?;
    // Linked models carry their own immutable texture namespace and captured bytes.
    let linked = if let Content::Scene3dAsset(model) = &layer.content {
        let provider = project
            .render_inputs
            .model_providers
            .get(&model.asset)
            .ok_or("linked model provider is unavailable")?;
        Some((
            provider.resolve_native(model, scene.fps)?,
            provider.identity(),
        ))
    } else {
        None
    };
    let source = match &layer.content {
        Content::Scene3d { scene } => scene.clone(),
        Content::Scene3dTextured {
            scene: native,
            textures,
        } => {
            // Base-color opacity and data PNG validity are checked by the textured
            // AOV owner when it runs. Other depth exports validate their inputs here.
            if !args.beauty && !args.needs_texture_samples(textures) {
                rve_project::validate_native_texture_inputs(scene, &project.render_inputs)?;
            }
            native.clone()
        }
        Content::Scene3dAsset(_) => linked
            .as_ref()
            .ok_or("linked model provider is unavailable")?
            .0
            .scene
            .clone(),
        _ => return Err("selected root layer is not native 3D".into()),
    };
    // Use the original object table so clipping, masking and invisible poses never change the ID.
    let catcher = if let Some(receiver) = &args.shadow_catcher {
        let index = source
            .objects
            .iter()
            .position(|object| &object.id == receiver)
            .ok_or("shadow catcher object was not found in the selected layer")?;
        Some(std::num::NonZeroU32::try_from(u32::try_from(index)? + 1)?)
    } else {
        None
    };
    let frame = FrameSample::integer(args.frame);
    if !layer.is_active_sample(frame, scene.duration_frames) {
        return Err("layer is inactive at the requested frame".into());
    }
    // Use the same mapped clock as regular native 3D render preparation.
    let local = layer
        .local_sample(frame)
        .ok_or("layer timeline has no local sample")?;
    // Match beauty's validation clock for embedded sources, including stretched mapped stages.
    let native_duration = if matches!(layer.content, Content::Scene3dAsset(_)) {
        scene.duration_frames
    } else {
        layer.content_duration(scene.schema_version, scene.duration_frames)
    };
    let state = sample_scene3d(
        &source,
        local,
        native_duration,
        &SourceLimits3d::default(),
        &args.layer,
    )?;
    // A frame is compared with the next active owner frame after timeline mapping.
    // At the end of a layer, or on a held source sample, forward motion is exactly zero.
    let next_local = if args.motion {
        args.frame
            .checked_add(1)
            .map(FrameSample::integer)
            .and_then(|next| {
                layer
                    .is_active_sample(next, scene.duration_frames)
                    .then(|| layer.local_sample(next))
                    .flatten()
            })
    } else {
        None
    };
    let moving_local = next_local.filter(|&next| next != local);
    let next_state = moving_local
        .map(|next| {
            sample_scene3d(
                &source,
                next,
                native_duration,
                &SourceLimits3d::default(),
                &args.layer,
            )
        })
        .transpose()?;
    let state_bytes = u64::try_from(state.owned_bytes())?
        .checked_add(u64::try_from(
            next_state.as_ref().map_or(0, |next| next.owned_bytes()),
        )?)
        .ok_or("evaluated state byte count overflow")?;
    // Held samples still need an explicitly sized zero plane for the EXR writer.
    let held_motion_bytes = if args.motion && next_state.is_none() {
        u64::from(source.width)
            .checked_mul(u64::from(source.height))
            .and_then(|pixels| pixels.checked_mul(std::mem::size_of::<[f32; 2]>() as u64))
            .ok_or("motion output byte count overflow")?
    } else {
        0
    };
    let budget = PreparationBudget3d {
        remaining_bytes: PREPARED_BYTES
            .checked_sub(state_bytes)
            .ok_or("evaluated state exceeds preparation limit")?,
        ..PreparationBudget3d::default()
    };
    // The encoder reuses a raw row, plus a predictor and packet row only for RLE.
    let exr_channels = || {
        super::depth_exr::channels(super::depth_exr::ChannelSelection {
            normals: args.view_normal,
            object_ids: args.object_id,
            emission: args.emission,
            shadow_catcher: catcher.is_some(),
            motion: args.motion,
            beauty: args.beauty,
            depth: !beauty_only,
        })
    };
    let exr_scratch = if exr {
        let channels = exr_channels().count();
        let row_bytes = u64::from(source.width) * 4 * channels as u64;
        // Every scanline has an eight-byte offset and an eight-byte chunk prefix.
        // Reject a known oversized raw payload before preparing or rasterizing geometry.
        if !args.exr_rle
            && (row_bytes + 16).saturating_mul(u64::from(source.height)) > MAX_OUTPUT_BYTES as u64
        {
            return Err(
                "depth image exceeds output byte limit; try --exr-rle for lossless compression"
                    .into(),
            );
        }
        row_bytes * if args.exr_rle { 3 } else { 1 }
    } else {
        0
    };
    let available = TOTAL_BYTES
        .checked_sub(state_bytes)
        .and_then(|n| n.checked_sub(MAX_OUTPUT_BYTES as u64))
        .and_then(|n| n.checked_sub(exr_scratch))
        .and_then(|n| n.checked_sub(held_motion_bytes))
        // Account for the bounded JSON ID table, metadata and temporary construction.
        .and_then(|n| n.checked_sub(if args.object_id { 256 * 1024 } else { 0 }))
        .ok_or("depth memory budget exhausted")?;
    let normal_inputs = match &layer.content {
        Content::Scene3dTextured { textures, .. } => Some(NormalMapSource3d::Project(textures)),
        Content::Scene3dAsset(_) => linked.as_ref().and_then(|(resolved, namespace)| {
            resolved
                .textures
                .as_ref()
                .map(|textures| NormalMapSource3d::Linked {
                    textures,
                    identity: *namespace,
                })
        }),
        _ => None,
    };
    // Each pass uses a scoped renderer. Dropping its texture cache before the
    // next pass leaves only the returned FLOAT viewport alive for encoding.
    // Avoid probing a graphics device when exporting CPU-only auxiliary planes.
    let beauty_backend = if args.beauty {
        // Both scene-linear EXR entry points require CPU. Preserve explicit requests.
        match args.beauty_backend {
            None | Some(BackendChoice::Auto) => Backend::Cpu,
            Some(selected) => selected.engine()?,
        }
    } else {
        Backend::Cpu
    };
    let (beauty_view, beauty_work, beauty_adapter) = if args.beauty {
        let mut renderer =
            Renderer::new_with_inputs(scene, project.render_inputs.clone(), beauty_backend)?;
        let (viewport, work) = if let Some(texture_source) = normal_inputs {
            renderer.render_textured_native3d_scene_linear(
                scene,
                &state,
                texture_source,
                budget,
                available,
            )?
        } else {
            renderer.render_native3d_scene_linear(&state, budget, available)?
        };
        // Keep the adapter name after this scoped renderer and its resources are dropped.
        let adapter = renderer.gpu_adapter_info().map(str::to_owned);
        (Some(viewport), work, adapter)
    } else {
        (None, 0, None)
    };
    if beauty_only {
        let viewport = beauty_view
            .as_ref()
            .ok_or("missing linear beauty viewport")?;
        let mut output = BoundedOutput {
            bytes: Vec::new(),
            limit: MAX_OUTPUT_BYTES,
        };
        super::depth_exr::write_beauty_exr(
            &mut output,
            viewport.size(),
            viewport.linear_premultiplied(),
            args.exr_rle,
        )?;
        let mut report = json!({
            "output": args.output, "layer": args.layer, "frame": args.frame,
            "fps": scene.fps, "mapped_sample": local.to_string(), "size": viewport.size(),
            "format": "OpenEXR scanline FLOAT",
            "compression": if args.exr_rle { "rle" } else { "none" },
            "channels": exr_channels().map(|(name, _)| name).collect::<Vec<_>>(),
            "beauty_encoding": "linear sRGB/Rec.709 D65 RGB, premultiplied alpha",
            "scope": "native layer viewport before outer 2D transforms, effects, masks and compositing; one scene-time sample",
            "output_bytes": output.bytes.len()
        });
        report["backend"] = json!(match beauty_backend {
            Backend::Cpu => "cpu",
            Backend::Cinema => "cinema",
            Backend::Gpu => "gpu",
        });
        if let Some(adapter) = &beauty_adapter {
            report["gpu_adapter"] = json!(adapter);
        }
        rve_project::atomic_write_new(&args.output, &output.bytes)?;
        return Ok(report);
    }
    // The returned beauty plane coexists with depth, EXR scratch and encoded output.
    let available = available
        .checked_sub(
            beauty_view
                .as_ref()
                .map_or(0, CpuViewport3d::retained_bytes),
        )
        .ok_or("combined beauty and AOV memory budget exhausted")?;
    let budget = PreparationBudget3d {
        remaining_model_work: budget
            .remaining_model_work
            .checked_sub(beauty_work)
            .ok_or("combined beauty and AOV work budget exhausted")?,
        ..budget
    };
    let outputs = rve_render::scene3d::cpu::DepthOutputs3d {
        object_ids: args.object_id,
        view_normals: args.view_normal,
        emission: args.emission,
        shadow_catcher: catcher,
    };
    let depth = if let Some(source) =
        normal_inputs.filter(|source| args.needs_texture_samples(source.bindings()))
    {
        let mut renderer =
            Renderer::new_with_inputs(scene, project.render_inputs.clone(), Backend::Cpu)?;
        if let Some(next) = &next_state {
            renderer.render_textured_native3d_motion(
                scene,
                (&state, next),
                source,
                budget,
                available,
                outputs,
            )?
        } else {
            renderer.render_textured_native3d_outputs(
                scene, &state, source, budget, available, outputs,
            )?
        }
    } else {
        let prepared = PreparedScene3d::prepare(&state, budget)?;
        let available = available
            .checked_sub(prepared.retained_bytes())
            .ok_or("depth memory budget exhausted")?;
        if let Some(next) = &next_state {
            // Both scene preparations share the same memory and model-work limits.
            let stats = prepared.stats();
            let output_work = outputs.resolve_work(stats.native_sample_pixels);
            let motion_budget = PreparationBudget3d {
                remaining_bytes: budget
                    .remaining_bytes
                    .checked_sub(prepared.retained_bytes())
                    .ok_or("motion preparation memory budget exhausted")?
                    .min(available),
                remaining_model_work: budget
                    .remaining_model_work
                    .checked_sub(stats.model_work)
                    .and_then(|work| work.checked_sub(output_work))
                    .and_then(|work| {
                        work.checked_sub(CpuViewport3d::motion_resolve_work(&prepared))
                    })
                    .ok_or("motion preparation work budget exhausted")?,
            };
            let motion = PreparedMotion3d::prepare(&state, next, &prepared, None, motion_budget)?;
            let available = available
                .checked_sub(motion.retained_bytes())
                .ok_or("motion output memory budget exhausted")?;
            CpuViewport3d::render_depth_motion(&prepared, available, outputs, &motion)?
        } else {
            let stats = prepared.stats();
            if stats
                .model_work
                .checked_add(outputs.resolve_work(stats.native_sample_pixels))
                .is_none_or(|work| work > budget.remaining_model_work)
            {
                return Err("combined beauty and AOV work budget exhausted".into());
            }
            CpuViewport3d::render_depth_outputs(&prepared, available, outputs)?
        }
    };
    let covered = depth.coverage().iter().filter(|&&value| value > 0).count();
    let min_depth = depth
        .depth_ndc()
        .iter()
        .zip(depth.coverage())
        .filter_map(|(&d, &c)| (c > 0).then_some(d))
        .reduce(f32::min);
    let max_depth = depth
        .depth_ndc()
        .iter()
        .zip(depth.coverage())
        .filter_map(|(&d, &c)| (c > 0).then_some(d))
        .reduce(f32::max);
    let mut output = BoundedOutput {
        bytes: Vec::new(),
        limit: MAX_OUTPUT_BYTES,
    };
    // Reserve before allocation so held-frame output remains bounded by the same limit.
    let held_motion = if args.motion && next_state.is_none() {
        let len = usize::try_from(u64::from(source.width) * u64::from(source.height))?;
        let mut values = Vec::new();
        values.try_reserve_exact(len)?;
        if u64::try_from(values.capacity())?
            .checked_mul(std::mem::size_of::<[f32; 2]>() as u64)
            .filter(|&bytes| bytes <= held_motion_bytes)
            .is_none()
        {
            return Err("motion output allocation exceeds budget".into());
        }
        values.resize(len, [0.0_f32; 2]);
        Some(values)
    } else {
        None
    };
    let motion = if args.motion {
        Some(
            depth
                .motion()
                .or(held_motion.as_deref())
                .ok_or("missing motion output")?,
        )
    } else {
        None
    };
    if exr {
        let perspective = matches!(
            source.camera.projection,
            rve_scene::scene3d::Projection3d::Perspective { .. }
        );
        // Accounted before rendering; no cloned object IDs or intermediate JSON tree.
        let mut table = BoundedOutput {
            bytes: Vec::new(),
            limit: 65536,
        };
        let metadata = if args.object_id {
            serde_json::to_writer(&mut table, &ObjectTable(&source.objects))?;
            Some((table.bytes.as_slice(), source.objects.len()))
        } else {
            None
        };
        let projection = super::depth_exr::Projection {
            near: source.camera.near,
            far: source.camera.far,
            perspective,
        };
        super::depth_exr::write_combined_exr(
            &mut output,
            &depth,
            projection,
            metadata,
            args.shadow_catcher.as_deref(),
            args.exr_rle,
            super::depth_exr::Extras {
                motion,
                beauty: beauty_view
                    .as_ref()
                    .map(CpuViewport3d::linear_premultiplied),
            },
        )?;
    } else {
        depth.write_png(&mut output)?;
    }
    // Report the sampled camera, including animation, at exactly the layer-local clock used above.
    let camera_pose = state.camera().pose;
    let mut report = json!({
        "output": args.output, "layer": args.layer, "frame": args.frame,
        "fps": scene.fps, "view_distance_unit": "scene_unit",
        "camera_pose": {"translation": camera_pose.translation, "rotation_xyzw": camera_pose.rotation.to_array()},
        "exposure": {"temporal_samples": 1, "shutter_frames": 0},
        "mapped_sample": local.to_string(), "size": depth.size(), "covered_pixels": covered,
        "covered_ndc_min": min_depth, "covered_ndc_max": max_depth,
        "near": source.camera.near, "far": source.camera.far, "projection": source.camera.projection,
        "sample_count": depth.sample_count(), "format": if exr { "OpenEXR scanline float32" } else { "PNG grayscale+alpha 16-bit big-endian" },
        "depth_encoding": "nearest covered NDC depth [0,1]; 0 near, 1 far; dimensionless",
        "alpha_encoding": "fraction of covered spatial samples; zero means uncovered",
        "view_distance": "orthographic: near+d*(far-near); perspective: near*far/(far-d*(far-near)); same units as camera",
        "scope": "layer-local viewport before outer 2D transforms, effects, masks and compositing; single scene-time sample",
        "textured_layer": matches!(layer.content, Content::Scene3dTextured { .. }),
        "output_bytes": output.bytes.len()
    });
    if exr {
        report["compression"] = json!(if args.exr_rle { "rle" } else { "none" });
        report["channels"] = json!(exr_channels().map(|(name, _)| name).collect::<Vec<_>>());
        if args.beauty {
            report["beauty_encoding"] = json!("linear sRGB/Rec.709 D65 RGB, premultiplied alpha");
            report["beauty_backend"] = json!(match beauty_backend {
                Backend::Cpu => "cpu",
                Backend::Cinema => "cinema",
                Backend::Gpu => "gpu",
            });
            if let Some(adapter) = &beauty_adapter {
                report["beauty_gpu_adapter"] = json!(adapter);
            }
        }
        if args.motion {
            report["motion_encoding"] = json!({
                "direction": "current to next active owner frame",
                "units": "layer-local viewport pixels, X right, Y down",
                "sample": "nearest covered spatial sample, later sample wins depth ties",
                "next_mapped_sample": next_local.map(|sample| sample.to_string()),
                "held": next_state.is_none(),
                "background": "zero",
                "nonprojectable": "zero when next homogeneous W is nonpositive",
            });
        }
        if args.emission {
            report["emission_encoding"] = json!(
                "linear emitted RGB from the visible surface, averaged over spatial samples; uncovered samples contribute zero"
            );
        }
        if let Some(receiver) = &args.shadow_catcher {
            report["shadow_catcher"] = json!({
                "object": receiver,
                "encoding": "spatial average of one minus directional shadow visibility on the visible receiver; zero for other objects, background or unshadowed samples"
            });
        }
        if args.view_normal {
            report["normal_encoding"] = json!(
                "unit view-space shading normal of nearest covered sample; zero for background or degenerate normal; backfaces flipped; nearest-depth tie goes to later spatial sample"
            );
        }
        if args.object_id {
            report["format"] = json!(if args.beauty
                || args.emission
                || args.motion
                || catcher.is_some()
            {
                "OpenEXR scanline FLOAT AOV channels with UINT object ID"
            } else if args.view_normal {
                "OpenEXR scanline FLOAT depth, coverage and view normals with UINT object ID"
            } else {
                "OpenEXR scanline FLOAT depth and UINT object ID"
            });
            report["object_id_table"] = serde_json::to_value(ObjectTable(&source.objects))?;
            report["object_id_encoding"] = json!(
                "one-based authored object order; zero uncovered; nearest depth with later-sample tie break"
            );
        }
    } else {
        report["png_bytes"] = json!(output.bytes.len());
    }
    // Publish only after the output payload and its matching metadata are both ready.
    rve_project::atomic_write_new(&args.output, &output.bytes)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn beauty_backend_selection_is_scoped_to_requested_beauty() {
        #[derive(Parser)]
        struct DepthCommand {
            #[command(flatten)]
            args: DepthArgs,
        }

        // An explicit backend has no effect without beauty, so reject it at parsing.
        let common = [
            "depth",
            "scene.json",
            "--layer",
            "model",
            "--frame",
            "0",
            "--output",
            "out.exr",
        ];
        assert!(
            DepthCommand::try_parse_from(common.iter().copied().chain(["--beauty-backend", "gpu"]))
                .is_err()
        );
        let parsed = DepthCommand::try_parse_from(common.iter().copied().chain([
            "--beauty",
            "--beauty-backend",
            "gpu",
        ]))
        .unwrap();
        assert!(matches!(
            parsed.args.beauty_backend,
            Some(BackendChoice::Gpu)
        ));
        assert!(
            DepthCommand::try_parse_from(common)
                .unwrap()
                .args
                .beauty_backend
                .is_none()
        );
    }

    #[test]
    fn borrowed_object_table_serialization_respects_cap() {
        let scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../../examples/native3d-orbit/scene.json"
        ))
        .unwrap();
        let Content::Scene3d { scene } = &scene.layers[0].content else {
            panic!("native 3D fixture");
        };
        let mut output = BoundedOutput {
            bytes: Vec::new(),
            limit: 1,
        };
        assert!(serde_json::to_writer(&mut output, &ObjectTable(&scene.objects)).is_err());
        assert!(output.bytes.len() <= output.limit);
    }

    fn scratch() -> (PathBuf, PathBuf) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        loop {
            let temp = root.join(".tmp").join(format!(
                "depth-cli-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&temp) {
                Ok(()) => return (root, temp),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create depth fixture: {error}"),
            }
        }
    }

    #[test]
    fn existing_native_scene_produces_depth_png_and_does_not_clobber() {
        let (root, temp) = scratch();
        let output = temp.join("depth.png");
        let args = || DepthArgs {
            scene: root.join("examples/native3d-orbit/scene.json"),
            layer: "native-geometry".into(),
            frame: 0,
            output: output.clone(),
            object_id: false,
            view_normal: false,
            emission: false,
            motion: false,
            beauty: false,
            beauty_backend: None,
            shadow_catcher: None,
            exr_rle: false,
        };
        let report = run(args()).unwrap();
        assert!(report["covered_pixels"].as_u64().unwrap() > 0);
        assert!(report["covered_ndc_min"].as_f64().unwrap() < 1.0);
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(bytes[24], 16); // grayscale and alpha both use 16-bit samples.
        assert_eq!(bytes[25], 4); // PNG grayscale+alpha color type.
        assert!(run(args()).is_err());
        assert_eq!(bytes, std::fs::read(&output).unwrap());
        let mut inactive = args();
        inactive.frame = u64::MAX;
        inactive.output = temp.join("inactive.png");
        assert!(run(inactive).is_err());
        assert!(!temp.join("inactive.png").exists());
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn opaque_texture_preserves_depth_and_sample_coverage() {
        let (root, temp) = scratch();
        let texture_scene = root.join("examples/native3d-textured/scene.json");
        let mut document: Value =
            serde_json::from_slice(&std::fs::read(&texture_scene).unwrap()).unwrap();
        let content = &mut document["layers"][0]["content"];
        content["type"] = json!("scene3d");
        content.as_object_mut().unwrap().remove("textures");
        document["assets"] = json!([]);
        let solid_scene = temp.join("solid.scene.json");
        std::fs::write(&solid_scene, serde_json::to_vec(&document).unwrap()).unwrap();
        // Both paths must produce identical depth, including partially covered edge pixels.
        for (name, scene, textured) in [
            ("textured", texture_scene, true),
            ("solid", solid_scene, false),
        ] {
            let report = run(DepthArgs {
                scene,
                layer: "textured-panel".into(),
                frame: 0,
                output: temp.join(format!("{name}.png")),
                object_id: false,
                view_normal: false,
                emission: false,
                motion: false,
                beauty: false,
                beauty_backend: None,
                shadow_catcher: None,
                exr_rle: false,
            })
            .unwrap();
            assert_eq!(report["textured_layer"], json!(textured));
            assert!(report["covered_pixels"].as_u64().unwrap() > 0);
        }
        assert_eq!(
            std::fs::read(temp.join("textured.png")).unwrap(),
            std::fs::read(temp.join("solid.png")).unwrap()
        );
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn scene_linear_beauty_is_standalone_or_combined_and_exr_only() {
        let (root, temp) = scratch();
        let source = root.join("examples/native3d-orbit/scene.json");
        let standalone = temp.join("beauty.exr");
        let args = |output| BeautyArgs {
            scene: source.clone(),
            layer: "native-geometry".into(),
            frame: 0,
            output,
            backend: BackendChoice::Cpu,
            exr_rle: true,
        };
        let png = temp.join("beauty.png");
        assert!(beauty(args(png.clone())).is_err());
        assert!(!png.exists());
        let report = beauty(args(standalone.clone())).unwrap();
        assert_eq!(
            report["channels"],
            json!(["beauty.A", "beauty.B", "beauty.G", "beauty.R"])
        );
        assert_eq!(report["compression"], "rle");
        assert_eq!(report["backend"], "cpu");
        let bytes = std::fs::read(&standalone).unwrap();
        assert_eq!(&bytes[..4], &20_000_630_u32.to_le_bytes());
        assert!(beauty(args(standalone.clone())).is_err());
        assert_eq!(bytes, std::fs::read(&standalone).unwrap());

        let combined = run(DepthArgs {
            scene: source,
            layer: "native-geometry".into(),
            frame: 0,
            output: temp.join("combined.exr"),
            object_id: true,
            view_normal: false,
            emission: false,
            motion: false,
            beauty: true,
            beauty_backend: None,
            shadow_catcher: None,
            exr_rle: false,
        })
        .unwrap();
        let channels = combined["channels"].as_array().unwrap();
        assert_eq!(combined["beauty_backend"], "cpu");
        assert!(channels.contains(&json!("beauty.R")));
        assert!(channels.contains(&json!("depth.NDC")));
        assert!(channels.contains(&json!("object.ID")));
        assert!(
            combined["beauty_encoding"]
                .as_str()
                .unwrap()
                .contains("premultiplied")
        );
    }

    #[test]
    fn motion_requires_exr_and_holds_the_last_owner_frame() {
        let (root, temp) = scratch();
        let args = |output, frame| DepthArgs {
            scene: root.join("examples/native3d-orbit/scene.json"),
            layer: "native-geometry".into(),
            frame,
            output,
            object_id: false,
            view_normal: false,
            emission: false,
            motion: true,
            beauty: false,
            beauty_backend: None,
            shadow_catcher: None,
            exr_rle: false,
        };
        let png = temp.join("motion.png");
        assert!(run(args(png.clone(), 0)).is_err());
        assert!(!png.exists());
        let exr = temp.join("last-frame.exr");
        let report = run(args(exr.clone(), 299)).unwrap();
        assert_eq!(report["motion_encoding"]["held"], json!(true));
        assert_eq!(report["motion_encoding"]["next_mapped_sample"], Value::Null);
        assert!(
            report["channels"]
                .as_array()
                .unwrap()
                .contains(&json!("motion.X"))
        );
        assert!(
            report["channels"]
                .as_array()
                .unwrap()
                .contains(&json!("motion.Y"))
        );
        let data = std::fs::read(exr).unwrap();
        assert!(
            data.windows(b"motion.X\0".len())
                .any(|w| w == b"motion.X\0")
        );
        assert!(
            data.windows(b"motion.Y\0".len())
                .any(|w| w == b"motion.Y\0")
        );
        std::fs::remove_dir_all(temp).unwrap();
    }
}
