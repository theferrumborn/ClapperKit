// Rebuild the original equirectangular RGBE light stage used by scene.json.
use std::error::Error;
use std::fs;

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("supply an output .hdr path")?;
    let mut result = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 32 +X 64\n".to_vec();
    let panels = [
        (49.0, 19.0, 7.5, 5.5, [2.3, 1.25, 0.55]),
        (56.0, 12.0, 4.5, 4.0, [0.35, 1.0, 2.1]),
        (30.0, 10.0, 8.0, 5.0, [0.6, 0.7, 0.9]),
    ];
    for y in 0..32 {
        let mut channels = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for x in 0..64 {
            let mut rgb = [0.035_f64, 0.045, 0.065];
            for (cx, cy, sx, sy, color) in panels {
                let dx = (f64::from(x) - cx) / sx;
                let dy = (f64::from(y) - cy) / sy;
                let strength = (-0.5_f64 * (dx * dx + dy * dy)).exp();
                for c in 0..3 {
                    rgb[c] += strength * color[c];
                }
            }
            let max = rgb.into_iter().fold(0.0_f64, f64::max);
            let exponent = max.log2().floor() as i32 + 1;
            let scale = 256.0 * 2.0_f64.powi(-exponent);
            for c in 0..3 {
                channels[c].push((rgb[c] * scale).min(255.0) as u8);
            }
            channels[3].push((exponent + 128) as u8);
        }
        // RGBE scanlines are stored in four independent 64-byte literal runs.
        result.extend_from_slice(&[2, 2, 0, 64]);
        for channel in channels {
            result.push(64);
            result.extend(channel);
        }
    }
    fs::write(path, result)?;
    Ok(())
}
