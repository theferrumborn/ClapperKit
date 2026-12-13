//! Allocation-free f64 mesh transforms, before jitter, clipping and GPU admission.
// Camera and shadow origins cancel in world space before rotation or projection.
use super::mesh::MeshVertex3d;
use rve_core::math3d::{Mat4, MathError, Vec3, scale_reverses_winding};
use rve_scene::{
    scene3d::Projection3d,
    scene3d_eval::{EvaluatedCameraState3d, EvaluatedObjectState3d, EvaluatedShadowState3d},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformError3d {
    EmptyViewport,
    VertexColor,
    Math {
        stage: &'static str,
        cause: MathError,
    },
}
impl std::fmt::Display for TransformError3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyViewport => f.write_str("native 3D viewport dimensions must be nonzero"),
            Self::VertexColor => f.write_str("native 3D vertex color must be finite and in [0,1]"),
            Self::Math { stage, cause } => write!(f, "native 3D {stage}: {cause}"),
        }
    }
}
impl std::error::Error for TransformError3d {}

fn checked<T>(value: Result<T, MathError>, stage: &'static str) -> Result<T, TransformError3d> {
    value.map_err(|cause| TransformError3d::Math { stage, cause })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformedVertex3d {
    pub clip: [f64; 4],
    pub view_position: [f64; 3],
    pub view_normal: [f64; 3],
    pub shadow_clip: Option<[f64; 4]>,
    // This is still authored straight encoded-sRGB. Later preparation decodes RGB once.
    pub color: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
struct ShadowTransform3d {
    from_local: Mat4,
    projection: Mat4,
}

#[derive(Debug, Clone, Copy)]
pub struct ObjectTransform3d {
    view_from_local: Mat4,
    projection: Mat4,
    normal_from_local: Mat4,
    shadow: Option<ShadowTransform3d>,
    winding_reversed: bool,
}

impl ObjectTransform3d {
    pub fn new(
        camera: EvaluatedCameraState3d,
        object: EvaluatedObjectState3d,
        shadow: Option<EvaluatedShadowState3d>,
        viewport: [u32; 2],
    ) -> Result<Self, TransformError3d> {
        if viewport.contains(&0) {
            return Err(TransformError3d::EmptyViewport);
        }
        // Source admission owns size/work caps. Nonzero u32 dimensions give a finite positive aspect.
        let aspect = f64::from(viewport[0]) / f64::from(viewport[1]);
        let scale = checked(Vec3::new(object.transform.scale), "object scale")?;
        let translation = checked(
            Vec3::new(object.transform.pose.translation),
            "object translation",
        )?;
        let camera_position = checked(Vec3::new(camera.pose.translation), "camera translation")?;
        let view_from_local = checked(
            Mat4::camera_relative_model(
                translation,
                object.transform.pose.rotation,
                scale,
                camera_position,
                camera.pose.rotation,
            ),
            "camera-relative model",
        )?;
        let relative_rotation = checked(
            camera
                .pose
                .rotation
                .inverse()
                .and_then(|inverse| inverse.checked_mul(object.transform.pose.rotation)),
            "camera-relative rotation",
        )?;
        let normal_from_local = checked(
            Mat4::normal_trs(relative_rotation, scale),
            "view normal matrix",
        )?;
        let projection = checked(
            match camera.projection {
                Projection3d::Perspective {
                    vertical_fov_degrees,
                } => Mat4::perspective_rh_zo(
                    vertical_fov_degrees.to_radians(),
                    aspect,
                    camera.near,
                    camera.far,
                ),
                Projection3d::Orthographic { vertical_span } => {
                    Mat4::orthographic_rh_zo(vertical_span, aspect, camera.near, camera.far)
                }
            },
            "camera projection",
        )?;
        let shadow = shadow
            .map(|shadow| {
                let origin = checked(Vec3::new(shadow.origin), "shadow origin")?;
                Ok::<_, TransformError3d>(ShadowTransform3d {
                    from_local: checked(
                        Mat4::camera_relative_model(
                            translation,
                            object.transform.pose.rotation,
                            scale,
                            origin,
                            // The evaluated shadow descriptor already carries the light's same quaternion.
                            shadow.rotation,
                        ),
                        "light-relative model",
                    )?,
                    // One square shadow map has aspect 1, independently of the color viewport.
                    projection: checked(
                        Mat4::orthographic_rh_zo(
                            shadow.vertical_span,
                            1.0,
                            shadow.near,
                            shadow.far,
                        ),
                        "shadow projection",
                    )?,
                })
            })
            .transpose()?;
        Ok(Self {
            view_from_local,
            projection,
            normal_from_local,
            shadow,
            winding_reversed: checked(scale_reverses_winding(scale), "object winding")?,
        })
    }

    // TLAS expects three row-major affine rows, while Mat4 stores columns.
    #[cfg(feature = "gpu")]
    pub(super) fn instance_rows(&self) -> Result<[f32; 12], TransformError3d> {
        let m = checked(self.view_from_local.to_f32(), "instance transform")?;
        Ok(std::array::from_fn(|i| m[4 * (i % 4) + i / 4]))
    }

    pub fn winding_reversed(&self) -> bool {
        self.winding_reversed
    }

    // Tangents transform as directions, while normals use the inverse transpose.
    pub fn transform_tangent(&self, tangent: [f64; 4]) -> Result<[f64; 4], TransformError3d> {
        let direction = checked(
            Vec3::new([tangent[0], tangent[1], tangent[2]])
                .and_then(|v| self.view_from_local.transform_vector(v))
                .and_then(Vec3::normalized),
            "view tangent",
        )?
        .to_array();
        let handedness = if self.winding_reversed {
            -tangent[3]
        } else {
            tangent[3]
        };
        Ok([direction[0], direction[1], direction[2], handedness])
    }

    pub fn transform_vertex(
        &self,
        vertex: MeshVertex3d,
    ) -> Result<TransformedVertex3d, TransformError3d> {
        if !vertex
            .color
            .iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        {
            return Err(TransformError3d::VertexColor);
        }
        let position = checked(Vec3::new(vertex.position), "vertex position")?;
        let view_position = checked(
            self.view_from_local.transform_point(position),
            "view vertex",
        )?
        .to_array();
        let clip = checked(
            self.projection
                .transform([view_position[0], view_position[1], view_position[2], 1.0]),
            "camera clip vertex",
        )?;
        // Normalize authored magnitude before transforming; inverse scale still affects its direction.
        let normal = checked(
            Vec3::new(vertex.normal).and_then(Vec3::normalized),
            "vertex normal",
        )?;
        let view_normal = checked(
            self.normal_from_local
                .transform_vector(normal)
                .and_then(Vec3::normalized),
            "view normal",
        )?
        .to_array();
        let shadow_clip = self
            .shadow
            .map(|shadow| {
                let [x, y, z] =
                    checked(shadow.from_local.transform_point(position), "light vertex")?
                        .to_array();
                checked(
                    shadow.projection.transform([x, y, z, 1.0]),
                    "shadow clip vertex",
                )
            })
            .transpose()?;
        Ok(TransformedVertex3d {
            clip,
            view_position,
            view_normal,
            shadow_clip,
            color: vertex.color,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_core::math3d::Quat;
    use rve_scene::{
        scene3d::ShadowFilter3d,
        scene3d_eval::{EvaluatedPose3d, EvaluatedTransform3d},
    };

    fn camera() -> EvaluatedCameraState3d {
        EvaluatedCameraState3d {
            pose: EvaluatedPose3d {
                translation: [0.0; 3],
                rotation: Quat::IDENTITY,
            },
            projection: Projection3d::Orthographic { vertical_span: 4.0 },
            near: 1.0,
            far: 9.0,
        }
    }
    fn object() -> EvaluatedObjectState3d {
        EvaluatedObjectState3d {
            source_index: 0,
            mesh_index: 0,
            material_index: 0,
            transform: EvaluatedTransform3d {
                pose: EvaluatedPose3d {
                    translation: [0.0; 3],
                    rotation: Quat::IDENTITY,
                },
                scale: [1.0; 3],
            },
            casts_shadow: true,
            receives_shadow: true,
        }
    }
    fn shadow() -> EvaluatedShadowState3d {
        EvaluatedShadowState3d {
            origin: [0.0; 3],
            rotation: Quat::IDENTITY,
            vertical_span: 4.0,
            near: 1.0,
            far: 9.0,
            resolution: 16,
            bias_ndc: 0.0,
            filter: ShadowFilter3d::One,
        }
    }
    fn vertex(position: [f64; 3], normal: [f64; 3]) -> MeshVertex3d {
        MeshVertex3d {
            position,
            normal,
            color: [0.1, 0.3, 0.7, 0.25],
        }
    }
    fn close<const N: usize>(actual: [f64; N], expected: [f64; N]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() <= 2.0e-12,
                "{actual} != {expected}"
            );
        }
    }

    #[test]
    fn tangent_uses_forward_scale_and_handedness_tracks_mirroring() {
        let mut source = object();
        source.transform.scale = [-2.0, 3.0, 1.0];
        let transform = ObjectTransform3d::new(camera(), source, None, [8, 4]).unwrap();
        let length = 13.0_f64.sqrt();
        close(
            transform.transform_tangent([1.0, 1.0, 0.0, -1.0]).unwrap(),
            [-2.0 / length, 3.0 / length, 0.0, 1.0],
        );
    }

    #[test]
    fn orthographic_vertex_and_raw_color_are_preserved_at_the_boundary() {
        let transform = ObjectTransform3d::new(camera(), object(), None, [8, 4]).unwrap();
        let source = vertex([4.0, 2.0, -5.0], [0.0, 0.0, 3.0]);
        let result = transform.transform_vertex(source).unwrap();
        // H=4 and aspect=2 give x/4, y/2; depth=(distance-1)/8.
        close(result.clip, [1.0, 1.0, 0.5, 1.0]);
        close(result.view_position, source.position);
        close(result.view_normal, [0.0, 0.0, 1.0]);
        assert_eq!(
            result.color.map(f32::to_bits),
            source.color.map(f32::to_bits)
        );
        assert_eq!(result.shadow_clip, None);
        assert!(!transform.winding_reversed());
    }

    #[test]
    fn perspective_near_middle_far_keep_homogeneous_w_and_zero_one_depth() {
        let camera = EvaluatedCameraState3d {
            projection: Projection3d::Perspective {
                vertical_fov_degrees: 90.0,
            },
            ..camera()
        };
        let transform = ObjectTransform3d::new(camera, object(), None, [8, 4]).unwrap();
        for (distance, depth) in [(1.0, 0.0), (3.0, 0.75), (9.0, 1.0)] {
            let clip = transform
                .transform_vertex(vertex([0.0, 0.0, -distance], [0.0, 0.0, 1.0]))
                .unwrap()
                .clip;
            close([clip[3], clip[2] / clip[3]], [distance, depth]);
        }
        let clip = transform
            .transform_vertex(vertex([2.0, 1.0, -1.0], [0.0, 0.0, 1.0]))
            .unwrap()
            .clip;
        close(clip, [1.0, 1.0, 0.0, 1.0]);
    }

    #[test]
    fn full_camera_and_model_orientation_combine_after_scale() {
        let mut camera = camera();
        camera.pose.translation = [1.0, 2.0, 3.0];
        camera.pose.rotation = Quat::normalized_xyzw([0.0, 1.0, 0.0, 1.0]).unwrap();
        let mut object = object();
        object.transform.pose.translation = [-3.0, 2.0, 3.0];
        object.transform.pose.rotation = Quat::normalized_xyzw([0.0, 0.0, 1.0, 1.0]).unwrap();
        object.transform.scale = [2.0, 3.0, 4.0];
        let result = ObjectTransform3d::new(camera, object, None, [8, 4])
            .unwrap()
            .transform_vertex(vertex([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]))
            .unwrap();
        // Object +X becomes world +Y. Camera +90Y turns world -X into view -Z.
        close(result.view_position, [0.0, 2.0, -4.0]);
        close(result.view_normal, [0.0, 1.0, 0.0]);
        close(result.clip, [0.0, 1.0, 0.375, 1.0]);
    }

    #[test]
    fn huge_common_origin_cancels_before_rotation_and_local_addition() {
        let common = [1.0e20, -1.0e20, 1.0e20];
        let orientation = Quat::normalized_xyzw([0.0, 1.0, 0.0, 1.0]).unwrap();
        let mut camera = camera();
        camera.pose = EvaluatedPose3d {
            translation: common,
            rotation: orientation,
        };
        let mut object = object();
        object.transform.pose = camera.pose;
        let result = ObjectTransform3d::new(camera, object, None, [8, 4])
            .unwrap()
            .transform_vertex(vertex([2.0, 3.0, -4.0], [0.0, 0.0, 1.0]))
            .unwrap();
        // Equal camera/object orientations cancel; local small coordinates survive the common origin.
        close(result.view_position, [2.0, 3.0, -4.0]);
        close(result.view_normal, [0.0, 0.0, 1.0]);
        close(result.clip, [0.5, 1.5, 0.375, 1.0]);
    }

    #[test]
    fn nonuniform_reflection_uses_inverse_transpose_and_reports_winding() {
        let mut object = object();
        object.transform.scale = [-2.0, 4.0, 1.0];
        let transform = ObjectTransform3d::new(camera(), object, None, [8, 4]).unwrap();
        let result = transform
            .transform_vertex(vertex([1.0, 1.0, -5.0], [1.0, 1.0, 0.0]))
            .unwrap();
        let root5 = 5.0_f64.sqrt();
        close(result.view_normal, [-2.0 / root5, 1.0 / root5, 0.0]);
        close(result.view_position, [-2.0, 4.0, -5.0]);
        // The transformed tangent (-2,-4,0) remains perpendicular to the inverse-transpose normal.
        close(
            [result.view_normal[0] * -2.0 + result.view_normal[1] * -4.0],
            [0.0],
        );
        assert!(transform.winding_reversed());
        object.transform.scale[1] = -4.0;
        assert!(
            !ObjectTransform3d::new(camera(), object, None, [8, 4])
                .unwrap()
                .winding_reversed()
        );
    }

    #[test]
    fn shared_light_orientation_defines_the_shadow_view_and_square_lens() {
        let mut shadow = shadow();
        shadow.origin = [3.0, 0.0, 0.0];
        shadow.rotation = Quat::normalized_xyzw([0.0, 1.0, 0.0, 1.0]).unwrap();
        let result = ObjectTransform3d::new(camera(), object(), Some(shadow), [8, 4])
            .unwrap()
            .transform_vertex(vertex([0.0, 2.0, 0.0], [1.0, 0.0, 0.0]))
            .unwrap();
        // Light local +Z is world +X. Its camera looks world -X; world point has light distance 3.
        close(result.shadow_clip.unwrap(), [0.0, 1.0, 0.25, 1.0]);
    }

    #[test]
    fn camera_and_shadow_each_cancel_their_own_large_origin() {
        let base = 1.0e20;
        let mut camera = camera();
        camera.pose.translation = [base; 3];
        let mut object = object();
        object.transform.pose.translation = [base; 3];
        let mut shadow = shadow();
        shadow.origin = [base + 16384.0, base, base + 32768.0];
        shadow.vertical_span = 65536.0;
        shadow.far = 65537.0;
        let result = ObjectTransform3d::new(camera, object, Some(shadow), [8, 4])
            .unwrap()
            .transform_vertex(vertex([2.0, 3.0, -4.0], [0.0, 0.0, 1.0]))
            .unwrap();
        close(result.view_position, [2.0, 3.0, -4.0]);
        close(
            result.shadow_clip.unwrap(),
            [-16382.0 / 32768.0, 3.0 / 32768.0, 32771.0 / 65536.0, 1.0],
        );
    }

    #[test]
    fn finite_f64_payload_and_extreme_normal_magnitude_are_not_prematurely_packed() {
        let transform = ObjectTransform3d::new(camera(), object(), None, [8, 4]).unwrap();
        let source = vertex([1.0e100, 0.0, -2.0], [f64::MAX, f64::MAX, 0.0]);
        let result = transform.transform_vertex(source).unwrap();
        // The vertex may later be clipped or rejected by GPU admission; this stage preserves f64.
        assert_eq!(result.view_position[0], 1.0e100);
        assert_eq!(result.clip[0], 2.5e99);
        close(
            result.view_normal,
            [
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
                0.0,
            ],
        );
        let mut invalid = shadow();
        invalid.far = invalid.near;
        assert!(matches!(
            ObjectTransform3d::new(camera(), object(), Some(invalid), [8, 4]),
            Err(TransformError3d::Math {
                stage: "shadow projection",
                cause: MathError::InvalidProjection
            })
        ));
    }

    #[test]
    fn invalid_lenses_viewports_and_singular_or_extreme_transforms_return_typed_errors() {
        assert_eq!(
            ObjectTransform3d::new(camera(), object(), None, [0, 4]).unwrap_err(),
            TransformError3d::EmptyViewport
        );
        let mut invalid = camera();
        invalid.near = 0.0;
        assert!(matches!(
            ObjectTransform3d::new(invalid, object(), None, [8, 4]),
            Err(TransformError3d::Math {
                stage: "camera projection",
                cause: MathError::InvalidProjection
            })
        ));
        let mut invalid = object();
        invalid.transform.scale[0] = 0.0;
        assert!(matches!(
            ObjectTransform3d::new(camera(), invalid, None, [8, 4]),
            Err(TransformError3d::Math {
                cause: MathError::SingularScale,
                ..
            })
        ));
        invalid.transform.scale[0] = f64::from_bits(1);
        assert!(matches!(
            ObjectTransform3d::new(camera(), invalid, None, [8, 4]),
            Err(TransformError3d::Math {
                stage: "view normal matrix",
                ..
            })
        ));
        let mut camera = camera();
        camera.pose.translation[0] = -f64::MAX;
        invalid = object();
        invalid.transform.pose.translation[0] = f64::MAX;
        assert!(matches!(
            ObjectTransform3d::new(camera, invalid, None, [8, 4]),
            Err(TransformError3d::Math {
                stage: "camera-relative model",
                ..
            })
        ));
    }

    #[test]
    fn invalid_vertex_inputs_or_intermediate_overflow_cannot_escape_as_gpu_data() {
        let transform = ObjectTransform3d::new(camera(), object(), None, [8, 4]).unwrap();
        let mut source = vertex([0.0, 0.0, -2.0], [0.0; 3]);
        assert!(matches!(
            transform.transform_vertex(source),
            Err(TransformError3d::Math {
                cause: MathError::ZeroLength,
                ..
            })
        ));
        source.normal = [0.0, 0.0, 1.0];
        source.position[0] = f64::NAN;
        assert!(matches!(
            transform.transform_vertex(source),
            Err(TransformError3d::Math {
                cause: MathError::NonFinite,
                ..
            })
        ));
        source.position[0] = 0.0;
        source.color[0] = 1.001;
        assert_eq!(
            transform.transform_vertex(source).unwrap_err(),
            TransformError3d::VertexColor
        );
        let mut object = object();
        object.transform.scale[0] = f64::MAX;
        let transform = ObjectTransform3d::new(camera(), object, None, [8, 4]).unwrap();
        assert!(matches!(
            transform.transform_vertex(vertex([2.0, 0.0, -2.0], [0.0, 0.0, 1.0])),
            Err(TransformError3d::Math {
                stage: "view vertex",
                ..
            })
        ));
    }
}
