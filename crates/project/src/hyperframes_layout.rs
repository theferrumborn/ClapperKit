//! Bounded static box layout for the HyperFrames HTML importer.
//!
//! This handles a deliberately explicit subset of CSS box and flex layout.
//! It never runs scripts and rejects values requiring intrinsic measurement.
use std::collections::{BTreeMap, BTreeSet};

use crate::hyperframes::{Inspection, MarkupNode};
use crate::hyperframes_css::Stylesheets;

#[path = "hyperframes_grid.rs"]
mod grid;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct Element {
    pub id: String,
    pub owner: usize,
    pub rect: Rect,
    pub css: String,
    pub group: bool,
    pub clip: bool,
    pub background: Option<String>,
    pub paint_rank: u8,
    pub opacity_changes_stacking: bool,
    pub has_siblings: bool,
}

pub(crate) struct Layout {
    pub elements: BTreeMap<usize, Element>,
    pub root_css: String,
}

#[derive(Clone, Copy, Default)]
struct Edges {
    top: i64,
    right: i64,
    bottom: i64,
    left: i64,
}

#[derive(Clone)]
struct NodeStyle {
    id: String,
    values: BTreeMap<String, String>,
    children: Vec<usize>,
    group: bool,
    text: bool,
    media: bool,
    inline_default: bool,
}

fn parse_style(value: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for declaration in value.split(';').filter(|part| !part.trim().is_empty()) {
        let (key, value) = declaration
            .split_once(':')
            .ok_or("malformed computed CSS")?;
        out.insert(key.to_owned(), value.to_owned());
    }
    Ok(out)
}

fn attribute<'a>(node: &'a MarkupNode, name: &str) -> Option<&'a str> {
    node.attributes
        .iter()
        .find(|attribute| attribute.name == name)
        .map(|attribute| attribute.value.as_str())
}

// These features require the richer layout path; the legacy importer remains untouched otherwise.
fn layout_property(name: &str) -> bool {
    matches!(
        name,
        "display"
            | "box-sizing"
            | "min-width"
            | "min-height"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "gap"
            | "row-gap"
            | "column-gap"
            | "flex-direction"
            | "flex-wrap"
            | "justify-content"
            | "align-items"
            | "align-content"
            | "align-self"
            | "flex-grow"
            | "flex-shrink"
            | "grid-template-columns"
            | "grid-template-rows"
            | "grid-auto-rows"
            | "grid-auto-columns"
            | "grid-auto-flow"
            | "grid-row"
            | "grid-column"
            | "grid-row-start"
            | "grid-row-end"
            | "grid-column-start"
            | "grid-column-end"
            | "justify-items"
            | "justify-self"
    )
}

fn decimal_ratio(raw: &str) -> Result<(i128, i128), String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 32 {
        return Err("CSS length is empty or too long".into());
    }
    let (negative, digits) = if let Some(rest) = raw.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix('+') {
        (false, rest)
    } else {
        (false, raw)
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if (whole.is_empty() && fraction.is_empty())
        || fraction.len() > 6
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|ch| ch.is_ascii_digit())
    {
        return Err("CSS length must be a bounded decimal".into());
    }
    let denominator = 10_i128.pow(fraction.len() as u32);
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<i128>().map_err(|_| "CSS length overflow")?
    };
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<i128>()
            .map_err(|_| "CSS length overflow")?
    };
    let value = whole
        .checked_mul(denominator)
        .and_then(|v| v.checked_add(fraction))
        .ok_or("CSS length overflow")?;
    Ok((if negative { -value } else { value }, denominator))
}

fn length(raw: &str, basis: i64, field: &str, allow_negative: bool) -> Result<i64, String> {
    let raw = raw.trim();
    let (number, unit) = if raw == "0" {
        ("0", "px")
    } else if let Some(value) = raw.strip_suffix("px") {
        (value, "px")
    } else if let Some(value) = raw.strip_suffix('%') {
        (value, "%")
    } else {
        return Err(format!("{field} requires px or %"));
    };
    let (mut n, mut d) = decimal_ratio(number)?;
    if unit == "%" {
        n = n
            .checked_mul(i128::from(basis))
            .ok_or("CSS percentage overflow")?;
        d = d.checked_mul(100).ok_or("CSS percentage overflow")?;
    }
    // The legacy editable geometry contract uses integral px; rounding would silently change layout.
    if n % d != 0 {
        return Err(format!("{field} resolves to a fractional pixel"));
    }
    let value = i64::try_from(n / d).map_err(|_| "CSS length overflow")?;
    if !allow_negative && value < 0 {
        return Err(format!("{field} cannot be negative"));
    }
    Ok(value)
}

fn edges(
    style: &BTreeMap<String, String>,
    prefix: &str,
    basis: i64,
    signed: bool,
) -> Result<Edges, String> {
    let mut e = Edges::default();
    if let Some(raw) = style.get(prefix) {
        let parts: Vec<&str> = raw.split_ascii_whitespace().collect();
        if parts.is_empty() || parts.len() > 4 {
            return Err(format!("{prefix} needs 1–4 lengths"));
        }
        let values = parts
            .iter()
            .map(|part| length(part, basis, prefix, signed))
            .collect::<Result<Vec<_>, _>>()?;
        e = match values.as_slice() {
            [a] => Edges {
                top: *a,
                right: *a,
                bottom: *a,
                left: *a,
            },
            [a, b] => Edges {
                top: *a,
                right: *b,
                bottom: *a,
                left: *b,
            },
            [a, b, c] => Edges {
                top: *a,
                right: *b,
                bottom: *c,
                left: *b,
            },
            [a, b, c, d] => Edges {
                top: *a,
                right: *b,
                bottom: *c,
                left: *d,
            },
            _ => return Err(format!("invalid {prefix}")),
        };
        // CSS source order between shorthand and longhands is not retained by the existing cascade.
        if ["top", "right", "bottom", "left"]
            .iter()
            .any(|side| style.contains_key(&format!("{prefix}-{side}")))
        {
            return Err(format!(
                "{prefix} shorthand combined with longhands is unsupported"
            ));
        }
    } else {
        for (side, value) in [
            ("top", &mut e.top),
            ("right", &mut e.right),
            ("bottom", &mut e.bottom),
            ("left", &mut e.left),
        ] {
            if let Some(raw) = style.get(&format!("{prefix}-{side}")) {
                *value = length(raw, basis, prefix, signed)?;
            }
        }
    }
    Ok(e)
}

