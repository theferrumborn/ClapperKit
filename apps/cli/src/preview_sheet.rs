//! Bounded, ordered full-resolution frame grids and 3-sheet visual review packs for CLI inspection.
use rve_render::{Frame, Renderer};
use rve_scene::Scene;
use std::error::Error;
use std::path::{Path, PathBuf};

// Bound the sheet and one live renderer output together; renderer internals,
// GPU driver allocations and PNG encoder buffers have separate accounting.
const MAX_SHEET_AND_FRAME_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_FRAMES: usize = 16;
const MAX_AXIS: u32 = 16_384;

#[derive(Clone, Copy)]
pub(crate) struct Layout {
    pub rows: u32,
    width: u32,
    height: u32,
    frame_bytes: usize,
    sheet_bytes: usize,
    columns: u32,
}

pub(crate) fn layout(
    scene: &Scene,
    frames: &[u64],
    columns: u32,
) -> Result<Layout, Box<dyn Error>> {
    if frames.is_empty() || frames.len() > MAX_FRAMES {
        return Err("preview sheet requires 1 to 16 frames".into());
    }
    if columns == 0 || usize::try_from(columns)? > frames.len() {
        return Err("preview sheet columns must be between 1 and frame count".into());
    }
    if frames.iter().any(|frame| *frame >= scene.duration_frames) {
        return Err("preview sheet frame outside scene duration".into());
    }
    let rows = u32::try_from(frames.len())?.div_ceil(columns);
    let width = scene
        .width
        .checked_mul(columns)
        .ok_or("sheet width overflow")?;
    let height = scene
        .height
        .checked_mul(rows)
        .ok_or("sheet height overflow")?;
    if width == 0 || height == 0 || width > MAX_AXIS || height > MAX_AXIS {
        return Err("preview sheet dimensions exceed limit".into());
    }
    let bytes = |w: u32, h: u32| -> Result<usize, Box<dyn Error>> {
        Ok(usize::try_from(
            u64::from(w)
                .checked_mul(u64::from(h))
                .and_then(|n| n.checked_mul(4))
                .ok_or("sheet byte overflow")?,
        )?)
    };
    let sheet_bytes = bytes(width, height)?;
    let frame_bytes = bytes(scene.width, scene.height)?;
    if sheet_bytes
        .checked_add(frame_bytes)
        .is_none_or(|n| n > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("preview sheet and one frame exceed 64 MiB".into());
    }
    Ok(Layout {
        rows,
        width,
        height,
        frame_bytes,
        sheet_bytes,
        columns,
    })
}

pub(crate) fn render(
    scene: &Scene,
    renderer: &mut Renderer,
    frames: &[u64],
    layout: Layout,
) -> Result<Frame, Box<dyn Error>> {
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(layout.sheet_bytes)?;
    // Allocators may reserve more than requested; include the actual capacity.
    if pixels
        .capacity()
        .checked_add(layout.frame_bytes)
        .is_none_or(|n| n > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("preview sheet allocation exceeds 64 MiB".into());
    }
    pixels.resize(layout.sheet_bytes, 0);
    let source_stride = usize::try_from(scene.width)? * 4;
    let dest_stride = usize::try_from(layout.width)? * 4;
    for (cell, &frame) in frames.iter().enumerate() {
        let image = renderer.render(scene, frame)?;
        if image.width != scene.width
            || image.height != scene.height
            || image.rgba.len() != layout.frame_bytes
        {
            return Err("renderer returned invalid sheet frame".into());
        }
        if pixels
            .capacity()
            .checked_add(image.rgba.capacity())
            .is_none_or(|n| n > MAX_SHEET_AND_FRAME_BYTES)
        {
            return Err("preview sheet and rendered allocation exceed 64 MiB".into());
        }
        let x = (cell % usize::try_from(layout.columns)?) * source_stride;
        let y = (cell / usize::try_from(layout.columns)?) * usize::try_from(scene.height)?;
        for row in 0..usize::try_from(scene.height)? {
            let src = row * source_stride;
            let dst = (y + row) * dest_stride + x;
            pixels[dst..dst + source_stride].copy_from_slice(&image.rgba[src..src + source_stride]);
        }
    }
    Ok(Frame {
        width: layout.width,
        height: layout.height,
        rgba: pixels,
    })
}

