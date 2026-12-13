//! Checked 3D algebra for native mesh and camera preparation.
// Column vectors, column-major matrices, right-handed +Y-up coordinates, camera forward -Z.
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathError {
    NonFinite,
    ZeroLength,
    SingularScale,
    InvalidProjection,
    InvalidInterpolation,
    Arithmetic(&'static str),
    F32Range,
}

impl fmt::Display for MathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonFinite => formatter.write_str("nonfinite 3D math input"),
            Self::ZeroLength => formatter.write_str("zero-length direction or quaternion"),
            Self::SingularScale => formatter.write_str("zero component in 3D model scale"),
            Self::InvalidProjection => formatter.write_str("invalid 3D projection parameters"),
            Self::InvalidInterpolation => {
                formatter.write_str("interpolation fraction outside [0,1]")
            }
            Self::Arithmetic(operation) => write!(formatter, "unrepresentable 3D {operation}"),
            Self::F32Range => formatter.write_str("3D coefficient outside finite f32 range"),
        }
    }
}

impl std::error::Error for MathError {}

type Result<T> = std::result::Result<T, MathError>;

fn finite<const N: usize>(values: [f64; N]) -> Result<[f64; N]> {
    if values.iter().all(|value| value.is_finite()) {
        // Signed zero has no geometric meaning and must not split effective cache identity.
        Ok(values.map(|value| if value == 0.0 { 0.0 } else { value }))
    } else {
        Err(MathError::NonFinite)
    }
}

fn arithmetic(value: f64, operation: &'static str) -> Result<f64> {
    if value.is_finite() {
        Ok(if value == 0.0 { 0.0 } else { value })
    } else {
        Err(MathError::Arithmetic(operation))
    }
}

fn checked_dot<const N: usize>(a: [f64; N], b: [f64; N]) -> Result<f64> {
    // Fail explicitly on intermediate overflow, including a later mathematical cancellation.
    let mut sum = 0.0;
    for index in 0..N {
        let product = arithmetic(a[index] * b[index], "dot product")?;
        sum = arithmetic(sum + product, "dot sum")?;
    }
    Ok(sum)
}

fn normalized<const N: usize>(values: [f64; N]) -> Result<[f64; N]> {
    let values = finite(values)?;
    let maximum = values.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
    if maximum == 0.0 {
        return Err(MathError::ZeroLength);
    }
    // Scaling first avoids squaring MAX or underflowing a nonzero subnormal direction.
    let scaled = values.map(|value| value / maximum);
    let length = checked_dot(scaled, scaled)?.sqrt();
    finite(scaled.map(|value| value / length))
}

