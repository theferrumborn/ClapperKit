//! Straight-alpha sRGB to limited-range BT.709 YUV420 color conversion.

use super::{Frame, MediaError, check_cancel};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

#[cfg(test)]
pub(super) struct Yuv420 {
    pub(super) y: Vec<u8>,
    pub(super) u: Vec<u8>,
    pub(super) v: Vec<u8>,
}

/// Convert straight-alpha sRGB renderer pixels to tightly packed BT.709 limited YUV420.
/// Alpha is composited over black in linear light, matching the AV1 export path.
pub fn rgba_frame_to_bt709_yuv420(
    frame: &Frame,
    planes: [&mut [u8]; 3],
    cancel: &AtomicBool,
) -> Result<(), MediaError> {
    // Reuse the export converter so another encoder receives the same color math.
    let width = usize::try_from(frame.width).map_err(|_| MediaError::Overflow)?;
    ColorConverter::new().convert_into(frame, planes, [width, width / 2, width / 2], cancel)
}

pub(super) struct ColorConverter {
    // Every converter borrows the same immutable table, including parallel exports.
    pub(super) rec709: &'static [f32; 65536],
}

// Flattened, evenly spaced probes alias to the right edge at 1080p and UHD.
// Sample the centers of sixteen strata on both axes before pixel rounding.
// Arguments are dimensions in chroma cells, already checked against the frame.
fn probe_cell(width: usize, height: usize, probe: usize) -> usize {
    if width * height <= 16 {
        return probe;
    }
    // Round to nearest, ties down. Truncation can move a point across a
    // quarter boundary at odd sizes (for example slot 4 on a 17-cell row).
    let center =
        |n: usize, i: usize| (((n as u64 * (2 * i + 1) as u64 + 15) / 32) as usize).min(n - 1);
    center(height, probe) * width + center(width, (probe * 5) % 16)
}

#[test]
fn probe_cells_cover_the_image_without_edge_aliasing() {
    // Thin and tiny planes must stay in bounds too.
    for width in 1..=67 {
        for height in 1..=67 {
            let cells = width * height;
            let mut bins = [0; 16];
            for i in 0..cells.min(16) {
                let cell = probe_cell(width, height, i);
                assert!(cell < cells);
                bins[4 * (4 * (cell / width) / height) + 4 * (cell % width) / width] += 1;
                if cells <= 16 {
                    assert_eq!(cell, i);
                }
            }
            if width >= 16 && height >= 16 {
                assert_eq!(bins, [1; 16], "{width}x{height}");
            }
        }
    }
    // Regression: the old formula put 15 probes at the last column at 1080p.
    for (w, h) in [
        (960, 540),
        (540, 960),
        (1920, 1080),
        (640, 360),
        (3840, 2160),
    ] {
        let mut bins = [0; 16];
        for i in 0..16 {
            let cell = probe_cell(w, h, i);
            let (x, y) = (cell % w, cell / w);
            bins[4 * (4 * y / h) + 4 * x / w] += 1;
        }
        assert_eq!(bins, [1; 16]);
    }
}

impl ColorConverter {
    pub(super) fn new() -> Self {
        // Retain exactly one 256 KiB payload for the process lifetime. Cold setup
        // keeps the original arithmetic; warm exports avoid rebuilding the table.
        static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
        Self {
            rec709: TABLE
                .get_or_init(Self::build_transfer_table)
                .as_slice()
                .try_into()
                .expect("one entry per alpha and color byte"),
        }
    }

    pub(super) fn build_transfer_table() -> Vec<f32> {
        rve_render::bt709_transfer_table()
    }

    pub(super) fn convert_encoder(
        &self,
        frame: &Frame,
        output: &mut rav1e::Frame<u8>,
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        let [y, u, v] = &mut output.planes;
        let width = frame.width as usize;
        let height = frame.height as usize;
        // A padded allocation is not permission to write past a plane's visible extent.
        if y.cfg.width < width
            || y.cfg.height < height
            || u.cfg.width < width / 2
            || u.cfg.height < height / 2
            || v.cfg.width < width / 2
            || v.cfg.height < height / 2
        {
            return Err(MediaError::Encoder(
                "encoder plane dimensions mismatch".into(),
            ));
        }
        let strides = [y.cfg.stride, u.cfg.stride, v.cfg.stride];
        self.convert_into(
            frame,
            [
                y.data_origin_mut(),
                u.data_origin_mut(),
                v.data_origin_mut(),
            ],
            strides,
            cancel,
        )
    }

    // All planes may have padding; write only their visible portions with the original arithmetic.
    pub(super) fn convert_into(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        self.convert_into_selected::<true>(frame, planes, strides, cancel)
    }

