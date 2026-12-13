//! Deterministic, offline brief routing. Returned names refer to directories under skills/.

/// Choose the production steps for an English or Turkish brief, in reading order.
pub fn production_skills(brief: &str) -> Vec<&'static str> {
    // Lowercasing dotted I produces a combining dot. Fold it before token matching.
    let normalized = brief.to_lowercase().replace('\u{307}', "");
    let words = normalized
        .split(|c: char| !c.is_alphanumeric())
        .collect::<Vec<_>>();
    let has = |terms: &[&str]| words.iter().any(|word| terms.contains(word));
    let mut steps = vec!["rve-video-production"];
    // Route original geometry before selecting the visual discipline.
    if has(&[
        "2d",
        "2b",
        "3d",
        "3b",
        "çiz",
        "çizim",
        "sıfırdan",
        "modelleme",
        "procedural",
        "prosedürel",
        "draw",
        "modeling",
        "sdf",
        "csg",
        "nurbs",
        "bézier",
        "bezier",
        "sculpt",
        "geometri",
        "geometry",
        "karakter",
        "character",
        "architecture",
        "mimari",
        "vegetation",
        "sokak",
        "street",
        "vehicle",
        "araba",
        "şehir",
        "landscape",
    ]) {
        steps.push("rve-procedural-modeling");
    }
    let story = has(&[
        "story",
        "script",
        "screenplay",
        "drama",
        "episode",
        "series",
        "senaryo",
        "hikaye",
        "hikâye",
        "dizi",
        "bölüm",
    ]);
    if story {
        steps.push("rve-screenwriting");
    }
    if story
        || has(&[
            "storyboard",
            "shots",
            "shot",
            "plans",
            "planlar",
            "çekim",
            "sahneleme",
        ])
    {
        steps.push("rve-storyboard");
    }
    if has(&[
        "episode",
        "series",
        "continuity",
        "dizi",
        "bölüm",
        "devamlılık",
    ]) {
        steps.push("rve-character-continuity");
    }
    if has(&[
        "character",
        "face",
        "hand",
        "karakter",
        "yüz",
        "eller",
        "anatomi",
    ]) {
        steps.push("rve-character-drawing");
    }
    if has(&["watercolor", "handdrawn", "suluboya", "karakalem"]) {
        steps.push("rve-handdrawn-animation");
    }
    if has(&["3d", "3b", "pbr", "glb", "gltf", "hdri", "hybrid", "hibrit"]) {
        steps.push("rve-3d-showcase");
    }
    if has(&["typography", "tipografi", "kinetic", "kinetik"]) {
        steps.push("rve-kinetic-type");
    }
    if has(&["math", "matematik", "geometri", "manim"]) {
        steps.push("rve-math-explainer");
    }
    if has(&[
        "chart",
        "charts",
        "infographic",
        "infografik",
        "veri",
        "istatistik",
    ]) {
        steps.push("rve-data-viz");
    }
    if has(&["sfx", "foley"]) && !has(&["sessiz", "silent", "muted"]) {
        steps.push("rve-procedural-sfx");
    }
    // Routing is advisory. Review remains mandatory for every rendered output.
    steps.push("rve-frame-review");
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_combines_disciplines_without_substring_matches() {
        let steps = production_skills("SESSİZ 2D + 3B dizi, karakter, PBR, SFX");
        assert_eq!(
            steps,
            [
                "rve-video-production",
                "rve-procedural-modeling",
                "rve-screenwriting",
                "rve-storyboard",
                "rve-character-continuity",
                "rve-character-drawing",
                "rve-3d-showcase",
                "rve-frame-review"
            ]
        );
        assert_eq!(
            production_skills("history of watches"),
            ["rve-video-production", "rve-frame-review"]
        );
        for skill in production_skills("episode face watercolor 3d typography math chart sfx") {
            assert!(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../skills")
                    .join(skill)
                    .join("SKILL.md")
                    .is_file()
            );
        }
    }
}
