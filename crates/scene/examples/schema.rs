// Select a supported frozen scene contract or export the current default schema.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let version = std::env::args()
        .nth(1)
        .map(|value| value.parse::<u32>())
        .transpose()?
        .unwrap_or(rve_scene::SCHEMA_VERSION);
    println!(
        "{}",
        serde_json::to_string_pretty(&rve_scene::schema_json_for_version(version)?)?
    );
    Ok(())
}