    pub(super) fn convert_into_selected<const TRANSPARENT: bool>(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        self.convert_into_paths::<TRANSPARENT, true>(frame, planes, strides, cancel)
    }

    pub(super) fn convert_into_paths<const TRANSPARENT: bool, const SOLID: bool>(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        let width = frame.width as usize;
        let height = frame.height as usize;
        let pixels = width.checked_mul(height).ok_or(MediaError::Overflow)?;
        if width == 0
            || height == 0
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
            || frame.rgba.len() != pixels.checked_mul(4).ok_or(MediaError::Overflow)?
        {
            return Err(MediaError::Render(
                "invalid straight RGBA frame dimensions or buffer length".into(),
            ));
        }
        let [y_plane, u_plane, v_plane] = planes;
        let [y_stride, u_stride, v_stride] = strides;
        for (plane, stride, w, h) in [
            (&*y_plane, y_stride, width, height),
            (&*u_plane, u_stride, width / 2, height / 2),
            (&*v_plane, v_stride, width / 2, height / 2),
        ] {
            let needed = (h - 1)
                .checked_mul(stride)
                .and_then(|n| n.checked_add(w))
                .ok_or(MediaError::Overflow)?;
            if stride < w || plane.len() < needed {
                return Err(MediaError::Encoder("encoder plane is too small".into()));
            }
        }
        // Sample at most sixteen distributed cells. Noisy frames retain the
        // original branch-free loop; uniform graphics use the repeated-color path.
        let cells = pixels / 4;
        let probes = cells.min(16);
        let mut uniform = 0;
        let mut transparent = 0;
        let mut solid = SOLID;
        for probe in 0..probes {
            let cell = probe_cell(width / 2, height / 2, probe);
            let row = (cell / (width / 2)) * 2;
            let column = (cell % (width / 2)) * 2;
            let first = (row * width + column) * 4;
            let lower = first + width * 4;
            let pixel = &frame.rgba[first..first + 4];
            transparent += usize::from(
                TRANSPARENT
                    && pixel[3] == 0
                    && frame.rgba[first + 7] == 0
                    && frame.rgba[lower + 3] == 0
                    && frame.rgba[lower + 7] == 0,
            );
            let repeated = pixel == &frame.rgba[first + 4..first + 8]
                && frame.rgba[first..first + 8] == frame.rgba[lower..lower + 8];
            uniform += usize::from(repeated);
            solid &= repeated && pixel == &frame.rgba[..4];
        }
        if SOLID && solid && Self::is_solid(frame, cancel)? {
            return self.convert_solid(frame, [y_plane, u_plane, v_plane], strides, cancel);
        }
        if TRANSPARENT && transparent * 2 >= probes {
            // Reserve alpha checks in the cell loop for transparency-heavy frames.
            self.convert_cells::<true, TRANSPARENT>(
                frame,
                [y_plane, u_plane, v_plane],
                strides,
                cancel,
            )
        } else if uniform * 4 >= probes * 3 {
            self.convert_cells::<true, false>(frame, [y_plane, u_plane, v_plane], strides, cancel)
        } else {
            self.convert_cells::<false, false>(frame, [y_plane, u_plane, v_plane], strides, cancel)
        }
    }

