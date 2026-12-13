//! Full-frame diagnostic for two bounded clipped/translucent 3D scenes.
#[cfg(feature = "gpu")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rve_render::{Backend, Renderer, RendererInputs};
    use std::{error::Error, fs, path::Path};

    let paths: Vec<_> = std::env::args_os().skip(1).collect();
    if paths.is_empty() || paths.len() > 8 {
        return Err("provide one to eight scene paths".into());
    }
    for path in paths {
        let scene = rve_scene::parse_scene_bytes(&fs::read(&path)?)?;
        // Bound each full-frame diagnostic before creating renderers or drawing.
        if scene.duration_frames == 0
            || scene.duration_frames > 60
            || scene.width > 512
            || scene.height > 512
        {
            return Err("diagnostic scene exceeds frame or viewport limit".into());
        }
        let mut cpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Cpu)?;
        let mut gpu = Renderer::new_with_inputs(&scene, RendererInputs::default(), Backend::Gpu)?;
        let mut total_over = 0_u64;
        let mut global_max = 0_u8;
        for frame in 0..scene.duration_frames {
            let expected = cpu.render(&scene, frame)?;
            let actual = gpu.render(&scene, frame)?;
            if expected.rgba.len() != actual.rgba.len() {
                return Err("CPU and GPU frame sizes differ".into());
            }
            let (mut maximum, mut over, mut pixels) = (0_u8, 0_u64, 0_u64);
            for (a, b) in expected
                .rgba
                .chunks_exact(4)
                .zip(actual.rgba.chunks_exact(4))
            {
                let mut changed = false;
                for (&left, &right) in a.iter().zip(b) {
                    let delta = left.abs_diff(right);
                    maximum = maximum.max(delta);
                    if delta > 8 {
                        over += 1;
                        changed = true;
                    }
                }
                pixels += u64::from(changed);
            }
            global_max = global_max.max(maximum);
            total_over += over;
            println!(
                "{}",
                serde_json::json!({
                    "scene": Path::new(&path).display().to_string(), "frame":frame,
                    "maximum_rgba_difference":maximum,"channels_over_eight":over,"pixels_over_eight":pixels,
                    "cpu_blake3":blake3::hash(&expected.rgba).to_hex().to_string(),
                    "gpu_blake3":blake3::hash(&actual.rgba).to_hex().to_string()
                })
            );
        }
        println!(
            "{}",
            serde_json::json!({"scene":Path::new(&path).display().to_string(),
            "frames":scene.duration_frames,"maximum_rgba_difference":global_max,"channels_over_eight":total_over})
        );
    }
    Ok::<(), Box<dyn Error>>(())
}

#[cfg(not(feature = "gpu"))]
fn main() {
    eprintln!("this diagnostic requires the gpu feature");
    std::process::exit(2);
}
