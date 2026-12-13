//! Descriptive 4:2:0 chroma variation diagnostic, not an encoder simulator.

use rve_render::Frame;
use serde_json::{Value, json};

const TOP_CELLS: usize = 12;

fn chroma(pixel: &[u8]) -> [f64; 2] {
    let alpha = f64::from(pixel[3]) / 255.0;
    let transfer = |byte: u8| {
        let srgb = f64::from(byte) / 255.0;
        let linear = if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        };
        let matte = linear * alpha;
        if matte < 0.018 {
            4.5 * matte
        } else {
            1.099 * matte.powf(0.45) - 0.099
        }
    };
    // Match the export's black-matte and Rec.709 conventions in f64.
    let r = transfer(pixel[0]);
    let g = transfer(pixel[1]);
    let b = transfer(pixel[2]);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [224.0 * (b - y) / 1.8556, 224.0 * (r - y) / 1.5748]
}

#[derive(Clone, Copy)]
struct Cell {
    x: u32,
    y: u32,
    score: f64,
}

#[derive(Clone, Copy)]
struct Edge {
    x: u32,
    y: u32,
    direction: &'static str,
    score: f64,
}

fn rank_edge(top: &mut Vec<Edge>, edge: Edge) {
    top.push(edge);
    top.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.y.cmp(&b.y))
            .then(a.x.cmp(&b.x))
            .then(a.direction.cmp(b.direction))
    });
    top.truncate(TOP_CELLS);
}

fn rank(top: &mut Vec<Cell>, cell: Cell) {
    // Keep only a bounded list; stable coordinate ordering breaks equal-score ties.
    top.push(cell);
    top.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.y.cmp(&b.y))
            .then(a.x.cmp(&b.x))
    });
    top.truncate(TOP_CELLS);
}

pub(crate) fn validate_threshold(threshold: f64) -> Result<(), &'static str> {
    if !threshold.is_finite() || !(0.0..=224.0).contains(&threshold) {
        return Err("chroma threshold must be finite and between 0 and 224");
    }
    Ok(())
}

pub(crate) fn validate_dimensions(width: u32, height: u32) -> Result<u64, &'static str> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err("chroma diagnostic requires nonzero even dimensions");
    }
    if width > 16_384 || height > 16_384 {
        return Err("chroma diagnostic exceeds the dimension budget");
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or("chroma diagnostic pixel count overflow")?;
    if pixels > 16_777_216 {
        return Err("chroma diagnostic exceeds the pixel budget");
    }
    Ok(pixels)
}

