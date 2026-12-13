//! Admit glTF linear vertex colors and retain the native renderer's sRGB convention.
use super::{ConvertLimits, Raw, Res, bad, over, srgb, unsup};
use gltf::Accessor;
use gltf::accessor::{DataType, Dimensions};
use gltf::material::AlphaMode;

/// Read source-indexed COLOR_0 before any geometry or skin deindexing.
///
/// glTF stores linear RGB while native Vertex3d stores encoded sRGB. Alpha is
/// linear and retained in every mode. The native shader ignores it for OPAQUE,
/// uses it in the mask predicate for MASK, and blends it for BLEND.
pub(super) fn read(
    buffers: &[Vec<u8>],
    accessor: &Accessor<'_>,
    vertex_count: usize,
    _alpha_mode: AlphaMode,
    limits: &ConvertLimits,
) -> Res<Vec<[f32; 4]>> {
    let components: usize = match accessor.dimensions() {
        Dimensions::Vec3 => 3,
        Dimensions::Vec4 => 4,
        _ => return Err(unsup("COLOR_0 must be VEC3 or VEC4")),
    };
    let bytes_per_component: usize = match (accessor.data_type(), accessor.normalized()) {
        (DataType::F32, false) => 4,
        (DataType::U8, true) => 1,
        (DataType::U16, true) => 2,
        _ => {
            return Err(unsup(
                "COLOR_0 must use float or normalized unsigned byte/short",
            ));
        }
    };
    let maximum = limits
        .source
        .max_declared_vertices
        .min(rve_scene::scene3d::SourceLimits3d::default().max_declared_vertices);
    if accessor.count() != vertex_count {
        return Err(bad("COLOR_0 count differs from POSITION"));
    }
    let size = components
        .checked_mul(bytes_per_component)
        .ok_or_else(|| over("COLOR_0 element size overflow"))?;
    // Raw verifies the buffer view, stride, sparse flag and source count before allocation.
    let raw = Raw::new(buffers, accessor, size, maximum)?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(raw.count)
        .map_err(|_| over("COLOR_0 allocation failed"))?;
    for index in 0..raw.count {
        let bytes = raw.get(index)?;
        let mut color = [1.0_f32; 4];
        for (slot, chunk) in color
            .iter_mut()
            .zip(bytes.chunks_exact(bytes_per_component))
        {
            *slot = match accessor.data_type() {
                DataType::F32 => {
                    f32::from_le_bytes(chunk.try_into().map_err(|_| bad("short COLOR_0 float"))?)
                }
                DataType::U8 => f32::from(chunk[0]) / 255.0,
                DataType::U16 => {
                    f32::from(u16::from_le_bytes(
                        chunk.try_into().map_err(|_| bad("short COLOR_0 u16"))?,
                    )) / 65535.0
                }
                _ => return Err(unsup("unsupported COLOR_0 component type")),
            };
            if !slot.is_finite() || !(0.0..=1.0).contains(slot) {
                return Err(bad("COLOR_0 components must be finite and in [0,1]"));
            }
        }
        // Only RGB is transfer encoded; alpha remains a linear coverage factor.
        for channel in &mut color[..3] {
            *channel = srgb(*channel);
        }
        result.push(color);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn accessor_document(
        component: u32,
        normalized: bool,
        kind: &str,
        count: usize,
        stride: Option<usize>,
        length: usize,
    ) -> gltf::Gltf {
        let mut view = json!({"buffer":0,"byteLength":length});
        if let Some(stride) = stride {
            view["byteStride"] = json!(stride);
        }
        let mut accessor =
            json!({"bufferView":0,"componentType":component,"count":count,"type":kind});
        if normalized {
            accessor["normalized"] = json!(true);
        }
        let doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":length}],
            "bufferViews":[view],"accessors":[accessor]});
        gltf::Gltf::from_slice(&serde_json::to_vec(&doc).unwrap()).unwrap()
    }

    #[test]
    fn rgb_float_encodes_linear_midtones_and_defaults_alpha() {
        let document = accessor_document(5126, false, "VEC3", 1, None, 12);
        let accessor = document.document.accessors().next().unwrap();
        let bytes: Vec<u8> = [0.25_f32, 0.5, 1.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let result = read(
            &[bytes],
            &accessor,
            1,
            AlphaMode::Opaque,
            &ConvertLimits::default(),
        )
        .unwrap();
        assert!((result[0][0] - 0.537_098_7).abs() < 1e-6);
        assert!((result[0][1] - 0.735_356_9).abs() < 1e-6);
        assert!((result[0][2] - 1.0).abs() < 1e-6);
        assert_eq!(result[0][3], 1.0);
    }

    #[test]
    fn normalized_integer_rgba_uses_stride_and_keeps_alpha() {
        let document = accessor_document(5121, true, "VEC4", 2, Some(8), 16);
        let accessor = document.document.accessors().next().unwrap();
        let bytes = vec![128, 64, 0, 17, 9, 9, 9, 9, 255, 0, 255, 128, 8, 8, 8, 8];
        let result = read(
            &[bytes],
            &accessor,
            2,
            AlphaMode::Blend,
            &ConvertLimits::default(),
        )
        .unwrap();
        assert!((result[0][0] - srgb(128.0 / 255.0)).abs() < 1e-7);
        assert_eq!(result[0][3], 17.0 / 255.0);
        assert_eq!(result[1][3], 128.0 / 255.0);
        assert_eq!(result[1][1], 0.0);

        let document = accessor_document(5123, true, "VEC4", 1, None, 8);
        let accessor = document.document.accessors().next().unwrap();
        let bytes: Vec<u8> = [32768_u16, 65535, 0, 16384]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let result = read(
            &[bytes],
            &accessor,
            1,
            AlphaMode::Mask,
            &ConvertLimits::default(),
        )
        .unwrap();
        assert!((result[0][0] - srgb(32768.0 / 65535.0)).abs() < 1e-7);
        assert_eq!(result[0][3], 16384.0 / 65535.0);
    }

    #[test]
    fn malformed_count_range_and_buffer_fail_closed() {
        let document = accessor_document(5126, false, "VEC4", 1, None, 16);
        let accessor = document.document.accessors().next().unwrap();
        assert!(
            read(
                &[vec![0; 16]],
                &accessor,
                2,
                AlphaMode::Opaque,
                &ConvertLimits::default()
            )
            .is_err()
        );
        assert!(
            read(
                &[vec![0; 8]],
                &accessor,
                1,
                AlphaMode::Opaque,
                &ConvertLimits::default()
            )
            .is_err()
        );
        let bytes: Vec<u8> = [1.1_f32, 0.0, 0.0, 1.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        assert!(
            read(
                &[bytes],
                &accessor,
                1,
                AlphaMode::Opaque,
                &ConvertLimits::default()
            )
            .is_err()
        );
        let bytes: Vec<u8> = [0.0_f32, f32::NAN, 0.0, 1.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        assert!(
            read(
                &[bytes],
                &accessor,
                1,
                AlphaMode::Opaque,
                &ConvertLimits::default()
            )
            .is_err()
        );
        let document = accessor_document(5121, false, "VEC4", 1, None, 4);
        let accessor = document.document.accessors().next().unwrap();
        assert!(
            read(
                &[vec![0; 4]],
                &accessor,
                1,
                AlphaMode::Opaque,
                &ConvertLimits::default()
            )
            .is_err()
        );
    }
}
