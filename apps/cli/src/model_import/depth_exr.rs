//! Deterministic lossless OpenEXR output for the native layer-local depth AOV.
//! File layout follows https://openexr.com/en/latest/OpenEXRFileLayout.html.
use rve_render::scene3d::cpu::CpuDepth3d;
use std::io::{self, Write};

#[path = "depth_exr_rle.rs"]
mod rle;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn distance(ndc: f32, near: f64, far: f64, perspective: bool) -> io::Result<f32> {
    let depth = f64::from(ndc);
    let result = if perspective {
        if depth == 1.0 {
            far
        } else {
            // This form avoids overflowing near*far and retains the far-plane endpoint.
            near / ((1.0 - depth) + depth * (near / far))
        }
    } else {
        near * (1.0 - depth) + far * depth
    };
    let output = result as f32;
    if !result.is_finite() || !output.is_finite() || output <= 0.0 {
        return Err(invalid(
            "covered depth does not fit positive FLOAT distance",
        ));
    }
    Ok(output)
}

fn attribute(header: &mut Vec<u8>, name: &str, kind: &str, value: &[u8]) {
    // All names and attribute payloads are fixed-size constants constructed below.
    header.extend_from_slice(name.as_bytes());
    header.push(0);
    header.extend_from_slice(kind.as_bytes());
    header.push(0);
    header.extend_from_slice(&(value.len() as u32).to_le_bytes());
    header.extend_from_slice(value);
}

/// Select EXR planes by name so callers cannot swap independent channel flags.
#[derive(Clone, Copy, Default)]
pub(super) struct ChannelSelection {
    pub normals: bool,
    pub object_ids: bool,
    pub emission: bool,
    pub shadow_catcher: bool,
    pub motion: bool,
    pub beauty: bool,
    pub depth: bool,
}

/// Return the lexical EXR order used for both output rows and CLI reports.
pub(super) fn channels(selection: ChannelSelection) -> impl Iterator<Item = (&'static str, i32)> {
    let ChannelSelection {
        normals,
        object_ids,
        emission,
        shadow_catcher,
        motion,
        beauty,
        depth: include_depth,
    } = selection;
    beauty
        .then_some([
            ("beauty.A", 2),
            ("beauty.B", 2),
            ("beauty.G", 2),
            ("beauty.R", 2),
        ])
        .into_iter()
        .flatten()
        .chain(
            include_depth
                .then_some([("depth.NDC", 2), ("depth.Z", 2)])
                .into_iter()
                .flatten(),
        )
        .chain(
            emission
                .then_some([("emission.B", 2), ("emission.G", 2), ("emission.R", 2)])
                .into_iter()
                .flatten(),
        )
        .chain(include_depth.then_some(("mask.coverage", 2)))
        .chain(
            motion
                .then_some([("motion.X", 2), ("motion.Y", 2)])
                .into_iter()
                .flatten(),
        )
        .chain(
            normals
                .then_some([("normal.X", 2), ("normal.Y", 2), ("normal.Z", 2)])
                .into_iter()
                .flatten(),
        )
        .chain(object_ids.then_some(("object.ID", 0)))
        .chain(shadow_catcher.then_some(("shadow.Catcher", 2)))
}

// Metadata accompanies its selected plane so header and scanline layouts agree.
struct HeaderOptions<'a> {
    channels: ChannelSelection,
    table: Option<&'a [u8]>,
    receiver: Option<&'a str>,
    rle: bool,
}

