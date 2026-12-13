//! Run the entire transport and reconstruction chain in GPU storage.
//! The standard layer compositor receives just linear RGBA and one path counter.
use super::*;
#[cfg(test)]
mod ray_properties;
mod reservoir;
mod tuning;
use wgpu::util::DeviceExt;
const STAGES: [&str; 16] = [
    "main",
    "temporal",
    "photons",
    "resolve",
    "horizontal",
    "verticalPass",
    "schedule",
    "refine",
    "waveBegin",
    "waveNext",
    "waveStep",
    "moments",
    "svgf1",
    "svgf2",
    "svgf4",
    "svgf8",
];
// Retain at most one idle set across exports. Concurrent viewports never alias.
struct Scratch {
    len: u64,
    result: wgpu::Buffer,
    scratch: wgpu::Buffer,
    output: wgpu::Buffer,
    prefix: Option<wgpu::Buffer>,
    read: wgpu::Buffer,
}
// The queue, photon accumulator and filter lobes never overlap in time.
// Pilot dispatches end before either of the last two phases.
fn working_set(total: u64, wave_tile: Option<u64>, pilot: bool) -> (u64, u64) {
    let queue = wave_tile.map_or_else(
        || if pilot { 32 } else { 16 + total * 16 },
        |tile| WAVE_HEADER + tile * WAVE_STRIDE,
    );
    (queue, if pilot { queue } else { queue.max(total * 32) })
}

// A direct pilot writes history only. Wavefront accumulates in result between dispatches.
fn result_bytes(total: u64, wavefront: bool, pilot: bool) -> u64 {
    if pilot && !wavefront { 48 } else { total * 48 }
}

// SVGF finishes in result. A zero-radius diffusion pass only copies it.
fn direct_svgf_output(svgf: bool, radii: &[[f32; 4]]) -> bool {
    svgf && radii.iter().all(|r| r[..3] == [0.; 3])
}

#[test]
fn direct_output_requires_all_channels_and_all_objects_to_be_clear() {
    for len in 1..=8 {
        let mut rows = vec![[0., -0., 0., 1.]; len];
        assert!(!direct_svgf_output(false, &rows));
        assert!(direct_svgf_output(true, &rows));
        for i in 0..len {
            for c in 0..3 {
                for radius in [f32::MIN_POSITIVE, 0.01, 1., f32::NAN] {
                    rows[i][c] = radius;
                    assert!(!direct_svgf_output(true, &rows));
                }
                rows[i][c] = 0.;
            }
        }
    }
}

#[test]
fn shared_gpu_storage_covers_queue_photons_and_filter() {
    // Exercise both sides of the crossover, a partial tile and the smallest
    // valid viewport. The exposed queue must never include spare filter rows.
    for pixels in [1, 63, 65, 2049, 131_072, 655_361, 1_920 * 1_080] {
        for tile in [None, Some(pixels.min(131_072))] {
            assert_eq!(result_bytes(pixels, tile.is_some(), false), pixels * 48);
            assert_eq!(
                result_bytes(pixels, tile.is_some(), true),
                if tile.is_some() { pixels * 48 } else { 48 }
            );
            let (queue, shared) = working_set(pixels, tile, false);
            assert_eq!(queue, tile.map_or(16 + pixels * 16, |n| 32 + n * 160));
            assert_eq!(shared, queue.max(pixels * 32));
            assert!(shared >= pixels * 12);
            let (pilot, allocation) = working_set(pixels, tile, true);
            assert_eq!(allocation, pilot);
            assert_eq!(pilot, if tile.is_some() { queue } else { 32 });
        }
    }
    assert_eq!(
        working_set(1_920 * 1_080, None, false),
        (33_177_616, 66_355_200)
    );
}
// Serialize selection with the first automatic request. Failed opt-in leaves
// the portable engine available and never changes the identity of cached frames.
static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Request experimental hardware traversal before the first Cinema use.
/// The embedding application must supply its own wgpu experimental consent.
pub fn enable_ray_queries(token: wgpu::ExperimentalFeatures) -> Result<(), String> {
    if !token.is_enabled() {
        return Err("ray queries require wgpu experimental consent".into());
    }
    let _guard = INIT.lock().map_err(err)?;
    if GPU.get().is_some() {
        return Err("Cinema adapter already selected".into());
    }
    let engine = Engine::create(true)?;
    GPU.set(Ok(engine))
        .map_err(|_| "Cinema adapter already selected".to_owned())
}
fn engine() -> &'static Result<Engine, String> {
    if let Some(value) = GPU.get() {
        return value;
    }
    let _guard = INIT.lock().unwrap();
    GPU.get_or_init(|| {
        // Freeze the chosen traversal before assigning a cache identity. Never
        // change backend after a frame has been submitted.
        let enabled = std::env::var("RVE_CINEMA_RT").as_deref() != Ok("0");
        select_engine(enabled, Engine::create)
    })
}
fn select_engine<T>(
    enabled: bool,
    mut create: impl FnMut(bool) -> Result<T, String>,
) -> Result<T, String> {
    if enabled {
        match create(true) {
            Ok(engine) => return Ok(engine),
            Err(reason) => {
                if std::env::var_os("RVE_CINEMA_STATS").is_some() {
                    eprintln!("cinema ray query unavailable: {reason}; retrying GPU compute");
                }
            }
        }
    }
    create(false)
}
pub(super) fn instanced() -> bool {
    engine().as_ref().is_ok_and(|e| e.instances)
}
pub(super) fn hardware() -> bool {
    engine().as_ref().is_ok_and(|e| e.hardware)
}
struct Engine {
    tuning_groups: Vec<[u32; 2]>,
    adapter_info: String,
    instances: bool,
    tuner: Option<tuning::Tuner>,
    diagnostic: Option<Vec<wgpu::ComputePipeline>>,
    hardware: bool,
    wavefront: bool,
    wide: bool,
    #[cfg(test)]
    backend: wgpu::Backend,
    idle: std::sync::Mutex<Option<Scratch>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Vec<wgpu::ComputePipeline>,
}
impl Engine {
    fn create(hardware: bool) -> Result<Self, String> {
        // Exhaust ray-query candidates before trying ordinary compute.
        crate::native_gpu::open(false, |adapter| Self::from_adapter(adapter, hardware))
    }

