//! Bounded local glyph-bitmap measurement and discrete size selection.
use crate::{GlyphBitmap, MAX_FONT_SIZE, RenderError, Renderer, TextKey};
use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};
use rve_scene::{Content, Layer, Scene};

/// Conservative union of raster glyph rectangles in the layer's untransformed local coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInkBounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// The largest fitting size among the explicitly sampled sizes, not a continuous optimum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInkFit {
    pub font_size: f64,
    pub bounds: Option<TextInkBounds>,
    pub trials: u8,
}

/// Union of static glyph bitmaps and shaped line/advance boxes before any scene transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLayoutBounds {
    pub bounds: TextInkBounds,
    pub ink_bounds: Option<TextInkBounds>,
    pub visual_lines: u32,
}

/// A discrete candidate and the local translation aligning its bounds to a box origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLayoutFit {
    pub font_size: f64,
    pub layout: TextLayoutBounds,
    pub align_offset: [f64; 2],
    pub trials: u8,
}

fn bounds(bitmaps: &[GlyphBitmap]) -> Option<TextInkBounds> {
    let mut result: Option<TextInkBounds> = None;
    for bitmap in bitmaps {
        // Empty glyphs, such as spaces, have no ink rectangle.
        if bitmap.width == 0 || bitmap.height == 0 {
            continue;
        }
        let item = TextInkBounds {
            left: bitmap.x,
            top: bitmap.y,
            right: bitmap.x + f64::from(bitmap.width),
            bottom: bitmap.y + f64::from(bitmap.height),
        };
        result = Some(match result {
            None => item,
            Some(previous) => TextInkBounds {
                left: previous.left.min(item.left),
                top: previous.top.min(item.top),
                right: previous.right.max(item.right),
                bottom: previous.bottom.max(item.bottom),
            },
        });
    }
    result
}

