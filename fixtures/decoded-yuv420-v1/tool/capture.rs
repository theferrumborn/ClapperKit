// Independent, narrowly scoped native 420v chart observation; never changes verifier output.
use serde_json::json;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::Path,
};

const WIDTH: usize = 512;
const HEIGHT: usize = 512;
const FRAME_COUNT: usize = 30;
const MAX_STORAGE: usize = 64 * 1024 * 1024;

// Validate dimensions and each independent plane stride before touching the OS pointers.
fn layout(
    format: u32,
    planar: bool,
    planes: usize,
    dims: [(usize, usize); 2],
    strides: [usize; 2],
    size: usize,
) -> Result<[usize; 2], String> {
    if format != u32::from_be_bytes(*b"420v")
        || !planar
        || planes != 2
        || dims != [(WIDTH, HEIGHT), (WIDTH / 2, HEIGHT / 2)]
    {
        return Err("expected 512x512 two-plane video-range 420v".into());
    }
    let mut lengths = [0; 2];
    for i in 0..2 {
        let height = dims[i].1;
        let row = WIDTH; // Interleaved CbCr has two bytes per chroma sample.
        if strides[i] < row || strides[i] > 65536 {
            return Err("invalid plane stride".into());
        }
        lengths[i] = strides[i]
            .checked_mul(height.checked_sub(1).ok_or("zero height")?)
            .and_then(|n| n.checked_add(row))
            .ok_or("plane size overflow")?;
        if lengths[i] > size || lengths[i] > MAX_STORAGE || lengths[i] > isize::MAX as usize {
            return Err("plane exceeds bounded storage".into());
        }
    }
    Ok(lengths)
}

