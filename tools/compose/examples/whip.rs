// A shared date connects the close-up to the fixed information strip.
#[path = "shared/courier.rs"]
mod courier;
use rve_compose::prelude::*;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or("expected a new scene path")?;
    let font = std::env::args()
        .nth(2)
        .ok_or("expected relative font path")?;
    let date = "17 EKİM 1986";
    let ink = Color::hex("#202837");
    let ivory = Color::hex("#fff0ce");
    let letter = Film::new(540, 960, 30, 45)
        .background(Color::hex("#674135"))
        .font(Font::new("sans", font, "Noto Sans"))
        .add(Layer::rounded_rect(
            "paper", 45., 110., 450., 640., 7., ivory,
        ))
        .add(Layer::text("date", date, 90., 195., 39., ink, "sans"))
        .add(Layer::text(
            "note",
            "Beni istasyonda",
            90.,
            355.,
            36.,
            ink,
            "sans",
        ))
        .add(Layer::text("end", "bekle.", 90., 412., 36., ink, "sans"))
        .add(Layer::circle(
            "seal",
            382.,
            627.,
            51.,
            Color::hex("#a53430"),
        ));
    let shot = Film::transition(courier::courier()?, letter, Transition::WhipLeft, 10)?
        .add(Layer::rounded_rect("strip", 93., 780., 354., 76., 15., ink))
        .add(Layer::text("caption", date, 162., 797., 34., ivory, "sans"));
    let scene = shot.compile_exposed(8, 1, 4)?;
    serde_json::to_writer(std::fs::File::create_new(path)?, &scene)?;
    Ok(())
}
