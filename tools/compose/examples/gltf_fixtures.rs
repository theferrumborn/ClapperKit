//! Rebuild the six original textured box and instrument fixtures from local inputs.
use serde_json::{Value, json};
use std::{
    f64::consts::{PI, TAU},
    fs,
    io::Write,
    path::Path,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const NAMES: [&str; 6] = [
    "uv-box",
    "packed-uv-box",
    "punctual-box",
    "emissive-signal-panel",
    "inspection-sweep",
    "relief-sweep",
];
fn main() -> Result<()> {
    let output = std::env::args_os()
        .nth(1)
        .ok_or("usage: gltf_fixtures NEW_DIRECTORY")?;
    let output = Path::new(&output);
    let models = NAMES.map(build).into_iter().collect::<Result<Vec<_>>>()?;
    fs::create_dir(output)?;
    for (name, bytes) in NAMES.into_iter().zip(models) {
        fs::write(output.join(format!("{name}.glb")), bytes)?;
    }
    Ok(())
}

fn screen(x: i32, y: i32) -> [u8; 4] {
    let segments = [
        (2, 0, 10, 2),
        (10, 2, 12, 10),
        (10, 12, 12, 20),
        (2, 20, 10, 22),
        (0, 12, 2, 20),
        (0, 2, 2, 10),
        (2, 10, 10, 12),
    ];
    for (left, mask) in [(7, 7), (23, 127), (43, 79)] {
        for (i, (a, b, c, d)) in segments.iter().enumerate() {
            if mask & (1 << i) != 0 && (*a..*c).contains(&(x - left)) && (*b..*d).contains(&(y - 8))
            {
                return [66, 238, 207, 0];
            }
        }
    }
    if (37..40).contains(&x) && (27..30).contains(&y) {
        return [66, 238, 207, 0];
    }
    if (62..86).contains(&x) && (x - 62) % 3 < 2 {
        let height = [3, 5, 8, 11, 15, 11, 7, 4][((x - 62) / 3) as usize];
        if (30 - height..30).contains(&y) {
            return [243, 166, 60, 80];
        }
    }
    if (7..88).contains(&x)
        && (35..41).contains(&y)
        && (y == 35 || (x - 7) % 8 == 0 || ((x - 7) % 4 == 0 && y < 38))
    {
        return [48, 153, 159, 255];
    }
    [2, 8, 11, 255]
}

fn relief(x: i32, y: i32) -> [u8; 4] {
    let u = (x as f64 + 0.5) / 128.;
    let v = (y as f64 + 0.5) / 128.;
    let center = v - 0.5;
    let bend = (center * center + 0.0016).sqrt();
    let phase = TAU * (7. * u + 1.6 * bend);
    let su = (PI * u).sin();
    let sv = (PI * v).sin();
    let envelope = su * su * sv * sv;
    let dx =
        -0.015 * (TAU * 7. * phase.cos() * envelope + phase.sin() * PI * (TAU * u).sin() * sv * sv);
    let dy = -0.015
        * (TAU * 1.6 * center / bend * phase.cos() * envelope
            + phase.sin() * PI * (TAU * v).sin() * su * su);
    let len = (dx * dx + dy * dy + 1.).sqrt();
    let [r, g, b] = [dx, dy, 1.].map(|c| ((c / len * 0.5 + 0.5) * 255.).round_ties_even() as u8);
    [r, g, b, 0]
}

struct Model {
    doc: Value,
    data: Vec<u8>,
}
impl Model {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let mut v = json!({"buffer":0,"byteOffset":self.data.len(),"byteLength":bytes.len()});
        if let Some(t) = target {
            v["target"] = json!(t)
        }
        self.data.extend_from_slice(bytes);
        let views = self.doc["bufferViews"].as_array_mut().unwrap();
        views.push(v);
        views.len() - 1
    }
    fn accessor(&mut self, bytes: &[u8], target: Option<u32>, mut spec: Value) -> usize {
        spec["bufferView"] = json!(self.view(bytes, target));
        let list = self.doc["accessors"].as_array_mut().unwrap();
        list.push(spec);
        list.len() - 1
    }
    fn image(&mut self, w: i32, h: i32, pixel: fn(i32, i32) -> [u8; 4]) -> Result<()> {
        // Straight alpha preserves hidden RGB in normal, emissive and packed maps.
        let bytes: Vec<_> = (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| pixel(x, y)))
            .collect();
        let mut buf = Vec::new();
        let mut encoder = png::Encoder::new(&mut buf, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&bytes)?;
        writer.finish()?;
        let index = self.view(&buf, None);
        let images = self.doc["images"].as_array_mut().unwrap();
        let source = images.len();
        images.push(json!({"bufferView":index,"mimeType":"image/png"}));
        self.doc["textures"]
            .as_array_mut()
            .unwrap()
            .push(json!({"sampler":0,"source":source}));
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        self.doc["buffers"] = json!([{"byteLength":self.data.len()}]);
        let mut meta = serde_json::to_vec(&self.doc)?;
        meta.resize(meta.len().next_multiple_of(4), b' ');
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let mut out = b"glTF".to_vec();
        out.write_all(&2u32.to_le_bytes())?;
        out.write_all(&u32::try_from(28 + meta.len() + self.data.len())?.to_le_bytes())?;
        for (tag, payload) in [(b"JSON", meta), (b"BIN\0", self.data)] {
            out.extend(u32::try_from(payload.len())?.to_le_bytes());
            out.extend(tag);
            out.extend(payload);
        }
        Ok(out)
    }
}

fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

fn build(name: &str) -> Result<Vec<u8>> {
    let receiver = name.contains("sweep") || name == "emissive-signal-panel";
    let mut doc: Value =
        serde_json::from_str(include_str!("../../../examples/gltf-import/cube.gltf"))?;
    let uri = doc["buffers"][0]["uri"]
        .as_str()
        .ok_or("missing cube buffer")?;
    let data = base64::decode(uri.split_once(',').ok_or("bad data URI")?.1)?;
    if data.len() != 648 {
        return Err("expected the face-local cube geometry".into());
    }
    let layout: Value = serde_json::from_str(if receiver {
        include_str!("../../../examples/gltf-import/relief-sweep.layout.json")
    } else {
        include_str!("../../../examples/gltf-import/punctual-box.layout.json")
    })?;
    for (key, value) in layout.as_object().unwrap() {
        doc[key] = value.clone()
    }
    doc["images"] = json!([]);
    doc["textures"] = json!([]);
    doc["samplers"] = json!([{"wrapS":33071,"wrapT":33071,"minFilter":9729,"magFilter":9729}]);
    let mut model = Model { doc, data };
    model.accessor(
        &floats([0., 1., 1., 1., 1., 0., 0., 0.].repeat(6)),
        Some(34962),
        json!({"componentType":5126,"count":24,"type":"VEC2"}),
    );
    if receiver {
        model.receiver(name)?;
    } else {
        model.image(2, 2, |x, y| {
            [
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 255, 255],
                [255; 4],
            ][(y * 2 + x) as usize]
        })?;
        model.doc["asset"]["generator"] =
            json!("RustVideo original directional textured box fixture");
        if name == "punctual-box" {
            model.doc["scenes"][0]["nodes"] = json!([0, 1, 4])
        } else {
            model.doc["nodes"].as_array_mut().unwrap().truncate(1);
            model.doc.as_object_mut().unwrap().remove("extensions");
            model.doc.as_object_mut().unwrap().remove("extensionsUsed");
        }
        if name == "packed-uv-box" {
            model.image(2, 2, |x, y| {
                [
                    [16, 32, 224, 255],
                    [224, 224, 32, 255],
                    [96, 96, 192, 0],
                    [240, 240, 96, 255],
                ][(y * 2 + x) as usize]
            })?;
            let p = &mut model.doc["materials"][0]["pbrMetallicRoughness"];
            p["metallicFactor"] = json!(0.8);
            p["roughnessFactor"] = json!(0.9);
            p["metallicRoughnessTexture"] = json!({"index":1});
            model.doc["asset"]["generator"] =
                json!("RustVideo original packed material box fixture");
        }
    }
    model.finish()
}

