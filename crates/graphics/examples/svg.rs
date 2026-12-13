// This standalone diagnostic imports the original fixture without changing the scene v1 contract.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let image = rve_graphics::rasterize_svg(
        include_bytes!("../../../examples/vector-original.svg"),
        256,
        160,
        &Default::default(),
    )?;
    let output = std::env::args()
        .nth(1)
        .ok_or("usage: cargo run -p rve-graphics --example svg -- OUTPUT.png")?;
    let mut pixmap =
        resvg::tiny_skia::Pixmap::new(image.width, image.height).ok_or("allocation failed")?;
    // tiny-skia PNG encoding expects premultiplied channels, so convert the public straight image back.
    for (source, target) in image
        .rgba
        .chunks_exact(4)
        .zip(pixmap.data_mut().chunks_exact_mut(4))
    {
        for channel in 0..3 {
            target[channel] =
                ((u32::from(source[channel]) * u32::from(source[3]) + 127) / 255) as u8;
        }
        target[3] = source[3];
    }
    pixmap.save_png(output)?;
    Ok(())
}
