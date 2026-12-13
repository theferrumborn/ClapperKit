use super::*;

fn import(data: &[u8]) -> VectorPath {
    import_svg_path(
        data,
        "curve",
        &SvgLimits::default(),
        &VectorLimits::default(),
    )
    .unwrap()
}

fn near(actual: [f64; 2], expected: [f64; 2]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 0.0001, "{actual:?} != {expected:?}");
    }
}

#[test]
fn viewport_ancestors_and_quadratic_degree_elevation_are_baked_once() {
    let path = import(br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 20 10"><g transform="translate(2 1)" fill-rule="evenodd"><path id="curve" transform="scale(2)" d="M1 1 Q2 3 3 1 Z"/></g></svg>"#);
    assert_eq!(path.fill_rule, FillRule::EvenOdd);
    assert_eq!(path.commands.len(), 3);
    match path.commands[0] {
        PathCommand::Move { to } => near(to, [40.0, 30.0]),
        _ => panic!("expected Move"),
    }
    match path.commands[1] {
        PathCommand::Cubic {
            control1,
            control2,
            to,
        } => {
            near(control1, [160.0 / 3.0, 170.0 / 3.0]);
            near(control2, [200.0 / 3.0, 170.0 / 3.0]);
            near(to, [80.0, 30.0]);
        }
        _ => panic!("expected elevated Cubic"),
    }
    assert_eq!(path.commands[2], PathCommand::Close {});
}

#[test]
fn inherited_even_odd_preserves_a_hole_with_replaced_paint() {
    let path = import(br#"<svg width="20" height="20" fill-rule="evenodd"><path id="curve" fill="red" fill-opacity="0.2" d="M0 0H20V20H0Z M5 5H15V15H5Z"/></svg>"#);
    let limits = VectorLimits::default();
    let compiled = path.compile(&limits).unwrap();
    assert!(compiled.contains([2.0, 10.0], &limits).unwrap());
    assert!(!compiled.contains([10.0, 10.0], &limits).unwrap());
    assert_eq!(
        path.commands
            .iter()
            .filter(|c| matches!(c, PathCommand::Close {}))
            .count(),
        2
    );
}

#[test]
fn stroke_only_path_still_retains_inherited_fill_rule_and_relative_arc_geometry() {
    let path = import(br#"<svg width="20" height="20" fill-rule="evenodd"><path id="curve" fill="none" stroke="blue" d="m2 10 a8 8 0 0 1 16 0"/></svg>"#);
    assert_eq!(path.fill_rule, FillRule::EvenOdd);
    assert!(
        path.commands
            .iter()
            .any(|c| matches!(c, PathCommand::Cubic { .. }))
    );
    near(
        match path.commands.first().unwrap() {
            PathCommand::Move { to } => *to,
            _ => panic!("move"),
        },
        [2.0, 10.0],
    );
}

#[test]
fn drawing_after_close_is_canonicalized_to_a_new_contour() {
    // SVG permits relative drawing after Z; the strict engine format requires an explicit Move.
    let path = import(
        br#"<svg width="30" height="30"><path id="curve" d="M2 2H20V20Z l5 0 l0 5"/></svg>"#,
    );
    path.validate(&VectorLimits::default()).unwrap();
    let closed = path
        .commands
        .iter()
        .position(|command| matches!(command, PathCommand::Close {}))
        .unwrap();
    assert!(matches!(
        path.commands.get(closed + 1),
        Some(PathCommand::Move { .. })
    ));
}

#[test]
fn named_path_admission_rejects_ambiguous_or_unrepresentable_sources() {
    for data in [
        br#"<svg width="20" height="20"><rect id="curve" width="10" height="10"/></svg>"#.as_slice(),
        br#"<svg width="20" height="20"><path id="curve" d="M0 0H10V10Z"/><path id="curve" d="M0 0H5V5Z"/></svg>"#,
        br#"<svg width="20" height="20"><defs><path id="curve" d="M0 0H10V10Z"/></defs></svg>"#,
        br#"<svg width="20" height="20"><defs><clipPath id="clip"><rect width="5" height="5"/></clipPath></defs><g clip-path="url(#clip)"><path id="curve" d="M0 0H10V10Z"/></g></svg>"#,
        br#"<svg width="20" height="20"><path id="other" d="M0 0H10V10Z"/></svg>"#,
        br#"<svg width="20" height="20"><path id="curve" display="none" d="M0 0H10V10Z"/></svg>"#,
        br#"<svg width="20" height="20"><path id="curve" filter="url(#effect)" d="M0 0H10V10Z"/></svg>"#,
        br#"<svg width="20" height="20"><image href="file:///etc/passwd"/><path id="curve" d="M0 0H10V10Z"/></svg>"#,
        br#"<!DOCTYPE svg [<!ENTITY bad SYSTEM "file:///etc/passwd">]><svg width="20" height="20"><path id="curve" d="M0 0H10V10Z"/></svg>"#,
    ] {
        assert!(import_svg_path(data, "curve", &SvgLimits::default(), &VectorLimits::default()).is_err(), "accepted {}", String::from_utf8_lossy(data));
    }
}

#[test]
fn byte_xml_and_converted_command_limits_apply_before_returning_geometry() {
    let data = br#"<svg width="20" height="20"><path id="curve" d="M0 0H10V10Z"/></svg>"#;
    assert!(matches!(
        import_svg_path(
            data,
            "curve",
            &SvgLimits {
                max_input_bytes: data.len() - 1,
                ..SvgLimits::default()
            },
            &VectorLimits::default()
        ),
        Err(SvgError::Limit(_))
    ));
    assert!(matches!(
        import_svg_path(
            data,
            "curve",
            &SvgLimits {
                max_nodes: 2,
                ..SvgLimits::default()
            },
            &VectorLimits::default()
        ),
        Err(SvgError::Limit(_))
    ));
    assert!(matches!(
        import_svg_path(
            data,
            "curve",
            &SvgLimits::default(),
            &VectorLimits {
                max_commands: 3,
                ..VectorLimits::default()
            }
        ),
        Err(SvgError::Limit(_))
    ));
    assert!(
        import_svg_path(
            data,
            "../curve",
            &SvgLimits::default(),
            &VectorLimits::default()
        )
        .is_err()
    );
}
