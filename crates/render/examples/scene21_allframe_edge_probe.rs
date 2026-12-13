//! Inspect prepared CPU geometry near measured GPU mismatch pixels, without altering rendering.
use rve_render::scene3d::prepare::{PreparationBudget3d, PreparedScene3d};
use rve_render::scene3d::raster::RasterTriangle3d;
use rve_scene::{Content, FrameSample, scene3d::SourceLimits3d, scene3d_eval::sample_scene3d};
use serde_json::{Value, json};
use std::{error::Error, fs};

fn edge_distance(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let delta = [b[0] - a[0], b[1] - a[1]];
    let length2 = delta[0] * delta[0] + delta[1] * delta[1];
    if length2 == 0.0 {
        return (point[0] - a[0]).hypot(point[1] - a[1]);
    }
    let position =
        (((point[0] - a[0]) * delta[0] + (point[1] - a[1]) * delta[1]) / length2).clamp(0.0, 1.0);
    (point[0] - a[0] - position * delta[0]).hypot(point[1] - a[1] - position * delta[1])
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let scene_path = args.next().ok_or("expected scene path")?;
    let report_path = args.next().ok_or("expected comparison report")?;
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(scene_path)?)?;
    let comparison: Value = serde_json::from_slice(&fs::read(report_path)?)?;
    let native = scene
        .layers
        .iter()
        .find_map(|layer| match &layer.content {
            Content::Scene3d { scene } => Some(scene),
            _ => None,
        })
        .ok_or("missing native scene")?;
    let records = comparison["records"].as_array().ok_or("missing records")?;
    let mut observations = Vec::new();
    for record in records.iter().filter(|record| record["scene"] == "near") {
        let frame = record["frame"].as_u64().ok_or("invalid frame")?;
        let pixels = record["hardware"]["pixels_over_eight"]
            .as_array()
            .ok_or("missing mismatch pixels")?;
        if pixels.is_empty() {
            continue;
        }
        let state = sample_scene3d(
            native,
            FrameSample::integer(frame),
            scene.duration_frames,
            &SourceLimits3d::default(),
            "probe",
        )?;
        let prepared = PreparedScene3d::prepare(&state, PreparationBudget3d::default())?;
        let [width, height] = prepared.size();
        for pixel in pixels {
            let xy = pixel["xy"].as_array().ok_or("missing coordinates")?;
            let x = u32::try_from(xy.first().and_then(Value::as_u64).ok_or("invalid x")?)?;
            let y = u32::try_from(xy.get(1).and_then(Value::as_u64).ok_or("invalid y")?)?;
            let control_x = x.checked_add(1).ok_or("control x overflow")?;
            if control_x >= width || y >= height {
                return Err("pixel or adjacent control outside viewport".into());
            }
            // Include an adjacent sample as a limited local control for each mismatch.
            for (label, sample_x) in [("mismatch", x), ("adjacent", control_x)] {
                let point = [f64::from(sample_x) + 0.5, f64::from(y) + 0.5];
                for (pass_index, pass) in prepared.camera_passes().iter().enumerate() {
                    let mut nearest = (f64::INFINITY, 0, 0, false);
                    let mut covered = 0_usize;
                    for (draw_index, draw) in pass.draws().iter().enumerate() {
                        let start = draw.first_vertex as usize;
                        let end = start + draw.vertex_count as usize;
                        for (triangle_index, vertices) in
                            pass.vertices()[start..end].chunks_exact(3).enumerate()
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
                            .and_then(|triangle| triangle.sample(sample_x, y))
                            .is_some();
                            covered += usize::from(inside);
                            let screen = std::array::from_fn::<_, 3, _>(|index| {
                                let [cx, cy, _, w] = vertices[index].clip.map(f64::from);
                                [
                                    f64::from(width) * (cx / w + 1.0) * 0.5,
                                    f64::from(height) * (1.0 - cy / w) * 0.5,
                                ]
                            });
                            for edge in 0..3 {
                                let distance =
                                    edge_distance(point, screen[edge], screen[(edge + 1) % 3]);
                                if distance < nearest.0 {
                                    nearest = (distance, draw_index, triangle_index, inside);
                                }
                            }
                        }
                    }
                    if !nearest.0.is_finite() {
                        return Err("no finite prepared edges".into());
                    }
                    observations.push(json!({"frame":frame,"origin":[x,y],"kind":label,
                        "sample":[sample_x,y],"pass":pass_index,"nearest_distance_pixels":nearest.0,
                        "nearest_draw":nearest.1,"nearest_triangle":nearest.2,
                        "nearest_triangle_cpu_covered":nearest.3,"cpu_covered_triangles":covered}));
                }
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({"observations":observations,
            "scope":"Nearest prepared edge can be occluded; no GPU primitive attribution or hardware rounding claim."}))?
    );
    Ok(())
}