impl Renderer {
    // Legacy entry points always measure in the retained root scope.
    pub fn measure_text_ink(
        &mut self,
        layer: &Layer,
    ) -> Result<Option<TextInkBounds>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_root_font_scope()?;
        self.measure_text_ink_active(layer)
    }

    /// Measure or fit using the explicitly selected visual definition owner.
    pub fn measure_text_ink_for_owner(
        &mut self,
        scene: &Scene,
        composition: Option<&str>,
        layer: &Layer,
    ) -> Result<Option<TextInkBounds>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_font_scope(scene, composition)?;
        self.measure_text_ink_active(layer)
    }

    // Legacy entry points always measure in the retained root scope.
    pub fn measure_text_layout(&mut self, layer: &Layer) -> Result<TextLayoutBounds, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_root_font_scope()?;
        self.measure_text_layout_active(layer)
    }

    /// Return the first shaped baseline as a local y coordinate for aligning separate text layers.
    pub fn measure_text_layout_with_baseline(
        &mut self,
        layer: &Layer,
    ) -> Result<(TextLayoutBounds, Option<f64>), RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_root_font_scope()?;
        self.measure_text_geometry_active(layer)
    }

    /// Measure or fit using the explicitly selected visual definition owner.
    pub fn measure_text_layout_for_owner(
        &mut self,
        scene: &Scene,
        composition: Option<&str>,
        layer: &Layer,
    ) -> Result<TextLayoutBounds, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_font_scope(scene, composition)?;
        self.measure_text_layout_active(layer)
    }

    // Legacy entry points always measure in the retained root scope.
    pub fn fit_text_layout(
        &mut self,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextLayoutFit>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_root_font_scope()?;
        self.fit_text_layout_active(layer, max_height, min_size, max_size, steps)
    }

    /// Measure or fit using the explicitly selected visual definition owner.
    // Keep the legacy fitting parameters alongside the explicit scope selector.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_text_layout_for_owner(
        &mut self,
        scene: &Scene,
        composition: Option<&str>,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextLayoutFit>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_font_scope(scene, composition)?;
        self.fit_text_layout_active(layer, max_height, min_size, max_size, steps)
    }

    // Legacy entry points always measure in the retained root scope.
    pub fn fit_text_ink(
        &mut self,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextInkFit>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_root_font_scope()?;
        self.fit_text_ink_active(layer, max_height, min_size, max_size, steps)
    }

    /// Measure or fit using the explicitly selected visual definition owner.
    // Keep the legacy fitting parameters alongside the explicit scope selector.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_text_ink_for_owner(
        &mut self,
        scene: &Scene,
        composition: Option<&str>,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextInkFit>, RenderError> {
        self.frame_work.font_scope_bytes = 0;
        self.select_font_scope(scene, composition)?;
        self.fit_text_ink_active(layer, max_height, min_size, max_size, steps)
    }

    fn ink_key(&self, layer: &Layer, font_size: f64) -> Result<TextKey, RenderError> {
        if layer.text_layout.is_some() {
            // Legacy fit bounds assume wrapping and a top-origin box, not Canvas anchoring.
            return Err(RenderError::UnsupportedContent(
                "text fit for Canvas text layout",
            ));
        }
        let Content::Text {
            text,
            font,
            max_width,
            ..
        } = &layer.content
        else {
            return Err(RenderError::Validation(
                "text ink measurement requires a text layer".into(),
            ));
        };
        if layer.id.is_empty() || layer.id.len() > 128 || text.chars().take(513).count() > 512 {
            return Err(RenderError::ResourceLimit(
                "text ink measurement identity or 512 scalar limit",
            ));
        }
        if !font_size.is_finite()
            || font_size <= 0.0
            || font_size > MAX_FONT_SIZE
            || !max_width.is_finite()
            || *max_width <= 0.0
            || *max_width > 1_000_000.0
        {
            return Err(RenderError::InvalidGeometry);
        }
        let family = self
            .fonts
            .get(font)
            .ok_or_else(|| RenderError::MissingFont(font.clone()))?;
        Ok(TextKey {
            scope: self.active_font_scope_digest,
            text: text.clone(),
            family: family.clone(),
            size: font_size.to_bits(),
            max_width: max_width.to_bits(),
            single_line: false,
            direction: None,
            canvas_baseline_metrics: false,
        })
    }

    /// Measure untransformed static glyph bitmap boxes using the renderer's captured font bytes.
    /// This excludes spaces without ink, empty lines, animation, transforms, effects and masks.
    fn measure_text_ink_active(
        &mut self,
        layer: &Layer,
    ) -> Result<Option<TextInkBounds>, RenderError> {
        let Content::Text { size, .. } = &layer.content else {
            return Err(RenderError::Validation(
                "text ink measurement requires a text layer".into(),
            ));
        };
        let key = self.ink_key(layer, *size)?;
        let bitmaps = self.text_bitmaps(&layer.id, key)?;
        Ok(bounds(&bitmaps))
    }

    fn measure_key_layout(
        &mut self,
        layer: &Layer,
        key: TextKey,
    ) -> Result<(TextLayoutBounds, Option<f64>), RenderError> {
        let size = f64::from_bits(key.size) as f32;
        let width = f64::from_bits(key.max_width) as f32;
        if !size.is_finite() || size <= 0.0 || !width.is_finite() || width <= 0.0 {
            return Err(RenderError::InvalidGeometry);
        }
        // Use the same COSMIC metrics and shaping options as the static renderer.
        let mut buffer = Buffer::new(&mut self.font_system, Metrics::new(size, size * 1.25));
        buffer.set_size(Some(width), None);
        buffer.set_text(
            &key.text,
            &Attrs::new().family(Family::Name(&key.family)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut self.font_system, false);
        let mut area = TextInkBounds {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        let mut lines = 0_u32;
        let mut baseline = None;
        let mut glyphs = 0_usize;
        for run in buffer.layout_runs() {
            lines = lines
                .checked_add(1)
                .ok_or(RenderError::ResourceLimit("text layout line count"))?;
            if lines > 4096
                || !run.line_y.is_finite()
                || !run.line_top.is_finite()
                || !run.line_height.is_finite()
                || !run.line_w.is_finite()
                || run.line_height < 0.0
                || run.line_w < 0.0
            {
                return Err(RenderError::ResourceLimit(
                    "text layout line count or geometry",
                ));
            }
            // The shaper supplies the font-specific baseline, including its line offset.
            baseline.get_or_insert(f64::from(run.line_y));
            area.top = area.top.min(f64::from(run.line_top));
            area.bottom = area
                .bottom
                .max(f64::from(run.line_top) + f64::from(run.line_height));
            area.right = area.right.max(f64::from(run.line_w));
            for glyph in run.glyphs {
                glyphs = glyphs
                    .checked_add(1)
                    .filter(|count| *count <= crate::MAX_TEXT_GLYPHS)
                    .ok_or(RenderError::ResourceLimit("text layout glyph count"))?;
                if !glyph.x.is_finite() || !glyph.w.is_finite() {
                    return Err(RenderError::InvalidGeometry);
                }
                let a = f64::from(glyph.x);
                let b = a + f64::from(glyph.w);
                area.left = area.left.min(a.min(b));
                area.right = area.right.max(a.max(b));
            }
        }
        drop(buffer);
        let bitmaps = self.text_bitmaps(&layer.id, key)?;
        let ink_bounds = bounds(&bitmaps);
        if let Some(ink) = ink_bounds {
            area.left = area.left.min(ink.left);
            area.top = area.top.min(ink.top);
            area.right = area.right.max(ink.right);
            area.bottom = area.bottom.max(ink.bottom);
        }
        Ok((
            TextLayoutBounds {
                bounds: area,
                ink_bounds,
                visual_lines: lines,
            },
            baseline,
        ))
    }

    /// Measure static line/advance boxes and glyph ink, excluding scene placement and effects.
    fn measure_text_layout_active(
        &mut self,
        layer: &Layer,
    ) -> Result<TextLayoutBounds, RenderError> {
        self.measure_text_geometry_active(layer)
            .map(|(layout, _)| layout)
    }

    fn measure_text_geometry_active(
        &mut self,
        layer: &Layer,
    ) -> Result<(TextLayoutBounds, Option<f64>), RenderError> {
        let Content::Text { size, .. } = &layer.content else {
            return Err(RenderError::Validation(
                "text layout measurement requires a text layer".into(),
            ));
        };
        let key = self.ink_key(layer, *size)?;
        self.measure_key_layout(layer, key)
    }

    /// Select the largest tested candidate whose local layout fits and return its alignment offset.
    fn fit_text_layout_active(
        &mut self,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextLayoutFit>, RenderError> {
        let Content::Text { max_width, .. } = &layer.content else {
            return Err(RenderError::Validation(
                "text layout fitting requires a text layer".into(),
            ));
        };
        if !max_height.is_finite()
            || max_height <= 0.0
            || !min_size.is_finite()
            || !max_size.is_finite()
            || min_size <= 0.0
            || min_size > max_size
            || max_size > MAX_FONT_SIZE
            || !(2..=32).contains(&steps)
        {
            return Err(RenderError::InvalidGeometry);
        }
        for index in 0..steps {
            let size = if index + 1 == steps {
                min_size
            } else {
                max_size - (max_size - min_size) * f64::from(index) / f64::from(steps - 1)
            };
            let key = self.ink_key(layer, size)?;
            let (layout, _) = self.measure_key_layout(layer, key)?;
            let b = layout.bounds;
            if b.right - b.left <= *max_width && b.bottom - b.top <= max_height {
                return Ok(Some(TextLayoutFit {
                    font_size: size,
                    layout,
                    align_offset: [-b.left, -b.top],
                    trials: index + 1,
                }));
            }
        }
        Ok(None)
    }

    /// Search a descending grid of 2–32 sizes for ink fitting the local width and height.
    /// The result is a candidate only: placement, layout whitespace, transforms and effects
    /// must be checked separately. No layer is mutated and no global optimality is claimed.
    fn fit_text_ink_active(
        &mut self,
        layer: &Layer,
        max_height: f64,
        min_size: f64,
        max_size: f64,
        steps: u8,
    ) -> Result<Option<TextInkFit>, RenderError> {
        let Content::Text { max_width, .. } = &layer.content else {
            return Err(RenderError::Validation(
                "text ink fitting requires a text layer".into(),
            ));
        };
        if !max_height.is_finite()
            || max_height <= 0.0
            || !min_size.is_finite()
            || !max_size.is_finite()
            || min_size <= 0.0
            || min_size > max_size
            || max_size > MAX_FONT_SIZE
            || !(2..=32).contains(&steps)
        {
            return Err(RenderError::InvalidGeometry);
        }
        for index in 0..steps {
            // Explicitly evaluate the lower endpoint to avoid floating-point subtraction drift.
            let size = if index + 1 == steps {
                min_size
            } else {
                max_size - (max_size - min_size) * f64::from(index) / f64::from(steps - 1)
            };
            let key = self.ink_key(layer, size)?;
            let bitmaps = self.text_bitmaps(&layer.id, key)?;
            let ink = bounds(&bitmaps);
            if ink.is_none_or(|b| b.right - b.left <= *max_width && b.bottom - b.top <= max_height)
            {
                return Ok(Some(TextInkFit {
                    font_size: size,
                    bounds: ink,
                    trials: index + 1,
                }));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, RendererInputs};
    use rve_scene::Scene;
    use serde_json::json;
    use std::sync::Arc;

    fn fixture(text: &str, width: f64) -> (Scene, Renderer) {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"ink bounds test","width":256,"height":128,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"title","content":{"type":"text","text":text,"font":"body","size":32,"max_width":width},"color":[1,1,1,1]}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        (scene, renderer)
    }

    #[test]
    fn owner_measurement_does_not_change_legacy_root_semantics() {
        let (mut scene, mut renderer) = fixture("Hello", 240.0);
        scene.schema_version = 19;
        let root = renderer.measure_text_ink(&scene.layers[0]).unwrap();
        // An explicitly empty root scope must fail rather than borrow a warmed bitmap.
        scene.font_scope = Some(vec![]);
        assert!(matches!(
            renderer.measure_text_ink_for_owner(&scene, None, &scene.layers[0]),
            Err(RenderError::MissingFont(_))
        ));
        assert_eq!(renderer.measure_text_ink(&scene.layers[0]).unwrap(), root);
    }

    #[test]
    fn ordered_font_database_builder_isolates_ids() {
        let (scene, renderer) = fixture("Hello", 240.0);
        // Empty scopes produce an empty database instead of inheriting global fonts.
        let (fonts, system) =
            crate::load_font_system_for_ids(&scene, &renderer.inputs, []).unwrap();
        assert!(fonts.is_empty());
        assert_eq!(system.db().len(), 0);
        assert!(
            crate::load_font_system_for_ids(&scene, &renderer.inputs, ["body", "body"]).is_err()
        );
        assert!(crate::load_font_system_for_ids(&scene, &renderer.inputs, ["unknown"]).is_err());
    }

    #[test]
    fn measured_rect_encloses_actual_static_render_and_preserves_scene() {
        let (scene, mut renderer) = fixture("Hello İ world", 240.0);
        let source = scene.clone();
        let ink = renderer
            .measure_text_ink(&scene.layers[0])
            .unwrap()
            .unwrap();
        let frame = renderer.render(&scene, 0).unwrap();
        let mut colored = 0;
        for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                let x = (index % frame.width as usize) as f64;
                let y = (index / frame.width as usize) as f64;
                // Bilinear coverage can touch a neighboring pixel outside an integer glyph box.
                assert!(
                    x >= ink.left - 1.0
                        && x < ink.right + 1.0
                        && y >= ink.top - 1.0
                        && y < ink.bottom + 1.0
                );
                colored += 1;
            }
        }
        assert!(colored > 100);
        assert_eq!(scene, source);
    }

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    fn measured_rect_encloses_actual_metal_static_text() {
        let (scene, _) = fixture("Hello İ world", 240.0);
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Gpu).unwrap();
        assert!(renderer.gpu_adapter_info().unwrap().contains("Metal"));
        let ink = renderer
            .measure_text_ink(&scene.layers[0])
            .unwrap()
            .unwrap();
        let frame = renderer.render(&scene, 0).unwrap();
        let mut colored = 0;
        for (index, pixel) in frame.rgba.chunks_exact(4).enumerate() {
            if pixel[3] != 0 {
                let x = (index % frame.width as usize) as f64;
                let y = (index / frame.width as usize) as f64;
                // GPU filtering may cover the adjacent pixel around the source bitmap rectangle.
                assert!(
                    x >= ink.left - 1.0
                        && x < ink.right + 1.0
                        && y >= ink.top - 1.0
                        && y < ink.bottom + 1.0
                );
                colored += 1;
            }
        }
        assert!(colored > 100);
    }

    #[test]
    fn bounded_grid_finds_a_renderable_size_or_reports_no_fit() {
        let (scene, mut renderer) = fixture("A portrait title that must wrap", 110.0);
        let layer = &scene.layers[0];
        let fit = renderer
            .fit_text_ink(layer, 60.0, 8.0, 40.0, 17)
            .unwrap()
            .unwrap();
        assert!((8.0..=40.0).contains(&fit.font_size));
        let ink = fit.bounds.unwrap();
        assert!(ink.right - ink.left <= 110.0 && ink.bottom - ink.top <= 60.0);
        let mut selected = layer.clone();
        if let Content::Text { size, .. } = &mut selected.content {
            *size = fit.font_size;
        }
        assert_eq!(renderer.measure_text_ink(&selected).unwrap(), fit.bounds);
        if fit.trials > 1 {
            let prior_size = 40.0 - 2.0 * f64::from(fit.trials - 2);
            if let Content::Text { size, .. } = &mut selected.content {
                *size = prior_size;
            }
            let prior = renderer.measure_text_ink(&selected).unwrap().unwrap();
            assert!(prior.right - prior.left > 110.0 || prior.bottom - prior.top > 60.0);
        }
        assert!(
            renderer
                .fit_text_ink(layer, 0.01, 8.0, 40.0, 17)
                .unwrap()
                .is_none()
        );
        assert!(renderer.fit_text_ink(layer, 60.0, 8.0, 40.0, 33).is_err());
        assert!(
            renderer
                .fit_text_ink(layer, f64::NAN, 8.0, 40.0, 17)
                .is_err()
        );
    }

    #[test]
    fn empty_ink_and_unbounded_source_are_explicit() {
        let (scene, mut renderer) = fixture("  ", 100.0);
        assert_eq!(renderer.measure_text_ink(&scene.layers[0]).unwrap(), None);
        let mut large = scene.layers[0].clone();
        if let Content::Text { text, .. } = &mut large.content {
            *text = "a".repeat(513);
        }
        assert!(matches!(
            renderer.measure_text_ink(&large),
            Err(RenderError::ResourceLimit(_))
        ));
    }

    #[test]
    fn layout_fit_counts_blank_lines_and_returns_a_placement_offset() {
        let (scene, mut renderer) = fixture("A", 200.0);
        let one = renderer.measure_text_layout(&scene.layers[0]).unwrap();
        let mut multiline = scene.layers[0].clone();
        if let Content::Text { text, .. } = &mut multiline.content {
            *text = "A\n\n".into();
        }
        let three = renderer.measure_text_layout(&multiline).unwrap();
        assert_eq!(one.visual_lines, 1);
        assert_eq!(three.visual_lines, 3);
        assert!(
            three.bounds.bottom - three.bounds.top > 2.0 * (one.bounds.bottom - one.bounds.top)
        );
        let fit = renderer
            .fit_text_layout(&multiline, 60.0, 8.0, 40.0, 17)
            .unwrap()
            .unwrap();
        let b = fit.layout.bounds;
        assert!(b.bottom - b.top <= 60.0 && b.right - b.left <= 200.0);
        assert_eq!(b.left + fit.align_offset[0], 0.0);
        assert_eq!(b.top + fit.align_offset[1], 0.0);
        // Ink-only fitting ignores empty lines and can select a larger candidate.
        let ink = renderer
            .fit_text_ink(&multiline, 60.0, 8.0, 40.0, 17)
            .unwrap()
            .unwrap();
        assert!(ink.font_size > fit.font_size);
    }

    #[test]
    fn layout_width_accounts_for_shaped_space_advances() {
        let (scene, mut renderer) = fixture("A", 200.0);
        let base = renderer.measure_text_layout(&scene.layers[0]).unwrap();
        let mut with_spaces = scene.layers[0].clone();
        if let Content::Text { text, .. } = &mut with_spaces.content {
            *text = "A    ".into();
        }
        let spaced = renderer.measure_text_layout(&with_spaces).unwrap();
        assert!(spaced.bounds.right - spaced.bounds.left > base.bounds.right - base.bounds.left);
        assert_eq!(spaced.ink_bounds, base.ink_bounds);
    }

    #[test]
    fn arabic_layout_includes_positioned_ink_and_advances() {
        let mut scene: Scene = serde_json::from_value(json!({
            "schema_version":2,"name":"Arabic layout test","width":256,"height":128,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Naskh Arabic"}],
            "layers":[{"id":"title","content":{"type":"text","text":"مرحبا بالعالم","font":"body","size":30,"max_width":160},"color":[1,1,1,1]}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoNaskhArabic-Regular.ttf")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        let layout = renderer.measure_text_layout(&scene.layers[0]).unwrap();
        assert!(layout.visual_lines >= 1);
        let ink = layout.ink_bounds.unwrap();
        assert!(layout.bounds.left <= ink.left && layout.bounds.right >= ink.right);
        assert!(layout.bounds.top <= ink.top && layout.bounds.bottom >= ink.bottom);
        let fit = renderer
            .fit_text_layout(&scene.layers[0], 70.0, 8.0, 40.0, 17)
            .unwrap()
            .unwrap();
        if let Content::Text { size, .. } = &mut scene.layers[0].content {
            *size = fit.font_size;
        }
        assert_eq!(
            renderer.measure_text_layout(&scene.layers[0]).unwrap(),
            fit.layout
        );
    }
}