fn exr_header(size: [u32; 2], options: HeaderOptions<'_>) -> Vec<u8> {
    let HeaderOptions {
        channels: selection,
        table,
        receiver,
        rle,
    } = options;
    let [width, height] = size;
    let mut header = Vec::with_capacity(384);
    header.extend_from_slice(&20_000_630_u32.to_le_bytes());
    // Version 2, single-part scanline image, with no optional feature flags.
    header.extend_from_slice(&2_u32.to_le_bytes());
    // Channel names and pixel types have fixed maximum lengths, so their
    // attribute can be written directly without a temporary channel-list buffer.
    let channel_bytes = channels(selection)
        .map(|(name, _)| name.len() + 17)
        .sum::<usize>()
        + 1;
    header.extend_from_slice(b"channels\0chlist\0");
    header.extend_from_slice(&(channel_bytes as u32).to_le_bytes());
    for (name, pixel_type) in channels(selection) {
        header.extend_from_slice(name.as_bytes());
        header.push(0);
        header.extend_from_slice(&pixel_type.to_le_bytes());
        header.extend_from_slice(&[0, 0, 0, 0]); // pLinear and reserved bytes
        header.extend_from_slice(&1_i32.to_le_bytes()); // xSampling
        header.extend_from_slice(&1_i32.to_le_bytes()); // ySampling
    }
    header.push(0);
    if let Some(table) = table {
        attribute(&mut header, "rve.object_id_table", "string", table);
    }
    if let Some(receiver) = receiver {
        attribute(
            &mut header,
            "rve.shadow_catcher",
            "string",
            receiver.as_bytes(),
        );
    }
    if selection.motion {
        // Keep the displacement convention available to compositors that read only the EXR.
        attribute(
            &mut header,
            "rve.motion_encoding",
            "string",
            b"forward_to_next_owner_frame; viewport_pixels; x_right_y_down; nearest_covered_sample",
        );
    }
    if selection.beauty {
        // OpenEXR chromaticities declare the linear sRGB / Rec.709 D65 primaries.
        let mut chromaticities = [0_u8; 32];
        for (slot, value) in chromaticities
            .chunks_exact_mut(4)
            .zip([0.64_f32, 0.33, 0.30, 0.60, 0.15, 0.06, 0.3127, 0.3290])
        {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        attribute(
            &mut header,
            "chromaticities",
            "chromaticities",
            &chromaticities,
        );
        attribute(
            &mut header,
            "rve.color_space",
            "string",
            b"linear sRGB / Rec.709 D65",
        );
        attribute(&mut header, "rve.alpha", "string", b"premultiplied");
    }
    attribute(&mut header, "compression", "compression", &[u8::from(rle)]);
    let mut window = [0_u8; 16];
    for (slot, coordinate) in
        window
            .chunks_exact_mut(4)
            .zip([0_i32, 0, width as i32 - 1, height as i32 - 1])
    {
        slot.copy_from_slice(&coordinate.to_le_bytes());
    }
    attribute(&mut header, "dataWindow", "box2i", &window);
    attribute(&mut header, "displayWindow", "box2i", &window);
    attribute(&mut header, "lineOrder", "lineOrder", &[0]);
    attribute(
        &mut header,
        "pixelAspectRatio",
        "float",
        &1.0_f32.to_le_bytes(),
    );
    attribute(&mut header, "screenWindowCenter", "v2f", &[0; 8]);
    attribute(
        &mut header,
        "screenWindowWidth",
        "float",
        &1.0_f32.to_le_bytes(),
    );
    header.push(0);
    header
}

#[derive(Clone, Copy)]
pub(super) struct Projection {
    pub near: f64,
    pub far: f64,
    pub perspective: bool,
}

// All metadata accompanies its plane, avoiding divergent header and payload paths.
#[derive(Clone, Copy)]
pub(super) struct ObjectIds<'a> {
    pub values: &'a [u32],
    pub table: &'a [u8],
    pub count: usize,
}

#[derive(Clone, Copy)]
struct DepthPlanes<'a> {
    size: [u32; 2],
    ndc: &'a [f32],
    coverage: &'a [u8],
    sample_count: u8,
    ids: Option<ObjectIds<'a>>,
    normals: Option<&'a [[f32; 3]]>,
    emission: Option<&'a [[f32; 3]]>,
    shadow_catcher: Option<(&'a str, &'a [f32])>,
    // Forward displacement in pixels, with positive X right and positive Y down.
    motion: Option<&'a [[f32; 2]]>,
    beauty: Option<&'a [[f32; 4]]>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TableEntry<'a> {
    id: u32,
    #[serde(borrow)]
    name: &'a str,
}

fn validate_object_table(table: &[u8], count: usize) -> io::Result<()> {
    // Scene3d caps the table at 128 objects; input bytes are capped before parsing.
    if count > 128 || table.len() > 65536 {
        return Err(invalid("object ID table exceeds limits"));
    }
    let entries: Vec<TableEntry<'_>> =
        serde_json::from_slice(table).map_err(|_| invalid("invalid object ID table"))?;
    if entries.len() != count {
        return Err(invalid("object ID table count mismatch"));
    }
    for (index, entry) in entries.iter().enumerate() {
        if entry.id as usize != index + 1
            || entry.name.is_empty()
            || entry.name.len() > 128
            || !entry
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || entries[..index]
                .iter()
                .any(|previous| previous.name == entry.name)
        {
            return Err(invalid("invalid object ID table entry"));
        }
    }
    Ok(())
}

