//! Strict native import for a bounded, static HyperFrames HTML subset.
//!
//! This is an initial bridge, not a browser: unsupported HTML, styling, animation,
//! nested compositions and media features are errors instead of silent visual changes.

use crate::hyperframes::{self, Declaration, MarkupNode, TimeValue};
use rve_scene::Scene;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

// Layout remains private to this importer; other callers continue to use the shared HTML entry points.
#[path = "hyperframes_layout.rs"]
mod hyperframes_layout;

/// Import explicitly positioned rectangles and local PNG/SVG images into an editable scene.
///
/// The input must have one composition `div` directly in `body`, with explicit
/// dimensions, duration and inline position/size/background/overflow. Its direct
/// children must be empty, explicitly timed, absolutely positioned `div` or `img` elements.
/// Frame boundaries are sampled at frame start. No files or scripts are opened.
/// Symbolic timings use the inspector's exact estimates, not browser execution.
pub fn import_static_html(
    input: &str,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Result<Scene, String> {
    import_html(input, fps_numerator, fps_denominator, None, None).map(|result| result.scene)
}

/// Like the static importer, also probing muted AV1/MP4 assets relative to `root`.
/// Probe results do not prove every frame decodes; callers must run the normal clip
/// provider admission before publishing or rendering the resulting scene.
pub fn import_html_with_root(
    input: &str,
    fps_numerator: u32,
    fps_denominator: u32,
    root: &Path,
) -> Result<Scene, String> {
    import_html(input, fps_numerator, fps_denominator, Some(root), None).map(|result| result.scene)
}

/// Binds metadata-derived clip clocks to the bytes examined during probing.
pub struct HyperframesImport {
    pub scene: Scene,
    pub video_hashes: BTreeMap<String, String>,
    /// Source-path hashes of the disk-backed snapshots used to derive WAV timing.
    pub audio_hashes: BTreeMap<String, String>,
    /// Source-path hashes of the snapshots used to select exact font families.
    pub font_hashes: BTreeMap<String, String>,
}

pub fn import_html_with_evidence(
    input: &str,
    fps_numerator: u32,
    fps_denominator: u32,
    root: &Path,
) -> Result<HyperframesImport, String> {
    import_html(input, fps_numerator, fps_denominator, Some(root), None)
}

/// Explicit project-local font mapping; family names are matched literally.
pub struct HyperframesFont {
    pub path: String,
    pub family: String,
}

fn inspect_local_font(
    root: &Path,
    path: &str,
    expected_family: Option<&str>,
) -> Result<(String, String), String> {
    if !rve_scene::safe_relative_path(path)
        || path.trim() != path
        || path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '?' | '#' | '%'))
    {
        return Err("font requires a plain safe project-relative path".into());
    }
    let bytes = rve_graphics::read_project_asset(
        root,
        Path::new(path),
        rve_scene::ResourceLimits::default().max_font_bytes,
    )
    .map_err(|error| format!("font input {path}: {error}"))?;
    // fontdb allocates one record per collection face before parsing; inspect its header first.
    if bytes.starts_with(b"ttcf") {
        let raw = bytes.get(8..12).ok_or("truncated font collection")?;
        let count = u32::from_be_bytes(
            raw.try_into()
                .map_err(|_| "invalid font collection header")?,
        );
        if count != 1 {
            return Err("CSS font collections require exactly one face".into());
        }
    }
    if bytes.is_empty() {
        return Err("font input is empty".into());
    }
    let face = cosmic_text::skrifa::FontRef::from_index(&bytes, 0)
        .map_err(|error| format!("invalid font directory: {error}"))?;
    let has_fvar = face
        .table_directory()
        .table_records()
        .iter()
        .any(|record| record.tag() == cosmic_text::skrifa::Tag::new(b"fvar"));
    if has_fvar {
        use cosmic_text::skrifa::{MetadataProvider, raw::TableProvider};
        // Inspect the actual table before using the higher-level axes API, which treats malformed tables as empty.
        let table = face
            .fvar()
            .map_err(|error| format!("invalid font variation table: {error}"))?;
        let count = usize::from(table.axis_count());
        let version = table.version();
        let instance_size = usize::from(table.instance_size());
        let minimum_instance_size = count
            .checked_mul(4)
            .and_then(|value| value.checked_add(4))
            .ok_or("font variation size overflow")?;
        if version.major != 1
            || version.minor != 0
            || table.axis_instance_arrays_offset().to_u32() < 16
            || count == 0
            || count > 32
            || table.axis_size() != 20
            || (instance_size != minimum_instance_size
                && instance_size != minimum_instance_size + 2)
        {
            return Err("font variation metadata requires 1–32 standard-sized axes".into());
        }
        let records = table
            .axis_instance_arrays()
            .map_err(|error| format!("invalid font variation records: {error}"))?;
        if records.axes().len() != count {
            return Err("font variation axis count does not match its records".into());
        }
        let axes = face.axes();
        if axes.len() != count {
            return Err("font variation axis metadata is incomplete".into());
        }
        let mut tags = BTreeSet::new();
        let mut found = 0usize;
        for axis in axes.iter() {
            let tag = axis.tag();
            let (min, default, max) = (axis.min_value(), axis.default_value(), axis.max_value());
            if tag.validate().is_err()
                || !tags.insert(tag)
                || !min.is_finite()
                || !default.is_finite()
                || !max.is_finite()
                || min > default
                || default > max
            {
                return Err(
                    "font variation axes need unique valid tags and ordered finite ranges".into(),
                );
            }
            found += 1;
        }
        if found != count {
            return Err("font variation axis records are incomplete".into());
        }
    }
    let digest = blake3::hash(&bytes).to_hex().to_string();
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(bytes);
    let mut faces = db.faces();
    let face = faces.next().ok_or("font file has no supported face")?;
    if faces.next().is_some() {
        return Err("CSS font files must contain one unambiguous face".into());
    }
    let family = if let Some(expected) = expected_family {
        face.families
            .iter()
            .map(|(family, _)| family.as_str())
            .find(|family| family.eq_ignore_ascii_case(expected))
            .ok_or("font file does not contain the requested family")?
    } else {
        face.families
            .first()
            .map(|(family, _)| family.as_str())
            .ok_or("font has no family name")?
    };
    if family.trim() != family
        || family.is_empty()
        || family.len() > 256
        || family.chars().any(char::is_control)
    {
        return Err("font file has an unsupported family name".into());
    }
    Ok((family.to_owned(), digest))
}

/// Import with an explicit font mapping. CSS and native text layout may differ.
pub fn import_html_with_options(
    input: &str,
    fps_numerator: u32,
    fps_denominator: u32,
    root: &Path,
    font: Option<&HyperframesFont>,
) -> Result<HyperframesImport, String> {
    import_html(input, fps_numerator, fps_denominator, Some(root), font)
}

