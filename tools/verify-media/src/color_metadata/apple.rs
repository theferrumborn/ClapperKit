// All unsafe operations here call typed Apple OS bindings on retained, runtime-checked objects.
use super::*;
use objc2_core_foundation::{
    CFBoolean, CFData, CFGetTypeID, CFNumber, CFNumberType, CFRange, CFString, CFType,
};
use objc2_core_graphics::CGColorSpace;
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, kCMFormatDescriptionExtension_ColorPrimaries,
    kCMFormatDescriptionExtension_FullRangeVideo, kCMFormatDescriptionExtension_GammaLevel,
    kCMFormatDescriptionExtension_TransferFunction, kCMFormatDescriptionExtension_YCbCrMatrix,
};
use objc2_core_video::{
    CVAttachmentMode, CVImageBuffer, CVImageBufferGetColorSpace, CVPixelBufferGetPixelFormatType,
    kCVImageBufferCGColorSpaceKey, kCVImageBufferColorPrimariesKey, kCVImageBufferGammaLevelKey,
    kCVImageBufferICCProfileKey, kCVImageBufferTransferFunctionKey, kCVImageBufferYCbCrMatrixKey,
};

#[derive(Clone, Copy)]
enum Expected {
    String,
    Number,
    Boolean,
    Data,
    ColorSpace,
}

impl Expected {
    fn name(self) -> &'static str {
        match self {
            Self::String => "CFString",
            Self::Number => "CFNumber",
            Self::Boolean => "CFBoolean",
            Self::Data => "CFData",
            Self::ColorSpace => "CGColorSpace",
        }
    }
}

fn runtime_type(value: &CFType) -> RuntimeType {
    let category = if value.downcast_ref::<CFString>().is_some() {
        "CFString"
    } else if value.downcast_ref::<CFBoolean>().is_some() {
        "CFBoolean"
    } else if value.downcast_ref::<CFNumber>().is_some() {
        "CFNumber"
    } else if value.downcast_ref::<CFData>().is_some() {
        "CFData"
    } else if value.downcast_ref::<CGColorSpace>().is_some() {
        "CGColorSpace"
    } else {
        "other_cf_type"
    };
    RuntimeType {
        category,
        type_id: CFGetTypeID(Some(value)) as u64,
    }
}

fn string(value: &CFString) -> BoundedString {
    let length = value.length();
    bounded_string(length as i64, |units| {
        if !units.is_empty() {
            // The admitted range is within this live immutable string; the stack slice holds length units.
            unsafe {
                value.characters(
                    CFRange {
                        location: 0,
                        length,
                    },
                    units.as_mut_ptr(),
                )
            };
        }
    })
}

fn color_space(value: &CGColorSpace) -> ColorSpaceIdentity {
    // CopyName returns an owned wrapper; an absent name does not remove the present color space.
    let name =
        CGColorSpace::name(Some(value)).map_or(BoundedString::Missing, |value| string(&value));
    let model = CGColorSpace::model(Some(value));
    ColorSpaceIdentity {
        name,
        model_code: model.0,
        model_name: match model.0 {
            -1 => "unknown",
            0 => "monochrome",
            1 => "rgb",
            2 => "cmyk",
            3 => "lab",
            4 => "device_n",
            5 => "indexed",
            6 => "pattern",
            7 => "xyz",
            _ => "unrecognized",
        },
        number_of_components: CGColorSpace::number_of_components(Some(value)) as u64,
        wide_gamut_rgb: value.is_wide_gamut_rgb(),
        uses_extended_range: value.uses_extended_range(),
        identity_scope: "Observed name/model/components and system predicates only; unnamed spaces and arbitrary ICC profiles are not fully identified by these fields.",
    }
}

fn interpret(
    value: &CFType,
    expected: Expected,
    attachment_mode: Option<AttachmentMode>,
) -> MetadataValue {
    let interpreted = match expected {
        Expected::String => value
            .downcast_ref::<CFString>()
            .map(|value| MetadataScalar::String(string(value))),
        Expected::Number => {
            if let Some(number) = value.downcast_ref::<CFNumber>() {
                let mut result = 0.0_f64;
                // The runtime type is CFNumber and the live writable pointer has exactly Float64Type storage.
                let success = unsafe {
                    number.value(
                        CFNumberType::Float64Type,
                        std::ptr::from_mut(&mut result).cast(),
                    )
                };
                if !success || !result.is_finite() {
                    return MetadataValue::InvalidValue {
                        reason: if success {
                            "nonfinite_number"
                        } else {
                            "float64_conversion_failed"
                        },
                        actual_type: runtime_type(value),
                        attachment_mode,
                    };
                }
                Some(MetadataScalar::Number(if result == 0.0 {
                    0.0
                } else {
                    result
                }))
            } else {
                None
            }
        }
        Expected::Boolean => value
            .downcast_ref::<CFBoolean>()
            .map(|value| MetadataScalar::Boolean(value.value())),
        Expected::Data => {
            if let Some(data) = value.downcast_ref::<CFData>() {
                let length = data.length();
                if length < 0 {
                    return MetadataValue::InvalidValue {
                        reason: "negative_data_length",
                        actual_type: runtime_type(value),
                        attachment_mode,
                    };
                }
                // Profile bytes are neither copied nor applied; length-only identity is marked incomplete.
                Some(MetadataScalar::DataByteLength(length as u64))
            } else {
                None
            }
        }
        Expected::ColorSpace => value
            .downcast_ref::<CGColorSpace>()
            .map(|value| MetadataScalar::ColorSpace(color_space(value))),
    };
    match interpreted {
        Some(value) => MetadataValue::Present {
            value,
            attachment_mode,
        },
        None => MetadataValue::UnexpectedType {
            expected: expected.name(),
            actual_type: runtime_type(value),
            attachment_mode,
        },
    }
}

