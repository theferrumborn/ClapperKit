use std::{env, error::Error, fs, io::BufWriter, path::PathBuf};

use rve_graphics::{SvgLimits, rasterize_svg};

fn main() -> Result<(), Box<dyn Error>> {
    // Render each size directly from the original vector through the engine.
    let output = PathBuf::from(env::args_os().nth(1).ok_or("missing output directory")?);
    fs::create_dir_all(&output)?;
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/branding/rustvideo/rustvideo.svg");
    let svg = fs::read(source)?;
    for size in [16_u32, 32, 64, 128, 256, 512, 1024] {
        let image = rasterize_svg(&svg, size, size, &SvgLimits::default())?;
        let file = BufWriter::new(fs::File::create(output.join(format!("icon_{size}.png")))?);
        let mut encoder = png::Encoder::new(file, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&image.rgba)?;
    }

    // An ICO container embeds the untouched engine-rendered 256-pixel PNG.
    let png = fs::read(output.join("icon_256.png"))?;
    let length = u32::try_from(png.len())?;
    let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(&length.to_le_bytes());
    ico.extend_from_slice(&22_u32.to_le_bytes());
    ico.extend_from_slice(&png);
    fs::write(output.join("rustvideo.ico"), ico)?;
    Ok(())
}
