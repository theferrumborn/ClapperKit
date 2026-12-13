//! Code-first 30-second fight blockout, authored entirely in Rust.
//!
//! Build: cargo run -p rve-compose --example floor13 -- out/scene.json
//! Render: rve validate out/scene.json && rve render out/scene.json --output out/video.mp4

use rve_compose::prelude::*;
use std::path::PathBuf;

fn rect(id: &str, x: f64, y: f64, w: f64, h: f64, color: &str) -> Layer {
    Layer::rect(id, x, y, w, h, Color::hex(color))
}

fn main() -> Result<(), String> {
    let output = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("scene.json"));
    let sans = Font::new("sans", "assets/NotoSans-Regular.ttf", "Noto Sans");
    let film = Film::new(1920, 1080, 60, 1800)
        .name("FLOOR 13 — code-first Rust composition")
        .background(Color::hex("#080a10"))
        .font(sans)
        // building interior
        .add(rect("wall", 0.0, 0.0, 1920.0, 1080.0, "#10131b"))
        .add(rect("ceiling", 0.0, 0.0, 1920.0, 120.0, "#181d27"))
        .add(rect("floor", 0.0, 790.0, 1920.0, 290.0, "#202530"))
        .add(rect("floor-line", 0.0, 790.0, 1920.0, 8.0, "#373e4c"))
        .add(rect("pillar-l", 120.0, 70.0, 54.0, 760.0, "#171c26"))
        .add(rect("pillar-r", 1740.0, 70.0, 54.0, 760.0, "#171c26"))
        .add(rect("crate-a", 70.0, 620.0, 180.0, 150.0, "#303746"))
        .add(rect("crate-b", 1660.0, 590.0, 190.0, 180.0, "#2b3140"))
        .add(rect("neon-underline", 1370.0, 104.0, 340.0, 5.0, "#6de8ff"))
        .add(
            Layer::text(
                "neon",
                "FLOOR 13",
                1370.0,
                58.0,
                42.0,
                Color::hex("#6de8ff"),
                "sans",
            )
            .effect(Effect::bloom(0.4, 0.2, 7.0, 0.55)),
        )
        // title card
        .title(
            "title",
            "FLOOR 13",
            610.0,
            360.0,
            110.0,
            Color::hex("#f4f1e8"),
            "sans",
            8,
            210,
        )
        .add(
            Layer::text(
                "subtitle",
                "CONTAINMENT BREACH",
                618.0,
                500.0,
                32.0,
                Color::hex("#8fdce8"),
                "sans",
            )
            .frames(8, 210)
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [(8, 0.0), (32, 1.0), (180, 1.0), (210, 0.0)],
            )),
        )
        // hero: enter, punch, shoot, kick
        .actor(
            Actor::new("hero", 430.0, 885.0)
                .walk_to(720.0, 0, 90)
                .punch(Arm::Right, 260, 36)
                .shoot(520, 30)
                .kick(Leg::Left, 760, 40),
        )
        // enemy: enter, return fire, fall
        .actor(
            Actor::new("enemy", 1500.0, 885.0)
                .style(ActorStyle {
                    body: Color::hex("#c94b4b"),
                    trim: Color::hex("#6d2028"),
                    visor: Color::hex("#ffd37e"),
                    scale: 1.0,
                })
                .walk_to(1210.0, 30, 100)
                .punch(Arm::Left, 400, 40)
                .shoot(900, 30)
                .fall(1120, 80),
        )
        // impact flashes and debris accents
        .add(
            Layer::rect(
                "screen-flash",
                0.0,
                0.0,
                1920.0,
                1080.0,
                Color::hex("#fff2c9"),
            )
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [(0, 0.0), (790, 0.0), (798, 0.35), (816, 0.0), (1800, 0.0)],
            )),
        )
        .add(
            Layer::circle("impact-1", 860.0, 690.0, 64.0, Color::hex("#ffd36b"))
                .opacity(0.0)
                .animate(Animation::linear(
                    "opacity",
                    [(0, 0.0), (780, 0.0), (790, 0.9), (830, 0.0), (1800, 0.0)],
                )),
        )
        .add(
            Layer::text(
                "caption",
                "NO EXIT.",
                80.0,
                960.0,
                38.0,
                Color::hex("#ffb76b"),
                "sans",
            )
            .frames(1200, 1800)
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [(1200, 0.0), (1250, 1.0), (1740, 1.0), (1800, 0.0)],
            )),
        )
        .add(
            Layer::text(
                "end",
                "FLOOR 13",
                675.0,
                420.0,
                92.0,
                Color::hex("#f4f1e8"),
                "sans",
            )
            .frames(1500, 1800)
            .opacity(0.0)
            .animate(Animation::linear(
                "opacity",
                [(1500, 0.0), (1580, 1.0), (1800, 1.0)],
            )),
        );
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    film.save(&output)?;
    println!("wrote {}", output.display());
    Ok(())
}