fn import_html(
    input: &str,
    fps_numerator: u32,
    fps_denominator: u32,
    project_root: Option<&Path>,
    font: Option<&HyperframesFont>,
) -> Result<HyperframesImport, String> {
    let report = hyperframes::inspect_html(input)?;
    let mut seen_ids = BTreeSet::new();
    for node in &report.markup_nodes {
        if let Some(id) = node
            .attributes
            .iter()
            .find(|attribute| attribute.name == "id")
        {
            // CSS ID selectors are ambiguous in invalid HTML with duplicate IDs.
            if id.truncated || !seen_ids.insert(id.value.as_str()) {
                return Err("duplicate or truncated HTML id cannot be imported".into());
            }
        }
    }
    let intervals = hyperframes::frame_intervals(&report, fps_numerator, fps_denominator)?;
    let declaration_by_node: BTreeMap<usize, &Declaration> = report
        .declarations
        .iter()
        .map(|item| (item.dom_ordinal, item))
        .collect();
    let interval_by_node: BTreeMap<usize, &hyperframes::FrameInterval> = intervals
        .iter()
        .map(|item| (item.dom_ordinal, item))
        .collect();
    let nodes: BTreeMap<usize, &MarkupNode> = report
        .markup_nodes
        .iter()
        .map(|node| (node.dom_ordinal, node))
        .collect();
    let mut children_by_parent = BTreeMap::<usize, Vec<&MarkupNode>>::new();
    for node in &report.markup_nodes {
        if let Some(parent) = node.parent_ordinal {
            children_by_parent.entry(parent).or_default().push(node);
        }
    }
    let bodies: Vec<&MarkupNode> = report
        .markup_nodes
        .iter()
        .filter(|node| node.tag.as_deref() == Some("body"))
        .collect();
    if bodies.len() != 1 {
        return Err("expected exactly one HTML body".into());
    }
    let body = bodies[0];
    let roots: Vec<&MarkupNode> = report
        .markup_nodes
        .iter()
        .filter(|node| {
            node.parent_ordinal == Some(body.dom_ordinal)
                && node.kind == "element"
                && !matches!(node.tag.as_deref(), Some("script" | "style"))
        })
        .collect();
    if roots.len() != 1 || roots[0].tag.as_deref() != Some("div") {
        return Err("body must contain exactly one composition div".into());
    }
    let root = roots[0];
    let mut stylesheets = crate::hyperframes_css::Stylesheets::default();
    let mut style_nodes = BTreeSet::new();
    for style_node in report
        .markup_nodes
        .iter()
        .filter(|node| node.tag.as_deref() == Some("style"))
    {
        let parent = style_node
            .parent_ordinal
            .and_then(|ordinal| nodes.get(&ordinal))
            .and_then(|node| node.tag.as_deref());
        if !matches!(parent, Some("head" | "body"))
            && style_node.parent_ordinal != Some(root.dom_ordinal)
        {
            return Err(
                "style elements are supported only in head, body or composition root".into(),
            );
        }
        let style_attrs = attributes(style_node, &["type"])?;
        if style_attrs
            .get("type")
            .is_some_and(|value| *value != "text/css")
        {
            return Err("unsupported style type".into());
        }
        let children = children_by_parent
            .get(&style_node.dom_ordinal)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if children.len() != 1 || children[0].kind != "text" || children[0].text_truncated {
            return Err("style element requires one complete text node".into());
        }
        stylesheets.append(children[0].text.as_deref().ok_or("missing CSS text")?)?;
        style_nodes.insert(style_node.dom_ordinal);
    }
    // Keep face metadata independent of the mutable cascade matcher.
    let declared_face = stylesheets.font_face().cloned();
    let mut selected_hash = None;
    let discovered_font = if font.is_none() {
        if let Some(face) = declared_face.as_ref() {
            let (family, hash) = inspect_local_font(
                project_root.ok_or("@font-face requires a project root")?,
                &face.path,
                None,
            )?;
            selected_hash = Some(hash);
            Some(HyperframesFont {
                path: face.path.clone(),
                family,
            })
        } else {
            None
        }
    } else {
        None
    };
    // CSS family names are aliases; native scenes identify the actual face family in its captured file.
    let css_family = declared_face
        .as_ref()
        .map(|face| face.family.as_str())
        .or_else(|| font.map(|mapping| mapping.family.as_str()));
    let font = font.or(discovered_font.as_ref());
    let scripts: Vec<&MarkupNode> = report
        .markup_nodes
        .iter()
        .filter(|node| node.tag.as_deref() == Some("script"))
        .collect();
    if scripts.len() > 1 {
        return Err("only one inline GSAP script is supported".into());
    }
    let parsed_timeline = if let Some(script) = scripts.first() {
        if script.parent_ordinal != Some(root.dom_ordinal)
            && script.parent_ordinal != Some(body.dom_ordinal)
        {
            return Err("GSAP script must be inside the composition or its body".into());
        }
        let script_attrs = attributes(script, &["type"])?;
        if script_attrs
            .get("type")
            .is_some_and(|kind| !matches!(*kind, "text/javascript" | "application/javascript"))
        {
            return Err("unsupported script type".into());
        }
        let children: Vec<_> = report
            .markup_nodes
            .iter()
            .filter(|node| node.parent_ordinal == Some(script.dom_ordinal))
            .collect();
        if children.len() != 1 || children[0].kind != "text" || children[0].text_truncated {
            return Err("GSAP script must contain one untruncated text node".into());
        }
        Some(crate::hyperframes_gsap::parse(
            children[0].text.as_deref().ok_or("missing GSAP script")?,
        )?)
    } else {
        None
    };
    let root_attrs = attributes(
        root,
        &[
            "id",
            "class",
            "data-composition-id",
            "data-width",
            "data-height",
            "data-duration",
            "data-start",
            "style",
        ],
    )?;
    let composition_id = required(&root_attrs, "data-composition-id")?;
    if parsed_timeline
        .as_ref()
        .is_some_and(|timeline| timeline.composition_id != composition_id)
    {
        return Err("GSAP timeline registration does not match the composition ID".into());
    }
    let width = positive_integer(required(&root_attrs, "data-width")?, "data-width")?;
    let height = positive_integer(required(&root_attrs, "data-height")?, "data-height")?;
    let layout = hyperframes_layout::resolve(&report, root, &stylesheets, width, height)?;
    let root_css = if let Some(layout) = &layout {
        layout.root_css.clone()
    } else {
        stylesheets.computed(
            root_attrs.get("id").copied(),
            root_attrs.get("class").copied(),
            root_attrs.get("style").copied(),
        )?
    };
    let root_style = style(
        &root_css,
        &[
            "position",
            "width",
            "height",
            "background-color",
            "overflow",
        ],
    )?;
    require_equal(&root_style, "position", "relative")?;
    require_equal(&root_style, "overflow", "hidden")?;
    if pixels(required(&root_style, "width")?, "width")? != i64::from(width)
        || pixels(required(&root_style, "height")?, "height")? != i64::from(height)
    {
        return Err("composition CSS size must match data-width and data-height".into());
    }
    let background = color(required(&root_style, "background-color")?)?;
    let root_declaration = declaration_by_node
        .get(&root.dom_ordinal)
        .ok_or("missing composition declaration")?;
    require_absolute_time(root_declaration)?;
    let root_interval = interval_by_node
        .get(&root.dom_ordinal)
        .ok_or("missing composition timing")?;
    let (root_start, duration_frames) = authored_interval(root_interval)?;
    if root_start != 0 || duration_frames == 0 {
        return Err("composition must start at zero and span at least one frame".into());
    }
    let mut layers = Vec::new();
    // Rich layout scopes keep paint order independently for each editable composition.
    let mut scoped_layers = BTreeMap::<usize, Vec<(u8, usize, serde_json::Value)>>::new();
    let mut leaf_compositions = Vec::new();
    let mut scopes =
        BTreeMap::<usize, (u64, u64)>::from([(root.dom_ordinal, (0, duration_frames))]);
    // Preserve source-time evidence separately from the rounded visibility interval.
    let mut scope_exact = BTreeMap::<usize, bool>::from([(
        root.dom_ordinal,
        timing_boundaries_align(root_declaration, fps_numerator, fps_denominator),
    )]);
    let viewport = hyperframes_layout::Rect {
        x: 0,
        y: 0,
        width: i64::from(width),
        height: i64::from(height),
    };
    let mut scope_boxes = BTreeMap::from([(root.dom_ordinal, viewport)]);
    let mut assets = Vec::new();
    let mut asset_ids = BTreeMap::<String, String>::new();
    let mut video_metadata =
        BTreeMap::<String, crate::hyperframes_video::HyperframesVideoMetadata>::new();
    let mut audio_metadata =
        BTreeMap::<String, (rve_audio::AudioFormat, u64, String, String)>::new();
    let mut audio_format: Option<rve_audio::AudioFormat> = None;
    let mut audio_assets = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut accepted_text_nodes = BTreeSet::new();
    // An unused local face remains part of the editable source's asset set.
    let mut font_used = declared_face.is_some();
    for node in &report.markup_nodes {
        if node.text_truncated || node.attributes.iter().any(|attribute| attribute.truncated) {
            return Err("truncated HTML text or attribute cannot be imported".into());
        }
        if scripts.first().is_some_and(|script| {
            node.dom_ordinal == script.dom_ordinal
                || node.parent_ordinal == Some(script.dom_ordinal)
        }) {
            continue;
        }
        if style_nodes.contains(&node.dom_ordinal)
            || node
                .parent_ordinal
                .is_some_and(|parent| style_nodes.contains(&parent))
        {
            continue;
        }
        if accepted_text_nodes.contains(&node.dom_ordinal) {
            continue;
        }
        match node.kind {
            "document" | "doctype" | "comment" => continue,
            "text"
                if node
                    .text
                    .as_deref()
                    .is_some_and(|text| text.trim().is_empty()) =>
            {
                continue;
            }
            "text" => return Err("visible text is not supported by this importer".into()),
            "element" => {}
            _ => return Err(format!("unsupported HTML node kind {}", node.kind)),
        }
        if node.dom_ordinal == root.dom_ordinal {
            continue;
        }
        if matches!(node.tag.as_deref(), Some("html" | "head" | "body")) {
            attributes(node, &[])?;
            continue;
        }
        let planned = layout
            .as_ref()
            .and_then(|layout| layout.elements.get(&node.dom_ordinal));
        let root_audio =
            node.parent_ordinal == Some(root.dom_ordinal) && node.tag.as_deref() == Some("audio");
        if (!root_audio && layout.is_some() && planned.is_none())
            || (layout.is_none() && node.parent_ordinal != Some(root.dom_ordinal))
            || !matches!(
                node.tag.as_deref(),
                Some(
                    "div"
                        | "section"
                        | "article"
                        | "header"
                        | "footer"
                        | "main"
                        | "aside"
                        | "nav"
                        | "span"
                        | "img"
                        | "video"
                        | "audio"
                )
            )
        {
            let parent = node
                .parent_ordinal
                .and_then(|id| nodes.get(&id))
                .and_then(|parent| parent.tag.as_deref())
                .unwrap_or("document");
            return Err(format!(
                "unsupported element {:?} inside {parent}",
                node.tag
            ));
        }
        if node.tag.as_deref() == Some("audio") {
            let attrs = attributes(
                node,
                &[
                    "id",
                    "class",
                    "data-start",
                    "data-duration",
                    "data-media-start",
                    "data-volume",
                    "data-fade-in",
                    "data-fade-out",
                    "src",
                ],
            )?;
            if attrs.get("class").is_some_and(|value| *value != "clip") {
                return Err("only the HyperFrames clip class is supported".into());
            }
            let id = required(&attrs, "id")?;
            if !stylesheets
                .computed(Some(id), attrs.get("class").copied(), None)?
                .is_empty()
            {
                return Err("CSS applied to audio is unsupported".into());
            }
            let src = required(&attrs, "src")?;
            let gain = match attrs.get("data-volume") {
                None => 1.0_f32,
                Some(raw) => {
                    let raw = raw.trim();
                    if raw.is_empty() || raw.len() > 64 {
                        return Err("audio data-volume must be a bounded numeric literal".into());
                    }
                    let value = raw
                        .parse::<f64>()
                        .map_err(|_| "audio data-volume must be numeric")?;
                    // The reference documents a static linear gain capped at 3.98.
                    if !value.is_finite() || !(0.0..=3.98).contains(&value) {
                        return Err(
                            "audio data-volume must be finite and between 0 and 3.98".into()
                        );
                    }
                    value as f32
                }
            };
            if !rve_scene::safe_relative_path(src)
                || src.trim() != src
                || src
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
                || !src.to_ascii_lowercase().ends_with(".wav")
            {
                return Err(format!(
                    "audio {id} requires a plain project-relative WAV path"
                ));
            }
            // Fallback markup could carry behavior the static importer cannot preserve.
            if children_by_parent
                .get(&node.dom_ordinal)
                .is_some_and(|children| {
                    children.iter().any(|child| {
                        child.kind != "text"
                            || child
                                .text
                                .as_deref()
                                .is_none_or(|text| !text.trim().is_empty())
                    })
                })
            {
                return Err("audio fallback markup is unsupported".into());
            }
            let root = project_root.ok_or("audio import requires a project root")?;
            if !audio_metadata.contains_key(src) {
                if audio_metadata.len() >= 64 {
                    return Err("audio source count exceeds import limit".into());
                }
                // The metadata and identity originate from the same bounded on-disk snapshot.
                let (format, samples, digest) = crate::audio_inputs::probe_import_wav(root, src)
                    .map_err(|error| format!("WAV metadata admission failed: {error}"))?;
                if !(1..=2).contains(&format.channels) {
                    return Err("WAV audio must be mono or stereo".into());
                }
                let asset_id = format!("hf_audio_{}", audio_assets.len());
                audio_assets.push(json!({"id":asset_id.clone(),"path":src}));
                audio_metadata.insert(src.to_owned(), (format, samples, asset_id, digest));
            }
            let (format, source_samples, asset_id, _) =
                audio_metadata.get(src).ok_or("missing audio metadata")?;
            if audio_format.is_some_and(|previous| previous != *format) {
                return Err(
                    "all imported WAV sources must share sample rate and channel count".into(),
                );
            }
            audio_format = Some(*format);
            let declaration = declaration_by_node
                .get(&node.dom_ordinal)
                .ok_or("missing audio timing declaration")?;
            let start_raw = match declaration.start.as_ref() {
                None | Some(TimeValue::DefaultZero { .. }) => "0",
                Some(TimeValue::Decimal { raw, seconds }) if !seconds.negative => raw.trim(),
                _ => return Err("audio requires an absolute nonnegative start".into()),
            };
            let duration_raw = match declaration.duration.as_ref() {
                Some(TimeValue::Decimal { raw, seconds })
                    if !seconds.negative && seconds.numerator > 0 =>
                {
                    raw.trim()
                }
                _ => return Err("audio requires an explicit positive duration".into()),
            };
            // Frame and PCM boundaries must coincide exactly; no implicit clock rounding is introduced.
            let (start_frame, end_frame) = hyperframes::exact_frame_range(
                start_raw,
                duration_raw,
                fps_numerator,
                fps_denominator,
            )
            .ok_or("audio start and end must align exactly to scene frames")?;
            let (start_sample, end_sample) =
                hyperframes::exact_frame_range(start_raw, duration_raw, format.sample_rate, 1)
                    .ok_or("audio start and end must align exactly to samples")?;
            let sample_count = end_sample
                .checked_sub(start_sample)
                .ok_or("audio sample range overflow")?;
            let fade_samples = |attribute: &str| -> Result<u64, String> {
                let seconds = attrs.get(attribute).copied().unwrap_or("0").trim();
                // The exact converter preserves fractional seconds without rounding to PCM samples.
                hyperframes::exact_frame_range(seconds, "1", format.sample_rate, 1)
                    .map(|range| range.0)
                    .ok_or_else(|| format!("{attribute} must be nonnegative and sample-aligned"))
            };
            let fade_in = fade_samples("data-fade-in")?;
            let fade_out = fade_samples("data-fade-out")?;
            // The reference rescales overlapping fades; that separate time-warp is not yet implemented.
            if fade_in
                .checked_add(fade_out)
                .is_none_or(|total| total > sample_count)
            {
                return Err(
                    "combined audio fade lengths exceeding the clip are unsupported".into(),
                );
            }
            // A one-second positive range lets the exact converter admit a zero trim without rounding.
            let trim_raw = attrs.get("data-media-start").copied().unwrap_or("0").trim();
            let source_start = hyperframes::exact_frame_range(trim_raw, "1", format.sample_rate, 1)
                .map(|range| range.0)
                .ok_or("audio media start must be a nonnegative exact sample boundary")?;
            let source_end = source_start
                .checked_add(sample_count)
                .ok_or("audio source range overflow")?;
            if end_frame > duration_frames || sample_count == 0 || source_end > *source_samples {
                return Err(format!("audio {id} exceeds its composition or WAV source"));
            }
            let channels = usize::from(format.channels);
            let matrix: Vec<Vec<f32>> = (0..channels)
                .map(|out| {
                    (0..channels)
                        .map(|input| if input == out { 1.0 } else { 0.0 })
                        .collect()
                })
                .collect();
            let mut track = json!({"id":id,"asset":asset_id,"start_frame":start_frame,"end_frame":end_frame,
                "source_start_sample":source_start,"source_end_sample":source_end,"gain":gain,"fade_in_samples":fade_in,
                "fade_out_samples":0,"loop":false,"channel_map":matrix});
            if fade_out > 0 {
                // The transition envelope uses (end - sample) / length, matching the reference edge.
                track["transition"] =
                    json!({"fade_out":{"start":end_sample - fade_out,"end":end_sample}});
            }
            audio_tracks.push(track);
            continue;
        }
        let is_image = node.tag.as_deref() == Some("img");
        let is_video = node.tag.as_deref() == Some("video");
        let child_nodes = children_by_parent
            .get(&node.dom_ordinal)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let is_text = !is_image
            && !is_video
            && child_nodes.iter().any(|child| {
                child.kind == "text"
                    && child
                        .text
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
            });
        let text = if is_text {
            if child_nodes.len() != 1
                || child_nodes[0].kind != "text"
                || child_nodes[0].text_truncated
            {
                return Err(format!(
                    "text element {} requires exactly one complete text node",
                    node.dom_ordinal
                ));
            }
            accepted_text_nodes.insert(child_nodes[0].dom_ordinal);
            Some(child_nodes[0].text.as_deref().ok_or("missing text node")?)
        } else {
            None
        };
        let attrs = if is_video {
            attributes(
                node,
                &[
                    "id",
                    "class",
                    "data-start",
                    "data-duration",
                    "style",
                    "src",
                    "muted",
                    "playsinline",
                ],
            )?
        } else if is_image {
            attributes(
                node,
                &[
                    "id",
                    "class",
                    "data-start",
                    "data-duration",
                    "style",
                    "src",
                    "alt",
                ],
            )?
        } else {
            attributes(
                node,
                &["id", "class", "data-start", "data-duration", "style"],
            )?
        };
        let id = if let Some(planned) = planned {
            planned.id.as_str()
        } else {
            required(&attrs, "id")?
        };
        let owner = planned.map_or(root.dom_ordinal, |entry| entry.owner);
        let owner_span = *scopes.get(&owner).ok_or("missing parent layout scope")?;
        let owner_exact = *scope_exact
            .get(&owner)
            .ok_or("missing parent timing evidence")?;
        let explicitly_timed =
            attrs.contains_key("data-start") || attrs.contains_key("data-duration");
        let declaration = declaration_by_node.get(&node.dom_ordinal).copied();
        let (start, end) = if planned.is_some() && !explicitly_timed {
            owner_span
        } else {
            let declaration = declaration.ok_or("missing layer declaration")?;
            require_layer_time(declaration)?;
            let interval = interval_by_node
                .get(&node.dom_ordinal)
                .ok_or("missing layer timing")?;
            authored_interval(interval)?
        };
        if start >= end || start < owner_span.0 || end > owner_span.1 {
            return Err(format!(
                "layer {id} must fit its parent visibility interval and span at least one frame"
            ));
        }
        if is_video && !explicitly_timed && !owner_exact {
            return Err(format!(
                "video {id} inherits an original parent boundary that is not frame-aligned"
            ));
        }
        let owner_box = *scope_boxes
            .get(&owner)
            .ok_or("missing parent layout coordinates")?;
        if let Some(entry) = planned.filter(|entry| entry.group) {
            scopes.insert(node.dom_ordinal, (start, end));
            let exact = if explicitly_timed {
                declaration.is_some_and(|item| {
                    timing_boundaries_align(item, fps_numerator, fps_denominator)
                })
            } else {
                true
            };
            scope_exact.insert(node.dom_ordinal, owner_exact && exact);
            // A hidden-overflow group's own viewport travels with its outer transform.
            scope_boxes.insert(
                node.dom_ordinal,
                if entry.clip { entry.rect } else { viewport },
            );
        }
        let computed_css = if let Some(planned) = planned {
            planned.css.clone()
        } else {
            stylesheets.computed(
                Some(id),
                attrs.get("class").copied(),
                attrs.get("style").copied(),
            )?
        };
        let css = if is_text {
            style(
                &computed_css,
                &[
                    "position",
                    "left",
                    "top",
                    "width",
                    "height",
                    "font-family",
                    "font-size",
                    "font-weight",
                    "font-style",
                    "color",
                    "white-space",
                    "opacity",
                    "background-color",
                    "border-radius",
                ],
            )?
        } else if is_image || is_video {
            style(
                &computed_css,
                &[
                    "position",
                    "left",
                    "top",
                    "width",
                    "height",
                    "object-fit",
                    "opacity",
                    "background-color",
                    "border-radius",
                ],
            )?
        } else {
            style(
                &computed_css,
                &[
                    "position",
                    "left",
                    "top",
                    "width",
                    "height",
                    "background-color",
                    "border-radius",
                    "opacity",
                ],
            )?
        };
        require_equal(&css, "position", "absolute")?;
        let x = pixels(required(&css, "left")?, "left")?;
        let y = pixels(required(&css, "top")?, "top")?;
        let w = pixels(required(&css, "width")?, "width")?;
        let h = pixels(required(&css, "height")?, "height")?;
        // In-bounds integral geometry avoids claiming unimplemented CSS clipping.
        if x < 0
            || y < 0
            || w <= 0
            || h <= 0
            || x.checked_add(w).is_none_or(|end| end > i64::from(width))
            || y.checked_add(h).is_none_or(|end| end > i64::from(height))
        {
            return Err(format!(
                "layer {id} must have positive in-bounds integer pixel geometry"
            ));
        }
        let opacity = match css.get("opacity") {
            Some(value) => opacity(value)?,
            None => 1.0,
        };
        let (content, fill) = if planned.is_some_and(|entry| entry.group) {
            // Group opacity applies once to the composited children, not independently to every child.
            (
                json!({"type":"composition","composition":format!("hf_group_{}", node.dom_ordinal)}),
                [1.0, 1.0, 1.0, 1.0],
            )
        } else if is_text {
            let mapping =
                font.ok_or("text import requires an explicit project-local font mapping")?;
            if !rve_scene::safe_relative_path(&mapping.path)
                || mapping.path.trim() != mapping.path
                || mapping
                    .path
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
            {
                return Err("font requires a plain safe project-relative path".into());
            }
            if mapping.family.is_empty()
                || mapping.family.trim() != mapping.family
                || mapping.family.chars().any(char::is_control)
            {
                return Err("font family must be a nonempty plain name".into());
            }
            let requested_family =
                crate::hyperframes_css::family_name(required(&css, "font-family")?)?;
            if !requested_family.eq_ignore_ascii_case(css_family.ok_or("missing CSS font family")?)
            {
                return Err("CSS font-family must match the project-local font family".into());
            }
            require_equal(&css, "white-space", "pre")?;
            if css
                .get("font-weight")
                .is_some_and(|value| !matches!(*value, "normal" | "400"))
                || css
                    .get("font-style")
                    .is_some_and(|value| *value != "normal")
            {
                return Err("text supports only the selected regular font face".into());
            }
            let size = pixels(required(&css, "font-size")?, "font-size")?;
            if size <= 0 {
                return Err("font-size must be positive".into());
            }
            let fill = color(required(&css, "color")?)?;
            font_used = true;
            // Native shaping and vertical metrics are not a browser layout implementation.
            (
                json!({"type":"text","text":text.ok_or("missing text")?,"font":"hf_font_0","size":size,"max_width":w}),
                fill,
            )
        } else if is_video {
            if !attrs.contains_key("muted") {
                return Err(format!("video {id} must be muted"));
            }
            if css.get("object-fit").is_some_and(|fit| *fit != "fill") {
                return Err("video object-fit must be fill".into());
            }
            let src = required(&attrs, "src")?;
            if !rve_scene::safe_relative_path(src)
                || src.trim() != src
                || src
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
                || !src.to_ascii_lowercase().ends_with(".mp4")
            {
                return Err(format!(
                    "video {id} requires a plain project-relative MP4 path"
                ));
            }
            let root = project_root.ok_or("video import requires a project root")?;
            // One bounded probe per distinct source avoids repeated decoding for reused clips.
            if !video_metadata.contains_key(src) {
                if video_metadata.len() >= 64 {
                    return Err("video source count exceeds import limit".into());
                }
                video_metadata.insert(src.to_owned(), crate::hyperframes_video::probe(root, src)?);
            }
            let metadata = video_metadata.get(src).ok_or("missing video metadata")?;
            let source_frames = if explicitly_timed {
                video_source_frames(
                    declaration.ok_or("video requires an explicit timing declaration")?,
                    metadata,
                    fps_numerator,
                    fps_denominator,
                )?
            } else {
                // An inherited interval already starts on the owner's frame grid.
                video_source_frames_for_interval(
                    start,
                    end,
                    metadata,
                    fps_numerator,
                    fps_denominator,
                )?
            };
            let asset_id = if let Some(asset_id) = asset_ids.get(src) {
                asset_id.clone()
            } else {
                let asset_id = format!("hf_clip_{}", assets.len());
                assets.push(json!({"id":asset_id.clone(),"path":src,"kind":"clip"}));
                asset_ids.insert(src.to_owned(), asset_id.clone());
                asset_id
            };
            (
                json!({"type":"video_clip","asset":asset_id,"width":w,"height":h,
                "source_fps":{"numerator":metadata.fps_numerator,"denominator":metadata.fps_denominator},
                "source_start_frame":0,"source_frames":source_frames}),
                [1.0, 1.0, 1.0, 1.0],
            )
        } else if is_image {
            if css.get("object-fit").is_some_and(|fit| *fit != "fill") {
                return Err("image object-fit must be fill".into());
            }
            let src = required(&attrs, "src")?;
            // URL decoding, query strings and fragments do not have filesystem-path semantics.
            if !rve_scene::safe_relative_path(src)
                || src.trim() != src
                || src
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
            {
                return Err(format!("image {id} requires a plain safe relative path"));
            }
            let lower = src.to_ascii_lowercase();
            let (kind, content_type) = if lower.ends_with(".png") {
                ("png", "image")
            } else if lower.ends_with(".svg") {
                ("svg", "svg")
            } else {
                return Err(format!("image {id} must use a PNG or SVG file"));
            };
            let asset_id = if let Some(asset_id) = asset_ids.get(src) {
                asset_id.clone()
            } else {
                let asset_id = format!("hf_img_{}", assets.len());
                assets.push(json!({"id":asset_id.clone(),"path":src,"kind":kind}));
                asset_ids.insert(src.to_owned(), asset_id.clone());
                asset_id
            };
            (
                json!({"type":content_type,"asset":asset_id,"width":w,"height":h}),
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            let fill = match css.get("background-color") {
                Some(value) => color(value)?,
                None if planned.is_some() => [0.0; 4],
                None => return Err("missing background-color".into()),
            };
            let radius = match css.get("border-radius") {
                Some(value) => pixels(value, "border-radius")?,
                None => 0,
            };
            // CSS can rescale oversized radii; reject those instead of silently changing geometry.
            if radius < 0 || radius > w.min(h) / 2 {
                return Err(format!("layer {id} has an unsupported border radius"));
            }
            (
                json!({"type":"rect","width":w,"height":h,"radius":radius}),
                fill,
            )
        };
        let group = planned.is_some_and(|entry| entry.group);
        let (layer_x, layer_y) = if group && planned.is_some_and(|entry| !entry.clip) {
            (-owner_box.x, -owner_box.y)
        } else {
            (x - owner_box.x, y - owner_box.y)
        };
        let mut layer = json!({"id":id,"content":content,"color":fill,
            "transform":{"x":layer_x,"y":layer_y,"opacity":opacity},"start_frame":start,"end_frame":end});
        if is_video {
            // Video media time starts at layer visibility, independently of owner-frame GSAP tracks.
            layer["clip_clock"] = json!({"numerator":1,"denominator":1});
        }
        let decorated_leaf = !group
            && (is_text || is_image || is_video)
            && (css.contains_key("background-color")
                || css.contains_key("border-radius")
                || planned.is_some_and(|entry| entry.clip));
        if decorated_leaf {
            let radius = css
                .get("border-radius")
                .map(|value| pixels(value, "border-radius"))
                .transpose()?
                .unwrap_or(0);
            if radius < 0 || radius > w.min(h) / 2 {
                return Err(format!("layer {id} has an unsupported border radius"));
            }
            let box_clip = is_image || is_video || planned.is_some_and(|entry| entry.clip);
            let (surface_width, surface_height, outer_x, outer_y, inner_x, inner_y) = if box_clip {
                (w, h, layer_x, layer_y, 0_i64, 0_i64)
            } else {
                // A root-space surface lets text translate into a clipped ancestor without losing its initial pixels.
                (
                    viewport.width,
                    viewport.height,
                    -owner_box.x,
                    -owner_box.y,
                    x,
                    y,
                )
            };
            let unique = |kind: &str| -> Result<String, String> {
                let mut serial = 0_u32;
                loop {
                    let candidate = format!("hf_{kind}_{}_{}", node.dom_ordinal, serial);
                    if !seen_ids.contains(candidate.as_str()) {
                        return Ok(candidate);
                    }
                    serial = serial.checked_add(1).ok_or("internal layer ID overflow")?;
                }
            };
            let mut inner = layer;
            inner["id"] = json!(unique("leaf_content")?);
            inner["transform"] = json!({"x":inner_x,"y":inner_y,"opacity":1});
            if box_clip && radius > 0 {
                // The mask is local to the box, so later outer translations carry the clip with the media.
                inner["mask"] =
                    json!({"content":{"type":"rect","width":w,"height":h,"radius":radius}});
            }
            let mut children = Vec::new();
            if let Some(background) = css.get("background-color") {
                children.push(json!({"id":unique("leaf_background")?,"content":{"type":"rect","width":w,"height":h,"radius":radius},
                    "color":color(background)?,"transform":{"x":inner_x,"y":inner_y},"start_frame":0,"end_frame":duration_frames}));
            }
            children.push(inner);
            let composition = format!("hf_leaf_comp_{}", node.dom_ordinal);
            leaf_compositions.push(json!({"id":composition,"width":surface_width,"height":surface_height,
                "duration_frames":duration_frames,"seed":0,"background":[0,0,0,0],"layers":children}));
            let identity_duration = duration_frames
                .checked_add(1)
                .ok_or("composition clock overflow")?;
            layer = json!({"id":id,"content":{"type":"composition","composition":format!("hf_leaf_comp_{}", node.dom_ordinal)},
                "color":[1,1,1,1],"transform":{"x":outer_x,"y":outer_y,"opacity":opacity},"start_frame":start,"end_frame":end,
                "timeline":{"stages":[{"mapping":{"start_frame":0,"duration_frames":identity_duration,"delay_frames":0,
                    "stagger_frames":0,"iterations":1,"direction":"normal"},"stagger_index":0}]}});
        }
        if group {
            // Identity timing keeps descendant keyframes in the document's composition clock.
            // One extra frame avoids the timeline's final fractional-frame hold inside this composition.
            let identity_duration = duration_frames
                .checked_add(1)
                .ok_or("composition clock overflow")?;
            layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":0,"duration_frames":identity_duration,
                "delay_frames":0,"stagger_frames":0,"iterations":1,"direction":"normal"},"stagger_index":0}]});
        }
        if let Some(planned) = planned {
            scoped_layers.entry(owner).or_default().push((
                planned.paint_rank,
                node.dom_ordinal,
                layer,
            ));
        } else {
            layers.push(layer);
        }
    }
    let mut compositions = leaf_compositions;
    if let Some(layout) = &layout {
        let collect =
            |items: Option<Vec<(u8, usize, serde_json::Value)>>| -> Vec<serde_json::Value> {
                let mut items = items.unwrap_or_default();
                // Positioned boxes paint over in-flow boxes; equal paint classes retain DOM order.
                items.sort_by_key(|(rank, ordinal, _)| (*rank, *ordinal));
                items.into_iter().map(|(_, _, value)| value).collect()
            };
        layers = collect(scoped_layers.remove(&root.dom_ordinal));
        for (ordinal, element) in &layout.elements {
            if !element.group {
                continue;
            }
            let mut children = collect(scoped_layers.remove(ordinal));
            let own_box = *scope_boxes
                .get(ordinal)
                .ok_or("missing group layout coordinates")?;
            let css = style(
                &element.css,
                &[
                    "position",
                    "left",
                    "top",
                    "width",
                    "height",
                    "background-color",
                    "border-radius",
                    "opacity",
                ],
            )?;
            let radius = css
                .get("border-radius")
                .map(|value| pixels(value, "border-radius"))
                .transpose()?
                .unwrap_or(0);
            if radius < 0 || radius > element.rect.width.min(element.rect.height) / 2 {
                return Err("unsupported group border radius".into());
            }
            if element.clip && radius > 0 {
                // Keep the rounded clip within the moving box; its mask does not need animated owner coordinates.
                let content_id = format!("hf_group_content_{ordinal}");
                compositions.push(json!({"id":content_id,"width":own_box.width,"height":own_box.height,
                    "duration_frames":duration_frames,"seed":0,"background":[0,0,0,0],"layers":children}));
                let mut serial = 0u32;
                let proxy = loop {
                    let candidate = format!("hf_clip_{ordinal}_{serial}");
                    if !seen_ids.contains(candidate.as_str()) {
                        break candidate;
                    }
                    serial = serial.checked_add(1).ok_or("clip layer ID overflow")?;
                };
                let identity_duration = duration_frames
                    .checked_add(1)
                    .ok_or("composition clock overflow")?;
                children = vec![
                    json!({"id":proxy,"content":{"type":"composition","composition":format!("hf_group_content_{ordinal}")},
                    "color":[1,1,1,1],"start_frame":0,"end_frame":duration_frames,
                    "timeline":{"stages":[{"mapping":{"start_frame":0,"duration_frames":identity_duration,"delay_frames":0,
                        "stagger_frames":0,"iterations":1,"direction":"normal"},"stagger_index":0}]},
                    "mask":{"content":{"type":"rect","width":element.rect.width,"height":element.rect.height,"radius":radius}}}),
                ];
            }
            if let Some(background) = &element.background {
                let fill = color(background)?;
                if fill[3] != 0.0 {
                    let mut serial = 0u32;
                    let name = loop {
                        let candidate = format!("hf_background_{ordinal}_{serial}");
                        if !seen_ids.contains(candidate.as_str()) {
                            break candidate;
                        }
                        serial = serial
                            .checked_add(1)
                            .ok_or("background layer ID overflow")?;
                    };
                    children.insert(0, json!({"id":name,"content":{"type":"rect","width":element.rect.width,
                        "height":element.rect.height,"radius":radius},"color":fill,
                        "transform":{"x":element.rect.x - own_box.x,"y":element.rect.y - own_box.y},"start_frame":0,"end_frame":duration_frames}));
                }
            }
            // Visible overflow uses root coordinates; a hidden box uses its own clipped viewport.
            compositions.push(json!({"id":format!("hf_group_{ordinal}"),"width":own_box.width,"height":own_box.height,
                "duration_frames":duration_frames,"seed":0,"background":[0,0,0,0],"layers":children}));
        }
        if !scoped_layers.is_empty() {
            return Err("unresolved nested layout owner".into());
        }
    }
    if layers.is_empty() {
        return Err("composition contains no supported layers".into());
    }
    let mut font_hashes = BTreeMap::new();
    let fonts = if font_used {
        let mapping = font.ok_or("text font mapping disappeared")?;
        let hash = match selected_hash {
            Some(hash) => hash,
            None => {
                inspect_local_font(
                    project_root.ok_or("font import requires a project root")?,
                    &mapping.path,
                    Some(&mapping.family),
                )?
                .1
            }
        };
        font_hashes.insert(mapping.path.clone(), hash);
        vec![json!({"id":"hf_font_0","path":mapping.path,"family":mapping.family})]
    } else {
        Vec::new()
    };
    let mut document = json!({"schema_version":rve_scene::SCHEMA_VERSION,"name":composition_id,"width":width,"height":height,
        "fps":{"numerator":fps_numerator,"denominator":fps_denominator},"duration_frames":duration_frames,
        "background":background,"fonts":fonts,"assets":assets,"layers":layers});
    if !compositions.is_empty() {
        document["compositions"] = serde_json::Value::Array(compositions);
    }
    if let Some(format) = audio_format {
        document["audio"] = json!({"sample_rate":format.sample_rate,"channels":format.channels,
            "assets":audio_assets,"tracks":audio_tracks,"word_cues":[]});
    }
    // This is builder-owned JSON; modern scene versions require the bounded byte decoder.
    let mut scene: Scene = crate::generated_scene::parse_generated_scene(&document)
        .map_err(|error| format!("native scene conversion failed: {error}"))?;
    if let Some(timeline) = parsed_timeline {
        // Selector lists and class selectors follow document order, as querySelectorAll does.
        let dom: Vec<(Option<&str>, &str)> = report
            .markup_nodes
            .iter()
            .filter(|node| node.kind == "element")
            .map(|node| {
                let attribute = |name: &str| {
                    node.attributes
                        .iter()
                        .find(|attribute| attribute.name == name)
                        .map(|attribute| attribute.value.as_str())
                };
                (attribute("id"), attribute("class").unwrap_or(""))
            })
            .collect();
        apply_gsap(&mut scene, timeline, fps_numerator, fps_denominator, &dom)?;
    }
    if let Some(layout) = &layout {
        let mut paint_order = BTreeMap::<String, (u8, usize)>::new();
        for (ordinal, element) in &layout.elements {
            let target = scene
                .layers
                .iter()
                .chain(
                    scene
                        .compositions
                        .iter()
                        .flat_map(|composition| composition.layers.iter()),
                )
                .find(|layer| layer.id == element.id)
                .ok_or("missing layout layer")?;
            let mut rank = element.paint_rank;
            if target.animations.iter().any(|track| {
                matches!(
                    track.property,
                    rve_scene::Property::X | rve_scene::Property::Y
                )
            }) {
                // A CSS transform establishes a stacking context as soon as its first visible tween starts.
                rank = 1;
            }
            if let Some(opacity) = target
                .animations
                .iter()
                .find(|track| track.property == rve_scene::Property::Opacity)
            {
                let opaque = opacity.keyframes.iter().any(|key| key.value >= 1.0);
                let translucent = opacity.keyframes.iter().any(|key| key.value < 1.0);
                if element.has_siblings && opaque && translucent {
                    return Err(
                        "opacity animation changes the CSS stacking context among sibling boxes"
                            .into(),
                    );
                }
                if translucent && !opaque {
                    rank = 1;
                }
            }
            paint_order.insert(element.id.clone(), (rank, *ordinal));
        }
        for element in layout
            .elements
            .values()
            .filter(|element| element.opacity_changes_stacking)
        {
            let target = scene
                .layers
                .iter()
                .chain(
                    scene
                        .compositions
                        .iter()
                        .flat_map(|composition| composition.layers.iter()),
                )
                .find(|layer| layer.id == element.id)
                .ok_or("missing layout stacking layer")?;
            if target
                .animations
                .iter()
                .any(|track| track.property == rve_scene::Property::Opacity)
            {
                return Err(
                    "opacity animation that can change descendant stacking context is unsupported"
                        .into(),
                );
            }
        }
        fn translated(layer: &rve_scene::Layer) -> bool {
            layer.animations.iter().any(|track| {
                matches!(
                    track.property,
                    rve_scene::Property::X | rve_scene::Property::Y
                )
            })
        }
        fn translated_child(
            scene: &Scene,
            id: &str,
            visiting: &mut BTreeSet<String>,
        ) -> Result<bool, String> {
            if !visiting.insert(id.to_owned()) {
                return Err("cyclic layout composition".into());
            }
            let composition = scene
                .compositions
                .iter()
                .find(|composition| composition.id == id)
                .ok_or("missing layout composition")?;
            for child in &composition.layers {
                if translated(child) {
                    return Ok(true);
                }
                if let rve_scene::Content::Composition { composition } = &child.content
                    && translated_child(scene, composition, visiting)?
                {
                    return Ok(true);
                }
            }
            visiting.remove(id);
            Ok(false)
        }
        fn creates_stacking(layer: &rve_scene::Layer) -> bool {
            if translated(layer) {
                return true;
            }
            layer
                .animations
                .iter()
                .find(|track| track.property == rve_scene::Property::Opacity)
                .map_or(layer.transform.opacity < 1.0, |track| {
                    track.keyframes.iter().any(|key| key.value < 1.0)
                })
        }
        fn stacking_child(
            scene: &Scene,
            id: &str,
            visiting: &mut BTreeSet<String>,
        ) -> Result<bool, String> {
            if !visiting.insert(id.to_owned()) {
                return Err("cyclic layout composition".into());
            }
            let composition = scene
                .compositions
                .iter()
                .find(|composition| composition.id == id)
                .ok_or("missing layout composition")?;
            for child in &composition.layers {
                // Synthetic proxy and background layers have identity opacity and do not create CSS contexts.
                if creates_stacking(child) {
                    return Ok(true);
                }
                if let rve_scene::Content::Composition { composition } = &child.content
                    && stacking_child(scene, composition, visiting)?
                {
                    return Ok(true);
                }
            }
            visiting.remove(id);
            Ok(false)
        }
        for element in layout
            .elements
            .values()
            .filter(|element| element.group && element.has_siblings)
        {
            let target = scene
                .layers
                .iter()
                .chain(
                    scene
                        .compositions
                        .iter()
                        .flat_map(|composition| composition.layers.iter()),
                )
                .find(|layer| layer.id == element.id)
                .ok_or("missing layout group")?;
            let isolated_by_opacity = target
                .animations
                .iter()
                .find(|track| track.property == rve_scene::Property::Opacity)
                .map_or(target.transform.opacity < 1.0, |track| {
                    track.keyframes.iter().all(|key| key.value < 1.0)
                });
            if !isolated_by_opacity
                && !translated(target)
                && let rve_scene::Content::Composition { composition } = &target.content
                && stacking_child(&scene, composition, &mut BTreeSet::new())?
            {
                // Positioned, transformed or translucent descendants can escape a non-isolating CSS parent.
                return Err("descendant stacking context crossing a non-isolating sibling group is unsupported".into());
            }
        }
        for element in layout
            .elements
            .values()
            .filter(|element| element.group && !element.clip)
        {
            let target = scene
                .layers
                .iter()
                .chain(
                    scene
                        .compositions
                        .iter()
                        .flat_map(|composition| composition.layers.iter()),
                )
                .find(|layer| layer.id == element.id)
                .ok_or("missing layout group")?;
            if translated(target)
                && let rve_scene::Content::Composition { composition } = &target.content
                && translated_child(&scene, composition, &mut BTreeSet::new())?
            {
                // An intermediate visible-overflow surface may otherwise clip a moving descendant before its ancestor moves it back.
                return Err("combined translations inside a visible-overflow group require an expanded surface".into());
            }
        }
        // Background layers precede each group's CSS paint classes; stable ordinals preserve sibling order.
        let sort = |layers: &mut Vec<rve_scene::Layer>| {
            layers.sort_by_key(|layer| match paint_order.get(&layer.id) {
                Some((rank, ordinal)) => (1_u8, *rank, *ordinal),
                None => (0_u8, 0_u8, 0_usize),
            });
        };
        sort(&mut scene.layers);
        for composition in &mut scene.compositions {
            sort(&mut composition.layers);
        }
    }
    for layer in scene.layers.iter().chain(
        scene
            .compositions
            .iter()
            .flat_map(|composition| composition.layers.iter()),
    ) {
        if layer.mask.is_some()
            && layer.animations.iter().any(|track| {
                matches!(
                    track.property,
                    rve_scene::Property::X | rve_scene::Property::Y
                )
            })
        {
            return Err("animated clipped groups require a moving owner-space clip".into());
        }
    }
    scene
        .validate()
        .map_err(|errors| format!("native scene validation failed: {errors:?}"))?;
    let video_hashes = video_metadata
        .into_iter()
        .map(|(path, metadata)| (path, metadata.source_blake3))
        .collect();
    let audio_hashes = audio_metadata
        .into_iter()
        .map(|(path, (_, _, _, hash))| (path, hash))
        .collect();
    Ok(HyperframesImport {
        scene,
        video_hashes,
        audio_hashes,
        font_hashes,
    })
}

