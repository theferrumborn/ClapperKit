//! Asset-specific GLB-to-scene study; this is not a general glTF importer.
// The input is the locally retained CC0 Quaternius Man asset documented in
// examples/horseback-3d/ATTRIBUTION.md. Output is a new editable scene file.
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::{Read, Write},
    path::Path,
};

fn uint(value: &Value, field: &str) -> usize {
    value[field].as_u64().expect(field) as usize
}

// Decode only the non-sparse accessors used by these two fixed asset families.
fn accessor(doc: &Value, binary: &[u8], index: usize) -> Vec<Vec<f64>> {
    let access = &doc["accessors"][index];
    assert!(
        access.get("sparse").is_none(),
        "sparse accessors unsupported"
    );
    let view = &doc["bufferViews"][uint(access, "bufferView")];
    assert_eq!(view["buffer"].as_u64().unwrap_or(0), 0);
    let components = match access["type"].as_str().unwrap() {
        "SCALAR" => 1,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => panic!("unsupported accessor type"),
    };
    let component = uint(access, "componentType");
    let width = match component {
        5126 => 4,
        5125 => 4,
        5123 => 2,
        _ => panic!("unsupported component"),
    };
    assert!(!access["normalized"].as_bool().unwrap_or(false));
    let count = uint(access, "count");
    assert!(count <= 131_072);
    let stride = view["byteStride"]
        .as_u64()
        .unwrap_or((components * width) as u64) as usize;
    assert!(stride >= components * width);
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + access["byteOffset"].as_u64().unwrap_or(0) as usize;
    let view_end = view["byteOffset"].as_u64().unwrap_or(0) as usize + uint(view, "byteLength");
    let end = if count == 0 {
        start
    } else {
        start
            .checked_add((count - 1) * stride + components * width)
            .unwrap()
    };
    assert!(end <= binary.len() && end <= view_end);
    (0..count)
        .map(|i| {
            (0..components)
                .map(|j| {
                    let at = start + i * stride + j * width;
                    if component == 5126 {
                        f32::from_le_bytes(binary[at..at + 4].try_into().unwrap()) as f64
                    } else if component == 5125 {
                        u32::from_le_bytes(binary[at..at + 4].try_into().unwrap()) as f64
                    } else {
                        u16::from_le_bytes(binary[at..at + 2].try_into().unwrap()) as f64
                    }
                })
                .collect()
        })
        .collect()
}