fn add(a: i64, b: i64) -> Result<i64, String> {
    a.checked_add(b)
        .ok_or_else(|| "CSS box arithmetic overflow".into())
}
fn sub(a: i64, b: i64) -> Result<i64, String> {
    a.checked_sub(b)
        .ok_or_else(|| "CSS box arithmetic overflow".into())
}

fn inner(rect: Rect, padding: Edges) -> Result<Rect, String> {
    let width = sub(sub(rect.width, padding.left)?, padding.right)?;
    let height = sub(sub(rect.height, padding.top)?, padding.bottom)?;
    if width < 0 || height < 0 {
        return Err("padding exceeds the box dimensions".into());
    }
    Ok(Rect {
        x: add(rect.x, padding.left)?,
        y: add(rect.y, padding.top)?,
        width,
        height,
    })
}

fn dimensions(
    style: &BTreeMap<String, String>,
    parent: Rect,
) -> Result<(i64, i64, Edges, Edges), String> {
    let margin = edges(style, "margin", parent.width, true)?;
    let padding = edges(style, "padding", parent.width, false)?;
    let sizing = style
        .get("box-sizing")
        .map(String::as_str)
        .unwrap_or("content-box");
    let width = match style.get("width") {
        Some(raw) if raw != "auto" => length(raw, parent.width, "width", false)?,
        _ => {
            let available = sub(sub(parent.width, margin.left)?, margin.right)?;
            if sizing == "content-box" {
                sub(sub(available, padding.left)?, padding.right)?
            } else {
                available
            }
        }
    };
    // Keep the required-height error separate from the owned parser diagnostics.
    let height_raw = style.get("height").filter(|raw| *raw != "auto").ok_or(
        "layout elements require an explicit height; intrinsic height is not yet supported",
    )?;
    let height = length(height_raw, parent.height, "height", false)?;
    let (width, height) = match sizing {
        "content-box" => (
            add(add(width, padding.left)?, padding.right)?,
            add(add(height, padding.top)?, padding.bottom)?,
        ),
        "border-box" => (width, height),
        _ => return Err("unsupported box-sizing".into()),
    };
    if width <= 0 || height <= 0 {
        return Err("layout width and height must be positive".into());
    }
    Ok((width, height, padding, margin))
}

fn split_gap(
    style: &BTreeMap<String, String>,
    width: i64,
    height: i64,
) -> Result<(i64, i64), String> {
    if style.contains_key("gap")
        && (style.contains_key("row-gap") || style.contains_key("column-gap"))
    {
        return Err("gap shorthand combined with longhands is unsupported".into());
    }
    let mut row = 0;
    let mut col = 0;
    if let Some(raw) = style.get("gap") {
        let p: Vec<_> = raw.split_ascii_whitespace().collect();
        if !(1..=2).contains(&p.len()) {
            return Err("gap needs one or two lengths".into());
        }
        // CSS row and column percentages resolve against their respective content dimensions.
        row = length(p[0], height, "row-gap", false)?;
        col = length(
            if p.len() == 2 { p[1] } else { p[0] },
            width,
            "column-gap",
            false,
        )?;
    }
    if let Some(raw) = style.get("row-gap") {
        row = length(raw, height, "row-gap", false)?;
    }
    if let Some(raw) = style.get("column-gap") {
        col = length(raw, width, "column-gap", false)?;
    }
    Ok((row, col))
}

#[derive(Clone, Copy)]
struct Item {
    ordinal: usize,
    width: i64,
    height: i64,
    margin: Edges,
    padding: Edges,
    grow: i64,
    shrink: i64,
}

struct Builder {
    nodes: BTreeMap<usize, NodeStyle>,
    output: BTreeMap<usize, Element>,
    viewport: Rect,
}

impl Builder {
    fn dimensions_for(
        &self,
        ordinal: usize,
        parent: Rect,
        depth: usize,
    ) -> Result<(i64, i64, Edges, Edges), String> {
        if depth > 32 {
            return Err("intrinsic layout depth exceeds 32".into());
        }
        let node = self.nodes.get(&ordinal).ok_or("missing dimension node")?;
        if node
            .values
            .get("height")
            .is_some_and(|height| height != "auto")
        {
            return dimensions(&node.values, parent);
        }
        if !node.group
            || node
                .values
                .get("display")
                .is_some_and(|display| display != "block")
        {
            return Err("auto height requires a block container with measurable children".into());
        }
        let mut probe = node.values.clone();
        // Use a positive placeholder only to compute width/padding before measuring descendants.
        probe.insert("height".into(), "1px".into());
        let (width, _, padding, margin) = dimensions(&probe, parent)?;
        let content_width = sub(sub(width, padding.left)?, padding.right)?;
        if content_width < 0 {
            return Err("padding exceeds the box width".into());
        }
        let mut height = 0_i64;
        for child in &node.children {
            let child_node = self.nodes.get(child).ok_or("missing intrinsic child")?;
            if child_node
                .values
                .get("position")
                .is_some_and(|position| position == "absolute")
            {
                continue;
            }
            if child_node
                .values
                .get("height")
                .is_some_and(|value| value.ends_with('%'))
            {
                return Err("percentage height inside an auto-height box is unsupported".into());
            }
            let basis = Rect {
                x: 0,
                y: 0,
                width: content_width,
                height: 0,
            };
            let (_, child_height, _, child_margin) =
                self.dimensions_for(*child, basis, depth + 1)?;
            if child_margin.top != 0 || child_margin.bottom != 0 {
                return Err("auto height with collapsing vertical margins is unsupported".into());
            }
            height = add(height, child_height)?;
        }
        let height = add(add(height, padding.top)?, padding.bottom)?;
        if height <= 0 {
            return Err("an empty auto-height container is unsupported".into());
        }
        Ok((width, height, padding, margin))
    }

