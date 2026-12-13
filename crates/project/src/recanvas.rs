//! Re-canvas a scene for another aspect ratio by nesting the original root as one composition.
//!
//! Nothing inside the original is rescaled: its layers, camera and rig move into a composition
//! at the old size, and a single instance layer places that surface on the new canvas.
use crate::{ProjectError, validate};
use rve_scene::{Composition, Scene};

/// Delivery canvases by name. Safe areas are not listed: platforms change them without notice.
pub const PLATFORM_PRESETS: &[(&str, u32, u32)] = &[
    ("landscape-16x9", 1920, 1080),
    ("portrait-9x16", 1080, 1920),
    ("square-1x1", 1080, 1080),
    ("portrait-4x5", 1080, 1350),
    ("landscape-4k", 3840, 2160),
];

const WRAPPED_ID: &str = "recanvas-root";

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

/// Return a scene of `width` x `height` showing the original scaled to fit (or to cover).
pub fn recanvas(
    scene: &Scene,
    width: u32,
    height: u32,
    cover: bool,
) -> Result<Scene, ProjectError> {
    if width == 0 || height == 0 {
        return Err(invalid("canvas width and height must be positive"));
    }
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err(invalid("managed-authoring scenes cannot be re-canvased"));
    }
    if scene
        .output
        .as_ref()
        .is_some_and(|output| output.pixel_canvas.is_some())
    {
        return Err(invalid("strict pixel-canvas scenes cannot be re-canvased"));
    }
    // These bind to the root audio clock, which a nested composition does not have.
    if scene
        .layers
        .iter()
        .any(|layer| layer.karaoke.is_some() || layer.audio_driver.is_some())
    {
        return Err(invalid(
            "root layers with karaoke or an audio driver cannot be re-canvased",
        ));
    }
    if scene
        .compositions
        .iter()
        .any(|composition| composition.id == WRAPPED_ID)
    {
        return Err(invalid(
            "scene was already re-canvased; start from the original",
        ));
    }
    let (sx, sy) = (
        f64::from(width) / f64::from(scene.width),
        f64::from(height) / f64::from(scene.height),
    );
    let scale = if cover { sx.max(sy) } else { sx.min(sy) };
    // Nested compositions were introduced in v5. Keep older input documents editable.
    let mut out = if scene.schema_version < 5 {
        rve_scene::migrate_to_v5(scene)
            .map_err(|errors| invalid(&format!("recanvas migration failed: {errors:?}")))?
    } else {
        scene.clone()
    };
    out.compositions.push(Composition {
        id: WRAPPED_ID.into(),
        width: scene.width,
        height: scene.height,
        duration_frames: scene.duration_frames,
        seed: scene.seed,
        background: scene.background,
        font_scope: out.font_scope.take(),
        layers: std::mem::take(&mut out.layers),
        camera: out.camera.take(),
        rig: out.rig.take(),
        pixel_canvas: None,
    });
    // Preserve backdrop-dependent layer blending inside the source surface. Outside its
    // bounds a translucent canvas has clear padding, so its alpha is never applied twice.
    if scene.background[3] < 1.0 {
        out.background = [0.0; 4];
    }
    out.width = width;
    out.height = height;
    // Layer transforms pivot at the top-left origin, so centring is a plain offset.
    out.layers = vec![serde_json::from_value(serde_json::json!({
        "id": WRAPPED_ID,
        "content": {"type": "composition", "composition": WRAPPED_ID},
        "color": [1.0, 1.0, 1.0, 1.0],
        "end_frame": null,
        "transform": {
            "x": (f64::from(width) - f64::from(scene.width) * scale) / 2.0,
            "y": (f64::from(height) - f64::from(scene.height) * scale) / 2.0,
            "scale_x": scale,
            "scale_y": scale,
            "rotation_degrees": 0.0,
            "opacity": 1.0,
        },
    }))?];
    validate(&out)?;
    Ok(out)
}