// Replace the procedural tree clusters with one fixed, untextured Kenney GLB.
// This remains an asset-specific study, not a general-purpose glTF importer.
fn replace_park_trees(scene: &mut Value, path: &Path, natural: bool) -> Result<(), Box<dyn Error>> {
    let mut file = Vec::new();
    fs::File::open(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut file)?;
    assert!(file.len() >= 28 && file.len() <= 1024 * 1024);
    assert_eq!(&file[..4], b"glTF");
    let word = |i: usize| u32::from_le_bytes(file[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(word(4), 2);
    assert_eq!(word(8), file.len());
    let end = 20_usize.checked_add(word(12)).unwrap();
    assert!(end + 8 <= file.len());
    assert_eq!(&file[16..20], b"JSON");
    assert_eq!(&file[end + 4..end + 8], b"BIN\0");
    assert_eq!(end + 8 + word(end), file.len());
    let doc: Value = serde_json::from_slice(&file[20..end])?;
    assert!(
        doc["extensionsRequired"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert!(doc["images"].as_array().is_none_or(Vec::is_empty));
    let node = &doc["nodes"][1];
    assert_eq!(node["mesh"], 0);
    assert_eq!(node["rotation"], json!([0, 0, 0, 1]));
    assert_eq!(node["scale"], json!([1, 1, 1]));
    let offset = vector(node, "translation", &[0., 0., 0.]);
    let binary = &file[end + 8..];
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for primitive in doc["meshes"][0]["primitives"].as_array().unwrap() {
        assert_eq!(primitive["mode"], 4);
        let positions = accessor(&doc, binary, uint(&primitive["attributes"], "POSITION"));
        let normals = accessor(&doc, binary, uint(&primitive["attributes"], "NORMAL"));
        assert_eq!(positions.len(), normals.len());
        let material = &doc["materials"][uint(primitive, "material")];
        // This optional art direction changes source colors intentionally; it is
        // not a glTF material or color-space conversion.
        let color = if natural {
            match material["name"].as_str() {
                Some("leafsGreen") => json!([0.23, 0.42, 0.19, 1.0]),
                Some("woodBark") => json!([0.30, 0.19, 0.11, 1.0]),
                _ => material["pbrMetallicRoughness"]["baseColorFactor"].clone(),
            }
        } else {
            material["pbrMetallicRoughness"]["baseColorFactor"].clone()
        };
        let base = vertices.len();
        for (p, n) in positions.iter().zip(&normals) {
            let normal = unit3([n[0], n[1], n[2]]);
            vertices.push(json!({"position":[p[0]+offset[0],p[1]+offset[1],p[2]+offset[2]],"normal":normal,"color":color}));
        }
        let indices = accessor(&doc, binary, uint(primitive, "indices"));
        assert_eq!(indices.len() % 3, 0);
        for tri in indices.chunks_exact(3) {
            let ids = [tri[0][0] as usize, tri[1][0] as usize, tri[2][0] as usize];
            assert!(ids.iter().all(|i| *i < positions.len()));
            triangles.push(json!([base + ids[0], base + ids[1], base + ids[2]]));
        }
    }
    let native = &mut scene["layers"][0]["content"]["scene"];
    native["meshes"].as_array_mut().unwrap().push(json!({"id":"kenney-tree","source":{"type":"indexed","vertices":vertices,"triangles":triangles}}));
    native["materials"].as_array_mut().unwrap().push(json!({"id":"kenney-tree","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":0.85,"specular_rgb":[0.03,0.03,0.03],"shininess":12,"cull":"none"}));
    let objects = native["objects"].as_array_mut().unwrap();
    let positions: Vec<Value> = objects
        .iter()
        .filter(|o| {
            o["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("tree-") && id.ends_with("-trunk"))
        })
        .map(|o| o["transform"]["translation"].clone())
        .collect();
    objects.retain(|o| !o["id"].as_str().is_some_and(|id| id.starts_with("tree-")));
    for (index, p) in positions.iter().enumerate() {
        // The imported mesh bottom is y=-0.05, so raise this known asset to ground.
        let scale = if natural { 3.5 } else { 2.0 };
        let y = if natural { 0.05 * scale } else { 0.0 };
        objects.push(json!({"id":format!("kenney-tree-{index}"),"mesh":"kenney-tree","material":"kenney-tree","transform":{"translation":[p[0],y,p[2]],"rotation_xyzw":[0,0,0,1],"scale":[scale,scale,scale]},"animations":{"translation":[],"rotation":[],"scale":[]},"casts_shadow":true,"receives_shadow":false}));
    }
    Ok(())
}

fn vector(node: &Value, key: &str, fallback: &[f64]) -> Vec<f64> {
    node.get(key)
        .map(|v| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect()
        })
        .unwrap_or_else(|| fallback.to_vec())
}

fn unit(mut q: Vec<f64>) -> Vec<f64> {
    assert_eq!(q.len(), 4);
    let length = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    assert!(length.is_finite() && length > 1e-12);
    for value in &mut q {
        *value /= length;
    }
    q
}

// Normalize authored foliage normals before the scene validator checks them.
fn unit3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    assert!(n.is_finite() && n > 1e-12);
    [v[0] / n, v[1] / n, v[2] / n]
}

// Build an editable stylized park from actual 3D geometry; no background plate is used.
fn add_park(scene: &mut Value) {
    // The sky is a scene color; all visible park structures are 3D meshes.
    scene["background"] = json!([0.56, 0.69, 0.76, 1]);
    let native = &mut scene["layers"][0]["content"]["scene"];
    // Roughly 0.08 units per frame is estimated from the source stance phases;
    // this is not inverse kinematics or a guarantee against foot sliding.
    native["objects"][0]["animations"]["translation"][0]["keyframes"][1]["value"] = json!(0.68);
    for key in native["camera"]["animations"]["translation"][1]["keyframes"]
        .as_array_mut()
        .unwrap()
    {
        let frame = key["frame"].as_u64().unwrap() as f64;
        let z = key["value"].as_f64().unwrap() + 4.68 * frame / 71.0;
        key["value"] = json!(z);
    }
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    // Individual paving stones are one bounded indexed mesh, with physical gaps.
    for row in 0..40 {
        for col in 0..6 {
            let x = -1.8 + f64::from(col) * 0.6;
            let z = -15.0 + f64::from(row) * 0.5;
            let shade = 0.82 + f64::from((row * 17 + col * 11) % 9) * 0.013;
            let base = vertices.len();
            for p in [
                [x, 0.0, z],
                [x + 0.575, 0.0, z],
                [x, 0.0, z + 0.475],
                [x + 0.575, 0.0, z + 0.475],
            ] {
                vertices.push(json!({"position":p,"normal":[0,1,0],"color":[shade,shade,shade,1]}));
            }
            triangles.push(json!([base, base + 2, base + 1]));
            triangles.push(json!([base + 1, base + 2, base + 3]));
        }
    }
    // A deterministic leaf mesh replaces smooth canopy blobs with real triangles.
    let mut seed = 0x5a17_93d1_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(seed >> 8) / f64::from(1_u32 << 24)
    };
    let mut leaf_vertices = Vec::new();
    let mut leaf_triangles = Vec::new();
    for _ in 0..144 {
        let center = loop {
            let point = [
                2.0 * random() - 1.0,
                2.0 * random() - 1.0,
                2.0 * random() - 1.0,
            ];
            if point.iter().map(|v| v * v).sum::<f64>() <= 1.0 {
                break point;
            }
        };
        let angle = random() * std::f64::consts::TAU;
        let length = 0.11 + 0.08 * random();
        let width = 0.045 + 0.035 * random();
        let along = [
            angle.cos() * length,
            (random() - 0.5) * 0.12,
            angle.sin() * length,
        ];
        let side = [-angle.sin() * width, 0., angle.cos() * width];
        let normal = unit3([
            -along[1] * side[2],
            along[0] * side[2] - along[2] * side[0],
            along[1] * side[0],
        ]);
        let shade = 0.72 + 0.28 * random();
        let base = leaf_vertices.len();
        for sign in [1., -1.] {
            leaf_vertices.push(json!({"position":[center[0]+sign*along[0],center[1]+sign*along[1],center[2]+sign*along[2]],"normal":normal,"color":[shade,shade,shade,1]}));
        }
        for sign in [1., -1.] {
            leaf_vertices.push(json!({"position":[center[0]+sign*side[0],center[1],center[2]+sign*side[2]],"normal":normal,"color":[shade,shade,shade,1]}));
        }
        leaf_triangles.push(json!([base, base + 2, base + 1]));
        leaf_triangles.push(json!([base, base + 1, base + 3]));
    }
    let meshes = native["meshes"].as_array_mut().unwrap();
    meshes.push(json!({"id":"paving","source":{"type":"indexed","vertices":vertices,"triangles":triangles}}));
    meshes.push(json!({"id":"park-box","source":{"type":"box","size":[1,1,1]}}));
    meshes.push(json!({"id":"park-canopy","source":{"type":"indexed","vertices":leaf_vertices,"triangles":leaf_triangles}}));
    meshes.push(json!({"id":"park-globe","source":{"type":"uv_sphere","radius":1,"longitudes":12,"latitudes":8}}));
    let material = |id: &str, color: [f64; 4]| {
        json!({"id":id,"base_rgba":color,
        "alpha":{"type":"opaque"},"diffuse":0.85,"specular_rgb":[0.03,0.03,0.03],"shininess":12,"cull":"none"})
    };
    let materials = native["materials"].as_array_mut().unwrap();
    materials.push(material("stone", [0.63, 0.59, 0.5, 1.]));
    materials.push(material("bark", [0.29, 0.18, 0.10, 1.]));
    materials.push(material("leaf-light", [0.24, 0.40, 0.18, 1.]));
    materials.push(material("leaf-dark", [0.12, 0.29, 0.13, 1.]));
    materials.push(material("wood", [0.45, 0.26, 0.13, 1.]));
    materials.push(material("metal", [0.12, 0.14, 0.15, 1.]));
    materials.push(material("lamp", [0.95, 0.78, 0.45, 1.]));
    // Mesh instances use world-space transforms and share a small number of meshes.
    let object = |id: String,
                  mesh: &str,
                  mat: &str,
                  xyz: [f64; 3],
                  scale: [f64; 3],
                  casts: bool,
                  receives: bool| {
        json!({"id":id,"mesh":mesh,"material":mat,"transform":{"translation":xyz,"rotation_xyzw":[0,0,0,1],"scale":scale},
            "animations":{"translation":[],"rotation":[],"scale":[]},"casts_shadow":casts,"receives_shadow":receives})
    };
    let objects = native["objects"].as_array_mut().unwrap();
    objects[0]["casts_shadow"] = json!(true);
    objects[0]["receives_shadow"] = json!(true);
    objects[1]["receives_shadow"] = json!(true);
    objects[1]["transform"]["scale"] = json!([2, 1, 2]);
    objects.push(object(
        "park-paving".into(),
        "paving",
        "stone",
        [0., -0.015, 0.],
        [1., 1., 1.],
        false,
        true,
    ));
    let mut tree_positions: Vec<_> = [-1., 1.]
        .into_iter()
        .flat_map(|side| {
            [-13., -9., -5., -1., 3.]
                .into_iter()
                .map(move |z| (side * 6.7, z))
        })
        .collect();
    // Close the far end of the park without placing scenery in the camera orbit.
    tree_positions.extend([-6., -3., 3., 6.].into_iter().map(|x| (x, 6.5)));
    for (index, (x, z)) in tree_positions.into_iter().enumerate() {
        objects.push(object(
            format!("tree-{index}-trunk"),
            "park-box",
            "bark",
            [x, 1.35, z],
            [0.28, 2.7, 0.28],
            true,
            false,
        ));
        // A shaded low-poly inner crown anchors the individual outer leaves.
        objects.push(object(
            format!("tree-{index}-inner-crown"),
            "park-globe",
            "leaf-dark",
            [x, 3.35, z],
            [1.4, 0.9, 1.25],
            true,
            false,
        ));
        // Angled branch geometry supports the clustered foliage from both sides.
        for (branch, sign) in [-1.0_f64, 1.0].into_iter().enumerate() {
            let angle = -sign * 0.48;
            let mut b = object(
                format!("tree-{index}-branch-{branch}"),
                "park-box",
                "bark",
                [x + sign * 0.32, 2.25, z],
                [0.14, 1.45, 0.14],
                true,
                false,
            );
            b["transform"]["rotation_xyzw"] = json!([0, 0, (angle / 2.).sin(), (angle / 2.).cos()]);
            objects.push(b);
        }
        for (part, (dx, dy, dz, sc)) in [
            (-0.8, 3.1, 0., 1.0),
            (0.8, 3.2, 0.2, 1.05),
            (0., 3.9, -0.2, 1.15),
        ]
        .into_iter()
        .enumerate()
        {
            let mat = if (index + part) % 2 == 0 {
                "leaf-light"
            } else {
                "leaf-dark"
            };
            objects.push(object(
                format!("tree-{index}-crown-{part}"),
                "park-canopy",
                mat,
                [x + dx, dy, z + dz],
                [1.3 * sc, 0.95 * sc, 1.15 * sc],
                true,
                false,
            ));
        }
    }
    // Benches and lamps make the space legible from several sides of the orbit.
    for (i, x) in [-3.1, 3.1].into_iter().enumerate() {
        // Separate planks, back rails and supports form an actual 3D park bench.
        for (part, dx, y, z, scale) in [
            ("seat-a", -0.21, 0.48, -7.0, [0.17, 0.10, 1.5]),
            ("seat-b", 0.0, 0.48, -7.0, [0.17, 0.10, 1.5]),
            ("seat-c", 0.21, 0.48, -7.0, [0.17, 0.10, 1.5]),
            ("back-a", -0.29, 0.68, -7.0, [0.10, 0.14, 1.5]),
            ("back-b", -0.29, 0.88, -7.0, [0.10, 0.14, 1.5]),
            ("back-c", -0.29, 1.08, -7.0, [0.10, 0.14, 1.5]),
            ("leg-a", 0.0, 0.22, -6.5, [0.12, 0.44, 0.12]),
            ("leg-b", 0.0, 0.22, -7.5, [0.12, 0.44, 0.12]),
        ] {
            objects.push(object(
                format!("bench-{i}-{part}"),
                "park-box",
                "wood",
                [x + dx, y, z],
                scale,
                true,
                false,
            ));
        }
        // Keep lamp poles outside the entire camera path, not just key views.
        let lamp_x = if x < 0.0 { -5.8 } else { 5.8 };
        for (j, z) in [-11., -1.].into_iter().enumerate() {
            objects.push(object(
                format!("light-{i}-{j}-pole"),
                "park-box",
                "metal",
                [lamp_x, 1.45, z],
                [0.10, 2.9, 0.10],
                true,
                false,
            ));
            objects.push(object(
                format!("light-{i}-{j}-glass"),
                "park-globe",
                "lamp",
                [lamp_x, 3.0, z],
                [0.22, 0.25, 0.22],
                false,
                false,
            ));
        }
    }
    // Directional shadow maps, rather than painted contact shapes, provide grounding.
    let sun = &mut native["lights"][0];
    let angle = -56_f64.to_radians();
    sun["rotation_xyzw"] = json!([(angle / 2.).sin(), 0, 0, (angle / 2.).cos()]);
    sun["shadow"] = json!({"type":"orthographic","origin":[0,7,0],"origin_translation_tracks":[],
        "vertical_span":10,"near":0.1,"far":24,"resolution":2048,"bias_ndc":0.001,"filter":"pcf3x3"});
    native["ambient_rgb"] = json!([0.58, 0.58, 0.58]);
    native["lights"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"rear-fill",
        "rotation_xyzw":[0,1,0,0],"rotation_keys":[],"linear_rgb":[0.66,0.76,1.0],
        "intensity":0.28,"intensity_keys":[],"shadow":{"type":"none"}}));
    // Four spatial samples are requested for smoother geometry edges.
    native["samples"] = json!("fixed4");
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    assert!(
        args.len() == 3
            || (args.len() == 4 && args[3] == "--park")
            || ((args.len() == 5 || (args.len() == 6 && args[5] == "--natural"))
                && args[3] == "--park-kenney"),
        "usage: quaternius_walk_scene input.glb new-scene.json [--park | --park-kenney tree.glb [--natural]]"
    );
    // Bound the read itself, even if the asset changes while it is opened.
    let mut file = Vec::new();
    fs::File::open(&args[1])?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut file)?;
    assert!(file.len() <= 8 * 1024 * 1024 && file.len() >= 28);
    assert_eq!(&file[..4], b"glTF");
    let u32at = |i: usize| u32::from_le_bytes(file[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(u32at(4), 2);
    assert_eq!(u32at(8), file.len());
    let json_len = u32at(12);
    assert_eq!(&file[16..20], b"JSON");
    let json_end = 20_usize.checked_add(json_len).unwrap();
    assert!(json_end + 8 <= file.len());
    assert_eq!(&file[json_end + 4..json_end + 8], b"BIN\0");
    let bin_len = u32at(json_end);
    assert_eq!(json_end + 8 + bin_len, file.len());
    let doc: Value = serde_json::from_slice(&file[20..json_end])?;
    assert!(
        doc["extensionsRequired"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let binary = &file[json_end + 8..];
    let nodes = doc["nodes"].as_array().unwrap();
    let skin = &doc["skins"][0];
    let original: Vec<usize> = skin["joints"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    let inverse = accessor(&doc, binary, uint(skin, "inverseBindMatrices"));
    assert_eq!(original.len(), inverse.len());
    let mut parents = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        if let Some(children) = node["children"].as_array() {
            for child in children {
                let c = child.as_u64().unwrap() as usize;
                assert!(parents[c].replace(i).is_none());
            }
        }
    }
    // Include non-joint ancestors so the GLB's armature rotation and scale are preserved.
    let mut ids = original.clone();
    for id in original.iter().copied() {
        let mut next = parents[id];
        while let Some(p) = next {
            if !ids.contains(&p) {
                ids.push(p);
            }
            next = parents[p];
        }
    }
    assert!(ids.len() <= 1024);
    let indexes: BTreeMap<_, _> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let identity = vec![
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    let animation = doc["animations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "HumanArmature|Man_Walk")
        .unwrap();
    type JointTracks = BTreeMap<(usize, String), Vec<(usize, Vec<f64>)>>;
    let mut tracks: JointTracks = BTreeMap::new();
    for channel in animation["channels"].as_array().unwrap() {
        let target = uint(&channel["target"], "node");
        if !indexes.contains_key(&target) {
            continue;
        }
        let path = channel["target"]["path"].as_str().unwrap();
        assert!(path == "rotation" || path == "translation");
        let sampler = &animation["samplers"][uint(channel, "sampler")];
        assert_eq!(
            sampler["interpolation"].as_str().unwrap_or("LINEAR"),
            "LINEAR"
        );
        let times = accessor(&doc, binary, uint(sampler, "input"));
        let values = accessor(&doc, binary, uint(sampler, "output"));
        assert_eq!(times.len(), values.len());
        let mut keys = Vec::new();
        // This asset samples its walk on a 24 fps grid. Repeat three cycles; the
        // endpoint is omitted at each seam, so no duplicate animation key is emitted.
        for cycle in 0..3 {
            for (time, value) in times.iter().zip(&values) {
                let t = time[0] * 24.;
                let frame = t.round() as usize;
                assert!((t - frame as f64).abs() < 1e-3 && frame <= 25);
                if frame < 25 && cycle * 25 + frame < 72 {
                    keys.push((cycle * 25 + frame, value.clone()));
                }
            }
        }
        assert!(tracks.insert((target, path.to_owned()), keys).is_none());
    }
    let mut joints = Vec::new();
    for (slot, &id) in ids.iter().enumerate() {
        let node = &nodes[id];
        assert!(node.get("matrix").is_none());
        let mut translation = Vec::new();
        let mut rotation = Vec::new();
        if let Some(keys) = tracks.get(&(id, "translation".into())) {
            for axis in 0..3 {
                translation.push(json!({"axis":(["x","y","z"][axis]),"keyframes":keys.iter().map(|(frame,v)| json!({"frame":frame,"value":v[axis],"easing":{"type":"linear"}})).collect::<Vec<_>>() }));
            }
        }
        if let Some(keys) = tracks.get(&(id, "rotation".into())) {
            rotation = keys.iter().map(|(frame,q)| json!({"frame":frame,"value_xyzw":unit(q.clone()),"easing":{"type":"linear"}})).collect();
        }
        joints.push(json!({"parent":parents[id].map(|p| indexes[&p]),
            "transform":{"translation":vector(node,"translation",&[0.,0.,0.]),"rotation_xyzw":unit(vector(node,"rotation",&[0.,0.,0.,1.])),"scale":vector(node,"scale",&[1.,1.,1.])},
            "animations":{"translation":translation,"rotation":rotation,"scale":[]},
            "inverse_bind":if slot < inverse.len() { inverse[slot].clone() } else { identity.clone() }}));
    }
    // Merge material primitives into one mesh using their original vertex colors.
    let mut vertices = Vec::new();
    let mut influences = Vec::new();
    let mut triangles = Vec::new();
    for primitive in doc["meshes"][0]["primitives"].as_array().unwrap() {
        let attrs = &primitive["attributes"];
        let positions = accessor(&doc, binary, uint(attrs, "POSITION"));
        let normals = accessor(&doc, binary, uint(attrs, "NORMAL"));
        let ji = accessor(&doc, binary, uint(attrs, "JOINTS_0"));
        let weights = accessor(&doc, binary, uint(attrs, "WEIGHTS_0"));
        assert_eq!(positions.len(), normals.len());
        assert_eq!(positions.len(), ji.len());
        assert_eq!(positions.len(), weights.len());
        let color = &doc["materials"][uint(primitive, "material")]["pbrMetallicRoughness"]["baseColorFactor"];
        let color = if color.is_array() {
            color.clone()
        } else {
            json!([1, 1, 1, 1])
        };
        let offset = vertices.len();
        for i in 0..positions.len() {
            vertices.push(json!({"position":positions[i],"normal":normals[i],"color":color}));
            // glTF joint accessors are integers; preserve integer wire types in the scene.
            let indices: Vec<u16> = ji[i].iter().map(|v| *v as u16).collect();
            influences.push(json!({"joints":indices,"weights":weights[i]}));
        }
        let indices = accessor(&doc, binary, uint(primitive, "indices"));
        assert_eq!(indices.len() % 3, 0);
        for t in indices.chunks_exact(3) {
            triangles.push(json!([
                offset + t[0][0] as usize,
                offset + t[1][0] as usize,
                offset + t[2][0] as usize
            ]));
        }
    }
    let linear = json!({"type":"linear"});
    // The camera follows the translating character through a 270-degree 3D arc.
    let mut camera_x = Vec::new();
    let mut camera_z = Vec::new();
    let mut camera_rotation = Vec::new();
    for frame in 0..72 {
        let t = f64::from(frame) / 71.0;
        let angle = -std::f64::consts::FRAC_PI_2 + t * 1.5 * std::f64::consts::PI;
        let center_z = -5.0 + t;
        camera_x.push(json!({"frame":frame,"value":4.0*angle.sin(),"easing":linear}));
        camera_z.push(json!({"frame":frame,"value":center_z+4.0*angle.cos(),"easing":linear}));
        camera_rotation.push(json!({"frame":frame,"value_xyzw":[0,(angle/2.0).sin(),0,(angle/2.0).cos()],"easing":linear}));
    }
    let walk_translation = json!([{"axis":"z","keyframes":[
        {"frame":0,"value":-5.0,"easing":linear},{"frame":71,"value":-4.0,"easing":linear}
    ]}]);
    let scene = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":"quaternius native walk study","width":1920,"height":1080,
    "fps":{"numerator":24,"denominator":1},"duration_frames":72,"background":[0.12,0.18,0.26,1],"fonts":[],
    "layers":[{"id":"native","color":[1,1,1,1],"content":{"type":"scene3d","scene":{
        "width":1920,"height":1080,"clear_rgba":[0,0,0,0],"samples":"center",
        "meshes":[{"id":"person","source":{"type":"skinned_indexed","vertices":vertices,"triangles":triangles,"skin":{"joints":joints,"influences":influences}}},
            {"id":"ground","source":{"type":"plane","size":[16,16]}}],
        "materials":[{"id":"person","base_rgba":[1,1,1,1],"alpha":{"type":"opaque"},"diffuse":0.9,"specular_rgb":[0.08,0.08,0.08],"shininess":24,"cull":"none"},
            {"id":"ground","base_rgba":[0.22,0.31,0.2,1],"alpha":{"type":"opaque"},"diffuse":0.9,"specular_rgb":[0,0,0],"shininess":1,"cull":"none"}],
        "objects":[{"id":"person","mesh":"person","material":"person","transform":{"translation":[0,0,-5],"rotation_xyzw":[0,0,0,1],"scale":[0.4,0.4,0.4]},"animations":{"translation":walk_translation,"rotation":[],"scale":[]},"casts_shadow":false,"receives_shadow":false},
            {"id":"ground","mesh":"ground","material":"ground","transform":{"translation":[0,-0.04,-5],"rotation_xyzw":[0,0,0,1],"scale":[1,1,1]},"animations":{"translation":[],"rotation":[],"scale":[]},"casts_shadow":false,"receives_shadow":false}],
        "camera":{"pose":{"translation":[-4,1.0,-5],"rotation_xyzw":[0,(-std::f64::consts::FRAC_1_SQRT_2),0,(std::f64::consts::FRAC_1_SQRT_2)]},
            "animations":{"translation":[{"axis":"x","keyframes":camera_x},{"axis":"z","keyframes":camera_z}],
            "rotation":camera_rotation},
            "projection":{"type":"perspective","vertical_fov_degrees":38},"near":0.1,"far":30},
        "ambient_rgb":[0.5,0.5,0.5],"lights":[{"id":"sun","rotation_xyzw":[0,0,0,1],"rotation_keys":[],"linear_rgb":[1,0.95,0.85],"intensity":0.8,"intensity_keys":[],"shadow":{"type":"none"}}]
    }}}]});
    let mut scene = scene;
    // The park is optional so the original reproducible scene stays available.
    if args.len() >= 4 {
        add_park(&mut scene);
    }
    if args.len() >= 5 {
        replace_park_trees(&mut scene, Path::new(&args[4]), args.len() == 6)?;
    }
    let bytes = serde_json::to_vec(&scene)?;
    let parsed = rve_scene::parse_scene_bytes(&bytes).map_err(|e| format!("scene parse: {e}"))?;
    parsed
        .validate()
        .map_err(|e| format!("scene validation: {e:?}"))?;
    // Create-new prevents this asset study from overwriting the user's work.
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(Path::new(&args[2]))?;
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    eprintln!(
        "Wrote editable walk study; 72 frames at 24 fps. CC0 asset: examples/horseback-3d/ATTRIBUTION.md"
    );
    Ok(())
}
