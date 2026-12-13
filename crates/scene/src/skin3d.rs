//! Bounded source binding for indexed meshes with animated skin joints.

use crate::scene3d::{
    SourceAdmission3d, SourceError3d, SourceLimits3d, rotation_keys3d, scalar_tracks3d, transform3d,
};
use crate::scene3d_eval::AnimatedSkinJoint3d;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MAX_SKIN_JOINTS_3D: usize = 1024;
pub const MAX_SKIN_VERTICES_3D: usize = 131_072;

fn weights_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","minItems":4,"maxItems":4,
        "items":{"type":"number","minimum":0.0}})
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkinInfluence3d {
    // Indices of zero-weight slots are ignored, matching the core deformation contract.
    /// Indices of up to four joints affecting this vertex.
    pub joints: [u16; 4],
    #[schemars(schema_with = "weights_schema")]
    /// Corresponding per-joint influence weights.
    pub weights: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkinBinding3d {
    #[schemars(length(min = 1, max = 1024))]
    /// Joint hierarchy and bind transforms.
    pub joints: Vec<AnimatedSkinJoint3d>,
    #[schemars(length(min = 1, max = 131072))]
    /// Four-joint weights for each mesh vertex.
    pub influences: Vec<SkinInfluence3d>,
}

fn invalid(path: &str, message: impl Into<String>) -> SourceError3d {
    SourceError3d {
        path: path.into(),
        message: message.into(),
    }
}

fn retained_array_bytes(
    count: usize,
    stride: usize,
    path: &str,
    field: &str,
) -> Result<u64, SourceError3d> {
    let overflow = || {
        invalid(
            &format!("{path}.{field}"),
            "retained skin source byte count overflow",
        )
    };
    let count = u64::try_from(count).map_err(|_| overflow())?;
    let stride = u64::try_from(stride).map_err(|_| overflow())?;
    count.checked_mul(stride).ok_or_else(overflow)
}

fn retained_add(total: u64, bytes: u64, path: &str) -> Result<u64, SourceError3d> {
    total
        .checked_add(bytes)
        .ok_or_else(|| invalid(path, "retained skin source byte count overflow"))
}

fn retained_vec_bytes<T>(values: &Vec<T>, path: &str, field: &str) -> Result<u64, SourceError3d> {
    // Capacity includes spare elements; Vec headers belong to their containing owner.
    retained_array_bytes(values.capacity(), size_of::<T>(), path, field)
}

/// All nested heap capacities, excluding the inline `SkinBinding3d` header.
///
/// Use this when the binding is embedded in an owner whose storage has already
/// been charged. It does not validate source data or allocate on success and
/// excludes allocator metadata, references and generated/prepared geometry.
pub fn skin_binding_heap_bytes(binding: &SkinBinding3d, path: &str) -> Result<u64, SourceError3d> {
    let mut bytes = retained_vec_bytes(&binding.joints, path, "joints")?;
    bytes = retained_add(
        bytes,
        retained_vec_bytes(&binding.influences, path, "influences")?,
        path,
    )?;
    for joint in &binding.joints {
        // The joint table already includes each animation's inline Vec headers.
        for (tracks, field) in [
            (
                &joint.animations.translation,
                "joints.animations.translation",
            ),
            (&joint.animations.scale, "joints.animations.scale"),
        ] {
            bytes = retained_add(bytes, retained_vec_bytes(tracks, path, field)?, path)?;
            for track in tracks {
                // Track capacity owns Keyframe headers; easing values contain no heap owners.
                bytes = retained_add(
                    bytes,
                    retained_vec_bytes(&track.keyframes, path, field)?,
                    path,
                )?;
            }
        }
        bytes = retained_add(
            bytes,
            retained_vec_bytes(
                &joint.animations.rotation,
                path,
                "joints.animations.rotation",
            )?,
            path,
        )?;
    }
    Ok(bytes)
}

/// Inline owner header plus all nested heap capacities, counted once.
///
/// The header contains the two Vec headers; initialized joint storage contains
/// animation Vec headers and tracks contain keyframe Vec headers. Their heap
/// payloads are charged separately by `skin_binding_heap_bytes`.
pub fn skin_binding_owned_bytes(binding: &SkinBinding3d, path: &str) -> Result<u64, SourceError3d> {
    let header = retained_array_bytes(1, size_of::<SkinBinding3d>(), path, "$owner")?;
    retained_add(header, skin_binding_heap_bytes(binding, path)?, path)
}

/// Validate the complete binding and add its keys to the caller's scene-wide admission.
///
/// The admission counter is unchanged on error. This validates source data, not
/// sampled invertibility, geometric folds, generated geometry or retained source bytes.
/// Affine inverse binds may be singular; a downstream normal transform can reject them.
pub fn validate_skin_binding(
    binding: &SkinBinding3d,
    vertex_count: usize,
    duration: u64,
    limits: &SourceLimits3d,
    admitted: &mut SourceAdmission3d,
    path: &str,
) -> Result<(), SourceError3d> {
    limits.validate(&format!("{path}.$source_limits"))?;
    if duration == 0 {
        return Err(invalid(path, "owner duration must be positive"));
    }
    let count = binding.joints.len();
    if count == 0 || count > MAX_SKIN_JOINTS_3D {
        return Err(invalid(
            &format!("{path}.joints"),
            "skin requires 1..=1024 joints",
        ));
    }
    if vertex_count == 0
        || vertex_count > MAX_SKIN_VERTICES_3D
        || u64::try_from(vertex_count).map_or(true, |count| count > limits.max_declared_vertices)
        || binding.influences.len() != vertex_count
    {
        return Err(invalid(
            &format!("{path}.influences"),
            "skin influences must match the bounded nonempty mesh vertex table",
        ));
    }

    // Validation shares the scene key allowance without leaving partial counters on failure.
    let mut candidate = *admitted;
    for (index, joint) in binding.joints.iter().enumerate() {
        let p = format!("{path}.joints[{index}]");
        if joint.parent.is_some_and(|parent| parent >= count) {
            return Err(invalid(
                &format!("{p}.parent"),
                "joint parent is outside its table",
            ));
        }
        transform3d(&joint.transform, &format!("{p}.transform"))?;
        scalar_tracks3d(
            &joint.animations.translation,
            false,
            duration,
            limits,
            &mut candidate,
            &format!("{p}.animations.translation"),
        )?;
        scalar_tracks3d(
            &joint.animations.scale,
            true,
            duration,
            limits,
            &mut candidate,
            &format!("{p}.animations.scale"),
        )?;
        rotation_keys3d(
            &joint.animations.rotation,
            duration,
            limits,
            &mut candidate,
            &format!("{p}.animations.rotation"),
        )?;
        let inverse = joint.inverse_bind;
        if !inverse.iter().all(|value| value.is_finite())
            || inverse[3] != 0.0
            || inverse[7] != 0.0
            || inverse[11] != 0.0
            || inverse[15] != 1.0
        {
            return Err(invalid(
                &format!("{p}.inverse_bind"),
                "inverse bind must be finite and affine",
            ));
        }
    }

    // Each joint has at most one parent; fixed storage bounds traversal without heap allocation.
    let mut states = [0_u8; MAX_SKIN_JOINTS_3D];
    for start in 0..count {
        let mut current = Some(start);
        while let Some(index) = current {
            match states[index] {
                2 => break,
                1 => {
                    return Err(invalid(
                        &format!("{path}.joints[{index}].parent"),
                        "joint hierarchy contains a cycle",
                    ));
                }
                _ => {
                    states[index] = 1;
                    current = binding.joints[index].parent;
                }
            }
        }
        let mut current = Some(start);
        while let Some(index) = current {
            if states[index] == 2 {
                break;
            }
            states[index] = 2;
            current = binding.joints[index].parent;
        }
    }

    for (index, influence) in binding.influences.iter().enumerate() {
        let p = format!("{path}.influences[{index}]");
        if influence
            .weights
            .iter()
            .any(|weight| !weight.is_finite() || *weight < 0.0)
        {
            return Err(invalid(
                &format!("{p}.weights"),
                "skin weights must be finite and nonnegative",
            ));
        }
        let maximum = influence.weights.iter().copied().fold(0.0_f64, f64::max);
        if maximum == 0.0 {
            return Err(invalid(
                &format!("{p}.weights"),
                "skin requires a positive weight",
            ));
        }
        // Scale before summing to avoid overflow and reject positive weights lost to underflow.
        let scaled = influence.weights.map(|weight| weight / maximum);
        let total: f64 = scaled.iter().sum();
        for (slot, scaled_weight) in scaled.iter().copied().enumerate() {
            if influence.weights[slot] == 0.0 {
                continue;
            }
            if usize::from(influence.joints[slot]) >= count {
                return Err(invalid(
                    &format!("{p}.joints[{slot}]"),
                    "positive-weight joint is outside its table",
                ));
            }
            if scaled_weight / total == 0.0 {
                return Err(invalid(
                    &format!("{p}.weights[{slot}]"),
                    "skin weight ratio is below representable precision",
                ));
            }
        }
    }
    *admitted = candidate;
    Ok(())
}
