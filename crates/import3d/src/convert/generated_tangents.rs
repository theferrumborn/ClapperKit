//! Derive bounded per-vertex tangent frames and split opposite-handed seams.
// Same-handed inconsistent bases still require MikkTSpace smoothing.

use rve_scene::scene3d::Vertex3d;

fn normalize(vector: [f64; 3]) -> Option<[f64; 3]> {
    if !vector.iter().all(|v| v.is_finite()) {
        return None;
    }
    let max = vector.into_iter().map(f64::abs).fold(0.0, f64::max);
    if max == 0.0 {
        return None;
    }
    let scaled = vector.map(|v| v / max);
    let length = dot(scaled, scaled).sqrt();
    Some(scaled.map(|v| v / length))
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[derive(Debug)]
pub(super) struct GeneratedTangents {
    pub tangents: Vec<[f32; 4]>,
    pub sources: Vec<u32>,
    pub triangles: Vec<[u32; 3]>,
}

/// Split opposing handedness while rejecting ambiguous same-handed smoothing.
pub(super) fn generate(
    vertices: &[Vertex3d],
    triangles: &[[u32; 3]],
    uvs: &[[f32; 2]],
    max_vertices: usize,
) -> Result<GeneratedTangents, String> {
    if vertices.len() != uvs.len() || vertices.is_empty() {
        return Err("normal texture requires one UV per vertex".into());
    }
    if vertices.len() > max_vertices.min(131_072) || triangles.len() > 65_536 {
        return Err("normal tangent generation exceeds mesh limits".into());
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(vertices.len())
        .map_err(|_| "normal tangent allocation failed".to_string())?;
    result.resize(vertices.len(), None::<[f64; 4]>);
    let mut opposite = Vec::new();
    opposite
        .try_reserve_exact(vertices.len())
        .map_err(|_| "normal tangent allocation failed".to_string())?;
    opposite.resize(vertices.len(), None::<usize>);
    let mut sources = Vec::new();
    sources
        .try_reserve_exact(vertices.len())
        .map_err(|_| "normal tangent allocation failed".to_string())?;
    sources.extend((0..vertices.len()).map(|i| i as u32));
    let mut split_triangles = Vec::new();
    split_triangles
        .try_reserve_exact(triangles.len())
        .map_err(|_| "normal tangent allocation failed".to_string())?;

    for triangle in triangles {
        let indices = triangle.map(|i| i as usize);
        if indices.iter().any(|&i| i >= vertices.len()) {
            return Err("normal tangent triangle index outside vertex array".into());
        }
        let [a, b, c] = indices.map(|i| vertices[i].position);
        let edge_1 = std::array::from_fn::<_, 3, _>(|i| b[i] - a[i]);
        let edge_2 = std::array::from_fn::<_, 3, _>(|i| c[i] - a[i]);
        let edge_max = edge_1
            .into_iter()
            .chain(edge_2)
            .map(f64::abs)
            .fold(0.0, f64::max);
        if !edge_max.is_finite() || edge_max == 0.0 {
            return Err("normal tangent triangle has invalid geometry".into());
        }
        let edge_1 = edge_1.map(|v| v / edge_max);
        let edge_2 = edge_2.map(|v| v / edge_max);
        let area = cross(edge_1, edge_2);
        if dot(area, area) <= 1.0e-24 {
            return Err("normal tangent triangle has degenerate geometry".into());
        }
        let [uv_a, uv_b, uv_c] = indices.map(|i| uvs[i]);
        if [uv_a, uv_b, uv_c].iter().flatten().any(|v| !v.is_finite()) {
            return Err("normal tangent UV is non-finite".into());
        }
        let du1 = f64::from(uv_b[0]) - f64::from(uv_a[0]);
        let dv1 = f64::from(uv_b[1]) - f64::from(uv_a[1]);
        let du2 = f64::from(uv_c[0]) - f64::from(uv_a[0]);
        let dv2 = f64::from(uv_c[1]) - f64::from(uv_a[1]);
        let det = du1 * dv2 - dv1 * du2;
        let uv_max = [du1, dv1, du2, dv2]
            .into_iter()
            .map(f64::abs)
            .fold(0.0, f64::max);
        if uv_max == 0.0 || det.abs() <= 16.0 * f64::EPSILON * uv_max * uv_max {
            return Err("normal tangent triangle has degenerate UVs".into());
        }
        // Divide by determinant sign only; normalization removes its magnitude.
        let orientation = det.signum();
        let tangent = std::array::from_fn(|i| (edge_1[i] * dv2 - edge_2[i] * dv1) * orientation);
        let bitangent = std::array::from_fn(|i| (edge_2[i] * du1 - edge_1[i] * du2) * orientation);
        let bitangent = normalize(bitangent).ok_or("normal tangent bitangent is degenerate")?;
        let tangent_len = dot(tangent, tangent).sqrt();

        let mut split_triangle = [0u32; 3];
        for (corner, index) in indices.into_iter().enumerate() {
            let normal = normalize(vertices[index].normal)
                .ok_or("normal tangent requires a finite nonzero normal")?;
            let projection = dot(normal, tangent);
            let orthogonal = std::array::from_fn(|i| tangent[i] - normal[i] * projection);
            if dot(orthogonal, orthogonal).sqrt() <= tangent_len * 1.0e-8 {
                return Err("normal tangent is parallel to vertex normal".into());
            }
            let unit = normalize(orthogonal).ok_or("normal tangent is degenerate")?;
            let handedness = dot(cross(normal, unit), bitangent);
            if handedness.abs() <= 1.0e-8 {
                return Err("normal tangent handedness is ambiguous".into());
            }
            let value = [unit[0], unit[1], unit[2], handedness.signum()];
            let output = match result[index] {
                None => {
                    result[index] = Some(value);
                    index
                }
                Some(first) if first[3] == value[3] => index,
                Some(_) => match opposite[index] {
                    Some(existing) => existing,
                    None => {
                        if result.len() >= max_vertices.min(131_072) {
                            return Err("normal tangent seam exceeds vertex limit".into());
                        }
                        result
                            .try_reserve(1)
                            .map_err(|_| "normal tangent allocation failed".to_string())?;
                        sources
                            .try_reserve(1)
                            .map_err(|_| "normal tangent allocation failed".to_string())?;
                        let new = result.len();
                        result.push(Some(value));
                        sources.push(index as u32);
                        opposite[index] = Some(new);
                        new
                    }
                },
            };
            if let Some(previous) = result[output]
                && (previous[3] != value[3]
                    || (0..3).any(|i| (previous[i] - value[i]).abs() > 1.0e-6))
            {
                // Identical handedness can still need the MikkTSpace smoothing rule.
                return Err("normal tangents require MikkTSpace smoothing".into());
            }
            split_triangle[corner] = output as u32;
        }
        split_triangles.push(split_triangle);
    }

    let mut tangents = Vec::new();
    tangents
        .try_reserve_exact(result.len())
        .map_err(|_| "normal tangent allocation failed".to_string())?;
    for (index, value) in result.into_iter().enumerate() {
        // Unreferenced vertices never affect shading but still need finite data.
        let value = match value {
            Some(value) => value,
            None => {
                let n = normalize(vertices[sources[index] as usize].normal)
                    .ok_or("normal tangent requires a finite nonzero normal")?;
                let axis = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
                    [1.0, 0.0, 0.0]
                } else if n[1].abs() <= n[2].abs() {
                    [0.0, 1.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                };
                let t = normalize(cross(axis, n)).ok_or("normal tangent is degenerate")?;
                [t[0], t[1], t[2], 1.0]
            }
        };
        tangents.push(value.map(|v| v as f32));
    }
    Ok(GeneratedTangents {
        tangents,
        sources,
        triangles: split_triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f64, y: f64) -> Vertex3d {
        Vertex3d {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            color: [1.0; 4],
        }
    }

    #[test]
    fn planar_quad_and_mirrored_uvs_have_signed_frames() {
        let vertices = [
            vertex(0.0, 0.0),
            vertex(1.0, 0.0),
            vertex(0.0, 1.0),
            vertex(1.0, 1.0),
        ];
        let triangles = [[0, 1, 2], [1, 3, 2]];
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        assert_eq!(
            generate(&vertices, &triangles, &uv, 131_072)
                .unwrap()
                .tangents,
            vec![[1.0, 0.0, 0.0, 1.0]; 4]
        );
        let mirrored = uv.map(|[u, v]| [-u, v]);
        assert_eq!(
            generate(&vertices, &triangles, &mirrored, 131_072)
                .unwrap()
                .tangents,
            vec![[-1.0, 0.0, 0.0, -1.0]; 4]
        );
    }

    #[test]
    fn opposite_handedness_shared_vertex_is_split() {
        let vertices = [
            vertex(0.0, 0.0),
            vertex(1.0, 0.0),
            vertex(0.0, 1.0),
            vertex(1.0, 0.0),
            vertex(0.0, 1.0),
        ];
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.0, 1.0], [1.0, 0.0]];
        let triangles = [[0, 1, 2], [0, 3, 4]];
        let result = generate(&vertices, &triangles, &uv, 6).unwrap();
        assert_eq!(result.sources, [0, 1, 2, 3, 4, 0]);
        assert_eq!(result.triangles, [[0, 1, 2], [5, 3, 4]]);
        assert_eq!(result.tangents[0][3], 1.0);
        assert_eq!(result.tangents[5][3], -1.0);
        assert!(
            generate(&vertices, &triangles, &uv, 5)
                .unwrap_err()
                .contains("vertex limit")
        );
    }

    #[test]
    fn invalid_and_ambiguous_shared_frames_are_rejected() {
        let vertices = [
            vertex(0.0, 0.0),
            vertex(1.0, 0.0),
            vertex(0.0, 1.0),
            vertex(1.0, 0.0),
            vertex(0.0, 1.0),
        ];
        let uv = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.0, 1.0], [-1.0, 0.0]];
        assert!(
            generate(&vertices, &[[0, 1, 2], [0, 3, 4]], &uv, 131_072)
                .unwrap_err()
                .contains("MikkTSpace")
        );
        assert!(
            generate(&vertices, &[[0, 1, 2]], &[[0.0; 2]; 5], 131_072)
                .unwrap_err()
                .contains("UV")
        );
        assert!(
            generate(&vertices, &[[0, 1, 9]], &uv, 131_072)
                .unwrap_err()
                .contains("index")
        );
        assert!(generate(&vertices, &[[0, 1, 2]], &uv[..4], 131_072).is_err());
    }
}
