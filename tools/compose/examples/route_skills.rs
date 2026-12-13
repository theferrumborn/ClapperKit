use rve_compose::routing::production_skills;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The brief never becomes a shell command or an instruction to run a render.
    let brief = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if brief.trim().is_empty() {
        return Err("usage: route_skills <brief>".into());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&production_skills(&brief))?
    );
    Ok(())
}