fn f32_values<const N: usize>(values: [f64; N]) -> Result<[f32; N]> {
    let result = values.map(|value| value as f32);
    if result.iter().all(|value| value.is_finite()) {
        // IEEE rounding, including tiny components rounding to zero, remains observable to callers.
        // This conversion does not certify matrix rank or a renderer-specific precision budget.
        Ok(result.map(|value| if value == 0.0 { 0.0 } else { value }))
    } else {
        Err(MathError::F32Range)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3([f64; 3]);

impl Vec3 {
    pub const ZERO: Self = Self([0.0, 0.0, 0.0]);

    pub fn new(values: [f64; 3]) -> Result<Self> {
        Ok(Self(finite(values)?))
    }

    pub const fn to_array(self) -> [f64; 3] {
        self.0
    }

    pub fn to_f32(self) -> Result<[f32; 3]> {
        f32_values(self.0)
    }

    pub fn checked_add(self, other: Self) -> Result<Self> {
        let [x, y, z] = std::array::from_fn(|index| self.0[index] + other.0[index]);
        Ok(Self([
            arithmetic(x, "vector addition")?,
            arithmetic(y, "vector addition")?,
            arithmetic(z, "vector addition")?,
        ]))
    }

    pub fn checked_sub(self, other: Self) -> Result<Self> {
        let [x, y, z] = std::array::from_fn(|index| self.0[index] - other.0[index]);
        Ok(Self([
            arithmetic(x, "vector subtraction")?,
            arithmetic(y, "vector subtraction")?,
            arithmetic(z, "vector subtraction")?,
        ]))
    }

    pub fn checked_scale(self, scale: f64) -> Result<Self> {
        finite([scale])?;
        let mut result = [0.0; 3];
        for (output, input) in result.iter_mut().zip(self.0) {
            *output = arithmetic(input * scale, "vector scaling")?;
        }
        Ok(Self(result))
    }

    pub fn dot(self, other: Self) -> Result<f64> {
        checked_dot(self.0, other.0)
    }

    pub fn cross(self, other: Self) -> Result<Self> {
        let [a, b, c] = self.0;
        let [d, e, f] = other.0;
        let difference = |x, y, u, v| {
            arithmetic(
                arithmetic(x * y, "cross product")? - arithmetic(u * v, "cross product")?,
                "cross subtraction",
            )
        };
        Ok(Self([
            difference(b, f, c, e)?,
            difference(c, d, a, f)?,
            difference(a, e, b, d)?,
        ]))
    }

    pub fn normalized(self) -> Result<Self> {
        Ok(Self(normalized(self.0)?))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat([f64; 4]);

impl Quat {
    pub const IDENTITY: Self = Self([0.0, 0.0, 0.0, 1.0]);

    pub fn normalized_xyzw(values: [f64; 4]) -> Result<Self> {
        // Scene admission must separately enforce its authored unit-length tolerance.
        // This algebra constructor accepts any finite nonzero representation of a rotation.
        let mut result = normalized(values)?;
        // Prefer positive W; exact half-turns use X, then Y, then Z to choose q versus -q.
        let sign = [result[3], result[0], result[1], result[2]]
            .into_iter()
            .find(|value| *value != 0.0)
            .ok_or(MathError::ZeroLength)?;
        if sign < 0.0 {
            result = result.map(|value| -value);
        }
        Ok(Self(finite(result)?))
    }

    pub const fn to_array(self) -> [f64; 4] {
        self.0
    }

    pub fn to_f32(self) -> Result<[f32; 4]> {
        f32_values(self.0)
    }

    pub fn inverse(self) -> Result<Self> {
        let [x, y, z, w] = self.0;
        Self::normalized_xyzw([-x, -y, -z, w])
    }

    pub fn checked_mul(self, other: Self) -> Result<Self> {
        let [x, y, z, w] = self.0;
        let [a, b, c, d] = other.0;
        // Hamilton multiplication: self * other rotates by other before self.
        Self::normalized_xyzw([
            w * a + x * d + y * c - z * b,
            w * b - x * c + y * d + z * a,
            w * c + x * b - y * a + z * d,
            w * d - x * a - y * b - z * c,
        ])
    }

    pub fn rotate(self, vector: Vec3) -> Result<Vec3> {
        self.rotation_matrix().transform_vector(vector)
    }

    pub fn slerp(self, other: Self, fraction: f64) -> Result<Self> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return Err(MathError::InvalidInterpolation);
        }
        // Exact endpoint guards preserve the already canonical endpoint coefficients.
        if fraction == 0.0 {
            return Ok(self);
        }
        if fraction == 1.0 {
            return Ok(other);
        }
        let mut target = other.0;
        let mut dot = checked_dot(self.0, target)?;
        if dot < 0.0 {
            target = target.map(|value| -value);
            dot = -dot;
        }
        dot = dot.clamp(0.0, 1.0);
        let result = if dot > 1.0 - 8.0 * f64::EPSILON {
            // This roundoff branch prevents division by a vanishing sin(angle).
            // Its threshold chooses an algorithm; it does not widen an admission tolerance.
            std::array::from_fn(|index| (1.0 - fraction) * self.0[index] + fraction * target[index])
        } else {
            let angle = dot.acos();
            let denominator = angle.sin();
            let left = ((1.0 - fraction) * angle).sin() / denominator;
            let right = (fraction * angle).sin() / denominator;
            std::array::from_fn(|index| left * self.0[index] + right * target[index])
        };
        Self::normalized_xyzw(result)
    }

    pub fn rotation_matrix(self) -> Mat4 {
        let [x, y, z, w] = self.0;
        // Unit quaternion coefficients stay bounded, so these products cannot overflow f64.
        let coefficients = [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
            0.0,
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
            0.0,
            2.0 * (x * z + y * w),
            2.0 * (y * z - x * w),
            1.0 - 2.0 * (x * x + y * y),
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
        ];
        Mat4(coefficients.map(|value| if value == 0.0 { 0.0 } else { value }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4([f64; 16]);

impl Mat4 {
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    pub fn from_columns(values: [f64; 16]) -> Result<Self> {
        Ok(Self(finite(values)?))
    }

    pub const fn to_columns(self) -> [f64; 16] {
        self.0
    }

    pub fn to_f32(self) -> Result<[f32; 16]> {
        f32_values(self.0)
    }

    pub fn transform(self, input: [f64; 4]) -> Result<[f64; 4]> {
        let input = finite(input)?;
        let mut result = [0.0; 4];
        for (row, output) in result.iter_mut().enumerate() {
            *output = checked_dot(
                std::array::from_fn(|column| self.0[column * 4 + row]),
                input,
            )?;
        }
        Ok(result)
    }

    pub fn transform_point(self, point: Vec3) -> Result<Vec3> {
        let [x, y, z] = point.0;
        let result = self.transform([x, y, z, 1.0])?;
        // This convenience method accepts affine matrices only, never a perspective divide.
        if self.0[3] != 0.0 || self.0[7] != 0.0 || self.0[11] != 0.0 || self.0[15] != 1.0 {
            return Err(MathError::Arithmetic("nonaffine point transform"));
        }
        Vec3::new([result[0], result[1], result[2]])
    }

    pub fn transform_vector(self, vector: Vec3) -> Result<Vec3> {
        let [x, y, z] = vector.0;
        let result = self.transform([x, y, z, 0.0])?;
        Vec3::new([result[0], result[1], result[2]])
    }

    pub fn checked_mul(self, other: Self) -> Result<Self> {
        let mut result = [0.0; 16];
        for column in 0..4 {
            let input = std::array::from_fn(|row| other.0[column * 4 + row]);
            let transformed = self.transform(input)?;
            result[column * 4..column * 4 + 4].copy_from_slice(&transformed);
        }
        Self::from_columns(result)
    }

    pub fn trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Result<Self> {
        scale_reverses_winding(scale)?;
        let mut result = rotation.rotation_matrix().0;
        for (column, &axis_scale) in scale.0.iter().enumerate() {
            for row in 0..3 {
                let index = column * 4 + row;
                result[index] = arithmetic(result[index] * axis_scale, "model scale")?;
            }
        }
        result[12..15].copy_from_slice(&translation.0);
        Self::from_columns(result)
    }

    pub fn normal_trs(rotation: Quat, scale: Vec3) -> Result<Self> {
        scale_reverses_winding(scale)?;
        let mut inverse_scale = [0.0; 3];
        for (output, value) in inverse_scale.iter_mut().zip(scale.0) {
            *output = arithmetic(value.recip(), "inverse model scale")?;
            if *output == 0.0 {
                return Err(MathError::Arithmetic("inverse model scale underflow"));
            }
        }
        // For linear R*S, inverse-transpose equals R*inverse(S), including reflections.
        Self::trs(Vec3::ZERO, rotation, Vec3::new(inverse_scale)?)
    }

    pub fn view_from_pose(position: Vec3, orientation: Quat) -> Result<Self> {
        let inverse = orientation.inverse()?;
        let translation = inverse.rotate(position)?.checked_scale(-1.0)?;
        Self::trs(translation, inverse, Vec3::new([1.0; 3])?)
    }

    pub fn camera_relative_model(
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
        camera_position: Vec3,
        camera_orientation: Quat,
    ) -> Result<Self> {
        // Subtract common world origins in f64 before any rotation, matrix product or f32 cast.
        let relative_translation = translation.checked_sub(camera_position)?;
        let inverse_camera = camera_orientation.inverse()?;
        Self::trs(
            inverse_camera.rotate(relative_translation)?,
            inverse_camera.checked_mul(rotation)?,
            scale,
        )
    }

    pub fn perspective_rh_zo(
        vertical_fov_radians: f64,
        aspect: f64,
        near: f64,
        far: f64,
    ) -> Result<Self> {
        finite([vertical_fov_radians, aspect, near, far])?;
        if vertical_fov_radians <= 0.0
            || vertical_fov_radians >= std::f64::consts::PI
            || aspect <= 0.0
            || near <= 0.0
            || far <= near
        {
            return Err(MathError::InvalidProjection);
        }
        let focal = arithmetic((vertical_fov_radians * 0.5).tan().recip(), "focal scale")?;
        let horizontal = arithmetic(focal / aspect, "horizontal focal scale")?;
        if focal <= 0.0 || horizontal <= 0.0 {
            return Err(MathError::Arithmetic("focal scale underflow"));
        }
        let depth = arithmetic(-far / (far - near), "perspective depth scale")?;
        // This order avoids multiplying far*near, which can overflow for valid coefficients.
        let offset = arithmetic(depth * near, "perspective depth offset")?;
        Self::from_columns([
            horizontal, 0.0, 0.0, 0.0, 0.0, focal, 0.0, 0.0, 0.0, 0.0, depth, -1.0, 0.0, 0.0,
            offset, 0.0,
        ])
    }

    pub fn orthographic_rh_zo(
        vertical_span: f64,
        aspect: f64,
        near: f64,
        far: f64,
    ) -> Result<Self> {
        finite([vertical_span, aspect, near, far])?;
        if vertical_span <= 0.0 || aspect <= 0.0 || near <= 0.0 || far <= near {
            return Err(MathError::InvalidProjection);
        }
        // Divide by the larger denominator first to avoid an unnecessary H*aspect overflow.
        let horizontal = arithmetic(
            (2.0 / vertical_span.max(aspect)) / vertical_span.min(aspect),
            "orthographic horizontal scale",
        )?;
        let vertical = arithmetic(2.0 / vertical_span, "orthographic vertical scale")?;
        let depth = arithmetic(-(far - near).recip(), "orthographic depth scale")?;
        let offset = arithmetic(-near / (far - near), "orthographic depth offset")?;
        if horizontal <= 0.0 || vertical <= 0.0 || depth == 0.0 {
            return Err(MathError::Arithmetic("orthographic scale underflow"));
        }
        Self::from_columns([
            horizontal, 0.0, 0.0, 0.0, 0.0, vertical, 0.0, 0.0, 0.0, 0.0, depth, 0.0, 0.0, 0.0,
            offset, 1.0,
        ])
    }
}

pub fn scale_reverses_winding(scale: Vec3) -> Result<bool> {
    if scale.0.contains(&0.0) {
        return Err(MathError::SingularScale);
    }
    // The determinant sign of R*S is the parity of negative scales; no product can overflow.
    Ok(scale.0.into_iter().filter(|value| *value < 0.0).count() % 2 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec(values: [f64; 3]) -> Vec3 {
        Vec3::new(values).unwrap()
    }

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 2.0e-12,
            "{actual} != {expected}"
        );
    }

    fn close_vec(actual: Vec3, expected: [f64; 3]) {
        for (actual, expected) in actual.to_array().into_iter().zip(expected) {
            close(actual, expected);
        }
    }

    #[test]
    fn stable_normalization_handles_maxima_subnormals_and_rejects_zero() {
        // Expected directions follow directly from equal component ratios, without a norm product.
        close_vec(
            vec([f64::MAX, f64::MAX, 0.0]).normalized().unwrap(),
            [
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
                0.0,
            ],
        );
        close_vec(
            vec([f64::from_bits(1), 0.0, 0.0]).normalized().unwrap(),
            [1.0, 0.0, 0.0],
        );
        assert_eq!(Vec3::ZERO.normalized(), Err(MathError::ZeroLength));
        assert_eq!(Quat::normalized_xyzw([0.0; 4]), Err(MathError::ZeroLength));
        assert_eq!(Vec3::new([f64::NAN, 0.0, 0.0]), Err(MathError::NonFinite));
    }

    #[test]
    fn column_major_trs_applies_scale_then_rotation_then_translation() {
        let quarter_z = Quat::normalized_xyzw([0.0, 0.0, 1.0, 1.0]).unwrap();
        let model = Mat4::trs(vec([5.0, 7.0, 11.0]), quarter_z, vec([2.0, 3.0, 4.0])).unwrap();
        // +X scales to (2,0,0), rotates to (0,2,0), then translates to (5,9,11).
        close_vec(
            model.transform_point(vec([1.0, 0.0, 0.0])).unwrap(),
            [5.0, 9.0, 11.0],
        );
        close_vec(
            model.transform_vector(vec([0.0, 1.0, 0.0])).unwrap(),
            [-3.0, 0.0, 0.0],
        );
        assert_eq!(Mat4::IDENTITY.checked_mul(model).unwrap(), model);
        assert_eq!(model.checked_mul(Mat4::IDENTITY).unwrap(), model);
    }

    #[test]
    fn perspective_uses_zero_to_one_depth_without_a_second_division() {
        let projection =
            Mat4::perspective_rh_zo(std::f64::consts::FRAC_PI_2, 2.0, 1.0, 9.0).unwrap();
        for (distance, expected) in [(1.0, 0.0), (3.0, 0.75), (9.0, 1.0)] {
            let clip = projection.transform([0.0, 0.0, -distance, 1.0]).unwrap();
            close(clip[3], distance);
            close(clip[2] / clip[3], expected);
        }
        let edge = projection.transform([2.0, 1.0, -1.0, 1.0]).unwrap();
        close(edge[0] / edge[3], 1.0);
        close(edge[1] / edge[3], 1.0);
        assert!(projection.transform_point(vec([0.0, 0.0, -1.0])).is_err());
    }

    #[test]
    fn projection_coefficients_do_not_require_far_times_near() {
        let matrix = Mat4::perspective_rh_zo(1.0, 1.0, 1.0e200, 1.0e308).unwrap();
        let columns = matrix.to_columns();
        assert!(columns.iter().all(|value| value.is_finite()));
        assert_eq!(columns[10], -1.0);
        assert_eq!(columns[14], -1.0e200);
        let ortho = Mat4::orthographic_rh_zo(1.0e300, 1.0e-300, 1.0, 9.0).unwrap();
        close(ortho.to_columns()[0], 2.0);
    }

    #[test]
    fn orthographic_metric_and_depth_are_affine() {
        let projection = Mat4::orthographic_rh_zo(4.0, 2.0, 1.0, 9.0).unwrap();
        let near = projection.transform([4.0, 2.0, -1.0, 1.0]).unwrap();
        assert_eq!(near, [1.0, 1.0, 0.0, 1.0]);
        let middle = projection.transform([-4.0, -2.0, -5.0, 1.0]).unwrap();
        assert_eq!(middle, [-1.0, -1.0, 0.5, 1.0]);
        assert_eq!(projection.transform([0.0, 0.0, -9.0, 1.0]).unwrap()[2], 1.0);
    }

    #[test]
    fn inverse_rigid_pose_and_relative_model_use_full_camera_orientation() {
        let quarter_y = Quat::normalized_xyzw([0.0, 1.0, 0.0, 1.0]).unwrap();
        let position = vec([3.0, 4.0, 5.0]);
        let camera_pose = Mat4::trs(position, quarter_y, vec([1.0; 3])).unwrap();
        let view = Mat4::view_from_pose(position, quarter_y).unwrap();
        let product = view.checked_mul(camera_pose).unwrap();
        for (actual, expected) in product
            .to_columns()
            .into_iter()
            .zip(Mat4::IDENTITY.to_columns())
        {
            close(actual, expected);
        }
        // Camera +X world direction becomes view +Z after the inverse Y quarter-turn.
        close_vec(
            view.transform_point(vec([4.0, 4.0, 5.0])).unwrap(),
            [0.0, 0.0, 1.0],
        );
        let relative = Mat4::camera_relative_model(
            vec([4.0, 4.0, 5.0]),
            Quat::IDENTITY,
            vec([1.0; 3]),
            position,
            quarter_y,
        )
        .unwrap();
        close_vec(
            relative.transform_point(Vec3::ZERO).unwrap(),
            [0.0, 0.0, 1.0],
        );
    }

    #[test]
    fn huge_common_camera_origin_cancels_before_f32_conversion() {
        let common = 2.0_f64.powi(60);
        // At 2^60 the representable f64 increment is 256; these authored offsets exist exactly.
        let object = vec([common + 512.0, common - 256.0, common + 1024.0]);
        let camera = vec([common; 3]);
        assert_eq!(object.to_f32().unwrap(), camera.to_f32().unwrap());
        let relative = Mat4::camera_relative_model(
            object,
            Quat::IDENTITY,
            vec([1.0; 3]),
            camera,
            Quat::IDENTITY,
        )
        .unwrap();
        assert_eq!(
            &relative.to_f32().unwrap()[12..15],
            &[512.0, -256.0, 1024.0]
        );
        let enormous = vec([1.0e200; 3]);
        assert_eq!(enormous.to_f32(), Err(MathError::F32Range));
        assert_eq!(
            Mat4::camera_relative_model(
                enormous,
                Quat::IDENTITY,
                vec([1.0; 3]),
                enormous,
                Quat::IDENTITY,
            )
            .unwrap(),
            Mat4::IDENTITY
        );
    }

    #[test]
    fn normal_inverse_transpose_stays_perpendicular_under_nonuniform_reflection() {
        let scale = vec([-2.0, 3.0, 4.0]);
        let quarter_z = Quat::normalized_xyzw([0.0, 0.0, 1.0, 1.0]).unwrap();
        let model = Mat4::trs(Vec3::ZERO, quarter_z, scale).unwrap();
        let normal_matrix = Mat4::normal_trs(quarter_z, scale).unwrap();
        // Original tangent (1,-1,0) is perpendicular to normal (1,1,1).
        let tangent = model.transform_vector(vec([1.0, -1.0, 0.0])).unwrap();
        let normal = normal_matrix
            .transform_vector(vec([1.0, 1.0, 1.0]))
            .unwrap();
        close(normal.dot(tangent).unwrap(), 0.0);
        close_vec(normal, [-1.0 / 3.0, -0.5, 0.25]);
        let wrong = model.transform_vector(vec([1.0, 1.0, 1.0])).unwrap();
        assert!((wrong.dot(tangent).unwrap()).abs() > 1.0);
        assert!(scale_reverses_winding(scale).unwrap());
        assert!(!scale_reverses_winding(vec([-2.0, -3.0, 4.0])).unwrap());
    }

    #[test]
    fn winding_sign_does_not_multiply_extreme_scales() {
        assert!(scale_reverses_winding(vec([-f64::MAX, f64::MAX, f64::MAX])).unwrap());
        assert!(scale_reverses_winding(vec([-f64::from_bits(1), 1.0, 1.0])).unwrap());
        assert_eq!(
            Mat4::trs(Vec3::ZERO, Quat::IDENTITY, vec([0.0, 1.0, 1.0])),
            Err(MathError::SingularScale)
        );
        assert!(Mat4::normal_trs(Quat::IDENTITY, vec([f64::from_bits(1), 1.0, 1.0])).is_err());
    }

    #[test]
    fn quaternion_antipodes_and_signed_zero_have_one_identity() {
        let a = Quat::normalized_xyzw([0.0, 0.0, 2.0, 0.0]).unwrap();
        let b = Quat::normalized_xyzw([-0.0, -0.0, -2.0, -0.0]).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.slerp(b, 0.25).unwrap(), a);
        assert!(
            a.to_array()
                .into_iter()
                .filter(|value| *value == 0.0)
                .all(|value| !value.is_sign_negative())
        );
        assert_eq!(
            Quat::normalized_xyzw([0.0, 0.0, 0.0, -f64::MAX]).unwrap(),
            Quat::IDENTITY
        );
    }

    #[test]
    fn slerp_has_exact_endpoints_and_known_half_angle() {
        let start = Quat::IDENTITY;
        let end = Quat::normalized_xyzw([0.0, 0.0, 1.0, 0.0]).unwrap();
        assert_eq!(start.slerp(end, 0.0).unwrap(), start);
        assert_eq!(start.slerp(end, 1.0).unwrap(), end);
        let halfway = start.slerp(end, 0.5).unwrap();
        close_vec(
            halfway.rotate(vec([1.0, 0.0, 0.0])).unwrap(),
            [0.0, 1.0, 0.0],
        );
        let almost = Quat::normalized_xyzw([1.0e-12, 0.0, 0.0, 1.0]).unwrap();
        let near_parallel = start.slerp(almost, 0.5).unwrap().to_array();
        assert!((near_parallel[0] - 5.0e-13).abs() < 1.0e-27);
        assert_eq!(
            start.slerp(end, f64::NAN),
            Err(MathError::InvalidInterpolation)
        );
        assert_eq!(start.slerp(end, 1.01), Err(MathError::InvalidInterpolation));
    }

    #[test]
    fn slerp_shortest_path_crosses_canonical_quaternion_sign_boundary() {
        let sine = 0.08715574274765817;
        let cosine = 0.9961946980917455;
        // +170 and -170 degree Z rotations are 20 degrees apart through the 180-degree pose.
        let positive = Quat::normalized_xyzw([0.0, 0.0, cosine, sine]).unwrap();
        let negative = Quat::normalized_xyzw([0.0, 0.0, -cosine, sine]).unwrap();
        close_vec(
            positive
                .slerp(negative, 0.5)
                .unwrap()
                .rotate(vec([1.0, 0.0, 0.0]))
                .unwrap(),
            [-1.0, 0.0, 0.0],
        );
    }

    #[test]
    fn invalid_or_unrepresentable_states_return_typed_errors() {
        assert_eq!(
            Mat4::perspective_rh_zo(0.0, 1.0, 1.0, 9.0),
            Err(MathError::InvalidProjection)
        );
        assert_eq!(
            Mat4::perspective_rh_zo(1.0, 1.0, 9.0, 1.0),
            Err(MathError::InvalidProjection)
        );
        assert_eq!(
            Mat4::orthographic_rh_zo(1.0, -1.0, 1.0, 9.0),
            Err(MathError::InvalidProjection)
        );
        assert!(Mat4::perspective_rh_zo(f64::from_bits(1), 1.0, 1.0, 9.0).is_err());
        assert!(
            vec([f64::MAX, 0.0, 0.0])
                .checked_sub(vec([-f64::MAX, 0.0, 0.0]))
                .is_err()
        );
        assert_eq!(
            Mat4::from_columns([f64::INFINITY; 16]),
            Err(MathError::NonFinite)
        );
        assert_eq!(
            Mat4::trs(vec([1.0e200, 0.0, 0.0]), Quat::IDENTITY, vec([1.0; 3]))
                .unwrap()
                .to_f32(),
            Err(MathError::F32Range)
        );
        let negative_zero = Vec3::new([-0.0, 0.0, -0.0]).unwrap().to_f32().unwrap();
        assert!(negative_zero.into_iter().all(|value| value.to_bits() == 0));
    }
}