pub(crate) fn analyze(
    frame: &Frame,
    threshold: f64,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Value, &'static str> {
    validate_threshold(threshold)?;
    let pixels = validate_dimensions(frame.width, frame.height)?;
    if usize::try_from(pixels * 4).ok() != Some(frame.rgba.len()) {
        return Err("chroma diagnostic frame is malformed");
    }
    let width = frame.width as usize;
    let cells_wide = width / 2;
    // Only adjacent-row cell means are retained; no additional full-frame image is allocated.
    let mut previous = vec![[0.0; 2]; cells_wide];
    let mut current = vec![[0.0; 2]; cells_wide];
    let mut top: Vec<Cell> = Vec::new();
    let mut top_edges: Vec<Edge> = Vec::new();
    let (mut sum, mut max, mut above, mut neighbor_max, mut neighbor_above, mut neighbor_count) =
        (0.0_f64, 0.0_f64, 0_u64, 0.0_f64, 0_u64, 0_u64);
    for y in (0..frame.height as usize).step_by(2) {
        // Large frames can stop between bounded batches of rows.
        if y % 32 == 0 && cancelled() {
            return Err("chroma diagnostic cancelled");
        }
        for x in (0..width).step_by(2) {
            let p = |dx: usize, dy: usize| {
                let start = ((y + dy) * width + x + dx) * 4;
                chroma(&frame.rgba[start..start + 4])
            };
            let values = [p(0, 0), p(1, 0), p(0, 1), p(1, 1)];
            let mean = [
                values.iter().map(|v| v[0]).sum::<f64>() / 4.0,
                values.iter().map(|v| v[1]).sum::<f64>() / 4.0,
            ];
            let score = values
                .iter()
                .map(|v| (v[0] - mean[0]).abs().max((v[1] - mean[1]).abs()))
                .fold(0.0, f64::max);
            sum += score;
            max = max.max(score);
            if score > threshold {
                above += 1;
                if top.len() < TOP_CELLS || score > top.last().expect("nonempty").score {
                    rank(
                        &mut top,
                        Cell {
                            x: x as u32,
                            y: y as u32,
                            score,
                        },
                    );
                }
            }
            let col = x / 2;
            current[col] = mean;
            // Adjacent block jumps are reported separately because reconstruction can blur across cell boundaries.
            for (direction, neighbor) in [
                if col > 0 {
                    ("left", Some(current[col - 1]))
                } else {
                    ("left", None)
                },
                ("above", if y > 0 { Some(previous[col]) } else { None }),
            ]
            .into_iter()
            {
                let Some(neighbor) = neighbor else {
                    continue;
                };
                let difference = (mean[0] - neighbor[0])
                    .abs()
                    .max((mean[1] - neighbor[1]).abs());
                neighbor_max = neighbor_max.max(difference);
                neighbor_count += 1;
                if difference > threshold {
                    neighbor_above += 1;
                    if top_edges.len() < TOP_CELLS
                        || difference > top_edges.last().expect("nonempty").score
                    {
                        rank_edge(
                            &mut top_edges,
                            Edge {
                                x: x as u32,
                                y: y as u32,
                                direction,
                                score: difference,
                            },
                        );
                    }
                }
            }
        }
        std::mem::swap(&mut current, &mut previous);
    }
    if cancelled() {
        return Err("chroma diagnostic cancelled");
    }
    let cells = pixels / 4;
    Ok(json!({
        "format_version": 1,
        "scope": "descriptive-chroma-variation-not-an-encoded-quality-prediction",
        "width": frame.width, "height": frame.height,
        "source": "straight-alpha-srgb-rgba; flattened-over-black-in-linear-light; rec709-transfer",
        "threshold_chroma_codes": threshold,
        "threshold_is_acceptance_limit": false,
        "cells": cells,
        "within_cell": {"mean_max_deviation_codes":sum / cells as f64, "max_deviation_codes":max, "cells_above_threshold":above,
            "top_cells":top.iter().map(|c| json!({"x":c.x,"y":c.y,"width":2,"height":2,"max_deviation_codes":c.score})).collect::<Vec<_>>()},
        "adjacent_cell_means": {"comparisons":neighbor_count,"max_difference_codes":neighbor_max,"comparisons_above_threshold":neighbor_above,
            "top_edges":top_edges.iter().map(|e| json!({"x":e.x,"y":e.y,"neighbor":e.direction,"max_difference_codes":e.score})).collect::<Vec<_>>()},
        "limitations": "No chroma rounding, decoder reconstruction, compression, temporal sampling, transfer metadata, display or human quality assessment is modeled. Threshold is an exploratory filter, not a pass/fail criterion."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_transparent_and_isoluminant_cells_have_expected_chroma() {
        // Hidden RGB beneath zero alpha is irrelevant after linear black matting.
        let f = Frame {
            width: 2,
            height: 2,
            rgba: vec![255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0],
        };
        let result = analyze(&f, 1.0, || false).unwrap();
        assert_eq!(result["within_cell"]["max_deviation_codes"], 0.0);
        let gray = Frame {
            width: 2,
            height: 2,
            rgba: vec![
                0, 0, 0, 255, 80, 80, 80, 255, 160, 160, 160, 255, 255, 255, 255, 255,
            ],
        };
        assert!(
            analyze(&gray, 1.0, || false).unwrap()["within_cell"]["max_deviation_codes"]
                .as_f64()
                .unwrap()
                < 1e-12
        );
    }
    #[test]
    fn independent_primary_formula_and_adjacent_boundaries() {
        // Pure blue has Cb=112 and pure red has Cb=-25.666... before the 128 offset.
        let f = Frame {
            width: 4,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 0,
                0, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255,
            ],
        };
        let result = analyze(&f, 20.0, || false).unwrap();
        let expected = (112.0 + 224.0 * 0.2126 / 1.8556) / 2.0;
        assert!(
            (result["within_cell"]["max_deviation_codes"]
                .as_f64()
                .unwrap()
                - expected)
                .abs()
                < 1e-10
        );
        assert_eq!(result["within_cell"]["cells_above_threshold"], 1);
        assert_eq!(
            result["adjacent_cell_means"]["comparisons_above_threshold"],
            1
        );
        // Aligned color boundaries have uniform cells but appear in the adjacent-edge list.
        let aligned = Frame {
            width: 4,
            height: 2,
            rgba: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 255,
                255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 255,
            ],
        };
        let result = analyze(&aligned, 20.0, || false).unwrap();
        assert_eq!(result["within_cell"]["cells_above_threshold"], 0);
        assert_eq!(result["adjacent_cell_means"]["top_edges"][0]["x"], 2);
        assert_eq!(
            result["adjacent_cell_means"]["top_edges"][0]["neighbor"],
            "left"
        );
        assert!(analyze(&f, f64::NAN, || false).is_err());
        assert!(analyze(&f, 20.0, || true).is_err());
        assert!(
            analyze(
                &Frame {
                    width: 3,
                    height: 2,
                    rgba: vec![0; 24]
                },
                1.0,
                || false
            )
            .is_err()
        );
    }
}
