// Original visual fixtures provide regression evidence; analytic renderer tests remain separate.
use rve_render::{Backend, Frame, Renderer};
use rve_scene::Scene;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

pub const CASES: [(&str, u64); 4] = [
    ("paint-lab", 0),
    ("paint-lab", 6),
    ("paint-lab", 11),
    ("multilingual", 6),
];

pub fn workspace_root() -> PathBuf {
    // Compile-time crate location keeps fixtures independent of the process working directory.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{name}.json"))
}

fn golden_name(name: &str, frame: u64) -> String {
    format!("{name}-frame-{frame:03}.png")
}

pub fn load_scene(name: &str) -> Result<Scene, String> {
    let bytes = fs::read(fixture_path(name)).map_err(|error| error.to_string())?;
    let scene: Scene = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    scene.validate().map_err(|errors| format!("{errors:?}"))?;
    Ok(scene)
}

pub fn render_case(name: &str, frame: u64, backend: Backend) -> Result<Frame, String> {
    let scene = load_scene(name)?;
    Renderer::new_with_backend(&scene, &workspace_root(), backend)
        .map_err(|error| error.to_string())?
        .render(&scene, frame)
        .map_err(|error| error.to_string())
}

pub fn write_original_png() -> Result<(), String> {
    // This 32px RGBA tile is generated entirely from original integer geometry, not an imported asset.
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for row in 0_u32..32 {
        for column in 0_u32..32 {
            let inside = (i64::from(column) - 16).pow(2) + (i64::from(row) - 16).pow(2) <= 225;
            let checker = ((row / 4) + (column / 4)).is_multiple_of(2);
            rgba.extend_from_slice(&[
                if checker { 255 } else { 40 },
                (64 + row * 5) as u8,
                (235 - column * 5) as u8,
                if inside { (64 + column * 6) as u8 } else { 0 },
            ]);
        }
    }
    Frame {
        width: 32,
        height: 32,
        rgba,
    }
    .save_png(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/alpha-tile.png"))
    .map_err(|error| error.to_string())
}

pub fn write_candidates() -> Result<(), String> {
    if std::env::var("RVE_RENDER_NUMERIC_VALIDATED").as_deref() != Ok("1") {
        return Err("run independent renderer numeric tests first, then explicitly set RVE_RENDER_NUMERIC_VALIDATED=1".into());
    }
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/candidates");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    for (name, frame) in CASES {
        let rendered = render_case(name, frame, Backend::Cpu)?;
        rendered
            .save_png(directory.join(golden_name(name, frame)))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn approve_candidates() -> Result<(), String> {
    // Approval is a deliberate developer command after image review; tests never enter this function.
    if std::env::var("RVE_VISUAL_REVIEWED").as_deref() != Ok("1") {
        return Err(
            "inspect every candidate image before explicitly setting RVE_VISUAL_REVIEWED=1".into(),
        );
    }
    if std::env::var("RVE_RENDER_NUMERIC_VALIDATED").as_deref() != Ok("1") {
        return Err("renderer numeric validation must also be explicitly recorded".into());
    }
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens");
    let mut records = Vec::new();
    for (name, frame) in CASES {
        let filename = golden_name(name, frame);
        let source = directory.join("candidates").join(&filename);
        let candidate = read_png(&source)?;
        let current = render_case(name, frame, Backend::Cpu)?;
        if candidate != current {
            return Err(format!(
                "candidate {filename} is stale; regenerate and inspect it again"
            ));
        }
        let bytes = fs::read(&source).map_err(|error| error.to_string())?;
        fs::write(directory.join(&filename), &bytes).map_err(|error| error.to_string())?;
        records.push(serde_json::json!({"file":filename,"png_blake3":blake3::hash(&bytes).to_hex().to_string()}));
    }
    let record = serde_json::json!({
        "review":"explicit candidate image review confirmed by RVE_VISUAL_REVIEWED=1",
        "reviewed_on":std::env::var("RVE_VISUAL_REVIEW_DATE").unwrap_or_else(|_|"unspecified".into()),
        "reviewer":std::env::var("RVE_VISUAL_REVIEWER").unwrap_or_else(|_|"explicit local image review".into()),
        "scope":"four original fixture frames; not full Unicode conformance or independent algorithm proof",
        "numeric_validation":"explicit renderer tests confirmed by RVE_RENDER_NUMERIC_VALIDATED=1",
        "regression_baselines_are_independent_algorithm_proof":false,
        "files":records
    });
    fs::write(
        directory.join("APPROVAL.json"),
        serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

pub fn read_png(path: &Path) -> Result<Frame, String> {
    let decoder = png::Decoder::new(BufReader::new(
        File::open(path).map_err(|error| error.to_string())?,
    ));
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("PNG buffer exceeds platform size")?
    ];
    let info = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err("goldens must be RGBA8 PNG files".into());
    }
    pixels.truncate(info.buffer_size());
    Ok(Frame {
        width: info.width,
        height: info.height,
        rgba: pixels,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub mae_codes: f64,
    pub rmse_codes: f64,
    pub max_error_codes: f64,
    pub alpha_mae_codes: f64,
    pub ssim_black: f64,
    pub ssim_white: f64,
}

impl Metrics {
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({"mae_codes":self.mae_codes,"rmse_codes":self.rmse_codes,"max_error_codes":self.max_error_codes,"alpha_mae_codes":self.alpha_mae_codes,"global_ssim_black":self.ssim_black,"global_ssim_white":self.ssim_white})
    }
}

fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f64) -> f64 {
    if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn composite(pixel: &[u8], matte: f64) -> [f64; 3] {
    // Compare visible black/white matte composites, avoiding undefined straight RGB at alpha zero.
    let alpha = f64::from(pixel[3]) / 255.0;
    std::array::from_fn(|channel| {
        linear_to_srgb(
            srgb_to_linear(f64::from(pixel[channel]) / 255.0) * alpha + matte * (1.0 - alpha),
        )
    })
}

fn global_ssim(left: &[f64], right: &[f64]) -> f64 {
    // Explicit population-moment global SSIM with L=1, K1=.01, K2=.03; no windowing claim.
    assert_eq!(left.len(), right.len());
    assert!(!left.is_empty());
    let count = left.len() as f64;
    let mean_left = left.iter().sum::<f64>() / count;
    let mean_right = right.iter().sum::<f64>() / count;
    let mut variance_left = 0.0;
    let mut variance_right = 0.0;
    let mut covariance = 0.0;
    for (&left, &right) in left.iter().zip(right) {
        variance_left += (left - mean_left).powi(2) / count;
        variance_right += (right - mean_right).powi(2) / count;
        covariance += (left - mean_left) * (right - mean_right) / count;
    }
    ((2.0 * mean_left * mean_right + 0.0001) * (2.0 * covariance + 0.0009))
        / ((mean_left.powi(2) + mean_right.powi(2) + 0.0001)
            * (variance_left + variance_right + 0.0009))
}

pub fn compare_frames(reference: &Frame, actual: &Frame) -> Result<Metrics, String> {
    let expected_bytes = u64::from(reference.width)
        .checked_mul(u64::from(reference.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok());
    if reference.width != actual.width
        || reference.height != actual.height
        || reference.rgba.len() != actual.rgba.len()
        || expected_bytes != Some(reference.rgba.len())
        || reference.rgba.is_empty()
        || !reference.rgba.len().is_multiple_of(4)
    {
        return Err("comparison requires equally sized, nonempty RGBA frames".into());
    }
    let pixels = reference.rgba.len() / 4;
    let mut luma_reference = [Vec::with_capacity(pixels), Vec::with_capacity(pixels)];
    let mut luma_actual = [Vec::with_capacity(pixels), Vec::with_capacity(pixels)];
    let mut error_sum = 0.0;
    let mut squared_sum = 0.0;
    let mut max_error = 0.0_f64;
    let mut alpha_sum = 0.0;
    for (reference, actual) in reference
        .rgba
        .chunks_exact(4)
        .zip(actual.rgba.chunks_exact(4))
    {
        let alpha_error = (f64::from(reference[3]) - f64::from(actual[3])).abs();
        alpha_sum += alpha_error;
        error_sum += alpha_error;
        squared_sum += alpha_error.powi(2);
        max_error = max_error.max(alpha_error);
        for matte in 0..2 {
            let reference = composite(reference, matte as f64);
            let actual = composite(actual, matte as f64);
            luma_reference[matte]
                .push(0.2126 * reference[0] + 0.7152 * reference[1] + 0.0722 * reference[2]);
            luma_actual[matte].push(0.2126 * actual[0] + 0.7152 * actual[1] + 0.0722 * actual[2]);
            for channel in 0..3 {
                let error = (reference[channel] - actual[channel]).abs() * 255.0;
                error_sum += error;
                squared_sum += error.powi(2);
                max_error = max_error.max(error);
            }
        }
    }
    let count = (pixels * 7) as f64;
    Ok(Metrics {
        mae_codes: error_sum / count,
        rmse_codes: (squared_sum / count).sqrt(),
        max_error_codes: max_error,
        alpha_mae_codes: alpha_sum / pixels as f64,
        ssim_black: global_ssim(&luma_reference[0], &luma_actual[0]),
        ssim_white: global_ssim(&luma_reference[1], &luma_actual[1]),
    })
}

pub fn write_gpu_comparisons() -> Result<(), String> {
    // This explicit diagnostic command does not approve or overwrite CPU baselines.
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/candidates");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let mut records = Vec::new();
    for (name, frame) in CASES {
        let cpu = render_case(name, frame, Backend::Cpu)?;
        let gpu = render_case(name, frame, Backend::Gpu)?;
        let metrics = compare_frames(&cpu, &gpu)?;
        gpu.save_png(directory.join(format!("gpu-{}", golden_name(name, frame))))
            .map_err(|error| error.to_string())?;
        records.push(serde_json::json!({"fixture":name,"frame":frame,"metrics":metrics.json(),"error_locations":error_locations(&cpu,&gpu)}));
    }
    fs::write(
        directory.join("gpu-comparison.json"),
        serde_json::to_vec_pretty(&records).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

fn error_locations(reference: &Frame, actual: &Frame) -> serde_json::Value {
    // Diagnostics expose localized edge errors that a whole-frame SSIM score can dilute.
    let mut errors = Vec::new();
    let mut above_eight = 0_usize;
    let mut above_thirty_two = 0_usize;
    for (index, (reference, actual)) in reference
        .rgba
        .chunks_exact(4)
        .zip(actual.rgba.chunks_exact(4))
        .enumerate()
    {
        let mut error = (f64::from(reference[3]) - f64::from(actual[3])).abs();
        for matte in [0.0, 1.0] {
            let reference = composite(reference, matte);
            let actual = composite(actual, matte);
            for channel in 0..3 {
                error = error.max((reference[channel] - actual[channel]).abs() * 255.0);
            }
        }
        above_eight += usize::from(error > 8.0);
        above_thirty_two += usize::from(error > 32.0);
        errors.push((error, index));
    }
    errors.sort_unstable_by(|left, right| right.0.total_cmp(&left.0));
    let worst: Vec<_> = errors.into_iter().take(8).map(|(error,index)|serde_json::json!({
        "x":index%reference.width as usize,"y":index/reference.width as usize,"max_visible_or_alpha_error_codes":error,
        "cpu_rgba":&reference.rgba[index*4..index*4+4],"gpu_rgba":&actual.rgba[index*4..index*4+4]
    })).collect();
    serde_json::json!({"pixels_above_8_codes":above_eight,"pixels_above_32_codes":above_thirty_two,"worst":worst})
}

#[cfg(test)]
mod checks {
    use super::*;
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics as TextMetrics, Shaping};
    use std::collections::BTreeSet;

    fn assert_frame_matches(reference: &Frame, actual: &Frame, context: &str) {
        // Frame's Vec debug output is intentionally excluded: failures must stay bounded in logs.
        assert_eq!(
            (reference.width, reference.height),
            (actual.width, actual.height),
            "{context}: dimensions differ"
        );
        assert_eq!(
            reference.rgba.len(),
            actual.rgba.len(),
            "{context}: buffer lengths differ"
        );
        assert!(
            reference.rgba == actual.rgba,
            "{context}: {}",
            frame_mismatch(reference, actual)
        );
    }

    fn frame_mismatch(reference: &Frame, actual: &Frame) -> String {
        let first = reference
            .rgba
            .iter()
            .zip(&actual.rgba)
            .position(|(left, right)| left != right);
        let location = first
            .map(|index| {
                let pixel = index / 4;
                format!(
                    "x={} y={} channel={} expected={} actual={}",
                    pixel % reference.width.max(1) as usize,
                    pixel / reference.width.max(1) as usize,
                    ["r", "g", "b", "a"][index % 4],
                    reference.rgba[index],
                    actual.rgba[index]
                )
            })
            .unwrap_or_else(|| "no pixel difference".into());
        let metrics = compare_frames(reference, actual)
            .map(|metrics| metrics.json().to_string())
            .unwrap_or_else(|error| error);
        format!(
            "expected_blake3={} actual_blake3={} first_diff=({location}) metrics={metrics}",
            blake3::hash(&reference.rgba).to_hex(),
            blake3::hash(&actual.rgba).to_hex()
        )
    }

    #[derive(Debug, PartialEq)]
    struct Glyph {
        start: usize,
        end: usize,
        id: u16,
        font: String,
        rtl: bool,
        x_bits: u32,
        width_bits: u32,
    }

    #[derive(Debug, PartialEq)]
    struct Run {
        text: String,
        rtl: bool,
        glyphs: Vec<Glyph>,
    }

    fn shape(text: &str, family: &str, width: f32) -> Vec<Run> {
        // Explicit bytes and locale prevent accidental success through host font discovery.
        let mut db = cosmic_text::fontdb::Database::new();
        for filename in [
            "NotoSans-Regular.ttf",
            "NotoNaskhArabic-Regular.ttf",
            "NotoSansHebrew-Regular.ttf",
        ] {
            db.load_font_data(
                fs::read(workspace_root().join("assets/fonts").join(filename)).unwrap(),
            );
        }
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut buffer = Buffer::new(&mut fonts, TextMetrics::new(22.0, 30.0));
        buffer.set_size(Some(width), None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::Name(family)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut fonts, false);
        buffer
            .layout_runs()
            .map(|run| Run {
                text: run.text.into(),
                rtl: run.rtl,
                glyphs: run
                    .glyphs
                    .iter()
                    .map(|glyph| {
                        assert_ne!(glyph.glyph_id, 0, "missing glyph in {text:?}");
                        assert!(
                            glyph.start < glyph.end
                                && run.text.is_char_boundary(glyph.start)
                                && run.text.is_char_boundary(glyph.end)
                        );
                        assert!(glyph.x.is_finite() && glyph.w.is_finite());
                        Glyph {
                            start: glyph.start,
                            end: glyph.end,
                            id: glyph.glyph_id,
                            font: format!("{:?}", glyph.font_id),
                            rtl: glyph.level.is_rtl(),
                            x_bits: glyph.x.to_bits(),
                            width_bits: glyph.w.to_bits(),
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn frame_metrics_identity_and_visible_difference_are_sane() {
        // Constant black/white SSIM has a known near-zero disagreement and exact identity.
        let black = Frame {
            width: 2,
            height: 2,
            rgba: [0, 0, 0, 255].repeat(4),
        };
        let white = Frame {
            width: 2,
            height: 2,
            rgba: [255, 255, 255, 255].repeat(4),
        };
        let identity = compare_frames(&black, &black).unwrap();
        assert_eq!(identity.mae_codes, 0.0);
        assert_eq!(identity.rmse_codes, 0.0);
        assert_eq!(identity.ssim_black, 1.0);
        assert_eq!(identity.ssim_white, 1.0);
        let difference = compare_frames(&black, &white).unwrap();
        assert!(difference.mae_codes > 200.0 && difference.rmse_codes > 200.0);
        assert!(difference.ssim_black < 0.001 && difference.ssim_white < 0.001);
        let hidden_rgb = Frame {
            width: 2,
            height: 2,
            rgba: [255, 0, 255, 0].repeat(4),
        };
        let clear = Frame {
            width: 2,
            height: 2,
            rgba: [0, 0, 0, 0].repeat(4),
        };
        assert_eq!(compare_frames(&hidden_rgb, &clear).unwrap().mae_codes, 0.0);
    }

    #[test]
    fn actual_bidi_fallback_clusters_wrapping_and_repeated_layout_are_stable() {
        // Verify direction against logical byte positions, independent of glyph iterator order.
        let hebrew = shape("שלום", "Noto Sans Hebrew", 400.0);
        assert_eq!(hebrew.len(), 1);
        assert!(hebrew[0].rtl && hebrew[0].glyphs.iter().all(|glyph| glyph.rtl));
        for pair in hebrew[0].glyphs.windows(2) {
            let logical = pair[1].start as f64 - pair[0].start as f64;
            let visual = f64::from(f32::from_bits(pair[1].x_bits) - f32::from_bits(pair[0].x_bits));
            assert!(logical * visual <= 0.0);
        }
        let arabic = shape("السَّلَامُ عَلَيْكُمْ", "Noto Naskh Arabic", 400.0);
        assert!(
            arabic[0].rtl
                && arabic
                    .iter()
                    .flat_map(|run| &run.glyphs)
                    .all(|glyph| glyph.rtl)
        );
        let combining = shape("o\u{0308}", "Noto Sans", 400.0);
        assert!(
            combining[0]
                .glyphs
                .iter()
                .all(|glyph| (glyph.start, glyph.end) == (0, 3))
        );
        let hebrew_marks = shape("שָׁ", "Noto Sans Hebrew", 400.0);
        assert!(
            hebrew_marks[0]
                .glyphs
                .iter()
                .all(|glyph| (glyph.start, glyph.end) == (0, 6))
        );
        let arabic_mark = shape("بَ", "Noto Naskh Arabic", 400.0);
        assert!(
            arabic_mark[0]
                .glyphs
                .iter()
                .all(|glyph| (glyph.start, glyph.end) == (0, 4))
        );
        let ligature = shape("office", "Noto Sans", 400.0);
        assert!(
            ligature[0]
                .glyphs
                .iter()
                .any(|glyph| glyph.end - glyph.start >= 2)
        );
        let mixed_text = "İstanbul 2026 שלום مرحبًا ışık dünya İstanbul";
        let mixed = shape(mixed_text, "Noto Sans", 150.0);
        assert!(mixed.len() >= 3);
        let glyphs: Vec<_> = mixed.iter().flat_map(|run| &run.glyphs).collect();
        assert!(glyphs.iter().any(|glyph| glyph.rtl) && glyphs.iter().any(|glyph| !glyph.rtl));
        assert!(
            glyphs
                .iter()
                .map(|glyph| &glyph.font)
                .collect::<BTreeSet<_>>()
                .len()
                >= 3
        );
        assert_eq!(mixed, shape(mixed_text, "Noto Sans", 150.0));
    }

    #[test]
    fn original_fixtures_render_repeated_shuffled_seeks_identically() {
        for name in ["paint-lab", "multilingual"] {
            let scene = load_scene(name).unwrap();
            let mut renderer = Renderer::new(&scene, &workspace_root()).unwrap();
            let first = renderer.render(&scene, 6).unwrap();
            renderer.render(&scene, 11).unwrap();
            renderer.render(&scene, 0).unwrap();
            assert_frame_matches(
                &first,
                &renderer.render(&scene, 6).unwrap(),
                &format!("{name}: shuffled seek"),
            );
        }
    }

    #[test]
    fn immutable_font_and_asset_inputs_render_without_reopening_declared_paths() {
        // Detached safe paths do not exist: only the already-loaded Arc snapshots can supply bytes.
        for name in ["paint-lab", "multilingual"] {
            let scene = load_scene(name).unwrap();
            let inputs = rve_render::RendererInputs::load(&scene, &workspace_root()).unwrap();
            let expected = render_case(name, 6, Backend::Cpu).unwrap();
            let mut detached = scene.clone();
            for font in &mut detached.fonts {
                font.path = format!("snapshot-only/{}.ttf", font.id);
            }
            for asset in &mut detached.assets {
                asset.path = format!("snapshot-only/{}.asset", asset.id);
            }
            assert!(Renderer::new(&detached, &workspace_root()).is_err());
            let mut renderer = Renderer::new_with_inputs(&detached, inputs, Backend::Cpu).unwrap();
            assert_frame_matches(
                &expected,
                &renderer.render(&detached, 6).unwrap(),
                &format!("{name}: immutable input snapshot"),
            );
        }
    }

    #[test]
    fn approved_original_cpu_goldens_are_byte_exact() {
        // Missing approval is a pending review failure; default tests never create or bless images.
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens");
        assert!(
            directory.join("APPROVAL.json").exists(),
            "visual candidates need numeric validation and explicit image review before approval"
        );
        for (name, frame) in CASES {
            let reference = read_png(&directory.join(golden_name(name, frame))).unwrap();
            let actual = render_case(name, frame, Backend::Cpu).unwrap();
            let metrics = compare_frames(&reference, &actual).unwrap();
            eprintln!("CPU {name} frame {frame}: {}", metrics.json());
            assert_frame_matches(
                &reference,
                &actual,
                &format!("original CPU baseline changed: {name} frame {frame}"),
            );
        }
    }

    #[cfg(all(feature = "gpu", target_os = "macos"))]
    #[test]
    fn actual_metal_original_fixtures_match_visible_cpu_composites() {
        // M4 measurements set these tight limits after independent coverage defects were corrected.
        for (name, frame) in CASES {
            let cpu = render_case(name, frame, Backend::Cpu).unwrap();
            let gpu = render_case(name, frame, Backend::Gpu)
                .expect("feature=gpu on macOS requires a real Metal adapter");
            let metrics = compare_frames(&cpu, &gpu).unwrap();
            eprintln!("Metal {name} frame {frame}: {}", metrics.json());
            if name == "paint-lab" {
                // A confirmed corner defect was diluted by global scores; guard its local alpha too.
                let corner_alpha = ((21 * cpu.width + 13) * 4 + 3) as usize;
                assert!(
                    cpu.rgba[corner_alpha].abs_diff(gpu.rgba[corner_alpha]) <= 6,
                    "rounded panel corner differs materially: CPU alpha {}, Metal alpha {}",
                    cpu.rgba[corner_alpha],
                    gpu.rgba[corner_alpha]
                );
            }
            match name {
                "paint-lab" => {
                    assert!(metrics.mae_codes <= 0.0031 && metrics.rmse_codes <= 0.06);
                    assert!(metrics.max_error_codes <= 4.0 && metrics.alpha_mae_codes <= 0.0011);
                    assert!(metrics.ssim_black >= 0.9999990 && metrics.ssim_white >= 0.9999998);
                }
                "multilingual" => {
                    assert!(metrics.mae_codes <= 0.012 && metrics.rmse_codes <= 0.13);
                    assert!(metrics.max_error_codes <= 6.0);
                    assert_eq!(
                        metrics.alpha_mae_codes, 0.0,
                        "opaque fixture must remain opaque"
                    );
                    assert!(metrics.ssim_black >= 0.9999945 && metrics.ssim_white >= 0.9999945);
                }
                _ => panic!("new fixture {name} needs measured Metal comparison limits"),
            }
        }
    }
}
