//! Geometric inspection of selected integer pixel centers in one Scene3D fixture.

use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
use rve_render::scene3d::raster::RasterTriangle3d;
use rve_scene::{
    Content, FrameSample, Scene, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d,
};
use std::{error::Error, fs};

fn distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l2 = d[0] * d[0] + d[1] * d[1];
    if l2 == 0.0 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0);
    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os().nth(1).ok_or("expected scene path")?;
    let scene: Scene = serde_json::from_slice(&fs::read(path)?)?;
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
        FrameSample::integer(0),
        scene.duration_frames,
        &SourceLimits3d::default(),
        "probe",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    let [width, height] = prepared.size();
    let pass = &prepared.camera_passes()[0];
    println!(
        "prepared_stats={:?} vertices={} draws={} passes={}",
        prepared.stats(),
        pass.vertices().len(),
        pass.draws().len(),
        prepared.camera_passes().len()
    );
    // These observed pixels are fixed fixture probes, not a general coverage oracle.
    for [x, y] in [
        [1396, 1050],
        [1127, 863],
        [926, 1000],
        [2257, 667],
        [2185, 755],
    ] {
        let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let mut nearest = (f64::INFINITY, 0usize, 0usize, false);
        let mut covered = 0;
        for (draw_index, draw) in pass.draws().iter().enumerate() {
            let start = draw.first_vertex as usize;
            let end = start + draw.vertex_count as usize;
            for (tri_index, vertices) in pass.vertices()[start..end].chunks_exact(3).enumerate() {
                let raster = vertices
                    .iter()
                    .map(|v| v.raster_vertex())
                    .collect::<Vec<_>>();
                let raster: [_; 3] = raster.try_into().map_err(|_| "invalid triangle")?;
                let inside = RasterTriangle3d::new(
                    raster,
                    [width, height],
                    draw.winding_reversed,
                    draw.cull_back,
                )?
                .and_then(|triangle| triangle.sample(x, y))
                .is_some();
                covered += usize::from(inside);
                let screen = vertices
                    .iter()
                    .map(|v| {
                        let [cx, cy, _, w] = v.clip.map(f64::from);
                        [
                            f64::from(width) * (cx / w + 1.0) * 0.5,
                            f64::from(height) * (1.0 - cy / w) * 0.5,
                        ]
                    })
                    .collect::<Vec<_>>();
                for edge in 0..3 {
                    let d = distance(p, screen[edge], screen[(edge + 1) % 3]);
                    if d < nearest.0 {
                        nearest = (d, draw_index, tri_index, inside);
                    }
                }
            }
        }
        println!(
            "x={x} y={y} nearest_segment_px={:.12} draw={} triangle={} nearest_inside={} cpu_covered_triangles={covered}",
            nearest.0, nearest.1, nearest.2, nearest.3
        );
    }
    Ok(())
}
