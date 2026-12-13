//! A bounded archive of ordered PNG frames with one rational source frame rate.
use rve_graphics::{PngLimits, RasterImage, rasterize_png};
use rve_render::{
    ClipFrameMemoryBudget, ClipFrameMemoryLease, ClipFrameProvider, ClipFrameSnapshot,
};
use rve_scene::FrameRate;
use std::{num::NonZeroU32, ops::Range, sync::Arc};

const MAGIC: &[u8; 8] = b"RVEPNG01";
const HEADER_BYTES: usize = 20;
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FRAMES: usize = 4096;
const MIN_DECODER_BYTES: u64 = 128 * 1024;
// Every PNG is validated once at admission, so bound total decompression work as well.
const MAX_SCAN_PIXELS: u64 = 2_147_483_648;

// Read dimensions without allocating so the aggregate budget is checked before decoding.
fn dimensions(png: &[u8]) -> Result<(u32, u32, u64), String> {
    if png.len() < 33 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[8..16] != b"\0\0\0\rIHDR" {
        return Err("PNG sequence frame needs a PNG IHDR".into());
    }
    let width = u32::from_be_bytes(png[16..20].try_into().map_err(|_| "invalid PNG width")?);
    let height = u32::from_be_bytes(png[20..24].try_into().map_err(|_| "invalid PNG height")?);
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or("PNG pixel count overflow")?;
    if width == 0 || height == 0 || pixels > PngLimits::default().max_pixels {
        return Err("PNG sequence dimensions exceed the pixel budget".into());
    }
    let bytes = pixels.checked_mul(4).ok_or("PNG RGBA size overflow")?;
    Ok((width, height, bytes))
}

fn budget_for_frame(rgba_bytes: u64, retained: u64, budget: u64) -> Result<PngLimits, String> {
    let available = budget
        .checked_sub(retained)
        .ok_or("PNG sequence memory budget exceeded")?;
    // The decoder models two RGBA planes and a separate decoder working set.
    let working = rgba_bytes
        .checked_mul(2)
        .ok_or("PNG working set overflow")?;
    let decoder = available
        .checked_sub(working)
        .ok_or("PNG sequence memory budget exceeded")?;
    if decoder < MIN_DECODER_BYTES {
        return Err("PNG sequence memory budget cannot hold decoder scratch".into());
    }
    let mut limits = PngLimits::default();
    limits.max_allocation_bytes =
        usize::try_from(available.min(limits.max_allocation_bytes as u64))
            .map_err(|_| "PNG sequence memory budget exceeds address space")?;
    limits.max_decoder_bytes = usize::try_from(decoder.min(limits.max_decoder_bytes as u64))
        .map_err(|_| "PNG decoder budget exceeds address space")?;
    Ok(limits)
}

fn read_png(
    png: &[u8],
    rgba_bytes: u64,
    retained: u64,
    budget: u64,
) -> Result<RasterImage, String> {
    let limits = budget_for_frame(rgba_bytes, retained, budget)?;
    rasterize_png(png, &limits).map_err(|error| format!("invalid PNG sequence frame: {error}"))
}

