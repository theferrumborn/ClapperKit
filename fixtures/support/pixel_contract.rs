//! Original tiny indexed input for transport contracts, independent of fixture-specific rendering.

pub fn indexed_png() -> Vec<u8> {
    fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
        png.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend_from_slice(kind);
        png.extend_from_slice(payload);
        let mut crc = !0_u32;
        for byte in &png[start..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320_u32 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        png.extend_from_slice(&(!crc).to_be_bytes());
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&2_u32.to_be_bytes());
    header.extend_from_slice(&2_u32.to_be_bytes());
    header.extend_from_slice(&[8, 3, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(
        &mut png,
        b"PLTE",
        &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255],
    );
    chunk(&mut png, b"tRNS", &[255, 128, 255, 0]);
    // Two filter-zero rows retain all four indices, including partial and zero alpha.
    let scan = [0_u8, 0, 1, 0, 2, 3];
    let mut zlib = vec![0x78, 0x01, 0x01, 6, 0, 0xf9, 0xff];
    zlib.extend_from_slice(&scan);
    let (mut a, mut b) = (1_u32, 0_u32);
    for byte in scan {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

pub fn document() -> serde_json::Value {
    serde_json::json!({"schema_version":12,"name":"Original portable indexed workshop",
        "width":16,"height":16,"fps":{"numerator":60,"denominator":1},"duration_frames":12,
        "background":[0,0,0,0],"fonts":[],
        "assets":[{"id":"original-tile","path":"tile.png","kind":"png"}],
        "output":{"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,0,0,255],[0,255,0,255],[0,0,255,255],[255,255,255,255]]}}},
        "compositions":[{"id":"native-cell","width":8,"height":8,"duration_frames":12,
            "background":[0,0,0,0],"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}},
            "layers":[{"id":"native-mark","color":[1,1,1,0.75],"content":{"type":"rect","width":4,"height":4}}]}],
        "layers":[{"id":"indexed-mark","color":[1,1,1,1],
            "content":{"type":"indexed_image","asset":"original-tile","width":8,"height":8,
                "palette":{"type":"embedded","cycle":{"start":0,"length":3,"rate_hz":{"numerator":12,"denominator":1}}}},
            "sampling":{"source":"nearest","mask":"nearest"},
            "mask":{"content":{"type":"indexed_image","asset":"original-tile","width":8,"height":8,
                "palette":{"type":"override","palette":{"colors":[[255,255,255,255],[255,255,255,128],[255,255,255,255],[0,0,0,0]]}}}},
            "effects":[{"type":"pixel_grid","cell_px":[2,2],"origin_px":[-1,1],"edge":"clamp"},
                {"type":"palette_quantize","palette":{"colors":[[0,0,0,255],[255,0,0,255],[0,255,0,255],[0,0,255,255]]},"alpha":{"type":"preserve"}},
                {"type":"alpha_outline","radius_px":1,"threshold":0.5,"color":[1,1,1,0.5],"placement":"both"}]},
            {"id":"native-instance","color":[1,1,1,1],"transform":{"x":8,"y":8},
                "content":{"type":"composition","composition":"native-cell"},"sampling":{"source":"nearest"}}]})
}
