//! Courier automaton. +Y up, sole origin, visor facing +Z. Invented proportions:
//! helmet 1.5 times torso width, lamp stalk about 38% of helmet height.
//! Enamel shells over dark rubber boots. Feet, sprung waist and antenna
//! follow separate sections. Keep the boot gap and asymmetric satchel visible.
use rve_compose::{
    prelude::*,
    scene::scene3d::MeshSource3d,
    studio::{JumpRoute, PlatformStop, WorldMark},
};
use std::io::Write;

type V = [f64; 3];
const DARK: V = [0.065, 0.095, 0.20];
const GOLD: V = [1., 0.62, 0.08];
const ICE: V = [0.88, 0.98, 1.];
const MINT: V = [0.03, 0.93, 0.81];
fn piece(stage: Stage, id: &str, p: V, size: V, tint: V, round: bool) -> Stage {
    let shape = if round {
        MeshSource3d::UvSphere {
            radius: 0.5,
            longitudes: 24,
            latitudes: 16,
        }
    } else {
        MeshSource3d::Box { size: [1.; 3] }
    };
    let mut s = stage.object(id, shape, Finish::Porcelain, p);
    s.0.objects.last_mut().unwrap().transform.scale = size;
    let mat = s.0.materials.last_mut().unwrap();
    mat.base_rgba = [tint[0] as f32, tint[1] as f32, tint[2] as f32, 1.];
    mat.pbr.as_mut().unwrap().roughness = if tint == DARK { 0.64 } else { 0.32 };
    s
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args().nth(1).ok_or("sky_steps NEW_SCENE")?;
    let stop = |frame, takeoff, point| PlatformStop {
        arrival: WorldMark { frame, point },
        takeoff,
        half_xz: [0.96, 0.95],
    };
    let pads = [
        stop(0, 15, [-2.4, 0., 0.]),
        stop(36, 51, [0., 0.45, -1.]),
        stop(72, 89, [2.45, 0.16, -0.35]),
    ];
    let route = JumpRoute::plan(&pads, [0.34, 0.26], 1.05, 12)?;
    let mut stage = Stage::studio(1080, 1920).lens(44., None);
    stage.0.clear_rgba = [0.11, 0.14, 0.32, 1.];
    stage.0.ambient_rgb = [0.32, 0.36, 0.48];
    use rve_compose::scene::scene3d::{Shadow3d, ShadowFilter3d, SpatialSamples3d};
    stage.0.samples = SpatialSamples3d::Fixed4;
    // Keep enamel highlights below the display ceiling.
    for light in &mut stage.0.lights {
        light.intensity *= 0.66;
    }
    stage.0.lights[0].shadow = Shadow3d::Orthographic {
        origin: [6., 8., 8.],
        origin_translation_tracks: vec![],
        vertical_span: 10.,
        near: 0.1,
        far: 24.,
        resolution: 1024,
        bias_ndc: 0.001,
        filter: ShadowFilter3d::Pcf3x3,
    };
    // A distant amber moon and stars for depth during the pan.
    stage = piece(
        stage,
        "moon",
        [-2.7, 2.9, -14.],
        [2.15; 3],
        [1., 0.76, 0.45],
        true,
    );
    for i in 0..36 {
        let x = -12. + ((i * 47) % 113) as f64 * 0.16;
        let y = -2. + ((i * 29) % 73) as f64 * 0.1;
        stage = piece(
            stage,
            &format!("star{i}"),
            [x, y, -16.],
            [0.045 + 0.022 * (i % 3) as f64; 3],
            ICE,
            false,
        );
    }
    for (i, pad) in pads.iter().enumerate() {
        let [x, y, z] = pad.arrival.point;
        let tint = [MINT, [1., 0.26, 0.33], GOLD][i];
        for (part, dy, w, h, c) in [
            ("cap", -0.09, 1.92, 0.18, tint),
            ("lip", -0.24, 1.84, 0.12, DARK),
            ("stripe", -0.33, 1.68, 0.06, ICE),
            ("tower", -3.36, 1.58, 6., [0.23, 0.28, 0.54]),
        ] {
            stage = piece(
                stage,
                &format!("p{i}{part}"),
                [x, y + dy, z],
                [w, h, w - 0.02],
                c,
                false,
            );
        }
        // Flush landing lamps rise on the same contact frame, not at the apex.
        if i > 0 {
            let f = route.landings[i - 1];
            let path = [
                (0, 0.086),
                (f - 1, 0.086),
                (f, 0.18),
                (f + 3, 0.32),
                (f + 9, 0.086),
            ]
            .map(|(frame, dy)| WorldMark {
                frame,
                point: [0., dy, 0.],
            });
            for j in 0..4 {
                let id = format!("lamp{i}_{j}");
                stage = piece(
                    stage,
                    &id,
                    [
                        x + if j % 2 == 0 { -0.77 } else { 0.77 },
                        y,
                        z + if j < 2 { -0.77 } else { 0.77 },
                    ],
                    [0.1, 0.17, 0.1],
                    ICE,
                    true,
                )
                .travel(&[&id], &path)?;
            }
        }
    }
    // Distant skyline adds parallax without billboard assets.
    for j in 0..17 {
        let h = 2. + ((j * 17) % 11) as f64 * 0.35;
        stage = piece(
            stage,
            &format!("spire{j}"),
            [j as f64 * 1.2 - 10., -6. + h / 2., -6. - (j % 3) as f64],
            [1., h, 1.],
            [0.18, 0.22, 0.44],
            false,
        );
    }
    let mut body = route.feet.clone();
    for f in pads[..2].iter().map(|p| p.takeoff) {
        let root = route.feet.iter().find(|m| m.frame == f).unwrap();
        for (frame, dy) in [(f - 5, 0.), (f - 2, -0.12)] {
            let mut point = root.point;
            point[1] += dy;
            body.push(WorldMark { frame, point });
        }
    }
    for f in route.landings {
        let root = route.feet.iter().find(|m| m.frame == f).unwrap();
        for (frame, dy) in [(f + 2, -0.11), (f + 6, 0.)] {
            let mut point = root.point;
            point[1] += dy;
            body.push(WorldMark { frame, point });
        }
    }
    body.sort_by_key(|m| m.frame);
    // Telescope between boot and shell. The two end faces track their
    // neighbours through the same linear intervals, including landings.
    let mut shins = body.clone();
    let mut lengths = Vec::new();
    for m in &mut shins {
        let i = route.feet.partition_point(|p| p.frame <= m.frame);
        let floor = route.feet[i - 1].point[1];
        let length = 0.218 + m.point[1] - floor;
        lengths.push(rve_compose::scene::Keyframe {
            frame: m.frame.into(),
            value: length,
            easing: rve_compose::scene::Easing::Linear,
        });
        m.point[1] = floor + 0.161 + length / 2.;
    }
    for (id, p, size, tint, round) in [
        ("shell", [0., 0.62, 0.], [0.62, 0.48, 0.48], GOLD, false),
        ("badge", [0., 0.63, 0.261], [0.22, 0.13, 0.04], DARK, false),
        (
            "badgeLight",
            [0., 0.63, 0.292],
            [0.13, 0.045, 0.02],
            MINT,
            false,
        ),
        ("helmet", [0., 1.19, 0.], [0.93, 0.65, 0.60], ICE, false),
        ("visor", [0., 1.19, 0.347], [0.84, 0.52, 0.09], DARK, false),
        ("stalk", [-0.19, 1.642, 0.], [0.04, 0.25, 0.04], DARK, false),
        ("beacon", [-0.19, 1.843, 0.], [0.15; 3], GOLD, true),
        (
            "satchel",
            [-0.16, 0.6, -0.38],
            [0.35, 0.44, 0.27],
            [0.95, 0.18, 0.19],
            false,
        ),
    ] {
        stage = piece(stage, id, p, size, tint, round).travel(&[id], &body)?;
    }
    for (side, s) in [("left", -1.), ("right", 1.)] {
        let mut arm = body.clone();
        for m in &mut arm {
            for pair in pads.windows(2) {
                let start = pair[0].takeoff;
                let end = pair[1].arrival.frame;
                if (start..end).contains(&m.frame) {
                    let lift = (std::f64::consts::PI * f64::from(m.frame - start)
                        / f64::from(end - start))
                    .sin();
                    m.point[0] += s * 0.18 * lift;
                    m.point[1] += 0.095 * lift;
                    m.point[2] += 0.08 * s * lift;
                }
            }
        }
        for (part, p, size, tint, round, path) in [
            (
                "boot",
                [s * 0.19, 0.08, 0.035],
                [0.29, 0.16, 0.43],
                DARK,
                false,
                &route.feet,
            ),
            (
                "leg",
                [s * 0.19, 0., 0.],
                [0.14, 0.218, 0.16],
                ICE,
                false,
                &shins,
            ),
            (
                "glove",
                [s * 0.43, 0.58, 0.],
                [0.22, 0.37, 0.26],
                ICE,
                true,
                &arm,
            ),
            (
                "ear",
                [s * 0.536, 1.18, 0.],
                [0.14, 0.35, 0.33],
                GOLD,
                true,
                &body,
            ),
            (
                "eye",
                [s * 0.142 + 0.04, 1.19, 0.423],
                [0.075, 0.17, 0.06],
                MINT,
                true,
                &body,
            ),
        ] {
            let id = format!("{side}{part}");
            stage = piece(stage, &id, p, size, tint, round).travel(&[&id], path)?;
            if part == "leg" {
                use rve_compose::scene::scene3d::{Axis3d, AxisTrack3d};
                stage
                    .0
                    .objects
                    .last_mut()
                    .unwrap()
                    .animations
                    .scale
                    .push(AxisTrack3d {
                        axis: Axis3d::Y,
                        keyframes: lengths.clone(),
                    });
            }
        }
    }
    stage = stage.follow(&route.camera, [2.74, 4.5, 9.3], [0.44, 0.86, 0.])?;
    let film = Film::new(1080, 1920, 30, 90).add(stage.layer("courier"));
    let scene = film.compile()?;
    std::fs::File::create_new(out)?.write_all(&serde_json::to_vec(&scene)?)?;
    Ok(())
}