/// Pack already ordered PNG frames into a self-contained RVEPNG01 archive.
pub fn pack_png_sequence(
    fps: FrameRate,
    frames: &[&[u8]],
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    fps.validate().map_err(|error| error.to_string())?;
    if frames.is_empty() || frames.len() > MAX_FRAMES {
        return Err("PNG sequence needs 1..=4096 frames".into());
    }
    let budget = max_bytes.min(MAX_ARCHIVE_BYTES);
    let mut size = HEADER_BYTES as u64;
    let mut expected = None;
    for png in frames {
        size = size
            .checked_add(4)
            .and_then(|value| value.checked_add(png.len() as u64))
            .ok_or("PNG sequence byte count overflow")?;
        if size > budget || png.len() > u32::MAX as usize {
            return Err("PNG sequence archive exceeds its byte budget".into());
        }
        let (width, height, rgba_bytes) = dimensions(png)?;
        if let Some((previous_width, previous_height, _)) = expected {
            if (width, height) != (previous_width, previous_height) {
                return Err("PNG sequence frame dimensions differ".into());
            }
        } else {
            expected = Some((width, height, rgba_bytes));
        }
    }
    let (_, _, rgba_bytes) = expected.ok_or("PNG sequence has no frames")?;
    if (rgba_bytes / 4)
        .checked_mul(frames.len() as u64)
        .is_none_or(|pixels| pixels > MAX_SCAN_PIXELS)
    {
        return Err("PNG sequence validation exceeds pixel-work budget".into());
    }
    // Validate every source before allocating or publishing the archive.
    for png in frames {
        let _ = read_png(png, rgba_bytes, 0, budget)?;
    }
    let capacity = usize::try_from(size).map_err(|_| "PNG sequence exceeds address space")?;
    let mut out = Vec::new();
    out.try_reserve_exact(capacity)
        .map_err(|_| "PNG sequence allocation failed")?;
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&fps.numerator.to_le_bytes());
    out.extend_from_slice(&fps.denominator.to_le_bytes());
    out.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    for png in frames {
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(png);
    }
    Ok(out)
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or("PNG sequence offset overflow")?;
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..end)
            .ok_or("truncated PNG sequence header")?
            .try_into()
            .map_err(|_| "invalid PNG sequence integer")?,
    ))
}

fn next_frame<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a [u8], String> {
    let length = u32_at(bytes, *offset)? as usize;
    let start = offset
        .checked_add(4)
        .ok_or("PNG sequence offset overflow")?;
    let end = start
        .checked_add(length)
        .ok_or("PNG sequence length overflow")?;
    let frame = bytes
        .get(start..end)
        .ok_or("truncated PNG sequence frame")?;
    *offset = end;
    Ok(frame)
}

struct SequenceProvider {
    bytes: Arc<[u8]>,
    frames: Vec<Range<usize>>,
    width: u32,
    height: u32,
    fps: FrameRate,
    rgba_bytes: u64,
    identity: blake3::Hash,
    frame_pool: ClipFrameMemoryBudget,
    work_pool: ClipFrameMemoryBudget,
    index_bytes: u64,
    // The immutable offset index stays charged for the provider's entire lifetime.
    _index_lease: ClipFrameMemoryLease,
}

fn decode_reserved(
    png: &[u8],
    rgba_bytes: u64,
    frame_pool: &ClipFrameMemoryBudget,
    work_pool: &ClipFrameMemoryBudget,
) -> Result<(Vec<u8>, ClipFrameMemoryLease), String> {
    // Account for the retained pixel vector separately from temporary decode buffers.
    let frame_reservation = rgba_bytes
        .checked_add(4096)
        .ok_or("PNG frame reservation overflow")?;
    let frame_lease = frame_pool
        .try_reserve(frame_reservation)
        .map_err(str::to_owned)?;
    let mut limits = PngLimits::default();
    let decoder = rgba_bytes
        .max(png.len() as u64)
        .checked_add(1024 * 1024)
        .ok_or("PNG decoder budget overflow")?
        .min(limits.max_decoder_bytes as u64)
        .max(MIN_DECODER_BYTES);
    // One temporary RGBA plane and the bounded PNG/inflate decoder live outside the output lease.
    let scratch = rgba_bytes
        .checked_add(decoder)
        .and_then(|bytes| bytes.checked_add(MIN_DECODER_BYTES))
        .ok_or("PNG decoder scratch overflow")?;
    let _work_lease = work_pool.try_reserve(scratch).map_err(str::to_owned)?;
    limits.max_decoder_bytes =
        usize::try_from(decoder).map_err(|_| "PNG decoder budget exceeds address space")?;
    limits.max_allocation_bytes = usize::try_from(
        rgba_bytes
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(decoder))
            .ok_or("PNG decoder allocation overflow")?,
    )
    .map_err(|_| "PNG decoder allocation exceeds address space")?;
    let image = rasterize_png(png, &limits)
        .map_err(|error| format!("invalid PNG sequence frame: {error}"))?;
    if image.rgba.capacity() as u64 > frame_lease.bytes() {
        return Err("PNG frame allocation exceeds reserved capacity".into());
    }
    Ok((image.rgba, frame_lease))
}

