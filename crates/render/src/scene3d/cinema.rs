//! Native Cinema transport. The f64 path remains the reference.
#[cfg(feature = "gpu")]
mod acceleration;
#[cfg(feature = "gpu")]
mod compute;
#[cfg(feature = "gpu")]
mod kernel;
#[cfg(feature = "gpu")]
pub use compute::enable_ray_queries;
use std::sync::Arc;
// Share the queue layout between admission and actual device allocation.
const WAVE_STRIDE: u64 = 160;
const WAVE_HEADER: u64 = 32;
const WAVE_CAP: u64 = if cfg!(test) { 2048 } else { 131072 };
// Freeze the independent kernel choices together for cache identity.
fn kernel_flags() -> u8 {
    static MASK: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MASK.get_or_init(|| {
        let on = |name: &str, value: &str| u8::from(std::env::var(name).as_deref() == Ok(value));
        let wave = on("RVE_CINEMA_WAVEFRONT", "1");
        on("RVE_CINEMA_BVH", "8")
            | (wave << 1)
            | (on("RVE_CINEMA_SVGF", "1") << 2)
            | (on("RVE_CINEMA_STRATIFIED", "1") << 3)
            | (on("RVE_CINEMA_RESTIR", "1") << 4)
            | ((on("RVE_CINEMA_GUIDING", "1") & (1 - wave)) << 5)
            | (on("RVE_CINEMA_HISTORY", "1") << 6)
    })
}
// Count both the current and prior CPU trees. Each binary leaf covers
// at least one triangle, so internal node count is bounded by triangles.
pub(crate) fn acceleration_bytes(gpu: bool, pixels: u64, triangles: u64) -> u64 {
    if gpu {
        if kernel_flags() & 2 != 0 {
            pixels.min(WAVE_CAP) * WAVE_STRIDE + WAVE_HEADER
        } else {
            0
        }
    } else {
        2 * (triangles * size_of::<wide::Branch>() as u64).min(32 << 20)
    }
}
/// Separate GPU receipts and disk frames from reference transport.
pub fn cache_tag() -> &'static str {
    static MODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MODE.get_or_init(|| {
        let mode = match std::env::var("RVE_CINEMA_GPU").as_deref() {
            Ok("1") => "adaptive",
            Ok("fixed") => "fixed",
            Ok("0" | "cpu") => return "cinema-linear-v2".into(),
            #[cfg(feature = "gpu")]
            _ if compute::available() => "auto",
            _ => return "cinema-linear-v2".into(),
        };
        let version = if kernel_flags() >= 16 { 7 } else { 6 };
        let tag = format!("cinema-{mode}-v{version}-{:x}", kernel_flags());
        #[cfg(feature = "gpu")]
        if compute::hardware() {
            return if compute::instanced() {
                format!("{tag}-rt3i")
            } else {
                format!("{tag}-rt3")
            };
        }
        tag
    })
}
#[cfg(feature = "gpu")]
pub(crate) fn adapter_info() -> Option<&'static str> {
    // Explicit CPU mode must never initialize an adapter for metadata.
    if cache_tag() == "cinema-linear-v2" {
        return None;
    }
    compute::adapter_info()
}
// Retain only one compact viewport. A full source digest and exact shutter clock
// guard reuse across edits, unrelated exports, arbitrary seeks and camera changes.
thread_local! {
    // Count actual transfers per render thread, including a cold history miss.
    static TRANSFERS: std::cell::Cell<(u64,u64)> = const {std::cell::Cell::new((0,0))};
}
pub(crate) fn take_transfers() -> (u64, u64) {
    TRANSFERS.with(|v| v.take())
}
enum Saved {
    Cpu(Vec<Pixel>),
    #[cfg(feature = "gpu")]
    Gpu(compute::Resident),
}
type Guide = Option<Saved>;
// Explicit compute requests stay strict. Auto decides per viewport and preserves
// the optical model when the active material or camera needs CPU transport.
pub(crate) fn uses_gpu(_scene: &EvaluatedSceneState3d<'_>) -> bool {
    match cache_tag() {
        "cinema-linear-v2" => false,
        #[cfg(feature = "gpu")]
        tag if tag.starts_with("cinema-auto-") => compute::supports(_scene),
        _ => true,
    }
}
pub(crate) struct History {
    key: blake3::Hash,
    sample: rve_core::FrameSample,
    tree: Arc<Bvh>,
    guide: Guide,
}

