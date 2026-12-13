//! Bounded glTF skin capture with mesh-space joint palettes.
use std::collections::{BTreeMap, BTreeSet};

use gltf::Semantic;
use gltf::accessor::{DataType, Dimensions};
use rve_scene::scene3d::{Transform3d, TransformAnimation3d};
use rve_scene::scene3d_eval::AnimatedSkinJoint3d;
use rve_scene::skin3d::{MAX_SKIN_JOINTS_3D, MAX_SKIN_VERTICES_3D, SkinBinding3d, SkinInfluence3d};

#[cfg(test)]
use super::mul;
use super::{ConvertLimits, Mat4, Raw, Res, bad, decompose, floats, over, to64, unsup};

const IDENTITY: Mat4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn reserve<T>(count: usize, max_bytes: u64, what: &str) -> Res<Vec<T>> {
    let bytes = count
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(|| over(format!("{what} size overflow")))?;
    if bytes as u64 > max_bytes {
        return Err(over(format!("{what} exceeds the import buffer budget")));
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| over(format!("{what} allocation failed")))?;
    if values.capacity().saturating_mul(std::mem::size_of::<T>()) as u64 > max_bytes {
        return Err(over(format!(
            "{what} allocated capacity exceeds the import buffer budget"
        )));
    }
    Ok(values)
}

fn empty_animation() -> TransformAnimation3d {
    TransformAnimation3d {
        translation: Vec::new(),
        scale: Vec::new(),
        rotation: Vec::new(),
    }
}

