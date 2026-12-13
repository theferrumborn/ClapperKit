use rve_compose::{anatomy::*, fluid::Fluid, library::*, prelude::*, scene::scene3d::*};
#[test]
fn liquid_pressure_and_replay() -> Result<(), String> {
    let mut f = Fluid::tank([160., 120.], 6., [0., 240.])?;
    f.obstacle([36., 74.], 12.)?;
    f.fill([12., 10.], [8, 5], [8., 0.])?;
    let mut g = f.clone();
    let mut film = Film::new(160, 120, 30, 18);
    for l in f.bake("wave", 18, 30, Color::rgb(0., 0.5, 1.))? {
        film = film.add(l);
    }
    film.validated_scene()?;
    for _ in 0..36 {
        f.advance(1. / 30., 5)?;
        g.advance(1. / 30., 5)?;
        assert_eq!(f.positions(), g.positions());
        for &[x, y] in f.positions() {
            assert!((3.0..=157.).contains(&x) && (3.0..=117.).contains(&y));
            assert!((x - 36.).hypot(y - 74.) >= 15. - 1e-7);
        }
    }
    assert_eq!(f.positions().len(), 40);
    assert!(f.positions().iter().any(|p| p[0] > 68.));
    let mut a = Fluid::tank([20.; 3], 1., [0.; 3])?;
    a.fill([6.; 3], [3, 3, 3], [1., 0., 0.])?;
    a.fill([9., 6., 6.], [3, 3, 3], [-1., 0., 0.])?;
    a.advance(0.1, 6)?;
    assert!(a.velocities()[13][0] < 1.);
    let before = a.positions().to_vec();
    a.gravity[0] = 1e200;
    assert!(a.advance(0.1, 6).is_err());
    assert_eq!(before, a.positions());
    Ok(())
}
#[test]
fn bend_preserves_radius_and_applies_expression() -> Result<(), String> {
    let mesh = MeshSource3d::Indexed {
        vertices: [[1., 0., 0.], [0., 1., 0.], [0., 0., 0.]]
            .map(|position| Vertex3d {
                position,
                normal: [0., 0., 1.],
                color: [1.; 4],
            })
            .to_vec(),
        triangles: vec![[0, 1, 2]],
    };
    let joints = [
        JointDelta::around([0.; 3], [0., 0., 0., 1.])?,
        JointDelta::around([0.; 3], [0., 0., 1., 0.])?,
    ];
    let weights = [[(0, 0.5), (1, 0.5), (0, 0.), (0, 0.)]; 3];
    let out = deform(
        &mesh,
        &joints,
        &weights,
        &[Corrective {
            weight: 0.5,
            offsets: vec![(0, [0., 0., 0.2], [0.; 3])],
        }],
    )?;
    let MeshSource3d::Indexed { vertices, .. } = &out else {
        panic!()
    };
    for (x, y) in vertices[0].position.iter().zip([0., 1., 0.1]) {
        assert!((x - y).abs() < 1e-8)
    }
    Film::new(160, 90, 30, 2)
        .add(
            Stage::studio(160, 90)
                .object("skin", out, Finish::Fabric, [0.; 3])
                .layer("body"),
        )
        .validated_scene()?;
    Ok(())
}
#[test]
fn cast_and_set_compile() -> Result<(), String> {
    let mut stage = Stage::studio(320, 180).dusk(0.34)?;
    for (i, p) in [
        Prop::Lodge,
        Prop::Pine,
        Prop::Pine,
        Prop::Car,
        Prop::StreetLamp,
    ]
    .into_iter()
    .enumerate()
    {
        stage = stage.place(p, &format!("prop-{i}"), [i as f64 * 3. - 6., 0., 0.], 0.8)?;
    }
    assert!(stage.0.meshes.len() < stage.0.objects.len());
    let keys = walk(120., [60., 150.], 24, 1)?;
    let mut acting = ActingKey {
        frame: 0,
        jaw: 0.,
        blink: 0.,
        grip: 0.,
        smile: 0.,
    };
    let first = acting;
    acting.frame = 12;
    acting.blink = 1.;
    acting.jaw = 0.6;
    acting.grip = 1.;
    let film = dress(
        Film::new(320, 180, 30, 25).add(stage.layer("town")),
        120.,
        &keys,
        &[first, acting],
        Color::rgb(0.2, 0.41, 0.55),
        Color::rgb(0.85, 0.6, 0.4),
    )?;
    film.validated_scene()?;
    Ok(())
}

#[test]
fn fluid_mesh_has_closed_edges() -> Result<(), String> {
    let mut f = Fluid::tank([5.; 3], 0.4, [0., -9.8, 0.])?;
    f.fill([1.; 3], [4, 3, 4], [0.; 3])?;
    f.advance(0.04, 4)?;
    let mesh = f.surface(0.2)?;
    let MeshSource3d::Indexed { triangles, .. } = &mesh else {
        panic!()
    };
    let mut edges = std::collections::BTreeMap::new();
    for &[a, b, c] in triangles {
        for (x, y) in [(a, b), (b, c), (c, a)] {
            *edges.entry((x.min(y), x.max(y))).or_insert(0) += 1;
        }
    }
    assert!(edges.values().all(|&n| n == 2));
    Film::new(160, 90, 30, 1)
        .add(
            Stage::studio(160, 90)
                .object("water", mesh, Finish::Sapphire, [-1.5, -1.5, -1.5])
                .layer("stage"),
        )
        .validated_scene()?;
    Ok(())
}

#[test]
fn audio_drives_jaw_without_overwriting_blinks() -> Result<(), String> {
    let env = rve_compose::AudioEnvelope {
        fps_numerator: 30,
        fps_denominator: 1,
        duration_frames: 3,
        rms: vec![0., 0.5, 0.],
    };
    let key = ActingKey {
        frame: 0,
        blink: 0.,
        jaw: 0.,
        grip: 1.,
        smile: 0.,
    };
    let keys = dialogue(
        &env,
        &[
            key,
            ActingKey {
                frame: 2,
                blink: 1.,
                ..key
            },
        ],
        0.01,
        0.45,
    )?;
    assert_eq!(keys[1].blink, 0.5);
    assert!(keys[1].jaw > keys[2].jaw && keys[1].jaw > keys[0].jaw);
    Ok(())
}

#[test]
fn wall_surface_is_oriented_and_streamed() -> Result<(), String> {
    let mut f = Fluid::tank([4.; 3], 0.5, [0., -1., 0.])?;
    f.fill([0.25; 3], [3; 3], [0.6, 0., 0.])?;
    let mut xs = vec![];
    f.surfaces(3, 24, 0.125, |frame, mesh| {
        let MeshSource3d::Indexed {
            vertices,
            triangles,
        } = mesh
        else {
            panic!()
        };
        assert_eq!(frame as usize, xs.len());
        xs.push(
            vertices
                .iter()
                .map(|v| v.position[0])
                .fold(f64::INFINITY, f64::min),
        );
        let mut edges = std::collections::BTreeMap::new();
        for [a, b, c] in triangles {
            for (x, y) in [(a, b), (b, c), (c, a)] {
                *edges.entry((x.min(y), x.max(y))).or_insert(0) += if x < y { 1 } else { -1 };
            }
        }
        assert!(edges.values().all(|&n| n == 0));
        Ok(())
    })?;
    assert!(xs[2] > xs[0]);
    Ok(())
}
