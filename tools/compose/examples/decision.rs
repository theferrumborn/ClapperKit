// The same sealed note can go to either apartment. Render both outcomes on fresh clocks.
use rve_compose::{design::Pen, prelude::*};

fn landing(destination: Option<f64>) -> Film {
    let mut shot = Film::new(540, 960, 30, 60).background(Color::hex("#dbc69a"));
    let brass = Color::hex("#e9b659");
    let dark = Color::hex("#221c27");
    for (number, x, tone) in [
        ("17", 28., Color::hex("#873e43")),
        ("18", 284., Color::hex("#17464a")),
    ] {
        let rect = |part: &str, dx, y, w, h, c| {
            Layer::rect(format!("door-{number}-{part}"), x + dx, y, w, h, c)
        };
        shot = shot
            .add(rect("frame", -8., 214., 244., 580., dark))
            .add(rect("wood", 0., 222., 228., 572., tone))
            .add(rect(
                "inset",
                16.,
                251.,
                196.,
                205.,
                Color::rgba(0., 0., 0., 0.22),
            ))
            .add(rect(
                "panel",
                16.,
                539.,
                196.,
                220.,
                Color::rgba(0., 0., 0., 0.22),
            ))
            .add(Layer::text(
                format!("n-{number}"),
                number,
                x + 73.,
                305.,
                68.,
                brass,
                "sans",
            ))
            .add(rect("plate", 40., 472., 148., 32., brass))
            .add(rect("slot", 46., 477., 136., 21., dark))
            .add(Layer::circle(
                format!("knob-{number}"),
                x + 198.,
                522.,
                11.,
                brass,
            ));
    }
    shot = shot.add(Layer::rect(
        "floor",
        0.,
        794.,
        540.,
        166.,
        Color::hex("#43333a"),
    ));
    // All three shapes follow one path and shrink around the centre of the mail slot.
    let target = destination.unwrap_or(270.);
    let scale = if destination.is_some() { 0.18 } else { 1. };
    let flight = |l: Layer| {
        l.animate(Animation::linear(
            "x",
            [(0, 270.), (12, 270.), (38, target), (59, target)],
        ))
        .animate(Animation::linear(
            "y",
            [
                (0, 782.),
                (12, 782.),
                (38, if destination.is_some() { 488. } else { 782. }),
                (59, if destination.is_some() { 488. } else { 782. }),
            ],
        ))
        .animate(Animation::linear(
            "scale_y",
            [(0, 1.), (30, 1.), (45, scale)],
        ))
        .animate(Animation::linear(
            "opacity",
            [
                (0, 1.),
                (45, 1.),
                (52, if destination.is_some() { 0. } else { 1. }),
            ],
        ))
    };
    let paper = Pen::default()
        .start([-62., -39.])
        .line([62., -39.])
        .line([62., 39.])
        .line([-62., 39.])
        .close();
    let flap = Pen::default()
        .start([-62., -39.])
        .line([62., -39.])
        .line([0., 6.])
        .close();
    shot.add(flight(paper.draw(
        "paper",
        Color::hex("#ffedc1"),
        true,
        None,
    )))
    .add(flight(flap.draw("flap", Color::hex("#d7b574"), true, None)))
    .add(flight(Layer::circle(
        "wax",
        0.,
        0.,
        11.,
        Color::hex("#a53330"),
    )))
    .font(Font::new("sans", "font.ttf", "Noto Sans"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a new scene path beside font.ttf")?;
    let film = landing(None).choice_reel(
        [landing(Some(142.)), landing(Some(398.))],
        ["17 numara", "18 numara"],
        "Mektup hangi kapıya?",
        Font::new("sans", "font.ttf", "Noto Sans"),
        2,
    )?;
    film.validated_scene()?;
    serde_json::to_writer_pretty(std::fs::File::create_new(path)?, &film.compile()?)?;
    Ok(())
}
