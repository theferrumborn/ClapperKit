//! Generate and decode one original RGBA PNG for an isolated local memory study.

use rve_graphics::{PngLimits, rasterize_png};
use std::{env, error::Error, fs::File, io::Write};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().ok_or("expected generate or decode")?;
    let path = args.next().ok_or("expected input or output PNG path")?;
    if mode == "generate" {
        let mut rgba = Vec::with_capacity(4096 * 4096 * 4);
        for y in 0..4096_u32 {
            for x in 0..4096_u32 {
                // Exercise transparent, partial and opaque alpha with spatial variation.
                let alpha = [0, 91, 255][((x / 32 + y / 32) % 3) as usize];
                rgba.extend_from_slice(&[x as u8, y as u8, (x ^ y) as u8, alpha]);
            }
        }
        let mut encoder = png::Encoder::new(File::create(path)?, 4096, 4096);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&rgba)?;
    } else if mode == "decode" {
        let output = args.next().ok_or("expected raw RGBA output path")?;
        let image = rasterize_png(&std::fs::read(path)?, &PngLimits::default())?;
        if image.width != 4096 || image.height != 4096 || image.rgba.len() != 4096 * 4096 * 4 {
            return Err("unexpected decoded dimensions".into());
        }
        // Preserve output bytes for an external independent digest and comparison.
        File::create(output)?.write_all(&image.rgba)?;
        println!(
            "decoded={}x{} rgba_bytes={}",
            image.width,
            image.height,
            image.rgba.len()
        );
    } else {
        return Err("expected generate or decode".into());
    }
    if args.next().is_some() {
        return Err("unexpected extra argument".into());
    }
    Ok(())
}
