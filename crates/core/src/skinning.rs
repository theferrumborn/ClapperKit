//! CPU reference for bounded linear-blend skinning.
//!
//! The caller supplies sampled local joint matrices and inverse-bind transforms.
//! Keyframe sampling and renderer integration are separate.
use crate::math3d::{Mat4, Vec3};
use thiserror::Error;

/// Source-space position and up to four palette influences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinVertex {
    pub position: [f64; 3],
    pub joints: [u16; 4],
    pub weights: [f64; 4],
}

/// One sampled joint; roots are expressed in the caller's chosen mesh space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinJoint {
    pub parent: Option<usize>,
    pub local: Mat4,
    pub inverse_bind: Mat4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SkinningError {
    #[error("skinning source exceeds the vertex or palette limit")]
    SourceLimit,
    #[error("skinning allocations exceed the caller's budget")]
    OutputBudget,
    #[error("could not allocate the skinning output")]
    Allocation,
    #[error("skinning vertex or influence is invalid")]
    InvalidVertex,
    #[error("skinning joint hierarchy has an invalid parent or cycle")]
    InvalidHierarchy,
    #[error("skinning weight ratio is below representable precision")]
    WeightPrecision,
    #[error("skinning requires an affine joint matrix and finite arithmetic")]
    InvalidTransform,
}

fn affine(matrix: Mat4) -> bool {
    let m = matrix.to_columns();
    m[3] == 0.0 && m[7] == 0.0 && m[11] == 0.0 && m[15] == 1.0
}

fn weights_for(vertex: &SkinVertex) -> Result<[f64; 4], SkinningError> {
    if vertex
        .weights
        .iter()
        .any(|weight| !weight.is_finite() || *weight < 0.0)
    {
        return Err(SkinningError::InvalidVertex);
    }
    let maximum = vertex.weights.iter().copied().fold(0.0_f64, f64::max);
    if maximum == 0.0 {
        return Err(SkinningError::InvalidVertex);
    }
    // Scaling avoids overflow in the sum, but vanishing weights must not be silently lost.
    let scaled = vertex.weights.map(|weight| weight / maximum);
    let total: f64 = scaled.iter().sum();
    let weights = scaled.map(|weight| weight / total);
    if vertex
        .weights
        .iter()
        .zip(weights)
        .any(|(original, normalized)| *original > 0.0 && normalized == 0.0)
    {
        return Err(SkinningError::WeightPrecision);
    }
    Ok(weights)
}

/// Build the mesh-space joint palette, retaining the declaration's joint order.
///
/// Each output is the joint's parent-composed local transform multiplied by
/// its inverse bind matrix. Each inverse bind maps the vertex bind space into
/// joint bind space; each root local maps into the intended output mesh space.
/// Any intervening non-joint transforms must already be included in `local`.
/// Parents may appear after children. All joints,
/// including disconnected roots, are checked for cycles and affine matrices.
/// The budget covers the actual capacities of the output and scratch vectors,
/// but not caller-owned inputs or allocator metadata. Capacity is checked after
/// the vectors are reserved, so allocator over-reservation can transiently exceed
/// the requested budget before rejection. Sample animation before
/// calling this function; it does not own a scene clock or calculate normals.
pub fn build_palette(
    joints: &[SkinJoint],
    max_owned_bytes: usize,
) -> Result<Vec<Mat4>, SkinningError> {
    build_palette_with_peak(joints, max_owned_bytes).map(|(palette, _)| palette)
}

