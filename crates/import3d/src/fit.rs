//! Fit imported world-space bounds into a perspective viewport without changing model units.
use crate::Bounds3;

pub struct CameraFit {
    pub eye: [f64; 3],
    pub near: f64,
    pub far: f64,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Frame a world-space bounding box using the authored viewport aspect ratio.
pub fn perspective(
    bounds: Bounds3,
    width: u32,
    height: u32,
    vertical_fov_degrees: f64,
    toward_camera: [f64; 3],
) -> Result<CameraFit, String> {
    if width == 0
        || height == 0
        || !vertical_fov_degrees.is_finite()
        || vertical_fov_degrees <= 0.0
        || vertical_fov_degrees >= 180.0
        || toward_camera.iter().any(|v| !v.is_finite())
    {
        return Err("invalid camera fit viewport or direction".into());
    }
    let minimum = bounds.min.map(f64::from);
    let maximum = bounds.max.map(f64::from);
    if minimum.iter().chain(maximum.iter()).any(|v| !v.is_finite())
        || (0..3).any(|axis| minimum[axis] > maximum[axis])
    {
        return Err("invalid model bounds".into());
    }
    let center = [0, 1, 2].map(|i| (minimum[i] + maximum[i]) * 0.5);
    let half = [0, 1, 2].map(|i| (maximum[i] - minimum[i]) * 0.5);
    let radius = dot(half, half).sqrt().max(1.0e-6);
    let magnitude = dot(toward_camera, toward_camera).sqrt();
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return Err("camera direction is zero".into());
    }
    let z = toward_camera.map(|v| v / magnitude);
    let horizontal = z[0].hypot(z[2]);
    if horizontal < 1.0e-9 {
        return Err("camera direction has an ambiguous up axis".into());
    }
    let right = [z[2] / horizontal, 0.0, -z[0] / horizontal];
    let up = [
        -z[1] * z[0] / horizontal,
        horizontal,
        -z[1] * z[2] / horizontal,
    ];
    let tan_v = (vertical_fov_degrees.to_radians() / 2.0).tan();
    let tan_h = tan_v * f64::from(width) / f64::from(height);
    // Leave 5% of each viewport edge empty for every point inside the declared AABB.
    const FRAME_MARGIN: f64 = 0.90;
    let mut distance = 0.0_f64;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    for mask in 0..8_u8 {
        let point = [0, 1, 2].map(|axis| {
            if mask & (1 << axis) == 0 {
                -half[axis]
            } else {
                half[axis]
            }
        });
        let x = dot(point, right);
        let y = dot(point, up);
        let depth = dot(point, z);
        min_z = min_z.min(depth);
        max_z = max_z.max(depth);
        distance = distance
            .max(depth + (x.abs() / (tan_h * FRAME_MARGIN)).max(y.abs() / (tan_v * FRAME_MARGIN)));
    }
    // Keep a positive depth even for points and very thin edge-on geometry.
    distance = distance.max(max_z + radius * 1.0e-4);
    let near = (distance - max_z) * 0.5;
    let far = (distance - min_z) * 2.0;
    let eye = [0, 1, 2].map(|i| center[i] + z[i] * distance);
    if !near.is_finite()
        || near <= 0.0
        || !far.is_finite()
        || far <= near
        || eye.iter().any(|v| !v.is_finite())
    {
        return Err("model bounds cannot produce a finite positive camera range".into());
    }
    Ok(CameraFit { eye, near, far })
}

/// Rotation whose local +Z points along yaw (about +Y, from +Z toward +X) and
/// elevation (toward +Y). A camera with it looks back down that direction.
pub fn aim(yaw_degrees: f64, elevation_degrees: f64) -> ([f64; 4], [f64; 3]) {
    let (yaw, pitch) = (yaw_degrees.to_radians(), -elevation_degrees.to_radians());
    let (sy, cy) = (yaw / 2.0).sin_cos();
    let (sx, cx) = (pitch / 2.0).sin_cos();
    let elevation = elevation_degrees.to_radians();
    (
        [cy * sx, sy * cx, -sy * sx, cy * cx],
        [
            yaw.sin() * elevation.cos(),
            elevation.sin(),
            yaw.cos() * elevation.cos(),
        ],
    )
}
