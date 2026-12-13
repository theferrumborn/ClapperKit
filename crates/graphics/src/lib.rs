//! Bounded static SVG/PNG images and explicit project-file reads; image parsers resolve no files or networks.

// Cache consumers need the actual dependency sources, including local path overrides.
#[doc(hidden)]
pub mod fingerprint_sources;

use resvg::{tiny_skia, usvg};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use usvg::roxmltree;

mod assets;
pub mod canvas;
mod png_assets;
pub mod vector;
// Editable import shares SVG admission without allocating a raster surface.
pub mod svg_editable;
pub use assets::{AssetError, open_project_asset, read_project_asset, resolve_project_asset};
pub use png_assets::{
    IndexedRasterImage, PngLimits, decode_indexed_png, rasterize_png, rasterize_png_data,
};

pub const MAX_SVG_INPUT_BYTES: usize = 4 * 1_048_576;
pub const MAX_PNG_INPUT_BYTES: usize = 32 * 1_048_576;

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
// These are explicit raw-XML capacity budgets, not estimates of the complete parser heap.
const XML_ATTRIBUTE_HINTS_PER_NODE: u64 = 64;

#[derive(Debug, Clone)]
pub struct SvgLimits {
    pub max_input_bytes: usize,
    // Also bounds conservative per-use clip and gradient expansion models.
    pub max_nodes: u32,
    pub max_depth: usize,
    pub max_pixels: u64,
    pub max_attribute_bytes: usize,
    pub max_surface_pixels: u64,
    // Source path/point segments plus per-use objectBoundingBox clip copies.
    pub max_path_segments: usize,
}

impl Default for SvgLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_SVG_INPUT_BYTES,
            max_nodes: 10_000,
            max_depth: 64,
            max_pixels: 16_777_216,
            max_attribute_bytes: 262_144,
            max_surface_pixels: 67_108_864,
            max_path_segments: 100_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    /// Straight-alpha, encoded sRGB RGBA8. Transparent pixels have zero RGB.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum SvgError {
    #[error("SVG resource limit: {0}")]
    Limit(String),
    #[error("unsupported SVG operation: {0}")]
    Unsupported(String),
    #[error("invalid SVG: {0}")]
    Invalid(String),
    #[error("SVG output allocation failed")]
    Allocation,
}

/// A fully validated SVG tree, ready to allocate and render its output surface.
pub struct PreparedSvgRaster {
    tree: usvg::Tree,
    transform: tiny_skia::Transform,
    width: u32,
    height: u32,
    surface_bytes: usize,
}

pub fn rasterize_svg(
    data: &[u8],
    width: u32,
    height: u32,
    limits: &SvgLimits,
) -> Result<RasterImage, SvgError> {
    prepare_svg_raster(data, width, height, limits)?.render()
}

/// Validate all SVG input and surface limits before allocating the raster output.
pub fn prepare_svg_raster(
    data: &[u8],
    width: u32,
    height: u32,
    limits: &SvgLimits,
) -> Result<PreparedSvgRaster, SvgError> {
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| SvgError::Limit("pixel count overflow".into()))?;
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 || pixels > limits.max_pixels
    {
        return Err(SvgError::Limit(
            "positive dimensions up to 16384 and configured pixel budget required".into(),
        ));
    }
    let document = checked_svg_document(data, limits)?;
    let tree = usvg::Tree::from_xmltree(&document, &isolated_svg_options())
        .map_err(|error| SvgError::Invalid(error.to_string()))?;
    let scale = (width as f32 / tree.size().width()).min(height as f32 / tree.size().height());
    let transform = tiny_skia::Transform::from_row(
        scale,
        0.0,
        0.0,
        scale,
        (width as f32 - tree.size().width() * scale) * 0.5,
        (height as f32 - tree.size().height() * scale) * 0.5,
    );
    if !scale.is_finite() || scale <= 0.0 {
        return Err(SvgError::Invalid("nonfinite viewport scale".into()));
    }
    let surface_bytes = validate_surfaces(tree.root(), transform, pixels, limits)?;
    Ok(PreparedSvgRaster {
        tree,
        transform,
        width,
        height,
        surface_bytes,
    })
}

impl PreparedSvgRaster {
    /// Root viewport resolved by the same isolated usvg parser used for rendering.
    pub fn source_viewport_size(&self) -> [f64; 2] {
        [
            f64::from(self.tree.size().width()),
            f64::from(self.tree.size().height()),
        ]
    }

    /// Conservative byte model for the output and admitted intermediate surfaces.
    /// This excludes XML/usvg tree storage and allocator or driver overhead.
    pub fn modeled_surface_bytes(&self) -> usize {
        self.surface_bytes
    }