fn write_planes<W: Write>(
    writer: W,
    planes: DepthPlanes<'_>,
    projection: Projection,
    rle: bool,
) -> io::Result<()> {
    let DepthPlanes {
        size,
        ndc,
        coverage,
        sample_count,
        ids,
        normals,
        emission,
        shadow_catcher,
        motion,
        beauty,
    } = planes;
    let Projection {
        near,
        far,
        perspective,
    } = projection;
    let [width, height] = size;
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(invalid("invalid EXR dimensions"));
    }
    let pixels = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .ok_or_else(|| invalid("EXR pixel count overflow"))?;
    if ndc.len() != pixels
        || coverage.len() != pixels
        || sample_count == 0
        || emission.is_some_and(|values| values.len() != pixels)
        || shadow_catcher.is_some_and(|(name, values)| {
            name.is_empty() || name.len() > 128 || values.len() != pixels
        })
        || normals.is_some_and(|values| values.len() != pixels)
        || motion.is_some_and(|values| values.len() != pixels)
        || beauty.is_some_and(|values| values.len() != pixels)
        || ids.is_some_and(|ids| {
            ids.values.len() != pixels || ids.table.len() > 65536 || ids.count > u32::MAX as usize
        })
    {
        return Err(invalid("invalid depth AOV lengths or sample count"));
    }
    if !near.is_finite() || !far.is_finite() || near <= 0.0 || far <= near {
        return Err(invalid("invalid camera clipping planes"));
    }
    // Validate all input before the first write, including distances' f32 representation.
    for (&value, &covered) in ndc.iter().zip(coverage) {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) || covered > sample_count {
            return Err(invalid("invalid depth or coverage sample"));
        }
        if covered != 0 {
            distance(value, near, far, perspective)?;
        }
    }
    if let Some(ids) = ids {
        validate_object_table(ids.table, ids.count)?;
        for (&id, &covered) in ids.values.iter().zip(coverage) {
            if (covered == 0) != (id == 0) || id as usize > ids.count {
                return Err(invalid("invalid object ID coverage"));
            }
        }
    }
    if let Some(normals) = normals {
        for (normal, &covered) in normals.iter().zip(coverage) {
            if normal
                .iter()
                .any(|v| !v.is_finite() || !(-1.000_001..=1.000_001).contains(v))
                || (covered == 0 && *normal != [0.0; 3])
            {
                return Err(invalid("invalid view-space normal sample"));
            }
        }
    }
    if let Some(values) = motion {
        for (vector, &covered) in values.iter().zip(coverage) {
            if vector.iter().any(|component| !component.is_finite())
                || (covered == 0 && *vector != [0.0; 2])
            {
                return Err(invalid("invalid motion vector sample"));
            }
        }
    }
    if let Some(values) = emission {
        for (rgb, &covered) in values.iter().zip(coverage) {
            if rgb.iter().any(|v| !v.is_finite() || *v < 0.0) || (covered == 0 && *rgb != [0.0; 3])
            {
                return Err(invalid("invalid linear emission sample"));
            }
        }
    }
    if let Some((_, values)) = shadow_catcher {
        for (&matte, &covered) in values.iter().zip(coverage) {
            let maximum = f32::from(covered) / f32::from(sample_count);
            if !matte.is_finite() || !(0.0..=maximum).contains(&matte) {
                return Err(invalid("invalid shadow catcher coverage"));
            }
        }
    }
    if let Some(values) = beauty {
        validate_beauty(values)?;
    }
    let row_bytes = usize::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(4))
        .ok_or_else(|| invalid("EXR row size overflow"))?;
    let selection = ChannelSelection {
        normals: normals.is_some(),
        object_ids: ids.is_some(),
        emission: emission.is_some(),
        shadow_catcher: shadow_catcher.is_some(),
        motion: motion.is_some(),
        beauty: beauty.is_some(),
        depth: true,
    };
    let data_size = row_bytes
        .checked_mul(channels(selection).count())
        .ok_or_else(|| invalid("EXR block size overflow"))?;
    i32::try_from(data_size).map_err(|_| invalid("EXR block exceeds i32"))?;
    let header = exr_header(
        [width, height],
        HeaderOptions {
            channels: selection,
            table: ids.map(|ids| ids.table),
            receiver: shadow_catcher.map(|(name, _)| name),
            rle,
        },
    );
    write_scanlines(writer, size, &header, data_size, rle, |y, row| {
        planes.scanline(y, projection, row)
    })
}

fn validate_beauty(values: &[[f32; 4]]) -> io::Result<()> {
    for pixel in values {
        if pixel.iter().any(|value| !value.is_finite()) || !(0.0..=1.0).contains(&pixel[3]) {
            return Err(invalid("invalid scene-linear beauty sample"));
        }
        // Negative RGB is allowed for scene-linear interchange and compositing.
        if pixel[3] == 0.0 && pixel[..3].iter().any(|&value| value != 0.0) {
            return Err(invalid("zero-alpha beauty must be premultiplied"));
        }
    }
    Ok(())
}

