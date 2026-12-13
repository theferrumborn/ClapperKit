//! Compile an editable node list into a native cross section or surface.
use rve_compose::{
    design::{Node, graph},
    prelude::*,
};
use std::{
    fs::File,
    io::{Read, Write},
};
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    extent: f64,
    cells: usize,
    section_z: f64,
    nodes: Vec<Node>,
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [input, mode, output] = args.as_slice() else {
        return Err("geometry RECIPE 2d|3d NEW_SCENE".into());
    };
    let mut data = vec![];
    File::open(input)?.take(1048577).read_to_end(&mut data)?;
    if data.len() > 1048576 {
        return Err("recipe exceeds one MiB".into());
    }
    let Recipe {
        extent: e,
        cells,
        section_z,
        nodes,
    } = serde_json::from_slice(&data)?;
    if !(1e-5..=1e5).contains(&e) || !(2..=512).contains(&cells) {
        return Err("invalid extent or grid".into());
    }
    let f = graph(&nodes)?;
    let layer = match mode.as_str() {
        "2d" => f
            .section([-e; 2], [e; 2], section_z, [(cells * 4).min(256); 2])?
            .transform(|[x, y]| [480. + x * 240. / e, 270. - y * 240. / e])
            .draw("section", Color::rgb(0.94, 0.69, 0.31), true, None),
        "3d" => {
            // Normalize the sampled object for the studio lens without changing its proportions.
            let mesh = f.mesh([-e; 3], [e; 3], [cells; 3])?;
            let mut a = rve_compose::world::Assembly::default();
            a.append(&mesh, [0.; 3], [1.45 / e; 3], 0.)?;
            Stage::studio(960, 540)
                .object("carving", a.build()?, Finish::Gold, [0.; 3])
                .orbit([0.; 3], 5.5, 15., [-36., 36.], 89)?
                .layer("studio")
        }
        _ => return Err("expected 2d or 3d".into()),
    };
    let scene = Film::new(960, 540, 30, 90)
        .background(Color::rgb(0.035, 0.08, 0.13))
        .add(layer)
        .validated_scene()?;
    let bytes = serde_json::to_vec(&scene)?;
    File::create_new(output)?.write_all(&bytes)?;
    Ok(())
}
