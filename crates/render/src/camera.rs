//! Shared camera placement keeps CPU, Metal coverage and image sampling on one affine path.

use crate::{Affine, RenderError, Renderer};
use rve_scene::{EvaluatedLayer, EvaluatedProjection, FrameSample, Transform};

pub(super) struct LayerPlacement {
    pub transform: Transform,
    pub affine: Affine,
    pub mask: Option<(Transform, Affine)>,
}

impl LayerPlacement {
    pub fn is_empty(&self) -> bool {
        self.affine.determinant().abs() < f64::MIN_POSITIVE
    }
}

impl Renderer {
    pub(super) fn strict_layer_placement_sample(
        &mut self,
        evaluated: &EvaluatedLayer<'_, FrameSample>,
        sample: FrameSample,
        key: &str,
    ) -> Result<LayerPlacement, RenderError> {
        if evaluated.rig.is_some() {
            return Err(RenderError::Validation(
                "pixel canvas rig lattice is not supported".into(),
            ));
        }
        let transform = self.layer_transform_key_sample(evaluated.layer, sample, key)?;
        let source = strict_placed(transform, evaluated.projection)?;
        let mask = evaluated
            .layer
            .mask
            .as_ref()
            .map(|mask| {
                strict_placed(
                    mask.evaluated_transform_sample(sample),
                    evaluated.projection,
                )
            })
            .transpose()?;
        Ok(LayerPlacement {
            transform: source.0,
            affine: source.1,
            mask,
        })
    }

    pub(super) fn layer_placement_sample(
        &mut self,
        evaluated: &EvaluatedLayer<'_, FrameSample>,
        sample: FrameSample,
        key: &str,
    ) -> Result<LayerPlacement, RenderError> {
        self.layer_placement_driven_sample(evaluated, sample, key, None)
    }

    pub(super) fn layer_placement_driven_sample(
        &mut self,
        evaluated: &EvaluatedLayer<'_, FrameSample>,
        sample: FrameSample,
        key: &str,
        driven: Option<Transform>,
    ) -> Result<LayerPlacement, RenderError> {
        // Existing geometry errors retain their integer frame label; all geometry uses full time.
        let diagnostic_frame = sample.floor();
        if let Some(rig) = evaluated.rig {
            if driven.is_some() {
                return Err(RenderError::Validation(
                    "audio-driven rig placement is unsupported".into(),
                ));
            }
            let source = rig_placed(rig.source, key, diagnostic_frame)?;
            let mask = if source.1.determinant().abs() < f64::MIN_POSITIVE {
                None
            } else {
                rig.mask
                    .map(|mask| rig_placed(mask, key, diagnostic_frame))
                    .transpose()?
            };
            return Ok(LayerPlacement {
                transform: source.0,
                affine: source.1,
                mask,
            });
        }
        let layer = evaluated.layer;
        let transform = match driven {
            Some(transform) => transform,
            None => self.layer_transform_key_sample(layer, sample, key)?,
        };
        let source = placed(transform, evaluated.projection, key, diagnostic_frame)?;
        if source.1.determinant().abs() < f64::MIN_POSITIVE {
            return Ok(LayerPlacement {
                transform: source.0,
                affine: source.1,
                mask: None,
            });
        }
        // Owner-space masks keep their independent rational clock through source reversal.
        let mask = layer
            .mask
            .as_ref()
            .map(|mask| {
                placed(
                    mask.evaluated_transform_sample(sample),
                    evaluated.projection,
                    key,
                    diagnostic_frame,
                )
            })
            .transpose()?;
        Ok(LayerPlacement {
            transform: source.0,
            affine: source.1,
            mask,
        })
    }

    #[cfg(test)]
    pub(super) fn layer_placement(
        &mut self,
        evaluated: &EvaluatedLayer<'_>,
        frame: u64,
        key: &str,
    ) -> Result<LayerPlacement, RenderError> {
        if let Some(rig) = evaluated.rig {
            // Scene evaluation supplies the full FK/shear/expression/camera affine once.
            // Only opacity uses Transform here; decomposing this matrix would lose shear.
            let source = rig_placed(rig.source, key, frame)?;
            let mask = if source.1.determinant().abs() < f64::MIN_POSITIVE {
                None
            } else {
                rig.mask
                    .map(|mask| rig_placed(mask, key, frame))
                    .transpose()?
            };
            return Ok(LayerPlacement {
                transform: source.0,
                affine: source.1,
                mask,
            });
        }
        let layer = evaluated.layer;
        let transform = self.layer_transform_key(layer, frame, key)?;
        let source = placed(transform, evaluated.projection, key, frame)?;
        // A singular source contributes no pixels, regardless of masks or descendants.
        // Keep this after projection validation so valid sources cannot silently underflow away.
        if source.1.determinant().abs() < f64::MIN_POSITIVE {
            return Ok(LayerPlacement {
                transform: source.0,
                affine: source.1,
                mask: None,
            });
        }
        // Masks have their own owner-space placement; projection never makes them layer-local.
        let mask = layer
            .mask
            .as_ref()
            .map(|mask| {
                placed(
                    mask.evaluated_transform(frame),
                    evaluated.projection,
                    key,
                    frame,
                )
            })
            .transpose()?;
        Ok(LayerPlacement {
            transform: source.0,
            affine: source.1,
            mask,
        })
    }
}

