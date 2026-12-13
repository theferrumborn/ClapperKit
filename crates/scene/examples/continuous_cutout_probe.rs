//! Check the actual rig evaluator against independently calculated pivot/corner positions.
use std::{error::Error, fs};

fn angle_at(keys: &[serde_json::Value], frame: u64) -> f64 {
    for pair in keys.windows(2) {
        let a = pair[0]["frame"].as_u64().unwrap();
        let b = pair[1]["frame"].as_u64().unwrap();
        if frame <= b {
            let t = (frame - a) as f64 / (b - a) as f64;
            return pair[0]["degrees"].as_f64().unwrap() * (1.0 - t)
                + pair[1]["degrees"].as_f64().unwrap() * t;
        }
    }
    keys.last().unwrap()["degrees"].as_f64().unwrap()
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 2 {
        return Err("expected scene and expectation paths".into());
    }
    let scene = rve_scene::parse_scene_bytes(&fs::read(&args[0])?)?;
    let expected: serde_json::Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let expected = expected.as_array().ok_or("expected cutout array")?;
    let (mut pivot_error, mut corner_error) = (0.0_f64, 0.0_f64);
    let mut poses = 0;
    for frame in 0..scene.duration_frames {
        let evaluated = scene.evaluate_tree(frame).map_err(|e| format!("{e:?}"))?;
        for item in expected {
            let layer = evaluated
                .layers
                .iter()
                .find(|l| l.layer.id == item["layer"].as_str().unwrap())
                .ok_or("missing layer")?;
            let matrix = layer
                .rig
                .ok_or("missing evaluated rig placement")?
                .source
                .matrix;
            let pivot = [
                item["pivot"][0].as_f64().unwrap(),
                item["pivot"][1].as_f64().unwrap(),
            ];
            let anchor = [
                item["anchor"][0].as_f64().unwrap(),
                item["anchor"][1].as_f64().unwrap(),
            ];
            let actual = matrix.point(pivot[0], pivot[1]);
            pivot_error = pivot_error.max((actual[0] - anchor[0]).hypot(actual[1] - anchor[1]));
            // This corner is independent of the image's alpha support and tests real rotation.
            let actual = matrix.point(pivot[0] + 40.0, pivot[1] + 10.0);
            let angle = angle_at(item["angles"].as_array().unwrap(), frame).to_radians();
            let (sin, cos) = angle.sin_cos();
            let target = [
                anchor[0] + 40.0 * cos - 10.0 * sin,
                anchor[1] + 40.0 * sin + 10.0 * cos,
            ];
            corner_error = corner_error.max((actual[0] - target[0]).hypot(actual[1] - target[1]));
            poses += 1;
        }
    }
    if pivot_error > 1e-9 || corner_error > 1e-9 {
        return Err(format!("pivot/corner error {pivot_error}/{corner_error}").into());
    }
    println!(
        "{}",
        serde_json::json!({"frames":scene.duration_frames,"evaluated_cutout_poses":poses,
        "max_pivot_error_pixels":pivot_error,"max_corner_error_pixels":corner_error,
        "scope":"Actual engine rig matrices versus independently evaluated linear angle and trigonometric oracle; no raster or human approval."})
    );
    Ok(())
}