    fn from_adapter(adapter: wgpu::Adapter, hardware: bool) -> Result<Self, String> {
        if adapter.limits().max_storage_buffers_per_shader_stage < 8 {
            return Err("Cinema needs eight storage bindings".into());
        }
        let mut features = wgpu::Features::empty();
        if std::env::var_os("RVE_CINEMA_STATS").is_some() {
            features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
            eprintln!(
                "cinema adapter={:?} api={:?} timestamps={}",
                adapter.get_info().name,
                adapter.get_info().backend,
                !features.is_empty()
            );
        }
        let native = adapter.features().contains(wgpu::Features::SHADER_INT64)
            && std::env::var("RVE_CINEMA_INT64").as_deref() == Ok("1");
        let (device, queue) = if hardware {
            pollster::block_on(rve_ray_query::request(
                &adapter,
                !features.is_empty(),
                native,
            ))?
        } else {
            if native {
                features |= wgpu::Features::SHADER_INT64;
            }
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                required_limits: adapter.limits(),
                ..Default::default()
            }))
            .map_err(err)?
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let wide = kernel_flags() & 1 != 0;
        // Specialize at module creation so the threaded kernel never reserves a stack.
        let counters = std::env::var("RVE_CINEMA_RAY_STATS").as_deref() == Ok("1");
        let wavefront = kernel_flags() & 2 != 0;
        let instances = hardware && std::env::var("RVE_CINEMA_INSTANCES").as_deref() == Ok("1");
        let compile = |counters| {
            let source = kernel::source(wide, hardware, kernel_flags() & 8 != 0, counters);
            let source = kernel::sampling(source, kernel_flags());
            let source = if instances {
                kernel::instanced(source)
            } else {
                source
            };
            let source = if native {
                kernel::native_product(source)
            } else {
                source
            };
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("cinema transport"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            STAGES
                .into_iter()
                .take(if kernel_flags() & 4 != 0 {
                    16
                } else if wavefront {
                    11
                } else {
                    8
                })
                .map(|entry| {
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(entry),
                        layout: None,
                        module: &shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        cache: None,
                    })
                })
                .collect()
        };
        let pipelines = compile(false);
        let diagnostic = counters.then(|| compile(true));
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(e.to_string());
        }
        if std::env::var_os("RVE_CINEMA_STATS").is_some() {
            eprintln!("cinema native_product={native}");
            eprintln!(
                "cinema traversal={}",
                if hardware { "ray-query" } else { "compute" }
            );
        }
        Ok(Self {
            tuning_groups: tuning::groups(adapter.get_info().vendor, &device.limits()),
            adapter_info: crate::gpu::adapter_identity(&adapter.get_info())?,
            instances,
            tuner: (!wavefront
                && !counters
                && std::env::var("RVE_CINEMA_TUNE").as_deref() == Ok("1"))
            .then(tuning::Tuner::default),
            diagnostic,
            hardware,
            wavefront,
            wide,
            #[cfg(test)]
            backend: adapter.get_info().backend,
            idle: Default::default(),
            device,
            queue,
            pipelines,
        })
    }
}
fn row(v: V, w: f64) -> [f32; 4] {
    [v[0] as f32, v[1] as f32, v[2] as f32, w as f32]
}
// The BLAS vertex stream and leaf arithmetic must use the same rounded positions.
type PackedTriangle = [[u32; 4]; 3];
// Each xyz vector has one spare word. Store vertex IDs in the low 22 bits
// and use the upper ten for object flags or half of the instance permutation.
fn leaf_words(t: &Tri, permutation: usize) -> [u32; 3] {
    debug_assert!(t.object < 256 && t.ids.iter().all(|&i| i < 1 << 22));
    debug_assert!(permutation < 1 << 20);
    let flags = (t.object as u32) * 4 + 2 * t.shadow as u32 + t.back as u32;
    let [a, b, c] = t.ids.map(|id| id as u32);
    let id = permutation as u32;
    [a | (flags << 22), b | (id << 22), c | ((id >> 10) << 22)]
}
// The three padding lanes hold the local position used by procedural bump maps.
pub(super) type PackedVertex = [[f32; 4]; 3];
fn pack_geometry(tree: &Bvh, order: Option<&[usize]>) -> (Vec<PackedVertex>, Vec<PackedTriangle>) {
    let vertices: Vec<_> = tree
        .v
        .iter()
        .map(|v| {
            [
                row(v.p, v.local[0]),
                row(v.n, v.local[1]),
                row(v.base, v.local[2]),
            ]
        })
        .collect();
    // Place each local leaf at the exact address returned by hardware.
    // Only equal-distance arbitration needs the original BVH ordinal.
    let triangles = (0..tree.t.len())
        .map(|slot| {
            let index = order.map_or(slot, |ids| ids[slot]);
            let t = &tree.t[index];
            // Subtract after rounding to match the original shader arithmetic.
            let [p, q, z] = t.ids.map(|id| vertices[id][0]);
            let permutation = if order.is_some() { index } else { 0 };
            let [a, b, c] = leaf_words(t, permutation);
            let edge = |v: [f32; 4], word| {
                [
                    (v[0] - p[0]).to_bits(),
                    (v[1] - p[1]).to_bits(),
                    (v[2] - p[2]).to_bits(),
                    word,
                ]
            };
            [
                [p[0].to_bits(), p[1].to_bits(), p[2].to_bits(), a],
                edge(q, b),
                edge(z, c),
            ]
        })
        .collect();
    (vertices, triangles)
}

// Thread BVH in depth-first order so divergent rays need no private stack.
fn nodes(tree: &Bvh, id: usize, end: usize, rows: &mut Vec<[f32; 4]>) {
    let n = &tree.nodes[id];
    let pad: V = std::array::from_fn(|k| 2e-6 * n.hi[k].abs().max(n.lo[k].abs()).max(1.));
    // Leaves always advance by one. Reuse the escape slot for their triangle offset.
    rows.push(row(
        sub(n.lo, pad),
        if n.left == 0 { n.start } else { end } as f64,
    ));
    rows.push(row(
        add(n.hi, pad),
        if n.left == 0 { n.len as f64 } else { 0. },
    ));
    if n.left != 0 {
        nodes(tree, n.left, n.right, rows);
        nodes(tree, n.right, end, rows);
    }
}
// Geometry identity is shared only for a matching source, camera and object set.
// The light intensity, sampling seed and exposure remain frame-local.
#[derive(Default)]
struct SurfaceData {
    materials: Vec<[f32; 4]>,
    diffusion: Vec<[f32; 4]>,
    cdf: Vec<[f32; 2]>,
    area: f32,
}
struct SurfaceBuffers {
    unlit: bool,
    mats: wgpu::Buffer,
    radii: wgpu::Buffer,
    table: Option<wgpu::Buffer>,
    area: f32,
    direct: bool,
}
impl SurfaceBuffers {
    fn bytes(&self) -> u64 {
        self.mats.size() + self.radii.size() + self.table.as_ref().map_or(0, wgpu::Buffer::size)
    }
}
fn surface_data(w: &World<'_>, full: bool) -> SurfaceData {
    let mut materials = Vec::with_capacity(w.scene.objects().len() * 8);
    let mut diffusion = Vec::with_capacity(w.scene.objects().len());
    let mut transmits = [false; 256];
    for (i, obj) in w.scene.objects().iter().enumerate() {
        let m = &w.scene.source().materials[obj.material_index];
        let p = m.pbr.unwrap_or_default();
        let (rough, f0, diff) = if m.pbr.is_some() {
            (
                p.roughness as f64,
                [((p.ior as f64 - 1.) / (p.ior as f64 + 1.)).powi(2); 3],
                1.,
            )
        } else {
            (
                (2. / (m.shininess + 2.)).powf(0.25),
                m.specular_rgb.map(f64::from),
                m.diffuse,
            )
        };
        transmits[i] = m.pbr.is_some() && p.transmission > 0.;
        diffusion.push(row(p.diffusion_rgb.map(f64::from), 0.));
        materials.extend([
            row(f0, rough.clamp(0.06, 1.).powi(2)),
            row(p.emissive_rgb.map(f64::from), p.metallic.into()),
            row(p.absorption_rgb.map(f64::from), p.ior.into()),
            [p.transmission, p.clearcoat, p.sheen, diff as f32],
            [
                p.bump_scale,
                p.bump_strength,
                obj.receives_shadow as u8 as f32,
                p.roughness * p.roughness,
            ],
        ]);
        materials.extend(w.bump_basis[i].map(|v| row(v, 0.)));
    }
    // Only construct the emission probability table on the host. All photon
    // sampling, transport and accumulation stay on the device.
    let mut cdf = Vec::new();
    let mut area = 0.;
    if full && !w.lights.is_empty() && transmits.contains(&true) {
        for (i, t) in w.tree.t.iter().enumerate() {
            if !t.shadow || !transmits[t.object] {
                continue;
            }
            let [a, b, c] = t.ids.map(|id| w.tree.v[id].p);
            let n = cross(sub(b, a), sub(c, a));
            let size = dot(n, n).sqrt() * 0.5;
            if size > 0. {
                area += size;
                cdf.push([area as f32, i as f32]);
            }
        }
    }
    SurfaceData {
        materials,
        diffusion,
        cdf,
        area: area as f32,
    }
}

