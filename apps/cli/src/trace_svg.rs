//! Pure-Rust PNG-to-vector SVG contour tracer (`rve trace-svg`).
//!
//! Decodes a PNG via `rve_graphics::rasterize_png`, thresholds luma/alpha into a binary mask,
//! extracts contours with Marching Squares, chains segments into polylines, simplifies via
//! Douglas-Peucker, and emits a clean `<svg><path .../></svg>` document.

use clap::Args;
use rve_graphics::{PngLimits, rasterize_png};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct TraceSvgArgs {
    /// Input PNG file path to trace.
    pub(crate) input: PathBuf,
    /// Destination SVG file path.
    #[arg(long)]
    pub(crate) output: PathBuf,
    /// Foreground luma/alpha threshold in 1..=254 (default 128).
    #[arg(long, default_value_t = 128)]
    pub(crate) threshold: u8,
    /// Douglas-Peucker simplification tolerance in pixels (0.0..=16.0, default 1.5).
    #[arg(long, default_value_t = 1.5)]
    pub(crate) simplify: f64,
    /// Invert foreground/background classification.
    #[arg(long)]
    pub(crate) invert: bool,
    /// SVG path fill color (default "#ffffff").
    #[arg(long, default_value = "#ffffff")]
    pub(crate) fill: String,
}

fn dist_point_to_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-12 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
    let px = a[0] + t * dx;
    let py = a[1] + t * dy;
    ((p[0] - px).powi(2) + (p[1] - py).powi(2)).sqrt()
}

fn douglas_peucker(pts: &[[f64; 2]], eps: f64) -> Vec<[f64; 2]> {
    if pts.len() <= 2 || eps <= 0.0 {
        return pts.to_vec();
    }
    let first = pts[0];
    let last = pts[pts.len() - 1];
    let mut max_d = 0.0_f64;
    let mut split = 0_usize;
    for (i, &p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
        let d = dist_point_to_seg(p, first, last);
        if d > max_d {
            max_d = d;
            split = i;
        }
    }
    if max_d > eps {
        let mut left = douglas_peucker(&pts[..=split], eps);
        let right = douglas_peucker(&pts[split..], eps);
        left.pop();
        left.extend_from_slice(&right);
        left
    } else {
        vec![first, last]
    }
}

