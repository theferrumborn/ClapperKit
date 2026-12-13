//! Explicit trusted-host kernels with a paired CPU reference and a bounded WGSL ABI.
//!
//! Registering a callback or shader is a host-code capability. Scenes can only select
//! IDs and validated numeric parameters; they cannot add programs or bindings.

use crate::RenderError;
use rve_scene::{Effect, KernelParamSpec, KernelSpec, Scene};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

pub const MAX_TRUSTED_KERNELS: usize = 32;
pub const MAX_KERNEL_WGSL_BYTES: usize = 64 * 1024;
pub const MAX_KERNEL_PARAMETERS: usize = 16;
pub const KERNEL_UNIFORM_BYTES: usize = 96;
const ABI_VERSION: &str = "rve-trusted-kernel-v1";

/// Deterministic row-band CPU parallel executor for heavy multi-tap kernels (`>= 65_536` px).
/// Produces bit-identical output to a serial loop with zero new dependencies.
pub(crate) fn parallel_rows_cpu<F>(width: u32, height: u32, output: &mut [[f32; 4]], row_fn: F)
where
    F: Fn(u32, &mut [[f32; 4]]) + Sync,
{
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return;
    }
    let workers = if w.saturating_mul(h) >= 65_536 && h >= 8 {
        std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1)
    } else {
        1
    };
    if workers <= 1 {
        for (y, row) in output.chunks_mut(w).enumerate() {
            row_fn(y as u32, row);
        }
        return;
    }
    let rows_per_band = h.div_ceil(workers);
    let band_elems = rows_per_band * w;
    std::thread::scope(|scope| {
        for (band_idx, band) in output.chunks_mut(band_elems).enumerate() {
            let y_start = (band_idx * rows_per_band) as u32;
            let row_fn_ref = &row_fn;
            scope.spawn(move || {
                for (dy, row) in band.chunks_mut(w).enumerate() {
                    row_fn_ref(y_start + dy as u32, row);
                }
            });
        }
    });
}

/// Output-space dimensions and the already evaluated owner/layer effect clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelContext {
    pub width: u32,
    pub height: u32,
    pub seed: u64,
    pub tick: u64,
}

/// A trusted callback receives a snapshot and must write every output pixel.
/// It must honor its declared bounded work; registration does not sandbox Rust code.
pub type CpuKernel = fn(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError>;

#[derive(Clone)]
pub struct RegisteredKernel {
    spec: KernelSpec,
    wgsl_body: String,
    cpu: CpuKernel,
    fingerprint: blake3::Hash,
}

impl std::fmt::Debug for RegisteredKernel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Shader source and native addresses are deliberately absent from diagnostics.
        formatter
            .debug_struct("RegisteredKernel")
            .field("spec", &self.spec)
            .field("fingerprint", &self.fingerprint.to_hex().as_str())
            .finish()
    }
}

impl RegisteredKernel {
    pub fn spec(&self) -> &KernelSpec {
        &self.spec
    }

    pub fn fingerprint(&self) -> blake3::Hash {
        self.fingerprint
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn wgsl_source(&self) -> String {
        format!("{WGSL_PRELUDE}\n{}\n{WGSL_ENTRY}", self.wgsl_body)
    }

    pub fn validate_parameters(&self, parameters: &[f32]) -> Result<(), RenderError> {
        if parameters.len() != self.spec.parameters.len() {
            return Err(error(format!(
                "kernel {} needs {} parameters, received {}",
                self.spec.id,
                self.spec.parameters.len(),
                parameters.len()
            )));
        }
        for (parameter, spec) in parameters.iter().zip(&self.spec.parameters) {
            if !parameter.is_finite()
                || !(spec.min..=spec.max).contains(parameter)
                || (spec.integer && parameter.fract() != 0.0)
            {
                return Err(error(format!(
                    "kernel {} parameter {} is outside its declared numeric contract",
                    self.spec.id, spec.name
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn retained_bytes(&self) -> u64 {
        // Count owned string/vector capacities rather than only visible lengths.
        let spec = &self.spec;
        std::mem::size_of::<Self>() as u64
            + self.wgsl_body.capacity() as u64
            + spec.id.capacity() as u64
            + spec.version.capacity() as u64
            + spec.cpu_version.capacity() as u64
            + (spec.parameters.capacity() * std::mem::size_of::<KernelParamSpec>()) as u64
            + spec
                .parameters
                .iter()
                .map(|parameter| parameter.name.capacity() as u64)
                .sum::<u64>()
    }
}

#[derive(Debug)]
pub struct TrustedKernelRegistry {
    kernels: BTreeMap<String, RegisteredKernel>,
    fingerprint: blake3::Hash,
    retained_bytes: u64,
}

#[derive(Default, Debug)]
pub struct KernelRegistryBuilder {
    kernels: BTreeMap<String, RegisteredKernel>,
}

impl KernelRegistryBuilder {
    /// Register trusted Rust and WGSL implementations before freezing the registry.
    /// Hosts must bump `cpu_version` whenever their callback implementation changes.
    /// `wgsl_body` defines `fn kernel_pixel(index:u32,pixel:vec4<f32>)->vec4<f32>`.
    /// Host authors must keep floating arithmetic finite and inside WGSL domains,
    /// and verify their CPU/WGSL pair. WGSL permits indeterminate results for
    /// overflow/NaN arithmetic; sanitization cannot restore IEEE-754 semantics.
    /// Actual nonfinite result bit patterns become zero before SDR clamping.
    /// The body can read `kernel_input` and `kernel_context`; parameter i is
    /// `kernel_context.parameters[i / 4u][i % 4u]` (at most sixteen values).
    pub fn register(
        &mut self,
        spec: KernelSpec,
        wgsl_body: String,
        cpu: CpuKernel,
    ) -> Result<&mut Self, RenderError> {
        validate_spec(&spec)?;
        if wgsl_body.is_empty() || wgsl_body.len() > MAX_KERNEL_WGSL_BYTES {
            return Err(error("kernel WGSL must contain 1..65536 UTF-8 bytes"));
        }
        if self.kernels.contains_key(&spec.id) {
            return Err(error(format!("duplicate trusted kernel ID {}", spec.id)));
        }
        if self.kernels.len() >= MAX_TRUSTED_KERNELS {
            return Err(error("trusted kernel registry exceeds 32 entries"));
        }
        // Host-created Strings and Vecs can have enormous spare capacity even when
        // their lengths pass validation. Retain compact allocations inside the registry.
        let mut spec = spec;
        spec.id = compact_string(spec.id);
        spec.version = compact_string(spec.version);
        spec.cpu_version = compact_string(spec.cpu_version);
        for parameter in &mut spec.parameters {
            parameter.name = compact_string(std::mem::take(&mut parameter.name));
        }
        spec.parameters = spec.parameters.into_boxed_slice().into_vec();
        let wgsl_body = compact_string(wgsl_body);
        let fingerprint = kernel_fingerprint(&spec, &wgsl_body);
        let id = spec.id.clone();
        self.kernels.insert(
            id,
            RegisteredKernel {
                spec,
                wgsl_body,
                cpu,
                fingerprint,
            },
        );
        Ok(self)
    }

    /// Validate and register a host-authored programmable WGSL pixel kernel under the bounded
    /// `rve-trusted-kernel-v1` ABI.
    ///
    /// Enforces `validate_custom_wgsl` (presence of `fn kernel_pixel`, no custom resource
    /// bindings/entry-point overrides, and no unbounded `loop`/`while` constructs). If
    /// `cpu_fallback` is `None`, installs a deterministic pass-through CPU reference so GPU-first
    /// host shaders can be registered safely with full fingerprinting and parameter admission.
    pub fn register_wgsl_shader(
        &mut self,
        spec: KernelSpec,
        wgsl_body: String,
        cpu_fallback: Option<CpuKernel>,
    ) -> Result<&mut Self, RenderError> {
        validate_custom_wgsl(&wgsl_body)?;
        self.register(spec, wgsl_body, cpu_fallback.unwrap_or(passthrough_cpu))
    }

    /// Freeze all code and descriptors. Ordering registration differently has no effect.
    pub fn build(self) -> Arc<TrustedKernelRegistry> {
        let mut hash = blake3::Hasher::new();
        hash.update(ABI_VERSION.as_bytes());
        let mut retained_bytes = std::mem::size_of::<TrustedKernelRegistry>() as u64 + 64;
        for (id, kernel) in &self.kernels {
            hash_bytes(&mut hash, id.as_bytes());
            hash.update(kernel.fingerprint.as_bytes());
            // BTreeMap nodes include links and occupancy. Reserve conservatively per entry.
            retained_bytes += kernel.retained_bytes() + id.capacity() as u64 + 128;
        }
        Arc::new(TrustedKernelRegistry {
            kernels: self.kernels,
            fingerprint: hash.finalize(),
            retained_bytes,
        })
    }
}

impl TrustedKernelRegistry {
    /// Start an empty registry. Use `builder_with_builtins` to extend the default set.
    pub fn builder() -> KernelRegistryBuilder {
        KernelRegistryBuilder::default()
    }

    /// Keep the audited default kernels while adding host-specific IDs.
    pub fn builder_with_builtins() -> KernelRegistryBuilder {
        KernelRegistryBuilder {
            kernels: Self::builtin().kernels.clone(),
        }
    }

    /// The default scene-facing registry contains audited built-in effects.
    pub fn builtin() -> Arc<Self> {
        static BUILTIN: OnceLock<Arc<TrustedKernelRegistry>> = OnceLock::new();
        Arc::clone(BUILTIN.get_or_init(|| {
            let mut builder = Self::builder();
            builder
                .register(posterize_spec(), POSTERIZE_WGSL.into(), posterize_cpu)
                .expect("fixed built-in kernel descriptor is valid");
            builder
                .register(rgb_split_spec(), RGB_SPLIT_WGSL.into(), rgb_split_cpu)
                .expect("fixed RGB split kernel descriptor is valid");
            builder
                .register(tape_spec(), TAPE_WGSL.into(), tape_cpu)
                .expect("fixed tape kernel descriptor is valid");
            builder
                .register(halftone_spec(), HALFTONE_WGSL.into(), halftone_cpu)
                .expect("fixed halftone kernel descriptor is valid");
            builder
                .register(vignette_spec(), VIGNETTE_WGSL.into(), vignette_cpu)
                .expect("fixed vignette kernel descriptor is valid");
            builder
                .register(
                    crt_scanlines_spec(),
                    CRT_SCANLINES_WGSL.into(),
                    crt_scanlines_cpu,
                )
                .expect("fixed CRT scanlines kernel descriptor is valid");
            builder
                .register(film_grain_spec(), FILM_GRAIN_WGSL.into(), film_grain_cpu)
                .expect("fixed film grain kernel descriptor is valid");
            builder
                .register(
                    chromatic_aberration_spec(),
                    CHROMATIC_ABERRATION_WGSL.into(),
                    chromatic_aberration_cpu,
                )
                .expect("fixed chromatic aberration kernel descriptor is valid");
            builder
                .register(duotone_spec(), DUOTONE_WGSL.into(), duotone_cpu)
                .expect("fixed duotone kernel descriptor is valid");
            builder
                .register(page_curl_spec(), PAGE_CURL_WGSL.into(), page_curl_cpu)
                .expect("fixed page curl kernel descriptor is valid");
            builder
                .register(wave_warp_spec(), WAVE_WARP_WGSL.into(), wave_warp_cpu)
                .expect("fixed wave warp kernel descriptor is valid");
            builder
                .register(
                    perspective_tilt_spec(),
                    PERSPECTIVE_TILT_WGSL.into(),
                    perspective_tilt_cpu,
                )
                .expect("fixed perspective tilt kernel descriptor is valid");
            builder
                .register(agx_tonemap_spec(), AGX_TONEMAP_WGSL.into(), agx_tonemap_cpu)
                .expect("fixed AgX tonemap kernel descriptor is valid");
            builder
                .register(god_rays_spec(), GOD_RAYS_WGSL.into(), god_rays_cpu)
                .expect("fixed god rays kernel descriptor is valid");
            builder
                .register(
                    anamorphic_flare_spec(),
                    ANAMORPHIC_FLARE_WGSL.into(),
                    anamorphic_flare_cpu,
                )
                .expect("fixed anamorphic flare kernel descriptor is valid");
            builder
                .register(color_grade_spec(), COLOR_GRADE_WGSL.into(), color_grade_cpu)
                .expect("fixed color grade kernel descriptor is valid");
            builder
                .register(lut_3d_spec(), LUT_3D_WGSL.into(), lut_3d_cpu)
                .expect("fixed 3D LUT preset kernel descriptor is valid");
            builder.build()
        }))
    }

    pub fn get(&self, id: &str) -> Option<&RegisteredKernel> {
        self.kernels.get(id)
    }

    /// Return all registered kernel specifications in deterministic ID order.
    pub fn list_specs(&self) -> Vec<&KernelSpec> {
        self.kernels.values().map(RegisteredKernel::spec).collect()
    }

    pub fn len(&self) -> usize {
        self.kernels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.kernels.is_empty()
    }

    pub fn fingerprint(&self) -> blake3::Hash {
        self.fingerprint
    }

    /// Host allocations only; a GPU driver's internal shader allocations are opaque.
    pub fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }

    pub fn validate_scene(&self, scene: &Scene) -> Result<(), RenderError> {
        // Include unused definitions: every accepted scene has a complete input contract.
        for layer in scene
            .layers
            .iter()
            .chain(scene.compositions.iter().flat_map(|owner| &owner.layers))
        {
            for effect in &layer.effects {
                if let Effect::Kernel {
                    kernel, parameters, ..
                } = effect
                {
                    self.require(kernel)?.validate_parameters(parameters)?;
                }
            }
        }
        Ok(())
    }

    pub fn apply(
        &self,
        id: &str,
        context: &KernelContext,
        input: &[[f32; 4]],
        output: &mut [[f32; 4]],
        parameters: &[f32],
    ) -> Result<(), RenderError> {
        let kernel = self.require(id)?;
        kernel.validate_parameters(parameters)?;
        let pixels = u64::from(context.width).checked_mul(u64::from(context.height));
        if context.width == 0
            || context.height == 0
            || pixels != Some(input.len() as u64)
            || output.len() != input.len()
        {
            return Err(error(
                "kernel dimensions do not match snapshot/output lengths",
            ));
        }
        // Clear first so an incomplete trusted callback cannot expose stale scratch data.
        output.fill([0.0; 4]);
        // A static descriptor receives no clock phase; seeds remain meaningful static input.
        let context = KernelContext {
            tick: if kernel.spec.time_dependent {
                context.tick
            } else {
                0
            },
            ..*context
        };
        (kernel.cpu)(&context, input, output, parameters)?;
        for pixel in output {
            *pixel = sanitize(*pixel);
        }
        Ok(())
    }

    fn require(&self, id: &str) -> Result<&RegisteredKernel, RenderError> {
        self.get(id)
            .ok_or_else(|| error(format!("unknown trusted kernel ID {id}")))
    }
}

fn validate_spec(spec: &KernelSpec) -> Result<(), RenderError> {
    if !valid_id(&spec.id) || !valid_id(&spec.version) || !valid_id(&spec.cpu_version) {
        return Err(error(
            "kernel ID, version and CPU version must be stable IDs of at most 128 bytes",
        ));
    }
    if spec.parameters.len() > MAX_KERNEL_PARAMETERS || !(1..=64).contains(&spec.work_per_pixel) {
        return Err(error(
            "kernel descriptor exceeds 16 parameters or work range 1..64",
        ));
    }
    let mut names = BTreeSet::new();
    for parameter in &spec.parameters {
        if !valid_id(&parameter.name)
            || !names.insert(&parameter.name)
            || !parameter.min.is_finite()
            || !parameter.max.is_finite()
            || parameter.min < -1_000_000.0
            || parameter.max > 1_000_000.0
            || parameter.min > parameter.max
            || (parameter.integer && parameter.min.ceil() > parameter.max.floor())
        {
            return Err(error(
                "kernel parameter names and finite numeric ranges must be valid and unique",
            ));
        }
    }
    Ok(())
}

fn compact_string(value: String) -> String {
    value.into_boxed_str().into_string()
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn hash_bytes(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn kernel_fingerprint(spec: &KernelSpec, body: &str) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash_bytes(&mut hash, ABI_VERSION.as_bytes());
    // Include exact ABI text as well as its version to invalidate accidental ABI edits.
    hash_bytes(&mut hash, WGSL_PRELUDE.as_bytes());
    hash_bytes(&mut hash, WGSL_ENTRY.as_bytes());
    for field in [&spec.id, &spec.version, &spec.cpu_version] {
        hash_bytes(&mut hash, field.as_bytes());
    }
    hash.update(&(spec.parameters.len() as u64).to_le_bytes());
    for parameter in &spec.parameters {
        hash_bytes(&mut hash, parameter.name.as_bytes());
        hash.update(&parameter.min.to_bits().to_le_bytes());
        hash.update(&parameter.max.to_bits().to_le_bytes());
        hash.update(&[u8::from(parameter.integer)]);
    }
    hash.update(&spec.work_per_pixel.to_le_bytes());
    hash.update(&[u8::from(spec.time_dependent)]);
    hash_bytes(&mut hash, body.as_bytes());
    hash.finalize()
}

fn error(message: impl Into<String>) -> RenderError {
    RenderError::Kernel(message.into())
}

/// Nonfinite channels become zero; finite channels are clamped to SDR premultiplication.
fn sanitize(pixel: [f32; 4]) -> [f32; 4] {
    let clean = |value: f32| if value.is_finite() { value } else { 0.0 };
    let alpha = clean(pixel[3]).clamp(0.0, 1.0);
    [
        clean(pixel[0]).clamp(0.0, alpha),
        clean(pixel[1]).clamp(0.0, alpha),
        clean(pixel[2]).clamp(0.0, alpha),
        alpha,
    ]
}

fn posterize_spec() -> KernelSpec {
    KernelSpec {
        id: "posterize-linear-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![KernelParamSpec {
            name: "levels".into(),
            min: 2.0,
            max: 256.0,
            integer: true,
        }],
        work_per_pixel: 4,
        time_dependent: false,
    }
}

fn rgb_split_spec() -> KernelSpec {
    KernelSpec {
        id: "rgb-split-linear-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![KernelParamSpec {
            name: "offset_px".into(),
            min: 0.0,
            max: 32.0,
            integer: true,
        }],
        work_per_pixel: 8,
        time_dependent: false,
    }
}

fn tape_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "tape-tracking-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("shift_px", 0.0, 32.0),
            parameter("band_height_px", 1.0, 64.0),
            parameter("dropout_threshold", 0.0, 256.0),
            parameter("segment_width_px", 1.0, 128.0),
        ],
        work_per_pixel: 64,
        time_dependent: true,
    }
}

