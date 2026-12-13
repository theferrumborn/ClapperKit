//! Capture prepared 3D clip coordinates and CPU coverage for an independent scene.
use rve_render::scene3d::{
    prepare::{PreparationBudget3d, PreparedScene3d},
    raster::RasterTriangle3d,
};
use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
use serde_json::json;
use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("expected scene")?);
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(path)?)?;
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
        "clip-capture",
    )?;
    let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
    if prepared.size() != [128, 128] || prepared.camera_passes().len() != 1 {
        return Err("expected one 128x128 sample".into());
    }
    let pass = &prepared.camera_passes()[0];
    let mut bits = Vec::new();
    let mut cpu = vec![0_u32; 512];
    for draw in pass.draws() {
        let start = draw.first_vertex as usize;
        let end = start + draw.vertex_count as usize;
        for vertices in pass.vertices()[start..end].chunks_exact(3) {
            let raster = [
                vertices[0].raster_vertex(),
                vertices[1].raster_vertex(),
                vertices[2].raster_vertex(),
            ];
            if let Some(tri) = RasterTriangle3d::new(
                raster,
                prepared.size(),
                draw.winding_reversed,
                draw.cull_back,
            )? {
                // Preserve the exact submitted clip bits and reference sample decisions.
                bits.extend(vertices.iter().map(|vertex| vertex.clip.map(f32::to_bits)));
                let [x0, y0, x1, y1] = tri.pixel_bounds();
                for y in y0..y1 {
                    for x in x0..x1 {
                        if tri.sample(x, y).is_some() {
                            let index = (y * 128 + x) as usize;
                            cpu[index / 32] |= 1 << (index % 32);
                        }
                    }
                }
            }
        }
    }
    if bits.is_empty() {
        return Err("no admitted triangles".into());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"clip_vertex_bits":bits,"cpu_coverage_words":cpu}))?
    );
    Ok(())
}
