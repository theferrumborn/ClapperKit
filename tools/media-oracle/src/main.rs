//! Standalone MP4 inspection and regression drivers for developer fixtures.
use rve_media_oracle::Media;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
mod checks;
fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let file = args.first().ok_or("expected MP4 file or a check name")?;
    if file == "archive" {
        println!(
            "{}",
            rve_media_oracle::archive::run(
                args.get(1).ok_or("expected check")?,
                args.get(2).ok_or("expected path")?.into()
            )?
        );
        return Ok(());
    }
    if file.starts_with("check-") {
        return checks::run(file, &args[1..]);
    }
    let m = Media::read(file)?;
    let mut report = json!({"codec":m.codec,"width":m.width,"height":m.height,"frames":m.pts.len(),"pts":m.pts,"duration":m.duration,"sample_rate":m.rate,"channels":m.channels,"sample_frames":m.samples.len()/m.channels.max(1)});
    // Optional raw references are interleaved little-endian f32 and limited BT.709 I420.
    for pair in args[1..].chunks(2) {
        let data = fs::read(pair.get(1).ok_or("missing reference")?)?;
        match pair[0].as_str() {
            "--pcm" | "--sync-fixture" => {
                if data.len() != m.samples.len() * 4 || m.channels == 0 {
                    return Err("PCM length mismatch".into());
                }
                if pair[0] == "--sync-fixture" {
                    report["marker_lags"] = markers(&m, &data)?;
                }
                let mut sig = 0.;
                let mut err = 0.;
                for (a, b) in data.chunks_exact(4).zip(&m.samples) {
                    let x = f32::from_le_bytes(a.try_into()?) as f64;
                    sig += x * x;
                    err += (x - *b as f64 / 32768.).powi(2)
                }
                report["snr_db"] = json!(10. * (sig / err).log10());
            }
            "--i420" => {
                if data.len() != m.yuv.len() {
                    return Err("video length mismatch".into());
                }
                let err = data
                    .iter()
                    .zip(&m.yuv)
                    .map(|(&a, &b)| (a as f64 - b as f64).powi(2))
                    .sum::<f64>();
                report["ssim"] = json!(ssim(&m, &data)?);
                report["psnr_db"] = json!(10. * (255. * 255. * data.len() as f64 / err).log10());
            }
            _ => return Err("unknown reference".into()),
        }
    }
    println!("{report}");
    Ok(())
}

// Decode flash positions from pictures, then search the first channel around their PTS.
fn markers(m: &Media, pcm: &[u8]) -> Result<V> {
    let n = m.pts.len();
    if n < 32 || m.width < 360 || m.height < 360 {
        return Err("expected the five-flash sync fixture".into());
    }
    let mut frames = vec![];
    let mut lags = vec![];
    for (i, f) in m.rgb.chunks_exact(m.width * m.height * 3).enumerate() {
        if (344..360).all(|y| {
            f[(y * m.width + 344) * 3..(y * m.width + 360) * 3]
                .iter()
                .all(|&x| x > 235)
        }) {
            frames.push(i)
        }
    }
    if frames != [3, n / 4, n / 2, n * 3 / 4, n - 4] {
        return Err(format!("flash markers: {frames:?}").into());
    }
    for frame in frames {
        let pos = (m.pts[frame] * m.rate as f64 + 1e-7).floor() as usize;
        if pos < 2200 || pos + 3160 > m.samples.len() / m.channels {
            return Err("short audio reference".into());
        }
        let x = pcm
            .chunks_exact(4 * m.channels)
            .skip(pos)
            .take(960)
            .map(|p| f32::from_le_bytes(p[..4].try_into().unwrap()) as f64)
            .collect::<Vec<_>>();
        let xx = x.iter().map(|a| a * a).sum::<f64>();
        let mut best = (0., 0);
        for lag in -2200isize..=2200 {
            let start = pos.checked_add_signed(lag).unwrap();
            let (mut xy, mut yy) = (0., 0.);
            for (j, &a) in x.iter().enumerate() {
                let y = m.samples[(start + j) * m.channels] as f64;
                xy += a * y;
                yy += y * y
            }
            let score = xy / (xx * yy).sqrt();
            if score > best.0 {
                best = (score, lag)
            }
        }
        if best.0 < 0.9 || best.1 != 0 {
            return Err(format!("frame {frame}: correlation and offset {best:?}").into());
        }
        lags.push(best.1)
    }
    Ok(json!(lags))
}
// 8x8 SSIM windows at four-pixel intervals, weighted by plane sample count.
fn ssim(m: &Media, reference: &[u8]) -> Result<f64> {
    if m.width < 16 || m.height < 16 {
        return Err("too small for chroma SSIM".into());
    }
    let n = m.width * m.height;
    let mut total = 0.;
    let mut weight = 0.;
    for (a, b) in m
        .yuv
        .chunks_exact(n * 3 / 2)
        .zip(reference.chunks_exact(n * 3 / 2))
    {
        for (base, w, h) in [
            (0, m.width, m.height),
            (n, m.width / 2, m.height / 2),
            (n + n / 4, m.width / 2, m.height / 2),
        ] {
            let mut sum = 0.;
            let mut count = 0.;
            for y in (0..=h - 8).step_by(4) {
                for x in (0..=w - 8).step_by(4) {
                    let (mut sx, mut sy, mut sq, mut xy) = (0i64, 0i64, 0i64, 0i64);
                    for row in y..y + 8 {
                        let off = base + row * w + x;
                        for j in off..off + 8 {
                            let (l, r) = (a[j] as i64, b[j] as i64);
                            sx += l;
                            sy += r;
                            sq += l * l + r * r;
                            xy += l * r;
                        }
                    }
                    let c1 = 0.0001 * 255. * 255. * 64. * 64.;
                    let c2 = 0.0009 * 255. * 255. * 64. * 63.;
                    sum += ((2 * sx * sy) as f64 + c1) * ((2 * (64 * xy - sx * sy)) as f64 + c2)
                        / (((sx * sx + sy * sy) as f64 + c1)
                            * ((64 * sq - sx * sx - sy * sy) as f64 + c2));
                    count += 1.;
                }
            }
            total += sum / count * (w * h) as f64;
            weight += (w * h) as f64;
        }
    }
    Ok(total / weight)
}
