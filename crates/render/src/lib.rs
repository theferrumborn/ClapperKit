//! CPU reference rendering with explicit linear-light, premultiplied compositing.

mod brush;
mod camera;
#[cfg(test)]
mod camera_tests;
mod clip_frame;
#[cfg(test)]
mod composition_tests;
mod cpu;
mod fx;
mod geometry;
mod glyph_field;
#[cfg(feature = "gpu")]
mod gpu;
#[cfg(all(feature = "gpu", target_os = "macos"))]
pub use gpu::nv12::NativeFrame;
pub use prepared::VideoOutput;
#[cfg(feature = "gpu")]
pub use prepared::Yuv420Ticket;
pub mod graph;
mod inputs;
pub mod kernels;
#[cfg(feature = "gpu")]
pub(crate) mod kernels_gpu;
pub mod lut3d;
#[cfg(feature = "gpu")]
mod native_gpu;
mod paint;
#[cfg(any(feature = "gpu", test))]
mod particle_union;
mod pixel;
#[cfg(test)]
mod pixel_effect_tests;
#[cfg(test)]
mod pixel_tests;
mod prepared;
mod transfer;
pub use transfer::bt709_transfer_table;
mod procedural;
pub mod scene3d;
pub use prepared::{
    BrushPreparationStats, FrameTicket, GlyphFieldPreparationStats, PreparedFrame,
    TextPaintOverrun, TextPaintPreflightError, ValidatedScene, preflight_text_paint,
    preflight_text_paint_for_backend, preflight_text_paint_frames, preflight_text_paint_range,
};
mod canvas_metrics;
mod text_fit;
mod text_layout;
mod text_plan;
mod transition;
mod transition_noise;
pub use text_fit::{TextInkBounds, TextInkFit, TextLayoutBounds, TextLayoutFit};
pub use text_plan::TextStateCache;
pub use transition::{
    TransitionColors, TransitionKind, chromatic_split_reference, cinematic_zoom_reference,
    crossfade_reference, flash_through_white_reference, gravitational_lens_reference,
    light_leak_reference, ridged_burn_reference, ripple_waves_reference, sdf_iris_reference,
    swirl_vortex_reference, whip_pan_reference,
};
#[cfg(test)]
mod audio_driver_tests;
#[cfg(test)]
mod mask_namespace_tests;
#[cfg(test)]
mod native3d_scene_tests;
#[cfg(test)]
mod native_sampling_tests;
#[cfg(test)]
mod procedural_tests;
#[cfg(test)]
mod rig_tests;
#[cfg(test)]
mod sampling_tests;
#[cfg(test)]
mod v2_tests;
mod vector;
pub use vector::{resolve_vector_analysis_path, static_vector_flatten_limits};
mod vector_boil;
#[cfg(test)]
mod vector_boil_tests;
#[cfg(test)]
mod vector_tests;
pub use clip_frame::{
    ClipFrameMemoryBudget, ClipFrameMemoryLease, ClipFrameProvider, ClipFrameSnapshot,
};
pub use inputs::{
    AudioEnvelopeProvider, NativeModelProvider, NativeModelTextures, RendererInputs,
    ResolvedNativeModel, audio_scene_signature,
};

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent};
use rve_scene::{Content, Scene, Transform};
use std::collections::HashMap;
#[cfg(test)]
use std::fs::File;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;
use tiny_skia::PathBuilder;

const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_FONT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CACHED_TEXT_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEXT_BITMAP_BYTES: usize = 16 * 1024 * 1024;
const MAX_TEXT_GLYPHS: usize = 16_384;
const MAX_FONT_SIZE: f64 = 1024.0;
const MAX_RENDER_PIXELS: usize = 33_554_432;

pub(crate) fn layer_wants_hdr_3d(layer: &rve_scene::Layer, mask: bool) -> bool {
    !mask
        && layer.effects.iter().any(|effect| {
            matches!(
                effect,
                rve_scene::Effect::Kernel { kernel, .. } if kernel == "agx-tonemap-v1"
            )
        })
}

/// True when an effect at `effect_index` feeds into a downstream `agx-tonemap-v1` kernel on the
/// same layer, allowing `Effect::Bloom` to preserve unclamped HDR radiance (`> 1.0`) prior to
/// filmic tone mapping while leaving SDR bloom paths bit-identical.
pub(crate) fn layer_effect_has_downstream_agx(
    layer: &rve_scene::Layer,
    effect_index: usize,
) -> bool {
    layer.effects.get(effect_index + 1..).is_some_and(|rest| {
        rest.iter().any(|effect| {
            matches!(
                effect,
                rve_scene::Effect::Kernel { kernel, .. } if kernel == "agx-tonemap-v1"
            )
        })
    })
}

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("prepared frame does not belong to this scene, input snapshot or renderer")]
    PreparedFrameMismatch,
    #[error(
        "shaped text placement at {path}, sample {sample:?}, is not representable by the rendering backend"
    )]
    TextGeometry {
        path: String,
        sample: rve_scene::FrameSample,
    },
    #[error("trusted kernel failed: {0}")]
    Kernel(String),
    #[error("liquid geometry and placement exceed the shared CPU/GPU floating-point range")]
    LiquidDynamicRange,
    #[error("glyph field geometry and placement exceed the shared CPU/GPU floating-point range")]
    GlyphFieldDynamicRange,
    #[error("vector geometry failed: {0}")]
    Vector(String),
    #[error("procedural animation failed: {0}")]
    Procedural(String),
    #[error("asset import failed: {0}")]
    Asset(String),
    #[error("invalid immutable input snapshot: {0}")]
    InputSnapshot(String),
    #[error("asset/font metadata changed; create a new renderer with a fresh snapshot")]
    SceneInputsChanged,
    #[error("GPU rendering failed: {0}")]
    Gpu(String),
    #[error("GPU backend requires compiling rve-render with its gpu feature")]
    GpuFeatureDisabled,
    #[error("invalid render graph: {0}")]
    Graph(String),
    #[error("invalid two-source transition: {0}")]
    Transition(String),
    #[error("scene validation failed: {0}")]
    Validation(String),
    #[error("frame {frame} is outside duration {duration}")]
    FrameOutside { frame: u64, duration: u64 },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("PNG encoding failed: {0}")]
    Png(#[from] png::EncodingError),
    #[error("unsafe font path: {0}")]
    FontPath(String),
    #[error("font {0} is empty, invalid, or exceeds the font byte budget")]
    InvalidFont(String),
    #[error("font {id} does not contain declared family {family}")]
    FontFamily { id: String, family: String },
    #[error("unknown font ID: {0}")]
    MissingFont(String),
    #[error(
        "missing glyph in layer {layer}, line {line}, UTF-8 bytes {start}..{end}; supply a font covering this script"
    )]
    MissingGlyph {
        layer: String,
        line: usize,
        start: usize,
        end: usize,
    },
    #[error("unsupported glyph raster format or missing glyph raster in layer {0}")]
    UnsupportedGlyph(String),
    #[error("resource limit: {0}")]
    ResourceLimit(&'static str),
    #[error("unsupported scene content: {0}")]
    UnsupportedContent(&'static str),
    #[error("clip frame: {0}")]
    Clip(String),
    #[error("shape, paint or transform is not representable by the selected rendering backend")]
    InvalidGeometry,
    #[error(
        "camera placement at {path}, frame {frame}, is not representable by the rendering backend"
    )]
    CameraGeometry { path: String, frame: u64 },
    #[error(
        "rig placement at {path}, frame {frame}, is not representable by the rendering backend"
    )]
    RigGeometry { path: String, frame: u64 },
    #[error("font definitions changed; create a new renderer for the updated scene")]
    SceneFontsChanged,
    #[error("frame byte length does not match dimensions")]
    InvalidFrame,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha sRGB bytes, in RGBA channel order.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("byte_len", &self.rgba.len())
            .field("blake3", &blake3::hash(&self.rgba).to_hex().as_str())
            .finish()
    }
}

impl Frame {
    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<(), RenderError> {
        self.save_png_mode(path.as_ref(), false)
    }

    /// Publish a PNG only if the destination does not already exist.
    pub fn save_png_new(&self, path: impl AsRef<Path>) -> Result<(), RenderError> {
        self.save_png_mode(path.as_ref(), true)
    }

