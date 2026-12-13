//! Bounded, deterministic placement of measured motion elements.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_DEPTH: usize = 32;
const MAX_ITEMS: usize = 4096;

/// An element ID or another stack in placement order.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum StackItem {
    Element(String),
    Stack(Box<Stack>),
}

impl From<&str> for StackItem {
    fn from(value: &str) -> Self {
        Self::Element(value.to_owned())
    }
}
impl From<String> for StackItem {
    fn from(value: String) -> Self {
        Self::Element(value)
    }
}

/// Padding can be uniform or independently specified on each side.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Padding {
    Uniform(f32),
    Sides(PaddingSides),
}

impl Default for Padding {
    fn default() -> Self {
        Self::Uniform(0.0)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PaddingSides {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

/// Place elements or nested stacks in a row or column.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stack {
    pub direction: String,
    #[serde(default, skip_serializing_if = "zero_origin")]
    pub x: f32,
    #[serde(default, skip_serializing_if = "zero_origin")]
    pub y: f32,
    #[serde(default)]
    pub gap: f32,
    pub item_size: Option<f32>,
    pub elements: Vec<StackItem>,
    pub align: Option<String>,
    pub justify: Option<String>,
    pub length: Option<f32>,
    #[serde(default)]
    pub wrap: bool,
    #[serde(default)]
    pub padding: Padding,
    pub line_gap: Option<f32>,
    /// Position the measured block on its owner's canvas instead of at `x`/`y`.
    pub place: Option<Place>,
}

/// Per-axis placement of a root stack's block: `start`, `center` or `end` of the owner canvas.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub x: Option<String>,
    pub y: Option<String>,
}

// An omitted axis round-trips as implicit zero, leaving placement free to own that axis.
fn zero_origin(value: &f32) -> bool {
    *value == 0.0
}

fn place_factor(value: Option<&str>, origin: f32, axis: &str) -> Result<Option<f64>, String> {
    let factor = match value {
        None => return Ok(None),
        Some("start") => 0.0,
        Some("center") => 0.5,
        Some("end") => 1.0,
        Some(other) => {
            return Err(format!(
                "stack place.{axis} must be start, center or end, not `{other}`"
            ));
        }
    };
    if origin != 0.0 {
        return Err(format!(
            "stack sets both {axis} and place.{axis}; remove one"
        ));
    }
    Ok(Some(factor))
}

/// A measured box in the coordinate space of its element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Bounds {
    fn valid(self) -> bool {
        [self.left, self.top, self.right, self.bottom]
            .iter()
            .all(|value| value.is_finite())
            && self.left <= self.right
            && self.top <= self.bottom
    }

    fn width(self) -> f64 {
        self.right - self.left
    }

    fn height(self) -> f64 {
        self.bottom - self.top
    }
}

#[derive(Debug)]
pub(crate) struct Layout {
    pub positions: BTreeMap<String, [f64; 2]>,
    pub bounds: Vec<Bounds>,
}

struct Placed {
    bounds: Bounds,
    // Positions remain f64 until the entire tree has been translated.
    positions: BTreeMap<String, [f64; 2]>,
}

struct Child {
    bounds: Bounds,
    positions: BTreeMap<String, [f64; 2]>,
    main: f64,
    cross: f64,
}

fn padding(padding: &Padding) -> Result<[f64; 4], String> {
    let values = match padding {
        Padding::Uniform(value) => [*value; 4],
        Padding::Sides(value) => [value.left, value.top, value.right, value.bottom],
    };
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err("stack padding must be finite and nonnegative".into());
    }
    Ok(values.map(f64::from))
}

