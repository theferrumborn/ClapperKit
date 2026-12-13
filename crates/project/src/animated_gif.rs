//! Bounded GIF89a decoding into immutable composited RGBA frames.
//!
//! Time is measured in centiseconds. A zero delay occupies one centisecond,
//! while every positive GIF delay is retained exactly. One traversal of the
//! image is captured; repetition is an explicit playback decision by callers.

use std::{num::NonZeroU64, sync::Arc};

use super::animated_clip::RasterTimeline;

const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAMES: usize = 10_000;
const MAX_PIXELS: u64 = 33_554_432;
// Decoder dictionaries, palettes and stream buffers are separate from the raster planes.
const DECODER_OVERHEAD: u64 = 128 * 1024;

fn reserve_bytes(length: usize) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(length)
        .map_err(|_| "GIF raster allocation failed")?;
    result.resize(length, 0);
    Ok(result)
}

fn check_budget(
    max_bytes: u64,
    canvas_bytes: usize,
    frame_bytes: usize,
    frame_capacity: usize,
    retained_count: usize,
    encoded_bytes: usize,
) -> Result<(), String> {
    // Reserve a previous canvas and account for the next Arc payload before allocating it.
    let canvas = u64::try_from(canvas_bytes).map_err(|_| "GIF canvas size overflow")?;
    let frame = u64::try_from(frame_bytes).map_err(|_| "GIF frame size overflow")?;
    let retained = u64::try_from(retained_count).map_err(|_| "GIF frame count overflow")?;
    let metadata = u64::try_from(frame_capacity)
        .ok()
        .and_then(|count| count.checked_mul(std::mem::size_of::<(u64, Arc<[u8]>)>() as u64))
        .ok_or("GIF frame metadata overflow")?;
    let arc_overhead = u64::try_from(std::mem::size_of::<usize>() * 2)
        .map_err(|_| "GIF frame metadata overflow")?;
    let retained_bytes = canvas
        .checked_add(arc_overhead)
        .and_then(|bytes| bytes.checked_mul(retained.checked_add(1)?))
        .ok_or("GIF frame storage overflow")?;
    let needed = canvas
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(retained_bytes))
        .and_then(|bytes| bytes.checked_add(frame))
        .and_then(|bytes| bytes.checked_add(metadata))
        .and_then(|bytes| bytes.checked_add(DECODER_OVERHEAD))
        // ICC and XMP extension data can be retained by the decoder.
        .and_then(|bytes| bytes.checked_add(encoded_bytes as u64))
        .ok_or("GIF memory accounting overflow")?;
    if needed > max_bytes {
        return Err("GIF decoded frame budget exceeded".into());
    }
    Ok(())
}

fn fill_rect(canvas: &mut [u8], screen_width: usize, rect: [usize; 4], color: [u8; 4]) {
    let [left, top, width, height] = rect;
    for y in top..top + height {
        let start = (y * screen_width + left) * 4;
        for pixel in canvas[start..start + width * 4].chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
    }
}