// Preserve CDF thresholds and sampling order, changing only the leaf address.
fn remap_photons(cdf: &mut [[f32; 2]], order: &[usize]) {
    let mut slots = vec![0u32; order.len()];
    for (slot, &original) in order.iter().enumerate() {
        slots[original] = slot as u32;
    }
    for entry in cdf {
        entry[1] = slots[entry[1] as usize] as f32;
    }
}

// Keep a four-path guide and the matching vertex buffer across submissions.
pub(super) struct Resident {
    surfaces: Option<Arc<SurfaceBuffers>>,
    acceleration: Option<Arc<acceleration::SceneAcceleration>>,
    pixels: wgpu::Buffer,
    vertices: wgpu::Buffer,
    bounds: wgpu::Buffer,
    triangles: wgpu::Buffer,
    identity: std::sync::Weak<Bvh>,
    projection: [f32; 4],
}
pub(super) fn render(
    w: &World<'_>,
    previous: Option<&mut World<'_>>,
    adaptive: bool,
) -> Result<(Vec<[f32; 4]>, Resident), String> {
    // A wavefront tile can encode hundreds of indirect dispatches. Bound
    // in-flight driver work across concurrent cold seeks and normal frames.
    static WAVE_SLOT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _slot = if kernel_flags() & 2 != 0 {
        Some(WAVE_SLOT.lock().map_err(err)?)
    } else {
        None
    };
    let history = match previous {
        Some(old) => Some(match old.guide.take() {
            Some(Saved::Gpu(g)) => g,
            _ => run(old, 4, false, None, false)?.1,
        }),
        None => None,
    };
    run(w, 16, adaptive, history, true)
}
static GPU: std::sync::OnceLock<Result<Engine, String>> = std::sync::OnceLock::new();

#[test]
#[ignore = "requires RVE_CINEMA_TUNE=1 and an explicit RVE_GPU_BACKEND"]
fn native_alternating_calibration() {
    let e = checked_native_engine();
    let tuner = e.tuner.as_ref().expect("enable RVE_CINEMA_TUNE=1");
    if std::env::var("RVE_CINEMA_INSTANCES").as_deref() == Ok("1") {
        assert!(e.instances, "expected instanced ray queries");
    }
    eprintln!(
        "alternating hardware={} instances={}",
        e.hardware, e.instances
    );
    let mut settings = Settings {
        samples: 16,
        bounces: 6,
        ..Default::default()
    };
    let mut scene = super::tests::fixture();
    // Revisit a pair of shot classes. Include a partial workgroup and
    // invalidate the visual content independently of the pipeline key.
    for i in 0..8 {
        scene.width = 96 + i % 2;
        scene.height = 64;
        settings.seed = u64::from(i);
        let sample = super::tests::sample(&scene);
        let world = World::with_history(&sample, &settings, None, true).unwrap();
        if i >= 2 {
            assert!(
                tuner.has_decision(&world, true),
                "recalibration at step {i}"
            );
        }
        let reference = run_pass(
            &world,
            16,
            true,
            None,
            true,
            false,
            None,
            world.scene.size(),
        )
        .unwrap();
        let start = std::time::Instant::now();
        let actual = run(&world, 16, true, None, true).unwrap();
        let elapsed = start.elapsed().as_micros();
        let hash = tuning::pixel_hash(&actual.0);
        assert_eq!(hash, tuning::pixel_hash(&reference.0));
        eprintln!("alternating index={i} us={elapsed} hash={hash}");
    }
}

#[test]
#[ignore = "requires RVE_CINEMA_TUNE=1 on a hardware adapter"]
fn native_calibration_returns_only_current_frame() {
    let engine = engine().as_ref().unwrap();
    let tuner = engine.tuner.as_ref().expect("enable RVE_CINEMA_TUNE=1");
    let mut scene = super::tests::fixture();
    let settings = Settings {
        samples: 16,
        bounces: 6,
        ..Default::default()
    };
    // Exercise both sides of the probe cap, including a partial workgroup.
    for width in [256, 257] {
        scene.width = width;
        scene.height = 256;
        let sample = super::tests::sample(&scene);
        let world = World::with_history(&sample, &settings, None, true).unwrap();
        let size = world.scene.size();
        let reference = run_pass(&world, 16, true, None, true, false, None, size).unwrap();
        let actual = run(&world, 16, true, None, true).unwrap();
        assert_eq!(actual.0.len(), width as usize * 256);
        assert_eq!(
            tuning::pixel_hash(&actual.0),
            tuning::pixel_hash(&reference.0)
        );
        // Even the exact same class must resolve to a pipeline, never a frame.
        assert!(!matches!(
            tuner.pick(engine, &world, true, Some(&actual.1), true),
            Some(tuning::Selection::Ready(_))
        ));
        let expected = run_pass(
            &world,
            16,
            true,
            Some(&reference.1),
            true,
            false,
            None,
            size,
        )
        .unwrap();
        let next = run(&world, 16, true, Some(actual.1), true).unwrap();
        assert_eq!(tuning::pixel_hash(&next.0), tuning::pixel_hash(&expected.0));
    }
}

// Run explicitly on a physical adapter. A software fallback or a different
// graphics API must never count as evidence for the requested native driver.
#[cfg(test)]
fn checked_native_engine() -> &'static Engine {
    let expected = match std::env::var("RVE_GPU_BACKEND").as_deref() {
        Ok("metal") => wgpu::Backend::Metal,
        Ok("vulkan") => wgpu::Backend::Vulkan,
        Ok("dx12") => wgpu::Backend::Dx12,
        _ => panic!("set RVE_GPU_BACKEND to metal, vulkan or dx12"),
    };
    let engine = engine().as_ref().unwrap();
    assert_eq!(engine.backend, expected);
    // A successful compute fallback cannot qualify hardware ray queries.
    eprintln!(
        "adapter={} ray_queries={}",
        engine.adapter_info, engine.hardware
    );
    match std::env::var("RVE_CINEMA_RT").as_deref() {
        Ok("1") => assert!(
            engine.hardware,
            "expected ray queries, got compute fallback"
        ),
        Ok("0") => assert!(!engine.hardware, "expected ordinary compute"),
        Err(std::env::VarError::NotPresent) => {}
        _ => panic!("native adapter test expects RVE_CINEMA_RT=0, 1 or unset"),
    }
    // Persistent keys must follow the same adapter as the actual dispatch.
    assert_eq!(super::adapter_info(), Some(engine.adapter_info.as_str()));
    assert!(engine.adapter_info.contains(&format!("{expected:?}")));
    engine
}

