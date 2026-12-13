//! Conservative declaration proofs for owner-final pixel canvases.

use crate::{
    Camera, CameraProjection, CameraProperty, Content, Easing, Effect, Layer, Property,
    RasterFilter, ResourceLimits, Scene, Track, Transform, ValidationError, VisualView,
};
use std::collections::BTreeMap;

// Leave headroom for doubled pixel centers and checked GPU integer placement.
const MAX_LATTICE_COMPONENT: i64 = 1_048_576;

struct Proof<'a> {
    limits: &'a ResourceLimits,
    definitions: BTreeMap<&'a str, &'a crate::Composition>,
    errors: Vec<ValidationError>,
}

impl Proof<'_> {
    fn fail(&mut self, path: impl Into<String>, message: impl Into<String>) {
        self.errors.push(ValidationError {
            path: path.into(),
            message: message.into(),
        });
    }

    fn integer(&self, value: f64) -> Option<i64> {
        // This intentionally bounded integer subset avoids rounded float products in a proof.
        (value.is_finite()
            && value.fract() == 0.0
            && value.abs() <= self.limits.max_abs_coordinate
            && value.abs() <= MAX_LATTICE_COMPONENT as f64)
            .then_some(value as i64)
    }

    fn quarter(&self, value: f64) -> Option<i64> {
        self.integer(value)
            .filter(|value| value.rem_euclid(90) == 0)
            .map(|value| (value / 90).rem_euclid(4))
    }

    fn aligned(&self, value: f64, pitch: u16) -> bool {
        pitch != 0
            && self
                .integer(value)
                .is_some_and(|value| value.rem_euclid(i64::from(pitch)) == 0)
    }

    fn step_keys(&mut self, keys: &[crate::Keyframe], path: &str) -> bool {
        if keys.len() > self.limits.max_keyframes {
            self.fail(path, "strict pixel track exceeds the keyframe budget");
            return false;
        }
        // Easing belongs to the outgoing segment; the final knot never interpolates.
        if keys
            .iter()
            .take(keys.len().saturating_sub(1))
            .any(|key| key.easing != Easing::Step)
        {
            self.fail(
                path,
                "strict pixel declarations permit only static values or Step interpolation",
            );
            return false;
        }
        true
    }

    fn transform(
        &mut self,
        transform: Transform,
        tracks: &[Track],
        source_cell: [u16; 2],
        owner_cell: [u16; 2],
        path: &str,
    ) {
        // Both pivot translations must preserve their respective cell lattices.
        // The existing scale/quarter-turn proof then maps the source-aligned pivot
        // onto the owner lattice for every admitted combination of channel tracks.
        if let Some(anchor) = transform.anchor {
            for axis in 0..2 {
                if !self.aligned(anchor[axis], source_cell[axis])
                    || !self.aligned(anchor[axis], owner_cell[axis])
                {
                    self.fail(
                        format!("{path}.anchor[{axis}]"),
                        "strict pixel anchor must align to both source and owner cell axes",
                    );
                }
            }
        }
        if tracks.len() > 6 {
            self.fail(
                path,
                "strict pixel transforms permit at most six property tracks",
            );
            return;
        }
        let mut odd_turn = false;
        let mut even_turn = false;
        let mut rotation = |value: f64| {
            if let Some(turn) = self.quarter(value) {
                if turn % 2 == 0 {
                    even_turn = true;
                } else {
                    odd_turn = true;
                }
                true
            } else {
                false
            }
        };
        let mut valid_rotation = rotation(transform.rotation_degrees);
        for track in tracks {
            if track.property == Property::RotationDegrees
                && track.keyframes.len() <= self.limits.max_keyframes
            {
                for key in &track.keyframes {
                    valid_rotation &= rotation(key.value);
                }
            }
        }
        if !valid_rotation {
            self.fail(
                format!("{path}.rotation_degrees"),
                "strict pixel rotations must be exact bounded multiples of 90 degrees",
            );
        }

        // Check component invariants, not a Cartesian product of independent channel knots.
        let check_value = |proof: &mut Self, property: Property, value: f64, field: &str| {
            let valid = match property {
                Property::X => proof.aligned(value, owner_cell[0]),
                Property::Y => proof.aligned(value, owner_cell[1]),
                Property::ScaleX | Property::ScaleY => {
                    let axis = usize::from(property == Property::ScaleY);
                    proof.integer(value).is_some_and(|scale| {
                        if scale == 0 {
                            return false;
                        }
                        let extent = scale.checked_mul(i64::from(source_cell[axis]));
                        extent.is_some_and(|extent| {
                            (!even_turn
                                || (owner_cell[axis] != 0
                                    && extent.rem_euclid(i64::from(owner_cell[axis])) == 0))
                                && (!odd_turn
                                    || (owner_cell[1 - axis] != 0
                                        && extent.rem_euclid(i64::from(owner_cell[1 - axis])) == 0))
                        })
                    })
                }
                Property::RotationDegrees | Property::Opacity => true,
            };
            if !valid {
                proof.fail(
                    field,
                    "strict pixel declaration needs nonzero bounded integer scales and cell-aligned component translations; fractional or cancellation-only placements require a later proof",
                );
            }
        };
        for (property, value, field) in [
            (Property::X, transform.x, "x"),
            (Property::Y, transform.y, "y"),
            (Property::ScaleX, transform.scale_x, "scale_x"),
            (Property::ScaleY, transform.scale_y, "scale_y"),
        ] {
            check_value(self, property, value, &format!("{path}.{field}"));
        }
        for (index, track) in tracks.iter().enumerate() {
            let track_path = format!("{path}.animations[{index}]");
            if !self.step_keys(&track.keyframes, &track_path) {
                continue;
            }
            for (index, key) in track.keyframes.iter().enumerate() {
                check_value(
                    self,
                    track.property,
                    key.value,
                    &format!("{track_path}.keyframes[{index}].value"),
                );
            }
        }
    }

    fn camera(&mut self, camera: &Camera, visual: VisualView<'_>, cell: [u16; 2], path: &str) {
        let CameraProjection::Orthographic { pixels_per_unit } = camera.projection else {
            self.fail(path, "strict pixel canvases require an orthographic camera");
            return;
        };
        if camera.animations.len() > 5 {
            self.fail(
                path,
                "strict pixel cameras permit at most five property tracks",
            );
            return;
        }
        // Center and camera-origin lattice invariants compose for every Step channel combination.
        if [visual.width, visual.height]
            .into_iter()
            .zip(cell)
            .any(|(extent, cell)| cell == 0 || extent % (2 * u32::from(cell)) != 0)
        {
            self.fail(
                path,
                "conservative strict camera proof requires the owner center on its cell lattice; half-cell cancellation is not admitted",
            );
        }
        let base_scale = self.integer(pixels_per_unit).filter(|scale| *scale > 0);
        if base_scale.is_none() {
            self.fail(
                format!("{path}.projection.pixels_per_unit"),
                "conservative strict camera proof requires bounded positive integer pixels_per_unit",
            );
        }
        let mut odd_turn = self
            .quarter(camera.roll_degrees)
            .is_some_and(|turn| turn % 2 == 1);
        let mut valid_rotation = self.quarter(camera.roll_degrees).is_some();
        for track in &camera.animations {
            if track.property == CameraProperty::RollDegrees
                && track.keyframes.len() <= self.limits.max_keyframes
            {
                for key in &track.keyframes {
                    let turn = self.quarter(key.value);
                    valid_rotation &= turn.is_some();
                    odd_turn |= turn.is_some_and(|turn| turn % 2 == 1);
                }
            }
        }
        if !valid_rotation {
            self.fail(
                format!("{path}.roll_degrees"),
                "strict camera roll must be an exact bounded multiple of 90 degrees",
            );
        }
        let check_value = |proof: &mut Self, property: CameraProperty, value: f64, field: &str| {
            let valid = match property {
                CameraProperty::X => proof.aligned(value, cell[0]),
                CameraProperty::Y => proof.aligned(value, cell[1]),
                CameraProperty::Zoom => proof.integer(value).is_some_and(|zoom| {
                    zoom > 0
                        && base_scale
                            .and_then(|scale| scale.checked_mul(zoom))
                            .is_some_and(|scale| {
                                scale <= MAX_LATTICE_COMPONENT
                                    && (!odd_turn
                                        || (cell[0] != 0
                                            && cell[1] != 0
                                            && scale * i64::from(cell[1]) % i64::from(cell[0])
                                                == 0
                                            && scale * i64::from(cell[0]) % i64::from(cell[1])
                                                == 0))
                            })
                }),
                CameraProperty::Z => proof.integer(value).is_some(),
                CameraProperty::RollDegrees => true,
            };
            if !valid {
                proof.fail(
                    field,
                    "conservative strict camera proof requires cell-aligned coordinates and bounded positive integer zoom preserving both cell axes",
                );
            }
        };
        for (property, value, field) in [
            (CameraProperty::X, camera.position[0], "position[0]"),
            (CameraProperty::Y, camera.position[1], "position[1]"),
            (CameraProperty::Z, camera.position[2], "position[2]"),
            (CameraProperty::Zoom, camera.zoom, "zoom"),
        ] {
            check_value(self, property, value, &format!("{path}.{field}"));
        }
        for (index, track) in camera.animations.iter().enumerate() {
            let track_path = format!("{path}.animations[{index}]");
            if !self.step_keys(&track.keyframes, &track_path) {
                continue;
            }
            for (index, key) in track.keyframes.iter().enumerate() {
                check_value(
                    self,
                    track.property,
                    key.value,
                    &format!("{track_path}.keyframes[{index}].value"),
                );
            }
        }
    }

    fn layer(&mut self, layer: &Layer, cell: [u16; 2], path: &str) {
        // A fractional source window needs a separate lattice proof that is not available yet.
        if matches!(layer.content, Content::ImageRegion { .. }) {
            self.fail(
                format!("{path}.content"),
                "strict pixel canvases reject image source regions",
            );
        }
        if layer.audio_driver.is_some() {
            self.fail(
                format!("{path}.audio_driver"),
                "strict pixel canvases reject continuous audio drivers",
            );
        }
        if matches!(
            layer.content,
            Content::Scene3d { .. } | Content::Scene3dTextured { .. } | Content::Scene3dAsset(_)
        ) {
            self.fail(
                format!("{path}.content"),
                "strict pixel canvases reject continuous native 3D viewports",
            );
        }
        if layer.effects.len() > self.limits.max_effects_per_layer {
            self.fail(
                format!("{path}.effects"),
                "strict pixel layer exceeds the effect budget",
            );
            return;
        }
        if layer.motion_path.is_some()
            || layer.text_motion.is_some()
            || layer.rig_attachment.is_some()
            || layer.rig_playback.is_some()
            || layer.depth.is_some()
        {
            self.fail(
                path,
                "strict pixel declarations currently exclude motion paths, glyph transforms, rig placement/playback and layer depth",
            );
        }
        if matches!(
            layer.content,
            Content::LiquidField { .. } | Content::Particles { .. }
        ) {
            self.fail(
                format!("{path}.content"),
                "strict pixel declarations currently exclude liquid and continuous procedural particle geometry",
            );
        }
        if matches!(layer.content, Content::BrushStroke { .. }) {
            self.fail(
                format!("{path}.content"),
                "strict pixel canvases reject soft procedural brush strokes",
            );
        }
        if matches!(layer.content, Content::GlyphField { .. }) {
            self.fail(
                format!("{path}.content"),
                "strict pixel canvases reject continuous glyph distance fields",
            );
        }
        let source_cell = if let Content::Composition { composition } = &layer.content {
            match self.definitions.get(composition.as_str()) {
                Some(definition) => match &definition.pixel_canvas {
                    Some(canvas) => canvas.cell_px,
                    None => {
                        self.fail(
                            format!("{path}.content"),
                            "every composition sampled by a strict owner must declare its own pixel_canvas",
                        );
                        [1, 1]
                    }
                },
                None => [1, 1],
            }
        } else {
            // Native image/display ratios are checked after decode by the resolved renderer guard.
            [1, 1]
        };
        self.transform(
            layer.transform,
            &layer.animations,
            source_cell,
            cell,
            &format!("{path}.transform"),
        );
        if layer.sampling.as_ref().and_then(|sampling| sampling.source)
            == Some(RasterFilter::Bilinear)
        {
            self.fail(
                format!("{path}.sampling.source"),
                "strict raster sources require nearest sampling",
            );
        }
        if let Some(mask) = &layer.mask {
            if matches!(mask.content, Content::ImageRegion { .. }) {
                self.fail(
                    format!("{path}.mask.content"),
                    "strict pixel masks reject image source regions",
                );
            }
            if matches!(
                mask.content,
                Content::Scene3d { .. }
                    | Content::Scene3dTextured { .. }
                    | Content::Scene3dAsset(_)
            ) {
                self.fail(
                    format!("{path}.mask.content"),
                    "strict pixel masks reject continuous native 3D viewports",
                );
            }
            if matches!(mask.content, Content::GlyphField { .. }) {
                self.fail(
                    format!("{path}.mask.content"),
                    "strict pixel masks reject continuous glyph distance fields",
                );
            }
            if matches!(mask.content, Content::BrushStroke { .. }) {
                self.fail(
                    format!("{path}.mask.content"),
                    "strict pixel masks reject soft procedural brush strokes",
                );
            }

            if matches!(
                mask.content,
                Content::LiquidField { .. } | Content::Particles { .. }
            ) {
                self.fail(
                    format!("{path}.mask.content"),
                    "strict pixel masks exclude liquid and continuous procedural particles",
                );
            }
            self.transform(
                mask.transform,
                &mask.animations,
                [1, 1],
                cell,
                &format!("{path}.mask.transform"),
            );
            if layer.sampling.as_ref().and_then(|sampling| sampling.mask)
                == Some(RasterFilter::Bilinear)
            {
                self.fail(
                    format!("{path}.sampling.mask"),
                    "strict raster masks require nearest sampling",
                );
            }
        }
        for (index, effect) in layer.effects.iter().enumerate() {
            let allowed = match effect {
                Effect::PixelGrid { .. }
                | Effect::PaletteQuantize { .. }
                | Effect::AlphaOutline { .. } => true,
                Effect::Blur { sigma } => *sigma == 0.0,
                Effect::Glow {
                    sigma,
                    color,
                    intensity,
                } => *sigma == 0.0 || color[3] == 0.0 || *intensity == 0.0,
                Effect::DropShadow { color, .. } => color[3] == 0.0,
                Effect::Bloom { intensity, .. } => *intensity == 0.0,
                Effect::Grain { amount, .. } => *amount == 0.0,
                Effect::Displacement { amplitude_px, .. } => *amplitude_px == [0.0, 0.0],
                Effect::Kernel { .. } => false,
            };
            if !allowed {
                self.fail(format!("{path}.effects[{index}]"), "strict pixel canvases reject nonidentity filtering, grain, displacement and custom kernels");
            }
        }
        if let Some(backdrop) = &layer.backdrop
            && !(backdrop.sigma == 0.0
                && backdrop.tint[3] == 0.0
                && backdrop
                    .refraction
                    .as_ref()
                    .is_none_or(|value| value.amplitude_px == [0.0, 0.0]))
        {
            self.fail(
                format!("{path}.backdrop"),
                "strict pixel canvases reject nonidentity backdrop materials",
            );
        }
    }

    fn owner(&mut self, visual: VisualView<'_>, path: &str) {
        let Some(canvas) = visual.pixel_canvas else {
            return;
        };
        if visual.layers.len() > self.limits.max_layers.min(4096) {
            self.fail(path, "strict pixel owner exceeds the declared layer budget");
            return;
        }
        if visual.rig.is_some() {
            self.fail(
                format!("{path}.rig"),
                "strict pixel owners currently exclude general rig declarations",
            );
        }
        if let Some(camera) = visual.camera {
            self.camera(camera, visual, canvas.cell_px, &format!("{path}.camera"));
        }
        for (index, layer) in visual.layers.iter().enumerate() {
            self.layer(layer, canvas.cell_px, &format!("{path}.layers[{index}]"));
        }
    }
}