/// Decode one traversal with exact centisecond boundaries and checked resource limits.
pub(crate) fn decode(bytes: &[u8], max_bytes: u64) -> Result<RasterTimeline, String> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err("GIF encoded input exceeds 64 MiB".into());
    }
    check_budget(max_bytes, 0, 0, 0, 0, bytes.len())?;
    let decoder_budget =
        NonZeroU64::new(max_bytes).ok_or("GIF decoded frame budget must be positive")?;
    let mut options = gif::DecodeOptions::new();
    // Indexed decoding lets us reject invalid palette references rather than hide them as transparent.
    options.set_color_output(gif::ColorOutput::Indexed);
    options.set_memory_limit(gif::MemoryLimit::Bytes(decoder_budget));
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let mut decoder = options
        .read_info(std::io::Cursor::new(bytes))
        .map_err(|error| format!("invalid GIF: {error}"))?;
    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_PIXELS {
        return Err("GIF dimensions exceed the admitted canvas".into());
    }
    let screen_width = usize::try_from(width).map_err(|_| "GIF canvas size overflow")?;
    let canvas_bytes = usize::try_from(pixels.checked_mul(4).ok_or("GIF canvas size overflow")?)
        .map_err(|_| "GIF canvas size overflow")?;
    check_budget(max_bytes, canvas_bytes, 0, 0, 0, bytes.len())?;
    let mut canvas = reserve_bytes(canvas_bytes)?;
    let mut previous = reserve_bytes(canvas_bytes)?;
    let background_index = decoder.bg_color();
    let background = match (background_index, decoder.global_palette()) {
        (Some(index), Some(palette)) => {
            let offset = index.checked_mul(3).ok_or("GIF palette offset overflow")?;
            let rgb = palette
                .get(offset..offset + 3)
                .ok_or("GIF background index is outside the global palette")?;
            [rgb[0], rgb[1], rgb[2], 255]
        }
        _ => [0, 0, 0, 0],
    };
    let mut frames: Vec<(u64, Arc<[u8]>)> = Vec::new();
    let mut ticks = 0_u64;
    let mut last_disposal = gif::DisposalMethod::Keep;
    let mut last_rect = [0; 4];
    let mut last_background = background;
    let mut initialized = false;
    while let Some(frame) = decoder
        .next_frame_info()
        .map_err(|error| format!("invalid GIF frame: {error}"))?
    {
        if frames.len() >= MAX_FRAMES {
            return Err("GIF frame count exceeds 10000".into());
        }
        if frame.needs_user_input {
            return Err("interactive GIF frame timing is unsupported".into());
        }
        let (left, top, frame_width, frame_height) = (
            usize::from(frame.left),
            usize::from(frame.top),
            usize::from(frame.width),
            usize::from(frame.height),
        );
        if frame_width == 0
            || frame_height == 0
            || left
                .checked_add(frame_width)
                .is_none_or(|right| right > screen_width)
            || top
                .checked_add(frame_height)
                .is_none_or(|bottom| bottom > height as usize)
        {
            return Err("GIF frame rectangle is empty or outside the logical screen".into());
        }
        let rect = [left, top, frame_width, frame_height];
        let transparency = frame.transparent;
        let disposal = frame.dispose;
        let delay = u64::from(frame.delay).max(1);
        let local_palette = frame.palette.clone();
        let frame_bytes = frame_width
            .checked_mul(frame_height)
            .ok_or("GIF frame size overflow")?;
        let next_capacity = frames
            .len()
            .checked_add(1)
            .ok_or("GIF frame count overflow")?;
        check_budget(
            max_bytes,
            canvas_bytes,
            frame_bytes,
            next_capacity,
            frames.len(),
            bytes.len(),
        )?;

        let palette = local_palette
            .as_deref()
            .or_else(|| decoder.global_palette())
            .ok_or("GIF frame has no color palette")?
            .to_vec();
        if transparency.is_some_and(|index| usize::from(index) >= palette.len() / 3) {
            return Err("GIF transparent index is outside the frame palette".into());
        }
        let transparent_background = background_index
            .zip(transparency.map(usize::from))
            .is_some_and(|(background, transparent)| background == transparent);
        let clear = if transparent_background {
            [0, 0, 0, 0]
        } else {
            background
        };
        if !initialized {
            fill_rect(
                &mut canvas,
                screen_width,
                [0, 0, screen_width, height as usize],
                clear,
            );
            initialized = true;
        } else {
            match last_disposal {
                gif::DisposalMethod::Background => {
                    fill_rect(&mut canvas, screen_width, last_rect, last_background);
                }
                gif::DisposalMethod::Previous => canvas.copy_from_slice(&previous),
                gif::DisposalMethod::Any | gif::DisposalMethod::Keep => {}
            }
        }
        if disposal == gif::DisposalMethod::Previous {
            previous.copy_from_slice(&canvas);
        }
        let mut indices = reserve_bytes(frame_bytes)?;
        decoder
            .read_into_buffer(&mut indices)
            .map_err(|error| format!("invalid GIF frame data: {error}"))?;
        for y in 0..frame_height {
            for x in 0..frame_width {
                let index = indices[y * frame_width + x];
                if transparency == Some(index) {
                    continue;
                }
                let palette_offset = usize::from(index) * 3;
                let rgb = palette
                    .get(palette_offset..palette_offset + 3)
                    .ok_or("GIF pixel index is outside the frame palette")?;
                let destination = ((top + y) * screen_width + left + x) * 4;
                canvas[destination..destination + 3].copy_from_slice(rgb);
                canvas[destination + 3] = 255;
            }
        }
        ticks = ticks.checked_add(delay).ok_or("GIF duration overflow")?;
        // Reserving the table first makes allocation failures ordinary errors.
        frames
            .try_reserve_exact(1)
            .map_err(|_| "GIF frame table allocation failed")?;
        check_budget(
            max_bytes,
            canvas_bytes,
            frame_bytes,
            frames.capacity(),
            frames.len(),
            bytes.len(),
        )?;
        frames.push((ticks, Arc::from(canvas.as_slice())));
        last_disposal = disposal;
        last_rect = rect;
        last_background = clear;
    }
    if frames.is_empty() {
        return Err("GIF contains no image frames".into());
    }
    Ok(RasterTimeline {
        width,
        height,
        fps: rve_scene::FrameRate {
            numerator: 100,
            denominator: 1,
        },
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    fn make(frames: Vec<gif::Frame<'static>>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            // Each fixture uses explicit palette indices, so no quantizer is involved.
            let mut encoder = gif::Encoder::new(
                &mut bytes,
                2,
                2,
                &[255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0],
            )
            .unwrap();
            for frame in frames {
                encoder.write_frame(&frame).unwrap();
            }
        }
        bytes
    }

    fn frame(left: u16, top: u16, width: u16, height: u16, data: Vec<u8>) -> gif::Frame<'static> {
        gif::Frame {
            left,
            top,
            width,
            height,
            buffer: Cow::Owned(data),
            ..gif::Frame::default()
        }
    }

    fn pixel(frame: &Arc<[u8]>, index: usize) -> [u8; 4] {
        frame[index * 4..index * 4 + 4].try_into().unwrap()
    }

    #[test]
    fn compositing_respects_offsets_transparency_and_previous_disposal() {
        let mut first = frame(0, 0, 2, 2, vec![0, 0, 0, 0]);
        first.delay = 2;
        let mut overlay = frame(0, 0, 2, 1, vec![1, 2]);
        overlay.delay = 3;
        overlay.transparent = Some(2);
        overlay.dispose = gif::DisposalMethod::Previous;
        let mut next = frame(1, 1, 1, 1, vec![3]);
        next.delay = 0;
        let data = make(vec![first, overlay, next]);
        let decoded = decode(&data, 1_000_000).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!((decoded.fps.numerator, decoded.fps.denominator), (100, 1));
        assert_eq!(
            decoded.frames.iter().map(|item| item.0).collect::<Vec<_>>(),
            [2, 5, 6]
        );
        assert_eq!(pixel(&decoded.frames[1].1, 0), [0, 0, 255, 255]);
        assert_eq!(pixel(&decoded.frames[1].1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&decoded.frames[2].1, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&decoded.frames[2].1, 3), [0, 255, 0, 255]);
    }

    #[test]
    fn background_disposal_restores_global_color_or_transparent_background() {
        let mut first = frame(0, 0, 2, 2, vec![1, 1, 1, 1]);
        first.transparent = Some(0);
        first.dispose = gif::DisposalMethod::Background;
        let second = frame(1, 1, 1, 1, vec![3]);
        let decoded = decode(&make(vec![first, second]), 1_000_000).unwrap();
        assert_eq!(pixel(&decoded.frames[1].1, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&decoded.frames[1].1, 3), [0, 255, 0, 255]);

        let mut opaque = frame(0, 0, 2, 2, vec![1, 1, 1, 1]);
        opaque.dispose = gif::DisposalMethod::Background;
        let decoded = decode(&make(vec![opaque, frame(1, 1, 1, 1, vec![3])]), 1_000_000).unwrap();
        assert_eq!(pixel(&decoded.frames[1].1, 0), [255, 0, 0, 255]);
    }

    #[test]
    fn truncated_stream_and_budget_are_rejected() {
        let bytes = make(vec![frame(0, 0, 2, 2, vec![0, 1, 2, 3])]);
        assert!(decode(&bytes[..bytes.len() - 1], 1_000_000).is_err());
        assert!(decode(&bytes, 128 * 1024).is_err());
        assert!(decode(&[], 1_000_000).is_err());
    }

    #[test]
    fn local_palette_and_interlacing_preserve_rgba() {
        let mut image = frame(0, 0, 2, 2, vec![0, 1, 1, 0]);
        image.palette = Some(vec![10, 20, 30, 100, 120, 140]);
        image.interlaced = true;
        image.delay = 47;
        let decoded = decode(&make(vec![image]), 1_000_000).unwrap();
        assert_eq!(decoded.frames[0].0, 47);
        assert_eq!(pixel(&decoded.frames[0].1, 0), [10, 20, 30, 255]);
        assert_eq!(pixel(&decoded.frames[0].1, 1), [100, 120, 140, 255]);
        assert_eq!(pixel(&decoded.frames[0].1, 2), [100, 120, 140, 255]);
        assert_eq!(pixel(&decoded.frames[0].1, 3), [10, 20, 30, 255]);
    }
}