fn build_stack<F>(
    stack: &Stack,
    depth: usize,
    count: &mut usize,
    seen: &mut BTreeSet<String>,
    measure: &mut F,
) -> Result<Placed, String>
where
    F: FnMut(&str, Option<f32>, bool) -> Result<Bounds, String>,
{
    if depth > MAX_DEPTH {
        return Err(format!("stack nesting exceeds {MAX_DEPTH}"));
    }
    *count = count.checked_add(1).ok_or("stack item count overflow")?;
    if *count > MAX_ITEMS {
        return Err(format!("stack item count exceeds {MAX_ITEMS}"));
    }
    if !stack.x.is_finite() || !stack.y.is_finite() || !stack.gap.is_finite() {
        return Err("stack position and gap must be finite".into());
    }
    if depth > 0 && (stack.x != 0.0 || stack.y != 0.0) {
        return Err("nested stack x and y must be zero".into());
    }
    if depth > 0 && stack.place.is_some() {
        return Err("only a root stack accepts place".into());
    }
    if stack.item_size.is_some_and(|v| !v.is_finite() || v < 0.0) {
        return Err("stack item_size must be finite and nonnegative".into());
    }
    let row = match stack.direction.as_str() {
        "row" => true,
        "column" => false,
        _ => return Err("stack direction must be row or column".into()),
    };
    let align = match stack.align.as_deref() {
        None | Some("start") => 0.0,
        Some("center") => 0.5,
        Some("end") => 1.0,
        _ => return Err("stack align must be start, center or end".into()),
    };
    let between = match stack.justify.as_deref() {
        None | Some("start") => false,
        Some("space_between") => true,
        _ => return Err("stack justify must be start or space_between".into()),
    };
    let [left, top, right, bottom] = padding(&stack.padding)?;
    let main_padding = if row { left + right } else { top + bottom };
    let length = stack.length.map(f64::from);
    if length.is_some_and(|value| !value.is_finite() || value < main_padding) {
        return Err("stack length must be finite and fit its padding".into());
    }
    if (stack.wrap || between) && length.is_none() {
        return Err("stack wrap and space_between need a finite length".into());
    }
    let available = length.map(|value| value - main_padding);
    let gap = f64::from(stack.gap);
    let line_gap = f64::from(stack.line_gap.unwrap_or(stack.gap));
    if !line_gap.is_finite() || (stack.wrap && (gap < 0.0 || line_gap < 0.0)) {
        return Err("wrapped stack gaps must be finite and nonnegative".into());
    }

    let mut children = Vec::with_capacity(stack.elements.len().min(MAX_ITEMS));
    for item in &stack.elements {
        let placed = match item {
            StackItem::Element(id) => {
                *count = count.checked_add(1).ok_or("stack item count overflow")?;
                if *count > MAX_ITEMS {
                    return Err(format!("stack item count exceeds {MAX_ITEMS}"));
                }
                if !seen.insert(id.clone()) {
                    return Err(format!("element `{id}` appears in more than one stack"));
                }
                let bounds = measure(id, stack.item_size, row)?;
                if !bounds.valid() {
                    return Err(format!("element `{id}` has invalid measured bounds"));
                }
                Placed {
                    bounds,
                    positions: BTreeMap::from([(id.clone(), [0.0, 0.0])]),
                }
            }
            StackItem::Stack(child) => build_stack(child, depth + 1, count, seen, measure)?,
        };
        let (main, cross) = if row {
            (placed.bounds.width(), placed.bounds.height())
        } else {
            (placed.bounds.height(), placed.bounds.width())
        };
        if !main.is_finite() || !cross.is_finite() {
            return Err("stack measured extent overflow".into());
        }
        children.push(Child {
            bounds: placed.bounds,
            positions: placed.positions,
            main,
            cross,
        });
    }

    // Form lines in source order; a too-large item cannot fit even on its own.
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for (index, child) in children.iter().enumerate() {
        let limit = available.unwrap_or(f64::INFINITY);
        if stack.wrap && child.main > limit {
            return Err("stack item does not fit within wrapped length".into());
        }
        let next = if lines.last().is_none_or(Vec::is_empty) {
            child.main
        } else {
            used + gap + child.main
        };
        if lines.is_empty() || (stack.wrap && next > limit) {
            lines.push(Vec::new());
            used = 0.0;
        }
        let line = lines.last_mut().ok_or("missing stack line")?;
        if !line.is_empty() {
            used += gap;
        }
        used += child.main;
        if !used.is_finite() {
            return Err("stack main-axis extent overflow".into());
        }
        line.push(index);
    }

    let mut positions = BTreeMap::new();
    let mut min_x: f64 = 0.0;
    let mut min_y: f64 = 0.0;
    let mut max_x: f64 = left + right;
    let mut max_y: f64 = top + bottom;
    let mut cross_cursor = if row { top } else { left };
    for line in &lines {
        let line_cross = line
            .iter()
            .map(|&index| children[index].cross)
            .fold(0.0, f64::max);
        let sum = line.iter().map(|&index| children[index].main).sum::<f64>();
        let actual_gap = if between {
            let free = available.ok_or("stack justify needs length")? - sum;
            if free < 0.0 {
                return Err("stack items do not fit in length".into());
            }
            if line.len() > 1 {
                free / (line.len() - 1) as f64
            } else {
                0.0
            }
        } else {
            gap
        };
        let mut cursor = if row { left } else { top };
        for &index in line {
            let child = &children[index];
            let cross = cross_cursor + (line_cross - child.cross) * align;
            let (box_x, box_y) = if row {
                (cursor, cross)
            } else {
                (cross, cursor)
            };
            // Local text bounds may start away from the transform origin.
            let shift = [box_x - child.bounds.left, box_y - child.bounds.top];
            for (id, position) in &child.positions {
                let point = [position[0] + shift[0], position[1] + shift[1]];
                if !point.iter().all(|value| value.is_finite()) {
                    return Err("stack position overflow".into());
                }
                positions.insert(id.clone(), point);
            }
            min_x = min_x.min(box_x - left);
            min_y = min_y.min(box_y - top);
            max_x = max_x.max(box_x + child.bounds.width() + right);
            max_y = max_y.max(box_y + child.bounds.height() + bottom);
            cursor += child.main + actual_gap;
        }
        cross_cursor += line_cross + line_gap;
    }
    // An explicit extent supplies a stable parent box for wrapping and justification.
    if let Some(length) = length.filter(|_| stack.wrap || between) {
        if row {
            max_x = max_x.max(length);
        } else {
            max_y = max_y.max(length);
        }
    }
    let bounds = Bounds {
        left: min_x,
        top: min_y,
        right: max_x,
        bottom: max_y,
    };
    if !bounds.valid() {
        return Err("stack bounds overflow".into());
    }
    Ok(Placed { bounds, positions })
}

