//! Compare the documented input and filter budgets to the actual validator defaults.
use rve_scene::ResourceLimits;
use std::fmt::Display;

fn grouped(value: impl Display) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn mib(bytes: u64) -> String {
    assert_eq!(bytes % (1 << 20), 0, "document the exact byte count");
    format!("{} MiB", bytes >> 20)
}

#[test]
fn resource_limits_match_the_documented_defaults() {
    let limits = ResourceLimits::default();
    let guide = include_str!("../../../docs/SCENE_FORMAT.md");
    let motion = include_str!("../../../docs/MOTION_REFERENCE.md");
    let scene = include_str!("../../../docs/SCENE_REFERENCE.md");
    // Match each value to its labeled row so similar constants cannot mask drift.
    let rows = [
        ("Scene input bytes", mib(limits.max_scene_bytes)),
        (
            "Output pixels / layer count / font count",
            format!(
                "{} / {} / {}",
                grouped(limits.max_pixels),
                grouped(limits.max_layers),
                limits.max_fonts
            ),
        ),
        (
            "Per-font bytes / aggregate text UTF-8 bytes",
            format!(
                "{} / {}",
                mib(limits.max_font_bytes),
                mib(limits.max_text_bytes as u64)
            ),
        ),
        ("Layer + mask keyframes", grouped(limits.max_keyframes)),
        (
            "Coordinate magnitude",
            format!("{:e}", limits.max_abs_coordinate),
        ),
        (
            "Asset count / per-asset bytes / aggregate asset bytes",
            format!(
                "{} / {} / {}",
                limits.max_assets,
                mib(limits.max_asset_bytes),
                mib(limits.max_total_asset_bytes)
            ),
        ),
        (
            "Shared native clip visible YUV + packets + RGBA/conversion payload",
            mib(limits.max_clip_frame_bytes),
        ),
        (
            "Shared native AV1 reference-pixel payload",
            mib(limits.max_clip_reference_bytes),
        ),
        (
            "Effects per layer / total effects in scene",
            format!(
                "{} / {}",
                limits.max_effects_per_layer, limits.max_total_effects
            ),
        ),
        (
            "Peak active Gaussian work per output frame",
            format!("{} pixel-taps", grouped(limits.max_filter_work)),
        ),
    ];
    for (name, value) in rows {
        let row = format!("| {name} | {value} |");
        assert!(guide.lines().any(|line| line == row), "expected {row}");
    }
    assert!(
        motion
            .lines()
            .any(|line| line.starts_with("| Effect work per frame |")
                && line.contains(&format!(
                    "against {} per frame",
                    grouped(limits.max_filter_work)
                )))
    );
    assert!(scene.contains(&format!(
        "{} layers, {} fonts, {} assets, {} keyframes, coordinates within ±{:e}",
        grouped(limits.max_layers),
        limits.max_fonts,
        limits.max_assets,
        grouped(limits.max_keyframes),
        limits.max_abs_coordinate
    )));
    assert!(scene.contains(&format!(
        "{} effects per layer, {} per scene",
        limits.max_effects_per_layer, limits.max_total_effects
    )));
    assert!(include_str!("../../../README.md").contains(&format!(
        "current scene format is **Scene{}**",
        rve_scene::SCHEMA_VERSION
    )));
}