// Integer-only avalanche gives both backends identical seed, clock and band decisions.
fn tape_hash(seed: u64, tick: u64, band: u32, segment: u32) -> u32 {
    let mut value = 0x6d2b79f5u32;
    for part in [
        seed as u32,
        (seed >> 32) as u32,
        tick as u32,
        (tick >> 32) as u32,
        band,
        segment,
    ] {
        value ^= part;
        value ^= value >> 16;
        value = value.wrapping_mul(0x7feb352d);
        value ^= value >> 15;
        value = value.wrapping_mul(0x846ca68b);
        value ^= value >> 16;
    }
    value
}

fn tape_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let shift = parameters[0] as u32;
    let band_height = parameters[1] as u32;
    let threshold = parameters[2] as u32;
    let segment_width = parameters[3] as u32;
    for (index, out) in output.iter_mut().enumerate() {
        let x = index % width;
        let row = index - x;
        let band = (index / width) as u32 / band_height;
        let delta = (tape_hash(context.seed, context.tick, band, u32::MAX) % (2 * shift + 1))
            as i32
            - shift as i32;
        // Saturation and row clamping prevent reading adjacent rows even on narrow surfaces.
        let sample_x = if delta < 0 {
            x.saturating_sub((-delta) as usize)
        } else {
            x.saturating_add(delta as usize).min(width - 1)
        };
        let mut pixel = input[row + sample_x];
        if tape_hash(context.seed, context.tick, band, (x as u32) / segment_width) % 256 < threshold
        {
            // Signal loss blacks RGB while preserving the sampled layer coverage.
            pixel[..3].fill(0.0);
        }
        *out = pixel;
    }
    Ok(())
}

const TAPE_WGSL: &str = r#"
fn tape_hash(band: u32, segment: u32) -> u32 {
    var value = 0x6d2b79f5u;
    let parts = array<u32, 6>(kernel_context.seed_low, kernel_context.seed_high,
        kernel_context.tick_low, kernel_context.tick_high, band, segment);
    for (var i = 0u; i < 6u; i = i + 1u) {
        value = value ^ parts[i];
        value = value ^ (value >> 16u);
        value = value * 0x7feb352du;
        value = value ^ (value >> 15u);
        value = value * 0x846ca68bu;
        value = value ^ (value >> 16u);
    }
    return value;
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let width = kernel_context.width;
    let x = index % width;
    let band = (index / width) / u32(kernel_context.parameters[0].y);
    let shift = u32(kernel_context.parameters[0].x);
    let delta = i32(tape_hash(band, 0xffffffffu) % (2u * shift + 1u)) - i32(shift);
    var sample_x = x;
    if delta < 0 { sample_x = x - min(x, u32(-delta)); }
    else { sample_x = x + min(width - 1u - x, u32(delta)); }
    var source = kernel_input[index - x + sample_x];
    let segment = x / u32(kernel_context.parameters[0].w);
    if tape_hash(band, segment) % 256u < u32(kernel_context.parameters[0].z) {
        source = vec4<f32>(0.0, 0.0, 0.0, source.a);
    }
    return source;
}
"#;

fn rgb_split_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let offset = parameters[0] as usize;
    for (index, out) in output.iter_mut().enumerate() {
        let x = index % width;
        let row = index - x;
        // Clamp within the same row; the alpha union keeps all channels premultiplied.
        let left = input[row + x.saturating_sub(offset)];
        let center = input[index];
        let right = input[row + x + offset.min(width - 1 - x)];
        *out = [
            left[0],
            center[1],
            right[2],
            left[3].max(center[3]).max(right[3]),
        ];
    }
    Ok(())
}

const RGB_SPLIT_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let width = kernel_context.width;
    let x = index % width;
    let row = index - x;
    let offset = u32(kernel_context.parameters[0].x);
    // Clamp within the current row before computing source indices.
    let left = kernel_input[row + x - min(x, offset)];
    let right = kernel_input[row + x + min(offset, width - 1u - x)];
    return vec4<f32>(left.r, pixel.g, right.b, max(max(left.a, pixel.a), right.a));
}
"#;

fn posterize_cpu(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let steps = parameters[0] - 1.0;
    for (source, output) in input.iter().zip(output) {
        let alpha = source[3];
        *output = if alpha > 0.0 {
            [
                ((source[0] / alpha).clamp(0.0, 1.0) * steps + 0.5).floor() / steps * alpha,
                ((source[1] / alpha).clamp(0.0, 1.0) * steps + 0.5).floor() / steps * alpha,
                ((source[2] / alpha).clamp(0.0, 1.0) * steps + 0.5).floor() / steps * alpha,
                alpha,
            ]
        } else {
            [0.0; 4]
        };
    }
    Ok(())
}

