//! Prepare bounded native-camera orbit keys in an existing layer's local clock.
use rve_animation::{Easing, Keyframe};
use rve_scene::scene3d::{
    Axis3d, AxisTrack3d, Camera3d, Pose3d, PoseAnimation3d, Projection3d, QuaternionKeyframe3d,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_NATIVE_ORBIT_SEGMENTS: u32 = 4095;

/// A target position at an interior frame of the orbit's local clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeCameraTargetWaypoint {
    pub frame: u64,
    pub center: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeCameraOrbit {
    pub version: u32,
    pub center: [f64; 3],
    /// Optional linearly moving target position at `end_frame`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_center: Option<[f64; 3]>,
    /// Optional interior points for a piecewise-linear moving target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_waypoints: Vec<NativeCameraTargetWaypoint>,
    /// Horizontal distance from the target, in scene units.
    pub radius: f64,
    /// Camera elevation relative to the target, in scene units.
    pub height: f64,
    /// Zero is on +Z; positive yaw moves the camera toward +X.
    pub start_yaw_degrees: f64,
    pub end_yaw_degrees: f64,
    pub start_frame: u64,
    pub end_frame: u64,
    pub segments: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreparedNativeCameraOrbit {
    pub camera: Camera3d,
    pub key_count: usize,
    pub max_segment_yaw_degrees: f64,
    /// Ideal-arithmetic inward horizontal radius loss along each linear position chord.
    /// This excludes floating-point rounding and is not an absolute runtime error bound.
    pub max_inward_radius_error: f64,
}

fn canonical(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn pose(spec: &NativeCameraOrbit, center: [f64; 3], yaw_degrees: f64) -> Result<Pose3d, String> {
    let yaw = yaw_degrees.rem_euclid(360.0).to_radians();
    let (sine, cosine) = yaw.sin_cos();
    let offset = [spec.radius * sine, spec.height, spec.radius * cosine];
    let translation = std::array::from_fn(|i| canonical(center[i] + offset[i]));
    if !translation.iter().all(|value| value.is_finite()) {
        return Err("orbit camera position overflow".into());
    }
    // Reject target/offset combinations whose addition destroys the requested orbit geometry.
    let rounding = std::array::from_fn::<_, 3, _>(|i| (translation[i] - center[i]) - offset[i]);
    let horizontal_error = rounding[0].hypot(rounding[2]) / spec.radius;
    let vertical_error = if spec.height == 0.0 {
        rounding[1].abs()
    } else {
        rounding[1].abs() / spec.height.abs()
    };
    if !rounding.iter().all(|value| value.is_finite())
        || horizontal_error > 1.0e-9
        || vertical_error > 1.0e-9
    {
        return Err("orbit center and offset lose representable position precision".into());
    }
    // A local -Z camera is yawed about +Y, then pitched down toward its target.
    let pitch = -spec.height.atan2(spec.radius);
    let (sy, cy) = (yaw * 0.5).sin_cos();
    let (sx, cx) = (pitch * 0.5).sin_cos();
    let mut rotation = [cy * sx, sy * cx, -sy * sx, cy * cx];
    let length = rotation
        .iter()
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt();
    for value in &mut rotation {
        *value /= length;
    }
    // Choose the same quaternion representative across the canonical sign boundary.
    if [rotation[3], rotation[0], rotation[1], rotation[2]]
        .into_iter()
        .find(|value| *value != 0.0)
        .is_some_and(|value| value < 0.0)
    {
        rotation = rotation.map(|value| -value);
    }
    Ok(Pose3d {
        translation,
        rotation_xyzw: rotation.map(canonical),
    })
}

/// Replace pose animation with linear position chords and shortest-arc quaternion keys.
///
/// Every key looks toward the corresponding linearly interpolated target. Between keys, the existing scalar/quaternion
/// evaluators interpolate independently: this is a polygonal orbit, not exact
/// continuous look-at. More segments reduce the reported inward radius loss.
/// Projection and clipping settings are preserved; other camera tracks are replaced.
/// Frame endpoints use the native layer's local clock and must lie inside its duration.
pub fn prepare_native_camera_orbit(
    camera: &Camera3d,
    spec: &NativeCameraOrbit,
    duration_frames: u64,
) -> Result<PreparedNativeCameraOrbit, String> {
    if spec.version != 1 {
        return Err("native camera orbit requires version 1".into());
    }
    if !spec.center.iter().all(|value| value.is_finite())
        || spec
            .end_center
            .is_some_and(|end| !end.iter().all(|value| value.is_finite()))
        || ![
            spec.radius,
            spec.height,
            spec.start_yaw_degrees,
            spec.end_yaw_degrees,
        ]
        .into_iter()
        .all(f64::is_finite)
        || spec.radius <= 0.0
    {
        return Err("orbit coordinates and angles must be finite with positive radius".into());
    }
    // Piecewise paths validate each adjacent delta separately; their endpoints
    // need not have a representable direct difference.
    let target_delta =
        if let (Some(end), true) = (spec.end_center, spec.target_waypoints.is_empty()) {
            let delta = std::array::from_fn::<_, 3, _>(|i| end[i] - spec.center[i]);
            if !delta.iter().all(|value| value.is_finite()) {
                return Err("orbit target movement overflow".into());
            }
            delta
        } else {
            [0.0; 3]
        };
    if spec.start_frame >= spec.end_frame || spec.end_frame >= duration_frames {
        return Err("orbit requires ordered frame endpoints inside the local duration".into());
    }
    let span = spec.end_frame - spec.start_frame;
    if spec.segments == 0
        || spec.segments > MAX_NATIVE_ORBIT_SEGMENTS
        || u64::from(spec.segments) > span
    {
        return Err("orbit needs 1..=4095 segments with distinct integer frames".into());
    }
    // Insert every target corner into the camera keys so linear interpolation
    // between keys follows the target path instead of cutting across corners.
    let mut frames = BTreeSet::new();
    for i in 0..=spec.segments {
        let offset = (u128::from(span) * u128::from(i)) / u128::from(spec.segments);
        frames.insert(spec.start_frame + offset as u64);
    }
    if !spec.target_waypoints.is_empty() && spec.end_center.is_none() {
        return Err("orbit target waypoints require end_center".into());
    }
    if spec.target_waypoints.len() > MAX_NATIVE_ORBIT_SEGMENTS as usize {
        return Err("orbit target waypoint budget exceeded".into());
    }
    let mut previous_frame = spec.start_frame;
    let mut previous_center = spec.center;
    for point in &spec.target_waypoints {
        if point.frame <= previous_frame
            || point.frame >= spec.end_frame
            || !point.center.iter().all(|value| value.is_finite())
            || !(0..3).all(|axis| (point.center[axis] - previous_center[axis]).is_finite())
        {
            return Err("orbit target waypoints must be finite, ordered interior frames".into());
        }
        previous_frame = point.frame;
        previous_center = point.center;
        frames.insert(point.frame);
    }
    if let Some(end) = spec.end_center
        && !(0..3).all(|axis| (end[axis] - previous_center[axis]).is_finite())
    {
        return Err("orbit target movement overflow".into());
    }
    if frames.len() > MAX_NATIVE_ORBIT_SEGMENTS as usize + 1 {
        return Err("orbit target and camera key budget exceeded".into());
    }
    let frames: Vec<_> = frames.into_iter().collect();
    let delta = spec.end_yaw_degrees - spec.start_yaw_degrees;
    let max_interval = frames
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .max()
        .unwrap();
    let step = delta.abs() * (max_interval as f64 / span as f64);
    // Sub-half-turn segments preserve authored direction under shortest-arc quaternion sampling.
    if !step.is_finite() || step > 90.0 {
        return Err("orbit yaw change must be at most 90 degrees per segment".into());
    }
    let lens_valid = camera.near.is_finite()
        && camera.far.is_finite()
        && camera.near > 0.0
        && camera.far > camera.near
        && match camera.projection {
            Projection3d::Perspective {
                vertical_fov_degrees,
            } => {
                vertical_fov_degrees.is_finite()
                    && (0.0..180.0).contains(&vertical_fov_degrees)
                    && vertical_fov_degrees > 0.0
            }
            Projection3d::Orthographic { vertical_span } => {
                vertical_span.is_finite() && vertical_span > 0.0
            }
        };
    if !lens_valid {
        return Err("orbit requires valid camera projection and clipping settings".into());
    }
    let key_count = frames.len();
    let mut positions = [
        Vec::with_capacity(key_count),
        Vec::with_capacity(key_count),
        Vec::with_capacity(key_count),
    ];
    let mut rotations = Vec::with_capacity(key_count);
    let start_yaw = spec.start_yaw_degrees.rem_euclid(360.0);
    let mut first_pose = None;
    for frame in frames {
        let offset = frame - spec.start_frame;
        // Unequal integer frame intervals must retain the requested yaw per frame.
        let fraction = offset as f64 / span as f64;
        // Interpolate target in the same frame clock as yaw and translation keys.
        let center = if let Some(end) = spec.end_center {
            if offset == span {
                end
            } else if !spec.target_waypoints.is_empty() {
                let next = spec
                    .target_waypoints
                    .partition_point(|point| point.frame <= frame);
                let (from_frame, from) = if next == 0 {
                    (spec.start_frame, spec.center)
                } else {
                    let point = &spec.target_waypoints[next - 1];
                    (point.frame, point.center)
                };
                let (to_frame, to) = if let Some(point) = spec.target_waypoints.get(next) {
                    (point.frame, point.center)
                } else {
                    (spec.end_frame, end)
                };
                let t = (frame - from_frame) as f64 / (to_frame - from_frame) as f64;
                std::array::from_fn(|axis| from[axis] + (to[axis] - from[axis]) * t)
            } else {
                std::array::from_fn(|axis| spec.center[axis] + target_delta[axis] * fraction)
            }
        } else {
            spec.center
        };
        let sample = pose(spec, center, start_yaw + delta * fraction)?;
        if first_pose.is_none() {
            first_pose = Some(sample);
        }
        for (axis, keys) in positions.iter_mut().enumerate() {
            keys.push(Keyframe {
                frame,
                value: sample.translation[axis],
                easing: Easing::Linear,
            });
        }
        rotations.push(QuaternionKeyframe3d {
            frame,
            value_xyzw: sample.rotation_xyzw,
            easing: Easing::Linear,
        });
    }
    let animations = PoseAnimation3d {
        translation: positions
            .into_iter()
            .zip([Axis3d::X, Axis3d::Y, Axis3d::Z])
            .map(|(keyframes, axis)| AxisTrack3d { axis, keyframes })
            .collect(),
        rotation: rotations,
    };
    // 2*sin(step/4)^2 avoids cancellation in 1-cos(step/2) for very short arcs.
    let sine = (step.to_radians() * 0.25).sin();
    Ok(PreparedNativeCameraOrbit {
        camera: Camera3d {
            // Orbit authoring changes pose, not the camera's optical settings.
            focus_object: camera.focus_object.clone(),
            depth_of_field: camera.depth_of_field,
            atmosphere: camera.atmosphere,
            pose: first_pose.ok_or("orbit emitted no poses")?,
            animations,
            projection: camera.projection,
            near: camera.near,
            far: camera.far,
        },
        key_count,
        max_segment_yaw_degrees: step,
        max_inward_radius_error: spec.radius * (2.0 * sine * sine),
    })
}