    pub(super) fn is_solid(frame: &Frame, cancel: &AtomicBool) -> Result<bool, MediaError> {
        // The selector only suggests a fast path. Verify every byte before filling
        // planes; tile comparisons let the standard library compare contiguous data.
        let tile: [u8; 4096] = std::array::from_fn(|index| frame.rgba[index % 4]);
        // Check the final aligned region first, then scan the rest sequentially.
        let tail = frame.rgba.len().saturating_sub(64 * 1024) / tile.len() * tile.len();
        let chunks = frame.rgba[tail..]
            .chunks(tile.len())
            .chain(frame.rgba[..tail].chunks(tile.len()));
        for chunk in chunks {
            check_cancel(cancel)?;
            if chunk != &tile[..chunk.len()] {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Share the exact four-term reduction between solid frames and uniform tiles.
    #[inline]
    fn solid_codes(&self, pixel: &[u8]) -> [u8; 3] {
        let offset = usize::from(pixel[3]) * 256;
        let red = self.rec709[offset + usize::from(pixel[0])];
        let green = self.rec709[offset + usize::from(pixel[1])];
        let blue = self.rec709[offset + usize::from(pixel[2])];
        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        let mut cb = 0.0_f32;
        let mut cr = 0.0_f32;
        // Retain the original four-term arithmetic even for identical pixels.
        for _ in 0..4 {
            cb += (blue - luma) / 1.8556;
            cr += (red - luma) / 1.5748;
        }
        [
            quantize(16.0 + 219.0 * luma, 16.0, 235.0),
            quantize(128.0 + 224.0 * cb / 4.0, 16.0, 240.0),
            quantize(128.0 + 224.0 * cr / 4.0, 16.0, 240.0),
        ]
    }
    pub(super) fn convert_solid(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        let values = self.solid_codes(&frame.rgba[..4]);
        for (index, plane) in planes.into_iter().enumerate() {
            let divisor = if index == 0 { 1 } else { 2 };
            let width = frame.width as usize / divisor;
            let height = frame.height as usize / divisor;
            for row in 0..height {
                if row % 32 == 0 {
                    check_cancel(cancel)?;
                }
                plane[row * strides[index]..row * strides[index] + width].fill(values[index]);
            }
        }
        Ok(())
    }

    pub(super) fn convert_cells<const UNIFORM: bool, const TRANSPARENT: bool>(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        // A small selector avoids adding a cache check to changing-color cell images.
        // It selects a loop only; the reuse loop still verifies all four pixels.
        if UNIFORM {
            let cells = frame.width as usize * frame.height as usize / 4;
            let probes = cells.saturating_sub(1).min(16);
            let cell_width = frame.width as usize / 2;
            let offset = |cell: usize| {
                ((cell / cell_width) * 2 * frame.width as usize + (cell % cell_width) * 2) * 4
            };
            let repeated = (0..probes)
                .filter(|&probe| {
                    let mut cell = probe_cell(cell_width, frame.height as usize / 2, probe);
                    // Compare neighbors in the same row when possible: row-wrap
                    // boundaries are not representative of horizontal graphic runs.
                    if cell + 1 == cells || (cell_width > 1 && cell % cell_width == cell_width - 1)
                    {
                        cell -= 1;
                    }
                    let first = offset(cell);
                    let next = offset(cell + 1);
                    frame.rgba[first..first + 4] == frame.rgba[next..next + 4]
                })
                .count();
            if probes != 0 && repeated * 4 >= probes * 3 {
                return self.convert_cells_with_reuse::<UNIFORM, TRANSPARENT, true>(
                    frame, planes, strides, cancel,
                );
            }
        }
        self.convert_cells_with_reuse::<UNIFORM, TRANSPARENT, false>(frame, planes, strides, cancel)
    }

    pub(super) fn convert_cells_with_reuse<
        const UNIFORM: bool,
        const TRANSPARENT: bool,
        const REUSE: bool,
    >(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        let width = frame.width as usize;
        let height = frame.height as usize;
        let [y_plane, u_plane, v_plane] = planes;
        let [y_stride, u_stride, v_stride] = strides;
        // A single verified uniform-cell color can be reused across graphic runs.
        // Noisy cells keep the original loop, and every cell is still checked.
        let mut previous = None;
        let mut codes = [0u8; 3];
        for row in (0..height).step_by(2) {
            // Poll at bounded row intervals so high-resolution conversion can stop promptly.
            if row % 32 == 0 {
                check_cancel(cancel)?;
            }
            for column in (0..width).step_by(2) {
                let first = (row * width + column) * 4;
                let lower = first + width * 4;
                let pixel = &frame.rgba[first..first + 4];
                if UNIFORM
                    && TRANSPARENT
                    && pixel[3] == 0
                    && frame.rgba[first + 7] == 0
                    && frame.rgba[lower + 3] == 0
                    && frame.rgba[lower + 7] == 0
                {
                    // Fully transparent RGBA always flattens to the black matte,
                    // even when hidden RGB values differ between the four pixels.
                    for dy in 0..2 {
                        y_plane[(row + dy) * y_stride + column] = 16;
                        y_plane[(row + dy) * y_stride + column + 1] = 16;
                    }
                    u_plane[(row / 2) * u_stride + column / 2] = 128;
                    v_plane[(row / 2) * v_stride + column / 2] = 128;
                    continue;
                }
                if UNIFORM
                    && pixel == &frame.rgba[first + 4..first + 8]
                    && frame.rgba[first..first + 8] == frame.rgba[lower..lower + 8]
                {
                    let color = [pixel[0], pixel[1], pixel[2], pixel[3]];
                    if !REUSE || previous != Some(color) {
                        codes = self.solid_codes(pixel);
                        previous = Some(color);
                    }
                    for dy in 0..2 {
                        y_plane[(row + dy) * y_stride + column] = codes[0];
                        y_plane[(row + dy) * y_stride + column + 1] = codes[0];
                    }
                    u_plane[(row / 2) * u_stride + column / 2] = codes[1];
                    v_plane[(row / 2) * v_stride + column / 2] = codes[2];
                    continue;
                }
                let mut cb = 0.0_f32;
                let mut cr = 0.0_f32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let index = (row + dy) * width + column + dx;
                        let rgba = &frame.rgba[index * 4..index * 4 + 4];
                        let alpha_offset = usize::from(rgba[3]) * 256;
                        let red = self.rec709[alpha_offset + usize::from(rgba[0])];
                        let green = self.rec709[alpha_offset + usize::from(rgba[1])];
                        let blue = self.rec709[alpha_offset + usize::from(rgba[2])];
                        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
                        y_plane[(row + dy) * y_stride + column + dx] =
                            quantize(16.0 + 219.0 * luma, 16.0, 235.0);
                        cb += (blue - luma) / 1.8556;
                        cr += (red - luma) / 1.5748;
                    }
                }

                u_plane[(row / 2) * u_stride + column / 2] =
                    quantize(128.0 + 224.0 * cb / 4.0, 16.0, 240.0);
                v_plane[(row / 2) * v_stride + column / 2] =
                    quantize(128.0 + 224.0 * cr / 4.0, 16.0, 240.0);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn convert_into_baseline(
        &self,
        frame: &Frame,
        planes: [&mut [u8]; 3],
        strides: [usize; 3],
        cancel: &AtomicBool,
    ) -> Result<(), MediaError> {
        let width = frame.width as usize;
        let height = frame.height as usize;
        let pixels = width.checked_mul(height).ok_or(MediaError::Overflow)?;
        if width == 0
            || height == 0
            || !width.is_multiple_of(2)
            || !height.is_multiple_of(2)
            || frame.rgba.len() != pixels.checked_mul(4).ok_or(MediaError::Overflow)?
        {
            return Err(MediaError::Render(
                "invalid straight RGBA frame dimensions or buffer length".into(),
            ));
        }
        let [y_plane, u_plane, v_plane] = planes;
        let [y_stride, u_stride, v_stride] = strides;
        for (plane, stride, w, h) in [
            (&*y_plane, y_stride, width, height),
            (&*u_plane, u_stride, width / 2, height / 2),
            (&*v_plane, v_stride, width / 2, height / 2),
        ] {
            let needed = (h - 1)
                .checked_mul(stride)
                .and_then(|n| n.checked_add(w))
                .ok_or(MediaError::Overflow)?;
            if stride < w || plane.len() < needed {
                return Err(MediaError::Encoder("encoder plane is too small".into()));
            }
        }
        for row in (0..height).step_by(2) {
            // Poll at bounded row intervals so high-resolution conversion can stop promptly.
            if row % 32 == 0 {
                check_cancel(cancel)?;
            }
            for column in (0..width).step_by(2) {
                let mut cb = 0.0_f32;
                let mut cr = 0.0_f32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let index = (row + dy) * width + column + dx;
                        let rgba = &frame.rgba[index * 4..index * 4 + 4];
                        let alpha_offset = usize::from(rgba[3]) * 256;
                        let red = self.rec709[alpha_offset + usize::from(rgba[0])];
                        let green = self.rec709[alpha_offset + usize::from(rgba[1])];
                        let blue = self.rec709[alpha_offset + usize::from(rgba[2])];
                        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
                        y_plane[(row + dy) * y_stride + column + dx] =
                            quantize(16.0 + 219.0 * luma, 16.0, 235.0);
                        cb += (blue - luma) / 1.8556;
                        cr += (red - luma) / 1.5748;
                    }
                }
                u_plane[(row / 2) * u_stride + column / 2] =
                    quantize(128.0 + 224.0 * cb / 4.0, 16.0, 240.0);
                v_plane[(row / 2) * v_stride + column / 2] =
                    quantize(128.0 + 224.0 * cr / 4.0, 16.0, 240.0);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn convert(&self, frame: &Frame) -> Result<Yuv420, MediaError> {
        let pixels = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .ok_or(MediaError::Overflow)?;
        let mut result = Yuv420 {
            y: vec![0; pixels],
            u: vec![0; pixels / 4],
            v: vec![0; pixels / 4],
        };
        self.convert_into(
            frame,
            [&mut result.y, &mut result.u, &mut result.v],
            [
                frame.width as usize,
                frame.width as usize / 2,
                frame.width as usize / 2,
            ],
            &AtomicBool::new(false),
        )?;
        Ok(result)
    }
}

pub(super) fn quantize(value: f32, minimum: f32, maximum: f32) -> u8 {
    // SDR export currently rounds to nearest; temporal dithering remains deferred.
    value.round().clamp(minimum, maximum) as u8
}