// Shared bounded streaming path for depth, combined, and beauty-only files.
fn write_scanlines<W: Write>(
    mut writer: W,
    size: [u32; 2],
    header: &[u8],
    data_size: usize,
    rle: bool,
    mut scanline: impl FnMut(usize, &mut Vec<u8>) -> io::Result<()>,
) -> io::Result<()> {
    let height = size[1];
    let table_bytes = u64::from(height)
        .checked_mul(8)
        .ok_or_else(|| invalid("EXR table overflow"))?;
    let start = u64::try_from(header.len())
        .ok()
        .and_then(|n| n.checked_add(table_bytes))
        .ok_or_else(|| invalid("EXR header overflow"))?;
    let mut row = Vec::new();
    row.try_reserve_exact(data_size).map_err(io::Error::other)?;
    let mut codec = rle.then(|| rle::RleRow::new(data_size)).transpose()?;
    // The offset table precedes the chunks. Measure each compressed row in bounded
    // scratch, then encode again for delivery to an arbitrary non-seekable writer.
    let mut offset = start;
    writer.write_all(header)?;
    for y in 0..height as usize {
        writer.write_all(&offset.to_le_bytes())?;
        let bytes = if let Some(codec) = codec.as_mut() {
            scanline(y, &mut row)?;
            codec.encode(&row).len()
        } else {
            data_size
        };
        offset = offset
            .checked_add(8 + bytes as u64)
            .ok_or_else(|| invalid("EXR file size overflow"))?;
    }
    for y in 0..height as usize {
        scanline(y, &mut row)?;
        let bytes = match codec.as_mut() {
            Some(codec) => codec.encode(&row),
            None => row.as_slice(),
        };
        writer.write_all(&(y as i32).to_le_bytes())?;
        writer.write_all(&(bytes.len() as i32).to_le_bytes())?;
        writer.write_all(bytes)?;
    }
    Ok(())
}

impl DepthPlanes<'_> {
    fn scanline(&self, y: usize, projection: Projection, row: &mut Vec<u8>) -> io::Result<()> {
        let width = self.size[0] as usize;
        let pixels = y * width..(y + 1) * width;
        let depth = &self.ndc[pixels.clone()];
        let coverage = &self.coverage[pixels.clone()];
        row.clear();
        // Every row is channel-major in the same lexical order as the chlist.
        if let Some(values) = self.beauty {
            beauty_scanline(values, pixels.clone(), row);
        }
        for value in depth {
            row.extend_from_slice(&value.to_le_bytes());
        }
        for (&d, &c) in depth.iter().zip(coverage) {
            let z = if c == 0 {
                0.0
            } else {
                distance(d, projection.near, projection.far, projection.perspective)?
            };
            row.extend_from_slice(&z.to_le_bytes());
        }
        if let Some(values) = self.emission {
            for channel in [2, 1, 0] {
                for rgb in &values[pixels.clone()] {
                    row.extend_from_slice(&rgb[channel].to_le_bytes());
                }
            }
        }
        for &c in coverage {
            row.extend_from_slice(&(f32::from(c) / f32::from(self.sample_count)).to_le_bytes());
        }
        if let Some(values) = self.motion {
            for channel in 0..2 {
                for vector in &values[pixels.clone()] {
                    row.extend_from_slice(&vector[channel].to_le_bytes());
                }
            }
        }
        if let Some(values) = self.normals {
            for channel in 0..3 {
                for normal in &values[pixels.clone()] {
                    row.extend_from_slice(&normal[channel].to_le_bytes());
                }
            }
        }
        if let Some(ids) = self.ids {
            for id in &ids.values[pixels.clone()] {
                row.extend_from_slice(&id.to_le_bytes());
            }
        }
        if let Some((_, values)) = self.shadow_catcher {
            for matte in &values[pixels] {
                row.extend_from_slice(&matte.to_le_bytes());
            }
        }
        Ok(())
    }
}

fn beauty_scanline(values: &[[f32; 4]], pixels: std::ops::Range<usize>, row: &mut Vec<u8>) {
    // OpenEXR stores channels lexically while the renderer exposes RGBA.
    for channel in [3, 2, 1, 0] {
        for rgba in &values[pixels.clone()] {
            row.extend_from_slice(&rgba[channel].to_le_bytes());
        }
    }
}

/// Additional planes passed together so their lengths can be validated before writing.
pub(super) struct Extras<'a> {
    pub motion: Option<&'a [[f32; 2]]>,
    pub beauty: Option<&'a [[f32; 4]]>,
}