impl ClipFrameProvider for SequenceProvider {
    fn identity(&self) -> blake3::Hash {
        self.identity
    }
    fn resident_bytes(&self) -> u64 {
        self.index_bytes
    }
    fn frame_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.frame_pool.clone())
    }
    fn decoder_reference_memory_budget(&self) -> Option<ClipFrameMemoryBudget> {
        Some(self.work_pool.clone())
    }

    fn frame_at(
        &self,
        pts: i64,
        timescale: NonZeroU32,
    ) -> Result<Option<ClipFrameSnapshot>, String> {
        let Some(index) = super::animated_clip::source_frame(pts, timescale, self.fps)? else {
            return Ok(None);
        };
        let Ok(index) = usize::try_from(index) else {
            return Ok(None);
        };
        let Some(range) = self.frames.get(index) else {
            return Ok(None);
        };
        let (rgba, lease) = decode_reserved(
            &self.bytes[range.clone()],
            self.rgba_bytes,
            &self.frame_pool,
            &self.work_pool,
        )?;
        ClipFrameSnapshot::from_reserved_rgba(
            self.width,
            self.height,
            pts,
            timescale,
            rgba,
            lease,
            self.frame_pool.limit_bytes(),
        )
        .map(Some)
        .map_err(str::to_owned)
    }
}

