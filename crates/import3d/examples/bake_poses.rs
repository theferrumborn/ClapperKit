//! Sample the bundled Quaternius rider and horse GLBs into editable pose meshes.
use gltf::animation::{Interpolation, util::ReadOutputs};
use rve_core::math3d::{Mat4, Quat, Vec3};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{error::Error, fs, path::PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Serialize)]
struct Part {
    material: usize,
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
}
#[derive(Serialize)]
struct Vertex {
    position: [f64; 3],
    normal: [f64; 3],
    color: [u8; 4],
}

#[derive(Serialize)]
struct Bake {
    source_sha256: String,
    animation: String,
    start: f64,
    duration: f64,
    colors: Vec<[f32; 4]>,
    poses: Vec<Vec<Part>>,
}

fn interpolate(a: [f32; 3], b: [f32; 3], t: f64) -> [f64; 3] {
    std::array::from_fn(|i| f64::from(a[i]) * (1. - t) + f64::from(b[i]) * t)
}

fn world_matrices(
    model: &gltf::Gltf,
    data: &[u8],
    clip: &gltf::Animation<'_>,
    time: f64,
) -> Result<Vec<Mat4>> {
    let mut transforms = Vec::new();
    let mut roots = vec![true; model.nodes().len()];
    for node in model.nodes() {
        let gltf::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } = node.transform()
        else {
            return Err("expected TRS nodes".into());
        };
        transforms.push((
            translation.map(f64::from),
            Quat::normalized_xyzw(rotation.map(f64::from))?,
            scale.map(f64::from),
        ));
        for child in node.children() {
            roots[child.index()] = false;
        }
    }
    for channel in clip.channels() {
        let reader = channel.reader(|b| (b.index() == 0).then_some(data));
        let times: Vec<_> = reader
            .read_inputs()
            .ok_or("missing channel times")?
            .map(f64::from)
            .collect();
        if times.is_empty() || times.windows(2).any(|w| w[0] >= w[1]) {
            return Err("invalid animation times".into());
        }
        let left = times.partition_point(|&t| t <= time).saturating_sub(1);
        let right = (left + 1).min(times.len() - 1);
        let fraction = if left == right {
            0.
        } else {
            ((time - times[left]) / (times[right] - times[left])).clamp(0., 1.)
        };
        let (translation, rotation, scale) = &mut transforms[channel.target().node().index()];
        match reader.read_outputs().ok_or("missing animation output")? {
            ReadOutputs::Translations(values) | ReadOutputs::Scales(values) => {
                let v: Vec<_> = values.collect();
                if v.len() != times.len() {
                    return Err("invalid vector count".into());
                }
                let sampled = interpolate(v[left], v[right], fraction);
                if channel.target().property() == gltf::animation::Property::Translation {
                    *translation = sampled;
                } else {
                    *scale = sampled;
                }
            }
            ReadOutputs::Rotations(values) => {
                let v: Vec<_> = values.into_f32().collect();
                if v.len() != times.len() {
                    return Err("invalid rotation count".into());
                }
                *rotation = Quat::normalized_xyzw(v[left].map(f64::from))?
                    .slerp(Quat::normalized_xyzw(v[right].map(f64::from))?, fraction)?;
            }
            _ => return Err("morph targets are outside this pose example".into()),
        }
    }
    // Follow the hierarchy iteratively so a malformed parent graph cannot recurse forever.
    let mut stack: Vec<_> = model
        .nodes()
        .filter(|n| roots[n.index()])
        .map(|n| (n, Mat4::IDENTITY))
        .collect();
    let mut worlds = vec![Mat4::IDENTITY; roots.len()];
    let mut seen = vec![false; roots.len()];
    while let Some((node, parent)) = stack.pop() {
        let i = node.index();
        if seen[i] {
            return Err("duplicate node in hierarchy".into());
        }
        seen[i] = true;
        let (t, q, s) = transforms[i];
        worlds[i] = parent.checked_mul(Mat4::trs(Vec3::new(t)?, q, Vec3::new(s)?)?)?;
        stack.extend(node.children().map(|child| (child, worlds[i])));
    }
    if seen.contains(&false) {
        return Err("unreachable node in hierarchy".into());
    }
    Ok(worlds)
}

fn skin_part(primitive: gltf::Primitive<'_>, data: &[u8], palette: &[Mat4]) -> Result<Part> {
    if primitive.mode() != gltf::mesh::Mode::Triangles {
        return Err("expected triangle mesh".into());
    }
    let reader = primitive.reader(|b| (b.index() == 0).then_some(data));
    let positions = reader.read_positions().ok_or("missing positions")?;
    let normals = reader.read_normals().ok_or("missing normals")?;
    let joints = reader.read_joints(0).ok_or("missing joints")?.into_u16();
    let weights = reader.read_weights(0).ok_or("missing weights")?.into_f32();
    if [normals.len(), joints.len(), weights.len()]
        .iter()
        .any(|n| *n != positions.len())
    {
        return Err("mismatched attributes".into());
    }
    let mut vertices = Vec::with_capacity(positions.len());
    let rounded = |v: f64| (v * 1e6).round_ties_even() / 1e6;
    for (((p, n), indices), weights) in positions.zip(normals).zip(joints).zip(weights) {
        let mut point = Vec3::new([0.; 3])?;
        let mut normal = Vec3::new([0.; 3])?;
        if (weights.iter().sum::<f32>() - 1.).abs() > 0.001 {
            return Err("invalid weight sum".into());
        }
        for (joint, weight) in indices.into_iter().zip(weights) {
            let matrix = palette.get(joint as usize).ok_or("missing joint")?;
            point = point.checked_add(
                matrix
                    .transform_point(Vec3::new(p.map(f64::from))?)?
                    .checked_scale(weight.into())?,
            )?;
            // Match the bundled linear blend skinning convention, normalizing after summation.
            normal = normal.checked_add(
                matrix
                    .transform_vector(Vec3::new(n.map(f64::from))?)?
                    .checked_scale(weight.into())?,
            )?;
        }
        vertices.push(Vertex {
            position: point.to_array().map(rounded),
            normal: normal.normalized()?.to_array().map(rounded),
            color: [1; 4],
        });
    }
    let indices: Vec<_> = reader
        .read_indices()
        .ok_or("missing indices")?
        .into_u32()
        .collect();
    if !indices.len().is_multiple_of(3) || indices.iter().any(|&i| i as usize >= vertices.len()) {
        return Err("invalid triangles".into());
    }
    Ok(Part {
        material: primitive.material().index().ok_or("missing material")?,
        vertices,
        triangles: indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect(),
    })
}

