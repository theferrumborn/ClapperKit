//! Golden-frame regression: render frames and compare them with stored PNGs.
use rve_project::Project;
use rve_render::Renderer;
use serde_json::{Value, json};
use std::error::Error;
use std::path::Path;

/// Largest absolute channel difference between two straight-alpha RGBA8 images.
/// Pixels transparent in both are equal whatever their colour bytes hold.
pub(crate) fn max_channel_difference(a: &[u8], b: &[u8]) -> (u8, u64) {
    let mut worst = 0;
    let mut differing = 0;
    for (left, right) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        if left[3] == 0 && right[3] == 0 {
            continue;
        }
        let pixel = left
            .iter()
            .zip(right)
            .map(|(l, r)| l.abs_diff(*r))
            .max()
            .unwrap_or(0);
        if pixel > 0 {
            differing += 1;
            worst = worst.max(pixel);
        }
    }
    (worst, differing)
}

/// Render each frame; write missing (or all, with `update`) goldens and compare the rest.
pub(crate) fn run(
    project: &Project,
    renderer: &mut Renderer,
    frames: &[u64],
    directory: &Path,
    update: bool,
    tolerance: u8,
) -> Result<Value, Box<dyn Error>> {
    if frames.is_empty() || frames.len() > crate::preview_sheet::MAX_FRAMES {
        return Err("snapshot requires 1 to 16 frames".into());
    }
    if frames
        .iter()
        .any(|frame| *frame >= project.scene.duration_frames)
    {
        return Err("snapshot frame outside scene duration".into());
    }
    std::fs::create_dir_all(directory)?;
    let mut reports = Vec::new();
    let mut passed = true;
    for &frame in frames {
        let path = directory.join(format!("frame-{frame:06}.png"));
        project.check_output(&path)?;
        let image = renderer.render(&project.scene, frame)?;
        if update || !path.try_exists()? {
            image.save_png(&path)?;
            reports.push(json!({"frame": frame, "status": "written"}));
            continue;
        }
        let limits = rve_graphics::PngLimits::default();
        let bytes = rve_project::read_bounded_file(&path, limits.max_input_bytes as u64)?;
        let golden = rve_graphics::rasterize_png(&bytes, &limits)?;
        if (golden.width, golden.height) != (image.width, image.height)
            || golden.rgba.len() != image.rgba.len()
        {
            passed = false;
            reports.push(json!({"frame": frame, "status": "size_mismatch",
                "golden": [golden.width, golden.height], "rendered": [image.width, image.height]}));
            continue;
        }
        let (worst, differing) = max_channel_difference(&golden.rgba, &image.rgba);
        let ok = worst <= tolerance;
        passed &= ok;
        reports.push(
            json!({"frame": frame, "status": if ok { "match" } else { "mismatch" },
            "max_channel_difference": worst, "differing_pixels": differing}),
        );
    }
    let report = json!({"passed": passed, "tolerance": tolerance, "directory": directory, "frames": reports});
    if passed {
        Ok(report)
    } else {
        // A non-zero exit lets scripts gate on the comparison.
        Err(report.to_string().into())
    }
}

#[cfg(test)]
mod tests {
    use super::max_channel_difference;

    #[test]
    fn difference_ignores_colour_under_shared_zero_alpha() {
        let a = [10, 20, 30, 255, 9, 9, 9, 0, 0, 0, 0, 255];
        let b = [12, 20, 29, 255, 0, 0, 0, 0, 0, 0, 0, 250];
        assert_eq!(max_channel_difference(&a, &b), (5, 2));
        assert_eq!(max_channel_difference(&a, &a), (0, 0));
    }
}
