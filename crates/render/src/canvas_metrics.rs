//! Canvas baseline positions from the selected font and its OpenType BASE table.

use crate::{RenderError, TextKey};
use cosmic_text::{Attrs, Family, FontSystem, fontdb, skrifa};
use skrifa::raw::{
    TableProvider,
    tables::{
        base::BaseCoord,
        layout::{DeltaFormat, DeviceOrVariationIndex},
    },
};
use skrifa::{MetadataProvider, Tag};

#[derive(Clone, Copy)]
pub(super) struct CanvasFontMetrics {
    pub top: f64,
    pub hanging: f64,
    pub middle: f64,
    pub ideographic: f64,
    pub bottom: f64,
}

fn invalid(detail: impl std::fmt::Display) -> RenderError {
    RenderError::Validation(format!("Canvas font baseline: {detail}"))
}

/// Read the default-script BASE coordinate, including its variation/device delta.
fn base_coordinate(
    font: &skrifa::FontRef<'_>,
    baseline: Tag,
    size: f64,
    units: f64,
    weight: u16,
) -> Result<Option<f64>, RenderError> {
    if font.table_data(Tag::new(b"BASE")).is_none() {
        return Ok(None);
    }
    let base = font.base().map_err(invalid)?;
    let Some(axis) = base.horiz_axis().transpose().map_err(invalid)? else {
        return Ok(None);
    };
    let Some(tags) = axis.base_tag_list().transpose().map_err(invalid)? else {
        return Ok(None);
    };
    if tags.baseline_tags().len() > 4096 {
        return Err(RenderError::ResourceLimit("Canvas BASE baseline tags"));
    }
    let Some(index) = tags
        .baseline_tags()
        .iter()
        .position(|tag| tag.get() == baseline)
    else {
        return Ok(None);
    };
    let scripts = axis.base_script_list().map_err(invalid)?;
    if scripts.base_script_records().len() > 4096 {
        return Err(RenderError::ResourceLimit("Canvas BASE scripts"));
    }
    let Some(record) = scripts
        .base_script_records()
        .iter()
        .find(|record| record.base_script_tag() == Tag::new(b"DFLT"))
    else {
        return Ok(None);
    };
    let script = record.base_script(scripts.offset_data()).map_err(invalid)?;
    let Some(values) = script.base_values().transpose().map_err(invalid)? else {
        return Ok(None);
    };
    let coord = values.base_coords().get(index).map_err(invalid)?;
    let mut value = f64::from(coord.coordinate()) * size / units;
    if let BaseCoord::Format3(format) = coord
        && let Some(device) = format.device().transpose().map_err(invalid)?
    {
        match device {
            DeviceOrVariationIndex::VariationIndex(index) => {
                let store = base
                    .item_var_store()
                    .transpose()
                    .map_err(invalid)?
                    .ok_or_else(|| invalid("variation index has no BASE variation store"))?;
                let location = font
                    .axes()
                    .location([(Tag::new(b"wght"), f32::from(weight))]);
                let delta = store
                    .compute_delta(index.into(), location.coords())
                    .map_err(invalid)?;
                value += f64::from(delta) * size / units;
            }
            DeviceOrVariationIndex::Device(device) => {
                let first = u32::from(device.start_size());
                let last = u32::from(device.end_size());
                if first > last {
                    return Err(invalid("invalid BASE device size interval"));
                }
                let ppem = size.round() as u32;
                if (first..=last).contains(&ppem) {
                    let bits = match device.delta_format() {
                        DeltaFormat::Local2BitDeltas => 2u32,
                        DeltaFormat::Local4BitDeltas => 4u32,
                        DeltaFormat::Local8BitDeltas => 8u32,
                        _ => return Err(invalid("invalid BASE device delta format")),
                    };
                    let per_word = 16 / bits;
                    let slot = ppem - first;
                    let packed = device
                        .delta_value()
                        .get((slot / per_word) as usize)
                        .ok_or_else(|| invalid("truncated BASE device delta"))?
                        .get();
                    let shift = 16 - bits * (slot % per_word + 1);
                    let raw = ((u32::from(packed) >> shift) & ((1 << bits) - 1)) as i32;
                    let sign = 1i32 << (bits - 1);
                    value += f64::from((raw ^ sign) - sign);
                }
            }
        }
    }
    if !value.is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(Some(value))
}

pub(super) fn canvas_font_metrics(
    fonts: &mut FontSystem,
    key: &TextKey,
) -> Result<CanvasFontMetrics, RenderError> {
    let attrs = Attrs::new().family(Family::Name(&key.family));
    let families = [attrs.family];
    let query = fontdb::Query {
        families: &families,
        weight: attrs.weight,
        stretch: attrs.stretch,
        style: attrs.style,
    };
    let id = fonts
        .db()
        .query(&query)
        .ok_or_else(|| RenderError::MissingFont(key.family.clone()))?;
    let index = fonts
        .db()
        .face(id)
        .ok_or_else(|| RenderError::MissingFont(key.family.clone()))?
        .index;
    let font = fonts
        .get_font(id, attrs.weight)
        .ok_or_else(|| RenderError::MissingFont(key.family.clone()))?;
    let source = skrifa::FontRef::from_index(font.data(), index).map_err(invalid)?;
    let metrics = font.metrics();
    let units = f64::from(metrics.units_per_em);
    let size = f64::from_bits(key.size);
    if units <= 0.0 || !size.is_finite() || size <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    let ascent = f64::from(metrics.ascent);
    let descent = -f64::from(metrics.descent);
    let typo = source
        .os2()
        .ok()
        .map(|os2| {
            (
                f64::from(os2.s_typo_ascender()),
                -f64::from(os2.s_typo_descender()),
            )
        })
        .filter(|(a, d)| *a > 0.0 && *d >= 0.0 && (*a + *d) > 0.0)
        .unwrap_or((ascent, descent));
    if !ascent.is_finite()
        || !descent.is_finite()
        || typo.0 < 0.0
        || typo.1 < 0.0
        || typo.0 + typo.1 <= 0.0
    {
        return Err(invalid("font has no usable vertical metrics"));
    }
    // Normalize typo metrics to one em as used for Canvas em-over/under baselines.
    let top = size * typo.0 / (typo.0 + typo.1);
    let bottom = -(size - top);
    let ascent_px = ascent * size / units;
    let descent_px = descent * size / units;
    // Chromium's fallback for a missing OpenType hanging baseline is 80% of font ascent.
    let hanging = base_coordinate(&source, Tag::new(b"hang"), size, units, attrs.weight.0)?
        .unwrap_or(ascent_px * 0.8);
    let ideographic = base_coordinate(&source, Tag::new(b"ideo"), size, units, attrs.weight.0)?
        .unwrap_or(-descent_px);
    Ok(CanvasFontMetrics {
        top,
        hanging,
        middle: (top + bottom) / 2.0,
        ideographic,
        bottom,
    })
}
