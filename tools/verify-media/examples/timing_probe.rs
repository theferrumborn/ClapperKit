// Diagnostic comparison of AVFoundation compressed and decoded sample timing.
#[cfg(target_os = "macos")]
fn main() {
    use objc2::{rc::autoreleasepool, runtime::AnyObject};
    use objc2_av_foundation::{
        AVAssetReader, AVAssetReaderTrackOutput, AVMediaTypeVideo, AVURLAsset,
    };
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

    autoreleasepool(|_| {
        let path = std::env::args().nth(1).expect("expected input path");
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path));
        // Local immutable asset and its retained video track outlive both readers.
        let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
        let media_type = unsafe { AVMediaTypeVideo }.expect("video type");
        #[allow(deprecated)]
        let tracks = unsafe { asset.tracksWithMediaType(media_type) };
        let track = tracks.firstObject().expect("video track");
        for decoded in [false, true] {
            let value = NSNumber::numberWithUnsignedInt(kCVPixelFormatType_32BGRA);
            let settings: objc2::rc::Retained<NSDictionary<NSString, AnyObject>> =
                NSDictionary::from_slices(&[&*NSString::from_str("PixelFormatType")], &[&*value]);
            // Nil settings retain encoded data; BGRA settings ask the OS to decode it.
            let output = unsafe {
                AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                    &track,
                    decoded.then_some(&*settings),
                )
            };
            let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&asset) }.unwrap();
            assert!(unsafe { reader.canAddOutput(&output) });
            unsafe { reader.addOutput(&output) };
            assert!(unsafe { reader.startReading() });
            let mut index = 0;
            while let Some(sample) = unsafe { output.copyNextSampleBuffer() } {
                // Values and flags are reported directly without synthesizing missing timing.
                let pts = unsafe { sample.presentation_time_stamp() };
                let duration = unsafe { sample.duration() };
                println!(
                    "decoded={decoded} sample={index} count={} pts={pts:?} duration={duration:?}",
                    unsafe { sample.num_samples() }
                );
                index += 1;
            }
            println!(
                "decoded={decoded} reader_status={:?} error={:?}",
                unsafe { reader.status() },
                unsafe { reader.error() }
            );
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("This diagnostic requires macOS AVFoundation.");
}
