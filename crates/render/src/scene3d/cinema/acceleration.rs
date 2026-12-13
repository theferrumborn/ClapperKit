use super::*;
use wgpu::util::DeviceExt;

use std::collections::HashMap;

pub(super) struct SceneAcceleration {
    pub tlas: wgpu::Tlas,
    fingerprint: blake3::Hash,
    // Keep only this frame's unique local meshes. No address-based aliasing
    // and no unbounded growth across seeks or animated topology.
    meshes: HashMap<blake3::Hash, Arc<wgpu::Blas>>,
}

pub(super) fn instance_order(tree: &Bvh) -> Vec<usize> {
    let mut order: Vec<_> = (0..tree.t.len()).collect();
    // The CPU BVH order changes with the camera. Recover a stable per-mesh
    // order and preserve the original index for ties and photon selection.
    order.sort_unstable_by_key(|&i| (tree.t[i].object, tree.t[i].ids));
    order
}

struct Pending {
    blas: Arc<wgpu::Blas>,
    input: wgpu::Buffer,
    indices: Option<wgpu::Buffer>,
    stride: u64,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
}
pub(super) enum Layout<'a> {
    Instances(&'a [usize]),
    Camera(&'a wgpu::Buffer, &'a [compute::PackedVertex]),
}
// The first three floats are the exact position used by the leaf test.
const CAMERA_STRIDE: u64 = size_of::<compute::PackedVertex>() as u64;

// IDs address the entire vertex stream, not the current object. In particular
// vertex 65,535 is still encodable when the stream contains 65,536 vertices.
fn camera_indices(
    triangles: &[Tri],
    vertices: usize,
) -> Result<(wgpu::IndexFormat, Vec<u8>), String> {
    let compact = vertices <= usize::from(u16::MAX) + 1;
    let format = if compact {
        wgpu::IndexFormat::Uint16
    } else {
        wgpu::IndexFormat::Uint32
    };
    let mut data = Vec::with_capacity(triangles.len() * 3 * format.byte_size() as usize);
    for t in triangles {
        if t.ids
            .iter()
            .any(|&i| i >= vertices || i > u32::MAX as usize)
        {
            return Err("Cinema BLAS vertex outside camera buffer".into());
        }
        if compact {
            data.extend_from_slice(bytemuck::bytes_of(&t.ids.map(|i| i as u16)));
        } else {
            data.extend_from_slice(bytemuck::bytes_of(&t.ids.map(|i| i as u32)));
        }
    }
    Ok((format, data))
}

