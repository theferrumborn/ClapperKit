// Analyze measured NV12 codes against an independent f64 limited-range BT.709 hypothesis.
use serde_json::{Value, json};
use std::{error::Error, fs::File, io::Read, path::Path};
const W: usize = 512;
const H: usize = 512;
const Y_BYTES: usize = W * H;
const UV_BYTES: usize = W * H / 2;
const FRAMES: usize = 30;
fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    // The limit also applies if the file grows after opening.
    let mut bytes = Vec::new();
    File::open(path)?
        .take(u64::try_from(limit)? + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("input exceeds analysis byte limit".into());
    }
    Ok(bytes)
}
fn roi_dimensions(roi: &[Value]) -> Result<[usize; 4], &'static str> {
    if roi.len() != 4 {
        return Err("ROI must have four components");
    }
    let mut d = [0_usize; 4];
    for (i, value) in d.iter_mut().enumerate() {
        *value = usize::try_from(roi[i].as_u64().ok_or("bad ROI")?).map_err(|_| "bad ROI")?;
    }
    let [x, y, w, h] = d;
    // Check addition before using ROI endpoints to index either image plane.
    if d.iter().any(|n| n % 2 != 0)
        || w != 48
        || h != 32
        || x.checked_add(w).is_none_or(|end| end > W)
        || y.checked_add(h).is_none_or(|end| end > H)
    {
        return Err("invalid ROI");
    }
    Ok(d)
}
fn target(c: [u8; 3]) -> [f64; 3] {
    // Invert sRGB, then apply the BT.709 source OETF in f64 to each channel.
    let v = c.map(|c| {
        let s = f64::from(c) / 255.0;
        let l = if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        };
        if l < 0.018 {
            4.5 * l
        } else {
            1.099 * l.powf(0.45) - 0.099
        }
    });
    let y = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
    [
        (16.0 + 219.0 * y).round().clamp(16.0, 235.0),
        (128.0 + 224.0 * (v[2] - y) / 1.8556)
            .round()
            .clamp(16.0, 240.0),
        (128.0 + 224.0 * (v[0] - y) / 1.5748)
            .round()
            .clamp(16.0, 240.0),
    ]
}
fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 4 {
        return Err("usage: analyze_yuv420 CAPTURE.nv12 REPORT.json EXPECTED.json".into());
    }
    let data = read_bounded(Path::new(&args[1]), (Y_BYTES + UV_BYTES) * FRAMES)?;
    let capture: Value =
        serde_json::from_slice(&read_bounded(Path::new(&args[2]), 2 * 1024 * 1024)?)?;
    let expected: Value =
        serde_json::from_slice(&read_bounded(Path::new(&args[3]), 2 * 1024 * 1024)?)?;
    let patches = expected["patches"].as_array().ok_or("missing patches")?;
    let frames = capture["frames"]
        .as_array()
        .ok_or("missing captured frames")?;
    if data.len() != (Y_BYTES + UV_BYTES) * FRAMES || frames.len() != FRAMES || patches.len() != 30
    {
        return Err("invalid capture size".into());
    }
    let mut totals = [0_f64; 3];
    let mut counts = [0_u64; 3];
    let mut maxima = [0_f64; 3];
    let mut measured_frames = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let value = frame["pts"]["value"].as_i64().ok_or("invalid PTS")?;
        let scale = frame["pts"]["timescale"]
            .as_i64()
            .ok_or("invalid PTS scale")?;
        // Independently verify the chart's exact 30 fps presentation timestamps.
        if scale <= 0 || i128::from(value) * 30 != index as i128 * i128::from(scale) {
            return Err("incorrect PTS".into());
        }
        let start = index * (Y_BYTES + UV_BYTES);
        let y = &data[start..start + Y_BYTES];
        let uv = &data[start + Y_BYTES..start + Y_BYTES + UV_BYTES];
        if frame["index"] != index
            || frame["actual_format"] != "420v"
            || frame["planes"][0]["blake3"] != blake3::hash(y).to_hex().to_string()
            || frame["planes"][1]["blake3"] != blake3::hash(uv).to_hex().to_string()
        {
            return Err("hash, frame index or format mismatch".into());
        }
        let mut results = Vec::new();
        for patch in patches {
            let roi = patch["interior_roi_xywh_half_open"]
                .as_array()
                .ok_or("missing ROI")?;
            let [x, yy, w, h] = roi_dimensions(roi)?;
            let rgb = patch["intended_native_encoded_srgb_rgba8"]
                .as_array()
                .ok_or("missing RGB")?;
            if rgb.len() != 4 || rgb[3] != 255 {
                return Err("nonopaque chart".into());
            }
            let rgb = [
                u8::try_from(rgb[0].as_u64().ok_or("bad RGB")?)?,
                u8::try_from(rgb[1].as_u64().ok_or("bad RGB")?)?,
                u8::try_from(rgb[2].as_u64().ok_or("bad RGB")?)?,
            ];
            let reference = target(rgb);
            let mut err = [0_f64; 3];
            let mut peak = [0_f64; 3];
            let mut sum = [0_u64; 3];
            let n = [(w * h) as u64, (w * h / 4) as u64, (w * h / 4) as u64];
            for row in yy..yy + h {
                for col in x..x + w {
                    let value = y[row * W + col];
                    let e = (f64::from(value) - reference[0]).abs();
                    err[0] += e;
                    peak[0] = peak[0].max(e);
                    sum[0] += u64::from(value);
                }
            }
            for row in yy / 2..(yy + h) / 2 {
                for col in x / 2..(x + w) / 2 {
                    for (c, value) in [uv[row * W + col * 2], uv[row * W + col * 2 + 1]]
                        .into_iter()
                        .enumerate()
                    {
                        let k = c + 1;
                        let e = (f64::from(value) - reference[k]).abs();
                        err[k] += e;
                        peak[k] = peak[k].max(e);
                        sum[k] += u64::from(value);
                    }
                }
            }
            for c in 0..3 {
                totals[c] += err[c];
                counts[c] += n[c];
                maxima[c] = maxima[c].max(peak[c]);
            }
            results.push(json!({"id":patch["id"],"reference_rounded_y_cb_cr":reference,"observed_mean":[sum[0] as f64/n[0] as f64,sum[1] as f64/n[1] as f64,sum[2] as f64/n[2] as f64],"mae":[err[0]/n[0] as f64,err[1]/n[1] as f64,err[2]/n[2] as f64],"max_abs_error":peak}));
        }
        measured_frames.push(json!({"index":index,"pts":frame["pts"],"patches":results}));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"comparison":"actual AVFoundation requested 420v vs independent f64 rounded limited BT709 hypothesis; not isolated codec or display transfer","frames":measured_frames,"aggregate":{"mae":[totals[0]/counts[0] as f64,totals[1]/counts[1] as f64,totals[2]/counts[2] as f64],"max_abs_error":maxima,"sample_counts":counts}})
        )?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_reference_checks_black_white_and_cbcr_order() {
        assert_eq!(target([0, 0, 0]), [16.0, 128.0, 128.0]);
        assert_eq!(target([255, 255, 255]), [235.0, 128.0, 128.0]);
        assert_eq!(target([255, 0, 0]), [63.0, 102.0, 240.0]);
    }

    #[test]
    fn malformed_and_overflowing_rois_are_rejected() {
        assert!(roi_dimensions(&[json!(0), json!(0), json!(48)]).is_err());
        assert!(roi_dimensions(&[json!(u64::MAX - 1), json!(0), json!(48), json!(32)]).is_err());
        assert!(roi_dimensions(&[json!(0), json!(0), json!(48), json!(32), json!(0)]).is_err());
        assert_eq!(
            roi_dimensions(&[json!(32), json!(32), json!(48), json!(32)]).unwrap(),
            [32, 32, 48, 32]
        );
    }
}