/// Validate every frame once, retaining only an indexed immutable compressed archive.
pub(crate) fn open_source(
    bytes: Arc<[u8]>,
    frame_pool: ClipFrameMemoryBudget,
    work_pool: ClipFrameMemoryBudget,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<super::animated_clip::AnimatedSource, String> {
    if bytes.len() < HEADER_BYTES
        || !bytes.starts_with(MAGIC)
        || bytes.len() as u64 > MAX_ARCHIVE_BYTES
    {
        return Err("PNG sequence signature, size or header is invalid".into());
    }
    let fps = FrameRate {
        numerator: u32_at(&bytes, 8)?,
        denominator: u32_at(&bytes, 12)?,
    };
    fps.validate().map_err(|error| error.to_string())?;
    let count = u32_at(&bytes, 16)? as usize;
    if count == 0 || count > MAX_FRAMES {
        return Err("PNG sequence needs 1..=4096 frames".into());
    }
    let index_bytes = (count as u64)
        .checked_mul(64)
        .and_then(|size| size.checked_add(std::mem::size_of::<SequenceProvider>() as u64))
        .ok_or("PNG sequence index overflow")?;
    let index_lease = frame_pool.try_reserve(index_bytes).map_err(str::to_owned)?;
    let mut frames = Vec::new();
    frames
        .try_reserve_exact(count)
        .map_err(|_| "PNG sequence index allocation failed")?;
    if frames
        .capacity()
        .checked_mul(std::mem::size_of::<Range<usize>>())
        .is_none_or(|size| size as u64 > index_bytes)
    {
        return Err("PNG sequence index exceeds its reservation".into());
    }
    let mut offset = HEADER_BYTES;
    let mut shape = None;
    for _ in 0..count {
        if cancelled() {
            return Err("PNG sequence validation cancelled".into());
        }
        let length_offset = offset;
        let png = next_frame(&bytes, &mut offset)?;
        let dimensions = dimensions(png)?;
        if shape.is_some_and(|previous| previous != dimensions) {
            return Err("PNG sequence frame dimensions differ".into());
        }
        shape = Some(dimensions);
        frames.push((length_offset + 4)..offset);
    }
    if offset != bytes.len() {
        return Err("PNG sequence has trailing data".into());
    }
    let (width, height, rgba_bytes) = shape.ok_or("PNG sequence has no frames")?;
    ClipFrameSnapshot::validate_storage(width, height, frame_pool.limit_bytes())
        .map_err(str::to_owned)?;
    if (rgba_bytes / 4)
        .checked_mul(count as u64)
        .is_none_or(|pixels| pixels > MAX_SCAN_PIXELS)
    {
        return Err("PNG sequence validation exceeds pixel-work budget".into());
    }
    // Do not publish a provider until every input has passed the same bounded decoder used at playback.
    for range in &frames {
        if cancelled() {
            return Err("PNG sequence validation cancelled".into());
        }
        let (rgba, frame_lease) =
            decode_reserved(&bytes[range.clone()], rgba_bytes, &frame_pool, &work_pool)?;
        drop(rgba);
        drop(frame_lease);
    }
    if cancelled() {
        return Err("PNG sequence validation cancelled".into());
    }
    let identity =
        super::animated_clip::identity(super::animated_clip::AnimatedFormat::PngSequence, &bytes);
    Ok(super::animated_clip::AnimatedSource {
        width,
        height,
        fps,
        frames: count as u64,
        provider: Arc::new(SequenceProvider {
            bytes,
            frames,
            width,
            height,
            fps,
            rgba_bytes,
            identity,
            frame_pool,
            work_pool,
            index_bytes,
            _index_lease: index_lease,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &[u8] = include_bytes!(
        "../../../examples/handoff-visual/goldens/anchor/quarter-turns/frame-000000.png"
    );
    const SECOND: &[u8] = include_bytes!(
        "../../../examples/handoff-visual/goldens/anchor/quarter-turns/frame-000015.png"
    );
    const OTHER_SIZE: &[u8] = include_bytes!(
        "../../../examples/handoff-visual/goldens/layout/measured-stack/frame-000000.png"
    );
    const BUDGET: u64 = 16 * 1024 * 1024;

    // Exercise the same indexed admission used by a real project.
    fn decode(
        bytes: &[u8],
        budget: u64,
    ) -> Result<super::super::animated_clip::AnimatedSource, String> {
        open_source(
            Arc::from(bytes),
            ClipFrameMemoryBudget::new(budget),
            ClipFrameMemoryBudget::new(budget),
            &mut || false,
        )
    }

    #[test]
    fn ordered_frames_round_trip_with_rational_clock_and_exact_pixels() {
        let fps = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        let bytes = pack_png_sequence(fps, &[SECOND, FIRST], BUDGET).unwrap();
        let result = decode(&bytes, BUDGET).unwrap();
        assert_eq!(result.fps, fps);
        assert_eq!((result.width, result.height), (272, 176));
        assert_eq!(result.frames, 2);
        let timescale = NonZeroU32::new(fps.numerator).unwrap();
        for (index, expected) in [SECOND, FIRST].into_iter().enumerate() {
            let reference = rasterize_png(expected, &PngLimits::default()).unwrap();
            let frame = result
                .provider
                .frame_at(index as i64 * i64::from(fps.denominator), timescale)
                .unwrap()
                .unwrap();
            assert_eq!(frame.rgba(), reference.rgba);
        }
    }

    #[test]
    fn rejects_bad_headers_truncation_trailing_data_and_budget_exhaustion() {
        let fps = FrameRate {
            numerator: 30,
            denominator: 1,
        };
        assert!(pack_png_sequence(fps, &[], BUDGET).is_err());
        assert!(
            pack_png_sequence(
                FrameRate {
                    numerator: 0,
                    denominator: 1
                },
                &[FIRST],
                BUDGET
            )
            .is_err()
        );
        assert!(pack_png_sequence(fps, &[FIRST, OTHER_SIZE], BUDGET).is_err());
        assert!(pack_png_sequence(fps, &[b"invalid"], BUDGET).is_err());
        let archive = pack_png_sequence(fps, &[FIRST, SECOND], BUDGET).unwrap();
        assert!(decode(&archive[..archive.len() - 1], BUDGET).is_err());
        let mut invalid = archive.clone();
        invalid.extend_from_slice(&[0]);
        assert!(decode(&invalid, BUDGET).is_err());
        invalid = archive.clone();
        invalid[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&invalid, BUDGET).is_err());
        invalid = archive.clone();
        invalid[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&invalid, BUDGET).is_err());
        assert!(decode(&archive, archive.len() as u64).is_err());
        assert!(pack_png_sequence(fps, &[FIRST], FIRST.len() as u64).is_err());
    }

    #[test]
    fn streaming_sequence_exceeds_frame_pool_and_releases_frame_leases() {
        let fps = FrameRate {
            numerator: 30_000,
            denominator: 1001,
        };
        let inputs: Vec<&[u8]> = (0..24)
            .map(|index| if index % 2 == 0 { FIRST } else { SECOND })
            .collect();
        let archive = pack_png_sequence(fps, &inputs, 2 * 1024 * 1024).unwrap();
        let frame_pool = ClipFrameMemoryBudget::new(2 * 1024 * 1024);
        let work_pool = ClipFrameMemoryBudget::new(4 * 1024 * 1024);
        assert!(272 * 176 * 4 * inputs.len() as u64 > frame_pool.limit_bytes());
        let source = open_source(
            Arc::from(archive),
            frame_pool.clone(),
            work_pool.clone(),
            &mut || false,
        )
        .unwrap();
        assert_eq!(source.frames, 24);
        let base = frame_pool.used_bytes();
        assert!(base > 0);
        assert_eq!(work_pool.used_bytes(), 0);
        let scale = NonZeroU32::new(30_000).unwrap();
        for index in [0, 11, 23] {
            let frame = source
                .provider
                .frame_at(index * 1001, scale)
                .unwrap()
                .unwrap();
            let expected = rasterize_png(inputs[index as usize], &PngLimits::default()).unwrap();
            assert_eq!(frame.rgba(), expected.rgba);
            assert_eq!(frame.pts(), index * 1001);
            assert!(frame_pool.used_bytes() > base);
            assert_eq!(work_pool.used_bytes(), 0);
            drop(frame);
            assert_eq!(frame_pool.used_bytes(), base);
        }
        assert!(
            source
                .provider
                .frame_at(24 * 1001, scale)
                .unwrap()
                .is_none()
        );
        drop(source);
        assert_eq!(frame_pool.used_bytes(), 0);
    }

    #[test]
    fn pinned_frames_keep_their_reservations_until_last_drop() {
        let fps = FrameRate {
            numerator: 30,
            denominator: 1,
        };
        let archive = pack_png_sequence(fps, &[FIRST, SECOND, FIRST], BUDGET).unwrap();
        let frame_pool = ClipFrameMemoryBudget::new(450_000);
        let work_pool = ClipFrameMemoryBudget::new(4 * 1024 * 1024);
        let source = open_source(
            Arc::from(archive),
            frame_pool.clone(),
            work_pool.clone(),
            &mut || false,
        )
        .unwrap();
        let base = frame_pool.used_bytes();
        let scale = NonZeroU32::new(30).unwrap();
        let first = source.provider.frame_at(0, scale).unwrap().unwrap();
        let retained = first.clone();
        let second = source.provider.frame_at(1, scale).unwrap().unwrap();
        assert!(source.provider.frame_at(2, scale).is_err());
        drop(first);
        assert!(source.provider.frame_at(2, scale).is_err());
        drop(retained);
        let third = source.provider.frame_at(2, scale).unwrap().unwrap();
        drop(third);
        drop(second);
        assert_eq!(frame_pool.used_bytes(), base);
        drop(source);
        assert_eq!(frame_pool.used_bytes(), 0);
        assert_eq!(work_pool.used_bytes(), 0);
    }

    #[test]
    fn streaming_admission_releases_leases_when_cancelled_or_truncated() {
        let fps = FrameRate {
            numerator: 30,
            denominator: 1,
        };
        let mut archive = pack_png_sequence(fps, &[FIRST, SECOND], BUDGET).unwrap();
        let frame_pool = ClipFrameMemoryBudget::new(BUDGET);
        let work_pool = ClipFrameMemoryBudget::new(BUDGET);
        let mut checks = 0;
        let cancelled = open_source(
            Arc::from(archive.as_slice()),
            frame_pool.clone(),
            work_pool.clone(),
            &mut || {
                checks += 1;
                checks == 4
            },
        );
        assert!(cancelled.is_err());
        assert_eq!(frame_pool.used_bytes(), 0);
        assert_eq!(work_pool.used_bytes(), 0);
        archive.pop();
        assert!(
            open_source(
                Arc::from(archive),
                frame_pool.clone(),
                work_pool.clone(),
                &mut || false
            )
            .is_err()
        );
        assert_eq!(frame_pool.used_bytes(), 0);
        assert_eq!(work_pool.used_bytes(), 0);
    }
}
