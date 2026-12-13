//! Measure authored elements with the renderer before expanding timed copies.
use crate::{
    Composition, Element, Stack, counter_steps, layout, pivot::PivotCompiler, text_content,
};
use std::{collections::BTreeMap, path::Path};

// Bound shaping work across counter variants, not merely the final scene size.
const MAX_MEASURED_TEXT_BYTES: usize = 1_048_576;

struct Measurements<'a> {
    composition: &'a Composition,
    text: PivotCompiler<'a>,
    measured_text_bytes: usize,
}

impl<'a> Measurements<'a> {
    fn new(composition: &'a Composition, root: &'a Path) -> Self {
        Self {
            composition,
            text: PivotCompiler::new(composition, root),
            measured_text_bytes: 0,
        }
    }

    fn measure(
        &mut self,
        element: &Element,
        fallback: Option<f32>,
        duration: u32,
    ) -> Result<layout::Bounds, String> {
        let bounds = |left, top, right, bottom| layout::Bounds {
            left,
            top,
            right,
            bottom,
        };
        if element.kind == "circle" {
            let radius = element
                .radius
                .filter(|radius| radius.is_finite() && *radius > 0.0)
                .ok_or_else(|| format!("circle element `{}` needs positive radius", element.id))?;
            let radius = f64::from(radius);
            return Ok(bounds(-radius, -radius, radius, radius));
        }
        if element.kind == "component" {
            let id = element
                .component
                .as_deref()
                .ok_or("component needs an id")?;
            let child = self
                .composition
                .components
                .iter()
                .find(|item| item.id == id)
                .ok_or_else(|| format!("unknown component `{id}`"))?;
            return Ok(bounds(
                0.0,
                0.0,
                f64::from(child.width),
                f64::from(child.height),
            ));
        }
        let width = element.width.or(fallback);
        let height = element.height.or(fallback);
        if element.kind == "text" && (width.is_none() || height.is_none()) {
            let values = match &element.count {
                Some(count) => counter_steps(element, count, duration)?
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect(),
                None => vec![
                    element
                        .text
                        .clone()
                        .ok_or_else(|| format!("text element `{}` needs text", element.id))?,
                ],
            };
            let mut union: Option<layout::Bounds> = None;
            for value in values {
                self.measured_text_bytes = self
                    .measured_text_bytes
                    .checked_add(value.len())
                    .ok_or("layout text budget overflow")?;
                if self.measured_text_bytes > MAX_MEASURED_TEXT_BYTES {
                    return Err("layout text exceeds measurement budget".into());
                }
                let content = text_content(element, &value)?;
                let measured = self.text.text_bounds(element, &content)?;
                let current = bounds(measured.left, measured.top, measured.right, measured.bottom);
                union = Some(match union {
                    None => current,
                    Some(previous) => bounds(
                        previous.left.min(current.left),
                        previous.top.min(current.top),
                        previous.right.max(current.right),
                        previous.bottom.max(current.bottom),
                    ),
                });
            }
            let measured = union.ok_or("counter has no measured values")?;
            // Explicit sizes preserve authored slot dimensions independently of the measured axis.
            let (left, right) =
                width.map_or((measured.left, measured.right), |w| (0.0, f64::from(w)));
            let (top, bottom) =
                height.map_or((measured.top, measured.bottom), |h| (0.0, f64::from(h)));
            return Ok(bounds(left, top, right, bottom));
        }
        let width = width
            .ok_or_else(|| format!("stacked element `{}` needs width or item_size", element.id))?;
        let height = height
            .ok_or_else(|| format!("stacked element `{}` needs height or item_size", element.id))?;
        Ok(bounds(0.0, 0.0, f64::from(width), f64::from(height)))
    }
}

fn owner_layout(
    measurements: &mut Measurements<'_>,
    elements: &[Element],
    stacks: &[Stack],
    canvas: (u32, u32),
    duration: u32,
) -> Result<layout::Layout, String> {
    let mut by_id = BTreeMap::new();
    for element in elements {
        if by_id.insert(element.id.as_str(), element).is_some() {
            return Err(format!("duplicate element id `{}`", element.id));
        }
    }
    layout::arrange(
        stacks,
        [f64::from(canvas.0), f64::from(canvas.1)],
        |id, fallback, _row| {
            let element = by_id
                .get(id)
                .ok_or_else(|| format!("stack names unknown element `{id}`"))?;
            measurements.measure(element, fallback, duration)
        },
    )
}

pub(crate) fn apply(composition: &mut Composition, root: &Path) -> Result<(), String> {
    if composition
        .scenes
        .iter()
        .all(|scene| scene.stacks.is_empty())
        && composition
            .components
            .iter()
            .all(|component| component.stacks.is_empty())
    {
        return Ok(());
    }
    // Resolve into independent placements before mutating any owner.
    let (scene_layouts, component_layouts) = {
        let mut measurements = Measurements::new(composition, root);
        let scenes = composition
            .scenes
            .iter()
            .map(|scene| {
                if scene.stacks.is_empty() {
                    Ok(None)
                } else {
                    owner_layout(
                        &mut measurements,
                        &scene.elements,
                        &scene.stacks,
                        (composition.width, composition.height),
                        scene.duration_frames,
                    )
                    .map(Some)
                }
            })
            .collect::<Result<Vec<_>, String>>()?;
        let components = composition
            .components
            .iter()
            .map(|component| {
                if component.stacks.is_empty() {
                    Ok(None)
                } else {
                    owner_layout(
                        &mut measurements,
                        &component.elements,
                        &component.stacks,
                        (component.width, component.height),
                        component.duration_frames,
                    )
                    .map(Some)
                }
            })
            .collect::<Result<Vec<_>, String>>()?;
        (scenes, components)
    };
    for (target, placed) in composition.scenes.iter_mut().zip(scene_layouts) {
        let Some(placed) = placed else {
            continue;
        };
        for element in &mut target.elements {
            if let Some(position) = placed.positions.get(&element.id) {
                // Preserve precise measured coordinates while keeping the authored f32 view.
                element.layout_position = Some(*position);
                [element.x, element.y] = [position[0] as f32, position[1] as f32];
            }
        }
        target.layout_bounds = placed
            .bounds
            .iter()
            .map(|b| [b.left, b.top, b.right, b.bottom])
            .collect();
    }
    for (target, placed) in composition.components.iter_mut().zip(component_layouts) {
        let Some(placed) = placed else {
            continue;
        };
        for element in &mut target.elements {
            if let Some(position) = placed.positions.get(&element.id) {
                // Preserve precise measured coordinates while keeping the authored f32 view.
                element.layout_position = Some(*position);
                [element.x, element.y] = [position[0] as f32, position[1] as f32];
            }
        }
    }
    Ok(())
}