const POSTERIZE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    if pixel.a <= 0.0 { return vec4<f32>(0.0); }
    let steps = kernel_context.parameters[0].x - 1.0;
    let straight = clamp(pixel.rgb / pixel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(floor(straight * steps + vec3<f32>(0.5)) / steps * pixel.a, pixel.a);
}
"#;

fn halftone_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "halftone-dots-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("cell_size_px", 2.0, 32.0),
            parameter("angle_deg", 0.0, 90.0),
            parameter("contrast", 1.0, 200.0),
            parameter("invert", 0.0, 1.0),
        ],
        work_per_pixel: 32,
        time_dependent: false,
    }
}

fn halftone_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let cell = parameters[0];
    let rad = parameters[1] * 0.017_453_292_f32;
    let (sin_a, cos_a) = rad.sin_cos();
    let contrast = parameters[2] * 0.01;
    let invert = parameters[3] >= 0.5;
    let edge = 1.0 / cell;
    for (index, (source, out)) in input.iter().zip(output).enumerate() {
        let alpha = source[3];
        if alpha <= 0.0 {
            *out = [0.0; 4];
            continue;
        }
        let r = (source[0] / alpha).clamp(0.0, 1.0);
        let g = (source[1] / alpha).clamp(0.0, 1.0);
        let b = (source[2] / alpha).clamp(0.0, 1.0);
        let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
        let adj = ((luma - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        let dot_radius = (1.0 - adj).sqrt() * 0.707_106_77_f32;
        let px = (index % width) as f32 + 0.5;
        let py = (index / width) as f32 + 0.5;
        let rx = (px * cos_a + py * sin_a) / cell;
        let ry = (-px * sin_a + py * cos_a) / cell;
        let fx = rx - rx.floor() - 0.5;
        let fy = ry - ry.floor() - 0.5;
        let dist = (fx * fx + fy * fy).sqrt();
        let t = ((dist - dot_radius) / edge + 0.5).clamp(0.0, 1.0);
        let paper = t * t * (3.0 - 2.0 * t);
        let val = if invert { 1.0 - paper } else { paper };
        *out = [val * alpha, val * alpha, val * alpha, alpha];
    }
    Ok(())
}

const HALFTONE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    if pixel.a <= 0.0 { return vec4<f32>(0.0); }
    let cell = kernel_context.parameters[0].x;
    let rad = kernel_context.parameters[0].y * 0.017453292;
    let cos_a = cos(rad);
    let sin_a = sin(rad);
    let contrast = kernel_context.parameters[0].z * 0.01;
    let invert = kernel_context.parameters[0].w >= 0.5;
    let straight = clamp(pixel.rgb / pixel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let luma = clamp(dot(straight, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    let adj = clamp((luma - 0.5) * contrast + 0.5, 0.0, 1.0);
    let dot_radius = sqrt(1.0 - adj) * 0.70710677;
    let width = kernel_context.width;
    let px = f32(index % width) + 0.5;
    let py = f32(index / width) + 0.5;
    let rx = (px * cos_a + py * sin_a) / cell;
    let ry = (-px * sin_a + py * cos_a) / cell;
    let fx = rx - floor(rx) - 0.5;
    let fy = ry - floor(ry) - 0.5;
    let dist = sqrt(fx * fx + fy * fy);
    let t = clamp((dist - dot_radius) * cell + 0.5, 0.0, 1.0);
    let paper = t * t * (3.0 - 2.0 * t);
    let val = select(paper, 1.0 - paper, invert);
    return vec4<f32>(val * pixel.a, val * pixel.a, val * pixel.a, pixel.a);
}
"#;

fn vignette_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "vignette-linear-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("strength", 0.0, 100.0),
            parameter("inner_radius", 0.0, 100.0),
            parameter("outer_radius", 10.0, 150.0),
        ],
        work_per_pixel: 16,
        time_dependent: false,
    }
}

fn vignette_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let width_f = context.width as f32;
    let height_f = context.height as f32;
    let strength = parameters[0] * 0.01;
    let inner = parameters[1] * 0.01;
    let outer = (parameters[2] * 0.01).max(inner + 0.001);
    let span = outer - inner;
    for (index, (source, out)) in input.iter().zip(output).enumerate() {
        if source[3] <= 0.0 || strength == 0.0 {
            *out = *source;
            continue;
        }
        let nx = ((index % width) as f32 + 0.5) / width_f * 2.0 - 1.0;
        let ny = ((index / width) as f32 + 0.5) / height_f * 2.0 - 1.0;
        let r = (nx * nx + ny * ny).sqrt();
        let t = ((r - inner) / span).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        let factor = 1.0 - strength * smooth;
        *out = [
            source[0] * factor,
            source[1] * factor,
            source[2] * factor,
            source[3],
        ];
    }
    Ok(())
}

const VIGNETTE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let strength = kernel_context.parameters[0].x * 0.01;
    if pixel.a <= 0.0 || strength == 0.0 { return pixel; }
    let inner = kernel_context.parameters[0].y * 0.01;
    let outer = max(kernel_context.parameters[0].z * 0.01, inner + 0.001);
    let width = kernel_context.width;
    let nx = (f32(index % width) + 0.5) / f32(width) * 2.0 - 1.0;
    let ny = (f32(index / width) + 0.5) / f32(kernel_context.height) * 2.0 - 1.0;
    let r = sqrt(nx * nx + ny * ny);
    let t = clamp((r - inner) / (outer - inner), 0.0, 1.0);
    let smooth_v = t * t * (3.0 - 2.0 * t);
    let factor = 1.0 - strength * smooth_v;
    return vec4<f32>(pixel.rgb * factor, pixel.a);
}
"#;

fn crt_scanlines_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "crt-scanlines-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("line_period_px", 2.0, 16.0),
            parameter("darkness", 0.0, 100.0),
            parameter("flicker", 0.0, 30.0),
        ],
        work_per_pixel: 24,
        time_dependent: true,
    }
}

fn crt_scanlines_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let period = parameters[0] as u32;
    let darkness = parameters[1] * 0.01;
    let flicker = parameters[2] * 0.01;
    let flk_unit = (tape_hash(context.seed, context.tick, 0, 0) % 256) as f32 / 255.0;
    let flk_factor = 1.0 - flicker * flk_unit;
    for (index, (source, out)) in input.iter().zip(output).enumerate() {
        if source[3] <= 0.0 || (darkness == 0.0 && flicker == 0.0) {
            *out = *source;
            continue;
        }
        let y = (index / width) as u32;
        let phase = (y % period) as f32 / period as f32;
        let wave = 0.5 - 0.5 * (phase * 6.283_185_5_f32).cos();
        let factor = (1.0 - darkness * wave) * flk_factor;
        *out = [
            source[0] * factor,
            source[1] * factor,
            source[2] * factor,
            source[3],
        ];
    }
    Ok(())
}

const CRT_SCANLINES_WGSL: &str = r#"
fn crt_hash(seed_lo: u32, seed_hi: u32, tick_lo: u32, tick_hi: u32) -> u32 {
    var value = 0x6d2b79f5u;
    let parts = array<u32, 6>(seed_lo, seed_hi, tick_lo, tick_hi, 0u, 0u);
    for (var i = 0u; i < 6u; i = i + 1u) {
        value = value ^ parts[i];
        value = value ^ (value >> 16u);
        value = value * 0x7feb352du;
        value = value ^ (value >> 15u);
        value = value * 0x846ca68bu;
        value = value ^ (value >> 16u);
    }
    return value;
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let darkness = kernel_context.parameters[0].y * 0.01;
    let flicker = kernel_context.parameters[0].z * 0.01;
    if pixel.a <= 0.0 || (darkness == 0.0 && flicker == 0.0) { return pixel; }
    let period = u32(kernel_context.parameters[0].x);
    let y = index / kernel_context.width;
    let phase = f32(y % period) / f32(period);
    let wave = 0.5 - 0.5 * cos(phase * 6.2831855);
    let flk_unit = f32(crt_hash(kernel_context.seed_low, kernel_context.seed_high,
        kernel_context.tick_low, kernel_context.tick_high) % 256u) / 255.0;
    let factor = (1.0 - darkness * wave) * (1.0 - flicker * flk_unit);
    return vec4<f32>(pixel.rgb * factor, pixel.a);
}
"#;

fn film_grain_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "film-grain-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("strength", 0.0, 100.0),
            parameter("grain_size_px", 1.0, 8.0),
            parameter("midtone_weight", 0.0, 100.0),
        ],
        work_per_pixel: 32,
        time_dependent: true,
    }
}

fn film_grain_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as usize;
    let strength = parameters[0] * 0.0035;
    let cell = (parameters[1] as u32).max(1);
    let midtone_weight = parameters[2] * 0.01;
    let seed = context.seed;
    let tick = context.tick;
    parallel_rows_cpu(context.width, context.height, output, |y, out_row| {
        let row_base = (y as usize) * width;
        let gy = y / cell;
        for (x, out) in out_row.iter_mut().enumerate() {
            let source = &input[row_base + x];
            let alpha = source[3];
            if alpha <= 0.0 || strength == 0.0 {
                *out = *source;
                continue;
            }
            let gx = (x as u32) / cell;
            let hash = tape_hash(seed, tick, gy, gx);
            let noise = ((hash >> 8) as f32 / 16_777_215.0) * 2.0 - 1.0;
            let r = (source[0] / alpha).clamp(0.0, 1.0);
            let g = (source[1] / alpha).clamp(0.0, 1.0);
            let b = (source[2] / alpha).clamp(0.0, 1.0);
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let mid_env = 4.0 * luma * (1.0 - luma);
            // Smooth shadow rolloff prevents harsh salt-and-pepper noise on dark linear backgrounds.
            let st = (luma / 0.08).clamp(0.0, 1.0);
            let shadow_env = st * st * (3.0 - 2.0 * st);
            let weight =
                ((1.0 - midtone_weight) + midtone_weight * mid_env) * (0.15 + 0.85 * shadow_env);
            let delta = noise * strength * weight;
            *out = [
                (r + delta).clamp(0.0, 1.0) * alpha,
                (g + delta).clamp(0.0, 1.0) * alpha,
                (b + delta).clamp(0.0, 1.0) * alpha,
                alpha,
            ];
        }
    });
    Ok(())
}