fn attachment(image: &CVImageBuffer, key: &CFString, expected: Expected) -> MetadataValue {
    let mut mode = CVAttachmentMode::ShouldNotPropagate;
    // The valid stack out-pointer lives through CopyAttachment. Its owned result drops exactly once.
    let Some(value) = (unsafe { image.attachment(key, &mut mode) }) else {
        return MetadataValue::Missing;
    };
    // Read the returned mode only when an attachment actually exists.
    interpret(&value, expected, Some(AttachmentMode::new(mode.0)))
}

fn extension(
    description: &CMFormatDescription,
    key: &CFString,
    expected: Expected,
) -> MetadataValue {
    // The retained immutable format object and framework-owned key stay alive; wrapper retains Get result.
    let Some(value) = (unsafe { description.extension(key) }) else {
        return MetadataValue::Missing;
    };
    interpret(&value, expected, None)
}

pub fn format(description: &CMFormatDescription) -> FormatObservation {
    // All constants are immutable framework objects with process lifetime; the format object is retained.
    let extensions = unsafe {
        FormatExtensions {
            color_primaries: extension(
                description,
                kCMFormatDescriptionExtension_ColorPrimaries,
                Expected::String,
            ),
            transfer_function: extension(
                description,
                kCMFormatDescriptionExtension_TransferFunction,
                Expected::String,
            ),
            ycbcr_matrix: extension(
                description,
                kCMFormatDescriptionExtension_YCbCrMatrix,
                Expected::String,
            ),
            gamma_level: extension(
                description,
                kCMFormatDescriptionExtension_GammaLevel,
                Expected::Number,
            ),
            full_range_video: extension(
                description,
                kCMFormatDescriptionExtension_FullRangeVideo,
                Expected::Boolean,
            ),
        }
    };
    // CMFormatDescription is a live documented format object, not an arbitrary Objective-C attachment.
    let subtype = unsafe { description.media_sub_type() };
    FormatObservation::Present {
        media_sub_type: PixelFormat::new(subtype),
        extensions: Box::new(extensions),
    }
}

pub fn observe(sample: &CMSampleBuffer, image: &CVImageBuffer) -> DecodedColorObservation {
    // The retained sample owns its optional format; inspection finishes before its autorelease pool exits.
    let description = unsafe { sample.format_description() };
    observe_image(image, description.as_deref())
}

