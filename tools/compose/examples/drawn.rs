//! Two independent scenes built entirely from geometry. No external asset paths.
use rve_compose::{
    Gradient, GradientStop,
    design::Pen,
    prelude::*,
    scene::scene3d::*,
    surfaces::{finish_mesh, noise, patch},
    world::Grain,
};
use std::{f64::consts::TAU, io::Write};
fn estuary() -> Result<Film, String> {
    let ink = Color::rgb(0.025, 0.105, 0.15);
    let ivory = Color::rgb(1., 0.95, 0.81);
    let gradient = |a, b| {
        Gradient::linear(
            [0., 0.],
            [0., 350.],
            vec![
                GradientStop {
                    offset: 0.,
                    color: a,
                },
                GradientStop {
                    offset: 1.,
                    color: b,
                },
            ],
        )
    };
    let mut f = Film::new(960, 540, 30, 120)
        .name("Estuary")
        .add(
            Layer::rect("sky", 0., 0., 960., 540., Color::rgb(1., 1., 1.)).gradient(gradient(
                Color::rgb(0.95, 0.36, 0.25),
                Color::rgb(1., 0.82, 0.52),
            )),
        )
        .add(Layer::circle("sun", 661., 194., 118., ivory));
    for i in 0..4 {
        let mut pen = Pen::default().start([0., 400.]);
        for j in 0..=160 {
            let x = j as f64 * 6.;
            let h = 195. + i as f64 * 42. + 65. * (x / 185. + i as f64).sin()
                - noise([x / 84., i as f64, 1.], 7) * 66.
                - noise([x / 22., i as f64, 7.], 2) * 14.;
            pen = pen.line([x, h]);
        }
        f = f.add(pen.line([960., 410.]).close().draw(
            &format!("ridge-{i}"),
            [
                Color::rgb(0.86, 0.41, 0.30),
                Color::rgb(0.59, 0.33, 0.32),
                Color::rgb(0.30, 0.27, 0.32),
                Color::rgb(0.10, 0.20, 0.26),
            ][i],
            true,
            None,
        ));
    }
    f = f.add(
        Layer::rect("water", 0., 343., 960., 197., Color::rgb(1., 1., 1.))
            .gradient(gradient(Color::rgb(0.27, 0.47, 0.49), ink)),
    );
    for i in 0..112 {
        let n = |k| noise([i as f64, k, 3.], 1234);
        let x = n(2.) * 960.;
        let y = 346. + n(3.) * 190.;
        let c = if (x - 660.).abs() < 95. {
            Color::rgba(1., 0.85, 0.51, 0.75)
        } else {
            Color::rgba(0.95, 0.87, 0.68, 0.24)
        };
        f = f.add(
            Layer::rect(
                format!("glint-{i}"),
                x,
                y,
                5. + n(4.) * 67.,
                0.7 + n(6.) * 2.,
                c,
            )
            .animate(Animation::linear(
                "x",
                [(0, x), (119, x + n(1.) * 38. - 19.)],
            )),
        );
    }
    // One hand-drawn flight silhouette, with the primary feathers cut into the path.
    let wing = Pen::default()
        .start([-45., 8.])
        .curve([-110., -75.], [-125., -42.], [-182., -127.])
        .line([-122., -97.])
        .line([-149., -133.])
        .line([-99., -101.])
        .line([-118., -136.])
        .line([-68., -96.])
        .curve([-23., -76.], [1., -66.], [31., -3.])
        .close();
    let body = Pen::default()
        .start([-93., 17.])
        .curve([-22., -24.], [14., 1.], [62., -5.])
        .curve([101., -9.], [117., -46.], [148., -39.])
        .line([168., -29.])
        .curve([119., -29.], [127., -10.], [84., 3.])
        .curve([43., 16.], [7., 38.], [-46., 20.])
        .close();
    let beak = Pen::default()
        .start([154., -37.])
        .line([216., -26.])
        .line([154., -28.])
        .close();
    for (i, (x, y, s)) in [(418., 221., 1.03), (117., 144., 0.31), (188., 65., 0.21)]
        .into_iter()
        .enumerate()
    {
        let mut parts = vec![
            (
                wing.clone().transform(|[u, v]| [0.67 * u + 34., v * 1.13]),
                ink,
            ),
            (body.clone(), ivory),
            (beak.clone(), ink),
            (wing.clone(), ivory),
        ];
        for j in 0..6 {
            let t = j as f64;
            parts.push((
                Pen::default()
                    .start([-170. + t * 12., -119. + t * 6.])
                    .curve(
                        [-144. + t * 12., -98. + t * 5.],
                        [-98. + t * 11., -78. + t * 6.],
                        [-55. + t * 9., -38. + t * 3.],
                    )
                    .line([-125. + t * 12., -79. + t * 5.])
                    .close(),
                ink,
            ));
        }
        for k in [0., 7.] {
            parts.push((
                Pen::ribbon(
                    &[[-50., 15. + k], [-130., 27. + k], [-188., 30. + k]],
                    &[4., 2.7, 0.6],
                )?,
                ink,
            ));
        }
        parts.push((
            Pen::default()
                .start([125., -35.])
                .curve([139., -47.], [153., -42.], [160., -35.])
                .close(),
            Color::rgb(0.83, 0.12, 0.07),
        ));
        for (j, (p, c)) in parts.into_iter().enumerate() {
            let id = format!("crane-{i}-{j}");
            let path = p.transform(|[u, v]| [x + s * u, y + s * v]);
            let layer = if j == 0 || (3..=9).contains(&j) {
                // Flex distal feathers more than the shoulder, keeping the root anchored.
                let target = path.clone().transform(|[a, b]| {
                    let reach = ((y - b) / (140. * s)).clamp(0., 1.);
                    [a - 22. * s * reach, b + 83. * s * reach.powf(1.3)]
                });
                let keys: Vec<_> = (0..120)
                    .step_by(3)
                    .map(|frame| {
                        let phase = TAU * (frame as f64 / 60. + 0.15 * i as f64);
                        (frame, 0.5 - 0.5 * phase.cos())
                    })
                    .collect();
                path.morph(target, &id, c, &keys)?
            } else {
                path.draw(&id, c, true, None)
            };
            f = f.add(layer.animate(Animation::linear("x", [(0, -65. * s), (119, 65. * s)])));
        }
        f = f.add(
            Layer::circle(format!("eye-{i}"), x + 146. * s, y - 34. * s, 2.1 * s, ink).animate(
                Animation::linear("x", [(0, x + 81. * s), (119, x + 211. * s)]),
            ),
        );
    }
    for i in 0..36 {
        let t = i as f64;
        let x = if i % 2 == 0 { t * 7. } else { 960. - t * 4. };
        let h = 45. + noise([t, 2., 1.], 99) * 131.;
        let dx = 34. * (t * 2.71).cos();
        let p = Pen::ribbon(
            &[
                [x, 544.],
                [x + dx * 0.35, 540. - h * 0.6],
                [x + dx, 540. - h],
            ],
            &[6., 3., 0.4],
        )?;
        f = f.add(p.draw(&format!("rush-{i}"), ink, true, None));
        if i % 3 == 0 {
            f = f.add(
                Pen::ribbon(
                    &[
                        [x + dx, 540. - h],
                        [x + dx * 1.15, 525. - h],
                        [x + dx * 1.4, 503. - h],
                    ],
                    &[4., 10., 0.5],
                )?
                .draw(&format!("reed-{i}"), ink, true, None),
            );
        }
    }
    Ok(f)
}
fn sculpture() -> Result<Film, String> {
    // Parallel cylindrical coordinates twist an elliptical ribbon into a fluted shell.
    let form = |u: f64, v: f64| {
        let a = -u * TAU;
        let twist = 1.25 * v + 0.08 * (v * TAU).sin();
        let a = a - twist;
        let r = 0.51
            + 0.55 * (v * 3.5).sin()
            + 0.12 * (v * TAU * 1.7).sin()
            + 0.05 * (12. * (a + twist)).cos();
        [
            r * a.cos(),
            v * 2.75 + 0.08 * v * v * (a * 3.).sin(),
            r * a.sin(),
        ]
    };
    let shell = finish_mesh(patch([192, 80], form)?, |[_, y, _], normal| {
        let glaze = 0.5 + 0.5 * (y * 5. + normal[0] * 0.6).sin();
        (
            [
                0.045 + 0.085 * glaze as f32,
                0.35 + 0.42 * glaze as f32,
                0.42 + 0.45 * glaze as f32,
            ],
            0.,
        )
    })?;
    let mut set = Stage::studio(960, 540)
        .pedestal("obsidian", 1.5, 0.26, Finish::Porcelain)
        .object("glaze", shell, Finish::Porcelain, [0.; 3]);
    set.0.materials.last_mut().unwrap().cull = CullMode3d::None;
    set.0.materials[0].base_rgba = [0.12, 0.18, 0.22, 1.];
    if let Some(pbr) = &mut set.0.materials[1].pbr {
        pbr.roughness = 0.29;
    }
    set.0.samples = SpatialSamples3d::Fixed4;
    for (i, t) in [0.02, 0.95, 0.983].into_iter().enumerate() {
        let band = patch([192, 3], |u, v| {
            let [x, y, z] = form(u, t + v * 0.014);
            [x * 1.036, y, z * 1.036]
        })?;
        set = set.sculpt(
            &format!("gold-{i}"),
            band,
            Finish::Gold,
            [0.; 3],
            Grain {
                frequency: 1.7,
                seed: 19,
                relief: 0.0004,
            },
        )?;
    }
    set = set.orbit([0., 1.37, 0.], 6.55, 12., [-28., 67.], 119)?;
    Ok(Film::new(960, 540, 30, 120)
        .name("Tide")
        .add(set.layer("pottery")))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, out] = args.as_slice() else {
        return Err("drawn 2d|3d NEW_SCENE".into());
    };
    let film = match mode.as_str() {
        "2d" => estuary()?,
        "3d" => sculpture()?,
        _ => return Err("expected 2d or 3d".into()),
    };
    let scene = film.validated_scene()?;
    if !scene.assets.is_empty() || !scene.fonts.is_empty() {
        return Err("unexpected dependency".into());
    }
    std::fs::File::create_new(out)?.write_all(&serde_json::to_vec(&scene)?)?;
    Ok(())
}
