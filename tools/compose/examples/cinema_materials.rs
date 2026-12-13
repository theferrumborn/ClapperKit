//! Studio lighting and transmission regression for the standard export command.
use rve_compose::{prelude::*, scene::scene3d::*};
use std::io::Write;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("cinema_materials NEW_SCENE")?;
    let mut hd = false;
    let mut caustics = false;
    let mut skin = false;
    for arg in std::env::args().skip(2) {
        match arg.as_str() {
            "hd" => hd = true,
            "caustics" => caustics = true,
            "skin" => skin = true,
            _ => return Err("cinema_materials NEW_SCENE [skin] [caustics] [hd]".into()),
        }
    }
    let (width, height) = if hd { (1920, 1080) } else { (320, 180) };
    let sphere = |radius| MeshSource3d::UvSphere {
        radius,
        longitudes: 48,
        latitudes: 32,
    };
    // A matte backdrop lets the moving glass reveal refracted vertical accents.
    let mut stage = Stage::studio(width, height)
        .object(
            "floor",
            MeshSource3d::Plane { size: [30., 30.] },
            Finish::Fabric,
            [0., 0., 0.],
        )
        .object(
            "wall",
            MeshSource3d::Box {
                size: [24., 12., 0.1],
            },
            Finish::Porcelain,
            [0., 4., -3.],
        )
        .object("amber", sphere(0.8), Finish::Sapphire, [0., 0.8, 0.22])
        .object(
            "lacquer",
            sphere(0.59),
            Finish::Porcelain,
            [-1.49, 0.59, -0.04],
        )
        .object("wax", sphere(0.48), Finish::Porcelain, [1.42, 0.48, 0.04]);
    for j in -4..=4 {
        stage = stage.object(
            format!("rib-{}", j + 4),
            MeshSource3d::Box {
                size: [0.17, 5., 0.12],
            },
            Finish::Gold,
            [j as f64 * 0.85, 2.5, -2.85],
        );
    }
    let materials = &mut stage.0.materials;
    materials[0].pbr.as_mut().unwrap().bump_strength = 0.06;
    materials[1].base_rgba = [0.24, 0.33, 0.34, 1.];
    let glass = materials[2].pbr.as_mut().unwrap();
    glass.absorption_rgb = [0.05, 0.55, 1.9];
    glass.ior = 1.49;
    materials[3].base_rgba = [0.56, 0.06, 0.09, 1.];
    materials[3].pbr.as_mut().unwrap().clearcoat = 0.9;
    if caustics {
        // Use solid coverage for the shadow pass. Physical transmission remains 0.98.
        materials[2].alpha = AlphaMode3d::Opaque {};
        stage.0.objects[2].casts_shadow = true;
    }
    if skin {
        // The optional closed-volume case keeps the baseline camera and light rig.

        let m = &mut materials[4];
        m.base_rgba = [0.98, 0.87, 0.76, 1.];
        let p = m.pbr.as_mut().unwrap();
        p.roughness = 0.52;
        p.ior = 1.38;
        p.skin = Some(SkinVolume3d {
            epidermis_depth: 0.012,
            epidermis_absorption: [1.1, 2.6, 4.4],
            epidermis_scattering: [12., 16., 21.],
            dermis_absorption: [0.45, 1.5, 2.8],
            dermis_scattering: [9., 14., 19.],
            anisotropy: 0.62,
        });
    } else {
        materials[4].pbr.as_mut().unwrap().diffusion_rgb = [0.07, 0.04, 0.02];
    }
    let stage = stage
        .lens(28., None)
        .orbit([0., 0.69, 0.], 5.9, 10., [-18., 18.], 23)?;
    let scene = Film::new(width, height, 24, 24)
        .add(stage.layer("materials"))
        .validated_scene()?;
    std::fs::File::create_new(path)?.write_all(&serde_json::to_vec(&scene)?)?;
    Ok(())
}
