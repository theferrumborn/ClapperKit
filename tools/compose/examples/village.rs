//! Small reusable lighting and instancing study with a wet ground plane.
use rve_compose::{library::Prop, prelude::*, scene::scene3d::MeshSource3d};
use std::io::Write;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = std::env::args_os().nth(1).ok_or("village NEW_SCENE")?;
    let mut set = Stage::studio(960, 540)
        .dusk(0.32)?
        .object(
            "paving",
            MeshSource3d::Plane { size: [28., 28.] },
            Finish::Porcelain,
            [0., 0., 0.],
        )
        .place(Prop::Lodge, "inn", [-1.1, 0., -1.], 1.)?
        .place(Prop::StreetLamp, "lamp", [0.84, 0., 0.85], 0.87)?
        .place(Prop::Car, "car", [2.25, 0., 1.35], 0.72)?;
    for (i, x) in [-4.1, -3.1, 0.9, 2.2, 3.65, 4.6].into_iter().enumerate() {
        set = set.place(
            Prop::Pine,
            &format!("pine-{i}"),
            [x, 0., -3. - (i % 2) as f64],
            1. + 0.19 * (i % 3) as f64,
        )?;
    }
    set = set.orbit([0., 1.34, 0.], 9., 9., [-16., 18.], 89)?;
    let scene = Film::new(960, 540, 30, 90)
        .add(set.layer("street"))
        .validated_scene()?;
    let bytes = serde_json::to_vec_pretty(&scene)?;
    std::fs::File::create_new(output)?.write_all(&bytes)?;
    Ok(())
}
