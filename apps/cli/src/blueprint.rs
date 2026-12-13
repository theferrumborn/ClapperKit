//! Pure-Rust 3D-to-2D orthographic blueprint & cross-section SVG exporter (`rve model blueprint`).
//!
//! Extracts sharp silhouette / crease edges (dihedral angle > 22 deg or boundary edges) and
//! optional horizontal cross-section slices (`--section-y`) from a native `Scene3d` layer and
//! writes a clean vector SVG (`front`, `right`, `top`, `iso`, or 2×2 `quad` engineering sheet).

use clap::Args;
use rve_project::Project;
use rve_render::scene3d::mesh::generate_mesh;
use rve_scene::Content;
use rve_scene::scene3d::{SourceLimits3d, Transform3d};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct BlueprintArgs {
    /// Input scene JSON path containing at least one native Scene3d layer.
    pub(crate) scene: PathBuf,
    /// Destination SVG path.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Projection view: front, right, top, iso, or quad (2×2 technical sheet, default quad).
    #[arg(long, default_value = "quad")]
    pub(crate) view: String,
    /// Optional horizontal cross-section plane height `y` in world units.
    #[arg(long)]
    pub(crate) section_y: Option<f64>,
    /// SVG canvas width in pixels (160..=4096, default 960).
    #[arg(long, default_value_t = 960)]
    pub(crate) width: u32,
    /// SVG canvas height in pixels (120..=4096, default 640).
    #[arg(long, default_value_t = 640)]
    pub(crate) height: u32,
}

#[derive(Clone, Copy)]
enum ViewKind {
    Front,
    Right,
    Top,
    Iso,
}

impl ViewKind {
    fn label(self) -> &'static str {
        match self {
            Self::Front => "FRONT (+Z)",
            Self::Right => "RIGHT (+X)",
            Self::Top => "TOP (+Y)",
            Self::Iso => "ISOMETRIC",
        }
    }

    fn project(self, p: [f64; 3]) -> [f64; 2] {
        match self {
            Self::Front => [p[0], -p[1]],
            Self::Right => [-p[2], -p[1]],
            Self::Top => [p[0], p[2]],
            Self::Iso => {
                // Standard 35.264° isometric projection.
                let cos30 = 0.866_025_403_784_438_6;
                let sin30 = 0.5;
                [(p[0] - p[2]) * cos30, (p[0] + p[2]) * sin30 - p[1]]
            }
        }
    }
}

fn rotate_quat(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let [qx, qy, qz, qw] = q;
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    [
        v[0] + qw * tx + (qy * tz - qz * ty),
        v[1] + qw * ty + (qz * tx - qx * tz),
        v[2] + qw * tz + (qx * ty - qy * tx),
    ]
}

fn transform_point(tr: &Transform3d, p: [f64; 3]) -> [f64; 3] {
    let s = [p[0] * tr.scale[0], p[1] * tr.scale[1], p[2] * tr.scale[2]];
    let r = rotate_quat(tr.rotation_xyzw, s);
    [
        r[0] + tr.translation[0],
        r[1] + tr.translation[1],
        r[2] + tr.translation[2],
    ]
}

