//! Inspect prepared triangle-edge distances at the two observed Scene21 mismatch pixels.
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
    let scene = rve_scene::parse_scene_bytes(&fs::read(
        std::env::args_os().nth(1).ok_or("expected scene path")?,
    )?)?;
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
        FrameSample::integer(7),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "probe",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    // Fixed4 jitter is already represented in each independently clipped pass.
    for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
        for [x, y] in [[81_u32, 22_u32], [64, 106]] {
            let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
            let mut nearest = (f64::INFINITY, 0, 0, false);
            let mut covered = 0;
            for (draw_index, draw) in pass.draws().iter().enumerate() {
                let start = draw.first_vertex as usize;
                let end = start + draw.vertex_count as usize;
                for (tri_index, vertices) in pass.vertices()[start..end].chunks_exact(3).enumerate()
                {
                    let raster: [_; 3] = vertices
                        .iter()
                        .map(|v| v.raster_vertex())
                        .collect::<Vec<_>>()
                        .try_into()
                        .map_err(|_| "invalid triangle")?;
                    let inside = RasterTriangle3d::new(
                        raster,
                        [width, height],
                        draw.winding_reversed,
                        draw.cull_back,
                    )?
                    .and_then(|triangle| triangle.sample(x, y))
                    .is_some();
                    covered += usize::from(inside);
                    let screen: Vec<_> = vertices
                        .iter()
                        .map(|v| {
                            let [cx, cy, _, w] = v.clip.map(f64::from);
                            [
                                f64::from(width) * (cx / w + 1.0) * 0.5,
                                f64::from(height) * (1.0 - cy / w) * 0.5,
                            ]
                        })
                        .collect();
                    for edge in 0..3 {
                        let d = distance(p, screen[edge], screen[(edge + 1) % 3]);
                        if d < nearest.0 {
                            nearest = (d, draw_index, tri_index, inside);
                        }
                    }
                }
            }
            println!(
                "pass={pass_index} x={x} y={y} nearest_px={:.12} draw={} triangle={} nearest_inside={} covered={covered}",
                nearest.0, nearest.1, nearest.2, nearest.3
            );
        }
    }
    Ok(())
}