    /// Render only the already validated tree, consuming its temporary representation.
    pub fn render(self) -> Result<RasterImage, SvgError> {
        let mut pixmap =
            tiny_skia::Pixmap::new(self.width, self.height).ok_or(SvgError::Allocation)?;
        resvg::render(&self.tree, self.transform, &mut pixmap.as_mut());
        let mut rgba = pixmap.take();
        // resvg stores premultiplied encoded channels; unpremultiply before scene linearization.
        for pixel in rgba.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
        Ok(RasterImage {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

// Static rasterization and named-path import share exactly the same untrusted XML admission.
fn checked_svg_document<'a>(
    data: &'a [u8],
    limits: &SvgLimits,
) -> Result<roxmltree::Document<'a>, SvgError> {
    if data.len() > limits.max_input_bytes {
        return Err(SvgError::Limit("input byte budget exceeded".into()));
    }
    if data.starts_with(&[0x1f, 0x8b]) {
        return Err(SvgError::Unsupported("compressed SVGZ is disabled".into()));
    }
    let text = std::str::from_utf8(data).map_err(|error| SvgError::Invalid(error.to_string()))?;
    admit_xml_capacity_hints(data, limits)?;
    // Parse once with DTD disabled; pass this already checked XML tree directly to usvg.
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: limits.max_nodes,
            entity_resolver: None,
        },
    )
    .map_err(|error| {
        if matches!(error, roxmltree::Error::NodesLimitReached) {
            SvgError::Limit("XML node budget exceeded".into())
        } else {
            SvgError::Invalid(error.to_string())
        }
    })?;
    preflight(&document, limits)?;
    Ok(document)
}

fn admit_xml_capacity_hints(data: &[u8], limits: &SvgLimits) -> Result<(), SvgError> {
    // roxmltree 0.21 reserves its DOM vectors from every raw '<' and '=' before
    // enforcing nodes_limit. Text and comments can otherwise inflate those requests.
    let node_hints = u64::from(limits.max_nodes)
        .saturating_mul(2)
        .saturating_add(8);
    let attribute_hints = u64::from(limits.max_nodes).saturating_mul(XML_ATTRIBUTE_HINTS_PER_NODE);
    let (mut nodes, mut attributes) = (0_u64, 0_u64);
    for &byte in data {
        nodes += u64::from(byte == b'<');
        attributes += u64::from(byte == b'=');
        if nodes > node_hints || attributes > attribute_hints {
            return Err(SvgError::Limit(
                "raw XML parser capacity-hint budget exceeded".into(),
            ));
        }
    }
    Ok(())
}

fn isolated_svg_options() -> usvg::Options<'static> {
    // No importer or renderer may resolve an external file, data URI, font or network resource.
    usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    Gradient,
    Clip,
}

