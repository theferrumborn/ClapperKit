//! GSAP subset coverage of the static HyperFrames importer: every admitted feature is
//! checked on the frame grid, and every remaining rejection names its feature.

use rve_project::hyperframes_import::import_static_html;
use rve_scene::{Easing, Property, Scene};

/// 320x180, 2 s at 30 fps; boxes a, b, c in document order at left 10/40/70, top 10.
/// Classes need a stylesheet rule, so `.card` carries the fill.
fn import(script: &str) -> Result<Scene, String> {
    let layer = |id: &str, left: u32| {
        format!(
            "<div id=\"{id}\" class=\"clip card\" data-start=\"0\" data-duration=\"2\" style=\"position:absolute;left:{left}px;top:10px;width:20px;height:20px\"></div>"
        )
    };
    let html = format!(
        "<!doctype html><html><head><style>.card {{ background-color:#ff0000; }}</style></head><body>\
        <div id=\"root\" data-composition-id=\"demo\" data-width=\"320\" data-height=\"180\" data-start=\"0\" data-duration=\"2\" \
        style=\"position:relative;width:320px;height:180px;background-color:#000000;overflow:hidden\">{}{}{}\
        <script>{script}</script></div></body></html>",
        layer("a", 10),
        layer("b", 40),
        layer("c", 70)
    );
    let scene = import_static_html(&html, 30, 1)?;
    scene.validate().map_err(|errors| format!("{errors:?}"))?;
    Ok(scene)
}

fn timeline(calls: &str) -> String {
    format!("const tl = gsap.timeline({{paused:true}}); {calls} window.__timelines['demo'] = tl;")
}

fn track<'a>(scene: &'a Scene, id: &str, property: Property) -> &'a rve_scene::Track {
    let layer = scene
        .layers
        .iter()
        .find(|layer| layer.id == id)
        .unwrap_or_else(|| panic!("missing layer {id}"));
    layer
        .animations
        .iter()
        .find(|track| track.property == property)
        .unwrap_or_else(|| panic!("missing {property:?} track on {id}"))
}