fn tri_normal(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<[f64; 3]> {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len > 1e-10 {
        Some([n[0] / len, n[1] / len, n[2] / len])
    } else {
        None
    }
}

fn slice_triangle_y(a: [f64; 3], b: [f64; 3], c: [f64; 3], y: f64) -> Option<([f64; 3], [f64; 3])> {
    let verts = [a, b, c];
    let mut hits = Vec::with_capacity(2);
    for i in 0..3 {
        let p0 = verts[i];
        let p1 = verts[(i + 1) % 3];
        let d0 = p0[1] - y;
        let d1 = p1[1] - y;
        if (d0 <= 0.0 && d1 > 0.0) || (d0 > 0.0 && d1 <= 0.0) {
            let t = d0 / (d0 - d1);
            hits.push([p0[0] + (p1[0] - p0[0]) * t, y, p0[2] + (p1[2] - p0[2]) * t]);
        }
    }
    if hits.len() == 2 {
        Some((hits[0], hits[1]))
    } else {
        None
    }
}

struct WireframeData {
    edges: Vec<([f64; 3], [f64; 3])>,
    sections: Vec<([f64; 3], [f64; 3])>,
}

fn extract_wireframe(
    scene: &rve_scene::Scene,
    section_y: Option<f64>,
) -> Result<WireframeData, Box<dyn Error>> {
    let s3d = scene
        .layers
        .iter()
        .find_map(|l| match &l.content {
            Content::Scene3d { scene } => Some(scene),
            Content::Scene3dTextured { scene, .. } => Some(scene),
            _ => None,
        })
        .ok_or("model blueprint requires at least one native Scene3d layer")?;

    let limits = SourceLimits3d::default();
    let max_bytes = 32 * 1024 * 1024;
    let mut generated = HashMap::new();
    for mesh in &s3d.meshes {
        if let Ok(gm) = generate_mesh(&mesh.source, &limits, max_bytes, &mesh.id) {
            generated.insert(mesh.id.as_str(), gm);
        }
    }

    let cos_threshold = 22.0_f64.to_radians().cos();
    let mut edges = Vec::new();
    let mut sections = Vec::new();

    for obj in &s3d.objects {
        let Some(gm) = generated.get(obj.mesh.as_str()) else {
            continue;
        };
        let world_verts: Vec<[f64; 3]> = gm
            .vertices()
            .iter()
            .map(|v| transform_point(&obj.transform, v.position))
            .collect();
        // Group faces per undirected geometric edge (quantized 3D endpoints) to deduplicate
        // hard-normal split vertices and keep only boundary or sharp crease edges.
        let quant = |p: [f64; 3]| -> [i64; 3] {
            [
                (p[0] * 100_000.0).round() as i64,
                (p[1] * 100_000.0).round() as i64,
                (p[2] * 100_000.0).round() as i64,
            ]
        };
        type EdgeKey = ([i64; 3], [i64; 3]);
        type EdgeEntry = ([f64; 3], [f64; 3], Vec<[f64; 3]>);
        let mut edge_normals: HashMap<EdgeKey, EdgeEntry> = HashMap::new();
        for &[i0, i1, i2] in gm.triangles() {
            let a = world_verts[i0 as usize];
            let b = world_verts[i1 as usize];
            let c = world_verts[i2 as usize];
            if let Some(sy) = section_y
                && let Some(seg) = slice_triangle_y(a, b, c, sy)
            {
                sections.push(seg);
            }
            if let Some(n) = tri_normal(a, b, c) {
                for (p0, p1) in [(a, b), (b, c), (c, a)] {
                    let q0 = quant(p0);
                    let q1 = quant(p1);
                    let (key, e0, e1) = if q0 < q1 {
                        ((q0, q1), p0, p1)
                    } else {
                        ((q1, q0), p1, p0)
                    };
                    edge_normals
                        .entry(key)
                        .or_insert_with(|| (e0, e1, Vec::new()))
                        .2
                        .push(n);
                }
            }
        }
        for (_, (e0, e1, normals)) in edge_normals {
            let keep = if normals.len() == 1 {
                true
            } else {
                let n0 = normals[0];
                normals.iter().skip(1).any(|n| {
                    let d = n0[0] * n[0] + n0[1] * n[1] + n0[2] * n[2];
                    d < cos_threshold
                })
            };
            if keep {
                edges.push((e0, e1));
            }
        }
    }

    Ok(WireframeData { edges, sections })
}

fn render_panel_svg(
    svg: &mut String,
    data: &WireframeData,
    view: ViewKind,
    ox: f64,
    oy: f64,
    pw: f64,
    ph: f64,
) {
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(a, b) in data.edges.iter().chain(data.sections.iter()) {
        for p in [view.project(a), view.project(b)] {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
    }
    let pad = 28.0;
    let span_x = (max_x - min_x).max(1e-4);
    let span_y = (max_y - min_y).max(1e-4);
    let scale = ((pw - 2.0 * pad) / span_x).min((ph - 2.0 * pad) / span_y);
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let map = |p: [f64; 3]| -> (f64, f64) {
        let q = view.project(p);
        (
            ox + pw * 0.5 + (q[0] - cx) * scale,
            oy + ph * 0.5 + (q[1] - cy) * scale,
        )
    };

    let _ = writeln!(
        svg,
        r##"<rect x="{ox:.1}" y="{oy:.1}" width="{pw:.1}" height="{ph:.1}" fill="none" stroke="#1e3a5f" stroke-width="1"/>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="{:.1}" y="{:.1}" fill="#7dd3fc" font-family="monospace" font-size="12">{}</text>"##,
        ox + 10.0,
        oy + 18.0,
        view.label()
    );
    if !data.edges.is_empty() {
        let _ = writeln!(
            svg,
            r##"<g stroke="#e0f2fe" stroke-width="1.15" stroke-linecap="round" opacity="0.92">"##
        );
        for &(a, b) in &data.edges {
            let (x0, y0) = map(a);
            let (x1, y1) = map(b);
            let _ = writeln!(
                svg,
                r#"<line x1="{x0:.2}" y1="{y0:.2}" x2="{x1:.2}" y2="{y1:.2}"/>"#
            );
        }
        let _ = writeln!(svg, "</g>");
    }
    if !data.sections.is_empty() {
        let _ = writeln!(
            svg,
            r##"<g stroke="#fb923c" stroke-width="2.0" stroke-linecap="round">"##
        );
        for &(a, b) in &data.sections {
            let (x0, y0) = map(a);
            let (x1, y1) = map(b);
            let _ = writeln!(
                svg,
                r#"<line x1="{x0:.2}" y1="{y0:.2}" x2="{x1:.2}" y2="{y1:.2}"/>"#
            );
        }
        let _ = writeln!(svg, "</g>");
    }
}

pub(crate) fn build_blueprint_svg(
    scene: &rve_scene::Scene,
    view: &str,
    section_y: Option<f64>,
    width: u32,
    height: u32,
) -> Result<(String, usize, usize), Box<dyn Error>> {
    if !(160..=4096).contains(&width) || !(120..=4096).contains(&height) {
        return Err("blueprint width/height must be in 160..=4096 / 120..=4096".into());
    }
    let data = extract_wireframe(scene, section_y)?;
    let w = f64::from(width);
    let h = f64::from(height);
    let mut svg = String::with_capacity(4096);
    let _ = writeln!(
        svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"##
    );
    let _ = writeln!(
        svg,
        r##"<rect width="{width}" height="{height}" fill="#0a1628"/>"##
    );

    match view.trim().to_ascii_lowercase().as_str() {
        "front" => render_panel_svg(&mut svg, &data, ViewKind::Front, 0.0, 0.0, w, h),
        "right" => render_panel_svg(&mut svg, &data, ViewKind::Right, 0.0, 0.0, w, h),
        "top" => render_panel_svg(&mut svg, &data, ViewKind::Top, 0.0, 0.0, w, h),
        "iso" => render_panel_svg(&mut svg, &data, ViewKind::Iso, 0.0, 0.0, w, h),
        "quad" => {
            let hw = w * 0.5;
            let hh = h * 0.5;
            render_panel_svg(&mut svg, &data, ViewKind::Front, 0.0, 0.0, hw, hh);
            render_panel_svg(&mut svg, &data, ViewKind::Right, hw, 0.0, hw, hh);
            render_panel_svg(&mut svg, &data, ViewKind::Top, 0.0, hh, hw, hh);
            render_panel_svg(&mut svg, &data, ViewKind::Iso, hw, hh, hw, hh);
        }
        other => {
            return Err(format!(
                "unsupported blueprint view `{other}` (expected front, right, top, iso, or quad)"
            )
            .into());
        }
    }
    svg.push_str("</svg>\n");
    Ok((svg, data.edges.len(), data.sections.len()))
}

pub(crate) fn run(args: BlueprintArgs) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let (svg, edge_count, section_count) = build_blueprint_svg(
        &project.scene,
        &args.view,
        args.section_y,
        args.width,
        args.height,
    )?;
    fs::write(&args.output, svg.as_bytes())?;
    Ok(json!({
        "output": args.output.display().to_string(),
        "view": args.view,
        "section_y": args.section_y,
        "width": args.width,
        "height": args.height,
        "edges": edge_count,
        "section_segments": section_count,
    }))
}

/// Constrained-decoding GBNF grammar (llama.cpp / ollama / vLLM compatible) for `motion.json`.
pub(crate) fn motion_gbnf_grammar() -> &'static str {
    r##"# RustVideo motion.json GBNF grammar (rve motion spec --gbnf)
root ::= "{" ws "\"format_version\"" ws ":" ws "1" ws "," ws "\"name\"" ws ":" ws string ws "," ws "\"width\"" ws ":" ws uint ws "," ws "\"height\"" ws ":" ws uint ws "," ws "\"fps\"" ws ":" ws fps-obj ws "," ws "\"scenes\"" ws ":" ws "[" ws scene (ws "," ws scene)* ws "]" ws ("," ws root-extra)* "}" ws
fps-obj ::= "{" ws "\"numerator\"" ws ":" ws uint ws "," ws "\"denominator\"" ws ":" ws uint ws "}"
root-extra ::= ("\"background\"" ws ":" ws string) | ("\"brand_file\"" ws ":" ws string) | ("\"beat_sync\"" ws ":" ws object)
scene ::= "{" ws "\"id\"" ws ":" ws string ws "," ws "\"duration_frames\"" ws ":" ws (uint | "\"auto\"") ws "," ws "\"elements\"" ws ":" ws "[" ws (element (ws "," ws element)*)? ws "]" ws "}"
element ::= "{" ws "\"id\"" ws ":" ws string ws "," ws "\"kind\"" ws ":" ws element-kind ws ("," ws pair)* "}"
element-kind ::= "\"rect\"" | "\"circle\"" | "\"text\"" | "\"image\"" | "\"svg\"" | "\"stage_3d\"" | "\"model_3d\"" | "\"device_3d\"" | "\"extrude_3d\"" | "\"particles\"" | "\"before_after\"" | "\"split_screen\"" | "\"pip\"" | "\"bar_chart\"" | "\"donut_chart\"" | "\"plot\"" | "\"table\"" | "\"waveform\"" | "\"code_diff\"" | "\"terminal\"" | "\"diagram\"" | "\"callout\""
stage3d-shape ::= "\"box\"" | "\"plane\"" | "\"sphere\"" | "\"cylinder\"" | "\"cone\"" | "\"torus\"" | "\"capsule\"" | "\"revolve\"" | "\"bevel_box\"" | "\"sweep\"" | "\"loft\"" | "\"heightfield\"" | "\"stairs\"" | "\"arch\"" | "\"tree\""
material-preset ::= "\"brushed_steel\"" | "\"gold\"" | "\"copper\"" | "\"matte_clay\"" | "\"ceramic\"" | "\"warm_wood\"" | "\"felt\"" | "\"wet_asphalt\"" | "\"frosted_glass\"" | "\"obsidian\"" | "\"neon_cyan\"" | "\"toon_ink\""
pair ::= string ws ":" ws value
object ::= "{" ws (pair (ws "," ws pair)*)? ws "}"
array ::= "[" ws (value (ws "," ws value)*)? ws "]"
value ::= object | array | string | number | "true" | "false" | "null"
string ::= "\"" ([^"\\\x7F\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F]{4}))* "\""
uint ::= [0-9]+
number ::= "-"? ([0-9] | [1-9] [0-9]*) ("." [0-9]+)? ([eE] [-+]? [0-9]+)?
ws ::= [ \t\n\r]*
"##
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::scene3d::{
        AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d, MeshSource3d,
        Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d, SpatialSamples3d,
        TransformAnimation3d,
    };
    use std::sync::Arc;

    #[test]
    fn blueprint_svg_exports_quad_views_and_horizontal_section() {
        let s3d = Scene3d {
            width: 320,
            height: 240,
            clear_rgba: [0.05, 0.06, 0.08, 1.0],
            samples: SpatialSamples3d::Center,
            ambient_rgb: [0.3, 0.3, 0.3],
            environment_asset: None,
            camera: Camera3d {
                pose: Pose3d {
                    translation: [0.0, 0.0, 4.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 45.0,
                },
                near: 0.1,
                far: 50.0,
                animations: PoseAnimation3d {
                    translation: Vec::new(),
                    rotation: Vec::new(),
                },
                depth_of_field: None,
                focus_object: None,
                atmosphere: None,
            },
            meshes: vec![Mesh3d {
                id: "box".into(),
                source: MeshSource3d::Box {
                    size: [1.0, 1.0, 1.0],
                },
            }],
            materials: vec![Material3d {
                id: "m".into(),
                base_rgba: [0.8, 0.8, 0.8, 1.0],
                alpha: AlphaMode3d::Opaque {},
                diffuse: 0.8,
                specular_rgb: [0.2, 0.2, 0.2],
                shininess: 32.0,
                cull: CullMode3d::Back,
                pbr: None,
            }],
            objects: vec![Object3d {
                id: "cube".into(),
                mesh: "box".into(),
                material: "m".into(),
                transform: Transform3d {
                    translation: [0.0, 0.0, 0.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                animations: TransformAnimation3d {
                    translation: Vec::new(),
                    rotation: Vec::new(),
                    scale: Vec::new(),
                },
                casts_shadow: false,
                receives_shadow: false,
            }],
            lights: vec![DirectionalLight3d {
                id: "k".into(),
                linear_rgb: [1.0, 1.0, 1.0],
                intensity: 1.0,
                intensity_keys: Vec::new(),
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                rotation_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter: None,
                position_tracks: Vec::new(),
            }],
        };
        let mut scene = rve_scene::parse_scene_bytes(
            &serde_json::to_vec(&json!({
                "schema_version": 35,
                "name": "bp-test",
                "width": 320,
                "height": 240,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 4,
                "background": [0.05, 0.05, 0.08, 1.0],
                "fonts": [],
                "layers": []
            }))
            .unwrap(),
        )
        .unwrap();
        scene.layers.push(rve_scene::Layer::for_duration(
            "l3d".into(),
            Content::Scene3d {
                scene: Arc::new(s3d),
            },
            4,
        ));
        let (svg, edges, sections) =
            build_blueprint_svg(&scene, "quad", Some(0.0), 640, 480).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("FRONT (+Z)") && svg.contains("ISOMETRIC"));
        assert_eq!(edges, 12);
        assert!(sections >= 4);
        let gbnf = motion_gbnf_grammar();
        assert!(
            gbnf.contains("root ::=")
                && gbnf.contains("stage3d-shape ::=")
                && gbnf.contains("material-preset ::=")
        );
    }
}