fn preflight(document: &roxmltree::Document<'_>, limits: &SvgLimits) -> Result<(), SvgError> {
    let root = document.root_element();
    if root.tag_name().name() != "svg" {
        return Err(SvgError::Invalid("root must be svg".into()));
    }
    let mut ids = BTreeMap::new();
    let mut references = Vec::new();
    let mut inheritance = BTreeMap::new();
    let mut path_segments = 0usize;
    let mut object_clip_costs = BTreeMap::<&str, (u64, usize)>::new();
    for node in document.descendants() {
        if node.is_pi() {
            return Err(SvgError::Unsupported("XML processing instructions".into()));
        }
        if node
            .ancestors()
            .take(limits.max_depth.saturating_add(2))
            .count()
            > limits.max_depth.saturating_add(1)
        {
            return Err(SvgError::Limit("XML depth budget exceeded".into()));
        }
        if node.is_text()
            && !node.text().unwrap_or_default().trim().is_empty()
            && !node
                .parent_element()
                .is_some_and(|parent| matches!(parent.tag_name().name(), "title" | "desc"))
        {
            return Err(SvgError::Unsupported(
                "text content requires a future COSMIC Text adapter".into(),
            ));
        }
        if !node.is_element() {
            continue;
        }
        if !matches!(node.tag_name().namespace(), None | Some(SVG_NAMESPACE)) {
            return Err(SvgError::Unsupported("foreign XML namespace".into()));
        }
        let tag = node.tag_name().name();
        if !matches!(
            tag,
            "svg"
                | "g"
                | "defs"
                | "rect"
                | "circle"
                | "ellipse"
                | "line"
                | "polyline"
                | "polygon"
                | "path"
                | "linearGradient"
                | "radialGradient"
                | "stop"
                | "clipPath"
                | "title"
                | "desc"
        ) {
            return Err(SvgError::Unsupported(format!("element <{tag}>")));
        }
        if tag == "svg" && node != root {
            return Err(SvgError::Unsupported("nested SVG viewports".into()));
        }
        let previous_segments = path_segments;
        validate_geometry(node, &mut path_segments, limits)?;
        // usvg materializes objectBoundingBox clips per use rather than sharing
        // their paths. Account for that expansion before constructing its tree.
        if let Some(clip) = node.ancestors().find(|ancestor| {
            ancestor.has_tag_name("clipPath")
                && ancestor.attribute("clipPathUnits").map(str::trim) == Some("objectBoundingBox")
        }) && let Some(id) = clip.attribute("id")
        {
            let cost = object_clip_costs.entry(id).or_default();
            cost.0 = cost.0.saturating_add(1);
            cost.1 = cost.1.saturating_add(path_segments - previous_segments);
        }
        if let Some(id) = node.attribute("id") {
            if !valid_id(id) {
                return Err(SvgError::Invalid(
                    "IDs must be 1–128 ASCII letters/digits/_/./-".into(),
                ));
            }
            if ids.insert(id.to_owned(), tag.to_owned()).is_some() {
                return Err(SvgError::Invalid(format!("duplicate ID {id}")));
            }
        }
        for attribute in node.attributes() {
            let name = attribute.name();
            let value = attribute.value();
            if value.len() > limits.max_attribute_bytes {
                return Err(SvgError::Limit("attribute byte budget exceeded".into()));
            }
            if value.contains('\\') || value.to_ascii_lowercase().contains("://") {
                return Err(SvgError::Unsupported(
                    "escaped or external resource syntax".into(),
                ));
            }
            if !matches!(attribute.namespace(), None | Some(XLINK_NAMESPACE)) {
                return Err(SvgError::Unsupported(format!(
                    "attribute namespace for {name}"
                )));
            }
            if name == "href" {
                if !matches!(tag, "linearGradient" | "radialGradient") {
                    return Err(SvgError::Unsupported(
                        "href is only supported for local gradient inheritance".into(),
                    ));
                }
                let target = fragment(value)?;
                references.push((target.clone(), ReferenceKind::Gradient));
                if let Some(id) = node.attribute("id") {
                    inheritance.insert(id.to_owned(), target);
                }
            } else if name == "clip-path" {
                if node
                    .ancestors()
                    .skip(1)
                    .any(|ancestor| ancestor.has_tag_name("clipPath"))
                    || tag == "clipPath"
                {
                    return Err(SvgError::Unsupported("nested clip-path references".into()));
                }
                if value != "none" {
                    references.push((local_url(value)?, ReferenceKind::Clip));
                }
            } else if !allowed_attribute(name) {
                return Err(SvgError::Unsupported(format!("attribute {name}")));
            } else if matches!(name, "fill" | "stroke")
                && (value.trim().to_ascii_lowercase().starts_with("url")
                    || value.to_ascii_lowercase().contains("url("))
            {
                references.push((local_url(value)?, ReferenceKind::Gradient));
            }
        }
    }
    let mut expanded_nodes = document.descendants().count() as u64;
    let mut expanded_segments = path_segments;
    for (id, kind) in references {
        let tag = ids
            .get(&id)
            .ok_or_else(|| SvgError::Invalid(format!("unresolved local reference #{id}")))?;
        if !match kind {
            ReferenceKind::Gradient => matches!(tag.as_str(), "linearGradient" | "radialGradient"),
            ReferenceKind::Clip => tag == "clipPath",
        } {
            return Err(SvgError::Invalid(format!(
                "reference #{id} has the wrong resource type"
            )));
        }
        if kind == ReferenceKind::Clip
            && let Some((nodes, segments)) = object_clip_costs.get(id.as_str())
        {
            expanded_nodes = expanded_nodes.saturating_add(*nodes);
            expanded_segments = expanded_segments.saturating_add(*segments);
            if expanded_nodes > u64::from(limits.max_nodes)
                || expanded_segments > limits.max_path_segments
            {
                return Err(SvgError::Limit(
                    "objectBoundingBox clip expansion budget exceeded".into(),
                ));
            }
        }
    }
    // A shallow XML tree can still contain a deep/cyclic gradient reference graph.
    for start in inheritance.keys() {
        let mut visited = BTreeSet::new();
        let mut current = start;
        while let Some(next) = inheritance.get(current) {
            if !visited.insert(current) {
                return Err(SvgError::Invalid("cyclic gradient inheritance".into()));
            }
            if visited.len() > limits.max_depth {
                return Err(SvgError::Limit("gradient reference depth exceeded".into()));
            }
            current = next;
        }
    }
    validate_gradient_expansion(document, &inheritance, expanded_nodes, limits)?;
    Ok(())
}