    fn save_png_mode(&self, path: &Path, new_only: bool) -> Result<(), RenderError> {
        if frame_pixel_count(self.width, self.height)?.checked_mul(4) != Some(self.rgba.len()) {
            return Err(RenderError::InvalidFrame);
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let filename = path.file_name().ok_or(RenderError::InvalidFrame)?;
        static NEXT_OUTPUT: AtomicU64 = AtomicU64::new(0);
        let mut temporary = None;
        for _ in 0..128 {
            let mut name = filename.to_os_string();
            name.push(format!(
                ".rve-{}-{}.tmp",
                std::process::id(),
                NEXT_OUTPUT.fetch_add(1, Ordering::Relaxed)
            ));
            let candidate = parent.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    temporary = Some((candidate, file));
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        let (temporary, mut file) = temporary.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "cannot reserve a unique PNG temporary file",
            )
        })?;
        let result = (|| {
            // PNG stores straight alpha; bypass premultiplied pixmaps to avoid extra quantization.
            {
                let mut writer = BufWriter::new(&mut file);
                let mut encoder = png::Encoder::new(&mut writer, self.width, self.height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
                let mut png = encoder.write_header()?;
                png.write_image_data(&self.rgba)?;
                png.finish()?;
                writer.flush()?;
            }
            file.sync_all()?;
            drop(file);
            if new_only {
                // Atomic exclusive publication also protects files that appear while PNG encoding runs.
                std::fs::hard_link(&temporary, path)?;
                let _ = std::fs::remove_file(&temporary);
            } else {
                // Rename replaces a symlink/hardlink directory entry without truncating its target.
                std::fs::rename(&temporary, path)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
}

#[derive(Clone, PartialEq, Eq)]
struct TextKey {
    scope: [u8; 32],
    text: String,
    family: String,
    size: u64,
    max_width: u64,
    // Canvas layouts never wrap and therefore must not reuse ordinary text shapes.
    single_line: bool,
    // Bidi base direction changes the shape even when the source bytes stay identical.
    direction: Option<rve_scene::CanvasTextDirection>,
    canvas_baseline_metrics: bool,
}

struct GlyphBitmap {
    x: f64,
    y: f64,
    width: u32,
    height: u32,
    // Linear premultiplied pixels keep interpolation correct at transparent glyph edges.
    pixels: Vec<[f32; 4]>,
    #[cfg(feature = "gpu")]
    gpu_image: std::sync::OnceLock<vello::peniko::ImageData>,
}

struct CachedText {
    key: TextKey,
    glyphs: Arc<Vec<GlyphBitmap>>,
    bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Cpu,
    Cinema,
    Gpu,
}

/// Report whether a usable hardware GPU renderer can be initialized on this host.
pub fn gpu_available() -> bool {
    #[cfg(feature = "gpu")]
    {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // Software adapters such as Windows WARP are not hardware acceleration.
        *AVAILABLE.get_or_init(|| gpu::GpuRenderer::open_raster(false).is_ok())
    }
    #[cfg(not(feature = "gpu"))]
    {
        false
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderDiagnostics {
    pub output_frame: u64,
    pub exposure_samples: u64,
    pub completed_root_draws: u64,
    pub gpu_readbacks: u64,
    pub temporal_buffer_bytes: u64,
    pub prepared_metadata_bytes: u64,
    /// Conservative renderer lifetime peak admission, without opaque driver/VRAM allocations.
    pub renderer_peak_admitted_gpu_bytes: u64,
}

impl RenderDiagnostics {
    // Plain counters can be serialized by an application's existing JSON stack.
    pub fn to_counters(self) -> std::collections::BTreeMap<&'static str, u64> {
        [
            ("output_frame", self.output_frame),
            ("exposure_samples", self.exposure_samples),
            ("completed_root_draws", self.completed_root_draws),
            ("gpu_readbacks", self.gpu_readbacks),
            ("temporal_buffer_bytes", self.temporal_buffer_bytes),
            ("prepared_metadata_bytes", self.prepared_metadata_bytes),
            (
                "renderer_peak_admitted_gpu_bytes",
                self.renderer_peak_admitted_gpu_bytes,
            ),
        ]
        .into_iter()
        .collect()
    }
}

/// Identify the compiled native 3D GPU raster path, independently of Cargo feature unification.
/// This describes the build configuration and does not imply a scene contains native 3D.
pub const fn native_3d_gpu_raster_mode() -> Option<&'static str> {
    if cfg!(feature = "gpu") {
        // Canonical coverage uses the existing on-device software-binary64 implementation.
        Some(if cfg!(feature = "gpu-canonical-bands") {
            "canonical-binary64-bands-v1"
        } else if cfg!(feature = "gpu-canonical-raster") {
            "canonical-binary64-v1"
        } else {
            "hardware-triangles-v1"
        })
    } else {
        None
    }
}

/// Whether unknown downstream dependencies prevent cross-process cache reuse.
pub fn renderer_fingerprint_is_process_scoped() -> bool {
    env!("RVE_RENDER_DEPENDENCY_SCOPE") == "process"
}

/// Conservative cache identity for the compiled renderer sources and resolved dependency versions.
pub fn renderer_fingerprint() -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(env!("CARGO_PKG_VERSION").as_bytes());
    // Compiled filter modes cannot share cached pixels even when source bytes match.
    hash.update(if cfg!(feature = "experimental-native3d-mip-gpu") {
        b"experimental-native3d-mip-gpu-v1".as_slice()
    } else if cfg!(feature = "experimental-native3d-mip-cpu") {
        b"experimental-native3d-mip-cpu-v1".as_slice()
    } else {
        b"native3d-legacy-texture-v1".as_slice()
    });
    // Different compilation targets and optimizations must not reuse cached pixels.
    hash.update(b"renderer-build-context-v1\0");
    hash.update(env!("RVE_RENDER_BUILD_CONTEXT").as_bytes());
    // Embed source bytes at build time: editing implementation code invalidates old frame caches.
    hash.update(include_bytes!("lib.rs"));
    hash.update(include_bytes!("camera.rs"));
    hash.update(include_bytes!("text_layout.rs"));
    hash.update(include_bytes!("text_plan.rs"));
    hash.update(include_bytes!("graph.rs"));
    hash.update(include_bytes!("inputs.rs"));
    // Kernel programs and shared effect math are part of persistent frame identity.
    hash.update(include_bytes!("kernels.rs"));
    hash.update(include_bytes!("fx.rs"));
    hash.update(include_bytes!("prepared.rs"));
    hash.update(include_bytes!("paint.rs"));
    hash.update(include_bytes!("pixel.rs"));
    hash.update(include_bytes!("brush.rs"));
    hash.update(rve_scene::fingerprint_sources::BRUSH);
    // Native scalar construction and per-sample glyph geometry share persistent cache identity.
    hash.update(include_bytes!("glyph_field.rs"));
    hash.update(include_bytes!("glyph_field/edt.rs"));
    hash.update(rve_scene::fingerprint_sources::GLYPH_FIELD);
    hash.update(rve_core::fingerprint_sources::PALETTE);
    hash.update(rve_scene::fingerprint_sources::PIXEL);
    hash.update(rve_scene::fingerprint_sources::PIXEL_STRICT);
    hash.update(include_bytes!("cpu.rs"));
    hash.update(include_bytes!("geometry.rs"));
    hash.update(include_bytes!("particle_union.rs"));
    hash.update(include_bytes!("procedural.rs"));
    hash.update(include_bytes!("vector.rs"));
    hash.update(include_bytes!("vector_boil.rs"));
    hash.update(rve_core::fingerprint_sources::VECTOR);
    hash.update(rve_graphics::fingerprint_sources::VECTOR);
    hash.update(rve_scene::fingerprint_sources::VECTOR);
    hash.update(rve_scene::fingerprint_sources::GEOMETRY);
    hash.update(rve_graphics::fingerprint_sources::LIB);
    hash.update(rve_graphics::fingerprint_sources::ASSETS);
    hash.update(rve_graphics::fingerprint_sources::PNG_ASSETS);
    hash.update(include_bytes!("../build.rs"));
    hash.update(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/renderer-lock.bin"
    )));
    // CPU native 3D uses half too, so its selected source identity belongs in both builds.
    hash.update(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/renderer-half.bin"
    )));
    if renderer_fingerprint_is_process_scoped() {
        // Without resolved dependencies, exec-started processes must never share disk frames.
        static NONCE: std::sync::OnceLock<(u32, [u8; 32])> = std::sync::OnceLock::new();
        let fresh = || {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).expect("OS randomness required for safe renderer caching");
            bytes
        };
        let (owner, initial) = NONCE.get_or_init(|| (std::process::id(), fresh()));
        // A post-initialization fork inherits the nonce; use a fresh identity on every
        // child call rather than ever accepting an inherited persistent cache entry.
        let nonce = if *owner == std::process::id() {
            *initial
        } else {
            fresh()
        };
        hash.update(b"unattested-dependency-process-scope-v1\0");
        hash.update(&nonce);
    }
    hash.update(rve_core::fingerprint_sources::LIB);
    hash.update(rve_core::fingerprint_sources::AFFINE);
    hash.update(rve_core::fingerprint_sources::FRAME_SAMPLE);
    // Include clip timing before it is consumed by renderer-side sample selection.
    hash.update(rve_core::fingerprint_sources::CLIP_TIMELINE);
    hash.update(rve_scene::fingerprint_sources::LIB);
    hash.update(rve_scene::fingerprint_sources::VALIDATE);
    hash.update(rve_scene::fingerprint_sources::SCHEMA_MIGRATE);
    hash.update(rve_scene::fingerprint_sources::COMPOSITION);
    hash.update(rve_scene::fingerprint_sources::CAMERA);
    hash.update(rve_scene::fingerprint_sources::TEXT);
    hash.update(rve_scene::fingerprint_sources::CANVAS_TEXT);
    hash.update(rve_scene::fingerprint_sources::RIG);
    hash.update(rve_scene::fingerprint_sources::EFFECTS);
    hash.update(rve_scene::fingerprint_sources::LIQUID);
    hash.update(rve_scene::fingerprint_sources::SAMPLE);
    hash.update(rve_scene::fingerprint_sources::TEMPORAL);
    hash.update(rve_scene::fingerprint_sources::AUDIO);
    hash.update(rve_scene::fingerprint_sources::PROCEDURAL);
    hash.update(rve_animation::fingerprint_sources::LIB);
    hash.update(rve_animation::fingerprint_sources::TIMELINE);
    hash.update(rve_animation::fingerprint_sources::MOTION_PATH);
    hash.update(rve_animation::fingerprint_sources::PARTICLES);
    // Native geometry, coverage and shading participate in the same persistent frame identity.
    hash.update(include_bytes!("scene3d/mod.rs"));
    hash.update(include_bytes!("scene3d/mesh.rs"));
    hash.update(include_bytes!("scene3d/transform.rs"));
    hash.update(include_bytes!("scene3d/clip.rs"));
    hash.update(include_bytes!("scene3d/raster.rs"));
    hash.update(include_bytes!("scene3d/prepare.rs"));
    hash.update(include_bytes!("scene3d/shading.rs"));
    hash.update(include_bytes!("scene3d/environment.rs"));
    hash.update(include_bytes!("scene3d/environment_probe.rs"));
    hash.update(include_bytes!("scene3d/environment_specular.rs"));
    hash.update(include_bytes!("scene3d/environment_brdf_lut.bin"));
    hash.update(include_bytes!("scene3d/pbr.rs"));
    hash.update(include_bytes!("scene3d/shadow.rs"));
    hash.update(include_bytes!("scene3d/cpu.rs"));
    // Texture decoding and sampling can change pixels without changing geometry.
    hash.update(include_bytes!("scene3d/texture.rs"));
    hash.update(include_bytes!("scene3d/mipmap.rs"));
    hash.update(include_bytes!("scene3d/texture_footprint.rs"));
    hash.update(include_bytes!("scene3d/mip_set.rs"));
    hash.update(include_bytes!("scene3d/prepared_texture.rs"));
    hash.update(rve_scene::fingerprint_sources::SCENE3D);
    hash.update(rve_scene::fingerprint_sources::SCENE3D_EVAL);
    hash.update(rve_scene::fingerprint_sources::SCENE3D_MEMORY);
    hash.update(rve_scene::fingerprint_sources::SKIN3D);
    hash.update(rve_scene::fingerprint_sources::TEXTURE3D);
    hash.update(rve_core::fingerprint_sources::MATH3D);
    // Invalidate prepared output when the native skinning arithmetic changes.
    hash.update(rve_core::fingerprint_sources::SKINNING);
    // Cover renderer configuration, scene parsers and dependency source maps.
    hash.update(b"dependency-source-coverage-v2\0");
    for source in [
        include_bytes!("../Cargo.toml").as_slice(),
        include_bytes!("text_fit.rs").as_slice(),
        rve_scene::fingerprint_sources::AUDIO_DRIVER,
        rve_scene::fingerprint_sources::EXACT_NUMBERS,
        rve_scene::fingerprint_sources::EXACT_SCENE,
        rve_scene::fingerprint_sources::EXACT_TAGS,
        rve_core::fingerprint_sources::MANIFEST,
        rve_core::fingerprint_sources::SOURCE_MAP,
        rve_animation::fingerprint_sources::MANIFEST,
        rve_animation::fingerprint_sources::SOURCE_MAP,
        rve_scene::fingerprint_sources::MANIFEST,
        rve_scene::fingerprint_sources::SOURCE_MAP,
        rve_graphics::fingerprint_sources::MANIFEST,
        rve_graphics::fingerprint_sources::SOURCE_MAP,
    ] {
        // Length framing keeps adjacent inputs unambiguous.
        hash.update(&(source.len() as u64).to_le_bytes());
        hash.update(source);
    }
    #[cfg(feature = "gpu")]
    {
        hash.update(b"gpu-enabled");
        hash.update(include_bytes!("gpu.rs"));
        hash.update(include_bytes!("gpu/readback.rs"));
        hash.update(include_bytes!("gpu/nv12.rs"));
        hash.update(include_bytes!("gpu/nv12.wgsl"));
        hash.update(include_bytes!("gpu/bt709.wgsl"));
        hash.update(include_bytes!("gpu/planar.wgsl"));
        hash.update(include_bytes!("gpu/planar.rs"));
        hash.update(include_bytes!("gpu/parameters.rs"));
        // Scratch reuse and shutter scheduling affect rendered cache identity.
        hash.update(include_bytes!("gpu/text_rows.rs"));
        hash.update(include_bytes!("gpu/held_exposure.rs"));
        hash.update(include_bytes!("gpu/coverage_batch.rs"));
        hash.update(include_bytes!("gpu/backdrop.rs"));
        hash.update(include_bytes!("gpu/damage.rs"));
        hash.update(include_bytes!("gpu/visibility.rs"));
        hash.update(include_bytes!("composite.wgsl"));
        hash.update(include_bytes!("brush.wgsl"));
        hash.update(include_bytes!("glyph_field.wgsl"));
        hash.update(include_bytes!("kernels_gpu.rs"));
        hash.update(include_bytes!("scene3d/gpu.rs"));
        hash.update(include_bytes!("scene3d/gpu.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_pbr.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_ibl.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_alpha.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_resolve.wgsl"));
        // Upload and sampling source changes must invalidate GPU frame caches too.
        hash.update(include_bytes!("scene3d/gpu_texture_resources.rs"));
        hash.update(include_bytes!("scene3d/gpu_mip_upload.rs"));
        hash.update(include_bytes!("scene3d/gpu_texture.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_texture_mip.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_texture_footprint.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_textured_mip.wgsl"));
        hash.update(include_bytes!("scene3d/gpu_footprint_pack.rs"));
        hash.update(include_bytes!("scene3d/gpu_footprint_upload.rs"));
        hash.update(include_bytes!("scene3d/gpu_footprint_gate.rs"));
        hash.update(include_bytes!("scene3d/gpu_filtered_resources.rs"));
        hash.update(include_bytes!("scene3d/gpu_textured.wgsl"));
        // Source bytes alone cannot distinguish two builds of the same source with different features.
        hash.update(if cfg!(feature = "gpu-canonical-raster") {
            b"native3d-canonical-raster-v1".as_slice()
        } else {
            b"native3d-hardware-raster-v1".as_slice()
        });
        #[cfg(feature = "gpu-canonical-raster")]
        {
            hash.update(include_bytes!("scene3d/gpu_binary64.wgsl"));
            hash.update(include_bytes!("scene3d/gpu_canonical.wgsl"));
        }
        #[cfg(feature = "gpu-canonical-bands")]
        {
            // Distinguish band-enabled builds and invalidate cached frames if
            // the interval/packing implementation changes.
            hash.update(b"native3d-canonical-bands-v1");
            hash.update(include_bytes!("scene3d/gpu_bands.rs"));
        }
    }
    hash.finalize().to_hex().to_string()
}

// Length-prefix both components so user IDs containing delimiters cannot alias another instance.
pub fn scoped_layer_key(path: &str, id: &str) -> String {
    format!("{}:{path}{}:{id}", path.len(), id.len())
}

// Layer keys always begin with a decimal length, so this mask namespace is disjoint at every depth.
pub fn scoped_mask_key(layer_key: &str) -> String {
    format!("m{}:{layer_key}", layer_key.len())
}

// Every nested instance spends from these frame-wide geometry budgets, never a fresh child allowance.
#[derive(Clone, Default)]
struct FrameWork {
    text_paint: u64,
    vector_raster: u64,
    particle_boolean: usize,
    particle_prepare: usize,
    particle_visits: usize,
    particle_vertices: usize,
    brush_dabs: usize,
    brush_references: usize,
    brush_controls: usize,
    brush_work: u64,
    glyph_native_samples: u64,
    glyph_pixel_visits: u64,
    glyph_field_work: u64,
    native3d_work: u64,
    visual_filter_work: u64,
    font_scope_bytes: u64,
}

pub struct Renderer {
    last_diagnostics: Option<RenderDiagnostics>,
    preparation_id: u64,
    input_fingerprint: blake3::Hash,
    binding_fingerprint: blake3::Hash,
    backend: Backend,
    #[cfg(feature = "gpu")]
    gpu: Option<gpu::GpuRenderer>,
    fonts: HashMap<String, String>,
    font_signature: Vec<(String, String, String)>,
    asset_signature: Vec<(String, String, rve_scene::AssetKind)>,
    inputs: RendererInputs,
    // At most 32 immutable HDR source IDs with compact world-space coefficients.
    environment_cache: HashMap<String, (blake3::Hash, scene3d::environment::EnvironmentProbe3d)>,
    asset_cache: paint::AssetCache,
    procedural: procedural::ProceduralCache,
    vectors: vector::VectorCache,
    brushes: brush::BrushCache,
    glyph_fields: glyph_field::GlyphFieldCache,
    cpu: Option<cpu::CpuResources>,
    font_system: FontSystem,
    active_font_scope: Vec<String>,
    active_font_scope_digest: [u8; 32],
    root_font_scope: Vec<String>,
    root_font_scope_digest: [u8; 32],
    font_assets: Vec<rve_scene::FontAsset>,
    text_cache: HashMap<String, CachedText>,
    text_layouts: text_plan::TextLayoutCache,
    cached_text_bytes: usize,
    frame_work: FrameWork,
    root_frame: u64,
}

impl Renderer {
    pub fn new(scene: &Scene, project_root: &Path) -> Result<Self, RenderError> {
        Self::new_with_backend(scene, project_root, Backend::Cpu)
    }

    pub fn new_with_backend(
        scene: &Scene,
        project_root: &Path,
        backend: Backend,
    ) -> Result<Self, RenderError> {
        Self::new_with_inputs(scene, RendererInputs::load(scene, project_root)?, backend)
    }

    pub fn new_with_inputs(
        scene: &Scene,
        inputs: RendererInputs,
        backend: Backend,
    ) -> Result<Self, RenderError> {
        Self::new_with_inputs_inner(scene, inputs, backend, false)
    }

    // Text budget preflight does not evaluate audio-driven placement and charges the full viewport.
    fn new_with_inputs_for_text_preflight(
        scene: &Scene,
        inputs: RendererInputs,
    ) -> Result<Self, RenderError> {
        Self::new_with_inputs_inner(scene, inputs, Backend::Cpu, true)
    }

