//! Research-only distances from selected pixels to prepared native 3D triangle edges.
use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
use rve_render::scene3d::raster::RasterTriangle3d;
use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
use std::{error::Error, fs};

fn distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let length2 = d[0] * d[0] + d[1] * d[1];
    if length2 == 0.0 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / length2).clamp(0.0, 1.0);
    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() < 4 || args.len() > 130 || args.len() % 2 != 0 {
        return Err("usage: synthwave_edge_probe SCENE FRAME X Y [X Y ...]".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[0])?)?;
    let frame: u64 = args[1].parse()?;
    if frame >= scene.duration_frames {
        return Err("frame outside scene".into());
    }
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing native scene")?;
    let state = sample_scene3d(
        native,
        FrameSample::integer(frame),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "edge-probe",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    for pair in args[2..].chunks_exact(2) {
        let (x, y): (u32, u32) = (pair[0].parse()?, pair[1].parse()?);
        if x >= width || y >= height {
            return Err("pixel outside native viewport".into());
        }
        let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let mut nearest = (f64::INFINITY, 0usize, 0usize, 0usize, false);
        let mut covered = vec![0usize; prepared.camera_passes().len()];
        // Each jittered pass has its own already-clipped source triangles.
        for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
            for (draw_index, draw) in pass.draws().iter().enumerate() {
                let start = draw.first_vertex as usize;
                let end = start
                    .checked_add(draw.vertex_count as usize)
                    .ok_or("vertex range overflow")?;
                for (tri_index, vertices) in pass
                    .vertices()
                    .get(start..end)
                    .ok_or("vertex range")?
                    .chunks_exact(3)
                    .enumerate()
                {
                    let raster = [
                        vertices[0].raster_vertex(),
                        vertices[1].raster_vertex(),
                        vertices[2].raster_vertex(),
                    ];
                    let inside = RasterTriangle3d::new(
                        raster,
                        [width, height],
                        draw.winding_reversed,
                        draw.cull_back,
                    )?
                    .and_then(|tri| tri.sample(x, y))
                    .is_some();
                    covered[pass_index] += usize::from(inside);
                    let mut screen = [[0.0; 2]; 3];
                    for (i, vertex) in vertices.iter().enumerate() {
                        let [cx, cy, _, w] = vertex.clip.map(f64::from);
                        if w == 0.0 {
                            return Err("zero clip W".into());
                        }
                        screen[i] = [
                            f64::from(width) * (cx / w + 1.0) * 0.5,
                            f64::from(height) * (1.0 - cy / w) * 0.5,
                        ];
                    }
                    for edge in 0..3 {
                        let d = distance(p, screen[edge], screen[(edge + 1) % 3]);
                        if d < nearest.0 {
                            nearest = (d, pass_index, draw_index, tri_index, inside);
                        }
                    }
                }
            }
        }
        if !nearest.0.is_finite() {
            return Err("no finite prepared edge".into());
        }
        println!(
            "{}",
            serde_json::json!({"x":x,"y":y,"frame":frame,"nearest_px":nearest.0,
            "pass":nearest.1,"draw":nearest.2,"triangle":nearest.3,"nearest_inside":nearest.4,
            "cpu_covered_per_pass":covered})
        );
    }
    Ok(())
}