#[test]
#[ignore = "requires an explicit RVE_GPU_BACKEND and a hardware adapter"]
fn native_cinema_adapter_and_readback() {
    checked_native_engine();
    let scene = super::tests::fixture();
    let sample = super::tests::sample(&scene);
    assert!(uses_gpu(&sample));
    let settings = Settings {
        samples: 16,
        bounces: 6,
        ..Default::default()
    };
    let _ = take_transfers();
    let first = linear(&sample, &settings, &mut None).unwrap();
    let second = linear(&sample, &settings, &mut None).unwrap();
    assert_eq!(take_transfers().0, 4);
    assert!(first.windows(2).any(|w| w[0] != w[1]));
    assert_eq!(first, second);
    // Force a partial final workgroup and compare staging layouts bit for bit.
    let mut odd = scene;
    odd.width = 65;
    odd.height = 63;
    let state = super::tests::sample(&odd);
    let world = World::with_history(&state, &settings, None, true).unwrap();
    let full = run(&world, 16, true, None, false).unwrap().0;
    assert_eq!(take_transfers().0, 1);
    let bands = run(&world, 16, true, None, true).unwrap().0;
    assert_eq!(take_transfers().0, 2);
    assert_eq!(bands.len(), 65 * 63);
    assert_eq!(full, bands);
    // Reuse after a different sampling mode. Filter data must not become
    // the next queue count or leak into accumulation on the new frame.
    let _ = run(&world, 16, false, None, true).unwrap();
    let repeated = run(&world, 16, true, None, true).unwrap().0;
    assert_eq!(bands, repeated);
}
pub(super) fn adapter_info() -> Option<&'static str> {
    engine().as_ref().ok().map(|gpu| gpu.adapter_info.as_str())
}
pub(super) fn available() -> bool {
    engine().is_ok()
}
pub(super) fn supports(s: &EvaluatedSceneState3d<'_>) -> bool {
    let Ok(gpu) = engine() else {
        return false;
    };
    let limits = gpu.device.limits();
    let src = s.source();
    let a = s.admission();
    let n = a.native_pixels;
    let max = limits.max_storage_buffer_binding_size;
    n <= 2_097_152
        && (!gpu.hardware
            || a.object_triangle_instances <= u64::from(limits.max_blas_primitive_count))
        && n * 48 <= max
        && a.object_vertex_instances * size_of::<PackedVertex>() as u64 <= max
        && a.object_triangle_instances * 96 <= max
        && s.size()
            .iter()
            .all(|v| v.div_ceil(8) <= limits.max_compute_workgroups_per_dimension)
        && src.environment_asset.is_none()
        && src
            .camera
            .atmosphere
            .as_ref()
            .is_none_or(|a| a.fog_density == 0.)
        && s.effective_lens().is_none()
        && src
            .materials
            .iter()
            .all(|m| m.pbr.is_none_or(|p| p.skin.is_none()))
}
fn run(
    w: &World<'_>,
    samples: u32,
    adaptive: bool,
    history: Option<Resident>,
    overlap: bool,
) -> Result<(Vec<[f32; 4]>, Resident), String> {
    // Instrumentation can change floating-point contraction on native drivers.
    // Discard its image and guide so neither reaches frame history or disk cache.
    if samples != 4
        && engine()
            .as_ref()
            .map_err(Clone::clone)?
            .diagnostic
            .is_some()
    {
        run_pass(
            w,
            samples,
            adaptive,
            history.as_ref(),
            overlap,
            true,
            None,
            w.scene.size(),
        )?;
    }
    let e = engine().as_ref().map_err(Clone::clone)?;
    let tuned = if samples == 16 {
        e.tuner
            .as_ref()
            .and_then(|t| t.pick(e, w, adaptive, history.as_ref(), overlap))
    } else {
        None
    };
    let tuned = match tuned {
        Some(tuning::Selection::Ready(frame)) => return Ok(*frame),
        Some(tuning::Selection::Cached(pipeline)) => Some(pipeline),
        None => None,
    };
    run_pass(
        w,
        samples,
        adaptive,
        history.as_ref(),
        overlap,
        false,
        tuned.as_deref(),
        w.scene.size(),
    )
}
#[allow(clippy::too_many_arguments)]
fn run_pass(
    w: &World<'_>,
    samples: u32,
    adaptive: bool,
    history: Option<&Resident>,
    overlap: bool,
    counters: bool,
    variant: Option<&tuning::Variant>,
    size: [u32; 2],
) -> Result<(Vec<[f32; 4]>, Resident), String> {
    run_pass_reusing(
        w, samples, adaptive, history, overlap, counters, variant, size, None,
    )
}

