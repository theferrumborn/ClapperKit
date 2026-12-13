use super::*;
use rve_scene::{Composition, Content, Keyframe, Layer, ResourceLimits, Scene, Track, Transform};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
};
use thiserror::Error;

const MAX_AST_NODES: usize = 4096;
const MAX_DEPTH: usize = 32;
const MAX_GROUP_DEPTH: usize = 16;
const MAX_ITEMS: usize = 1024;
const MAX_REPEAT: usize = 256;
const MAX_MEMBERS: u128 = 4096;
const MAX_COMPOSITIONS: u128 = 256;
const MAX_CONTROL_VISITS: u128 = 65_536;

#[derive(Debug, Error)]
pub enum RecipeError {
    #[error("{path}: {message}")]
    Invalid { path: String, message: String },
    #[error("recipe {resource} exceeds limit {limit}")]
    Limit { resource: &'static str, limit: u128 },
    #[error("recipe JSON: {0}")]
    Json(#[from] serde_json::Error),
}

fn invalid(path: impl Into<String>, message: impl Into<String>) -> RecipeError {
    RecipeError::Invalid {
        path: path.into(),
        message: message.into(),
    }
}
fn limit(resource: &'static str, maximum: u128) -> RecipeError {
    RecipeError::Limit {
        resource,
        limit: maximum,
    }
}

pub fn runtime_capabilities() -> Vec<Capability> {
    use Capability::*;
    // This list describes existing runtime mechanisms; missing primitives cannot be granted by data.
    vec![
        Shapes,
        Vectors,
        Text,
        ClusterMotion,
        Karaoke,
        NestedComposition,
        Camera2d5,
        Rigs,
        Particles,
        Materials,
        LiquidFields,
        TemporalExposure,
        ColorTokens,
        ContentSubstitution,
        DataCharts,
        TransformTracks,
        Images,
        Svg,
        LineBoil,
        // Scene13 supplies bounded ordered brush deposition; compiler1 retains its frozen syntax.
        BrushPaint,
        AlphaOutline,
        PixelSampling,
        PaletteCycle,
        // Scene14 adds sampled glyph-distance interaction without widening frozen Compiler1 syntax.
        GlyphDistanceField,
        // Scene15/16 expose bounded native geometry and root-audio transform sampling.
        Native3d,
        AudioEnvelopeDriver,
    ]
}
pub fn supported_capabilities() -> Vec<Capability> {
    use Capability::*;
    // Compiler1 has a frozen syntax: new runtime features must not grant authoring support by inference.
    vec![
        Shapes,
        Vectors,
        Text,
        ClusterMotion,
        Karaoke,
        NestedComposition,
        Particles,
        Materials,
        LiquidFields,
        TemporalExposure,
        ColorTokens,
        ContentSubstitution,
        DataCharts,
        TransformTracks,
        Images,
        Svg,
    ]
}

pub fn definition_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(RecipeDefinition)).expect("static schema serializes")
}
pub fn request_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(RecipeRequest)).expect("static schema serializes")
}

pub fn timing_overlay_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(RecipeTimingOverlay))
        .expect("static schema serializes")
}

pub fn boil_overlay_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(BoilOverlay)).expect("static schema serializes")
}

fn validate_boil_overlay(overlay: &BoilOverlay) -> Result<(), RecipeError> {
    if overlay.overlay_version != 1 {
        return Err(invalid(
            "overlay_version",
            "only boil overlay version 1 is supported",
        ));
    }
    if overlay.bindings.is_empty() || overlay.bindings.len() > 64 {
        return Err(limit("boil bindings", 64));
    }
    let mut paths = BTreeSet::new();
    for binding in &overlay.bindings {
        if binding.member_path.is_empty() || binding.member_path.len() > MAX_DEPTH {
            return Err(limit("boil member path depth", MAX_DEPTH as u128));
        }
        for part in &binding.member_path {
            check_name(part, "boil.member_path")?;
        }
        if !paths.insert(&binding.member_path) {
            return Err(invalid("boil.member_path", "duplicate target"));
        }
        let geometry = &binding.geometry;
        if geometry.source_boil.is_none() && geometry.mask_boil.is_none() {
            return Err(invalid(
                "boil.geometry",
                "at least one modifier is required",
            ));
        }
        for modifier in [&geometry.source_boil, &geometry.mask_boil]
            .into_iter()
            .flatten()
        {
            modifier
                .validate_parameters(&ResourceLimits::default())
                .map_err(|error| invalid("boil.geometry", error))?;
        }
    }
    Ok(())
}

pub fn parse_boil_overlay(bytes: &[u8]) -> Result<BoilOverlay, RecipeError> {
    let overlay = parse(bytes)?;
    validate_boil_overlay(&overlay)?;
    Ok(overlay)
}

pub fn liquid_timing_overlay_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(LiquidTimingOverlay))
        .expect("static schema serializes")
}

pub fn liquid_timing_overlay_v2_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(LiquidTimingOverlayV2))
        .expect("static schema serializes")
}

fn validate_liquid_timing_v2(overlay: &LiquidTimingOverlayV2) -> Result<(), RecipeError> {
    if overlay.timing_version != 2 {
        return Err(invalid(
            "timing_version",
            "only liquid timing version 2 is supported",
        ));
    }
    if overlay.bindings.is_empty() || overlay.bindings.len() > 64 {
        return Err(limit("liquid timing bindings", 64));
    }
    let mut targets = BTreeSet::new();
    for binding in &overlay.bindings {
        if binding.role_path.is_empty() || binding.role_path.len() > MAX_DEPTH {
            return Err(limit("liquid timing role depth", MAX_DEPTH as u128));
        }
        if binding.blob_index >= 32 {
            return Err(limit("liquid blob index", 31));
        }
        if !(2..=64).contains(&binding.frames.len()) {
            return Err(limit("liquid timing frames", 64));
        }
        for role in &binding.role_path {
            check_name(role, "liquid_timing.role_path")?;
        }
        if !targets.insert((&binding.role_path, binding.blob_index, binding.property)) {
            return Err(invalid("liquid_timing", "duplicate blob property target"));
        }
    }
    Ok(())
}

pub fn parse_liquid_timing_overlay_v2(bytes: &[u8]) -> Result<LiquidTimingOverlayV2, RecipeError> {
    let overlay = parse(bytes)?;
    validate_liquid_timing_v2(&overlay)?;
    Ok(overlay)
}

pub fn parse_liquid_timing_input(bytes: &[u8]) -> Result<LiquidTimingInput, RecipeError> {
    // Inspect the bounded version before applying exactly one strict typed decoder.
    let value: serde_json::Value = parse(bytes)?;
    match value
        .get("timing_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(1) => Ok(LiquidTimingInput::V1(parse_liquid_timing_overlay(bytes)?)),
        Some(2) => Ok(LiquidTimingInput::V2(parse_liquid_timing_overlay_v2(
            bytes,
        )?)),
        _ => Err(invalid(
            "timing_version",
            "unsupported liquid timing version",
        )),
    }
}

fn validate_liquid_timing_overlay(overlay: &LiquidTimingOverlay) -> Result<(), RecipeError> {
    if overlay.timing_version != 1 {
        return Err(invalid(
            "timing_version",
            "only liquid timing version 1 is supported",
        ));
    }
    if overlay.bindings.is_empty() || overlay.bindings.len() > 64 {
        return Err(limit("liquid timing bindings", 64));
    }
    let mut paths = BTreeSet::new();
    for binding in &overlay.bindings {
        if binding.role_path.is_empty() || binding.role_path.len() > MAX_DEPTH {
            return Err(limit("liquid timing role depth", MAX_DEPTH as u128));
        }
        if !(2..=64).contains(&binding.frames.len()) {
            return Err(limit("liquid timing frames", 64));
        }
        for role in &binding.role_path {
            check_name(role, "liquid_timing.role_path")?;
        }
        if !paths.insert(&binding.role_path) {
            return Err(invalid(
                "liquid_timing.role_path",
                "duplicate timing target",
            ));
        }
    }
    Ok(())
}

pub fn parse_liquid_timing_overlay(bytes: &[u8]) -> Result<LiquidTimingOverlay, RecipeError> {
    let overlay = parse(bytes)?;
    validate_liquid_timing_overlay(&overlay)?;
    Ok(overlay)
}

fn validate_timing_overlay(overlay: &RecipeTimingOverlay) -> Result<(), RecipeError> {
    if overlay.timing_version != 1 {
        return Err(invalid(
            "timing_version",
            "only timing overlay version 1 is supported",
        ));
    }
    if overlay.bindings.is_empty() {
        return Err(invalid(
            "timing.bindings",
            "at least one timing binding is required",
        ));
    }
    if overlay.bindings.len() > 64 {
        return Err(limit("timing bindings", 64));
    }
    let mut paths = BTreeSet::new();
    for binding in &overlay.bindings {
        if binding.role_path.is_empty() || binding.role_path.len() > MAX_DEPTH {
            return Err(limit("timing role depth", MAX_DEPTH as u128));
        }
        for role in &binding.role_path {
            check_name(role, "timing.role_path")?;
        }
        if !paths.insert(&binding.role_path) {
            return Err(invalid("timing.role_path", "duplicate timing target"));
        }
    }
    Ok(())
}

pub fn parse_timing_overlay(bytes: &[u8]) -> Result<RecipeTimingOverlay, RecipeError> {
    let overlay = parse(bytes)?;
    validate_timing_overlay(&overlay)?;
    Ok(overlay)
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, RecipeError> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(limit("source bytes", MAX_SOURCE_BYTES as u128));
    }
    // serde_json's recursion guard remains enabled before our tighter typed AST preflight.
    Ok(serde_json::from_slice(bytes)?)
}
pub fn parse_definition(bytes: &[u8]) -> Result<RecipeDefinition, RecipeError> {
    let definition = parse(bytes)?;
    preflight_ast(&definition)?;
    Ok(definition)
}
pub fn parse_request(bytes: &[u8]) -> Result<RecipeRequest, RecipeError> {
    parse(bytes)
}

