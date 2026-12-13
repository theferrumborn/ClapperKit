//! Immutable v7 shaping records; animation never reshapes or changes source byte ownership.

use crate::{
    GlyphBitmap, MAX_CACHED_TEXT_BYTES, MAX_FONT_SIZE, MAX_TEXT_BITMAP_BYTES, MAX_TEXT_GLYPHS,
    RenderError, TextKey,
};
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Wrap,
};
use rve_scene::Layer;
use std::ops::Range;

pub(super) struct TextLayoutSnapshot {
    pub identity: [u8; 32],
    pub key: TextKey,
    // Original COSMIC draw order is independent of logical/visual animation rank.
    pub glyphs: Vec<LayoutGlyph>,
    // Clusters are in logical UTF-8 byte order, including spaces with no ink.
    pub clusters: Vec<TextCluster>,
    pub line_ranges: Vec<Range<usize>>,
    // Canvas anchoring needs advance and alphabetic baseline, including spaces without ink.
    pub canvas_line: Option<(f64, f64)>,
    pub canvas_rtl: Option<bool>,
    pub canvas_metrics: Option<crate::canvas_metrics::CanvasFontMetrics>,
    pub bytes: usize,
}

pub(super) struct LayoutGlyph {
    pub bitmap: Option<GlyphBitmap>,
    pub cluster: usize,
    pub span: Range<usize>,
    pub font_id: cosmic_text::fontdb::ID,
    pub glyph_id: u16,
    pub font_weight: cosmic_text::fontdb::Weight,
    pub cache_flags: cosmic_text::CacheKeyFlags,
    pub font_size: f64,
    pub position: [f64; 2],
    pub offsets: [f64; 2],
    pub advance: f64,
    pub bidi_level: u8,
    pub source_line: usize,
    pub visual_run: usize,
    pub baseline: f64,
    pub line_top: f64,
}

pub(super) struct TextCluster {
    pub span: Range<usize>,
    pub glyph_indices: Vec<usize>,
    pub baseline_center: [f64; 2],
    pub ink_center: [f64; 2],
    pub visual_y: f64,
    pub visual_x: f64,
    // Retain each run explicitly rather than pretending a wrapped/bidi cluster is one rectangle.
    pub visual_runs: Vec<usize>,
}

fn invalid(layer: &str, detail: impl std::fmt::Display) -> RenderError {
    RenderError::Validation(format!("{layer}: shaped text: {detail}"))
}

fn add_bytes(total: &mut usize, amount: usize) -> Result<(), RenderError> {
    *total = total
        .checked_add(amount)
        .ok_or(RenderError::ResourceLimit("shaped text byte accounting"))?;
    if *total > MAX_CACHED_TEXT_BYTES {
        return Err(RenderError::ResourceLimit("single shaped text cache entry"));
    }
    Ok(())
}

