//! Native Canvas-style single-line text anchoring for Scene29 and Scene30.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Align the shaped line physically or relative to its paragraph direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextAlign {
    Left,
    Center,
    Right,
    Start,
    End,
}

/// Explicit base direction for Canvas text; None retains the legacy shaper behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextDirection {
    Ltr,
    Rtl,
}

/// Vertical Canvas anchor selected in layer coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTextBaseline {
    Top,
    Hanging,
    Middle,
    #[default]
    Alphabetic,
    Ideographic,
    Bottom,
}

impl CanvasTextBaseline {
    pub fn is_alphabetic(&self) -> bool {
        *self == Self::Alphabetic
    }
}

/// Single-line text anchored at the selected baseline in layer coordinates.
///
/// A maximum width condenses the glyphs horizontally without wrapping. The
/// omitted direction and alphabetic baseline preserve the Scene29 contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasTextLayout {
    /// Horizontal anchor for the shaped line.
    pub alignment: CanvasTextAlign,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Maximum line width in local pixels; longer lines are condensed.
    pub max_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional paragraph base direction.
    pub direction: Option<CanvasTextDirection>,
    #[serde(default, skip_serializing_if = "CanvasTextBaseline::is_alphabetic")]
    /// Vertical text baseline at the layer origin.
    pub baseline: CanvasTextBaseline,
}
