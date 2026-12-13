// Development-only metadata observation; this module never chooses a transfer correction.
use serde::Serialize;

pub const SIGNATURE_LIMIT: usize = 16;
pub const TRACK_DESCRIPTION_LIMIT: usize = 16;
pub const STRING_UTF16_LIMIT: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BoundedString {
    Missing,
    Present { value: String },
    LengthLimitExceeded { utf16_code_units: i64, limit: usize },
    InvalidLength { utf16_code_units: i64 },
    InvalidUtf16 { utf16_code_units: i64 },
}

impl BoundedString {
    fn exact(&self) -> bool {
        matches!(self, Self::Present { .. })
    }

    fn text(&self) -> Option<&str> {
        match self {
            Self::Present { value } => Some(value),
            _ => None,
        }
    }
}

// The producer is called only after a bounded UTF-16 length has been admitted.
pub fn bounded_string(length: i64, read: impl FnOnce(&mut [u16])) -> BoundedString {
    if length < 0 {
        return BoundedString::InvalidLength {
            utf16_code_units: length,
        };
    }
    let Ok(length_usize) = usize::try_from(length) else {
        return BoundedString::LengthLimitExceeded {
            utf16_code_units: length,
            limit: STRING_UTF16_LIMIT,
        };
    };
    if length_usize > STRING_UTF16_LIMIT {
        return BoundedString::LengthLimitExceeded {
            utf16_code_units: length,
            limit: STRING_UTF16_LIMIT,
        };
    }
    let mut units = [0_u16; STRING_UTF16_LIMIT];
    read(&mut units[..length_usize]);
    match String::from_utf16(&units[..length_usize]) {
        Ok(value) => BoundedString::Present { value },
        Err(_) => BoundedString::InvalidUtf16 {
            utf16_code_units: length,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AttachmentMode {
    pub code: u32,
    pub name: &'static str,
}

impl AttachmentMode {
    pub fn new(code: u32) -> Self {
        Self {
            code,
            name: match code {
                0 => "should_not_propagate",
                1 => "should_propagate",
                _ => "unknown",
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RuntimeType {
    pub category: &'static str,
    pub type_id: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum MetadataScalar {
    String(BoundedString),
    Number(f64),
    Boolean(bool),
    DataByteLength(u64),
    ColorSpace(ColorSpaceIdentity),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MetadataValue {
    Missing,
    Present {
        value: MetadataScalar,
        attachment_mode: Option<AttachmentMode>,
    },
    UnexpectedType {
        expected: &'static str,
        actual_type: RuntimeType,
        attachment_mode: Option<AttachmentMode>,
    },
    InvalidValue {
        reason: &'static str,
        actual_type: RuntimeType,
        attachment_mode: Option<AttachmentMode>,
    },
}

impl MetadataValue {
    fn complete(&self) -> bool {
        match self {
            Self::Missing => true,
            Self::Present { value, .. } => match value {
                MetadataScalar::String(value) => value.exact(),
                MetadataScalar::ColorSpace(space) => space.name.exact(),
                // Length does not uniquely identify an ICC profile's contents.
                MetadataScalar::DataByteLength(_) => false,
                _ => true,
            },
            Self::UnexpectedType { .. } | Self::InvalidValue { .. } => false,
        }
    }

    fn string(&self) -> Option<&str> {
        match self {
            Self::Present {
                value: MetadataScalar::String(value),
                ..
            } => value.text(),
            _ => None,
        }
    }

    fn color_space_name(&self) -> Option<&str> {
        match self {
            Self::Present {
                value: MetadataScalar::ColorSpace(space),
                ..
            } => space.name.text(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ColorSpaceIdentity {
    // A present unnamed space keeps a Missing name, rather than becoming a missing space.
    pub name: BoundedString,
    pub model_code: i32,
    pub model_name: &'static str,
    pub number_of_components: u64,
    pub wide_gamut_rgb: bool,
    pub uses_extended_range: bool,
    pub identity_scope: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FormatExtensions {
    pub color_primaries: MetadataValue,
    pub transfer_function: MetadataValue,
    pub ycbcr_matrix: MetadataValue,
    pub gamma_level: MetadataValue,
    pub full_range_video: MetadataValue,
}

impl FormatExtensions {
    fn complete(&self) -> bool {
        [
            &self.color_primaries,
            &self.transfer_function,
            &self.ycbcr_matrix,
            &self.gamma_level,
            &self.full_range_video,
        ]
        .into_iter()
        .all(MetadataValue::complete)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PixelFormat {
    pub code: u32,
    pub fourcc: Option<String>,
}

impl PixelFormat {
    pub fn new(code: u32) -> Self {
        let bytes = code.to_be_bytes();
        let fourcc = bytes
            .iter()
            .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
            .then(|| String::from_utf8(bytes.to_vec()).expect("four ASCII bytes"));
        Self { code, fourcc }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FormatObservation {
    Missing,
    Present {
        media_sub_type: PixelFormat,
        extensions: Box<FormatExtensions>,
    },
}

impl FormatObservation {
    fn complete(&self) -> bool {
        match self {
            Self::Missing => true,
            Self::Present { extensions, .. } => extensions.complete(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImageAttachments {
    pub color_primaries: MetadataValue,
    pub transfer_function: MetadataValue,
    pub ycbcr_matrix: MetadataValue,
    pub gamma_level: MetadataValue,
    pub cg_color_space: MetadataValue,
    pub icc_profile: MetadataValue,
}

impl ImageAttachments {
    fn complete(&self) -> bool {
        [
            &self.color_primaries,
            &self.transfer_function,
            &self.ycbcr_matrix,
            &self.gamma_level,
            &self.cg_color_space,
            &self.icc_profile,
        ]
        .into_iter()
        .all(MetadataValue::complete)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DecodedColorObservation {
    pub actual_pixel_format: PixelFormat,
    pub decoded_sample_format_description: FormatObservation,
    pub actual_buffer_attachments: ImageAttachments,
    pub buffer_color_space_getter: MetadataValue,
    pub issues: Vec<&'static str>,
}

impl DecodedColorObservation {
    pub fn complete(&self) -> bool {
        self.decoded_sample_format_description.complete()
            && self.actual_buffer_attachments.complete()
            && self.buffer_color_space_getter.complete()
    }

    pub fn collect_issues(&mut self) {
        // Only contradictions within the same decoded buffer are flagged here.
        // A track-to-buffer transfer difference could represent a legitimate conversion.
        self.issues.clear();
        let attachments = &self.actual_buffer_attachments;
        for (space, code) in [
            (
                &attachments.cg_color_space,
                "buffer_transfer_srgb_but_attachment_space_linear_srgb",
            ),
            (
                &self.buffer_color_space_getter,
                "buffer_transfer_srgb_but_getter_space_linear_srgb",
            ),
        ] {
            if attachments.transfer_function.string() == Some("sRGB")
                && matches!(
                    space.color_space_name(),
                    Some("kCGColorSpaceLinearSRGB" | "kCGColorSpaceExtendedLinearSRGB")
                )
            {
                self.issues.push(code);
            }
        }
        for (space, code) in [
            (
                &attachments.cg_color_space,
                "buffer_primaries_709_but_attachment_space_display_p3",
            ),
            (
                &self.buffer_color_space_getter,
                "buffer_primaries_709_but_getter_space_display_p3",
            ),
        ] {
            if attachments.color_primaries.string() == Some("ITU_R_709_2")
                && matches!(
                    space.color_space_name(),
                    Some(
                        "kCGColorSpaceDisplayP3"
                            | "kCGColorSpaceExtendedDisplayP3"
                            | "kCGColorSpaceExtendedLinearDisplayP3"
                    )
                )
            {
                self.issues.push(code);
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ColorSignature {
    pub id: u8,
    pub first_frame: u64,
    pub last_frame: u64,
    pub frame_count: u64,
    pub observation: DecodedColorObservation,
}

#[derive(Default)]
pub struct ColorMetadataCollector {
    frames: u64,
    incomplete_frames: u64,
    unrepresented: u64,
    first_unrepresented: Option<u64>,
    signatures: Vec<ColorSignature>,
}

#[derive(Debug, Serialize)]
pub struct ColorMetadataSummary {
    pub frames_observed: u64,
    pub signature_limit: usize,
    pub retained_signature_count: usize,
    pub represented_frame_count: u64,
    pub unrepresented_frame_count: u64,
    pub first_unrepresented_frame: Option<u64>,
    pub incomplete_metadata_frame_count: u64,
    pub signature_limit_exceeded: bool,
    pub distinct_signature_count_exact: bool,
    pub distinct_signature_count_lower_bound: usize,
    pub all_frame_metadata_fully_represented: bool,
    pub any_exact_retained_signature_differs_from_first: bool,
    pub metadata_stable_across_all_frames: Option<bool>,
    pub signatures: Vec<ColorSignature>,
}

impl ColorMetadataCollector {
    pub fn record(
        &mut self,
        frame: u64,
        observation: DecodedColorObservation,
    ) -> Result<Option<u8>, String> {
        if frame != self.frames {
            return Err("metadata frames must be observed exactly once in order".into());
        }
        let next_frames = self
            .frames
            .checked_add(1)
            .ok_or("metadata frame count overflow")?;
        let incomplete = self
            .incomplete_frames
            .checked_add(u64::from(!observation.complete()))
            .ok_or("incomplete metadata count overflow")?;
        let found = self
            .signatures
            .iter()
            .position(|entry| entry.observation == observation);
        let result = if let Some(index) = found {
            let entry = &mut self.signatures[index];
            let count = entry
                .frame_count
                .checked_add(1)
                .ok_or("metadata signature count overflow")?;
            entry.frame_count = count;
            entry.last_frame = frame;
            Some(entry.id)
        } else if self.signatures.len() < SIGNATURE_LIMIT {
            let id = u8::try_from(self.signatures.len())
                .map_err(|_| "metadata signature ID overflow")?;
            self.signatures.push(ColorSignature {
                id,
                first_frame: frame,
                last_frame: frame,
                frame_count: 1,
                observation,
            });
            Some(id)
        } else {
            self.unrepresented = self
                .unrepresented
                .checked_add(1)
                .ok_or("unrepresented metadata count overflow")?;
            self.first_unrepresented.get_or_insert(frame);
            None
        };
        self.frames = next_frames;
        self.incomplete_frames = incomplete;
        Ok(result)
    }

    pub fn finish(self) -> ColorMetadataSummary {
        let complete = self.unrepresented == 0 && self.incomplete_frames == 0;
        let exact_difference = self.signatures.first().is_some_and(|first| {
            first.observation.complete()
                && self.signatures.iter().skip(1).any(|entry| {
                    entry.observation.complete() && entry.observation != first.observation
                })
        });
        ColorMetadataSummary {
            frames_observed: self.frames,
            signature_limit: SIGNATURE_LIMIT,
            retained_signature_count: self.signatures.len(),
            represented_frame_count: self.frames - self.unrepresented,
            unrepresented_frame_count: self.unrepresented,
            first_unrepresented_frame: self.first_unrepresented,
            incomplete_metadata_frame_count: self.incomplete_frames,
            signature_limit_exceeded: self.unrepresented != 0,
            distinct_signature_count_exact: complete,
            distinct_signature_count_lower_bound: self.signatures.len()
                + usize::from(self.unrepresented != 0),
            all_frame_metadata_fully_represented: complete,
            any_exact_retained_signature_differs_from_first: exact_difference,
            metadata_stable_across_all_frames: (complete && self.frames > 0)
                .then_some(self.signatures.len() == 1),
            signatures: self.signatures,
        }
    }
}

#[derive(Serialize)]
pub struct IndexedFormatDescription {
    pub index: usize,
    pub observation: FormatObservation,
}

#[derive(Serialize)]
pub struct EncodedTrackDescriptions {
    pub actual_count: usize,
    pub retained_limit: usize,
    pub omitted_count: usize,
    pub observations: Vec<IndexedFormatDescription>,
}

#[derive(Serialize)]
pub struct ColorMetadataReport {
    pub color_interpretation_status: &'static str,
    pub decoded_rgb_transfer_verified: bool,
    pub minimum_macos_version: &'static str,
    pub encoded_track_format_descriptions: EncodedTrackDescriptions,
    pub decoded_frames: ColorMetadataSummary,
    pub scope: &'static str,
}

impl ColorMetadataReport {
    pub fn new(
        actual_count: usize,
        observations: Vec<IndexedFormatDescription>,
        collector: ColorMetadataCollector,
    ) -> Self {
        Self {
            color_interpretation_status: "observed_metadata_only",
            decoded_rgb_transfer_verified: false,
            minimum_macos_version: "12.0",
            encoded_track_format_descriptions: EncodedTrackDescriptions {
                actual_count,
                retained_limit: TRACK_DESCRIPTION_LIMIT,
                omitted_count: actual_count.saturating_sub(observations.len()),
                observations,
            },
            decoded_frames: collector.finish(),
            scope: "OS-interpreted encoded track metadata, decoded sample format metadata and actual buffer attachments/getter are separate observations. No encoder settings backfill, transfer correction, color-space synthesis, RGB video-range rescaling, profile application or calibrated color/quality claim. Unnamed color spaces and ICC length-only identities are incomplete; metadata tags alone do not prove numerical output transfer.",
        }
    }
}

#[cfg(target_os = "macos")]
pub mod apple;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn missing() -> MetadataValue {
        MetadataValue::Missing
    }
    fn observation(label: &str) -> DecodedColorObservation {
        DecodedColorObservation {
            actual_pixel_format: PixelFormat::new(u32::from_be_bytes(*b"BGRA")),
            decoded_sample_format_description: FormatObservation::Missing,
            actual_buffer_attachments: ImageAttachments {
                color_primaries: MetadataValue::Present {
                    value: MetadataScalar::String(BoundedString::Present {
                        value: label.into(),
                    }),
                    attachment_mode: Some(AttachmentMode::new(1)),
                },
                transfer_function: missing(),
                ycbcr_matrix: missing(),
                gamma_level: missing(),
                cg_color_space: missing(),
                icc_profile: missing(),
            },
            buffer_color_space_getter: missing(),
            issues: Vec::new(),
        }
    }

    #[test]
    fn typed_values_preserve_missing_unknown_modes_and_unexpected_types() {
        let missing = MetadataValue::Missing;
        let present = MetadataValue::Present {
            value: MetadataScalar::Number(0.0),
            attachment_mode: Some(AttachmentMode::new(42)),
        };
        let wrong = MetadataValue::UnexpectedType {
            expected: "CFNumber",
            actual_type: RuntimeType {
                category: "CFString",
                type_id: 7,
            },
            attachment_mode: Some(AttachmentMode::new(0)),
        };
        assert_ne!(missing, present);
        assert_ne!(present, wrong);
        assert_eq!(AttachmentMode::new(42).name, "unknown");
        assert_ne!(AttachmentMode::new(0), AttachmentMode::new(1));
        assert!(!wrong.complete());
        assert!(observation("unknown vendor primaries").complete());
    }

    #[test]
    fn aba_preserves_first_occurrence_ids_all_frame_counts_and_changes() {
        let mut collector = ColorMetadataCollector::default();
        assert_eq!(collector.record(0, observation("A")).unwrap(), Some(0));
        assert_eq!(collector.record(1, observation("B")).unwrap(), Some(1));
        assert_eq!(collector.record(2, observation("A")).unwrap(), Some(0));
        let summary = collector.finish();
        assert_eq!(
            (summary.frames_observed, summary.represented_frame_count),
            (3, 3)
        );
        assert_eq!(
            (
                summary.signatures[0].first_frame,
                summary.signatures[0].last_frame,
                summary.signatures[0].frame_count
            ),
            (0, 2, 2)
        );
        assert!(summary.any_exact_retained_signature_differs_from_first);
        assert_eq!(summary.metadata_stable_across_all_frames, Some(false));
        assert!(summary.distinct_signature_count_exact);
    }

    #[test]
    fn capacity_overflow_is_frames_not_distinct_count_and_later_known_values_still_match() {
        let mut collector = ColorMetadataCollector::default();
        for frame in 0..16 {
            assert_eq!(
                collector
                    .record(frame, observation(&frame.to_string()))
                    .unwrap(),
                Some(frame as u8)
            );
        }
        assert_eq!(collector.record(16, observation("overflow")).unwrap(), None);
        assert_eq!(collector.record(17, observation("overflow")).unwrap(), None);
        assert_eq!(collector.record(18, observation("0")).unwrap(), Some(0));
        let summary = collector.finish();
        assert_eq!(
            (
                summary.retained_signature_count,
                summary.unrepresented_frame_count,
                summary.represented_frame_count
            ),
            (16, 2, 17)
        );
        assert_eq!(summary.first_unrepresented_frame, Some(16));
        assert_eq!(summary.distinct_signature_count_lower_bound, 17);
        assert!(!summary.distinct_signature_count_exact);
        assert_eq!(summary.signatures[0].frame_count, 2);
        assert_eq!(summary.metadata_stable_across_all_frames, None);
    }

    #[test]
    fn utf16_admission_precedes_read_and_invalid_surrogates_are_not_lossy_identity() {
        let called = Cell::new(false);
        assert!(matches!(
            bounded_string(257, |_| called.set(true)),
            BoundedString::LengthLimitExceeded { .. }
        ));
        assert!(!called.get());
        assert!(matches!(
            bounded_string(-1, |_| called.set(true)),
            BoundedString::InvalidLength { .. }
        ));
        assert!(!called.get());
        let exact = bounded_string(2, |units| units.copy_from_slice(&[0xd83d, 0xde00]));
        assert_eq!(exact.text(), Some("😀"));
        assert!(matches!(
            bounded_string(1, |units| units[0] = 0xd800),
            BoundedString::InvalidUtf16 { .. }
        ));
        assert_eq!(
            bounded_string(256, |units| units.fill(65))
                .text()
                .unwrap()
                .len(),
            256
        );
    }

    #[test]
    fn incomplete_metadata_never_asserts_all_frame_stability_or_exact_distinct_count() {
        let mut value = observation("A");
        value.actual_buffer_attachments.icc_profile = MetadataValue::Present {
            value: MetadataScalar::DataByteLength(128),
            attachment_mode: None,
        };
        let mut collector = ColorMetadataCollector::default();
        collector.record(0, value.clone()).unwrap();
        collector.record(1, value).unwrap();
        let summary = collector.finish();
        assert_eq!(summary.incomplete_metadata_frame_count, 2);
        assert_eq!(summary.metadata_stable_across_all_frames, None);
        assert!(!summary.all_frame_metadata_fully_represented);
        assert!(!summary.distinct_signature_count_exact);
    }

    #[test]
    fn counters_reject_overflow_and_nonsequential_frames_before_mutation() {
        let mut collector = ColorMetadataCollector::default();
        assert!(collector.record(1, observation("A")).is_err());
        assert_eq!(collector.frames, 0);
        collector.frames = u64::MAX;
        assert!(collector.record(u64::MAX, observation("A")).is_err());
        assert!(collector.signatures.is_empty());
        let mut collector = ColorMetadataCollector::default();
        collector.record(0, observation("A")).unwrap();
        collector.signatures[0].frame_count = u64::MAX;
        assert!(collector.record(1, observation("A")).is_err());
        assert_eq!(collector.frames, 1);
    }

    #[test]
    fn report_json_is_deterministic_and_uses_owned_values_without_pointer_identity() {
        let collect = || {
            let mut c = ColorMetadataCollector::default();
            c.record(0, observation("unknown")).unwrap();
            c.finish()
        };
        let first = serde_json::to_string(&collect()).unwrap();
        assert_eq!(first, serde_json::to_string(&collect()).unwrap());
        assert!(!first.contains("0x"));
        assert!(first.contains("unknown"));
        assert_eq!(
            PixelFormat::new(u32::from_be_bytes(*b"BGRA"))
                .fourcc
                .as_deref(),
            Some("BGRA")
        );
        assert_eq!(PixelFormat::new(0).fourcc, None);
    }

    #[test]
    fn present_unnamed_space_stays_present_but_incomplete_and_same_buffer_conflicts_are_bounded() {
        let mut observed = observation("ITU_R_709_2");
        let space = ColorSpaceIdentity {
            name: BoundedString::Missing,
            model_code: 1,
            model_name: "rgb",
            number_of_components: 3,
            wide_gamut_rgb: false,
            uses_extended_range: false,
            identity_scope: "test",
        };
        observed.actual_buffer_attachments.cg_color_space = MetadataValue::Present {
            value: MetadataScalar::ColorSpace(space.clone()),
            attachment_mode: Some(AttachmentMode::new(1)),
        };
        assert!(!observed.complete());
        assert!(
            serde_json::to_string(&observed)
                .unwrap()
                .contains("\"name\":{\"status\":\"missing\"}")
        );
        observed.actual_buffer_attachments.transfer_function = MetadataValue::Present {
            value: MetadataScalar::String(BoundedString::Present {
                value: "sRGB".into(),
            }),
            attachment_mode: Some(AttachmentMode::new(1)),
        };
        observed.buffer_color_space_getter = MetadataValue::Present {
            value: MetadataScalar::ColorSpace(ColorSpaceIdentity {
                name: BoundedString::Present {
                    value: "kCGColorSpaceLinearSRGB".into(),
                },
                ..space
            }),
            attachment_mode: None,
        };
        observed.collect_issues();
        assert_eq!(
            observed.issues,
            ["buffer_transfer_srgb_but_getter_space_linear_srgb"]
        );
        observed.collect_issues();
        assert_eq!(observed.issues.len(), 1);
    }
}
