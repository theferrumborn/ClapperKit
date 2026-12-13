//! Integer-area PNG prefilter for a known fixed minification factor.

use rve_graphics::{PngLimits, RasterImage};
use rve_project::staging::{OwnedStage, StageKind, SweepLimits};
use rve_render::Frame;
use serde_json::{Value, json};
use std::{
    error::Error,
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
};

fn downsample(
    image: &RasterImage,
    factor: u32,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Frame, Box<dyn Error>> {
    if factor < 2 || !image.width.is_multiple_of(factor) || !image.height.is_multiple_of(factor) {
        return Err("factor must be at least 2 and divide both image dimensions exactly".into());
    }
    let width = image.width / factor;
    let height = image.height / factor;
    if width == 0 || height == 0 {
        return Err("factor exceeds an image dimension".into());
    }
    let pixel_count = usize::try_from(u64::from(width) * u64::from(height))?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(pixel_count.checked_mul(4).ok_or("output size overflow")?)?;
    // A fixed table preserves the same sRGB transfer for every source pixel.
    let linear: [f64; 256] = std::array::from_fn(|i| {
        let s = i as f64 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    });
    let encode = |v: f64| -> u8 {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let count = f64::from(factor) * f64::from(factor);
    for oy in 0..height {
        if cancelled() {
            return Err("prefilter cancelled".into());
        }
        for ox in 0..width {
            // Very wide outputs also need bounded cancellation latency within a row.
            if ox % 1024 == 0 && cancelled() {
                return Err("prefilter cancelled".into());
            }
            let mut alpha = 0.0;
            let mut premul = [0.0_f64; 3];
            for sy in oy * factor..(oy + 1) * factor {
                // A single very large output footprint must also remain cancellable.
                if sy % 32 == 0 && cancelled() {
                    return Err("prefilter cancelled".into());
                }
                for sx in ox * factor..(ox + 1) * factor {
                    let p = (sy as usize * image.width as usize + sx as usize) * 4;
                    let a = f64::from(image.rgba[p + 3]) / 255.0;
                    alpha += a;
                    for c in 0..3 {
                        premul[c] += linear[image.rgba[p + c] as usize] * a;
                    }
                }
            }
            let out_alpha = ((alpha / count) * 255.0).round().clamp(0.0, 255.0) as u8;
            if out_alpha == 0 || alpha == 0.0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba.extend_from_slice(&[
                    encode(premul[0] / alpha),
                    encode(premul[1] / alpha),
                    encode(premul[2] / alpha),
                    out_alpha,
                ]);
            }
        }
    }
    if cancelled() {
        return Err("prefilter cancelled".into());
    }
    Ok(Frame {
        width,
        height,
        rgba,
    })
}

pub(crate) fn run(
    input: &Path,
    output: &Path,
    factor: u32,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Value, Box<dyn Error>> {
    if cancelled() {
        return Err("prefilter cancelled".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK | nix::libc::O_NOCTTY);
    }
    let mut file = options.open(input)?;
    let metadata = file.metadata()?;
    let limits = PngLimits::default();
    if !metadata.is_file() || metadata.len() > limits.max_input_bytes as u64 {
        return Err("input must be a regular PNG within the input byte budget".into());
    }
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 65_536];
    loop {
        if cancelled() {
            return Err("prefilter cancelled".into());
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if bytes
            .len()
            .checked_add(n)
            .is_none_or(|size| size > limits.max_input_bytes)
        {
            return Err("input grew beyond the PNG byte budget".into());
        }
        bytes.try_reserve(n)?;
        bytes.extend_from_slice(&buffer[..n]);
    }
    let input_hash = blake3::hash(&bytes).to_hex().to_string();
    let image = rve_graphics::rasterize_png(&bytes, &limits)?;
    let frame = downsample(&image, factor, &mut cancelled)?;
    if rve_project::contains_internal_component(output) {
        return Err("output uses reserved engine storage".into());
    }
    let name = output.file_name().ok_or("output requires a filename")?;
    if name == ".rve-staging.lock" {
        return Err("output uses reserved staging name".into());
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if rve_project::contains_internal_component(&parent) {
        return Err("output parent resolves to reserved engine storage".into());
    }
    let destination = parent.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err("output already exists".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let stage = OwnedStage::new(&parent, StageKind::Bundle, &SweepLimits::default())?;
    frame.save_png(stage.payload())?;
    if cancelled() {
        return Err("prefilter cancelled".into());
    }
    // A hard link atomically publishes only when no destination exists.
    fs::hard_link(stage.payload(), &destination)?;
    Ok(
        json!({"output":destination,"input_blake3":input_hash,"input_dimensions":[image.width,image.height],"output_dimensions":[frame.width,frame.height],"factor":factor,"filter":"integer-area-linear-premultiplied-v1","scope":"static-asset-prefilter-not-dynamic-minification"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_area_and_transparency_are_correct() {
        // Three white and one black pixel average to sRGB 225, not byte-space 191.
        let image = RasterImage {
            width: 2,
            height: 2,
            rgba: vec![
                255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
            ],
        };
        assert_eq!(
            downsample(&image, 2, || false).unwrap().rgba,
            [225, 225, 225, 255]
        );
        let image = RasterImage {
            width: 2,
            height: 2,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0],
        };
        assert_eq!(
            downsample(&image, 2, || false).unwrap().rgba,
            [255, 0, 0, 64]
        );
    }
    #[test]
    fn odd_source_supports_exact_factors_and_rejects_other_sizes() {
        let image = RasterImage {
            width: 3,
            height: 3,
            rgba: vec![255; 36],
        };
        assert_eq!(
            downsample(&image, 3, || false).unwrap().rgba,
            [255, 255, 255, 255]
        );
        assert!(downsample(&image, 2, || false).is_err());
        assert!(downsample(&image, 0, || false).is_err());
        assert!(downsample(&image, 3, || true).is_err());
    }
}
