//! Compile a deterministic storyboard IR to a current scene film.
use rve_compose::prelude::*;
use rve_compose::storyboard::Storyboard;
use std::path::PathBuf;

fn main() -> Result<(), String> {
    let output = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("storyboard-scene.json"));
    let board = Storyboard::new("FLOOR 13 — storyboard demo")
        .title_card("FLOOR 13", "CONTAINMENT BREACH", 120)
        .statement("NO BROWSER. NO NODE.", "PURE RUST MOTION.", 150)
        .statement("EVERY FRAME IS CODE.", "DETERMINISTIC AND OFFLINE.", 150)
        .end_card("NO EXIT.", "FLOOR 13", 90);
    let film = board.compile(
        1920,
        1080,
        60,
        Font::new("sans", "assets/NotoSans-Regular.ttf", "Noto Sans"),
    )?;
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    film.save(&output)?;
    println!("wrote {}", output.display());
    Ok(())
}