pub(super) fn shape_snapshot(
    font_system: &mut FontSystem,
    layer: &str,
    key: &TextKey,
) -> Result<TextLayoutSnapshot, RenderError> {
    let size = f64::from_bits(key.size);
    let width = f64::from_bits(key.max_width);
    if key.text.chars().count() > MAX_TEXT_GLYPHS {
        return Err(RenderError::ResourceLimit(
            "Unicode scalar count per shaped text layer",
        ));
    }
    if !size.is_finite() || !width.is_finite() || size <= 0.0 || width <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    if size > MAX_FONT_SIZE || width > 1_000_000.0 {
        return Err(RenderError::ResourceLimit(
            "shaped text size or layout width",
        ));
    }
    if size as f32 <= 0.0 || width as f32 <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    let mut buffer = Buffer::new(font_system, Metrics::new(size as f32, size as f32 * 1.25));
    if key.single_line {
        // An unbounded line avoids wrapping and RTL alignment against an artificial width.
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
    } else {
        buffer.set_size(Some(width as f32), None);
    }
    buffer.set_text(
        &key.text,
        &Attrs::new().family(Family::Name(&key.family)),
        Shaping::Advanced,
        None,
    );
    if let Some(direction) = key.direction {
        let direction = match direction {
            rve_scene::CanvasTextDirection::Ltr => cosmic_text::ParagraphDirection::LeftToRight,
            rve_scene::CanvasTextDirection::Rtl => cosmic_text::ParagraphDirection::RightToLeft,
        };
        // Explicit paragraph levels preserve original UTF-8 offsets; no marker is inserted.
        for line in &mut buffer.lines {
            line.set_paragraph_direction(Some(direction));
        }
    }
    buffer.shape_until_scroll(font_system, false);
    let canvas_rtl = key.single_line.then(|| {
        buffer.is_rtl(0).unwrap_or(matches!(
            key.direction,
            Some(rve_scene::CanvasTextDirection::Rtl)
        ))
    });
    // An empty line has no painted glyphs, so it does not require a font baseline.
    let canvas_metrics = if key.canvas_baseline_metrics && !key.text.is_empty() {
        Some(crate::canvas_metrics::canvas_font_metrics(
            font_system,
            key,
        )?)
    } else {
        None
    };

    let mut line_ranges = Vec::with_capacity(buffer.lines.len());
    let mut offset = 0_usize;
    for line in &buffer.lines {
        let end = offset
            .checked_add(line.text().len())
            .ok_or(RenderError::ResourceLimit("shaped text line offsets"))?;
        let ending_end = end
            .checked_add(line.ending().as_str().len())
            .ok_or(RenderError::ResourceLimit("shaped text line offsets"))?;
        // BufferLine, unlike str::lines, retains CR, LFCR and the synthetic final empty line.
        if key.text.get(offset..end) != Some(line.text())
            || key.text.get(end..ending_end) != Some(line.ending().as_str())
        {
            return Err(invalid(
                layer,
                "backend line bytes disagree with the source",
            ));
        }
        line_ranges.push(offset..end);
        offset = ending_end;
    }
    if offset != key.text.len() {
        return Err(invalid(layer, "backend omitted source line bytes"));
    }

    let mut glyphs = Vec::new();
    let mut bitmap_bytes = 0_usize;
    let mut bytes = std::mem::size_of::<TextLayoutSnapshot>();
    add_bytes(&mut bytes, key.text.len() + key.family.len())?;
    add_bytes(
        &mut bytes,
        line_ranges.capacity() * std::mem::size_of::<Range<usize>>(),
    )?;
    let mut swash = SwashCache::new();
    let mut canvas_line = None;
    for (run_index, run) in buffer.layout_runs().enumerate() {
        if key.single_line {
            if run_index != 0
                || !run.line_w.is_finite()
                || run.line_w < 0.0
                || !run.line_y.is_finite()
            {
                return Err(invalid(
                    layer,
                    "Canvas text requires one finite shaped line",
                ));
            }
            canvas_line = Some((f64::from(run.line_w), f64::from(run.line_y)));
        }
        let line = line_ranges
            .get(run.line_i)
            .ok_or_else(|| invalid(layer, "backend referenced an absent original line"))?;
        if key.text.get(line.clone()) != Some(run.text)
            || ![run.line_y, run.line_top, run.line_height, run.line_w]
                .iter()
                .all(|value| value.is_finite())
        {
            return Err(invalid(
                layer,
                "backend returned invalid line geometry or bytes",
            ));
        }
        for glyph in run.glyphs {
            if glyphs.len() >= MAX_TEXT_GLYPHS {
                return Err(RenderError::ResourceLimit(
                    "glyph count per shaped text layer",
                ));
            }
            if glyph.start >= glyph.end
                || glyph.end > run.text.len()
                || !run.text.is_char_boundary(glyph.start)
                || !run.text.is_char_boundary(glyph.end)
            {
                return Err(invalid(
                    layer,
                    format_args!(
                        "invalid/empty cluster on line {} at {}..{}",
                        run.line_i, glyph.start, glyph.end
                    ),
                ));
            }
            let span = line.start + glyph.start..line.start + glyph.end;
            if glyph.glyph_id == 0 {
                return Err(RenderError::MissingGlyph {
                    layer: layer.to_owned(),
                    line: run.line_i,
                    start: span.start,
                    end: span.end,
                });
            }
            if ![
                glyph.font_size,
                glyph.x,
                glyph.y,
                glyph.w,
                glyph.x_offset,
                glyph.y_offset,
            ]
            .iter()
            .all(|value| value.is_finite())
                || font_system.db().face(glyph.font_id).is_none()
            {
                return Err(invalid(
                    layer,
                    "backend returned invalid glyph geometry or face",
                ));
            }
            let physical = glyph.physical((0.0, 0.0), 1.0);
            let image = swash.get_image(font_system, physical.cache_key);
            let bitmap = if let Some(image) = image {
                if image.placement.width > 8190 || image.placement.height > 8190 {
                    return Err(RenderError::ResourceLimit("shaped glyph raster dimensions"));
                }
                let count = (image.placement.width as usize)
                    .checked_mul(image.placement.height as usize)
                    .ok_or(RenderError::ResourceLimit("shaped glyph dimensions"))?;
                let payload = count
                    .checked_mul(16)
                    .ok_or(RenderError::ResourceLimit("shaped glyph bitmap bytes"))?;
                bitmap_bytes = bitmap_bytes
                    .checked_add(payload)
                    .ok_or(RenderError::ResourceLimit("shaped glyph bitmap bytes"))?;
                if bitmap_bytes > MAX_TEXT_BITMAP_BYTES {
                    return Err(RenderError::ResourceLimit("shaped text bitmap bytes"));
                }
                add_bytes(&mut bytes, payload + std::mem::size_of::<GlyphBitmap>())?;
                if !matches!(image.content, SwashContent::Mask) || image.data.len() != count {
                    return Err(RenderError::UnsupportedGlyph(layer.to_owned()));
                }
                #[cfg(feature = "gpu")]
                if count > 0 {
                    // Reserve padded RGBA8 image copies before OnceLock uploads can allocate them.
                    let gpu_bytes = (image.placement.width as usize + 2)
                        .checked_mul(image.placement.height as usize + 2)
                        .and_then(|pixels| pixels.checked_mul(4))
                        .ok_or(RenderError::ResourceLimit("shaped GPU glyph bytes"))?;
                    add_bytes(&mut bytes, gpu_bytes)?;
                }
                Some(GlyphBitmap {
                    x: f64::from(physical.x) + f64::from(image.placement.left),
                    y: f64::from(physical.y) + f64::from(run.line_y)
                        - f64::from(image.placement.top),
                    width: image.placement.width,
                    height: image.placement.height,
                    pixels: image
                        .data
                        .iter()
                        .map(|alpha| [f32::from(*alpha) / 255.0; 4])
                        .collect(),
                    #[cfg(feature = "gpu")]
                    gpu_image: std::sync::OnceLock::new(),
                })
                .filter(|bitmap| bitmap.pixels.iter().any(|pixel| pixel[3] > 0.0))
            } else {
                let source = &key.text[span.clone()];
                // Spaces retain their advance and rank even though there is nothing to rasterize.
                if !source.chars().all(char::is_whitespace) && glyph.w != 0.0 {
                    return Err(RenderError::UnsupportedGlyph(layer.to_owned()));
                }
                None
            };
            add_bytes(&mut bytes, std::mem::size_of::<LayoutGlyph>())?;
            glyphs.push(LayoutGlyph {
                bitmap,
                cluster: usize::MAX,
                span,
                font_id: glyph.font_id,
                glyph_id: glyph.glyph_id,
                font_weight: glyph.font_weight,
                cache_flags: glyph.cache_key_flags,
                font_size: f64::from(glyph.font_size),
                position: [f64::from(glyph.x), f64::from(glyph.y)],
                offsets: [f64::from(glyph.x_offset), f64::from(glyph.y_offset)],
                advance: f64::from(glyph.w),
                bidi_level: glyph.level.number(),
                source_line: run.line_i,
                visual_run: run_index,
                baseline: f64::from(run.line_y),
                line_top: f64::from(run.line_top),
            });
            if swash.image_cache.len() > 1024 {
                swash = SwashCache::new();
            }
        }
    }
    let clusters = assemble_clusters(&mut glyphs, &mut bytes)?;
    // Account Vec reservation, not merely occupied slots, including all temporary retained metadata.
    add_bytes(
        &mut bytes,
        (glyphs.capacity() - glyphs.len()) * std::mem::size_of::<LayoutGlyph>(),
    )?;
    let mut result = TextLayoutSnapshot {
        identity: [0; 32],
        key: key.clone(),
        glyphs,
        clusters,
        line_ranges,
        // A missing run has no glyphs to paint, so its anchor does not affect pixels.
        canvas_line: if key.single_line {
            Some(canvas_line.unwrap_or((0.0, 0.0)))
        } else {
            None
        },
        canvas_rtl,
        canvas_metrics,
        bytes,
    };
    result.identity = layout_identity(&result);
    Ok(result)
}

