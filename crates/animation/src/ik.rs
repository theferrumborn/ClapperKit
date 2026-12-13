//! Analytical 2-bone Inverse Kinematics (IK) solver for 2D character rigs and articulated arms.

use crate::AnimationError;

/// Exact 2-bone IK pose in degrees and world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TwoBoneIkSolution {
    /// World-space angle of the upper bone from +X in degrees.
    pub shoulder_degrees: f64,
    /// Relative bend angle of the lower bone at the elbow in degrees.
    pub elbow_degrees: f64,
    /// Solved world-space elbow/knee joint position `[x, y]`.
    pub joint: [f64; 2],
    /// Solved world-space end-effector position `[x, y]` (equals `target` when reachable).
    pub effector: [f64; 2],
    /// True when the requested target lay outside `[|l1 - l2|, l1 + l2]` and was clamped.
    pub clamped: bool,
}

/// Analytically solve a 2-bone IK chain using the law of cosines.
///
/// `bend_sign >= 0.0` bends counter-clockwise (+Y), `< 0.0` bends clockwise (-Y).
pub fn solve_two_bone_ik(
    root: [f64; 2],
    target: [f64; 2],
    upper_len: f64,
    lower_len: f64,
    bend_sign: f64,
) -> Result<TwoBoneIkSolution, AnimationError> {
    if !root.iter().all(|v| v.is_finite()) || !target.iter().all(|v| v.is_finite()) {
        return Err(AnimationError::Invalid(
            "IK root and target must be finite".into(),
        ));
    }
    if !upper_len.is_finite() || upper_len <= 0.0 || !lower_len.is_finite() || lower_len <= 0.0 {
        return Err(AnimationError::Invalid(
            "IK bone lengths must be positive and finite".into(),
        ));
    }

    let dx = target[0] - root[0];
    let dy = target[1] - root[1];
    let raw_dist = (dx * dx + dy * dy).sqrt();
    let min_reach = (upper_len - lower_len).abs() + 1e-6;
    let max_reach = (upper_len + lower_len) - 1e-6;
    let clamped = raw_dist < min_reach || raw_dist > max_reach;
    let d = raw_dist.clamp(min_reach, max_reach);

    let base_angle = if raw_dist > 1e-12 { dy.atan2(dx) } else { 0.0 };
    let cos_a = ((upper_len * upper_len + d * d - lower_len * lower_len) / (2.0 * upper_len * d))
        .clamp(-1.0, 1.0);
    let cos_b = ((upper_len * upper_len + lower_len * lower_len - d * d)
        / (2.0 * upper_len * lower_len))
        .clamp(-1.0, 1.0);

    let sign = if bend_sign >= 0.0 { 1.0 } else { -1.0 };
    let shoulder = base_angle + sign * cos_a.acos();
    let elbow = -sign * (std::f64::consts::PI - cos_b.acos());

    let joint = [
        root[0] + upper_len * shoulder.cos(),
        root[1] + upper_len * shoulder.sin(),
    ];
    let lower_world = shoulder + elbow;
    let effector = [
        joint[0] + lower_len * lower_world.cos(),
        joint[1] + lower_len * lower_world.sin(),
    ];

    Ok(TwoBoneIkSolution {
        shoulder_degrees: shoulder.to_degrees(),
        elbow_degrees: elbow.to_degrees(),
        joint,
        effector,
        clamped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_bone_ik_reaches_exact_target_and_clamps_unreachable_points() {
        let sol = solve_two_bone_ik([0.0, 0.0], [100.0, 80.0], 80.0, 80.0, 1.0).unwrap();
        assert!(!sol.clamped);
        assert!((sol.effector[0] - 100.0).abs() < 1e-4);
        assert!((sol.effector[1] - 80.0).abs() < 1e-4);

        // Verify upper and lower bone lengths are preserved exactly.
        let l1 = (sol.joint[0].powi(2) + sol.joint[1].powi(2)).sqrt();
        let l2 = ((sol.effector[0] - sol.joint[0]).powi(2)
            + (sol.effector[1] - sol.joint[1]).powi(2))
        .sqrt();
        assert!((l1 - 80.0).abs() < 1e-6);
        assert!((l2 - 80.0).abs() < 1e-6);

        // Unreachable target clamps cleanly along the target ray.
        let far = solve_two_bone_ik([0.0, 0.0], [500.0, 0.0], 60.0, 40.0, -1.0).unwrap();
        assert!(far.clamped);
        assert!((far.effector[0] - 100.0).abs() < 1e-3);
        assert!(far.effector[1].abs() < 1e-3);
    }
}
