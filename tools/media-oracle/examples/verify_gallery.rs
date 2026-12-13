//! Verify the published silent excerpts against their editable scene clocks.
use rve_media_oracle::Media;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(env::args_os().nth(1).ok_or("expected gallery directory")?);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut receipts = vec![];
    for name in ["motion", "hud", "cinema", "vector-study", "sky-steps"] {
        let excerpt = matches!(name, "motion" | "hud" | "cinema");
        let scene_dir = if excerpt || name == "sky-steps" {
            root.join("gallery")
        } else {
            root.clone()
        };
        let text = fs::read(scene_dir.join(name).join("scene.json"))?;
        let scene: Value = serde_json::from_slice(&text)?;
        let frames = scene["duration_frames"]
            .as_u64()
            .ok_or("invalid duration")? as usize;
        let expected = if excerpt { 180 } else { frames };
        let tick = scene["fps"]["denominator"].as_f64().ok_or("denominator")?
            / scene["fps"]["numerator"].as_f64().ok_or("numerator")?;
        let path = directory.join(format!("{name}.mp4"));
        let movie = Media::read(&path)?;
        // Check every presentation time, including the final sample's display duration.
        if movie.codec != "h264"
            || movie.channels != 0
            || movie.pts.len() != expected
            || expected > frames
            || scene["width"] != movie.width
            || scene["height"] != movie.height
            || !tick.is_finite()
            || tick <= 0.0
            || (movie.duration - expected as f64 * tick).abs() > 1e-6
            || movie
                .pts
                .iter()
                .enumerate()
                .any(|(i, t)| !t.is_finite() || (*t - i as f64 * tick).abs() > 1e-6)
        {
            return Err(format!("{name} does not match its scene clock or delivery format").into());
        }
        let frame_size = movie.width * movie.height * 3;
        let mut pictures = movie.rgb.chunks_exact(frame_size);
        let first = pictures.next().ok_or("no decoded frames")?;
        if !pictures.any(|image| image != first) {
            return Err(format!("{name} is static").into());
        }
        receipts.push(
            json!({"name":name,"width":movie.width,"height":movie.height,
            "frames":expected,"seconds":movie.duration,"pts":movie.pts,"codec":movie.codec,
            "audio_channels":movie.channels,"bytes":fs::metadata(&path)?.len(),
            "scene_sha256":format!("{:x}",Sha256::digest(&text)),
            "video_sha256":format!("{:x}",Sha256::digest(fs::read(path)?))}),
        );
    }
    println!("{}", serde_json::to_string_pretty(&receipts)?);
    Ok(())
}
