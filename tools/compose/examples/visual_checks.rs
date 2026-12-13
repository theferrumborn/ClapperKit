use rve_compose::{Actor, AudioEnvelope, Color, Film, Font, Layer, Transition};

// Small scenes make transform centers and mask directions visible.
fn main() -> Result<(), String> {
    let dir = std::env::args().nth(1).ok_or("output directory required")?;
    Film::new(320, 360, 30, 30)
        .actor(Actor::new("actor", 160.0, 320.0))
        .save(format!("{dir}/actor.json"))?;
    Film::new(320, 180, 30, 30)
        .font(Font::new("sans", "font.ttf", "Noto Sans"))
        .title(
            "title",
            "Title",
            30.0,
            40.0,
            36.0,
            Color::hex("#ffffff"),
            "sans",
            0,
            29,
        )
        .save(format!("{dir}/title.json"))?;
    let envelope = AudioEnvelope {
        fps_numerator: 30,
        fps_denominator: 1,
        duration_frames: 30,
        rms: (0..30).map(|i| f64::from(i) / 29.0).collect(),
    };
    Film::new(320, 180, 30, 30)
        .add(
            Layer::rect("pulse", 100.0, 50.0, 40.0, 40.0, Color::hex("#ffad20"))
                .animate(envelope.scale_track(1.0, 2.0)),
        )
        .save(format!("{dir}/pulse.json"))?;
    Film::new(320, 180, 30, 30)
        .light_leak("leak", [100.0, 80.0], 60.0, 0, 29, Color::hex("#ff5522"))
        .save(format!("{dir}/leak.json"))?;
    for (name, transition) in [
        ("zoom", Transition::Zoom),
        ("zoomout", Transition::ZoomOut),
        ("wipeleft", Transition::WipeLeft),
        ("wiperight", Transition::WipeRight),
        ("wipeup", Transition::WipeUp),
        ("wipedown", Transition::WipeDown),
    ] {
        let film = |color| {
            Film::new(320, 180, 30, 30)
                .background(Color::hex(color))
                .add(Layer::rect(
                    "marker",
                    145.0,
                    75.0,
                    30.0,
                    30.0,
                    Color::hex("#ffffff"),
                ))
        };
        Film::transition(film("#b83131"), film("#244aab"), transition, 20)?
            .save(format!("{dir}/{name}.json"))?;
    }
    Ok(())
}