const FILM_GRAIN_WGSL: &str = r#"
fn grain_hash(gy: u32, gx: u32) -> u32 {
    var value = 0x6d2b79f5u;
    let parts = array<u32, 6>(kernel_context.seed_low, kernel_context.seed_high,
        kernel_context.tick_low, kernel_context.tick_high, gy, gx);
    for (var i = 0u; i < 6u; i = i + 1u) {
        value = value ^ parts[i];
        value = value ^ (value >> 16u);
        value = value * 0x7feb352du;
        value = value ^ (value >> 15u);
        value = value * 0x846ca68bu;
        value = value ^ (value >> 16u);
    }
    return value;
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let strength = kernel_context.parameters[0].x * 0.0035;
    if pixel.a <= 0.0 || strength == 0.0 { return pixel; }
    let cell = max(u32(kernel_context.parameters[0].y), 1u);
    let midtone_weight = kernel_context.parameters[0].z * 0.01;
    let width = kernel_context.width;
    let gx = (index % width) / cell;
    let gy = (index / width) / cell;
    let hash = grain_hash(gy, gx);
    let noise = f32(hash >> 8u) / 16777215.0 * 2.0 - 1.0;
    let straight = clamp(pixel.rgb / pixel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let luma = clamp(dot(straight, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    let mid_env = 4.0 * luma * (1.0 - luma);
    let st = clamp(luma / 0.08, 0.0, 1.0);
    let shadow_env = st * st * (3.0 - 2.0 * st);
    let weight = ((1.0 - midtone_weight) + midtone_weight * mid_env) * (0.15 + 0.85 * shadow_env);
    let delta = noise * strength * weight;
    let out_rgb = clamp(straight + vec3<f32>(delta), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(out_rgb * pixel.a, pixel.a);
}
"#;

fn chromatic_aberration_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "chromatic-aberration-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("strength_px", 0.0, 24.0),
            parameter("falloff", 10.0, 200.0),
        ],
        work_per_pixel: 24,
        time_dependent: false,
    }
}

fn chromatic_aberration_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let width = context.width as i32;
    let height = context.height as i32;
    let width_u = context.width as usize;
    let strength = parameters[0];
    let falloff = parameters[1] * 0.01;
    let half_w = (context.width as f32 * 0.5).max(1.0);
    let half_h = (context.height as f32 * 0.5).max(1.0);
    for (index, out) in output.iter_mut().enumerate() {
        if strength == 0.0 {
            *out = input[index];
            continue;
        }
        let x = (index % width_u) as i32;
        let y = (index / width_u) as i32;
        let nx = (x as f32 + 0.5 - half_w) / half_w;
        let ny = (y as f32 + 0.5 - half_h) / half_h;
        let r = (nx * nx + ny * ny).sqrt().min(1.5);
        let mag = if r > 1e-5 {
            strength * (r / std::f32::consts::SQRT_2).clamp(0.0, 1.0).powf(falloff)
        } else {
            0.0
        };
        let dx = if r > 1e-5 {
            (nx / r * mag).round() as i32
        } else {
            0
        };
        let dy = if r > 1e-5 {
            (ny / r * mag).round() as i32
        } else {
            0
        };
        let rx = (x + dx).clamp(0, width - 1) as usize;
        let ry = (y + dy).clamp(0, height - 1) as usize;
        let bx = (x - dx).clamp(0, width - 1) as usize;
        let by = (y - dy).clamp(0, height - 1) as usize;
        let red_sample = input[ry * width_u + rx];
        let center = input[index];
        let blue_sample = input[by * width_u + bx];
        *out = [
            red_sample[0],
            center[1],
            blue_sample[2],
            red_sample[3].max(center[3]).max(blue_sample[3]),
        ];
    }
    Ok(())
}

const CHROMATIC_ABERRATION_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let strength = kernel_context.parameters[0].x;
    if strength == 0.0 { return pixel; }
    let falloff = kernel_context.parameters[0].y * 0.01;
    let width = kernel_context.width;
    let height = kernel_context.height;
    let x = i32(index % width);
    let y = i32(index / width);
    let half_w = max(f32(width) * 0.5, 1.0);
    let half_h = max(f32(height) * 0.5, 1.0);
    let nx = (f32(x) + 0.5 - half_w) / half_w;
    let ny = (f32(y) + 0.5 - half_h) / half_h;
    let r = min(sqrt(nx * nx + ny * ny), 1.5);
    var dx = 0;
    var dy = 0;
    if r > 0.00001 {
        let mag = strength * pow(clamp(r / 1.4142135, 0.0, 1.0), falloff);
        dx = i32(round(nx / r * mag));
        dy = i32(round(ny / r * mag));
    }
    let rx = u32(clamp(x + dx, 0, i32(width) - 1));
    let ry = u32(clamp(y + dy, 0, i32(height) - 1));
    let bx = u32(clamp(x - dx, 0, i32(width) - 1));
    let by = u32(clamp(y - dy, 0, i32(height) - 1));
    let red_s = kernel_input[ry * width + rx];
    let blue_s = kernel_input[by * width + bx];
    return vec4<f32>(red_s.r, pixel.g, blue_s.b, max(max(red_s.a, pixel.a), blue_s.a));
}
"#;

fn duotone_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "duotone-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("shadow_r", 0.0, 255.0),
            parameter("shadow_g", 0.0, 255.0),
            parameter("shadow_b", 0.0, 255.0),
            parameter("highlight_r", 0.0, 255.0),
            parameter("highlight_g", 0.0, 255.0),
            parameter("highlight_b", 0.0, 255.0),
            parameter("contrast", 50.0, 200.0),
            parameter("mix", 0.0, 100.0),
        ],
        work_per_pixel: 20,
        time_dependent: false,
    }
}