// A calibration viewport can share scene buffers with another viewport, but
// its pixels and projection must never supply temporal reprojection.
#[allow(clippy::too_many_arguments)]
fn run_pass_reusing(
    w: &World<'_>,
    samples: u32,
    adaptive: bool,
    history: Option<&Resident>,
    overlap: bool,
    counters: bool,
    variant: Option<&tuning::Variant>,
    [width, height]: [u32; 2],
    probe: Option<&Resident>,
) -> Result<(Vec<[f32; 4]>, Resident), String> {
    let len = width as usize * height as usize;
    let cam = w.scene.camera();
    // Keep the packed one-based medium IDs and twelve-byte stack lossless
    // even if the scene format grows beyond its current 128-object cap.
    if w.scene.objects().len() > 255 || w.opt.bounces > 12 {
        return Err("Cinema GPU medium stack exceeds its byte encoding".into());
    }
    if w.opt.environment.is_some()
        || w.opt.fog != 0.
        || w.scene.effective_lens().is_some()
        || w.scene
            .source()
            .materials
            .iter()
            .any(|m| m.pbr.is_some_and(|p| p.skin.is_some()))
        || len > 2_097_152
    {
        return Err("Cinema GPU requires <=2097152 pixels, no HDR, fog, thin lens or skin. Set RVE_CINEMA_GPU=0 for CPU transport.".into());
    }

    let started = std::time::Instant::now();
    let Engine {
        instances,
        diagnostic,
        hardware,
        wavefront,
        wide,
        idle,
        device,
        queue,
        pipelines,
        ..
    } = engine().as_ref().map_err(Clone::clone)?;
    let pipelines = if let Some(v) = variant {
        &v.pipelines
    } else if counters {
        diagnostic
            .as_ref()
            .ok_or("missing Cinema diagnostic variant")?
    } else {
        pipelines
    };
    let (span, ortho) = match cam.projection {
        Projection3d::Perspective {
            vertical_fov_degrees: f,
        } => (2. * (f.to_radians() * 0.5).tan(), 0.),
        Projection3d::Orthographic { vertical_span: s } => (s, 1.),
    };
    let svgf = kernel_flags() & 4 != 0;
    let mut params = vec![
        [
            width as f32,
            height as f32,
            samples as f32,
            w.opt.bounces as f32,
        ],
        [span as f32, ortho, cam.near as f32, cam.far as f32],
        row(rgb(w.scene.clear_rgba()), w.opt.spread),
        row(w.scene.ambient_rgb().map(f64::from), w.lights.len() as f64),
        [
            w.tree.nodes.len() as f32,
            adaptive as u8 as f32,
            svgf as u8 as f32,
            0.,
        ],
    ];
    let seed = w.opt.seed ^ w.scene.sample().whole().wrapping_mul(0x6eed0e9da4d94a4f);
    params.push([0, 32, 16, 48].map(|n| ((seed >> n) & 65535u64) as f32));
    params.push(history.as_ref().map_or([0.; 4], |g| g.projection));
    // Reuse the exact immutable tree only. A camera or mesh edit produces
    // a fresh Arc, and a Weak prevents address reuse from matching stale data.
    let identity = Arc::downgrade(&w.tree);
    let shared = probe.filter(|g| g.identity.ptr_eq(&identity));
    let geometry = shared.or_else(|| history.filter(|g| g.identity.ptr_eq(&identity)));
    // A pilot never supplies a photon table. Only reuse complete surface data.
    let cached_surfaces = geometry
        .and_then(|g| g.surfaces.as_ref())
        .filter(|s| s.unlit == w.lights.is_empty());
    let mut data = if cached_surfaces.is_none() {
        surface_data(w, samples > 4)
    } else {
        SurfaceData::default()
    };
    let area = cached_surfaces.map_or(data.area, |s| s.area);
    let has_table = cached_surfaces.map_or(!data.cdf.is_empty(), |s| s.table.is_some());
    let direct =
        cached_surfaces.map_or_else(|| direct_svgf_output(svgf, &data.diffusion), |s| s.direct);
    params[4][3] = direct as u8 as f32;
    let photons = if !has_table || w.lights.is_empty() || samples == 4 {
        0
    } else {
        (len as u32 * 4).clamp(32768, 524288)
    };
    params.push([photons as f32, area, w.opt.exposure as f32, 0.]);
    for &(l, p) in &w.lights {
        params.extend([row(l, 0.), row(p, 0.)]);
    }
    if kernel_flags() & 16 != 0 {
        reservoir::append(&mut params, &w.lights, w.opt.seed, w.scene.sample().whole());
    }
    // A resident pilot may provide geometry without the full photon table.
    let order = (*instances && (geometry.is_none() || !data.cdf.is_empty()))
        .then(|| acceleration::instance_order(&w.tree));
    if let Some(order) = &order
        && !data.cdf.is_empty()
    {
        remap_photons(&mut data.cdf, order);
    }
    let (bounds, vertices, triangles) = if geometry.is_none() {
        let mut bounds = Vec::with_capacity(if *hardware { 1 } else { w.tree.nodes.len() * 2 });
        if *hardware {
            // The hardware query uses an acceleration binding in place of the BVH.
            bounds.push([0.; 4]);
        } else if *wide {
            wide::pack(&w.tree.nodes, 0, &mut bounds);
        } else {
            nodes(&w.tree, 0, w.tree.nodes.len(), &mut bounds);
        }
        let (vertices, triangles) = pack_geometry(&w.tree, order.as_deref());
        (bounds, vertices, triangles)
    } else {
        Default::default()
    };
    let limits = device.limits();
    let max = limits.max_storage_buffer_binding_size;
    let total = len as u64;
    let groups = (len as u32).div_ceil(64);
    let group = variant.map_or([8, 8], |v| v.group);
    let dims = [width.div_ceil(group[0]), height.div_ceil(group[1])];
    let inputs: [&[u8]; 5] = [
        bytemuck::cast_slice(&params),
        bytemuck::cast_slice(&bounds),
        bytemuck::cast_slice(&vertices),
        bytemuck::cast_slice(&triangles),
        bytemuck::cast_slice(&data.materials),
    ];
    if inputs.iter().enumerate().any(|(i, b)| {
        let reused = if i == 4 {
            cached_surfaces.is_some()
        } else {
            geometry.is_some() && (1..=3).contains(&i)
        };
        (b.is_empty() && !reused) || b.len() as u64 > max
    }) || total * 48 > max
        || limits.max_storage_buffers_per_shader_stage < 8
        || [
            dims[0],
            dims[1],
            groups,
            photons.div_ceil(64),
            w.lights.len() as u32,
        ]
        .into_iter()
        .any(|x| x > limits.max_compute_workgroups_per_dimension)
    {
        return Err("Cinema adapter storage or dispatch limit".into());
    }
    let upload_with = |contents: &[u8], usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    let make = |size, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let store = wgpu::BufferUsages::STORAGE;
    let upload = |contents: &[u8]| upload_with(contents, store);
    let copy = wgpu::BufferUsages::COPY_SRC;
    let cfg = upload(inputs[0]);
    let mats = cached_surfaces.map_or_else(|| upload(inputs[4]), |s| s.mats.clone());
    let (tree, verts, tris) = match geometry {
        Some(g) => (g.bounds.clone(), g.vertices.clone(), g.triangles.clone()),
        None => {
            let usage = if *hardware && !*instances {
                store | wgpu::BufferUsages::BLAS_INPUT
            } else {
                store
            };
            (
                upload(inputs[1]),
                upload_with(inputs[2], usage),
                upload(inputs[3]),
            )
        }
    };
    let mut bytes_in = inputs.iter().map(|b| b.len() as u64).sum::<u64>();
    let guide = make(total * 48, store);
    // Start mapping the first half while the queue filters and transfers the
    // remainder. Small frames use one submission to avoid extra driver work.
    let split = if overlap
        && total >= if cfg!(test) { 256 } else { 65536 }
        && samples != 4
        && limits.min_storage_buffer_offset_alignment <= 1024
    {
        groups / 2
    } else {
        0
    };
    let prefix_bytes = u64::from(split) * 1024;
    let size = total * 16 + 4 - prefix_bytes;
    let profile = samples != 4 && device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let queries = profile.then(|| {
        device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("cinema passes"),
            ty: wgpu::QueryType::Timestamp,
            count: 32,
        })
    });
    // Bind a private diagnostics buffer per submission. Never stall for counters.
    let ray_stats = counters.then(|| make(128, store | copy));
    let stats_size = if counters { 128 } else { 0 };
    let mut stages = Vec::new();
    let cached = if samples == 4 {
        None
    } else {
        idle.lock()
            .unwrap()
            .take()
            .filter(|b| b.prefix.is_some() == (split != 0) && b.len == total)
    };
    let reused = cached.is_some();
    let dst = wgpu::BufferUsages::COPY_DST;
    let tile = total.min(WAVE_CAP).min((max - WAVE_HEADER) / WAVE_STRIDE);
    let (queue_bytes, shared_bytes) = working_set(total, wavefront.then_some(tile), samples == 4);
    let pool = cached.unwrap_or_else(|| Scratch {
        len: total,
        result: make(result_bytes(total, *wavefront, samples == 4), store),
        scratch: make(shared_bytes, store | copy | dst),
        output: make(if samples == 4 { 4 } else { total * 16 }, store | copy),
        prefix: (split > 0).then(|| make(prefix_bytes, wgpu::BufferUsages::MAP_READ | dst)),
        read: make(
            if samples == 4 {
                4
            } else {
                size + if diagnostic.is_some() { 128 } else { 0 } + if profile { 260 } else { 0 }
            },
            wgpu::BufferUsages::MAP_READ | dst,
        ),
    });
    let Scratch {
        result,
        scratch,
        output,
        read,
        ..
    } = &pool;
    let paths = scratch;
    let energy = scratch;
    // The shader derives its tile stride and reverse queue from arrayLength.
    // Expose only the logical queue even when the filter requires more space.
    let frontier = || {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: paths,
            offset: 0,
            size: wgpu::BufferSize::new(queue_bytes),
        })
    };
    let args = make(12, store | wgpu::BufferUsages::INDIRECT);
    let mut encoder = device.create_command_encoder(&Default::default());
    let acceleration = if *hardware {
        Some(match geometry.and_then(|g| g.acceleration.clone()) {
            Some(tlas) => tlas,
            None => acceleration::build(
                device,
                queue,
                &mut encoder,
                w,
                &mut bytes_in,
                order.as_deref().map_or(
                    acceleration::Layout::Camera(&verts, &vertices),
                    acceleration::Layout::Instances,
                ),
                history.and_then(|g| g.acceleration.as_ref()),
            )?,
        })
    } else {
        None
    };
    // Only counters and photon accumulators depend on initial zeroes.
    if reused {
        encoder.clear_buffer(paths, 0, Some(if *wavefront { 32 } else { 16 }));
    }
    // Each compute pass establishes visibility for the following stage.
    let mut dispatch = |encoder: &mut wgpu::CommandEncoder,
                        stage: usize,
                        bindings: &[(u32, &wgpu::Buffer)],
                        x: u32,
                        y: u32| {
        // Stage 16 uses the same shader with a suffix binding.
        let tail = stage == 16;
        let stage = if tail { 5 } else { stage };
        let pipeline = &pipelines[stage];
        let mut entries: Vec<_> = bindings
            .iter()
            .map(|&(binding, b)| match (binding, acceleration.as_ref()) {
                (16, _) => wgpu::BindGroupEntry {
                    binding,
                    resource: frontier(),
                },
                (13, _) if tail => wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: b,
                        offset: prefix_bytes,
                        size: None,
                    }),
                },
                (1, Some(tlas)) => wgpu::BindGroupEntry {
                    binding: 17,
                    resource: tlas.tlas.as_binding(),
                },
                _ => wgpu::BindGroupEntry {
                    binding,
                    resource: b.as_entire_binding(),
                },
            })
            .collect();
        if let Some(stats) = &ray_stats
            && matches!(stage, 0 | 1 | 2 | 7 | 10)
        {
            entries.push(wgpu::BindGroupEntry {
                binding: 18,
                resource: stats.as_entire_binding(),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let first = stages.len() as u32 * 2;
        stages.push(stage);
        if stage == 10 {
            let control = |n: usize, inputs: &[(u32, &wgpu::Buffer)]| {
                let entries = inputs
                    .iter()
                    .map(|&(binding, buffer)| wgpu::BindGroupEntry {
                        binding,
                        resource: if binding == 16 {
                            frontier()
                        } else {
                            buffer.as_entire_binding()
                        },
                    })
                    .collect::<Vec<_>>();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(STAGES[n]),
                    layout: &pipelines[n].get_bind_group_layout(0),
                    entries: &entries,
                })
            };
            let begin = control(8, &[(0, &cfg), (15, &args), (16, paths)]);
            let advance = control(9, &[(15, &args), (16, paths)]);
            // Every iteration consumes exactly one bounce. A zero live count
            // turns the remaining indirect dispatches into no-ops without mapping.
            let turns = (samples + if adaptive { 12 } else { 0 }) * (1 + w.opt.bounces);
            let tiles = total.div_ceil(tile);
            let record = |encoder: &mut wgpu::CommandEncoder,
                          n: usize,
                          bg: &wgpu::BindGroup,
                          start: bool,
                          end: bool| {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(STAGES[n]),
                    timestamp_writes: queries.as_ref().filter(|_| start || end).map(|q| {
                        wgpu::ComputePassTimestampWrites {
                            query_set: q,
                            beginning_of_pass_write_index: start.then_some(first),
                            end_of_pass_write_index: end.then_some(first + 1),
                        }
                    }),
                });
                pass.set_pipeline(&pipelines[n]);
                pass.set_bind_group(0, bg, &[]);
                if n == 10 {
                    pass.dispatch_workgroups_indirect(&args, 0);
                } else {
                    pass.dispatch_workgroups(1, 1, 1);
                }
            };
            for t in 0..tiles {
                if t > 0 {
                    // Queue order carries the frontier counters across tiles.
                    let cmd = std::mem::replace(
                        encoder,
                        device.create_command_encoder(&Default::default()),
                    );
                    queue.submit([cmd.finish()]);
                }
                record(encoder, 8, &begin, t == 0, false);
                for j in 0..turns {
                    if j != 0 {
                        record(encoder, 9, &advance, false, false);
                    }
                    record(encoder, 10, &group, false, t + 1 == tiles && j + 1 == turns);
                }
            }
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(STAGES[stage]),
            timestamp_writes: queries.as_ref().map(|q| wgpu::ComputePassTimestampWrites {
                query_set: q,
                beginning_of_pass_write_index: Some(first),
                end_of_pass_write_index: Some(first + 1),
            }),
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        if stage == 7 {
            pass.dispatch_workgroups_indirect(&args, 0);
        } else {
            pass.dispatch_workgroups(x, y, 1);
        }
    };
    dispatch(
        &mut encoder,
        if *wavefront { 10 } else { 0 },
        &[
            (0, &cfg),
            (1, &tree),
            (2, &verts),
            (3, &tris),
            (4, &mats),
            (if *wavefront { 16 } else { 5 }, paths),
            (6, result),
            (7, &guide),
        ],
        dims[0],
        dims[1],
    );
    if adaptive && !*wavefront {
        dispatch(&mut encoder, 6, &[(5, paths), (15, &args)], 1, 1);
        dispatch(
            &mut encoder,
            7,
            &[
                (0, &cfg),
                (1, &tree),
                (2, &verts),
                (3, &tris),
                (4, &mats),
                (5, paths),
                (6, result),
                (7, &guide),
            ],
            groups,
            1,
        );
    }
    let mut resident = Resident {
        surfaces: None,
        acceleration: acceleration.clone(),
        pixels: guide,
        vertices: verts,
        bounds: tree.clone(),
        triangles: tris.clone(),
        identity,
        projection: params[1],
    };
    let wait = |index| {
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(std::time::Duration::from_secs(120)),
            })
            .map_err(err)
    };
    if samples == 4 {
        // A seek only needs the preceding pilot buffer. Never read this back.
        // Queue order makes the pilot visible to temporal reprojection.
        queue.submit([encoder.finish()]);
        if std::env::var_os("RVE_CINEMA_STATS").is_some() {
            eprintln!(
                "cinema pilot_upload={bytes_in} readback=0 pilot_result_bytes={}",
                result.size()
            );
        }
        return Ok((Vec::new(), resident));
    }
    // Preserve the adaptive count before any later pass overwrites the queue.
    // This is a device copy into the existing readback, not a host sync.
    encoder.copy_buffer_to_buffer(paths, 0, read, size - 4, 4);
    if svgf {
        dispatch(
            &mut encoder,
            11,
            &[(6, result), (7, &resident.pixels), (13, output)],
            groups,
            1,
        );
    }
    if let Some(old) = &history {
        dispatch(
            &mut encoder,
            1,
            &[
                (0, &cfg),
                (1, &tree),
                (3, &tris),
                (6, result),
                (8, &old.pixels),
                (9, &old.vertices),
                (13, output),
            ],
            groups,
            1,
        );
    }
    let surfaces = cached_surfaces.cloned().unwrap_or_else(|| {
        let radii = upload(bytemuck::cast_slice(&data.diffusion));
        let table = (!data.cdf.is_empty()).then(|| upload(bytemuck::cast_slice(&data.cdf)));
        bytes_in += radii.size() + table.as_ref().map_or(0, wgpu::Buffer::size);
        Arc::new(SurfaceBuffers {
            mats: mats.clone(),
            radii,
            table,
            area,
            direct,
            unlit: w.lights.is_empty(),
        })
    });
    if photons > 0 {
        // Queue entries can be nonzero even on the first use of this buffer.
        encoder.clear_buffer(energy, 0, Some(total * 12));
        let table = surfaces
            .table
            .as_ref()
            .ok_or("missing Cinema photon table")?;
        dispatch(
            &mut encoder,
            2,
            &[
                (0, &cfg),
                (1, &tree),
                (2, &resident.vertices),
                (3, &tris),
                (4, &mats),
                (6, result),
                (10, table),
                (11, energy),
            ],
            photons.div_ceil(64),
            w.lights.len() as u32,
        );
        dispatch(&mut encoder, 3, &[(6, result), (11, energy)], groups, 1);
    }
    if svgf {
        // Alternate independent source and destination lobes. The normal and
        // depth plane is immutable, including when result receives new colors.
        for stage in 12..16 {
            dispatch(
                &mut encoder,
                stage,
                &[(0, &cfg), (6, result), (12, scratch), (13, output)],
                groups,
                1,
            );
        }
    }
    let radii = &surfaces.radii;
    if !direct {
        dispatch(
            &mut encoder,
            4,
            &[(0, &cfg), (6, result), (12, scratch), (14, radii)],
            groups,
            1,
        );
    }
    let vertical = [
        (0, &cfg),
        (6, result),
        (12, scratch),
        (13, output),
        (14, radii),
    ];
    let submit = |cmd: wgpu::CommandEncoder, buffer: &wgpu::Buffer| {
        let index = queue.submit([cmd.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        move || -> Result<(), String> {
            wait(index)?;
            rx.recv().map_err(err)?.map_err(err)
        }
    };
    let prepared = started.elapsed();
    let first = pool.prefix.as_ref().map(|prefix| {
        dispatch(&mut encoder, 5, &vertical, split, 1);
        encoder.copy_buffer_to_buffer(output, 0, prefix, 0, prefix_bytes);
        let first = std::mem::replace(
            &mut encoder,
            device.create_command_encoder(&Default::default()),
        );
        submit(first, prefix)
    });
    dispatch(
        &mut encoder,
        if split > 0 { 16 } else { 5 },
        &vertical,
        groups - split,
        1,
    );
    if let Some(q) = queries {
        let resolve = make(256, wgpu::BufferUsages::QUERY_RESOLVE | copy);
        encoder.resolve_query_set(&q, 0..2 * stages.len() as u32, &resolve, 0);
        encoder.copy_buffer_to_buffer(&resolve, 0, read, size + 4, stages.len() as u64 * 16);
    }
    encoder.copy_buffer_to_buffer(output, prefix_bytes, read, 0, size - 4);
    if let Some(stats) = &ray_stats {
        encoder.copy_buffer_to_buffer(stats, 0, read, read.size() - stats_size, stats_size);
    }
    let last = submit(encoder, read);
    let submitted = started.elapsed();
    let mut frame = Vec::<[f32; 4]>::with_capacity(len);
    if let (Some(ready), Some(prefix)) = (first, pool.prefix.as_ref()) {
        ready()?;
        let data = prefix.slice(..).get_mapped_range().map_err(err)?;
        frame.extend_from_slice(bytemuck::cast_slice(&data));
        drop(data);
        prefix.unmap();
    }
    last()?;
    let data = read.slice(..).get_mapped_range().map_err(err)?;
    let mapped = started.elapsed();
    if counters {
        let v: &[u32] = bytemuck::cast_slice(&data[data.len() - 128..]);
        eprintln!(
            "cinema ray_sample=1/256 order=primary,secondary,shadow,temporal,photon queries={:?} candidates={:?} hits={:?} depth={:?} diffuse_metal_glass={:?} overflow={}",
            &v[..5],
            &v[5..10],
            &v[10..15],
            &v[15..23],
            &v[23..26],
            v[31]
        );
    }
    if profile && !counters {
        let stamps: &[u64] = bytemuck::cast_slice(&data[size as usize + 4..]);
        for (k, stage) in stages.iter().enumerate() {
            let ticks = stamps[k * 2 + 1].saturating_sub(stamps[k * 2]);
            eprintln!(
                "cinema stage={} gpu_ms={:.3}",
                STAGES[*stage],
                ticks as f64 * queue.get_timestamp_period() as f64 / 1e6
            );
        }
    }
    let (colors, extra) = data[..size as usize].split_at(size as usize - 4);
    frame.extend_from_slice(bytemuck::cast_slice(colors));
    if !super::super::radiance::valid(&frame, true) {
        return Err("invalid GPU cinema radiance".into());
    }
    let count = total * 16 + 12 * u32::from_ne_bytes(extra.try_into().map_err(err)?) as u64;
    let retained_bytes = |g: &Resident| {
        g.pixels.size()
            + g.vertices.size()
            + g.bounds.size()
            + g.triangles.size()
            + g.surfaces.as_ref().map_or(0, |s| s.bytes())
    };
    let retained = history.map_or(0, retained_bytes) + shared.map_or(0, retained_bytes);
    let bytes = bytes_in
        + retained
        + total * (48 + 48 + 16)
        + prefix_bytes
        + read.size()
        + stats_size
        + scratch.size()
        + args.size()
        + if profile { 256 } else { 0 };
    TRANSFERS.with(|v| {
        let (n, peak) = v.get();
        v.set((n + 1 + u64::from(split > 0), peak.max(bytes)));
    });
    if !counters && std::env::var_os("RVE_CINEMA_STATS").is_some() {
        eprintln!(
            "cinema shared_scratch={} queue_bytes={queue_bytes} peak_estimate={bytes}",
            scratch.size()
        );
        let size =
            size + stats_size + prefix_bytes + if profile { 16 * stages.len() as u64 } else { 0 };
        eprintln!(
            "cinema reused={reused} geometry_resident={} prepare={prepared:?} submit={:?} wait_map={:?}",
            geometry.is_some(),
            submitted - prepared,
            mapped - submitted
        );
        eprintln!(
            "cinema gpu_paths={count} pixels={len} photons={} upload={bytes_in} readback={size}",
            photons as u64 * w.lights.len() as u64
        );
    }
    let pixels = frame;
    drop(data);
    read.unmap();
    *idle.lock().unwrap() = Some(pool);
    resident.surfaces = Some(surfaces);
    Ok((pixels, resident))
}

#[test]
#[ignore = "requires a native Cinema adapter"]
fn native_surface_reuse_tracks_geometry_light_and_pilot_state() {
    let mut scene = super::tests::fixture();
    scene.objects[0].casts_shadow = true;
    scene.materials[0].pbr = Some(PbrMaterial3d {
        transmission: 0.75,
        ..Default::default()
    });
    let sample = super::tests::sample(&scene);
    let settings = Settings::default();
    let mut world = World::with_history(&sample, &settings, None, true).unwrap();
    let pass = |w: &World<'_>, n, prior: Option<&Resident>| {
        run_pass(w, n, false, prior, false, false, None, w.scene.size()).unwrap()
    };
    world.lights.clear();
    let (_, pilot) = pass(&world, 4, None);
    assert!(pilot.surfaces.is_none());
    let (_, dark) = pass(&world, 16, Some(&pilot));
    assert!(dark.surfaces.as_ref().unwrap().table.is_none());
    world.lights.push(([0., 0., 1.], [1.; 3]));
    let (_, lit) = pass(&world, 16, Some(&dark));
    let buffers = lit.surfaces.as_ref().unwrap();
    assert!(buffers.table.is_some() && buffers.area > 0.);
    // Change only the light. Keep the same prior guide for both runs.
    world.lights[0].1 = [0.5, 0.25, 0.75];
    let (warm, next) = pass(&world, 16, Some(&lit));
    assert!(Arc::ptr_eq(buffers, next.surfaces.as_ref().unwrap()));
    let mut rebuilt = World::with_history(&sample, &settings, None, true).unwrap();
    rebuilt.lights.clone_from(&world.lights);
    let (cold, fresh) = pass(&rebuilt, 16, Some(&lit));
    assert!(!Arc::ptr_eq(buffers, fresh.surfaces.as_ref().unwrap()));
    if let Some(previous) = &lit.acceleration {
        assert!(Arc::ptr_eq(previous, fresh.acceleration.as_ref().unwrap()));
    }
    assert_eq!(tuning::pixel_hash(&warm), tuning::pixel_hash(&cold));
}

