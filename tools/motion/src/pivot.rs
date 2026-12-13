//! Resolve authoring pivots in the same local coordinates used by the renderer.
use crate::{Composition, Element};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) struct PivotCompiler<'a> {
    composition: &'a Composition,
    root: &'a Path,
    renderer: Option<rve_render::Renderer>,
}

impl<'a> PivotCompiler<'a> {
    pub(crate) fn new(composition: &'a Composition, root: &'a Path) -> Self {
        Self {
            composition,
            root,
            renderer: None,
        }
    }

    pub(crate) fn anchor(
        &mut self,
        element: &Element,
        content: &Value,
    ) -> Result<Option<[f64; 2]>, String> {
        let Some(pivot) = &element.pivot else {
            return Ok(None);
        };
        if pivot != "center" {
            return Err(format!("element `{}` pivot must be `center`", element.id));
        }
        let anchor = match element.kind.as_str() {
            "text" => self.text_center(element, content)?,
            // Native circles are centered at the local origin.
            "circle" => [0.0, 0.0],
            "component" => {
                let id = element
                    .component
                    .as_deref()
                    .ok_or("component needs an id")?;
                let component = self
                    .composition
                    .components
                    .iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| {
                        format!(
                            "element `{}` references unknown component `{id}`",
                            element.id
                        )
                    })?;
                [
                    f64::from(component.width) / 2.0,
                    f64::from(component.height) / 2.0,
                ]
            }
            _ => {
                let (Some(width), Some(height)) = (element.width, element.height) else {
                    return Err(format!(
                        "element `{}` center pivot needs width and height",
                        element.id
                    ));
                };
                if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
                    return Err(format!(
                        "element `{}` center pivot needs positive finite dimensions",
                        element.id
                    ));
                }
                [f64::from(width) / 2.0, f64::from(height) / 2.0]
            }
        };
        Ok(Some(anchor))
    }

    fn text_center(&mut self, element: &Element, content: &Value) -> Result<[f64; 2], String> {
        let bounds = self.text_bounds(element, content)?;
        Ok([
            (bounds.left + bounds.right) / 2.0,
            (bounds.top + bounds.bottom) / 2.0,
        ])
    }

    // Reuse the exact shaped bounds for placement and pivot selection.
    pub(crate) fn text_bounds(
        &mut self,
        element: &Element,
        content: &Value,
    ) -> Result<rve_render::TextInkBounds, String> {
        // Construct a font-only probe so unrelated visual and audio assets are never read.
        let document = json!({
            "schema_version": 18, "name": "pivot text measurement", "width": 1, "height": 1,
            "fps": {"numerator": 30, "denominator": 1}, "duration_frames": 1,
            "background": [0, 0, 0, 0],
            "fonts": super::scene_fonts_json(self.composition),
            "layers": [{"id": "text", "content": content, "color": [1, 1, 1, 1]}]
        });
        let scene: rve_scene::Scene = serde_json::from_value(document)
            .map_err(|error| format!("element `{}` pivot text: {error}", element.id))?;
        if self.renderer.is_none() {
            self.renderer = Some(
                rve_render::Renderer::new(&scene, self.root)
                    .map_err(|error| format!("element `{}` pivot font: {error}", element.id))?,
            );
        }
        let renderer = self.renderer.as_mut().ok_or("pivot renderer unavailable")?;
        renderer
            .measure_text_layout(&scene.layers[0])
            .map(|layout| layout.bounds)
            .map_err(|error| format!("element `{}` pivot text: {error}", element.id))
    }
}