struct BoundedBytes {
    bytes: Vec<u8>,
    maximum: usize,
}
impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("serialized byte budget exhausted"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encoded<T: Serialize>(
    value: &T,
    maximum: usize,
    resource: &'static str,
) -> Result<Vec<u8>, RecipeError> {
    let mut output = BoundedBytes {
        bytes: Vec::new(),
        maximum,
    };
    match serde_json::to_writer(&mut output, value) {
        Ok(()) => Ok(output.bytes),
        Err(error) if error.is_io() => Err(limit(resource, maximum as u128)),
        Err(error) => Err(error.into()),
    }
}

fn require_source_round_trip<T: DeserializeOwned + PartialEq>(
    original: &T,
    bytes: &[u8],
    path: &str,
) -> Result<(), RecipeError> {
    // JSON maps non-finite Rust floats to null. Typed readback also catches values hidden
    // in dormant nodes; equality detects optional values that would silently become None.
    let restored: T = parse(bytes)
        .map_err(|_| invalid(path, "typed source cannot be read back from canonical JSON"))?;
    if restored != *original {
        return Err(invalid(
            path,
            "typed source changes during canonical JSON round-trip",
        ));
    }
    Ok(())
}

fn segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
fn check_name(value: &str, path: &str) -> Result<(), RecipeError> {
    if segment(value) {
        Ok(())
    } else {
        Err(invalid(
            path,
            "requires 1..128 ASCII letters, digits, underscores or hyphens",
        ))
    }
}
fn color_valid(value: &[f32; 4]) -> bool {
    value
        .iter()
        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

fn charge_ast(count: &mut usize, depth: usize) -> Result<(), RecipeError> {
    if depth > MAX_DEPTH {
        return Err(limit("AST depth", MAX_DEPTH as u128));
    }
    if *count >= MAX_AST_NODES {
        return Err(limit("AST nodes", MAX_AST_NODES as u128));
    }
    *count += 1;
    Ok(())
}
fn ast_number(expression: &NumberExpr, depth: usize, count: &mut usize) -> Result<(), RecipeError> {
    charge_ast(count, depth)?;
    match expression {
        NumberExpr::Add { left, right }
        | NumberExpr::Multiply { left, right }
        | NumberExpr::Min { left, right }
        | NumberExpr::Max { left, right } => {
            ast_number(left, depth + 1, count)?;
            ast_number(right, depth + 1, count)?;
        }
        NumberExpr::Clamp {
            value,
            minimum,
            maximum,
        } => {
            ast_number(value, depth + 1, count)?;
            ast_number(minimum, depth + 1, count)?;
            ast_number(maximum, depth + 1, count)?;
        }
        NumberExpr::Map { value, .. } => ast_number(value, depth + 1, count)?,
        _ => {}
    }
    Ok(())
}
fn ast_transform(
    transform: &RecipeTransform,
    depth: usize,
    count: &mut usize,
) -> Result<(), RecipeError> {
    for expression in [
        &transform.x,
        &transform.y,
        &transform.rotation,
        &transform.scale_x,
        &transform.scale_y,
        &transform.opacity,
    ] {
        ast_number(expression, depth, count)?;
    }
    Ok(())
}
fn ast_tracks(tracks: &[RecipeTrack], depth: usize, count: &mut usize) -> Result<(), RecipeError> {
    for track in tracks {
        charge_ast(count, depth)?;
        for key in &track.keyframes {
            charge_ast(count, depth)?;
            ast_number(&key.value, depth, count)?;
        }
    }
    Ok(())
}
fn ast_nodes(
    nodes: &[RecipeNode],
    depth: usize,
    groups: usize,
    count: &mut usize,
) -> Result<(), RecipeError> {
    // Walk caller-owned vectors without collecting references, even for oversized direct Rust inputs.
    if nodes.len() > MAX_AST_NODES.saturating_sub(*count) {
        return Err(limit("AST nodes", MAX_AST_NODES as u128));
    }
    if groups > MAX_GROUP_DEPTH {
        return Err(limit("group depth", MAX_GROUP_DEPTH as u128));
    }
    for node in nodes {
        charge_ast(count, depth)?;
        match node {
            RecipeNode::Layer { layer } => {
                ast_transform(&layer.transform, depth, count)?;
                ast_tracks(&layer.animations, depth, count)?;
                match &layer.content {
                    RecipeContent::Rect {
                        width,
                        height,
                        radius,
                    } => {
                        ast_number(width, depth, count)?;
                        ast_number(height, depth, count)?;
                        ast_number(radius, depth, count)?;
                    }
                    RecipeContent::Circle { radius } | RecipeContent::Particles { radius, .. } => {
                        ast_number(radius, depth, count)?
                    }
                    RecipeContent::Text {
                        size, max_width, ..
                    } => {
                        ast_number(size, depth, count)?;
                        ast_number(max_width, depth, count)?;
                    }
                    RecipeContent::Image { width, height, .. }
                    | RecipeContent::Svg { width, height, .. } => {
                        ast_number(width, depth, count)?;
                        ast_number(height, depth, count)?;
                    }
                    _ => {}
                }
            }
            RecipeNode::Group {
                transform,
                animations,
                nodes,
                ..
            } => {
                ast_transform(transform, depth, count)?;
                ast_tracks(animations, depth, count)?;
                ast_nodes(nodes, depth + 1, groups + 1, count)?;
            }
            RecipeNode::ForEach { nodes, .. } => ast_nodes(nodes, depth + 1, groups, count)?,
            RecipeNode::BarChart { bounds, gap, .. } => {
                for value in [&bounds.x, &bounds.y, &bounds.width, &bounds.height, gap] {
                    ast_number(value, depth, count)?;
                }
            }
        }
    }
    Ok(())
}
fn preflight_ast(definition: &RecipeDefinition) -> Result<(), RecipeError> {
    ast_nodes(&definition.nodes, 1, 0, &mut 0)
}

#[derive(Clone, Copy)]
struct ItemContext<'a> {
    item: &'a RecipeItem,
    ordinal: usize,
}
struct Context<'a> {
    request: &'a RecipeRequest,
    parameters: BTreeMap<String, f64>,
}
impl Context<'_> {
    fn number_refs(
        &self,
        expression: &NumberExpr,
        scope: Option<&[RecipeItem]>,
    ) -> Result<(), RecipeError> {
        match expression {
            NumberExpr::Literal { value } if !value.is_finite() => {
                return Err(invalid("expression.literal", "finite value required"));
            }
            NumberExpr::Parameter { name } if !self.parameters.contains_key(name) => {
                return Err(invalid(
                    "expression.parameter",
                    format!("unknown parameter: {name}"),
                ));
            }
            NumberExpr::Canvas { fraction, .. } if !fraction.is_finite() => {
                return Err(invalid("expression.canvas", "finite fraction required"));
            }
            NumberExpr::Ordinal {} if scope.is_none() => {
                return Err(invalid(
                    "expression.ordinal",
                    "requires for_each item scope",
                ));
            }
            NumberExpr::ItemNumber { field } => {
                check_name(field, "expression.item_number")?;
                let items = scope.ok_or_else(|| {
                    invalid("expression.item_number", "requires for_each item scope")
                })?;
                if items.iter().any(|item| !item.numbers.contains_key(field)) {
                    return Err(invalid(
                        "expression.item_number",
                        format!("missing item number: {field}"),
                    ));
                }
            }
            NumberExpr::Add { left, right }
            | NumberExpr::Multiply { left, right }
            | NumberExpr::Min { left, right }
            | NumberExpr::Max { left, right } => {
                self.number_refs(left, scope)?;
                self.number_refs(right, scope)?;
            }
            NumberExpr::Clamp {
                value,
                minimum,
                maximum,
            } => {
                self.number_refs(value, scope)?;
                self.number_refs(minimum, scope)?;
                self.number_refs(maximum, scope)?;
            }
            NumberExpr::Map {
                value,
                input,
                output,
                ..
            } => {
                if !input.iter().chain(output).all(|v| v.is_finite())
                    || input[0] >= input[1]
                    || !(input[1] - input[0]).is_finite()
                    || !(output[1] - output[0]).is_finite()
                {
                    return Err(invalid(
                        "expression.map",
                        "finite increasing input domain required",
                    ));
                }
                self.number_refs(value, scope)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn text_refs(
        &self,
        expression: &TextExpr,
        scope: Option<&[RecipeItem]>,
    ) -> Result<(), RecipeError> {
        match expression {
            TextExpr::Slot { name } if !self.request.content.text.contains_key(name) => {
                return Err(invalid(
                    "content.text",
                    format!("missing text slot: {name}"),
                ));
            }
            TextExpr::ItemText { field } => {
                check_name(field, "expression.item_text")?;
                let items = scope.ok_or_else(|| {
                    invalid("expression.item_text", "requires for_each item scope")
                })?;
                if items.iter().any(|item| !item.text.contains_key(field)) {
                    return Err(invalid(
                        "expression.item_text",
                        format!("missing item text: {field}"),
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn transform_refs(
        &self,
        transform: &RecipeTransform,
        scope: Option<&[RecipeItem]>,
    ) -> Result<(), RecipeError> {
        for number in [
            &transform.x,
            &transform.y,
            &transform.rotation,
            &transform.scale_x,
            &transform.scale_y,
            &transform.opacity,
        ] {
            self.number_refs(number, scope)?;
        }
        Ok(())
    }
    fn tracks_refs(
        &self,
        tracks: &[RecipeTrack],
        scope: Option<&[RecipeItem]>,
    ) -> Result<(), RecipeError> {
        let mut properties = BTreeSet::new();
        for track in tracks {
            if !properties.insert(track.property) || track.keyframes.is_empty() {
                return Err(invalid(
                    "animations",
                    "unique properties and nonempty keyframes required",
                ));
            }
            let mut previous = None;
            for key in &track.keyframes {
                let frame = self.frame(&key.at)?;
                if previous.is_some_and(|previous| previous >= frame) {
                    return Err(invalid(
                        "animations",
                        "strictly increasing keyframe times required",
                    ));
                }
                previous = Some(frame);
                self.number_refs(&key.value, scope)?;
            }
        }
        Ok(())
    }
    fn node_refs(
        &self,
        nodes: &[RecipeNode],
        scope: Option<&[RecipeItem]>,
    ) -> Result<(), RecipeError> {
        let mut roles = BTreeSet::new();
        for node in nodes {
            let role = match node {
                RecipeNode::Layer { layer } => &layer.role,
                RecipeNode::Group { role, .. }
                | RecipeNode::ForEach { role, .. }
                | RecipeNode::BarChart { role, .. } => role,
            };
            check_name(role, "nodes.role")?;
            if !roles.insert(role) {
                return Err(invalid("nodes.role", "duplicate sibling role"));
            }
            match node {
                RecipeNode::Layer { layer } => {
                    self.color(&layer.color)?;
                    self.window(&layer.window)?;
                    self.transform_refs(&layer.transform, scope)?;
                    self.tracks_refs(&layer.animations, scope)?;
                    match &layer.content {
                        RecipeContent::Rect {
                            width,
                            height,
                            radius,
                        } => {
                            for number in [width, height, radius] {
                                self.number_refs(number, scope)?;
                            }
                        }
                        RecipeContent::Circle { radius }
                        | RecipeContent::Particles { radius, .. } => {
                            self.number_refs(radius, scope)?
                        }
                        RecipeContent::Text {
                            text,
                            font,
                            size,
                            max_width,
                        } => {
                            self.text_refs(text, scope)?;
                            self.number_refs(size, scope)?;
                            self.number_refs(max_width, scope)?;
                            if !self.request.fonts.iter().any(|asset| asset.id == *font) {
                                return Err(invalid(
                                    "content.font",
                                    format!("missing font: {font}"),
                                ));
                            }
                        }
                        RecipeContent::Image {
                            asset,
                            width,
                            height,
                        }
                        | RecipeContent::Svg {
                            asset,
                            width,
                            height,
                        } => {
                            self.number_refs(width, scope)?;
                            self.number_refs(height, scope)?;
                            if !self.request.assets.iter().any(|input| input.id == *asset) {
                                return Err(invalid(
                                    "content.asset",
                                    format!("missing asset: {asset}"),
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                RecipeNode::Group {
                    transform,
                    window,
                    animations,
                    nodes,
                    ..
                } => {
                    self.window(window)?;
                    self.transform_refs(transform, scope)?;
                    self.tracks_refs(animations, scope)?;
                    self.node_refs(nodes, scope)?;
                }
                RecipeNode::ForEach { items, nodes, .. } => {
                    self.node_refs(nodes, Some(self.items(items)?))?
                }
                RecipeNode::BarChart {
                    items,
                    value_field,
                    bounds,
                    domain,
                    color,
                    gap,
                    ..
                } => {
                    self.color(color)?;
                    check_name(value_field, "bar_chart.value_field")?;
                    if !domain.iter().all(|v| v.is_finite())
                        || domain[0] < 0.0
                        || domain[0] >= domain[1]
                    {
                        return Err(invalid(
                            "bar_chart.domain",
                            "nonnegative finite increasing domain required",
                        ));
                    }
                    for number in [&bounds.x, &bounds.y, &bounds.width, &bounds.height, gap] {
                        self.number_refs(number, scope)?;
                    }
                    for item in self.items(items)? {
                        let value = *item.numbers.get(value_field).ok_or_else(|| {
                            invalid("bar_chart.value_field", "missing item value")
                        })?;
                        if value < domain[0] || value > domain[1] {
                            return Err(invalid(
                                "bar_chart.value",
                                "value outside declared domain",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn number(
        &self,
        expression: &NumberExpr,
        item: Option<ItemContext<'_>>,
    ) -> Result<f64, RecipeError> {
        let value = match expression {
            NumberExpr::Literal { value } => *value,
            NumberExpr::Parameter { name } => *self.parameters.get(name).ok_or_else(|| {
                invalid("expression.parameter", format!("unknown parameter: {name}"))
            })?,
            NumberExpr::Canvas { axis, fraction } => {
                f64::from(match axis {
                    CanvasAxis::Width => self.request.canvas.width,
                    CanvasAxis::Height => self.request.canvas.height,
                }) * fraction
            }
            NumberExpr::Ordinal {} => {
                item.ok_or_else(|| invalid("expression.ordinal", "requires for_each item scope"))?
                    .ordinal as f64
            }
            NumberExpr::ItemNumber { field } => *item
                .ok_or_else(|| invalid("expression.item_number", "requires for_each item scope"))?
                .item
                .numbers
                .get(field)
                .ok_or_else(|| {
                    invalid(
                        "expression.item_number",
                        format!("missing item number: {field}"),
                    )
                })?,
            NumberExpr::Add { left, right } => {
                self.number(left, item)? + self.number(right, item)?
            }
            NumberExpr::Multiply { left, right } => {
                self.number(left, item)? * self.number(right, item)?
            }
            NumberExpr::Min { left, right } => {
                self.number(left, item)?.min(self.number(right, item)?)
            }
            NumberExpr::Max { left, right } => {
                self.number(left, item)?.max(self.number(right, item)?)
            }
            NumberExpr::Clamp {
                value,
                minimum,
                maximum,
            } => {
                let minimum = self.number(minimum, item)?;
                let maximum = self.number(maximum, item)?;
                if minimum > maximum {
                    return Err(invalid("expression.clamp", "minimum exceeds maximum"));
                }
                self.number(value, item)?.clamp(minimum, maximum)
            }
            NumberExpr::Map {
                value,
                input,
                output,
                clamp,
            } => {
                if !input.iter().chain(output).all(|v| v.is_finite())
                    || input[0] >= input[1]
                    || !(input[1] - input[0]).is_finite()
                    || !(output[1] - output[0]).is_finite()
                {
                    return Err(invalid(
                        "expression.map",
                        "finite increasing input domain required",
                    ));
                }
                let value = self.number(value, item)?;
                // Preserve authored endpoints before arithmetic that can lose a small final offset.
                if value == input[0] || (*clamp && value < input[0]) {
                    return Ok(output[0]);
                }
                if value == input[1] || (*clamp && value > input[1]) {
                    return Ok(output[1]);
                }
                let distance = value - input[0];
                if !distance.is_finite() {
                    return Err(invalid("expression.map", "unrepresentable input distance"));
                }
                let t = distance / (input[1] - input[0]);
                if !t.is_finite() {
                    return Err(invalid("expression.map", "unrepresentable mapped ratio"));
                }
                output[0] + t * (output[1] - output[0])
            }
        };
        if value.is_finite() {
            Ok(value)
        } else {
            Err(invalid("expression", "non-finite numeric result"))
        }
    }
    fn color(&self, expression: &ColorExpr) -> Result<[f32; 4], RecipeError> {
        let color = match expression {
            ColorExpr::Literal { value } => *value,
            ColorExpr::Token { name } => *self
                .request
                .theme
                .get(name)
                .ok_or_else(|| invalid("theme", format!("missing color token: {name}")))?,
        };
        if color_valid(&color) {
            Ok(color)
        } else {
            Err(invalid("color", "finite RGBA channels in [0,1] required"))
        }
    }
    fn text(
        &self,
        expression: &TextExpr,
        item: Option<ItemContext<'_>>,
    ) -> Result<String, RecipeError> {
        Ok(match expression {
            TextExpr::Literal { value } => value.clone(),
            TextExpr::Slot { name } => self
                .request
                .content
                .text
                .get(name)
                .ok_or_else(|| invalid("content.text", format!("missing text slot: {name}")))?
                .clone(),
            TextExpr::ItemText { field } => item
                .ok_or_else(|| invalid("content.item_text", "requires for_each item scope"))?
                .item
                .text
                .get(field)
                .ok_or_else(|| invalid("content.item_text", format!("missing item text: {field}")))?
                .clone(),
        })
    }
    fn frame(&self, expression: &FrameExpr) -> Result<u64, RecipeError> {
        let value =
            match expression {
                FrameExpr::Frame { frame } => return Ok(*frame),
                FrameExpr::Event { name, offset } => {
                    i128::from(*self.request.timeline.events.get(name).ok_or_else(|| {
                        invalid("timeline.events", format!("missing event: {name}"))
                    })?) + i128::from(*offset)
                }
                FrameExpr::EndBefore { frames } => {
                    i128::from(self.request.timeline.duration_frames) - i128::from(*frames)
                }
            };
        u64::try_from(value).map_err(|_| {
            invalid(
                "timeline",
                "event offset is outside representable frame range",
            )
        })
    }
    fn window(&self, window: &RecipeWindow) -> Result<(u64, Option<u64>), RecipeError> {
        let start = self.frame(&window.start)?;
        let end = window
            .end
            .as_ref()
            .map(|value| self.frame(value))
            .transpose()?;
        if start >= end.unwrap_or(self.request.timeline.duration_frames)
            || end.unwrap_or(self.request.timeline.duration_frames)
                > self.request.timeline.duration_frames
        {
            return Err(invalid(
                "window",
                "nonempty half-open window inside duration required",
            ));
        }
        Ok((start, end))
    }
    fn transform(
        &self,
        transform: &RecipeTransform,
        item: Option<ItemContext<'_>>,
    ) -> Result<Transform, RecipeError> {
        Ok(Transform {
            x: self.number(&transform.x, item)?,
            y: self.number(&transform.y, item)?,
            rotation_degrees: self.number(&transform.rotation, item)?,
            scale_x: self.number(&transform.scale_x, item)?,
            scale_y: self.number(&transform.scale_y, item)?,
            opacity: self.number(&transform.opacity, item)?,
            // Authoring1 has no transform anchor and retains origin-based placement.
            anchor: None,
        })
    }
    fn tracks(
        &self,
        tracks: &[RecipeTrack],
        item: Option<ItemContext<'_>>,
    ) -> Result<Vec<Track>, RecipeError> {
        tracks
            .iter()
            .map(|track| {
                Ok(Track {
                    property: track.property,
                    keyframes: track
                        .keyframes
                        .iter()
                        .map(|key| {
                            Ok(Keyframe {
                                frame: self.frame(&key.at)?,
                                value: self.number(&key.value, item)?,
                                easing: key.easing,
                            })
                        })
                        .collect::<Result<_, RecipeError>>()?,
                })
            })
            .collect()
    }
    fn items(&self, name: &str) -> Result<&[RecipeItem], RecipeError> {
        self.request
            .content
            .items
            .get(name)
            .map(Vec::as_slice)
            .ok_or_else(|| invalid("content.items", format!("missing item collection: {name}")))
    }
}

#[derive(Default, Clone, Copy)]
struct Cost {
    layers: u128,
    compositions: u128,
    bytes: u128,
    visits: u128,
}
impl Cost {
    fn add(&mut self, other: Self) -> Result<(), RecipeError> {
        self.layers = self
            .layers
            .checked_add(other.layers)
            .ok_or_else(|| limit("expanded members", MAX_MEMBERS))?;
        self.compositions = self
            .compositions
            .checked_add(other.compositions)
            .ok_or_else(|| limit("compositions", MAX_COMPOSITIONS))?;
        self.bytes = self
            .bytes
            .checked_add(other.bytes)
            .ok_or_else(|| limit("expanded bytes", 16 * 1024 * 1024))?;
        self.visits = self
            .visits
            .checked_add(other.visits)
            .ok_or_else(|| limit("control visits", MAX_CONTROL_VISITS))?;
        self.check()
    }
    fn multiply(mut self, n: usize) -> Result<Self, RecipeError> {
        self.layers = self
            .layers
            .checked_mul(n as u128)
            .ok_or_else(|| limit("expanded members", MAX_MEMBERS))?;
        self.compositions = self
            .compositions
            .checked_mul(n as u128)
            .ok_or_else(|| limit("compositions", MAX_COMPOSITIONS))?;
        self.bytes = self
            .bytes
            .checked_mul(n as u128)
            .ok_or_else(|| limit("expanded bytes", 16 * 1024 * 1024))?;
        self.visits = self
            .visits
            .checked_mul(n as u128)
            .ok_or_else(|| limit("control visits", MAX_CONTROL_VISITS))?;
        self.check()?;
        Ok(self)
    }
    fn check(&self) -> Result<(), RecipeError> {
        if self.layers > MAX_MEMBERS {
            return Err(limit("expanded members", MAX_MEMBERS));
        }
        if self.compositions > MAX_COMPOSITIONS {
            return Err(limit("compositions", MAX_COMPOSITIONS));
        }
        if self.bytes > 16 * 1024 * 1024 {
            return Err(limit("expanded bytes", 16 * 1024 * 1024));
        }
        if self.visits > MAX_CONTROL_VISITS {
            return Err(limit("control visits", MAX_CONTROL_VISITS));
        }
        Ok(())
    }
}

fn cost(nodes: &[RecipeNode], context: &Context<'_>, text_max: usize) -> Result<Cost, RecipeError> {
    let mut total = Cost::default();
    for node in nodes {
        let current = match node {
            RecipeNode::Layer { layer } => Cost {
                layers: 1,
                compositions: 0,
                bytes: (encoded(layer, MAX_SOURCE_BYTES, "source bytes")?.len()
                    + 2048
                    + if matches!(layer.content, RecipeContent::Text { .. }) {
                        text_max
                    } else {
                        0
                    }) as u128,
                visits: 1,
            },
            RecipeNode::Group { nodes, .. } => {
                let mut children = cost(nodes, context, text_max)?;
                children.add(Cost {
                    layers: 1,
                    compositions: 1,
                    bytes: 4096,
                    visits: 1,
                })?;
                children
            }
            RecipeNode::ForEach { items, nodes, .. } => {
                let count = context.items(items)?.len();
                let mut result = cost(nodes, context, text_max)?.multiply(count)?;
                result.add(Cost {
                    visits: count as u128 + 1,
                    ..Cost::default()
                })?;
                result
            }
            RecipeNode::BarChart { items, .. } => {
                let mut result = Cost {
                    layers: 1,
                    compositions: 0,
                    bytes: 4096,
                    visits: 1,
                }
                .multiply(context.items(items)?.len())?;
                result.add(Cost {
                    visits: 1,
                    ..Cost::default()
                })?;
                result
            }
        };
        total.add(current)?;
    }
    Ok(total)
}

fn initial_context<'a>(
    definition: &'a RecipeDefinition,
    request: &'a RecipeRequest,
) -> Result<Context<'a>, RecipeError> {
    if definition.authoring_version != AUTHORING_VERSION
        || request.authoring_version != AUTHORING_VERSION
    {
        return Err(invalid(
            "authoring_version",
            "only authoring version1 is supported",
        ));
    }
    check_name(&definition.id, "definition.id")?;
    check_name(&request.instance_id, "instance_id")?;
    if definition.revision == 0
        || request.recipe.id != definition.id
        || request.recipe.revision != definition.revision
    {
        return Err(invalid(
            "recipe",
            "exact nonzero recipe ID/revision required",
        ));
    }
    if request.timeline.duration_frames == 0 {
        return Err(invalid(
            "timeline.duration_frames",
            "positive duration required",
        ));
    }
    if definition.parameters.len() > 64 || request.parameters.len() > 64 || request.theme.len() > 64
    {
        return Err(limit("parameter/token entries", 64));
    }
    let supported = supported_capabilities();
    let mut capabilities = BTreeSet::new();
    for capability in &definition.required_capabilities {
        if !capabilities.insert(*capability) {
            return Err(invalid("required_capabilities", "duplicate capability"));
        }
        if !supported.contains(capability) {
            return Err(invalid(
                "required_capabilities",
                format!("unsupported capability: {capability:?}"),
            ));
        }
    }
    let mut parameters = BTreeMap::new();
    for (name, spec) in &definition.parameters {
        check_name(name, "parameters")?;
        if ![spec.minimum, spec.maximum, spec.default]
            .iter()
            .all(|v| v.is_finite())
            || spec.minimum > spec.default
            || spec.default > spec.maximum
        {
            return Err(invalid(
                "parameters",
                "finite ordered minimum/default/maximum required",
            ));
        }
        let value = *request.parameters.get(name).unwrap_or(&spec.default);
        if !value.is_finite() || value < spec.minimum || value > spec.maximum {
            return Err(invalid(
                "parameters",
                format!("parameter outside declared range: {name}"),
            ));
        }
        parameters.insert(name.clone(), value);
    }
    for name in request.parameters.keys() {
        if !definition.parameters.contains_key(name) {
            return Err(invalid("parameters", format!("unknown parameter: {name}")));
        }
    }
    for (name, color) in &request.theme {
        check_name(name, "theme")?;
        if !color_valid(color) {
            return Err(invalid("theme", "finite RGBA channels in [0,1] required"));
        }
    }
    if request.timeline.events.len() > 1024 {
        return Err(limit("timeline events", 1024));
    }
    for (name, frame) in &request.timeline.events {
        check_name(name, "timeline.events")?;
        if *frame > request.timeline.duration_frames {
            return Err(invalid("timeline.events", "event exceeds duration"));
        }
    }
    let mut item_count = 0usize;
    for (name, items) in &request.content.items {
        check_name(name, "content.items")?;
        if items.len() > MAX_REPEAT {
            return Err(limit("collection items", MAX_REPEAT as u128));
        }
        item_count = item_count.saturating_add(items.len());
        if item_count > MAX_ITEMS {
            return Err(limit("content items", MAX_ITEMS as u128));
        }
        let mut ids = BTreeSet::new();
        for item in items {
            check_name(&item.id, "content.items.id")?;
            if !ids.insert(&item.id) {
                return Err(invalid("content.items.id", "duplicate stable item ID"));
            }
            if item.numbers.len() > 64 || item.text.len() > 64 {
                return Err(limit("item fields", 64));
            }
            for (field, value) in &item.numbers {
                check_name(field, "item.numbers")?;
                if !value.is_finite() {
                    return Err(invalid("item.numbers", "finite values required"));
                }
            }
            for field in item.text.keys() {
                check_name(field, "item.text")?;
            }
        }
    }
    if request.content.text.len() > 1024 || request.content.items.len() > 1024 {
        return Err(limit("content slots", 1024));
    }
    for name in request.content.text.keys() {
        check_name(name, "content.text")?;
    }
    Ok(Context {
        request,
        parameters,
    })
}

struct Builder<'a> {
    context: Context<'a>,
    compositions: Vec<Composition>,
    bindings: Vec<SemanticBinding>,
    diagnostics: Vec<RecipeDiagnostic>,
    identities: BTreeMap<String, Vec<String>>,
}
impl Builder<'_> {
    fn id(&mut self, path: &[String]) -> Result<String, RecipeError> {
        let readable = path.join(".");
        let id = if readable.len() <= 128 {
            readable
        } else {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"rve-recipe-id-v1");
            for part in path {
                hasher.update(&(part.len() as u64).to_le_bytes());
                hasher.update(part.as_bytes());
            }
            format!("r.h.{}", hasher.finalize().to_hex())
        };
        if self.identities.insert(id.clone(), path.to_vec()).is_some() {
            return Err(invalid(
                "nodes.role",
                "duplicate generated member ID or digest collision",
            ));
        }
        self.bindings.push(SemanticBinding {
            role: path.join("/"),
            member_id: id.clone(),
        });
        Ok(id)
    }
    fn seed(&self, path: &[String]) -> u64 {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"rve-recipe-seed-v1");
        hasher.update(&self.context.request.seed.to_le_bytes());
        for part in path {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
        u64::from_le_bytes(
            hasher.finalize().as_bytes()[..8]
                .try_into()
                .expect("fixed eight-byte prefix"),
        )
    }
    fn nodes(
        &mut self,
        nodes: &[RecipeNode],
        path: &[String],
        item: Option<ItemContext<'_>>,
    ) -> Result<Vec<Layer>, RecipeError> {
        let mut output = Vec::new();
        for node in nodes {
            match node {
                RecipeNode::Layer { layer } => {
                    check_name(&layer.role, "nodes.role")?;
                    let mut own = path.to_vec();
                    own.push(layer.role.clone());
                    output.push(self.layer(layer, &own, item)?);
                }
                RecipeNode::ForEach { role, items, nodes } => {
                    check_name(role, "nodes.role")?;
                    let request = self.context.request;
                    let collection = request
                        .content
                        .items
                        .get(items)
                        .ok_or_else(|| invalid("content.items", "missing item collection"))?;
                    for (ordinal, entry) in collection.iter().enumerate() {
                        let mut own = path.to_vec();
                        own.extend([role.clone(), entry.id.clone()]);
                        output.extend(self.nodes(
                            nodes,
                            &own,
                            Some(ItemContext {
                                item: entry,
                                ordinal,
                            }),
                        )?);
                    }
                }
                RecipeNode::Group {
                    role,
                    transform,
                    window,
                    animations,
                    nodes,
                } => {
                    check_name(role, "nodes.role")?;
                    let mut own = path.to_vec();
                    own.push(role.clone());
                    let mut composition_path = vec!["c".into()];
                    composition_path.extend(own.clone());
                    let composition = self.id(&composition_path)?;
                    let id = self.id(&own)?;
                    let layers = self.nodes(nodes, &own, item)?;
                    self.compositions.push(Composition {
                        id: composition.clone(),
                        width: self.context.request.canvas.width,
                        height: self.context.request.canvas.height,
                        duration_frames: self.context.request.timeline.duration_frames,
                        seed: self.seed(&own),
                        background: [0.0; 4],
                        // Legacy authoring inherits the root font scope.
                        font_scope: None,
                        layers,
                        camera: None,
                        rig: None,
                        // Authoring 1 groups retain their frozen ordinary Scene10 owner semantics.
                        pixel_canvas: None,
                    });
                    let (start_frame, end_frame) = self.context.window(window)?;
                    let mut layer = empty_layer(id, Content::Composition { composition }, [1.0; 4]);
                    layer.transform = self.context.transform(transform, item)?;
                    layer.start_frame = start_frame;
                    layer.end_frame = end_frame;
                    layer.animations = self.context.tracks(animations, item)?;
                    output.push(layer);
                }
                RecipeNode::BarChart {
                    role,
                    items,
                    value_field,
                    bounds,
                    domain,
                    color,
                    gap,
                } => {
                    check_name(role, "nodes.role")?;
                    if !domain.iter().all(|v| v.is_finite())
                        || domain[0] < 0.0
                        || domain[0] >= domain[1]
                    {
                        return Err(invalid(
                            "bar_chart.domain",
                            "nonnegative finite increasing domain required",
                        ));
                    }
                    let x = self.context.number(&bounds.x, item)?;
                    let y = self.context.number(&bounds.y, item)?;
                    let width = self.context.number(&bounds.width, item)?;
                    let height = self.context.number(&bounds.height, item)?;
                    let gap = self.context.number(gap, item)?;
                    let color = self.context.color(color)?;
                    if width <= 0.0 || height <= 0.0 || gap < 0.0 {
                        return Err(invalid(
                            "bar_chart.bounds",
                            "positive dimensions and nonnegative gap required",
                        ));
                    }
                    let request = self.context.request;
                    let collection = request
                        .content
                        .items
                        .get(items)
                        .ok_or_else(|| invalid("content.items", "missing item collection"))?;
                    if collection.is_empty() {
                        continue;
                    }
                    let cell = width / collection.len() as f64;
                    if gap >= cell {
                        return Err(invalid(
                            "bar_chart.gap",
                            "gap must be smaller than each cell",
                        ));
                    }
                    for (ordinal, entry) in collection.iter().enumerate() {
                        let value = *entry.numbers.get(value_field).ok_or_else(|| {
                            invalid("bar_chart.value_field", "missing item value")
                        })?;
                        if value < domain[0] || value > domain[1] {
                            return Err(invalid(
                                "bar_chart.value",
                                "value outside declared domain",
                            ));
                        }
                        let extent = (value - domain[0]) / (domain[1] - domain[0]) * height;
                        let mut own = path.to_vec();
                        own.extend([role.clone(), entry.id.clone()]);
                        let id = self.id(&own)?;
                        let mut layer = empty_layer(
                            id,
                            Content::Rect {
                                width: cell - gap,
                                height: if extent == 0.0 { 1.0 } else { extent },
                                radius: 0.0,
                            },
                            color,
                        );
                        layer.transform.x = x + ordinal as f64 * cell + gap / 2.0;
                        layer.transform.y = y + height - extent;
                        if extent == 0.0 {
                            layer.transform.scale_y = 0.0;
                        }
                        output.push(layer);
                    }
                }
            }
        }
        Ok(output)
    }
    fn layer(
        &mut self,
        template: &RecipeLayer,
        path: &[String],
        item: Option<ItemContext<'_>>,
    ) -> Result<Layer, RecipeError> {
        let id = self.id(path)?;
        let seed = self.seed(path);
        let content = match &template.content {
            RecipeContent::Rect {
                width,
                height,
                radius,
            } => Content::Rect {
                width: self.context.number(width, item)?,
                height: self.context.number(height, item)?,
                radius: self.context.number(radius, item)?,
            },
            RecipeContent::Circle { radius } => Content::Circle {
                radius: self.context.number(radius, item)?,
            },
            RecipeContent::Text {
                text,
                font,
                size,
                max_width,
            } => Content::Text {
                text: self.context.text(text, item)?,
                font: font.clone(),
                size: self.context.number(size, item)?,
                max_width: self.context.number(max_width, item)?,
            },
            RecipeContent::Image {
                asset,
                width,
                height,
            } => Content::Image {
                asset: asset.clone(),
                width: self.context.number(width, item)?,
                height: self.context.number(height, item)?,
            },
            RecipeContent::Svg {
                asset,
                width,
                height,
            } => Content::Svg {
                asset: asset.clone(),
                width: self.context.number(width, item)?,
                height: self.context.number(height, item)?,
            },
            RecipeContent::Vector { shape } => Content::Vector {
                shape: shape.clone(),
            },
            RecipeContent::LiquidField { field } => Content::LiquidField {
                field: field.clone(),
            },
            RecipeContent::Particles { emitter, radius } => {
                let mut emitter = emitter.clone();
                emitter.seed ^= seed;
                Content::Particles {
                    emitter,
                    radius: self.context.number(radius, item)?,
                }
            }
        };
        let mut layer = empty_layer(id, content, self.context.color(&template.color)?);
        layer.transform = self.context.transform(&template.transform, item)?;
        (layer.start_frame, layer.end_frame) = self.context.window(&template.window)?;
        layer.animations = self.context.tracks(&template.animations, item)?;
        layer.gradient = template.gradient.clone();
        layer.mask = template.mask.clone();
        layer.effects = template.effects.clone();
        layer.motion_path = template.motion_path.clone();
        layer.depth = template.depth.clone();
        layer.text_motion = template.text_motion.clone();
        layer.karaoke = template.karaoke.clone();
        layer.backdrop = template.backdrop.clone();
        for (index, effect) in layer.effects.iter_mut().enumerate() {
            match effect {
                rve_scene::Effect::Grain {
                    seed: effect_seed, ..
                }
                | rve_scene::Effect::Displacement {
                    seed: effect_seed, ..
                } => *effect_seed ^= seed.wrapping_add(index as u64),
                _ => {}
            }
        }
        if let Some(refraction) = layer
            .backdrop
            .as_mut()
            .and_then(|value| value.refraction.as_mut())
        {
            refraction.seed ^= seed;
        }
        if let Content::Text { text, .. } = &layer.content {
            self.diagnostics.push(RecipeDiagnostic::TextRequiresReview {
                member_id: layer.id.clone(),
                characters: text.chars().count(),
                authored_window_frames: layer
                    .end_frame
                    .unwrap_or(self.context.request.timeline.duration_frames)
                    - layer.start_frame,
            });
        }
        Ok(layer)
    }
}

fn empty_layer(id: String, content: Content, color: [f32; 4]) -> Layer {
    Layer {
        id,
        content,
        color,
        transform: Transform::default(),
        animations: Vec::new(),
        start_frame: 0,
        end_frame: None,
        gradient: None,
        mask: None,
        effects: Vec::new(),
        timeline: None,
        motion_path: None,
        depth: None,
        text_motion: None,
        karaoke: None,
        rig_attachment: None,
        rig_playback: None,
        backdrop: None,
        geometry: None,
        sampling: None,
        // Frozen authoring1 never synthesizes the newer audio-driver field.
        audio_driver: None,
        clip_clock: None,
        // Frozen Compiler1 never creates the later Canvas text layout policy.
        text_layout: None,
    }
}

pub fn compile(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
) -> Result<RecipeResult, RecipeError> {
    preflight_ast(definition)?;
    // Public source Serde streams a frozen borrowed projection into this writer before owned readback.
    let definition_bytes = encoded(definition, MAX_SOURCE_BYTES, "definition bytes")?;
    let request_bytes = encoded(request, MAX_SOURCE_BYTES, "request bytes")?;
    require_source_round_trip(definition, &definition_bytes, "definition")?;
    require_source_round_trip(request, &request_bytes, "request")?;
    let context = initial_context(definition, request)?;
    // Validate all source branches once, including bodies whose current collection has zero items.
    context.node_refs(&definition.nodes, None)?;
    let text_max = request
        .content
        .text
        .values()
        .map(String::len)
        .chain(
            request
                .content
                .items
                .values()
                .flatten()
                .flat_map(|item| item.text.values().map(String::len)),
        )
        .max()
        .unwrap_or(0);
    let _admitted = cost(&definition.nodes, &context, text_max)?;
    let background = context.color(&definition.background)?;
    let mut builder = Builder {
        context,
        compositions: Vec::new(),
        bindings: Vec::new(),
        diagnostics: Vec::new(),
        identities: BTreeMap::new(),
    };
    let layers = builder.nodes(
        &definition.nodes,
        &["r".into(), request.instance_id.clone()],
        None,
    )?;
    let scene = Scene {
        authoring: None,
        authoring_instances: vec![],
        schema_version: 10,
        name: request.name.clone(),
        width: request.canvas.width,
        height: request.canvas.height,
        fps: request.canvas.fps,
        duration_frames: request.timeline.duration_frames,
        seed: request.seed,
        background,
        fonts: request.fonts.clone(),
        // Authoring 1 keeps its legacy global font behavior.
        font_scope: None,
        assets: request.assets.clone(),
        audio: request.audio.clone(),
        layers,
        compositions: builder.compositions,
        camera: None,
        rig: None,
        output: request.output.clone(),
    };
    scene.validate().map_err(|errors| {
        invalid(
            "scene",
            errors
                .into_iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;
    let scene_bytes = encoded(
        &scene,
        ResourceLimits::default().max_scene_bytes as usize,
        "expanded scene bytes",
    )?;
    let mut source = blake3::Hasher::new();
    source.update(COMPILER_VERSION.as_bytes());
    for bytes in [&definition_bytes, &request_bytes] {
        source.update(&(bytes.len() as u64).to_le_bytes());
        source.update(bytes);
    }
    Ok(RecipeResult {
        scene,
        receipt: RecipeReceipt {
            recipe: request.recipe.clone(),
            compiler_version: COMPILER_VERSION.into(),
            source_hash: source.finalize().to_hex().to_string(),
            instance_id: request.instance_id.clone(),
            generated_members_digest: blake3::hash(&scene_bytes).to_hex().to_string(),
            bindings: builder.bindings,
        },
        diagnostics: builder.diagnostics,
    })
}

/// Expand Compiler1 data, then apply explicitly identified bounded Scene11 modifiers.
pub fn compile_with_boil(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    overlay: &BoilOverlay,
) -> Result<BoilRecipeResult, RecipeError> {
    compile_with_boil_and_timing(definition, request, overlay, TimingSource::None)
}

/// Apply timing first and then Scene11 geometry without widening either source format.
pub fn compile_with_boil_and_timing(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    overlay: &BoilOverlay,
    timing: TimingSource<'_>,
) -> Result<BoilRecipeResult, RecipeError> {
    let overlay_bytes = encoded(overlay, MAX_SOURCE_BYTES, "boil overlay bytes")?;
    require_source_round_trip(overlay, &overlay_bytes, "boil overlay")?;
    validate_boil_overlay(overlay)?;
    let prepared = compile_flexible_input(&FlexibleRecomposeInput {
        definition,
        request,
        timing,
    })?;
    let result = prepared.result;
    let mut scene = result.scene;
    // Scene10 is frozen; Scene11 explicitly admits geometry on existing layer records.
    scene.schema_version = 11;
    for binding in &overlay.bindings {
        let mut path = vec!["r".to_string(), request.instance_id.clone()];
        path.extend(binding.member_path.iter().cloned());
        let role = path.join("/");
        let id = result
            .receipt
            .bindings
            .iter()
            .find(|entry| entry.role == role)
            .map(|entry| entry.member_id.as_str())
            .ok_or_else(|| {
                invalid(
                    "boil.member_path",
                    format!("expanded target not found: {role}"),
                )
            })?;
        let mut matched = scene
            .layers
            .iter_mut()
            .chain(
                scene
                    .compositions
                    .iter_mut()
                    .flat_map(|c| c.layers.iter_mut()),
            )
            .filter(|layer| layer.id == id);
        let target = matched
            .next()
            .ok_or_else(|| invalid("boil.member_path", "target is not a layer"))?;
        if matched.next().is_some() || target.geometry.is_some() {
            return Err(invalid(
                "boil.member_path",
                "target is ambiguous or already has geometry",
            ));
        }
        target.geometry = Some(binding.geometry.clone());
    }
    // Full Scene11 admission checks source/mask kind, inline topology, aliases and work budgets.
    scene.validate().map_err(|errors| {
        invalid(
            "scene",
            errors
                .into_iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;
    let scene_bytes = encoded(
        &scene,
        ResourceLimits::default().max_scene_bytes as usize,
        "expanded scene bytes",
    )?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-recipe-boil-overlay-v1");
    hash_bytes_for_overlay(&mut hash, result.receipt.source_hash.as_bytes());
    hash_bytes_for_overlay(&mut hash, &overlay_bytes);
    if let Some(timing_hash) = &prepared.timing_source_hash {
        // Bind original timing inputs even if distinct overlays yield equal transformed definitions.
        hash.update(b"\0timing\0");
        hash_bytes_for_overlay(&mut hash, timing_hash.as_bytes());
    }
    Ok(BoilRecipeResult {
        scene,
        compiler1_receipt: result.receipt,
        overlay_source_hash: hash.finalize().to_hex().to_string(),
        timing_source_hash: prepared.timing_source_hash,
        scene_digest: blake3::hash(&scene_bytes).to_hex().to_string(),
        diagnostics: result.diagnostics,
    })
}

fn hash_bytes_for_overlay(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn timing_target<'a>(
    nodes: &'a mut [RecipeNode],
    path: &[String],
) -> Result<&'a mut RecipeLayer, RecipeError> {
    let (role, tail) = path
        .split_first()
        .ok_or_else(|| invalid("timing.role_path", "empty path"))?;
    let node = nodes
        .iter_mut()
        .find(|node| match node {
            RecipeNode::Layer { layer } => &layer.role == role,
            RecipeNode::Group { role: name, .. }
            | RecipeNode::ForEach { role: name, .. }
            | RecipeNode::BarChart { role: name, .. } => name == role,
        })
        .ok_or_else(|| invalid("timing.role_path", format!("unknown role: {role}")))?;
    match (node, tail.is_empty()) {
        (RecipeNode::Layer { layer }, true) => Ok(layer),
        (RecipeNode::Group { nodes, .. } | RecipeNode::ForEach { nodes, .. }, false) => {
            timing_target(nodes, tail)
        }
        _ => Err(invalid("timing.role_path", "path must end at a layer")),
    }
}

// Resolve and apply one overlay before validating the complete expanded scene.
fn apply_vector_timing(
    modified: &mut RecipeDefinition,
    request: &RecipeRequest,
    context: &Context<'_>,
    overlay: &RecipeTimingOverlay,
) -> Result<(), RecipeError> {
    let mut resolved = Vec::with_capacity(overlay.bindings.len());
    for binding in &overlay.bindings {
        let start = context.frame(&binding.start)?;
        let end = context.frame(&binding.end)?;
        if start >= end || end >= request.timeline.duration_frames {
            return Err(invalid(
                "timing",
                "reveal keys must increase inside the requested duration",
            ));
        }
        resolved.push((binding, start, end));
    }
    for (binding, start, end) in resolved {
        let layer = timing_target(&mut modified.nodes, &binding.role_path)?;
        let RecipeContent::Vector { shape } = &mut layer.content else {
            return Err(invalid("timing.role_path", "target must be a vector layer"));
        };
        if shape.stroke.is_none() {
            return Err(invalid(
                "timing.role_path",
                "reveal requires a stroked vector",
            ));
        }
        // Timing is deliberately a two-key forward linear reveal; other tracks stay authored data.
        shape.reveal = Some(rve_scene::VectorReveal {
            keyframes: vec![
                rve_scene::VectorRevealKeyframe {
                    frame: start,
                    range: rve_scene::vector::RevealRange {
                        start: 0.0,
                        end: 0.0,
                    },
                    easing: rve_scene::Easing::Linear,
                },
                rve_scene::VectorRevealKeyframe {
                    frame: end,
                    range: rve_scene::vector::RevealRange {
                        start: 0.0,
                        end: 1.0,
                    },
                    easing: rve_scene::Easing::Linear,
                },
            ],
        });
    }
    Ok(())
}

// Resolve and apply one overlay before validating the complete expanded scene.
fn apply_liquid_timing(
    modified: &mut RecipeDefinition,
    request: &RecipeRequest,
    context: &Context<'_>,
    overlay: &LiquidTimingOverlay,
) -> Result<(), RecipeError> {
    let mut resolved = Vec::with_capacity(overlay.bindings.len());
    for binding in &overlay.bindings {
        let frames = binding
            .frames
            .iter()
            .map(|frame| context.frame(frame))
            .collect::<Result<Vec<_>, _>>()?;
        if frames.windows(2).any(|pair| pair[0] >= pair[1])
            || frames
                .last()
                .is_some_and(|frame| *frame >= request.timeline.duration_frames)
        {
            return Err(invalid(
                "liquid_timing.frames",
                "keys must increase inside the requested duration",
            ));
        }
        resolved.push((binding, frames));
    }
    for (binding, frames) in resolved {
        let layer = timing_target(&mut modified.nodes, &binding.role_path)?;
        let RecipeContent::LiquidField { field } = &mut layer.content else {
            return Err(invalid(
                "liquid_timing.role_path",
                "target must be a liquid layer",
            ));
        };
        let mut track_count = 0usize;
        for blob in &mut field.blobs {
            for track in &mut blob.animations {
                if track.keyframes.len() != frames.len() {
                    return Err(invalid(
                        "liquid_timing.frames",
                        "every animated blob track must have the same number of keys as the binding",
                    ));
                }
                for (key, frame) in track.keyframes.iter_mut().zip(&frames) {
                    key.frame = *frame;
                }
                track_count += 1;
            }
        }
        if track_count == 0 {
            return Err(invalid(
                "liquid_timing.role_path",
                "target has no animated blob tracks",
            ));
        }
    }
    Ok(())
}

// Resolve and apply one overlay before validating the complete expanded scene.
fn apply_liquid_timing_v2(
    modified: &mut RecipeDefinition,
    request: &RecipeRequest,
    context: &Context<'_>,
    overlay: &LiquidTimingOverlayV2,
) -> Result<(), RecipeError> {
    let mut resolved = Vec::with_capacity(overlay.bindings.len());
    for binding in &overlay.bindings {
        let frames = binding
            .frames
            .iter()
            .map(|frame| context.frame(frame))
            .collect::<Result<Vec<_>, _>>()?;
        if frames.windows(2).any(|pair| pair[0] >= pair[1])
            || frames
                .last()
                .is_some_and(|frame| *frame >= request.timeline.duration_frames)
        {
            return Err(invalid(
                "liquid_timing.frames",
                "keys must increase inside the requested duration",
            ));
        }
        resolved.push((binding, frames));
    }
    for (binding, frames) in resolved {
        let layer = timing_target(&mut modified.nodes, &binding.role_path)?;
        let RecipeContent::LiquidField { field } = &mut layer.content else {
            return Err(invalid(
                "liquid_timing.role_path",
                "target must be a liquid layer",
            ));
        };
        let blob = field
            .blobs
            .get_mut(binding.blob_index as usize)
            .ok_or_else(|| invalid("liquid_timing.blob_index", "blob does not exist"))?;
        let track = blob
            .animations
            .iter_mut()
            .find(|track| track.property == binding.property)
            .ok_or_else(|| {
                invalid(
                    "liquid_timing.property",
                    "blob has no such animated property",
                )
            })?;
        if track.keyframes.len() != frames.len() {
            return Err(invalid(
                "liquid_timing.frames",
                "track key count differs from binding",
            ));
        }
        // Only key times change; values, easing and unrelated blob tracks are retained.
        for (key, frame) in track.keyframes.iter_mut().zip(&frames) {
            key.frame = *frame;
        }
    }
    Ok(())
}

/// Apply a bounded, separately versioned reveal-timing overlay and compile ordinary Scene10.
/// The normal Compiler1 receipt identifies the transformed definition; a second hash
/// binds the original definition, request and overlay as supplied by the caller.
pub fn compile_with_timing(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    overlay: &RecipeTimingOverlay,
) -> Result<TimedRecipeResult, RecipeError> {
    validate_timing_overlay(overlay)?;
    let overlay_bytes = encoded(overlay, MAX_SOURCE_BYTES, "timing source bytes")?;
    require_source_round_trip(overlay, &overlay_bytes, "timing")?;
    // Bound and round-trip the original inputs before cloning, including dormant data.
    preflight_ast(definition)?;
    let definition_bytes = encoded(definition, MAX_SOURCE_BYTES, "definition bytes")?;
    let request_bytes = encoded(request, MAX_SOURCE_BYTES, "request bytes")?;
    require_source_round_trip(definition, &definition_bytes, "definition")?;
    require_source_round_trip(request, &request_bytes, "request")?;
    let context = initial_context(definition, request)?;
    // Original binding references remain valid even when their nodes currently expand to nothing.
    context.node_refs(&definition.nodes, None)?;
    let mut modified = definition.clone();
    apply_vector_timing(&mut modified, request, &context, overlay)?;
    let result = compile(&modified, request)?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-timing-overlay-1\0");
    hash.update(COMPILER_VERSION.as_bytes());
    for bytes in [definition_bytes, request_bytes, overlay_bytes] {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(TimedRecipeResult {
        result,
        timing_source_hash: hash.finalize().to_hex().to_string(),
    })
}

/// Retime the existing keyframes of every animated blob track in each selected liquid layer.
/// The compiler receipt covers the transformed definition; the separate hash binds original inputs.
pub fn compile_with_liquid_timing(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    overlay: &LiquidTimingOverlay,
) -> Result<TimedRecipeResult, RecipeError> {
    validate_liquid_timing_overlay(overlay)?;
    let overlay_bytes = encoded(overlay, MAX_SOURCE_BYTES, "liquid timing source bytes")?;
    require_source_round_trip(overlay, &overlay_bytes, "liquid timing")?;
    preflight_ast(definition)?;
    let definition_bytes = encoded(definition, MAX_SOURCE_BYTES, "definition bytes")?;
    let request_bytes = encoded(request, MAX_SOURCE_BYTES, "request bytes")?;
    require_source_round_trip(definition, &definition_bytes, "definition")?;
    require_source_round_trip(request, &request_bytes, "request")?;
    let context = initial_context(definition, request)?;
    context.node_refs(&definition.nodes, None)?;
    let mut modified = definition.clone();
    apply_liquid_timing(&mut modified, request, &context, overlay)?;
    let result = compile(&modified, request)?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-liquid-timing-overlay-1\0");
    hash.update(COMPILER_VERSION.as_bytes());
    for bytes in [definition_bytes, request_bytes, overlay_bytes] {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(TimedRecipeResult {
        result,
        timing_source_hash: hash.finalize().to_hex().to_string(),
    })
}

/// Retimes individually addressed blob-property tracks using the independent v2 contract.
pub fn compile_with_liquid_timing_v2(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    overlay: &LiquidTimingOverlayV2,
) -> Result<TimedRecipeResult, RecipeError> {
    validate_liquid_timing_v2(overlay)?;
    let overlay_bytes = encoded(overlay, MAX_SOURCE_BYTES, "liquid timing source bytes")?;
    require_source_round_trip(overlay, &overlay_bytes, "liquid timing")?;
    preflight_ast(definition)?;
    let definition_bytes = encoded(definition, MAX_SOURCE_BYTES, "definition bytes")?;
    let request_bytes = encoded(request, MAX_SOURCE_BYTES, "request bytes")?;
    require_source_round_trip(definition, &definition_bytes, "definition")?;
    require_source_round_trip(request, &request_bytes, "request")?;
    let context = initial_context(definition, request)?;
    context.node_refs(&definition.nodes, None)?;
    let mut modified = definition.clone();
    apply_liquid_timing_v2(&mut modified, request, &context, overlay)?;
    let result = compile(&modified, request)?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-liquid-timing-overlay-2\0");
    hash.update(COMPILER_VERSION.as_bytes());
    for bytes in [definition_bytes, request_bytes, overlay_bytes] {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(TimedRecipeResult {
        result,
        timing_source_hash: hash.finalize().to_hex().to_string(),
    })
}

/// Resolve vector and liquid timing together before validating the transformed scene.
pub fn compile_with_combined_timing(
    definition: &RecipeDefinition,
    request: &RecipeRequest,
    vector: &RecipeTimingOverlay,
    liquid: &LiquidTimingInput,
) -> Result<TimedRecipeResult, RecipeError> {
    validate_timing_overlay(vector)?;
    let vector_bytes = encoded(vector, MAX_SOURCE_BYTES, "timing source bytes")?;
    require_source_round_trip(vector, &vector_bytes, "timing")?;
    let liquid_bytes = match liquid {
        LiquidTimingInput::V1(overlay) => {
            validate_liquid_timing_overlay(overlay)?;
            let bytes = encoded(overlay, MAX_SOURCE_BYTES, "liquid timing source bytes")?;
            require_source_round_trip(overlay, &bytes, "liquid timing")?;
            bytes
        }
        LiquidTimingInput::V2(overlay) => {
            validate_liquid_timing_v2(overlay)?;
            let bytes = encoded(overlay, MAX_SOURCE_BYTES, "liquid timing source bytes")?;
            require_source_round_trip(overlay, &bytes, "liquid timing")?;
            bytes
        }
    };
    preflight_ast(definition)?;
    let definition_bytes = encoded(definition, MAX_SOURCE_BYTES, "definition bytes")?;
    let request_bytes = encoded(request, MAX_SOURCE_BYTES, "request bytes")?;
    require_source_round_trip(definition, &definition_bytes, "definition")?;
    require_source_round_trip(request, &request_bytes, "request")?;
    let context = initial_context(definition, request)?;
    context.node_refs(&definition.nodes, None)?;
    let mut modified = definition.clone();
    // Both edits must succeed before the compiler or any caller publishes an output.
    apply_vector_timing(&mut modified, request, &context, vector)?;
    match liquid {
        LiquidTimingInput::V1(overlay) => {
            apply_liquid_timing(&mut modified, request, &context, overlay)?
        }
        LiquidTimingInput::V2(overlay) => {
            apply_liquid_timing_v2(&mut modified, request, &context, overlay)?
        }
    }
    let result = compile(&modified, request)?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-combined-timing-1\0");
    hash.update(COMPILER_VERSION.as_bytes());
    for bytes in [definition_bytes, request_bytes, vector_bytes, liquid_bytes] {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Ok(TimedRecipeResult {
        result,
        timing_source_hash: hash.finalize().to_hex().to_string(),
    })
}

/// Failure to prepare a replacement without silently discarding scene edits.
#[derive(Debug, Error)]
pub enum RecomposeError {
    #[error("recipe compilation: {0}")]
    Compile(#[from] RecipeError),
    #[error("the supplied receipt does not match the original recipe sources")]
    ReceiptMismatch,
    #[error("the supplied timing source hash does not match the original timing inputs")]
    TimingSourceMismatch,
    #[error("the supplied boil receipt does not match the original recipe and overlays")]
    BoilReceiptMismatch,
    #[error("the current scene differs from the previously generated scene")]
    SceneModified,
    #[error("recomposition must preserve the recipe and instance identity")]
    IdentityChanged,
}

/// Borrowed authoring inputs for an optional timing-aware recomposition.
pub struct RecomposeInput<'a> {
    pub definition: &'a RecipeDefinition,
    pub request: &'a RecipeRequest,
    pub timing: Option<&'a RecipeTimingOverlay>,
}

/// Prepared output only; callers still own locking, source trust and publication.
pub struct PreparedRecompose {
    pub result: RecipeResult,
    pub timing_source_hash: Option<String>,
}

fn compile_recompose_input(input: &RecomposeInput<'_>) -> Result<PreparedRecompose, RecipeError> {
    match input.timing {
        Some(timing) => {
            let timed = compile_with_timing(input.definition, input.request, timing)?;
            Ok(PreparedRecompose {
                result: timed.result,
                timing_source_hash: Some(timed.timing_source_hash),
            })
        }
        None => Ok(PreparedRecompose {
            result: compile(input.definition, input.request)?,
            timing_source_hash: None,
        }),
    }
}

/// Distinct optional timing formats can also transition to one another during recomposition.
#[derive(Clone, Copy)]
pub enum TimingSource<'a> {
    None,
    Vector(&'a RecipeTimingOverlay),
    Liquid(&'a LiquidTimingOverlay),
    LiquidV2(&'a LiquidTimingOverlayV2),
    Combined(&'a RecipeTimingOverlay, &'a LiquidTimingInput),
}

pub struct FlexibleRecomposeInput<'a> {
    pub definition: &'a RecipeDefinition,
    pub request: &'a RecipeRequest,
    pub timing: TimingSource<'a>,
}

/// Source inputs for a boil-aware, timing-aware standalone scene replacement.
pub struct BoilRecomposeInput<'a> {
    pub definition: &'a RecipeDefinition,
    pub request: &'a RecipeRequest,
    pub timing: TimingSource<'a>,
    pub boil: &'a BoilOverlay,
}

/// Verify the full previous scene and provenance before preparing a replacement.
pub fn prepare_boil_recompose(
    old: BoilRecomposeInput<'_>,
    receipt: &BoilReceipt,
    current_scene: &Scene,
    new: BoilRecomposeInput<'_>,
) -> Result<BoilRecipeResult, RecomposeError> {
    let previous = compile_with_boil_and_timing(old.definition, old.request, old.boil, old.timing)?;
    if previous.receipt() != *receipt {
        return Err(RecomposeError::BoilReceiptMismatch);
    }
    let max = ResourceLimits::default().max_scene_bytes as usize;
    let actual = encoded(current_scene, max, "current scene bytes")?;
    // A published latest-schema scene is the validated upgrade of the frozen compiler output.
    let previous_scene = if current_scene.schema_version == rve_scene::SCHEMA_VERSION {
        rve_scene::migrate_to_v35(&previous.scene).map_err(|_| RecomposeError::SceneModified)?
    } else {
        previous.scene.clone()
    };
    let generated = encoded(&previous_scene, max, "expanded scene bytes")?;
    let persisted: Scene = if previous_scene.schema_version == rve_scene::SCHEMA_VERSION {
        rve_scene::parse_scene_bytes(&generated).map_err(|_| RecomposeError::SceneModified)?
    } else {
        serde_json::from_slice(&generated).map_err(RecipeError::from)?
    };
    let persisted_bytes = encoded(&persisted, max, "expanded scene bytes")?;
    let matches_direct = current_scene == &previous_scene && actual == generated;
    let matches_persisted = current_scene == &persisted && actual == persisted_bytes;
    if !matches_direct && !matches_persisted {
        return Err(RecomposeError::SceneModified);
    }
    if old.request.recipe.id != new.request.recipe.id
        || old.request.instance_id != new.request.instance_id
    {
        return Err(RecomposeError::IdentityChanged);
    }
    compile_with_boil_and_timing(new.definition, new.request, new.boil, new.timing)
        .map_err(Into::into)
}

fn compile_flexible_input(
    input: &FlexibleRecomposeInput<'_>,
) -> Result<PreparedRecompose, RecipeError> {
    let timed = match input.timing {
        TimingSource::None => {
            return Ok(PreparedRecompose {
                result: compile(input.definition, input.request)?,
                timing_source_hash: None,
            });
        }
        TimingSource::Vector(overlay) => {
            compile_with_timing(input.definition, input.request, overlay)?
        }
        TimingSource::Liquid(overlay) => {
            compile_with_liquid_timing(input.definition, input.request, overlay)?
        }
        TimingSource::LiquidV2(overlay) => {
            compile_with_liquid_timing_v2(input.definition, input.request, overlay)?
        }
        TimingSource::Combined(vector, liquid) => {
            compile_with_combined_timing(input.definition, input.request, vector, liquid)?
        }
    };
    Ok(PreparedRecompose {
        result: timed.result,
        timing_source_hash: Some(timed.timing_source_hash),
    })
}

fn verify_recompose_previous(
    previous: &PreparedRecompose,
    old_request: &RecipeRequest,
    new_request: &RecipeRequest,
    old_receipt: &RecipeReceipt,
    old_timing_source_hash: Option<&str>,
    current_scene: &Scene,
) -> Result<(), RecomposeError> {
    if &previous.result.receipt != old_receipt {
        return Err(RecomposeError::ReceiptMismatch);
    }
    if previous.timing_source_hash.as_deref() != old_timing_source_hash {
        return Err(RecomposeError::TimingSourceMismatch);
    }
    // Accept either the original in-memory scene or its exact serialized/parsed representation.
    let max_bytes = ResourceLimits::default().max_scene_bytes as usize;
    let actual = encoded(current_scene, max_bytes, "current scene bytes")?;
    // Preserve the Compiler1 receipt while validating its current-schema publication.
    let previous_scene = if current_scene.schema_version == rve_scene::SCHEMA_VERSION {
        rve_scene::migrate_to_v35(&previous.result.scene)
            .map_err(|_| RecomposeError::SceneModified)?
    } else {
        previous.result.scene.clone()
    };
    let generated_bytes = encoded(&previous_scene, max_bytes, "expanded scene bytes")?;
    let persisted: Scene = if previous_scene.schema_version == rve_scene::SCHEMA_VERSION {
        rve_scene::parse_scene_bytes(&generated_bytes).map_err(|_| RecomposeError::SceneModified)?
    } else {
        serde_json::from_slice(&generated_bytes).map_err(RecipeError::from)?
    };
    let expected = encoded(&persisted, max_bytes, "expanded scene bytes")?;
    let matches_direct = current_scene == &previous_scene && actual == generated_bytes;
    let matches_persisted = current_scene == &persisted && actual == expected;
    if !matches_direct && !matches_persisted {
        return Err(RecomposeError::SceneModified);
    }
    if old_request.recipe.id != new_request.recipe.id
        || old_request.instance_id != new_request.instance_id
    {
        return Err(RecomposeError::IdentityChanged);
    }
    Ok(())
}

pub fn prepare_recompose_flexible(
    old: FlexibleRecomposeInput<'_>,
    old_receipt: &RecipeReceipt,
    old_timing_source_hash: Option<&str>,
    current_scene: &Scene,
    new: FlexibleRecomposeInput<'_>,
) -> Result<PreparedRecompose, RecomposeError> {
    let previous = compile_flexible_input(&old)?;
    verify_recompose_previous(
        &previous,
        old.request,
        new.request,
        old_receipt,
        old_timing_source_hash,
        current_scene,
    )?;
    Ok(compile_flexible_input(&new)?)
}

/// Verify full previous sources and Scene before preparing a timed or untimed replacement.
/// The caller must atomically publish against a separately protected current version.
pub fn prepare_recompose_with_timing(
    old: RecomposeInput<'_>,
    old_receipt: &RecipeReceipt,
    old_timing_source_hash: Option<&str>,
    current_scene: &Scene,
    new: RecomposeInput<'_>,
) -> Result<PreparedRecompose, RecomposeError> {
    let previous = compile_recompose_input(&old)?;
    verify_recompose_previous(
        &previous,
        old.request,
        new.request,
        old_receipt,
        old_timing_source_hash,
        current_scene,
    )?;
    Ok(compile_recompose_input(&new)?)
}

/// Prepare a complete replacement in memory only after verifying the original sources,
/// receipt and full current scene. The caller must still publish it with an atomic,
/// expected-version transaction; this function neither stores sources nor locks files.
pub fn prepare_recompose(
    old_definition: &RecipeDefinition,
    old_request: &RecipeRequest,
    old_receipt: &RecipeReceipt,
    current_scene: &Scene,
    new_definition: &RecipeDefinition,
    new_request: &RecipeRequest,
) -> Result<RecipeResult, RecomposeError> {
    Ok(prepare_recompose_with_timing(
        RecomposeInput {
            definition: old_definition,
            request: old_request,
            timing: None,
        },
        old_receipt,
        None,
        current_scene,
        RecomposeInput {
            definition: new_definition,
            request: new_request,
            timing: None,
        },
    )?
    .result)
}