fn validate_gradient_expansion(
    document: &roxmltree::Document<'_>,
    inheritance: &BTreeMap<String, String>,
    mut nodes: u64,
    limits: &SvgLimits,
) -> Result<(), SvgError> {
    let gradients: BTreeMap<_, _> = document
        .descendants()
        .filter(|node| matches!(node.tag_name().name(), "linearGradient" | "radialGradient"))
        .filter_map(|node| node.attribute("id").map(|id| (id, node)))
        .collect();
    // Many derived gradients may share a stop-heavy ancestor. Count each
    // source's children once instead of rescanning them for every href chain.
    let stop_counts: BTreeMap<_, _> = gradients
        .iter()
        .map(|(id, gradient)| {
            (
                *id,
                gradient
                    .children()
                    .filter(|node| node.has_tag_name("stop"))
                    .count(),
            )
        })
        .collect();
    let mut costs = BTreeMap::new();
    for (id, gradient) in &gradients {
        let (mut units, mut stops) = (None, None);
        let mut current = *gradient;
        loop {
            units = units.or_else(|| current.attribute("gradientUnits"));
            let count = stop_counts[current.attribute("id").expect("indexed gradient")];
            if stops.is_none() && count != 0 {
                stops = Some(count);
            }
            let Some(next) = current.attribute("id").and_then(|id| inheritance.get(id)) else {
                break;
            };
            current = gradients[next.as_str()];
        }
        // usvg caches only the directly requested gradient ID: href lookup
        // reads ancestor attributes/stops without converting intermediate IDs.
        // Object-bounding-box conversion then clones its resolved stop vector.
        costs.insert(
            *id,
            (
                stops.unwrap_or(0) as u64 + 1,
                units != Some("userSpaceOnUse"),
            ),
        );
    }
    let mut cached = BTreeSet::new();
    for node in document.descendants().filter(|node| {
        matches!(
            node.tag_name().name(),
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path"
        )
    }) {
        for name in ["fill", "stroke"] {
            // Paint is inherited, so a single group declaration can create
            // thousands of independently transformed gradient stop vectors.
            let value = node.ancestors().find_map(|ancestor| {
                ancestor
                    .attribute(name)
                    .filter(|value| value.trim() != "inherit")
            });
            let Some(Ok(svgtypes::Paint::FuncIRI(id, _))) = value.map(svgtypes::Paint::from_str)
            else {
                continue;
            };
            let Some((cost, per_use)) = costs.get(id) else {
                continue;
            };
            if cached.insert(id) {
                nodes = nodes.saturating_add(*cost);
            }
            if *per_use {
                nodes = nodes.saturating_add(*cost);
            }
            if nodes > u64::from(limits.max_nodes) {
                return Err(SvgError::Limit(
                    "gradient stop expansion budget exceeded".into(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_geometry(
    node: roxmltree::Node<'_, '_>,
    segments: &mut usize,
    limits: &SvgLimits,
) -> Result<(), SvgError> {
    for attribute in node.attributes() {
        let name = attribute.name();
        let value = attribute.value();
        let parse_error =
            |error: &dyn std::fmt::Display| SvgError::Invalid(format!("{name}: {error}"));
        match name {
            "d" => {
                for segment in svgtypes::PathParser::from(value) {
                    let segment = segment.map_err(|error| parse_error(&error))?;
                    let valid = match segment {
                        svgtypes::PathSegment::MoveTo { x, y, .. }
                        | svgtypes::PathSegment::LineTo { x, y, .. }
                        | svgtypes::PathSegment::SmoothQuadratic { x, y, .. } => numeric(&[x, y]),
                        svgtypes::PathSegment::HorizontalLineTo { x, .. } => numeric(&[x]),
                        svgtypes::PathSegment::VerticalLineTo { y, .. } => numeric(&[y]),
                        svgtypes::PathSegment::CurveTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                            ..
                        } => numeric(&[x1, y1, x2, y2, x, y]),
                        svgtypes::PathSegment::SmoothCurveTo { x2, y2, x, y, .. } => {
                            numeric(&[x2, y2, x, y])
                        }
                        svgtypes::PathSegment::Quadratic { x1, y1, x, y, .. } => {
                            numeric(&[x1, y1, x, y])
                        }
                        svgtypes::PathSegment::EllipticalArc {
                            rx,
                            ry,
                            x_axis_rotation,
                            x,
                            y,
                            ..
                        } => numeric(&[rx, ry, x_axis_rotation, x, y]),
                        svgtypes::PathSegment::ClosePath { .. } => true,
                    };
                    if !valid {
                        return Err(SvgError::Limit(
                            "path coordinates must be finite and at most 1e9 in magnitude".into(),
                        ));
                    }
                    *segments = segments.saturating_add(1);
                }
            }
            "points" | "viewBox" => {
                let mut count = 0usize;
                for number in svgtypes::NumberListParser::from(value) {
                    let number = number.map_err(|error| parse_error(&error))?;
                    if !numeric(&[number]) {
                        return Err(SvgError::Limit(
                            "geometry number outside finite 1e9 range".into(),
                        ));
                    }
                    count += 1;
                }
                if (name == "viewBox" && count != 4)
                    || (name == "points" && !count.is_multiple_of(2))
                {
                    return Err(SvgError::Invalid(format!(
                        "{name}: invalid coordinate count"
                    )));
                }
                if name == "points" {
                    *segments = segments.saturating_add(count / 2);
                }
            }
            "transform" | "gradientTransform" => {
                let matrix: svgtypes::Transform =
                    value.parse().map_err(|error| parse_error(&error))?;
                if !numeric(&[matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f]) {
                    return Err(SvgError::Limit("transform outside finite 1e9 range".into()));
                }
            }
            "x" | "y" | "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r" | "rx" | "ry" | "width"
            | "height" | "stroke-width" | "stroke-miterlimit" | "stroke-dashoffset" | "fx"
            | "fy" | "fr" | "offset" | "opacity" | "fill-opacity" | "stroke-opacity"
            | "stop-opacity" => {
                let length: svgtypes::Length =
                    value.parse().map_err(|error| parse_error(&error))?;
                if !numeric(&[length.number]) {
                    return Err(SvgError::Limit(format!(
                        "{name}: number outside finite 1e9 range"
                    )));
                }
                if matches!(
                    name,
                    "r" | "rx" | "ry" | "width" | "height" | "stroke-width"
                ) && length.number < 0.0
                {
                    return Err(SvgError::Invalid(format!("{name}: negative dimension")));
                }
            }
            "fill" | "stroke" => {
                let paint =
                    svgtypes::Paint::from_str(value).map_err(|error| parse_error(&error))?;
                if matches!(
                    paint,
                    svgtypes::Paint::ContextFill | svgtypes::Paint::ContextStroke
                ) {
                    return Err(SvgError::Unsupported(
                        "context paint requires unsupported use/marker elements".into(),
                    ));
                }
            }
            _ => {}
        }
        if *segments > limits.max_path_segments {
            return Err(SvgError::Limit(
                "aggregate path/point segment budget exceeded".into(),
            ));
        }
    }
    // Bound accumulated geometry transforms too, before usvg can discard an overflowing node.
    let mut accumulated = tiny_skia::Transform::identity();
    for ancestor in node.ancestors().filter(|ancestor| ancestor.is_element()) {
        if let Some(value) = ancestor.attribute("transform") {
            let matrix: svgtypes::Transform = value
                .parse()
                .map_err(|error| SvgError::Invalid(format!("transform: {error}")))?;
            accumulated = tiny_skia::Transform::from_row(
                matrix.a as f32,
                matrix.b as f32,
                matrix.c as f32,
                matrix.d as f32,
                matrix.e as f32,
                matrix.f as f32,
            )
            .pre_concat(accumulated);
            if !numeric(&[
                f64::from(accumulated.sx),
                f64::from(accumulated.ky),
                f64::from(accumulated.kx),
                f64::from(accumulated.sy),
                f64::from(accumulated.tx),
                f64::from(accumulated.ty),
            ]) {
                return Err(SvgError::Limit(
                    "accumulated transform outside finite 1e9 range".into(),
                ));
            }
        }
    }
    Ok(())
}

fn numeric(values: &[f64]) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && value.abs() <= 1e9)
}

fn allowed_attribute(name: &str) -> bool {
    matches!(
        name,
        "id" | "version"
            | "width"
            | "height"
            | "viewBox"
            | "preserveAspectRatio"
            | "x"
            | "y"
            | "x1"
            | "y1"
            | "x2"
            | "y2"
            | "cx"
            | "cy"
            | "r"
            | "rx"
            | "ry"
            | "d"
            | "points"
            | "transform"
            | "fill"
            | "fill-opacity"
            | "fill-rule"
            | "stroke"
            | "stroke-width"
            | "stroke-opacity"
            | "stroke-linecap"
            | "stroke-linejoin"
            | "stroke-miterlimit"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "opacity"
            | "clip-rule"
            | "clipPathUnits"
            | "gradientUnits"
            | "gradientTransform"
            | "spreadMethod"
            | "offset"
            | "stop-color"
            | "stop-opacity"
            | "fx"
            | "fy"
            | "fr"
            | "display"
            | "visibility"
            | "shape-rendering"
            | "color"
            | "color-interpolation"
    )
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn fragment(value: &str) -> Result<String, SvgError> {
    let id = value
        .trim()
        .strip_prefix('#')
        .ok_or_else(|| SvgError::Unsupported("external resource reference".into()))?;
    if !valid_id(id) {
        return Err(SvgError::Invalid("invalid local fragment reference".into()));
    }
    Ok(id.to_owned())
}

fn local_url(value: &str) -> Result<String, SvgError> {
    let inner = value
        .trim()
        .strip_prefix("url(")
        .and_then(|value| value.strip_suffix(')'))
        .ok_or_else(|| {
            SvgError::Unsupported("only literal url(#local-id) references are supported".into())
        })?
        .trim();
    let inner = if let Some(inner) = inner
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    {
        inner
    } else if let Some(inner) = inner
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        inner
    } else {
        inner
    };
    fragment(inner)
}

fn validate_surfaces(
    root: &usvg::Group,
    transform: tiny_skia::Transform,
    output_pixels: u64,
    limits: &SvgLimits,
) -> Result<usize, SvgError> {
    let mut total = output_pixels;
    let mut pending = vec![root];
    while let Some(group) = pending.pop() {
        if group.should_isolate() {
            let matrix = group.abs_transform();
            // Rotated/sheared isolated surfaces need a separate conservative bounds proof.
            if matrix.kx != 0.0 || matrix.ky != 0.0 || matrix.sx <= 0.0 || matrix.sy <= 0.0 {
                return Err(SvgError::Unsupported(
                    "rotation/shear/reflection of isolated groups".into(),
                ));
            }
            let bbox = group
                .abs_layer_bounding_box()
                .and_then(|rect| rect.transform(transform))
                .ok_or_else(|| SvgError::Invalid("invalid isolated bounds".into()))?;
            let width = f64::from(bbox.width()).ceil() + 4.0;
            let height = f64::from(bbox.height()).ceil() + 4.0;
            if !width.is_finite() || !height.is_finite() || width > 16_388.0 || height > 16_388.0 {
                return Err(SvgError::Limit(
                    "isolated surface dimensions exceed budget".into(),
                ));
            }
            // Reserve layer + two clip masks conservatively, including antialiasing halos.
            let multiplier = if group.clip_path().is_some() { 3 } else { 1 };
            total = total
                .checked_add(
                    (width as u64)
                        .saturating_mul(height as u64)
                        .saturating_mul(multiplier),
                )
                .ok_or_else(|| SvgError::Limit("surface arithmetic overflow".into()))?;
        }
        if total > limits.max_surface_pixels {
            return Err(SvgError::Limit(
                "aggregate output/intermediate surface budget exceeded".into(),
            ));
        }
        for child in group.children() {
            if let usvg::Node::Group(group) = child {
                pending.push(group);
            }
        }
    }
    usize::try_from(
        total
            .checked_mul(4)
            .ok_or_else(|| SvgError::Limit("surface byte overflow".into()))?,
    )
    .map_err(|_| SvgError::Limit("surface byte overflow".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_object_bbox_gradient_stops_are_bounded_before_expansion() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><defs><linearGradient id="base" gradientUnits="objectBoundingBox"><stop offset="0" stop-color="red"/><stop offset="0.5" stop-color="green"/><stop offset="1" stop-color="blue"/></linearGradient><linearGradient id="derived" href="#base"/></defs><g fill="url(#derived)"><rect width="8" height="8"/><rect width="7" height="7"/><rect width="6" height="6"/><rect width="5" height="5"/></g></svg>"##;
        let expanded = prepare_svg_raster(svg, 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(expanded.tree.linear_gradients().len(), 4);
        assert!(
            expanded
                .tree
                .linear_gradients()
                .iter()
                .all(|gradient| gradient.stops().len() == 3)
        );
        let shared = std::str::from_utf8(svg)
            .unwrap()
            .replace("objectBoundingBox", "userSpaceOnUse");
        let shared_tree =
            prepare_svg_raster(shared.as_bytes(), 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(shared_tree.tree.linear_gradients().len(), 1);
        // Fill and stroke each obtain a bounding-box conversion, including when
        // both paints and the gradient's transform come through inheritance.
        let painted = std::str::from_utf8(svg).unwrap()
            .replace("gradientUnits=\"objectBoundingBox\"", "gradientUnits=\"objectBoundingBox\" gradientTransform=\"translate(0.1 0.2)\"")
            .replace("<linearGradient id=\"derived\" href=\"#base\"/>", "<linearGradient id=\"middle\" href=\"#base\"/><linearGradient id=\"derived\" href=\"#middle\"/>")
            .replace("<g fill=\"url(#derived)\">", "<g fill=\"url(#derived)\" stroke=\"url(#derived)\" stroke-width=\"0.25\">");
        let painted_tree =
            prepare_svg_raster(painted.as_bytes(), 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(painted_tree.tree.linear_gradients().len(), 8);
        let painted_shared = painted.replace("objectBoundingBox", "userSpaceOnUse");
        let painted_shared_tree =
            prepare_svg_raster(painted_shared.as_bytes(), 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(painted_shared_tree.tree.linear_gradients().len(), 1);
        let limits = SvgLimits {
            max_nodes: 24,
            ..SvgLimits::default()
        };
        assert!(
            matches!(prepare_svg_raster(svg, 8, 8, &limits), Err(SvgError::Limit(message)) if message.contains("gradient stop expansion"))
        );
        assert!(prepare_svg_raster(shared.as_bytes(), 8, 8, &limits).is_ok());
        assert!(
            matches!(prepare_svg_raster(painted.as_bytes(), 8, 8, &limits), Err(SvgError::Limit(message)) if message.contains("gradient stop expansion"))
        );
        assert!(prepare_svg_raster(painted_shared.as_bytes(), 8, 8, &limits).is_ok());
    }

    #[test]
    fn object_bbox_clip_copies_are_admitted_before_usvg_expansion() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><defs><clipPath id="c" clipPathUnits="objectBoundingBox"><path d="M0 0 L1 0 L1 1 Z"/></clipPath></defs><rect width="8" height="8" clip-path="url(#c)"/><rect width="8" height="8" clip-path="url(#c)"/><rect width="8" height="8" clip-path="url(#c)"/><rect width="8" height="8" clip-path="url(#c)"/></svg>"##;
        // Source XML fits both limits. Four node-specific copies exceed either
        // configured budget, whereas user-space clips can share one tree.
        let expanded = prepare_svg_raster(svg, 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(expanded.tree.clip_paths().len(), 4);
        let shared = std::str::from_utf8(svg)
            .unwrap()
            .replace("objectBoundingBox", "userSpaceOnUse");
        let shared_tree =
            prepare_svg_raster(shared.as_bytes(), 8, 8, &SvgLimits::default()).unwrap();
        assert_eq!(shared_tree.tree.clip_paths().len(), 1);
        for limits in [
            SvgLimits {
                max_nodes: 10,
                ..SvgLimits::default()
            },
            SvgLimits {
                max_path_segments: 16,
                ..SvgLimits::default()
            },
        ] {
            assert!(matches!(prepare_svg_raster(svg, 8, 8, &limits),
                Err(SvgError::Limit(message)) if message.contains("clip expansion")));
            assert!(prepare_svg_raster(shared.as_bytes(), 8, 8, &limits).is_ok());
        }
    }

    #[test]
    fn raw_xml_capacity_hints_are_checked_before_dom_construction() {
        let limits = SvgLimits {
            max_nodes: 8,
            ..SvgLimits::default()
        };
        let equal_text = format!(
            "<svg xmlns=\"{SVG_NAMESPACE}\"><title>{}</title><rect width=\"1\" height=\"1\"/></svg>",
            "=".repeat(513)
        );
        let comment_text = format!(
            "<svg xmlns=\"{SVG_NAMESPACE}\"><!--{}--><rect width=\"1\" height=\"1\"/></svg>",
            "<".repeat(25)
        );
        for text in [&equal_text, &comment_text] {
            // Both documents have few actual nodes and are valid XML. Their raw
            // delimiter counts would still enlarge roxmltree's initial vector capacities.
            let parsed = roxmltree::Document::parse_with_options(
                text,
                roxmltree::ParsingOptions {
                    allow_dtd: false,
                    nodes_limit: limits.max_nodes,
                    entity_resolver: None,
                },
            );
            assert!(parsed.is_ok());
            assert!(matches!(prepare_svg_raster(text.as_bytes(), 8, 8, &limits),
                Err(SvgError::Limit(message)) if message.contains("capacity-hint")));
            assert!(
                matches!(vector::import_svg_path(text.as_bytes(), "shape", &limits, &rve_core::vector::VectorLimits::default()),
                Err(SvgError::Limit(message)) if message.contains("capacity-hint"))
            );
        }
        // Ordinary text equality and comment angle brackets remain admitted.
        let normal = format!(
            "<svg xmlns=\"{SVG_NAMESPACE}\"><title>a=b</title><!--x&lt;y < z--><rect width=\"1\" height=\"1\"/></svg>"
        );
        assert!(prepare_svg_raster(normal.as_bytes(), 8, 8, &limits).is_ok());
    }

    fn render(body: &str, width: u32, height: u32) -> Result<RasterImage, SvgError> {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{body}</svg>"#
        );
        rasterize_svg(svg.as_bytes(), width, height, &SvgLimits::default())
    }

    fn pixel(image: &RasterImage, x: u32, y: u32) -> &[u8] {
        let offset = ((y * image.width + x) * 4) as usize;
        &image.rgba[offset..offset + 4]
    }

    #[test]
    fn original_path_has_stable_numeric_pixels() {
        // Independently authored geometry; no reference repository code or assets are used.
        let image = render(r##"<path d="M0 0 H4 V4 Z" fill="#ff0000"/>"##, 4, 4).unwrap();
        assert_eq!(pixel(&image, 3, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, 0, 3), [0, 0, 0, 0]);
        assert_eq!(
            render(r##"<rect width="4" height="4" fill="#123456"/>"##, 4, 4)
                .unwrap()
                .rgba,
            [18, 52, 86, 255].repeat(16)
        );
    }

    #[test]
    fn svg_surface_model_includes_output_and_isolated_groups() {
        let plain = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="red"/></svg>"#;
        let isolated = br#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><g opacity="0.5"><rect width="32" height="32" fill="red"/></g></svg>"#;
        let a = prepare_svg_raster(plain, 32, 32, &SvgLimits::default()).unwrap();
        let b = prepare_svg_raster(isolated, 32, 32, &SvgLimits::default()).unwrap();
        // The output always occupies RGBA bytes; isolated groups add their modeled temporary surfaces.
        assert_eq!(a.modeled_surface_bytes(), 32 * 32 * 4);
        assert!(b.modeled_surface_bytes() > a.modeled_surface_bytes());
        assert_eq!(a.render().unwrap().rgba.len(), 32 * 32 * 4);
        assert_eq!(b.render().unwrap().rgba.len(), 32 * 32 * 4);
    }

    #[test]
    fn alpha_is_unpremultiplied_in_encoded_space() {
        let image = render(
            r##"<rect width="4" height="4" fill="#4080c0" fill-opacity="0.5"/>"##,
            4,
            4,
        )
        .unwrap();
        let value = pixel(&image, 2, 2);
        assert_eq!(value[3], 128);
        for (actual, expected) in value[..3].iter().zip([64i16, 128, 192]) {
            assert!((i16::from(*actual) - expected).abs() <= 1);
        }
        let transparent = render(
            r##"<rect width="4" height="4" fill="#ffffff" opacity="0"/>"##,
            4,
            4,
        )
        .unwrap();
        assert!(transparent.rgba.iter().all(|value| *value == 0));
    }

    #[test]
    fn local_gradient_and_clip_have_expected_pixels() {
        let gradient = render(r##"<defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs><rect width="8" height="4" fill="url(#g)"/>"##, 8, 4).unwrap();
        let left = pixel(&gradient, 0, 2);
        let right = pixel(&gradient, 7, 2);
        assert!(left[0] > 230 && left[2] < 25);
        assert!(right[0] < 25 && right[2] > 230);
        assert_eq!(left[3], 255);
        let clipped = render(r##"<defs><clipPath id="clip"><rect width="4" height="4"/></clipPath></defs><rect width="8" height="4" fill="#00ff00" clip-path="url(#clip)"/>"##, 8, 4).unwrap();
        assert_eq!(pixel(&clipped, 2, 2), [0, 255, 0, 255]);
        assert_eq!(pixel(&clipped, 6, 2), [0, 0, 0, 0]);
    }

    #[test]
    fn scaling_preserves_aspect_ratio_with_transparent_letterbox() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="#ff0000"/></svg>"##;
        let image = rasterize_svg(svg, 4, 4, &SvgLimits::default()).unwrap();
        assert_eq!(pixel(&image, 1, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&image, 1, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, 1, 3), [0, 0, 0, 0]);
    }

    #[test]
    fn unsupported_operations_are_errors_not_silent_omissions() {
        for element in [
            "animate",
            "animateTransform",
            "animateMotion",
            "set",
            "script",
            "foreignObject",
            "text",
            "tspan",
            "image",
            "filter",
            "feGaussianBlur",
            "style",
            "use",
            "pattern",
            "mask",
        ] {
            assert!(
                matches!(
                    render(&format!("<{element}/>"), 4, 4),
                    Err(SvgError::Unsupported(_))
                ),
                "{element}"
            );
        }
        for attribute in [
            r#"onclick="alert(1)""#,
            r#"style="fill:red""#,
            r#"filter="url(#f)""#,
            r#"mask="url(#m)""#,
        ] {
            assert!(
                render(
                    &format!("<rect width=\"4\" height=\"4\" {attribute}/>"),
                    4,
                    4
                )
                .is_err()
            );
        }
    }

    #[test]
    fn external_links_entities_and_css_escapes_are_rejected() {
        for href in [
            "https://example.invalid/asset.svg",
            "http://example.invalid/asset.svg",
            "file:///etc/passwd",
            "../secret.svg",
            "/secret.svg",
            "data:image/svg+xml,content",
        ] {
            assert!(
                render(
                    &format!(r#"<defs><linearGradient id="g" href="{href}"/></defs>"#),
                    4,
                    4
                )
                .is_err(),
                "{href}"
            );
            assert!(
                render(
                    &format!(r#"<rect width="4" height="4" fill="url({href})"/>"#),
                    4,
                    4
                )
                .is_err(),
                "{href}"
            );
        }
        assert!(
            render(
                r#"<rect width="4" height="4" fill="u\72l(https://example.invalid/x)"/>"#,
                4,
                4
            )
            .is_err()
        );
        let entity = br#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///etc/passwd">]><svg width="4" height="4">&x;</svg>"#;
        assert!(rasterize_svg(entity, 4, 4, &SvgLimits::default()).is_err());
        assert!(rasterize_svg(br#"<?xml-stylesheet href="https://example.invalid/a.css"?><svg width="4" height="4"/>"#, 4, 4, &SvgLimits::default()).is_err());
    }

    #[test]
    fn local_reference_types_cycles_and_depth_are_checked() {
        assert!(render(r##"<defs><linearGradient id="a" href="#b"/><linearGradient id="b" href="#a"/></defs>"##, 4, 4).is_err());
        assert!(
            render(
                r##"<rect width="4" height="4" fill="url(#missing)"/>"##,
                4,
                4
            )
            .is_err()
        );
        assert!(render(r##"<defs><clipPath id="clip"><rect width="4" height="4"/></clipPath></defs><rect width="4" height="4" fill="url(#clip)"/>"##, 4, 4).is_err());
        assert!(render(r##"<defs><clipPath id="a" clip-path="url(#a)"><rect width="4" height="4"/></clipPath></defs>"##, 4, 4).is_err());
        let nested = format!(
            r#"<svg width="4" height="4">{}<rect width="4" height="4"/>{}</svg>"#,
            "<g>".repeat(70),
            "</g>".repeat(70)
        );
        assert!(matches!(
            rasterize_svg(nested.as_bytes(), 4, 4, &SvgLimits::default()),
            Err(SvgError::Limit(_))
        ));
    }

    #[test]
    fn malformed_compressed_and_over_budget_inputs_fail() {
        assert!(rasterize_svg(b"<svg><path></svg>", 4, 4, &SvgLimits::default()).is_err());
        assert!(rasterize_svg(&[0xff, 0xfe], 4, 4, &SvgLimits::default()).is_err());
        assert!(matches!(
            rasterize_svg(&[0x1f, 0x8b, 0, 0], 4, 4, &SvgLimits::default()),
            Err(SvgError::Unsupported(_))
        ));
        let svg = br#"<svg width="4" height="4"><rect width="4" height="4"/></svg>"#;
        assert!(rasterize_svg(svg, 0, 4, &SvgLimits::default()).is_err());
        assert!(rasterize_svg(svg, u32::MAX, u32::MAX, &SvgLimits::default()).is_err());
        for limits in [
            SvgLimits {
                max_input_bytes: 1,
                ..Default::default()
            },
            SvgLimits {
                max_nodes: 1,
                ..Default::default()
            },
            SvgLimits {
                max_pixels: 1,
                ..Default::default()
            },
            SvgLimits {
                max_attribute_bytes: 0,
                ..Default::default()
            },
        ] {
            assert!(rasterize_svg(svg, 4, 4, &limits).is_err());
        }
        let limits = SvgLimits {
            max_surface_pixels: 16,
            ..Default::default()
        };
        assert!(rasterize_svg(br#"<svg width="4" height="4"><g opacity="0.5"><rect width="4" height="4"/></g></svg>"#, 4, 4, &limits).is_err());
    }

    #[test]
    fn malformed_geometry_and_expanded_path_budget_fail() {
        for body in [
            r#"<path d="M0 0 Lbad"/>"#,
            r#"<path d="M0 0 L1e300 2"/>"#,
            r#"<rect width="NaN" height="2"/>"#,
            r#"<rect width="-1" height="2"/>"#,
            r#"<polygon points="0 0 2"/>"#,
            r#"<rect width="2" height="2" transform="bogus(4)"/>"#,
            r#"<g transform="scale(1e8)"><rect width="2" height="2" transform="scale(1e8)"/></g>"#,
            r#"<rect width="2" height="2" fill="not-a-color"/>"#,
        ] {
            assert!(render(body, 4, 4).is_err(), "{body}");
        }
        let limits = SvgLimits {
            max_path_segments: 2,
            ..Default::default()
        };
        assert!(
            rasterize_svg(
                br#"<svg width="4" height="4"><path d="M0 0 1 1 2 2 3 3"/></svg>"#,
                4,
                4,
                &limits
            )
            .is_err()
        );
    }

    #[test]
    fn independently_authored_fixture_renders_repeatably() {
        let svg = include_bytes!("../../../examples/vector-original.svg");
        let first = rasterize_svg(svg, 256, 160, &SvgLimits::default()).unwrap();
        let second = rasterize_svg(svg, 256, 160, &SvgLimits::default()).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.rgba.len(), 256 * 160 * 4);
        assert!(first.rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
    }
}