fn duotone_cpu(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let shadow = [
        parameters[0] / 255.0,
        parameters[1] / 255.0,
        parameters[2] / 255.0,
    ];
    let highlight = [
        parameters[3] / 255.0,
        parameters[4] / 255.0,
        parameters[5] / 255.0,
    ];
    let contrast = parameters[6] * 0.01;
    let mix = parameters[7] * 0.01;
    for (source, out) in input.iter().zip(output) {
        let alpha = source[3];
        if alpha <= 0.0 || mix == 0.0 {
            *out = *source;
            continue;
        }
        let r = (source[0] / alpha).clamp(0.0, 1.0);
        let g = (source[1] / alpha).clamp(0.0, 1.0);
        let b = (source[2] / alpha).clamp(0.0, 1.0);
        let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
        let t = ((luma - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
        let dr = shadow[0] + (highlight[0] - shadow[0]) * t;
        let dg = shadow[1] + (highlight[1] - shadow[1]) * t;
        let db = shadow[2] + (highlight[2] - shadow[2]) * t;
        *out = [
            (r + (dr - r) * mix).clamp(0.0, 1.0) * alpha,
            (g + (dg - g) * mix).clamp(0.0, 1.0) * alpha,
            (b + (db - b) * mix).clamp(0.0, 1.0) * alpha,
            alpha,
        ];
    }
    Ok(())
}

const DUOTONE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let mix_amt = kernel_context.parameters[1].w * 0.01;
    if pixel.a <= 0.0 || mix_amt == 0.0 { return pixel; }
    let shadow = vec3<f32>(
        kernel_context.parameters[0].x,
        kernel_context.parameters[0].y,
        kernel_context.parameters[0].z,
    ) / 255.0;
    let highlight = vec3<f32>(
        kernel_context.parameters[0].w,
        kernel_context.parameters[1].x,
        kernel_context.parameters[1].y,
    ) / 255.0;
    let contrast = kernel_context.parameters[1].z * 0.01;
    let straight = clamp(pixel.rgb / pixel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let luma = clamp(dot(straight, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    let t = clamp((luma - 0.5) * contrast + 0.5, 0.0, 1.0);
    let graded = mix(shadow, highlight, t);
    let out_rgb = clamp(mix(straight, graded, mix_amt), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(out_rgb * pixel.a, pixel.a);
}
"#;

/// Static structural guard for host-supplied WGSL pixel shader bodies under `rve-trusted-kernel-v1`.
///
/// Ensures the body declares `fn kernel_pixel`, stays within `MAX_KERNEL_WGSL_BYTES`, does not
/// declare extra resource bindings or compute entry points, and avoids unbounded `loop`/`while`.
pub fn validate_custom_wgsl(wgsl_body: &str) -> Result<(), RenderError> {
    if wgsl_body.is_empty() || wgsl_body.len() > MAX_KERNEL_WGSL_BYTES {
        return Err(error("kernel WGSL must contain 1..65536 UTF-8 bytes"));
    }
    if !wgsl_body.contains("fn kernel_pixel") {
        return Err(error(
            "custom WGSL kernel must define `fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32>`",
        ));
    }
    for forbidden in ["@group", "@binding", "@compute", "fn kernel_main"] {
        if wgsl_body.contains(forbidden) {
            return Err(error(format!(
                "custom WGSL kernel cannot declare `{forbidden}`; bindings and entry point are fixed by the ABI"
            )));
        }
    }
    // Strip line comments before checking for unbounded loop constructs.
    let stripped: String = wgsl_body
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for token in ["loop {", "loop{", "while ", "while("] {
        if stripped.contains(token) {
            return Err(error(format!(
                "custom WGSL kernel forbids unbounded `{}` constructs; use bounded `for` loops",
                token.trim()
            )));
        }
    }
    Ok(())
}

fn passthrough_cpu(
    _: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    _: &[f32],
) -> Result<(), RenderError> {
    output.copy_from_slice(input);
    Ok(())
}

fn sample_bilinear_clamped(
    input: &[[f32; 4]],
    width: u32,
    height: u32,
    u: f32,
    v: f32,
) -> [f32; 4] {
    let max_x = width.saturating_sub(1) as i32;
    let max_y = height.saturating_sub(1) as i32;
    let w = width as usize;
    let x0 = (u.floor() as i32).clamp(0, max_x);
    let y0 = (v.floor() as i32).clamp(0, max_y);
    let x1 = (x0 + 1).clamp(0, max_x);
    let y1 = (y0 + 1).clamp(0, max_y);
    let fx = (u - u.floor()).clamp(0.0, 1.0);
    let fy = (v - v.floor()).clamp(0.0, 1.0);
    let p00 = input[y0 as usize * w + x0 as usize];
    let p10 = input[y0 as usize * w + x1 as usize];
    let p01 = input[y1 as usize * w + x0 as usize];
    let p11 = input[y1 as usize * w + x1 as usize];
    let mut out = [0.0_f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * fx;
        let bot = p01[c] + (p11[c] - p01[c]) * fx;
        out[c] = top + (bot - top) * fy;
    }
    out
}

fn page_curl_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "page-curl-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("progress", 0.0, 100.0),
            parameter("angle_deg", 0.0, 360.0),
            parameter("curl_radius", 5.0, 100.0),
            parameter("shadow", 0.0, 100.0),
        ],
        work_per_pixel: 48,
        time_dependent: false,
    }
}

fn page_curl_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let p = parameters[0] * 0.01;
    if p <= 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let width = context.width;
    let height = context.height;
    let w = width as f32;
    let h = height as f32;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let ang = parameters[1] * (std::f32::consts::PI / 180.0);
    let nx = ang.cos();
    let ny = ang.sin();
    let tx = -ny;
    let ty = nx;
    let half_ext = nx.abs() * cx + ny.abs() * cy;
    let r = (w.min(h) * 0.25 * (parameters[2] * 0.01)).max(2.0);
    let shadow_str = parameters[3] * 0.01;
    let line_d = half_ext + r - p * (2.0 * half_ext + 2.0 * r);
    let width_u = width as usize;

    let shade_back = |sample: [f32; 4], shade: f32, spec: f32| -> [f32; 4] {
        let a = sample[3];
        if a <= 0.0 {
            return [0.0; 4];
        }
        let sr = (sample[0] / a).clamp(0.0, 1.0);
        let sg = (sample[1] / a).clamp(0.0, 1.0);
        let sb = (sample[2] / a).clamp(0.0, 1.0);
        let luma = (0.2126 * sr + 0.7152 * sg + 0.0722 * sb).clamp(0.0, 1.0);
        // Back of the page shows a soft bright paper underside with faint bleed-through.
        let br = ((0.76 * 0.94 + 0.24 * (0.45 * sr + 0.55 * luma)) * shade + spec).clamp(0.0, 1.0);
        let bg = ((0.76 * 0.92 + 0.24 * (0.45 * sg + 0.55 * luma)) * shade + spec).clamp(0.0, 1.0);
        let bb = ((0.76 * 0.87 + 0.24 * (0.45 * sb + 0.55 * luma)) * shade + spec).clamp(0.0, 1.0);
        [br * a, bg * a, bb * a, a]
    };

    for (index, out) in output.iter_mut().enumerate() {
        let x = (index % width_u) as f32;
        let y = (index / width_u) as f32;
        let rx = x + 0.5 - cx;
        let ry = y + 0.5 - cy;
        let d = rx * nx + ry * ny - line_d;
        let u = rx * tx + ry * ty;

        if d > r {
            let dist = d - r;
            let sw = r * 0.9;
            if shadow_str > 0.0 && dist < sw {
                let f = 1.0 - dist / sw;
                let sa = (shadow_str * f * f * 0.52).clamp(0.0, 1.0);
                *out = [0.0, 0.0, 0.0, sa];
            } else {
                *out = [0.0; 4];
            }
            continue;
        }

        if d >= 0.0 {
            let ratio = (d / r).clamp(0.0, 1.0);
            let theta = ratio.asin();
            let s_back = r * (std::f32::consts::PI - theta);
            let b_d = line_d + s_back;
            let bx = cx + nx * b_d + tx * u - 0.5;
            let by = cy + ny * b_d + ty * u - 0.5;
            if bx >= 0.0 && bx <= w - 1.0 && by >= 0.0 && by <= h - 1.0 {
                let sample = sample_bilinear_clamped(input, width, height, bx, by);
                if sample[3] > 0.0 {
                    let cos_t = (1.0 - ratio * ratio).max(0.0).sqrt();
                    let shade = (1.0 - shadow_str * 0.38 * (1.0 - cos_t)).clamp(0.25, 1.0);
                    let spec = 0.14 * (1.0 - (ratio - 0.35).abs() * 2.2).max(0.0);
                    *out = shade_back(sample, shade, spec);
                    continue;
                }
            }
            let s_front = r * theta;
            let f_d = line_d + s_front;
            let fx = cx + nx * f_d + tx * u - 0.5;
            let fy = cy + ny * f_d + ty * u - 0.5;
            if fx >= 0.0 && fx <= w - 1.0 && fy >= 0.0 && fy <= h - 1.0 {
                let sample = sample_bilinear_clamped(input, width, height, fx, fy);
                let shade = (1.0 - shadow_str * 0.32 * ratio).clamp(0.35, 1.0);
                *out = [
                    sample[0] * shade,
                    sample[1] * shade,
                    sample[2] * shade,
                    sample[3],
                ];
            } else {
                *out = [0.0; 4];
            }
            continue;
        }

        // Flat uncurled front page behind curl line; check if peeled flap folds over it.
        let mut base = input[index];
        let back_dist = -d;
        let crease_w = r * 0.65;
        if shadow_str > 0.0 && back_dist < crease_w {
            let f = 1.0 - back_dist / crease_w;
            let shade = (1.0 - shadow_str * 0.28 * f * f).clamp(0.4, 1.0);
            base = [base[0] * shade, base[1] * shade, base[2] * shade, base[3]];
        }
        let b_d = line_d + std::f32::consts::PI * r + back_dist;
        let bx = cx + nx * b_d + tx * u - 0.5;
        let by = cy + ny * b_d + ty * u - 0.5;
        if bx >= 0.0 && bx <= w - 1.0 && by >= 0.0 && by <= h - 1.0 {
            let flap_raw = sample_bilinear_clamped(input, width, height, bx, by);
            if flap_raw[3] > 0.0 {
                let edge_shade = if back_dist < r * 0.5 {
                    1.0 - shadow_str * 0.22 * (1.0 - back_dist / (r * 0.5))
                } else {
                    1.0
                };
                let flap = shade_back(flap_raw, edge_shade, 0.0);
                let inv_a = 1.0 - flap[3];
                *out = [
                    (flap[0] + base[0] * inv_a).clamp(0.0, 1.0),
                    (flap[1] + base[1] * inv_a).clamp(0.0, 1.0),
                    (flap[2] + base[2] * inv_a).clamp(0.0, 1.0),
                    (flap[3] + base[3] * inv_a).clamp(0.0, 1.0),
                ];
                continue;
            }
        }
        *out = base;
    }
    Ok(())
}

const PAGE_CURL_WGSL: &str = r#"
fn pc_sample(u: f32, v: f32, width: u32, height: u32) -> vec4<f32> {
    let max_x = i32(width) - 1;
    let max_y = i32(height) - 1;
    let x0 = clamp(i32(floor(u)), 0, max_x);
    let y0 = clamp(i32(floor(v)), 0, max_y);
    let x1 = clamp(x0 + 1, 0, max_x);
    let y1 = clamp(y0 + 1, 0, max_y);
    let fx = clamp(u - floor(u), 0.0, 1.0);
    let fy = clamp(v - floor(v), 0.0, 1.0);
    let p00 = kernel_input[u32(y0) * width + u32(x0)];
    let p10 = kernel_input[u32(y0) * width + u32(x1)];
    let p01 = kernel_input[u32(y1) * width + u32(x0)];
    let p11 = kernel_input[u32(y1) * width + u32(x1)];
    return mix(mix(p00, p10, fx), mix(p01, p11, fx), fy);
}
fn pc_shade_back(sample: vec4<f32>, shade: f32, spec: f32) -> vec4<f32> {
    let a = sample.a;
    if a <= 0.0 { return vec4<f32>(0.0); }
    let s = clamp(sample.rgb / a, vec3<f32>(0.0), vec3<f32>(1.0));
    let luma = clamp(dot(s, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    let paper = vec3<f32>(0.94, 0.92, 0.87);
    let bleed = s * 0.45 + vec3<f32>(luma * 0.55);
    let rgb = clamp((paper * 0.76 + bleed * 0.24) * shade + vec3<f32>(spec), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb * a, a);
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let p = kernel_context.parameters[0].x * 0.01;
    if p <= 0.0 { return pixel; }
    let width = kernel_context.width;
    let height = kernel_context.height;
    let w = f32(width);
    let h = f32(height);
    let cx = w * 0.5;
    let cy = h * 0.5;
    let ang = kernel_context.parameters[0].y * 0.0174532925;
    let nx = cos(ang);
    let ny = sin(ang);
    let tx = -ny;
    let ty = nx;
    let half_ext = abs(nx) * cx + abs(ny) * cy;
    let r = max(min(w, h) * 0.25 * (kernel_context.parameters[0].z * 0.01), 2.0);
    let shadow_str = kernel_context.parameters[0].w * 0.01;
    let line_d = half_ext + r - p * (2.0 * half_ext + 2.0 * r);
    let x = f32(index % width);
    let y = f32(index / width);
    let rx = x + 0.5 - cx;
    let ry = y + 0.5 - cy;
    let d = rx * nx + ry * ny - line_d;
    let u = rx * tx + ry * ty;

    if d > r {
        let dist = d - r;
        let sw = r * 0.9;
        if shadow_str > 0.0 && dist < sw {
            let f = 1.0 - dist / sw;
            let sa = clamp(shadow_str * f * f * 0.52, 0.0, 1.0);
            return vec4<f32>(0.0, 0.0, 0.0, sa);
        }
        return vec4<f32>(0.0);
    }

    if d >= 0.0 {
        let ratio = clamp(d / r, 0.0, 1.0);
        let theta = asin(ratio);
        let b_d = line_d + r * (3.14159265 - theta);
        let bx = cx + nx * b_d + tx * u - 0.5;
        let by = cy + ny * b_d + ty * u - 0.5;
        if bx >= 0.0 && bx <= w - 1.0 && by >= 0.0 && by <= h - 1.0 {
            let s = pc_sample(bx, by, width, height);
            if s.a > 0.0 {
                let cos_t = sqrt(max(1.0 - ratio * ratio, 0.0));
                let shade = clamp(1.0 - shadow_str * 0.38 * (1.0 - cos_t), 0.25, 1.0);
                let spec = 0.14 * max(1.0 - abs(ratio - 0.35) * 2.2, 0.0);
                return pc_shade_back(s, shade, spec);
            }
        }
        let f_d = line_d + r * theta;
        let fx = cx + nx * f_d + tx * u - 0.5;
        let fy = cy + ny * f_d + ty * u - 0.5;
        if fx >= 0.0 && fx <= w - 1.0 && fy >= 0.0 && fy <= h - 1.0 {
            let s = pc_sample(fx, fy, width, height);
            let shade = clamp(1.0 - shadow_str * 0.32 * ratio, 0.35, 1.0);
            return vec4<f32>(s.rgb * shade, s.a);
        }
        return vec4<f32>(0.0);
    }

    var base = pixel;
    let back_dist = -d;
    let crease_w = r * 0.65;
    if shadow_str > 0.0 && back_dist < crease_w {
        let f = 1.0 - back_dist / crease_w;
        let shade = clamp(1.0 - shadow_str * 0.28 * f * f, 0.4, 1.0);
        base = vec4<f32>(base.rgb * shade, base.a);
    }
    let b_d = line_d + 3.14159265 * r + back_dist;
    let bx = cx + nx * b_d + tx * u - 0.5;
    let by = cy + ny * b_d + ty * u - 0.5;
    if bx >= 0.0 && bx <= w - 1.0 && by >= 0.0 && by <= h - 1.0 {
        let flap_raw = pc_sample(bx, by, width, height);
        if flap_raw.a > 0.0 {
            var edge_shade = 1.0;
            if back_dist < r * 0.5 {
                edge_shade = 1.0 - shadow_str * 0.22 * (1.0 - back_dist / (r * 0.5));
            }
            let flap = pc_shade_back(flap_raw, edge_shade, 0.0);
            let inv_a = 1.0 - flap.a;
            return clamp(flap + base * inv_a, vec4<f32>(0.0), vec4<f32>(1.0));
        }
    }
    return base;
}
"#;

fn wave_warp_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "wave-warp-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("amplitude_px", 0.0, 80.0),
            parameter("wavelength_px", 8.0, 400.0),
            parameter("speed", 0.0, 100.0),
            parameter("direction", 0.0, 1.0),
        ],
        work_per_pixel: 28,
        time_dependent: true,
    }
}

fn wave_warp_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let amp = parameters[0];
    if amp == 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let wavelength = parameters[1].max(8.0);
    let speed = parameters[2];
    let vertical = parameters[3] >= 0.5;
    let phase = ((context.tick % 3600) as f32) * speed * 0.015;
    let freq = std::f32::consts::TAU / wavelength;
    let width = context.width;
    let height = context.height;
    let width_u = width as usize;

    for (index, out) in output.iter_mut().enumerate() {
        let x = (index % width_u) as f32;
        let y = (index / width_u) as f32;
        let (u, v) = if vertical {
            let dy = (x * freq + phase).sin() * amp;
            (x, y + dy)
        } else {
            let dx = (y * freq + phase).sin() * amp;
            (x + dx, y)
        };
        *out = sample_bilinear_clamped(input, width, height, u, v);
    }
    Ok(())
}

const WAVE_WARP_WGSL: &str = r#"
fn ww_sample(u: f32, v: f32, width: u32, height: u32) -> vec4<f32> {
    let max_x = i32(width) - 1;
    let max_y = i32(height) - 1;
    let x0 = clamp(i32(floor(u)), 0, max_x);
    let y0 = clamp(i32(floor(v)), 0, max_y);
    let x1 = clamp(x0 + 1, 0, max_x);
    let y1 = clamp(y0 + 1, 0, max_y);
    let fx = clamp(u - floor(u), 0.0, 1.0);
    let fy = clamp(v - floor(v), 0.0, 1.0);
    let p00 = kernel_input[u32(y0) * width + u32(x0)];
    let p10 = kernel_input[u32(y0) * width + u32(x1)];
    let p01 = kernel_input[u32(y1) * width + u32(x0)];
    let p11 = kernel_input[u32(y1) * width + u32(x1)];
    return mix(mix(p00, p10, fx), mix(p01, p11, fx), fy);
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let amp = kernel_context.parameters[0].x;
    if amp == 0.0 { return pixel; }
    let wavelength = max(kernel_context.parameters[0].y, 8.0);
    let speed = kernel_context.parameters[0].z;
    let vertical = kernel_context.parameters[0].w >= 0.5;
    let tick_mod = (kernel_context.tick_low % 3600u + (kernel_context.tick_high % 3600u) * 1696u) % 3600u;
    let phase = f32(tick_mod) * speed * 0.015;
    let freq = 6.2831853 / wavelength;
    let width = kernel_context.width;
    let height = kernel_context.height;
    let x = f32(index % width);
    let y = f32(index / width);
    var u = x;
    var v = y;
    if vertical {
        v = y + sin(x * freq + phase) * amp;
    } else {
        u = x + sin(y * freq + phase) * amp;
    }
    return ww_sample(u, v, width, height);
}
"#;