fn key(scene: &EvaluatedSceneState3d<'_>) -> Result<blake3::Hash, String> {
    use std::io::{BufWriter, Write};
    let mut hash = blake3::Hasher::new();
    // Batch tiny JSON fragments without materializing an entire mesh document.
    {
        let mut writer = BufWriter::new(&mut hash);
        serde_json::to_writer(&mut writer, &(scene.source(), scene.duration())).map_err(err)?;
        writer.flush().map_err(err)?;
    }
    Ok(hash.finalize())
}
mod partition;
mod photons;
mod skin;
mod temporal;
mod wide;
use super::{
    environment::LinearLatLong,
    mesh::{generate_animated_skinned_mesh, generate_mesh},
    transform::ObjectTransform3d,
};
use rve_core::math3d::Vec3;
use rve_scene::{scene3d::*, scene3d_eval::EvaluatedSceneState3d};
use std::f64::consts::{PI, TAU};
type V = [f64; 3];
const ZERO: V = [0.; 3];
fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn mul(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] * b[i])
}
fn scale(a: V, t: f64) -> V {
    a.map(|x| x * t)
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(v: V) -> V {
    scale(v, 1. / dot(v, v).sqrt().max(1e-24))
}
fn rgb(c: [f32; 4]) -> V {
    std::array::from_fn(|i| crate::srgb_to_linear(c[i]) as f64)
}
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        // SplitMix streams indexed by pixel, independent of worker scheduling.
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((x ^ (x >> 31)) >> 11) as f64 / 9007199254740992.
    }
    fn disk(&mut self, n: V) -> V {
        self.sample_disk(Self::disk_axes(n))
    }
    fn disk_axes(n: V) -> [V; 2] {
        let u = unit(cross(
            n,
            if n[0].abs() < 0.8 {
                [1., 0., 0.]
            } else {
                [0., 1., 0.]
            },
        ));
        [u, cross(n, u)]
    }
    fn sample_disk(&mut self, [u, v]: [V; 2]) -> V {
        let (s, c) = (self.next() * TAU).sin_cos();
        scale(add(scale(u, c), scale(v, s)), self.next().sqrt())
    }
}
#[derive(Clone, Copy)]
struct Vertex {
    p: V,
    n: V,
    base: V,
    local: V,
}
struct Tri {
    ids: [usize; 3],
    object: usize,
    back: bool,
    shadow: bool,
}
struct Node {
    axis: usize,
    lo: V,
    hi: V,
    start: usize,
    len: usize,
    left: usize,
    right: usize,
}
#[derive(Default)]
struct Bvh {
    v: Vec<Vertex>,
    t: Vec<Tri>,
    nodes: Vec<Node>,
    wide: Vec<wide::Branch>,
    edges: Vec<[V; 3]>,
}
#[derive(Clone, Copy)]
struct Ray {
    o: V,
    d: V,
}
#[derive(Clone, Copy)]
struct Hit {
    index: usize,
    t: f64,
    w: V,
}
// Compute independent slab intervals so LLVM can vectorize pairs on ARM64
// and x86-64. Parallel rays retain inclusive bounds even on a slab face.
#[inline(always)]
fn intersects(node: &Node, r: Ray, inv: V, min: f64, max: f64) -> bool {
    let lo = mul(sub(node.lo, r.o), inv);
    let hi = mul(sub(node.hi, r.o), inv);
    if inv.iter().all(|v| v.is_finite()) {
        let near: V = std::array::from_fn(|i| if inv[i] < 0. { hi[i] } else { lo[i] });
        let far: V = std::array::from_fn(|i| if inv[i] < 0. { lo[i] } else { hi[i] });
        return near[0].max(near[1]).max(near[2]).max(min)
            <= far[0].min(far[1]).min(far[2]).min(max);
    }
    let (mut a, mut b) = (min, max);
    for k in 0..3 {
        if r.d[k] == 0. {
            if r.o[k] < node.lo[k] || r.o[k] > node.hi[k] {
                return false;
            }
        } else {
            a = a.max(lo[k].min(hi[k]));
            b = b.min(lo[k].max(hi[k]));
            if a > b {
                return false;
            }
        }
    }
    true
}
impl Bvh {
    fn build(&mut self, start: usize, len: usize, depth: usize) -> usize {
        let id = self.nodes.len();
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for tri in &self.t[start..start + len] {
            for i in tri.ids {
                let p = self.v[i].p;
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        self.nodes.push(Node {
            axis: 0,
            lo,
            hi,
            start,
            len,
            left: 0,
            right: 0,
        });
        if len > 5 {
            let (m, axis) =
                partition::split(&self.v, &mut self.t[start..start + len], lo, hi, depth);
            self.nodes[id].axis = axis;
            self.nodes[id].left = self.build(start, m, depth + 1);
            self.nodes[id].right = self.build(start + m, len - m, depth + 1);
        }
        id
    }
    fn trace(&self, r: Ray, min: f64, max: f64, shadow: bool) -> Option<Hit> {
        let mut hit = Hit {
            index: usize::MAX,
            t: max,
            w: ZERO,
        };
        self.visit(
            0,
            r,
            r.d.map(f64::recip),
            min,
            shadow,
            None,
            false,
            &mut hit,
        );
        (hit.index != usize::MAX).then_some(hit)
    }
    fn blocked(&self, r: Ray, min: f64) -> bool {
        let mut hit = Hit {
            index: usize::MAX,
            t: f64::INFINITY,
            w: ZERO,
        };
        self.visit(0, r, r.d.map(f64::recip), min, true, None, true, &mut hit);
        hit.index != usize::MAX
    }
    #[allow(clippy::too_many_arguments)]
    fn binary(
        &self,
        id: usize,
        r: Ray,
        inv: V,
        min: f64,
        shadow: bool,
        inside: Option<usize>,
        any: bool,
        h: &mut Hit,
    ) {
        let node = &self.nodes[id];
        if !intersects(node, r, inv, min, h.t) {
            return;
        }
        if node.left != 0 {
            let (first, second) = if r.d[node.axis] < 0. {
                (node.right, node.left)
            } else {
                (node.left, node.right)
            };
            self.binary(first, r, inv, min, shadow, inside, any, h);
            if !any || h.index == usize::MAX {
                self.binary(second, r, inv, min, shadow, inside, any, h);
            }
            return;
        }
        self.leaf(
            node.start..node.start + node.len,
            r,
            min,
            shadow,
            inside,
            any,
            h,
        );
    }
    #[allow(clippy::too_many_arguments)]
    fn leaf(
        &self,
        indices: std::ops::Range<usize>,
        r: Ray,
        min: f64,
        shadow: bool,
        inside: Option<usize>,
        any: bool,
        h: &mut Hit,
    ) {
        for index in indices {
            let tri = &self.t[index];
            if shadow && !tri.shadow || inside.is_some_and(|id| id != tri.object) {
                continue;
            }
            let [p, e, f] = self.edges.get(index).copied().unwrap_or_else(|| {
                let [p, q, z] = tri.ids.map(|i| self.v[i].p);
                [p, sub(q, p), sub(z, p)]
            });
            let v = cross(r.d, f);
            let det = dot(e, v);
            if det == 0. || (tri.back && det < 0. && !shadow && inside.is_none()) {
                continue;
            }
            let s = sub(r.o, p);
            let u = dot(s, v) / det;
            if !(0.0..=1.).contains(&u) {
                continue;
            }
            let c = cross(s, e);
            let w = dot(r.d, c) / det;
            if w < 0. || u + w > 1. {
                continue;
            }
            let t = dot(f, c) / det;
            if t >= min && t < h.t {
                *h = Hit {
                    index,
                    t,
                    w: [1. - u - w, u, w],
                };
                if any {
                    return;
                }
            }
        }
    }
}
/// Linear RGB diffusion lengths in world units and object-space micro relief.
#[derive(Clone, Debug)]
pub struct Surface {
    pub material: String,
    pub radius: V,
    pub frequency: f64,
    pub strength: f64,
}
/// Two-sided rectangular softbox in world coordinates, with two half-extent vectors.
#[derive(Clone, Copy, Debug)]
pub struct Softbox {
    pub center: V,
    pub u: V,
    pub v: V,
    pub radiance: V,
}
pub struct Settings<'a> {
    pub samples: u32,
    pub bounces: u32,
    pub seed: u64,
    pub spread: f64,
    pub exposure: f64,
    pub fog: f64,
    pub fog_rgb: V,
    pub denoise: bool,
    pub temporal: bool,
    pub caustics: bool,
    pub environment: Option<&'a LinearLatLong>,
    pub surfaces: Vec<Surface>,
    pub panels: Vec<Softbox>,
}
impl Default for Settings<'_> {
    fn default() -> Self {
        Self {
            samples: 8,
            bounces: 2,
            seed: 42,
            spread: 0.12,
            exposure: 1.,
            fog: 0.,
            fog_rgb: [0.5; 3],
            denoise: true,
            temporal: true,
            caustics: true,
            environment: None,
            surfaces: vec![],
            panels: vec![],
        }
    }
}
#[derive(Default, Clone, Copy)]
struct Pixel {
    diff: V,
    rest: V,
    z: f64,
    n: V,
    group: usize,
}
struct World<'a> {
    half_fov_tan: f64,
    light_axes: Vec<[V; 2]>,
    bump_basis: Vec<[V; 3]>,
    tree: Arc<Bvh>,
    guide: Guide,
    lights: Vec<(V, V)>,
    panels: Vec<Softbox>,
    scene: &'a EvaluatedSceneState3d<'a>,
    opt: &'a Settings<'a>,
    profiles: Vec<Option<&'a Surface>>,
}
fn err(e: impl std::fmt::Debug) -> String {
    format!("{e:?}")
}
impl<'a> World<'a> {
    #[cfg(test)]
    fn new(scene: &'a EvaluatedSceneState3d<'a>, opt: &'a Settings<'a>) -> Result<Self, String> {
        Self::with_history(scene, opt, None, false)
    }
    fn with_history(
        scene: &'a EvaluatedSceneState3d<'a>,
        opt: &'a Settings<'a>,
        cached: Option<(Arc<Bvh>, Guide)>,
        gpu: bool,
    ) -> Result<Self, String> {
        let src = scene.source();
        let camera = scene.camera();
        let limits = SourceLimits3d::default();
        let mut tree = Bvh::default();
        let [w, h] = scene.size();
        if !(1..=4096).contains(&opt.samples)
            || opt.bounces > 12
            || u64::from(w) * u64::from(h) > 4_194_304
            || !(0.0..=1.).contains(&opt.spread)
            || !(0.0..=1e4).contains(&opt.fog)
            || !(0.0..=1e4).contains(&opt.exposure)
            || opt.panels.len() > 16
            || opt.fog_rgb.iter().any(|x| !(0.0..=1e4).contains(x))
        {
            return Err("cinema settings out of range".into());
        }
        if scene.clear_rgba()[3] != 1.
            || src.environment_asset.is_some() && opt.environment.is_none()
        {
            return Err("need opaque viewport and explicit HDR for scene environment".into());
        }
        let mut profiles = vec![None; src.materials.len()];
        for s in &opt.surfaces {
            let i = src
                .materials
                .iter()
                .position(|m| m.id == s.material)
                .ok_or_else(|| format!("unknown material {}", s.material))?;
            if profiles[i].is_some()
                || s.radius.iter().any(|r| !(0.0..=1e4).contains(r))
                || !(0.0..=1e6).contains(&s.frequency)
                || !(0.0..=1.).contains(&s.strength)
            {
                return Err("duplicate or invalid surface".into());
            }
            profiles[i] = Some(s);
        }
        let (tree, _guide) = if let Some(c) = cached {
            c
        } else {
            for (oi, o) in scene.objects().iter().enumerate() {
                let m = &src.materials[o.material_index];
                let dielectric = matches!(m.alpha, AlphaMode3d::Blend {})
                    && m.base_rgba[3] == 1.
                    && m.pbr.is_some_and(|x| x.transmission > 0.);
                if !matches!(m.alpha, AlphaMode3d::Opaque {}) && !dielectric {
                    return Err(format!("cinema requires opaque alpha mode for {}", m.id));
                }
                let source = &src.meshes[o.mesh_index].source;
                let mesh = match source {
                    MeshSource3d::SkinnedIndexed { skin, .. } => generate_animated_skinned_mesh(
                        source,
                        skin,
                        scene.sample(),
                        scene.duration(),
                        &limits,
                        64 << 20,
                        "cinema",
                    ),
                    _ => generate_mesh(source, &limits, 64 << 20, "cinema"),
                }
                .map_err(err)?;
                let xf = ObjectTransform3d::new(camera, *o, None, [w, h]).map_err(err)?;
                let offset = tree.v.len();
                if offset + mesh.vertices().len() > 500_000
                    || tree.t.len() + mesh.triangles().len() > 500_000
                {
                    return Err("cinema geometry budget".into());
                }
                for &v in mesh.vertices() {
                    let t = xf.transform_vertex(v).map_err(err)?;
                    tree.v.push(Vertex {
                        p: t.view_position,
                        n: t.view_normal,
                        local: v.position,
                        base: mul(rgb(t.color), rgb(m.base_rgba)),
                    });
                }
                for tri in mesh.triangles() {
                    let mut ids = tri.map(|i| i as usize + offset);
                    if xf.winding_reversed() {
                        ids.swap(1, 2);
                    }
                    tree.t.push(Tri {
                        ids,
                        object: oi,
                        // Dielectric exit faces must remain visible from inside a closed solid.
                        back: matches!(m.cull, CullMode3d::Back)
                            && !m.pbr.is_some_and(|p| p.transmission > 0.),
                        shadow: o.casts_shadow,
                    })
                }
            }
            let len = tree.t.len();
            tree.build(0, len, 0);
            if !gpu {
                tree.prepare_wide();
            }
            // Bound the optional CPU leaf cache to 7.2 MB per tree. Keep f64
            // edges and the exact scalar arithmetic for larger scenes.
            if len <= 100_000 && !gpu {
                tree.edges = tree
                    .t
                    .iter()
                    .map(|tri| {
                        let [p, q, z] = tri.ids.map(|i| tree.v[i].p);
                        [p, sub(q, p), sub(z, p)]
                    })
                    .collect();
            }
            (Arc::new(tree), None)
        };
        let inv = camera.pose.rotation.inverse().map_err(err)?;
        let rotate = |v| {
            Ok::<_, String>(
                inv.rotate(Vec3::new(v).map_err(err)?)
                    .map_err(err)?
                    .to_array(),
            )
        };
        let mut lights = vec![];
        for l in scene.lights() {
            if l.emitter.is_some() {
                return Err("use directional lights or panels".into());
            }
            lights.push((
                rotate(l.direction)?,
                scale(l.linear_rgb.map(f64::from), l.intensity),
            ))
        }
        let mut panels = vec![];
        for p in &opt.panels {
            let a = cross(p.u, p.v);
            if !(1e-20..=1e20).contains(&dot(a, a))
                || p.radiance.iter().any(|x| !(0.0..=1e6).contains(x))
            {
                return Err("invalid softbox".into());
            }
            panels.push(Softbox {
                center: rotate(sub(p.center, camera.pose.translation))?,
                u: rotate(p.u)?,
                v: rotate(p.v)?,
                radiance: p.radiance,
            });
        }
        // Rotate a basis once per object instead of rebuilding two matrices per shading hit.
        let mut bump_basis = Vec::with_capacity(scene.objects().len());
        for obj in scene.objects() {
            let basis = obj.transform.pose.rotation.rotation_matrix().to_columns();
            let axis = |i: usize| rotate([basis[i], basis[i + 1], basis[i + 2]]);
            bump_basis.push([axis(0)?, axis(4)?, axis(8)?]);
        }
        Ok(Self {
            // Both the lens and diffusion footprint reuse the same camera.
            half_fov_tan: match camera.projection {
                Projection3d::Perspective {
                    vertical_fov_degrees,
                } => (vertical_fov_degrees.to_radians() * 0.5).tan(),
                Projection3d::Orthographic { .. } => 0.,
            },
            // Camera-space directional lights are invariant throughout the frame.
            light_axes: if gpu {
                Vec::new()
            } else {
                lights.iter().map(|(dir, _)| Rng::disk_axes(*dir)).collect()
            },
            bump_basis,
            guide: _guide,
            scene,
            opt,
            tree,
            lights,
            profiles,
            panels,
        })
    }
    fn primary(&self, x: f64, y: f64, rng: &mut Rng) -> Ray {
        let [w, h] = self.scene.size().map(f64::from);
        let xy = [(x - 0.5 * w) / h, 0.5 - y / h, 0.];
        let mut ray = match self.scene.camera().projection {
            Projection3d::Perspective { .. } => Ray {
                o: ZERO,
                d: add(scale(xy, 2. * self.half_fov_tan), [0., 0., -1.]),
            },
            Projection3d::Orthographic { vertical_span: s } => Ray {
                o: scale(xy, s),
                d: [0., 0., -1.],
            },
        };
        if let Some(lens) = self.scene.effective_lens() {
            let delta = scale(rng.disk([0., 0., 1.]), lens.aperture_radius);
            ray.o = add(ray.o, delta);
            ray.d = sub(ray.d, scale(delta, 1. / lens.focus_distance));
        }
        ray.d = unit(ray.d);
        ray
    }
    // With forward caustics active any blocker ends a directional next-event query.
    fn visibility(&self, ray: Ray, eps: f64, far: f64) -> V {
        if self.opt.caustics && self.opt.bounces > 0 && far.is_infinite() && !self.lights.is_empty()
        {
            return if self.tree.blocked(ray, eps) {
                ZERO
            } else {
                [1.; 3]
            };
        }
        let mut from = eps;
        let mut flux = [1.; 3];
        let mut absorption = ZERO;
        for _ in 0..24 {
            let Some(hit) = self.tree.trace(ray, from, far, true) else {
                return if far.is_finite() {
                    mul(flux, beer(absorption, (far - from).max(0.)))
                } else {
                    flux
                };
            };
            let tri = &self.tree.t[hit.index];
            let m = &self.scene.source().materials[self.scene.objects()[tri.object].material_index];
            let Some(p) = m.pbr else { return ZERO };
            if p.transmission == 0. || p.metallic == 1. {
                return ZERO;
            }
            let [a, b, c] = tri.ids.map(|i| self.tree.v[i].p);
            let n = unit(cross(sub(b, a), sub(c, a)));
            let entering = dot(n, ray.d) < 0.;
            let eta = p.ior as f64;
            let Some((_, f)) = interface(
                scale(ray.d, -1.),
                if entering { n } else { scale(n, -1.) },
                if entering { 1. / eta } else { eta },
            ) else {
                return ZERO;
            };
            flux = scale(
                mul(flux, beer(absorption, hit.t - from)),
                (1. - f) * f64::from(p.transmission * (1. - p.metallic)),
            );
            absorption = if entering {
                add(absorption, p.absorption_rgb.map(f64::from))
            } else {
                sub(absorption, p.absorption_rgb.map(f64::from)).map(|v| v.max(0.))
            };
            from = hit.t + eps;
        }
        ZERO
    }
    fn path(&self, mut ray: Ray, rng: &mut Rng) -> Pixel {
        let cam = self.scene.camera();
        let mut out = Pixel::default();
        let mut weight = [1.; 3];
        let mut diffuse = false;
        let mut eps = 1e-6;
        // At most one boundary per bounce. Store the active media without a per-ray allocation.
        // A borrowed material keeps the exact source coefficients. Air needs
        // no exponentials and has an index of refraction of exactly one.
        let mut media: [Option<&PbrMaterial3d>; 13] = [None; 13];
        let mut level = 0;
        for depth in 0..=self.opt.bounces {
            let (min, max) = if depth == 0 {
                (cam.near / -ray.d[2], cam.far / -ray.d[2])
            } else {
                (eps, f64::INFINITY)
            };
            let channel = if diffuse {
                &mut out.diff
            } else {
                &mut out.rest
            };
            let intersection = self.tree.trace(ray, min, max, false);
            if self.opt.fog > 0. {
                // Sample a collision conditional on scattering before the next surface.
                // The camera far plane bounds the medium on escaping rays.
                let length = intersection.map_or(if depth == 0 { max } else { cam.far }, |h| h.t);
                let mass = -(-length * self.opt.fog).exp_m1();
                let distance = -(-rng.next() * mass).ln_1p() / self.opt.fog;
                let o = add(ray.o, scale(ray.d, distance));
                let mut source = self.opt.fog_rgb;
                for &(d, power) in &self.lights {
                    if !self.tree.blocked(Ray { o, d }, eps) {
                        source = add(source, scale(mul(self.opt.fog_rgb, power), 1. / (4. * PI)));
                    }
                }
                *channel = add(*channel, scale(mul(weight, source), mass));
                weight = scale(weight, 1. - mass);
            }
            let Some(hit) = intersection else {
                let bg = if let Some(env) = self.opt.environment {
                    let world = cam
                        .pose
                        .rotation
                        .rotate(Vec3::new(ray.d).unwrap())
                        .unwrap()
                        .to_array();
                    env.sample_direction(world)
                        .expect("unit direction")
                        .map(f64::from)
                } else if depth == 0 {
                    rgb(self.scene.clear_rgba())
                } else {
                    self.scene.ambient_rgb().map(f64::from)
                };
                *channel = add(*channel, mul(weight, bg));
                break;
            };
            let tri = &self.tree.t[hit.index];
            if let Some(medium) = media[level] {
                weight = mul(weight, beer(medium.absorption_rgb.map(f64::from), hit.t));
            }
            let obj = self.scene.objects()[tri.object];
            let m = &self.scene.source().materials[obj.material_index];
            let vertices = tri.ids.map(|i| self.tree.v[i]);
            let interp = |f: fn(Vertex) -> V| {
                (0..3).fold(ZERO, |v, i| add(v, scale(f(vertices[i]), hit.w[i])))
            };
            let base = interp(|v| v.base);
            let p = add(ray.o, scale(ray.d, hit.t));
            let eye = scale(ray.d, -1.);
            let [a, b, c] = vertices.map(|v| v.p);
            let mut g = unit(cross(sub(b, a), sub(c, a)));
            let entering = dot(g, eye) >= 0.;
            if dot(g, eye) < 0. {
                g = scale(g, -1.)
            }
            let mut n = unit(interp(|v| v.n));
            if dot(n, g) < 0. {
                n = scale(n, -1.)
            }
            if dot(n, eye) <= 0. {
                n = g
            }
            if depth == 0 {
                out.n = n;
                out.z = -p[2];
                out.group = tri.object + 1;
            }
            let (metal, rough, f0, emission, freq, amp) = if let Some(t) = m.pbr {
                let eta = t.ior as f64;
                (
                    t.metallic as f64,
                    t.roughness as f64,
                    [((eta - 1.) / (eta + 1.)).powi(2); 3],
                    t.emissive_rgb.map(f64::from),
                    t.bump_scale as f64,
                    t.bump_strength as f64,
                )
            } else {
                (
                    0.,
                    (2. / (m.shininess + 2.)).powf(0.25),
                    m.specular_rgb.map(f64::from),
                    ZERO,
                    0.,
                    0.,
                )
            };
            let (freq, amp) = self.profiles[obj.material_index]
                .map_or((freq, amp), |s| (s.frequency, s.strength));
            if amp > 0. {
                // Object-space relief follows rotation instead of swimming across the image.
                let [x, y, z] = scale(interp(|v| v.local), freq * TAU);
                let slope = [
                    (x + y.sin()).cos(),
                    (y + z.sin()).cos(),
                    (z + x.sin()).cos(),
                ];
                let [u, v, w] = self.bump_basis[tri.object];
                let bump = add(
                    add(scale(u, slope[0]), scale(v, slope[1])),
                    scale(w, slope[2]),
                );
                let bumped = unit(add(n, scale(sub(bump, scale(n, dot(n, bump))), amp)));
                if dot(bumped, g) > 0. && dot(bumped, eye) > 0. {
                    n = bumped
                }
            }
            let alpha = rough.clamp(0.06, 1.).powi(2);
            let nv = dot(n, eye);
            let pbr = m.pbr.unwrap_or_default();
            let glass = f64::from(pbr.transmission) * (1. - metal);
            let coat = f64::from(pbr.clearcoat);
            let sheen = f64::from(pbr.sheen);
            let coat_f = |cos: f64| coat * (0.04 + 0.96 * (1. - cos.clamp(0., 1.)).powi(5));
            let f0 = add(scale(f0, 1. - metal), scale(base, metal));
            let fresnel = |vh: f64| f0.map(|x| x + (1. - x) * (1. - vh.clamp(0., 1.)).powi(5));
            let albedo = scale(
                base,
                if m.pbr.is_some() {
                    1. - metal - glass
                } else {
                    m.diffuse
                },
            );
            let kd = mul(albedo, sub([1.; 3], f0));
            let smith = |v: f64, l: f64| {
                0.5 / (l * (v * v * (1. - alpha * alpha) + alpha * alpha).sqrt()
                    + v * (l * l * (1. - alpha * alpha) + alpha * alpha).sqrt())
                .max(1e-12)
            };
            eps = 1e-6 * p.iter().fold(1.0_f64, |m, x| m.max(x.abs()));
            let o = add(p, scale(g, eps));
            let mut direct = ZERO;
            let mut spec = emission;
            let mut light = |l: V, power: V, far: f64| {
                let nl = dot(n, l);
                if nl <= 0. || dot(g, l) <= 0. {
                    return;
                }
                let power = if obj.receives_shadow {
                    mul(power, self.visibility(Ray { o, d: l }, eps, far))
                } else {
                    power
                };
                // The light sample already consumed its RNG draws. No lobe
                // contributes after total occlusion.
                if power == ZERO {
                    return;
                }
                let half = unit(add(l, eye));
                let nh = dot(n, half).clamp(0., 1.);
                let vh = dot(eye, half).clamp(0., 1.);
                let f = fresnel(vh);
                // A smooth dielectric coat attenuates the base on both crossings.
                let under = (1. - coat_f(nv)) * (1. - coat_f(nl));
                let coat_d = 0.0025 / (PI * (1. - 0.9975 * nh * nh).powi(2));
                let velvet = sheen * (1. - vh).powi(5);
                let d = alpha.powi(2) / (PI * (1. + nh * nh * (alpha * alpha - 1.)).powi(2));
                direct = add(
                    direct,
                    scale(
                        mul(power, mul(albedo, sub([1.; 3], f))),
                        under * nl * (1. - velvet) / PI,
                    ),
                );
                spec = add(spec, scale(mul(power, f), under * nl * d * smith(nv, nl)));
                spec = add(
                    spec,
                    scale(
                        power,
                        coat_f(vh) * coat_d / (4. * nv.max(nl).max(1e-6))
                            + under * velvet * nl / PI,
                    ),
                );
            };
            for (index, &(l, power)) in self.lights.iter().enumerate() {
                let axes = self
                    .light_axes
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| Rng::disk_axes(l));
                light(
                    unit(add(l, scale(rng.sample_disk(axes), self.opt.spread))),
                    power,
                    f64::INFINITY,
                )
            }
            for panel in &self.panels {
                let target = add(
                    panel.center,
                    add(
                        scale(panel.u, 2. * rng.next() - 1.),
                        scale(panel.v, 2. * rng.next() - 1.),
                    ),
                );
                let dir = sub(target, o);
                let r2 = dot(dir, dir);
                if r2 <= eps * eps {
                    continue;
                }
                let l = unit(dir);
                let area = 4. * dot(cross(panel.u, panel.v), l).abs();
                light(
                    l,
                    scale(
                        panel.radiance,
                        area / r2 * (-self.opt.fog * r2.sqrt()).exp(),
                    ),
                    r2.sqrt() - eps,
                );
            }
            // Bound rare secondary highlights in the denoised estimator only.
            // Preserve hue and leave visible primary highlights and raw samples untouched.
            if pbr.skin.is_some() && entering {
                direct = mul(base, self.skin_walk(tri.object, p, g, eye, eps, rng));
            }
            if depth > 0 && self.opt.denoise {
                let peak = mul(weight, add(direct, spec))
                    .into_iter()
                    .fold(0., f64::max);
                if peak > 1.5 {
                    direct = scale(direct, 1.5 / peak);
                    spec = scale(spec, 1.5 / peak);
                }
            }
            if depth == 0 || diffuse {
                out.diff = add(out.diff, mul(weight, direct));
            } else {
                out.rest = add(out.rest, mul(weight, direct));
            }
            if diffuse {
                out.diff = add(out.diff, mul(weight, spec))
            } else {
                out.rest = add(out.rest, mul(weight, spec))
            }
            if depth == self.opt.bounces {
                break;
            }
            if coat > 0. && rng.next() < coat_f(nv) {
                let d = sub(scale(n, 2. * nv), eye);
                if dot(d, g) <= 0. {
                    break;
                }
                ray = Ray { o, d };
                continue;
            }
            // Sample the interface lobe separately. Reflection keeps the current medium.
            if glass > 0. && rng.next() < glass {
                let ior = |slot: usize| media[slot].map_or(1., |m| f64::from(m.ior));
                let eta = if entering {
                    ior(level) / pbr.ior as f64
                } else {
                    pbr.ior as f64 / ior(level.saturating_sub(1))
                };
                let micro = unit(add(n, scale(rng.disk(n), alpha)));
                let (mut normal, mut refracted) = (micro, interface(eye, micro, eta));
                if dot(micro, eye) <= 0. || refracted.is_some_and(|(d, _)| dot(g, d) >= 0.) {
                    normal = g;
                    refracted = interface(eye, g, eta);
                }
                if let Some((d, f)) = refracted
                    && rng.next() >= f
                {
                    if entering {
                        level += 1;
                        media[level] = m.pbr.as_ref();
                    } else {
                        level = level.saturating_sub(1);
                    }
                    weight = scale(weight, eta * eta);
                    ray = Ray {
                        o: sub(p, scale(g, eps)),
                        d,
                    };
                } else {
                    let d = sub(scale(normal, 2. * dot(normal, eye)), eye);
                    ray = Ray {
                        o,
                        d: if dot(d, g) > 0. {
                            d
                        } else {
                            sub(scale(g, 2. * dot(g, eye)), eye)
                        },
                    };
                }
                continue;
            }
            let kd = scale(kd, 1. / (1. - glass));
            // Mixture importance sampling: GGX half vectors or cosine-weighted diffuse.
            let prob = (0.18 + 0.7 * metal).min(0.95);
            let disk = rng.disk(n);
            let height = (1. - dot(disk, disk)).max(0.).sqrt();
            let d = if rng.next() < prob {
                let half = unit(add(scale(disk, alpha), scale(n, height)));
                let vh = dot(eye, half);
                let l = sub(scale(half, 2. * vh), eye);
                let nl = dot(n, l);
                if vh <= 0. || nl <= 0. {
                    break;
                }
                weight = mul(
                    weight,
                    scale(
                        fresnel(vh),
                        4. * vh * nl * smith(nv, nl) / (prob * dot(n, half).max(1e-12)),
                    ),
                );
                l
            } else {
                if pbr.skin.is_some() {
                    break;
                }
                if depth == 0 {
                    diffuse = true
                }
                weight = mul(weight, scale(kd, 1. / (1. - prob)));
                unit(add(disk, scale(n, height)))
            };
            if dot(g, d) <= 0. {
                break;
            }
            ray = Ray { o, d };
        }
        out
    }
    fn pixel_samples(&self, i: usize, count: u32) -> Pixel {
        self.sample_and_save(i, count, None)
    }
    fn sample_and_save(&self, i: usize, count: u32, mut pilot: Option<&mut Pixel>) -> Pixel {
        let w = self.scene.size()[0] as usize;
        let mut rng = Rng(self.opt.seed
            ^ (i as u64).wrapping_mul(0xd1342543de82ef95)
            ^ if self.opt.temporal && self.opt.denoise {
                self.scene.sample().whole().wrapping_mul(0x6eed0e9da4d94a4f)
            } else {
                0
            });
        let mut avg = Pixel::default();
        for j in 0..count {
            let ray = self.primary(
                (i % w) as f64 + rng.next(),
                (i / w) as f64 + rng.next(),
                &mut rng,
            );
            let next = self.path(ray, &mut rng);
            if j == 0 {
                avg = next
            } else {
                if avg.group != next.group {
                    avg.group = 0
                }
                avg.diff = add(avg.diff, next.diff);
                avg.rest = add(avg.rest, next.rest);
            }
            // Capture the exact prefix used for a seek, without advancing the RNG.
            if j == 3
                && let Some(dest) = pilot.take()
            {
                *dest = Pixel {
                    diff: scale(avg.diff, 0.25),
                    rest: scale(avg.rest, 0.25),
                    ..avg
                };
            }
        }
        avg.diff = scale(avg.diff, 1. / count as f64);
        avg.rest = scale(avg.rest, 1. / count as f64);
        avg
    }
    // Separable, guided diffusion of diffuse radiance only. Reject silhouettes and mixed pixels.
    fn filter(&self, pixels: &[Pixel], i: usize, vertical: bool) -> Pixel {
        let [w, h] = self.scene.size().map(|x| x as usize);
        let mut p = pixels[i];
        if p.group == 0 {
            return p;
        }
        let material = self.scene.objects()[p.group - 1].material_index;
        let span = match self.scene.camera().projection {
            Projection3d::Perspective { .. } => 2. * p.z * self.half_fov_tan,
            Projection3d::Orthographic { vertical_span: s } => s,
        };
        let radii = self.profiles[material].map_or_else(
            || {
                self.scene.source().materials[material]
                    .pbr
                    .map_or(ZERO, |p| p.diffusion_rgb.map(f64::from))
            },
            |s| s.radius,
        );
        let tissue = self.scene.source().materials[material]
            .pbr
            .is_some_and(|m| m.skin.is_some());
        let spatial = if !self.opt.denoise {
            0.
        } else if tissue {
            1.65
        } else {
            1.18
        };
        let sigma = scale(radii, h as f64 / span).map(|x| x.hypot(spatial).min(8.));
        let r = (2.5 * sigma.into_iter().fold(0., f64::max)).ceil() as isize;
        let mut sum = [1.; 3];
        let mut count = 1.;
        for d in -r..=r {
            let (pos, size, stride) = if vertical {
                (i / w, h, w)
            } else {
                (i % w, w, 1)
            };
            if d == 0 || !(0..size as isize).contains(&(pos as isize + d)) {
                continue;
            }
            let q = pixels[(i as isize + d * stride as isize) as usize];
            if q.group != p.group {
                continue;
            }
            let guide = dot(p.n, q.n).clamp(0., 1.).powi(12)
                * (-((p.z - q.z) * h as f64 / (span * (2. + d.abs() as f64))).powi(2)).exp();
            let weights = sigma.map(|s| guide * (-0.5 * (d as f64 / s.max(0.01)).powi(2)).exp());
            sum = add(sum, weights);
            p.diff = add(p.diff, mul(weights, q.diff));
            if self.opt.denoise && d.abs() <= 2 {
                // Preserve highlight boundaries while smoothing low-energy specular noise.
                let peak = |v: V| v.into_iter().fold(0., f64::max);
                let a = peak(pixels[i].rest);
                let b = peak(q.rest);
                let contrast = (a - b).abs() / (0.15 + 0.35 * a.min(b));
                let wt = (if d.abs() == 1 { 0.8 } else { 0.35 }) * guide / (1. + contrast.powi(2));
                count += wt;
                p.rest = add(p.rest, scale(q.rest, wt));
            }
        }
        p.diff = mul(p.diff, sum.map(f64::recip));
        p.rest = scale(p.rest, 1. / count);
        p
    }
}
fn beer(absorption: V, distance: f64) -> V {
    absorption.map(|x| (-x * distance).exp())
}
// Snell refraction and unpolarized Fresnel. None represents total internal reflection.
fn interface(eye: V, n: V, eta: f64) -> Option<(V, f64)> {
    let c = dot(eye, n).clamp(0., 1.);
    if eta == 1. {
        return Some((scale(eye, -1.), 0.));
    }
    let k = 1. - eta * eta * (1. - c * c);
    if k <= 0. {
        return None;
    }
    let t = k.sqrt();
    let rs = (eta * c - t) / (eta * c + t);
    let rp = (c - eta * t) / (c + eta * t);
    Some((
        unit(sub(scale(n, eta * c - t), scale(eye, eta))),
        0.5 * (rs * rs + rp * rp),
    ))
}
pub fn render(
    scene: &EvaluatedSceneState3d<'_>,
    opt: &Settings<'_>,
) -> Result<crate::Frame, String> {
    let [width, height] = scene.size();
    let pixels = render_linear(scene, opt, false, &mut None)?;
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for [r, g, b, _] in pixels {
        rgba.extend([r, g, b].map(|x| (crate::linear_to_srgb(x) * 255.).round() as u8));
        rgba.push(255);
    }
    Ok(crate::Frame {
        width,
        height,
        rgba,
    })
}

