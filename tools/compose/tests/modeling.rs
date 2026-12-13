use rve_compose::{
    design::*, prelude::*, scene::scene3d::MeshSource3d as Mesh, surfaces::*, world::*,
};
#[test]
fn shared_graph_bakes_closed_mesh_and_holed_path() -> Result<(), String> {
    let nodes = [
        Node::Ball { radius: 1. },
        Node::Box {
            half: [0.25, 0.25, 1.2],
            round: 0.04,
        },
        Node::Subtract { left: 0, right: 1 },
    ];
    let json = serde_json::to_string(&nodes).unwrap();
    let f = graph(&serde_json::from_str::<Vec<Node>>(&json).unwrap())?;
    assert!(f.sample([0.; 3])? > 0. && f.sample([0.9, 0., 0.])? < 0.);
    assert!(
        graph(&[Node::Translate {
            input: 0,
            offset: [0.; 3]
        }])
        .is_err()
    );
    assert!(f.mesh([-0.9; 3], [0.9; 3], [12; 3]).is_err());
    let mesh = f.mesh([-1.3; 3], [1.3; 3], [21; 3])?;
    assert_eq!(mesh, f.mesh([-1.3; 3], [1.3; 3], [21; 3])?);
    let Mesh::Indexed { triangles, .. } = &mesh else {
        panic!()
    };
    let mut edges = std::collections::BTreeMap::new();
    for &[a, b, c] in triangles {
        for (x, y) in [(a, b), (b, c), (c, a)] {
            let entry = edges.entry((x.min(y), x.max(y))).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += if x < y { 1 } else { -1 };
        }
    }
    assert!(edges.values().all(|&n| n == (2, 0)));
    let path = f
        .section([-1.3; 2], [1.3; 2], 0., [40, 40])?
        .transform(|[x, y]| [80. + x * 30., 45. + y * 30.]);
    let film = Film::new(160, 90, 30, 4)
        .add(
            Stage::studio(160, 90)
                .object("profile", mesh, Finish::Gold, [0.; 3])
                .layer("stage"),
        )
        .add(path.draw("cut", Color::rgb(1., 0., 0.), true, None));
    let scene = film.validated_scene()?;
    assert!(scene.assets.is_empty());
    let rve_scene::Content::Vector { shape } = &scene.layers[1].content else {
        panic!()
    };
    let rve_scene::vector::VectorSource::Inline { path } = &shape.source else {
        panic!()
    };
    assert_eq!(
        path.commands
            .iter()
            .filter(|p| matches!(p, rve_scene::vector::PathCommand::Close {}))
            .count(),
        2
    );
    Ok(())
}
#[test]
fn rational_arc_and_loop_boundary() -> Result<(), String> {
    // The middle control weight gives an exact circular quadrant.
    let net = [0., 1.].map(|y| {
        vec![
            [1., y, 0., 1.],
            [1., y, 1., 0.5_f64.sqrt()],
            [0., y, 1., 1.],
        ]
    });
    let knots: [&[f64]; 2] = [&[0., 0., 0., 1., 1., 1.], &[0., 0., 1., 1.]];
    let mesh = nurbs(&net, [2, 1], knots, [10, 3])?;
    let Mesh::Indexed { vertices, .. } = &mesh else {
        panic!()
    };
    for v in vertices {
        assert!((v.position[0].hypot(v.position[2]) - 1.).abs() < 1e-10);
    }
    let plane = bezier(
        std::array::from_fn(|j| std::array::from_fn(|i| [i as f64, j as f64, 0.])),
        [1, 1],
    )?;
    let Mesh::Indexed {
        vertices,
        triangles,
    } = subdivide(plane, 1)?
    else {
        panic!()
    };
    assert_eq!(triangles.len(), 8);
    assert_eq!(vertices.len(), 9);
    assert_eq!(vertices[0].position, [0.375, 0.375, 0.]);
    assert!(nurbs(&net, [9, 1], knots, [4, 4]).is_err());
    Ok(())
}
#[test]
fn editable_world_without_files() -> Result<(), String> {
    let house = facade(3, 4, 17)?;
    let tree = sapling(12, 8)?;
    assert_eq!(tree, sapling(12, 8)?);
    let robe = fabric(
        &[[0., 0.47, 0.34], [0.7, 0.31, 0.22], [1., 0.26, 0.23]],
        9,
        0.05,
    )?;
    let body = skeleton(
        &[
            ([0., 0., 0.], [0., 1., 0.], 0.23, 0.32),
            ([0., 1.1, 0.], [0., 1.32, 0.], 0.23, 0.18),
        ],
        0.09,
    )?
    .mesh([-0.5, -0.45, -0.5], [0.5, 1.7, 0.5], [14, 24, 14])?;
    let mut a = Assembly::default();
    a.append(&house, [0.; 3], [-1., 1., 1.], 0.)?;
    let stage = Stage::studio(320, 180)
        .object("building", a.build()?, Finish::Porcelain, [-4., 0., 0.])
        .object("tree", tree, Finish::Porcelain, [4., 0., 0.])
        .object("body", body, Finish::Porcelain, [0.; 3])
        .sculpt(
            "robe",
            robe,
            Finish::Fabric,
            [0.; 3],
            Grain {
                frequency: 0.8,
                seed: 12,
                relief: 0.001,
            },
        )?;
    Film::new(320, 180, 30, 3)
        .add(stage.layer("world"))
        .validated_scene()?;
    Ok(())
}
#[test]
fn outline_and_invalid_inputs() -> Result<(), String> {
    let f = Field::extrude(vec![[-1., -1.], [1., -1.], [0., 1.]], 0.3)?;
    assert!(f.sample([0.; 3])? < 0.);
    assert!(f.sample([0., 0., 0.5])? > 0.);
    assert!(
        Field::custom(|_| f64::NAN)
            .mesh([-1.; 3], [1.; 3], [3; 3])
            .is_err()
    );
    assert!(Pen::ribbon(&[[0., 0.], [0., 0.]], &[1., 2.]).is_err());
    assert!(patch([usize::MAX, 1], |_, _| [0.; 3]).is_err());
    assert!(facade(usize::MAX, 1, 0).is_err());
    Ok(())
}

#[test]
fn morph_preserves_topology_and_rejects_bad_keys() -> Result<(), String> {
    let p = Pen::default()
        .start([0., 0.])
        .line([10., 0.])
        .line([5., 10.])
        .close();
    let q = p.clone().transform(|[x, y]| [x + 5., y + 2.]);
    let c = Color::rgb(1., 0.5, 0.);
    assert!(
        p.clone()
            .morph(Pen::default(), "shape", c, &[(0, 0.)])
            .is_err()
    );
    assert!(
        p.clone()
            .morph(q.clone(), "shape", c, &[(0, 0.), (0, 1.)])
            .is_err()
    );
    Film::new(64, 64, 30, 16)
        .add(p.morph(q, "shape", c, &[(0, 0.), (15, 1.)])?)
        .validated_scene()?;
    Ok(())
}