fn perspective_tilt_spec() -> KernelSpec {
    let parameter = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: true,
    };
    KernelSpec {
        id: "perspective-tilt-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            parameter("tilt_x", -60.0, 60.0),
            parameter("tilt_y", -60.0, 60.0),
            parameter("fov", 20.0, 120.0),
            parameter("zoom", 50.0, 200.0),
        ],
        work_per_pixel: 32,
        time_dependent: false,
    }
}

fn perspective_tilt_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let tilt_x = parameters[0];
    let tilt_y = parameters[1];
    let fov = parameters[2];
    let zoom = parameters[3];
    if tilt_x == 0.0 && tilt_y == 0.0 && zoom == 100.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let width = context.width;
    let height = context.height;
    let w = width as f32;
    let h = height as f32;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let scale = half_w.min(half_h).max(1.0) * (zoom * 0.01);
    let deg2rad = std::f32::consts::PI / 180.0;
    let cam_z = 1.0 / (fov * 0.5 * deg2rad).tan();
    let rx = tilt_x * deg2rad;
    let ry = tilt_y * deg2rad;
    let (srx, crx) = rx.sin_cos();
    let (sry, cry) = ry.sin_cos();

    let ux = cry;
    let uz = -sry;
    let vx = sry * srx;
    let vy = crx;
    let vz = cry * srx;
    let nx = sry * crx;
    let ny = -srx;
    let nz = cry * crx;
    let width_u = width as usize;

    for (index, out) in output.iter_mut().enumerate() {
        let x = (index % width_u) as f32;
        let y = (index / width_u) as f32;
        let sx = (x + 0.5 - half_w) / scale;
        let sy = (y + 0.5 - half_h) / scale;
        let denom = sx * nx + sy * ny + cam_z * nz;
        if denom <= 1e-4 {
            *out = [0.0; 4];
            continue;
        }
        let t = (cam_z * nz) / denom;
        if t <= 0.0 {
            *out = [0.0; 4];
            continue;
        }
        let hx = t * sx;
        let hy = t * sy;
        let hz = (t - 1.0) * cam_z;
        let lx = hx * ux + hz * uz;
        let ly = hx * vx + hy * vy + hz * vz;
        let u = lx * scale + half_w - 0.5;
        let v = ly * scale + half_h - 0.5;
        if u < -0.5 || u > w - 0.5 || v < -0.5 || v > h - 0.5 {
            *out = [0.0; 4];
            continue;
        }
        let ex = (u + 0.5).min(w - 0.5 - u).clamp(0.0, 1.0);
        let ey = (v + 0.5).min(h - 0.5 - v).clamp(0.0, 1.0);
        let edge_cov = ex.min(ey);
        let s = sample_bilinear_clamped(
            input,
            width,
            height,
            u.clamp(0.0, w - 1.0),
            v.clamp(0.0, h - 1.0),
        );
        *out = [
            s[0] * edge_cov,
            s[1] * edge_cov,
            s[2] * edge_cov,
            s[3] * edge_cov,
        ];
    }
    Ok(())
}

const PERSPECTIVE_TILT_WGSL: &str = r#"
fn pt_sample(u: f32, v: f32, width: u32, height: u32) -> vec4<f32> {
    let max_x = i32(width) - 1;
    let max_y = i32(height) - 1;
    let x0 = clamp(i32(floor(u)), 0, max_x);
    let y0 = clamp(i32(floor(v)), 0, max_y);
    let x1 = clamp(x0 + 1, 0, max_x);
    let y1 = clamp(y0 + 1, 0, max_y);
    let fx = clamp(u - floor(u), 0.0, 1.0);
    let fy = clamp(v - floor(v), 0.0, 1.0);
    let p00 = kernel_input[u32(y0) * width + u32(x0)];
    let p10 = kernel_input[u32(y0) * width + u32(x1)];
    let p01 = kernel_input[u32(y1) * width + u32(x0)];
    let p11 = kernel_input[u32(y1) * width + u32(x1)];
    return mix(mix(p00, p10, fx), mix(p01, p11, fx), fy);
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let tilt_x = kernel_context.parameters[0].x;
    let tilt_y = kernel_context.parameters[0].y;
    let fov = kernel_context.parameters[0].z;
    let zoom = kernel_context.parameters[0].w;
    if tilt_x == 0.0 && tilt_y == 0.0 && zoom == 100.0 { return pixel; }
    let width = kernel_context.width;
    let height = kernel_context.height;
    let w = f32(width);
    let h = f32(height);
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let scale = max(min(half_w, half_h), 1.0) * (zoom * 0.01);
    let deg2rad = 0.0174532925;
    let cam_z = 1.0 / tan(fov * 0.5 * deg2rad);
    let rx = tilt_x * deg2rad;
    let ry = tilt_y * deg2rad;
    let srx = sin(rx);
    let crx = cos(rx);
    let sry = sin(ry);
    let cry = cos(ry);
    let ux = cry;
    let uz = -sry;
    let vx = sry * srx;
    let vy = crx;
    let vz = cry * srx;
    let nx = sry * crx;
    let ny = -srx;
    let nz = cry * crx;

    let x = f32(index % width);
    let y = f32(index / width);
    let sx = (x + 0.5 - half_w) / scale;
    let sy = (y + 0.5 - half_h) / scale;
    let denom = sx * nx + sy * ny + cam_z * nz;
    if denom <= 0.0001 { return vec4<f32>(0.0); }
    let t = (cam_z * nz) / denom;
    if t <= 0.0 { return vec4<f32>(0.0); }
    let hx = t * sx;
    let hy = t * sy;
    let hz = (t - 1.0) * cam_z;
    let lx = hx * ux + hz * uz;
    let ly = hx * vx + hy * vy + hz * vz;
    let u = lx * scale + half_w - 0.5;
    let v = ly * scale + half_h - 0.5;
    if u < -0.5 || u > w - 0.5 || v < -0.5 || v > h - 0.5 { return vec4<f32>(0.0); }
    let ex = clamp(min(u + 0.5, w - 0.5 - u), 0.0, 1.0);
    let ey = clamp(min(v + 0.5, h - 0.5 - v), 0.0, 1.0);
    let edge_cov = min(ex, ey);
    let s = pt_sample(clamp(u, 0.0, w - 1.0), clamp(v, 0.0, h - 1.0), width, height);
    return s * edge_cov;
}
"#;

fn agx_tonemap_spec() -> KernelSpec {
    let float_param = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: false,
    };
    KernelSpec {
        id: "agx-tonemap-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            float_param("exposure", -4.0, 4.0),
            float_param("contrast", 0.5, 2.0),
            float_param("saturation", 0.0, 2.0),
            float_param("mix", 0.0, 1.0),
        ],
        work_per_pixel: 24,
        time_dependent: false,
    }
}

fn agx_pow(v: f32, p: f32) -> f32 {
    if v <= 0.0 { 0.0 } else { v.powf(p) }
}

fn agx_sigmoid(x: f32) -> f32 {
    let x2 = x * x;
    let x4 = x2 * x2;
    15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x
        - 0.00232
}

fn agx_tonemap_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    const MIN_EV: f32 = -12.47393;
    const MAX_EV: f32 = 4.026069;
    const INV_EV_RANGE: f32 = 1.0 / (MAX_EV - MIN_EV);

    let gain = parameters[0].exp2();
    let contrast = parameters[1];
    let saturation = parameters[2];
    let mix = parameters[3];
    let width = context.width as usize;

    parallel_rows_cpu(context.width, context.height, output, |y, out_row| {
        let row_base = (y as usize) * width;
        for (x, out) in out_row.iter_mut().enumerate() {
            let source = &input[row_base + x];
            let alpha = source[3];
            if alpha <= 0.0 || mix <= 0.0 {
                *out = *source;
                continue;
            }
            let sr = (source[0] / alpha).max(0.0);
            let sg = (source[1] / alpha).max(0.0);
            let sb = (source[2] / alpha).max(0.0);

            let er = sr * gain;
            let eg = sg * gain;
            let eb = sb * gain;

            // Linear Rec.709 -> AgX inset working space.
            let mut r = 0.842_479_05 * er + 0.078_433_6 * eg + 0.079_223_75 * eb;
            let mut g = 0.042_328_24 * er + 0.878_468_63 * eg + 0.079_166_13 * eb;
            let mut b = 0.042_375_65 * er + 0.078_433_6 * eg + 0.879_143 * eb;

            // Log2 encoding into [0, 1] and 6th-order polynomial sigmoid contrast curve.
            r = ((r.max(1e-10).log2().clamp(MIN_EV, MAX_EV) - MIN_EV) * INV_EV_RANGE)
                .clamp(0.0, 1.0);
            g = ((g.max(1e-10).log2().clamp(MIN_EV, MAX_EV) - MIN_EV) * INV_EV_RANGE)
                .clamp(0.0, 1.0);
            b = ((b.max(1e-10).log2().clamp(MIN_EV, MAX_EV) - MIN_EV) * INV_EV_RANGE)
                .clamp(0.0, 1.0);

            r = agx_sigmoid(r).clamp(0.0, 1.0);
            g = agx_sigmoid(g).clamp(0.0, 1.0);
            b = agx_sigmoid(b).clamp(0.0, 1.0);

            // AgX look grading (contrast power + Rec.709 luma saturation) in display space.
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            r = (luma + saturation * (agx_pow(r, contrast) - luma)).clamp(0.0, 1.0);
            g = (luma + saturation * (agx_pow(g, contrast) - luma)).clamp(0.0, 1.0);
            b = (luma + saturation * (agx_pow(b, contrast) - luma)).clamp(0.0, 1.0);

            // AgX outset matrix back to sRGB display primaries, then linearize for compositor.
            let dr = (1.196_879 * r - 0.098_020_88 * g - 0.099_029_74 * b).clamp(0.0, 1.0);
            let dg = (-0.052_896_85 * r + 1.151_903_1 * g - 0.098_961_18 * b).clamp(0.0, 1.0);
            let db = (-0.052_971_63 * r - 0.098_043_45 * g + 1.151_073_7 * b).clamp(0.0, 1.0);

            let lr = agx_pow(dr, 2.2);
            let lg = agx_pow(dg, 2.2);
            let lb = agx_pow(db, 2.2);

            let fr = (sr + mix * (lr - sr)).clamp(0.0, 1.0);
            let fg = (sg + mix * (lg - sg)).clamp(0.0, 1.0);
            let fb = (sb + mix * (lb - sb)).clamp(0.0, 1.0);

            *out = [fr * alpha, fg * alpha, fb * alpha, alpha];
        }
    });
    Ok(())
}