fn at(scene: &Scene, id: &str, property: Property, frame: u64) -> f64 {
    track(scene, id, property).evaluate(frame)
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

fn rejected(script: &str, needle: &str) {
    let error = import(script).expect_err("script must be rejected");
    assert!(error.contains(needle), "{error:?} does not name {needle:?}");
}

#[test]
fn sampled_eases_match_gsap_formulas_on_the_frame_grid() {
    let scene = import(&timeline(
        "tl.to('#a', {x:100, duration:1, ease:'power3.out'}, 0)\
        .to('#b', {x:100, duration:1, ease:'sine.inOut'}, 0)\
        .to('#c', {x:100, duration:1, ease:'circ.in'}, 0)\
        .to('#a', {y:100, duration:1, ease:'power4.in'}, 0)\
        .to('#b', {y:100, duration:1, ease:'bounce.in'}, 0);",
    ))
    .unwrap();
    close(at(&scene, "a", Property::X, 0), 10.0);
    close(at(&scene, "a", Property::X, 15), 10.0 + 93.75);
    close(at(&scene, "a", Property::X, 30), 110.0);
    close(at(&scene, "a", Property::X, 59), 110.0);
    close(
        at(&scene, "b", Property::X, 7),
        40.0 + 100.0 * (1.0 - (7.0 / 15.0 * std::f64::consts::FRAC_PI_2).cos()) / 2.0,
    );
    close(at(&scene, "b", Property::X, 15), 90.0);
    close(at(&scene, "b", Property::X, 30), 140.0);
    close(
        at(&scene, "c", Property::X, 18),
        70.0 + 100.0 * (1.0 - (1.0f64 - 0.36).sqrt()),
    );
    close(at(&scene, "a", Property::Y, 15), 10.0 + 100.0 / 32.0);
    // bounce.in(0.5) = 1 - bounce.out(0.5) = 1 - (7.5625 * (0.5 - 1.5/2.75)^2 + 0.75).
    close(
        at(&scene, "b", Property::Y, 15),
        10.0 + 100.0 * (0.25 - 7.5625 * (0.5f64 - 1.5 / 2.75).powi(2)),
    );
    assert_eq!(track(&scene, "a", Property::X).keyframes.len(), 31);
}

#[test]
fn cubic_and_native_eases_stay_compact() {
    let scene = import(&timeline(
        "tl.to('#a', {x:100, duration:1, ease:'back.out(1.7)'}, 0)\
        .to('#b', {x:100, duration:1, ease:'back.inOut'}, 0)\
        .to('#c', {x:100, duration:1, ease:'elastic.out(1, 0.3)'}, 0)\
        .to('#c', {y:100, duration:1, ease:'bounce.out'}, 0)\
        .to('#a', {y:90, duration:0.5, ease:'power2.inOut'}, 0);",
    ))
    .unwrap();
    // back.out(p) = 1 + (p-1)^2 * ((c+1)(p-1) + c)
    let back_out = |p: f64, c: f64| 1.0 + (p - 1.0).powi(2) * ((c + 1.0) * (p - 1.0) + c);
    assert_eq!(track(&scene, "a", Property::X).keyframes.len(), 2);
    for frame in [1, 6, 15, 24, 29] {
        close(
            at(&scene, "a", Property::X, frame),
            10.0 + 100.0 * back_out(frame as f64 / 30.0, 1.7),
        );
    }
    assert!(
        at(&scene, "a", Property::X, 20) > 110.0,
        "back.out overshoots"
    );
    // inOut = in(2p)/2 below the midpoint; in(q) = 1 - out(1-q).
    assert_eq!(track(&scene, "b", Property::X).keyframes.len(), 3);
    close(
        at(&scene, "b", Property::X, 6),
        40.0 + 100.0 * (1.0 - back_out(1.0 - 0.4, 1.70158)) / 2.0,
    );
    close(at(&scene, "b", Property::X, 15), 90.0);
    close(
        at(&scene, "b", Property::X, 24),
        40.0 + 100.0 * (0.5 + back_out(0.6, 1.70158) / 2.0),
    );
    assert_eq!(
        track(&scene, "c", Property::X).keyframes[0].easing,
        Easing::Elastic
    );
    assert_eq!(
        track(&scene, "c", Property::Y).keyframes[0].easing,
        Easing::Bounce
    );
    close(
        at(&scene, "c", Property::Y, 15),
        10.0 + 100.0 * (7.5625 * (0.5f64 - 1.5 / 2.75).powi(2) + 0.75),
    );
    // An odd 15-frame span has no integral midpoint, so power2.inOut is sampled instead of rejected.
    assert_eq!(track(&scene, "a", Property::Y).keyframes.len(), 16);
    close(
        at(&scene, "a", Property::Y, 6),
        10.0 + 90.0 * (0.8f64).powi(3) / 2.0,
    );
    close(at(&scene, "a", Property::Y, 15), 100.0);
}

#[test]
fn from_holds_its_start_values_before_the_tween() {
    let scene = import(&timeline(
        "tl.from('#a', {x:-50, autoAlpha:0, duration:1, ease:'none'}, 0.5);",
    ))
    .unwrap();
    for (frame, x, opacity) in [
        (0, -40.0, 0.0),
        (15, -40.0, 0.0),
        (30, -15.0, 0.5),
        (45, 10.0, 1.0),
        (59, 10.0, 1.0),
    ] {
        close(at(&scene, "a", Property::X, frame), x);
        close(at(&scene, "a", Property::Opacity, frame), opacity);
    }
}

#[test]
fn set_and_deferred_starts_step_on_their_frame() {
    let scene = import(&timeline(
        "tl.set('#a', {opacity:0}, 0.5).to('#a', {opacity:1, duration:0.5, ease:'none'}, 1)\
        .fromTo('#b', {x:20}, {x:40, duration:0.5, ease:'none', immediateRender:false}, 1)\
        .set('#c', {x:5}, 0).to('#c', {x:35, duration:1, ease:'none'}, 0.5);",
    ))
    .unwrap();
    for (frame, opacity) in [
        (0, 1.0),
        (14, 1.0),
        (15, 0.0),
        (30, 0.0),
        (36, 0.4),
        (45, 1.0),
    ] {
        close(at(&scene, "a", Property::Opacity, frame), opacity);
    }
    // The deferred fromTo leaves the CSS position in place until its first frame.
    for (frame, x) in [(0, 40.0), (29, 40.0), (30, 60.0), (45, 80.0)] {
        close(at(&scene, "b", Property::X, frame), x);
    }
    for (frame, x) in [(0, 75.0), (15, 75.0), (30, 90.0), (45, 105.0)] {
        close(at(&scene, "c", Property::X, frame), x);
    }
}

#[test]
fn relative_positions_follow_the_preceding_tween() {
    let scene = import(&timeline(
        "tl.to('#a', {x:30, duration:1, ease:'none'}, 0.5)\
        .to('#b', {x:30, duration:1, ease:'none'}, '<')\
        .to('#c', {x:30, duration:0.5, ease:'none'}, '>-0.5')\
        .to('#a', {y:30, duration:0.2, ease:'none'}, '<+=0.5')\
        .to('#b', {y:30, duration:0.2, ease:'none'}, '>')\
        .addLabel('out', '+=0.1').to('#c', {y:30, duration:0.1, ease:'none'}, 'out-=0.3');",
    ))
    .unwrap();
    let span = |id: &str, property| {
        let keys = &track(&scene, id, property).keyframes;
        (keys[0].frame, keys[keys.len() - 1].frame)
    };
    assert_eq!(span("a", Property::X), (15, 45));
    assert_eq!(span("b", Property::X), (15, 45));
    assert_eq!(span("c", Property::X), (30, 45));
    assert_eq!(span("a", Property::Y), (45, 51));
    assert_eq!(span("b", Property::Y), (51, 57));
    // The label sits 0.1 s after the timeline end (frame 60); the tween starts 0.3 s before it.
    assert_eq!(span("c", Property::Y), (51, 54));
    rejected(
        &timeline("tl.to('#a', {x:1}, '<');"),
        "requires a preceding tween",
    );
    rejected(
        &timeline("tl.to('#a', {x:1}, 0).to('#b', {x:1}, '<50%');"),
        "unsupported GSAP position",
    );
}

#[test]
fn stagger_offsets_targets_in_gsap_order() {
    let scene = import(&timeline("tl.from('.card', {opacity:0, duration:0.5, ease:'none', stagger:0.1}, 0)\
        .to('#c, #a', {x:30, duration:0.5, ease:'none', stagger:{each:0.2}}, '>')\
        .to(['#c', '#a', '#b'], {y:30, duration:0.2, ease:'none', stagger:{each:0.1, from:'end'}}, '>');")).unwrap();
    let span = |id: &str, property| {
        let keys = &track(&scene, id, property).keyframes;
        (keys[0].frame, keys[keys.len() - 1].frame)
    };
    assert_eq!(
        [
            span("a", Property::Opacity),
            span("b", Property::Opacity),
            span("c", Property::Opacity)
        ],
        [(0, 15), (3, 18), (6, 21)]
    );
    // Immediate rendering hides the later targets from the first frame.
    close(at(&scene, "c", Property::Opacity, 0), 0.0);
    close(at(&scene, "c", Property::Opacity, 21), 1.0);
    // '>' is the end of the whole stagger (frame 21); a selector list is ordered by the document, not by the selector.
    assert_eq!(
        [span("a", Property::X), span("c", Property::X)],
        [(21, 36), (27, 42)]
    );
    // from:'end' delays the last array entry least: b, then a, then c.
    assert_eq!(
        [
            span("b", Property::Y),
            span("a", Property::Y),
            span("c", Property::Y)
        ],
        [(42, 48), (45, 51), (48, 54)]
    );
    rejected(
        &timeline("tl.to('.card', {x:1, stagger:{amount:1}}, 0);"),
        "stagger option amount",
    );
    rejected(
        &timeline("tl.to('.card', {x:1, stagger:{each:0.1, from:'center'}}, 0);"),
        "stagger from center",
    );
    rejected(
        &timeline("tl.to('.card', {x:1, stagger:-0.1}, 0);"),
        "negative GSAP stagger",
    );
    rejected(&timeline("tl.to('.missing', {x:1}, 0);"), ".missing");
    rejected(
        &timeline("tl.to('#a .card', {x:1}, 0);"),
        "GSAP target must be",
    );
}

#[test]
fn repeat_and_yoyo_are_unrolled_per_frame() {
    let scene = import(&timeline(
        "tl.to('#a', {x:60, duration:0.5, ease:'none', repeat:3, yoyo:true}, 0)\
        .to('#b', {x:60, duration:0.5, ease:'power2.in', repeat:1}, 0)\
        .to('#c', {x:30, duration:0.5, ease:'none'}, '>');",
    ))
    .unwrap();
    for (frame, x) in [
        (0, 10.0),
        (5, 30.0),
        (15, 70.0),
        (20, 50.0),
        (30, 10.0),
        (45, 70.0),
        (60, 10.0),
    ] {
        close(at(&scene, "a", Property::X, frame), x);
    }
    // Without yoyo the boundary frame shows the finished iteration and the next frame restarts.
    for (frame, ratio) in [
        (14, (14.0f64 / 15.0).powi(3)),
        (15, 1.0),
        (16, (1.0f64 / 15.0).powi(3)),
        (30, 1.0),
    ] {
        close(at(&scene, "b", Property::X, frame), 40.0 + 60.0 * ratio);
    }
    // '>' includes the repeats of the preceding tween.
    assert_eq!(track(&scene, "c", Property::X).keyframes[0].frame, 30);
    rejected(
        &timeline("tl.to('#a', {x:1, repeat:-1}, 0);"),
        "GSAP repeat must be an integer",
    );
    rejected(
        &timeline("tl.to('#a', {x:1, repeat:1, repeatDelay:-0.5}, 0);"),
        "negative GSAP repeatDelay",
    );
}

#[test]
fn gsap_defaults_and_dot_registration_are_applied() {
    let scene = import("const tl = gsap.timeline({paused:true}); tl.to('#a', {x:30}); window.__timelines.demo = tl;").unwrap();
    let keys = &track(&scene, "a", Property::X).keyframes;
    assert_eq!((keys[0].frame, keys[1].frame, keys.len()), (0, 15, 2));
    // power1.out: 1 - (1-p)^2
    close(at(&scene, "a", Property::X, 6), 10.0 + 30.0 * (1.0 - 0.36));
    let scene = import(
        "window.__timelines = window.__timelines || {};\
        const tl = gsap.timeline({paused:true, defaults:{duration:1, ease:'none'}});\
        tl.to('#a', {x:30}).to('#b', {x:30, duration:0.5, ease:'power1.in'});\
        window.__timelines.demo = tl;",
    )
    .unwrap();
    close(at(&scene, "a", Property::X, 15), 25.0);
    let keys = &track(&scene, "b", Property::X).keyframes;
    assert_eq!((keys[0].frame, keys[1].frame), (30, 45));
    close(at(&scene, "b", Property::X, 36), 40.0 + 30.0 * 0.16);
}

#[test]
fn nested_timeline_reuse_and_ambiguous_mutation_are_rejected() {
    // A child is consumed by add so its instance cannot acquire a second parent.
    rejected(
        &timeline(
            "const child=gsap.timeline(); child.to('#a',{x:1,duration:0.1}); tl.add(child,0).add(child,0.2);",
        ),
        "previously declared unused child",
    );
    rejected(
        &timeline(
            "const child=gsap.timeline(); child.to('#a',{x:1,duration:0.1}); tl.add(child,0); const child=gsap.timeline();",
        ),
        "duplicate GSAP declaration",
    );
    rejected(
        &timeline(
            "const child=gsap.timeline(); child.to('#a',{x:1,duration:0.1}); tl.add(child,0); child.to('#a',{x:2,duration:0.1});",
        ),
        "expected",
    );
    rejected(
        &timeline("const child=gsap.timeline(); child.add(child,0);"),
        "previously declared unused child",
    );
    rejected(
        &timeline("const child=gsap.timeline(); child.to('#a',{x:1,duration:0.1});"),
        "must be attached exactly once",
    );
    rejected(
        &timeline(
            "const child=gsap.timeline({paused:true}); child.to('#a',{x:1,duration:0.1}); tl.add(child,0);",
        ),
        "paused GSAP child",
    );
}

#[test]
fn remaining_rejections_name_the_feature() {
    for (calls, needle) in [
        (
            "tl.to('#a', {x:1, ease:'steps(0)'}, 0);",
            "unsupported GSAP ease steps(0)",
        ),
        (
            "tl.to('#a', {x:1, ease:'steps(4097)'}, 0);",
            "unsupported GSAP ease steps(4097)",
        ),
        (
            "tl.to('#a', {x:1, ease:'elastic.out(1.5, 0.3)'}, 0);",
            "unsupported GSAP ease",
        ),
        (
            "tl.to('#a', {opacity:0, ease:'back.out'}, 0);",
            "overshooting GSAP ease on opacity",
        ),
        (
            "tl.to('#a', {scale:2}, 0);",
            "unsupported GSAP property scale",
        ),
        (
            "tl.to('#a', {rotation:90}, 0);",
            "unsupported GSAP property rotation",
        ),
        ("tl.to('#a', {x:1, delay:-1}, 0);", "negative GSAP delay"),
        (
            "tl.to('#a', {x:'+=10'}, 0);",
            "expected finite numeric literal",
        ),
        (
            "tl.set('#a', {x:1, duration:1}, 0);",
            "unsupported GSAP property duration",
        ),
        ("tl.add(other, 0);", "previously declared unused child"),
        ("tl.to('#a', {x:1, duration:0.01}, 0);", "align exactly"),
        (
            "tl.to('#a', {x:10, duration:1}, 0).to('#a', {x:20, duration:1}, 0.5);",
            "overlapping GSAP properties",
        ),
        (
            "tl.to('#a', {x:10, duration:0.5}, 0).fromTo('#a', {x:0}, {x:20, duration:0.5}, 1);",
            "requires immediateRender:false",
        ),
        (
            "tl.to('#a', {x:10, duration:0.5}, 0).set('#a', {x:0}, 0.5);",
            "discontinuous GSAP values on one frame",
        ),
        (
            "tl.to('#a', {x:10, duration:3}, 0);",
            "must stay within its layer interval",
        ),
    ] {
        rejected(&timeline(calls), needle);
    }
    rejected(
        "const tl = gsap.timeline(); window.__timelines['demo'] = tl;",
        "unsupported GSAP syntax",
    );
    rejected(
        "const tl = gsap.timeline({paused:true, repeat:2}); window.__timelines['demo'] = tl;",
        "GSAP timeline option repeat",
    );
}