/// Resolve all root stacks, rejecting shared ownership before publishing positions.
/// `canvas` is the owner's width and height, used only by `place`.
pub(crate) fn arrange<F>(
    stacks: &[Stack],
    canvas: [f64; 2],
    mut measure: F,
) -> Result<Layout, String>
where
    F: FnMut(&str, Option<f32>, bool) -> Result<Bounds, String>,
{
    let mut count = 0;
    let mut seen = BTreeSet::new();
    let mut result = Layout {
        positions: BTreeMap::new(),
        bounds: Vec::new(),
    };
    for stack in stacks {
        let placed = build_stack(stack, 0, &mut count, &mut seen, &mut measure)?;
        let mut origin = [f64::from(stack.x), f64::from(stack.y)];
        if let Some(place) = &stack.place {
            let x = place_factor(place.x.as_deref(), stack.x, "x")?;
            let y = place_factor(place.y.as_deref(), stack.y, "y")?;
            if x.is_none() && y.is_none() {
                return Err("stack place needs x or y".into());
            }
            // The block is the padded bounding box; its edge may differ from the local origin.
            if let Some(factor) = x {
                origin[0] = (canvas[0] - placed.bounds.width()) * factor - placed.bounds.left;
            }
            if let Some(factor) = y {
                origin[1] = (canvas[1] - placed.bounds.height()) * factor - placed.bounds.top;
            }
        }
        for (id, position) in placed.positions {
            // Retain measured subpixel precision until the scene encoder sees it.
            let point = [position[0] + origin[0], position[1] + origin[1]];
            if point
                .iter()
                .any(|value| !value.is_finite() || value.abs() > f64::from(f32::MAX))
            {
                return Err("stack position exceeds representable coordinates".into());
            }
            result.positions.insert(id, point);
        }
        let bounds = Bounds {
            left: placed.bounds.left + origin[0],
            top: placed.bounds.top + origin[1],
            right: placed.bounds.right + origin[0],
            bottom: placed.bounds.bottom + origin[1],
        };
        if !bounds.valid() {
            return Err("stack bounds overflow".into());
        }
        result.bounds.push(bounds);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stack(value: serde_json::Value) -> Stack {
        serde_json::from_value(value).unwrap()
    }

    fn measure(id: &str, _: Option<f32>, _: bool) -> Result<Bounds, String> {
        let (width, height) = match id {
            "a" => (100., 10.),
            "b" => (50., 30.),
            "c" => (50., 20.),
            _ => return Err(format!("unknown element `{id}`")),
        };
        Ok(Bounds {
            left: -2.,
            top: 3.,
            right: width - 2.,
            bottom: height + 3.,
        })
    }

    #[test]
    fn space_between_and_local_offsets_match_expected_positions() {
        let input = stack(json!({"direction":"row","x":20,"y":40,"gap":7,
            "length":400,"align":"center","justify":"space_between","elements":["a","b","c"]}));
        let result = arrange(&[input], [0.0, 0.0], measure).unwrap();
        assert_eq!(result.positions["a"], [22., 47.]);
        assert_eq!(result.positions["b"], [222., 37.]);
        assert_eq!(result.positions["c"], [372., 42.]);
        assert_eq!(result.bounds[0].right, 420.);
    }

    #[test]
    fn wrapping_padding_and_nested_stack_compose() {
        let input = stack(
            json!({"direction":"column","x":10,"y":20,"gap":5,"padding":2,
            "elements":[{"direction":"row","length":110,"wrap":true,"gap":4,
                "line_gap":6,"padding":{"left":3,"top":1,"right":3,"bottom":1},
                "elements":["b","c","a"]}]}),
        );
        let result = arrange(&[input], [0.0, 0.0], measure).unwrap();
        assert_eq!(result.positions["b"], [17., 20.]);
        assert_eq!(result.positions["c"], [71., 20.]);
        assert_eq!(result.positions["a"], [17., 56.]);
    }

    #[test]
    fn duplicated_unknown_and_unbounded_input_fail() {
        let duplicate = stack(
            json!({"direction":"row","elements":["a",{"direction":"column","elements":["a"]}]}),
        );
        assert!(
            arrange(&[duplicate], [0.0, 0.0], measure)
                .unwrap_err()
                .contains("more than one")
        );
        let unknown = stack(json!({"direction":"row","elements":["unknown"]}));
        assert!(
            arrange(&[unknown], [0.0, 0.0], measure)
                .unwrap_err()
                .contains("unknown")
        );
        let missing_length = stack(json!({"direction":"row","wrap":true,"elements":["a"]}));
        assert!(
            arrange(&[missing_length], [0.0, 0.0], measure)
                .unwrap_err()
                .contains("length")
        );
        let shifted_nested =
            stack(json!({"direction":"row","elements":[{"direction":"row","x":1,"elements":[]}]}));
        assert!(
            arrange(&[shifted_nested], [0.0, 0.0], measure)
                .unwrap_err()
                .contains("nested")
        );
    }

    #[test]
    fn place_positions_the_block_on_the_canvas_and_rejects_contradictions() {
        let input = stack(
            json!({"direction":"column","gap":5,"padding":4,"align":"center",
            "place":{"x":"center","y":"end"},"elements":["a","b"]}),
        );
        let result = arrange(&[input], [300., 200.], measure).unwrap();
        let bounds = result.bounds[0];
        assert_eq!((bounds.left + bounds.right) / 2., 150.);
        assert_eq!(bounds.bottom, 200.);
        // 108 wide block: left edge 96, padding 4, local bounds start at -2.
        assert_eq!(result.positions["a"], [102., 148.]);
        let mixed = stack(json!({"direction":"row","y":7,"place":{"x":"end"},"elements":["a"]}));
        let result = arrange(&[mixed], [300., 200.], measure).unwrap();
        assert_eq!(result.positions["a"], [202., 4.]);
        for (bad, message) in [
            (
                json!({"direction":"row","x":5,"place":{"x":"center"},"elements":["a"]}),
                "both x",
            ),
            (
                json!({"direction":"row","place":{},"elements":["a"]}),
                "needs x or y",
            ),
            (
                json!({"direction":"row","place":{"y":"middle"},"elements":["a"]}),
                "start, center or end",
            ),
            (
                json!({"direction":"row","elements":[{"direction":"row","place":{"x":"center"},"elements":["a"]}]}),
                "root",
            ),
        ] {
            let error = arrange(&[stack(bad)], [300., 200.], measure).unwrap_err();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn negative_legacy_gaps_are_reflected_in_bounds() {
        let input = stack(json!({"direction":"row","gap":-120,"elements":["a","b"]}));
        let result = arrange(&[input], [0.0, 0.0], measure).unwrap();
        assert_eq!(result.positions["b"], [-18., -3.]);
        assert_eq!(result.bounds[0].left, -20.);
    }
}
