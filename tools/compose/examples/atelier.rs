//! Generate a portable animated product study without a script runtime.
use rve_compose::{prelude::*, scene::scene3d::MeshSource3d};

fn main() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("usage: atelier OUTPUT.json")?;
    let stage = Stage::studio(960, 540)
        .pedestal("plinth", 1.55, 0.28, Finish::Stone)
        .object(
            "vessel",
            MeshSource3d::Revolve {
                profile: vec![
                    [0.01, 0.],
                    [0.58, 0.],
                    [0.72, 0.36],
                    [0.78, 0.9],
                    [0.64, 1.22],
                    [0.3, 1.55],
                    [0.28, 1.9],
                    [0.23, 1.9],
                    [0.24, 1.55],
                    [0.58, 1.20],
                    [0.68, 0.9],
                    [0.54, 0.12],
                    [0.01, 0.12],
                ],
                radial_segments: 64,
            },
            Finish::Porcelain,
            [0.; 3],
        )
        .object(
            "collar",
            MeshSource3d::Torus {
                major_radius: 0.306,
                minor_radius: 0.018,
                major_segments: 64,
                minor_segments: 12,
            },
            Finish::Gold,
            [0., 1.6, 0.],
        )
        .lens(32., None)
        .orbit([0., 0.8, 0.], 5.8, 16., [-40., 55.], 149)?;
    let film = Film::new(960, 540, 30, 150)
        .name("Atelier")
        .add(stage.layer("product"));
    // The example refuses replacement and validates before creating the destination.
    let scene = film.validated_scene()?;
    let bytes = serde_json::to_vec(&scene).map_err(|e| e.to_string())?;
    use std::io::Write;
    std::fs::File::create_new(path)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|e| e.to_string())
}
