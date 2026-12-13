use serde::Serialize;
// Observe decoded color metadata without changing BGRA decoding or pixel bytes.
// Non-macOS builds retain pure collector tests while native verification remains macOS-only.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod color_metadata;
#[path = "../../media_input_identity.rs"]
mod media_input_identity;
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

const MAX_REPORTED_SAMPLES: usize = 1024;
const MAX_FLASH_FRAMES: usize = 128;
const MAX_DUMP_FRAMES: usize = 8;
const MAX_DUMP_PIXELS: usize = 16_777_216;
const MAX_DUMP_FRAME_BYTES: usize = 64 * 1024 * 1024;
const MAX_DUMP_TOTAL_BYTES: usize = 256 * 1024 * 1024;
const MAX_DUMP_ROW_BYTES: usize = 65_536;

#[derive(Debug, Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Options {
    path: PathBuf,
    input_snapshot_dir: Option<PathBuf>,
    max_input_bytes: Option<u64>,
    expected_frames: Option<u64>,
    expected_codec: Option<String>,
    width: Option<usize>,
    height: Option<usize>,
    fps_num: Option<u64>,
    fps_den: u64,
    allow_static: bool,
    sample_frames: BTreeSet<u64>,
    sample_stride: Option<u64>,
    flash_frames: BTreeSet<u64>,
    dump_frames: BTreeSet<u64>,
    dump_dir: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self, String> {
        Self::parse_from(std::env::args().skip(1))
    }
    fn parse_from(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let path = args.next().ok_or("usage: rve-verify-media FILE [--codec h264|hevc|av1] [--expected-frames N] [--width N] [--height N] [--fps-num N --fps-den N] [--allow-static] [--sample-frame N ...] [--sample-stride N] [--dump-frame N ... --dump-dir ABS]")?;
        if path.is_empty() || path.starts_with("--") {
            return Err("a video input path is required before options".into());
        }
        let mut options = Self {
            path: PathBuf::from(path),
            fps_den: 1,
            ..Self::default()
        };
        while let Some(flag) = args.next() {
            if flag == "--allow-static" {
                options.allow_static = true;
                continue;
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                // Keep the historical AV1 assertion for existing callers.
                "--codec" => {
                    options.expected_codec = Some(
                        match value.as_str() {
                            "h264" => "avc1",
                            "hevc" => "hvc1",
                            "av1" => "av01",
                            _ => return Err("expected h264, hevc or av1".into()),
                        }
                        .to_owned(),
                    )
                }
                "--expected-frames" => {
                    options.expected_frames =
                        Some(value.parse().map_err(|_| "invalid frame count")?)
                }
                "--width" => options.width = Some(value.parse().map_err(|_| "invalid width")?),
                "--height" => options.height = Some(value.parse().map_err(|_| "invalid height")?),
                "--fps-num" => {
                    options.fps_num = Some(value.parse().map_err(|_| "invalid FPS numerator")?)
                }
                "--fps-den" => {
                    options.fps_den = value.parse().map_err(|_| "invalid FPS denominator")?
                }
                "--sample-frame" => {
                    options
                        .sample_frames
                        .insert(value.parse().map_err(|_| "invalid selected frame")?);
                    if options.sample_frames.len() > MAX_REPORTED_SAMPLES {
                        return Err("selected frame summaries exceed1024 limit".into());
                    }
                }
                "--sample-stride" => {
                    let stride = value.parse().map_err(|_| "invalid sample stride")?;
                    if stride == 0 {
                        return Err("sample stride must be positive".into());
                    }
                    options.sample_stride = Some(stride);
                }
                "--flash-frame" => {
                    options
                        .flash_frames
                        .insert(value.parse().map_err(|_| "invalid flash frame")?);
                    if options.flash_frames.len() > MAX_FLASH_FRAMES {
                        return Err("flash schedule exceeds128 frames".into());
                    }
                }
                "--dump-frame" => {
                    options
                        .dump_frames
                        .insert(value.parse().map_err(|_| "invalid dump frame")?);
                    if options.dump_frames.len() > MAX_DUMP_FRAMES {
                        return Err("selected dump frames exceed8 limit".into());
                    }
                }
                "--input-snapshot-dir" => {
                    if options.input_snapshot_dir.is_some() {
                        return Err("duplicate --input-snapshot-dir".into());
                    }
                    let directory = PathBuf::from(value);
                    if !directory.is_absolute() {
                        return Err("--input-snapshot-dir must be absolute and fresh".into());
                    }
                    options.input_snapshot_dir = Some(directory);
                }
                "--max-input-bytes" => {
                    if options.max_input_bytes.is_some() {
                        return Err("duplicate --max-input-bytes".into());
                    }
                    let bytes = value.parse().map_err(|_| "invalid input byte budget")?;
                    if bytes == 0 {
                        return Err("input byte budget must be positive".into());
                    }
                    options.max_input_bytes = Some(bytes);
                }
                "--dump-dir" => {
                    if options.dump_dir.is_some() {
                        return Err("--dump-dir may be specified only once".into());
                    }
                    let path = PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err("--dump-dir requires an absolute fresh directory path".into());
                    }
                    options.dump_dir = Some(path);
                }
                _ => return Err(format!("unknown option {flag}")),
            }
        }
        if options.input_snapshot_dir.is_some() != options.max_input_bytes.is_some() {
            return Err(
                "--input-snapshot-dir and --max-input-bytes must be supplied together".into(),
            );
        }
        if options.fps_den == 0 || options.fps_num == Some(0) {
            return Err("FPS components must be positive".into());
        }
        if !options.flash_frames.is_empty() {
            let count = options
                .expected_frames
                .ok_or("--flash-frame requires --expected-frames")?;
            if count == 0
                || options.fps_num.is_none()
                || options.flash_frames.iter().any(|frame| *frame >= count)
            {
                return Err("flash schedule requires expected FPS and in-range frames".into());
            }
        }
        if options
            .expected_frames
            .is_some_and(|count| options.sample_frames.iter().any(|frame| *frame >= count))
        {
            return Err("selected frame is outside the expected frame count".into());
        }
        if options.dump_frames.is_empty() != options.dump_dir.is_none() {
            return Err("--dump-frame and --dump-dir must be supplied together".into());
        }
        if options
            .expected_frames
            .is_some_and(|count| options.dump_frames.iter().any(|frame| *frame >= count))
        {
            return Err("selected dump frame is outside the expected frame count".into());
        }
        Ok(options)
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Timestamp {
    value: i64,
    timescale: i32,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Timestamp {
    fn compare(self, other: Self) -> std::cmp::Ordering {
        // i64 multiplied by positive i32 fits i128 without rounding long timestamps.
        (i128::from(self.value) * i128::from(other.timescale))
            .cmp(&(i128::from(other.value) * i128::from(self.timescale)))
    }
    fn matches_frame(self, frame: u64, numerator: u64, denominator: u64) -> bool {
        // Checked cross-products reject counter ranges that exceed the verifier's arithmetic.
        let left = i128::from(self.value).checked_mul(i128::from(numerator));
        let right = i128::from(frame)
            .checked_mul(i128::from(denominator))
            .and_then(|v| v.checked_mul(i128::from(self.timescale)));
        left.is_some() && left == right
    }
}

#[derive(Clone, Debug, Serialize)]
struct FrameSample {
    frame: u64,
    pts: Timestamp,
    duration: Option<Timestamp>,
    width: usize,
    height: usize,
    bgra_blake3: String,
    mean_rec709_luma_code: f64,
    luma_min: f64,
    luma_max: f64,
    center_bgra: [u8; 4],
    decoded_color_signature_id: Option<u8>,
    decoded_color_signature_unrepresented_reason: Option<&'static str>,
}

#[derive(Serialize)]
struct Report {
    verifier: &'static str,
    decoder: &'static str,
    input: PathBuf,
    input_identity_scope: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_snapshot: Option<serde_json::Value>,
    codec_fourcc: String,
    decoded_pixel_format: &'static str,
    width: usize,
    height: usize,
    frames: u64,
    first_pts: Timestamp,
    last_pts: Timestamp,
    container_duration: Option<Timestamp>,
    all_pts_strictly_increasing: bool,
    all_expected_pts_exact: Option<bool>,
    decoded_sample_duration_valid_count: u64,
    decoded_sample_duration_invalid_count: u64,
    all_decoded_sample_durations_valid: bool,
    all_decoded_sample_durations_exact: Option<bool>,
    decoded_pixels_blake3: String,
    has_nonblack_pixels: bool,
    has_varying_frames: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    center_schedule: Option<CenterScheduleReport>,
    samples: Vec<FrameSample>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dumps: Vec<FrameDump>,
    color_metadata: color_metadata::ColorMetadataReport,
}

#[derive(Serialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct CenterScheduleReport {
    checked_frames: u64,
    flash_frames: Vec<u64>,
    matched_flashes: u64,
    white_min: u8,
    black_max: u8,
    alpha_min: u8,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct CenterSchedule<'a> {
    expected: &'a BTreeSet<u64>,
    checked: u64,
    matched: u64,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl<'a> CenterSchedule<'a> {
    fn new(expected: &'a BTreeSet<u64>) -> Self {
        Self {
            expected,
            checked: 0,
            matched: 0,
        }
    }
    fn record(&mut self, frame: u64, pixel: [u8; 4]) -> Result<(), String> {
        if frame != self.checked {
            return Err("center schedule frames are not contiguous".into());
        }
        let white = self.expected.contains(&frame);
        if pixel[3] < 240
            || (white && pixel[..3].iter().any(|v| *v < 240))
            || (!white && pixel[..3].iter().any(|v| *v > 16))
        {
            return Err(format!(
                "decoded center flash state differs at frame{frame}"
            ));
        }
        if white {
            self.matched += 1;
        }
        self.checked = self
            .checked
            .checked_add(1)
            .ok_or("center frame count overflow")?;
        Ok(())
    }
    fn finish(self, frames: u64) -> Result<CenterScheduleReport, String> {
        if self.checked != frames || self.matched != self.expected.len() as u64 {
            return Err("center schedule did not cover all frames or flashes".into());
        }
        Ok(CenterScheduleReport {
            checked_frames: self.checked,
            flash_frames: self.expected.iter().copied().collect(),
            matched_flashes: self.matched,
            white_min: 240,
            black_max: 16,
            alpha_min: 240,
        })
    }
}

#[derive(Debug, Serialize)]
struct FrameDump {
    frame: u64,
    width: usize,
    height: usize,
    bytes: usize,
    rgba8_blake3: String,
    path: PathBuf,
    channel_contract: &'static str,
    alpha_min: u8,
    alpha_max: u8,
    all_alpha_opaque: bool,
}

#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct DumpLayout {
    width: usize,
    height: usize,
    row_bytes: usize,
    frame_bytes: usize,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl DumpLayout {
    fn checked(width: usize, height: usize, count: usize) -> Result<Self, String> {
        let pixels = width
            .checked_mul(height)
            .ok_or("dump pixel count overflow")?;
        let row_bytes = width.checked_mul(4).ok_or("dump row size overflow")?;
        let frame_bytes = pixels
            .checked_mul(4)
            .ok_or("dump frame byte count overflow")?;
        let total_bytes = frame_bytes
            .checked_mul(count)
            .ok_or("dump total byte count overflow")?;
        if width == 0
            || height == 0
            || count == 0
            || count > MAX_DUMP_FRAMES
            || pixels > MAX_DUMP_PIXELS
            || row_bytes > MAX_DUMP_ROW_BYTES
            || frame_bytes > MAX_DUMP_FRAME_BYTES
            || total_bytes > MAX_DUMP_TOTAL_BYTES
        {
            return Err(
                "dump dimensions/count exceed pixel,64KiB-row,64MiB-frame or256MiB-total bounds"
                    .into(),
            );
        }
        Ok(Self {
            width,
            height,
            row_bytes,
            frame_bytes,
        })
    }
}

// This permutation copies decoded channel codes, including hidden RGB and partial alpha.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bgra_to_rgba_row(source: &[u8], output: &mut [u8]) -> Result<(), String> {
    if output.is_empty()
        || output.len() > MAX_DUMP_ROW_BYTES
        || !output.len().is_multiple_of(4)
        || source.len() < output.len()
    {
        return Err("invalid BGRA dump row length".into());
    }
    for (source, destination) in source[..output.len()]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(output.as_chunks_mut::<4>().0.iter_mut())
    {
        *destination = [source[2], source[1], source[0], source[3]];
    }
    Ok(())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct DumpWriter {
    path: PathBuf,
    writer: Option<BufWriter<File>>,
    layout: DumpLayout,
    frame: u64,
    row: Vec<u8>,
    rows: usize,
    hash: blake3::Hasher,
    alpha_min: u8,
    alpha_max: u8,
    complete: bool,
}

impl Drop for DumpWriter {
    fn drop(&mut self) {
        // Only a successful create_new installs this guard; a collision is never removed.
        drop(self.writer.take());
        if !self.complete {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl DumpWriter {
    fn new(directory: &Path, frame: u64, layout: DumpLayout) -> Result<Self, String> {
        let path = directory.join(format!("frame-{frame:020}.rgba8"));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("create exclusive frame dump {}: {error}", path.display()))?;
        Ok(Self {
            path,
            writer: Some(BufWriter::with_capacity(8192, file)),
            layout,
            frame,
            row: vec![0; layout.row_bytes],
            rows: 0,
            hash: blake3::Hasher::new(),
            alpha_min: 255,
            alpha_max: 0,
            complete: false,
        })
    }

    fn write_row(&mut self, source: &[u8]) -> Result<(), String> {
        if self.rows >= self.layout.height {
            return Err("too many rows for frame dump".into());
        }
        bgra_to_rgba_row(source, &mut self.row)?;
        self.writer
            .as_mut()
            .expect("live dump writer")
            .write_all(&self.row)
            .map_err(|error| format!("write frame dump {}: {error}", self.path.display()))?;
        self.hash.update(&self.row);
        for alpha in self.row.iter().skip(3).step_by(4) {
            self.alpha_min = self.alpha_min.min(*alpha);
            self.alpha_max = self.alpha_max.max(*alpha);
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<FrameDump, String> {
        if self.rows != self.layout.height {
            return Err("incomplete frame dump rows".into());
        }
        let writer = self.writer.as_mut().expect("live dump writer");
        writer
            .flush()
            .map_err(|error| format!("flush frame dump {}: {error}", self.path.display()))?;
        writer
            .get_ref()
            .sync_all()
            .map_err(|error| format!("sync frame dump {}: {error}", self.path.display()))?;
        let bytes = writer
            .get_ref()
            .metadata()
            .map_err(|error| format!("stat frame dump: {error}"))?
            .len();
        if bytes != self.layout.frame_bytes as u64 {
            return Err("frame dump byte length differs from admitted dimensions".into());
        }
        drop(self.writer.take());
        self.complete = true;
        Ok(FrameDump {
            frame: self.frame,
            width: self.layout.width,
            height: self.layout.height,
            bytes: self.layout.frame_bytes,
            rgba8_blake3: self.hash.finalize().to_hex().to_string(),
            path: self.path.clone(),
            channel_contract: "RGBA8_CHANNEL_CODES: R=decoded_BGRA[2], G=[1], B=[0], A=[3]; tightly packed rows; no transfer or alpha arithmetic",
            alpha_min: self.alpha_min,
            alpha_max: self.alpha_max,
            all_alpha_opaque: self.alpha_min == 255,
        })
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct DumpSession {
    directory: Option<PathBuf>,
    requested: BTreeSet<u64>,
    expected_width: Option<usize>,
    expected_height: Option<usize>,
    layout: Option<DumpLayout>,
    directory_created: bool,
    completed: Vec<FrameDump>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl DumpSession {
    fn new(options: &Options) -> Self {
        Self {
            directory: options.dump_dir.clone(),
            requested: options.dump_frames.clone(),
            expected_width: options.width,
            expected_height: options.height,
            layout: None,
            directory_created: false,
            completed: Vec::new(),
        }
    }

    fn admit_dimensions(&mut self, width: usize, height: usize) -> Result<(), String> {
        if self.requested.is_empty() {
            return Ok(());
        }
        if self
            .expected_width
            .is_some_and(|expected| expected != width)
            || self
                .expected_height
                .is_some_and(|expected| expected != height)
        {
            return Err("decoded dump dimensions differ from requested expectations".into());
        }
        let layout = DumpLayout::checked(width, height, self.requested.len())?;
        if self
            .layout
            .is_some_and(|previous| previous.width != width || previous.height != height)
        {
            return Err("decoded dimensions changed before frame dump".into());
        }
        self.layout = Some(layout);
        Ok(())
    }

    fn begin(&mut self, frame: u64) -> Result<Option<DumpWriter>, String> {
        if !self.requested.contains(&frame) {
            return Ok(None);
        }
        let layout = self.layout.ok_or("dump dimensions were not admitted")?;
        let directory = self.directory.as_ref().ok_or("dump directory missing")?;
        if !self.directory_created {
            // No recursive creation or existing-directory reuse can overwrite unrelated output.
            std::fs::create_dir(directory).map_err(|error| {
                format!(
                    "create fresh dump directory {}: {error}",
                    directory.display()
                )
            })?;
            self.directory_created = true;
        }
        DumpWriter::new(directory, frame, layout).map(Some)
    }

    fn finish(self, frames: u64) -> Result<Vec<FrameDump>, String> {
        if self.requested.iter().any(|frame| *frame >= frames)
            || self.completed.len() != self.requested.len()
        {
            return Err("a requested dump frame did not exist in the decoded video".into());
        }
        Ok(self.completed)
    }
}

#[derive(Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct DurationCheck {
    valid: u64,
    invalid: u64,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl DurationCheck {
    fn record(
        &mut self,
        duration: Option<Timestamp>,
        numerator: Option<u64>,
        denominator: u64,
    ) -> Result<(), String> {
        // An invalid OS duration remains unknown; it is never replaced with the requested FPS.
        if let Some(duration) = duration {
            if numerator.is_some_and(|numerator| !duration.matches_frame(1, numerator, denominator))
            {
                return Err(
                    "decoded sample duration differs from expected rational frame duration".into(),
                );
            }
            self.valid = self
                .valid
                .checked_add(1)
                .ok_or("valid duration counter overflow")?;
        } else {
            self.invalid = self
                .invalid
                .checked_add(1)
                .ok_or("invalid duration counter overflow")?;
        }
        Ok(())
    }

    fn all_exact(&self, expected_fps_supplied: bool) -> Option<bool> {
        // None explicitly means exact duration was not proven for every decoded sample.
        (expected_fps_supplied && self.valid > 0 && self.invalid == 0).then_some(true)
    }
}

#[cfg(target_os = "macos")]
mod apple {
    use super::*;
    use objc2::{rc::autoreleasepool, runtime::AnyObject};
    use objc2_av_foundation::{
        AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVMediaTypeVideo, AVURLAsset,
    };
    use objc2_core_media::{CMFormatDescription, CMTimeFlags};
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
        CVPixelBufferGetDataSize, CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType,
        CVPixelBufferGetWidth, CVPixelBufferIsPlanar, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
    use std::collections::{BTreeMap, VecDeque};

    struct PixelLock<'a>(&'a CVPixelBuffer);
    impl Drop for PixelLock<'_> {
        fn drop(&mut self) {
            // This buffer was successfully locked read-only and outlives its guard.
            unsafe {
                CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
            }
        }
    }

    fn frame(
        output: &AVAssetReaderTrackOutput,
        index: u64,
        all_pixels: &mut blake3::Hasher,
        dumps: &mut DumpSession,
        colors: &mut color_metadata::ColorMetadataCollector,
    ) -> Result<Option<FrameSample>, String> {
        autoreleasepool(|_| {
            // The started reader owns this output and all calls remain on one thread.
            let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                return Ok(None);
            };
            // The requested uncompressed video output must contain a real frame.
            if unsafe { sample.num_samples() } == 0 {
                return Err("unexpected marker-only video sample".into());
            }
            // The retained sample remains alive throughout timestamp/image inspection.
            let time = unsafe { sample.presentation_time_stamp() };
            if !time.flags.contains(CMTimeFlags::Valid)
                || time.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
                || time.timescale <= 0
                || time.epoch != 0
            {
                return Err("invalid/nonfinite/nonzero-epoch presentation timestamp".into());
            }
            let pts = Timestamp {
                value: time.value,
                timescale: time.timescale,
            };
            // CoreMedia may return an invalid duration even when presentation time is valid.
            let sample_duration = unsafe { sample.duration() };
            let duration = (sample_duration.flags.contains(CMTimeFlags::Valid)
                && !sample_duration
                    .flags
                    .intersects(CMTimeFlags::ImpliedValueFlagsMask)
                && sample_duration.timescale > 0
                && sample_duration.value >= 0
                && sample_duration.epoch == 0)
                .then_some(Timestamp {
                    value: sample_duration.value,
                    timescale: sample_duration.timescale,
                });
            // AVAssetReader explicit BGRA output guarantees an uncompressed image buffer.
            let image =
                unsafe { sample.image_buffer() }.ok_or("decoded sample has no image buffer")?;
            // The retained CVImageBuffer is a CVPixelBuffer returned for decoded video.
            let (width, height, stride, size, format, planar) = (
                CVPixelBufferGetWidth(&image),
                CVPixelBufferGetHeight(&image),
                CVPixelBufferGetBytesPerRow(&image),
                CVPixelBufferGetDataSize(&image),
                CVPixelBufferGetPixelFormatType(&image),
                CVPixelBufferIsPlanar(&image),
            );
            let row_length = width.checked_mul(4).ok_or("row size overflow")?;
            let storage = stride
                .checked_mul(height)
                .ok_or("pixel storage size overflow")?;
            if width == 0
                || height == 0
                || planar
                || format != kCVPixelFormatType_32BGRA
                || row_length > stride
                || storage > size
                || storage > isize::MAX as usize
            {
                return Err("invalid decoded BGRA storage layout".into());
            }
            // Every actual decoded buffer is observed before selection, pixel access and pool teardown.
            // Metadata collection never changes decoder settings, channel bytes, hashing or dump order.
            let decoded_color_signature_id =
                colors.record(index, color_metadata::apple::observe(&sample, &image))?;
            // Actual first-frame dimensions admit every requested dump before any output allocation.
            dumps.admit_dimensions(width, height)?;
            // Locking establishes CPU accessibility; RAII unlocks on all subsequent exits.
            let status =
                unsafe { CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags::ReadOnly) };
            if status != 0 {
                return Err(format!("CVPixelBuffer lock failed: {status}"));
            }
            let _lock = PixelLock(&image);
            // The checked framework dimensions bound every subsequent borrowed row.
            let base = CVPixelBufferGetBaseAddress(&image).cast::<u8>();
            if base.is_null() {
                return Err("decoded pixel address is null".into());
            }
            let mut dump = dumps.begin(index)?;
            let mut hash = blake3::Hasher::new();
            let (mut luma_total, mut luma_min, mut luma_max) = (0.0, 255.0_f64, 0.0_f64);
            let mut center_bgra = [0; 4];
            for y in 0..height {
                // Every row lies within locked storage; allocator padding is excluded.
                let row = unsafe { std::slice::from_raw_parts(base.add(y * stride), row_length) };
                if let Some(dump) = &mut dump {
                    dump.write_row(row)?;
                }
                hash.update(row);
                all_pixels.update(row);
                for pixel in row.as_chunks::<4>().0 {
                    let luma = 0.0722 * f64::from(pixel[0])
                        + 0.7152 * f64::from(pixel[1])
                        + 0.2126 * f64::from(pixel[2]);
                    luma_total += luma;
                    luma_min = luma_min.min(luma);
                    luma_max = luma_max.max(luma);
                }
                if y == height / 2 {
                    center_bgra.copy_from_slice(&row[width / 2 * 4..width / 2 * 4 + 4]);
                }
            }
            if let Some(dump) = dump {
                dumps.completed.push(dump.finish()?);
            }
            Ok(Some(FrameSample {
                frame: index,
                pts,
                duration,
                width,
                height,
                bgra_blake3: hash.finalize().to_hex().to_string(),
                mean_rec709_luma_code: luma_total / (width * height) as f64,
                luma_min,
                luma_max,
                center_bgra,
                decoded_color_signature_id,
                decoded_color_signature_unrepresented_reason: decoded_color_signature_id
                    .is_none()
                    .then_some("signature_capacity_exceeded"),
            }))
        })
    }

    #[allow(deprecated)]
    pub fn verify(options: Options) -> Result<Report, String> {
        autoreleasepool(|_| {
            let source_path = options
                .path
                .canonicalize()
                .map_err(|e| format!("input path: {e}"))?;
            // AVFoundation decodes the private capture when the caller requests bound evidence.
            let snapshot = match (&options.input_snapshot_dir, options.max_input_bytes) {
                (Some(directory), Some(max)) => Some(media_input_identity::InputSnapshot::capture(
                    &options.path,
                    directory,
                    max,
                )?),
                _ => None,
            };
            let path = snapshot
                .as_ref()
                .map_or(source_path.as_path(), |capture| capture.path.as_path());
            let url = NSURL::fileURLWithPath(&NSString::from_str(
                path.to_str().ok_or("path must be UTF-8")?,
            ));
            // This is a local file asset; legacy mode does not capture or bind its bytes.
            let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
            // The framework owns this constant for the process lifetime.
            let media_type = unsafe { AVMediaTypeVideo }.ok_or("AVMediaTypeVideo unavailable")?;
            // Synchronous loading is deprecated but supported for this CLI-only audit path.
            let tracks = unsafe { asset.tracksWithMediaType(media_type) };
            if tracks.count() != 1 {
                return Err(format!("expected one video track, got {}", tracks.count()));
            }
            let track = tracks.firstObject().ok_or("missing video track")?;
            // Apple documents these erased NSArray elements as CMFormatDescription objects.
            let descriptions = unsafe { track.formatDescriptions() };
            let description = descriptions
                .firstObject()
                .ok_or("missing encoded format description")?;
            // The retained, documented CF format type stays alive throughout inspection.
            let format = unsafe {
                &*std::ptr::from_ref::<AnyObject>(&description).cast::<CMFormatDescription>()
            };
            // The CF format object is valid and immutable for this asset.
            let subtype = unsafe { format.media_sub_type() };
            let codec = String::from_utf8(subtype.to_be_bytes().to_vec())
                .map_err(|_| "invalid codec fourcc")?;
            let expected = options.expected_codec.as_deref().unwrap_or("av01");
            if codec != expected {
                return Err(format!("expected {expected}, encoded codec is {codec}"));
            }
            let track_description_count = descriptions.count();
            let mut track_metadata = Vec::with_capacity(
                track_description_count.min(color_metadata::TRACK_DESCRIPTION_LIMIT),
            );
            for index in 0..track_description_count.min(color_metadata::TRACK_DESCRIPTION_LIMIT) {
                let description = descriptions.objectAtIndex(index);
                // AVAssetTrack documents all these immutable retained array elements as CMFormatDescription.
                let format = unsafe {
                    &*std::ptr::from_ref::<AnyObject>(&description).cast::<CMFormatDescription>()
                };
                track_metadata.push(color_metadata::IndexedFormatDescription {
                    index,
                    observation: color_metadata::apple::format(format),
                });
            }
            let value = NSNumber::numberWithUnsignedInt(kCVPixelFormatType_32BGRA);
            let settings: objc2::rc::Retained<NSDictionary<NSString, AnyObject>> =
                NSDictionary::from_slices(&[&*NSString::from_str("PixelFormatType")], &[&*value]);
            // This documented key maps to a NSNumber identifying uncompressed BGRA output.
            let output = unsafe {
                AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                    &track,
                    Some(&settings),
                )
            };
            // The reader uses the exact immutable asset from which the track originated.
            let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&asset) }
                .map_err(|e| format!("create AVAssetReader: {e}"))?;
            // Read-only pixel access permits the framework to avoid an extra copy.
            unsafe {
                output.setAlwaysCopiesSampleData(false);
            }
            // All configuration precedes reading and this output is added only once.
            if !unsafe { reader.canAddOutput(&output) } {
                return Err("reader rejects BGRA output".into());
            }
            // Both retained objects stay alive throughout the complete synchronous decode.
            unsafe {
                reader.addOutput(&output);
            }
            // The output is fully configured and belongs to this reader.
            if !unsafe { reader.startReading() } {
                return Err(format!("reader start failed: {:?}", unsafe {
                    reader.error()
                }));
            }
            let mut count = 0_u64;
            let mut first: Option<FrameSample> = None;
            let mut previous: Option<Timestamp> = None;
            let mut recent = VecDeque::with_capacity(3);
            let mut samples = BTreeMap::new();
            let mut all_pixels = blake3::Hasher::new();
            let (mut nonblack, mut varying) = (false, false);
            let mut durations = DurationCheck::default();
            let mut dumps = DumpSession::new(&options);
            let mut colors = color_metadata::ColorMetadataCollector::default();
            let mut center_schedule = (!options.flash_frames.is_empty())
                .then(|| CenterSchedule::new(&options.flash_frames));
            while let Some(decoded) =
                frame(&output, count, &mut all_pixels, &mut dumps, &mut colors)?
            {
                durations
                    .record(decoded.duration, options.fps_num, options.fps_den)
                    .map_err(|error| format!("frame {count}: {error}"))?;
                if let Some(previous) = previous
                    && decoded.pts.compare(previous) != std::cmp::Ordering::Greater
                {
                    return Err(format!("nonincreasing PTS at frame {count}"));
                }
                if let Some(numerator) = options.fps_num
                    && !decoded.pts.matches_frame(count, numerator, options.fps_den)
                {
                    return Err(format!(
                        "frame {count} PTS differs from expected rational timestamp"
                    ));
                }
                if options.width.is_some_and(|v| v != decoded.width)
                    || options.height.is_some_and(|v| v != decoded.height)
                {
                    return Err(format!(
                        "unexpected dimensions at frame {count}: {}x{}",
                        decoded.width, decoded.height
                    ));
                }
                if let Some(initial) = &first {
                    if initial.width != decoded.width || initial.height != decoded.height {
                        return Err("dimensions changed during track".into());
                    }
                    varying |= initial.bgra_blake3 != decoded.bgra_blake3;
                } else {
                    first = Some(decoded.clone());
                }
                nonblack |= decoded.luma_max > 1.0;
                if let Some(schedule) = &mut center_schedule {
                    // Check each actual decoded center without retaining a duration-sized frame list.
                    schedule.record(count, decoded.center_bgra)?;
                }
                previous = Some(decoded.pts);
                // Explicit/stride summaries remain capped; every frame still undergoes full decoding.
                if count < 3
                    || options.sample_frames.contains(&count)
                    || options
                        .sample_stride
                        .is_some_and(|stride| count.is_multiple_of(stride))
                {
                    if samples.len() == MAX_REPORTED_SAMPLES {
                        return Err(
                            "reported frame summaries exceed1024 limit; increase --sample-stride"
                                .into(),
                        );
                    }
                    samples.insert(count, decoded.clone());
                }
                if count >= 3 {
                    if recent.len() == 3 {
                        recent.pop_front();
                    }
                    recent.push_back(decoded);
                }
                count = count
                    .checked_add(1)
                    .ok_or("decoded frame counter overflow")?;
            }
            // Nil sample output also signals errors; only Completed proves clean EOF.
            if unsafe { reader.status() } != AVAssetReaderStatus::Completed {
                return Err(format!("decoder failed before EOF: {:?}", unsafe {
                    reader.error()
                }));
            }
            let first = first.ok_or("video decoded zero frames")?;
            if options.expected_frames.is_some_and(|v| v != count) {
                return Err(format!(
                    "expected {:?} frames, decoded {count}",
                    options.expected_frames
                ));
            }
            if !nonblack {
                return Err("all decoded pixels are black".into());
            }
            if count > 1 && !options.allow_static && !varying {
                return Err(
                    "frames never change; --allow-static is required for intentional still videos"
                        .into(),
                );
            }
            if options.sample_frames.iter().any(|frame| *frame >= count) {
                return Err("a requested sample frame did not exist in the decoded video".into());
            }
            for summary in recent {
                samples.insert(summary.frame, summary);
            }
            if samples.len() > MAX_REPORTED_SAMPLES {
                return Err(
                    "reported frame summaries exceed1024 limit including default first/last frames"
                        .into(),
                );
            }
            // Container duration is real OS metadata and is distinct from decoded sample durations.
            let time = unsafe { asset.duration() };
            let container_duration = (time.flags.contains(CMTimeFlags::Valid)
                && !time.flags.intersects(CMTimeFlags::ImpliedValueFlagsMask)
                && time.timescale > 0
                && time.value >= 0
                && time.epoch == 0)
                .then_some(Timestamp {
                    value: time.value,
                    timescale: time.timescale,
                });
            let dumps = dumps.finish(count)?;
            let center_schedule = center_schedule
                .map(|schedule| schedule.finish(count))
                .transpose()?;
            if let Some(capture) = &snapshot {
                capture.validate_after_decode()?;
            }
            let input_snapshot = snapshot.as_ref().map(|capture| serde_json::json!({
                "mode":"private-snapshot-v1", "blake3":capture.identity.blake3, "bytes":capture.identity.bytes,
                "file_admission_scope":media_input_identity::ADMISSION_SCOPE,
                "limitations":"byte identity is not report authentication or protection against same-privilege staging tampering"
            }));
            Ok(Report {
                verifier: env!("CARGO_PKG_VERSION"),
                decoder: "macOS AVFoundation AVAssetReader / CoreMedia / CoreVideo",
                input: source_path,
                input_identity_scope: if input_snapshot.is_some() {
                    "private-snapshot-v1"
                } else {
                    "legacy-unbound-path"
                },
                input_snapshot,
                codec_fourcc: codec,
                decoded_pixel_format: "32BGRA",
                width: first.width,
                height: first.height,
                frames: count,
                first_pts: first.pts,
                last_pts: previous.ok_or("missing final PTS")?,
                container_duration,
                all_pts_strictly_increasing: true,
                all_expected_pts_exact: options.fps_num.map(|_| true),
                decoded_sample_duration_valid_count: durations.valid,
                decoded_sample_duration_invalid_count: durations.invalid,
                all_decoded_sample_durations_valid: durations.invalid == 0,
                all_decoded_sample_durations_exact: durations.all_exact(options.fps_num.is_some()),
                decoded_pixels_blake3: all_pixels.finalize().to_hex().to_string(),
                has_nonblack_pixels: nonblack,
                has_varying_frames: varying,
                center_schedule,
                samples: samples.into_values().collect(),
                dumps,
                color_metadata: color_metadata::ColorMetadataReport::new(
                    track_description_count,
                    track_metadata,
                    colors,
                ),
            })
        })
    }
}

fn run() -> Result<Report, String> {
    let options = Options::parse()?;
    #[cfg(target_os = "macos")]
    {
        apple::verify(options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = options;
        Err("independent OS decoder verification currently supports only macOS".into())
    }
}

fn main() {
    // Failures are machine-readable and always return a failing process status.
    match run() {
        Ok(report) => println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serializable report")
        ),
        Err(error) => {
            eprintln!("{}", serde_json::json!({"error": error}));
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DumpLayout, DumpSession, DumpWriter, DurationCheck, Options, Timestamp, bgra_to_rgba_row,
    };
    use std::{
        fs::File,
        io::{BufWriter, Write},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            // Tests stay on the same SSD workspace as their standalone tool manifest.
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
            std::fs::create_dir_all(&root).unwrap();
            let path = root.join(format!(
                "verify-media-dump-test-{}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            // This guard owns only the uniquely created test directory and its fixtures.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dump_options(directory: PathBuf, frames: impl IntoIterator<Item = u64>) -> Options {
        Options {
            path: PathBuf::from("unused.mp4"),
            dump_dir: Some(directory),
            dump_frames: frames.into_iter().collect(),
            fps_den: 1,
            ..Options::default()
        }
    }

    #[test]
    fn dump_cli_requires_paired_absolute_output_and_bounded_existing_frame_indices() {
        let parse =
            |args: &[&str]| Options::parse_from(args.iter().map(|value| (*value).to_owned()));
        assert!(Options::parse_from(Vec::<String>::new().into_iter()).is_err());
        assert!(parse(&["--dump-frame", "0", "--dump-dir", "/unused"]).is_err());
        assert!(parse(&["movie.mp4", "--dump-frame", "0"]).is_err());
        assert!(parse(&["movie.mp4", "--dump-dir", "/unused"]).is_err());
        assert!(parse(&["movie.mp4", "--dump-frame", "0", "--dump-dir", "relative"]).is_err());
        assert!(parse(&["movie.mp4", "--dump-frame", "-1", "--dump-dir", "/unused"]).is_err());
        assert!(
            parse(&[
                "movie.mp4",
                "--dump-frame",
                "0",
                "--dump-dir",
                "/unused",
                "--dump-dir",
                "/other"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "movie.mp4",
                "--expected-frames",
                "3",
                "--dump-frame",
                "3",
                "--dump-dir",
                "/unused"
            ])
            .is_err()
        );
        let options = parse(&[
            "movie.mp4",
            "--dump-frame",
            "2",
            "--dump-frame",
            "2",
            "--dump-frame",
            "0",
            "--dump-dir",
            "/unused",
        ])
        .unwrap();
        assert_eq!(
            options.dump_frames.into_iter().collect::<Vec<_>>(),
            vec![0, 2]
        );
        let mut args = vec![
            "movie.mp4".to_owned(),
            "--dump-dir".to_owned(),
            "/unused".to_owned(),
        ];
        for frame in 0..9 {
            args.extend(["--dump-frame".to_owned(), frame.to_string()]);
        }
        assert!(Options::parse_from(args.clone().into_iter()).is_err());
        args.truncate(args.len() - 2);
        assert_eq!(
            Options::parse_from(args.into_iter())
                .unwrap()
                .dump_frames
                .len(),
            8
        );
    }

    #[test]
    fn dump_budget_uses_actual_pixels_rows_and_entire_requested_count_before_creating_output() {
        let layout = DumpLayout::checked(4096, 4096, 4).unwrap();
        assert_eq!((layout.row_bytes, layout.frame_bytes), (16_384, 67_108_864));
        assert!(DumpLayout::checked(4096, 4096, 5).is_err());
        assert_eq!(DumpLayout::checked(16_384, 1, 8).unwrap().row_bytes, 65_536);
        for (width, height, count) in [
            (0, 1, 1),
            (1, 0, 1),
            (1, 1, 0),
            (1, 1, 9),
            (16_385, 1, 1),
            (4096, 4097, 1),
            (usize::MAX, 2, 1),
            (1, usize::MAX, 8),
        ] {
            assert!(
                DumpLayout::checked(width, height, count).is_err(),
                "{width}x{height}, count={count}"
            );
        }
        let scratch = Scratch::new();
        let output = scratch.0.join("reject-before-create");
        let mut session = DumpSession::new(&dump_options(output.clone(), [0, 1, 2, 3, 4]));
        assert!(session.admit_dimensions(4096, 4096).is_err());
        assert!(session.begin(0).is_err());
        assert!(!output.exists());
        let mut options = dump_options(output.clone(), [0]);
        options.width = Some(3);
        let mut session = DumpSession::new(&options);
        assert!(session.admit_dimensions(2, 2).is_err());
        assert!(!output.exists());
    }

    #[test]
    fn literal_padded_bgra_rows_write_exact_rgba_bytes_and_hash_without_alpha_arithmetic() {
        let scratch = Scratch::new();
        let directory = scratch.0.join("frames");
        let mut session = DumpSession::new(&dump_options(directory.clone(), [7]));
        session.admit_dimensions(2, 2).unwrap();
        let mut writer = session.begin(7).unwrap().unwrap();
        let source = [
            [3, 2, 1, 0, 30, 20, 10, 128, 200, 201, 202, 203],
            [60, 50, 40, 255, 90, 80, 70, 1, 210, 211, 212, 213],
        ];
        for row in source {
            writer.write_row(&row).unwrap();
        }
        let report = writer.finish().unwrap();
        let expected = [1, 2, 3, 0, 10, 20, 30, 128, 40, 50, 60, 255, 70, 80, 90, 1];
        assert_eq!(std::fs::read(&report.path).unwrap(), expected);
        assert_eq!(report.bytes, 16);
        assert_eq!(
            report.rgba8_blake3,
            blake3::hash(&expected).to_hex().to_string()
        );
        assert_eq!(
            (report.alpha_min, report.alpha_max, report.all_alpha_opaque),
            (0, 255, false)
        );
        assert!(report.path.is_absolute());
        assert_eq!(
            report.path.file_name().unwrap(),
            "frame-00000000000000000007.rgba8"
        );
        session.completed.push(report);
        assert_eq!(session.finish(8).unwrap().len(), 1);
    }

    #[test]
    fn invalid_short_or_excess_rows_remove_only_owned_partial_files() {
        let scratch = Scratch::new();
        let canary = scratch.0.join("unrelated.txt");
        std::fs::write(&canary, b"untouched").unwrap();
        let layout = DumpLayout::checked(2, 2, 1).unwrap();
        let mut writer = DumpWriter::new(&scratch.0, 0, layout).unwrap();
        let path = writer.path.clone();
        assert!(writer.write_row(&[1, 2, 3, 4, 5, 6, 7]).is_err());
        drop(writer);
        assert!(!path.exists());
        let mut output = [9u8; 8];
        assert!(bgra_to_rgba_row(&[1, 2, 3, 4, 5, 6, 7], &mut output).is_err());
        assert_eq!(output, [9; 8]);
        assert!(bgra_to_rgba_row(&[0; 8], &mut [0; 3]).is_err());
        let mut writer = DumpWriter::new(&scratch.0, 1, layout).unwrap();
        writer.write_row(&[0; 8]).unwrap();
        let path = writer.path.clone();
        assert!(writer.finish().is_err());
        assert!(!path.exists());
        let layout = DumpLayout::checked(1, 1, 1).unwrap();
        let mut writer = DumpWriter::new(&scratch.0, 2, layout).unwrap();
        writer.write_row(&[1, 2, 3, 255]).unwrap();
        assert!(writer.write_row(&[1, 2, 3, 255]).is_err());
        let path = writer.path.clone();
        drop(writer);
        assert!(!path.exists());
        assert_eq!(std::fs::read(canary).unwrap(), b"untouched");
    }

    #[test]
    fn exclusive_destinations_preserve_canaries_and_successful_earlier_dumps() {
        let scratch = Scratch::new();
        let existing = scratch.0.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let sentinel = existing.join("canary");
        std::fs::write(&sentinel, b"keep").unwrap();
        let mut session = DumpSession::new(&dump_options(existing.clone(), [0]));
        session.admit_dimensions(1, 1).unwrap();
        assert!(session.begin(0).is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"keep");
        let layout = DumpLayout::checked(1, 1, 1).unwrap();
        let mut first = DumpWriter::new(&existing, 0, layout).unwrap();
        first.write_row(&[3, 2, 1, 255]).unwrap();
        let report = first.finish().unwrap();
        assert!(DumpWriter::new(&existing, 0, layout).is_err());
        assert_eq!(std::fs::read(&report.path).unwrap(), [1, 2, 3, 255]);
        let mut second = DumpWriter::new(&existing, 1, layout).unwrap();
        second.write_row(&[3, 2, 1, 255]).unwrap();
        let partial = second.path.clone();
        // A read-only replacement handle injects an OS write/flush error without a fake video.
        drop(second.writer.take());
        second.writer = Some(BufWriter::with_capacity(
            8192,
            File::open(&partial).unwrap(),
        ));
        second
            .writer
            .as_mut()
            .unwrap()
            .write_all(b"pending")
            .unwrap();
        assert!(second.finish().is_err());
        assert!(!partial.exists());
        assert_eq!(std::fs::read(&report.path).unwrap(), [1, 2, 3, 255]);
        assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
    }

    #[test]
    fn disabled_dumps_create_nothing_and_missing_selections_fail_at_eof() {
        let scratch = Scratch::new();
        let mut options = Options::parse_from(["movie.mp4".to_owned()].into_iter()).unwrap();
        let mut disabled = DumpSession::new(&options);
        disabled.admit_dimensions(usize::MAX, usize::MAX).unwrap();
        assert!(disabled.begin(0).unwrap().is_none());
        assert!(disabled.finish(1).unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&scratch.0).unwrap().count(), 0);
        options.dump_frames.insert(3);
        let directory = scratch.0.join("absent-selected-frame");
        options.dump_dir = Some(directory.clone());
        let mut session = DumpSession::new(&options);
        session.admit_dimensions(1, 1).unwrap();
        for frame in 0..3 {
            assert!(session.begin(frame).unwrap().is_none());
        }
        assert!(session.finish(3).is_err());
        assert!(!directory.exists());
    }

    #[cfg(unix)]
    #[test]
    fn existing_destination_symlink_is_rejected_without_touching_its_target() {
        let scratch = Scratch::new();
        let target = scratch.0.join("target");
        std::fs::create_dir(&target).unwrap();
        let canary = target.join("canary");
        std::fs::write(&canary, b"keep").unwrap();
        let link = scratch.0.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut session = DumpSession::new(&dump_options(link, [0]));
        session.admit_dimensions(1, 1).unwrap();
        assert!(session.begin(0).is_err());
        assert_eq!(std::fs::read(canary).unwrap(), b"keep");
    }

    #[test]
    fn selected_frames_are_deduplicated_bounded_and_checked_against_expected_count() {
        let parse = |args: Vec<String>| Options::parse_from(args.into_iter());
        let options = parse(
            [
                "video.mp4",
                "--sample-frame",
                "17",
                "--sample-frame",
                "17",
                "--sample-stride",
                "3",
            ]
            .map(String::from)
            .to_vec(),
        )
        .unwrap();
        assert_eq!(
            options.sample_frames.into_iter().collect::<Vec<_>>(),
            vec![17]
        );
        assert_eq!(options.sample_stride, Some(3));
        assert!(
            parse(
                ["video.mp4", "--sample-stride", "0"]
                    .map(String::from)
                    .to_vec()
            )
            .is_err()
        );
        assert!(
            parse(
                [
                    "video.mp4",
                    "--expected-frames",
                    "300",
                    "--sample-frame",
                    "300"
                ]
                .map(String::from)
                .to_vec()
            )
            .is_err()
        );
        let mut excessive = vec!["video.mp4".into()];
        for frame in 0..1025 {
            excessive.push("--sample-frame".into());
            excessive.push(frame.to_string());
        }
        assert!(parse(excessive).is_err());
    }

    #[test]
    fn duration_checks_ntsc_and_rejects_a_wrong_singleton_duration() {
        // A one-frame video has no PTS delta, so its actual sample duration must be checked.
        let mut durations = DurationCheck::default();
        durations
            .record(
                Some(Timestamp {
                    value: 1001,
                    timescale: 60000,
                }),
                Some(60000),
                1001,
            )
            .unwrap();
        assert_eq!(durations.all_exact(true), Some(true));
        assert_eq!(durations.valid, 1);
        assert!(
            durations
                .record(
                    Some(Timestamp {
                        value: 1,
                        timescale: 60
                    }),
                    Some(60000),
                    1001
                )
                .is_err()
        );
    }

    #[test]
    fn invalid_durations_are_counted_without_an_exactness_claim() {
        // A mixture of valid and unknown OS durations cannot prove all-frame exactness.
        let mut durations = DurationCheck::default();
        durations
            .record(
                Some(Timestamp {
                    value: 1,
                    timescale: 60,
                }),
                Some(60),
                1,
            )
            .unwrap();
        durations.record(None, Some(60), 1).unwrap();
        assert_eq!(durations.valid, 1);
        assert_eq!(durations.invalid, 1);
        assert_eq!(durations.all_exact(true), None);
        assert_eq!(durations.all_exact(false), None);
    }
    #[test]
    fn exact_ntsc_and_long_counter_checks() {
        // These fixtures detect floating-point timestamp comparisons and integer wrapping.
        assert!(
            Timestamp {
                value: 1001,
                timescale: 30000
            }
            .matches_frame(1, 30000, 1001)
        );
        assert!(
            !Timestamp {
                value: 1000,
                timescale: 30000
            }
            .matches_frame(1, 30000, 1001)
        );
        assert_eq!(
            Timestamp {
                value: i64::MAX,
                timescale: 30000
            }
            .compare(Timestamp {
                value: i64::MAX - 1,
                timescale: 30000
            }),
            std::cmp::Ordering::Greater
        );
        assert!(
            !Timestamp {
                value: i64::MAX,
                timescale: 1
            }
            .matches_frame(u64::MAX, u64::MAX, u64::MAX)
        );
    }
}

#[cfg(test)]
mod center_schedule_tests {
    use super::*;

    #[test]
    fn streaming_schedule_checks_every_center_without_collecting_frames() {
        let flashes = BTreeSet::from([1, 4]);
        let mut schedule = CenterSchedule::new(&flashes);
        for frame in 0..6 {
            let pixel = if flashes.contains(&frame) {
                [240, 255, 245, 255]
            } else {
                [16, 0, 1, 240]
            };
            schedule.record(frame, pixel).unwrap();
        }
        let report = schedule.finish(6).unwrap();
        assert_eq!(report.checked_frames, 6);
        assert_eq!(report.matched_flashes, 2);
        assert_eq!(report.flash_frames, vec![1, 4]);
        let mut extra = CenterSchedule::new(&flashes);
        assert!(extra.record(0, [255, 255, 255, 255]).is_err());
        let mut missing = CenterSchedule::new(&flashes);
        missing.record(0, [0, 0, 0, 255]).unwrap();
        assert!(missing.record(1, [0, 0, 0, 255]).is_err());
        let mut bad_alpha = CenterSchedule::new(&flashes);
        assert!(bad_alpha.record(0, [0, 0, 0, 239]).is_err());
        let mut skipped = CenterSchedule::new(&flashes);
        assert!(skipped.record(1, [255, 255, 255, 255]).is_err());
        let mut incomplete = CenterSchedule::new(&flashes);
        incomplete.record(0, [0, 0, 0, 255]).unwrap();
        assert!(incomplete.finish(6).is_err());
    }

    #[test]
    fn flash_option_requires_expected_count_and_clock() {
        let parse =
            |items: &[&str]| Options::parse_from(items.iter().map(|value| value.to_string()));
        assert!(parse(&["x.mp4", "--flash-frame", "1"]).is_err());
        assert!(parse(&["x.mp4", "--expected-frames", "3", "--flash-frame", "1"]).is_err());
        assert!(
            parse(&[
                "x.mp4",
                "--expected-frames",
                "3",
                "--fps-num",
                "30",
                "--flash-frame",
                "3"
            ])
            .is_err()
        );
        assert_eq!(
            parse(&[
                "x.mp4",
                "--expected-frames",
                "3",
                "--fps-num",
                "30",
                "--flash-frame",
                "1",
                "--flash-frame",
                "1"
            ])
            .unwrap()
            .flash_frames
            .len(),
            1
        );
    }
    #[test]
    fn input_capture_options_require_fresh_absolute_directory_and_positive_paired_budget() {
        let parse = |args: &[&str]| Options::parse_from(args.iter().map(|v| (*v).to_owned()));
        assert!(parse(&["movie.mp4", "--input-snapshot-dir", "/fresh"]).is_err());
        assert!(parse(&["movie.mp4", "--max-input-bytes", "100"]).is_err());
        assert!(
            parse(&[
                "movie.mp4",
                "--input-snapshot-dir",
                "relative",
                "--max-input-bytes",
                "100"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "movie.mp4",
                "--input-snapshot-dir",
                "/fresh",
                "--max-input-bytes",
                "0"
            ])
            .is_err()
        );
        // The positive path must be absolute under both Unix and Windows semantics.
        let absolute = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fresh-input-capture");
        assert!(
            parse(&[
                "movie.mp4",
                "--input-snapshot-dir",
                absolute.to_str().unwrap(),
                "--max-input-bytes",
                "100"
            ])
            .is_ok()
        );
    }
}
