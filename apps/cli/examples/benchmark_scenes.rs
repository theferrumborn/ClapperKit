use clap::Parser;
use rve_scene::{Content, FrameRate, Property};
use std::{error::Error, path::PathBuf};

#[derive(Parser)]
struct Args {
    #[arg(default_value = "artifacts/probe-scenes")]
    directory: PathBuf,
    #[arg(long, default_value_t = 8)]
    frames: u64,
}

fn main() -> Result<(), Box<dyn Error>> {
    let Args { directory, frames } = Args::parse();
    if frames < 2 {
        return Err("at least two frames are needed for the motion interval".into());
    }
    rve_project::create_project(&directory, "flat-vector")?;
    for (name, width, height, fps, scale) in [
        ("1080p30", 1920, 1080, 30, 1.0),
        ("1080p60", 1920, 1080, 60, 1.0),
        ("4k30", 3840, 2160, 30, 2.0),
        ("4k60", 3840, 2160, 60, 2.0),
    ] {
        let mut scene = rve_project::example_scene("flat-vector")?;
        scene.width = width;
        scene.height = height;
        scene.fps = FrameRate::new(fps, 1)?;
        scene.duration_frames = frames;
        for layer in &mut scene.layers {
            layer.transform.x *= scale;
            layer.transform.y *= scale;
            match &mut layer.content {
                Content::Rect {
                    width,
                    height,
                    radius,
                } => {
                    *width *= scale;
                    *height *= scale;
                    *radius *= scale;
                }
                Content::Circle { radius } => *radius *= scale,
                Content::Text {
                    size, max_width, ..
                } => {
                    *size *= scale;
                    *max_width *= scale;
                }
                // Keep an image-region crop in source pixels while scaling its destination.
                Content::Svg { width, height, .. }
                | Content::Image { width, height, .. }
                | Content::ImageRegion { width, height, .. } => {
                    *width *= scale;
                    *height *= scale;
                }
                // Native viewport dimensions and 3D work need their own measured study.
                Content::Scene3d { .. }
                | Content::Scene3dTextured { .. }
                | Content::Scene3dAsset(_) => {
                    return Err("native 3D content needs a separate measured fixture".into());
                }
                // Analytic liquid dimensions and animation curves need a dedicated benchmark fixture.
                Content::Particles { .. } | Content::Vector { .. } | Content::LiquidField { .. } | Content::Composition { .. } | Content::IndexedImage { .. } | Content::BrushStroke { .. } | Content::GlyphField { .. } | Content::VideoClip { .. } => return Err("this probe generator scales the original motion-study fixture; procedural, vector, liquid, indexed, brush, glyph, clip and nested content need a separate measured fixture".into()),
            }
            for track in &mut layer.animations {
                // Spread the same original motion across the requested duration, preserving exact FPS.
                track.keyframes.truncate(2);
                for (index, key) in track.keyframes.iter_mut().enumerate() {
                    key.frame = if index == 0 { 0 } else { frames - 1 };
                    if matches!(track.property, Property::X | Property::Y) {
                        key.value *= scale;
                    }
                }
            }
        }
        rve_project::validate(&scene)?;
        rve_project::atomic_write(
            &directory.join(format!("{name}.json")),
            &serde_json::to_vec_pretty(&scene)?,
        )?;
    }
    println!("{}", directory.display());
    Ok(())
}