const AGX_TONEMAP_WGSL: &str = r#"
fn agx_pow(v: f32, p: f32) -> f32 {
    if v <= 0.0 { return 0.0; }
    return pow(v, p);
}
fn agx_sigmoid(x: f32) -> f32 {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let mix_amt = kernel_context.parameters[0].w;
    if pixel.a <= 0.0 || mix_amt <= 0.0 { return pixel; }
    let gain = exp2(kernel_context.parameters[0].x);
    let contrast = kernel_context.parameters[0].y;
    let saturation = kernel_context.parameters[0].z;
    let straight = max(pixel.rgb / pixel.a, vec3<f32>(0.0));
    let exposed = straight * gain;

    let min_ev = -12.47393;
    let max_ev = 4.026069;
    let inv_range = 1.0 / (max_ev - min_ev);

    var r = 0.84247905 * exposed.r + 0.0784336 * exposed.g + 0.07922375 * exposed.b;
    var g = 0.04232824 * exposed.r + 0.87846863 * exposed.g + 0.07916613 * exposed.b;
    var b = 0.04237565 * exposed.r + 0.0784336 * exposed.g + 0.879143 * exposed.b;

    r = clamp((clamp(log2(max(r, 1e-10)), min_ev, max_ev) - min_ev) * inv_range, 0.0, 1.0);
    g = clamp((clamp(log2(max(g, 1e-10)), min_ev, max_ev) - min_ev) * inv_range, 0.0, 1.0);
    b = clamp((clamp(log2(max(b, 1e-10)), min_ev, max_ev) - min_ev) * inv_range, 0.0, 1.0);

    r = clamp(agx_sigmoid(r), 0.0, 1.0);
    g = clamp(agx_sigmoid(g), 0.0, 1.0);
    b = clamp(agx_sigmoid(b), 0.0, 1.0);

    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    r = clamp(luma + saturation * (agx_pow(r, contrast) - luma), 0.0, 1.0);
    g = clamp(luma + saturation * (agx_pow(g, contrast) - luma), 0.0, 1.0);
    b = clamp(luma + saturation * (agx_pow(b, contrast) - luma), 0.0, 1.0);

    let dr = clamp(1.196879 * r - 0.09802088 * g - 0.09902974 * b, 0.0, 1.0);
    let dg = clamp(-0.05289685 * r + 1.1519031 * g - 0.09896118 * b, 0.0, 1.0);
    let db = clamp(-0.05297163 * r - 0.09804345 * g + 1.1510737 * b, 0.0, 1.0);

    let mapped = vec3<f32>(agx_pow(dr, 2.2), agx_pow(dg, 2.2), agx_pow(db, 2.2));
    let final_rgb = clamp(mix(straight, mapped, mix_amt), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(final_rgb * pixel.a, pixel.a);
}
"#;

fn god_rays_spec() -> KernelSpec {
    let float_param = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: false,
    };
    KernelSpec {
        id: "god-rays-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            float_param("sun_x_pct", 0.0, 100.0),
            float_param("sun_y_pct", 0.0, 100.0),
            float_param("threshold_pct", 0.0, 100.0),
            float_param("exposure_pct", 0.0, 200.0),
            float_param("decay_pct", 50.0, 99.0),
            float_param("density_pct", 10.0, 200.0),
        ],
        work_per_pixel: 32,
        time_dependent: false,
    }
}

fn god_rays_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let exposure = parameters[3] * 0.01;
    if exposure <= 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let w = context.width as usize;
    let h = context.height as usize;
    let wf = context.width as f32;
    let hf = context.height as f32;
    let sun_x = parameters[0] * 0.01 * wf;
    let sun_y = parameters[1] * 0.01 * hf;
    let threshold = parameters[2] * 0.01;
    let decay = parameters[4] * 0.01;
    let density = parameters[5] * 0.01;
    let inv_denom = (1.0 - threshold).max(0.01).recip();
    const STEPS: usize = 28;
    let inv_steps = 1.0 / (STEPS as f32);

    parallel_rows_cpu(context.width, context.height, output, |y, row_out| {
        let yf = y as f32 + 0.5;
        let row_base = (y as usize) * w;
        for (x, out) in row_out.iter_mut().enumerate() {
            let src = input[row_base + x];
            let xf = x as f32 + 0.5;
            let step_x = (sun_x - xf) * density * inv_steps;
            let step_y = (sun_y - yf) * density * inv_steps;
            let mut sx = xf;
            let mut sy = yf;
            let mut illum = 1.0_f32;
            let mut acc = [0.0_f32; 3];
            for _ in 0..STEPS {
                sx += step_x;
                sy += step_y;
                let ix = (sx.floor() as i32).clamp(0, (w as i32) - 1) as usize;
                let iy = (sy.floor() as i32).clamp(0, (h as i32) - 1) as usize;
                let p = input[iy * w + ix];
                if p[3] > 0.0 {
                    let luma = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                    let excess = ((luma - threshold) * inv_denom).max(0.0);
                    let weight = illum * excess;
                    acc[0] += p[0] * weight;
                    acc[1] += p[1] * weight;
                    acc[2] += p[2] * weight;
                }
                illum *= decay;
            }
            let scale = exposure * inv_steps * 2.5;
            let alpha = src[3];
            let r = (src[0] + acc[0] * scale).clamp(0.0, alpha.max(0.0));
            let g = (src[1] + acc[1] * scale).clamp(0.0, alpha.max(0.0));
            let b = (src[2] + acc[2] * scale).clamp(0.0, alpha.max(0.0));
            *out = [r, g, b, alpha];
        }
    });
    Ok(())
}

const GOD_RAYS_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let exposure = kernel_context.parameters[0].w * 0.01;
    if exposure <= 0.0 { return pixel; }
    let w = kernel_context.width;
    let h = kernel_context.height;
    let x = index % w;
    let y = index / w;
    let sun_x = kernel_context.parameters[0].x * 0.01 * f32(w);
    let sun_y = kernel_context.parameters[0].y * 0.01 * f32(h);
    let threshold = kernel_context.parameters[0].z * 0.01;
    let decay = kernel_context.parameters[1].x * 0.01;
    let density = kernel_context.parameters[1].y * 0.01;
    let inv_denom = 1.0 / max(1.0 - threshold, 0.01);
    let inv_steps = 1.0 / 28.0;
    let xf = f32(x) + 0.5;
    let yf = f32(y) + 0.5;
    let step_x = (sun_x - xf) * density * inv_steps;
    let step_y = (sun_y - yf) * density * inv_steps;
    var sx = xf;
    var sy = yf;
    var illum = 1.0;
    var acc = vec3<f32>(0.0);
    for (var i = 0u; i < 28u; i = i + 1u) {
        sx = sx + step_x;
        sy = sy + step_y;
        let ix = u32(clamp(i32(floor(sx)), 0, i32(w) - 1));
        let iy = u32(clamp(i32(floor(sy)), 0, i32(h) - 1));
        let p = kernel_input[iy * w + ix];
        if p.a > 0.0 {
            let luma = 0.2126 * p.r + 0.7152 * p.g + 0.0722 * p.b;
            let excess = max((luma - threshold) * inv_denom, 0.0);
            acc = acc + p.rgb * (illum * excess);
        }
        illum = illum * decay;
    }
    let scale = exposure * inv_steps * 2.5;
    let out_rgb = clamp(pixel.rgb + acc * scale, vec3<f32>(0.0), vec3<f32>(max(pixel.a, 0.0)));
    return vec4<f32>(out_rgb, pixel.a);
}
"#;

fn anamorphic_flare_spec() -> KernelSpec {
    let float_param = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: false,
    };
    KernelSpec {
        id: "anamorphic-flare-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            float_param("threshold_pct", 0.0, 100.0),
            float_param("width_px", 2.0, 96.0),
            float_param("intensity_pct", 0.0, 200.0),
            float_param("tint_r", 0.0, 255.0),
            float_param("tint_g", 0.0, 255.0),
            float_param("tint_b", 0.0, 255.0),
        ],
        work_per_pixel: 28,
        time_dependent: false,
    }
}

fn anamorphic_flare_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let intensity = parameters[2] * 0.01;
    if intensity <= 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let w = context.width as usize;
    let threshold = parameters[0] * 0.01;
    let width_px = parameters[1];
    let tint = [
        parameters[3] / 255.0,
        parameters[4] / 255.0,
        parameters[5] / 255.0,
    ];
    let inv_denom = (1.0 - threshold).max(0.01).recip();
    const HALF_TAPS: i32 = 12;
    let step = width_px / (HALF_TAPS as f32);
    let max_x = (w as i32) - 1;

    parallel_rows_cpu(context.width, context.height, output, |y, row_out| {
        let row_offset = (y as usize) * w;
        for (x, out) in row_out.iter_mut().enumerate() {
            let src = input[row_offset + x];
            let xf = x as f32;
            let mut acc = 0.0_f32;
            let mut wsum = 0.0_f32;
            for k in -HALF_TAPS..=HALF_TAPS {
                let sx = (xf + (k as f32) * step).round() as i32;
                let ix = sx.clamp(0, max_x) as usize;
                let p = input[row_offset + ix];
                let weight = 1.0 - (k.abs() as f32) / ((HALF_TAPS + 1) as f32);
                let luma = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                let excess = ((luma - threshold) * inv_denom).max(0.0);
                acc += excess * weight;
                wsum += weight;
            }
            let streak = (acc / wsum.max(1.0)) * intensity;
            let alpha = src[3];
            let r = (src[0] + streak * tint[0]).clamp(0.0, alpha.max(0.0));
            let g = (src[1] + streak * tint[1]).clamp(0.0, alpha.max(0.0));
            let b = (src[2] + streak * tint[2]).clamp(0.0, alpha.max(0.0));
            *out = [r, g, b, alpha];
        }
    });
    Ok(())
}

const ANAMORPHIC_FLARE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let intensity = kernel_context.parameters[0].z * 0.01;
    if intensity <= 0.0 { return pixel; }
    let w = kernel_context.width;
    let x = index % w;
    let y = index / w;
    let row_offset = y * w;
    let threshold = kernel_context.parameters[0].x * 0.01;
    let width_px = kernel_context.parameters[0].y;
    let tint = vec3<f32>(
        kernel_context.parameters[0].w / 255.0,
        kernel_context.parameters[1].x / 255.0,
        kernel_context.parameters[1].y / 255.0
    );
    let inv_denom = 1.0 / max(1.0 - threshold, 0.01);
    let step = width_px / 12.0;
    let xf = f32(x);
    let max_x = i32(w) - 1;
    var acc = 0.0;
    var wsum = 0.0;
    for (var k = -12; k <= 12; k = k + 1) {
        let sx = i32(round(xf + f32(k) * step));
        let ix = u32(clamp(sx, 0, max_x));
        let p = kernel_input[row_offset + ix];
        let weight = 1.0 - f32(abs(k)) / 13.0;
        let luma = 0.2126 * p.r + 0.7152 * p.g + 0.0722 * p.b;
        let excess = max((luma - threshold) * inv_denom, 0.0);
        acc = acc + excess * weight;
        wsum = wsum + weight;
    }
    let streak = (acc / max(wsum, 1.0)) * intensity;
    let out_rgb = clamp(pixel.rgb + streak * tint, vec3<f32>(0.0), vec3<f32>(max(pixel.a, 0.0)));
    return vec4<f32>(out_rgb, pixel.a);
}
"#;

fn color_grade_spec() -> KernelSpec {
    let float_param = |name: &str, min, max| KernelParamSpec {
        name: name.into(),
        min,
        max,
        integer: false,
    };
    KernelSpec {
        id: "color-grade-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            float_param("exposure_ev", -4.0, 4.0),
            float_param("contrast", 0.5, 2.0),
            float_param("saturation", 0.0, 2.0),
            float_param("temperature", -1.0, 1.0),
            float_param("tint", -1.0, 1.0),
            float_param("shadows", -0.5, 0.5),
            float_param("highlights", -0.5, 0.5),
            float_param("mix", 0.0, 1.0),
        ],
        work_per_pixel: 16,
        time_dependent: false,
    }
}

