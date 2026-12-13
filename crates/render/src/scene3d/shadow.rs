//! CPU reference comparisons against an actual rasterized directional-light depth map.
use rve_scene::scene3d::ShadowFilter3d;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowError3d {
    Dimensions,
    Depth,
    Bias,
    Receiver,
}
impl std::fmt::Display for ShadowError3d {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "invalid 3D shadow comparison input: {self:?}")
    }
}
impl std::error::Error for ShadowError3d {}

#[derive(Debug)]
pub struct ShadowDepthView3d<'a> {
    depth: &'a [f32],
    resolution: u32,
    bias_ndc: f32,
    filter: ShadowFilter3d,
}

impl<'a> ShadowDepthView3d<'a> {
    pub fn new(
        depth: &'a [f32],
        resolution: u32,
        bias_ndc: f32,
        filter: ShadowFilter3d,
    ) -> Result<Self, ShadowError3d> {
        if resolution == 0
            || resolution > 2048
            || u64::from(resolution) * u64::from(resolution) != depth.len() as u64
        {
            return Err(ShadowError3d::Dimensions);
        }
        if !bias_ndc.is_finite() || !(0.0..=0.05).contains(&bias_ndc) {
            return Err(ShadowError3d::Bias);
        }
        // Validate the immutable map once, after the caster pass and before any receiver comparisons.
        if depth
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(ShadowError3d::Depth);
        }
        Ok(Self {
            depth,
            resolution,
            bias_ndc,
            filter,
        })
    }

    fn tap_lit(&self, x: i32, y: i32, receiver: f32) -> u32 {
        if x < 0 || y < 0 || x >= self.resolution as i32 || y >= self.resolution as i32 {
            return 1;
        }
        let index = y as usize * self.resolution as usize + x as usize;
        u32::from(receiver - self.bias_ndc <= self.depth[index])
    }

    pub fn visibility(&self, clip: [f32; 4]) -> Result<f32, ShadowError3d> {
        if clip.iter().any(|value| !value.is_finite()) {
            return Err(ShadowError3d::Receiver);
        }
        let [x, y, z, w] = clip;
        // An orthographic receiver outside the authored light frustum is explicitly unshadowed.
        if w <= 0.0 || x < -w || x > w || y < -w || y > w || z < 0.0 || z > w {
            return Ok(1.0);
        }
        let ndc = [x / w, y / w, z / w];
        let resolution = self.resolution as f32;
        let x = ((ndc[0] + 1.0) * 0.5 * resolution).floor() as i32;
        let y = ((1.0 - ndc[1]) * 0.5 * resolution).floor() as i32;
        // No edge clamping: a closed +X/bottom frustum boundary maps to resolution, hence a lit tap.
        // PCF neighbors outside the map are also lit. This policy is shared with textureLoad WGSL.
        match self.filter {
            ShadowFilter3d::One => Ok(self.tap_lit(x, y, ndc[2]) as f32),
            ShadowFilter3d::Pcf3x3 => {
                let mut lit = 0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        lit += self.tap_lit(x + dx, y + dy, ndc[2]);
                    }
                }
                Ok(lit as f32 / 9.0)
            }
        }
    }

    /// Smooth 16-tap golden-angle Vogel-disk PCF for studio HDR -> AgX renders.
    /// Keeps legacy SDR `visibility` bit-identical while removing 3x3 box stair-stepping.
    pub fn visibility_soft(&self, clip: [f32; 4]) -> Result<f32, ShadowError3d> {
        const VOGEL_16: [[f32; 2]; 16] = [
            [0.3977, 0.0000],
            [-0.5082, 0.4648],
            [0.0772, -0.8859],
            [0.6423, 0.8229],
            [-1.1782, -0.2070],
            [1.1476, -0.7155],
            [-0.4539, 1.3849],
            [-0.6487, -1.4256],
            [1.5612, 0.6710],
            [-1.7113, 0.5625],
            [0.9855, -1.5920],
            [0.3910, 1.9195],
            [-1.6939, -1.1981],
            [2.0942, -0.2238],
            [-1.4046, 1.6626],
            [0.0156, -2.2146],
        ];
        if clip.iter().any(|value| !value.is_finite()) {
            return Err(ShadowError3d::Receiver);
        }
        let [x, y, z, w] = clip;
        if w <= 0.0 || x < -w || x > w || y < -w || y > w || z < 0.0 || z > w {
            return Ok(1.0);
        }
        let ndc = [x / w, y / w, z / w];
        let resolution = self.resolution as f32;
        let fx = (ndc[0] + 1.0) * 0.5 * resolution;
        let fy = (1.0 - ndc[1]) * 0.5 * resolution;
        match self.filter {
            ShadowFilter3d::One => {
                Ok(self.tap_lit(fx.floor() as i32, fy.floor() as i32, ndc[2]) as f32)
            }
            ShadowFilter3d::Pcf3x3 => {
                let mut lit = 0u32;
                for [ox, oy] in VOGEL_16 {
                    let sx = (fx + ox).floor() as i32;
                    let sy = (fy + oy).floor() as i32;
                    lit += self.tap_lit(sx, sy, ndc[2]);
                }
                Ok(lit as f32 / 16.0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(depth: &[f32], filter: ShadowFilter3d) -> ShadowDepthView3d<'_> {
        ShadowDepthView3d::new(depth, 3, 0.0, filter).unwrap()
    }

    #[test]
    fn nearest_uses_y_down_and_actual_caster_depth_with_inclusive_comparison() {
        let map = [0.25, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
        let view = view(&map, ShadowFilter3d::One);
        assert_eq!(view.visibility([-0.75, 0.75, 0.25, 1.0]).unwrap(), 1.0);
        assert_eq!(view.visibility([-0.75, 0.75, 0.2501, 1.0]).unwrap(), 0.0);
        assert_eq!(view.visibility([0.75, -0.75, 0.99, 1.0]).unwrap(), 1.0);
        assert_eq!(view.visibility([0.0, 0.0, 0.61, 1.0]).unwrap(), 0.0);
    }

    #[test]
    fn empty_clear_map_cannot_shadow_any_inside_receiver() {
        let depth = [1.0; 9];
        for filter in [ShadowFilter3d::One, ShadowFilter3d::Pcf3x3] {
            let view = view(&depth, filter);
            for clip in [
                [0.0, 0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
                [-1.0, 1.0, 1.0, 1.0],
            ] {
                assert_eq!(view.visibility(clip).unwrap(), 1.0);
            }
        }
    }

    #[test]
    fn pcf_center_has_exact_nine_tap_count_and_edges_use_lit_neighbors() {
        let depth = [0.1, 0.9, 0.1, 0.9, 0.1, 0.9, 0.1, 0.9, 0.1];
        let view = view(&depth, ShadowFilter3d::Pcf3x3);
        assert_eq!(view.visibility([0.0, 0.0, 0.5, 1.0]).unwrap(), 4.0 / 9.0);
        // Top-left: four in-map taps (two lit), plus five explicit out-of-map lit taps.
        assert_eq!(view.visibility([-0.9, 0.9, 0.5, 1.0]).unwrap(), 7.0 / 9.0);
        // Closed right edge: six of nine taps lie outside, and the left column is all dark.
        assert_eq!(view.visibility([1.0, 0.0, 1.0, 1.0]).unwrap(), 6.0 / 9.0);
    }

    #[test]
    fn bias_is_an_explicit_ndc_subtraction_and_equality_is_lit() {
        let depth = [0.5; 9];
        let view = ShadowDepthView3d::new(&depth, 3, 0.03125, ShadowFilter3d::One).unwrap();
        assert_eq!(view.visibility([0.0, 0.0, 0.53125, 1.0]).unwrap(), 1.0);
        assert_eq!(view.visibility([0.0, 0.0, 0.53126, 1.0]).unwrap(), 0.0);
    }

    #[test]
    fn outside_all_six_planes_and_nonpositive_w_are_lit_without_edge_clamp() {
        let depth = [0.0; 9];
        let view = view(&depth, ShadowFilter3d::One);
        for clip in [
            [-1.1, 0.0, 0.5, 1.0],
            [1.1, 0.0, 0.5, 1.0],
            [0.0, -1.1, 0.5, 1.0],
            [0.0, 1.1, 0.5, 1.0],
            [0.0, 0.0, -0.1, 1.0],
            [0.0, 0.0, 1.1, 1.0],
            [0.0; 4],
            [0.0, 0.0, 0.0, -1.0],
        ] {
            assert_eq!(view.visibility(clip).unwrap(), 1.0);
        }
        assert_eq!(view.visibility([1.0, 0.0, 0.5, 1.0]).unwrap(), 1.0);
        assert_eq!(view.visibility([-1.0, 0.0, 0.5, 1.0]).unwrap(), 0.0);
    }

    #[test]
    fn homogeneous_positive_rescaling_preserves_comparison() {
        let depth = [0.25; 9];
        let view = view(&depth, ShadowFilter3d::Pcf3x3);
        let clip = [0.125, 0.25, 0.5, 1.0];
        assert_eq!(
            view.visibility(clip).unwrap(),
            view.visibility(clip.map(|value| value * 16.0)).unwrap()
        );
    }

    #[test]
    fn malformed_maps_bias_and_nonfinite_receiver_are_rejected() {
        let valid = [1.0; 9];
        for resolution in [0, 2, 2049, u32::MAX] {
            assert_eq!(
                ShadowDepthView3d::new(&valid, resolution, 0.0, ShadowFilter3d::One).unwrap_err(),
                ShadowError3d::Dimensions
            );
        }
        for bias in [-0.1, 0.051, f32::NAN, f32::INFINITY] {
            assert_eq!(
                ShadowDepthView3d::new(&valid, 3, bias, ShadowFilter3d::One).unwrap_err(),
                ShadowError3d::Bias
            );
        }
        for invalid in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            let mut depth = valid;
            depth[8] = invalid;
            assert_eq!(
                ShadowDepthView3d::new(&depth, 3, 0.0, ShadowFilter3d::One).unwrap_err(),
                ShadowError3d::Depth
            );
            assert_eq!(
                view(&valid, ShadowFilter3d::One)
                    .visibility([2.0, 0.0, invalid * f32::INFINITY, 1.0])
                    .unwrap_err(),
                ShadowError3d::Receiver
            );
        }
    }
}
