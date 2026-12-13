//! Isolated, bounded SVG parsing for editable vector import.
//!
//! This exposes the same validated tree used by raster SVG handling without
//! allocating an output image or resolving external resources.

use super::{SvgError, SvgLimits, checked_svg_document, isolated_svg_options};
pub use resvg::{tiny_skia, usvg};

/// Parse a checked SVG into a normalized tree for a native vector adapter.
pub fn parse(data: &[u8], limits: &SvgLimits) -> Result<usvg::Tree, SvgError> {
    let document = checked_svg_document(data, limits)?;
    for node in document.descendants().filter(|node| node.is_element()) {
        // usvg does not carry these source choices through to the native layer.
        if let Some(value) = node.attribute("color-interpolation")
            && !matches!(value.trim(), "auto" | "sRGB" | "inherit")
        {
            return Err(SvgError::Unsupported(format!(
                "editable SVG color-interpolation: {value}"
            )));
        }
        if let Some(value) = node.attribute("shape-rendering")
            && !matches!(value.trim(), "auto" | "inherit")
        {
            return Err(SvgError::Unsupported(format!(
                "editable SVG shape-rendering: {value}"
            )));
        }
    }
    usvg::Tree::from_xmltree(&document, &isolated_svg_options())
        .map_err(|error| SvgError::Invalid(error.to_string()))
}