fn color_grade_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let mix_amt = parameters[7];
    if mix_amt <= 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let gain = parameters[0].exp2();
    let contrast = parameters[1];
    let saturation = parameters[2];
    let temp = parameters[3];
    let tint = parameters[4];
    let shadows = parameters[5];
    let highlights = parameters[6];
    let wb_r = 1.0 + temp * 0.25 + tint * 0.08;
    let wb_g = 1.0 - tint * 0.16;
    let wb_b = 1.0 - temp * 0.25 + tint * 0.08;
    let w = context.width as usize;

    parallel_rows_cpu(context.width, context.height, output, |y, row_out| {
        let base = (y as usize) * w;
        for (x, out) in row_out.iter_mut().enumerate() {
            let src = input[base + x];
            let alpha = src[3];
            if alpha <= 0.0 {
                *out = src;
                continue;
            }
            let sr = (src[0] / alpha).max(0.0);
            let sg = (src[1] / alpha).max(0.0);
            let sb = (src[2] / alpha).max(0.0);

            let mut r = sr * gain * wb_r;
            let mut g = sg * gain * wb_g;
            let mut b = sb * gain * wb_b;

            // Shadow / highlight lift & gain weighted by Rec.709 luminance.
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let sh_w = (1.0 - luma) * (1.0 - luma);
            let hi_w = luma * luma;
            let delta = shadows * sh_w * 0.35 + highlights * hi_w * 0.35;
            r = (r + delta).max(0.0);
            g = (g + delta).max(0.0);
            b = (b + delta).max(0.0);

            // Contrast around 0.18 linear mid-gray, then saturation.
            let pivot = 0.18_f32;
            r = ((r - pivot) * contrast + pivot).clamp(0.0, 1.0);
            g = ((g - pivot) * contrast + pivot).clamp(0.0, 1.0);
            b = ((b - pivot) * contrast + pivot).clamp(0.0, 1.0);

            let l2 = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            r = (l2 + saturation * (r - l2)).clamp(0.0, 1.0);
            g = (l2 + saturation * (g - l2)).clamp(0.0, 1.0);
            b = (l2 + saturation * (b - l2)).clamp(0.0, 1.0);

            let fr = (sr + mix_amt * (r - sr)).clamp(0.0, 1.0);
            let fg = (sg + mix_amt * (g - sg)).clamp(0.0, 1.0);
            let fb = (sb + mix_amt * (b - sb)).clamp(0.0, 1.0);
            *out = [fr * alpha, fg * alpha, fb * alpha, alpha];
        }
    });
    Ok(())
}

const COLOR_GRADE_WGSL: &str = r#"
fn kernel_pixel(index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let mix_amt = kernel_context.parameters[1].w;
    if pixel.a <= 0.0 || mix_amt <= 0.0 { return pixel; }
    let gain = exp2(kernel_context.parameters[0].x);
    let contrast = kernel_context.parameters[0].y;
    let saturation = kernel_context.parameters[0].z;
    let temp = kernel_context.parameters[0].w;
    let tint = kernel_context.parameters[1].x;
    let shadows = kernel_context.parameters[1].y;
    let highlights = kernel_context.parameters[1].z;

    let wb = vec3<f32>(1.0 + temp * 0.25 + tint * 0.08, 1.0 - tint * 0.16, 1.0 - temp * 0.25 + tint * 0.08);
    let straight = max(pixel.rgb / pixel.a, vec3<f32>(0.0));
    var c = straight * gain * wb;
    let luma = clamp(0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b, 0.0, 1.0);
    let sh_w = (1.0 - luma) * (1.0 - luma);
    let hi_w = luma * luma;
    let delta = shadows * sh_w * 0.35 + highlights * hi_w * 0.35;
    c = max(c + vec3<f32>(delta), vec3<f32>(0.0));
    c = clamp((c - vec3<f32>(0.18)) * contrast + vec3<f32>(0.18), vec3<f32>(0.0), vec3<f32>(1.0));
    let l2 = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
    c = clamp(vec3<f32>(l2) + saturation * (c - vec3<f32>(l2)), vec3<f32>(0.0), vec3<f32>(1.0));
    let final_rgb = clamp(mix(straight, c, mix_amt), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(final_rgb * pixel.a, pixel.a);
}
"#;

fn lut_3d_spec() -> KernelSpec {
    KernelSpec {
        id: "lut-3d-v1".into(),
        version: "1".into(),
        cpu_version: "1".into(),
        parameters: vec![
            KernelParamSpec {
                name: "preset".into(),
                min: 0.0,
                max: 4.0,
                integer: true,
            },
            KernelParamSpec {
                name: "mix".into(),
                min: 0.0,
                max: 1.0,
                integer: false,
            },
        ],
        work_per_pixel: 12,
        time_dependent: false,
    }
}

fn lut_s_curve(x: f32, amount: f32) -> f32 {
    let smooth = x * x * (3.0 - 2.0 * x);
    (x + (smooth - x) * amount).clamp(0.0, 1.0)
}

fn lut_3d_cpu(
    context: &KernelContext,
    input: &[[f32; 4]],
    output: &mut [[f32; 4]],
    parameters: &[f32],
) -> Result<(), RenderError> {
    let preset = parameters[0].round() as i32;
    let mix_amt = parameters[1];
    if preset == 0 || mix_amt <= 0.0 {
        output.copy_from_slice(input);
        return Ok(());
    }
    let w = context.width as usize;
    parallel_rows_cpu(context.width, context.height, output, |y, row_out| {
        let base = (y as usize) * w;
        for (x, out) in row_out.iter_mut().enumerate() {
            let src = input[base + x];
            let alpha = src[3];
            if alpha <= 0.0 {
                *out = src;
                continue;
            }
            let r = (src[0] / alpha).clamp(0.0, 1.0);
            let g = (src[1] / alpha).clamp(0.0, 1.0);
            let b = (src[2] / alpha).clamp(0.0, 1.0);
            let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let graded = match preset {
                1 => {
                    // teal_orange
                    let sh = (1.0 - luma) * (1.0 - luma);
                    let hi = luma * luma;
                    [
                        lut_s_curve((r + 0.14 * hi - 0.06 * sh).clamp(0.0, 1.0), 0.25),
                        lut_s_curve((g + 0.04 * hi + 0.02 * sh).clamp(0.0, 1.0), 0.25),
                        lut_s_curve((b - 0.10 * hi + 0.12 * sh).clamp(0.0, 1.0), 0.25),
                    ]
                }
                2 => {
                    // kodak_warm
                    [
                        lut_s_curve((0.02 + r * 1.04 + 0.04 * luma).clamp(0.0, 1.0), 0.20),
                        lut_s_curve((0.02 + g * 1.00 + 0.01 * luma).clamp(0.0, 1.0), 0.20),
                        lut_s_curve((0.03 + b * 0.90).clamp(0.0, 1.0), 0.20),
                    ]
                }
                3 => {
                    // noir
                    let c = lut_s_curve(luma, 0.55);
                    [
                        (c * 0.97).clamp(0.0, 1.0),
                        (c * 0.99).clamp(0.0, 1.0),
                        (c * 1.03).clamp(0.0, 1.0),
                    ]
                }
                4 => {
                    // cyber_neon
                    let sat = 1.28;
                    let sr = luma + (r - luma) * sat;
                    let sg = luma + (g - luma) * sat;
                    let sb = luma + (b - luma) * sat;
                    let sh = (1.0 - luma) * (1.0 - luma);
                    [
                        lut_s_curve((sr + 0.06 * sh).clamp(0.0, 1.0), 0.30),
                        lut_s_curve((sg - 0.03 * sh).clamp(0.0, 1.0), 0.30),
                        lut_s_curve((sb + 0.14 * sh).clamp(0.0, 1.0), 0.30),
                    ]
                }
                _ => [r, g, b],
            };
            let fr = (r + (graded[0] - r) * mix_amt).clamp(0.0, 1.0);
            let fg = (g + (graded[1] - g) * mix_amt).clamp(0.0, 1.0);
            let fb = (b + (graded[2] - b) * mix_amt).clamp(0.0, 1.0);
            *out = [fr * alpha, fg * alpha, fb * alpha, alpha];
        }
    });
    Ok(())
}

const LUT_3D_WGSL: &str = r#"
fn lut_s_curve(x: f32, amount: f32) -> f32 {
    let sc = x * x * (3.0 - 2.0 * x);
    return clamp(x + (sc - x) * amount, 0.0, 1.0);
}
fn kernel_pixel(_index: u32, pixel: vec4<f32>) -> vec4<f32> {
    let preset = i32(round(kernel_context.parameters[0].x));
    let mix_amt = kernel_context.parameters[0].y;
    if preset == 0 || mix_amt <= 0.0 || pixel.a <= 0.0 {
        return pixel;
    }
    let s = clamp(pixel.rgb / pixel.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let luma = clamp(0.2126 * s.r + 0.7152 * s.g + 0.0722 * s.b, 0.0, 1.0);
    var g = s;
    if preset == 1 {
        let sh = (1.0 - luma) * (1.0 - luma);
        let hi = luma * luma;
        g = vec3<f32>(
            lut_s_curve(clamp(s.r + 0.14 * hi - 0.06 * sh, 0.0, 1.0), 0.25),
            lut_s_curve(clamp(s.g + 0.04 * hi + 0.02 * sh, 0.0, 1.0), 0.25),
            lut_s_curve(clamp(s.b - 0.10 * hi + 0.12 * sh, 0.0, 1.0), 0.25),
        );
    } else if preset == 2 {
        g = vec3<f32>(
            lut_s_curve(clamp(0.02 + s.r * 1.04 + 0.04 * luma, 0.0, 1.0), 0.20),
            lut_s_curve(clamp(0.02 + s.g * 1.00 + 0.01 * luma, 0.0, 1.0), 0.20),
            lut_s_curve(clamp(0.03 + s.b * 0.90, 0.0, 1.0), 0.20),
        );
    } else if preset == 3 {
        let c = lut_s_curve(luma, 0.55);
        g = clamp(vec3<f32>(c * 0.97, c * 0.99, c * 1.03), vec3<f32>(0.0), vec3<f32>(1.0));
    } else if preset == 4 {
        let sat = 1.28;
        let sc = vec3<f32>(luma) + (s - vec3<f32>(luma)) * sat;
        let sh = (1.0 - luma) * (1.0 - luma);
        g = vec3<f32>(
            lut_s_curve(clamp(sc.r + 0.06 * sh, 0.0, 1.0), 0.30),
            lut_s_curve(clamp(sc.g - 0.03 * sh, 0.0, 1.0), 0.30),
            lut_s_curve(clamp(sc.b + 0.14 * sh, 0.0, 1.0), 0.30),
        );
    }
    let out_rgb = clamp(mix(s, g, mix_amt), vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(out_rgb * pixel.a, pixel.a);
}
"#;

const WGSL_PRELUDE: &str = r#"
struct KernelContext {
    width: u32,
    height: u32,
    seed_low: u32,
    seed_high: u32,
    tick_low: u32,
    tick_high: u32,
    reserved0: u32,
    reserved1: u32,
    parameters: array<vec4<f32>, 4>,
};
@group(0) @binding(0) var<storage, read> kernel_input: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> kernel_output: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> kernel_context: KernelContext;
// Both Rust and WGSL replace each nonfinite output channel with zero.
fn kernel_finite(value: f32) -> f32 {
    // Classifying exponent bits avoids floating-point fast-math assumptions about NaN/Inf.
    if (bitcast<u32>(value) & 0x7f800000u) == 0x7f800000u { return 0.0; }
    return value;
}
fn kernel_sanitize(value: vec4<f32>) -> vec4<f32> {
    let alpha = clamp(kernel_finite(value.a), 0.0, 1.0);
    return vec4<f32>(clamp(vec3<f32>(kernel_finite(value.r), kernel_finite(value.g), kernel_finite(value.b)), vec3<f32>(0.0), vec3<f32>(alpha)), alpha);
}
"#;
const WGSL_ENTRY: &str = r#"
@compute @workgroup_size(8, 8)
fn kernel_main(@builtin(global_invocation_id) position: vec3<u32>) {
    if position.x >= kernel_context.width || position.y >= kernel_context.height { return; }
    let index = position.y * kernel_context.width + position.x;
    kernel_output[index] = kernel_sanitize(kernel_pixel(index, kernel_input[index]));
}
"#;

#[cfg(test)]
#[path = "kernels_tests.rs"]
mod tests;
