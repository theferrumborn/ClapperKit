//! Pure-Rust procedural 3D visual blocks for `rve motion`:
//!
//! - `kind: "device_3d"` — Studio-lit 3D product mockups (`phone`, `laptop`, `card`) with
//!   beveled metallic chassis geometry and optional PNG screen texture mapping.
//! - `kind: "extrude_3d"` — Beveled 3D extruded typography (from TrueType/OpenType fonts via
//!   `ttf-parser` + deterministic ear-clipping with hole bridging) or 3D geometric emblems
//!   (`star`, `hex`, `ring`, `rounded_box`).
//!
//! Both lower directly into native Scene35 `scene3d` / `scene3d_textured` and share the full
//! studio HDRI, three-point lighting, ground shadow, cyclorama, HDR Bloom, AgX, DOF, and
//! camera orbit/path pipeline in `model3d_blocks`.

use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use rve_import3d::{Bounds3, fit};
use rve_scene::Content;
use rve_scene::scene3d::{
    AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
    Object3d, PbrMaterial3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d,
    SpatialSamples3d, Transform3d, TransformAnimation3d, Vertex3d,
};
use rve_scene::texture3d::{MaterialTextureBinding3d, MeshUvBinding3d, TextureBindings3d};
use serde_json::{Map, Value, json};

use crate::model3d_blocks::{
    compute_scene_windows, ensure_asset_registered, finalize_studio_scene3d, sanitize_asset_stem,
};

struct MeshBuilder {
    vertices: Vec<Vertex3d>,
    triangles: Vec<[u32; 3]>,
    uvs: Vec<[f32; 2]>,
}

impl MeshBuilder {
    fn new() -> Self {
        Self {
            vertices: Vec::new(),
            triangles: Vec::new(),
            uvs: Vec::new(),
        }
    }

    fn push_vertex(&mut self, position: [f64; 3], normal: [f64; 3], uv: [f32; 2]) -> u32 {
        let idx = self.vertices.len() as u32;
        self.vertices.push(Vertex3d {
            position,
            normal,
            color: [1.0, 1.0, 1.0, 1.0],
        });
        self.uvs.push(uv);
        idx
    }

    fn push_quad(&mut self, a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3], normal: [f64; 3]) {
        self.push_quad_uv(
            a,
            b,
            c,
            d,
            normal,
            [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        );
    }

    fn push_quad_uv(
        &mut self,
        a: [f64; 3],
        b: [f64; 3],
        c: [f64; 3],
        d: [f64; 3],
        normal: [f64; 3],
        uvs: [[f32; 2]; 4],
    ) {
        let i0 = self.push_vertex(a, normal, uvs[0]);
        let i1 = self.push_vertex(b, normal, uvs[1]);
        let i2 = self.push_vertex(c, normal, uvs[2]);
        let i3 = self.push_vertex(d, normal, uvs[3]);
        self.triangles.push([i0, i1, i2]);
        self.triangles.push([i0, i2, i3]);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_grid_uv(
        &mut self,
        a: [f64; 3],
        b: [f64; 3],
        c: [f64; 3],
        d: [f64; 3],
        normal: [f64; 3],
        uvs: [[f32; 2]; 4],
        cols: usize,
        rows: usize,
    ) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let stride = cols + 1;
        let base = self.vertices.len() as u32;
        for r in 0..=rows {
            let v = r as f64 / rows as f64;
            let vf = v as f32;
            for col in 0..=cols {
                let u = col as f64 / cols as f64;
                let uf = u as f32;
                let p = [0, 1, 2].map(|k| {
                    let top = a[k] * (1.0 - u) + b[k] * u;
                    let bot = d[k] * (1.0 - u) + c[k] * u;
                    top * (1.0 - v) + bot * v
                });
                let uv = [0, 1].map(|k| {
                    let top = uvs[0][k] * (1.0 - uf) + uvs[1][k] * uf;
                    let bot = uvs[3][k] * (1.0 - uf) + uvs[2][k] * uf;
                    top * (1.0 - vf) + bot * vf
                });
                self.push_vertex(p, normal, uv);
            }
        }
        for r in 0..rows {
            for col in 0..cols {
                let i0 = base + (r * stride + col) as u32;
                let i1 = i0 + 1;
                let i3 = i0 + stride as u32;
                let i2 = i3 + 1;
                self.triangles.push([i0, i1, i2]);
                self.triangles.push([i0, i2, i3]);
            }
        }
    }

    /// Add a 3D box whose front (+Z) face has a rectangular cutout for an inset display screen,
    /// eliminating redundant PBR overdraw behind opaque displays.
    #[allow(clippy::too_many_arguments)]
    fn add_bezel_box(
        &mut self,
        cx: f64,
        cy: f64,
        cz: f64,
        sx: f64,
        sy: f64,
        sz: f64,
        cut_x0: f64,
        cut_x1: f64,
        cut_y0: f64,
        cut_y1: f64,
    ) {
        let (hx, hy, hz) = (sx * 0.5, sy * 0.5, sz * 0.5);
        let (x0, x1) = (cx - hx, cx + hx);
        let (y0, y1) = (cy - hy, cy + hy);
        let (z0, z1) = (cz - hz, cz + hz);
        let uv_unit = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
        // +Z front bezel frame (4 non-overlapping strips around the inset screen cutout).
        self.push_quad(
            [x0, y0, z1],
            [x1, y0, z1],
            [x1, cut_y0, z1],
            [x0, cut_y0, z1],
            [0.0, 0.0, 1.0],
        );
        self.push_quad(
            [x0, cut_y1, z1],
            [x1, cut_y1, z1],
            [x1, y1, z1],
            [x0, y1, z1],
            [0.0, 0.0, 1.0],
        );
        self.push_quad(
            [x0, cut_y0, z1],
            [cut_x0, cut_y0, z1],
            [cut_x0, cut_y1, z1],
            [x0, cut_y1, z1],
            [0.0, 0.0, 1.0],
        );
        self.push_quad(
            [cut_x1, cut_y0, z1],
            [x1, cut_y0, z1],
            [x1, cut_y1, z1],
            [cut_x1, cut_y1, z1],
            [0.0, 0.0, 1.0],
        );
        // -Z back (subdivided 3x3 for tight rotated bounding boxes).
        self.push_grid_uv(
            [x1, y0, z0],
            [x0, y0, z0],
            [x0, y1, z0],
            [x1, y1, z0],
            [0.0, 0.0, -1.0],
            uv_unit,
            3,
            3,
        );
        // +X, -X, +Y, -Y edges.
        self.push_quad(
            [x1, y0, z1],
            [x1, y0, z0],
            [x1, y1, z0],
            [x1, y1, z1],
            [1.0, 0.0, 0.0],
        );
        self.push_quad(
            [x0, y0, z0],
            [x0, y0, z1],
            [x0, y1, z1],
            [x0, y1, z0],
            [-1.0, 0.0, 0.0],
        );
        self.push_quad(
            [x0, y1, z1],
            [x1, y1, z1],
            [x1, y1, z0],
            [x0, y1, z0],
            [0.0, 1.0, 0.0],
        );
        self.push_quad(
            [x0, y0, z0],
            [x1, y0, z0],
            [x1, y0, z1],
            [x0, y0, z1],
            [0.0, -1.0, 0.0],
        );
    }

    fn add_box(&mut self, cx: f64, cy: f64, cz: f64, sx: f64, sy: f64, sz: f64) {
        let (hx, hy, hz) = (sx * 0.5, sy * 0.5, sz * 0.5);
        let (x0, x1) = (cx - hx, cx + hx);
        let (y0, y1) = (cy - hy, cy + hy);
        let (z0, z1) = (cz - hz, cz + hz);
        // +Z front
        self.push_quad(
            [x0, y0, z1],
            [x1, y0, z1],
            [x1, y1, z1],
            [x0, y1, z1],
            [0.0, 0.0, 1.0],
        );
        // -Z back
        self.push_quad(
            [x1, y0, z0],
            [x0, y0, z0],
            [x0, y1, z0],
            [x1, y1, z0],
            [0.0, 0.0, -1.0],
        );
        // +X right
        self.push_quad(
            [x1, y0, z1],
            [x1, y0, z0],
            [x1, y1, z0],
            [x1, y1, z1],
            [1.0, 0.0, 0.0],
        );
        // -X left
        self.push_quad(
            [x0, y0, z0],
            [x0, y0, z1],
            [x0, y1, z1],
            [x0, y1, z0],
            [-1.0, 0.0, 0.0],
        );
        // +Y top
        self.push_quad(
            [x0, y1, z1],
            [x1, y1, z1],
            [x1, y1, z0],
            [x0, y1, z0],
            [0.0, 1.0, 0.0],
        );
        // -Y bottom
        self.push_quad(
            [x0, y0, z0],
            [x1, y0, z0],
            [x1, y0, z1],
            [x0, y0, z1],
            [0.0, -1.0, 0.0],
        );
    }

    fn add_rounded_slab(&mut self, w: f64, h: f64, depth: f64, radius: f64, corner_segs: usize) {
        let r = radius.min(w * 0.45).min(h * 0.45).max(1e-4);
        let ix = w * 0.5 - r;
        let iy = h * 0.5 - r;
        let mut ring: Vec<[f64; 2]> = Vec::with_capacity((corner_segs + 1) * 4);
        let corners = [
            (ix, iy, 0.0, PI * 0.5),
            (-ix, iy, PI * 0.5, PI),
            (-ix, -iy, PI, PI * 1.5),
            (ix, -iy, PI * 1.5, PI * 2.0),
        ];
        for (cx, cy, a0, a1) in corners {
            for s in 0..=corner_segs {
                let t = s as f64 / corner_segs as f64;
                let a = a0 + (a1 - a0) * t;
                ring.push([cx + r * a.cos(), cy + r * a.sin()]);
            }
        }
        let hz = depth * 0.5;
        let n = ring.len();
        // Front face (+Z) fan from center.
        let front_center = self.push_vertex([0.0, 0.0, hz], [0.0, 0.0, 1.0], [0.5, 0.5]);
        let front_start = self.vertices.len() as u32;
        for &[px, py] in &ring {
            self.push_vertex(
                [px, py, hz],
                [0.0, 0.0, 1.0],
                [(px / w + 0.5) as f32, (0.5 - py / h) as f32],
            );
        }
        for i in 0..n {
            let next = (i + 1) % n;
            self.triangles.push([
                front_center,
                front_start + i as u32,
                front_start + next as u32,
            ]);
        }
        // Back face (-Z) fan from center.
        let back_center = self.push_vertex([0.0, 0.0, -hz], [0.0, 0.0, -1.0], [0.5, 0.5]);
        let back_start = self.vertices.len() as u32;
        for &[px, py] in &ring {
            self.push_vertex(
                [px, py, -hz],
                [0.0, 0.0, -1.0],
                [(px / w + 0.5) as f32, (0.5 - py / h) as f32],
            );
        }
        for i in 0..n {
            let next = (i + 1) % n;
            self.triangles
                .push([back_center, back_start + next as u32, back_start + i as u32]);
        }
        // Smooth outward side perimeter walls.
        for i in 0..n {
            let next = (i + 1) % n;
            let p0 = ring[i];
            let p1 = ring[next];
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let len = (dx * dx + dy * dy).sqrt().max(1e-8);
            let nx = dy / len;
            let ny = -dx / len;
            self.push_quad(
                [p0[0], p0[1], -hz],
                [p0[0], p0[1], hz],
                [p1[0], p1[1], hz],
                [p1[0], p1[1], -hz],
                [nx, ny, 0.0],
            );
        }
    }

    fn bounds(&self) -> Bounds3 {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in &self.vertices {
            for k in 0..3 {
                min[k] = min[k].min(v.position[k] as f32);
                max[k] = max[k].max(v.position[k] as f32);
            }
        }
        Bounds3 { min, max }
    }

    fn into_mesh(self, id: String) -> (Mesh3d, Vec<[f32; 2]>) {
        (
            Mesh3d {
                id,
                source: MeshSource3d::Indexed {
                    vertices: self.vertices,
                    triangles: self.triangles,
                },
            },
            self.uvs,
        )
    }
}