    fn new_with_inputs_inner(
        scene: &Scene,
        inputs: RendererInputs,
        backend: Backend,
        allow_missing_audio: bool,
    ) -> Result<Self, RenderError> {
        #[cfg(not(feature = "gpu"))]
        if backend == Backend::Gpu {
            return Err(RenderError::GpuFeatureDisabled);
        }
        validate(scene)?;
        inputs.validate(scene, &rve_scene::ResourceLimits::default())?;
        if !allow_missing_audio || inputs.audio_envelope.is_some() {
            inputs.validate_audio_envelope(scene)?;
        }
        let active_font_scope = effective_font_scope(scene, None)?;
        // Preserve validation of out-of-scope declarations without reparsing root-scope fonts.
        for font in &scene.fonts {
            if !active_font_scope.contains(&font.id) {
                load_font_system_for_ids(scene, &inputs, [font.id.as_str()])?;
            }
        }
        let active_font_scope_digest = font_scope_digest(scene, &inputs, &active_font_scope)?;
        let (fonts, font_system) =
            load_font_system_for_ids(scene, &inputs, active_font_scope.iter().map(String::as_str))?;
        static NEXT_RENDERER: AtomicU64 = AtomicU64::new(1);
        let preparation_id = NEXT_RENDERER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| RenderError::ResourceLimit("renderer preparation identity"))?;
        let input_fingerprint = inputs.fingerprint();
        let binding_fingerprint = inputs.binding_fingerprint();
        Ok(Self {
            last_diagnostics: None,
            preparation_id,
            input_fingerprint,
            binding_fingerprint,
            backend,
            #[cfg(feature = "gpu")]
            gpu: if backend == Backend::Gpu {
                Some(gpu::GpuRenderer::new()?)
            } else {
                None
            },
            fonts,
            font_signature: font_signature(scene),
            asset_signature: asset_signature(scene),
            inputs,
            environment_cache: HashMap::new(),
            asset_cache: paint::AssetCache::default(),
            procedural: procedural::ProceduralCache::default(),
            vectors: vector::VectorCache::default(),
            brushes: brush::BrushCache::default(),
            glyph_fields: glyph_field::GlyphFieldCache::default(),
            cpu: None,
            font_system,
            root_font_scope: active_font_scope.clone(),
            root_font_scope_digest: active_font_scope_digest,
            font_assets: scene.fonts.clone(),
            active_font_scope,
            active_font_scope_digest,
            text_cache: HashMap::new(),
            text_layouts: text_plan::TextLayoutCache::default(),
            cached_text_bytes: 0,
            frame_work: FrameWork::default(),
            root_frame: 0,
        })
    }

    // Cache metadata is bounded to 32 asset IDs; the large probe allocations grow per entry.
    fn environment_cache_growth(&self, id: Option<&str>) -> usize {
        id.filter(|id| !self.environment_cache.contains_key(*id))
            .map_or(0, |_| {
                scene3d::environment::EnvironmentProbe3d::SHARED_BYTES
                    + if self.environment_cache.is_empty() {
                        16 * 1024
                    } else {
                        0
                    }
            })
    }

    fn prepare_environment_probe(
        &mut self,
        state: &rve_scene::scene3d_eval::EvaluatedSceneState3d<'_>,
        max_bytes: usize,
        max_work: u64,
    ) -> Result<
        Option<(
            scene3d::environment::EnvironmentProbe3d,
            blake3::Hash,
            u64,
            usize,
        )>,
        RenderError,
    > {
        let Some(id) = &state.source().environment_asset else {
            return Ok(None);
        };
        use scene3d::environment::{EnvironmentProbe3d, LinearLatLong, SpecularRadiance3d};
        let work = if self.environment_cache.contains_key(id) {
            128
        } else {
            let bytes = self.inputs.asset_bytes.get(id).ok_or_else(|| {
                RenderError::Validation(format!("missing HDR environment asset {id}"))
            })?;
            LinearLatLong::preparation_work(bytes)
                .map_err(|e| RenderError::Validation(format!("HDR environment: {e:?}")))?
        };
        if work > max_work {
            return Err(RenderError::ResourceLimit(
                "HDR environment preparation work",
            ));
        }
        let (source_hash, world_probe, decode_peak) =
            if let Some((hash, cached)) = self.environment_cache.get(id) {
                (*hash, cached.clone(), 0)
            } else {
                let bytes = self.inputs.asset_bytes.get(id).ok_or_else(|| {
                    RenderError::Validation(format!("missing HDR environment asset {id}"))
                })?;
                let cache_metadata = if self.environment_cache.is_empty() {
                    16 * 1024
                } else {
                    0
                };
                let budget = max_bytes
                    .checked_sub(cache_metadata)
                    .ok_or(RenderError::ResourceLimit("HDR cache reserve"))?;
                let arc_bytes = EnvironmentProbe3d::SHARED_BYTES - SpecularRadiance3d::OWNED_BYTES;
                let minimum = SpecularRadiance3d::BUILD_PEAK_BYTES + arc_bytes;
                if budget < minimum {
                    return Err(RenderError::ResourceLimit("HDR specular preparation"));
                }
                let image = LinearLatLong::from_rgbe(bytes, budget)
                    .map_err(|e| RenderError::Validation(format!("HDR environment: {e:?}")))?;
                // The decoded panorama overlaps the GGX build. The RGBE scanline has been released.
                let live_image = image.owned_bytes() + size_of::<LinearLatLong>();
                let filter_headroom = budget
                    .checked_sub(live_image + arc_bytes)
                    .filter(|n| *n >= SpecularRadiance3d::BUILD_PEAK_BYTES)
                    .ok_or(RenderError::ResourceLimit("HDR specular preparation"))?;
                let specular = image
                    .specular_radiance(filter_headroom)
                    .map_err(|e| RenderError::Validation(format!("HDR specular filter: {e:?}")))?;
                let peak = image
                    .decode_peak_bytes()
                    .max(live_image + arc_bytes + SpecularRadiance3d::BUILD_PEAK_BYTES);
                let decode_peak = cache_metadata + peak;
                let value = (
                    blake3::hash(bytes),
                    EnvironmentProbe3d::world(image.diffuse_probe(), specular),
                );
                drop(image);
                if self.environment_cache.len() >= 32 {
                    self.environment_cache.clear();
                }
                self.environment_cache
                    .try_reserve(1)
                    .map_err(|_| RenderError::ResourceLimit("HDR cache allocation"))?;
                let mut owned_id = String::new();
                owned_id
                    .try_reserve_exact(id.len())
                    .map_err(|_| RenderError::ResourceLimit("HDR cache ID"))?;
                owned_id.push_str(id);
                self.environment_cache.insert(owned_id, value.clone());
                (value.0, value.1, decode_peak)
            };
        let probe = world_probe
            .for_camera(
                state.camera().pose.rotation,
                matches!(
                    state.camera().projection,
                    rve_scene::scene3d::Projection3d::Orthographic { .. }
                ),
            )
            .map_err(|e| RenderError::Validation(format!("HDR camera rotation: {e:?}")))?;
        Ok(Some((probe, source_hash, work, decode_peak)))
    }

    // Both the composition renderer and the FLOAT exporter light geometry with the captured probe.
    fn prepare_solid_native3d(
        &mut self,
        state: &rve_scene::scene3d_eval::EvaluatedSceneState3d<'_>,
        budget: scene3d::prepare::PreparationBudget3d,
    ) -> Result<(scene3d::prepare::PreparedScene3d, u64), RenderError> {
        use scene3d::{
            environment::EnvironmentProbe3d,
            prepare::{PreparationBudget3d, PreparedScene3d},
        };
        let hard = PreparationBudget3d::default();
        let bytes = budget.remaining_bytes.min(hard.remaining_bytes);
        let work = budget.remaining_model_work.min(hard.remaining_model_work);
        let env_id = state.source().environment_asset.as_deref();
        let growth = self.environment_cache_growth(env_id) as u64;
        let shared = env_id.map_or(0, |_| EnvironmentProbe3d::SHARED_BYTES as u64);
        let environment = self.prepare_environment_probe(
            state,
            usize::try_from(bytes)
                .map_err(|_| RenderError::ResourceLimit("HDR preparation bytes"))?,
            work,
        )?;
        let env_work = environment.as_ref().map_or(0, |(_, _, value, _)| *value);
        let mut prepared = PreparedScene3d::prepare(
            state,
            PreparationBudget3d {
                remaining_bytes: bytes
                    .checked_sub(growth)
                    .and_then(|value| value.checked_sub(shared))
                    .ok_or(RenderError::ResourceLimit("HDR cache reserve"))?,
                remaining_model_work: work.checked_sub(env_work).ok_or(
                    RenderError::ResourceLimit("HDR environment preparation work"),
                )?,
            },
        )
        .map_err(|cause| RenderError::Validation(cause.to_string()))?;
        if let Some((probe, source_hash, _, _)) = environment {
            prepared.set_environment(probe, source_hash);
        }
        // Preparation statistics include the scheduled geometry, shading, and resolve work.
        let charged =
            prepared
                .stats()
                .model_work
                .checked_add(env_work)
                .ok_or(RenderError::ResourceLimit(
                    "native 3D exposure work arithmetic",
                ))?;
        Ok((prepared, charged))
    }

    /// Render an embedded untextured 3D layer to associated scene-linear RGBA at one camera time.
    /// The caller owns the evaluated state and captured sources, and may charge the returned work
    /// and retained viewport before scheduling additional outputs for the same frame.
    pub fn render_native3d_scene_linear(
        &mut self,
        state: &rve_scene::scene3d_eval::EvaluatedSceneState3d<'_>,
        budget: scene3d::prepare::PreparationBudget3d,
        total_bytes: u64,
    ) -> Result<(scene3d::cpu::CpuViewport3d, u64), RenderError> {
        if self.backend() != Backend::Cpu {
            return Err(RenderError::Validation(
                "scene-linear layer export requires CPU".into(),
            ));
        }
        let cache_growth =
            self.environment_cache_growth(state.source().environment_asset.as_deref()) as u64;
        let (geometry, work) = self.prepare_solid_native3d(
            state,
            scene3d::prepare::PreparationBudget3d {
                remaining_bytes: budget.remaining_bytes.min(total_bytes),
                ..budget
            },
        )?;
        let viewport_room = total_bytes
            .checked_sub(cache_growth)
            .and_then(|value| value.checked_sub(geometry.retained_bytes()))
            .ok_or(RenderError::ResourceLimit(
                "native scene-linear viewport bytes",
            ))?;
        let viewport = scene3d::cpu::CpuViewport3d::render_scene_linear(&geometry, viewport_room)
            .map_err(|cause| RenderError::Validation(cause.to_string()))?;
        Ok((viewport, work))
    }

    // Cache ceilings are shared across instances; reserve them once beside live target storage.
    fn admit_png_preparation(&mut self, content: &Content) -> Result<(), RenderError> {
        self.admit_png_preparation_with_limit(content, 1024 * 1024 * 1024)
    }

    // Keep native PNG decoding under the same live-target and decoder admission as 2D images.
    // Prepared-scene handle metadata and GPU upload storage remain the caller's responsibility.
    #[allow(dead_code)]
    fn prepare_native_texture(
        &mut self,
        scene: &Scene,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        self.prepare_native_texture_with_limit(scene, id, 1024 * 1024 * 1024)
    }

    fn prepare_native_texture_with_limit(
        &mut self,
        scene: &Scene,
        id: &str,
        limit: usize,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        if let Some(bytes) = self
            .asset_cache
            .native_png_preparation_bytes(id, &self.inputs)
        {
            // Reject invalid bindings before admission can release live render targets.
            self.asset_cache
                .validate_native_png_input(scene, id, &self.inputs)?;
            self.admit_raster_preparation_bytes(bytes, limit)?;
        }
        let image = self.asset_cache.get_png_by_id(scene, id, &self.inputs)?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn prepare_native_texture_scoped(
        &mut self,
        declarations: &[rve_scene::Asset],
        bytes: &std::collections::BTreeMap<String, Arc<[u8]>>,
        namespace: blake3::Hash,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        // Share eviction and peak-memory accounting, but keep GLB-local IDs in their own namespace.
        let source = paint::RasterAssets {
            declarations,
            bytes,
            namespace: Some(namespace),
        };
        if let Some(decoder_bytes) = self.asset_cache.native_png_decode_bytes(
            id,
            source.namespace,
            bytes.get(id).map(Arc::as_ref),
        ) {
            self.asset_cache.validate_native_source(source, id)?;
            self.admit_raster_preparation_bytes(decoder_bytes, 1024 * 1024 * 1024)?;
        }
        let image = self.asset_cache.get_native_png(source, id)?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn prepare_native_data_texture_project(
        &mut self,
        scene: &Scene,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        let bytes = self.asset_cache.native_data_png_decode_bytes(
            id,
            None,
            self.inputs.asset_bytes.get(id).map(Arc::as_ref),
        );
        if let Some(bytes) = bytes {
            self.asset_cache.validate_native_data_source(
                paint::RasterAssets {
                    declarations: &scene.assets,
                    bytes: &self.inputs.asset_bytes,
                    namespace: None,
                },
                id,
            )?;
            self.admit_raster_preparation_bytes(bytes, 1024 * 1024 * 1024)?;
        }
        let image = self.asset_cache.get_native_data_png(
            paint::RasterAssets {
                declarations: &scene.assets,
                bytes: &self.inputs.asset_bytes,
                namespace: None,
            },
            id,
        )?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn prepare_native_data_texture(
        &mut self,
        source: paint::RasterAssets<'_>,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        if let Some(bytes) = self.asset_cache.native_data_png_decode_bytes(
            id,
            source.namespace,
            source.bytes.get(id).map(Arc::as_ref),
        ) {
            self.asset_cache.validate_native_data_source(source, id)?;
            self.admit_raster_preparation_bytes(bytes, 1024 * 1024 * 1024)?;
        }
        let image = self.asset_cache.get_native_data_png(source, id)?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn prepare_native_emissive_texture_project(
        &mut self,
        scene: &Scene,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        let bytes = self.asset_cache.native_emissive_png_decode_bytes(
            id,
            None,
            self.inputs.asset_bytes.get(id).map(Arc::as_ref),
        );
        if let Some(bytes) = bytes {
            self.asset_cache.validate_native_emissive_source(
                paint::RasterAssets {
                    declarations: &scene.assets,
                    bytes: &self.inputs.asset_bytes,
                    namespace: None,
                },
                id,
            )?;
            self.admit_raster_preparation_bytes(bytes, 1024 * 1024 * 1024)?;
        }
        let image = self.asset_cache.get_native_emissive_png(
            paint::RasterAssets {
                declarations: &scene.assets,
                bytes: &self.inputs.asset_bytes,
                namespace: None,
            },
            id,
        )?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn prepare_native_emissive_texture(
        &mut self,
        source: paint::RasterAssets<'_>,
        id: &str,
    ) -> Result<scene3d::texture::CachedOpaqueTexture3d, RenderError> {
        if let Some(bytes) = self.asset_cache.native_emissive_png_decode_bytes(
            id,
            source.namespace,
            source.bytes.get(id).map(Arc::as_ref),
        ) {
            self.asset_cache
                .validate_native_emissive_source(source, id)?;
            self.admit_raster_preparation_bytes(bytes, 1024 * 1024 * 1024)?;
        }
        let image = self.asset_cache.get_native_emissive_png(source, id)?;
        scene3d::texture::CachedOpaqueTexture3d::from_cached(image)
            .map_err(|cause| RenderError::Asset(cause.to_string()))
    }

    fn admit_png_preparation_with_limit(
        &mut self,
        content: &Content,
        limit: usize,
    ) -> Result<(), RenderError> {
        let Some(decoder_bytes) = self
            .asset_cache
            .png_preparation_bytes(content, &self.inputs)
        else {
            return Ok(());
        };
        self.admit_raster_preparation_bytes(decoder_bytes, limit)
    }

    // This admits modeled surfaces, not the independently unbounded parser/driver heap.
    fn admit_raster_preparation_bytes(
        &mut self,
        decoder_bytes: usize,
        limit: usize,
    ) -> Result<(), RenderError> {
        // The caller's raster allowance covers modeled temporary surfaces or PNG decoder work.
        // Asset-pool reservation also covers the linear destination, including externally held images.
        let fixed = self
            .retained_memory_allowance()
            .checked_add(prepared::MAX_PREPARED_BYTES)
            .and_then(|bytes| bytes.checked_add(decoder_bytes))
            .filter(|bytes| *bytes <= limit)
            .ok_or(RenderError::ResourceLimit(
                "raster preparation caches and temporary bytes",
            ))?;
        let live = self.preparation_backend_live_bytes()?;
        if fixed.checked_add(live).is_some_and(|bytes| bytes <= limit) {
            return Ok(());
        }
        // Preparation may replace assets at an unchanged resolution. Release earlier render targets
        // only under actual decode pressure; warm cache hits keep their reusable backend planes.
        if let Some(cpu) = self.cpu.as_mut() {
            cpu.release_preparation_targets();
        }
        #[cfg(feature = "gpu")]
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.release_preparation_targets()?;
        }
        #[cfg(feature = "gpu")]
        if fixed
            .checked_add(self.preparation_backend_live_bytes()?)
            .is_none_or(|bytes| bytes > limit)
            && let Some(gpu) = self.gpu.as_mut()
        {
            // Old upload caches may be larger than the next input; release them before rejecting.
            gpu.release_preparation_uploads()?;
        }
        fixed
            .checked_add(self.preparation_backend_live_bytes()?)
            .filter(|bytes| *bytes <= limit)
            .ok_or(RenderError::ResourceLimit(
                "raster preparation live buffers and temporary bytes",
            ))?;
        Ok(())
    }

    fn preparation_backend_live_bytes(&self) -> Result<usize, RenderError> {
        let bytes = self
            .cpu
            .as_ref()
            .map_or(Ok(0), crate::cpu::CpuResources::preparation_live_bytes)?;
        #[cfg(feature = "gpu")]
        let bytes = bytes
            .checked_add(
                self.gpu
                    .as_ref()
                    .map_or(Ok(0), crate::gpu::GpuRenderer::preparation_live_bytes)?,
            )
            .ok_or(RenderError::ResourceLimit("PNG preparation backend bytes"))?;
        Ok(bytes)
    }

    fn retained_memory_allowance(&self) -> usize {
        // Reserve the two new pools only when admitted layouts can actually retain their resources.
        // Legacy-only renderers retain their previous target headroom.
        let cache_reserve: usize = if self.text_layouts.is_empty() {
            384
        } else {
            448
        } * 1024
            * 1024;
        // Clip snapshots use direct sampling/upload, never the SVG/PNG AssetCache.
        // Immutable asset signatures reject later raster declarations before preparation.
        let can_decode_raster_asset = self.asset_signature.iter().any(|(id, _, kind)| {
            matches!(kind, rve_scene::AssetKind::Png | rve_scene::AssetKind::Svg)
                && self.inputs.asset_bytes.contains_key(id)
        });
        let cache_reserve = if !can_decode_raster_asset && self.asset_cache.is_pristine() {
            cache_reserve - paint::MAX_DECODED_ASSET_BYTES
        } else {
            // The pixel pool does not include keys, Arc headers or spare hash-table buckets.
            cache_reserve + paint::MAX_ASSET_CACHE_METADATA_BYTES
        };
        // The bounded brush source/plan cache is distinct from prepared exposure and upload storage.
        let cache_reserve = cache_reserve.saturating_add(if self.brushes.is_empty() {
            0
        } else {
            32 * 1024 * 1024
        });
        // One bounded native-field pool covers retained scalar grids and construction scratch.
        let cache_reserve = cache_reserve.saturating_add(if self.glyph_fields.is_empty() {
            0
        } else {
            32 * 1024 * 1024
        });
        let cache_reserve = cache_reserve.saturating_add(if self.environment_cache.is_empty() {
            0
        } else {
            16 * 1024
                + self.environment_cache.len()
                    * scene3d::environment::EnvironmentProbe3d::SHARED_BYTES
        });
        self.inputs
            .font_bytes
            .values()
            .chain(self.inputs.asset_bytes.values())
            .fold(cache_reserve, |total, bytes| {
                total.saturating_add(bytes.len())
            })
            .saturating_add(self.inputs.kernels.retained_bytes() as usize)
            // The private envelope payload stays on disk; account for its resident provider state.
            .saturating_add(
                self.inputs
                    .audio_envelope
                    .as_ref()
                    .map_or(0, |provider| provider.resident_bytes() as usize),
            )
            // Charge whole pool ceilings: future conversion and externally held snapshots can grow
            // without changing this renderer's bindings. Decoder heaps remain a separate open bound.
            .saturating_add(self.clip_frame_memory_allowance())
    }

    fn clip_frame_memory_allowance(&self) -> usize {
        let mut bytes = 0_usize;
        for (id, provider) in &self.inputs.clip_providers {
            let pools = [
                provider.frame_memory_budget(),
                provider.decoder_reference_memory_budget(),
            ];
            if pools[0].is_none() {
                // Legacy host reports are conservative inputs, not a preallocation guarantee.
                bytes = bytes.saturating_add(
                    usize::try_from(provider.resident_bytes()).unwrap_or(usize::MAX),
                );
            }
            for (index, budget) in pools
                .iter()
                .enumerate()
                .filter_map(|(index, pool)| pool.as_ref().map(|pool| (index, pool)))
            {
                // Deduplicate across both roles and all aliases without a mutable resident count.
                let already_counted = pools[..index]
                    .iter()
                    .flatten()
                    .any(|other| budget.same_pool(other))
                    || self
                        .inputs
                        .clip_providers
                        .iter()
                        .take_while(|(key, _)| *key != id)
                        .any(|(_, earlier)| {
                            [
                                earlier.frame_memory_budget(),
                                earlier.decoder_reference_memory_budget(),
                            ]
                            .iter()
                            .flatten()
                            .any(|other| budget.same_pool(other))
                        });
                if !already_counted {
                    bytes = bytes.saturating_add(
                        usize::try_from(budget.limit_bytes()).unwrap_or(usize::MAX),
                    );
                }
            }
        }
        bytes
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn last_render_diagnostics(&self) -> Option<RenderDiagnostics> {
        self.last_diagnostics
    }

    /// Lifetime host timings and cache counters. Empty on CPU. Timings overlap and are
    /// deliberately separate from deterministic frame diagnostics and cache identities.
    pub fn gpu_profile_counters(&self) -> std::collections::BTreeMap<&'static str, u64> {
        #[cfg(feature = "gpu")]
        if let Some(gpu) = &self.gpu {
            return gpu.profile_counters();
        }
        std::collections::BTreeMap::new()
    }

    /// Selected adapter for cache identity. Cinema may still run individual views on CPU.
    pub fn gpu_adapter_info(&self) -> Option<&str> {
        #[cfg(feature = "gpu")]
        {
            if self.backend == Backend::Cinema {
                return scene3d::cinema::adapter_info();
            }
            self.gpu.as_ref().map(|gpu| gpu.adapter_info.as_str())
        }
        #[cfg(not(feature = "gpu"))]
        {
            None
        }
    }

    pub fn render(&mut self, scene: &Scene, frame: u64) -> Result<Frame, RenderError> {
        let prepared = self.prepare_frame(scene, frame)?;
        self.render_prepared(scene, &prepared)
    }

    /// Composite two already rendered frames using the selected renderer backend.
    ///
    /// The caller owns scene capture and timeline timing.
    pub fn flash_through_white(
        &mut self,
        from: &Frame,
        to: &Frame,
        progress: f32,
    ) -> Result<Frame, RenderError> {
        self.transition(from, to, progress, TransitionKind::FlashThroughWhite)
    }

    /// Composite captured frames using an explicitly selected native transition.
    pub fn transition(
        &mut self,
        from: &Frame,
        to: &Frame,
        progress: f32,
        kind: TransitionKind,
    ) -> Result<Frame, RenderError> {
        self.transition_with_colors(from, to, progress, kind, TransitionColors::default())
    }

    /// Render a transition with explicit, validated accent colors.
    pub fn transition_with_colors(
        &mut self,
        from: &Frame,
        to: &Frame,
        progress: f32,
        kind: TransitionKind,
        colors: TransitionColors,
    ) -> Result<Frame, RenderError> {
        transition::validate(from, to, progress)?;
        colors.validate()?;
        self.last_diagnostics = None;
        match self.backend {
            Backend::Cpu | Backend::Cinema => match kind {
                TransitionKind::FlashThroughWhite => {
                    flash_through_white_reference(from, to, progress)
                }
                TransitionKind::ChromaticSplit => chromatic_split_reference(from, to, progress),
                TransitionKind::WhipPan => whip_pan_reference(from, to, progress),
                TransitionKind::CinematicZoom => cinematic_zoom_reference(from, to, progress),
                TransitionKind::GravitationalLens => {
                    gravitational_lens_reference(from, to, progress)
                }
                TransitionKind::SdfIris => sdf_iris_reference(from, to, progress, colors),
                TransitionKind::RippleWaves => ripple_waves_reference(from, to, progress, colors),
                TransitionKind::LightLeak => light_leak_reference(from, to, progress, colors),
                TransitionKind::Crossfade => crossfade_reference(from, to, progress),
                TransitionKind::RidgedBurn => ridged_burn_reference(from, to, progress, colors),
                TransitionKind::SwirlVortex => swirl_vortex_reference(from, to, progress),
            },
            Backend::Gpu => {
                #[cfg(feature = "gpu")]
                {
                    self.gpu
                        .as_mut()
                        .ok_or(RenderError::GpuFeatureDisabled)?
                        .transition(from, to, progress, kind, colors)
                }
                #[cfg(not(feature = "gpu"))]
                {
                    Err(RenderError::GpuFeatureDisabled)
                }
            }
        }
    }

    fn admit_text_features(&mut self, scene: &Scene) -> Result<(), RenderError> {
        let (mut native_samples, mut glyph_visits, mut native_work) = (0_u64, 0_u64, 0_u64);
        for (scope, layers) in std::iter::once((None, &scene.layers)).chain(
            scene
                .compositions
                .iter()
                .map(|definition| (Some(definition.id.as_str()), &definition.layers)),
        ) {
            for layer in layers {
                if layer.text_motion.is_none()
                    && layer.karaoke.is_none()
                    && !matches!(layer.content, Content::GlyphField { .. })
                    && !layer
                        .mask
                        .as_ref()
                        .is_some_and(|mask| matches!(mask.content, Content::GlyphField { .. }))
                {
                    continue;
                }
                self.select_font_scope(scene, scope)?;
                if layer.text_motion.is_some() || layer.karaoke.is_some() {
                    let _ = text_plan::prepared_for_renderer(self, scene, layer, &layer.id, 0)?;
                }
                for content in std::iter::once(&layer.content)
                    .chain(layer.mask.iter().map(|mask| &mask.content))
                {
                    if let Content::GlyphField { field } = content {
                        let key = text_plan::glyph_text_key(
                            &field.glyph,
                            &self.fonts,
                            self.active_font_scope_digest,
                        )?;
                        let layout =
                            self.text_layouts
                                .get(&mut self.font_system, &layer.id, &key)?;
                        // Dormant sources still admit their pinned glyphs, crop, padding and native work.
                        let admission = glyph_field::admit_source(field, &layout)?;
                        native_samples = native_samples
                            .checked_add(admission.native_samples as u64)
                            .filter(|total| *total <= 4_194_304)
                            .ok_or(RenderError::ResourceLimit(
                                "declared glyph native samples (4194304)",
                            ))?;
                        glyph_visits = glyph_visits
                            .checked_add(admission.glyph_visits as u64)
                            .filter(|total| *total <= 16_777_216)
                            .ok_or(RenderError::ResourceLimit(
                                "declared native glyph visits (16777216)",
                            ))?;
                        native_work = native_work
                            .checked_add(admission.prepare_work)
                            .filter(|total| *total <= 1_000_000_000)
                            .ok_or(RenderError::ResourceLimit(
                                "declared glyph preparation work (1000000000)",
                            ))?;
                    }
                }
            }
        }
        Ok(())
    }

    // Hold only one font database at a time and invalidate shapes when its ordered faces change.
    fn select_font_scope(&mut self, scene: &Scene, scope: Option<&str>) -> Result<(), RenderError> {
        // Measurements accept a scene, but captured bytes must remain bound to their descriptors.
        if self.font_signature != font_signature(scene) {
            return Err(RenderError::SceneInputsChanged);
        }
        let ids = effective_font_scope(scene, scope)?;
        if ids != self.active_font_scope {
            // Bound repeated database parsing across nested instances and shutter samples.
            let bytes = ids.iter().try_fold(0_u64, |sum, id| {
                let size = self
                    .inputs
                    .font_bytes
                    .get(id)
                    .ok_or_else(|| RenderError::MissingFont(id.clone()))?
                    .len() as u64;
                sum.checked_add(size)
                    .ok_or(RenderError::ResourceLimit("font scope construction work"))
            })?;
            self.frame_work.font_scope_bytes = self
                .frame_work
                .font_scope_bytes
                .checked_add(bytes)
                .filter(|total| *total <= 1_073_741_824)
                .ok_or(RenderError::ResourceLimit(
                    "font scope construction work (1 GiB)",
                ))?;
            let (fonts, system) =
                load_font_system_for_ids(scene, &self.inputs, ids.iter().map(String::as_str))?;
            let digest = font_scope_digest(scene, &self.inputs, &ids)?;
            self.fonts = fonts;
            self.font_system = system;
            self.active_font_scope = ids;
            self.active_font_scope_digest = digest;
        }
        Ok(())
    }

    // Legacy measurement APIs have no scene argument, so restore the captured root database.
    fn select_root_font_scope(&mut self) -> Result<(), RenderError> {
        if self.active_font_scope != self.root_font_scope {
            let (fonts, system) = load_font_system_for_assets(
                &self.font_assets,
                &self.inputs,
                self.root_font_scope.iter().map(String::as_str),
            )?;
            self.fonts = fonts;
            self.font_system = system;
            self.active_font_scope = self.root_font_scope.clone();
            self.active_font_scope_digest = self.root_font_scope_digest;
        }
        Ok(())
    }

    #[cfg(test)]
    fn prepared_text(
        &mut self,
        scene: &Scene,
        layer: &rve_scene::Layer,
        key: &str,
        local_frame: u64,
        width: u32,
        height: u32,
    ) -> Result<text_plan::PreparedText, RenderError> {
        let prepared = text_plan::prepared_for_renderer(self, scene, layer, key, local_frame)?;
        let glyphs = prepared.draws.iter().try_fold(0_u64, |count, draw| {
            let visible = prepared.layout.clusters[draw.cluster]
                .glyph_indices
                .iter()
                .filter(|&&index| prepared.layout.glyphs[index].bitmap.is_some())
                .count() as u64;
            count
                .checked_add(visible)
                .ok_or(RenderError::ResourceLimit("text glyph work"))
        })?;
        // A combining cluster may contain many glyphs: charge each glyph plus coverage clear and paint.
        // Repeated instances share one root-frame allowance, even when immutable layouts are cached.
        let passes = (prepared.draws.len() as u64)
            .checked_mul(2)
            .and_then(|groups| groups.checked_add(glyphs))
            .ok_or(RenderError::ResourceLimit("text cluster paint work"))?;
        let work = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(passes))
            .and_then(|work| work.checked_add(self.frame_work.text_paint))
            .ok_or(RenderError::ResourceLimit("text cluster paint work"))?;
        if work > text_plan::MAX_TEXT_PAINT_WORK {
            return Err(RenderError::ResourceLimit("text cluster paint work"));
        }
        self.frame_work.text_paint = work;
        Ok(prepared)
    }

    fn text_bitmaps(
        &mut self,
        layer: &str,
        key: TextKey,
    ) -> Result<Arc<Vec<GlyphBitmap>>, RenderError> {
        if let Some(cached) = self.text_cache.get(layer).filter(|entry| entry.key == key) {
            return Ok(Arc::clone(&cached.glyphs));
        }
        let size = f64::from_bits(key.size);
        let max_width = f64::from_bits(key.max_width);
        if key.text.chars().count() > MAX_TEXT_GLYPHS {
            return Err(RenderError::ResourceLimit(
                "Unicode scalar count per text layer",
            ));
        }
        if size > MAX_FONT_SIZE || max_width > 1_000_000.0 {
            return Err(RenderError::ResourceLimit("text size or layout width"));
        }
        if size as f32 <= 0.0 || max_width as f32 <= 0.0 {
            return Err(RenderError::InvalidGeometry);
        }
        let mut buffer = Buffer::new(
            &mut self.font_system,
            Metrics::new(size as f32, size as f32 * 1.25),
        );
        buffer.set_size(Some(max_width as f32), None);
        buffer.set_text(
            &key.text,
            &Attrs::new().family(Family::Name(&key.family)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);
        // Swash is temporary: the bounded finished-text cache owns reusable raster pixels.
        let mut swash = SwashCache::new();
        let mut bitmaps = Vec::new();
        let mut bytes = 0_usize;
        let mut glyph_count = 0_usize;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                glyph_count += 1;
                if glyph_count > MAX_TEXT_GLYPHS {
                    return Err(RenderError::ResourceLimit("glyph count per text layer"));
                }
                if glyph.glyph_id == 0 {
                    return Err(RenderError::MissingGlyph {
                        layer: layer.to_owned(),
                        line: run.line_i,
                        start: glyph.start,
                        end: glyph.end,
                    });
                }
                let physical = glyph.physical((0.0, 0.0), 1.0);
                let Some(image) = swash.get_image(&mut self.font_system, physical.cache_key) else {
                    // Whitespace has advance but no raster; visible outlines must not disappear silently.
                    let cluster = key
                        .text
                        .lines()
                        .nth(run.line_i)
                        .and_then(|line| line.get(glyph.start..glyph.end))
                        .unwrap_or("");
                    if (!cluster.is_empty() && cluster.chars().all(char::is_whitespace))
                        || glyph.w == 0.0
                    {
                        continue;
                    }
                    return Err(RenderError::UnsupportedGlyph(layer.to_owned()));
                };
                if image.placement.width > 8190 || image.placement.height > 8190 {
                    return Err(RenderError::ResourceLimit(
                        "glyph raster dimensions exceed bounded atlas support",
                    ));
                }
                let count = (image.placement.width as usize)
                    .checked_mul(image.placement.height as usize)
                    .ok_or(RenderError::ResourceLimit("glyph dimensions"))?;
                bytes = bytes
                    .checked_add(
                        count
                            .checked_mul(16)
                            .ok_or(RenderError::ResourceLimit("glyph byte size"))?,
                    )
                    .ok_or(RenderError::ResourceLimit("text bitmap bytes"))?;
                if bytes > MAX_TEXT_BITMAP_BYTES {
                    return Err(RenderError::ResourceLimit("text bitmap bytes"));
                }
                let mut pixels = Vec::with_capacity(count);
                match image.content {
                    SwashContent::Mask => {
                        for alpha in image.data.iter().take(count) {
                            let a = f32::from(*alpha) / 255.0;
                            pixels.push([a, a, a, a]);
                        }
                    }
                    // Color-outline and bitmap sources have different alpha semantics in Swash;
                    // reject them until source-specific conversion has its own verified fixtures.
                    _ => return Err(RenderError::UnsupportedGlyph(layer.to_owned())),
                }
                if pixels.len() != count {
                    return Err(RenderError::UnsupportedGlyph(layer.to_owned()));
                }
                // Account for any capacity above the requested visible raster length too.
                bytes = bytes
                    .checked_add((pixels.capacity() - count) * 16)
                    .ok_or(RenderError::ResourceLimit("text bitmap capacity"))?;
                if bytes > MAX_TEXT_BITMAP_BYTES {
                    return Err(RenderError::ResourceLimit("text bitmap bytes"));
                }
                bitmaps.push(GlyphBitmap {
                    x: f64::from(physical.x) + f64::from(image.placement.left),
                    y: f64::from(physical.y) + f64::from(run.line_y)
                        - f64::from(image.placement.top),
                    width: image.placement.width,
                    height: image.placement.height,
                    pixels,
                    #[cfg(feature = "gpu")]
                    gpu_image: std::sync::OnceLock::new(),
                });
            }
            // Avoid retaining an unbounded glyph-image cache while shaping large text layers.
            if swash.image_cache.len() > 1024 {
                swash = SwashCache::new();
            }
        }
        // Include retained capacities and Arc/Vec metadata, including whitespace-only entries.
        bytes = bytes
            .checked_add(
                key.text.capacity()
                    + key.family.capacity()
                    + layer.len()
                    + std::mem::size_of::<CachedText>()
                    + std::mem::size_of::<Vec<GlyphBitmap>>()
                    + 2 * std::mem::size_of::<usize>(),
            )
            .and_then(|bytes| {
                bytes.checked_add(bitmaps.capacity() * std::mem::size_of::<GlyphBitmap>())
            })
            .ok_or(RenderError::ResourceLimit("text cache accounting"))?;
        #[cfg(feature = "gpu")]
        for bitmap in &bitmaps {
            if bitmap.width > 0 && bitmap.height > 0 {
                bytes = bytes
                    .checked_add((bitmap.width as usize + 2) * (bitmap.height as usize + 2) * 4)
                    .ok_or(RenderError::ResourceLimit("GPU glyph image accounting"))?;
            }
        }
        self.reserve_text_cache_entry(layer, bytes)?;
        let glyphs = Arc::new(bitmaps);
        self.text_cache.insert(
            layer.to_owned(),
            CachedText {
                key,
                glyphs: Arc::clone(&glyphs),
                bytes,
            },
        );
        self.cached_text_bytes += bytes;
        Ok(glyphs)
    }

    fn text_cache_table_bytes(&self) -> usize {
        // HashMap exposes usable capacity, not raw buckets; reserve a conservative two-slot model.
        self.text_cache
            .capacity()
            .saturating_mul(2 * std::mem::size_of::<(String, CachedText)>())
    }

    fn reserve_text_cache_entry(&mut self, layer: &str, bytes: usize) -> Result<(), RenderError> {
        if bytes > MAX_CACHED_TEXT_BYTES {
            return Err(RenderError::ResourceLimit("single text cache entry"));
        }
        if let Some(previous) = self.text_cache.remove(layer) {
            self.cached_text_bytes = self.cached_text_bytes.saturating_sub(previous.bytes);
        }
        if self
            .cached_text_bytes
            .saturating_add(bytes)
            .saturating_add(self.text_cache_table_bytes())
            > MAX_CACHED_TEXT_BYTES
        {
            // clear() would retain a large old bucket allocation beside the new glyph entry.
            self.text_cache = HashMap::new();
            self.cached_text_bytes = 0;
        }
        self.text_cache
            .try_reserve(1)
            .map_err(|_| RenderError::ResourceLimit("text cache table allocation"))?;
        if self
            .cached_text_bytes
            .saturating_add(bytes)
            .saturating_add(self.text_cache_table_bytes())
            > MAX_CACHED_TEXT_BYTES
        {
            self.text_cache = HashMap::new();
            self.cached_text_bytes = 0;
            self.text_cache
                .try_reserve(1)
                .map_err(|_| RenderError::ResourceLimit("text cache table allocation"))?;
            if bytes.saturating_add(self.text_cache_table_bytes()) > MAX_CACHED_TEXT_BYTES {
                return Err(RenderError::ResourceLimit(
                    "single text cache entry and table",
                ));
            }
        }
        Ok(())
    }
}

