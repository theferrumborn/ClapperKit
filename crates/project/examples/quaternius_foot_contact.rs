//! Measure a retained human rig's foot vertices; this is not an animation solver.
use rve_render::scene3d::mesh::generate_animated_skinned_mesh;
use rve_scene::{
    Content, FrameSample,
    scene3d::{MeshSource3d, SourceLimits3d},
};
use std::{error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    assert!(
        args.len() == 2 || (args.len() == 3 && args[2] == "--park-stable"),
        "usage: quaternius_foot_contact scene.json [--park-stable]"
    );
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[1])?).map_err(|e| e.to_string())?;
    let Content::Scene3d { scene: native } = &scene.layers[0].content else {
        panic!("native scene required")
    };
    let source = &native.meshes[0].source;
    let MeshSource3d::SkinnedIndexed { skin, .. } = source else {
        panic!("skinned human required")
    };
    // These are the source GLB's Foot.L and Foot.R palette indices, not universal names.
    let groups: Vec<Vec<usize>> = [1_u16, 29_u16]
        .iter()
        .map(|joint| {
            skin.influences
                .iter()
                .enumerate()
                .filter_map(|(i, influence)| {
                    let weight: f64 = influence
                        .joints
                        .iter()
                        .zip(influence.weights)
                        .filter(|(id, _)| *id == joint)
                        .map(|(_, weight)| weight)
                        .sum();
                    (weight >= 0.5).then_some(i)
                })
                .collect()
        })
        .collect();
    assert!(groups.iter().all(|g| g.len() >= 12));
    if args.len() == 3 {
        // This explicitly describes the v4 park staging, not a generic scene evaluator.
        assert_eq!(scene.duration_frames, 72);
        println!("frame,foot,shared_vertices,min_y,mean_horizontal_step,max_horizontal_step");
        let mut previous: Option<Vec<[f64; 3]>> = None;
        for frame in 0..scene.duration_frames {
            let mesh = generate_animated_skinned_mesh(
                source,
                skin,
                FrameSample::integer(frame),
                scene.duration_frames,
                &SourceLimits3d::default(),
                u64::MAX,
                "park foot contact",
            )?;
            let points: Vec<_> = mesh
                .vertices()
                .iter()
                .map(|v| {
                    [
                        v.position[0] * 0.4,
                        v.position[1] * 0.4,
                        v.position[2] * 0.4 - 5.0 + 0.08 * frame as f64,
                    ]
                })
                .collect();
            for (label, group) in ["left", "right"].into_iter().zip(&groups) {
                let min_y = group
                    .iter()
                    .map(|&i| points[i][1])
                    .fold(f64::INFINITY, f64::min);
                let mut count = 0_u32;
                let mut sum = 0.0_f64;
                let mut max = 0.0_f64;
                if let Some(prev) = &previous {
                    for &i in group {
                        // Keep the same source vertex only when it is close to the
                        // ground in both frames with little vertical motion. This
                        // geometric heuristic still does not prove foot contact.
                        if points[i][1] <= -0.005
                            && prev[i][1] <= -0.005
                            && (points[i][1] - prev[i][1]).abs() <= 0.005
                        {
                            let dx = points[i][0] - prev[i][0];
                            let dz = points[i][2] - prev[i][2];
                            let distance = dx.hypot(dz);
                            count += 1;
                            sum += distance;
                            max = max.max(distance);
                        }
                    }
                }
                let mean = if count == 0 {
                    0.0
                } else {
                    sum / f64::from(count)
                };
                println!("{frame},{label},{count},{min_y:.6},{mean:.6},{max:.6}");
            }
            previous = Some(points);
        }
        return Ok(());
    }
    println!("frame,left_height,left_z,right_height,right_z");
    for frame in 0..25 {
        let mesh = generate_animated_skinned_mesh(
            source,
            skin,
            FrameSample::integer(frame),
            scene.duration_frames,
            &SourceLimits3d::default(),
            u64::MAX,
            "human contact",
        )?;
        let mut samples = Vec::new();
        for group in &groups {
            // Mean of twelve lowest foot-weighted vertices reduces single-vertex noise.
            let mut points: Vec<_> = group.iter().map(|&i| mesh.vertices()[i].position).collect();
            points.sort_by(|a, b| a[1].total_cmp(&b[1]));
            let y = points[..12].iter().map(|v| v[1]).sum::<f64>() / 12.0;
            let z = points[..12].iter().map(|v| v[2]).sum::<f64>() / 12.0;
            samples.push((y * 0.4, z * 0.4));
        }
        println!(
            "{frame},{:.6},{:.6},{:.6},{:.6}",
            samples[0].0, samples[0].1, samples[1].0, samples[1].1
        );
    }
    Ok(())
}