fn static_transform(translation: [f64; 3], rotation_xyzw: [f64; 4]) -> Transform3d {
    Transform3d {
        translation,
        rotation_xyzw,
        scale: [1.0, 1.0, 1.0],
    }
}

fn empty_anim() -> TransformAnimation3d {
    TransformAnimation3d {
        translation: Vec::new(),
        scale: Vec::new(),
        rotation: Vec::new(),
    }
}

fn quat_x(rad: f64) -> [f64; 4] {
    let half = rad * 0.5;
    [half.sin(), 0.0, 0.0, half.cos()]
}

fn default_scene_shell(
    width: u32,
    height: u32,
    clear_rgba: [f32; 4],
    bounds: Bounds3,
    meshes: Vec<Mesh3d>,
    materials: Vec<Material3d>,
    objects: Vec<Object3d>,
) -> Result<Scene3d, String> {
    let (cam_rot, toward) = fit::aim(26.0, 16.0);
    let fitted = fit::perspective(bounds, width, height, 36.0, toward)
        .map_err(|e| format!("procedural 3D framing failed: {e}"))?;
    let (light_rot, _) = fit::aim(55.0, 40.0);
    Ok(Scene3d {
        width,
        height,
        clear_rgba,
        ambient_rgb: [0.22, 0.22, 0.22],
        samples: SpatialSamples3d::Fixed4,
        camera: Camera3d {
            pose: Pose3d {
                translation: fitted.eye,
                rotation_xyzw: cam_rot,
            },
            projection: Projection3d::Perspective {
                vertical_fov_degrees: 36.0,
            },
            near: fitted.near,
            far: fitted.far,
            depth_of_field: None,
            atmosphere: None,
            focus_object: None,
            animations: PoseAnimation3d {
                translation: Vec::new(),
                rotation: Vec::new(),
            },
        },
        lights: vec![DirectionalLight3d {
            id: "key".into(),
            rotation_xyzw: light_rot,
            linear_rgb: [1.0, 1.0, 1.0],
            intensity: 1.0,
            intensity_keys: Vec::new(),
            rotation_keys: Vec::new(),
            shadow: Shadow3d::None {},
            emitter: None,
            position_tracks: Vec::new(),
        }],
        meshes,
        materials,
        objects,
        environment_asset: None,
    })
}

fn parse_rgb_opt(
    obj: &mut Map<String, Value>,
    key: &str,
    default: [f32; 3],
    el_id: &str,
) -> Result<[f32; 3], String> {
    match obj.remove(key) {
        None => Ok(default),
        Some(v) => {
            let rgb: [f32; 3] = serde_json::from_value(v)
                .map_err(|e| format!("3D element `{el_id}` invalid `{key}`: {e}"))?;
            if rgb
                .iter()
                .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
            {
                return Err(format!(
                    "3D element `{el_id}` `{key}` channels must be in 0..=1"
                ));
            }
            Ok(rgb)
        }
    }
}

fn parse_f32_opt(
    obj: &mut Map<String, Value>,
    key: &str,
    default: f32,
    min: f32,
    max: f32,
    el_id: &str,
) -> Result<f32, String> {
    match obj.remove(key) {
        None => Ok(default),
        Some(v) => {
            let val = v
                .as_f64()
                .map(|x| x as f32)
                .filter(|x| x.is_finite() && (min..=max).contains(x))
                .ok_or_else(|| format!("3D element `{el_id}` `{key}` must be in {min}..={max}"))?;
            Ok(val)
        }
    }
}

fn parse_dimensions(
    obj: &mut Map<String, Value>,
    comp_width: u32,
    comp_height: u32,
    el_id: &str,
) -> Result<(u32, u32, [f32; 4]), String> {
    let clear_rgba: [f32; 4] = obj
        .remove("background")
        .map(serde_json::from_value::<[f32; 4]>)
        .transpose()
        .map_err(|e| format!("3D element `{el_id}` invalid `background`: {e}"))?
        .unwrap_or([0.0, 0.0, 0.0, 0.0]);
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
            "3D element `{el_id}` width and height must be in 1..=4096"
        ));
    }
    obj.insert("width".into(), json!(width));
    obj.insert("height".into(), json!(height));
    Ok((width, height, clear_rgba))
}

