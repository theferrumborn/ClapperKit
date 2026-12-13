//! Pure-Rust `.cube` 3D LUT applier and preset synthesizer (`rve lut-apply`).

use clap::Args;
use rve_graphics::{PngLimits, rasterize_png};
use rve_render::{Frame, lut3d::CubeLut3d};
use serde_json::{Value, json};
use std::error::Error;
use std::fs;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct LutApplyArgs {
    /// Input PNG path to color-grade (omit when using `--generate-preset`).
    #[arg(long)]
    pub(crate) input: Option<PathBuf>,
    /// Path to an external Adobe/DaVinci `.cube` 3D LUT file.
    #[arg(long)]
    pub(crate) lut: Option<PathBuf>,
    /// Synthesize a built-in `.cube` 3D LUT preset (`identity`, `teal_orange`, `kodak_warm`, `noir`, `cyber_neon`) instead of applying to a PNG.
    #[arg(long)]
    pub(crate) generate_preset: Option<String>,
    /// Grid size per axis when generating a `.cube` preset (2..=65, default 17).
    #[arg(long, default_value_t = 17)]
    pub(crate) size: usize,
    /// Blend strength between original image and LUT output (0.0..=1.0, default 1.0).
    #[arg(long, default_value_t = 1.0)]
    pub(crate) mix: f32,
    /// Output PNG (when grading) or `.cube` path (when generating a preset); replaces any existing file.
    #[arg(long)]
    pub(crate) output: PathBuf,
}

pub(crate) fn run(args: LutApplyArgs) -> Result<Value, Box<dyn Error>> {
    if let Some(preset_name) = args.generate_preset {
        let lut = CubeLut3d::preset(&preset_name, args.size)?;
        let text = lut.to_cube_string();
        if let Some(parent) = args.output.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(&args.output, text.as_bytes())?;
        return Ok(json!({
            "mode": "generate_preset",
            "preset": preset_name,
            "size": lut.size,
            "entries": lut.table.len(),
            "output": args.output.display().to_string(),
        }));
    }

    let input_path = args
        .input
        .ok_or("missing `--input <IMAGE.png>` (or use `--generate-preset <NAME>`)")?;
    let lut_path = args
        .lut
        .ok_or("missing `--lut <LOOK.cube>` (or use `--generate-preset <NAME>`)")?;
    if !args.mix.is_finite() || !(0.0..=1.0).contains(&args.mix) {
        return Err(format!("`--mix` must be finite in 0.0..=1.0, got {}", args.mix).into());
    }

    let cube_text = fs::read_to_string(&lut_path)?;
    let lut = CubeLut3d::parse(&cube_text)?;

    let bytes = fs::read(&input_path)?;
    let img = rasterize_png(&bytes, &PngLimits::default())?;
    let mut rgba = img.rgba;
    lut.apply_rgba_u8(&mut rgba, args.mix);

    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Frame {
        width: img.width,
        height: img.height,
        rgba,
    }
    .save_png(&args.output)?;

    Ok(json!({
        "mode": "apply",
        "input": input_path.display().to_string(),
        "lut": lut_path.display().to_string(),
        "title": lut.title,
        "size": lut.size,
        "mix": args.mix,
        "width": img.width,
        "height": img.height,
        "output": args.output.display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_preset_cube_and_apply_to_png() {
        let dir = std::env::temp_dir().join(format!("rve_lut_apply_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let lut_path = dir.join("teal_orange.cube");
        let in_png = dir.join("in.png");
        let out_png = dir.join("out.png");

        let gen_val = run(LutApplyArgs {
            input: None,
            lut: None,
            generate_preset: Some("teal_orange".into()),
            size: 9,
            mix: 1.0,
            output: lut_path.clone(),
        })
        .unwrap();
        assert_eq!(gen_val["mode"], "generate_preset");
        assert!(lut_path.exists());

        let src_rgba = [160u8, 120, 90, 255].repeat(16);
        Frame {
            width: 4,
            height: 4,
            rgba: src_rgba.clone(),
        }
        .save_png(&in_png)
        .unwrap();

        let apply_val = run(LutApplyArgs {
            input: Some(in_png.clone()),
            lut: Some(lut_path.clone()),
            generate_preset: None,
            size: 17,
            mix: 0.85,
            output: out_png.clone(),
        })
        .unwrap();
        assert_eq!(apply_val["mode"], "apply");

        let out_bytes = fs::read(&out_png).unwrap();
        let out_img = rasterize_png(&out_bytes, &PngLimits::default()).unwrap();
        assert_eq!(out_img.width, 4);
        assert_eq!(out_img.height, 4);
        assert_ne!(out_img.rgba, src_rgba);
        assert_eq!(out_img.rgba[3], 255);

        let _ = fs::remove_dir_all(&dir);
    }
}
