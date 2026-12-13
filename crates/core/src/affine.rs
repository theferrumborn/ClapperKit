//! Small evaluated affine interchange; scene authors continue to use bounded transform channels.

use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Affine2D {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AffineError {
    #[error("nonfinite or unrepresentable affine coefficients")]
    Coefficients,
    #[error("nonzero affine chain has a singular or underflowed determinant")]
    Determinant,
    #[error("affine loses rank in the shared f32 raster coefficients")]
    RasterRank,
    #[error("affine inverse is not representable in the shared f32 sampling domain")]
    Inverse,
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::identity()
    }
}

impl Affine2D {
    pub const fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }

    pub fn from_trs(x: f64, y: f64, rotation_degrees: f64, scale_x: f64, scale_y: f64) -> Self {
        let (sin, cos) = rotation_degrees.to_radians().sin_cos();
        Self {
            a: scale_x * cos,
            b: scale_x * sin,
            c: -scale_y * sin,
            d: scale_y * cos,
            x,
            y,
        }
    }

    /// Left composition preserves shear from nonuniform parent scales and child rotations.
    pub fn compose(self, local: Self) -> Self {
        Self {
            a: self.a * local.a + self.c * local.b,
            b: self.b * local.a + self.d * local.b,
            c: self.a * local.c + self.c * local.d,
            d: self.b * local.c + self.d * local.d,
            x: self.a * local.x + self.c * local.y + self.x,
            y: self.b * local.x + self.d * local.y + self.y,
        }
    }

    pub fn point(self, x: f64, y: f64) -> [f64; 2] {
        [
            self.a * x + self.c * y + self.x,
            self.b * x + self.d * y + self.y,
        ]
    }

    pub fn determinant(self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    pub fn checked(mut self, intentional_singular: bool) -> Result<Self, AffineError> {
        let coefficients = [self.a, self.b, self.c, self.d, self.x, self.y];
        if coefficients
            .iter()
            .any(|value| !value.is_finite() || !(*value as f32).is_finite())
        {
            return Err(AffineError::Coefficients);
        }
        if intentional_singular {
            // Normalize rank-deficient results; later rotations must not turn roundoff into visible area.
            self.a = 0.0;
            self.b = 0.0;
            self.c = 0.0;
            self.d = 0.0;
            return Ok(self);
        }
        let determinant = self.determinant();
        if !determinant.is_finite() || determinant.abs() < f64::MIN_POSITIVE {
            return Err(AffineError::Determinant);
        }
        let [a, b, c, d] = [self.a, self.b, self.c, self.d].map(|value| f64::from(value as f32));
        // Products of finite f32 coefficients fit f64 even when a native f32 determinant would overflow.
        if a * d - b * c == 0. {
            return Err(AffineError::RasterRank);
        }
        let inverse = [
            self.d / determinant,
            -self.b / determinant,
            -self.c / determinant,
            self.a / determinant,
            (self.c * self.y - self.d * self.x) / determinant,
            (self.b * self.x - self.a * self.y) / determinant,
        ];
        if inverse
            .iter()
            .any(|value| !value.is_finite() || !(*value as f32).is_finite())
        {
            return Err(AffineError::Inverse);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_joint_and_shear_oracles_preserve_full_columns() {
        let root = Affine2D::from_trs(10., 20., 90., 2., 1.);
        let child = Affine2D::from_trs(5., 0., 90., 1., 1.);
        let point = root.compose(child).point(1., 0.);
        assert!((point[0] - 9.).abs() < 1e-12 && (point[1] - 30.).abs() < 1e-12);
        let shear =
            Affine2D::from_trs(0., 0., 0., 2., 1.).compose(Affine2D::from_trs(0., 0., 45., 1., 1.));
        assert!((shear.a - 2f64.sqrt()).abs() < 1e-12);
        assert!((shear.b - 1. / 2f64.sqrt()).abs() < 1e-12);
        assert!((shear.a * shear.c + shear.b * shear.d + 1.5).abs() < 1e-12);
        shear.checked(false).unwrap();
    }

    #[test]
    fn explicit_zero_is_transparent_but_nonzero_numeric_collapse_fails() {
        let zero = Affine2D::from_trs(4., 5., 37., 0., 1.)
            .compose(Affine2D::from_trs(0., 0., 51., 1., 1.))
            .checked(true)
            .unwrap();
        assert_eq!([zero.a, zero.b, zero.c, zero.d], [0.; 4]);
        assert!(
            Affine2D::from_trs(0., 0., 0., 1e-200, 1e-200)
                .checked(false)
                .is_err()
        );
        assert!(
            Affine2D::from_trs(0., 0., 0., 1e40, 1.)
                .checked(false)
                .is_err()
        );
        assert!(
            Affine2D::from_trs(1e39, 0., 0., 0., 0.)
                .checked(true)
                .is_err()
        );
    }

    #[test]
    fn f32_rank_loss_is_rejected_without_rejecting_large_uniform_scales() {
        let collapsed = Affine2D::from_trs(0., 0., 45., 1e8, 1.)
            .compose(Affine2D::from_trs(0., 0., 45., 1., 1.));
        assert!(collapsed.determinant() > 0.);
        assert_eq!(collapsed.checked(false), Err(AffineError::RasterRank));
        Affine2D::from_trs(0., 0., 0., 1e30, 1e30)
            .checked(false)
            .unwrap();
    }
}