impl Model {
    fn receiver(&mut self, name: &str) -> Result<()> {
        self.image(2, 2, |x, y| [28 + 4 * x as u8, 41 + 4 * y as u8, 43, 255])?;
        self.image(4, 4, |x, y| [0, 105 + 20 * x as u8, 34 + 20 * y as u8, 255])?;
        self.image(96, 48, screen)?;
        let indices: Vec<_> = [16u16, 17, 18, 16, 18, 19]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        self.accessor(
            &indices,
            Some(34963),
            json!({"componentType":5123,"count":6,"type":"SCALAR"}),
        );
        if name == "relief-sweep" {
            // With the fixed face UV order, edge 0→1 is +U and V points down.
            let coords: Vec<_> = self.data[..288]
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
                .collect();
            let mut tangents = Vec::new();
            for face in coords.chunks_exact(12) {
                // Keep the UV determinant expression for signed zero on reversed faces.
                let [x, y, z] = [0, 1, 2].map(|k| {
                    let edge_u = face[k + 3] - face[k];
                    let edge_v = face[k + 9] - face[k];
                    -(-edge_u - edge_v * 0.0)
                });
                let t = [x, y, z, -1.];
                tangents.extend(t.repeat(4));
            }
            self.accessor(
                &floats(tangents),
                Some(34962),
                json!({"componentType":5126,"count":24,"type":"VEC4"}),
            );
            self.image(128, 128, relief)?;
        } else {
            self.doc["materials"].as_array_mut().unwrap().pop();
            self.doc["meshes"].as_array_mut().unwrap().pop();
            let nodes = self.doc["nodes"].as_array_mut().unwrap();
            nodes.retain(|n| n["name"] != "Chevron grip");
            for node in nodes.iter_mut().filter(|n| {
                n["name"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("Speaker slot"))
            }) {
                node["translation"][2] = json!(0.25)
            }
        }
        let count = self.doc["nodes"].as_array().unwrap().len();
        if name.contains("sweep") {
            let times = (0..=12).map(|i| f64::from(i) / 6.);
            let positions = times.clone().flat_map(|t| {
                let phase = (1. - (PI * t / 2.).cos()) / 2.;
                [(-2.8 + 5.6 * phase) as f32, (2.4 - 1.6 * phase) as f32, 2.5]
            });
            let input = self.accessor(
                &floats(times.map(|t| t as f32)),
                None,
                json!({"componentType":5126,"count":13,"type":"SCALAR","min":[0],"max":[2]}),
            );
            let output = self.accessor(
                &floats(positions),
                None,
                json!({"componentType":5126,"count":13,"type":"VEC3"}),
            );
            self.doc["animations"] = json!([{"name":"Inspection sweep","samplers":[{"input":input,"output":output,"interpolation":"LINEAR"}],"channels":[{"sampler":0,"target":{"node":count-2,"path":"translation"}}]}]);
        }
        self.doc["scenes"] = json!([{"nodes":(0..count).collect::<Vec<_>>()}]);
        self.doc["asset"]["generator"] = json!("RustVideo original field receiver");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // PNG compression, chunk padding and JSON object order can differ across encoders.
    fn normalized(bytes: &[u8]) -> Result<(Value, Vec<Vec<u8>>)> {
        let length = u32::from_le_bytes(bytes[12..16].try_into()?) as usize;
        let mut doc: Value = serde_json::from_slice(&bytes[20..20 + length])?;
        let binary = &bytes[28 + length..];
        let images: Vec<_> = doc["images"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["bufferView"].as_u64().unwrap() as usize)
            .collect();
        let mut payloads = Vec::new();
        for (index, view) in doc["bufferViews"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let len = view["byteLength"].as_u64().unwrap() as usize;
            let payload = &binary[start..start + len];
            view.as_object_mut().unwrap().remove("byteOffset");
            if images.contains(&index) {
                let mut reader = png::Decoder::new(std::io::Cursor::new(payload)).read_info()?;
                let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
                let info = reader.next_frame(&mut pixels)?;
                view["byteLength"] = json!([info.width, info.height]);
                payloads.push(pixels);
            } else {
                payloads.push(payload.to_vec())
            }
        }
        doc.as_object_mut().unwrap().remove("buffers");
        Ok((doc, payloads))
    }

    #[test]
    fn preserve_geometry_animation_and_texture_channels() -> Result<()> {
        for name in NAMES {
            let original = fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("../../examples/gltf-import/{name}.glb")),
            )?;
            let (expected, views) = normalized(&original)?;
            let (actual, generated) = normalized(&build(name)?)?;
            assert_eq!(actual, expected, "{name}");
            assert_eq!(views.len(), generated.len());
            for (i, (a, b)) in views.iter().zip(generated).enumerate() {
                assert!(a == &b, "{name} view {i} differs");
            }
        }
        Ok(())
    }
}