fn bake(bytes: &[u8], name: &str, count: usize, phase: f64) -> Result<Bake> {
    if !(1..=256).contains(&count) || !phase.is_finite() {
        return Err("expected 1..256 poses and finite phase".into());
    }
    let model = gltf::Gltf::from_slice(bytes)?;
    let data = model.blob.as_deref().ok_or("expected binary GLB")?;
    let clip = model
        .animations()
        .find(|a| a.name() == Some(name))
        .ok_or("unknown animation")?;
    let mut start = f64::INFINITY;
    let mut end = f64::NEG_INFINITY;
    for channel in clip.channels() {
        if channel.sampler().interpolation() != Interpolation::Linear {
            return Err("expected linear interpolation".into());
        }
        for key in channel
            .reader(|b| (b.index() == 0).then_some(data))
            .read_inputs()
            .ok_or("missing time")?
        {
            start = start.min(key.into());
            end = end.max(key.into());
        }
    }
    let duration = end - start;
    if !duration.is_finite() {
        return Err("empty animation".into());
    }
    let mesh = model.meshes().next().ok_or("missing mesh")?;
    let skin = model.skins().next().ok_or("missing skin")?;
    let bind: Vec<_> = skin
        .reader(|b| (b.index() == 0).then_some(data))
        .read_inverse_bind_matrices()
        .ok_or("missing inverse bind")?
        .map(|m| Mat4::from_columns(std::array::from_fn(|i| f64::from(m[i / 4][i % 4]))))
        .collect::<std::result::Result<_, _>>()?;
    if skin.joints().len() != bind.len() {
        return Err("inconsistent skin".into());
    }
    let mut poses = Vec::new();
    for pose in 0..count {
        let time = start + duration * (phase + pose as f64 / count as f64).rem_euclid(1.);
        let world = world_matrices(&model, data, &clip, time)?;
        let palette: Vec<_> = skin
            .joints()
            .zip(&bind)
            .map(|(j, inverse)| world[j.index()].checked_mul(*inverse))
            .collect::<std::result::Result<_, _>>()?;
        poses.push(
            mesh.primitives()
                .map(|p| skin_part(p, data, &palette))
                .collect::<Result<Vec<_>>>()?,
        );
    }
    Ok(Bake {
        source_sha256: format!("{:x}", Sha256::digest(bytes)),
        animation: name.to_owned(),
        start,
        duration,
        colors: model
            .materials()
            .map(|m| m.pbr_metallic_roughness().base_color_factor())
            .collect(),
        poses,
    })
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let output = args
        .next()
        .ok_or("bake_poses OUTPUT [GLB] [ANIMATION] [COUNT] [PHASE]")?;
    let input = args.next().map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/horseback-3d/assets/quaternius-horse.glb")
    });
    let clip = args.next().unwrap_or_else(|| "Gallop".into());
    let count = args.next().map(|v| v.parse()).transpose()?.unwrap_or(6);
    let phase = args.next().map(|v| v.parse()).transpose()?.unwrap_or(0.);
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let report = bake(&fs::read(input)?, &clip, count, phase)?;
    let mut json = serde_json::to_vec(&report)?;
    json.push(b'\n');
    let mut file = fs::File::create_new(&output)?;
    if let Err(error) = std::io::Write::write_all(&mut file, &json) {
        drop(file);
        let _ = fs::remove_file(&output);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_linear_animation_and_seated_pose() -> Result<()> {
        let assets =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/horseback-3d/assets");
        let horse = fs::read(assets.join("quaternius-horse.glb"))?;
        let run = bake(&horse, "Gallop", 2, 0.)?;
        assert_eq!(run.poses[0].len(), 8);
        let first = run.poses[0][0].vertices[0].position;
        assert_eq!(first, [0.470738, 2.829357, 1.478943]);
        assert_ne!(first, run.poses[1][0].vertices[0].position);
        assert!(bake(&horse, "Gallop", 0, 0.).is_err());
        assert!(bake(&horse, "absent", 1, 0.).is_err());
        let rider = fs::read(assets.join("quaternius-man.glb"))?;
        let seated = bake(&rider, "HumanArmature|Man_Sitting", 1, 0.5)?;
        assert_eq!(seated.poses[0].len(), 6);
        assert_eq!(
            seated.poses[0][0].vertices[0].position,
            [0.383898, 2.754742, -0.540848]
        );
        Ok(())
    }
}
