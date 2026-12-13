//! Bounded, read-only inspection of one HyperFrames HTML document.
//!
//! This reports declarations only. It does not execute CSS, JavaScript or
//! GSAP, resolve external files, render pixels, or certify compatibility.

#[path = "hyperframes_dom.rs"]
mod hyperframes_dom;
use hyperframes_dom::{Html, Node};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

const MAX_HTML_BYTES: usize = 1024 * 1024;
const MAX_MARKUP_OPENERS: usize = 32_768;
const MAX_DOM_NODES: usize = 65_536;
const MAX_DOM_DEPTH: usize = 256;
const MAX_ITEMS: usize = 16_384;
const MAX_DIAGNOSTICS: usize = 256;
const MAX_SCALAR_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 1024;
const MAX_ATTRIBUTE_VALUE_BYTES: usize = 4096;
const MAX_MARKUP_TEXT_BYTES: usize = 128 * 1024;
const MAX_ATTRIBUTES_PER_ITEM: usize = 64;
const MAX_ATTRIBUTE_REPORT_BYTES: usize = 4 * 1024 * 1024;
const MAX_MARKUP_REPORT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExactSeconds {
    pub negative: bool,
    pub numerator: u64,
    pub denominator: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimeValue {
    Decimal {
        raw: String,
        seconds: ExactSeconds,
    },
    DefaultZero {
        raw: String,
    },
    UnresolvedExpression {
        raw: String,
        reference_id: String,
        offset_seconds: ExactSeconds,
    },
    Invalid {
        raw: String,
        truncated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackIndex {
    Integer { raw: String, value: i64 },
    Invalid { raw: String, truncated: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Declaration {
    /// DOM traversal order, not a byte offset or source order guarantee.
    pub dom_ordinal: usize,
    pub tag: String,
    pub element_id: Option<String>,
    pub composition_id: Option<String>,
    pub enclosing_composition_id: Option<String>,
    /// Scope uses DOM node identity because composition IDs need not be unique.
    pub enclosing_composition_ordinal: Option<usize>,
    pub composition_src: Option<String>,
    /// Number of enclosing template elements in the parsed DOM.
    pub template_depth: usize,
    /// Ancestors declaring start, duration or legacy end; not an evaluated visibility interval.
    pub timing_ancestor_count: usize,
    pub nearest_timing_ancestor_id: Option<String>,
    pub start: Option<TimeValue>,
    pub duration: Option<TimeValue>,
    /// Raw `data-end` may be a legacy end or compiler-derived value.
    pub end: Option<TimeValue>,
    pub duration_source: &'static str,
    /// A file-local authored interval, excluding ancestor visibility and runtime timing.
    pub static_timing: StaticTiming,
    pub reference_candidate: Option<ReferenceCandidate>,
    /// Conservative authored-time estimate; not a browser or runtime result.
    pub reference_resolution: Option<ReferenceResolution>,
    /// Studio lane; this is deliberately not interpreted as paint order.
    pub track_index: Option<TrackIndex>,
    pub legacy_track_index: Option<TrackIndex>,
    pub effective_track_index: Option<i64>,
    pub track_source: &'static str,
    /// HTML5-normalized attributes, not source spans or evaluated values.
    pub attributes: Vec<RawAttribute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceCandidate {
    pub lookup: &'static str,
    pub target_dom_ordinal: Option<usize>,
    pub matching_candidates: usize,
    pub target_declares_data: Option<bool>,
    pub target_template_depth: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceResolution {
    pub status: &'static str,
    pub start: Option<ExactSeconds>,
}

#[derive(Clone)]
struct IndexedCandidate {
    ordinal: usize,
    count: usize,
    declares_data: bool,
    template_depth: usize,
}

fn index_candidate<K: Ord>(
    map: &mut BTreeMap<K, IndexedCandidate>,
    key: K,
    candidate: IndexedCandidate,
) {
    // Preserve first DOM match while recording duplicates for diagnostics.
    map.entry(key)
        .and_modify(|existing| existing.count = existing.count.saturating_add(1))
        .or_insert(candidate);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaticTiming {
    pub start: Option<ExactSeconds>,
    pub duration: Option<ExactSeconds>,
    pub end: Option<ExactSeconds>,
    pub start_source: &'static str,
    pub status: &'static str,
    /// Exact rational equality only; upstream uses floating point and an epsilon.
    pub authored_end_exact_match: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RawAttribute {
    pub name: String,
    pub value: String,
    pub truncated: bool,
}

/// HTML5 tree data for future import; source formatting and layout are not preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkupNode {
    pub dom_ordinal: usize,
    pub parent_ordinal: Option<usize>,
    pub kind: &'static str,
    pub tag: Option<String>,
    pub text: Option<String>,
    pub text_truncated: bool,
    pub attributes: Vec<RawAttribute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub dom_ordinal: Option<usize>,
    pub attribute: Option<&'static str>,
    pub message: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inspection {
    pub schema: &'static str,
    pub input_bytes: usize,
    pub dom_nodes: usize,
    pub markup_nodes: Vec<MarkupNode>,
    pub declarations: Vec<Declaration>,
    pub diagnostics: Vec<Diagnostic>,
    pub diagnostics_omitted: usize,
    pub limitations: [&'static str; 7],
}

/// File-local frame mapping; this does not include ancestor clipping or runtime layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrameInterval {
    pub dom_ordinal: usize,
    pub element_id: Option<String>,
    pub composition_id: Option<String>,
    pub enclosing_composition_ordinal: Option<usize>,
    pub timing_ancestor_count: usize,
    pub reference_status: Option<&'static str>,
    pub status: &'static str,
    pub start_frame: Option<u64>,
    pub end_frame: Option<u64>,
}

/// Convert authored half-open time windows to frames sampled at frame start.
pub fn frame_intervals(
    report: &Inspection,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Result<Vec<FrameInterval>, String> {
    if fps_numerator == 0 || fps_denominator == 0 {
        return Err("frame rate numerator and denominator must be positive".into());
    }
    Ok(report
        .declarations
        .iter()
        .map(|item| {
            let estimated_start = item
                .reference_resolution
                .as_ref()
                .and_then(|result| result.start.as_ref());
            let estimated_value = estimated_start.map(|seconds| TimeValue::Decimal {
                raw: String::new(),
                seconds: seconds.clone(),
            });
            let timing = if estimated_value.is_some() {
                static_timing(
                    estimated_value.as_ref(),
                    item.duration.as_ref(),
                    item.end.as_ref(),
                )
            } else {
                item.static_timing.clone()
            };
            let (status, start_frame, end_frame) =
                match (timing.status, timing.start.as_ref(), timing.end.as_ref()) {
                    ("canonical_interval" | "legacy_end_interval", Some(start), Some(end)) => {
                        match (
                            frame_ceiling(start, fps_numerator, fps_denominator),
                            frame_ceiling(end, fps_numerator, fps_denominator),
                        ) {
                            (Some(start_frame), Some(end_frame)) => (
                                if estimated_value.is_some() {
                                    "reference_estimate"
                                } else {
                                    "authored_interval"
                                },
                                Some(start_frame),
                                Some(end_frame),
                            ),
                            _ => ("frame_arithmetic_limit", None, None),
                        }
                    }
                    _ => (timing.status, None, None),
                };
            // Keep the scope and unresolved reason next to each file-local interval.
            FrameInterval {
                dom_ordinal: item.dom_ordinal,
                element_id: item.element_id.clone(),
                composition_id: item.composition_id.clone(),
                enclosing_composition_ordinal: item.enclosing_composition_ordinal,
                timing_ancestor_count: item.timing_ancestor_count,
                reference_status: item
                    .reference_resolution
                    .as_ref()
                    .map(|resolution| resolution.status),
                status,
                start_frame,
                end_frame,
            }
        })
        .collect())
}

fn frame_ceiling(seconds: &ExactSeconds, fps_numerator: u32, fps_denominator: u32) -> Option<u64> {
    if seconds.negative || seconds.denominator == 0 {
        return None;
    }
    let numerator = u128::from(seconds.numerator).checked_mul(u128::from(fps_numerator))?;
    let denominator = u128::from(seconds.denominator).checked_mul(u128::from(fps_denominator))?;
    // ceil selects precisely the first integer frame whose sample is at or after the boundary.
    let value = numerator / denominator + u128::from(numerator % denominator != 0);
    u64::try_from(value).ok()
}

/// GSAP keyframes must land on exact frame boundaries to avoid changing motion.
pub(crate) fn exact_frame_range(
    position: &str,
    duration: &str,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Option<(u64, u64)> {
    if fps_numerator == 0 || fps_denominator == 0 {
        return None;
    }
    let start = exact_decimal(position)?;
    let duration = exact_decimal(duration)?;
    if start.negative || duration.negative || duration.numerator == 0 {
        return None;
    }
    let end = combine_nonnegative(&start, &duration, false)?;
    let exact = |time: &ExactSeconds| {
        let numerator = u128::from(time.numerator).checked_mul(u128::from(fps_numerator))?;
        let denominator = u128::from(time.denominator).checked_mul(u128::from(fps_denominator))?;
        if numerator % denominator != 0 {
            return None;
        }
        u64::try_from(numerator / denominator).ok()
    };
    let (first, last) = (exact(&start)?, exact(&end)?);
    if first >= last {
        return None;
    }
    Some((first, last))
}

/// Resolve a sum of literal seconds without rounding intermediate values to frames.
pub(crate) fn exact_sum_frame(
    first: &str,
    second: &str,
    fps_numerator: u32,
    fps_denominator: u32,
) -> Option<u64> {
    let a = exact_decimal(first)?;
    let b = exact_decimal(second)?;
    if a.negative || b.negative || fps_numerator == 0 || fps_denominator == 0 {
        return None;
    }
    let sum = combine_nonnegative(&a, &b, false)?;
    let numerator = u128::from(sum.numerator).checked_mul(u128::from(fps_numerator))?;
    let denominator = u128::from(sum.denominator).checked_mul(u128::from(fps_denominator))?;
    (numerator % denominator == 0)
        .then(|| u64::try_from(numerator / denominator).ok())
        .flatten()
}

/// Parse one in-memory HTML document. The caller owns all file access and path policy.
pub fn inspect_html(input: &str) -> Result<Inspection, String> {
    if input.len() > MAX_HTML_BYTES {
        return Err(format!("HTML exceeds {MAX_HTML_BYTES} byte limit"));
    }
    // Preflight limits markup density before the HTML5 tree allocates its nodes.
    if input
        .bytes()
        .filter(|byte| *byte == b'<')
        .take(MAX_MARKUP_OPENERS + 1)
        .count()
        > MAX_MARKUP_OPENERS
    {
        return Err(format!(
            "HTML markup density exceeds {MAX_MARKUP_OPENERS} opener limit"
        ));
    }
    let document = Html::parse_document(input);
    let mut report = Inspection {
        schema: "rve.hyperframes.html-inspection.v1",
        input_bytes: input.len(),
        dom_nodes: 0,
        markup_nodes: Vec::new(),
        declarations: Vec::new(),
        diagnostics: Vec::new(),
        diagnostics_omitted: 0,
        limitations: [
            "HTML source byte offsets and line numbers are unavailable; ordinals are DOM traversal order",
            "HTML5 error recovery is used; this does not validate HTML conformance",
            "DOM node count is enforced after parsing; input bytes and markup density are bounded before parsing",
            "CSS layout, painting, fonts and assets are not evaluated",
            "JavaScript, GSAP and variables are not executed; exact rational estimates may differ from upstream floating point",
            "External composition files and media are not opened or traversed",
            "Template and browser runtime behavior require separate compatibility verification; no video is rendered",
        ],
    };
    let mut attribute_report_bytes = 0usize;
    let mut markup_report_bytes = 0usize;
    let mut dom_ordinals = HashMap::new();
    let mut scoped_ids: BTreeMap<(usize, String), IndexedCandidate> = BTreeMap::new();
    let mut document_ids: BTreeMap<String, IndexedCandidate> = BTreeMap::new();
    let mut document_compositions: BTreeMap<String, IndexedCandidate> = BTreeMap::new();
    for (ordinal, node) in document.tree.root().descendants().enumerate() {
        report.dom_nodes = ordinal + 1;
        if report.dom_nodes > MAX_DOM_NODES {
            return Err(format!("HTML DOM exceeds {MAX_DOM_NODES} node limit"));
        }
        dom_ordinals.insert(node.id(), ordinal);
        let parent_ordinal = node
            .parent()
            .and_then(|parent| dom_ordinals.get(&parent.id()).copied());
        let (kind, tag, text, text_truncated, attributes) = match node.value() {
            Node::Document => ("document", None, None, false, Vec::new()),
            Node::Fragment => ("fragment", None, None, false, Vec::new()),
            Node::Element(element) => {
                if element.name().len() > MAX_NAME_BYTES {
                    return Err("HTML tag name exceeds limit".into());
                }
                let mut attrs = Vec::new();
                for (name, value) in element.attrs() {
                    if attrs.len() >= MAX_ATTRIBUTES_PER_ITEM || name.len() > MAX_SCALAR_BYTES {
                        return Err("HTML element exceeds attribute count or name budget".into());
                    }
                    let (value, truncated) = bounded_markup_text(value, MAX_ATTRIBUTE_VALUE_BYTES);
                    markup_report_bytes = markup_report_bytes
                        .checked_add(name.len())
                        .and_then(|n| n.checked_add(value.len()))
                        .ok_or("HTML markup report size overflow")?;
                    attrs.push(RawAttribute {
                        name: name.to_owned(),
                        value,
                        truncated,
                    });
                }
                markup_report_bytes = markup_report_bytes
                    .checked_add(element.name().len())
                    .ok_or("HTML markup report size overflow")?;
                (
                    "element",
                    Some(element.name().to_owned()),
                    None,
                    false,
                    attrs,
                )
            }
            Node::Text(value) => {
                let (text, truncated) = bounded_markup_text(value, MAX_MARKUP_TEXT_BYTES);
                markup_report_bytes = markup_report_bytes
                    .checked_add(text.len())
                    .ok_or("HTML markup report size overflow")?;
                ("text", None, Some(text), truncated, Vec::new())
            }
            // Preserve structural order without claiming round-trip HTML serialization.
            Node::Comment(_) => ("comment", None, None, false, Vec::new()),
            Node::Doctype(_) => ("doctype", None, None, false, Vec::new()),
            Node::ProcessingInstruction(_) => {
                ("processing_instruction", None, None, false, Vec::new())
            }
        };
        if markup_report_bytes > MAX_MARKUP_REPORT_BYTES {
            return Err("HTML markup report exceeds byte budget".into());
        }
        report.markup_nodes.push(MarkupNode {
            dom_ordinal: ordinal,
            parent_ordinal,
            kind,
            tag,
            text,
            text_truncated,
            attributes,
        });
        let Some(element) = node.value().as_element() else {
            continue;
        };
        let mut enclosing_composition_id = None;
        let mut enclosing_composition_ordinal = None;
        let mut template_depth = 0usize;
        let mut timing_ancestor_count = 0usize;
        let mut nearest_timing_ancestor_id = None;
        for (depth, ancestor) in node.ancestors().enumerate() {
            if depth >= MAX_DOM_DEPTH {
                return Err(format!("HTML DOM exceeds {MAX_DOM_DEPTH} ancestor limit"));
            }
            if let Some(parent) = ancestor.value().as_element() {
                if parent.name() == "template" {
                    template_depth += 1;
                }
                if parent.attr("data-start").is_some()
                    || parent.attr("data-duration").is_some()
                    || parent.attr("data-end").is_some()
                {
                    if timing_ancestor_count == 0
                        && let Some(id) = parent.attr("id")
                    {
                        if id.len() > MAX_NAME_BYTES {
                            return Err(format!(
                                "timed ancestor ID exceeds {MAX_NAME_BYTES} byte limit"
                            ));
                        }
                        nearest_timing_ancestor_id = Some(id.to_owned());
                    }
                    timing_ancestor_count += 1;
                }
                if enclosing_composition_id.is_none()
                    && let Some(value) = parent.attr("data-composition-id")
                {
                    if value.len() > MAX_NAME_BYTES {
                        return Err(format!(
                            "composition ID exceeds {MAX_NAME_BYTES} byte limit"
                        ));
                    }
                    enclosing_composition_id = Some(value.to_owned());
                    enclosing_composition_ordinal = dom_ordinals.get(&ancestor.id()).copied();
                }
            }
        }
        if matches!(element.name(), "script" | "style")
            || element.attr("style").is_some()
            || (element.name() == "link"
                && element.attr("rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|part| part.eq_ignore_ascii_case("stylesheet"))
                }))
        {
            diagnostic(
                &mut report,
                "unevaluated_code",
                Some(ordinal),
                None,
                "Script or style exists but is not executed or evaluated",
            );
        }
        let composition_id = element.attr("data-composition-id");
        let composition_src = element.attr("data-composition-src");
        let start = element.attr("data-start");
        let duration = element.attr("data-duration");
        let end = element.attr("data-end");
        let track_index = element.attr("data-track-index");
        let legacy_track_index = element.attr("data-layer");
        let declares_data = element.attrs().any(|(name, _)| name.starts_with("data-"));
        let candidate = IndexedCandidate {
            ordinal,
            count: 1,
            declares_data,
            template_depth,
        };
        if let Some(id) = element.attr("id") {
            if id.len() > MAX_NAME_BYTES {
                return Err(format!("element ID exceeds {MAX_NAME_BYTES} byte limit"));
            }
            if let Some(scope) = enclosing_composition_ordinal {
                index_candidate(&mut scoped_ids, (scope, id.to_owned()), candidate.clone());
            }
            index_candidate(&mut document_ids, id.to_owned(), candidate.clone());
        }
        if let Some(id) = composition_id {
            if id.len() > MAX_NAME_BYTES {
                return Err(format!(
                    "composition ID exceeds {MAX_NAME_BYTES} byte limit"
                ));
            }
            index_candidate(&mut document_compositions, id.to_owned(), candidate);
        }
        // Capture declaration-only data such as variables, media trim, and visibility.
        if !declares_data {
            continue;
        }
        if report.declarations.len() == MAX_ITEMS {
            return Err(format!("HTML declarations exceed {MAX_ITEMS} item limit"));
        }
        // Ancestor IDs can be repeated in the report; bound each before cloning.
        for (name, value) in [
            ("tag", Some(element.name())),
            ("id", element.attr("id")),
            ("data-composition-id", composition_id),
            ("data-composition-src", composition_src),
        ] {
            if value.is_some_and(|value| value.len() > MAX_NAME_BYTES) {
                return Err(format!("{name} exceeds {MAX_NAME_BYTES} byte limit"));
            }
        }
        if composition_id.is_some_and(|value| value.trim().is_empty()) {
            diagnostic(
                &mut report,
                "empty_composition_id",
                Some(ordinal),
                Some("data-composition-id"),
                "Composition ID is empty",
            );
        }
        if composition_src.is_some_and(|value| value.trim().is_empty()) {
            diagnostic(
                &mut report,
                "empty_composition_src",
                Some(ordinal),
                Some("data-composition-src"),
                "Composition source is empty",
            );
        } else if composition_src.is_some() {
            diagnostic(
                &mut report,
                "external_composition_unresolved",
                Some(ordinal),
                Some("data-composition-src"),
                "External composition source was not opened or resolved",
            );
        }
        let start = start.map(|raw| parse_time(raw, ordinal, "data-start", &mut report));
        let duration = duration.map(|raw| parse_time(raw, ordinal, "data-duration", &mut report));
        let end = end.map(|raw| parse_time(raw, ordinal, "data-end", &mut report));
        let duration_source = match (&duration, &end) {
            (Some(_), Some(_)) => "canonical_duration_with_authored_end",
            (Some(_), None) => "canonical_duration",
            (None, Some(_)) => {
                diagnostic(
                    &mut report,
                    "legacy_end",
                    Some(ordinal),
                    Some("data-end"),
                    "Legacy end is retained; static duration requires a known start",
                );
                "legacy_end"
            }
            (None, None) => "missing",
        };
        if matches!(&duration, Some(TimeValue::Decimal { seconds, .. }) if seconds.negative) {
            diagnostic(
                &mut report,
                "negative_duration",
                Some(ordinal),
                Some("data-duration"),
                "Duration is negative",
            );
        } else if matches!(&duration, Some(TimeValue::Decimal { seconds, .. }) if seconds.numerator == 0)
        {
            diagnostic(
                &mut report,
                "empty_duration_window",
                Some(ordinal),
                Some("data-duration"),
                "Zero duration yields an empty half-open interval",
            );
        }
        let static_timing = static_timing(start.as_ref(), duration.as_ref(), end.as_ref());
        if static_timing.status == "legacy_end_before_start" {
            diagnostic(
                &mut report,
                "end_before_start",
                Some(ordinal),
                Some("data-end"),
                "Legacy end precedes the clamped start",
            );
        } else if static_timing.status == "arithmetic_limit" {
            diagnostic(
                &mut report,
                "timing_arithmetic_limit",
                Some(ordinal),
                None,
                "Exact interval exceeds bounded arithmetic",
            );
        }
        let track_index =
            track_index.map(|raw| parse_track(raw, ordinal, "data-track-index", &mut report));
        let legacy_track_index = legacy_track_index.map(|raw| {
            diagnostic(
                &mut report,
                "legacy_layer",
                Some(ordinal),
                Some("data-layer"),
                "Legacy layer value is retained; canonical track-index takes precedence",
            );
            parse_track(raw, ordinal, "data-layer", &mut report)
        });
        let (track_source, effective_track_index) = match (&track_index, &legacy_track_index) {
            (Some(TrackIndex::Integer { value, .. }), legacy) => {
                if matches!(legacy, Some(TrackIndex::Integer { value: old, .. }) if old != value) {
                    diagnostic(
                        &mut report,
                        "conflicting_track_values",
                        Some(ordinal),
                        Some("data-layer"),
                        "Legacy layer differs from the canonical track index",
                    );
                }
                ("track_index", Some(*value))
            }
            (Some(TrackIndex::Invalid { .. }), _) => ("invalid_track_index", None),
            (None, Some(TrackIndex::Integer { value, .. })) => ("legacy_layer", Some(*value)),
            (None, Some(TrackIndex::Invalid { .. })) => ("invalid_legacy_layer", None),
            (None, None) => ("default_zero", Some(0)),
        };
        let mut attributes = Vec::new();
        for (name, value) in element.attrs().filter(|(name, _)| {
            name.starts_with("data-")
                || matches!(*name, "id" | "class" | "src" | "muted" | "playsinline")
        }) {
            if attributes.len() >= MAX_ATTRIBUTES_PER_ITEM || name.len() > MAX_SCALAR_BYTES {
                return Err("HTML declaration exceeds attribute count or name budget".into());
            }
            let truncated = value.len() > MAX_ATTRIBUTE_VALUE_BYTES;
            let mut end = value.len().min(MAX_ATTRIBUTE_VALUE_BYTES);
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            attribute_report_bytes = attribute_report_bytes
                .checked_add(name.len())
                .and_then(|sum| sum.checked_add(end))
                .ok_or("HTML attribute report size overflow")?;
            if attribute_report_bytes > MAX_ATTRIBUTE_REPORT_BYTES {
                return Err("HTML attribute report exceeds byte budget".into());
            }
            if truncated {
                diagnostic(
                    &mut report,
                    "attribute_value_truncated",
                    Some(ordinal),
                    None,
                    "An attribute value exceeds the report limit and is not complete",
                );
            }
            attributes.push(RawAttribute {
                name: name.to_owned(),
                value: value[..end].to_owned(),
                truncated,
            });
        }
        report.declarations.push(Declaration {
            dom_ordinal: ordinal,
            tag: element.name().to_owned(),
            element_id: element.attr("id").map(str::to_owned),
            composition_id: composition_id.map(str::to_owned),
            enclosing_composition_id,
            enclosing_composition_ordinal,
            composition_src: composition_src.map(str::to_owned),
            template_depth,
            timing_ancestor_count,
            nearest_timing_ancestor_id,
            start,
            duration,
            end,
            duration_source,
            static_timing,
            reference_candidate: None,
            reference_resolution: None,
            track_index,
            legacy_track_index,
            effective_track_index,
            track_source,
            attributes,
        });
    }
    // This is an index of the parsed tree only, not browser execution or time resolution.
    for index in 0..report.declarations.len() {
        let declaration = &report.declarations[index];
        let Some(TimeValue::UnresolvedExpression { reference_id, .. }) = declaration.start.as_ref()
        else {
            continue;
        };
        let scoped = declaration
            .enclosing_composition_ordinal
            .and_then(|scope| scoped_ids.get(&(scope, reference_id.clone())));
        let (lookup, target) = if let Some(target) = scoped {
            ("same_scope_id", Some(target))
        } else if let Some(target) = document_ids.get(reference_id) {
            ("document_id", Some(target))
        } else if let Some(target) = document_compositions.get(reference_id) {
            ("document_composition_id", Some(target))
        } else {
            ("not_found", None)
        };
        let candidate = ReferenceCandidate {
            lookup,
            target_dom_ordinal: target.map(|item| item.ordinal),
            matching_candidates: target.map_or(0, |item| item.count),
            target_declares_data: target.map(|item| item.declares_data),
            target_template_depth: target.map(|item| item.template_depth),
        };
        let ordinal = declaration.dom_ordinal;
        let involves_template = declaration.template_depth > 0
            || candidate
                .target_template_depth
                .is_some_and(|depth| depth > 0);
        if involves_template {
            diagnostic(
                &mut report,
                "template_reference_scope_unverified",
                Some(ordinal),
                Some("data-start"),
                "Parsed template fragments are not proven equivalent to browser document queries",
            );
        }
        if candidate.matching_candidates > 1 {
            diagnostic(
                &mut report,
                "duplicate_reference_target",
                Some(ordinal),
                Some("data-start"),
                "Multiple parsed-tree candidates match; first DOM match is reported",
            );
        } else if candidate.target_dom_ordinal.is_none() {
            diagnostic(
                &mut report,
                "reference_target_not_found",
                Some(ordinal),
                Some("data-start"),
                "No candidate was found in the parsed tree; upstream fallback was not applied",
            );
        }
        report.declarations[index].reference_candidate = Some(candidate);
    }
    resolve_static_references(&mut report);
    Ok(report)
}

fn bounded_markup_text(value: &str, limit: usize) -> (String, bool) {
    let mut end = value.len().min(limit);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    (value[..end].to_owned(), end != value.len())
}

fn resolve_static_references(report: &mut Inspection) {
    let by_ordinal: HashMap<usize, usize> = report
        .declarations
        .iter()
        .enumerate()
        .map(|(index, item)| (item.dom_ordinal, index))
        .collect();
    // Memoization and iterative traversal bound work and avoid recursion on hostile input.
    let mut resolved: Vec<Option<Result<ExactSeconds, &'static str>>> =
        vec![None; report.declarations.len()];
    let mut visiting = vec![false; report.declarations.len()];
    for root in 0..report.declarations.len() {
        if resolved[root].is_some() {
            continue;
        }
        let mut path = Vec::new();
        let mut current = root;
        loop {
            if resolved[current].is_some() {
                break;
            }
            if visiting[current] {
                resolved[current] = Some(Err("reference_cycle"));
                break;
            }
            visiting[current] = true;
            path.push(current);
            let item = &report.declarations[current];
            if !matches!(item.start, Some(TimeValue::UnresolvedExpression { .. })) {
                resolved[current] = Some(
                    item.static_timing
                        .start
                        .clone()
                        .ok_or("target_start_unknown"),
                );
                break;
            }
            let Some(candidate) = item.reference_candidate.as_ref() else {
                resolved[current] = Some(Err("candidate_unavailable"));
                break;
            };
            if item.template_depth > 0
                || candidate
                    .target_template_depth
                    .is_some_and(|depth| depth > 0)
            {
                resolved[current] = Some(Err("template_scope_unverified"));
                break;
            }
            if item.composition_src.is_some() {
                resolved[current] = Some(Err("external_composition_unresolved"));
                break;
            }
            if candidate.matching_candidates > 1 {
                resolved[current] = Some(Err("ambiguous_target"));
                break;
            }
            let Some(target) = candidate
                .target_dom_ordinal
                .and_then(|ordinal| by_ordinal.get(&ordinal).copied())
            else {
                resolved[current] = Some(Err("target_unavailable"));
                break;
            };
            if report.declarations[target].composition_src.is_some() {
                resolved[current] = Some(Err("external_composition_unresolved"));
                break;
            }
            current = target;
        }
        while let Some(index) = path.pop() {
            visiting[index] = false;
            if resolved[index].is_some() {
                continue;
            }
            let item = &report.declarations[index];
            let Some(TimeValue::UnresolvedExpression { offset_seconds, .. }) = item.start.as_ref()
            else {
                continue;
            };
            let target = item
                .reference_candidate
                .as_ref()
                .and_then(|candidate| candidate.target_dom_ordinal)
                .and_then(|ordinal| by_ordinal.get(&ordinal).copied());
            let value = target
                .and_then(|target| resolved[target].as_ref().map(|start| (target, start)))
                .ok_or("target_unavailable")
                .and_then(|(target, start)| {
                    let start = start.as_ref().map_err(|reason| *reason)?;
                    let target_item = &report.declarations[target];
                    // A missing or zero duration can depend on runtime media or GSAP.
                    let duration = match target_item.duration.as_ref() {
                        Some(TimeValue::Decimal { seconds, .. })
                            if !seconds.negative && seconds.numerator > 0 =>
                        {
                            Some(seconds.clone())
                        }
                        _ => match target_item.end.as_ref() {
                            Some(TimeValue::Decimal { seconds, .. }) if !seconds.negative => {
                                combine_nonnegative(seconds, start, true)
                                    .filter(|duration| duration.numerator > 0)
                            }
                            _ => None,
                        },
                    }
                    .ok_or("target_duration_unknown")?;
                    let end =
                        combine_nonnegative(start, &duration, false).ok_or("arithmetic_limit")?;
                    let mut magnitude = offset_seconds.clone();
                    magnitude.negative = false;
                    if offset_seconds.negative
                        && u128::from(end.numerator) * u128::from(magnitude.denominator)
                            < u128::from(magnitude.numerator) * u128::from(end.denominator)
                    {
                        Ok(ExactSeconds {
                            negative: false,
                            numerator: 0,
                            denominator: 1,
                        })
                    } else {
                        combine_nonnegative(&end, &magnitude, offset_seconds.negative)
                            .ok_or("arithmetic_limit")
                    }
                });
            resolved[index] = Some(value);
        }
    }
    for (item, result) in report.declarations.iter_mut().zip(resolved) {
        if matches!(item.start, Some(TimeValue::UnresolvedExpression { .. })) {
            item.reference_resolution = Some(match result {
                Some(Ok(start)) => ReferenceResolution {
                    status: "resolved_exact_estimate",
                    start: Some(start),
                },
                Some(Err(status)) => ReferenceResolution {
                    status,
                    start: None,
                },
                None => ReferenceResolution {
                    status: "target_unavailable",
                    start: None,
                },
            });
        }
    }
}

fn static_timing(
    start: Option<&TimeValue>,
    duration: Option<&TimeValue>,
    end: Option<&TimeValue>,
) -> StaticTiming {
    let zero = || ExactSeconds {
        negative: false,
        numerator: 0,
        denominator: 1,
    };
    let (resolved_start, start_source) = match start {
        None | Some(TimeValue::DefaultZero { .. }) => (Some(zero()), "default_zero"),
        Some(TimeValue::Decimal { seconds, .. }) if seconds.negative => {
            (Some(zero()), "negative_clamped_to_zero")
        }
        Some(TimeValue::Decimal { seconds, .. }) => (Some(seconds.clone()), "absolute"),
        Some(TimeValue::UnresolvedExpression { .. }) => (None, "unresolved_reference"),
        Some(TimeValue::Invalid { .. }) => (None, "invalid_or_unrepresentable"),
    };
    let mut result = StaticTiming {
        start: resolved_start,
        duration: None,
        end: None,
        start_source,
        status: "missing_duration",
        authored_end_exact_match: None,
    };
    if let Some(duration) = duration {
        match duration {
            TimeValue::Decimal { seconds, .. } if !seconds.negative => {
                result.duration = Some(seconds.clone());
                if let Some(start) = result.start.as_ref() {
                    result.end = combine_nonnegative(start, seconds, false);
                    result.status = if result.end.is_some() {
                        "canonical_interval"
                    } else {
                        "arithmetic_limit"
                    };
                } else {
                    result.status = "start_unresolved";
                }
            }
            _ => result.status = "invalid_duration",
        }
        if let (
            Some(computed),
            Some(TimeValue::Decimal {
                seconds: authored, ..
            }),
        ) = (result.end.as_ref(), end)
        {
            result.authored_end_exact_match = Some(
                !authored.negative
                    && u128::from(computed.numerator) * u128::from(authored.denominator)
                        == u128::from(authored.numerator) * u128::from(computed.denominator),
            );
        }
        return result;
    }
    if let Some(end) = end {
        match end {
            TimeValue::Decimal { seconds, .. } => {
                result.end = Some(seconds.clone());
                if let Some(start) = result.start.as_ref() {
                    let before = seconds.negative
                        || u128::from(seconds.numerator) * u128::from(start.denominator)
                            < u128::from(start.numerator) * u128::from(seconds.denominator);
                    if before {
                        result.status = "legacy_end_before_start";
                    } else {
                        result.duration = combine_nonnegative(seconds, start, true);
                        result.status = if result.duration.is_some() {
                            "legacy_end_interval"
                        } else {
                            "arithmetic_limit"
                        };
                    }
                } else {
                    result.status = "start_unresolved";
                }
            }
            _ => result.status = "invalid_legacy_end",
        }
    }
    result
}

fn combine_nonnegative(a: &ExactSeconds, b: &ExactSeconds, subtract: bool) -> Option<ExactSeconds> {
    if a.negative || b.negative || a.denominator == 0 || b.denominator == 0 {
        return None;
    }
    fn gcd(mut a: u128, mut b: u128) -> u128 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }
    // Cross-reduce denominators before multiplication; never wrap a time boundary.
    let divisor = gcd(u128::from(a.denominator), u128::from(b.denominator));
    let a_factor = u128::from(b.denominator) / divisor;
    let b_factor = u128::from(a.denominator) / divisor;
    let left = u128::from(a.numerator).checked_mul(a_factor)?;
    let right = u128::from(b.numerator).checked_mul(b_factor)?;
    let numerator = if subtract {
        left.checked_sub(right)?
    } else {
        left.checked_add(right)?
    };
    let denominator = u128::from(a.denominator).checked_mul(a_factor)?;
    let reduction = gcd(numerator, denominator);
    Some(ExactSeconds {
        negative: false,
        numerator: u64::try_from(numerator / reduction).ok()?,
        denominator: u64::try_from(denominator / reduction).ok()?,
    })
}

fn parse_track(
    raw: &str,
    ordinal: usize,
    attribute: &'static str,
    report: &mut Inspection,
) -> TrackIndex {
    let parsed = if raw.len() <= MAX_SCALAR_BYTES {
        exact_decimal(raw.trim()).and_then(|number| {
            if number.denominator != 1 {
                return None;
            }
            // Wider signed arithmetic handles i64::MIN without negation overflow.
            let magnitude = i128::from(number.numerator);
            i64::try_from(if number.negative {
                -magnitude
            } else {
                magnitude
            })
            .ok()
        })
    } else {
        None
    };
    match parsed {
        Some(value) => TrackIndex::Integer {
            raw: raw.to_owned(),
            value,
        },
        None => {
            diagnostic(
                report,
                "invalid_track_index",
                Some(ordinal),
                Some(attribute),
                "Track index is not an exact bounded integer",
            );
            TrackIndex::Invalid {
                raw: bounded_raw(raw),
                truncated: raw.len() > MAX_SCALAR_BYTES,
            }
        }
    }
}

fn diagnostic(
    report: &mut Inspection,
    code: &'static str,
    dom_ordinal: Option<usize>,
    attribute: Option<&'static str>,
    message: &'static str,
) {
    if report.diagnostics.len() < MAX_DIAGNOSTICS {
        report.diagnostics.push(Diagnostic {
            code,
            dom_ordinal,
            attribute,
            message,
        });
    } else {
        report.diagnostics_omitted = report.diagnostics_omitted.saturating_add(1);
    }
}

fn bounded_raw(raw: &str) -> String {
    if raw.len() <= MAX_SCALAR_BYTES {
        return raw.to_owned();
    }
    // Respect UTF-8 boundaries while bounding repeated diagnostic payloads.
    let mut end = MAX_SCALAR_BYTES;
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_owned()
}

fn parse_time(
    raw: &str,
    ordinal: usize,
    attribute: &'static str,
    report: &mut Inspection,
) -> TimeValue {
    // The upstream contract treats a missing or blank start as zero, not an error.
    if attribute == "data-start" && raw.len() <= MAX_SCALAR_BYTES && raw.trim().is_empty() {
        return TimeValue::DefaultZero {
            raw: raw.to_owned(),
        };
    }
    if raw.len() <= MAX_SCALAR_BYTES
        && let Some(seconds) = exact_decimal(raw.trim())
    {
        return TimeValue::Decimal {
            raw: raw.to_owned(),
            seconds,
        };
    }
    let trimmed = raw.trim();
    if attribute == "data-start" && raw.len() <= MAX_SCALAR_BYTES
        // Do not reinterpret an unrepresentable finite decimal as an ID.
        && !trimmed.parse::<f64>().is_ok_and(f64::is_finite)
        && let Some((reference_id, offset_seconds)) = parse_reference(trimmed)
    {
        diagnostic(
            report,
            "symbolic_start_expression",
            Some(ordinal),
            Some(attribute),
            "Symbolic start expression requires separate resolution; see reference_resolution",
        );
        TimeValue::UnresolvedExpression {
            raw: raw.to_owned(),
            reference_id: reference_id.to_owned(),
            offset_seconds,
        }
    } else {
        diagnostic(
            report,
            "invalid_or_unrepresentable_time",
            Some(ordinal),
            Some(attribute),
            "Time is empty, invalid, or exceeds exact rational bounds",
        );
        TimeValue::Invalid {
            raw: bounded_raw(raw),
            truncated: raw.len() > MAX_SCALAR_BYTES,
        }
    }
}

fn parse_reference(value: &str) -> Option<(&str, ExactSeconds)> {
    let valid_id = |id: &str| {
        !id.is_empty()
            && id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-')
            })
    };
    // An entire valid identifier wins over interpreting an embedded minus as arithmetic.
    if valid_id(value) {
        return Some((
            value,
            ExactSeconds {
                negative: false,
                numerator: 0,
                denominator: 1,
            },
        ));
    }
    let bytes = value.as_bytes();
    let mut start = bytes.len();
    while start > 0 && bytes[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == bytes.len() {
        return None;
    }
    if start > 0 && bytes[start - 1] == b'.' {
        start -= 1;
        while start > 0 && bytes[start - 1].is_ascii_digit() {
            start -= 1;
        }
    }
    let prefix = value[..start].trim_end();
    let operator = *prefix.as_bytes().last()?;
    if !matches!(operator, b'+' | b'-') {
        return None;
    }
    let id = prefix[..prefix.len() - 1].trim();
    if !valid_id(id) {
        return None;
    }
    let mut offset = exact_decimal(&value[start..])?;
    offset.negative = operator == b'-' && offset.numerator != 0;
    Some((id, offset))
}

fn exact_decimal(value: &str) -> Option<ExactSeconds> {
    if value.is_empty() || value.len() > 64 || !value.is_ascii() {
        return None;
    }
    let (negative, unsigned) = match value.as_bytes()[0] {
        b'-' => (true, &value[1..]),
        b'+' => (false, &value[1..]),
        _ => (false, value),
    };
    let mut parts = unsigned.split(['e', 'E']);
    let mantissa = parts.next()?;
    let exponent = match parts.next() {
        Some(part) if !part.is_empty() => part.parse::<i32>().ok()?,
        Some(_) => return None,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let mut decimal_digits = Vec::with_capacity(mantissa.len());
    let mut fractional = 0i32;
    let mut decimal = false;
    let mut digits = 0usize;
    for byte in mantissa.bytes() {
        match byte {
            b'0'..=b'9' => {
                decimal_digits.push(byte - b'0');
                digits += 1;
                if decimal {
                    fractional = fractional.checked_add(1)?;
                }
            }
            b'.' if !decimal => decimal = true,
            _ => return None,
        }
    }
    if digits == 0 {
        return None;
    }
    // Remove redundant fractional zeroes before bounded arithmetic.
    while fractional > 0 && decimal_digits.last() == Some(&0) {
        decimal_digits.pop();
        fractional -= 1;
    }
    let mut numerator = 0u64;
    for digit in decimal_digits {
        numerator = numerator.checked_mul(10)?.checked_add(u64::from(digit))?;
    }
    let scale = fractional.checked_sub(exponent)?;
    let mut denominator = 1u64;
    if scale > 0 {
        denominator = 10u64.checked_pow(u32::try_from(scale).ok()?)?;
    } else if scale < 0 {
        numerator = numerator.checked_mul(10u64.checked_pow(scale.unsigned_abs())?)?;
    }
    // Reduce before returning to keep equivalent decimal spellings comparable.
    let (mut a, mut b) = (numerator, denominator);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some(ExactSeconds {
        negative: negative && numerator != 0,
        numerator: numerator / a,
        denominator: denominator / a,
    })
}
