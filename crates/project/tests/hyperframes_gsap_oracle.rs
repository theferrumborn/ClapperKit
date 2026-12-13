//! The importer's GSAP ease formulas against values recorded from GSAP itself.
//!
//! `fixtures/gsap_ease_samples.json` holds `gsap.parseEase(name)(i / 30)` for i in 0..=30,
//! produced once with Node and GSAP 3.15.1 as a development-time oracle. GSAP is not a
//! dependency of this workspace and nothing here runs JavaScript.
use rve_project::hyperframes_gsap::{GsapCurve, GsapEase, GsapMode};

fn supported() -> Vec<(&'static str, GsapEase)> {
    use GsapCurve::*;
    use GsapMode::*;
    let ease = |curve, mode| GsapEase { curve, mode };
    let mut eases = vec![("none", ease(Linear, Out))];
    for (family, curve) in [
        ("power1", Power1),
        ("power2", Power2),
        ("power3", Power3),
        ("power4", Power4),
        ("sine", Sine),
        ("circ", Circ),
        ("expo", Expo),
        ("back", Back(1.70158)),
        ("bounce", Bounce),
    ] {
        for (suffix, mode) in [("in", In), ("out", Out), ("inOut", InOut)] {
            let name: &'static str = Box::leak(format!("{family}.{suffix}").into_boxed_str());
            eases.push((name, ease(curve, mode)));
        }
    }
    eases.push(("back.out(2.5)", ease(Back(2.5), Out)));
    eases.push(("back.in(3)", ease(Back(3.0), In)));
    eases.push(("elastic.out", ease(Elastic, Out)));
    eases.push(("elastic.in", ease(Elastic, In)));
    eases.push(("elastic.inOut", ease(Elastic, InOut)));
    eases.push(("steps(5)", ease(Steps(5), Out)));
    eases
}

#[test]
fn ease_ratios_match_values_recorded_from_gsap() {
    let oracle: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/gsap_ease_samples.json")).unwrap();
    let steps = oracle["steps"].as_u64().unwrap();
    let mut failures = Vec::new();
    for (name, ease) in supported() {
        let expected = oracle["eases"][name]
            .as_array()
            .unwrap_or_else(|| panic!("no oracle for {name}"));
        let worst = expected
            .iter()
            .enumerate()
            .map(|(index, value)| {
                (ease.ratio(index as f64 / steps as f64) - value.as_f64().unwrap()).abs()
            })
            .fold(0.0, f64::max);
        if worst > 1e-9 {
            failures.push(format!("{name}: max error {worst:.3e}"));
        }
    }
    assert!(
        failures.is_empty(),
        "eases that differ from GSAP {}:\n{}",
        oracle["gsap_version"],
        failures.join("\n")
    );
}

#[test]
fn stepped_ease_changes_at_gsap_boundaries() {
    let ease = GsapEase {
        curve: GsapCurve::Steps(5),
        mode: GsapMode::Out,
    };
    // Samples immediately around GSAP 3.15.1's first and final step boundaries.
    for (point, expected) in [
        (1.0 / 6.0 - 1e-12, 0.0),
        (1.0 / 6.0, 0.2),
        (1.0 / 6.0 + 1e-12, 0.2),
        (5.0 / 6.0 - 1e-12, 0.8),
        (5.0 / 6.0, 1.0),
        (5.0 / 6.0 + 1e-12, 1.0),
    ] {
        assert!((ease.ratio(point) - expected).abs() < 1e-12);
    }
}