    fn positioned_descendant(&self, ordinal: usize) -> Result<bool, String> {
        let node = self.nodes.get(&ordinal).ok_or("missing stacking node")?;
        for child in &node.children {
            let entry = self.nodes.get(child).ok_or("missing stacking child")?;
            if entry
                .values
                .get("position")
                .is_some_and(|value| value != "static")
                || self.positioned_descendant(*child)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn place(
        &mut self,
        ordinal: usize,
        owner: usize,
        rect: Rect,
        padding: Edges,
        inherited: &BTreeMap<String, String>,
        containing_block: (Rect, bool),
    ) -> Result<(), String> {
        // The rectangle and its height definiteness must travel together.
        let (containing, containing_definite) = containing_block;
        let node = self
            .nodes
            .get(&ordinal)
            .ok_or("layout node disappeared")?
            .clone();
        if rect.x < 0
            || rect.y < 0
            || add(rect.x, rect.width)? > self.viewport.width
            || add(rect.y, rect.height)? > self.viewport.height
        {
            return Err(format!(
                "element {} extends outside the composition",
                node.id
            ));
        }
        let mut inherited_next = inherited.clone();
        for name in [
            "font-family",
            "font-size",
            "font-weight",
            "font-style",
            "color",
            "white-space",
        ] {
            if let Some(value) = node.values.get(name) {
                inherited_next.insert(name.to_owned(), value.clone());
            }
        }
        let mut emitted = BTreeMap::new();
        let allowed: &[&str] = if node.text {
            &["opacity", "background-color", "border-radius"]
        } else if node.media {
            &["object-fit", "opacity", "background-color", "border-radius"]
        } else {
            &["background-color", "border-radius", "opacity"]
        };
        for &name in allowed {
            if let Some(value) = node.values.get(name) {
                emitted.insert(name.to_owned(), value.clone());
            }
        }
        if node.text {
            for name in [
                "font-family",
                "font-size",
                "font-weight",
                "font-style",
                "color",
                "white-space",
            ] {
                if let Some(value) = inherited_next.get(name) {
                    emitted.insert(name.to_owned(), value.clone());
                }
            }
        }
        emitted.insert("position".into(), "absolute".into());
        for (name, value) in [
            ("left", rect.x),
            ("top", rect.y),
            ("width", rect.width),
            ("height", rect.height),
        ] {
            emitted.insert(name.into(), format!("{value}px"));
        }
        let clip = match node
            .values
            .get("overflow")
            .map(String::as_str)
            .unwrap_or("visible")
        {
            "hidden" => true,
            "visible" => false,
            _ => return Err(format!("unsupported overflow on {}", node.id)),
        };
        if clip && !node.group && !node.text && !node.media {
            return Err("overflow clipping requires a container or text/media box".into());
        }
        let css = emitted
            .into_iter()
            .map(|(name, value)| format!("{name}:{value};"))
            .collect();
        let position = node
            .values
            .get("position")
            .map(String::as_str)
            .unwrap_or("static");
        let owner_has_siblings = self
            .nodes
            .get(&owner)
            .is_some_and(|parent| parent.children.len() > 1);
        let opacity_changes_stacking =
            node.group && owner_has_siblings && self.positioned_descendant(ordinal)?;
        let opacity = node.values.get("opacity").map_or(Ok(1.0), |value| {
            value.parse::<f64>().map_err(|_| "invalid CSS opacity")
        })?;
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err("invalid CSS opacity".into());
        }
        self.output.insert(
            ordinal,
            Element {
                id: node.id.clone(),
                owner,
                rect,
                css,
                group: node.group,
                clip,
                background: node.values.get("background-color").cloned(),
                paint_rank: u8::from(position != "static" || opacity < 1.0),
                opacity_changes_stacking,
                has_siblings: owner_has_siblings,
            },
        );
        let defines_containing = matches!(position, "relative" | "absolute");
        let containing = if defines_containing { rect } else { containing };
        let containing_definite = if defines_containing {
            node.values
                .get("height")
                .is_some_and(|height| height != "auto")
        } else {
            containing_definite
        };
        if node.group {
            self.children(
                ordinal,
                rect,
                padding,
                &inherited_next,
                containing,
                containing_definite,
            )?;
        }
        Ok(())
    }

    fn children(
        &mut self,
        parent: usize,
        rect: Rect,
        padding: Edges,
        inherited: &BTreeMap<String, String>,
        containing: Rect,
        containing_definite: bool,
    ) -> Result<(), String> {
        let parent_node = self
            .nodes
            .get(&parent)
            .ok_or("missing layout parent")?
            .clone();
        let content = inner(rect, padding)?;
        let display = parent_node
            .values
            .get("display")
            .map(String::as_str)
            .unwrap_or("block");
        if !matches!(display, "block" | "flex" | "grid") {
            return Err(format!("unsupported display {display}"));
        }
        let grid_areas = if display == "grid" {
            if parent_node
                .values
                .get("justify-content")
                .is_some_and(|v| !matches!(v.as_str(), "start" | "stretch" | "normal"))
                || parent_node
                    .values
                    .get("align-content")
                    .is_some_and(|v| !matches!(v.as_str(), "start" | "stretch" | "normal"))
            {
                return Err("grid track distribution is unsupported".into());
            }
            let mut items = Vec::new();
            let mut positioned = Vec::new();
            let grid_contains_absolute = matches!(
                parent_node.values.get("position").map(String::as_str),
                Some("relative" | "absolute")
            );
            for ordinal in &parent_node.children {
                let node = self.nodes.get(ordinal).ok_or("missing layout child")?;
                if node
                    .values
                    .get("position")
                    .is_none_or(|value| value != "absolute")
                {
                    items.push((*ordinal, &node.values));
                } else if grid_contains_absolute {
                    positioned.push((*ordinal, &node.values));
                }
            }
            Some(grid::areas(
                &parent_node.values,
                &items,
                &positioned,
                content,
                rect,
            )?)
        } else {
            None
        };
        let direction = parent_node
            .values
            .get("flex-direction")
            .map(String::as_str)
            .unwrap_or("row");
        if !matches!(
            direction,
            "row" | "row-reverse" | "column" | "column-reverse"
        ) {
            return Err("unsupported flex-direction".into());
        }
        let wrap = parent_node
            .values
            .get("flex-wrap")
            .map(String::as_str)
            .unwrap_or("nowrap");
        if !matches!(wrap, "nowrap" | "wrap") {
            return Err("flex-wrap supports nowrap and wrap".into());
        }
        let justify = parent_node
            .values
            .get("justify-content")
            .map(String::as_str)
            .unwrap_or("flex-start");
        if !(matches!(
            justify,
            "flex-start"
                | "start"
                | "flex-end"
                | "end"
                | "center"
                | "space-between"
                | "space-around"
                | "space-evenly"
        ) || display == "grid" && matches!(justify, "normal" | "stretch"))
        {
            return Err("unsupported justify-content".into());
        }
        let align = parent_node
            .values
            .get("align-items")
            .map(String::as_str)
            .unwrap_or("stretch");
        if !(matches!(
            align,
            "stretch" | "flex-start" | "start" | "flex-end" | "end" | "center"
        ) || display == "grid" && matches!(align, "normal" | "self-start" | "self-end"))
        {
            return Err("unsupported align-items".into());
        }
        let align_content = parent_node
            .values
            .get("align-content")
            .map(String::as_str)
            .unwrap_or("stretch");
        if !(matches!(
            align_content,
            "stretch"
                | "flex-start"
                | "start"
                | "flex-end"
                | "end"
                | "center"
                | "space-between"
                | "space-around"
                | "space-evenly"
        ) || display == "grid" && align_content == "normal")
        {
            return Err("unsupported align-content".into());
        }
        let (row_gap, col_gap) = split_gap(&parent_node.values, content.width, content.height)?;
        if display == "block"
            && (row_gap != 0
                || col_gap != 0
                || parent_node.values.contains_key("flex-direction")
                || parent_node.values.contains_key("flex-wrap")
                || parent_node.values.contains_key("justify-content")
                || parent_node.values.contains_key("align-items")
                || parent_node.values.contains_key("align-content"))
        {
            return Err("flex properties require display:flex".into());
        }
        let mut flow = Vec::new();
        let mut absolute = Vec::new();
        for ordinal in &parent_node.children {
            let node = self.nodes.get(ordinal).ok_or("missing layout child")?;
            if !node.group
                && node
                    .values
                    .get("display")
                    .is_some_and(|value| value != "block")
            {
                return Err("leaf content supports display:block only".into());
            }
            // Intrinsic minimum measurement is unavailable; only explicit zero can reset the automatic minimum.
            for property in ["min-width", "min-height"] {
                if node
                    .values
                    .get(property)
                    .is_some_and(|value| !matches!(value.as_str(), "0" | "0px" | "0%"))
                {
                    return Err(format!("{property} supports only zero"));
                }
            }
            let position = node
                .values
                .get("position")
                .map(String::as_str)
                .unwrap_or("static");
            if !matches!(position, "static" | "relative" | "absolute") {
                return Err("unsupported CSS position".into());
            }
            let percent_top = node
                .values
                .get("top")
                .is_some_and(|value| value.ends_with('%'));
            if percent_top
                && ((position == "absolute" && !containing_definite)
                    || (position == "relative"
                        && parent_node
                            .values
                            .get("height")
                            .is_none_or(|height| height == "auto")))
            {
                return Err("percentage top requires a definite containing height".into());
            }
            if position == "absolute"
                && !containing_definite
                && node
                    .values
                    .get("height")
                    .is_some_and(|value| value.ends_with('%'))
            {
                return Err("percentage height requires a definite containing height".into());
            }
            let shrink = node.values.get("flex-shrink").map_or(Ok(1), |v| {
                v.parse::<i64>()
                    .map_err(|_| "flex-shrink must be a nonnegative integer")
            })?;
            if !(0..=1024).contains(&shrink) {
                return Err("flex-shrink exceeds the supported range".into());
            }
            let grow = node.values.get("flex-grow").map_or(Ok(0), |v| {
                v.parse::<i64>()
                    .map_err(|_| "flex-grow must be a nonnegative integer")
            })?;
            if !(0..=1024).contains(&grow) {
                return Err("flex-grow exceeds the supported range".into());
            }
            if (display == "flex" || position == "absolute")
                && node.values.get("width").is_none_or(|v| v == "auto")
            {
                return Err("flex and absolute items require an explicit width".into());
            }
            if display == "flex"
                && matches!(direction, "row" | "row-reverse")
                && position != "absolute"
                && node.values.get("height").is_none_or(|v| v == "auto")
                && node
                    .values
                    .get("align-self")
                    .map(String::as_str)
                    .filter(|v| *v != "auto")
                    .unwrap_or(align)
                    == "stretch"
            {
                return Err("stretching an auto-height flex item is unsupported".into());
            }
            if display == "block"
                && position != "absolute"
                && node.inline_default
                && node
                    .values
                    .get("display")
                    .is_none_or(|value| value != "block")
            {
                return Err("inline formatting requires an explicit display:block".into());
            }
            if node.group
                && parent_node.children.len() > 1
                && self.positioned_descendant(*ordinal)?
            {
                let isolated = node
                    .values
                    .get("opacity")
                    .map(|value| value.parse::<f64>())
                    .transpose()
                    .map_err(|_| "invalid group opacity")?
                    .is_some_and(|value| (0.0..1.0).contains(&value));
                if !isolated {
                    // A normal CSS block does not create a stacking context for positioned descendants.
                    return Err(
                        "positioned descendants crossing sibling stacking contexts are unsupported"
                            .into(),
                    );
                }
            }
            let basis = if position == "absolute" {
                grid_areas
                    .as_ref()
                    .and_then(|(_, areas)| areas.get(ordinal))
                    .copied()
                    .unwrap_or(containing)
            } else if let Some((areas, _)) = &grid_areas {
                *areas.get(ordinal).ok_or("missing grid area")?
            } else {
                content
            };
            if display == "grid" && position != "absolute" {
                let horizontal = node
                    .values
                    .get("justify-self")
                    .map(String::as_str)
                    .filter(|v| *v != "auto")
                    .or_else(|| parent_node.values.get("justify-items").map(String::as_str))
                    .unwrap_or("stretch");
                if node.values.get("width").is_none_or(|v| v == "auto")
                    && !matches!(horizontal, "normal" | "stretch")
                {
                    return Err("non-stretched grid auto width requires intrinsic sizing".into());
                }
                let vertical = node
                    .values
                    .get("align-self")
                    .map(String::as_str)
                    .filter(|v| *v != "auto")
                    .unwrap_or(align);
                if node.values.get("height").is_none_or(|v| v == "auto")
                    && matches!(vertical, "normal" | "stretch")
                {
                    return Err("stretched grid auto height is unsupported".into());
                }
            }
            let (width, height, padding, margin) = self.dimensions_for(*ordinal, basis, 0)?;
            if !node.group
                && (padding.top != 0
                    || padding.right != 0
                    || padding.bottom != 0
                    || padding.left != 0)
            {
                return Err("padding on leaf content is unsupported".into());
            }
            let item = Item {
                ordinal: *ordinal,
                width,
                height,
                margin,
                padding,
                grow,
                shrink,
            };
            if position == "absolute" {
                absolute.push(item);
            } else {
                flow.push(item);
            }
        }
        // Block margin collapse cannot be represented by independent rectangular layers.
        if display == "block"
            && flow
                .iter()
                .any(|item| item.margin.top != 0 || item.margin.bottom != 0)
        {
            return Err("vertical block margins require CSS margin-collapse support".into());
        }
        if display == "grid" {
            for item in flow {
                let node = self.nodes.get(&item.ordinal).ok_or("missing grid item")?;
                let area = *grid_areas
                    .as_ref()
                    .and_then(|(areas, _)| areas.get(&item.ordinal))
                    .ok_or("missing grid area")?;
                let horizontal = node
                    .values
                    .get("justify-self")
                    .map(String::as_str)
                    .unwrap_or("auto");
                let horizontal = if horizontal == "auto" {
                    parent_node
                        .values
                        .get("justify-items")
                        .map(String::as_str)
                        .unwrap_or("stretch")
                } else {
                    horizontal
                };
                let vertical = node
                    .values
                    .get("align-self")
                    .map(String::as_str)
                    .unwrap_or("auto");
                let vertical = if vertical == "auto" {
                    parent_node
                        .values
                        .get("align-items")
                        .map(String::as_str)
                        .unwrap_or("stretch")
                } else {
                    vertical
                };
                let spare_x = sub(
                    sub(sub(area.width, item.width)?, item.margin.left)?,
                    item.margin.right,
                )?;
                let spare_y = sub(
                    sub(sub(area.height, item.height)?, item.margin.top)?,
                    item.margin.bottom,
                )?;
                let offset = |alignment: &str, spare: i64| -> Result<i64, String> {
                    match alignment {
                        "normal" | "stretch" | "start" | "self-start" => Ok(0),
                        "end" | "self-end" => Ok(spare),
                        "center" if spare % 2 == 0 => Ok(spare / 2),
                        _ => Err("unsupported or fractional grid item alignment".into()),
                    }
                };
                let dx = if node.values.get("position").is_some_and(|v| v == "relative") {
                    node.values
                        .get("left")
                        .map(|v| length(v, area.width, "left", true))
                        .transpose()?
                        .unwrap_or(0)
                } else {
                    0
                };
                let dy = if node.values.get("position").is_some_and(|v| v == "relative") {
                    node.values
                        .get("top")
                        .map(|v| length(v, area.height, "top", true))
                        .transpose()?
                        .unwrap_or(0)
                } else {
                    0
                };
                let r = Rect {
                    x: add(
                        add(add(area.x, item.margin.left)?, offset(horizontal, spare_x)?)?,
                        dx,
                    )?,
                    y: add(
                        add(add(area.y, item.margin.top)?, offset(vertical, spare_y)?)?,
                        dy,
                    )?,
                    width: item.width,
                    height: item.height,
                };
                self.place(
                    item.ordinal,
                    parent,
                    r,
                    item.padding,
                    inherited,
                    (containing, containing_definite),
                )?;
            }
        } else if display == "block" {
            let mut y = content.y;
            for item in flow {
                let node = self.nodes.get(&item.ordinal).ok_or("missing block item")?;
                let dx = if node.values.get("position").is_some_and(|v| v == "relative") {
                    node.values
                        .get("left")
                        .map(|v| length(v, content.width, "left", true))
                        .transpose()?
                        .unwrap_or(0)
                } else {
                    0
                };
                let dy = if node.values.get("position").is_some_and(|v| v == "relative") {
                    node.values
                        .get("top")
                        .map(|v| length(v, content.height, "top", true))
                        .transpose()?
                        .unwrap_or(0)
                } else {
                    0
                };
                let r = Rect {
                    x: add(add(content.x, item.margin.left)?, dx)?,
                    y: add(y, dy)?,
                    width: item.width,
                    height: item.height,
                };
                y = add(y, item.height)?;
                self.place(
                    item.ordinal,
                    parent,
                    r,
                    item.padding,
                    inherited,
                    (containing, containing_definite),
                )?;
            }
        } else {
            let row = matches!(direction, "row" | "row-reverse");
            let reverse = matches!(direction, "row-reverse" | "column-reverse");
            let main_size = if row { content.width } else { content.height };
            let cross_size = if row { content.height } else { content.width };
            let main_gap = if row { col_gap } else { row_gap };
            let cross_gap = if row { row_gap } else { col_gap };
            let mut lines: Vec<Vec<Item>> = Vec::new();
            let mut line = Vec::new();
            let mut used = 0_i64;
            for item in flow {
                let item_main = if row {
                    add(add(item.width, item.margin.left)?, item.margin.right)?
                } else {
                    add(add(item.height, item.margin.top)?, item.margin.bottom)?
                };
                if item_main < 0 {
                    return Err("negative outer flex size is unsupported".into());
                }
                let next = add(
                    used,
                    add(if line.is_empty() { 0 } else { main_gap }, item_main)?,
                )?;
                if !line.is_empty() && next > main_size && wrap == "wrap" {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                used = add(
                    used,
                    add(if line.is_empty() { 0 } else { main_gap }, item_main)?,
                )?;
                line.push(item);
            }
            if !line.is_empty() {
                lines.push(line);
            }
            let mut cross_sizes = Vec::with_capacity(lines.len());
            for line in &lines {
                let mut cross = 0_i64;
                for item in line {
                    let value = if row {
                        add(add(item.height, item.margin.top)?, item.margin.bottom)?
                    } else {
                        add(add(item.width, item.margin.left)?, item.margin.right)?
                    };
                    cross = cross.max(value);
                }
                cross_sizes.push(cross);
            }
            let line_count = i64::try_from(lines.len()).map_err(|_| "too many flex lines")?;
            let (mut cross_cursor, cross_between, cross_stretch) =
                if wrap == "nowrap" || line_count == 0 {
                    (0, 0, 0)
                } else {
                    let occupied_cross = cross_sizes
                        .iter()
                        .try_fold(0_i64, |sum, value| add(sum, *value))?;
                    let occupied_cross = add(
                        occupied_cross,
                        cross_gap
                            .checked_mul(line_count - 1)
                            .ok_or("flex gap overflow")?,
                    )?;
                    if occupied_cross > cross_size {
                        return Err("flex lines exceed container cross size".into());
                    }
                    let free = sub(cross_size, occupied_cross)?;
                    match align_content {
                        "flex-start" | "start" => (0, 0, 0),
                        "flex-end" | "end" => (free, 0, 0),
                        "center" if free % 2 == 0 => (free / 2, 0, 0),
                        "stretch" if free % line_count == 0 => (0, 0, free / line_count),
                        "space-between" if line_count <= 1 => (0, 0, 0),
                        "space-between" if free % (line_count - 1) == 0 => {
                            (0, free / (line_count - 1), 0)
                        }
                        "space-around" if free % (line_count * 2) == 0 => {
                            (free / (line_count * 2), free / line_count, 0)
                        }
                        "space-evenly" if free % (line_count + 1) == 0 => {
                            (free / (line_count + 1), free / (line_count + 1), 0)
                        }
                        _ => return Err("flex line alignment resolves to fractional pixels".into()),
                    }
                };
            for (mut line, natural_cross) in lines.into_iter().zip(cross_sizes) {
                let mut occupied = 0_i64;
                for (index, item) in line.iter().enumerate() {
                    let (main, cross) = if row {
                        (
                            add(add(item.width, item.margin.left)?, item.margin.right)?,
                            add(add(item.height, item.margin.top)?, item.margin.bottom)?,
                        )
                    } else {
                        (
                            add(add(item.height, item.margin.top)?, item.margin.bottom)?,
                            add(add(item.width, item.margin.left)?, item.margin.right)?,
                        )
                    };
                    occupied = add(occupied, add(if index == 0 { 0 } else { main_gap }, main)?)?;
                    let _ = cross;
                }
                if occupied > main_size {
                    // Flex shrink is weighted by the inner flex base size; visible overflow has an intrinsic automatic minimum we cannot measure.
                    let deficit = sub(occupied, main_size)?;
                    let mut weights = Vec::with_capacity(line.len());
                    let mut total = 0_i128;
                    for item in &line {
                        let main = if row { item.width } else { item.height };
                        let padding = if row {
                            add(item.padding.left, item.padding.right)?
                        } else {
                            add(item.padding.top, item.padding.bottom)?
                        };
                        let inner = sub(main, padding)?;
                        if inner < 0 {
                            return Err("flex padding exceeds item size".into());
                        }
                        let weight = i128::from(inner)
                            .checked_mul(i128::from(item.shrink))
                            .ok_or("flex shrink overflow")?;
                        total = total.checked_add(weight).ok_or("flex shrink overflow")?;
                        weights.push(weight);
                    }
                    if total == 0 {
                        return Err("flex overflow cannot be shrunk".into());
                    }
                    for (item, weight) in line.iter_mut().zip(weights) {
                        if weight == 0 {
                            continue;
                        }
                        let node = self.nodes.get(&item.ordinal).ok_or("missing flex item")?;
                        let minimum = if row { "min-width" } else { "min-height" };
                        if node.values.get("overflow").map(String::as_str) != Some("hidden")
                            && !node.values.contains_key(minimum)
                        {
                            return Err(
                                "flex shrink with an intrinsic automatic minimum is unsupported"
                                    .into(),
                            );
                        }
                        let weighted = i128::from(deficit)
                            .checked_mul(weight)
                            .ok_or("flex shrink overflow")?;
                        if weighted % total != 0 {
                            return Err("flex shrink resolves to fractional pixels".into());
                        }
                        let shrink =
                            i64::try_from(weighted / total).map_err(|_| "flex shrink overflow")?;
                        let (main, padding) = if row {
                            (&mut item.width, add(item.padding.left, item.padding.right)?)
                        } else {
                            (
                                &mut item.height,
                                add(item.padding.top, item.padding.bottom)?,
                            )
                        };
                        *main = sub(*main, shrink)?;
                        // The current editable box contract cannot represent zero-sized boxes or negative content.
                        if *main <= 0 || *main < padding {
                            return Err("flex shrink requires minimum-size freezing".into());
                        }
                    }
                    occupied = main_size;
                }
                let total_grow = line
                    .iter()
                    .try_fold(0_i64, |sum, item| add(sum, item.grow))?;
                let remaining = sub(main_size, occupied)?;
                if total_grow > 0 && remaining > 0 {
                    for item in &mut line {
                        let weighted = remaining
                            .checked_mul(item.grow)
                            .ok_or("flex growth overflow")?;
                        if weighted % total_grow != 0 {
                            return Err("flex growth resolves to fractional pixels".into());
                        }
                        if row {
                            item.width = add(item.width, weighted / total_grow)?;
                        } else {
                            item.height = add(item.height, weighted / total_grow)?;
                        }
                    }
                    occupied = main_size;
                }
                // A single flex line uses the full cross-axis size, as the CSS alignment model does.
                let line_cross = if wrap == "nowrap" {
                    cross_size
                } else {
                    add(natural_cross, cross_stretch)?
                };
                if add(cross_cursor, line_cross)? > cross_size {
                    return Err("flex lines exceed container cross size".into());
                }
                let free = sub(main_size, occupied)?;
                let count = i64::try_from(line.len()).map_err(|_| "too many flex items")?;
                let (lead, between) = match justify {
                    "flex-start" => (0, 0),
                    "flex-end" => (free, 0),
                    // Logical start/end stay on the physical start/end when flex direction is reversed.
                    "start" => (if reverse { free } else { 0 }, 0),
                    "end" => (if reverse { 0 } else { free }, 0),
                    "center" if free % 2 == 0 => (free / 2, 0),
                    "space-between" if count <= 1 => (0, 0),
                    "space-between" if free % (count - 1) == 0 => (0, free / (count - 1)),
                    "space-around" if free % (count * 2) == 0 => (free / (count * 2), free / count),
                    "space-evenly" if free % (count + 1) == 0 => {
                        (free / (count + 1), free / (count + 1))
                    }
                    _ => return Err("flex alignment resolves to fractional pixels".into()),
                };
                let mut cursor = lead;
                for item in line {
                    let node = self.nodes.get(&item.ordinal).ok_or("missing flex item")?;
                    let item_align = node
                        .values
                        .get("align-self")
                        .map(String::as_str)
                        .filter(|v| *v != "auto")
                        .unwrap_or(align);
                    let (main_before, main_after, cross_before, cross_after, main_len, cross_len) =
                        if row {
                            (
                                if reverse {
                                    item.margin.right
                                } else {
                                    item.margin.left
                                },
                                if reverse {
                                    item.margin.left
                                } else {
                                    item.margin.right
                                },
                                item.margin.top,
                                item.margin.bottom,
                                item.width,
                                item.height,
                            )
                        } else {
                            (
                                if reverse {
                                    item.margin.bottom
                                } else {
                                    item.margin.top
                                },
                                if reverse {
                                    item.margin.top
                                } else {
                                    item.margin.bottom
                                },
                                item.margin.left,
                                item.margin.right,
                                item.height,
                                item.width,
                            )
                        };
                    let spare = sub(sub(sub(line_cross, cross_before)?, cross_after)?, cross_len)?;
                    if spare < 0 {
                        return Err("flex item exceeds its line cross size".into());
                    }
                    let cross_offset = match item_align {
                        "stretch" | "flex-start" | "start" => 0,
                        "flex-end" | "end" => spare,
                        "center" if spare % 2 == 0 => spare / 2,
                        _ => return Err("unsupported or fractional align-self".into()),
                    };
                    let main_cursor = add(cursor, main_before)?;
                    // Reverse coordinates, not iteration: paint order still follows the DOM.
                    let main = if reverse {
                        sub(sub(main_size, main_cursor)?, main_len)?
                    } else {
                        main_cursor
                    };
                    let cross = add(add(cross_cursor, cross_before)?, cross_offset)?;
                    let dx = if node.values.get("position").is_some_and(|v| v == "relative") {
                        node.values
                            .get("left")
                            .map(|v| length(v, content.width, "left", true))
                            .transpose()?
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    let dy = if node.values.get("position").is_some_and(|v| v == "relative") {
                        node.values
                            .get("top")
                            .map(|v| length(v, content.height, "top", true))
                            .transpose()?
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    let r = if row {
                        Rect {
                            x: add(add(content.x, main)?, dx)?,
                            y: add(add(content.y, cross)?, dy)?,
                            width: item.width,
                            height: item.height,
                        }
                    } else {
                        Rect {
                            x: add(add(content.x, cross)?, dx)?,
                            y: add(add(content.y, main)?, dy)?,
                            width: item.width,
                            height: item.height,
                        }
                    };
                    cursor = add(
                        add(add(main_cursor, main_len)?, main_after)?,
                        add(main_gap, between)?,
                    )?;
                    self.place(
                        item.ordinal,
                        parent,
                        r,
                        item.padding,
                        inherited,
                        (containing, containing_definite),
                    )?;
                }
                cross_cursor = add(
                    add(cross_cursor, line_cross)?,
                    add(cross_gap, cross_between)?,
                )?;
            }
        }
        for item in absolute {
            let node = self
                .nodes
                .get(&item.ordinal)
                .ok_or("missing absolute item")?;
            let left = node
                .values
                .get("left")
                .ok_or("absolute layout requires left")?;
            let top = node
                .values
                .get("top")
                .ok_or("absolute layout requires top")?;
            // Percentages, margins and offsets share the same grid-area containing block.
            let basis = grid_areas
                .as_ref()
                .and_then(|(_, areas)| areas.get(&item.ordinal))
                .copied()
                .unwrap_or(containing);
            let x = add(
                add(basis.x, length(left, basis.width, "left", true)?)?,
                item.margin.left,
            )?;
            let y = add(
                add(basis.y, length(top, basis.height, "top", true)?)?,
                item.margin.top,
            )?;
            self.place(
                item.ordinal,
                parent,
                Rect {
                    x,
                    y,
                    width: item.width,
                    height: item.height,
                },
                item.padding,
                inherited,
                (containing, containing_definite),
            )?;
        }
        Ok(())
    }
}

pub(crate) fn resolve(
    report: &Inspection,
    root: &MarkupNode,
    stylesheets: &Stylesheets,
    width: u32,
    height: u32,
) -> Result<Option<Layout>, String> {
    let by_id: BTreeMap<usize, &MarkupNode> = report
        .markup_nodes
        .iter()
        .map(|node| (node.dom_ordinal, node))
        .collect();
    let mut descendants = BTreeSet::from([root.dom_ordinal]);
    let mut children = BTreeMap::<usize, Vec<usize>>::new();
    let mut used_ids = BTreeSet::new();
    let mut nested = false;
    for node in &report.markup_nodes {
        if let Some(id) = attribute(node, "id") {
            used_ids.insert(id.to_owned());
        }
        let Some(parent) = node.parent_ordinal else {
            continue;
        };
        if !descendants.contains(&parent) || node.kind != "element" {
            continue;
        }
        if matches!(node.tag.as_deref(), Some("script" | "style")) {
            continue;
        }
        if !matches!(
            node.tag.as_deref(),
            Some(
                "div"
                    | "section"
                    | "article"
                    | "header"
                    | "footer"
                    | "main"
                    | "aside"
                    | "nav"
                    | "span"
                    | "img"
                    | "video"
                    | "audio"
            )
        ) {
            return Err(format!("unsupported nested element {:?}", node.tag));
        }
        if parent != root.dom_ordinal {
            nested = true;
        }
        descendants.insert(node.dom_ordinal);
        if node.tag.as_deref() == Some("audio") {
            if parent != root.dom_ordinal {
                return Err("nested audio requires grouped audio clock support".into());
            }
            continue;
        }
        children.entry(parent).or_default().push(node.dom_ordinal);
    }
    let mut scratch = stylesheets.clone();
    let mut computed = BTreeMap::new();
    let mut extra = false;
    for ordinal in &descendants {
        let node = *by_id.get(ordinal).ok_or("missing DOM element")?;
        if node.tag.as_deref() == Some("audio") {
            continue;
        }
        let css = scratch.computed(
            attribute(node, "id"),
            attribute(node, "class"),
            attribute(node, "style"),
        )?;
        let values = parse_style(&css)?;
        extra |= values.keys().any(|name| layout_property(name))
            || (*ordinal != root.dom_ordinal && values.contains_key("overflow"))
            || (*ordinal == root.dom_ordinal
                && [
                    "font-family",
                    "font-size",
                    "font-weight",
                    "font-style",
                    "color",
                    "white-space",
                ]
                .iter()
                .any(|name| values.contains_key(*name)));
        computed.insert(*ordinal, values);
    }
    if !nested && !extra {
        return Ok(None);
    }
    let mut nodes = BTreeMap::new();
    let text_parents: BTreeSet<usize> = report
        .markup_nodes
        .iter()
        .filter(|child| {
            child.kind == "text"
                && child
                    .text
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
        })
        .filter_map(|child| child.parent_ordinal)
        .collect();
    for (ordinal, values) in computed {
        let node = *by_id.get(&ordinal).ok_or("missing DOM element")?;
        let id = if ordinal == root.dom_ordinal {
            attribute(root, "data-composition-id")
                .ok_or("missing composition ID")?
                .to_owned()
        } else if let Some(id) = attribute(node, "id") {
            id.to_owned()
        } else {
            let mut serial = 0u32;
            loop {
                let id = format!("hf_auto_{ordinal}_{serial}");
                if used_ids.insert(id.clone()) {
                    break id;
                }
                serial = serial.checked_add(1).ok_or("synthetic ID overflow")?;
            }
        };
        let child_nodes = children.remove(&ordinal).unwrap_or_default();
        let group = ordinal == root.dom_ordinal || !child_nodes.is_empty();
        if group
            && !matches!(
                node.tag.as_deref(),
                Some(
                    "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "nav"
                )
            )
        {
            return Err("only block containers may contain visual children".into());
        }
        let text = text_parents.contains(&ordinal);
        let media = matches!(node.tag.as_deref(), Some("img" | "video"));
        let inline_default = matches!(node.tag.as_deref(), Some("span" | "img" | "video"));
        nodes.insert(
            ordinal,
            NodeStyle {
                id,
                values,
                children: child_nodes,
                group,
                text,
                media,
                inline_default,
            },
        );
    }
    let root_style = nodes
        .get(&root.dom_ordinal)
        .ok_or("missing root style")?
        .values
        .clone();
    for name in root_style.keys() {
        if !matches!(
            name.as_str(),
            "position"
                | "width"
                | "height"
                | "background-color"
                | "overflow"
                | "display"
                | "box-sizing"
                | "min-width"
                | "min-height"
                | "padding"
                | "padding-top"
                | "padding-right"
                | "padding-bottom"
                | "padding-left"
                | "gap"
                | "row-gap"
                | "column-gap"
                | "flex-direction"
                | "flex-wrap"
                | "justify-content"
                | "align-items"
                | "align-content"
                | "justify-items"
                | "grid-template-columns"
                | "grid-template-rows"
                | "grid-auto-rows"
                | "grid-auto-columns"
                | "grid-auto-flow"
                | "font-family"
                | "font-size"
                | "font-weight"
                | "font-style"
                | "color"
                | "white-space"
        ) {
            return Err(format!("unsupported composition CSS property {name}"));
        }
    }
    let background = root_style
        .get("background-color")
        .ok_or("composition background-color is required")?;
    if root_style
        .get("position")
        .is_none_or(|value| value != "relative")
        || root_style
            .get("overflow")
            .is_none_or(|value| value != "hidden")
    {
        return Err("composition must use position:relative and overflow:hidden".into());
    }
    let viewport = Rect {
        x: 0,
        y: 0,
        width: i64::from(width),
        height: i64::from(height),
    };
    let w = root_style.get("width").ok_or("missing root width")?;
    let h = root_style.get("height").ok_or("missing root height")?;
    if length(w, viewport.width, "width", false)? != viewport.width
        || length(h, viewport.height, "height", false)? != viewport.height
    {
        return Err("composition CSS size must match data dimensions".into());
    }
    let padding = edges(&root_style, "padding", viewport.width, false)?;
    if (padding.top != 0 || padding.right != 0 || padding.bottom != 0 || padding.left != 0)
        && root_style.get("box-sizing").map(String::as_str) != Some("border-box")
    {
        return Err("root padding requires box-sizing:border-box".into());
    }
    let root_css = format!(
        "position:relative;width:{width}px;height:{height}px;background-color:{background};overflow:hidden;"
    );
    let mut inherited = BTreeMap::new();
    for name in [
        "font-family",
        "font-size",
        "font-weight",
        "font-style",
        "color",
        "white-space",
    ] {
        if let Some(value) = root_style.get(name) {
            inherited.insert(name.to_owned(), value.clone());
        }
    }
    let mut builder = Builder {
        nodes,
        output: BTreeMap::new(),
        viewport,
    };
    builder.children(
        root.dom_ordinal,
        viewport,
        padding,
        &inherited,
        viewport,
        true,
    )?;
    Ok(Some(Layout {
        elements: builder.output,
        root_css,
    }))
}