#[cfg(test)]
thread_local! {
    // Let the hardware test compare traversal masks against leaf-only rejection.
    pub(super) static LEAF_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Only the native parity test may force expanded geometry on its thread.
    pub(super) static FORCE_FLAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Compact cold local geometry only. Preserve the expanded digest for cross-object
// sharing, and the exact triangle stream for primitive IDs and edge ties.
fn local_indices(
    positions: &[[f32; 3]],
    ids: impl Iterator<Item = usize>,
    remap: &mut [u32],
) -> Option<(Vec<[f32; 3]>, Vec<u16>)> {
    #[cfg(test)]
    if FORCE_FLAT.get() {
        return None;
    }
    let mut vertices = Vec::new();
    let mut indices = Vec::with_capacity(positions.len());
    for (id, &position) in ids.zip(positions) {
        let index = &mut remap[id];
        if *index == u32::MAX {
            *index = vertices.len() as u32;
            vertices.push(position);
        }
        indices.push(u16::try_from(*index).ok()?);
    }
    // Count upload padding, including the odd final half-word.
    (size_of_val(vertices.as_slice()) + size_of_val(indices.as_slice()).next_multiple_of(4)
        < size_of_val(positions))
    .then_some((vertices, indices))
}

fn mesh(
    device: &wgpu::Device,
    pending: &mut Vec<Pending>,
    data: &[u8],
    shared: Option<(&wgpu::Buffer, wgpu::IndexFormat, u64)>,
    bytes: &mut u64,
) -> Result<Arc<wgpu::Blas>, String> {
    // Count before wgpu pads odd 16-bit triangle lists to a four-byte boundary.
    let stride = shared.map_or(36, |(_, format, _)| 3 * format.byte_size() as usize);
    let count = u32::try_from(data.len() / stride).map_err(err)?;
    if count == 0
        || !data.len().is_multiple_of(stride)
        || count > device.limits().max_blas_primitive_count
        || data.len() as u64 > device.limits().max_buffer_size
    {
        return Err("Cinema triangle count outside BLAS limits".into());
    }
    let input = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Cinema BLAS input"),
        contents: data,
        usage: wgpu::BufferUsages::BLAS_INPUT,
    });
    *bytes += input.size();
    let (input, indices, vertex_count) = match shared {
        Some((vertices, _, vertex_stride)) => (
            vertices.clone(),
            Some(input),
            u32::try_from(vertices.size() / vertex_stride).map_err(err)?,
        ),
        None => (input, None, count * 3),
    };
    let size = wgpu::BlasTriangleGeometrySizeDescriptor {
        vertex_format: wgpu::VertexFormat::Float32x3,
        vertex_count,
        index_format: shared.map(|(_, format, _)| format),
        index_count: indices.as_ref().map(|_| count * 3),
        flags: wgpu::AccelerationStructureGeometryFlags::empty(),
    };
    let flags = wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE;
    let update_mode = wgpu::AccelerationStructureUpdateMode::Build;
    let blas = device.create_blas(
        &wgpu::CreateBlasDescriptor {
            label: Some("Cinema geometry"),
            flags,
            update_mode,
        },
        wgpu::BlasGeometrySizeDescriptors::Triangles {
            descriptors: vec![size.clone()],
        },
    );
    let blas = Arc::new(blas);
    pending.push(Pending {
        blas: blas.clone(),
        input,
        stride: shared.map_or(12, |(_, _, stride)| stride),
        indices,
        size,
    });
    Ok(blas)
}