#[test]
fn automatic_traversal_preference_and_fallback() {
    // A failed query initialization must not prevent ordinary GPU compute.
    let mut attempts = Vec::new();
    let value = select_engine(true, |rt| {
        attempts.push(rt);
        Ok(rt)
    })
    .unwrap();
    assert!(value);
    assert_eq!(attempts, [true]);
    attempts.clear();
    let value = select_engine(true, |rt| {
        attempts.push(rt);
        if rt {
            Err("unsupported".into())
        } else {
            Ok(rt)
        }
    })
    .unwrap();
    assert!(!value);
    assert_eq!(attempts, [true, false]);
    assert!(!select_engine(false, Ok).unwrap());
    assert_eq!(
        select_engine::<()>(true, |rt| Err(if rt { "query" } else { "compute" }.into()))
            .unwrap_err(),
        "compute"
    );
}

#[test]
#[ignore = "requires native ray queries with RVE_CINEMA_INSTANCES=1"]
fn native_indexed_local_matches_expanded_on_deformation() {
    let engine = checked_native_engine();
    assert!(engine.hardware && engine.instances);
    let settings = Settings::default();
    let mut histories = [None, None];
    let mut previous = None;
    for shift in [0., 0.5, -0.25] {
        let mut hashes = Vec::new();
        // One shared grid, with an odd final face count to exercise padding.
        let mut scene = super::tests::fixture();
        let mut vertices = Vec::new();
        let mut faces = Vec::new();
        let n = 64;
        for y in 0..=n {
            for x in 0..=n {
                let u = x as f64 / n as f64;
                let v = y as f64 / n as f64;
                vertices.push(serde_json::json!({
                    "position":[2.*u-1.+shift*v,2.*v-1.,-3.+shift*u*v],
                    "normal":[0,0,1],"color":[1,1,1,1]
                }));
                if x < n && y < n {
                    let a = y * (n + 1) + x;
                    faces.extend([[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]);
                }
            }
        }
        faces.pop();
        scene.meshes[0].source = serde_json::from_value(serde_json::json!({
            "type":"indexed","vertices":vertices,"triangles":faces
        }))
        .unwrap();
        let state = super::tests::sample(&scene);
        let world = World::with_history(&state, &settings, None, true).unwrap();
        let mut sizes = [0; 2];
        for expanded in [true, false] {
            acceleration::FORCE_FLAT.set(expanded);
            let _ = take_transfers();
            // Give both pipelines their own matching temporal history.
            let history = histories[expanded as usize].as_ref();
            let (pixels, resident) = run_pass(
                &world,
                16,
                false,
                history,
                false,
                false,
                None,
                world.scene.size(),
            )
            .unwrap();
            sizes[expanded as usize] = take_transfers().1;
            assert!(pixels.windows(2).any(|p| p[0] != p[1]));
            hashes.push(tuning::pixel_hash(&pixels));
            histories[expanded as usize] = Some(resident);
        }
        acceleration::FORCE_FLAT.set(false);
        // 8191 triangles and all 65 × 65 vertices still referenced.
        let expected = 8191 * 36 - (65 * 65 * 12 + (8191usize * 6).next_multiple_of(4));
        assert_eq!(sizes[1] - sizes[0], expected as u64);
        assert_eq!(hashes[0], hashes[1]);
        assert_ne!(previous.as_ref(), Some(&hashes[0]));
        previous = hashes.pop();
    }
}

#[test]
#[ignore = "requires native instanced ray queries"]
fn native_shadow_instance_mask_matches_leaf_and_invalidates_tlas() {
    assert!(checked_native_engine().instances);
    let mut scene = super::tests::fixture();
    // Cover enough receiver pixels for the 1/256 diagnostic probe.
    scene.width = 256;
    scene.height = 256;
    scene.meshes[0].source = MeshSource3d::Box { size: [1.; 3] };
    scene.objects[0].transform.translation = [0., 0., -3.];
    let mut wall = scene.objects[0].clone();
    wall.id = "receiver".into();
    wall.transform.translation = [0., 0., -4.];
    wall.transform.scale = [5., 5., 0.1];
    wall.receives_shadow = true;
    wall.casts_shadow = false;
    scene.objects.push(wall);
    let settings = Settings::default();
    let mut prior: Option<Resident> = None;
    let mut last = None;
    for casts in [false, true, false] {
        scene.objects[0].casts_shadow = casts;
        let state = super::tests::sample(&scene);
        let mut world = World::with_history(&state, &settings, None, true).unwrap();
        world.lights.push(([0.6, 0., 0.8], [1.; 3]));
        // Match histories exactly. Only the shadow traversal mask differs.
        let pass = |leaf| {
            acceleration::LEAF_ONLY.set(leaf);
            if engine().as_ref().unwrap().diagnostic.is_some() {
                // Inspect sampled candidate counts without feeding diagnostic
                // pixels into the parity comparison or history.
                eprintln!("shadow probe casts={casts} leaf_only={leaf}");
                run_pass(
                    &world,
                    16,
                    false,
                    prior.as_ref(),
                    false,
                    true,
                    None,
                    world.scene.size(),
                )
                .unwrap();
            }
            run_pass(
                &world,
                16,
                false,
                prior.as_ref(),
                false,
                false,
                None,
                world.scene.size(),
            )
            .unwrap()
        };
        let (reference, _) = pass(true);
        let (pixels, next) = pass(false);
        assert_eq!(tuning::pixel_hash(&reference), tuning::pixel_hash(&pixels));
        if let Some(old) = &prior {
            assert!(!Arc::ptr_eq(
                old.acceleration.as_ref().unwrap(),
                next.acceleration.as_ref().unwrap()
            ));
        }
        let hash = tuning::pixel_hash(&pixels);
        assert_ne!(last, Some(hash));
        last = Some(hash);
        prior = Some(next);
    }
}