/// Evenly spaced frames from `a..b` (half-open) or `a..=b`, first and last included.
pub(crate) fn spaced_frames(range: &str, count: usize) -> Result<Vec<u64>, Box<dyn Error>> {
    let (start, end) = range
        .split_once("..")
        .ok_or("range must be START..END or START..=END")?;
    let start: u64 = start
        .parse()
        .map_err(|_| "range start must be a frame index")?;
    let last = match end.strip_prefix('=') {
        Some(end) => end
            .parse::<u64>()
            .map_err(|_| "range end must be a frame index")?,
        None => end
            .parse::<u64>()
            .map_err(|_| "range end must be a frame index")?
            .checked_sub(1)
            .ok_or("range is empty")?,
    };
    if last < start || count == 0 || count > MAX_FRAMES {
        return Err("range must be non-empty and count between 1 and 16".into());
    }
    let span = u128::from(last - start);
    let steps = (count as u128 - 1).max(1);
    // Duplicate indices on short ranges are kept so the cell count stays as requested.
    Ok((0..count as u128)
        .map(|index| start + (span * index / steps) as u64)
        .collect())
}

/// Blend the frames with equal weight into one image of the scene's size.
// ponytail: averages encoded 8-bit values, which is enough to read motion arcs; not linear-light.
pub(crate) fn onion(
    scene: &Scene,
    renderer: &mut Renderer,
    frames: &[u64],
    layout: Layout,
) -> Result<Frame, Box<dyn Error>> {
    // At most 16 encoded bytes are summed, so u16 retains every exact value.
    let sum_bytes = layout
        .frame_bytes
        .checked_mul(std::mem::size_of::<u16>())
        .ok_or("onion accumulator size overflow")?;
    if sum_bytes
        .checked_add(layout.frame_bytes)
        .is_none_or(|bytes| bytes > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("onion accumulator and one frame exceed 64 MiB".into());
    }
    let mut sums: Vec<u16> = Vec::new();
    sums.try_reserve_exact(layout.frame_bytes)?;
    if sums
        .capacity()
        .checked_mul(std::mem::size_of::<u16>())
        .and_then(|bytes| bytes.checked_add(layout.frame_bytes))
        .is_none_or(|bytes| bytes > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("onion allocation exceeds 64 MiB".into());
    }
    sums.resize(layout.frame_bytes, 0);
    for &frame in frames {
        let image = renderer.render(scene, frame)?;
        if image.width != scene.width
            || image.height != scene.height
            || image.rgba.len() != layout.frame_bytes
        {
            return Err("renderer returned invalid onion frame".into());
        }
        if sums
            .capacity()
            .checked_mul(std::mem::size_of::<u16>())
            .and_then(|bytes| bytes.checked_add(image.rgba.capacity()))
            .is_none_or(|bytes| bytes > MAX_SHEET_AND_FRAME_BYTES)
        {
            return Err("onion accumulator and rendered allocation exceed 64 MiB".into());
        }
        for (sum, value) in sums.iter_mut().zip(&image.rgba) {
            *sum += u16::from(*value);
        }
    }
    let count = u16::try_from(frames.len())?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(layout.frame_bytes)?;
    if sums
        .capacity()
        .checked_mul(std::mem::size_of::<u16>())
        .and_then(|bytes| bytes.checked_add(rgba.capacity()))
        .is_none_or(|bytes| bytes > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("onion accumulator and output allocation exceed 64 MiB".into());
    }
    rgba.extend(
        sums.into_iter()
            .map(|sum| ((sum + count / 2) / count) as u8),
    );
    Ok(Frame {
        width: scene.width,
        height: scene.height,
        rgba,
    })
}

/// Compare two drawings at the same coordinates. Equal brightness stays neutral.
pub(crate) fn pose_trace(
    scene: &Scene,
    renderer: &mut Renderer,
    frames: [u64; 2],
    layout: Layout,
) -> Result<Frame, Box<dyn Error>> {
    let mut first = renderer.render(scene, frames[0])?;
    let second = renderer.render(scene, frames[1])?;
    for image in [&first, &second] {
        if image.width != scene.width
            || image.height != scene.height
            || image.rgba.len() != layout.frame_bytes
        {
            return Err("renderer returned invalid pose trace frame".into());
        }
    }
    if first.rgba.capacity().saturating_add(second.rgba.capacity()) > MAX_SHEET_AND_FRAME_BYTES {
        return Err("pose trace allocations exceed 64 MiB".into());
    }
    // Composite straight RGBA onto white so hidden RGB cannot produce motion.
    let brightness = |px: &[u8]| {
        let alpha = u32::from(px[3]);
        let gray =
            (54 * u32::from(px[0]) + 183 * u32::from(px[1]) + 19 * u32::from(px[2]) + 128) / 256;
        ((gray * alpha + 255 * (255 - alpha) + 127) / 255) as u8
    };
    for (before, after) in first
        .rgba
        .chunks_exact_mut(4)
        .zip(second.rgba.chunks_exact(4))
    {
        let red = brightness(before);
        let cyan = brightness(after);
        before.copy_from_slice(&[red, cyan, cyan, 255]);
    }
    Ok(first)
}

