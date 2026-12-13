//! View-specific environment lighting with immutable, shared world-space radiance.
use super::{DiffuseProbe3d, SpecularRadiance3d};
use rve_core::math3d::{MathError, Quat, Vec3};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct EnvironmentProbe3d {
    pub diffuse: DiffuseProbe3d,
    pub specular: Arc<SpecularRadiance3d>,
    pub orthographic: bool,
    pub view_to_world: [[f32; 3]; 3],
}

impl EnvironmentProbe3d {
    // The two atomic counters and a possible alignment gap accompany an Arc allocation.
    pub(crate) const SHARED_BYTES: usize = SpecularRadiance3d::OWNED_BYTES + 3 * size_of::<usize>();

    pub(crate) fn world(diffuse: DiffuseProbe3d, specular: SpecularRadiance3d) -> Self {
        Self {
            diffuse,
            specular: Arc::new(specular),
            orthographic: false,
            view_to_world: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    pub(crate) fn for_camera(&self, rotation: Quat, orthographic: bool) -> Result<Self, MathError> {
        let inverse = rotation.inverse()?;
        let mut result = self.clone();
        result.orthographic = orthographic;
        for channel in 0..3 {
            let moment = Vec3::new(self.diffuse.moment.map(|axis| f64::from(axis[channel])))?;
            let view = inverse.rotate(moment)?.to_f32()?;
            for (axis, value) in view.into_iter().enumerate() {
                result.diffuse.moment[axis][channel] = value;
            }
        }
        // The inverse-rotated world axes are rows of the view-to-world matrix.
        for (index, row) in result.view_to_world.iter_mut().enumerate() {
            let mut axis = [0.0; 3];
            axis[index] = 1.0;
            *row = inverse.rotate(Vec3::new(axis)?)?.to_f32()?;
        }
        Ok(result)
    }

    pub fn sample_specular(&self, view_reflection: [f32; 3], roughness: f32) -> [f32; 3] {
        let [x, y, z] = view_reflection;
        let world = self
            .view_to_world
            .map(|row| row[0] * x + row[1] * y + row[2] * z);
        self.specular.sample(world, roughness)
    }
}