pub(super) fn build(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    world: &World<'_>,
    bytes: &mut u64,
    layout: Layout<'_>,
    prior: Option<&Arc<SceneAcceleration>>,
) -> Result<Arc<SceneAcceleration>, String> {
    let tree = &world.tree;
    let mut pending = Vec::new();
    let mut meshes: HashMap<blake3::Hash, Arc<wgpu::Blas>> = HashMap::new();
    let mut instances = Vec::new();
    let mut reused = 0;
    // A rebuilt CPU tree can still describe the same GPU traversal. Match the
    // complete ordered inputs, never a mesh count or an allocation address.
    let mut fingerprint = blake3::Hasher::new();
    match layout {
        Layout::Instances(order) => {
            fingerprint.update(b"instances");
            let mut base = 0usize;
            let mut remap = Vec::new();
            let mut positions = Vec::new();
            for group in order.chunk_by(|a, b| tree.t[*a].object == tree.t[*b].object) {
                let obj = world.scene.objects()[tree.t[group[0]].object];
                let xf =
                    ObjectTransform3d::new(world.scene.camera(), obj, None, world.scene.size())
                        .map_err(err)?;
                let rows = xf.instance_rows().map_err(err)?;
                positions.clear();
                positions.extend(
                    group
                        .iter()
                        .flat_map(|&i| tree.t[i].ids.map(|v| tree.v[v].local.map(|x| x as f32))),
                );
                if !positions.iter().flatten().all(|v| v.is_finite()) {
                    return Err("nonfinite local BLAS vertex".into());
                }
                let digest = blake3::hash(bytemuck::cast_slice(&positions));
                fingerprint.update(digest.as_bytes());
                fingerprint.update(bytemuck::cast_slice(&rows));
                fingerprint.update(&(base as u32).to_le_bytes());
                let blas = if let Some(b) = meshes
                    .get(&digest)
                    .or_else(|| prior.and_then(|p| p.meshes.get(&digest)))
                {
                    reused += 1;
                    b.clone()
                } else {
                    // Allocate once on the first miss. Reset only referenced IDs,
                    // even after the 16-bit limit forces a non-indexed build.
                    let ids = || group.iter().flat_map(|&i| tree.t[i].ids);
                    let compact = if group.len() > 1 {
                        remap.resize(tree.v.len(), u32::MAX);
                        let packed = local_indices(&positions, ids(), &mut remap);
                        for id in ids() {
                            remap[id] = u32::MAX;
                        }
                        packed
                    } else {
                        None
                    };
                    if let Some((vertices, indices)) = compact {
                        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("Cinema local BLAS vertices"),
                            contents: bytemuck::cast_slice(&vertices),
                            usage: wgpu::BufferUsages::BLAS_INPUT,
                        });
                        *bytes += buffer.size();
                        mesh(
                            device,
                            &mut pending,
                            bytemuck::cast_slice(&indices),
                            Some((&buffer, wgpu::IndexFormat::Uint16, 12)),
                            bytes,
                        )?
                    } else {
                        mesh(
                            device,
                            &mut pending,
                            bytemuck::cast_slice(&positions),
                            None,
                            bytes,
                        )?
                    }
                };
                // The scene limit of 500k triangles fits the 24-bit instance payload.
                // All faces of one object share casts_shadow. Bit zero keeps
                // every instance visible to camera, bounce and photon rays.
                // Shadow queries use bit one, with the leaf check still intact.
                let mask = if tree.t[group[0]].shadow { 3 } else { 1 };
                #[cfg(test)]
                let mask = if LEAF_ONLY.get() { 255 } else { mask };
                fingerprint.update(&[mask]);
                instances.push(wgpu::TlasInstance::new(&blas, rows, base as u32, mask));
                meshes.insert(digest, blas);
                base += group.len();
            }
            if std::env::var_os("RVE_CINEMA_STATS").is_some() {
                eprintln!(
                    "cinema blas_instances={} blas_reused={reused} unique_meshes={}",
                    instances.len(),
                    meshes.len()
                );
            }
        }
        Layout::Camera(vertices, packed) => {
            // Keep primitive IDs identical to the shader's original triangle stream.
            let (format, ids) = camera_indices(&tree.t, tree.v.len())?;
            fingerprint.update(b"camera");
            fingerprint.update(&(packed.len() as u64).to_le_bytes());
            fingerprint.update(bytemuck::cast_slice(packed));
            fingerprint.update(&ids);
            if let Some(previous) = prior.filter(|p| p.fingerprint == fingerprint.finalize()) {
                return Ok(Arc::clone(previous));
            }
            let blas = mesh(
                device,
                &mut pending,
                &ids,
                Some((vertices, format, CAMERA_STRIDE)),
                bytes,
            )?;
            instances.push(wgpu::TlasInstance::new(
                &blas,
                [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.],
                0,
                255,
            ));
        }
    }
    let fingerprint = fingerprint.finalize();
    if pending.is_empty()
        && let Some(previous) = prior.filter(|p| p.fingerprint == fingerprint)
    {
        return Ok(Arc::clone(previous));
    }
    let count = u32::try_from(instances.len()).map_err(err)?;
    if count == 0 || count > device.limits().max_tlas_instance_count {
        return Err("Cinema instance count outside TLAS limits".into());
    }
    let mut tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
        label: Some("Cinema scene"),
        max_instances: count,
        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
    });
    for (i, instance) in instances.into_iter().enumerate() {
        tlas[i] = Some(instance);
    }
    // Keep the source buffers alive until the dependent builds are recorded.
    let entries: Vec<_> = pending
        .iter()
        .map(|p| wgpu::BlasBuildEntry {
            blas: &p.blas,
            geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                size: &p.size,
                vertex_buffer: &p.input,
                first_vertex: 0,
                vertex_stride: p.stride,
                index_buffer: p.indices.as_ref(),
                first_index: p.indices.as_ref().map(|_| 0),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        })
        .collect();
    if cfg!(target_vendor = "apple") && !entries.is_empty() {
        // gfx-rs/wgpu#9215 also affects single-mesh scenes. Keep scratch storage
        // separate per mesh and finish cold builds before the TLAS reads them.
        let started = std::time::Instant::now();
        for batch in entries.chunks(16) {
            let commands = batch.iter().map(|entry| {
                let mut command = device.create_command_encoder(&Default::default());
                command.build_acceleration_structures([entry], []);
                command.finish()
            });
            let index = queue.submit(commands);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(index),
                    timeout: Some(std::time::Duration::from_secs(120)),
                })
                .map_err(err)?;
        }
        if std::env::var_os("RVE_CINEMA_STATS").is_some() {
            eprintln!(
                "cinema blas_count={} build_and_wait={:?}",
                entries.len(),
                started.elapsed()
            );
        }
        encoder.build_acceleration_structures([], [&tlas]);
    } else {
        encoder.build_acceleration_structures(entries.iter(), [&tlas]);
    }
    Ok(Arc::new(SceneAcceleration {
        tlas,
        meshes,
        fingerprint,
    }))
}

