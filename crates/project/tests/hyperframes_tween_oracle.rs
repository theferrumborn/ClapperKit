//! Whole-timeline values recorded from the upstream GSAP 3.15.1 runtime.
//!
//! The development-only generator is `dev/gsap-tween-oracle.mjs`.
//! Every value is read after seeking GSAP to an integer frame at the case FPS.
//! GSAP rounds interpolated values, so comparisons allow 0.00011 CSS px.

use rve_project::hyperframes_import::import_static_html;
use serde_json::Value;

fn assert_case(name: &str) {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/gsap_tween_samples.json")).unwrap();
    assert_eq!(fixture["gsap_version"], "3.15.1");
    let case = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap_or_else(|| panic!("missing GSAP oracle case {name}"));
    let script = case["script"].as_str().unwrap();
    // Use the same root-timeline defaults for the SDK fixture and the imported program.
    let defaults = case.get("defaults").map_or_else(String::new, |defaults| {
        format!(
            ",defaults:{{duration:{},ease:'{}'}}",
            defaults["duration"],
            defaults["ease"].as_str().unwrap()
        )
    });
    let fps = &case["fps"];
    let numerator = fps["numerator"].as_u64().unwrap() as u32;
    let denominator = fps["denominator"].as_u64().unwrap() as u32;
    // Each decimal scene duration maps to exactly 90 frames at its fixture FPS.
    let duration = match (numerator, denominator) {
        (24, 1) => "3.75",
        (30_000, 1001) => "3.003",
        (30, 1) => "3",
        _ => panic!("unsupported fixture FPS"),
    };
    let html = format!(
        r#"<!doctype html><html><head><style>.card {{ background-color:#ff0000; }}</style></head>
        <body><div id="root" data-composition-id="demo" data-width="320" data-height="180"
            data-start="0" data-duration="{duration}"
            style="position:relative;width:320px;height:180px;background-color:#000000;overflow:hidden">
            <div id="a" class="clip card" data-start="0" data-duration="{duration}"
                style="position:absolute;left:10px;top:10px;width:20px;height:20px"></div>
            <script>const tl = gsap.timeline({{paused:true{defaults}}});
            {script} window.__timelines['demo'] = tl;</script>
        </div></body></html>"#
    );
    let scene = import_static_html(&html, numerator, denominator)
        .unwrap_or_else(|error| panic!("GSAP case {name} was rejected: {error}"));
    scene.validate().unwrap();
    let layer = scene.layers.iter().find(|layer| layer.id == "a").unwrap();
    let tolerance = fixture["tolerance"].as_f64().unwrap();
    let expected = case["values"].as_array().unwrap();
    assert_eq!(expected.len(), scene.duration_frames as usize);
    for (frame, value) in expected.iter().enumerate() {
        // CSS supplies the initial left position while GSAP animates its local x offset.
        let actual = layer.evaluated_transform(frame as u64).x;
        let target = value.as_f64().unwrap() + 10.0;
        assert!(
            (actual - target).abs() <= tolerance,
            "{name}: frame {frame}, GSAP {target:.9}, imported {actual:.9}, difference {:.9}",
            (actual - target).abs()
        );
    }
}

#[test]
fn existing_gsap_tweens_match_the_upstream_trajectory() {
    for name in [
        "inherited_duration_and_ease",
        "from_deferred",
        "from_to_after_prior",
        "power_out_deferred",
        "power_out_24fps",
        "fractional_frame_rate",
        "repeat_yoyo",
        "repeat_no_yoyo",
        "label_relative",
    ] {
        assert_case(name);
    }
}

// These acceptance cases are enabled as their parser and evaluator features land.
#[test]
fn gsap_delay_matches_upstream() {
    for name in ["delay", "delayed_recent_end"] {
        assert_case(name);
    }
}

#[test]
fn gsap_repeat_delay_matches_upstream() {
    for name in ["repeat_delay_yoyo", "repeat_delay_recent_end"] {
        assert_case(name);
    }
}

#[test]
fn gsap_expo_matches_upstream() {
    for name in ["expo_in", "expo_out", "expo_in_out"] {
        assert_case(name);
    }
}

#[test]
fn gsap_steps_matches_upstream() {
    for name in ["steps_one", "steps_five"] {
        assert_case(name);
    }
}

#[test]
fn gsap_elastic_in_out_matches_upstream() {
    for name in ["elastic_in", "elastic_in_out"] {
        assert_case(name);
    }
}

#[test]
fn gsap_nested_relative_matches_upstream() {
    for name in [
        "nested_relative",
        "nested_scoped_labels",
        "nested_recent_start_delay",
    ] {
        assert_case(name);
    }
}

#[test]
fn gsap_constant_position_matches_upstream() {
    assert_case("constant_position_expression");
}