#[allow(clippy::too_many_arguments)]
fn expand_device_3d(
    obj: &mut Map<String, Value>,
    asset_root: &Path,
    comp_width: u32,
    comp_height: u32,
    scene_start: u32,
    scene_duration: u32,
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let el_id = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or("device_3d element requires string `id`")?
        .to_owned();
    let safe_id = sanitize_asset_stem(&el_id);
    let device = obj
        .remove("device")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("device_3d `{el_id}` `device` must be a string"))
        })
        .transpose()?
        .unwrap_or_else(|| "phone".into());
    if !matches!(device.as_str(), "phone" | "laptop" | "card") {
        return Err(format!(
            "device_3d `{el_id}` `device` `{device}` must be `phone`, `laptop`, or `card`"
        ));
    }
    let screen_path = obj
        .remove("screen")
        .map(|v| {
            let s = v
                .as_str()
                .ok_or_else(|| format!("device_3d `{el_id}` `screen` must be a string"))?;
            if !rve_scene::safe_relative_path(s) {
                return Err(format!(
                    "device_3d `{el_id}` `screen` `{s}` must be a safe project-relative path"
                ));
            }
            Ok(s.to_owned())
        })
        .transpose()?;
    let body_color = parse_rgb_opt(obj, "body_color", [0.16, 0.18, 0.22], &el_id)?;
    let screen_color = parse_rgb_opt(obj, "screen_color", [0.12, 0.20, 0.34], &el_id)?;
    let metallic = parse_f32_opt(obj, "metallic", 0.85, 0.0, 1.0, &el_id)?;
    let roughness = parse_f32_opt(obj, "roughness", 0.24, 0.045, 1.0, &el_id)?;
    let screen_emissive = parse_f32_opt(obj, "screen_emissive", 0.45, 0.0, 1.0, &el_id)?;
    let lid_angle_deg = parse_f32_opt(obj, "lid_angle_deg", 108.0, 85.0, 145.0, &el_id)? as f64;
    let card_aspect = parse_f32_opt(obj, "aspect", 1.6, 0.4, 3.0, &el_id)? as f64;
    let pbr = obj
        .remove("pbr")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("device_3d `{el_id}` `pbr` must be boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    let (width, height, clear_rgba) = parse_dimensions(obj, comp_width, comp_height, &el_id)?;

    let mut meshes = Vec::new();
    let mut materials = Vec::new();
    let mut objects = Vec::new();
    let mut mesh_uvs = Vec::new();
    let mut mat_textures = Vec::new();
    let mut emissive_textures = Vec::new();

    let body_mat_id = format!("{safe_id}-body-mat");
    let trim_mat_id = format!("{safe_id}-trim-mat");
    let screen_mat_id = format!("{safe_id}-screen-mat");

    materials.push(Material3d {
        id: body_mat_id.clone(),
        base_rgba: [body_color[0], body_color[1], body_color[2], 1.0],
        alpha: AlphaMode3d::Opaque {},
        diffuse: f64::from(1.0 - metallic),
        specular_rgb: [0.6, 0.6, 0.65],
        shininess: 96.0,
        cull: CullMode3d::Back,
        pbr: pbr.then_some(PbrMaterial3d {
            metallic,
            roughness,
            emissive_rgb: [0.0; 3],
            normal_scale: 1.0,
            ..Default::default()
        }),
    });
    materials.push(Material3d {
        id: trim_mat_id.clone(),
        base_rgba: [0.05, 0.06, 0.08, 1.0],
        alpha: AlphaMode3d::Opaque {},
        diffuse: 0.7,
        specular_rgb: [0.25, 0.25, 0.28],
        shininess: 48.0,
        cull: CullMode3d::Back,
        // Keep dark bezel/trim/keyboard matte non-PBR so overlapping screen/body panels avoid redundant specular IBL work.
        pbr: None,
    });
    let screen_base = if screen_path.is_some() {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [screen_color[0], screen_color[1], screen_color[2], 1.0]
    };
    let screen_em_rgb = if screen_path.is_some() {
        [screen_emissive; 3]
    } else {
        screen_color.map(|c| c * screen_emissive)
    };
    materials.push(Material3d {
        id: screen_mat_id.clone(),
        base_rgba: screen_base,
        alpha: AlphaMode3d::Opaque {},
        diffuse: 0.85,
        specular_rgb: [0.4, 0.4, 0.45],
        shininess: 140.0,
        cull: CullMode3d::Back,
        pbr: pbr.then_some(PbrMaterial3d {
            metallic: 0.0,
            roughness: 0.12,
            emissive_rgb: screen_em_rgb,
            normal_scale: 1.0,
            ..Default::default()
        }),
    });

    let mut total_bounds = Bounds3 {
        min: [f32::INFINITY; 3],
        max: [f32::NEG_INFINITY; 3],
    };
    let mut union_bounds = |b: Bounds3| {
        for k in 0..3 {
            total_bounds.min[k] = total_bounds.min[k].min(b.min[k]);
            total_bounds.max[k] = total_bounds.max[k].max(b.max[k]);
        }
    };

    let screen_mesh_id = format!("{safe_id}-screen-mesh");
    match device.as_str() {
        "phone" => {
            let (pw, ph, pd) = (0.76, 1.56, 0.088);
            let mut body = MeshBuilder::new();
            body.add_rounded_slab(pw, ph, pd, 0.11, 5);
            union_bounds(body.bounds());
            let (mesh, _) = body.into_mesh(format!("{safe_id}-body-mesh"));
            meshes.push(mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-body"),
                mesh: format!("{safe_id}-body-mesh"),
                material: body_mat_id.clone(),
                transform: static_transform([0.0, ph * 0.5, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
            // Dark glass front bezel + rear camera island.
            let mut trim = MeshBuilder::new();
            trim.add_box(0.0, 0.0, pd * 0.5 + 0.002, pw - 0.055, ph - 0.06, 0.004);
            trim.add_box(-0.15, ph * 0.5 - 0.24, -pd * 0.5 - 0.014, 0.28, 0.30, 0.028);
            let (trim_mesh, _) = trim.into_mesh(format!("{safe_id}-trim-mesh"));
            meshes.push(trim_mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-trim"),
                mesh: format!("{safe_id}-trim-mesh"),
                material: trim_mat_id.clone(),
                transform: static_transform([0.0, ph * 0.5, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
            // Front inset UV-mapped display screen (4x4 grid keeps angled 1080p/4K bounding boxes tight).
            let mut screen = MeshBuilder::new();
            let (sw, sh) = (pw - 0.085, ph - 0.10);
            let sz = pd * 0.5 + 0.0055;
            screen.push_grid_uv(
                [-sw * 0.5, -sh * 0.5, sz],
                [sw * 0.5, -sh * 0.5, sz],
                [sw * 0.5, sh * 0.5, sz],
                [-sw * 0.5, sh * 0.5, sz],
                [0.0, 0.0, 1.0],
                [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                4,
                4,
            );
            let (s_mesh, s_uvs) = screen.into_mesh(screen_mesh_id.clone());
            meshes.push(s_mesh);
            if screen_path.is_some() {
                mesh_uvs.push(MeshUvBinding3d {
                    mesh: screen_mesh_id.clone(),
                    uv: s_uvs,
                    tangents: Vec::new(),
                });
            }
            objects.push(Object3d {
                id: format!("{safe_id}-screen"),
                mesh: screen_mesh_id.clone(),
                material: screen_mat_id.clone(),
                transform: static_transform([0.0, ph * 0.5, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: false,
                receives_shadow: true,
            });
            total_bounds = Bounds3 {
                min: [-(pw as f32) * 0.5, 0.0, -(pd as f32) * 0.5 - 0.03],
                max: [pw as f32 * 0.5, ph as f32, pd as f32 * 0.5 + 0.01],
            };
        }
        "laptop" => {
            let (lw, lh, ld) = (1.64, 0.055, 1.08);
            let mut base = MeshBuilder::new();
            base.add_box(0.0, lh * 0.5, 0.0, lw, lh, ld);
            let (base_mesh, _) = base.into_mesh(format!("{safe_id}-base-mesh"));
            meshes.push(base_mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-base"),
                mesh: format!("{safe_id}-base-mesh"),
                material: body_mat_id.clone(),
                transform: static_transform([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
            // Keyboard & trackpad dark trim.
            let mut kb = MeshBuilder::new();
            kb.add_box(0.0, lh + 0.003, -0.09, lw - 0.22, 0.006, 0.44);
            kb.add_box(0.0, lh + 0.003, 0.30, 0.48, 0.005, 0.26);
            let (kb_mesh, _) = kb.into_mesh(format!("{safe_id}-kb-mesh"));
            meshes.push(kb_mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-kb"),
                mesh: format!("{safe_id}-kb-mesh"),
                material: trim_mat_id.clone(),
                transform: static_transform([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: false,
                receives_shadow: true,
            });
            // Hinged display lid rotated back from vertical by (lid_angle_deg - 90).
            let lid_h = 1.02;
            let lid_t = 0.032;
            let tilt_rad = -(lid_angle_deg - 90.0).to_radians();
            let lid_rot = quat_x(tilt_rad);
            let hinge = [0.0, lh, -ld * 0.5 + 0.03];
            let (sw, sh) = (lw - 0.10, lid_h - 0.11);
            let mut lid = MeshBuilder::new();
            lid.add_bezel_box(
                0.0,
                lid_h * 0.5,
                0.0,
                lw,
                lid_h,
                lid_t,
                -sw * 0.5,
                sw * 0.5,
                0.055,
                0.055 + sh,
            );
            let (lid_mesh, _) = lid.into_mesh(format!("{safe_id}-lid-mesh"));
            meshes.push(lid_mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-lid"),
                mesh: format!("{safe_id}-lid-mesh"),
                material: body_mat_id.clone(),
                transform: static_transform(hinge, lid_rot),
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
            let mut screen = MeshBuilder::new();
            let sz = lid_t * 0.5 + 0.003;
            screen.push_grid_uv(
                [-sw * 0.5, 0.055, sz],
                [sw * 0.5, 0.055, sz],
                [sw * 0.5, 0.055 + sh, sz],
                [-sw * 0.5, 0.055 + sh, sz],
                [0.0, 0.0, 1.0],
                [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                4,
                4,
            );
            let (s_mesh, s_uvs) = screen.into_mesh(screen_mesh_id.clone());
            meshes.push(s_mesh);
            if screen_path.is_some() {
                mesh_uvs.push(MeshUvBinding3d {
                    mesh: screen_mesh_id.clone(),
                    uv: s_uvs,
                    tangents: Vec::new(),
                });
            }
            objects.push(Object3d {
                id: format!("{safe_id}-screen"),
                mesh: screen_mesh_id.clone(),
                material: screen_mat_id.clone(),
                transform: static_transform(hinge, lid_rot),
                animations: empty_anim(),
                casts_shadow: false,
                receives_shadow: true,
            });
            let top_y = lh + lid_h * tilt_rad.cos();
            let back_z = hinge[2] + lid_h * tilt_rad.sin();
            total_bounds = Bounds3 {
                min: [-(lw as f32) * 0.5, 0.0, back_z.min(-ld * 0.5) as f32],
                max: [lw as f32 * 0.5, top_y as f32, (ld * 0.5) as f32],
            };
        }
        _ => {
            // Sleek beveled 3D showcase card / glass slab.
            let ch = 1.0;
            let cw = card_aspect;
            let cd = 0.065;
            let mut body = MeshBuilder::new();
            body.add_rounded_slab(cw, ch, cd, 0.08, 5);
            let (mesh, _) = body.into_mesh(format!("{safe_id}-body-mesh"));
            meshes.push(mesh);
            objects.push(Object3d {
                id: format!("{safe_id}-body"),
                mesh: format!("{safe_id}-body-mesh"),
                material: body_mat_id.clone(),
                transform: static_transform([0.0, ch * 0.5, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
            let mut screen = MeshBuilder::new();
            let (sw, sh) = (cw - 0.09, ch - 0.09);
            let sz = cd * 0.5 + 0.003;
            screen.push_quad_uv(
                [-sw * 0.5, -sh * 0.5, sz],
                [sw * 0.5, -sh * 0.5, sz],
                [sw * 0.5, sh * 0.5, sz],
                [-sw * 0.5, sh * 0.5, sz],
                [0.0, 0.0, 1.0],
                [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            );
            let (s_mesh, s_uvs) = screen.into_mesh(screen_mesh_id.clone());
            meshes.push(s_mesh);
            if screen_path.is_some() {
                mesh_uvs.push(MeshUvBinding3d {
                    mesh: screen_mesh_id.clone(),
                    uv: s_uvs,
                    tangents: Vec::new(),
                });
            }
            objects.push(Object3d {
                id: format!("{safe_id}-screen"),
                mesh: screen_mesh_id.clone(),
                material: screen_mat_id.clone(),
                transform: static_transform([0.0, ch * 0.5, 0.0], [0.0, 0.0, 0.0, 1.0]),
                animations: empty_anim(),
                casts_shadow: false,
                receives_shadow: true,
            });
            total_bounds = Bounds3 {
                min: [-(cw as f32) * 0.5, 0.0, -(cd as f32) * 0.5],
                max: [cw as f32 * 0.5, ch as f32, cd as f32 * 0.5 + 0.01],
            };
        }
    }

    if let Some(screen_rel) = screen_path {
        let asset_id = format!("{safe_id}-screen-tex");
        ensure_asset_registered(assets, registered_ids, &asset_id, &screen_rel, "png");
        mat_textures.push(MaterialTextureBinding3d {
            material: screen_mat_id.clone(),
            asset: asset_id.clone(),
        });
        if pbr && screen_emissive > 0.0 {
            emissive_textures.push(MaterialTextureBinding3d {
                material: screen_mat_id.clone(),
                asset: asset_id,
            });
        }
    }

    let scene3d = default_scene_shell(
        width,
        height,
        clear_rgba,
        total_bounds,
        meshes,
        materials,
        objects,
    )?;
    let content = if !mesh_uvs.is_empty() {
        Content::Scene3dTextured {
            scene: Arc::new(scene3d),
            textures: Arc::new(TextureBindings3d {
                mesh_uvs,
                materials: mat_textures,
                metallic_roughness: Vec::new(),
                emissive: emissive_textures,
                normal_maps: Vec::new(),
            }),
        }
    } else {
        Content::Scene3d {
            scene: Arc::new(scene3d),
        }
    };

    finalize_studio_scene3d(
        &el_id,
        obj,
        content,
        total_bounds,
        pbr,
        false,
        width,
        height,
        scene_start,
        scene_duration,
        asset_root,
        assets,
        registered_ids,
    )
}

// ---------------------------------------------------------------------------
// Pure-Rust 2D polygon ear-clipping with hole bridging + font glyph extrusion
// ---------------------------------------------------------------------------

struct GlyphContourBuilder {
    contours: Vec<Vec<[f64; 2]>>,
    current: Vec<[f64; 2]>,
    last: [f64; 2],
}

impl GlyphContourBuilder {
    fn new() -> Self {
        Self {
            contours: Vec::new(),
            current: Vec::new(),
            last: [0.0, 0.0],
        }
    }

    fn push_pt(&mut self, p: [f64; 2]) {
        if let Some(&prev) = self.current.last()
            && (prev[0] - p[0]).hypot(prev[1] - p[1]) < 1e-4
        {
            return;
        }
        self.current.push(p);
        self.last = p;
    }
}

impl ttf_parser::OutlineBuilder for GlyphContourBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
        self.push_pt([f64::from(x), f64::from(y)]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push_pt([f64::from(x), f64::from(y)]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p0 = self.last;
        let p1 = [f64::from(x1), f64::from(y1)];
        let p2 = [f64::from(x), f64::from(y)];
        let steps = 5;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let u = 1.0 - t;
            let px = u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0];
            let py = u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1];
            self.push_pt([px, py]);
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p0 = self.last;
        let p1 = [f64::from(x1), f64::from(y1)];
        let p2 = [f64::from(x2), f64::from(y2)];
        let p3 = [f64::from(x), f64::from(y)];
        let steps = 6;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let u = 1.0 - t;
            let px = u * u * u * p0[0]
                + 3.0 * u * u * t * p1[0]
                + 3.0 * u * t * t * p2[0]
                + t * t * t * p3[0];
            let py = u * u * u * p0[1]
                + 3.0 * u * u * t * p1[1]
                + 3.0 * u * t * t * p2[1]
                + t * t * t * p3[1];
            self.push_pt([px, py]);
        }
    }

    fn close(&mut self) {
        if self.current.len() >= 2
            && let Some(&last) = self.current.last()
        {
            let first = self.current[0];
            if (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-4 {
                self.current.pop();
            }
        }
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }
}

fn signed_area(ring: &[[f64; 2]]) -> f64 {
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum * 0.5
}

fn point_in_ring(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut j = ring.len().saturating_sub(1);
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[j];
        if ((a[1] > p[1]) != (b[1] > p[1]))
            && (p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0])
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn cross2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn point_in_tri(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    let c1 = cross2(a, b, p);
    let c2 = cross2(b, c, p);
    let c3 = cross2(c, a, p);
    c1 >= -1e-9 && c2 >= -1e-9 && c3 >= -1e-9
}

/// Bridge a CW hole into a CCW outer ring by joining the rightmost hole vertex to its nearest
/// visible outer vertex.
fn bridge_hole(outer: Vec<[f64; 2]>, hole: &[[f64; 2]]) -> Vec<[f64; 2]> {
    if hole.is_empty() || outer.is_empty() {
        return outer;
    }
    let Some((h_idx, &h_pt)) = hole
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]))
    else {
        return outer;
    };
    // Pick nearest outer vertex with x >= h_pt.x (fallback: overall nearest).
    let o_idx = outer
        .iter()
        .enumerate()
        .filter(|(_, p)| p[0] >= h_pt[0] - 1e-6)
        .min_by(|(_, a), (_, b)| {
            let da = (a[0] - h_pt[0]).hypot(a[1] - h_pt[1]);
            let db = (b[0] - h_pt[0]).hypot(b[1] - h_pt[1]);
            da.total_cmp(&db)
        })
        .or_else(|| {
            outer.iter().enumerate().min_by(|(_, a), (_, b)| {
                let da = (a[0] - h_pt[0]).hypot(a[1] - h_pt[1]);
                let db = (b[0] - h_pt[0]).hypot(b[1] - h_pt[1]);
                da.total_cmp(&db)
            })
        })
        .map(|(i, _)| i)
        .unwrap_or(0);

    let mut merged = Vec::with_capacity(outer.len() + hole.len() + 2);
    merged.extend_from_slice(&outer[..=o_idx]);
    for k in 0..hole.len() {
        merged.push(hole[(h_idx + k) % hole.len()]);
    }
    merged.push(hole[h_idx]);
    merged.push(outer[o_idx]);
    merged.extend_from_slice(&outer[o_idx + 1..]);
    merged
}

/// Deterministic ear-clipping triangulation of a simple CCW polygon.
fn triangulate_ccw(poly: &[[f64; 2]]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let mut active: Vec<usize> = (0..n).collect();
    let mut tris = Vec::with_capacity(n - 2);
    let mut guard = n * n + 8;
    while active.len() > 3 && guard > 0 {
        guard -= 1;
        let m = active.len();
        let mut clipped = false;
        for i in 0..m {
            let ia = active[(i + m - 1) % m];
            let ib = active[i];
            let ic = active[(i + 1) % m];
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            if cross2(a, b, c) <= 1e-10 {
                continue;
            }
            let mut has_inside = false;
            for &id in &active {
                if id == ia || id == ib || id == ic {
                    continue;
                }
                let p = poly[id];
                if (p[0] - a[0]).hypot(p[1] - a[1]) < 1e-8
                    || (p[0] - b[0]).hypot(p[1] - b[1]) < 1e-8
                    || (p[0] - c[0]).hypot(p[1] - c[1]) < 1e-8
                {
                    continue;
                }
                if point_in_tri(p, a, b, c) {
                    has_inside = true;
                    break;
                }
            }
            if !has_inside {
                tris.push([ia, ib, ic]);
                active.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate/collinear fallback: clip sharpest positive corner to stay bounded.
            let mut best = 0;
            let mut best_area = f64::NEG_INFINITY;
            for i in 0..m {
                let ia = active[(i + m - 1) % m];
                let ib = active[i];
                let ic = active[(i + 1) % m];
                let area = cross2(poly[ia], poly[ib], poly[ic]);
                if area > best_area {
                    best_area = area;
                    best = i;
                }
            }
            let ia = active[(best + m - 1) % m];
            let ib = active[best];
            let ic = active[(best + 1) % m];
            if best_area > 1e-12 {
                tris.push([ia, ib, ic]);
            }
            active.remove(best);
        }
    }
    if active.len() == 3 && cross2(poly[active[0]], poly[active[1]], poly[active[2]]).abs() > 1e-12
    {
        tris.push([active[0], active[1], active[2]]);
    }
    tris
}

fn extrude_contours(builder: &mut MeshBuilder, contours: Vec<Vec<[f64; 2]>>, depth: f64) {
    let hz = depth * 0.5;
    // Classify each contour by nesting parity (even = outer CCW, odd = hole CW).
    let clean: Vec<Vec<[f64; 2]>> = contours
        .into_iter()
        .filter(|c| c.len() >= 3 && signed_area(c).abs() > 1e-7)
        .collect();
    if clean.is_empty() {
        return;
    }
    let mut parents: Vec<Option<usize>> = vec![None; clean.len()];
    let mut depths: Vec<usize> = vec![0; clean.len()];
    for i in 0..clean.len() {
        let probe = clean[i][0];
        let mut best_parent: Option<(usize, f64)> = None;
        let mut nest = 0usize;
        for (j, other) in clean.iter().enumerate() {
            if i == j {
                continue;
            }
            if signed_area(other).abs() > signed_area(&clean[i]).abs()
                && point_in_ring(probe, other)
            {
                nest += 1;
                let area = signed_area(other).abs();
                if best_parent.is_none_or(|(_, a)| area < a) {
                    best_parent = Some((j, area));
                }
            }
        }
        depths[i] = nest;
        parents[i] = best_parent.map(|(idx, _)| idx);
    }

    // Build side walls for every contour (outer CCW -> outward normals; hole CW -> inward normals).
    for (i, ring) in clean.iter().enumerate() {
        let is_hole = depths[i] % 2 == 1;
        let mut oriented = ring.clone();
        let area = signed_area(&oriented);
        if (!is_hole && area < 0.0) || (is_hole && area > 0.0) {
            oriented.reverse();
        }
        let m = oriented.len();
        for k in 0..m {
            let p0 = oriented[k];
            let p1 = oriented[(k + 1) % m];
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-8 {
                continue;
            }
            let nx = dy / len;
            let ny = -dx / len;
            builder.push_quad(
                [p0[0], p0[1], -hz],
                [p0[0], p0[1], hz],
                [p1[0], p1[1], hz],
                [p1[0], p1[1], -hz],
                [nx, ny, 0.0],
            );
        }
    }

    // Triangulate each outer ring together with its direct holes for front (+Z) and back (-Z) caps.
    for (i, ring) in clean.iter().enumerate() {
        if !depths[i].is_multiple_of(2) {
            continue;
        }
        let mut poly = ring.clone();
        if signed_area(&poly) < 0.0 {
            poly.reverse();
        }
        let mut holes: Vec<Vec<[f64; 2]>> = clean
            .iter()
            .enumerate()
            .filter(|&(j, _)| depths[j] == depths[i] + 1 && parents[j] == Some(i))
            .map(|(_, h)| {
                let mut r = h.clone();
                if signed_area(&r) > 0.0 {
                    r.reverse();
                }
                r
            })
            .collect();
        // Bridge rightmost holes first for clean non-crossing seams.
        holes.sort_by(|a, b| {
            let max_a = a.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            let max_b = b.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            max_b.total_cmp(&max_a)
        });
        for hole in &holes {
            poly = bridge_hole(poly, hole);
        }
        let tris = triangulate_ccw(&poly);
        let front_base = builder.vertices.len() as u32;
        for &p in &poly {
            builder.push_vertex([p[0], p[1], hz], [0.0, 0.0, 1.0], [0.5, 0.5]);
        }
        for [a, b, c] in &tris {
            builder.triangles.push([
                front_base + *a as u32,
                front_base + *b as u32,
                front_base + *c as u32,
            ]);
        }
        let back_base = builder.vertices.len() as u32;
        for &p in &poly {
            builder.push_vertex([p[0], p[1], -hz], [0.0, 0.0, -1.0], [0.5, 0.5]);
        }
        for [a, b, c] in &tris {
            builder.triangles.push([
                back_base + *a as u32,
                back_base + *c as u32,
                back_base + *b as u32,
            ]);
        }
    }
}

fn shape_contours(shape: &str) -> Result<Vec<Vec<[f64; 2]>>, String> {
    match shape {
        "star" => {
            let mut ring = Vec::with_capacity(10);
            for i in 0..10 {
                let angle = PI * 0.5 + (i as f64) * PI / 5.0;
                let r = if i % 2 == 0 { 0.85 } else { 0.36 };
                ring.push([r * angle.cos(), r * angle.sin()]);
            }
            Ok(vec![ring])
        }
        "hex" => {
            let mut ring = Vec::with_capacity(6);
            for i in 0..6 {
                let angle = (i as f64) * PI / 3.0 + PI / 6.0;
                ring.push([0.82 * angle.cos(), 0.82 * angle.sin()]);
            }
            Ok(vec![ring])
        }
        "ring" => {
            let segs = 32;
            let mut outer = Vec::with_capacity(segs);
            let mut inner = Vec::with_capacity(segs);
            for i in 0..segs {
                let a = (i as f64 / segs as f64) * 2.0 * PI;
                outer.push([0.85 * a.cos(), 0.85 * a.sin()]);
                inner.push([0.50 * a.cos(), -0.50 * a.sin()]);
            }
            Ok(vec![outer, inner])
        }
        "rounded_box" => {
            let mut ring = Vec::new();
            let (ix, iy, r, segs) = (0.48, 0.48, 0.24, 6);
            let corners = [
                (ix, iy, 0.0, PI * 0.5),
                (-ix, iy, PI * 0.5, PI),
                (-ix, -iy, PI, PI * 1.5),
                (ix, -iy, PI * 1.5, PI * 2.0),
            ];
            for (cx, cy, a0, a1) in corners {
                for s in 0..=segs {
                    let a = a0 + (a1 - a0) * (s as f64 / segs as f64);
                    ring.push([cx + r * a.cos(), cy + r * a.sin()]);
                }
            }
            Ok(vec![ring])
        }
        other => Err(format!(
            "extrude_3d shape `{other}` must be `star`, `hex`, `ring`, or `rounded_box`"
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_extrude_3d(
    obj: &mut Map<String, Value>,
    base: &Path,
    asset_root: &Path,
    default_font_path: Option<&str>,
    comp_width: u32,
    comp_height: u32,
    scene_start: u32,
    scene_duration: u32,
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let el_id = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or("extrude_3d element requires string `id`")?
        .to_owned();
    let safe_id = sanitize_asset_stem(&el_id);
    let text = obj
        .remove("text")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("extrude_3d `{el_id}` `text` must be a string"))
        })
        .transpose()?;
    let shape = obj
        .remove("shape")
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("extrude_3d `{el_id}` `shape` must be a string"))
        })
        .transpose()?;
    let font_path_override = obj
        .remove("font_path")
        .map(|v| {
            let s = v
                .as_str()
                .ok_or_else(|| format!("extrude_3d `{el_id}` `font_path` must be a string"))?;
            if !rve_scene::safe_relative_path(s) {
                return Err(format!(
                    "extrude_3d `{el_id}` `font_path` `{s}` must be a safe relative path"
                ));
            }
            Ok(s.to_owned())
        })
        .transpose()?;
    let depth = parse_f32_opt(obj, "depth", 0.28, 0.02, 2.0, &el_id)? as f64;
    let letter_spacing = parse_f32_opt(obj, "letter_spacing", 0.04, -0.2, 1.0, &el_id)? as f64;
    let color = parse_rgb_opt(obj, "color", [0.88, 0.72, 0.34], &el_id)?;
    let emissive = parse_rgb_opt(obj, "emissive", [0.0, 0.0, 0.0], &el_id)?;
    let metallic = parse_f32_opt(obj, "metallic", 0.88, 0.0, 1.0, &el_id)?;
    let roughness = parse_f32_opt(obj, "roughness", 0.20, 0.045, 1.0, &el_id)?;
    let pbr = obj
        .remove("pbr")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| format!("extrude_3d `{el_id}` `pbr` must be boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    let (width, height, clear_rgba) = parse_dimensions(obj, comp_width, comp_height, &el_id)?;

    let mut builder = MeshBuilder::new();
    if let Some(text_str) = text {
        if text_str.trim().is_empty() || text_str.chars().count() > 24 {
            return Err(format!(
                "extrude_3d `{el_id}` `text` must be 1..=24 characters"
            ));
        }
        let font_rel = font_path_override
            .as_deref()
            .or(default_font_path)
            .ok_or_else(|| {
                format!("extrude_3d `{el_id}` requires a composition `font.path` or `font_path`")
            })?;
        let font_bytes = fs::read(base.join(font_rel))
            .map_err(|e| format!("extrude_3d `{el_id}` cannot read font `{font_rel}`: {e}"))?;
        let face = ttf_parser::Face::parse(&font_bytes, 0)
            .map_err(|e| format!("extrude_3d `{el_id}` invalid font `{font_rel}`: {e}"))?;
        let upem = f64::from(face.units_per_em().max(1));
        let scale = 1.0 / upem;

        let mut cursor_x = 0.0_f64;
        let mut all_contours: Vec<Vec<[f64; 2]>> = Vec::new();
        for ch in text_str.chars() {
            if let Some(gid) = face.glyph_index(ch) {
                let mut outline = GlyphContourBuilder::new();
                if face.outline_glyph(gid, &mut outline).is_some() {
                    for mut ring in outline.contours {
                        for p in &mut ring {
                            p[0] = p[0] * scale + cursor_x;
                            p[1] *= scale;
                        }
                        all_contours.push(ring);
                    }
                }
                let adv = face
                    .glyph_hor_advance(gid)
                    .map(f64::from)
                    .unwrap_or(upem * 0.5)
                    * scale;
                cursor_x += adv + letter_spacing;
            } else {
                cursor_x += 0.35 + letter_spacing;
            }
        }
        if all_contours.is_empty() {
            return Err(format!("extrude_3d `{el_id}` produced no glyph outlines"));
        }
        // Center horizontally around X = 0 and lift bottom to Y = 0.
        let (mut min_x, mut max_x, mut min_y) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY);
        for ring in &all_contours {
            for p in ring {
                min_x = min_x.min(p[0]);
                max_x = max_x.max(p[0]);
                min_y = min_y.min(p[1]);
            }
        }
        let cx = (min_x + max_x) * 0.5;
        for ring in &mut all_contours {
            for p in ring {
                p[0] -= cx;
                p[1] -= min_y;
            }
        }
        extrude_contours(&mut builder, all_contours, depth);
    } else {
        let shape_name = shape.as_deref().unwrap_or("star");
        let mut contours = shape_contours(shape_name)?;
        let min_y = contours
            .iter()
            .flatten()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min);
        for ring in &mut contours {
            for p in ring {
                p[1] -= min_y;
            }
        }
        extrude_contours(&mut builder, contours, depth);
    }

    if builder.triangles.is_empty() {
        return Err(format!("extrude_3d `{el_id}` generated empty geometry"));
    }
    let bounds = builder.bounds();
    let mesh_id = format!("{safe_id}-extrude-mesh");
    let mat_id = format!("{safe_id}-extrude-mat");
    let (mesh, _) = builder.into_mesh(mesh_id.clone());
    let material = Material3d {
        id: mat_id.clone(),
        base_rgba: [color[0], color[1], color[2], 1.0],
        alpha: AlphaMode3d::Opaque {},
        diffuse: f64::from(1.0 - metallic),
        specular_rgb: [0.8, 0.8, 0.85],
        shininess: 128.0,
        cull: CullMode3d::Back,
        pbr: pbr.then_some(PbrMaterial3d {
            metallic,
            roughness,
            emissive_rgb: emissive,
            normal_scale: 1.0,
            ..Default::default()
        }),
    };
    let object = Object3d {
        id: format!("{safe_id}-extrude"),
        mesh: mesh_id,
        material: mat_id,
        transform: static_transform([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
        animations: empty_anim(),
        casts_shadow: true,
        receives_shadow: true,
    };
    let scene3d = default_scene_shell(
        width,
        height,
        clear_rgba,
        bounds,
        vec![mesh],
        vec![material],
        vec![object],
    )?;
    let content = Content::Scene3d {
        scene: Arc::new(scene3d),
    };
    finalize_studio_scene3d(
        &el_id,
        obj,
        content,
        bounds,
        pbr,
        false,
        width,
        height,
        scene_start,
        scene_duration,
        asset_root,
        assets,
        registered_ids,
    )
}

fn primitive_local_bounds(source: &MeshSource3d) -> ([f64; 3], [f64; 3]) {
    match source {
        MeshSource3d::Box { size } => (
            [-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5],
            [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
        ),
        MeshSource3d::Plane { size } => (
            [-size[0] * 0.5, 0.0, -size[1] * 0.5],
            [size[0] * 0.5, 0.0, size[1] * 0.5],
        ),
        MeshSource3d::UvSphere { radius, .. } => ([-*radius, -*radius, -*radius], [*radius; 3]),
        MeshSource3d::Cylinder {
            radius_top,
            radius_bottom,
            height,
            ..
        } => {
            let r = radius_top.max(*radius_bottom);
            ([-r, -height * 0.5, -r], [r, height * 0.5, r])
        }
        MeshSource3d::Torus {
            major_radius,
            minor_radius,
            ..
        } => {
            let r = major_radius + minor_radius;
            ([-r, -*minor_radius, -r], [r, *minor_radius, r])
        }
        MeshSource3d::Capsule {
            radius,
            cylinder_height,
            ..
        } => {
            let hy = cylinder_height * 0.5 + radius;
            ([-*radius, -hy, -*radius], [*radius, hy, *radius])
        }
        MeshSource3d::Revolve { profile, .. } => {
            let max_r = profile.iter().map(|p| p[0]).fold(0.0_f64, f64::max);
            let min_y = profile.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_y = profile
                .iter()
                .map(|p| p[1])
                .fold(f64::NEG_INFINITY, f64::max);
            ([-max_r, min_y, -max_r], [max_r, max_y, max_r])
        }
        MeshSource3d::BevelBox { size, .. } => (
            [-size[0] * 0.5, -size[1] * 0.5, -size[2] * 0.5],
            [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
        ),
        MeshSource3d::Sweep { path, radius, .. } => {
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for p in path {
                for i in 0..3 {
                    mn[i] = mn[i].min(p[i] - radius);
                    mx[i] = mx[i].max(p[i] + radius);
                }
            }
            (mn, mx)
        }
        MeshSource3d::Loft { rings } => {
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for ring in rings {
                for p in ring {
                    for i in 0..3 {
                        mn[i] = mn[i].min(p[i]);
                        mx[i] = mx[i].max(p[i]);
                    }
                }
            }
            (mn, mx)
        }
        MeshSource3d::Heightfield {
            size, amplitude, ..
        } => (
            [-size[0] * 0.5, -*amplitude, -size[1] * 0.5],
            [size[0] * 0.5, *amplitude, size[1] * 0.5],
        ),
        MeshSource3d::Indexed { vertices, .. } | MeshSource3d::SkinnedIndexed { vertices, .. } => {
            let mut mn = [f64::INFINITY; 3];
            let mut mx = [f64::NEG_INFINITY; 3];
            for v in vertices {
                for i in 0..3 {
                    mn[i] = mn[i].min(v.position[i]);
                    mx[i] = mx[i].max(v.position[i]);
                }
            }
            (mn, mx)
        }
    }
}

struct MaterialPreset {
    color: [f32; 3],
    metallic: f32,
    roughness: f32,
    emissive: [f32; 3],
    sheen: f32,
    toon_bands: u32,
    outline: f32,
    transmission: f32,
    ior: f32,
}

fn pbr_material_preset(name: &str) -> Result<MaterialPreset, String> {
    let base = |color, metallic, roughness, emissive, sheen, toon_bands, outline| MaterialPreset {
        color,
        metallic,
        roughness,
        emissive,
        sheen,
        toon_bands,
        outline,
        transmission: 0.0,
        ior: 1.5,
    };
    let p = match name.trim().to_ascii_lowercase().as_str() {
        "brushed_steel" => base([0.74, 0.77, 0.81], 0.92, 0.26, [0.0; 3], 0.0, 0, 0.0),
        "gold" => base([0.95, 0.76, 0.34], 0.96, 0.20, [0.0; 3], 0.0, 0, 0.0),
        "copper" => base([0.88, 0.50, 0.35], 0.94, 0.28, [0.0; 3], 0.0, 0, 0.0),
        "matte_clay" => base([0.76, 0.56, 0.44], 0.0, 0.86, [0.0; 3], 0.35, 0, 0.0),
        "ceramic" => base([0.92, 0.91, 0.88], 0.0, 0.14, [0.0; 3], 0.0, 0, 0.0),
        "warm_wood" => base([0.48, 0.30, 0.16], 0.0, 0.58, [0.0; 3], 0.10, 0, 0.0),
        "felt" => base([0.28, 0.38, 0.52], 0.0, 0.94, [0.0; 3], 0.75, 0, 0.0),
        "wet_asphalt" => base([0.11, 0.12, 0.14], 0.0, 0.16, [0.0; 3], 0.0, 0, 0.0),
        "frosted_glass" => MaterialPreset {
            color: [0.80, 0.90, 0.96],
            metallic: 0.02,
            roughness: 0.26,
            emissive: [0.02, 0.04, 0.06],
            sheen: 0.20,
            toon_bands: 0,
            outline: 0.0,
            transmission: 0.65,
            ior: 1.52,
        },
        "clear_glass" => MaterialPreset {
            color: [0.88, 0.95, 0.99],
            metallic: 0.0,
            roughness: 0.05,
            emissive: [0.0; 3],
            sheen: 0.0,
            toon_bands: 0,
            outline: 0.0,
            transmission: 0.92,
            ior: 1.52,
        },
        "obsidian" => base([0.06, 0.07, 0.09], 0.12, 0.10, [0.0; 3], 0.0, 0, 0.0),
        "neon_cyan" => base(
            [0.18, 0.92, 0.98],
            0.0,
            0.25,
            [0.18, 0.92, 0.98],
            0.0,
            0,
            0.0,
        ),
        "toon_ink" => base([0.85, 0.62, 0.32], 0.0, 0.75, [0.0; 3], 0.15, 4, 0.85),
        other => {
            return Err(format!(
                "unsupported PBR material preset `{other}` (expected brushed_steel, gold, copper, matte_clay, ceramic, warm_wood, felt, wet_asphalt, frosted_glass, clear_glass, obsidian, neon_cyan, toon_ink)"
            ));
        }
    };
    Ok(p)
}

fn look_at_quat_xyzw(eye: [f64; 3], target: [f64; 3], up_hint: [f64; 3]) -> [f64; 4] {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let z = norm(sub(eye, target));
    let x = norm(cross(up_hint, z));
    let y = cross(z, x);
    let (m00, m01, m02) = (x[0], y[0], z[0]);
    let (m10, m11, m12) = (x[1], y[1], z[1]);
    let (m20, m21, m22) = (x[2], y[2], z[2]);
    let trace = m00 + m11 + m22;
    let (qx, qy, qz, qw) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        ((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        (0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        ((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        ((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
    };
    let len = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt().max(1e-12);
    [qx / len, qy / len, qz / len, qw / len]
}

fn parse_hex_rgb(hex: &str) -> [f32; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        )
    {
        return [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        ];
    }
    [0.75, 0.78, 0.84]
}

fn parse_vec3_opt(v: Option<&Value>, default: [f64; 3]) -> [f64; 3] {
    v.and_then(Value::as_array)
        .filter(|a| a.len() == 3)
        .and_then(|a| Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?]))
        .unwrap_or(default)
}

#[allow(clippy::too_many_arguments)]
fn expand_stage_3d(
    obj: &mut Map<String, Value>,
    asset_root: &Path,
    comp_width: u32,
    comp_height: u32,
    scene_start: u32,
    scene_duration: u32,
    assets: &mut Vec<Value>,
    registered_ids: &mut BTreeSet<String>,
) -> Result<(), String> {
    let el_id = obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("stage-3d")
        .to_owned();
    let safe_id = sanitize_asset_stem(&el_id);
    obj.entry("x".to_owned()).or_insert_with(|| json!(0.0));
    obj.entry("y".to_owned()).or_insert_with(|| json!(0.0));
    let width = obj
        .remove("width")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(comp_width);
    let height = obj
        .remove("height")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(comp_height);
    let clear_rgba = obj
        .remove("clear_color")
        .and_then(|v| v.as_str().map(str::to_owned))
        .map(|hex| {
            let rgb = parse_hex_rgb(&hex);
            [rgb[0], rgb[1], rgb[2], 1.0]
        })
        .unwrap_or([0.0, 0.0, 0.0, 0.0]);
    let pbr = obj.remove("pbr").and_then(|v| v.as_bool()).unwrap_or(true);
    let items = obj
        .remove("objects")
        .and_then(|v| v.as_array().cloned())
        .ok_or_else(|| format!("stage_3d `{el_id}` requires an `objects` array"))?;
    if items.is_empty() {
        return Err(format!("stage_3d `{el_id}` requires at least one object"));
    }

    let mut meshes = Vec::new();
    let mut materials = Vec::new();
    let mut objects = Vec::new();
    let mut placed_bounds: std::collections::BTreeMap<String, ([f64; 3], [f64; 3])> =
        std::collections::BTreeMap::new();
    let mut scene_min = [f64::INFINITY; 3];
    let mut scene_max = [f64::NEG_INFINITY; 3];

    for (idx, item) in items.iter().enumerate() {
        let Some(map) = item.as_object() else {
            return Err(format!(
                "stage_3d `{el_id}` objects[{idx}] must be an object"
            ));
        };
        let raw_id = map
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("obj-{idx}"));
        let item_stem = sanitize_asset_stem(&raw_id);
        let shape = map.get("shape").and_then(Value::as_str).unwrap_or("box");
        let mut source = match shape {
            "box" => MeshSource3d::Box {
                size: parse_vec3_opt(map.get("size"), [1.0, 1.0, 1.0]),
            },
            "plane" => {
                let s = map
                    .get("size")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some([a[0].as_f64()?, a[1].as_f64()?]))
                    .unwrap_or([4.0, 4.0]);
                MeshSource3d::Plane { size: s }
            }
            "sphere" | "uv_sphere" => MeshSource3d::UvSphere {
                radius: map.get("radius").and_then(Value::as_f64).unwrap_or(0.5),
                longitudes: map.get("longitudes").and_then(Value::as_u64).unwrap_or(24) as u32,
                latitudes: map.get("latitudes").and_then(Value::as_u64).unwrap_or(16) as u32,
            },
            "cylinder" => {
                let r = map.get("radius").and_then(Value::as_f64).unwrap_or(0.5);
                MeshSource3d::Cylinder {
                    radius_top: map.get("radius_top").and_then(Value::as_f64).unwrap_or(r),
                    radius_bottom: map
                        .get("radius_bottom")
                        .and_then(Value::as_f64)
                        .unwrap_or(r),
                    height: map.get("height").and_then(Value::as_f64).unwrap_or(1.0),
                    radial_segments: map
                        .get("radial_segments")
                        .and_then(Value::as_u64)
                        .unwrap_or(24) as u32,
                }
            }
            "cone" => MeshSource3d::Cylinder {
                radius_top: 0.0,
                radius_bottom: map.get("radius").and_then(Value::as_f64).unwrap_or(0.5),
                height: map.get("height").and_then(Value::as_f64).unwrap_or(1.0),
                radial_segments: map
                    .get("radial_segments")
                    .and_then(Value::as_u64)
                    .unwrap_or(24) as u32,
            },
            "torus" => MeshSource3d::Torus {
                major_radius: map
                    .get("major_radius")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.75),
                minor_radius: map
                    .get("minor_radius")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.25),
                major_segments: map
                    .get("major_segments")
                    .and_then(Value::as_u64)
                    .unwrap_or(32) as u32,
                minor_segments: map
                    .get("minor_segments")
                    .and_then(Value::as_u64)
                    .unwrap_or(16) as u32,
            },
            "capsule" => MeshSource3d::Capsule {
                radius: map.get("radius").and_then(Value::as_f64).unwrap_or(0.35),
                cylinder_height: map
                    .get("cylinder_height")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.8),
                radial_segments: map
                    .get("radial_segments")
                    .and_then(Value::as_u64)
                    .unwrap_or(24) as u32,
                rings: map.get("rings").and_then(Value::as_u64).unwrap_or(8) as u32,
            },
            "revolve" => {
                let profile = map
                    .get("profile")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        format!("stage_3d `{el_id}` object `{raw_id}` revolve requires `profile`")
                    })?
                    .iter()
                    .map(|p| {
                        let arr = p.as_array().filter(|a| a.len() == 2).ok_or_else(|| {
                            format!("stage_3d `{el_id}` revolve profile point must be [r, y]")
                        })?;
                        Ok([
                            arr[0].as_f64().unwrap_or(0.0),
                            arr[1].as_f64().unwrap_or(0.0),
                        ])
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                MeshSource3d::Revolve {
                    profile,
                    radial_segments: map
                        .get("radial_segments")
                        .and_then(Value::as_u64)
                        .unwrap_or(24) as u32,
                }
            }
            "bevel_box" => {
                let size = parse_vec3_opt(map.get("size"), [1.0, 1.0, 1.0]);
                let min_axis = size[0].min(size[1]).min(size[2]);
                let bevel = map
                    .get("bevel")
                    .and_then(Value::as_f64)
                    .unwrap_or((min_axis * 0.12).min(0.15));
                MeshSource3d::BevelBox {
                    size,
                    bevel,
                    segments: map.get("segments").and_then(Value::as_u64).unwrap_or(3) as u32,
                }
            }
            "sweep" => {
                let path = map
                    .get("path")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        format!("stage_3d `{el_id}` object `{raw_id}` sweep requires `path`")
                    })?
                    .iter()
                    .map(|p| {
                        let arr = p.as_array().filter(|a| a.len() == 3).ok_or_else(|| {
                            format!("stage_3d `{el_id}` sweep path point must be [x, y, z]")
                        })?;
                        Ok([
                            arr[0].as_f64().unwrap_or(0.0),
                            arr[1].as_f64().unwrap_or(0.0),
                            arr[2].as_f64().unwrap_or(0.0),
                        ])
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                MeshSource3d::Sweep {
                    path,
                    radius: map.get("radius").and_then(Value::as_f64).unwrap_or(0.12),
                    radial_segments: map
                        .get("radial_segments")
                        .and_then(Value::as_u64)
                        .unwrap_or(16) as u32,
                }
            }
            "loft" => {
                let rings = map
                    .get("rings")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        format!("stage_3d `{el_id}` object `{raw_id}` loft requires `rings`")
                    })?
                    .iter()
                    .map(|ring| {
                        let pts = ring.as_array().ok_or_else(|| {
                            format!("stage_3d `{el_id}` loft ring must be an array of [x, y, z]")
                        })?;
                        pts.iter()
                            .map(|p| {
                                let arr =
                                    p.as_array().filter(|a| a.len() == 3).ok_or_else(|| {
                                        format!("stage_3d `{el_id}` loft point must be [x, y, z]")
                                    })?;
                                Ok([
                                    arr[0].as_f64().unwrap_or(0.0),
                                    arr[1].as_f64().unwrap_or(0.0),
                                    arr[2].as_f64().unwrap_or(0.0),
                                ])
                            })
                            .collect::<Result<Vec<_>, String>>()
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                MeshSource3d::Loft { rings }
            }
            "heightfield" => {
                let s = map
                    .get("size")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some([a[0].as_f64()?, a[1].as_f64()?]))
                    .unwrap_or([6.0, 6.0]);
                let subs = map
                    .get("subdivisions")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .and_then(|a| Some([a[0].as_u64()? as u32, a[1].as_u64()? as u32]))
                    .unwrap_or([24, 24]);
                MeshSource3d::Heightfield {
                    size: s,
                    subdivisions: subs,
                    amplitude: map.get("amplitude").and_then(Value::as_f64).unwrap_or(0.45),
                    frequency: map.get("frequency").and_then(Value::as_f64).unwrap_or(3.0),
                    seed: map.get("seed").and_then(Value::as_u64).unwrap_or(1),
                }
            }
            "stairs" => {
                let steps = map
                    .get("steps")
                    .and_then(Value::as_u64)
                    .unwrap_or(6)
                    .clamp(2, 32) as usize;
                let w = map
                    .get("width")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.4)
                    .max(0.1);
                let h = map
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.2)
                    .max(0.1);
                let d = map
                    .get("depth")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.8)
                    .max(0.1);
                let step_h = h / (steps as f64);
                let step_d = d / (steps as f64);
                let mut b = MeshBuilder::new();
                for s in 0..steps {
                    let cur_h = step_h * ((s + 1) as f64);
                    let cz = -d * 0.5 + step_d * ((s as f64) + 0.5);
                    b.add_box(0.0, cur_h * 0.5, cz, w, cur_h, step_d);
                }
                MeshSource3d::Indexed {
                    vertices: b.vertices,
                    triangles: b.triangles,
                }
            }
            "arch" => {
                let radius = map
                    .get("radius")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .max(0.1);
                let tube_r = map
                    .get("thickness")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.18)
                    .max(0.02);
                let leg_h = map
                    .get("leg_height")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.8)
                    .max(0.0);
                let segs = map
                    .get("segments")
                    .and_then(Value::as_u64)
                    .unwrap_or(16)
                    .clamp(4, 48) as usize;
                let mut path = Vec::with_capacity(segs + 3);
                if leg_h > 0.0 {
                    path.push([-radius, 0.0, 0.0]);
                }
                for i in 0..=segs {
                    let a = PI * (1.0 - (i as f64) / (segs as f64));
                    path.push([radius * a.cos(), leg_h + radius * a.sin(), 0.0]);
                }
                if leg_h > 0.0 {
                    path.push([radius, 0.0, 0.0]);
                }
                MeshSource3d::Sweep {
                    path,
                    radius: tube_r,
                    radial_segments: 12,
                }
            }
            "tree" => {
                // Deterministic L-system procedural tree: tapered trunk, branching limbs, and canopy boxes.
                let height = map
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(2.2)
                    .clamp(0.4, 12.0);
                let trunk_r = map
                    .get("trunk_radius")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.12)
                    .clamp(0.02, 1.0);
                let branches = map
                    .get("branches")
                    .and_then(Value::as_u64)
                    .unwrap_or(4)
                    .clamp(2, 8) as usize;
                let seed = map.get("seed").and_then(Value::as_u64).unwrap_or(1);
                let mut b = MeshBuilder::new();
                let trunk_h = height * 0.55;
                b.add_box(
                    0.0,
                    trunk_h * 0.5,
                    0.0,
                    trunk_r * 2.0,
                    trunk_h,
                    trunk_r * 2.0,
                );
                // Central crown + radiating branch/canopy clusters.
                let crown_s = height * 0.34;
                b.add_box(0.0, height * 0.78, 0.0, crown_s, crown_s * 0.85, crown_s);
                for k in 0..branches {
                    let h_mix = (((seed.wrapping_add(k as u64)).wrapping_mul(0x9E37_79B9)) >> 24)
                        as f64
                        / 16_777_216.0;
                    let angle =
                        std::f64::consts::TAU * (k as f64) / (branches as f64) + h_mix * 0.4;
                    let reach = height * (0.24 + (h_mix.fract()) * 0.12);
                    let bx = reach * angle.cos();
                    let bz = reach * angle.sin();
                    let by = height * (0.58 + (k % 2) as f64 * 0.14);
                    let limb_s = crown_s * 0.65;
                    b.add_box(
                        bx * 0.5,
                        by - limb_s * 0.25,
                        bz * 0.5,
                        trunk_r * 1.1,
                        trunk_r * 1.1,
                        reach,
                    );
                    b.add_box(bx, by, bz, limb_s, limb_s * 0.8, limb_s);
                }
                MeshSource3d::Indexed {
                    vertices: b.vertices,
                    triangles: b.triangles,
                }
            }
            other => {
                return Err(format!(
                    "stage_3d `{el_id}` unsupported shape `{other}` (expected box, plane, sphere, cylinder, cone, torus, capsule, revolve, bevel_box, sweep, loft, heightfield, stairs, arch, tree)"
                ));
            }
        };

        if let Some(csg_val) = map.get("csg") {
            let ops: Vec<&serde_json::Map<String, Value>> = if let Some(arr) = csg_val.as_array() {
                arr.iter().filter_map(Value::as_object).collect()
            } else if let Some(obj) = csg_val.as_object() {
                vec![obj]
            } else {
                return Err(format!(
                    "stage_3d `{el_id}` object `{raw_id}` `csg` must be an object or array of objects"
                ));
            };
            for csg_spec in ops {
                let op_str = csg_spec
                    .get("op")
                    .and_then(Value::as_str)
                    .unwrap_or("subtract");
                let op = crate::csg3d::CsgOp::parse(op_str)?;
                let tool_map = csg_spec.get("tool").and_then(Value::as_object).ok_or_else(
                    || {
                        format!(
                            "stage_3d `{el_id}` object `{raw_id}` `csg` requires a `tool` object"
                        )
                    },
                )?;
                let tool_shape = tool_map
                    .get("shape")
                    .and_then(Value::as_str)
                    .unwrap_or("box");
                let tool_mesh = match tool_shape {
                    "box" => MeshSource3d::Box {
                        size: parse_vec3_opt(tool_map.get("size"), [0.5, 0.5, 0.5]),
                    },
                    "sphere" | "uv_sphere" => MeshSource3d::UvSphere {
                        radius: tool_map
                            .get("radius")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.4),
                        longitudes: tool_map
                            .get("longitudes")
                            .and_then(Value::as_u64)
                            .unwrap_or(16) as u32,
                        latitudes: tool_map
                            .get("latitudes")
                            .and_then(Value::as_u64)
                            .unwrap_or(12) as u32,
                    },
                    "cylinder" => {
                        let r = tool_map
                            .get("radius")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.35);
                        MeshSource3d::Cylinder {
                            radius_top: tool_map
                                .get("radius_top")
                                .and_then(Value::as_f64)
                                .unwrap_or(r),
                            radius_bottom: tool_map
                                .get("radius_bottom")
                                .and_then(Value::as_f64)
                                .unwrap_or(r),
                            height: tool_map
                                .get("height")
                                .and_then(Value::as_f64)
                                .unwrap_or(1.5),
                            radial_segments: tool_map
                                .get("radial_segments")
                                .and_then(Value::as_u64)
                                .unwrap_or(16) as u32,
                        }
                    }
                    "cone" => MeshSource3d::Cylinder {
                        radius_top: 0.0,
                        radius_bottom: tool_map
                            .get("radius")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.4),
                        height: tool_map
                            .get("height")
                            .and_then(Value::as_f64)
                            .unwrap_or(1.0),
                        radial_segments: tool_map
                            .get("radial_segments")
                            .and_then(Value::as_u64)
                            .unwrap_or(16) as u32,
                    },
                    "capsule" => MeshSource3d::Capsule {
                        radius: tool_map
                            .get("radius")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.25),
                        cylinder_height: tool_map
                            .get("cylinder_height")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.6),
                        radial_segments: tool_map
                            .get("radial_segments")
                            .and_then(Value::as_u64)
                            .unwrap_or(16) as u32,
                        rings: tool_map.get("rings").and_then(Value::as_u64).unwrap_or(6) as u32,
                    },
                    other => {
                        return Err(format!(
                            "stage_3d `{el_id}` object `{raw_id}` unsupported csg tool shape `{other}` (expected box, sphere, cylinder, cone, capsule)"
                        ));
                    }
                };
                let tool_pos = parse_vec3_opt(tool_map.get("position"), [0.0, 0.0, 0.0]);
                let tool_scale = parse_vec3_opt(tool_map.get("scale"), [1.0, 1.0, 1.0]);
                source = crate::csg3d::apply_csg(&source, &tool_mesh, tool_pos, tool_scale, op)?;
            }
        }

        let (lmin, lmax) = primitive_local_bounds(&source);
        let scale = parse_vec3_opt(map.get("scale"), [1.0, 1.0, 1.0]);
        let smin = [lmin[0] * scale[0], lmin[1] * scale[1], lmin[2] * scale[2]];
        let smax = [lmax[0] * scale[0], lmax[1] * scale[1], lmax[2] * scale[2]];

        let mut base_pos = parse_vec3_opt(map.get("position"), [0.0, 0.0, 0.0]);
        if let Some(on_val) = map.get("on").and_then(Value::as_object) {
            let target = on_val
                .get("target")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    format!("stage_3d `{el_id}` object `{raw_id}` `on` requires `target`")
                })?;
            let (tmin, tmax) = placed_bounds.get(target).copied().ok_or_else(|| {
                format!(
                    "stage_3d `{el_id}` object `{raw_id}` `on.target` `{target}` must appear earlier in `objects`"
                )
            })?;
            let tcx = (tmin[0] + tmax[0]) * 0.5;
            let tcy = (tmin[1] + tmax[1]) * 0.5;
            let tcz = (tmin[2] + tmax[2]) * 0.5;
            let face = on_val.get("face").and_then(Value::as_str).unwrap_or("top");
            let offset = parse_vec3_opt(on_val.get("offset"), [0.0, 0.0, 0.0]);
            base_pos = match face {
                "top" => [
                    tcx + offset[0],
                    tmax[1] - smin[1] + offset[1],
                    tcz + offset[2],
                ],
                "bottom" => [
                    tcx + offset[0],
                    tmin[1] - smax[1] + offset[1],
                    tcz + offset[2],
                ],
                "right" => [
                    tmax[0] - smin[0] + offset[0],
                    tcy + offset[1],
                    tcz + offset[2],
                ],
                "left" => [
                    tmin[0] - smax[0] + offset[0],
                    tcy + offset[1],
                    tcz + offset[2],
                ],
                "front" => [
                    tcx + offset[0],
                    tcy + offset[1],
                    tmax[2] - smin[2] + offset[2],
                ],
                "back" => [
                    tcx + offset[0],
                    tcy + offset[1],
                    tmin[2] - smax[2] + offset[2],
                ],
                other => {
                    return Err(format!(
                        "stage_3d `{el_id}` object `{raw_id}` unsupported `on.face` `{other}`"
                    ));
                }
            };
        }

        let mesh_id = format!("{safe_id}-{item_stem}-mesh");
        let mat_id = format!("{safe_id}-{item_stem}-mat");
        meshes.push(Mesh3d {
            id: mesh_id.clone(),
            source,
        });
        let preset = match map.get("material").and_then(Value::as_str) {
            Some(name) => Some(pbr_material_preset(name)?),
            None => None,
        };
        let color = map
            .get("color")
            .and_then(Value::as_str)
            .map(parse_hex_rgb)
            .unwrap_or_else(|| preset.as_ref().map_or([0.75, 0.78, 0.84], |p| p.color));
        let metallic = map
            .get("metallic")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(0.15, |p| p.metallic))
            .clamp(0.0, 1.0);
        let roughness = map
            .get("roughness")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(0.45, |p| p.roughness))
            .clamp(0.04, 1.0);
        let emissive = map
            .get("emissive")
            .and_then(Value::as_str)
            .map(parse_hex_rgb)
            .unwrap_or_else(|| preset.as_ref().map_or([0.0, 0.0, 0.0], |p| p.emissive));
        let sheen = map
            .get("sheen")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(0.0, |p| p.sheen))
            .clamp(0.0, 1.0);
        let outline = map
            .get("outline")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(0.0, |p| p.outline))
            .clamp(0.0, 1.0);
        let toon_bands = map
            .get("toon_bands")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or_else(|| preset.as_ref().map_or(0, |p| p.toon_bands))
            .min(16);
        let transmission = map
            .get("transmission")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(0.0, |p| p.transmission))
            .clamp(0.0, 1.0);
        let ior = map
            .get("ior")
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .unwrap_or_else(|| preset.as_ref().map_or(1.5, |p| p.ior))
            .clamp(1.0, 2.5);
        materials.push(Material3d {
            id: mat_id.clone(),
            base_rgba: [color[0], color[1], color[2], 1.0],
            alpha: if transmission > 0.0 {
                AlphaMode3d::Blend {}
            } else {
                AlphaMode3d::Opaque {}
            },
            diffuse: f64::from(1.0 - metallic),
            specular_rgb: [0.8, 0.8, 0.85],
            shininess: 128.0,
            cull: CullMode3d::Back,
            pbr: pbr.then_some(PbrMaterial3d {
                metallic,
                roughness,
                emissive_rgb: emissive,
                normal_scale: 1.0,
                sheen,
                toon_bands,
                outline,
                transmission,
                ior,
                ..Default::default()
            }),
        });

        let mut instance_positions = Vec::new();
        if let Some(pat) = map.get("pattern").and_then(Value::as_object) {
            let ptype = pat.get("type").and_then(Value::as_str).unwrap_or("linear");
            let count = pat
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 64) as usize;
            match ptype {
                "linear" => {
                    let step = parse_vec3_opt(pat.get("step"), [1.5, 0.0, 0.0]);
                    for k in 0..count {
                        let kf = k as f64;
                        instance_positions.push([
                            base_pos[0] + step[0] * kf,
                            base_pos[1] + step[1] * kf,
                            base_pos[2] + step[2] * kf,
                        ]);
                    }
                }
                "radial" => {
                    let radius = pat.get("radius").and_then(Value::as_f64).unwrap_or(2.0);
                    let start_deg = pat.get("start_deg").and_then(Value::as_f64).unwrap_or(0.0);
                    for k in 0..count {
                        let angle = start_deg.to_radians()
                            + std::f64::consts::TAU * (k as f64) / (count as f64);
                        instance_positions.push([
                            base_pos[0] + radius * angle.cos(),
                            base_pos[1],
                            base_pos[2] + radius * angle.sin(),
                        ]);
                    }
                }
                other => {
                    return Err(format!(
                        "stage_3d `{el_id}` object `{raw_id}` unsupported pattern `{other}` (expected linear or radial)"
                    ));
                }
            }
        } else {
            instance_positions.push(base_pos);
        }

        for (k, pos) in instance_positions.iter().enumerate() {
            let obj_id = if instance_positions.len() == 1 {
                format!("{safe_id}-{item_stem}")
            } else {
                format!("{safe_id}-{item_stem}-{k}")
            };
            let wmin = [pos[0] + smin[0], pos[1] + smin[1], pos[2] + smin[2]];
            let wmax = [pos[0] + smax[0], pos[1] + smax[1], pos[2] + smax[2]];
            if k == 0 {
                placed_bounds.insert(raw_id.clone(), (wmin, wmax));
            }
            for i in 0..3 {
                scene_min[i] = scene_min[i].min(wmin[i]);
                scene_max[i] = scene_max[i].max(wmax[i]);
            }
            let mut tr = static_transform(*pos, [0.0, 0.0, 0.0, 1.0]);
            tr.scale = scale;
            objects.push(Object3d {
                id: obj_id,
                mesh: mesh_id.clone(),
                material: mat_id.clone(),
                transform: tr,
                animations: empty_anim(),
                casts_shadow: true,
                receives_shadow: true,
            });
        }
    }

    let bounds = Bounds3 {
        min: scene_min.map(|v| v as f32),
        max: scene_max.map(|v| v as f32),
    };
    let mut scene3d = default_scene_shell(
        width, height, clear_rgba, bounds, meshes, materials, objects,
    )?;
    if let Some(focus) = obj.remove("camera_focus") {
        let Some(fmap) = focus.as_object() else {
            return Err(format!(
                "stage_3d `{el_id}` `camera_focus` must be an object"
            ));
        };
        let target_id = fmap
            .get("target")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("stage_3d `{el_id}` `camera_focus` requires `target`"))?;
        let (tmin, tmax) = placed_bounds.get(target_id).copied().ok_or_else(|| {
            format!("stage_3d `{el_id}` `camera_focus.target` `{target_id}` not found in objects")
        })?;
        let center = [
            (tmin[0] + tmax[0]) * 0.5,
            (tmin[1] + tmax[1]) * 0.5,
            (tmin[2] + tmax[2]) * 0.5,
        ];
        let ext = ((tmax[0] - tmin[0])
            .max(tmax[1] - tmin[1])
            .max(tmax[2] - tmin[2])
            * 0.5)
            .max(0.25);
        let shot_mult = match fmap.get("shot").and_then(Value::as_str).unwrap_or("hero") {
            "closeup" => 1.9,
            "hero" => 3.0,
            "wide" => 4.8,
            other => {
                return Err(format!(
                    "stage_3d `{el_id}` unsupported `camera_focus.shot` `{other}` (expected closeup, hero, wide)"
                ));
            }
        };
        let dist = ext * shot_mult;
        let (offset, up) = match fmap.get("angle").and_then(Value::as_str).unwrap_or("iso") {
            "front" => ([0.0, ext * 0.25, dist], [0.0, 1.0, 0.0]),
            "iso" => ([dist * 0.72, dist * 0.48, dist * 0.72], [0.0, 1.0, 0.0]),
            "side" => ([dist, ext * 0.2, 0.0], [0.0, 1.0, 0.0]),
            "low" => ([dist * 0.35, -ext * 0.2, dist * 0.92], [0.0, 1.0, 0.0]),
            "top" => ([0.0, dist, 1e-4], [0.0, 0.0, -1.0]),
            other => {
                return Err(format!(
                    "stage_3d `{el_id}` unsupported `camera_focus.angle` `{other}` (expected front, iso, side, low, top)"
                ));
            }
        };
        let eye = [
            center[0] + offset[0],
            center[1] + offset[1],
            center[2] + offset[2],
        ];
        scene3d.camera.pose.translation = eye;
        scene3d.camera.pose.rotation_xyzw = look_at_quat_xyzw(eye, center, up);
    }
    let content = Content::Scene3d {
        scene: Arc::new(scene3d),
    };
    finalize_studio_scene3d(
        &el_id,
        obj,
        content,
        bounds,
        pbr,
        false,
        width,
        height,
        scene_start,
        scene_duration,
        asset_root,
        assets,
        registered_ids,
    )
}

