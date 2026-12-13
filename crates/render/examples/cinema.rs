//! Render the native viewport before layer compositing. All paths are explicit.
use rve_render::scene3d::{
    cinema::{Settings, Surface, render},
    environment::LinearLatLong,
};
use std::{io::Read, path::Path};
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take((64 << 20) + 1)
        .read_to_end(&mut data)?;
    if data.len() > 64 << 20 {
        return Err(std::io::Error::other("input exceeds 64 MiB"));
    }
    Ok(data)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [input, output, frame, samples, bounces, options @ ..] = args.as_slice() else {
        return Err("cinema SCENE NEW_PNG LOCAL_FRAME SAMPLES BOUNCES [skin=ID] [hdr=FILE] [fog=DENSITY] [exposure=VALUE] [spread=VALUE] [raw] [no-temporal] [no-caustics]".into());
    };
    let doc = rve_scene::parse_scene_bytes(&read(input.as_ref())?)?;
    doc.validate().map_err(|e| format!("{e:?}"))?;
    let [layer] = doc.layers.as_slice() else {
        return Err("expected one viewport".into());
    };
    let rve_scene::Content::Scene3d { scene } = &layer.content else {
        return Err("expected embedded scene3d".into());
    };
    let frame = frame.parse::<u64>()?;
    let duration = layer.end_frame.unwrap_or(doc.duration_frames) - layer.start_frame;
    if frame >= duration {
        return Err("frame beyond layer".into());
    }
    let state = rve_scene::scene3d_eval::sample_scene3d(
        scene,
        rve_core::FrameSample::integer(frame),
        duration,
        &Default::default(),
        "cinema",
    )?;
    let mut env = None;
    let mut settings = Settings {
        samples: samples.parse()?,
        bounces: bounces.parse()?,
        ..Default::default()
    };
    for opt in options {
        match opt.split_once('=') {
            Some(("skin", id)) => settings.surfaces.push(Surface {
                material: id.into(),
                radius: [0.022, 0.01, 0.006],
                frequency: 58.,
                strength: 0.035,
            }),
            Some(("hdr", path)) if env.is_none() => {
                env = Some(
                    LinearLatLong::from_rgbe(&read(path.as_ref())?, 128 << 20)
                        .map_err(|e| format!("{e:?}"))?,
                )
            }
            Some(("fog", v)) => settings.fog = v.parse()?,
            Some(("exposure", v)) => settings.exposure = v.parse()?,
            Some(("spread", v)) => settings.spread = v.parse()?,
            None if opt == "raw" => settings.denoise = false,
            None if opt == "no-temporal" => settings.temporal = false,
            None if opt == "no-caustics" => settings.caustics = false,
            _ => return Err(format!("invalid option {opt}").into()),
        }
    }
    settings.environment = env.as_ref();
    render(&state, &settings)?.save_png_new(output)?;
    Ok(())
}