// Keep the compositing path linear and avoid an 8-bit round trip through a still.
pub(crate) fn linear(
    scene: &EvaluatedSceneState3d<'_>,
    opt: &Settings<'_>,
    cache: &mut Option<History>,
) -> Result<Vec<[f32; 4]>, String> {
    render_linear(scene, opt, true, cache)
}
fn render_linear(
    scene: &EvaluatedSceneState3d<'_>,
    opt: &Settings<'_>,
    standard: bool,
    cache: &mut Option<History>,
) -> Result<Vec<[f32; 4]>, String> {
    let gpu = standard && uses_gpu(scene);
    if standard && std::env::var_os("RVE_CINEMA_STATS").is_some() {
        eprintln!("cinema transport={}", if gpu { "gpu" } else { "cpu" });
    }
    let reuse = standard
        && scene.size().into_iter().map(u64::from).product::<u64>() <= 2_097_152
        && scene.admission().object_triangle_instances <= 100000
        && scene.admission().object_vertex_instances <= 100000;
    let last = if standard { cache.take() } else { None };
    // Regenerate the preceding guide even on a cold seek or after a cache hit.
    let prior = if opt.temporal
        && opt.denoise
        && scene.sample().whole() > 0
        && scene.effective_lens().is_none()
    {
        Some(
            rve_scene::scene3d_eval::sample_scene3d(
                scene.source(),
                scene.sample().saturating_sub_integer(1),
                scene.duration(),
                &Default::default(),
                "cinema.history",
            )
            .map_err(err)?,
        )
    } else {
        None
    };
    // Both evaluations above use the identical source and duration. Check the
    // prior shutter fraction separately so the source only needs one digest.
    let digest = reuse.then(|| key(scene)).transpose()?;
    let cached = match (last, prior.as_ref(), digest) {
        (Some(h), Some(s), Some(k)) if h.key == k && h.sample == s.sample() => {
            Some((h.tree, h.guide))
        }
        _ => None,
    };
    if standard && std::env::var_os("RVE_CINEMA_STATS").is_some() {
        eprintln!("cinema geometry_hit={}", cached.is_some());
    }
    #[allow(unused_mut)]
    let mut previous = prior
        .as_ref()
        .map(|s| World::with_history(s, opt, cached, gpu))
        .transpose()?;
    // Static meshes can share camera-space bounds across lighting changes.
    // Never compare just the object transforms for an animated skeleton.
    let same = previous.as_ref().filter(|old| {
        old.scene.camera() == scene.camera()
            && old.scene.objects() == scene.objects()
            && !scene
                .source()
                .meshes
                .iter()
                .any(|m| matches!(m.source, MeshSource3d::SkinnedIndexed { .. }))
    });
    let world = World::with_history(scene, opt, same.map(|old| (old.tree.clone(), None)), gpu)?;
    let [width, height] = scene.size();
    let len = width as usize * height as usize;
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(16);
    if gpu {
        #[cfg(feature = "gpu")]
        {
            let (rgba, guide) = compute::render(
                &world,
                previous.as_mut(),
                !cache_tag().starts_with("cinema-fixed-"),
            )?;
            if let Some(key) = digest {
                *cache = Some(History {
                    key,
                    sample: scene.sample(),
                    tree: world.tree.clone(),
                    guide: Some(Saved::Gpu(guide)),
                });
            }
            return Ok(rgba);
        }
        #[cfg(not(feature = "gpu"))]
        return Err("Cinema compute requires --features gpu".into());
    }
    let mut saved = if reuse && len <= 262144 && opt.temporal && opt.denoise {
        vec![Pixel::default(); len]
    } else {
        Vec::new()
    };
    let mut pixels = vec![Pixel::default(); len];
    let chunk = len.div_ceil(workers);
    {
        let world = &world;
        let old = previous.as_ref();
        // Short bands balance expensive glass against empty sky on asymmetric
        // CPUs. Only acquisition is serialized. Sampling order per pixel is fixed.
        let tile = chunk.clamp(1, 256);
        let mut guides = saved.chunks_mut(tile);
        let work = std::sync::Mutex::new(
            pixels
                .chunks_mut(tile)
                .enumerate()
                .map(move |(k, part)| (k, part, guides.next())),
        );
        std::thread::scope(|scope| {
            let work = &work;
            for _ in 0..workers.min(len.div_ceil(tile)) {
                scope.spawn(move || {
                    loop {
                        let Some((k, part, mut prefix)) = work.lock().unwrap().next() else {
                            break;
                        };
                        for (i, p) in part.iter_mut().enumerate() {
                            let idx = k * tile + i;
                            *p = world.sample_and_save(
                                idx,
                                opt.samples,
                                prefix.as_deref_mut().map(|s| &mut s[i]),
                            );
                            if let Some(old) = old {
                                world.reproject(old, idx, p)
                            }
                        }
                    }
                });
            }
        });
    }
    drop(previous);
    if let Some(key) = digest {
        *cache = Some(History {
            tree: world.tree.clone(),
            key,
            sample: scene.sample(),
            guide: (!saved.is_empty()).then_some(Saved::Cpu(saved)),
        });
    }
    if opt.caustics {
        world.caustics(&mut pixels)
    }
    // Independent output bands share the full immutable input, including halos.
    let mut temp = vec![Pixel::default(); len];
    std::thread::scope(|s| {
        for (k, band) in temp.chunks_mut(chunk).enumerate() {
            let src = &pixels;
            let w = &world;
            s.spawn(move || {
                for (i, p) in band.iter_mut().enumerate() {
                    *p = w.filter(src, k * chunk + i, false);
                }
            });
        }
    });
    drop(pixels);
    let mut rgba = vec![[1.; 4]; len];
    std::thread::scope(|s| {
        for (k, band) in rgba.chunks_mut(chunk).enumerate() {
            let src = &temp;
            let w = &world;
            s.spawn(move || {
                for (i, pixel) in band.iter_mut().enumerate() {
                    let p = w.filter(src, k * chunk + i, true);
                    for (c, v) in add(p.diff, p.rest).into_iter().enumerate() {
                        let x = v * opt.exposure;
                        // Retain the original continuous highlight shoulder.
                        pixel[c] = if !x.is_finite() {
                            f32::NAN
                        } else if x < 0.7 {
                            x as f32
                        } else {
                            (1. - 0.3 * (-(x - 0.7) / 0.3).exp()) as f32
                        };
                    }
                }
            });
        }
    });
    if !super::radiance::valid(&rgba, true) {
        return Err("nonfinite cinema radiance".into());
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> Scene3d {
        let (mut scene, _) = super::super::prepare::footprint_tests::fixture("center");
        scene.clear_rgba = [0., 0., 0., 1.];
        scene.objects.truncate(1);
        scene
    }
    pub(super) fn sample(scene: &Scene3d) -> EvaluatedSceneState3d<'_> {
        rve_scene::scene3d_eval::sample_scene3d(
            scene,
            rve_core::FrameSample::integer(0),
            1,
            &Default::default(),
            "camera",
        )
        .unwrap()
    }
    #[test]
    fn directional_disk_cache_preserves_samples_and_stream() {
        // Check the original per-sample construction on both sides of the
        // tangent selection threshold, including zero and negative axes.
        let mut control = Rng(9001);
        let mut cached = Rng(9001);
        for n in [
            [0., 0., -1.],
            [0.8, 0.6, 0.],
            [-1., 0., 0.],
            unit([1., 3., -2.]),
        ] {
            let axes = Rng::disk_axes(n);
            for _ in 0..32 {
                let axis = if n[0].abs() < 0.8 {
                    [1., 0., 0.]
                } else {
                    [0., 1., 0.]
                };
                let u = unit(cross(n, axis));
                let (s, c) = (control.next() * TAU).sin_cos();
                let expected = scale(
                    add(scale(u, c), scale(cross(n, u), s)),
                    control.next().sqrt(),
                );
                assert_eq!(
                    cached.sample_disk(axes).map(f64::to_bits),
                    expected.map(f64::to_bits)
                );
                assert_eq!(cached.0, control.0);
            }
        }
    }
    #[test]
    fn cached_cpu_edges_preserve_parallel_rays_and_closest_hits() {
        // Include slab boundaries, signed zeroes, and both ray directions.
        let scene = fixture();
        let state = sample(&scene);
        let settings = Settings::default();
        let world = World::new(&state, &settings).unwrap();
        let mut tree = Arc::try_unwrap(world.tree).ok().unwrap();
        assert!(!tree.edges.is_empty());
        let edges = std::mem::take(&mut tree.edges);
        let root = &tree.nodes[0];
        let mut rays = Vec::new();
        for x in [root.lo[0], root.hi[0], 0.] {
            for d in [[0., -0., -1.], [0.2, -0.3, -1.], [-0.25, 0.5, 1.]] {
                rays.push(Ray { o: [x, 0., 0.], d });
            }
        }
        let hits = |b: &Bvh| {
            rays.iter()
                .map(|r| b.trace(*r, 0., 1e9, false).map(|h| (h.index, h.t, h.w)))
                .collect::<Vec<_>>()
        };
        let expected = hits(&tree);
        tree.edges = edges;
        assert_eq!(hits(&tree), expected);
        // Fog and photon launch checks only consume the visibility bit.
        for r in rays {
            for near in [0., 1e-6, 10.] {
                assert_eq!(
                    tree.blocked(r, near),
                    tree.trace(r, near, f64::INFINITY, true).is_some()
                );
            }
        }
    }
    #[test]
    fn history_requires_exact_fraction_and_duration() {
        use rve_core::FrameSample;
        let scene = fixture();
        let settings = Settings {
            samples: 16,
            bounces: 6,
            ..Default::default()
        };
        let draw = |frame, duration, cache: &mut Option<History>| {
            let state = rve_scene::scene3d_eval::sample_scene3d(
                &scene,
                frame,
                duration,
                &Default::default(),
                "fraction",
            )
            .unwrap();
            linear(&state, &settings, cache).unwrap()
        };
        // Equivalent fractions hit. A different shutter, seek or duration must miss.
        for (whole, num, den, duration, hit) in [
            (1, 2, 4, 4, true),
            (1, 1, 3, 4, false),
            (2, 1, 2, 4, false),
            (1, 1, 2, 5, false),
        ] {
            let mut cache = None;
            draw(FrameSample::new(0, 1, 2).unwrap(), 4, &mut cache);
            let first = cache.as_ref().unwrap().tree.clone();
            let next = FrameSample::new(whole, num, den).unwrap();
            let warm = draw(next, duration, &mut cache);
            assert_eq!(Arc::ptr_eq(&first, &cache.as_ref().unwrap().tree), hit);
            assert_eq!(warm, draw(next, duration, &mut None));
        }
    }
    #[test]
    fn history_seeks_and_edits_match_cold_transport() {
        let mut scene = fixture();
        let opt = Settings {
            samples: 16,
            bounces: 6,
            ..Default::default()
        };
        let mut cache = None;
        let draw = |src: &Scene3d, frame, cache: &mut Option<History>| {
            let s = rve_scene::scene3d_eval::sample_scene3d(
                src,
                rve_core::FrameSample::integer(frame),
                3,
                &Default::default(),
                "cache",
            )
            .unwrap();
            linear(&s, &opt, cache).unwrap()
        };
        draw(&scene, 0, &mut cache);
        let first = cache.as_ref().unwrap().tree.clone();
        let warm = draw(&scene, 1, &mut cache);
        assert!(Arc::ptr_eq(&first, &cache.as_ref().unwrap().tree));
        cache = None;
        assert_eq!(warm, draw(&scene, 1, &mut cache));
        scene.materials[0].base_rgba = [0.4, 0.3, 0.2, 1.];
        let edited = draw(&scene, 2, &mut cache);
        cache = None;
        assert_eq!(edited, draw(&scene, 2, &mut cache));
    }
    #[test]
    fn glass_interface_and_coloured_distance() {
        let n = [0., 0., 1.];
        let (ray, f) = interface(n, n, 1. / 1.5).unwrap();
        assert_eq!(ray, [0., 0., -1.]);
        assert!((f - 0.04).abs() < 1e-12);
        let oblique = unit([1., 0., 1.]);
        assert!(interface(oblique, n, 1.5).is_none());
        let (inward, _) = interface(oblique, n, 1. / 1.5).unwrap();
        assert!((inward[0] + oblique[0] / 1.5).abs() < 1e-12);
        let a = [0., 0.5, 1.];
        let t = beer(a, 2.);
        assert!(t[0] > t[1] && t[1] > t[2]);
        assert!((t[1] - beer(a, 1.)[1].powi(2)).abs() < 1e-12);
    }
    #[test]
    fn closed_glass_has_coloured_shadows_and_visible_exit() {
        let mut scene = fixture();
        scene.objects[0].casts_shadow = true;
        scene.meshes[0].source = MeshSource3d::Box { size: [1.; 3] };
        scene.materials[0].cull = CullMode3d::Back;
        scene.materials[0].pbr = Some(PbrMaterial3d {
            transmission: 1.,
            absorption_rgb: [0., 1., 2.],
            ..Default::default()
        });
        let state = sample(&scene);
        let opt = Settings::default();
        let world = World::new(&state, &opt).unwrap();
        let ray = Ray {
            o: [0.1, 0., 2.],
            d: [0., 0., -1.],
        };
        let flux = world.visibility(ray, 1e-7, 4.);
        assert!((flux[0] - 0.96_f64.powi(2)).abs() < 1e-6);
        assert!((flux[1] / flux[0] - (-1_f64).exp()).abs() < 1e-5);
        assert!(flux[2] < flux[1]);
        assert!(world.tree.trace(ray, 1.51, 4., false).is_some());
    }
    #[test]
    fn visibility_obeys_distance_and_cast_flags() {
        let mut scene = fixture();
        for casts in [false, true] {
            scene.objects[0].casts_shadow = casts;
            let state = sample(&scene);
            let settings = Settings::default();
            let world = World::new(&state, &settings).unwrap();
            let ray = Ray {
                o: [-0.5, 0., 0.],
                d: [0., 0., -1.],
            };
            assert!(world.tree.trace(ray, 0., 3., false).is_none());
            assert_eq!(world.tree.trace(ray, 0., 5., true).is_some(), casts);
            assert_eq!(world.tree.trace(ray, 0., 5., false).unwrap().t, 3.75);
        }
    }
    #[test]
    fn panel_and_indirect_light_are_reproducible() {
        let scene = fixture();
        let state = sample(&scene);
        let mut opt = Settings {
            samples: 4,
            bounces: 0,
            ..Default::default()
        };
        let bright = |o: &Settings| {
            render(&state, o)
                .unwrap()
                .rgba
                .chunks_exact(4)
                .map(|p| u64::from(p[0]))
                .sum::<u64>()
        };
        assert_eq!(bright(&opt), 0);
        opt.bounces = 1;
        assert!(bright(&opt) > 0);
        opt.bounces = 0;
        opt.panels.push(Softbox {
            center: [0.; 3],
            u: [1., 0., 0.],
            v: [0., 1., 0.],
            radiance: [2.; 3],
        });
        assert!(bright(&opt) > 0);
        assert_eq!(
            render(&state, &opt).unwrap().rgba,
            render(&state, &opt).unwrap().rgba
        );
        opt.samples = 0;
        assert!(render(&state, &opt).is_err());
    }
    #[test]
    fn hdr_escape_rays_keep_channel_order_and_illuminate_geometry() {
        let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n".to_vec();
        for _ in 0..4 {
            bytes.extend_from_slice(&[2, 2, 0, 8]);
            for channel in [128, 64, 16, 129] {
                bytes.extend_from_slice(&[136, channel]);
            }
        }
        let hdr = LinearLatLong::from_rgbe(&bytes, 8192).unwrap();
        let mut scene = fixture();
        scene.ambient_rgb = [0.; 3];
        let state = sample(&scene);
        let opt = Settings {
            environment: Some(&hdr),
            samples: 16,
            bounces: 1,
            ..Default::default()
        };
        let frame = render(&state, &opt).unwrap();
        for i in [0, 32 * 64 + 24] {
            let rgb = &frame.rgba[i * 4..i * 4 + 3];
            assert!(rgb[0] > rgb[1] && rgb[1] > rgb[2] && rgb[2] > 0);
        }
    }
    #[test]
    fn fog_also_attenuates_escaping_rays() {
        let scene = fixture();
        let state = sample(&scene);
        let opt = Settings {
            fog: 1.,
            fog_rgb: [1., 0., 0.],
            samples: 1,
            bounces: 0,
            ..Default::default()
        };
        let frame = render(&state, &opt).unwrap();
        assert!(frame.rgba[0] > 220);
        assert_eq!(&frame.rgba[1..4], &[0, 0, 255]);
    }
    #[test]
    fn thin_lens_preserves_focus_plane() {
        let mut scene = fixture();
        scene.camera.depth_of_field = Some(DepthOfField3d {
            post_process: false,
            focus_distance: 4.,
            aperture_radius: 0.1,
        });
        let state = sample(&scene);
        let opt = Settings::default();
        let world = World::new(&state, &opt).unwrap();
        let mut rng = Rng(99);
        let a = world.primary(19., 22., &mut rng);
        let b = world.primary(19., 22., &mut rng);
        assert_ne!(a.o, b.o);
        let focus = |r: Ray| add(r.o, scale(r.d, -4. / r.d[2]));
        assert!(sub(focus(a), focus(b)).iter().all(|x| x.abs() < 1e-12));
    }
    #[test]
    fn diffusion_respects_silhouettes_and_specular() {
        let scene = fixture();
        let state = sample(&scene);
        let opt = Settings {
            denoise: false,
            surfaces: vec![Surface {
                material: "mat".into(),
                radius: [0.3, 0.1, 0.],
                frequency: 0.,
                strength: 0.,
            }],
            ..Default::default()
        };
        let world = World::new(&state, &opt).unwrap();
        let mut pixels = vec![Pixel::default(); 64 * 64];
        pixels[12] = Pixel {
            group: 1,
            z: 3.,
            n: [0., 0., 1.],
            ..Default::default()
        };
        pixels[13] = Pixel {
            group: 0,
            diff: [1.; 3],
            rest: [1.; 3],
            ..pixels[12]
        };
        assert_eq!(world.filter(&pixels, 12, false).diff, ZERO);
        pixels[13].group = 1;
        let result = world.filter(&pixels, 12, false);
        assert_eq!(result.rest, ZERO);
        assert!(result.diff[0] > result.diff[1] && result.diff[1] > result.diff[2]);
    }
}