/// Expand all `kind: "device_3d"` and `kind: "extrude_3d"` elements across scenes and components.
pub(crate) fn apply(document: &mut Value, base: &Path, asset_root: &Path) -> Result<(), String> {
    let comp_width = document
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(1280) as u32;
    let comp_height = document
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(720) as u32;
    let default_font_path = document
        .get("font")
        .and_then(|f| f.get("path"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    let has_proc = ["scenes", "components"].iter().any(|key| {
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
                                matches!(
                                    el.get("kind").and_then(Value::as_str),
                                    Some("device_3d" | "extrude_3d" | "stage_3d")
                                )
                            })
                        })
                })
            })
    });
    if !has_proc {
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
                let kind = el.get("kind").and_then(Value::as_str).map(str::to_owned);
                match kind.as_deref() {
                    Some("device_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_device_3d(
                                obj,
                                asset_root,
                                comp_width,
                                comp_height,
                                scene_start,
                                scene_dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    Some("extrude_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_extrude_3d(
                                obj,
                                base,
                                asset_root,
                                default_font_path.as_deref(),
                                comp_width,
                                comp_height,
                                scene_start,
                                scene_dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    Some("stage_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_stage_3d(
                                obj,
                                asset_root,
                                comp_width,
                                comp_height,
                                scene_start,
                                scene_dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if let Some(components) = document.get_mut("components").and_then(Value::as_array_mut) {
        for comp in components {
            let dur = comp
                .get("duration_frames")
                .and_then(Value::as_u64)
                .unwrap_or(90) as u32;
            let Some(elements) = comp.get_mut("elements").and_then(Value::as_array_mut) else {
                continue;
            };
            for el in elements {
                let kind = el.get("kind").and_then(Value::as_str).map(str::to_owned);
                match kind.as_deref() {
                    Some("device_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_device_3d(
                                obj,
                                asset_root,
                                comp_width,
                                comp_height,
                                0,
                                dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    Some("extrude_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_extrude_3d(
                                obj,
                                base,
                                asset_root,
                                default_font_path.as_deref(),
                                comp_width,
                                comp_height,
                                0,
                                dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    Some("stage_3d") => {
                        if let Some(obj) = el.as_object_mut() {
                            expand_stage_3d(
                                obj,
                                asset_root,
                                comp_width,
                                comp_height,
                                0,
                                dur,
                                &mut assets,
                                &mut registered_ids,
                            )?;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if !assets.is_empty() {
        document["assets"] = Value::Array(assets);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_3d_and_extrude_3d_compile_to_valid_scene35() {
        let dir = std::env::temp_dir().join(format!("rve-proc3d-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let font_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf");
        fs::copy(&font_src, dir.join("NotoSans-Regular.ttf")).unwrap();
        let doc = json!({
            "format_version": 1,
            "name": "proc3d-test",
            "width": 640,
            "height": 360,
            "fps": { "numerator": 30, "denominator": 1 },
            "background": "#0b0e14",
            "theme": { "text": "#ffffff", "accent": "#58a6ff", "muted": "#9aa6ba" },
            "font": { "path": "NotoSans-Regular.ttf", "family": "Noto Sans" },
            "scenes": [
                {
                    "id": "s1",
                    "duration_frames": 30,
                    "elements": [
                        {
                            "id": "phone",
                            "kind": "device_3d",
                            "device": "phone",
                            "environment": "studio",
                            "lighting": "three_point",
                            "ground_shadow": true,
                            "bloom": true,
                            "tonemap": "agx",
                            "camera_orbit": { "from_deg": -20.0, "to_deg": 20.0 }
                        }
                    ]
                },
                {
                    "id": "s2",
                    "duration_frames": 30,
                    "elements": [
                        {
                            "id": "logo",
                            "kind": "extrude_3d",
                            "text": "RVE",
                            "depth": 0.25,
                            "environment": "warm_studio",
                            "cyclorama": true,
                            "tonemap": "agx"
                        }
                    ]
                }
            ]
        });
        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&motion_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        crate::compile_file(&motion_path, &scene_path).unwrap();
        let scene_bytes = fs::read(&scene_path).unwrap();
        let scene = rve_scene::parse_scene_bytes(&scene_bytes).unwrap();
        scene.validate().unwrap();
        assert_eq!(scene.layers.len(), 2);
        assert!(matches!(
            scene.layers[0].content,
            rve_scene::Content::Scene3d { .. }
        ));
        assert!(matches!(
            scene.layers[1].content,
            rve_scene::Content::Scene3d { .. }
        ));
        // Confirm Bloom precedes AgX on the phone layer.
        assert_eq!(scene.layers[0].effects.len(), 2);
        assert!(matches!(
            scene.layers[0].effects[0],
            rve_scene::Effect::Bloom { .. }
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_3d_primitives_relational_on_and_patterns_compile_to_valid_scene35() {
        let dir = std::env::temp_dir().join(format!("rve-stage3d-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let font_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf");
        fs::copy(&font_src, dir.join("NotoSans-Regular.ttf")).unwrap();
        let doc = json!({
            "format_version": 1,
            "name": "stage3d-test",
            "width": 640,
            "height": 360,
            "fps": { "numerator": 30, "denominator": 1 },
            "background": "#0b0e14",
            "theme": { "text": "#ffffff", "accent": "#58a6ff", "muted": "#9aa6ba" },
            "font": { "path": "NotoSans-Regular.ttf", "family": "Noto Sans" },
            "scenes": [
                {
                    "id": "s1",
                    "duration_frames": 30,
                    "elements": [
                        {
                            "id": "hero",
                            "kind": "stage_3d",
                            "environment": "studio",
                            "tonemap": "agx",
                            "camera_focus": { "target": "vase", "shot": "closeup", "angle": "iso" },
                            "objects": [
                                { "id": "base", "shape": "cylinder", "radius": 1.2, "height": 0.4, "material": "brushed_steel" },
                                { "id": "ring", "shape": "torus", "major_radius": 0.6, "minor_radius": 0.15, "on": { "target": "base", "face": "top" }, "material": "gold" },
                                { "id": "pillar", "shape": "capsule", "radius": 0.12, "cylinder_height": 0.5, "on": { "target": "base", "face": "top" }, "pattern": { "type": "radial", "count": 4, "radius": 0.9 } },
                                { "id": "vase", "shape": "revolve", "profile": [[0.0, 0.0], [0.25, 0.0], [0.15, 0.5], [0.22, 0.8]], "on": { "target": "ring", "face": "top" }, "material": "ceramic" },
                                { "id": "plinth", "shape": "bevel_box", "size": [0.6, 0.2, 0.6], "bevel": 0.04, "position": [1.8, 0.1, 0.0], "material": "matte_clay" },
                                { "id": "steps", "shape": "stairs", "steps": 4, "position": [-2.0, 0.0, 0.0], "material": "warm_wood" },
                                { "id": "gate", "shape": "arch", "radius": 0.8, "position": [0.0, 0.0, -2.0], "material": "brushed_steel" },
                                { "id": "oak", "shape": "tree", "height": 1.8, "position": [2.2, 0.0, -1.5], "material": "felt" }
                            ]
                        }
                    ]
                }
            ]
        });
        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&motion_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        crate::compile_file(&motion_path, &scene_path).unwrap();
        let scene_bytes = fs::read(&scene_path).unwrap();
        let scene = rve_scene::parse_scene_bytes(&scene_bytes).unwrap();
        scene.validate().unwrap();
        let rve_scene::Content::Scene3d { scene: s3d } = &scene.layers[0].content else {
            panic!("expected Scene3d layer");
        };
        // 1 base + 1 ring + 4 radial pillars + 1 vase + 1 plinth + stairs + arch + tree = 11 objects.
        assert_eq!(s3d.objects.len(), 11);
        // ring bottom (-0.15) sits exactly on base top (+0.20) => ring.y == 0.35.
        let ring = s3d
            .objects
            .iter()
            .find(|o| o.id.ends_with("-ring"))
            .unwrap();
        assert!((ring.transform.translation[1] - 0.35).abs() < 1e-6);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_3d_csg_boolean_and_glass_preset_compile_to_valid_scene35() {
        let dir = std::env::temp_dir().join(format!("rve_stage3d_csg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let font_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/caption-sequence/assets/fonts/NotoSans-Regular.ttf");
        fs::copy(&font_src, dir.join("NotoSans-Regular.ttf")).unwrap();
        let doc = json!({
            "format_version": 1,
            "name": "stage3d-csg-test",
            "width": 640,
            "height": 360,
            "fps": { "numerator": 30, "denominator": 1 },
            "background": "#0b0e14",
            "theme": { "text": "#ffffff", "accent": "#58a6ff", "muted": "#9aa6ba" },
            "font": { "path": "NotoSans-Regular.ttf", "family": "Noto Sans" },
            "scenes": [
                {
                    "id": "s1",
                    "duration_frames": 15,
                    "elements": [
                        {
                            "id": "window_wall",
                            "kind": "stage_3d",
                            "objects": [
                                {
                                    "id": "wall",
                                    "shape": "box",
                                    "size": [2.4, 1.8, 0.3],
                                    "material": "matte_clay",
                                    "csg": {
                                        "op": "subtract",
                                        "tool": { "shape": "box", "size": [0.9, 0.9, 1.0], "position": [0.0, 0.1, 0.0] }
                                    }
                                },
                                {
                                    "id": "pane",
                                    "shape": "box",
                                    "size": [0.88, 0.88, 0.04],
                                    "position": [0.0, 0.1, 0.0],
                                    "material": "clear_glass"
                                }
                            ]
                        }
                    ]
                }
            ]
        });
        let motion_path = dir.join("motion.json");
        let scene_path = dir.join("scene.json");
        fs::write(&motion_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        crate::compile_file(&motion_path, &scene_path).unwrap();
        let scene = rve_scene::parse_scene_bytes(&fs::read(&scene_path).unwrap()).unwrap();
        scene.validate().unwrap();
        let rve_scene::Content::Scene3d { scene: s3d } = &scene.layers[0].content else {
            panic!("expected Scene3d");
        };
        assert_eq!(s3d.objects.len(), 2);
        let pane_mat = s3d
            .materials
            .iter()
            .find(|m| m.id.ends_with("-pane-mat"))
            .unwrap();
        assert!(pane_mat.pbr.unwrap().transmission > 0.85);
        assert!(matches!(pane_mat.alpha, AlphaMode3d::Blend {}));
        let _ = fs::remove_dir_all(&dir);
    }
}