fn timing_boundaries_align(item: &Declaration, fps_num: u32, fps_den: u32) -> bool {
    fn aligned(seconds: &hyperframes::ExactSeconds, fps_num: u32, fps_den: u32) -> bool {
        if seconds.negative || seconds.denominator == 0 || fps_num == 0 || fps_den == 0 {
            return false;
        }
        let numerator = u128::from(seconds.numerator).checked_mul(u128::from(fps_num));
        let denominator = u128::from(seconds.denominator).checked_mul(u128::from(fps_den));
        matches!((numerator, denominator), (Some(n), Some(d)) if d != 0 && n % d == 0)
    }
    let start = if matches!(item.start, Some(TimeValue::UnresolvedExpression { .. })) {
        item.reference_resolution
            .as_ref()
            .and_then(|result| result.start.as_ref())
    } else {
        item.static_timing.start.as_ref()
    };
    let duration = match item.duration.as_ref() {
        Some(TimeValue::Decimal { seconds, .. }) => Some(seconds),
        _ => None,
    };
    // An aligned start and duration imply an aligned authored end without floating-point rounding.
    start.is_some_and(|value| aligned(value, fps_num, fps_den))
        && duration.is_some_and(|value| aligned(value, fps_num, fps_den))
}

fn video_source_frames(
    item: &Declaration,
    source: &crate::hyperframes_video::HyperframesVideoMetadata,
    fps_num: u32,
    fps_den: u32,
) -> Result<u64, String> {
    let start = if matches!(item.start, Some(TimeValue::UnresolvedExpression { .. })) {
        item.reference_resolution
            .as_ref()
            .and_then(|value| value.start.as_ref())
    } else {
        item.static_timing.start.as_ref()
    }
    .ok_or("video start is unresolved")?;
    if start.negative || start.denominator == 0 || fps_num == 0 || fps_den == 0 {
        return Err("invalid video or project clock".into());
    }
    let start_num = u128::from(start.numerator)
        .checked_mul(u128::from(fps_num))
        .ok_or("video start overflow")?;
    let start_den = u128::from(start.denominator)
        .checked_mul(u128::from(fps_den))
        .ok_or("video start overflow")?;
    // A non-aligned start shifts the browser's media clock relative to the scene layer clock.
    if start_num % start_den != 0 {
        return Err("video start must align exactly with a scene frame".into());
    }
    let duration = match item.duration.as_ref() {
        Some(TimeValue::Decimal { seconds, .. })
            if !seconds.negative && seconds.numerator > 0 && seconds.denominator > 0 =>
        {
            seconds
        }
        _ => return Err("video requires a positive exact duration".into()),
    };
    let numerator = u128::from(duration.numerator)
        .checked_mul(u128::from(source.fps_numerator))
        .ok_or("video duration overflow")?;
    let denominator = u128::from(duration.denominator)
        .checked_mul(u128::from(source.fps_denominator))
        .ok_or("video duration overflow")?;
    if denominator == 0 {
        return Err("invalid video frame rate".into());
    }
    // Reserve every source frame touched by the declared duration, not just its last output sample.
    let frames = numerator / denominator + u128::from(numerator % denominator != 0);
    let frames = u64::try_from(frames).map_err(|_| "video duration exceeds source frame limits")?;
    if frames == 0 || frames > source.sample_count {
        return Err("video source is shorter than its declared duration".into());
    }
    Ok(frames)
}