#[test]
fn camera_index_width_preserves_primitive_order_and_winding() {
    // Odd counts exercise the final half-word before wgpu upload padding.
    let tri = |ids| Tri {
        ids,
        object: 0,
        back: false,
        shadow: true,
    };
    for vertices in [3usize, 255, 65535, 65536, 65537, 100_000, 500_000] {
        let hi = vertices - 1;
        let triangles = [tri([hi, 0, 1]), tri([hi, 1, 0]), tri([0, hi / 2, hi])];
        let (format, data) = camera_indices(&triangles, vertices).unwrap();
        let width = if hi <= 65535 { 2 } else { 4 };
        assert_eq!(format.byte_size() as usize, width);
        assert_eq!(data.len(), 9 * width);
        let decoded = data.chunks_exact(width).map(|word| match width {
            2 => u16::from_ne_bytes(word.try_into().unwrap()) as usize,
            _ => u32::from_ne_bytes(word.try_into().unwrap()) as usize,
        });
        assert!(decoded.eq(triangles.iter().flat_map(|t| t.ids)));
        for i in 0..3 {
            let mut ids = [0, 1, 2];
            ids[i] = vertices;
            assert!(camera_indices(&[tri(ids)], vertices).is_err());
        }
    }
}

#[test]
fn compact_local_stream_preserves_bits_and_falls_back_on_overflow() {
    // Non-monotonic global IDs, shared edges and an odd triangle count.
    for count in [4, 65536, 65537] {
        let ids: Vec<_> = (0..count)
            .rev()
            .flat_map(|id| [id, 0, 1])
            .chain([1, 0, 2])
            .collect();
        let positions: Vec<_> = ids.iter().map(|&id| [id as f32, -0.0, 0.25]).collect();
        let packed = local_indices(&positions, ids.into_iter(), &mut vec![u32::MAX; count]);
        if count > 65536 {
            assert!(packed.is_none());
            continue;
        }
        let (vertices, indices) = packed.unwrap();
        assert_eq!(vertices.len(), count);
        assert_eq!(indices.len(), positions.len());
        for (index, p) in indices.into_iter().zip(positions) {
            assert_eq!(
                vertices[index as usize].map(f32::to_bits),
                p.map(f32::to_bits)
            );
        }
    }
    // Triangle soup with no sharing should keep its smaller flat stream.
    assert!(local_indices(&[[0.; 3]; 6], 0..6, &mut [u32::MAX; 6]).is_none());
}