/// Build a palette and report the overlapping output and scratch vector capacities.
/// The receipt excludes caller-owned data, vector headers and allocator metadata.
pub fn build_palette_with_peak(
    joints: &[SkinJoint],
    max_owned_bytes: usize,
) -> Result<(Vec<Mat4>, usize), SkinningError> {
    const MAX_JOINTS: usize = 1_024;
    let count = joints.len();
    if count > MAX_JOINTS {
        return Err(SkinningError::SourceLimit);
    }
    for joint in joints {
        if joint.parent.is_some_and(|parent| parent >= count) {
            return Err(SkinningError::InvalidHierarchy);
        }
        if !affine(joint.local) || !affine(joint.inverse_bind) {
            return Err(SkinningError::InvalidTransform);
        }
    }
    let per_joint =
        std::mem::size_of::<Mat4>() + std::mem::size_of::<u8>() + std::mem::size_of::<usize>();
    if count
        .checked_mul(per_joint)
        .ok_or(SkinningError::OutputBudget)?
        > max_owned_bytes
    {
        return Err(SkinningError::OutputBudget);
    }
    let mut matrices = Vec::new();
    let mut states: Vec<u8> = Vec::new();
    let mut path: Vec<usize> = Vec::new();
    matrices
        .try_reserve_exact(count)
        .map_err(|_| SkinningError::Allocation)?;
    states
        .try_reserve_exact(count)
        .map_err(|_| SkinningError::Allocation)?;
    path.try_reserve_exact(count)
        .map_err(|_| SkinningError::Allocation)?;
    // The allocator may reserve beyond the requested length; charge real capacity.
    let owned = matrices
        .capacity()
        .checked_mul(std::mem::size_of::<Mat4>())
        .and_then(|n| n.checked_add(states.capacity().checked_mul(std::mem::size_of::<u8>())?))
        .and_then(|n| n.checked_add(path.capacity().checked_mul(std::mem::size_of::<usize>())?))
        .ok_or(SkinningError::OutputBudget)?;
    if owned > max_owned_bytes {
        return Err(SkinningError::OutputBudget);
    }
    matrices.resize(count, Mat4::IDENTITY);
    states.resize(count, 0);
    for start in 0..count {
        if states[start] == 2 {
            continue;
        }
        let mut current = Some(start);
        while let Some(index) = current {
            match states[index] {
                2 => break,
                1 => return Err(SkinningError::InvalidHierarchy),
                _ => {
                    states[index] = 1;
                    path.push(index);
                    current = joints[index].parent;
                }
            }
        }
        // Reverse traversal ensures every parent's global matrix is available.
        while let Some(index) = path.pop() {
            matrices[index] = if let Some(parent) = joints[index].parent {
                matrices[parent]
                    .checked_mul(joints[index].local)
                    .map_err(|_| SkinningError::InvalidTransform)?
            } else {
                joints[index].local
            };
            states[index] = 2;
        }
    }
    for (matrix, joint) in matrices.iter_mut().zip(joints) {
        *matrix = matrix
            .checked_mul(joint.inverse_bind)
            .map_err(|_| SkinningError::InvalidTransform)?;
    }
    // Scratch remains live through palette completion; report its actual capacity too.
    Ok((matrices, owned))
}