// Copy only visible bytes; preserve byte order and never hash allocator padding.
fn tight_plane(src: &[u8], stride: usize, row: usize, height: usize) -> Result<Vec<u8>, String> {
    let needed = stride
        .checked_mul(height.checked_sub(1).ok_or("zero height")?)
        .and_then(|n| n.checked_add(row))
        .ok_or("plane size overflow")?;
    if row == 0 || stride < row || needed > src.len() {
        return Err("invalid source layout".into());
    }
    let total = row.checked_mul(height).ok_or("output overflow")?;
    if total > MAX_STORAGE {
        return Err("output exceeds budget".into());
    }
    let mut out = Vec::with_capacity(total);
    for y in 0..height {
        out.extend_from_slice(&src[y * stride..y * stride + row]);
    }
    Ok(out)
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // This local offline observer uses the existing synchronous track API.
fn run(input: &Path, output: &Path) -> Result<serde_json::Value, String> {
    use objc2::{rc::autoreleasepool, runtime::AnyObject};
    use objc2_av_foundation::{
        AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVMediaTypeVideo, AVURLAsset,
    };
    use objc2_core_media::{CMFormatDescription, CMTimeFlags};
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferGetDataSize, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
        CVPixelBufferGetWidthOfPlane, CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
    struct Lock<'a>(&'a CVPixelBuffer);
    impl Drop for Lock<'_> {
        fn drop(&mut self) {
            /* The retained buffer remains live while locked. */
            unsafe {
                CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
            }
        }
    }
    autoreleasepool(|_| {
        let path = input.canonicalize().map_err(|e| e.to_string())?;
        let url =
            NSURL::fileURLWithPath(&NSString::from_str(path.to_str().ok_or("non-UTF8 path")?));
        // The URL identifies a local immutable input; retained objects outlive decoding.
        let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
        let media = unsafe { AVMediaTypeVideo }.ok_or("video media type unavailable")?;
        let tracks = unsafe { asset.tracksWithMediaType(media) };
        if tracks.count() != 1 {
            return Err("expected one video track".into());
        }
        let track = tracks.firstObject().ok_or("missing video track")?;
        let descriptions = unsafe { track.formatDescriptions() };
        let desc = descriptions.firstObject().ok_or("missing encoded format")?;
        // AVAssetTrack documents retained elements as CMFormatDescription objects.
        let desc =
            unsafe { &*std::ptr::from_ref::<AnyObject>(&desc).cast::<CMFormatDescription>() };
        if unsafe { desc.media_sub_type() } != u32::from_be_bytes(*b"av01") {
            return Err("expected AV1 track".into());
        }
        let value =
            NSNumber::numberWithUnsignedInt(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        let settings: objc2::rc::Retained<NSDictionary<NSString, AnyObject>> =
            NSDictionary::from_slices(&[&*NSString::from_str("PixelFormatType")], &[&*value]);
        // Only the requested 420v output is accepted; no BGRA fallback.
        let track_output = unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                &track,
                Some(&settings),
            )
        };
        let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&asset) }
            .map_err(|e| format!("reader: {e}"))?;
        unsafe {
            track_output.setAlwaysCopiesSampleData(false);
        }
        if !unsafe { reader.canAddOutput(&track_output) } {
            return Err("420v output rejected".into());
        }
        unsafe {
            reader.addOutput(&track_output);
        }
        if !unsafe { reader.startReading() } {
            return Err(format!("reader start: {:?}", unsafe { reader.error() }));
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        let mut frames = Vec::new();
        while let Some(sample) = unsafe { track_output.copyNextSampleBuffer() } {
            if frames.len() >= FRAME_COUNT || unsafe { sample.num_samples() } == 0 {
                return Err("unexpected sample count".into());
            }
            let t = unsafe { sample.presentation_time_stamp() };
            if !t.flags.contains(CMTimeFlags::Valid)
                || t.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
                || t.timescale <= 0
                || t.epoch != 0
                || i128::from(t.value) * 30 != frames.len() as i128 * i128::from(t.timescale)
            {
                return Err("invalid chart PTS".into());
            }
            let image = unsafe { sample.image_buffer() }.ok_or("missing image")?;
            let format = CVPixelBufferGetPixelFormatType(&image);
            let planar = CVPixelBufferIsPlanar(&image);
            let count = CVPixelBufferGetPlaneCount(&image);
            if format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                || !planar
                || count != 2
                || CVPixelBufferGetWidth(&image) != WIDTH
                || CVPixelBufferGetHeight(&image) != HEIGHT
            {
                return Err("actual buffer is not 512x512 420v".into());
            }
            let dims = [
                (
                    CVPixelBufferGetWidthOfPlane(&image, 0),
                    CVPixelBufferGetHeightOfPlane(&image, 0),
                ),
                (
                    CVPixelBufferGetWidthOfPlane(&image, 1),
                    CVPixelBufferGetHeightOfPlane(&image, 1),
                ),
            ];
            let strides = [
                CVPixelBufferGetBytesPerRowOfPlane(&image, 0),
                CVPixelBufferGetBytesPerRowOfPlane(&image, 1),
            ];
            let lengths = layout(
                format,
                planar,
                count,
                dims,
                strides,
                CVPixelBufferGetDataSize(&image),
            )?;
            let status =
                unsafe { CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) };
            if status != 0 {
                return Err(format!("lock failed: {status}"));
            }
            let _guard = Lock(&image);
            let mut planes = Vec::new();
            for i in 0..2 {
                let base = CVPixelBufferGetBaseAddressOfPlane(&image, i).cast::<u8>();
                if base.is_null() {
                    return Err("null plane address".into());
                }
                // Core Video guarantees the locked plane covers its own reported rows and strides.
                let raw = unsafe { std::slice::from_raw_parts(base, lengths[i]) };
                planes.push(tight_plane(raw, strides[i], WIDTH, dims[i].1)?);
            }
            writer
                .write_all(&planes[0])
                .and_then(|_| writer.write_all(&planes[1]))
                .map_err(|e| e.to_string())?;
            // CMTime is packed; copying values avoids unaligned references in JSON construction.
            let pts_value = t.value;
            let pts_scale = t.timescale;
            frames.push(json!({"index":frames.len(),"pts":{"value":pts_value,"timescale":pts_scale},"actual_format":"420v","planes":[{"width":dims[0].0,"height":dims[0].1,"stride":strides[0],"bytes":planes[0].len(),"blake3":blake3::hash(&planes[0]).to_hex().to_string()},{"width":dims[1].0,"height":dims[1].1,"stride":strides[1],"bytes":planes[1].len(),"blake3":blake3::hash(&planes[1]).to_hex().to_string()}]}));
        }
        if unsafe { reader.status() } != AVAssetReaderStatus::Completed
            || frames.len() != FRAME_COUNT
        {
            return Err(format!(
                "decode incomplete: {:?}, {} frames",
                unsafe { reader.error() },
                frames.len()
            ));
        }
        writer.flush().map_err(|e| e.to_string())?;
        Ok(
            json!({"input":path,"output":output,"width":WIDTH,"height":HEIGHT,"frames":frames,"color_interpretation":"actual 420v plane code values; not an assertion of internal native decoder format"}),
        )
    })
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 {
        eprintln!("usage: observe_yuv420 INPUT.mp4 NEW_OUTPUT.nv12");
        std::process::exit(2);
    }
    #[cfg(target_os = "macos")]
    let result = run(Path::new(&args[1]), Path::new(&args[2]));
    #[cfg(not(target_os = "macos"))]
    let result: Result<serde_json::Value, String> = Err("macOS required".into());
    match result {
        Ok(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap()),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_rows_exclude_padding_and_keep_cbcr_order() {
        let raw = [1, 2, 3, 4, 99, 99, 5, 6, 7, 8, 99, 99];
        assert_eq!(
            tight_plane(&raw, 6, 4, 2).unwrap(),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
    }
    #[test]
    fn rejects_invalid_layouts() {
        let good = [(512, 512), (256, 256)];
        let fmt = u32::from_be_bytes(*b"420v");
        assert!(layout(fmt, true, 2, good, [512, 512], 524288).is_ok());
        assert!(
            layout(
                u32::from_be_bytes(*b"420f"),
                true,
                2,
                good,
                [512, 512],
                524288
            )
            .is_err()
        );
        assert!(layout(fmt, false, 2, good, [512, 512], 524288).is_err());
        assert!(layout(fmt, true, 1, good, [512, 512], 524288).is_err());
        assert!(layout(fmt, true, 2, good, [511, 512], 524288).is_err());
        assert!(layout(fmt, true, 2, good, [usize::MAX, 512], 524288).is_err());
        assert!(tight_plane(&[0; 8], 6, 4, 2).is_err());
    }
}