fn observe_image(
    image: &CVImageBuffer,
    description: Option<&CMFormatDescription>,
) -> DecodedColorObservation {
    // Each whitelist constant is a process-lifetime CFString; no arbitrary attachment dictionary is traversed.
    let attachments = unsafe {
        ImageAttachments {
            color_primaries: attachment(image, kCVImageBufferColorPrimariesKey, Expected::String),
            transfer_function: attachment(
                image,
                kCVImageBufferTransferFunctionKey,
                Expected::String,
            ),
            ycbcr_matrix: attachment(image, kCVImageBufferYCbCrMatrixKey, Expected::String),
            gamma_level: attachment(image, kCVImageBufferGammaLevelKey, Expected::Number),
            cg_color_space: attachment(image, kCVImageBufferCGColorSpaceKey, Expected::ColorSpace),
            icc_profile: attachment(image, kCVImageBufferICCProfileKey, Expected::Data),
        }
    };
    // The pinned Get wrapper retains the returned space; no space is synthesized from tags.
    let getter = CVImageBufferGetColorSpace(image).map_or(MetadataValue::Missing, |space| {
        MetadataValue::Present {
            value: MetadataScalar::ColorSpace(color_space(&space)),
            attachment_mode: None,
        }
    });
    let mut observation = DecodedColorObservation {
        actual_pixel_format: PixelFormat::new(CVPixelBufferGetPixelFormatType(image)),
        decoded_sample_format_description: description.map_or(FormatObservation::Missing, format),
        actual_buffer_attachments: attachments,
        buffer_color_space_getter: getter,
        issues: Vec::new(),
    };
    observation.collect_issues();
    observation
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::CFRetained;
    use objc2_core_video::{CVPixelBuffer, CVPixelBufferCreate, kCVPixelFormatType_32BGRA};
    use std::ptr::NonNull;

    fn image() -> CFRetained<CVPixelBuffer> {
        let mut pointer = std::ptr::null_mut();
        // Default allocator and no attributes are valid; the out-pointer is initialized writable storage.
        let result = unsafe {
            CVPixelBufferCreate(
                None,
                2,
                2,
                kCVPixelFormatType_32BGRA,
                None,
                NonNull::from(&mut pointer),
            )
        };
        assert_eq!(result, 0);
        // Create transferred one ownership claim, adopted exactly once and released by CFRetained Drop.
        unsafe { CFRetained::from_raw(NonNull::new(pointer).expect("created pixel buffer")) }
    }

    #[test]
    fn synthetic_buffer_observes_types_modes_missing_and_owned_lifetime_without_color_conversion() {
        let image = image();
        let primaries = CFString::from_str("test_unknown_primaries");
        let gamma = CFNumber::new_f64(2.2);
        let space = CGColorSpace::new_device_rgb().expect("device RGB color space");
        let wrong = CFString::from_str("not-a-profile");
        // Typed values match their keys; the wrong ICC type is a deliberate runtime-check fixture.
        // CoreVideo permits arbitrary CF attachments; the observer must never cast that ICC fixture to CFData.
        unsafe {
            image.set_attachment(
                kCVImageBufferColorPrimariesKey,
                &primaries,
                CVAttachmentMode::ShouldPropagate,
            );
            image.set_attachment(
                kCVImageBufferGammaLevelKey,
                &gamma,
                CVAttachmentMode::ShouldNotPropagate,
            );
            image.set_attachment(
                kCVImageBufferCGColorSpaceKey,
                &space,
                CVAttachmentMode::ShouldPropagate,
            );
            image.set_attachment(
                kCVImageBufferICCProfileKey,
                &wrong,
                CVAttachmentMode::ShouldNotPropagate,
            );
        }
        let observed = observe_image(&image, None);
        drop(image);
        drop(primaries);
        drop(gamma);
        drop(space);
        drop(wrong);
        assert_eq!(
            observed.actual_buffer_attachments.color_primaries.string(),
            Some("test_unknown_primaries")
        );
        match &observed.actual_buffer_attachments.gamma_level {
            MetadataValue::Present {
                value: MetadataScalar::Number(value),
                attachment_mode: Some(mode),
            } => {
                assert_eq!(*value, 2.2);
                assert_eq!(mode.code, 0);
            }
            other => panic!("expected observed gamma/mode, got {other:?}"),
        }
        assert!(matches!(
            observed.actual_buffer_attachments.icc_profile,
            MetadataValue::UnexpectedType {
                actual_type: RuntimeType {
                    category: "CFString",
                    ..
                },
                attachment_mode: Some(AttachmentMode { code: 0, .. }),
                ..
            }
        ));
        assert!(matches!(
            observed.actual_buffer_attachments.transfer_function,
            MetadataValue::Missing
        ));
        assert!(matches!(
            observed.actual_buffer_attachments.cg_color_space,
            MetadataValue::Present {
                value: MetadataScalar::ColorSpace(_),
                ..
            }
        ));
        assert_eq!(observed.actual_pixel_format.fourcc.as_deref(), Some("BGRA"));
        let json = serde_json::to_string(&observed).unwrap();
        assert!(json.contains("test_unknown_primaries"));
        assert!(!json.contains("0x"));
    }

    #[test]
    fn cf_string_limits_and_nonfinite_gamma_are_reported_without_fabricated_values() {
        let image = image();
        let long = CFString::from_str(&"z".repeat(257));
        let gamma = CFNumber::new_f64(f64::NAN);
        // The immutable strings/numbers outlive these calls; each key is a framework-owned constant.
        unsafe {
            image.set_attachment(
                kCVImageBufferTransferFunctionKey,
                &long,
                CVAttachmentMode::ShouldPropagate,
            );
            image.set_attachment(
                kCVImageBufferGammaLevelKey,
                &gamma,
                CVAttachmentMode::ShouldPropagate,
            );
        }
        let observed = observe_image(&image, None);
        assert!(matches!(
            observed.actual_buffer_attachments.transfer_function,
            MetadataValue::Present {
                value: MetadataScalar::String(BoundedString::LengthLimitExceeded {
                    utf16_code_units: 257,
                    ..
                }),
                ..
            }
        ));
        assert!(matches!(
            observed.actual_buffer_attachments.gamma_level,
            MetadataValue::InvalidValue {
                reason: "nonfinite_number",
                ..
            }
        ));
        assert!(!observed.complete());
    }
}