/// Deform positions using a bounded palette and normalized nonnegative weights.
///
/// Matrices are affine, column-major and applied to column vectors. Zero-weight
/// influences are ignored, including their joint indices. Output capacity, not
/// allocator metadata or caller-owned input, is charged to `max_output_bytes`.
/// Positive weights whose normalized ratio underflows to zero are rejected.
/// At most 131,072 vertices and 1,024 palette entries are accepted. The result
/// uses ordinary f64 arithmetic; cross-platform bit identity is not guaranteed.
pub fn skin_positions(
    vertices: &[SkinVertex],
    palette: &[Mat4],
    max_output_bytes: usize,
) -> Result<Vec<[f64; 3]>, SkinningError> {
    const MAX_VERTICES: usize = 131_072;
    const MAX_JOINTS: usize = 1_024;
    if vertices.len() > MAX_VERTICES || palette.len() > MAX_JOINTS {
        return Err(SkinningError::SourceLimit);
    }
    let bytes = vertices
        .len()
        .checked_mul(std::mem::size_of::<[f64; 3]>())
        .ok_or(SkinningError::OutputBudget)?;
    if bytes > max_output_bytes {
        return Err(SkinningError::OutputBudget);
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(vertices.len())
        .map_err(|_| SkinningError::Allocation)?;
    // Charge actual allocation capacity before writing any data.
    if output
        .capacity()
        .checked_mul(std::mem::size_of::<[f64; 3]>())
        .ok_or(SkinningError::OutputBudget)?
        > max_output_bytes
    {
        return Err(SkinningError::OutputBudget);
    }
    for vertex in vertices {
        output.push(skin_position_one(vertex, palette)?);
    }
    Ok(output)
}

fn skin_position_one(vertex: &SkinVertex, palette: &[Mat4]) -> Result<[f64; 3], SkinningError> {
    let point = Vec3::new(vertex.position).map_err(|_| SkinningError::InvalidVertex)?;
    let weights = weights_for(vertex)?;
    let mut position = [0.0_f64; 3];
    for (index, weight) in weights.iter().copied().enumerate() {
        if vertex.weights[index] == 0.0 {
            continue;
        }
        let matrix = palette
            .get(usize::from(vertex.joints[index]))
            .ok_or(SkinningError::InvalidVertex)?;
        let transformed = matrix
            .transform_point(point)
            .map_err(|_| SkinningError::InvalidTransform)?
            .to_array();
        for axis in 0..3 {
            position[axis] += transformed[axis] * weight;
            if !position[axis].is_finite() {
                return Err(SkinningError::InvalidTransform);
            }
            // Canonicalize signed zero for deterministic downstream identity.
            if position[axis] == 0.0 {
                position[axis] = 0.0;
            }
        }
    }
    Ok(position)
}

/// Transform normals by the inverse transpose of each vertex's blended matrix.
///
/// Weights are treated as locally constant, so this does not include spatial
/// weight gradients. The approximation is not a geometric normal guarantee for
/// a deformed triangle. Singular and numerically unrepresentable cases fail;
/// determinants at or below 64 f64 epsilons after scaling are also rejected.
/// The scale comes from all active source matrices, so sufficiently disparate
/// matrices may be rejected even if their exact weighted blend is well-conditioned.
/// This threshold is not an angular-error or condition-number guarantee.
/// Only vertex joint indices and weights are used; positions are not validated.
/// Inputs must have equal length, and the result owns a separately budgeted
/// vector of unit normals. No cross-platform bit identity is guaranteed.
pub fn skin_normals(
    normals: &[[f64; 3]],
    vertices: &[SkinVertex],
    palette: &[Mat4],
    max_output_bytes: usize,
) -> Result<Vec<[f64; 3]>, SkinningError> {
    if normals.len() != vertices.len() {
        return Err(SkinningError::InvalidVertex);
    }
    if vertices.len() > 131_072 || palette.len() > 1_024 {
        return Err(SkinningError::SourceLimit);
    }
    let bytes = vertices
        .len()
        .checked_mul(std::mem::size_of::<[f64; 3]>())
        .ok_or(SkinningError::OutputBudget)?;
    if bytes > max_output_bytes {
        return Err(SkinningError::OutputBudget);
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(vertices.len())
        .map_err(|_| SkinningError::Allocation)?;
    if output
        .capacity()
        .checked_mul(std::mem::size_of::<[f64; 3]>())
        .ok_or(SkinningError::OutputBudget)?
        > max_output_bytes
    {
        return Err(SkinningError::OutputBudget);
    }
    for (normal, vertex) in normals.iter().zip(vertices) {
        output.push(skin_normal_one(normal, vertex, palette)?);
    }
    Ok(output)
}

fn skin_normal_one(
    normal: &[f64; 3],
    vertex: &SkinVertex,
    palette: &[Mat4],
) -> Result<[f64; 3], SkinningError> {
    let normal = Vec3::new(*normal)
        .and_then(Vec3::normalized)
        .map_err(|_| SkinningError::InvalidVertex)?
        .to_array();
    let weights = weights_for(vertex)?;
    let mut sources = [[0.0_f64; 9]; 4];
    let mut maximum = 0.0_f64;
    for (i, weight) in weights.iter().enumerate() {
        if *weight == 0.0 {
            continue;
        }
        let matrix = *palette
            .get(usize::from(vertex.joints[i]))
            .ok_or(SkinningError::InvalidVertex)?;
        if !affine(matrix) {
            return Err(SkinningError::InvalidTransform);
        }
        let columns = matrix.to_columns();
        for col in 0..3 {
            for row in 0..3 {
                let value = columns[col * 4 + row];
                sources[i][col * 3 + row] = value;
                maximum = maximum.max(value.abs());
            }
        }
    }
    if maximum == 0.0 {
        return Err(SkinningError::InvalidTransform);
    }
    let mut m = [0.0_f64; 9];
    // A common positive scale preserves the normal direction and prevents overflow.
    for (i, weight) in weights.iter().enumerate() {
        if *weight == 0.0 {
            continue;
        }
        for (out, value) in m.iter_mut().zip(sources[i]) {
            let scaled = value / maximum;
            if value != 0.0 && scaled == 0.0 {
                return Err(SkinningError::InvalidTransform);
            }
            let contribution = scaled * weight;
            if scaled != 0.0 && contribution == 0.0 {
                return Err(SkinningError::InvalidTransform);
            }
            *out += contribution;
        }
    }
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let a = [m[0], m[1], m[2]];
    let b = [m[3], m[4], m[5]];
    let c = [m[6], m[7], m[8]];
    let cofactors = [cross(b, c), cross(c, a), cross(a, b)];
    let determinant = (0..3).map(|i| a[i] * cofactors[0][i]).sum::<f64>();
    // A near-zero determinant after scaling is too sensitive to rounding.
    if !determinant.is_finite() || determinant.abs() <= 64.0 * f64::EPSILON {
        return Err(SkinningError::InvalidTransform);
    }
    let sign = determinant.signum();
    let transformed = std::array::from_fn(|row| {
        sign * (0..3)
            .map(|col| cofactors[col][row] * normal[col])
            .sum::<f64>()
    });
    Ok(Vec3::new(transformed)
        .and_then(Vec3::normalized)
        .map_err(|_| SkinningError::InvalidTransform)?
        .to_array())
}

/// Deform a single position and its locally constant-weight normal without heap allocation.
/// The same palette and numerical limits as the bulk functions apply.
pub fn skin_vertex(
    vertex: &SkinVertex,
    normal: [f64; 3],
    palette: &[Mat4],
) -> Result<([f64; 3], [f64; 3]), SkinningError> {
    if palette.len() > 1_024 {
        return Err(SkinningError::SourceLimit);
    }
    Ok((
        skin_position_one(vertex, palette)?,
        skin_normal_one(&normal, vertex, palette)?,
    ))
}