pub(crate) struct ReviewSheetMeta {
    pub path: PathBuf,
    pub frames: Vec<u64>,
    pub columns: u32,
    pub rows: u32,
    pub cell_width: u32,
    pub cell_height: u32,
    pub width: u32,
    pub height: u32,
}

pub(crate) struct ReviewPack {
    pub beats: ReviewSheetMeta,
    pub cuts: ReviewSheetMeta,
    pub phone: ReviewSheetMeta,
    pub beats_image: Frame,
    pub cuts_image: Frame,
    pub phone_image: Frame,
}

/// Derive the three sibling PNG paths for `rve preview-sheet --review --output BASE`.
pub(crate) fn review_output_paths(output: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let parent = output.parent().unwrap_or_else(|| Path::new(""));
    let stem = output
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("review");
    (
        parent.join(format!("{stem}-beats.png")),
        parent.join(format!("{stem}-cuts.png")),
        parent.join(format!("{stem}-phone.png")),
    )
}

/// Select beat frames (opening/settled/climax per scene) and cut-strip frames
/// (`-0.2s | cut | +0.2s` around scene boundaries) for `--review`.
pub(crate) fn review_frame_sets(scene: &Scene) -> (Vec<u64>, Vec<u64>) {
    let duration = scene.duration_frames;
    if duration <= 1 {
        return (vec![0], vec![0]);
    }
    let last = duration - 1;
    let mut cuts: Vec<u64> = Vec::new();
    for layer in &scene.layers {
        if layer.start_frame > 0 && layer.start_frame < duration {
            cuts.push(layer.start_frame);
        }
        if let Some(end) = layer.end_frame
            && end > 0
            && end < duration
        {
            cuts.push(end);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    // Collapse transition-overlap pairs within 15 frames into one logical cut point.
    let mut merged_cuts: Vec<u64> = Vec::new();
    for c in cuts {
        if merged_cuts
            .last()
            .is_none_or(|&prev| c.saturating_sub(prev) > 15)
        {
            merged_cuts.push(c);
        }
    }

    let mut segments: Vec<(u64, u64)> = Vec::new();
    let mut cursor = 0_u64;
    for &c in &merged_cuts {
        if c > cursor {
            segments.push((cursor, c));
        }
        cursor = c;
    }
    if cursor < duration {
        segments.push((cursor, duration));
    }

    // Beats: up to 12 frames covering every segment's early-settled and climax moments.
    let mut beats: Vec<u64> = Vec::new();
    if segments.len() <= 1 {
        let count = 6_usize.min(duration as usize);
        for i in 0..count {
            let f = if count <= 1 {
                0
            } else {
                (i as u64 * last) / (count as u64 - 1)
            };
            if beats.last() != Some(&f) {
                beats.push(f);
            }
        }
    } else if segments.len() <= 6 {
        for &(s, e) in &segments {
            let span = e.saturating_sub(s).max(1);
            let early = (s + ((span * 28) / 100)).min(last);
            let late = (s + ((span * 74) / 100)).min(last);
            beats.push(early);
            if late != early {
                beats.push(late);
            }
        }
    } else {
        for &(s, e) in segments.iter().take(12) {
            let span = e.saturating_sub(s).max(1);
            beats.push((s + span / 2).min(last));
        }
    }
    beats.truncate(12);
    if beats.is_empty() {
        beats.push(0);
    }

    // Cuts strip: `-0.2s | cut | +0.2s` around up to 4 evenly distributed cuts.
    let fps = f64::from(scene.fps.numerator.max(1)) / f64::from(scene.fps.denominator.max(1));
    let delta = ((fps * 0.2).round() as u64).max(2);
    let mut cut_frames: Vec<u64> = Vec::new();
    if !merged_cuts.is_empty() {
        let max_cuts = 4_usize;
        let selected: Vec<u64> = if merged_cuts.len() <= max_cuts {
            merged_cuts
        } else {
            (0..max_cuts)
                .map(|i| merged_cuts[i * (merged_cuts.len() - 1) / (max_cuts - 1)])
                .collect()
        };
        for c in selected {
            cut_frames.push(c.saturating_sub(delta));
            cut_frames.push(c.min(last));
            cut_frames.push((c + delta).min(last));
        }
    } else {
        let count = 6_usize.min(duration as usize);
        for i in 0..count {
            let f = if count <= 1 {
                0
            } else {
                (i as u64 * last) / (count as u64 - 1)
            };
            cut_frames.push(f);
        }
    }

    (beats, cut_frames)
}

/// Pure-Rust box/bilinear downscaler for bounded contact-sheet and 360px phone review grids.
pub(crate) fn downscale_frame(src: &Frame, dst_w: u32, dst_h: u32) -> Frame {
    if src.width == dst_w && src.height == dst_h {
        return Frame {
            width: src.width,
            height: src.height,
            rgba: src.rgba.clone(),
        };
    }
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut out = vec![0_u8; dw * dh * 4];
    let scale_x = sw as f64 / dw as f64;
    let scale_y = sh as f64 / dh as f64;

    for dy in 0..dh {
        let sy0 = ((dy as f64) * scale_y).floor() as usize;
        let sy1 = (((dy + 1) as f64) * scale_y).ceil() as usize;
        let sy0 = sy0.min(sh.saturating_sub(1));
        let sy1 = sy1.clamp(sy0 + 1, sh);
        for dx in 0..dw {
            let sx0 = ((dx as f64) * scale_x).floor() as usize;
            let sx1 = (((dx + 1) as f64) * scale_x).ceil() as usize;
            let sx0 = sx0.min(sw.saturating_sub(1));
            let sx1 = sx1.clamp(sx0 + 1, sw);
            let mut acc = [0_u64; 4];
            let mut count = 0_u64;
            for sy in sy0..sy1 {
                let row = sy * sw * 4;
                for sx in sx0..sx1 {
                    let off = row + sx * 4;
                    acc[0] += u64::from(src.rgba[off]);
                    acc[1] += u64::from(src.rgba[off + 1]);
                    acc[2] += u64::from(src.rgba[off + 2]);
                    acc[3] += u64::from(src.rgba[off + 3]);
                    count += 1;
                }
            }
            let dst_off = (dy * dw + dx) * 4;
            let denom = count.max(1);
            out[dst_off] = ((acc[0] + denom / 2) / denom) as u8;
            out[dst_off + 1] = ((acc[1] + denom / 2) / denom) as u8;
            out[dst_off + 2] = ((acc[2] + denom / 2) / denom) as u8;
            out[dst_off + 3] = ((acc[3] + denom / 2) / denom) as u8;
        }
    }
    Frame {
        width: dst_w.max(1),
        height: dst_h.max(1),
        rgba: out,
    }
}

fn blank_grid(
    count: usize,
    columns: u32,
    cell_w: u32,
    cell_h: u32,
) -> Result<(Frame, u32), Box<dyn Error>> {
    if count == 0 {
        return Err("review sheet requires at least one frame".into());
    }
    let cols = columns.max(1).min(u32::try_from(count)?);
    let rows = u32::try_from(count)?.div_ceil(cols);
    let width = cell_w
        .checked_mul(cols)
        .ok_or("review sheet width overflow")?;
    let height = cell_h
        .checked_mul(rows)
        .ok_or("review sheet height overflow")?;
    let total_bytes = usize::try_from(u64::from(width) * u64::from(height) * 4)?;
    if total_bytes > MAX_SHEET_AND_FRAME_BYTES {
        return Err("review sheet exceeds 64 MiB limit".into());
    }
    Ok((
        Frame {
            width,
            height,
            rgba: vec![0; total_bytes],
        },
        rows,
    ))
}

// Fill every occurrence of one time without retaining full-size source frames.
fn put_review_frame(
    grid: &mut Frame,
    indices: &[u64],
    time: u64,
    raw: &Frame,
    cell_w: u32,
    cell_h: u32,
) {
    if !indices.contains(&time) {
        return;
    }
    let scaled = downscale_frame(raw, cell_w, cell_h);
    let cols = (grid.width / cell_w) as usize;
    let stride = grid.width as usize * 4;
    let row_bytes = cell_w as usize * 4;
    for (i, _) in indices.iter().enumerate().filter(|(_, t)| **t == time) {
        let offset = (i / cols) * cell_h as usize * stride + (i % cols) * row_bytes;
        for (y, row) in scaled.rgba.chunks_exact(row_bytes).enumerate() {
            let start = offset + y * stride;
            grid.rgba[start..start + row_bytes].copy_from_slice(row);
        }
    }
}

fn scaled_dimensions(src_w: u32, src_h: u32, max_cell_w: u32) -> (u32, u32) {
    if src_w <= max_cell_w {
        return (src_w.max(1), src_h.max(1));
    }
    let w = max_cell_w.max(1);
    let h =
        ((u64::from(src_h) * u64::from(w) + u64::from(src_w) / 2) / u64::from(src_w)).max(1) as u32;
    (w, h)
}

/// Cap cell dimensions so `cols * rows` cells fit strictly inside `max_bytes` (e.g. 64 MiB),
/// preserving aspect ratio on vertical 9:16 (1080×1920) and 4K canvases.
fn budgeted_cell_dimensions(
    src_w: u32,
    src_h: u32,
    max_cell_w: u32,
    cols: u32,
    rows: u32,
    max_bytes: usize,
) -> (u32, u32) {
    let (mut w, mut h) = scaled_dimensions(src_w, src_h, max_cell_w);
    let grid_cells = u64::from(cols.max(1)) * u64::from(rows.max(1));
    let max_bytes_u64 = max_bytes as u64;
    let total_bytes = u64::from(w) * u64::from(h) * 4 * grid_cells;
    if total_bytes > max_bytes_u64 && total_bytes > 0 {
        let scale = ((max_bytes_u64 as f64) / (total_bytes as f64)).sqrt() * 0.99;
        w = ((f64::from(w) * scale).floor() as u32).max(1);
        h = ((u64::from(src_h) * u64::from(w) + u64::from(src_w) / 2) / u64::from(src_w)).max(1)
            as u32;
        while u64::from(w) * u64::from(h) * 4 * grid_cells > max_bytes_u64 && w > 1 {
            w -= 1;
            h = ((u64::from(src_h) * u64::from(w) + u64::from(src_w) / 2) / u64::from(src_w)).max(1)
                as u32;
        }
    }
    (w, h)
}

/// Render the 3-sheet visual review pack (`beats`, `cuts`, `phone`) in a single pass.
pub(crate) fn render_review_pack(
    scene: &Scene,
    renderer: &mut Renderer,
    output: &Path,
) -> Result<ReviewPack, Box<dyn Error>> {
    let (beats_path, cuts_path, phone_path) = review_output_paths(output);
    let (beat_indices, cut_indices) = review_frame_sets(scene);

    // Beats sheet: crisp <= 960px cells, auto-scaled under 64 MiB for vertical 9:16 and 4K.
    let beat_cols = if beat_indices.len() >= 6 {
        3
    } else {
        u32::try_from(beat_indices.len())?.max(1)
    };
    let beat_rows_est = u32::try_from(beat_indices.len())?
        .div_ceil(beat_cols)
        .max(1);
    let (beat_cw, beat_ch) = budgeted_cell_dimensions(
        scene.width,
        scene.height,
        960,
        beat_cols,
        beat_rows_est,
        MAX_SHEET_AND_FRAME_BYTES,
    );
    let (mut beats_image, beat_rows) = blank_grid(beat_indices.len(), beat_cols, beat_cw, beat_ch)?;

    // Phone sheet: exact <= 360px phone-width preview of every beat frame, auto-capped to 64 MiB.
    let (phone_cw, phone_ch) = budgeted_cell_dimensions(
        scene.width,
        scene.height,
        360,
        beat_cols,
        beat_rows_est,
        MAX_SHEET_AND_FRAME_BYTES,
    );
    let (mut phone_image, phone_rows) =
        blank_grid(beat_indices.len(), beat_cols, phone_cw, phone_ch)?;

    // Cuts strip: 3 columns (`-0.2s | cut | +0.2s` per row), <= 640px cells, auto-capped to 64 MiB.
    let cut_cols = 3_u32.min(u32::try_from(cut_indices.len())?.max(1));
    let cut_rows_est = u32::try_from(cut_indices.len())?.div_ceil(cut_cols).max(1);
    let (cut_cw, cut_ch) = budgeted_cell_dimensions(
        scene.width,
        scene.height,
        640,
        cut_cols,
        cut_rows_est,
        MAX_SHEET_AND_FRAME_BYTES,
    );
    let (mut cuts_image, cut_rows) = blank_grid(cut_indices.len(), cut_cols, cut_cw, cut_ch)?;

    // Sorted union preserves cell order while sharing render work across sheets.
    let times = beat_indices
        .iter()
        .chain(&cut_indices)
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    for time in times {
        let raw = renderer.render(scene, time)?;
        put_review_frame(
            &mut beats_image,
            &beat_indices,
            time,
            &raw,
            beat_cw,
            beat_ch,
        );
        put_review_frame(
            &mut phone_image,
            &beat_indices,
            time,
            &raw,
            phone_cw,
            phone_ch,
        );
        put_review_frame(&mut cuts_image, &cut_indices, time, &raw, cut_cw, cut_ch);
    }
    Ok(ReviewPack {
        beats: ReviewSheetMeta {
            path: beats_path,
            frames: beat_indices.clone(),
            columns: beat_cols,
            rows: beat_rows,
            cell_width: beat_cw,
            cell_height: beat_ch,
            width: beats_image.width,
            height: beats_image.height,
        },
        cuts: ReviewSheetMeta {
            path: cuts_path,
            frames: cut_indices,
            columns: cut_cols,
            rows: cut_rows,
            cell_width: cut_cw,
            cell_height: cut_ch,
            width: cuts_image.width,
            height: cuts_image.height,
        },
        phone: ReviewSheetMeta {
            path: phone_path,
            frames: beat_indices,
            columns: beat_cols,
            rows: phone_rows,
            cell_width: phone_cw,
            cell_height: phone_ch,
            width: phone_image.width,
            height: phone_image.height,
        },
        beats_image,
        cuts_image,
        phone_image,
    })
}

fn look_at_quat_xyzw(eye: [f64; 3], target: [f64; 3], up_hint: [f64; 3]) -> [f64; 4] {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    // Camera looks along -Z, so local +Z points from target toward eye.
    let z = norm(sub(eye, target));
    let x = norm(cross(up_hint, z));
    let y = cross(z, x);
    // Rotation matrix columns are [x, y, z]; convert to unit quaternion [qx, qy, qz, qw].
    let (m00, m01, m02) = (x[0], y[0], z[0]);
    let (m10, m11, m12) = (x[1], y[1], z[1]);
    let (m20, m21, m22) = (x[2], y[2], z[2]);
    let trace = m00 + m11 + m22;
    let (qx, qy, qz, qw) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        ((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        (0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        ((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        ((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
    };
    let len = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt().max(1e-12);
    [qx / len, qy / len, qz / len, qw / len]
}

/// Render a 2×2 quad-view (`front`, `right`, `top`, `iso`) contact sheet for the first
/// native `Scene3d` / `Scene3dTextured` layer in `scene`, obeying the 64 MiB sheet budget.
pub(crate) fn render_quad_3d(
    scene: &Scene,
    render_inputs: &rve_render::RendererInputs,
    frame: u64,
    backend: rve_render::Backend,
) -> Result<Frame, Box<dyn Error>> {
    if frame >= scene.duration_frames {
        return Err("quad-3d frame outside scene duration".into());
    }
    let layer_idx = scene
        .layers
        .iter()
        .position(|l| {
            matches!(
                l.content,
                rve_scene::Content::Scene3d { .. } | rve_scene::Content::Scene3dTextured { .. }
            )
        })
        .ok_or("preview-sheet --quad-3d requires at least one Scene3d layer")?;

    let cell_w = scene.width;
    let cell_h = scene.height;
    let grid_w = cell_w.checked_mul(2).ok_or("quad-3d width overflow")?;
    let grid_h = cell_h.checked_mul(2).ok_or("quad-3d height overflow")?;
    let cell_bytes = usize::try_from(u64::from(cell_w) * u64::from(cell_h) * 4)?;
    let sheet_bytes = cell_bytes
        .checked_mul(4)
        .ok_or("quad-3d byte size overflow")?;
    if sheet_bytes
        .checked_add(cell_bytes)
        .is_none_or(|n| n > MAX_SHEET_AND_FRAME_BYTES)
    {
        return Err("quad-3d preview sheet and one frame exceed 64 MiB".into());
    }

    // Estimate 3D bounding center and framing distance from object translations.
    let s3d_ref = match &scene.layers[layer_idx].content {
        rve_scene::Content::Scene3d { scene } => scene,
        rve_scene::Content::Scene3dTextured { scene, .. } => scene,
        _ => unreachable!(),
    };
    let (mut mn, mut mx) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for obj in &s3d_ref.objects {
        for k in 0..3 {
            let p = obj.transform.translation[k];
            let ext = obj.transform.scale[k].abs().max(0.5);
            mn[k] = mn[k].min(p - ext);
            mx[k] = mx[k].max(p + ext);
        }
    }
    let center = if mn[0].is_finite() {
        [
            (mn[0] + mx[0]) * 0.5,
            (mn[1] + mx[1]) * 0.5,
            (mn[2] + mx[2]) * 0.5,
        ]
    } else {
        [0.0, 0.0, 0.0]
    };
    let extent = if mn[0].is_finite() {
        ((mx[0] - mn[0]).max(mx[1] - mn[1]).max(mx[2] - mn[2]) * 0.5).max(1.0)
    } else {
        1.5
    };
    let dist = extent * 3.2;

    let views = [
        ([center[0], center[1], center[2] + dist], [0.0, 1.0, 0.0]),
        ([center[0] + dist, center[1], center[2]], [0.0, 1.0, 0.0]),
        (
            [center[0], center[1] + dist, center[2] + 1e-4],
            [0.0, 0.0, -1.0],
        ),
        (
            [
                center[0] + dist * 0.72,
                center[1] + dist * 0.52,
                center[2] + dist * 0.72,
            ],
            [0.0, 1.0, 0.0],
        ),
    ];

    let mut pixels = Vec::new();
    pixels.try_reserve_exact(sheet_bytes)?;
    pixels.resize(sheet_bytes, 0);
    let src_stride = usize::try_from(cell_w)? * 4;
    let dst_stride = usize::try_from(grid_w)? * 4;

    for (cell, (eye, up)) in views.into_iter().enumerate() {
        let mut variant = scene.clone();
        let quat = look_at_quat_xyzw(eye, center, up);
        match &mut variant.layers[layer_idx].content {
            rve_scene::Content::Scene3d { scene: s3d }
            | rve_scene::Content::Scene3dTextured { scene: s3d, .. } => {
                let mut cloned = (**s3d).clone();
                cloned.camera.pose.translation = eye;
                cloned.camera.pose.rotation_xyzw = quat;
                cloned.camera.animations.translation.clear();
                cloned.camera.animations.rotation.clear();
                *s3d = std::sync::Arc::new(cloned);
            }
            _ => {}
        }
        let mut renderer = Renderer::new_with_inputs(&variant, render_inputs.clone(), backend)?;
        let img = renderer.render(&variant, frame)?;
        let cx = (cell % 2) * src_stride;
        let cy = (cell / 2) * usize::try_from(cell_h)?;
        for row in 0..usize::try_from(cell_h)? {
            let src = row * src_stride;
            let dst = (cy + row) * dst_stride + cx;
            pixels[dst..dst + src_stride].copy_from_slice(&img.rgba[src..src + src_stride]);
        }
    }

    Ok(Frame {
        width: grid_w,
        height: grid_h,
        rgba: pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_sheet_budget_matches_allocator() {
        let guide = include_str!("../../../docs/MOTION_REFERENCE.md");
        let mib = MAX_SHEET_AND_FRAME_BYTES >> 20;
        // The published unit is MiB and includes both the sheet and one decoded frame.
        assert_eq!(mib << 20, MAX_SHEET_AND_FRAME_BYTES);
        assert!(guide.contains(&format!(
            "| Preview sheet | {mib} MiB for the sheet plus one frame"
        )));
    }
    use serde_json::json;

    #[test]
    fn spaced_frames_cover_both_ends_of_half_open_and_inclusive_ranges() {
        assert_eq!(spaced_frames("0..10", 4).unwrap(), [0, 3, 6, 9]);
        assert_eq!(spaced_frames("5..=9", 3).unwrap(), [5, 7, 9]);
        assert_eq!(spaced_frames("7..8", 1).unwrap(), [7]);
        assert_eq!(spaced_frames("2..4", 3).unwrap(), [2, 2, 3]);
        for bad in ["4..4", "9..3", "a..b", "5", "0..0"] {
            assert!(spaced_frames(bad, 2).is_err(), "{bad}");
        }
        assert!(spaced_frames("0..100", 17).is_err());
    }

    #[test]
    fn combined_sheet_and_one_frame_are_bounded_before_rendering() {
        let mut scene: Scene = serde_json::from_value(json!({"schema_version":2,"name":"bounds",
            "width":1920,"height":1080,"fps":{"numerator":30,"denominator":1},
            "duration_frames":20,"background":[0,0,0,1],"fonts":[],"layers":[]}))
        .unwrap();
        assert!(layout(&scene, &[0, 1, 2, 3], 2).is_ok());
        assert!(layout(&scene, &[0, 1, 2, 3, 4, 5, 6, 7], 4).is_err());
        scene.width = u32::MAX;
        assert!(layout(&scene, &[0, 1], 2).is_err());
    }

    #[test]
    fn review_grid_repeats_requested_cells_without_changing_order() {
        // The same time may appear on both sides of nearby cuts.
        let (mut grid, _) = blank_grid(4, 2, 1, 1).unwrap();
        for time in [1, 2, 3] {
            let raw = Frame {
                width: 1,
                height: 1,
                rgba: vec![time as u8, 0, 0, 255],
            };
            put_review_frame(&mut grid, &[3, 2, 1, 2], time, &raw, 1, 1);
        }
        assert_eq!(
            grid.rgba.chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>(),
            [3, 2, 1, 2]
        );
    }

    #[test]
    fn review_frame_sets_select_beats_and_cut_strips_for_multiscene() {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version": 2,
            "name": "review-sets",
            "width": 1280,
            "height": 720,
            "fps": {"numerator": 30, "denominator": 1},
            "duration_frames": 180,
            "background": [0.05, 0.05, 0.08, 1.0],
            "fonts": [],
            "layers": [
                {"id": "s1", "content": {"type": "rect", "width": 100, "height": 50}, "color": [1,1,1,1], "start_frame": 0, "end_frame": 60},
                {"id": "s2", "content": {"type": "rect", "width": 100, "height": 50}, "color": [1,1,1,1], "start_frame": 60, "end_frame": 120},
                {"id": "s3", "content": {"type": "rect", "width": 100, "height": 50}, "color": [1,1,1,1], "start_frame": 120, "end_frame": 180}
            ]
        }))
        .unwrap();
        let (beats, cuts) = review_frame_sets(&scene);
        assert_eq!(beats.len(), 6);
        // Two cut boundaries (60 and 120) -> 6 frames: [54, 60, 66, 114, 120, 126].
        assert_eq!(cuts, vec![54, 60, 66, 114, 120, 126]);
        let (b, c, p) = review_output_paths(Path::new("out/check.png"));
        assert_eq!(b, PathBuf::from("out/check-beats.png"));
        assert_eq!(c, PathBuf::from("out/check-cuts.png"));
        assert_eq!(p, PathBuf::from("out/check-phone.png"));
    }

    #[test]
    fn quad_3d_renders_2x2_grid_for_scene3d() {
        use rve_scene::Content;
        use rve_scene::scene3d::{
            AlphaMode3d, Camera3d, CullMode3d, DirectionalLight3d, Material3d, Mesh3d,
            MeshSource3d, Object3d, Pose3d, PoseAnimation3d, Projection3d, Scene3d, Shadow3d,
            SpatialSamples3d, Transform3d, TransformAnimation3d,
        };
        use std::sync::Arc;

        let s3d = Scene3d {
            width: 80,
            height: 60,
            clear_rgba: [0.08, 0.10, 0.14, 1.0],
            samples: SpatialSamples3d::Center,
            ambient_rgb: [0.3, 0.3, 0.3],
            environment_asset: None,
            camera: Camera3d {
                pose: Pose3d {
                    translation: [0.0, 0.0, 4.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                projection: Projection3d::Perspective {
                    vertical_fov_degrees: 45.0,
                },
                near: 0.1,
                far: 50.0,
                animations: PoseAnimation3d {
                    translation: Vec::new(),
                    rotation: Vec::new(),
                },
                depth_of_field: None,
                focus_object: None,
                atmosphere: None,
            },
            meshes: vec![Mesh3d {
                id: "box".into(),
                source: MeshSource3d::Box {
                    size: [1.0, 1.0, 1.0],
                },
            }],
            materials: vec![Material3d {
                id: "m".into(),
                base_rgba: [0.8, 0.4, 0.2, 1.0],
                alpha: AlphaMode3d::Opaque {},
                diffuse: 0.8,
                specular_rgb: [0.2, 0.2, 0.2],
                shininess: 32.0,
                cull: CullMode3d::Back,
                pbr: None,
            }],
            objects: vec![Object3d {
                id: "o".into(),
                mesh: "box".into(),
                material: "m".into(),
                transform: Transform3d {
                    translation: [0.0, 0.0, 0.0],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                animations: TransformAnimation3d {
                    translation: Vec::new(),
                    rotation: Vec::new(),
                    scale: Vec::new(),
                },
                casts_shadow: false,
                receives_shadow: false,
            }],
            lights: vec![DirectionalLight3d {
                id: "k".into(),
                linear_rgb: [1.0, 1.0, 1.0],
                intensity: 1.0,
                intensity_keys: Vec::new(),
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                rotation_keys: Vec::new(),
                shadow: Shadow3d::None {},
                emitter: None,
                position_tracks: Vec::new(),
            }],
        };
        let mut scene = rve_scene::parse_scene_bytes(
            &serde_json::to_vec(&json!({
                "schema_version": 35,
                "name": "quad3d-test",
                "width": 80,
                "height": 60,
                "fps": {"numerator": 30, "denominator": 1},
                "duration_frames": 4,
                "background": [0.05, 0.05, 0.08, 1.0],
                "fonts": [],
                "layers": []
            }))
            .unwrap(),
        )
        .unwrap();
        scene.layers.push(rve_scene::Layer::for_duration(
            "l3d".into(),
            Content::Scene3d {
                scene: Arc::new(s3d),
            },
            4,
        ));
        let grid = render_quad_3d(
            &scene,
            &rve_render::RendererInputs::default(),
            0,
            rve_render::Backend::Cpu,
        )
        .unwrap();
        assert_eq!(grid.width, 160);
        assert_eq!(grid.height, 120);
        assert_eq!(grid.rgba.len(), 160 * 120 * 4);
    }

    #[test]
    fn vertical_1080x1920_and_4k_review_grids_auto_scale_under_budget() {
        // 12 cells (3x4) on 1080x1920 used to compute 960x1707 => 78.6 MiB (> 64 MiB).
        let (bw, bh) = budgeted_cell_dimensions(1080, 1920, 960, 3, 4, MAX_SHEET_AND_FRAME_BYTES);
        assert!(bw > 600 && bh > 1000, "unexpectedly small cell: {bw}x{bh}");
        assert!(
            usize::try_from(u64::from(bw) * u64::from(bh) * 4 * 12).unwrap()
                <= MAX_SHEET_AND_FRAME_BYTES
        );
        // Horizontal 1920x1080 stays full 960x540 (24.9 MiB < 64 MiB).
        let (hw, hh) = budgeted_cell_dimensions(1920, 1080, 960, 3, 4, MAX_SHEET_AND_FRAME_BYTES);
        assert_eq!((hw, hh), (960, 540));
    }
}