pub(crate) fn validate_strict_declarations(
    scene: &Scene,
    limits: &ResourceLimits,
) -> Vec<ValidationError> {
    if scene.compositions.len() > limits.max_compositions.min(256) {
        return vec![ValidationError {
            path: "compositions".into(),
            message: "strict pixel declarations exceed the composition budget".into(),
        }];
    }
    let mut proof = Proof {
        limits,
        definitions: scene
            .compositions
            .iter()
            .map(|definition| (definition.id.as_str(), definition))
            .collect(),
        errors: Vec::new(),
    };
    let has_strict = scene.visual().pixel_canvas.is_some()
        || scene
            .compositions
            .iter()
            .any(|definition| definition.pixel_canvas.is_some());
    if has_strict && let Some(output) = &scene.output {
        if output.dither.is_some() {
            proof.fail(
                "output.dither",
                "strict pixel owners require root output without dithering",
            );
        }
        if output
            .temporal
            .as_ref()
            .is_some_and(|temporal| temporal.effective_samples() > 1)
        {
            proof.fail(
                "output.temporal",
                "strict pixel owners require a single effective root temporal sample",
            );
        }
    }
    proof.owner(scene.visual(), "root");
    // Validate unused strict definitions too, without expanding a DAG or enumerating duration.
    for (index, definition) in scene.compositions.iter().enumerate() {
        proof.owner(
            definition.visual(scene.seed),
            &format!("compositions[{index}]"),
        );
    }
    proof.errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Scene {
        serde_json::from_value(json!({
            "schema_version":12,"name":"strict lattice","width":12,"height":12,
            "fps":{"numerator":60,"denominator":1},"duration_frames":20,
            "background":[0,0,0,0],"fonts":[],
            "output":{"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}},
            "layers":[{"id":"shape","content":{"type":"rect","width":3,"height":2},"color":[1,1,1,1]}]
        })).unwrap()
    }

    fn errors(scene: &Scene) -> Vec<ValidationError> {
        validate_strict_declarations(scene, &ResourceLimits::default())
    }

    #[test]
    fn strict_step_knots_and_exact_quarter_turns_are_checked_without_rendering() {
        let mut scene = fixture();
        scene.layers[0].animations = serde_json::from_value(json!([
            {"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"step"}},{"frame":10,"value":2}]}
        ])).unwrap();
        assert!(errors(&scene).is_empty());
        scene.layers[0].animations[0].keyframes[0].easing = Easing::Linear;
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.message.contains("Step"))
        );
        scene.layers[0].animations.clear();
        scene.layers[0].transform.rotation_degrees = 89.999999999;
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.message.contains("90 degrees"))
        );
        scene.layers[0].transform.rotation_degrees = -90.0;
        assert!(errors(&scene).is_empty());
    }

    #[test]
    fn strict_anchored_transform_requires_lattice_proof() {
        let mut scene = fixture();
        scene.schema_version = 34;
        scene.layers[0].transform.anchor = Some([2., 2.]);
        scene.layers[0].transform.rotation_degrees = 90.;
        assert!(errors(&scene).is_empty());
        scene.layers[0].transform.anchor = Some([0.5, 0.]);
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.path.contains("anchor"))
        );
    }

    #[test]
    fn strict_child_cell_axes_rotate_and_inactive_knots_still_reject() {
        let mut scene = fixture();
        scene
            .output
            .as_mut()
            .unwrap()
            .pixel_canvas
            .as_mut()
            .unwrap()
            .cell_px = [3, 2];
        scene.layers[0].content = Content::Composition {
            composition: "child".into(),
        };
        scene.layers[0].transform.rotation_degrees = 90.0;
        let mut child = fixture();
        child.layers.clear();
        scene.compositions = vec![crate::Composition {
            font_scope: None,
            id: "child".into(),
            width: 12,
            height: 12,
            duration_frames: 20,
            seed: 0,
            background: [0.0; 4],
            layers: vec![],
            camera: None,
            rig: None,
            pixel_canvas: Some(crate::PixelCanvas {
                cell_px: [2, 3],
                palette: child.output.take().unwrap().pixel_canvas.unwrap().palette,
                alpha_threshold: 0.5,
            }),
        }];
        assert!(errors(&scene).is_empty());
        scene.layers[0].animations = serde_json::from_value(json!([
            {"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"step"}},{"frame":19,"value":1}]}
        ])).unwrap();
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.path.contains("keyframes[1]"))
        );
        scene.layers[0].animations.clear();
        scene
            .output
            .as_mut()
            .unwrap()
            .pixel_canvas
            .as_mut()
            .unwrap()
            .cell_px = [2, 3];
        assert!(!errors(&scene).is_empty());
    }

    #[test]
    fn strict_camera_has_cell_axis_and_center_guards() {
        let mut scene = fixture();
        scene.layers.clear();
        scene
            .output
            .as_mut()
            .unwrap()
            .pixel_canvas
            .as_mut()
            .unwrap()
            .cell_px = [2, 3];
        scene.camera = serde_json::from_value(json!({
            "position":[0,0,-10],"projection":{"type":"orthographic","pixels_per_unit":1},
            "near":1,"far":100,"roll_degrees":90
        }))
        .unwrap();
        assert!(!errors(&scene).is_empty());
        scene.camera.as_mut().unwrap().zoom = 6.0;
        assert!(errors(&scene).is_empty());
        scene.width = 10;
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.message.contains("owner center"))
        );
    }

    #[test]
    fn strict_zero_shutter_and_effect_identities_are_admitted() {
        let mut scene = fixture();
        scene.output.as_mut().unwrap().temporal = Some(crate::TemporalOutput::MotionBlur {
            samples: 8,
            shutter: crate::ShutterFraction {
                numerator: 0,
                denominator: 1,
            },
            boundary: crate::TemporalBoundary::Clamp,
        });
        scene.layers[0].effects = vec![
            Effect::Blur { sigma: 0.0 },
            Effect::Grain {
                amount: 0.0,
                seed: 0,
                hold_frames: 1,
                clock: crate::EffectClock::Owner,
                chromatic: false,
            },
        ];
        assert!(errors(&scene).is_empty());
        scene.layers[0].effects[0] = Effect::Blur { sigma: 1.0 };
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.path.contains("effects[0]"))
        );
        scene.layers[0].effects.clear();
        if let Some(crate::TemporalOutput::MotionBlur { shutter, .. }) =
            &mut scene.output.as_mut().unwrap().temporal
        {
            shutter.numerator = 1;
        }
        assert!(
            errors(&scene)
                .iter()
                .any(|error| error.path == "output.temporal")
        );
    }
}
