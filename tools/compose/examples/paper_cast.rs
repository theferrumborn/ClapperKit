// A lateral dolly reveals a courier through a timber arcade.
#[path = "shared/courier.rs"]
mod courier;
use rve_compose::{
    library::Prop,
    prelude::*,
    scene::scene3d::MeshSource3d,
    studio::{Billboard, WorldMark},
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args_os()
        .nth(1)
        .ok_or("expected a new scene path")?;
    let mut back = Stage::studio(360, 640)
        .object(
            "deck",
            MeshSource3d::Plane { size: [30., 24.] },
            Finish::Stone,
            [0.; 3],
        )
        .place(Prop::Lodge, "inn", [0., 0., -5.], 1.2)?
        .place(Prop::StreetLamp, "lamp", [1.05, 0., -1.], 1.)?;
    for i in 0..9 {
        back = back.place(
            Prop::Pine,
            &format!("pine{i}"),
            [i as f64 - 4., 0., -7.],
            1.3 + 0.3 * (i % 3) as f64,
        )?;
    }
    // Avoid subpixel stone relief at grazing angles.
    back.0.materials[0].pbr.as_mut().unwrap().bump_strength = 0.;
    // Shallow contact patch follows the projected floor rather than the paper plane.
    back = back.object(
        "contact",
        MeshSource3d::Cylinder {
            radius_top: 0.48,
            radius_bottom: 0.48,
            height: 0.002,
            radial_segments: 48,
        },
        Finish::Stone,
        [0., 0.001, 0.],
    );
    back.0.objects.last_mut().unwrap().transform.scale[2] = 0.52;
    let patch = back.0.materials.last_mut().unwrap();
    patch.base_rgba = [0.29, 0.28, 0.32, 1.];
    patch.pbr.as_mut().unwrap().bump_strength = 0.;
    back.0.clear_rgba = [0.68, 0.46, 0.29, 1.];
    let back = back.camera_path(&[
        Shot {
            frame: 0,
            eye: [-1.7, 1.15, 4.4],
            target: [0., 1., 0.],
        },
        Shot {
            frame: 30,
            eye: [0., 1.15, 4.4],
            target: [0., 1., 0.],
        },
        Shot {
            frame: 59,
            eye: [1.7, 1.15, 4.4],
            target: [0., 1., 0.],
        },
    ])?;
    let front = Stage::studio(360, 640).object(
        "beam",
        MeshSource3d::Box {
            size: [0.24, 4., 0.25],
        },
        Finish::Walnut,
        [0., 2., 1.9],
    );
    let actor = Billboard {
        artwork: courier::courier()?,
        anchor: [211., 884.],
        units_per_pixel: 0.0026,
        path: vec![WorldMark {
            frame: 0,
            point: [0.; 3],
        }],
    };
    let film = back.paper_cast(vec![actor], Some(front))?;
    film.validated_scene()?;
    serde_json::to_writer(std::fs::File::create_new(out)?, &film.compile()?)?;
    Ok(())
}