fn video_source_frames_for_interval(
    start: u64,
    end: u64,
    source: &crate::hyperframes_video::HyperframesVideoMetadata,
    fps_num: u32,
    fps_den: u32,
) -> Result<u64, String> {
    let count = end
        .checked_sub(start)
        .filter(|count| *count > 0)
        .ok_or("invalid inherited video interval")?;
    let numerator = u128::from(count)
        .checked_mul(u128::from(fps_den))
        .and_then(|value| value.checked_mul(u128::from(source.fps_numerator)))
        .ok_or("video duration overflow")?;
    let denominator = u128::from(fps_num)
        .checked_mul(u128::from(source.fps_denominator))
        .ok_or("video duration overflow")?;
    if denominator == 0 {
        return Err("invalid video frame rate".into());
    }
    let frames = numerator / denominator + u128::from(numerator % denominator != 0);
    let frames = u64::try_from(frames).map_err(|_| "video duration exceeds source frame limits")?;
    if frames == 0 || frames > source.sample_count {
        return Err("video source is shorter than its inherited interval".into());
    }
    Ok(frames)
}

fn gsap_frame(value: &str, fps_num: u32, fps_den: u32) -> Result<u64, String> {
    // Preserve lexical zero without converting a nonzero decimal through float.
    let mantissa = value.split(['e', 'E']).next().ok_or("invalid GSAP time")?;
    if mantissa
        .bytes()
        .filter(|byte| byte.is_ascii_digit())
        .all(|byte| byte == b'0')
    {
        return Ok(0);
    }
    hyperframes::exact_frame_range("0", value, fps_num, fps_den)
        .map(|range| range.1)
        .ok_or_else(|| "GSAP time must align exactly with a frame boundary".into())
}

