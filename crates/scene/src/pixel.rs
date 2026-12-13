//! Typed sampling, palette and owner-final pixel contracts.

use crate::{Content, EffectClock, FrameRate, Layer, ValidationError, Validator};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterFilter {
    #[default]
    Bilinear,
    Nearest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplingModifiers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Sampling filter for the layer source.
    pub source: Option<RasterFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Sampling filter for the layer mask.
    pub mask: Option<RasterFilter>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CycleDirection {
    #[default]
    Forward,
    Reverse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaletteCycle {
    /// First palette entry in the cycled range.
    pub start: u16,
    #[schemars(range(min = 2, max = 256))]
    /// Number of palette entries in the cycled range.
    pub length: u16,
    /// Palette-entry shift rate as a rational number of steps per second.
    pub rate_hz: FrameRate,
    #[serde(default)]
    /// Initial entry offset within the cycle.
    pub phase_offset: u16,
    #[serde(default)]
    /// Direction in which palette entries rotate.
    pub direction: CycleDirection,
    #[serde(default)]
    /// Owner or layer clock used for cycling.
    pub clock: EffectClock,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    #[schemars(length(min = 1, max = 256))]
    /// Palette entries as encoded-sRGB RGBA8 values.
    pub colors: Vec<[u8; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional rotation of a contiguous palette range.
    pub cycle: Option<PaletteCycle>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PaletteAlpha {
    #[default]
    Preserve,
    Binary {
        /// Alpha threshold separating transparent and opaque output.
        threshold: f32,
    },
}

// Tagged unit variants otherwise discard unknown fields despite deny_unknown_fields.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum StrictPaletteAlpha {
    Preserve {},
    Binary { threshold: f32 },
}

impl<'de> Deserialize<'de> for PaletteAlpha {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match StrictPaletteAlpha::deserialize(deserializer)? {
            StrictPaletteAlpha::Preserve {} => Self::Preserve,
            StrictPaletteAlpha::Binary { threshold } => Self::Binary { threshold },
        })
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutlinePlacement {
    #[default]
    Outside,
    Inside,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum IndexedPalette {
    Embedded {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        /// Optional cycling of the embedded PNG palette.
        cycle: Option<PaletteCycle>,
    },
    Override {
        /// Palette replacing the PNG palette.
        palette: Palette,
    },
}

impl Default for IndexedPalette {
    fn default() -> Self {
        Self::Embedded { cycle: None }
    }
}

pub(crate) fn half() -> f32 {
    0.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PixelCanvas {
    /// Pixel cell width and height in output pixels.
    pub cell_px: [u16; 2],
    /// Output palette.
    pub palette: Palette,
    #[serde(default = "half")]
    /// Alpha threshold for binary output coverage.
    pub alpha_threshold: f32,
}

impl PaletteCycle {
    pub fn validation_errors(&self, palette_len: usize, path: &str) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: &str| {
            errors.push(ValidationError {
                path: format!("{path}.{field}"),
                message: message.into(),
            });
        };
        if !(2..=256).contains(&self.length)
            || usize::from(self.start) + usize::from(self.length) > palette_len
        {
            fail(
                "length",
                "cycle needs 2..=256 entries within the bound palette",
            );
        }
        if self.phase_offset >= self.length {
            fail(
                "phase_offset",
                "cycle phase_offset must be less than length",
            );
        }
        if self.rate_hz.validate().is_err() {
            fail(
                "rate_hz",
                "cycle rate must have positive numerator and denominator",
            );
        }
        errors
    }
}

impl Palette {
    pub fn validation_errors(&self, opaque: bool, path: &str) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        if !(1..=256).contains(&self.colors.len()) {
            errors.push(ValidationError {
                path: format!("{path}.colors"),
                message: "palette requires 1..=256 declared RGBA8 entries".into(),
            });
        }
        // Cardinality is checked before any per-entry walk, including direct Rust values.
        if self.colors.len() <= 256 && opaque && self.colors.iter().any(|color| color[3] != 255) {
            errors.push(ValidationError {
                path: format!("{path}.colors"),
                message: "quantization palettes require opaque entries".into(),
            });
        }
        if let Some(cycle) = &self.cycle {
            errors.extend(cycle.validation_errors(self.colors.len(), &format!("{path}.cycle")));
        }
        errors
    }
}

impl PixelCanvas {
    pub fn work(&self, width: u32, height: u32) -> Result<u64, ValidationError> {
        if width == 0
            || height == 0
            || self.cell_px.iter().any(|cell| !(1..=4096).contains(cell))
            || !(1..=256).contains(&self.palette.colors.len())
        {
            return Err(ValidationError { path: "pixel_canvas".into(), message: "pixel work requires positive dimensions, valid cells and 1..=256 palette entries".into() });
        }
        // Owner-final quantization is mandatory; reserve snapshot plus selection even for unit cells.
        // The fused root resolve may use less work than this shared conservative owner bound.
        let grid = 2_u64;
        u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(self.palette.colors.len() as u64 + 32 + grid))
            .ok_or_else(|| ValidationError {
                path: "pixel_canvas".into(),
                message: "owner-final pixel work overflow".into(),
            })
    }
}

pub(crate) fn raster_content(content: &Content) -> bool {
    matches!(
        content,
        Content::Image { .. }
            | Content::ImageRegion { .. }
            | Content::Svg { .. }
            | Content::IndexedImage { .. }
            | Content::Composition { .. }
    )
}

pub(crate) fn indexed_paint_work(layer: &crate::Layer, width: u32, height: u32) -> u128 {
    let visits = |content: &Content, filter: Option<RasterFilter>| {
        if matches!(content, Content::IndexedImage { .. }) {
            if filter == Some(RasterFilter::Bilinear) {
                4u128
            } else {
                1u128
            }
        } else {
            0
        }
    };
    // Native indices and palette entries are read once per nearest texel, four times for bilinear.
    // Source and independently placed mask spend from the same instance/exposure-wide work ceiling.
    let source = visits(
        &layer.content,
        layer.sampling.as_ref().and_then(|sampling| sampling.source),
    );
    let mask = layer.mask.as_ref().map_or(0, |mask| {
        visits(
            &mask.content,
            layer.sampling.as_ref().and_then(|sampling| sampling.mask),
        )
    });
    u128::from(width) * u128::from(height) * (source + mask)
}

impl Validator<'_> {
    pub(crate) fn positive_threshold(&mut self, value: f32, path: &str) {
        if !value.is_finite() || value <= 0.0 || value > 1.0 {
            self.fail(path, "threshold must be finite and in (0,1]");
        }
    }

    pub(crate) fn pixel_cells(&mut self, cell: [u16; 2], path: &str) {
        if cell.iter().any(|value| !(1..=4096).contains(value)) {
            self.fail(path, "pixel cells must each be in 1..=4096");
        }
    }

    pub(crate) fn sampling(&mut self, layer: &Layer, path: &str) {
        let Some(sampling) = &layer.sampling else {
            return;
        };
        if sampling.source.is_none() && sampling.mask.is_none() {
            self.fail(path, "sampling modifiers must select a source or mask role");
        }
        if sampling.source.is_some() && !raster_content(&layer.content) {
            self.fail(
                format!("{path}.source"),
                "source sampling requires raster content",
            );
        }
        if sampling.mask.is_some()
            && !layer
                .mask
                .as_ref()
                .is_some_and(|mask| raster_content(&mask.content))
        {
            self.fail(
                format!("{path}.mask"),
                "mask sampling requires raster mask content",
            );
        }
    }

    pub(crate) fn pixel_canvas(
        &mut self,
        canvas: &PixelCanvas,
        width: u32,
        height: u32,
        path: &str,
    ) {
        self.pixel_cells(canvas.cell_px, &format!("{path}.cell_px"));
        for (extent, cell) in [width, height].into_iter().zip(canvas.cell_px) {
            if cell != 0 && extent % u32::from(cell) != 0 {
                self.fail(
                    format!("{path}.cell_px"),
                    "pixel cells must divide owner dimensions exactly",
                );
            }
        }
        self.positive_threshold(canvas.alpha_threshold, &format!("{path}.alpha_threshold"));
        self.errors.extend(
            canvas
                .palette
                .validation_errors(true, &format!("{path}.palette")),
        );
        if canvas
            .palette
            .cycle
            .as_ref()
            .is_some_and(|cycle| cycle.clock != EffectClock::Owner)
        {
            self.fail(
                format!("{path}.palette.cycle.clock"),
                "owner-final palette cycles require owner clock",
            );
        }
    }
}

// The exact disk cost counts its actual integer sites, never a square approximation.
pub fn outline_disk_taps(radius: u8) -> u64 {
    let r = i32::from(radius);
    (-r..=r)
        .map(|y| (-r..=r).filter(|x| x * x + y * y <= r * r).count() as u64)
        .sum()
}
