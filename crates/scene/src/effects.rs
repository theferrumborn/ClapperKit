//! Strict scene data for audited effects; shader programs never cross this wire boundary.
use crate::{ValidationError, Validator, gaussian_filter_work, valid_color, valid_id};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn hold_one() -> u64 {
    1
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectClock {
    #[default]
    Owner,
    Layer,
}
impl EffectClock {
    pub fn tick_sample(
        self,
        owner: crate::FrameSample,
        layer: crate::FrameSample,
        hold_frames: u64,
    ) -> u64 {
        // Version-one shader fields deliberately hold their exact integer phase between ticks.
        self.tick(owner.floor(), layer.floor(), hold_frames)
    }
    pub fn tick(self, owner: u64, layer: u64, hold_frames: u64) -> u64 {
        // Integer division retains all clock bits above the f64 exact-integer boundary.
        (match self {
            Self::Owner => owner,
            Self::Layer => layer,
        }) / hold_frames.max(1)
    }
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleEdge {
    #[default]
    Transparent,
    Clamp,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DisplacementConfig {
    /// Maximum horizontal and vertical displacement in pixels.
    pub amplitude_px: [f64; 2],
    #[schemars(range(min = 1, max = 4096))]
    /// Displacement noise cell size in pixels.
    pub cell_size_px: f64,
    #[serde(default)]
    /// Seed for deterministic displacement noise.
    pub seed: u64,
    #[serde(default = "hold_one")]
    #[schemars(range(min = 1))]
    /// Number of frames each noise pattern is held.
    pub hold_frames: u64,
    #[serde(default)]
    /// Owner or layer clock used by the effect.
    pub clock: EffectClock,
    #[serde(default)]
    /// Sampling behavior outside the source bounds.
    pub edge: SampleEdge,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackdropGlass {
    #[schemars(range(min = 0, max = 64))]
    /// Backdrop blur standard deviation in output pixels.
    pub sigma: f64,
    /// Straight-alpha encoded-sRGB glass tint.
    pub tint: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional displacement used to refract the backdrop.
    pub refraction: Option<DisplacementConfig>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional output dithering.
    pub dither: Option<OutputDither>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional temporal sampling configuration.
    pub temporal: Option<crate::TemporalOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional strict-palette output canvas.
    pub pixel_canvas: Option<crate::PixelCanvas>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutputDither {
    OrderedBayer8 {},
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    PixelGrid {
        /// Cell width and height in output pixels.
        cell_px: [u16; 2],
        #[serde(default)]
        /// Grid cell's top-left corner in the owning canvas, modulo cell size.
        origin_px: [i32; 2],
        #[serde(default)]
        /// Sampling behavior outside source bounds.
        edge: SampleEdge,
    },
    PaletteQuantize {
        /// Palette used to quantize output colours.
        palette: crate::Palette,
        #[serde(default)]
        /// Output alpha handling.
        alpha: crate::PaletteAlpha,
    },
    AlphaOutline {
        #[schemars(range(min = 0, max = 32))]
        /// Outline sampling radius in output pixels.
        radius_px: u8,
        #[serde(default = "crate::pixel::half")]
        /// Alpha threshold defining the source silhouette.
        threshold: f32,
        /// Straight-alpha encoded-sRGB outline colour.
        color: [f32; 4],
        #[serde(default)]
        /// Draw the outline inside, outside or on both sides.
        placement: crate::OutlinePlacement,
    },
    Blur {
        #[schemars(range(min = 0, max = 64))]
        /// Gaussian blur standard deviation in output pixels.
        sigma: f64,
    },
    Glow {
        #[schemars(range(min = 0, max = 64))]
        /// Glow blur standard deviation in output pixels.
        sigma: f64,
        /// Straight-alpha encoded-sRGB glow colour.
        color: [f32; 4],
        #[serde(default = "crate::one")]
        #[schemars(range(min = 0, max = 16))]
        /// Glow intensity multiplier.
        intensity: f64,
    },
    DropShadow {
        /// Shadow displacement [x, y] in output pixels.
        offset: [f64; 2],
        #[schemars(range(min = 0, max = 64))]
        /// Shadow blur standard deviation in output pixels.
        sigma: f64,
        /// Straight-alpha encoded-sRGB shadow colour.
        color: [f32; 4],
    },
    Bloom {
        #[schemars(range(min = 0, max = 1))]
        /// Brightness threshold for bloom extraction.
        threshold: f64,
        #[schemars(range(min = 0, max = 1))]
        /// Soft transition width around the bloom threshold.
        knee: f64,
        #[schemars(range(min = 0, max = 64))]
        /// Bloom blur standard deviation in output pixels.
        sigma: f64,
        #[schemars(range(min = 0, max = 16))]
        /// Bloom intensity multiplier.
        intensity: f64,
    },
    Grain {
        #[schemars(range(min = 0, max = 1))]
        /// Grain strength from zero to one.
        amount: f64,
        #[serde(default)]
        /// Seed for deterministic grain.
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        /// Number of frames to hold each grain pattern.
        hold_frames: u64,
        #[serde(default)]
        /// Owner or layer clock used by the effect.
        clock: EffectClock,
        #[serde(default)]
        /// Use independent grain per colour channel.
        chromatic: bool,
    },
    Displacement {
        /// Maximum [x, y] displacement in output pixels.
        amplitude_px: [f64; 2],
        #[schemars(range(min = 1, max = 4096))]
        /// Displacement noise cell size in output pixels.
        cell_size_px: f64,
        #[serde(default)]
        /// Seed for deterministic displacement.
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        /// Number of frames to hold each displacement pattern.
        hold_frames: u64,
        #[serde(default)]
        /// Owner or layer clock used by the effect.
        clock: EffectClock,
        #[serde(default)]
        /// Sampling behavior outside source bounds.
        edge: SampleEdge,
    },
    Kernel {
        /// Installed kernel identifier.
        kernel: String,
        #[schemars(length(max = 16))]
        /// Numeric parameters accepted by the installed kernel.
        parameters: Vec<f32>,
        #[serde(default)]
        /// Seed supplied to the kernel.
        seed: u64,
        #[serde(default = "hold_one")]
        #[schemars(range(min = 1))]
        /// Number of frames to hold each kernel time value.
        hold_frames: u64,
        #[serde(default)]
        /// Owner or layer clock used by the kernel.
        clock: EffectClock,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KernelParamSpec {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub integer: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KernelSpec {
    pub id: String,
    pub version: String,
    pub cpu_version: String,
    pub parameters: Vec<KernelParamSpec>,
    pub work_per_pixel: u32,
    pub time_dependent: bool,
}
fn work_error() -> ValidationError {
    ValidationError {
        path: "effects".into(),
        message: "invalid or overflowing effect work".into(),
    }
}
impl Effect {
    pub fn tick_sample(&self, owner: crate::FrameSample, layer: crate::FrameSample) -> Option<u64> {
        self.tick(owner.floor(), layer.floor())
    }
    pub fn requires_v9(&self) -> bool {
        matches!(
            self,
            Self::DropShadow { .. }
                | Self::Bloom { .. }
                | Self::Grain { .. }
                | Self::Displacement { .. }
                | Self::Kernel { .. }
        )
    }
    pub fn requires_v12(&self) -> bool {
        matches!(
            self,
            Self::PixelGrid { .. } | Self::PaletteQuantize { .. } | Self::AlphaOutline { .. }
        )
    }
    pub fn effect_clock(&self) -> Option<EffectClock> {
        match self {
            Self::Grain { clock, .. }
            | Self::Displacement { clock, .. }
            | Self::Kernel { clock, .. } => Some(*clock),
            _ => None,
        }
    }
    pub fn tick(&self, owner: u64, layer: u64) -> Option<u64> {
        match self {
            Self::Grain {
                clock, hold_frames, ..
            }
            | Self::Displacement {
                clock, hold_frames, ..
            }
            | Self::Kernel {
                clock, hold_frames, ..
            } => Some(clock.tick(owner, layer, *hold_frames)),
            _ => None,
        }
    }
    pub fn work(&self, width: u32, height: u32) -> Result<u64, ValidationError> {
        let p = u64::from(width)
            .checked_mul(u64::from(height))
            .filter(|_| width > 0 && height > 0)
            .ok_or_else(work_error)?;
        // Legacy Gaussian identities deliberately retain their original numerical admission cost.
        let (sigma, multiplier) = match self {
            Self::PixelGrid { cell_px, .. } => {
                if cell_px.iter().any(|cell| !(1..=4096).contains(cell)) {
                    return Err(work_error());
                }
                (None, if *cell_px == [1, 1] { 0 } else { 2 })
            }
            Self::PaletteQuantize { palette, .. } => {
                if !(1..=256).contains(&palette.colors.len()) {
                    return Err(work_error());
                }
                (None, palette.colors.len() as u64 + 32)
            }
            Self::AlphaOutline {
                radius_px, color, ..
            } => {
                if *radius_px > 32 {
                    return Err(work_error());
                }
                (
                    None,
                    if *radius_px == 0 || color[3] == 0.0 {
                        0
                    } else {
                        crate::outline_disk_taps(*radius_px) + 12
                    },
                )
            }
            Self::Blur { sigma } | Self::Glow { sigma, .. } => (Some(*sigma), 0),
            Self::DropShadow { color, .. } if color[3] == 0.0 => (None, 0),
            Self::DropShadow { sigma, .. } => (Some(*sigma), if *sigma == 0.0 { 6 } else { 5 }),
            Self::Bloom { intensity, .. } if *intensity == 0.0 => (None, 0),
            Self::Bloom { sigma, .. } => (Some(*sigma), 2),
            Self::Grain {
                amount, chromatic, ..
            } => (
                None,
                if *amount == 0.0 {
                    0
                } else if *chromatic {
                    3
                } else {
                    1
                },
            ),
            Self::Displacement { amplitude_px, .. } => {
                (None, if *amplitude_px == [0.0, 0.0] { 0 } else { 13 })
            }
            Self::Kernel { .. } => (None, 64),
        };
        let gaussian = sigma
            .map_or(Some(0), |sigma| gaussian_filter_work(width, height, sigma))
            .ok_or_else(work_error)?;
        p.checked_mul(multiplier)
            .and_then(|work| work.checked_add(gaussian))
            .ok_or_else(work_error)
    }
}
impl BackdropGlass {
    pub fn work(&self, width: u32, height: u32) -> Result<u64, ValidationError> {
        gaussian_filter_work(width, height, self.sigma)
            .and_then(|work| {
                u64::from(width)
                    .checked_mul(u64::from(height))?
                    .checked_mul(15)?
                    .checked_add(work)
            })
            .ok_or_else(work_error)
    }
}
impl Validator<'_> {
    fn effect_range(&mut self, value: f64, low: f64, high: f64, path: &str) {
        if !value.is_finite() || !(low..=high).contains(&value) {
            self.fail(path, format!("value must be finite and in [{low},{high}]"));
        }
    }
    fn displacement(&mut self, amplitude: [f64; 2], cell: f64, hold: u64, path: &str) {
        for (index, value) in amplitude.into_iter().enumerate() {
            self.effect_range(
                value,
                -4096.0,
                4096.0,
                &format!("{path}.amplitude_px[{index}]"),
            );
        }
        self.effect_range(cell, 1.0, 4096.0, &format!("{path}.cell_size_px"));
        if hold == 0 {
            self.fail(
                format!("{path}.hold_frames"),
                "hold_frames must be positive",
            );
        }
    }
    pub(crate) fn backdrop(&mut self, backdrop: &BackdropGlass, path: &str) {
        self.effect_range(backdrop.sigma, 0.0, 64.0, &format!("{path}.sigma"));
        if !valid_color(&backdrop.tint) {
            self.fail(
                format!("{path}.tint"),
                "RGBA channels must be finite and in [0,1]",
            );
        }
        if let Some(config) = &backdrop.refraction {
            self.displacement(
                config.amplitude_px,
                config.cell_size_px,
                config.hold_frames,
                &format!("{path}.refraction"),
            );
        }
    }
    pub(crate) fn effect(&mut self, effect: &Effect, path: &str) {
        match effect {
            Effect::PixelGrid { cell_px, .. } => {
                self.pixel_cells(*cell_px, &format!("{path}.cell_px"))
            }
            Effect::PaletteQuantize { palette, alpha } => {
                self.errors
                    .extend(palette.validation_errors(true, &format!("{path}.palette")));
                if let crate::PaletteAlpha::Binary { threshold } = alpha {
                    self.positive_threshold(*threshold, &format!("{path}.alpha.threshold"));
                }
            }
            Effect::AlphaOutline {
                radius_px,
                threshold,
                color,
                ..
            } => {
                if *radius_px > 32 {
                    self.fail(
                        format!("{path}.radius_px"),
                        "outline radius must be in 0..=32",
                    );
                }
                self.positive_threshold(*threshold, &format!("{path}.threshold"));
                if !valid_color(color) {
                    self.fail(
                        format!("{path}.color"),
                        "RGBA channels must be finite and in [0,1]",
                    );
                }
            }
            Effect::Blur { sigma } => {
                self.effect_range(*sigma, 0.0, 64.0, &format!("{path}.sigma"))
            }
            Effect::Glow {
                sigma,
                color,
                intensity,
            } => {
                self.effect_range(*sigma, 0.0, 64.0, &format!("{path}.sigma"));
                self.effect_range(*intensity, 0.0, 16.0, &format!("{path}.intensity"));
                if !valid_color(color) {
                    self.fail(
                        format!("{path}.color"),
                        "RGBA channels must be finite and in [0,1]",
                    );
                }
            }
            Effect::DropShadow {
                offset,
                sigma,
                color,
            } => {
                self.effect_range(*sigma, 0.0, 64.0, &format!("{path}.sigma"));
                for (index, value) in offset.iter().enumerate() {
                    self.effect_range(*value, -4096.0, 4096.0, &format!("{path}.offset[{index}]"));
                }
                if !valid_color(color) {
                    self.fail(
                        format!("{path}.color"),
                        "RGBA channels must be finite and in [0,1]",
                    );
                }
            }
            Effect::Bloom {
                threshold,
                knee,
                sigma,
                intensity,
            } => {
                self.effect_range(*threshold, 0.0, 1.0, &format!("{path}.threshold"));
                self.effect_range(*knee, 0.0, 1.0, &format!("{path}.knee"));
                self.effect_range(*sigma, 0.0, 64.0, &format!("{path}.sigma"));
                self.effect_range(*intensity, 0.0, 16.0, &format!("{path}.intensity"));
            }
            Effect::Grain {
                amount,
                hold_frames,
                ..
            } => {
                self.effect_range(*amount, 0.0, 1.0, &format!("{path}.amount"));
                if *hold_frames == 0 {
                    self.fail(
                        format!("{path}.hold_frames"),
                        "hold_frames must be positive",
                    );
                }
            }
            Effect::Displacement {
                amplitude_px,
                cell_size_px,
                hold_frames,
                ..
            } => self.displacement(*amplitude_px, *cell_size_px, *hold_frames, path),
            Effect::Kernel {
                kernel,
                parameters,
                hold_frames,
                ..
            } => {
                if !valid_id(kernel) {
                    self.fail(format!("{path}.kernel"), "invalid stable kernel ID");
                }
                if parameters.len() > 16
                    || parameters
                        .iter()
                        .any(|value| !value.is_finite() || value.abs() > 1_000_000.0)
                {
                    self.fail(
                        format!("{path}.parameters"),
                        "kernel requires at most 16 finite parameters within +/-1000000",
                    );
                }
                if *hold_frames == 0 {
                    self.fail(
                        format!("{path}.hold_frames"),
                        "hold_frames must be positive",
                    );
                }
            }
        }
    }
}