fn gsap_position(
    position: Option<&str>,
    timeline_end: u64,
    recent: Option<(u64, u64)>,
    labels: &BTreeMap<String, u64>,
    fps_num: u32,
    fps_den: u32,
) -> Result<u64, String> {
    let Some(position) = position else {
        return Ok(timeline_end);
    };
    if let Some(sum) = position.strip_prefix("@sum:") {
        let (first, second) = sum
            .split_once(':')
            .ok_or("invalid GSAP numeric expression")?;
        return hyperframes::exact_sum_frame(first, second, fps_num, fps_den)
            .ok_or_else(|| "GSAP numeric expression must align with a frame boundary".into());
    }
    let offset = |base: u64, subtract: bool, seconds: &str| -> Result<u64, String> {
        let frames = gsap_frame(seconds, fps_num, fps_den)?;
        (if subtract {
            base.checked_sub(frames)
        } else {
            base.checked_add(frames)
        })
        .ok_or_else(|| "GSAP position precedes zero or exceeds frame bounds".into())
    };
    if let Some(rest) = position.strip_prefix(['<', '>']) {
        // "<" and ">" address the most recently added tween, including its stagger and repeats.
        let (start, end) =
            recent.ok_or("GSAP \"<\" or \">\" position requires a preceding tween")?;
        let base = if position.starts_with('<') {
            start
        } else {
            end
        };
        if rest.is_empty() {
            return Ok(base);
        }
        let (subtract, seconds) = match rest.strip_prefix('-') {
            Some(seconds) => (true, seconds),
            None => (false, rest.strip_prefix('+').unwrap_or(rest)),
        };
        return offset(base, subtract, seconds.strip_prefix('=').unwrap_or(seconds));
    }
    let relative_at = position
        .find("+=")
        .map(|i| (i, false))
        .or_else(|| position.find("-=").map(|i| (i, true)));
    if let Some((index, subtract)) = relative_at {
        let name = &position[..index];
        let base = if name.is_empty() {
            timeline_end
        } else {
            *labels
                .get(name)
                .ok_or("GSAP label must be declared before use")?
        };
        return offset(base, subtract, &position[index + 2..]);
    }
    if position
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
    {
        return labels
            .get(position)
            .copied()
            .ok_or_else(|| "GSAP label must be declared before use".into());
    }
    gsap_frame(position, fps_num, fps_den)
}