/// Write depth and selected channels, optionally including premultiplied FLOAT beauty.
pub(super) fn write_combined_exr<W: Write>(
    writer: W,
    depth: &CpuDepth3d,
    projection: Projection,
    metadata: Option<(&[u8], usize)>,
    receiver: Option<&str>,
    rle: bool,
    extras: Extras<'_>,
) -> io::Result<()> {
    let Extras { motion, beauty } = extras;
    if receiver.is_some() != depth.shadow_catcher().is_some() {
        return Err(invalid(
            "shadow catcher plane and name must be supplied together",
        ));
    }
    let ids = match (depth.object_ids(), metadata) {
        (None, None) => None,
        (Some(values), Some((table, count))) => Some(ObjectIds {
            values,
            table,
            count,
        }),
        _ => {
            return Err(invalid(
                "object-ID plane and metadata must be supplied together",
            ));
        }
    };
    write_planes(
        writer,
        DepthPlanes {
            size: depth.size(),
            ndc: depth.depth_ndc(),
            coverage: depth.coverage(),
            sample_count: depth.sample_count(),
            ids,
            normals: depth.view_normals(),
            emission: depth.emission(),
            shadow_catcher: receiver.zip(depth.shadow_catcher()),
            motion,
            beauty,
        },
        projection,
        rle,
    )
}