fn validate(scene: &Scene) -> Result<(), RenderError> {
    scene.validate().map_err(validation_error)
}

// Composition scopes inherit the root scope, never an enclosing composition's scope.
fn effective_font_scope(
    scene: &Scene,
    composition: Option<&str>,
) -> Result<Vec<String>, RenderError> {
    let root = || {
        scene
            .font_scope
            .clone()
            .unwrap_or_else(|| scene.fonts.iter().map(|font| font.id.clone()).collect())
    };
    match composition {
        None => Ok(root()),
        Some(id) => scene
            .compositions
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.font_scope.clone().unwrap_or_else(root))
            .ok_or_else(|| RenderError::Validation(format!("unknown composition: {id}"))),
    }
}

// Scope identity includes order, descriptors and pinned bytes; names alone do not identify faces.
fn font_scope_digest(
    scene: &Scene,
    inputs: &RendererInputs,
    ids: &[String],
) -> Result<[u8; 32], RenderError> {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-font-scope-v1");
    for id in ids {
        let font = scene
            .fonts
            .iter()
            .find(|font| font.id == *id)
            .ok_or_else(|| RenderError::MissingFont(id.clone()))?;
        let bytes = inputs
            .font_bytes
            .get(id)
            .ok_or_else(|| RenderError::MissingFont(id.clone()))?;
        for field in [&font.id, &font.path, &font.family] {
            hash.update(&(field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        hash.update(blake3::hash(bytes).as_bytes());
    }
    Ok(*hash.finalize().as_bytes())
}

#[cfg(test)]
fn load_font_system(
    scene: &Scene,
    inputs: &RendererInputs,
) -> Result<(HashMap<String, String>, FontSystem), RenderError> {
    // Default callers use the root effective scope, including an explicit empty scope.
    let ids = effective_font_scope(scene, None)?;
    load_font_system_for_ids(scene, inputs, ids.iter().map(String::as_str))
}

fn load_font_system_for_ids<'a>(
    scene: &Scene,
    inputs: &RendererInputs,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<(HashMap<String, String>, FontSystem), RenderError> {
    load_font_system_for_assets(&scene.fonts, inputs, ids)
}

fn load_font_system_for_assets<'a>(
    assets: &[rve_scene::FontAsset],
    inputs: &RendererInputs,
    ids: impl IntoIterator<Item = &'a str>,
) -> Result<(HashMap<String, String>, FontSystem), RenderError> {
    let mut db = cosmic_text::fontdb::Database::new();
    let mut fonts = HashMap::new();
    for id in ids {
        let font = assets
            .iter()
            .find(|font| font.id == id)
            .ok_or_else(|| RenderError::MissingFont(id.to_owned()))?;
        // Duplicate IDs must never cause an ambiguous database with repeated fallback faces.
        if fonts.contains_key(id) {
            return Err(RenderError::Validation(format!(
                "duplicate font scope id: {id}"
            )));
        }
        let bytes = Arc::clone(
            inputs
                .font_bytes
                .get(&font.id)
                .ok_or_else(|| RenderError::MissingFont(font.id.clone()))?,
        );
        let count_before = db.len();
        let existing_faces: std::collections::HashSet<_> = db.faces().map(|face| face.id).collect();
        db.load_font_source(cosmic_text::fontdb::Source::Binary(Arc::new(
            inputs::SharedBytes(bytes),
        )));
        if db.len() > 4096 {
            return Err(RenderError::ResourceLimit("font faces per scope (4096)"));
        }
        if db.len() == count_before {
            return Err(RenderError::InvalidFont(font.id.clone()));
        }
        if !db.faces().any(|face| {
            !existing_faces.contains(&face.id)
                && face
                    .families
                    .iter()
                    .any(|(family, _)| family.eq_ignore_ascii_case(&font.family))
        }) {
            return Err(RenderError::FontFamily {
                id: font.id.clone(),
                family: font.family.clone(),
            });
        }
        fonts.insert(font.id.clone(), font.family.clone());
    }
    // One exact database construction serves legacy rendering, v7 layouts and cache admission.
    Ok((
        fonts,
        FontSystem::new_with_locale_and_db("en-US".to_owned(), db),
    ))
}

fn validation_error(errors: Vec<rve_scene::ValidationError>) -> RenderError {
    RenderError::Validation(
        errors
            .iter()
            .map(|error| format!("{}: {}", error.path, error.message))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn asset_signature(scene: &Scene) -> Vec<(String, String, rve_scene::AssetKind)> {
    scene
        .assets
        .iter()
        .map(|asset| (asset.id.clone(), asset.path.clone(), asset.kind))
        .collect()
}

fn font_signature(scene: &Scene) -> Vec<(String, String, String)> {
    scene
        .fonts
        .iter()
        .map(|font| (font.id.clone(), font.path.clone(), font.family.clone()))
        .collect()
}

fn frame_pixel_count(width: u32, height: u32) -> Result<usize, RenderError> {
    let count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(RenderError::ResourceLimit("pixel count overflow"))?;
    if count == 0 || count > MAX_RENDER_PIXELS {
        return Err(RenderError::ResourceLimit(
            "frame pixels (maximum 33,554,432)",
        ));
    }
    Ok(count)
}

pub fn srgb_to_linear(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn premultiply_srgb(color: [f32; 4]) -> [f32; 4] {
    [
        srgb_to_linear(color[0]) * color[3],
        srgb_to_linear(color[1]) * color[3],
        srgb_to_linear(color[2]) * color[3],
        color[3],
    ]
}

fn quantize(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn over(destination: &mut [f32; 4], source: [f32; 4]) {
    let remaining = 1.0 - source[3];
    for channel in 0..4 {
        destination[channel] = source[channel] + destination[channel] * remaining;
    }
}

#[derive(Clone, Copy)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    x: f64,
    y: f64,
}

impl Affine {
    fn new(transform: &Transform) -> Result<Self, RenderError> {
        let (sin, cos) = transform.rotation_degrees.to_radians().sin_cos();
        let mut affine = Self {
            a: transform.scale_x * cos,
            b: transform.scale_x * sin,
            c: -transform.scale_y * sin,
            d: transform.scale_y * cos,
            x: transform.x,
            y: transform.y,
        };
        affine.apply_anchor(transform.anchor);
        if [
            affine.a,
            affine.b,
            affine.c,
            affine.d,
            affine.x,
            affine.y,
            affine.determinant(),
            transform.opacity,
        ]
        .iter()
        .any(|value| !value.is_finite())
        {
            return Err(RenderError::InvalidGeometry);
        }
        // All content shares the same representable affine domain, including text sampling.
        affine.raster_transform()?;
        Ok(affine)
    }
    fn apply_anchor(&mut self, anchor: Option<[f64; 2]>) {
        if let Some([x, y]) = anchor {
            // The local pivot remains fixed under the layer's rotation and scale.
            self.x += x - self.a * x - self.c * y;
            self.y += y - self.b * x - self.d * y;
        }
    }
    fn determinant(self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    fn point(self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.x,
            self.b * x + self.d * y + self.y,
        )
    }
    fn inverse_point(self, x: f64, y: f64) -> (f64, f64) {
        let determinant = self.determinant();
        let (x, y) = (x - self.x, y - self.y);
        (
            (self.d * x - self.c * y) / determinant,
            (-self.b * x + self.a * y) / determinant,
        )
    }
    fn raster_transform(self) -> Result<tiny_skia::Transform, RenderError> {
        let numbers = [
            self.a as f32,
            self.b as f32,
            self.c as f32,
            self.d as f32,
            self.x as f32,
            self.y as f32,
        ];
        if numbers.iter().any(|number| !number.is_finite()) {
            return Err(RenderError::InvalidGeometry);
        }
        Ok(tiny_skia::Transform::from_row(
            numbers[0], numbers[1], numbers[2], numbers[3], numbers[4], numbers[5],
        ))
    }
}

fn rounded_rectangle(width: f64, height: f64, radius: f64) -> Result<tiny_skia::Path, RenderError> {
    let (w, h, r) = (
        width as f32,
        height as f32,
        radius.min(width * 0.5).min(height * 0.5) as f32,
    );
    if !w.is_finite() || !h.is_finite() || !r.is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    let k = r * 0.552_284_8;
    let mut path = PathBuilder::new();
    path.move_to(r, 0.0);
    path.line_to(w - r, 0.0);
    path.cubic_to(w - r + k, 0.0, w, r - k, w, r);
    path.line_to(w, h - r);
    path.cubic_to(w, h - r + k, w - r + k, h, w - r, h);
    path.line_to(r, h);
    path.cubic_to(r - k, h, 0.0, h - r + k, 0.0, h - r);
    path.line_to(0.0, r);
    path.cubic_to(0.0, r - k, r - k, 0.0, r, 0.0);
    path.close();
    path.finish().ok_or(RenderError::InvalidGeometry)
}

fn composite_glyph_coverage(
    coverage: &mut [f32],
    width: u32,
    height: u32,
    bitmap: &GlyphBitmap,
    affine: Affine,
) {
    if bitmap.width == 0 || bitmap.height == 0 {
        return;
    }
    let (left, top, right, bottom) = glyph_coverage_bounds(bitmap, affine, width, height);
    for y in top..bottom {
        for x in left..right {
            let (local_x, local_y) = affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
            let sample_x = local_x - bitmap.x - 0.5;
            let sample_y = local_y - bitmap.y - 0.5;
            if !sample_x.is_finite()
                || !sample_y.is_finite()
                || sample_x < -1.0
                || sample_y < -1.0
                || sample_x > f64::from(bitmap.width)
                || sample_y > f64::from(bitmap.height)
            {
                continue;
            }
            let x0 = sample_x.floor() as i64;
            let y0 = sample_y.floor() as i64;
            let fx = (sample_x - x0 as f64) as f32;
            let fy = (sample_y - y0 as f64) as f32;
            let mut alpha = 0.0;
            for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
                for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
                    let (px, py) = (x0 + dx, y0 + dy);
                    if px >= 0
                        && py >= 0
                        && px < i64::from(bitmap.width)
                        && py < i64::from(bitmap.height)
                    {
                        let sample =
                            bitmap.pixels[py as usize * bitmap.width as usize + px as usize];
                        alpha += sample[3] * wx * wy;
                    }
                }
            }
            let destination = &mut coverage[y as usize * width as usize + x as usize];
            *destination = alpha + *destination * (1.0 - alpha);
        }
    }
}

// Admission and CPU cluster assembly share one clipped union, as [left, right, top, bottom],
// plus the summed clipped area of the glyph masks sampled into it.
fn cluster_coverage_bounds(
    layout: &text_layout::TextLayoutSnapshot,
    cluster: usize,
    matrix: Affine,
    width: u32,
    height: u32,
) -> ([u32; 4], u64) {
    let mut bounds = [width, 0, height, 0];
    let mut glyph_area = 0_u64;
    for &glyph in &layout.clusters[cluster].glyph_indices {
        if let Some(bitmap) = &layout.glyphs[glyph].bitmap
            && bitmap.width != 0
            && bitmap.height != 0
        {
            let (left, top, right, bottom) = glyph_coverage_bounds(bitmap, matrix, width, height);
            if left < right && top < bottom {
                bounds[0] = bounds[0].min(left);
                bounds[1] = bounds[1].max(right);
                bounds[2] = bounds[2].min(top);
                bounds[3] = bounds[3].max(bottom);
                glyph_area += u64::from(right - left) * u64::from(bottom - top);
            }
        }
    }
    (bounds, glyph_area)
}

// Admission and CPU sampling share the same clipped glyph bounds.
fn glyph_coverage_bounds(
    bitmap: &GlyphBitmap,
    affine: Affine,
    width: u32,
    height: u32,
) -> (u32, u32, u32, u32) {
    // Inverse sampling fills rotations/scales without holes; transparent border supports bilinear edges.
    let corners = [
        affine.point(bitmap.x - 1.0, bitmap.y - 1.0),
        affine.point(bitmap.x + f64::from(bitmap.width) + 1.0, bitmap.y - 1.0),
        affine.point(bitmap.x - 1.0, bitmap.y + f64::from(bitmap.height) + 1.0),
        affine.point(
            bitmap.x + f64::from(bitmap.width) + 1.0,
            bitmap.y + f64::from(bitmap.height) + 1.0,
        ),
    ];
    let left = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .clamp(0.0, f64::from(width)) as u32;
    let right = corners
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .clamp(0.0, f64::from(width)) as u32;
    let top = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .clamp(0.0, f64::from(height)) as u32;
    let bottom = corners
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .clamp(0.0, f64::from(height)) as u32;
    (left, top, right, bottom)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn svg_surface_admission_releases_cold_targets_and_reserves_runtime_eviction() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"SVG admission","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.svg","kind":"svg"},{"id":"b","path":"b.svg","kind":"svg"}],
            "layers":[{"id":"svg","content":{"type":"svg","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        let svg: Arc<[u8]> = Arc::from(&br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><g opacity="0.5"><rect width="16" height="16" fill="red"/></g></svg>"#[..]);
        inputs.asset_bytes.insert("a".into(), Arc::clone(&svg));
        inputs.asset_bytes.insert("b".into(), svg);
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        let original = renderer.render(&scene, 0).unwrap();
        let cold = Content::Svg {
            asset: "b".into(),
            width: 16.0,
            height: 16.0,
        };
        let parsed = renderer
            .asset_cache
            .prepare_svg_for_admission(&scene, &cold, &inputs)
            .unwrap()
            .unwrap();
        let surface = parsed.modeled_surface_bytes();
        assert!(surface > 16 * 16 * 4);
        let fixed = renderer.retained_memory_allowance() + prepared::MAX_PREPARED_BYTES + surface;
        let before = renderer.preparation_backend_live_bytes().unwrap();
        // Reject before discarding old targets when the fixed reservation itself cannot fit.
        assert!(
            renderer
                .admit_raster_preparation_bytes(surface, fixed - 1)
                .is_err()
        );
        assert_eq!(renderer.preparation_backend_live_bytes().unwrap(), before);
        let empty = crate::cpu::CpuResources::default()
            .preparation_live_bytes()
            .unwrap();
        renderer
            .admit_raster_preparation_bytes(surface, fixed + empty)
            .unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().allocated_pixels(), 0);
        drop(parsed);
        let mut next = scene.clone();
        next.layers[0].content = cold;
        assert_eq!(renderer.render(&next, 0).unwrap(), original);
        let prepared = renderer.prepare_frame(&next, 0).unwrap();
        assert_eq!(prepared.runtime_raster_reserve(&renderer.asset_cache), 0);
        // A later real eviction must reserve this SVG's model during render-time re-decode.
        renderer.asset_cache.evict_test_raster("b", 16, 16);
        assert_eq!(
            prepared.runtime_raster_reserve(&renderer.asset_cache),
            surface
        );
        let result = renderer.render_prepared(&next, &prepared).unwrap();
        let mut fresh = Renderer::new_with_inputs(&next, inputs, Backend::Cpu).unwrap();
        assert_eq!(result, fresh.render(&next, 0).unwrap());
    }

    #[test]
    fn runtime_svg_reserves_after_real_multi_asset_cache_eviction() {
        let svg: Arc<[u8]> = Arc::from(&br##"<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024"><rect width="1024" height="1024" fill="#3282dc"/></svg>"##[..]);
        let mut assets = Vec::new();
        let mut layers = Vec::new();
        let mut inputs = RendererInputs::default();
        for i in 0..17 {
            let id = format!("svg{i}");
            assets.push(json!({"id":id,"path":format!("{id}.svg"),"kind":"svg"}));
            // Each native SVG becomes a 16 MiB linear image; 17 exceed the 256 MiB cache.
            layers.push(json!({"id":format!("layer{i}"),"content":{"type":"svg","asset":id,"width":1024,"height":1024},"transform":{"scale_x":0.015625,"scale_y":0.015625},"color":[1,1,1,1]}));
            inputs.asset_bytes.insert(id, Arc::clone(&svg));
        }
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"SVG cache eviction","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"assets":assets,"layers":layers
        }))
        .unwrap();
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        assert_eq!(
            prepared.runtime_raster_reserve(&renderer.asset_cache),
            1024 * 1024 * 4
        );
        let before = renderer.asset_cache.eviction_generation();
        let frame = renderer.render_prepared(&scene, &prepared).unwrap();
        assert!(renderer.asset_cache.eviction_generation() > before);
        let offset = (8 * 32 + 8) * 4;
        assert_eq!(&frame.rgba[offset..offset + 4], &[50, 130, 220, 255]);
    }

    #[test]
    fn runtime_png_reserves_after_eviction_and_guards_future_clock_wrap() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"runtime PNG","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"}],
            "layers":[{"id":"image","content":{"type":"image","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "a".into(),
            Arc::from(&include_bytes!("../../../examples/collage-cutout/assets/cutout-a.png")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let expected = renderer.render(&scene, 0).unwrap();
        // A wrap while preparing a single image still leaves that last image resident.
        renderer.asset_cache.set_test_tick(u64::MAX);
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        assert_eq!(prepared.runtime_raster_reserve(&renderer.asset_cache), 0);
        let baseline = renderer
            .cpu
            .as_ref()
            .unwrap()
            .preflight_prepared(&renderer, &scene, &prepared)
            .unwrap();
        renderer.asset_cache.evict_test_image("a");
        let reserve = prepared.runtime_raster_reserve(&renderer.asset_cache);
        assert!(reserve >= rve_graphics::PngLimits::default().max_decoder_bytes);
        let pressured = renderer
            .cpu
            .as_ref()
            .unwrap()
            .preflight_prepared(&renderer, &scene, &prepared)
            .unwrap();
        assert_eq!(baseline - pressured, reserve as u64);
        assert_eq!(
            renderer.render_prepared(&scene, &prepared).unwrap(),
            expected
        );
        // A wrap now rebases ages without evicting a warm image or needing scratch.
        let warm = renderer.prepare_frame(&scene, 0).unwrap();
        renderer.asset_cache.set_test_tick(u64::MAX);
        assert_eq!(warm.runtime_raster_reserve(&renderer.asset_cache), 0);
        assert_eq!(renderer.render_prepared(&scene, &warm).unwrap(), expected);
        // Cross the boundary after more lookups than any fixed per-layer guess;
        // rebasing retains the source rather than requiring future-access prediction.
        let held = renderer.prepare_frame(&scene, 0).unwrap();
        renderer.asset_cache.set_test_tick(u64::MAX - 20);
        let generation = renderer.asset_cache.eviction_generation();
        for _ in 0..64 {
            drop(
                renderer
                    .asset_cache
                    .get(&scene, &scene.layers[0].content, &renderer.inputs)
                    .unwrap(),
            );
        }
        assert_eq!(renderer.asset_cache.eviction_generation(), generation);
        assert_eq!(held.runtime_raster_reserve(&renderer.asset_cache), 0);
        assert_eq!(renderer.render_prepared(&scene, &held).unwrap(), expected);
    }

    #[test]
    fn runtime_png_and_indexed_lookup_survive_shared_clock_rebase() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":12,"name":"indexed clock wrap","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"},{"id":"index","path":"index.png","kind":"png"}],
            "layers":[
                {"id":"image","content":{"type":"image","asset":"a","width":16,"height":16},"color":[1,1,1,1]},
                {"id":"indexed","content":{"type":"indexed_image","asset":"index","width":16,"height":16},"color":[1,1,1,1]}
            ]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "a".into(),
            Arc::from(&include_bytes!("../../../examples/collage-cutout/assets/cutout-a.png")[..]),
        );
        inputs.asset_bytes.insert(
            "index".into(),
            Arc::from(
                &include_bytes!("../../../examples/pixel-workshop/assets/scene-rover-0-pose-0.png")
                    [..],
            ),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let expected = renderer.render(&scene, 0).unwrap();
        // Initial indexed admission, then normal PNG and indexed preparation, cross the wrap.
        renderer.asset_cache.set_test_tick(u64::MAX - 2);
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        assert!(
            !renderer
                .asset_cache
                .needs_png_decode(&scene.layers[0].content)
        );
        assert_eq!(prepared.runtime_raster_reserve(&renderer.asset_cache), 0);
        assert_eq!(
            renderer.render_prepared(&scene, &prepared).unwrap(),
            expected
        );
    }

    pub(crate) fn runtime_png_eviction_fixture() -> (Scene, RendererInputs) {
        // Seventeen distinct 16 MiB linear images exceed the real 256 MiB cache pool.
        let mut encoded = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut encoded, 1024, 1024);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[50, 130, 220, 255].repeat(1024 * 1024))
                .unwrap();
        }
        let png: Arc<[u8]> = Arc::from(encoded);
        let mut assets = Vec::new();
        let mut layers = Vec::new();
        let mut inputs = RendererInputs::default();
        for i in 0..17 {
            let id = format!("image{i}");
            assets.push(json!({"id":id,"path":format!("{id}.png"),"kind":"png"}));
            layers.push(json!({"id":format!("layer{i}"),"content":{"type":"image","asset":id,"width":16,"height":16},"color":[1,1,1,1]}));
            inputs.asset_bytes.insert(id, Arc::clone(&png));
        }
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"runtime PNG eviction","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"assets":assets,"layers":layers
        }))
        .unwrap();
        (scene, inputs)
    }

    #[test]
    fn runtime_png_reserves_for_actual_multi_image_cache_eviction() {
        let (scene, inputs) = runtime_png_eviction_fixture();
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        let reserve = prepared.runtime_raster_reserve(&renderer.asset_cache);
        assert!(reserve >= rve_graphics::PngLimits::default().max_decoder_bytes);
        let before = renderer.asset_cache.eviction_generation();
        let frame = renderer.render_prepared(&scene, &prepared).unwrap();
        // Painting really re-decodes evicted inputs rather than merely predicting a miss.
        assert!(renderer.asset_cache.eviction_generation() > before);
        let offset = (8 * 32 + 8) * 4;
        assert_eq!(&frame.rgba[offset..offset + 4], &[50, 130, 220, 255]);
    }

    #[test]
    fn png_preparation_joins_old_cpu_targets_and_keeps_warm_cache_planes() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"PNG preparation pressure","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"a","path":"a.png","kind":"png"},{"id":"b","path":"b.png","kind":"png"}],
            "layers":[{"id":"image","content":{"type":"image","asset":"a","width":16,"height":16},"color":[1,1,1,1]}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        let bytes: Arc<[u8]> =
            Arc::from(&include_bytes!("../../../examples/collage-cutout/assets/cutout-a.png")[..]);
        inputs.asset_bytes.insert("a".into(), Arc::clone(&bytes));
        inputs.asset_bytes.insert("b".into(), bytes);
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        let original = renderer.render(&scene, 0).unwrap();
        let warm = &scene.layers[0].content;
        let cold = Content::Image {
            asset: "b".into(),
            width: 16.0,
            height: 16.0,
        };
        let before = renderer.preparation_backend_live_bytes().unwrap();
        assert!(renderer.cpu.as_ref().unwrap().allocated_pixels() > 0);
        // Cache hits allocate no PNG decoder and must retain even an otherwise over-budget target.
        renderer.admit_png_preparation_with_limit(warm, 0).unwrap();
        assert_eq!(renderer.preparation_backend_live_bytes().unwrap(), before);
        let fixed = renderer.retained_memory_allowance()
            + prepared::MAX_PREPARED_BYTES
            + renderer
                .asset_cache
                .png_preparation_bytes(&cold, &renderer.inputs)
                .unwrap();
        assert!(
            renderer
                .admit_png_preparation_with_limit(&cold, fixed - 1)
                .is_err()
        );
        assert_eq!(renderer.preparation_backend_live_bytes().unwrap(), before);
        assert!(renderer.asset_cache.needs_png_decode(&cold));
        // Make the prior root the only obstacle; admission releases it before any cold decode.
        let empty_bytes = crate::cpu::CpuResources::default()
            .preparation_live_bytes()
            .unwrap();
        renderer
            .admit_png_preparation_with_limit(&cold, fixed + empty_bytes)
            .unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().allocated_pixels(), 0);
        assert!(!renderer.asset_cache.needs_png_decode(warm));
        assert!(renderer.asset_cache.needs_png_decode(&cold));
        let mut next = scene.clone();
        next.layers[0].content = cold;
        let output = renderer.render(&next, 0).unwrap();
        let mut fresh = Renderer::new_with_inputs(&next, inputs, Backend::Cpu).unwrap();
        assert_eq!(output, fresh.render(&next, 0).unwrap());
        assert_eq!(output, original);
    }

    #[test]
    fn decoded_asset_reservation_requires_an_empty_snapshot_and_pristine_cache() {
        let empty: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"asset budget","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,0],"fonts":[],"assets":[],"layers":[]
        }))
        .unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&empty, RendererInputs::default(), Backend::Cpu).unwrap();
        let empty_reserve = 128 * 1024 * 1024 + renderer.inputs.kernels.retained_bytes() as usize;
        assert_eq!(renderer.retained_memory_allowance(), empty_reserve);
        // Repeated frames cannot create decoded assets when there are no captured bytes.
        renderer.render(&empty, 0).unwrap();
        renderer.render(&empty, 0).unwrap();
        assert_eq!(renderer.retained_memory_allowance(), empty_reserve);

        let mut wire = serde_json::to_value(&empty).unwrap();
        wire["assets"] = json!([{"id":"art","path":"art.png","kind":"png"}]);
        let dormant: Scene = serde_json::from_value(wire.clone()).unwrap();
        // Declared but missing assets fail admission even when no layer uses them.
        assert!(
            Renderer::new_with_inputs(&dormant, RendererInputs::default(), Backend::Cpu).is_err()
        );
        let mut inputs = RendererInputs::default();
        inputs.asset_bytes.insert(
            "art".into(),
            Arc::from(&include_bytes!("../../../examples/collage-cutout/assets/cutout-a.png")[..]),
        );
        let mut outside = inputs.clone();
        let mut renderer = Renderer::new_with_inputs(&dormant, inputs, Backend::Cpu).unwrap();
        let reserved = renderer.retained_memory_allowance();
        assert!(reserved >= 384 * 1024 * 1024);
        outside.asset_bytes.clear();
        assert_eq!(renderer.retained_memory_allowance(), reserved);
        renderer.render(&dormant, 0).unwrap();
        assert_eq!(renderer.retained_memory_allowance(), reserved);

        wire["layers"] = json!([{"id":"image","content":{"type":"image","asset":"art","width":16,"height":16},"color":[1,1,1,1]}]);
        let active: Scene = serde_json::from_value(wire).unwrap();
        renderer.render(&active, 0).unwrap();
        assert!(!renderer.asset_cache.is_pristine());
        // Even an impossible internal snapshot removal cannot hide an already populated cache.
        renderer.inputs.asset_bytes.clear();
        assert_eq!(
            renderer.retained_memory_allowance(),
            empty_reserve + 256 * 1024 * 1024 + paint::MAX_ASSET_CACHE_METADATA_BYTES
        );
    }

    #[test]
    fn legacy_text_cache_releases_oversized_tables_and_preserves_borrowed_glyphs() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"text bookkeeping","width":64,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],"layers":[]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let key = TextKey {
            scope: renderer.active_font_scope_digest,
            text: "A".into(),
            family: "Noto Sans".into(),
            size: 20_f64.to_bits(),
            max_width: 64_f64.to_bits(),
            single_line: false,
            direction: None,
            canvas_baseline_metrics: false,
        };
        let original = renderer.text_bitmaps("original", key.clone()).unwrap();
        let expected = original[0].pixels.clone();
        // Model a retained large bucket table after a long sequence of small text entries.
        renderer.text_cache.try_reserve(131_072).unwrap();
        assert!(renderer.text_cache_table_bytes() > MAX_CACHED_TEXT_BYTES);
        let next = renderer.text_bitmaps("next", key.clone()).unwrap();
        assert_eq!(next[0].pixels, expected);
        assert_eq!(original[0].pixels, expected);
        assert_eq!(renderer.text_cache.len(), 1);
        assert!(
            renderer.cached_text_bytes + renderer.text_cache_table_bytes() <= MAX_CACHED_TEXT_BYTES
        );
        // Replacing a layer accounts for its current entry exactly once and keeps cache hits stable.
        let before = renderer.cached_text_bytes;
        let again = renderer.text_bitmaps("next", key).unwrap();
        assert!(Arc::ptr_eq(&next, &again));
        assert_eq!(renderer.cached_text_bytes, before);
        // An entry consuming the whole allowance cannot hide its mandatory table allocation.
        assert!(matches!(
            renderer.reserve_text_cache_entry("boundary", MAX_CACHED_TEXT_BYTES),
            Err(RenderError::ResourceLimit(
                "single text cache entry and table"
            ))
        ));
        assert!(renderer.text_cache.is_empty());
        assert_eq!(renderer.cached_text_bytes, 0);
    }

    #[test]
    fn identical_family_names_select_the_scoped_font_bytes() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":19,"name":"same family scopes","width":64,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"},
                     {"id":"alternate","path":"alternate.ttf","family":"Noto Sans"}],
            "font_scope":["body"],"layers":[],
            "compositions":[{"id":"alternate_scope","width":64,"height":32,"duration_frames":1,
                "background":[0,0,0,0],"font_scope":["alternate"],"layers":[]}]
        }))
        .unwrap();
        let original = &include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..];
        let mut altered = original.to_vec();
        // Glyph 36 is A in this pinned fixture; change its advance while retaining its family name.
        let count = u16::from_be_bytes([altered[4], altered[5]]) as usize;
        let table = (0..count)
            .map(|i| 12 + 16 * i)
            .find(|&i| &altered[i..i + 4] == b"hmtx")
            .unwrap();
        let offset =
            u32::from_be_bytes(altered[table + 8..table + 12].try_into().unwrap()) as usize;
        altered[offset + 36 * 4..offset + 36 * 4 + 2].copy_from_slice(&1200_u16.to_be_bytes());
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert("body".into(), Arc::from(original));
        inputs
            .font_bytes
            .insert("alternate".into(), Arc::from(altered));
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let key = |renderer: &Renderer| TextKey {
            scope: renderer.active_font_scope_digest,
            text: "AA".into(),
            family: "Noto Sans".into(),
            size: 20_f64.to_bits(),
            max_width: 64_f64.to_bits(),
            single_line: false,
            direction: None,
            canvas_baseline_metrics: false,
        };
        let root_key = key(&renderer);
        let root = renderer.text_bitmaps("same", root_key).unwrap();
        renderer
            .select_font_scope(&scene, Some("alternate_scope"))
            .unwrap();
        let alternate_key = key(&renderer);
        let alternate = renderer.text_bitmaps("same", alternate_key).unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(alternate.len(), 2);
        assert!(alternate[1].x > root[1].x + 5.0);
        renderer.select_font_scope(&scene, None).unwrap();
        let restored_key = key(&renderer);
        assert_eq!(
            renderer.text_bitmaps("same", restored_key).unwrap()[1].x,
            root[1].x
        );
    }

    #[test]
    fn scope_switches_isolate_fallback_and_cached_bitmaps() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":19,"name":"scope","width":32,"height":32,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"},
                     {"id":"hebrew","path":"hebrew.ttf","family":"Noto Sans Hebrew"}],
            "font_scope":["body"],"layers":[],
            "compositions":[{"id":"wide","width":32,"height":32,"duration_frames":2,
                "background":[0,0,0,0],"font_scope":["body","hebrew"],"layers":[]}]
        }))
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        inputs.font_bytes.insert(
            "hebrew".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSansHebrew-Regular.ttf")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let make_key = |renderer: &Renderer| TextKey {
            scope: renderer.active_font_scope_digest,
            text: "א".into(),
            family: "Noto Sans".into(),
            size: 20_f64.to_bits(),
            max_width: 32_f64.to_bits(),
            single_line: false,
            direction: None,
            canvas_baseline_metrics: false,
        };
        let key = make_key(&renderer);
        assert!(matches!(
            renderer.text_bitmaps("same", key),
            Err(RenderError::MissingGlyph { .. })
        ));
        let mut tree = scene.clone();
        tree.layers = serde_json::from_value(json!([
            {"id":"instance","content":{"type":"composition","composition":"wide"},"color":[1,1,1,1]},
            {"id":"root_text","content":{"type":"text","text":"A","font":"body","size":20,"max_width":32},"color":[1,1,1,1]}
        ])).unwrap();
        tree.compositions[0].layers = serde_json::from_value(json!([
            {"id":"child_text","content":{"type":"text","text":"א","font":"body","size":20,"max_width":32},"color":[1,1,1,1]}
        ])).unwrap();
        // The child can fall back to Hebrew, and the following root text restores root scope.
        let first = renderer.render(&tree, 0).unwrap();
        let second = renderer.render(&tree, 1).unwrap();
        assert_eq!(first.rgba, second.rgba);
        assert!(first.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
        tree.compositions[0].font_scope = Some(vec!["body".into()]);
        assert!(matches!(
            renderer.render(&tree, 0),
            Err(RenderError::MissingGlyph { .. })
        ));
        renderer.select_font_scope(&scene, Some("wide")).unwrap();
        let key = make_key(&renderer);
        assert!(!renderer.text_bitmaps("same", key).unwrap().is_empty());
        // A cache entry from the broader fallback scope must never satisfy the narrower one.
        renderer.select_font_scope(&scene, None).unwrap();
        let key = make_key(&renderer);
        assert!(matches!(
            renderer.text_bitmaps("same", key),
            Err(RenderError::MissingGlyph { .. })
        ));
    }

    fn root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned()
    }

    fn scene(layers: Vec<Value>, background: [f32; 4]) -> Scene {
        serde_json::from_value(json!({
            "schema_version": 1, "name": "render regression", "width": 160, "height": 80,
            "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 20,
            "background": background, "fonts": [], "layers": layers,
        }))
        .unwrap()
    }

    fn rectangle(color: [f32; 4]) -> Value {
        json!({ "id": "rect", "content": {"type":"rect","width":160.0,"height":80.0}, "color": color })
    }

    fn text_scene(text: &str) -> Scene {
        let mut value = serde_json::to_value(scene(vec![], [0.0; 4])).unwrap();
        value["fonts"] =
            json!([{"id":"noto","path":"assets/fonts/NotoSans-Regular.ttf","family":"Noto Sans"}]);
        value["layers"] = json!([{
            "id":"title", "content":{"type":"text","text":text,"font":"noto","size":24.0,"max_width":155.0},
            "color":[1.0,1.0,1.0,1.0], "transform":{"x":2.0,"y":2.0}
        }]);
        serde_json::from_value(value).unwrap()
    }

    fn temp_directory() -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = root().join(".tmp").join(format!(
            "render-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn half_white_over_black_is_linear_light_188() {
        let scene = scene(vec![rectangle([1.0, 1.0, 1.0, 0.5])], [0.0, 0.0, 0.0, 1.0]);
        let frame = Renderer::new(&scene, &root())
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        // Encoded-space blending would yield 128 and fail this color regression.
        assert_eq!(&frame.rgba[4 * 161..4 * 162], &[188, 188, 188, 255]);
    }

    #[test]
    fn transparent_pixels_keep_straight_color_and_source_over_order() {
        let scene = scene(vec![rectangle([1.0, 0.0, 0.0, 0.5])], [0.0; 4]);
        let frame = Renderer::new(&scene, &root())
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        assert_eq!(&frame.rgba[4 * 161..4 * 162], &[255, 0, 0, 128]);
        let mut layer_blue = rectangle([0.0, 0.0, 1.0, 1.0]);
        layer_blue["id"] = json!("blue");
        let scene =
            super::tests::scene(vec![layer_blue, rectangle([1.0, 0.0, 0.0, 0.5])], [0.0; 4]);
        let frame = Renderer::new(&scene, &root())
            .unwrap()
            .render(&scene, 0)
            .unwrap();
        assert_eq!(&frame.rgba[4 * 161..4 * 162], &[188, 0, 188, 255]);
    }

    #[test]
    fn srgb_transfer_round_trips_all_eight_bit_values() {
        for value in 0..=255 {
            assert_eq!(
                quantize(linear_to_srgb(srgb_to_linear(value as f32 / 255.0))),
                value as u8
            );
        }
    }

    #[test]
    fn animated_frames_are_independent_of_request_order() {
        let mut layer = rectangle([0.3, 0.8, 0.2, 1.0]);
        layer["content"]["width"] = json!(40.0);
        layer["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":0.0},{"frame":19,"value":100.0}]}]);
        let scene = scene(vec![layer], [0.0; 4]);
        let mut renderer = Renderer::new(&scene, &root()).unwrap();
        let first = renderer.render(&scene, 7).unwrap();
        let other = renderer.render(&scene, 18).unwrap();
        let repeated = renderer.render(&scene, 7).unwrap();
        assert_eq!(blake3::hash(&first.rgba), blake3::hash(&repeated.rgba));
        assert_ne!(blake3::hash(&first.rgba), blake3::hash(&other.rgba));
        assert!(matches!(
            renderer.render(&scene, 20),
            Err(RenderError::FrameOutside { .. })
        ));
    }

    #[test]
    fn turkish_and_combining_text_render_with_packaged_fonts() {
        let scene = text_scene("İstanbul ığüşöç I\u{307}");
        let mut renderer = Renderer::new(&scene, &root()).unwrap();
        let first = renderer.render(&scene, 0).unwrap();
        assert!(
            first
                .rgba
                .chunks_exact(4)
                .filter(|pixel| pixel[3] != 0)
                .count()
                > 150
        );
        let repeated = renderer.render(&scene, 15).unwrap();
        assert_eq!(first.rgba, repeated.rgba);
    }

    #[test]
    fn missing_script_reports_a_glyph_error() {
        let scene = text_scene("\u{10ffff}");
        let result = Renderer::new(&scene, &root()).unwrap().render(&scene, 0);
        assert!(matches!(result, Err(RenderError::MissingGlyph { .. })));
    }

    #[test]
    fn text_affine_transform_supports_rotation_and_negative_scale() {
        let normal = text_scene("Rust");
        let mut value = serde_json::to_value(&normal).unwrap();
        value["layers"][0]["transform"] =
            json!({"x":110.0,"y":5.0,"rotation_degrees":35.0,"scale_x":-1.2,"scale_y":1.2});
        let rotated: Scene = serde_json::from_value(value).unwrap();
        let a = Renderer::new(&normal, &root())
            .unwrap()
            .render(&normal, 0)
            .unwrap();
        let b = Renderer::new(&rotated, &root())
            .unwrap()
            .render(&rotated, 0)
            .unwrap();
        assert_ne!(a.rgba, b.rgba);
        assert!(b.rgba.chunks_exact(4).filter(|pixel| pixel[3] != 0).count() > 100);
    }

    #[test]
    fn tiny_text_metrics_and_near_singular_transforms_do_not_panic() {
        let mut value = serde_json::to_value(text_scene("Rust")).unwrap();
        value["layers"][0]["content"]["size"] = json!(1e-300);
        let tiny: Scene = serde_json::from_value(value).unwrap();
        assert!(
            Renderer::new(&tiny, &root())
                .and_then(|mut renderer| renderer.render(&tiny, 0))
                .is_err()
        );
        let mut value = serde_json::to_value(text_scene("Rust")).unwrap();
        value["layers"][0]["transform"]["scale_x"] = json!(1e-200);
        let thin: Scene = serde_json::from_value(value).unwrap();
        let _ = Renderer::new(&thin, &root()).and_then(|mut renderer| renderer.render(&thin, 0));
    }

    #[test]
    fn font_family_mismatch_fails_explicitly() {
        let mut scene = text_scene("Rust");
        scene.fonts[0].family = "Font That Does Not Exist".to_owned();
        assert!(matches!(
            Renderer::new(&scene, &root()),
            Err(RenderError::FontFamily { .. })
        ));
    }

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    fn actual_metal_headless_color_readback_and_resource_reuse() {
        let mut scene = scene(vec![rectangle([1.0, 1.0, 1.0, 0.5])], [0.0, 0.0, 0.0, 1.0]);
        scene.width = 161;
        scene.height = 83;
        let mut gpu = Renderer::new_with_backend(&scene, &root(), Backend::Gpu)
            .expect("actual Metal adapter required for this test");
        eprintln!("GPU adapter: {}", gpu.gpu_adapter_info().unwrap());
        let os_version = objc2_foundation::NSProcessInfo::processInfo()
            .operatingSystemVersionString()
            .to_string();
        assert!(gpu.gpu_adapter_info().unwrap().contains(&os_version));
        let frame = gpu.render(&scene, 0).unwrap();
        assert_eq!(frame.rgba.len(), 161 * 83 * 4);
        assert_eq!(&frame.rgba[4 * 162..4 * 163], &[188, 188, 188, 255]);
        let generation = gpu.gpu.as_ref().unwrap().resource_generation();
        assert_eq!(frame.rgba, gpu.render(&scene, 7).unwrap().rgba);
        assert_eq!(generation, gpu.gpu.as_ref().unwrap().resource_generation());
        scene.background = [0.0; 4];
        let transparent = gpu.render(&scene, 1).unwrap();
        assert_eq!(&transparent.rgba[4 * 162..4 * 163], &[255, 255, 255, 128]);
        let mut layer = rectangle([0.3, 0.8, 0.2, 0.6]);
        layer["content"] = json!({"type":"circle","radius":24.0});
        layer["transform"] = json!({"x":50.2,"y":35.4,"scale_x":1.2,"rotation_degrees":25.0});
        layer["animations"] = json!([{"property":"x","keyframes":[{"frame":0,"value":30.0},{"frame":19,"value":110.0}]}]);
        let animated = super::tests::scene(vec![layer], [0.1, 0.2, 0.3, 1.0]);
        let mut cpu = Renderer::new(&animated, &root()).unwrap();
        let reference = cpu.render(&animated, 7).unwrap();
        let first = gpu.render(&animated, 7).unwrap();
        let difference: usize = reference
            .rgba
            .iter()
            .zip(&first.rgba)
            .map(|(a, b)| usize::from(a.abs_diff(*b)))
            .sum();
        let mean = difference as f64 / reference.rgba.len() as f64;
        eprintln!("CPU/Metal circle mean absolute RGBA difference: {mean}");
        assert!(mean < 1.0, "CPU/GPU mean difference {mean}");
        assert_ne!(first.rgba, gpu.render(&animated, 18).unwrap().rgba);
        assert_eq!(first.rgba, gpu.render(&animated, 7).unwrap().rgba);
    }

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    fn actual_metal_uses_shared_project_font_text_layout() {
        let scene = text_scene("İstanbul ığüşöç I\u{307}");
        let mut cpu = Renderer::new(&scene, &root()).unwrap();
        let reference = cpu.render(&scene, 0).unwrap();
        let mut gpu = Renderer::new_with_backend(&scene, &root(), Backend::Gpu).unwrap();
        let actual = gpu.render(&scene, 0).unwrap();
        let visible = actual
            .rgba
            .chunks_exact(4)
            .filter(|pixel| pixel[3] > 0)
            .count();
        assert!(visible > 150);
        let alpha_difference: usize = reference
            .rgba
            .chunks_exact(4)
            .zip(actual.rgba.chunks_exact(4))
            .map(|(a, b)| usize::from(a[3].abs_diff(b[3])))
            .sum();
        let mean = alpha_difference as f64 / (scene.width * scene.height) as f64;
        eprintln!("CPU/Metal Turkish text mean alpha difference: {mean}");
        assert!(mean < 3.0, "text alpha mean difference {mean}");
        assert_eq!(actual.rgba, gpu.render(&scene, 19).unwrap().rgba);
        let mut value = serde_json::to_value(&scene).unwrap();
        value["layers"][0]["transform"] = json!({"x":120.0,"y":3.0,"scale_x":-0.9,"scale_y":1.2,"rotation_degrees":20.0,"opacity":0.5});
        let transformed: Scene = serde_json::from_value(value).unwrap();
        let reference = cpu.render(&transformed, 0).unwrap();
        let actual = gpu.render(&transformed, 0).unwrap();
        let difference: usize = reference
            .rgba
            .chunks_exact(4)
            .zip(actual.rgba.chunks_exact(4))
            .map(|(a, b)| usize::from(a[3].abs_diff(b[3])))
            .sum();
        let mean = difference as f64 / (scene.width * scene.height) as f64;
        eprintln!("CPU/Metal reflected/rotated half-opacity text mean alpha difference: {mean}");
        assert!(mean < 3.0, "transformed text alpha mean difference {mean}");
    }

    #[test]
    fn overlapping_glyph_coverage_receives_layer_opacity_once() {
        let bitmap = GlyphBitmap {
            x: 0.0,
            y: 0.0,
            width: 1,
            height: 1,
            pixels: vec![[1.0; 4]],
            #[cfg(feature = "gpu")]
            gpu_image: std::sync::OnceLock::new(),
        };
        let affine = Affine::new(&Transform::default()).unwrap();
        let mut alpha = [0.0];
        composite_glyph_coverage(&mut alpha, 1, 1, &bitmap, affine);
        composite_glyph_coverage(&mut alpha, 1, 1, &bitmap, affine);
        assert_eq!(alpha, [1.0]);
        let source = premultiply_srgb([1.0, 1.0, 1.0, 0.5]).map(|channel| channel * alpha[0]);
        assert_eq!(quantize(source[3]), 128);
    }

    #[test]
    fn png_round_trip_keeps_straight_alpha_bytes_and_srgb_metadata() {
        let directory = temp_directory();
        let path = directory.join("alpha.png");
        let frame = Frame {
            width: 2,
            height: 1,
            rgba: vec![255, 10, 20, 128, 0, 0, 0, 0],
        };
        frame.save_png(&path).unwrap();
        let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        assert!(reader.info().srgb.is_some());
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        assert_eq!(&bytes[..info.buffer_size()], &frame.rgba);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn atomic_png_replacement_does_not_truncate_hardlinked_input() {
        let directory = temp_directory();
        let input = directory.join("scene.json");
        let output = directory.join("preview.png");
        std::fs::write(&input, b"original scene").unwrap();
        std::fs::hard_link(&input, &output).unwrap();
        Frame {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        }
        .save_png(&output)
        .unwrap();
        assert_eq!(std::fs::read(&input).unwrap(), b"original scene");
        assert!(std::fs::read(&output).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_png_publication_cleans_temporary_file() {
        let directory = temp_directory();
        let output = directory.join("existing-directory");
        std::fs::create_dir(&output).unwrap();
        assert!(
            Frame {
                width: 1,
                height: 1,
                rgba: vec![255; 4]
            }
            .save_png(&output)
            .is_err()
        );
        assert!(output.is_dir());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn atomic_png_replacement_does_not_follow_output_symlink() {
        let directory = temp_directory();
        let input = directory.join("scene.json");
        let output = directory.join("preview.png");
        std::fs::write(&input, b"original scene").unwrap();
        std::os::unix::fs::symlink(&input, &output).unwrap();
        Frame {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        }
        .save_png(&output)
        .unwrap();
        assert_eq!(std::fs::read(&input).unwrap(), b"original scene");
        assert!(
            !std::fs::symlink_metadata(&output)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn font_symlink_cannot_escape_project_root() {
        let directory = temp_directory();
        let mut scene = text_scene("Rust");
        scene.fonts[0].path = "font.ttf".to_owned();
        std::os::unix::fs::symlink(
            root().join("assets/fonts/NotoSans-Regular.ttf"),
            directory.join("font.ttf"),
        )
        .unwrap();
        assert!(matches!(
            Renderer::new(&scene, &directory),
            Err(RenderError::FontPath(_))
        ));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod hdr_environment_cache_tests {
    use super::*;
    use rve_core::FrameSample;
    use rve_scene::{
        Asset, AssetKind, Content, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d,
    };

    // An original 8x4 constant linear RGBE image; changing the exponent changes source bytes.
    fn hdr(exponent: u8) -> Vec<u8> {
        let mut data = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
        for _ in 0..4 {
            data.extend_from_slice(&[2, 2, 0, 8]);
            for value in [128, 128, 128, exponent] {
                data.extend_from_slice(&[136, value]);
            }
        }
        data
    }

    #[test]
    fn world_probe_cache_is_bounded_reused_and_source_sensitive() {
        let mut scene = rve_scene::parse_scene_bytes(include_bytes!(
            "../../../examples/native3d-textured/scene.json"
        ))
        .unwrap();
        scene.schema_version = 35;
        scene.assets.push(Asset {
            id: "hdr".into(),
            path: "env.hdr".into(),
            kind: AssetKind::Hdr,
        });
        {
            let Content::Scene3dTextured { scene: native, .. } = &mut scene.layers[0].content
            else {
                panic!("fixture type")
            };
            std::sync::Arc::make_mut(native).environment_asset = Some("hdr".into());
        }
        let Content::Scene3dTextured { scene: native, .. } = &scene.layers[0].content else {
            panic!("fixture type")
        };
        let state = sample_scene3d(
            native,
            FrameSample::integer(0),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "cache",
        )
        .unwrap();
        let mut inputs = RendererInputs::default();
        inputs
            .asset_bytes
            .insert("hdr".into(), std::sync::Arc::from(hdr(129)));
        inputs.asset_bytes.insert(
            "pattern".into(),
            std::sync::Arc::from(
                include_bytes!("../../../examples/native3d-textured/pattern.png").as_slice(),
            ),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        let required_work =
            scene3d::environment::LinearLatLong::preparation_work(&hdr(129)).unwrap();
        for (bytes, work) in [(1, required_work), (1_000_000, required_work - 1)] {
            assert!(
                renderer
                    .prepare_environment_probe(&state, bytes, work)
                    .is_err()
            );
            assert!(renderer.environment_cache.is_empty());
        }
        let (cold, cold_hash, cold_work, cold_peak) = renderer
            .prepare_environment_probe(&state, 1_000_000, required_work)
            .unwrap()
            .unwrap();
        assert_eq!(cold_work, required_work);
        assert!(cold_peak > 16 * 1024);
        let (warm, warm_hash, warm_work, warm_peak) = renderer
            .prepare_environment_probe(&state, 1, 128)
            .unwrap()
            .unwrap();
        assert_eq!(cold.diffuse, warm.diffuse);
        assert!(std::sync::Arc::ptr_eq(&cold.specular, &warm.specular));
        assert_eq!(cold_hash, warm_hash);
        assert_eq!((warm_work, warm_peak), (128, 0));
        assert!(
            cold.diffuse
                .evaluate([0.0, 0.0, 1.0])
                .iter()
                .all(|v| (*v - 1.0).abs() < 1e-6)
        );
        inputs
            .asset_bytes
            .insert("hdr".into(), std::sync::Arc::from(hdr(130)));
        let mut other = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let (changed, changed_hash, _, _) = other
            .prepare_environment_probe(&state, 1_000_000, required_work)
            .unwrap()
            .unwrap();
        assert_ne!(cold_hash, changed_hash);
        assert_ne!(cold.diffuse, changed.diffuse);
        assert_ne!(cold.specular.texels()[0], changed.specular.texels()[0]);
    }
}