/// Per-tween and per-import bounds for keyframes produced by sampling or unrolling.
const MAX_GSAP_BAKED_FRAMES: u64 = 2048;
const MAX_GSAP_KEYFRAMES: usize = 262_144;

// GSAP 3.15.1 rounds each timeline clock to seven decimal places before
// dispatching children. The difference matters at a stepped ease boundary.
fn gsap_precise_time(seconds: f64) -> f64 {
    (seconds * 10_000_000.0 + 0.5).floor() / 10_000_000.0
}

#[allow(clippy::too_many_arguments)]
fn gsap_step_progress(
    frame: u64,
    start: u64,
    duration: u64,
    repeat: u32,
    repeat_delay: u64,
    yoyo: bool,
    fps_num: u32,
    fps_den: u32,
    origins: &[u64],
) -> f64 {
    let seconds = |frames: u64| frames as f64 * f64::from(fps_den) / f64::from(fps_num);
    let mut time = gsap_precise_time(seconds(frame));
    let mut previous = 0;
    // Each nested timeline receives its parent's rounded clock less its own rounded start.
    for &origin in origins {
        time = gsap_precise_time((time - gsap_precise_time(seconds(origin - previous))).max(0.0));
        previous = origin;
    }
    time = (time - gsap_precise_time(seconds(start - previous))).max(0.0);
    let duration = gsap_precise_time(seconds(duration));
    if repeat == 0 {
        return (time / duration).clamp(0.0, 1.0);
    }
    let cycle = duration + seconds(repeat_delay);
    let total = gsap_precise_time(
        duration * f64::from(repeat + 1) + seconds(repeat_delay) * f64::from(repeat),
    );
    time = time.min(total);
    let (iteration, local) = if time == total {
        (repeat, duration)
    } else {
        let quotient = gsap_precise_time(time / cycle);
        let iteration = quotient.floor() as u32;
        if iteration > 0 && quotient == f64::from(iteration) {
            (iteration - 1, duration)
        } else {
            (iteration, gsap_precise_time(time % cycle).min(duration))
        }
    };
    let local = if yoyo && iteration % 2 == 1 {
        duration - local
    } else {
        local
    };
    (local / duration).clamp(0.0, 1.0)
}