fn layout_identity(layout: &TextLayoutSnapshot) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"immutable-shaped-layout-v7");
    // fontdb IDs are local to one database; bind layout identity to its exact scope as well.
    hash.update(&layout.key.scope);
    // Layout identity includes admitted shaping results and assets, never motion or cue clocks.
    fn field(hash: &mut blake3::Hasher, bytes: &[u8]) {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    field(&mut hash, layout.key.text.as_bytes());
    field(&mut hash, layout.key.family.as_bytes());
    hash.update(&layout.key.size.to_le_bytes());
    hash.update(&layout.key.max_width.to_le_bytes());
    if layout.key.single_line {
        // Keep all prior layout identities intact while distinguishing no-wrap shaping.
        hash.update(b"canvas-single-line-v1");
        if let Some((advance, baseline)) = layout.canvas_line {
            hash.update(&advance.to_le_bytes());
            hash.update(&baseline.to_le_bytes());
        }
        if let Some(direction) = layout.key.direction {
            // Preserve v29 identities while separating explicitly directed v30 shapes.
            hash.update(b"canvas-paragraph-direction-v1");
            hash.update(&[match direction {
                rve_scene::CanvasTextDirection::Ltr => 0,
                rve_scene::CanvasTextDirection::Rtl => 1,
            }]);
        }
        if let Some(metrics) = layout.canvas_metrics {
            hash.update(b"canvas-font-baselines-v1");
            for value in [
                metrics.top,
                metrics.hanging,
                metrics.middle,
                metrics.ideographic,
                metrics.bottom,
            ] {
                hash.update(&value.to_le_bytes());
            }
        }
    }
    hash.update(&(layout.line_ranges.len() as u64).to_le_bytes());
    for range in &layout.line_ranges {
        hash.update(&(range.start as u64).to_le_bytes());
        hash.update(&(range.end as u64).to_le_bytes());
    }
    hash.update(&(layout.glyphs.len() as u64).to_le_bytes());
    for glyph in &layout.glyphs {
        for value in [
            glyph.cluster,
            glyph.span.start,
            glyph.span.end,
            glyph.source_line,
            glyph.visual_run,
        ] {
            hash.update(&(value as u64).to_le_bytes());
        }
        // Private fontdb identity is scoped to the fixed explicit database, not an authoring ID.
        field(&mut hash, format!("{:?}", glyph.font_id).as_bytes());
        hash.update(&glyph.glyph_id.to_le_bytes());
        hash.update(&glyph.font_weight.0.to_le_bytes());
        hash.update(&glyph.cache_flags.bits().to_le_bytes());
        hash.update(&[glyph.bidi_level]);
        for value in [
            glyph.font_size,
            glyph.position[0],
            glyph.position[1],
            glyph.offsets[0],
            glyph.offsets[1],
            glyph.advance,
            glyph.baseline,
            glyph.line_top,
        ] {
            hash.update(&value.to_le_bytes());
        }
        match &glyph.bitmap {
            Some(bitmap) => {
                hash.update(&[1]);
                hash.update(&bitmap.x.to_le_bytes());
                hash.update(&bitmap.y.to_le_bytes());
                hash.update(&bitmap.width.to_le_bytes());
                hash.update(&bitmap.height.to_le_bytes());
                for pixel in &bitmap.pixels {
                    for channel in pixel {
                        hash.update(&channel.to_le_bytes());
                    }
                }
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    hash.update(&(layout.clusters.len() as u64).to_le_bytes());
    for cluster in &layout.clusters {
        hash.update(&(cluster.span.start as u64).to_le_bytes());
        hash.update(&(cluster.span.end as u64).to_le_bytes());
        hash.update(&(cluster.glyph_indices.len() as u64).to_le_bytes());
        for index in &cluster.glyph_indices {
            hash.update(&(*index as u64).to_le_bytes());
        }
        for value in [
            cluster.baseline_center[0],
            cluster.baseline_center[1],
            cluster.ink_center[0],
            cluster.ink_center[1],
            cluster.visual_y,
            cluster.visual_x,
        ] {
            hash.update(&value.to_le_bytes());
        }
        hash.update(&(cluster.visual_runs.len() as u64).to_le_bytes());
        for run in &cluster.visual_runs {
            hash.update(&(*run as u64).to_le_bytes());
        }
    }
    *hash.finalize().as_bytes()
}

fn assemble_clusters(
    glyphs: &mut [LayoutGlyph],
    bytes: &mut usize,
) -> Result<Vec<TextCluster>, RenderError> {
    let mut order: Vec<_> = (0..glyphs.len()).collect();
    order.sort_by_key(|index| (glyphs[*index].span.start, glyphs[*index].span.end, *index));
    let mut clusters: Vec<TextCluster> = Vec::new();
    for index in order {
        let glyph = &glyphs[index];
        let merge = clusters
            .last()
            .is_some_and(|cluster| glyph.span.start < cluster.span.end);
        if !merge {
            clusters.push(TextCluster {
                span: glyph.span.clone(),
                glyph_indices: Vec::new(),
                baseline_center: [0.0; 2],
                ink_center: [0.0; 2],
                visual_y: glyph.line_top,
                visual_x: glyph.position[0],
                visual_runs: Vec::new(),
            });
        }
        let cluster = clusters.last_mut().unwrap();
        cluster.span.end = cluster.span.end.max(glyph.span.end);
        cluster.glyph_indices.push(index);
    }
    for (cluster_index, cluster) in clusters.iter_mut().enumerate() {
        cluster.glyph_indices.sort_unstable();
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut baseline = f64::INFINITY;
        let mut ink = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for &index in &cluster.glyph_indices {
            let glyph = &mut glyphs[index];
            glyph.cluster = cluster_index;
            left = left.min(glyph.position[0].min(glyph.position[0] + glyph.advance));
            right = right.max(glyph.position[0].max(glyph.position[0] + glyph.advance));
            baseline = baseline.min(glyph.baseline);
            cluster.visual_y = cluster.visual_y.min(glyph.line_top);
            cluster.visual_runs.push(glyph.visual_run);
            if let Some(bitmap) = &glyph.bitmap
                && bitmap.width > 0
                && bitmap.height > 0
            {
                ink[0] = ink[0].min(bitmap.x);
                ink[1] = ink[1].min(bitmap.y);
                ink[2] = ink[2].max(bitmap.x + f64::from(bitmap.width));
                ink[3] = ink[3].max(bitmap.y + f64::from(bitmap.height));
            }
        }
        cluster.visual_runs.sort_unstable();
        cluster.visual_runs.dedup();
        cluster.visual_x = left;
        cluster.baseline_center = [(left + right) * 0.5, baseline];
        cluster.ink_center = if ink[0].is_finite() {
            [(ink[0] + ink[2]) * 0.5, (ink[1] + ink[3]) * 0.5]
        } else {
            cluster.baseline_center
        };
        add_bytes(
            bytes,
            cluster.glyph_indices.capacity() * std::mem::size_of::<usize>(),
        )?;
        add_bytes(
            bytes,
            cluster.visual_runs.capacity() * std::mem::size_of::<usize>(),
        )?;
    }
    add_bytes(
        bytes,
        clusters.capacity() * std::mem::size_of::<TextCluster>(),
    )?;
    Ok(clusters)
}

impl TextLayoutSnapshot {
    pub(super) fn validate_features(&self, layer: &Layer) -> Result<(), RenderError> {
        let rve_scene::Content::Text {
            text,
            size,
            max_width,
            ..
        } = &layer.content
        else {
            return Err(invalid(&layer.id, "features require text content"));
        };
        if text != &self.key.text
            || size.to_bits() != self.key.size
            || max_width.to_bits() != self.key.max_width
        {
            return Err(invalid(
                &layer.id,
                "layout snapshot does not match text inputs",
            ));
        }
        // One neutral cluster coverage group must preserve backend order before opacity is applied once.
        for cluster in &self.clusters {
            if cluster
                .glyph_indices
                .windows(2)
                .any(|pair| pair[1] != pair[0] + 1)
            {
                return Err(invalid(
                    &layer.id,
                    format_args!(
                        "cluster {}..{} interleaves another cluster in backend draw order",
                        cluster.span.start, cluster.span.end
                    ),
                ));
            }
        }
        if let Some(motion) = &layer.text_motion
            && !self.clusters.is_empty()
        {
            let rank = self.clusters.len().saturating_sub(1) as u128;
            let last_key = motion
                .tracks
                .iter()
                .filter_map(|track| track.keyframes.last())
                .map(|keyframe| keyframe.frame)
                .max()
                .unwrap_or(0);
            let end = u128::from(motion.start_frame)
                .checked_add(
                    rank.checked_mul(u128::from(motion.stagger_frames))
                        .ok_or(RenderError::ResourceLimit("shaped cluster schedule"))?,
                )
                .and_then(|start| start.checked_add(u128::from(last_key)))
                .ok_or(RenderError::ResourceLimit("shaped cluster schedule"))?;
            if end > u128::from(u64::MAX) {
                return Err(invalid(
                    &layer.id,
                    "text_motion cluster schedule exceeds u64 frame counters",
                ));
            }
        }
        if let Some(karaoke) = &layer.karaoke {
            for (binding_index, binding) in karaoke.bindings.iter().enumerate() {
                let start = binding.byte_start as usize;
                let end = binding.byte_end as usize;
                if start >= end || self.key.text.get(start..end).is_none() {
                    return Err(invalid(
                        &layer.id,
                        format_args!(
                            "karaoke.bindings[{binding_index}] has invalid UTF-8 byte boundaries"
                        ),
                    ));
                }
                // Sorted disjoint clusters permit logarithmic boundary checks even for many bindings.
                let first = self
                    .clusters
                    .partition_point(|cluster| cluster.span.end <= start);
                let last = self
                    .clusters
                    .partition_point(|cluster| cluster.span.start < end);
                let partial = if first < last {
                    let first_cluster = &self.clusters[first];
                    let last_cluster = &self.clusters[last - 1];
                    if start > first_cluster.span.start {
                        Some(first_cluster)
                    } else if end < last_cluster.span.end {
                        Some(last_cluster)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(cluster) = partial {
                    return Err(invalid(
                        &layer.id,
                        format_args!(
                            "karaoke.bindings[{binding_index}] partially selects shaped cluster {}..{}",
                            cluster.span.start, cluster.span.end
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "text_layout_tests.rs"]
mod tests;