/// Write scene-linear premultiplied beauty without depth channels.
pub(super) fn write_beauty_exr<W: Write>(
    writer: W,
    size: [u32; 2],
    pixels: &[[f32; 4]],
    rle: bool,
) -> io::Result<()> {
    let [width, height] = size;
    if width == 0
        || height == 0
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            != Some(pixels.len())
    {
        return Err(invalid("invalid beauty AOV dimensions"));
    }
    validate_beauty(pixels)?;
    let data_size = usize::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(16))
        .filter(|n| i32::try_from(*n).is_ok())
        .ok_or_else(|| invalid("EXR block size overflow"))?;
    let header = exr_header(
        size,
        HeaderOptions {
            channels: ChannelSelection {
                beauty: true,
                ..Default::default()
            },
            table: None,
            receiver: None,
            rle,
        },
    );
    write_scanlines(writer, size, &header, data_size, rle, |y, row| {
        row.clear();
        let start = y * width as usize;
        beauty_scanline(pixels, start..start + width as usize, row);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
    }
    fn u64_at(bytes: &[u8], offset: usize) -> u64 {
        u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
    }
    fn projection(near: f64, far: f64, perspective: bool) -> Projection {
        Projection {
            near,
            far,
            perspective,
        }
    }

    #[test]
    fn scanlines_have_sorted_float_channels_offsets_and_view_distances() {
        let mut bytes = Vec::new();
        write_planes(
            &mut bytes,
            DepthPlanes {
                size: [2, 2],
                ndc: &[0.0, 0.5, 1.0, 1.0],
                coverage: &[4, 2, 1, 0],
                sample_count: 4,
                ids: None,
                normals: None,
                emission: None,
                shadow_catcher: None,
                motion: None,
                beauty: None,
            },
            projection(1.0, 11.0, false),
            false,
        )
        .unwrap();
        assert_eq!(u32_at(&bytes, 0), 20_000_630);
        assert_eq!(u32_at(&bytes, 4), 2);
        let header = exr_header(
            [2, 2],
            HeaderOptions {
                channels: ChannelSelection {
                    depth: true,
                    ..Default::default()
                },
                table: None,
                receiver: None,
                rle: false,
            },
        );
        assert_eq!(&bytes[..header.len()], header);
        let first = u64_at(&bytes, header.len()) as usize;
        let second = u64_at(&bytes, header.len() + 8) as usize;
        assert_eq!(second - first, 32);
        assert_eq!(u32_at(&bytes, first), 0);
        assert_eq!(u32_at(&bytes, first + 4), 24);
        let read = |offset| f32::from_bits(u32_at(&bytes, offset));
        assert_eq!([read(first + 8), read(first + 12)], [0.0, 0.5]);
        assert_eq!([read(first + 16), read(first + 20)], [1.0, 6.0]);
        assert_eq!([read(first + 24), read(first + 28)], [1.0, 0.5]);
        assert_eq!([read(second + 16), read(second + 20)], [11.0, 0.0]);
    }

    #[test]
    fn optional_uint_object_plane_has_authored_table_and_preserves_float_channels() {
        let table = br#"[{"id":1,"name":"far"},{"id":2,"name":"near"}]"#;
        let mut bytes = Vec::new();
        write_planes(
            &mut bytes,
            DepthPlanes {
                size: [2, 1],
                ndc: &[0.25, 1.0],
                coverage: &[4, 0],
                sample_count: 4,
                normals: None,
                emission: None,
                shadow_catcher: None,
                motion: None,
                beauty: None,
                ids: Some(ObjectIds {
                    values: &[2, 0],
                    table,
                    count: 2,
                }),
            },
            projection(1.0, 9.0, false),
            false,
        )
        .unwrap();
        let header = exr_header(
            [2, 1],
            HeaderOptions {
                channels: ChannelSelection {
                    depth: true,
                    object_ids: true,
                    ..Default::default()
                },
                table: Some(table),
                receiver: None,
                rle: false,
            },
        );
        assert_eq!(&bytes[..header.len()], header);
        assert!(
            header
                .windows(b"object.ID\0".len())
                .any(|x| x == b"object.ID\0")
        );
        assert!(header.windows(table.len()).any(|x| x == table));
        let row = u64_at(&bytes, header.len()) as usize;
        assert_eq!(u32_at(&bytes, row + 4), 32);
        assert_eq!(u32_at(&bytes, row + 8 + 24), 2);
        assert_eq!(u32_at(&bytes, row + 8 + 28), 0);
        for (ids, coverage) in [([2], [0]), ([3], [1])] {
            let mut invalid_output = Vec::new();
            assert!(
                write_planes(
                    &mut invalid_output,
                    DepthPlanes {
                        size: [1, 1],
                        ndc: &[1.0],
                        coverage: &coverage,
                        sample_count: 1,
                        normals: None,
                        emission: None,
                        shadow_catcher: None,
                        motion: None,
                        beauty: None,
                        ids: Some(ObjectIds {
                            values: &ids,
                            table,
                            count: 2
                        })
                    },
                    projection(1.0, 9.0, false),
                    false,
                )
                .is_err()
            );
            assert!(invalid_output.is_empty());
        }
        for invalid_table in [
            br#"[{"id":2,"name":"far"}]"#.as_slice(),
            br#"[{"id":1,"name":"bad/name"}]"#.as_slice(),
        ] {
            assert!(validate_object_table(invalid_table, 1).is_err());
        }
        assert!(
            validate_object_table(br#"[{"id":1,"name":"far"},{"id":2,"name":"far"}]"#, 2).is_err()
        );
        assert!(validate_object_table(table, 129).is_err());
    }

    #[test]
    fn motion_channels_follow_header_order_and_round_trip_with_rle() {
        // The reference row checks signed pixel displacement at every covered pixel.
        let motion: Vec<[f32; 2]> = (0..32)
            .map(|index| [index as f32 * 0.25, -(index as f32) * 0.125])
            .collect();
        let depth = [0.5; 32];
        let coverage = [1; 32];
        let planes = DepthPlanes {
            size: [16, 2],
            ndc: &depth,
            coverage: &coverage,
            sample_count: 1,
            ids: None,
            normals: None,
            emission: None,
            shadow_catcher: None,
            motion: Some(&motion),
            beauty: None,
        };
        let projection = projection(1.0, 9.0, false);
        let mut raw = Vec::new();
        let mut compressed = Vec::new();
        write_planes(&mut raw, planes, projection, false).unwrap();
        write_planes(&mut compressed, planes, projection, true).unwrap();
        let raw_header = exr_header(
            [16, 2],
            HeaderOptions {
                channels: ChannelSelection {
                    depth: true,
                    motion: true,
                    ..Default::default()
                },
                table: None,
                receiver: None,
                rle: false,
            },
        );
        let rle_header = exr_header(
            [16, 2],
            HeaderOptions {
                channels: ChannelSelection {
                    depth: true,
                    motion: true,
                    ..Default::default()
                },
                table: None,
                receiver: None,
                rle: true,
            },
        );
        let names: Vec<_> = channels(ChannelSelection {
            depth: true,
            motion: true,
            ..Default::default()
        })
        .collect();
        assert_eq!(
            names,
            [
                ("depth.NDC", 2),
                ("depth.Z", 2),
                ("mask.coverage", 2),
                ("motion.X", 2),
                ("motion.Y", 2)
            ]
        );
        assert_eq!(&raw[..raw_header.len()], raw_header);
        assert_eq!(&compressed[..rle_header.len()], rle_header);
        for y in 0..2 {
            let raw_offset = u64_at(&raw, raw_header.len() + y * 8) as usize;
            let rle_offset = u64_at(&compressed, rle_header.len() + y * 8) as usize;
            let raw_len = u32_at(&raw, raw_offset + 4) as usize;
            let compressed_len = u32_at(&compressed, rle_offset + 4) as usize;
            let encoded = &compressed[rle_offset + 8..rle_offset + 8 + compressed_len];
            let decoded = decode_rle_row(encoded, raw_len);
            let raw_row = &raw[raw_offset + 8..raw_offset + 8 + raw_len];
            assert_eq!(decoded, raw_row);
            for x in 0..16 {
                let read = |channel: usize| {
                    f32::from_le_bytes(raw_row[(channel * 16 + x) * 4..][..4].try_into().unwrap())
                };
                assert_eq!(read(3), motion[y * 16 + x][0]);
                assert_eq!(read(4), motion[y * 16 + x][1]);
            }
        }
    }

    fn decode_rle_row(encoded: &[u8], raw_len: usize) -> Vec<u8> {
        if encoded.len() == raw_len {
            return encoded.to_vec();
        }
        // OpenEXR reverses run-length packets, then the predictor and byte interleave.
        let mut predicted = Vec::with_capacity(raw_len);
        let mut index = 0;
        while index < encoded.len() {
            let count = encoded[index] as i8;
            index += 1;
            if count < 0 {
                let n = (-i16::from(count)) as usize;
                predicted.extend_from_slice(&encoded[index..index + n]);
                index += n;
            } else {
                predicted.extend(std::iter::repeat_n(encoded[index], count as usize + 1));
                index += 1;
            }
        }
        assert_eq!(predicted.len(), raw_len);
        for index in 1..predicted.len() {
            predicted[index] = predicted[index - 1]
                .wrapping_add(predicted[index])
                .wrapping_sub(128);
        }
        let mut result = vec![0; raw_len];
        let even_count = raw_len.div_ceil(2);
        for (index, value) in predicted.into_iter().enumerate() {
            let output_index = if index < even_count {
                index * 2
            } else {
                (index - even_count) * 2 + 1
            };
            result[output_index] = value;
        }
        result
    }

    #[test]
    fn scene_linear_beauty_exr_round_trips_on_its_own_and_with_all_planes() {
        // Bright energy must remain above one after premultiplied-alpha encoding.
        let rgba = [[1.125, 0.25, 2.25, 0.5], [0.0, 0.0, 0.0, 0.0]];
        let ndc = [0.5, 1.0];
        let coverage = [1, 0];
        let ids = [1, 0];
        let normals = [[0.0, 0.0, 1.0], [0.0; 3]];
        let emission = [[0.25, 0.125, 0.5], [0.0; 3]];
        let motion = [[-2.5, 8.0], [0.0; 2]];
        let matte = [0.25, 0.0];
        let table = br#"[{"id":1,"name":"panel"}]"#;
        let planes = DepthPlanes {
            size: [2, 1],
            ndc: &ndc,
            coverage: &coverage,
            sample_count: 1,
            ids: Some(ObjectIds {
                values: &ids,
                table,
                count: 1,
            }),
            normals: Some(&normals),
            emission: Some(&emission),
            shadow_catcher: Some(("panel", &matte)),
            motion: Some(&motion),
            beauty: Some(&rgba),
        };
        let expected = [0.5_f32, 0.0, 2.25, 0.0, 0.25, 0.0, 1.125, 0.0];
        let mut raw = Vec::new();
        let mut compressed = Vec::new();
        write_planes(&mut raw, planes, projection(1.0, 9.0, false), false).unwrap();
        write_planes(&mut compressed, planes, projection(1.0, 9.0, false), true).unwrap();
        let header = exr_header(
            [2, 1],
            HeaderOptions {
                channels: ChannelSelection {
                    normals: true,
                    object_ids: true,
                    emission: true,
                    shadow_catcher: true,
                    motion: true,
                    beauty: true,
                    depth: true,
                },
                table: Some(table),
                receiver: Some("panel"),
                rle: false,
            },
        );
        let compressed_header = exr_header(
            [2, 1],
            HeaderOptions {
                channels: ChannelSelection {
                    normals: true,
                    object_ids: true,
                    emission: true,
                    shadow_catcher: true,
                    motion: true,
                    beauty: true,
                    depth: true,
                },
                table: Some(table),
                receiver: Some("panel"),
                rle: true,
            },
        );
        let names: Vec<_> = channels(ChannelSelection {
            normals: true,
            object_ids: true,
            emission: true,
            shadow_catcher: true,
            motion: true,
            beauty: true,
            depth: true,
        })
        .collect();
        assert_eq!(names.len(), 17);
        assert_eq!(
            &names[..4],
            &[
                ("beauty.A", 2),
                ("beauty.B", 2),
                ("beauty.G", 2),
                ("beauty.R", 2)
            ]
        );
        assert!(
            header
                .windows(b"chromaticities\0".len())
                .any(|item| item == b"chromaticities\0")
        );
        assert!(
            header
                .windows(b"premultiplied".len())
                .any(|item| item == b"premultiplied")
        );
        let raw_offset = u64_at(&raw, header.len()) as usize;
        let compressed_offset = u64_at(&compressed, compressed_header.len()) as usize;
        let raw_len = u32_at(&raw, raw_offset + 4) as usize;
        let compressed_len = u32_at(&compressed, compressed_offset + 4) as usize;
        let raw_row = &raw[raw_offset + 8..raw_offset + 8 + raw_len];
        assert_eq!(
            decode_rle_row(
                &compressed[compressed_offset + 8..compressed_offset + 8 + compressed_len],
                raw_len
            ),
            raw_row
        );
        for (value, bytes) in expected.iter().zip(raw_row.chunks_exact(4)) {
            assert_eq!(*value, f32::from_le_bytes(bytes.try_into().unwrap()));
        }
        for rle in [false, true] {
            let mut standalone = Vec::new();
            write_beauty_exr(&mut standalone, [2, 1], &rgba, rle).unwrap();
            let header = exr_header(
                [2, 1],
                HeaderOptions {
                    channels: ChannelSelection {
                        beauty: true,
                        ..Default::default()
                    },
                    table: None,
                    receiver: None,
                    rle,
                },
            );
            let offset = u64_at(&standalone, header.len()) as usize;
            let len = u32_at(&standalone, offset + 4) as usize;
            let decoded = if rle {
                decode_rle_row(&standalone[offset + 8..offset + 8 + len], 32)
            } else {
                standalone[offset + 8..offset + 8 + len].to_vec()
            };
            for (value, bytes) in expected.iter().zip(decoded.chunks_exact(4)) {
                assert_eq!(*value, f32::from_le_bytes(bytes.try_into().unwrap()));
            }
        }
    }

    #[test]
    fn invalid_beauty_samples_fail_before_output() {
        for value in [
            [f32::NAN, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.1],
            [0.0, 0.0, 0.0, -0.1],
        ] {
            let mut out = Vec::new();
            assert!(write_beauty_exr(&mut out, [1, 1], &[value], false).is_err());
            assert!(out.is_empty());
        }
    }

    #[test]
    fn invalid_motion_samples_fail_before_writing() {
        let cases: &[(&[[f32; 2]], &[u8])] = &[
            (&[[f32::NAN, 1.0]], &[1]),
            (&[[0.0, f32::INFINITY]], &[1]),
            (&[[1.0, 0.0]], &[0]),
            (&[], &[1]),
        ];
        for &(motion, coverage) in cases {
            let planes = DepthPlanes {
                size: [1, 1],
                ndc: &[0.5],
                coverage,
                sample_count: 1,
                ids: None,
                normals: None,
                emission: None,
                shadow_catcher: None,
                motion: Some(motion),
                beauty: None,
            };
            let mut bytes = Vec::new();
            assert!(write_planes(&mut bytes, planes, projection(1.0, 9.0, false), false).is_err());
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn matte_cannot_exceed_receiver_coverage_or_write_an_invalid_header() {
        for (receiver, value) in [
            ("floor", 0.51),
            ("floor", -0.01),
            ("floor", f32::NAN),
            ("", 0.5),
        ] {
            let mut bytes = Vec::new();
            let planes = DepthPlanes {
                size: [1, 1],
                ndc: &[0.5],
                coverage: &[2],
                sample_count: 4,
                ids: None,
                normals: None,
                emission: None,
                shadow_catcher: Some((receiver, &[value])),
                motion: None,
                beauty: None,
            };
            assert!(write_planes(&mut bytes, planes, projection(1.0, 9.0, false), false).is_err());
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn perspective_distance_and_all_preflight_errors_do_not_write() {
        assert_eq!(distance(0.0, 1.0, 101.0, true).unwrap(), 1.0);
        assert_eq!(distance(1.0, 1.0, 101.0, true).unwrap(), 101.0);
        assert!((distance(0.5, 1.0, 101.0, true).unwrap() - 202.0 / 102.0).abs() < 1e-6);
        for (depth, covered, count, near, far) in [
            (f32::NAN, 1, 1, 1.0, 10.0),
            (1.1, 1, 1, 1.0, 10.0),
            (0.5, 2, 1, 1.0, 10.0),
            (0.5, 1, 0, 1.0, 10.0),
            (0.5, 1, 1, 0.0, 10.0),
            (1.0, 1, 1, 1.0, f64::MAX),
        ] {
            let mut output = Vec::new();
            assert!(
                write_planes(
                    &mut output,
                    DepthPlanes {
                        size: [1, 1],
                        ndc: &[depth],
                        coverage: &[covered],
                        sample_count: count,
                        ids: None,
                        normals: None,
                        emission: None,
                        shadow_catcher: None,
                        motion: None,
                        beauty: None,
                    },
                    projection(near, far, true),
                    false,
                )
                .is_err()
            );
            assert!(output.is_empty());
        }
    }
}