pub(crate) fn trace_png_bytes_to_svg(
    png_bytes: &[u8],
    threshold: u8,
    simplify: f64,
    invert: bool,
    fill: &str,
) -> Result<(String, usize, usize), Box<dyn Error>> {
    let img = rasterize_png(png_bytes, &PngLimits::default())?;
    let w = img.width as usize;
    let h = img.height as usize;
    let thr = f32::from(threshold);

    // Padded binary grid so border-touching shapes produce closed contours.
    let pw = w + 2;
    let ph = h + 2;
    let mut mask = vec![false; pw * ph];
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            let a = f32::from(img.rgba[o + 3]);
            let luma = 0.2126 * f32::from(img.rgba[o])
                + 0.7152 * f32::from(img.rgba[o + 1])
                + 0.0722 * f32::from(img.rgba[o + 2]);
            let val = luma * (a / 255.0);
            let fg = if invert { val < thr } else { val >= thr };
            mask[(y + 1) * pw + (x + 1)] = fg;
        }
    }

    // Marching Squares edge table (midpoints of top=0, right=1, bottom=2, left=3).
    let edge_pt = |cx: usize, cy: usize, edge: u8| -> [f64; 2] {
        let x = (cx as f64) - 0.5;
        let y = (cy as f64) - 0.5;
        match edge {
            0 => [x + 0.5, y],
            1 => [x + 1.0, y + 0.5],
            2 => [x + 0.5, y + 1.0],
            _ => [x, y + 0.5],
        }
    };
    let quant =
        |p: [f64; 2]| -> (i32, i32) { ((p[0] * 2.0).round() as i32, (p[1] * 2.0).round() as i32) };

    let mut adj: HashMap<(i32, i32), Vec<(i32, i32)>> = HashMap::new();
    let mut coords: HashMap<(i32, i32), [f64; 2]> = HashMap::new();
    let mut add_seg = |p0: [f64; 2], p1: [f64; 2]| {
        let k0 = quant(p0);
        let k1 = quant(p1);
        coords.insert(k0, p0);
        coords.insert(k1, p1);
        adj.entry(k0).or_default().push(k1);
        adj.entry(k1).or_default().push(k0);
    };

    for cy in 0..(ph - 1) {
        for cx in 0..(pw - 1) {
            let tl = u8::from(mask[cy * pw + cx]);
            let tr = u8::from(mask[cy * pw + cx + 1]);
            let br = u8::from(mask[(cy + 1) * pw + cx + 1]);
            let bl = u8::from(mask[(cy + 1) * pw + cx]);
            let code = (tl << 3) | (tr << 2) | (br << 1) | bl;
            let segs: &[(u8, u8)] = match code {
                1 | 14 => &[(3, 2)],
                2 | 13 => &[(2, 1)],
                3 | 12 => &[(3, 1)],
                4 | 11 => &[(0, 1)],
                5 => &[(3, 0), (2, 1)],
                6 | 9 => &[(0, 2)],
                7 | 8 => &[(3, 0)],
                10 => &[(3, 2), (0, 1)],
                _ => &[],
            };
            for &(e0, e1) in segs {
                add_seg(edge_pt(cx, cy, e0), edge_pt(cx, cy, e1));
            }
        }
    }

    // Chain undirected edges into closed loops.
    let mut visited_edges: std::collections::HashSet<((i32, i32), (i32, i32))> =
        std::collections::HashSet::new();
    let norm_edge = |a: (i32, i32), b: (i32, i32)| if a < b { (a, b) } else { (b, a) };

    let mut path_data = String::new();
    let mut contour_count = 0_usize;
    let mut vertex_count = 0_usize;
    let mut keys: Vec<(i32, i32)> = adj.keys().copied().collect();
    keys.sort_unstable();

    for start in keys {
        loop {
            let next_opt = adj.get(&start).and_then(|nbrs| {
                nbrs.iter()
                    .copied()
                    .find(|&n| !visited_edges.contains(&norm_edge(start, n)))
            });
            let Some(mut curr) = next_opt else {
                break;
            };
            let mut prev = start;
            visited_edges.insert(norm_edge(prev, curr));
            let mut poly = vec![coords[&start], coords[&curr]];
            while curr != start {
                let step = adj.get(&curr).and_then(|nbrs| {
                    nbrs.iter()
                        .copied()
                        .find(|&n| n != prev && !visited_edges.contains(&norm_edge(curr, n)))
                });
                let Some(nxt) = step else {
                    break;
                };
                visited_edges.insert(norm_edge(curr, nxt));
                poly.push(coords[&nxt]);
                prev = curr;
                curr = nxt;
            }
            if poly.len() >= 3 {
                let simp = douglas_peucker(&poly, simplify);
                if simp.len() >= 3 {
                    contour_count += 1;
                    vertex_count += simp.len();
                    let _ = write!(path_data, "M{:.1} {:.1}", simp[0][0], simp[0][1]);
                    for p in &simp[1..] {
                        let _ = write!(path_data, " L{:.1} {:.1}", p[0], p[1]);
                    }
                    path_data.push_str(" Z ");
                }
            }
        }
    }

    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n  <path d=\"{}\" fill=\"{fill}\" fill-rule=\"evenodd\"/>\n</svg>\n",
        path_data.trim()
    );
    Ok((svg, contour_count, vertex_count))
}

pub(crate) fn run(args: TraceSvgArgs) -> Result<Value, Box<dyn Error>> {
    if !args.simplify.is_finite() || !(0.0..=16.0).contains(&args.simplify) {
        return Err("--simplify must be in 0.0..=16.0".into());
    }
    let png_bytes = fs::read(&args.input)?;
    let (svg, contours, vertices) = trace_png_bytes_to_svg(
        &png_bytes,
        args.threshold,
        args.simplify,
        args.invert,
        &args.fill,
    )?;
    if let Some(parent) = args.output.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(&args.output, svg.as_bytes())?;
    Ok(json!({
        "output": args.output.display().to_string(),
        "contours": contours,
        "vertices": vertices,
        "threshold": args.threshold,
        "simplify": args.simplify,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_render::Frame;

    #[test]
    fn trace_svg_extracts_closed_contour_from_png_and_rasterizes_cleanly() {
        let dir = std::env::temp_dir().join(format!("rve-tracesvg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 16..48 {
            for x in 16..48 {
                let o = (y * 64 + x) * 4;
                rgba[o..o + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let png_path = dir.join("square.png");
        let svg_path = dir.join("square.svg");
        Frame {
            width: 64,
            height: 64,
            rgba,
        }
        .save_png(&png_path)
        .unwrap();
        let res = run(TraceSvgArgs {
            input: png_path,
            output: svg_path.clone(),
            threshold: 128,
            simplify: 1.5,
            invert: false,
            fill: "#ffffff".into(),
        })
        .unwrap();
        assert_eq!(res["contours"].as_u64(), Some(1));
        let svg = fs::read_to_string(&svg_path).unwrap();
        assert!(svg.contains("<path d=\"M") && svg.contains(" Z\""));
        let raster = rve_graphics::rasterize_svg(
            svg.as_bytes(),
            64,
            64,
            &rve_graphics::SvgLimits::default(),
        )
        .unwrap();
        assert_eq!((raster.width, raster.height), (64, 64));
        let _ = fs::remove_dir_all(&dir);
    }
}
