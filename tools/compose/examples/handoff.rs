// Midnight mail. One envelope and two local grip points.
use rve_compose::{
    design::Pen,
    dynamics::BodyKey,
    library::{ActingKey, HeldItem, LookKey, Performance},
    prelude::*,
};
fn station() -> Result<Film, String> {
    let mut film = Film::new(1080, 1920, 30, 72).background(Color::hex("#152D41"));
    // Author separate editable paths. Let Compose decide which can share paint.
    let mut props = Vec::new();
    let mut bar = |id: &str, x: f64, y: f64, w: f64, h: f64, tint: &str| {
        let pen = Pen::default()
            .start([x, y])
            .line([x + w, y])
            .line([x + w, y + h])
            .line([x, y + h])
            .close();
        props.push(pen.draw(id, Color::hex(tint), true, None));
    };
    bar("roof", 0., 0., 1080., 257., "#122235");
    bar("glow", 0., 210., 1080., 22., "#ffc674");
    bar("glass", 0., 270., 1080., 1070., "#395771");
    for i in 0..13 {
        let x = i as f64 * 88.;
        let top = 730. - ((i * 137) % 301) as f64;
        bar(&format!("tower{i}"), x, top, 88., 1100. - top, "#283E56");
        for j in 0..4 {
            bar(
                &format!("light{i}_{j}"),
                x + 14.,
                top + 20. + j as f64 * 48.,
                24.,
                17.,
                if (i + j) % 3 == 0 {
                    "#ffbd6c"
                } else {
                    "#486686"
                },
            );
        }
    }
    bar("rail", 0., 1030., 1080., 25., "#132239");
    for i in 0..4 {
        bar(
            &format!("post{i}"),
            i as f64 * 350.,
            245.,
            26.,
            1100.,
            "#182839",
        );
    }
    bar("sill", 0., 1290., 1080., 43., "#0e1e33");
    bar("tiles", 0., 1333., 1080., 600., "#526174");
    for (i, y) in [1370., 1440., 1550., 1720., 1910.].into_iter().enumerate() {
        bar(&format!("joint{i}"), 0., y, 1080., 4., "#33485d");
    }
    for layer in props {
        film = film.add(layer);
    }
    film = film.batch_static()?;
    for (i, x) in [274., 806.].into_iter().enumerate() {
        film = film.add(
            Layer::circle(
                format!("shadow{i}"),
                x,
                1650.,
                211.,
                Color::rgba(0., 0., 0., 0.29),
            )
            .scale(1., 0.23),
        );
    }
    let mut ticks = Pen::default();
    for i in 0..12 {
        let (s, c) = (std::f64::consts::TAU * i as f64 / 12.).sin_cos();
        let pt = |r: f64, w: f64| [540. + r * s + w * c, 328. - r * c + w * s];
        ticks = ticks
            .start(pt(89., -3.))
            .line(pt(101., -3.))
            .line(pt(101., 3.))
            .line(pt(89., 3.))
            .close();
    }
    Ok(film
        .add(Layer::circle(
            "clock",
            540.,
            328.,
            123.,
            Color::hex("#122235"),
        ))
        .add(Layer::circle(
            "dial",
            540.,
            328.,
            108.,
            Color::hex("#ffde98"),
        ))
        .add(Layer::rounded_rect(
            "minute",
            534.,
            238.,
            12.,
            96.,
            6.,
            Color::hex("#492638"),
        ))
        .add(
            Pen::default()
                .start([545., 330.])
                .line([531., 336.])
                .line([494., 270.])
                .close()
                .draw("hour", Color::hex("#492638"), true, None),
        )
        .add(ticks.draw("ticks", Color::hex("#492638"), true, None)))
}
fn player(giving: bool) -> Result<Film, String> {
    let side = if giving { 1. } else { -1. };
    let x = 540. - 266. * side;
    let frames = [0, 12, 29, 36, 40, 60, 71];
    let poses = frames.map(|frame| {
        let palm = match (giving, frame) {
            (true, 0 | 12) | (false, 60 | 71) => [x + side * 138., 924.],
            (false, 0 | 12) | (true, 60 | 71) => [x + side * 200., 1065.],
            _ => [540. - side * 102., 850.],
        };
        let free = [x - side * 164., 1075.];
        BodyKey {
            frame,
            pelvis: [x, 1080.],
            wrists: if giving { [free, palm] } else { [palm, free] },
            ankles: [[x - 70., 1635.], [x + 70., 1635.]],
            head_degrees: side * if frame < 29 { 3. } else { -6. },
        }
    });
    let acting = frames.map(|frame| ActingKey {
        frame,
        grip: if (frame < 36) == giving { 1. } else { 0.1 },
        smile: if frame > 40 && !giving { 0.95 } else { 0. },
        jaw: 0.,
        blink: 0.,
    });
    let look = frames.map(|frame| LookKey {
        frame,
        gaze: [side, if (12..=40).contains(&frame) { 1. } else { 0. }],
        brows: if frame > 40 { [0.7, 0.1] } else { [0., 0.] },
    });
    let paper = vec![
        Layer::rounded_rect("letter", 0., 0., 228., 142., 7., Color::hex("#ffe9bf")),
        Pen::default()
            .start([0., 0.])
            .line([114., 90.])
            .line([228., 0.])
            .close()
            .draw("fold", Color::hex("#e8ad65"), true, None),
        Layer::circle("wax", 114., 83., 22., Color::hex("#a72c3c")),
        Layer::circle("stamp", 114., 83., 15., Color::hex("#7e2035")),
    ];
    let film = Performance {
        look: &look,
        hair: Color::hex(if giving { "#251625" } else { "#773725" }),
        item: Some(HeldItem {
            arm: if giving { Arm::Right } else { Arm::Left },
            handle: [114. - side * 102., 80.],
            degrees: &[0.; 7],
            layers: paper,
        }),
    }
    .perform(
        if giving {
            station()?
        } else {
            Film::new(1080, 1920, 30, 72)
        },
        1180.,
        &poses,
        &acting,
        Color::hex(if giving { "#265355" } else { "#b34134" }),
        Color::hex(if giving { "#c67b52" } else { "#f0ae79" }),
    )?;
    if giving {
        return Ok(film);
    }
    // Local paths keep the second silhouette distinct while reusing the same acting tracks.
    let curls = Pen::default()
        .start([-96., 23.])
        .curve([-144., -32.], [-115., -116.], [-58., -105.])
        .curve([-18., -158.], [64., -124.], [76., -92.])
        .curve([142., -84.], [119., -10.], [108., 23.])
        .curve([136., 64.], [94., 102.], [72., 87.])
        .curve([102., 32.], [82., -18.], [29., -61.])
        .curve([-8., -39.], [-68., -57.], [-96., 23.])
        .close();
    let scarf = Pen::default()
        .start([-101., -38.])
        .curve([-58., -7.], [21., -4.], [91., -43.])
        .line([73., 13.])
        .line([6., 48.])
        .line([-10., 178.])
        .line([-52., 168.])
        .line([-32., 39.])
        .close();
    film.redraw(curls.draw("fringe", Color::hex("#743228"), true, None))?
        .redraw(scarf.draw("lapel", Color::hex("#f1ac39"), true, None))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a new scene path")?;
    let film = player(true)?.handoff(player(false)?, 36)?;
    let scene = film.validated_scene()?;
    // Verify every component on both sides of the transfer.
    for frame in 0..72 {
        let tree = scene.evaluate_tree(frame).unwrap();
        for (i, prefix) in ["", "receiver-"].iter().enumerate() {
            for id in ["letter", "fold", "wax", "stamp"] {
                if tree
                    .layers
                    .iter()
                    .any(|v| v.layer.id == format!("{prefix}{id}"))
                    != (i == usize::from(frame >= 36))
                {
                    return Err(format!("wrong owner at {frame}").into());
                }
            }
        }
    }
    serde_json::to_writer(std::fs::File::create_new(path)?, &film.compile()?)?;
    Ok(())
}