fn quarter_turn(degrees: f64) -> Result<(f64, f64), RenderError> {
    if !degrees.is_finite() || degrees % 90.0 != 0.0 {
        return Err(RenderError::Validation(
            "pixel canvas rotation must be an exact quarter turn".into(),
        ));
    }
    // These declared right angles never pass through sin/cos approximations.
    Ok(match (degrees / 90.0).rem_euclid(4.0) as u8 {
        0 => (0.0, 1.0),
        1 => (1.0, 0.0),
        2 => (0.0, -1.0),
        _ => (-1.0, 0.0),
    })
}

fn strict_placed(
    mut transform: Transform,
    projection: Option<EvaluatedProjection>,
) -> Result<(Transform, Affine), RenderError> {
    if let Some(projection) = projection {
        let (sin, cos) = quarter_turn(-projection.roll_degrees)?;
        let x = transform.x - projection.camera_xy[0];
        let y = transform.y - projection.camera_xy[1];
        transform.x = projection.center[0] + projection.scale * (cos * x - sin * y);
        transform.y = projection.center[1] + projection.scale * (sin * x + cos * y);
        if let Some([x, y]) = transform.anchor {
            // The anchor is a local displacement, so camera roll and zoom apply to it too.
            transform.x += projection.scale * (cos * x - sin * y) - x;
            transform.y += projection.scale * (sin * x + cos * y) - y;
        }
        transform.scale_x *= projection.scale;
        transform.scale_y *= projection.scale;
        transform.rotation_degrees -= projection.roll_degrees;
    }
    let (sin, cos) = quarter_turn(transform.rotation_degrees)?;
    let mut affine = Affine {
        a: transform.scale_x * cos,
        b: transform.scale_x * sin,
        c: -transform.scale_y * sin,
        d: transform.scale_y * cos,
        x: transform.x,
        y: transform.y,
    };
    affine.apply_anchor(transform.anchor);
    affine.raster_transform()?;
    Ok((transform, affine))
}

fn rig_placed(
    evaluated: rve_scene::EvaluatedAffine,
    path: &str,
    frame: u64,
) -> Result<(Transform, Affine), RenderError> {
    let error = || RenderError::RigGeometry {
        path: path.into(),
        frame,
    };
    let matrix = evaluated
        .matrix
        .checked(evaluated.intentional_singular)
        .map_err(|_| error())?;
    let affine = Affine {
        a: matrix.a,
        b: matrix.b,
        c: matrix.c,
        d: matrix.d,
        x: matrix.x,
        y: matrix.y,
    };
    if !evaluated.opacity.is_finite() || !(0.0..=1.0).contains(&evaluated.opacity) {
        return Err(error());
    }
    affine.raster_transform().map_err(|_| error())?;
    crate::paint::inverse(affine).map_err(|_| error())?;
    Ok((
        Transform {
            opacity: evaluated.opacity,
            ..Transform::default()
        },
        affine,
    ))
}

fn placed(
    mut transform: Transform,
    projection: Option<EvaluatedProjection>,
    path: &str,
    frame: u64,
) -> Result<(Transform, Affine), RenderError> {
    let source_singular = (transform.scale_x * transform.scale_y).abs() < f64::MIN_POSITIVE;
    if let Some(projection) = projection {
        let (sin, cos) = (-projection.roll_degrees).to_radians().sin_cos();
        // Subtract before scaling: a large common camera/object offset must cancel exactly.
        let x = transform.x - projection.camera_xy[0];
        let y = transform.y - projection.camera_xy[1];
        transform.x = projection.center[0] + projection.scale * (cos * x - sin * y);
        transform.y = projection.center[1] + projection.scale * (sin * x + cos * y);
        if let Some([x, y]) = transform.anchor {
            // Project the local pivot offset before composing the layer's linear transform.
            transform.x += projection.scale * (cos * x - sin * y) - x;
            transform.y += projection.scale * (sin * x + cos * y) - y;
        }
        transform.scale_x *= projection.scale;
        transform.scale_y *= projection.scale;
        transform.rotation_degrees -= projection.roll_degrees;
    }
    let affine =
        Affine::new(&transform).map_err(|error| camera_error(error, projection, path, frame))?;
    if projection.is_some() {
        // A valid source must not disappear because projection underflowed its determinant.
        if !source_singular && affine.determinant().abs() < f64::MIN_POSITIVE {
            return Err(RenderError::CameraGeometry {
                path: path.into(),
                frame,
            });
        }
        // Check the identical f32 inverse domain before either backend decodes or rasterizes content.
        // Singular source transforms retain the existing transparent rendering behavior.
        crate::paint::inverse(affine)
            .map_err(|error| camera_error(error, projection, path, frame))?;
    }
    Ok((transform, affine))
}

fn camera_error(
    error: RenderError,
    projection: Option<EvaluatedProjection>,
    path: &str,
    frame: u64,
) -> RenderError {
    if projection.is_some() {
        RenderError::CameraGeometry {
            path: path.into(),
            frame,
        }
    } else {
        error
    }
}
