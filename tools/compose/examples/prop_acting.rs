// A sealed envelope rises into view. The eyes move before the wrist.
#[path = "shared/courier.rs"]
mod courier;
use rve_compose::prelude::*;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a new scene path")?;
    let film = courier::courier()?;
    // Optional project-relative font. Timings are authored on a silent clock.
    let film = if let Some(font) = std::env::args().nth(2) {
        let clock = rve_compose::Audio::new(48000, 1)
            .word("Bu", 0, 14400)
            .word("mektup", 14400, 52800)
            .word("kime?", 52800, 96000);
        film.font(Font::new("sans", font, "Noto Sans"))
            .audio(clock)
            .add(Layer::rounded_rect(
                "caption-plate",
                96.,
                657.,
                348.,
                66.,
                18.,
                Color::rgba(0.02, 0.02, 0.04, 0.94),
            ))
            .add(
                Layer::text(
                    "caption",
                    "Bu mektup kime?",
                    121.,
                    666.,
                    34.,
                    Color::rgb(1., 1., 1.),
                    "sans",
                )
                .max_width(310.)
                .highlight_words(
                    0,
                    Color::hex("#ffca53"),
                    rve_compose::scene::KaraokeMode::Step,
                ),
            )
    } else {
        film
    };
    let scene = film.validated_scene()?;
    // Wrist interpolation follows an arc. Check the envelope between keys too.
    for frame in 0..scene.duration_frames {
        let tree = scene.evaluate_tree(frame).map_err(|e| format!("{e:?}"))?;
        let transform = tree
            .layers
            .iter()
            .find(|l| l.layer.id == "envelope")
            .and_then(|l| l.rig)
            .ok_or("missing envelope")?
            .source
            .matrix;
        for (x, y) in [(0., 0.), (100., 0.), (100., 82.), (0., 82.)] {
            let [u, v] = transform.point(x, y);
            if !(20.0..=520.).contains(&u) || !(20.0..=940.).contains(&v) {
                return Err(format!("envelope outside safe area at {frame}, {u}, {v}").into());
            }
        }
    }
    let mut out = std::fs::File::create_new(path)?;
    serde_json::to_writer_pretty(&mut out, &film.compile()?)?;
    Ok(())
}