/// Keyframes of one tween on one property; `value` maps an eased ratio to the property value.
#[allow(clippy::too_many_arguments)]
fn gsap_keyframes(
    ease: crate::hyperframes_gsap::GsapEase,
    start: u64,
    duration: u64,
    repeat: u32,
    repeat_delay: u64,
    yoyo: bool,
    fps_num: u32,
    fps_den: u32,
    origins: &[u64],
    value: impl Fn(f64) -> f64,
) -> Result<Vec<rve_scene::Keyframe>, String> {
    use crate::hyperframes_gsap::{GsapCurve, GsapMode};
    if matches!(ease.curve, GsapCurve::Steps(_))
        && gsap_precise_time(duration as f64 * f64::from(fps_den) / f64::from(fps_num)) == 0.0
    {
        // GSAP reduces this tween to zero duration, which is not a stepped animation.
        return Err("GSAP stepped tween is shorter than timeline clock precision".into());
    }
    let key = |offset: u64, ratio: f64, easing| rve_scene::Keyframe {
        frame: start + offset,
        value: value(ratio),
        easing,
    };
    // X controls make x(t)=t, so quadratic and cubic eases are exact Bézier polynomials up to rounding.
    let curve = |y1, y2| rve_scene::Easing::CubicBezier {
        x1: 1.0 / 3.0,
        y1,
        x2: 2.0 / 3.0,
        y2,
    };
    let halves = match ease.curve {
        GsapCurve::Power1 => Some((curve(0.0, 1.0 / 3.0), curve(2.0 / 3.0, 1.0))),
        GsapCurve::Power2 => Some((curve(0.0, 0.0), curve(1.0, 1.0))),
        GsapCurve::Back(overshoot) => Some((
            curve(0.0, -overshoot / 3.0),
            curve((overshoot + 3.0) / 3.0, 1.0),
        )),
        _ => None,
    };
    let segments = match (ease.curve, ease.mode, halves) {
        _ if repeat != 0 => None,
        (GsapCurve::Linear, _, _) => Some(vec![(0, 0.0, rve_scene::Easing::Linear)]),
        (GsapCurve::Elastic, GsapMode::Out, _) => Some(vec![(0, 0.0, rve_scene::Easing::Elastic)]),
        (GsapCurve::Bounce, GsapMode::Out, _) => Some(vec![(0, 0.0, rve_scene::Easing::Bounce)]),
        (_, GsapMode::In, Some((ease_in, _))) => Some(vec![(0, 0.0, ease_in)]),
        (_, GsapMode::Out, Some((_, ease_out))) => Some(vec![(0, 0.0, ease_out)]),
        // Integral keyframes can hold the inOut midpoint only on an even span.
        (_, GsapMode::InOut, Some((ease_in, ease_out))) if duration.is_multiple_of(2) => {
            Some(vec![(0, 0.0, ease_in), (duration / 2, 0.5, ease_out)])
        }
        _ => None,
    };
    if let Some(segments) = segments {
        let mut keys: Vec<_> = segments
            .into_iter()
            .map(|(offset, ratio, easing)| key(offset, ratio, easing))
            .collect();
        keys.push(key(duration, 1.0, rve_scene::Easing::Linear));
        return Ok(keys);
    }
    // ponytail: one linear key per frame is exact on the frame grid but not between frames;
    // add native power3/4, sine and circ easings if sub-frame sampling or compact tracks matter.
    let total = duration.checked_mul(u64::from(repeat) + 1)
        .and_then(|value| repeat_delay.checked_mul(u64::from(repeat)).and_then(|delay| value.checked_add(delay)))
        .filter(|total| *total <= MAX_GSAP_BAKED_FRAMES)
        .ok_or_else(|| format!("GSAP tween needs per-frame keyframes beyond the {MAX_GSAP_BAKED_FRAMES}-frame limit"))?;
    // A delay is irrelevant without repeats and must not overflow a cycle calculation.
    let cycle = duration
        .checked_add(if repeat == 0 { 0 } else { repeat_delay })
        .ok_or("GSAP timeline frame overflow")?;
    Ok((0..=total)
        .map(|offset| {
            // Repeat delays hold the preceding endpoint through the next cycle boundary.
            let (mut iteration, mut time) = (offset / cycle, offset % cycle);
            if iteration > 0 && time == 0 {
                iteration -= 1;
                time = duration;
            }
            time = time.min(duration);
            if yoyo && iteration % 2 == 1 {
                time = duration - time;
            }
            let ratio = if matches!(ease.curve, GsapCurve::Steps(_)) {
                ease.ratio(gsap_step_progress(
                    start + offset,
                    start,
                    duration,
                    repeat,
                    repeat_delay,
                    yoyo,
                    fps_num,
                    fps_den,
                    origins,
                ))
            } else {
                ease.ratio(time as f64 / duration as f64)
            };
            key(
                offset,
                ratio,
                if matches!(ease.curve, GsapCurve::Steps(_)) {
                    rve_scene::Easing::Step
                } else {
                    rve_scene::Easing::Linear
                },
            )
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn gsap_labels_at(
    declarations: &[crate::hyperframes_gsap::GsapLabel],
    scope: usize,
    index: usize,
    timeline_end: u64,
    recent: Option<(u64, u64)>,
    labels: &mut BTreeMap<String, u64>,
    fps_num: u32,
    fps_den: u32,
) -> Result<(), String> {
    for label in declarations
        .iter()
        .filter(|label| label.scope == scope && label.before_tween == index)
    {
        let position = gsap_position(
            label.position_seconds.as_deref(),
            timeline_end,
            recent,
            labels,
            fps_num,
            fps_den,
        )?;
        if labels.insert(label.name.clone(), position).is_some() {
            return Err("duplicate GSAP label".into());
        }
    }
    Ok(())
}

struct GsapParentScope {
    end: usize,
    origin: u64,
    timeline_end: u64,
    scope: usize,
    labels: BTreeMap<String, u64>,
}

fn apply_gsap(
    scene: &mut Scene,
    timeline: crate::hyperframes_gsap::GsapTimeline,
    fps_num: u32,
    fps_den: u32,
    dom: &[(Option<&str>, &str)],
) -> Result<(), String> {
    use crate::hyperframes_gsap::{GsapCurve, GsapMethod, GsapTargets};
    let mut timeline_end = 0u64;
    let mut recent = None;
    let mut budget = MAX_GSAP_KEYFRAMES;
    let mut labels = BTreeMap::new();
    // Scope entries retain the parent clock and labels while a nested child is scheduled.
    let mut scope = 0usize;
    let mut scope_stack: Vec<GsapParentScope> = Vec::new();
    let mut group_origin = 0u64;
    let tween_count = timeline.tweens.len();
    for (index, tween) in timeline.tweens.into_iter().enumerate() {
        while scope_stack.last().is_some_and(|entry| entry.end == index) {
            gsap_labels_at(
                &timeline.labels,
                scope,
                index,
                timeline_end,
                recent,
                &mut labels,
                fps_num,
                fps_den,
            )?;
            let parent = scope_stack.pop().ok_or("missing GSAP scope")?;
            let origin = group_origin
                .checked_sub(parent.origin)
                .ok_or("GSAP child origin underflow")?;
            let child_end = origin
                .checked_add(timeline_end)
                .ok_or("GSAP timeline frame overflow")?;
            timeline_end = parent.timeline_end.max(child_end);
            recent = Some((origin, child_end));
            group_origin = parent.origin;
            scope = parent.scope;
            labels = parent.labels;
        }
        gsap_labels_at(
            &timeline.labels,
            scope,
            index,
            timeline_end,
            recent,
            &mut labels,
            fps_num,
            fps_den,
        )?;
        while let Some(group) = timeline
            .groups
            .iter()
            .find(|group| group.first == index && group.parent_scope == scope)
        {
            if scope_stack.len() >= 64 {
                return Err("GSAP nested timeline depth exceeds 64".into());
            }
            let origin = gsap_position(
                group.position_seconds.as_deref(),
                timeline_end,
                recent,
                &labels,
                fps_num,
                fps_den,
            )?;
            scope_stack.push(GsapParentScope {
                end: group.end,
                origin: group_origin,
                timeline_end,
                scope,
                labels: std::mem::take(&mut labels),
            });
            group_origin = group_origin
                .checked_add(origin)
                .ok_or("GSAP timeline frame overflow")?;
            scope = group.scope;
            timeline_end = 0;
            recent = None;
            gsap_labels_at(
                &timeline.labels,
                scope,
                index,
                timeline_end,
                recent,
                &mut labels,
                fps_num,
                fps_den,
            )?;
        }
        let document_position = |id: &str| {
            dom.iter()
                .position(|(candidate, _)| *candidate == Some(id))
                .ok_or_else(|| format!("GSAP target {id} is not an imported layer"))
        };
        let targets: Vec<String> = match &tween.targets {
            GsapTargets::Ids(ids) => ids.clone(),
            GsapTargets::DocumentOrderIds(ids) => {
                let mut ordered = ids
                    .iter()
                    .map(|id| Ok((document_position(id)?, id.clone())))
                    .collect::<Result<Vec<_>, String>>()?;
                ordered.sort();
                ordered.into_iter().map(|(_, id)| id).collect()
            }
            GsapTargets::Class(class) => {
                let matched: Vec<_> = dom
                    .iter()
                    .filter(|(_, classes)| {
                        classes.split_ascii_whitespace().any(|name| name == class)
                    })
                    .collect();
                if matched.is_empty() || matched.len() > 256 {
                    return Err(format!(
                        "GSAP selector .{class} must match 1 to 256 elements"
                    ));
                }
                matched
                    .into_iter()
                    .map(|(id, _)| {
                        id.map(str::to_owned).ok_or_else(|| {
                            format!("GSAP selector .{class} matches an element without an id")
                        })
                    })
                    .collect::<Result<_, _>>()?
            }
        };
        let position = gsap_position(
            tween.position_seconds.as_deref(),
            timeline_end,
            recent,
            &labels,
            fps_num,
            fps_den,
        )?;
        let delay = gsap_frame(&tween.delay_seconds, fps_num, fps_den)?;
        let start = position
            .checked_add(delay)
            .and_then(|local| local.checked_add(group_origin))
            .ok_or("GSAP timeline frame overflow")?;
        let repeat_delay = gsap_frame(&tween.repeat_delay_seconds, fps_num, fps_den)?;
        let duration = if tween.method == GsapMethod::Set {
            0
        } else {
            hyperframes::exact_frame_range("0", &tween.duration_seconds, fps_num, fps_den)
                .ok_or("GSAP duration must align exactly with frame boundaries")?
                .1
        };
        if duration == 0 && tween.method != GsapMethod::Set {
            return Err("GSAP duration must span at least one frame".into());
        }
        let total = duration
            .checked_mul(u64::from(tween.repeat) + 1)
            .and_then(|value| {
                repeat_delay
                    .checked_mul(u64::from(tween.repeat))
                    .and_then(|delay| value.checked_add(delay))
            })
            .ok_or("GSAP timeline frame overflow")?;
        let each = match &tween.stagger {
            Some(stagger) => gsap_frame(&stagger.each_seconds, fps_num, fps_den)?,
            None => 0,
        };
        let from_end = tween
            .stagger
            .as_ref()
            .is_some_and(|stagger| stagger.from_end);
        let mut group_end = start;
        let scene_duration = scene.duration_frames;
        for (order, target) in targets.iter().enumerate() {
            let rank = if from_end {
                targets.len() - 1 - order
            } else {
                order
            };
            let start = (rank as u64)
                .checked_mul(each)
                .and_then(|delay| start.checked_add(delay))
                .ok_or("GSAP timeline frame overflow")?;
            let end = start
                .checked_add(total)
                .ok_or("GSAP timeline frame overflow")?;
            group_end = group_end.max(end);
            let layer = scene
                .layers
                .iter_mut()
                .chain(
                    scene
                        .compositions
                        .iter_mut()
                        .flat_map(|composition| composition.layers.iter_mut()),
                )
                .find(|layer| layer.id == *target)
                .ok_or_else(|| format!("GSAP target {target} is not an imported layer"))?;
            if start < layer.start_frame || end > layer.end_frame.unwrap_or(scene_duration) {
                return Err("GSAP tween must stay within its layer interval".into());
            }
            let values = if tween.method == GsapMethod::From {
                &tween.from
            } else {
                &tween.to
            };
            for (name, authored) in values {
                let authored = authored.parse::<f64>().map_err(|_| "invalid GSAP value")?;
                // Translation is relative to CSS left/top; rotation and scale need transform-origin handling.
                let (property, base, css) = match name.as_str() {
                    "x" => (rve_scene::Property::X, layer.transform.x, 0.0),
                    "y" => (rve_scene::Property::Y, layer.transform.y, 0.0),
                    "opacity" => (rve_scene::Property::Opacity, 0.0, layer.transform.opacity),
                    _ => return Err(format!("unsupported GSAP property {name}")),
                };
                let existing = layer
                    .animations
                    .iter()
                    .position(|track| track.property == property);
                let previous = existing.and_then(|index| layer.animations[index].keyframes.last());
                if previous.is_some_and(|key| key.frame > start) {
                    return Err("overlapping GSAP properties are unsupported".into());
                }
                // Eagerly rendered start values would also alter what earlier tweens record.
                let immediate = matches!(tween.method, GsapMethod::From | GsapMethod::FromTo)
                    && !tween.deferred_start;
                if previous.is_some() && immediate {
                    return Err("subsequent from/fromTo requires immediateRender:false".into());
                }
                // The value on screen until this tween first renders: the preceding end value or the CSS value.
                let current = previous.map_or(css, |key| key.value - base);
                let (from, to) = match tween.method {
                    GsapMethod::To => (current, authored),
                    GsapMethod::From => (authored, current),
                    GsapMethod::Set => (authored, authored),
                    GsapMethod::FromTo => (
                        tween
                            .from
                            .get(name)
                            .ok_or("GSAP property mismatch")?
                            .parse::<f64>()
                            .map_err(|_| "invalid GSAP value")?,
                        authored,
                    ),
                };
                if !from.is_finite()
                    || !to.is_finite()
                    || (name == "opacity"
                        && (!(0.0..=1.0).contains(&from) || !(0.0..=1.0).contains(&to)))
                {
                    return Err("invalid GSAP property value".into());
                }
                if name == "opacity"
                    && matches!(tween.ease.curve, GsapCurve::Back(_) | GsapCurve::Elastic)
                {
                    return Err("overshooting GSAP ease on opacity is unsupported".into());
                }
                let keyframes = if tween.method == GsapMethod::Set {
                    vec![rve_scene::Keyframe {
                        frame: start,
                        value: base + to,
                        easing: rve_scene::Easing::Linear,
                    }]
                } else {
                    // Endpoints stay bit-exact so that chained tweens compare equal.
                    gsap_keyframes(
                        tween.ease,
                        start,
                        duration,
                        tween.repeat,
                        repeat_delay,
                        tween.yoyo,
                        fps_num,
                        fps_den,
                        &scope_stack
                            .iter()
                            .map(|entry| entry.origin)
                            .chain(std::iter::once(group_origin))
                            .skip(1)
                            .collect::<Vec<_>>(),
                        |ratio| {
                            base + if ratio == 0.0 {
                                from
                            } else if ratio == 1.0 {
                                to
                            } else {
                                from + (to - from) * ratio
                            }
                        },
                    )?
                };
                budget = budget
                    .checked_sub(keyframes.len() + 1)
                    .ok_or("GSAP keyframe budget exceeded")?;
                let first = keyframes[0].clone();
                if let Some(index) = existing {
                    let track = &mut layer.animations[index];
                    let last = track.keyframes.last_mut().ok_or("empty GSAP animation")?;
                    if last.frame == start {
                        // Both tweens render on this frame; one key cannot hold two values.
                        if last.value != first.value {
                            return Err(
                                "discontinuous GSAP values on one frame are unsupported".into()
                            );
                        }
                        last.easing = first.easing;
                        track.keyframes.extend(keyframes.into_iter().skip(1));
                    } else {
                        // The preceding value is held through the gap, then replaced on the start frame.
                        if last.value != first.value {
                            last.easing = rve_scene::Easing::Step;
                        }
                        track.keyframes.extend(keyframes);
                    }
                } else {
                    let mut all = Vec::new();
                    let lead = base + if immediate { from } else { current };
                    if start > layer.start_frame && lead != first.value {
                        // A deferred start keeps the CSS value until the tween's first frame.
                        all.push(rve_scene::Keyframe {
                            frame: layer.start_frame,
                            value: lead,
                            easing: rve_scene::Easing::Step,
                        });
                    }
                    all.extend(keyframes);
                    layer.animations.push(rve_scene::Track {
                        property,
                        keyframes: all,
                    });
                }
            }
        }
        let local_start = start - group_origin;
        let local_end = group_end - group_origin;
        recent = Some((local_start, local_end));
        timeline_end = timeline_end.max(local_end);
    }
    while let Some(parent) = scope_stack.pop() {
        gsap_labels_at(
            &timeline.labels,
            scope,
            tween_count,
            timeline_end,
            recent,
            &mut labels,
            fps_num,
            fps_den,
        )?;
        let origin = group_origin
            .checked_sub(parent.origin)
            .ok_or("GSAP child origin underflow")?;
        let child_end = origin
            .checked_add(timeline_end)
            .ok_or("GSAP timeline frame overflow")?;
        timeline_end = parent.timeline_end.max(child_end);
        recent = Some((origin, child_end));
        group_origin = parent.origin;
        scope = parent.scope;
        labels = parent.labels;
    }
    // Labels after the final tween are checked against their containing scope.
    gsap_labels_at(
        &timeline.labels,
        scope,
        tween_count,
        timeline_end,
        recent,
        &mut labels,
        fps_num,
        fps_den,
    )?;
    Ok(())
}

fn attributes<'a>(
    node: &'a MarkupNode,
    allowed: &[&str],
) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut result = BTreeMap::new();
    for attribute in &node.attributes {
        if attribute.truncated || !allowed.contains(&attribute.name.as_str()) {
            return Err(format!(
                "unsupported or truncated attribute {} on element {}",
                attribute.name, node.dom_ordinal
            ));
        }
        result.insert(attribute.name.as_str(), attribute.value.as_str());
    }
    Ok(result)
}

fn required<'a>(map: &BTreeMap<&str, &'a str>, name: &str) -> Result<&'a str, String> {
    map.get(name)
        .copied()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("missing {name}"))
}