fn identity_transform() -> Transform3d {
    Transform3d {
        translation: [0.0; 3],
        rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

fn node_transform(node: &gltf::Node<'_>) -> Res<Transform3d> {
    match node.transform() {
        gltf::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => {
            let translation = translation.map(f64::from);
            let scale = scale.map(f64::from);
            let rotation = rotation.map(f64::from);
            let norm = rotation
                .iter()
                .map(|value| value * value)
                .sum::<f64>()
                .sqrt();
            if translation
                .iter()
                .chain(&scale)
                .chain(&rotation)
                .any(|value| !value.is_finite())
                || scale.contains(&0.0)
                || !norm.is_finite()
                || (norm - 1.0).abs() > 1.0e-6
            {
                return Err(unsup(format!("node {} has invalid skin TRS", node.index())));
            }
            Ok(Transform3d {
                translation,
                scale,
                rotation_xyzw: rotation.map(|value| value / norm),
            })
        }
        gltf::scene::Transform::Matrix { matrix } => {
            checked_decompose(&to64(matrix), &format!("skin node {}", node.index()))
        }
    }
}

// Check recomposition as well as orthogonality so the native TRS does not silently discard shear.
fn checked_decompose(matrix: &Mat4, what: &str) -> Res<Transform3d> {
    let value = decompose(matrix).map_err(|error| unsup(format!("{what} {error}")))?;
    let (x, y, z, w) = (
        value.rotation_xyzw[0],
        value.rotation_xyzw[1],
        value.rotation_xyzw[2],
        value.rotation_xyzw[3],
    );
    let (sx, sy, sz) = (value.scale[0], value.scale[1], value.scale[2]);
    let reconstructed = [
        (1.0 - 2.0 * (y * y + z * z)) * sx,
        (2.0 * (x * y + z * w)) * sx,
        (2.0 * (x * z - y * w)) * sx,
        0.0,
        (2.0 * (x * y - z * w)) * sy,
        (1.0 - 2.0 * (x * x + z * z)) * sy,
        (2.0 * (y * z + x * w)) * sy,
        0.0,
        (2.0 * (x * z + y * w)) * sz,
        (2.0 * (y * z - x * w)) * sz,
        (1.0 - 2.0 * (x * x + y * y)) * sz,
        0.0,
        value.translation[0],
        value.translation[1],
        value.translation[2],
        1.0,
    ];
    if matrix
        .iter()
        .zip(reconstructed)
        .any(|(a, b)| !a.is_finite() || (a - b).abs() > 1.0e-6 * a.abs().max(b.abs()).max(1.0))
    {
        return Err(unsup(format!("{what} contains a non-TRS transform")));
    }
    Ok(value)
}

fn make_joint(
    parent: Option<usize>,
    transform: Transform3d,
    inverse_bind: Mat4,
) -> AnimatedSkinJoint3d {
    AnimatedSkinJoint3d {
        parent,
        transform,
        animations: empty_animation(),
        inverse_bind,
    }
}

fn decode_influences(
    primitive: &gltf::Primitive<'_>,
    buffers: &[Vec<u8>],
    joint_count: usize,
    limits: &ConvertLimits,
) -> Res<Vec<SkinInfluence3d>> {
    if primitive.morph_targets().next().is_some() {
        return Err(unsup("skinned primitive morph targets are unsupported"));
    }
    for (semantic, _) in primitive.attributes() {
        if matches!(semantic, Semantic::Joints(n) | Semantic::Weights(n) if n != 0) {
            return Err(unsup(
                "skinned primitive additional JOINTS/WEIGHTS sets are unsupported",
            ));
        }
    }
    let position = primitive
        .get(&Semantic::Positions)
        .ok_or_else(|| bad("skinned primitive lacks POSITION"))?;
    let joints = primitive
        .get(&Semantic::Joints(0))
        .ok_or_else(|| bad("skinned primitive lacks JOINTS_0"))?;
    let weights = primitive
        .get(&Semantic::Weights(0))
        .ok_or_else(|| bad("skinned primitive lacks WEIGHTS_0"))?;
    let count = position.count();
    let max_vertices = limits
        .source
        .max_declared_vertices
        .min(MAX_SKIN_VERTICES_3D as u64);
    if count == 0
        || count as u64 > max_vertices
        || joints.count() != count
        || weights.count() != count
    {
        return Err(bad(
            "skin attribute counts must match bounded nonempty POSITION",
        ));
    }
    if joints.dimensions() != Dimensions::Vec4 || joints.normalized() {
        return Err(unsup("JOINTS_0 must be non-normalized u8 or u16 VEC4"));
    }
    let joint_bytes = match joints.data_type() {
        DataType::U8 => 1,
        DataType::U16 => 2,
        _ => return Err(unsup("JOINTS_0 must be non-normalized u8 or u16 VEC4")),
    };
    if weights.dimensions() != Dimensions::Vec4 {
        return Err(unsup("WEIGHTS_0 must be float or normalized u8/u16 VEC4"));
    }
    let weight_bytes = match (weights.data_type(), weights.normalized()) {
        (DataType::F32, false) => 4,
        (DataType::U8, true) => 1,
        (DataType::U16, true) => 2,
        _ => return Err(unsup("WEIGHTS_0 must be float or normalized u8/u16 VEC4")),
    };
    let joint_raw = Raw::new(buffers, &joints, joint_bytes * 4, max_vertices)?;
    let weight_raw = Raw::new(buffers, &weights, weight_bytes * 4, max_vertices)?;
    let mut out = reserve::<SkinInfluence3d>(count, limits.max_buffer_bytes, "skin influences")?;
    for index in 0..count {
        let mut influence = SkinInfluence3d {
            joints: [0; 4],
            weights: [0.0; 4],
        };
        let j = joint_raw.get(index)?;
        let w = weight_raw.get(index)?;
        for slot in 0..4 {
            influence.joints[slot] = if joint_bytes == 1 {
                u16::from(j[slot])
            } else {
                u16::from_le_bytes([j[slot * 2], j[slot * 2 + 1]])
            };
            influence.weights[slot] = match weight_bytes {
                1 => f64::from(w[slot]) / 255.0,
                2 => f64::from(u16::from_le_bytes([w[slot * 2], w[slot * 2 + 1]])) / 65535.0,
                _ => f64::from(f32::from_le_bytes([
                    w[slot * 4],
                    w[slot * 4 + 1],
                    w[slot * 4 + 2],
                    w[slot * 4 + 3],
                ])),
            };
            let weight = influence.weights[slot];
            if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
                return Err(bad(format!("skin vertex {index} has invalid WEIGHTS_0")));
            }
            if weight > 0.0 && usize::from(influence.joints[slot]) >= joint_count {
                return Err(bad(format!(
                    "skin vertex {index} references an unknown joint"
                )));
            }
        }
        if influence.weights.iter().all(|weight| *weight == 0.0) {
            return Err(bad(format!(
                "skin vertex {index} has no positive influence"
            )));
        }
        out.push(influence);
    }
    Ok(out)
}

/// Capture one skin in source POSITION order. Additional ancestor nodes retain animated hierarchy.
pub(super) fn capture_skin(
    doc: &gltf::Document,
    skin: &gltf::Skin<'_>,
    primitive: &gltf::Primitive<'_>,
    buffers: &[Vec<u8>],
    mesh: (usize, &Mat4),
    limits: &ConvertLimits,
    animation: (&BTreeMap<usize, TransformAnimation3d>, u64),
) -> Res<SkinBinding3d> {
    // Keep the selected mesh and the remaining animation budget paired with their source data.
    let (mesh_node, mesh_world) = mesh;
    let (animations, remaining_animation_keys) = animation;
    let node_count = doc.nodes().len();
    if node_count > limits.max_nodes.min(4096) || mesh_node >= node_count {
        return Err(over("skin node count or mesh index exceeds limits"));
    }
    let mut nodes = reserve::<gltf::Node<'_>>(node_count, limits.max_buffer_bytes, "skin nodes")?;
    nodes.extend(doc.nodes());
    let mut parents =
        reserve::<Option<usize>>(nodes.len(), limits.max_buffer_bytes, "skin parent map")?;
    parents.resize(nodes.len(), None);
    for node in &nodes {
        for child in node.children() {
            let parent = parents
                .get_mut(child.index())
                .ok_or_else(|| bad("skin child node outside document"))?;
            if parent.replace(node.index()).is_some() {
                return Err(bad("skin node has more than one parent"));
            }
        }
    }
    // A moving mesh inverse needs its own animated inverse chain, which native TRS tracks cannot express generally.
    let mut current = Some(mesh_node);
    let mut depth = 0_usize;
    while let Some(index) = current {
        depth += 1;
        if depth > limits.max_depth.saturating_add(1) || depth > nodes.len() {
            return Err(over("skin mesh ancestor cycle or depth exceeds limit"));
        }
        if animations.get(&index).is_some_and(|tracks| {
            !tracks.translation.is_empty()
                || !tracks.scale.is_empty()
                || !tracks.rotation.is_empty()
        }) {
            return Err(unsup(
                "animated skinned mesh node or its ancestor is unsupported",
            ));
        }
        current = parents[index];
    }
    let mesh_trs = checked_decompose(mesh_world, "skinned mesh world transform")?;
    let joint_count = skin.joints().len();
    if joint_count == 0 || joint_count + 3 > MAX_SKIN_JOINTS_3D {
        return Err(over("skin joint count exceeds native joint budget"));
    }
    let mut original_joints =
        reserve::<usize>(joint_count, limits.max_buffer_bytes, "skin joints")?;
    let mut source_indices = BTreeMap::new();
    for node in skin.joints() {
        let index = node.index();
        if source_indices
            .insert(index, original_joints.len())
            .is_some()
        {
            return Err(bad("skin has duplicate joint node"));
        }
        original_joints.push(index);
    }
    // Even unused source joints must have a valid, bounded parent chain.
    for &joint in &original_joints {
        let mut current = Some(joint);
        let mut depth = 1_usize;
        while let Some(index) = current {
            if depth > limits.max_depth.saturating_add(1) || depth > nodes.len() {
                return Err(over("skin joint ancestor cycle or depth exceeds limit"));
            }
            current = parents[index];
            depth += 1;
        }
    }

    let inverse_binds = match skin.inverse_bind_matrices() {
        Some(accessor) => {
            let values = floats::<16>(buffers, &accessor, Dimensions::Mat4, joint_count as u64)?;
            if values.len() != joint_count {
                return Err(bad("inverse bind matrix count differs from joint count"));
            }
            values
                .into_iter()
                .map(|value| value.map(f64::from))
                .collect::<Vec<_>>()
        }
        None => vec![IDENTITY; joint_count],
    };
    for matrix in &inverse_binds {
        if !matrix.iter().all(|x| x.is_finite())
            || matrix[3] != 0.0
            || matrix[7] != 0.0
            || matrix[11] != 0.0
            || matrix[15] != 1.0
        {
            return Err(unsup(
                "inverse bind matrices must be finite affine matrices",
            ));
        }
    }
    let mut influences = decode_influences(primitive, buffers, joint_count, limits)?;
    let mut needed = BTreeSet::new();
    for influence in &influences {
        for (&slot, &weight) in influence.joints.iter().zip(&influence.weights) {
            if weight == 0.0 {
                continue;
            }
            let mut current = Some(
                *original_joints
                    .get(usize::from(slot))
                    .ok_or_else(|| bad("skin influence joint index out of range"))?,
            );
            while let Some(index) = current {
                // Every chain was validated above, so a visited node already includes its ancestors.
                if !needed.insert(index) {
                    break;
                }
                current = parents[index];
            }
        }
    }
    // Reject oversized ancestor closures before allocating the native palette.
    if needed
        .len()
        .checked_add(3)
        .is_none_or(|count| count > MAX_SKIN_JOINTS_3D)
    {
        return Err(over("skin joint ancestors exceed native joint budget"));
    }
    let mut order = reserve::<usize>(needed.len(), limits.max_buffer_bytes, "skin palette")?;
    let mut indices = BTreeMap::new();
    // Keep retained source joints in their original relative order for stable remapping.
    for &index in &original_joints {
        if needed.contains(&index) {
            indices.insert(index, order.len());
            order.push(index);
        }
    }
    for &index in &needed {
        if let std::collections::btree_map::Entry::Vacant(entry) = indices.entry(index) {
            entry.insert(order.len());
            order.push(index);
        }
    }
    for influence in &mut influences {
        for (slot, weight) in influence.joints.iter_mut().zip(&influence.weights) {
            if *weight == 0.0 {
                // Zero-weight slots do not reference a joint in the native skin contract.
                *slot = 0;
                continue;
            }
            let original = original_joints
                .get(usize::from(*slot))
                .ok_or_else(|| bad("skin influence joint index out of range"))?;
            let compact = indices
                .get(original)
                .ok_or_else(|| bad("skin influence missing from compact palette"))?;
            *slot = u16::try_from(*compact).map_err(|_| over("skin palette index exceeds u16"))?;
        }
    }
    let total = order.len() + 3;
    let mut joints =
        reserve::<AnimatedSkinJoint3d>(total, limits.max_buffer_bytes, "native skin joints")?;
    let wrapper = order.len();
    let mut key_count = 0_u64;
    for node_index in order.iter().copied() {
        let parent = parents[node_index]
            .and_then(|id| indices.get(&id).copied())
            .or(Some(wrapper + 2));
        let mut joint = make_joint(
            parent,
            node_transform(&nodes[node_index])?,
            source_indices
                .get(&node_index)
                .and_then(|slot| inverse_binds.get(*slot))
                .copied()
                .unwrap_or(IDENTITY),
        );
        if let Some(tracks) = animations.get(&node_index) {
            let count = tracks
                .translation
                .iter()
                .chain(&tracks.scale)
                .try_fold(tracks.rotation.len() as u64, |n, track| {
                    n.checked_add(track.keyframes.len() as u64)
                })
                .ok_or_else(|| over("skin animation key count overflow"))?;
            key_count = key_count
                .checked_add(count)
                .ok_or_else(|| over("skin animation key count overflow"))?;
            // The caller's remaining aggregate budget applies before any track is cloned.
            if key_count > remaining_animation_keys.min(limits.source.max_animation_keys) {
                return Err(over("skin animation keys exceed native source budget"));
            }
            joint.animations = tracks.clone();
        }
        joints.push(joint);
    }
    // The model transform is T*R*S, so its inverse is represented exactly as S^-1 * R^-1 * T^-1.
    let mut inv_scale = identity_transform();
    inv_scale.scale = mesh_trs.scale.map(|value| 1.0 / value);
    if inv_scale
        .scale
        .iter()
        .any(|value| !value.is_finite() || *value == 0.0)
    {
        return Err(unsup(
            "skinned mesh inverse scale is not finite and nonzero",
        ));
    }
    let mut inv_rotation = identity_transform();
    let [x, y, z, w] = mesh_trs.rotation_xyzw;
    inv_rotation.rotation_xyzw = [-x, -y, -z, w];
    let mut inv_translation = identity_transform();
    inv_translation.translation = mesh_trs.translation.map(|value| -value);
    joints.push(make_joint(None, inv_scale, IDENTITY));
    joints.push(make_joint(Some(wrapper), inv_rotation, IDENTITY));
    joints.push(make_joint(Some(wrapper + 1), inv_translation, IDENTITY));
    Ok(SkinBinding3d { joints, influences })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_weights_and_nonjoint_parent_produce_mesh_space_palette() {
        let json = serde_json::json!({
            "asset":{"version":"2.0"},
            "buffers":[{"byteLength":20}],
            "bufferViews":[
                {"buffer":0,"byteOffset":0,"byteLength":4},
                {"buffer":0,"byteOffset":4,"byteLength":4},
                {"buffer":0,"byteOffset":8,"byteLength":12}
            ],
            "accessors":[
                {"bufferView":0,"componentType":5121,"count":1,"type":"VEC4"},
                {"bufferView":1,"componentType":5121,"normalized":true,"count":1,"type":"VEC4"},
                {"bufferView":2,"componentType":5126,"count":1,"type":"VEC3",
                 "min":[0,0,0],"max":[0,0,0]}
            ],
            "meshes":[{"primitives":[{"attributes":{"POSITION":2,"JOINTS_0":0,"WEIGHTS_0":1}}]}],
            "nodes":[
                {"translation":[3,0,0],"children":[1,2]},
                {"translation":[2,0,0]},
                {"mesh":0,"skin":0}
            ],
            "skins":[{"joints":[1]}],
            "scenes":[{"nodes":[0]}],
            "scene":0
        });
        let bytes = serde_json::to_vec(&json).unwrap();
        let doc = crate::parse(&bytes).unwrap().document;
        let mut buffer = vec![0, 0, 0, 0, 255, 0, 0, 0];
        buffer.extend_from_slice(&[0; 12]);
        let skin = doc.skins().next().unwrap();
        let primitive = doc.meshes().next().unwrap().primitives().next().unwrap();
        let mut mesh_world = IDENTITY;
        mesh_world[12] = 3.0;
        let binding = capture_skin(
            &doc,
            &skin,
            &primitive,
            &[buffer],
            (2, &mesh_world),
            &ConvertLimits::default(),
            (
                &BTreeMap::new(),
                ConvertLimits::default().source.max_animation_keys,
            ),
        )
        .unwrap();
        assert_eq!(binding.influences.len(), 1);
        assert_eq!(binding.influences[0].joints, [0; 4]);
        assert_eq!(binding.influences[0].weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(binding.joints.len(), 5);
        assert_eq!(binding.joints[0].parent, Some(1));
        let palette = rve_scene::scene3d_eval::sample_skin_palette3d(
            &binding.joints,
            rve_scene::FrameSample::integer(0),
            1,
            &ConvertLimits::default().source,
            4 * 1024 * 1024,
            "test",
        )
        .unwrap();
        assert_eq!(palette[0].to_columns()[12..15], [2.0, 0.0, 0.0]);
    }

    #[test]
    fn unused_joint_tracks_are_pruned_while_animated_ancestors_and_bind_remain() {
        use rve_scene::{
            Easing, FrameSample, Keyframe,
            scene3d::{Axis3d, AxisTrack3d},
            scene3d_eval::sample_skin_palette3d,
        };
        let json = serde_json::json!({
            "asset":{"version":"2.0"},
            "buffers":[{"byteLength":148}],
            "bufferViews":[
                {"buffer":0,"byteOffset":0,"byteLength":4},
                {"buffer":0,"byteOffset":4,"byteLength":4},
                {"buffer":0,"byteOffset":8,"byteLength":12},
                {"buffer":0,"byteOffset":20,"byteLength":128}
            ],
            "accessors":[
                {"bufferView":0,"componentType":5121,"count":1,"type":"VEC4"},
                {"bufferView":1,"componentType":5121,"normalized":true,"count":1,"type":"VEC4"},
                {"bufferView":2,"componentType":5126,"count":1,"type":"VEC3",
                 "min":[0,0,0],"max":[0,0,0]},
                {"bufferView":3,"componentType":5126,"count":2,"type":"MAT4"}
            ],
            "meshes":[{"primitives":[{"attributes":{"POSITION":2,"JOINTS_0":0,"WEIGHTS_0":1}}]}],
            "nodes":[
                {"translation":[3,0,0],"children":[1,3,4]},
                {"translation":[2,0,0],"children":[2]},
                {"translation":[5,0,0]},
                {"mesh":0,"skin":0},
                {"translation":[99,0,0]}
            ],
            "skins":[{"joints":[4,2],"inverseBindMatrices":3}],
            "scenes":[{"nodes":[0]}],"scene":0
        });
        let doc = crate::parse(&serde_json::to_vec(&json).unwrap())
            .unwrap()
            .document;
        // Source joint 1 is active; out-of-range IDs in zero-weight slots stay harmless.
        let mut buffer = vec![1, 255, 255, 255, 255, 0, 0, 0];
        buffer.extend_from_slice(&[0; 12]);
        for translation in [-99.0_f32, -1.0] {
            for value in [
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                translation,
                0.0,
                0.0,
                1.0,
            ] {
                buffer.extend(value.to_le_bytes());
            }
        }
        let tracks = |first, second| TransformAnimation3d {
            translation: vec![AxisTrack3d {
                axis: Axis3d::X,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        value: first,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 1,
                        value: second,
                        easing: Easing::Linear,
                    },
                ],
            }],
            scale: Vec::new(),
            rotation: Vec::new(),
        };
        let animations = BTreeMap::from([
            (1, tracks(2.0, 4.0)),
            (2, tracks(5.0, 6.0)),
            (4, tracks(99.0, 100.0)),
        ]);
        let skin = doc.skins().next().unwrap();
        let primitive = doc.meshes().next().unwrap().primitives().next().unwrap();
        let mut mesh_world = IDENTITY;
        mesh_world[12] = 3.0;
        // A four-key allowance holds only the active joint and its non-joint parent.
        let binding = capture_skin(
            &doc,
            &skin,
            &primitive,
            &[buffer],
            (3, &mesh_world),
            &ConvertLimits::default(),
            (&animations, 4),
        )
        .unwrap();
        assert_eq!(binding.influences[0].joints, [0, 0, 0, 0]);
        assert_eq!(binding.influences[0].weights, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(binding.joints.len(), 6);
        let count: usize = binding
            .joints
            .iter()
            .map(|joint| {
                joint.animations.rotation.len()
                    + joint
                        .animations
                        .translation
                        .iter()
                        .map(|track| track.keyframes.len())
                        .sum::<usize>()
                    + joint
                        .animations
                        .scale
                        .iter()
                        .map(|track| track.keyframes.len())
                        .sum::<usize>()
            })
            .sum();
        assert_eq!(count, 4);
        let expected = [6.0, 9.0];
        for (frame, expected) in expected.into_iter().enumerate() {
            let palette = sample_skin_palette3d(
                &binding.joints,
                FrameSample::integer(frame as u64),
                2,
                &ConvertLimits::default().source,
                4 * 1024 * 1024,
                "test",
            )
            .unwrap();
            // Palette is in mesh space: inverse mesh translation subtracts three.
            assert_eq!(palette[0].to_columns()[12], expected);
        }
    }

    #[test]
    fn shear_is_rejected_and_mesh_inverse_factors_are_ordered() {
        let mut shear = IDENTITY;
        shear[4] = 0.25;
        assert!(checked_decompose(&shear, "fixture").is_err());
        let transform = Transform3d {
            translation: [3.0, -4.0, 2.0],
            rotation_xyzw: [
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
            scale: [2.0, 3.0, 4.0],
        };
        let rotation = to64(
            gltf::scene::Transform::Decomposed {
                translation: transform.translation.map(|x| x as f32),
                rotation: transform.rotation_xyzw.map(|x| x as f32),
                scale: transform.scale.map(|x| x as f32),
            }
            .matrix(),
        );
        let native = checked_decompose(&rotation, "fixture").unwrap();
        let make = |translation, rotation, scale| {
            to64(
                gltf::scene::Transform::Decomposed {
                    translation,
                    rotation,
                    scale,
                }
                .matrix(),
            )
        };
        let inv_s = make(
            [0.0; 3],
            [0.0, 0.0, 0.0, 1.0],
            native.scale.map(|x| (1.0 / x) as f32),
        );
        let [x, y, z, w] = native.rotation_xyzw.map(|x| x as f32);
        let inv_r = make([0.0; 3], [-x, -y, -z, w], [1.0; 3]);
        let inv_t = make(
            native.translation.map(|x| -x as f32),
            [0.0, 0.0, 0.0, 1.0],
            [1.0; 3],
        );
        let product = mul(&rotation, &mul(&mul(&inv_s, &inv_r), &inv_t));
        for (actual, expected) in product.iter().zip(IDENTITY) {
            assert!((actual - expected).abs() < 1e-5, "{product:?}");
        }
    }
}
