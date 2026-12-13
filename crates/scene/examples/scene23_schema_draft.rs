// Export the typed draft; compare and freeze it before publishing Scene23.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "{}",
        serde_json::to_string_pretty(&schemars::schema_for!(rve_scene::Scene))?
    );
    Ok(())
}