fn style<'a>(raw: &'a str, allowed: &[&str]) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut result = BTreeMap::new();
    for declaration in raw
        .split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let (name, value) = declaration
            .split_once(':')
            .ok_or("malformed CSS declaration")?;
        let (name, value) = (name.trim(), value.trim());
        if !allowed.contains(&name) || value.is_empty() || result.insert(name, value).is_some() {
            return Err(format!(
                "unsupported, empty or duplicate CSS property {name}"
            ));
        }
    }
    Ok(result)
}

fn require_equal(map: &BTreeMap<&str, &str>, name: &str, expected: &str) -> Result<(), String> {
    if required(map, name)? != expected {
        return Err(format!("{name} must be {expected}"));
    }
    Ok(())
}

fn positive_integer(value: &str, field: &str) -> Result<u32, String> {
    let value = value
        .parse::<u32>()
        .map_err(|_| format!("{field} must be a positive integer"))?;
    if value == 0 {
        return Err(format!("{field} must be positive"));
    }
    Ok(value)
}

fn pixels(value: &str, field: &str) -> Result<i64, String> {
    value
        .strip_suffix("px")
        .ok_or_else(|| format!("{field} must use integer px"))?
        .parse::<i64>()
        .map_err(|_| format!("{field} must use integer px"))
}

fn color(value: &str) -> Result<[f32; 4], String> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("transparent") {
        return Ok([0.0; 4]);
    }
    if let Some(inner) = trimmed
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 3 {
            return Err("rgb() requires three integer channels (0-255)".into());
        }
        let parse_u8 = |raw: &str| -> Result<f32, String> {
            let n = raw
                .parse::<u8>()
                .map_err(|_| "rgb() channels must be integers in 0..=255")?;
            Ok(f32::from(n) / 255.0)
        };
        return Ok([
            parse_u8(parts[0])?,
            parse_u8(parts[1])?,
            parse_u8(parts[2])?,
            1.0,
        ]);
    }
    if let Some(inner) = trimmed
        .strip_prefix("rgba(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return Err("rgba() requires three integer channels (0-255) and alpha (0-1)".into());
        }
        let parse_u8 = |raw: &str| -> Result<f32, String> {
            let n = raw
                .parse::<u8>()
                .map_err(|_| "rgba() RGB channels must be integers in 0..=255")?;
            Ok(f32::from(n) / 255.0)
        };
        let alpha = parts[3]
            .parse::<f32>()
            .map_err(|_| "rgba() alpha must be a finite number in 0..=1")?;
        if !alpha.is_finite() || !(0.0..=1.0).contains(&alpha) {
            return Err("rgba() alpha must be a finite number in 0..=1".into());
        }
        return Ok([
            parse_u8(parts[0])?,
            parse_u8(parts[1])?,
            parse_u8(parts[2])?,
            alpha,
        ]);
    }
    let hex = trimmed
        .strip_prefix('#')
        .ok_or("color must be transparent, rgb(), rgba(), or a hexadecimal CSS color")?;
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("color must use #RGB, #RGBA, #RRGGBB or #RRGGBBAA".into());
    }
    let bytes = hex.as_bytes();
    let nibble = |index: usize| -> Result<u8, String> {
        (bytes[index] as char)
            .to_digit(16)
            .map(|value| value as u8)
            .ok_or_else(|| "invalid color".into())
    };
    let channel = |index: usize| -> Result<f32, String> {
        let byte = if hex.len() <= 4 {
            nibble(index)? * 17
        } else {
            nibble(index * 2)? * 16 + nibble(index * 2 + 1)?
        };
        Ok(f32::from(byte) / 255.0)
    };
    Ok([
        channel(0)?,
        channel(1)?,
        channel(2)?,
        if matches!(hex.len(), 4 | 8) {
            channel(3)?
        } else {
            1.0
        },
    ])
}

fn opacity(value: &str) -> Result<f64, String> {
    // Accept only the shared finite [0,1] subset; CSS percentage and clamping are not implemented.
    let parsed = value
        .parse::<f64>()
        .map_err(|_| "opacity must be a number between 0 and 1")?;
    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
        return Err("opacity must be a number between 0 and 1".into());
    }
    Ok(parsed)
}

fn require_absolute_time(item: &Declaration) -> Result<(), String> {
    if !matches!(
        item.start,
        None | Some(TimeValue::DefaultZero { .. }) | Some(TimeValue::Decimal { .. })
    ) || !matches!(item.duration, Some(TimeValue::Decimal { .. }))
    {
        return Err(format!(
            "element {} requires an absolute start and explicit duration",
            item.dom_ordinal
        ));
    }
    Ok(())
}

fn require_layer_time(item: &Declaration) -> Result<(), String> {
    if matches!(item.start, Some(TimeValue::UnresolvedExpression { .. })) {
        if !matches!(item.duration, Some(TimeValue::Decimal { .. })) {
            return Err(format!(
                "element {} requires an explicit duration",
                item.dom_ordinal
            ));
        }
        // The separate resolver rejects cycles, ambiguous targets and dynamic durations.
        if !item.reference_resolution.as_ref().is_some_and(|result| {
            result.status == "resolved_exact_estimate" && result.start.is_some()
        }) {
            return Err(format!(
                "element {} has an unresolved symbolic start",
                item.dom_ordinal
            ));
        }
        Ok(())
    } else {
        require_absolute_time(item)
    }
}

fn authored_interval(interval: &hyperframes::FrameInterval) -> Result<(u64, u64), String> {
    if !matches!(interval.status, "authored_interval" | "reference_estimate") {
        return Err(format!("unsupported timing status {}", interval.status));
    }
    match (interval.start_frame, interval.end_frame) {
        (Some(start), Some(end)) => Ok((start, end)),
        _ => Err("incomplete frame interval".into()),
    }
}

#[cfg(test)]
mod gsap_step_clock_tests {
    use super::gsap_step_progress;
    use crate::hyperframes_gsap::{GsapCurve, GsapEase, GsapMode};

    #[test]
    fn stepped_tweens_follow_gsap_timeline_rounding_and_nested_repeat_clocks() {
        let ease = GsapEase {
            curve: GsapCurve::Steps(5),
            mode: GsapMode::Out,
        };
        // Values were sampled from GSAP 3.15.1 with totalTime(frame * denominator / numerator).
        for (offset, expected) in [(5, 0.2), (10, 0.2), (11, 0.4), (25, 0.8), (26, 1.0)] {
            let value = ease.ratio(gsap_step_progress(
                15 + offset,
                15,
                30,
                0,
                0,
                false,
                30,
                1,
                &[],
            ));
            assert!(
                (value - expected).abs() < 1e-12,
                "frame {} = {value}",
                15 + offset
            );
        }
        // Nonzero child starts and a fractional FPS affect rounding before yoyo and repeat delays.
        for (offset, expected) in [
            (5, 0.0),
            (6, 0.2),
            (10, 0.4),
            (25, 1.0),
            (41, 1.0),
            (42, 0.8),
            (61, 0.0),
            (78, 0.2),
        ] {
            let value = ease.ratio(gsap_step_progress(
                24 + offset,
                24,
                30,
                2,
                6,
                true,
                30000,
                1001,
                &[3, 6],
            ));
            assert!(
                (value - expected).abs() < 1e-12,
                "offset {offset} = {value}"
            );
        }
    }

    #[test]
    fn rgb_and_rgba_css_colors_parse_and_reject_invalid_values() {
        use super::color;
        assert_eq!(
            color("rgb(255, 0, 128)").unwrap(),
            [1.0, 0.0, 128.0 / 255.0, 1.0]
        );
        assert_eq!(
            color("rgba(17, 34, 51, 0.5)").unwrap(),
            [17.0 / 255.0, 34.0 / 255.0, 51.0 / 255.0, 0.5]
        );
        for bad in [
            "rgb(256, 0, 0)",
            "rgb(10, 20)",
            "rgba(10, 20, 30, 1.5)",
            "rgba(10, 20, 30, -0.1)",
            "hsl(0, 100%, 50%)",
        ] {
            assert!(color(bad).is_err(), "expected error for {bad}");
        }
    }
}
