//! Fixed-axis cameras project constant-depth billboards into an owning visual.

use crate::sample::SceneTime;
use crate::{Keyframe, ValidationError, Validator, one};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Camera {
    /// Camera position [x, y, z] in owner coordinates.
    pub position: [f64; 3],
    /// Perspective or orthographic projection settings.
    pub projection: CameraProjection,
    /// Positive near clipping distance.
    pub near: f64,
    /// Positive far clipping distance greater than near.
    pub far: f64,
    #[serde(default = "one")]
    /// Positive projection zoom multiplier.
    pub zoom: f64,
    #[serde(default)]
    /// Picture roll in degrees; positive turns counter-clockwise on screen.
    pub roll_degrees: f64,
    #[serde(default)]
    /// Painter order or far-to-near depth sorting.
    pub order: CameraOrder,
    #[serde(default)]
    /// Tracks evaluated on the owner clock.
    pub animations: Vec<CameraTrack>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CameraProjection {
    Perspective {
        /// Perspective focal length in pixels.
        focal_length_px: f64,
    },
    Orthographic {
        /// Output pixels per owner-space unit.
        pixels_per_unit: f64,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CameraOrder {
    #[default]
    LayerOrder,
    Depth,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CameraProperty {
    X,
    Y,
    Z,
    Zoom,
    RollDegrees,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraTrack {
    /// Camera property controlled by this track.
    pub property: CameraProperty,
    /// Ordered property values on the owner clock.
    pub keyframes: Vec<Keyframe>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerDepth {
    #[serde(default)]
    /// Layer depth relative to the owner camera.
    pub z: f64,
    #[serde(default)]
    /// Optional depth keys on the layer-local clock.
    pub keyframes: Vec<Keyframe>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    /// When true, ignores the owner 2D camera projection and stays pinned to screen coordinates.
    pub screen_space: bool,
}

/// Effective placement keeps the subtraction origin explicit to avoid cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EvaluatedProjection {
    pub scale: f64,
    pub roll_degrees: f64,
    pub camera_xy: [f64; 2],
    pub center: [f64; 2],
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct EvaluatedCamera {
    position: [f64; 3],
    projection: CameraProjection,
    near: f64,
    far: f64,
    zoom: f64,
    roll_degrees: f64,
}

impl LayerDepth {
    pub fn evaluate(&self, frame: u64) -> f64 {
        self.evaluate_at(frame)
    }
    pub fn evaluate_sample(&self, frame: crate::FrameSample) -> f64 {
        self.evaluate_at(frame)
    }
    pub(crate) fn evaluate_at<T: SceneTime>(&self, frame: T) -> f64 {
        if self.keyframes.is_empty() {
            self.z
        } else {
            frame.keyframes(&self.keyframes)
        }
    }
}

impl Camera {
    pub(crate) fn evaluate<T: SceneTime>(
        &self,
        frame: T,
        path: &str,
    ) -> Result<EvaluatedCamera, ValidationError> {
        let mut result = EvaluatedCamera {
            position: self.position,
            projection: self.projection,
            near: self.near,
            far: self.far,
            zoom: self.zoom,
            roll_degrees: self.roll_degrees,
        };
        for track in &self.animations {
            let value = frame.keyframes(&track.keyframes);
            match track.property {
                CameraProperty::X => result.position[0] = value,
                CameraProperty::Y => result.position[1] = value,
                CameraProperty::Z => result.position[2] = value,
                CameraProperty::Zoom => result.zoom = value,
                CameraProperty::RollDegrees => result.roll_degrees = value,
            }
        }
        // Valid endpoint values can overshoot under spring or elastic interpolation.
        if !result.position.iter().all(|value| value.is_finite())
            || !result.roll_degrees.is_finite()
            || !result.zoom.is_finite()
            || result.zoom <= 0.0
        {
            return Err(ValidationError {
                path: format!("{path}@frame[{frame}]"),
                message: "invalid evaluated camera position, roll or positive zoom".into(),
            });
        }
        Ok(result)
    }

    /// Evaluate the camera position `[x, y, z]`, zoom, and roll degrees at an integer frame.
    pub fn sample_pose(&self, frame: u64) -> ([f64; 3], f64, f64) {
        let mut position = self.position;
        let mut zoom = self.zoom;
        let mut roll_degrees = self.roll_degrees;
        for track in &self.animations {
            let value = frame.keyframes(&track.keyframes);
            match track.property {
                CameraProperty::X => position[0] = value,
                CameraProperty::Y => position[1] = value,
                CameraProperty::Z => position[2] = value,
                CameraProperty::Zoom => zoom = value,
                CameraProperty::RollDegrees => roll_degrees = value,
            }
        }
        (position, zoom, roll_degrees)
    }
}

impl EvaluatedCamera {
    pub(crate) fn projection<T: SceneTime>(
        self,
        depth: f64,
        width: u32,
        height: u32,
        path: &str,
        frame: T,
    ) -> Result<Option<EvaluatedProjection>, ValidationError> {
        let error = || ValidationError {
            path: format!("{path}@frame[{frame}]"),
            message: "nonfinite or unrepresentable evaluated camera projection/depth".into(),
        };
        let distance = depth - self.position[2];
        if !depth.is_finite() || !distance.is_finite() {
            return Err(error());
        }
        if distance < self.near || distance > self.far {
            return Ok(None);
        }
        let scale = match self.projection {
            CameraProjection::Perspective { focal_length_px } => {
                positive_product_ratio(self.zoom, focal_length_px, distance)
            }
            CameraProjection::Orthographic { pixels_per_unit } => self.zoom * pixels_per_unit,
        };
        if !scale.is_finite() || scale <= 0.0 {
            return Err(error());
        }
        Ok(Some(EvaluatedProjection {
            scale,
            roll_degrees: self.roll_degrees,
            camera_xy: [self.position[0], self.position[1]],
            center: [f64::from(width) / 2.0, f64::from(height) / 2.0],
        }))
    }
}

// Separate binary exponents before multiplying/dividing: a finite scale must not fail because
// an intermediate ratio overflowed, or lose a small numerator product before division rescales it.
fn positive_product_ratio(a: f64, b: f64, divisor: f64) -> f64 {
    fn parts(mut value: f64) -> (f64, i32) {
        let adjustment = if value < f64::MIN_POSITIVE {
            value *= 4_503_599_627_370_496.0;
            -52
        } else {
            0
        };
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 + adjustment;
        (
            f64::from_bits((bits & ((1_u64 << 52) - 1)) | (1023_u64 << 52)),
            exponent,
        )
    }
    let (a, ae) = parts(a);
    let (b, be) = parts(b);
    let (divisor, de) = parts(divisor);
    let mut mantissa = a * b / divisor;
    let mut exponent = ae + be - de;
    if mantissa >= 2.0 {
        mantissa *= 0.5;
        exponent += 1;
    } else if mantissa < 1.0 {
        mantissa *= 2.0;
        exponent -= 1;
    }
    if exponent > 1023 {
        f64::INFINITY
    } else if exponent < -1075 {
        0.0
    } else if exponent < -1022 {
        // Retain one final subnormal rounding, rather than underflowing the power of two first.
        (mantissa * f64::MIN_POSITIVE) * 2.0_f64.powi(exponent + 1022)
    } else {
        mantissa * 2.0_f64.powi(exponent)
    }
}

impl Validator<'_> {
    pub(crate) fn camera(&mut self, camera: &Camera, duration: u64, path: &str) {
        if !camera.position.iter().all(|value| self.coordinate(*value))
            || !self.coordinate(camera.roll_degrees)
        {
            self.fail(
                path,
                "camera coordinates must be finite and within coordinate budget",
            );
        }
        let projection = match camera.projection {
            CameraProjection::Perspective { focal_length_px } => focal_length_px,
            CameraProjection::Orthographic { pixels_per_unit } => pixels_per_unit,
        };
        if !self.positive(projection) || !self.positive(camera.zoom) {
            self.fail(
                path,
                "camera projection and zoom must be positive within coordinate budget",
            );
        }
        if !self.positive(camera.near) || !self.positive(camera.far) || camera.far <= camera.near {
            self.fail(
                path,
                "camera clipping requires finite 0 < near < far within coordinate budget",
            );
        }
        let mut properties = BTreeSet::new();
        for (index, track) in camera.animations.iter().enumerate() {
            let path = format!("{path}.animations[{index}]");
            if !properties.insert(track.property) {
                self.fail(&path, "duplicate camera animation property");
            }
            if track.keyframes.is_empty() {
                self.fail(&path, "camera track requires at least one keyframe");
            }
            self.camera_keys(
                &track.keyframes,
                duration,
                &path,
                track.property == CameraProperty::Zoom,
            );
        }
    }

    pub(crate) fn depth(&mut self, depth: &LayerDepth, duration: u64, path: &str) {
        if !self.coordinate(depth.z) {
            self.fail(path, "depth must be finite and within coordinate budget");
        }
        self.camera_keys(&depth.keyframes, duration, path, false);
    }

    fn camera_keys(&mut self, keys: &[Keyframe], duration: u64, path: &str, positive: bool) {
        self.keyframes = self.keyframes.saturating_add(keys.len());
        let mut previous = None;
        for (index, key) in keys.iter().enumerate() {
            let path = format!("{path}.keyframes[{index}]");
            if previous.is_some_and(|previous| key.frame <= previous) {
                self.fail(&path, "keyframe positions must be strictly increasing");
            }
            previous = Some(key.frame);
            if key.frame > duration {
                self.fail(&path, "keyframe lies beyond project duration");
            }
            if !self.coordinate(key.value) || (positive && key.value <= 0.0) {
                self.fail(&path, "camera/depth key must be finite within coordinate budget; zoom must be positive");
            }
            if let Err(error) = key.easing.validate() {
                self.fail(format!("{path}.easing"), error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ResourceLimits, Scene, migrate_to_v5, migrate_to_v6, schema_json_for_version};
    use serde_json::{Value, json};

    fn scene() -> Scene {
        serde_json::from_value(json!({"schema_version":6,"name":"camera","width":640,"height":360,
            "fps":{"numerator":30,"denominator":1},"duration_frames":100,"background":[0,0,0,0],"fonts":[],
            "camera":{"position":[320,180,-1000],"projection":{"type":"perspective","focal_length_px":1000},"near":1,"far":10000},
            "layers":[{"id":"near","color":[1,1,1,1],"content":{"type":"circle","radius":10},"depth":{"z":-500}},
            {"id":"mid","color":[1,1,1,1],"content":{"type":"circle","radius":10}},
            {"id":"far","color":[1,1,1,1],"content":{"type":"circle","radius":10},"depth":{"z":1000}}]})).unwrap()
    }

    fn scales(scene: &Scene, frame: u64) -> Vec<f64> {
        scene
            .evaluate_tree(frame)
            .unwrap()
            .layers
            .iter()
            .map(|layer| layer.projection.unwrap().scale)
            .collect()
    }

    #[test]
    fn perspective_parallax_dolly_and_orthographic_are_analytic() {
        let mut scene = scene();
        assert_eq!(scales(&scene, 0), vec![2., 1., 0.5]);
        let tree = scene.evaluate_tree(0).unwrap();
        for (layer, displacement) in tree.layers.iter().zip([-120., -60., -30.]) {
            // Shared world pan moves nearer objects further, unlike a uniform zoom operation.
            assert_eq!(layer.projection.unwrap().scale * -60., displacement);
        }
        scene.camera.as_mut().unwrap().position[2] = -750.;
        assert_eq!(scales(&scene, 0), vec![4., 4. / 3., 4. / 7.]);
        scene.camera.as_mut().unwrap().projection = CameraProjection::Orthographic {
            pixels_per_unit: 2.,
        };
        assert_eq!(scales(&scene, 0), vec![2.; 3]);
        scene.camera.as_mut().unwrap().position[2] = -900.;
        assert_eq!(scales(&scene, 0), vec![2.; 3]);
    }

    #[test]
    fn perspective_scale_avoids_intermediate_overflow_and_underflow() {
        for (zoom, focal, distance, expected) in [
            (1e-310, 1000., 1e-310, 1000.),
            (1e-200, 1e-200, 1e-310, 1e-90),
            (1e7, 1e-320, 1e7, 1e-320),
        ] {
            let mut value = scene();
            value.camera.as_mut().unwrap().position[2] = -distance;
            value.camera.as_mut().unwrap().near = distance * 0.5;
            value.camera.as_mut().unwrap().far = 10_000_000.;
            value.camera.as_mut().unwrap().zoom = zoom;
            value.camera.as_mut().unwrap().projection = CameraProjection::Perspective {
                focal_length_px: focal,
            };
            value.layers.truncate(1);
            value.layers[0].depth.as_mut().unwrap().z = 0.;
            let scale = scales(&value, 0)[0];
            if expected < f64::MIN_POSITIVE {
                assert_eq!(scale, expected);
            } else {
                assert!(
                    (scale / expected - 1.).abs() < 1e-12,
                    "{zoom} * {focal} / {distance} = {scale}"
                );
            }
        }
    }

    #[test]
    fn inclusive_clip_and_depth_ties_have_stable_source_indices() {
        let mut scene = scene();
        let camera = scene.camera.as_mut().unwrap();
        camera.near = 500.;
        camera.far = 2000.;
        camera.order = CameraOrder::Depth;
        assert_eq!(
            scene
                .evaluate_tree(0)
                .unwrap()
                .layers
                .iter()
                .map(|layer| layer.index)
                .collect::<Vec<_>>(),
            vec![2, 1, 0]
        );
        scene.layers[2].depth.as_mut().unwrap().z = 0.;
        assert_eq!(
            scene
                .evaluate_tree(0)
                .unwrap()
                .layers
                .iter()
                .map(|layer| layer.index)
                .collect::<Vec<_>>(),
            vec![1, 2, 0]
        );
        scene.layers[0].depth.as_mut().unwrap().z = 0.;
        scene.layers[2].depth.as_mut().unwrap().z = -0.;
        assert_eq!(
            scene
                .evaluate_tree(0)
                .unwrap()
                .layers
                .iter()
                .map(|layer| layer.index)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        scene.layers[0].depth.as_mut().unwrap().z = -501.;
        scene.layers[2].depth.as_mut().unwrap().z = -1001.;
        assert_eq!(scene.evaluate_tree(0).unwrap().layers.len(), 1);
    }

    #[test]
    fn depth_clock_and_large_frame_random_seeks_are_exact() {
        let mut scene = scene();
        let start = (1_u64 << 53) + 7;
        scene.duration_frames = start + 100;
        scene.layers[0].start_frame = start;
        scene.layers[0].depth.as_mut().unwrap().keyframes = vec![
            Keyframe {
                frame: start,
                value: -500.,
                easing: crate::Easing::Linear,
            },
            Keyframe {
                frame: start + 2,
                value: 500.,
                easing: crate::Easing::Linear,
            },
        ];
        scene.camera.as_mut().unwrap().animations = vec![CameraTrack {
            property: CameraProperty::X,
            keyframes: vec![
                Keyframe {
                    frame: start,
                    value: 320.,
                    easing: crate::Easing::Linear,
                },
                Keyframe {
                    frame: start + 2,
                    value: 440.,
                    easing: crate::Easing::Linear,
                },
            ],
        }];
        for frame in [start + 1, start + 2, start, start + 1] {
            let tree = scene.evaluate_tree(frame).unwrap();
            assert_eq!(tree.layers[0].depth, -500. + (frame - start) as f64 * 500.);
            assert_eq!(
                tree.layers[0].projection.unwrap().camera_xy[0],
                320. + (frame - start) as f64 * 60.
            );
        }
    }

    #[test]
    fn legacy_presence_cannot_hide_in_definitions_or_default_values() {
        let original = serde_json::to_value(scene()).unwrap();
        for version in 1..=5 {
            for (pointer, key, values) in [
                ("", "camera", vec![Value::Null, original["camera"].clone()]),
                (
                    "/layers/0",
                    "depth",
                    vec![
                        Value::Null,
                        json!({}),
                        json!({"z":0}),
                        json!({"keyframes":[]}),
                    ],
                ),
            ] {
                for value in values {
                    let mut wire = original.clone();
                    wire["schema_version"] = version.into();
                    wire.as_object_mut().unwrap().remove("camera");
                    for layer in wire["layers"].as_array_mut().unwrap() {
                        layer.as_object_mut().unwrap().remove("depth");
                    }
                    wire.pointer_mut(pointer).unwrap()[key] = value;
                    assert!(
                        serde_json::from_value::<Scene>(wire).is_err(),
                        "version {version} {pointer}/{key}"
                    );
                }
            }
        }
        let mut wire = original;
        wire["schema_version"] = 5.into();
        wire.as_object_mut().unwrap().remove("camera");
        wire["layers"] = json!([]);
        for (key, value) in [("camera", Value::Null), ("depth", json!({}))] {
            wire["compositions"] = json!([{"id":"child","width":16,"height":16,"duration_frames":10,"background":[0,0,0,0],"layers":[]}]);
            if key == "camera" {
                wire["compositions"][0]["camera"] = value;
            } else {
                wire["compositions"][0]["layers"] = json!([{"id":"leaf","color":[1,1,1,1],"content":{"type":"circle","radius":1},"depth":value}]);
            }
            assert!(serde_json::from_value::<Scene>(wire.clone()).is_err());
        }
        let frozen: Value =
            serde_json::from_str(include_str!("../../../schema/scene-v5.schema.json")).unwrap();
        assert_eq!(schema_json_for_version(5).unwrap(), frozen);
        let current: Value =
            serde_json::from_str(include_str!("../../../schema/scene-v6.schema.json")).unwrap();
        assert_eq!(schema_json_for_version(6).unwrap(), current);
        assert!(
            schema_json_for_version(6).unwrap()["properties"]
                .get("camera")
                .is_some()
        );
    }

    #[test]
    fn validation_bounds_unused_definition_keys_and_migrations() {
        let mut scene = scene();
        scene.layers[0].depth.as_mut().unwrap().keyframes = vec![Keyframe {
            frame: 10,
            value: 1.,
            easing: crate::Easing::Linear,
        }];
        let limits = ResourceLimits {
            max_keyframes: 0,
            ..Default::default()
        };
        assert!(scene.validate_with_limits(&limits).is_err());
        scene.layers[0].depth.as_mut().unwrap().keyframes.clear();
        scene.compositions = vec![crate::Composition {
            font_scope: None,
            id: "unused".into(),
            width: 8,
            height: 8,
            duration_frames: 10,
            seed: 0,
            background: [0.; 4],
            layers: vec![],
            rig: None,
            pixel_canvas: None,
            camera: scene.camera.clone(),
        }];
        scene.compositions[0]
            .camera
            .as_mut()
            .unwrap()
            .animations
            .push(CameraTrack {
                property: CameraProperty::X,
                keyframes: vec![Keyframe {
                    frame: 10,
                    value: 0.,
                    easing: crate::Easing::Linear,
                }],
            });
        assert!(scene.validate_with_limits(&limits).is_err());
        assert!(migrate_to_v5(&scene).is_err());
        assert_eq!(migrate_to_v6(&scene).unwrap(), scene);
        scene.schema_version = 5;
        assert!(scene.validate().is_err());
        scene.schema_version = 6;
        let mut legacy = scene.clone();
        legacy.schema_version = 5;
        legacy.camera = None;
        for layer in &mut legacy.layers {
            layer.depth = None;
        }
        legacy.compositions.clear();
        let mut migrated = migrate_to_v6(&legacy).unwrap();
        assert!(migrated.camera.is_none());
        migrated.schema_version = 5;
        assert_eq!(migrated, legacy);
        scene.camera = None;
        assert!(
            scene
                .validate()
                .unwrap_err()
                .iter()
                .any(|error| error.message.contains("owning visual camera"))
        );
    }

    #[test]
    fn invalid_interpolated_zoom_is_a_frame_error_and_near_clip_skips_child() {
        let mut scene = scene();
        scene.camera.as_mut().unwrap().animations.push(CameraTrack {
            property: CameraProperty::Zoom,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 1.,
                    easing: crate::Easing::Elastic,
                },
                Keyframe {
                    frame: 100,
                    value: 0.01,
                    easing: crate::Easing::Linear,
                },
            ],
        });
        scene.validate().unwrap();
        let error = scene.evaluate_tree(10).unwrap_err();
        assert!(error[0].path.contains("frame[10]"));
        scene.camera.as_mut().unwrap().animations.clear();
        scene.layers.truncate(1);
        scene.layers[0].content = crate::Content::Composition {
            composition: "child".into(),
        };
        scene.layers[0].depth.as_mut().unwrap().z = -1000.;
        scene.compositions.push(crate::Composition {
            font_scope: None,
            id: "child".into(),
            width: 8,
            height: 8,
            duration_frames: 100,
            seed: 0,
            background: [0.; 4],
            layers: vec![],
            rig: None,
            pixel_canvas: None,
            camera: Some(Camera {
                position: [0., 0., -1.],
                projection: CameraProjection::Perspective {
                    focal_length_px: 1.,
                },
                near: 0.1,
                far: 100.,
                zoom: 1.,
                roll_degrees: 0.,
                order: CameraOrder::LayerOrder,
                animations: vec![CameraTrack {
                    property: CameraProperty::Zoom,
                    keyframes: vec![
                        Keyframe {
                            frame: 0,
                            value: 1.,
                            easing: crate::Easing::Elastic,
                        },
                        Keyframe {
                            frame: 100,
                            value: 0.01,
                            easing: crate::Easing::Linear,
                        },
                    ],
                }],
            }),
        });
        assert!(scene.evaluate_tree(10).unwrap().layers.is_empty());
    }
    #[test]
    fn mapped_depth_crossings_and_child_camera_clocks_remain_owner_local() {
        let mut scene = scene();
        scene.camera.as_mut().unwrap().order = CameraOrder::Depth;
        scene.layers[0].depth.as_mut().unwrap().keyframes = vec![
            Keyframe {
                frame: 0,
                value: -500.,
                easing: crate::Easing::Linear,
            },
            Keyframe {
                frame: 8,
                value: 500.,
                easing: crate::Easing::Linear,
            },
        ];
        // The reversed local clock reaches z=0 at owner frame 3, regardless of layer start.
        scene.layers[0].timeline = Some(
            serde_json::from_value(json!({"stages":[{"mapping":{
            "start_frame":0,"delay_frames":0,"stagger_frames":0,"duration_frames":8,
            "iterations":1,"direction":"reverse"},"stagger_index":0}]}))
            .unwrap(),
        );
        for (frame, order) in [
            (0, vec![2, 0, 1]),
            (3, vec![2, 0, 1]),
            (4, vec![2, 1, 0]),
            (0, vec![2, 0, 1]),
        ] {
            assert_eq!(
                scene
                    .evaluate_tree(frame)
                    .unwrap()
                    .layers
                    .iter()
                    .map(|layer| layer.index)
                    .collect::<Vec<_>>(),
                order
            );
        }
        scene.layers[0].depth.as_mut().unwrap().keyframes[1].frame = 9;
        assert!(scene.validate().is_err());
        scene.layers[0].depth.as_mut().unwrap().keyframes[1].frame = 8;
        let mut child_layer = scene.layers[1].clone();
        child_layer.id = "child_leaf".into();
        let mut child_camera = scene.camera.clone().unwrap();
        child_camera.position = [4., 4., -1000.];
        child_camera.roll_degrees = 30.;
        child_camera.animations.push(CameraTrack {
            property: CameraProperty::X,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 4.,
                    easing: crate::Easing::Linear,
                },
                Keyframe {
                    frame: 8,
                    value: 12.,
                    easing: crate::Easing::Linear,
                },
            ],
        });
        scene.compositions.push(crate::Composition {
            font_scope: None,
            id: "child".into(),
            width: 8,
            height: 8,
            duration_frames: 8,
            seed: 0,
            background: [0.; 4],
            layers: vec![child_layer],
            rig: None,
            pixel_canvas: None,
            camera: Some(child_camera),
        });
        scene.layers[0].content = crate::Content::Composition {
            composition: "child".into(),
        };
        scene.camera.as_mut().unwrap().roll_degrees = -15.;
        let tree = scene.evaluate_tree(3).unwrap();
        let instance = tree.layers.iter().find(|layer| layer.index == 0).unwrap();
        let child = instance.child.as_ref().unwrap();
        assert_eq!(child.frame, 4);
        assert_eq!(instance.projection.unwrap().center, [320., 180.]);
        assert_eq!(instance.projection.unwrap().roll_degrees, -15.);
        assert_eq!(child.layers[0].projection.unwrap().center, [4., 4.]);
        assert_eq!(child.layers[0].projection.unwrap().camera_xy, [8., 4.]);
        assert_eq!(child.layers[0].projection.unwrap().roll_degrees, 30.);
    }

    #[test]
    fn every_camera_wire_boundary_and_invalid_scalar_is_strict() {
        let original = serde_json::to_value(scene()).unwrap();
        for pointer in ["/camera", "/camera/projection", "/layers/0/depth"] {
            let mut wire = original.clone();
            wire.pointer_mut(pointer).unwrap()["unknown"] = true.into();
            assert!(serde_json::from_value::<Scene>(wire).is_err());
        }
        for property in [
            CameraProperty::X,
            CameraProperty::Y,
            CameraProperty::Z,
            CameraProperty::Zoom,
            CameraProperty::RollDegrees,
        ] {
            let mut scene = scene();
            let track = CameraTrack {
                property,
                keyframes: vec![Keyframe {
                    frame: 0,
                    value: 1.,
                    easing: crate::Easing::Linear,
                }],
            };
            scene.camera.as_mut().unwrap().animations = vec![track.clone(), track];
            assert!(scene.validate().is_err());
        }
        for value in [0., -1., f64::NAN, f64::INFINITY] {
            let mut scene = scene();
            scene.camera.as_mut().unwrap().zoom = value;
            assert!(scene.validate().is_err());
        }
    }
    #[test]
    fn depth_order_controls_descendant_evaluation_order() {
        let mut scene = scene();
        scene.camera.as_mut().unwrap().order = CameraOrder::Depth;
        let mut child_camera = scene.camera.clone().unwrap();
        child_camera.animations = vec![CameraTrack {
            property: CameraProperty::Zoom,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    value: 1.,
                    easing: crate::Easing::Elastic,
                },
                Keyframe {
                    frame: 100,
                    value: 0.01,
                    easing: crate::Easing::Linear,
                },
            ],
        }];
        scene.layers.truncate(1);
        scene.layers[0].content = crate::Content::Composition {
            composition: "near_child".into(),
        };
        let mut far = scene.layers[0].clone();
        far.id = "far_instance".into();
        far.depth.as_mut().unwrap().z = 1000.;
        far.content = crate::Content::Composition {
            composition: "far_child".into(),
        };
        scene.layers.push(far);
        for id in ["near_child", "far_child"] {
            scene.compositions.push(crate::Composition {
                font_scope: None,
                id: id.into(),
                width: 8,
                height: 8,
                duration_frames: 100,
                seed: 0,
                background: [0.; 4],
                layers: vec![],
                rig: None,
                pixel_canvas: None,
                camera: Some(child_camera.clone()),
            });
        }
        // Both children have invalid evaluated zoom; the far plane must be visited first.
        let errors = scene.evaluate_tree(10).unwrap_err();
        assert!(errors[0].path.contains("far_child"), "{errors:?}");
        scene.camera.as_mut().unwrap().order = CameraOrder::LayerOrder;
        assert!(
            scene.evaluate_tree(10).unwrap_err()[0]
                .path
                .contains("near_child")
        );
    }
}
