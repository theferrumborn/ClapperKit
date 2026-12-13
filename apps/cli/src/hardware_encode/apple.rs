// Opt-in silent MP4 writer. Only Apple framework calls cross the Rust boundary.
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMTime;
use objc2_core_video::*;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    // Immutable CFString, toll-free bridged to NSString.
    static kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: &'static NSString;
}
type Dict = NSDictionary<NSString, AnyObject>;

// Estimate the encoder's service interval only while its queue is full.
// The producer may have spent part of that interval resolving the next frame.
#[derive(Default)]
struct Readiness {
    last_ready: Option<Instant>,
    period: Duration,
}

impl Readiness {
    const TICK: Duration = Duration::from_millis(1);
    const LIMIT: Duration = Duration::from_millis(16);

    fn first_retry(&self, now: Instant) -> Duration {
        let spent = self
            .last_ready
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        // Leave a small margin for timer jitter, and never busy-wait.
        (self.period * 19 / 20)
            .saturating_sub(spent)
            .max(Self::TICK)
    }

    fn observe(&mut self, ready: Instant, refused: bool) {
        if let Some(last) = self.last_ready.replace(ready) {
            if refused {
                // Bound the influence of an isolated stall on subsequent frames.
                let sample = ready.saturating_duration_since(last).min(Self::LIMIT);
                self.period = if self.period.is_zero() {
                    sample
                } else {
                    (self.period * 3 + sample) / 4
                };
            } else {
                // Reset after a producer pause. A burst must not cause a sleep.
                self.period = Duration::ZERO;
            }
        }
    }
}

pub(super) struct Settings {
    pub width: u32,
    pub height: u32,
    pub numerator: u32,
    pub denominator: u32,
    pub bitrate: u64,
    pub hevc: bool,
}

#[allow(deprecated)]
pub(super) fn export(
    path: &std::path::Path,
    s: Settings,
    count: u64,
    cancel: &AtomicBool,
    mut frame: impl FnMut(u64) -> Result<super::Delivery, Box<dyn std::error::Error>>,
    progress: &mut impl FnMut(u64, u64),
) -> Result<super::WriterProfile, Box<dyn std::error::Error>> {
    let setup = Instant::now();
    let mut profile = super::WriterProfile::default();
    let (w, h) = (s.width as usize, s.height as usize);
    let scale = i32::try_from(s.numerator)?;
    if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 || scale == 0 || s.denominator == 0 {
        return Err("native video requires positive even dimensions and valid fps".into());
    }
    let ticks = i64::from(s.denominator);
    i64::try_from(count)?
        .checked_mul(ticks)
        .ok_or("timestamp overflow")?;
    let mut yuv = Vec::new();
    let url = NSURL::fileURLWithPath(&NSString::from_str(
        path.to_str().ok_or("expected UTF-8 path")?,
    ));
    // SAFETY: all objects are retained on this thread. Settings use the documented
    // NSString keys and NSNumber types. The hardware requirement prohibits software fallback.
    unsafe {
        let codec = if s.hevc {
            AVVideoCodecTypeHEVC
        } else {
            AVVideoCodecTypeH264
        }
        .ok_or("missing video codec")?;
        let hardware = Dict::from_slices(
            &[kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder],
            &[&*NSNumber::new_bool(true)],
        );
        let compression = Dict::from_slices(
            &[
                AVVideoAverageBitRateKey.unwrap(),
                AVVideoAllowFrameReorderingKey.unwrap(),
            ],
            &[&*NSNumber::new_u64(s.bitrate), &*NSNumber::new_bool(false)],
        );
        let color = Dict::from_slices(
            &[
                AVVideoColorPrimariesKey.unwrap(),
                AVVideoTransferFunctionKey.unwrap(),
                AVVideoYCbCrMatrixKey.unwrap(),
            ],
            &[
                AVVideoColorPrimaries_ITU_R_709_2.unwrap(),
                AVVideoTransferFunction_ITU_R_709_2.unwrap(),
                AVVideoYCbCrMatrix_ITU_R_709_2.unwrap(),
            ],
        );
        let settings = Dict::from_slices(
            &[
                AVVideoCodecKey.unwrap(),
                AVVideoWidthKey.unwrap(),
                AVVideoHeightKey.unwrap(),
                AVVideoEncoderSpecificationKey.unwrap(),
                AVVideoCompressionPropertiesKey.unwrap(),
                AVVideoColorPropertiesKey.unwrap(),
            ],
            &[
                codec,
                &*NSNumber::new_u64(w as u64),
                &*NSNumber::new_u64(h as u64),
                &*hardware,
                &*compression,
                &*color,
            ],
        );
        let writer =
            AVAssetWriter::assetWriterWithURL_fileType_error(&url, AVFileTypeMPEG4.unwrap())
                .map_err(|e| e.to_string())?;
        let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
            AVMediaTypeVideo.unwrap(),
            Some(&settings),
        );
        let adaptor=AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input,None);
        if !writer.canAddInput(&input) {
            return Err("cannot attach Apple encoder".into());
        }
        writer.addInput(&input);
        let failure = || format!("Apple encoder failed: {:?}", writer.error());
        if !writer.startWriting() {
            return Err(failure().into());
        }
        writer.startSessionAtSourceTime(CMTime::new(0, scale));
        let ready = Instant::now();
        profile.setup_seconds = ready.duration_since(setup).as_secs_f64();
        profile.native_setup = Some((setup, ready));
        let mut submit = || -> Result<(), Box<dyn std::error::Error>> {
            let mut pace = Readiness::default();
            #[cfg(feature = "gpu")]
            let mut previous = None;
            for i in 0..count {
                if cancel.load(Ordering::Acquire) {
                    return Err("native export cancelled".into());
                }
                // Resolve the GPU fence before exposing NV12 to AVFoundation.
                let receive = Instant::now();
                let delivery = frame(i)?;
                profile.receive_seconds += receive.elapsed().as_secs_f64();
                let resolve = Instant::now();
                // Release the prior surface before waiting on a replacement.
                #[cfg(feature = "gpu")]
                if !matches!(delivery, super::Delivery::Repeat) {
                    drop(previous.take());
                }
                #[cfg(feature = "gpu")]
                let native = matches!(
                    delivery,
                    super::Delivery::Native(_) | super::Delivery::Repeat
                );
                let pixel = match delivery {
                    #[cfg(feature = "gpu")]
                    super::Delivery::Native(surface) => surface.into_pixel()?,
                    #[cfg(feature = "gpu")]
                    super::Delivery::Repeat => {
                        profile.repeated_surfaces += 1;
                        previous.take().ok_or("missing native frame for repeat")?
                    }
                    other => {
                        let image = rve_render::Frame {
                            width: s.width,
                            height: s.height,
                            rgba: other.wait()?,
                        };
                        yuv.resize(w * h * 3 / 2, 0u8);
                        let (y, uv) = yuv.split_at_mut(w * h);
                        let (u, v) = uv.split_at_mut(w * h / 4);
                        rve_media::rgba_frame_to_bt709_yuv420(&image, [y, u, v], cancel)?;
                        nv12(w, h, y, u, v)?
                    }
                };
                profile.resolve_seconds += resolve.elapsed().as_secs_f64();
                let start = Instant::now();
                let mut refused = false;
                while !input.isReadyForMoreMediaData() {
                    if writer.status() != AVAssetWriterStatus::Writing
                        || start.elapsed() > Duration::from_secs(15)
                    {
                        return Err(failure().into());
                    }
                    if cancel.load(Ordering::Acquire) {
                        return Err("native export cancelled".into());
                    }
                    profile.readiness_polls += 1;
                    let retry = if refused {
                        Readiness::TICK
                    } else {
                        pace.first_retry(start)
                    };
                    refused = true;
                    std::thread::sleep(retry);
                }
                let ready = Instant::now();
                profile.ready_seconds += ready.duration_since(start).as_secs_f64();
                pace.observe(ready, refused);
                let append = Instant::now();
                if !adaptor.appendPixelBuffer_withPresentationTime(
                    &pixel,
                    CMTime::new(i as i64 * ticks, scale),
                ) {
                    return Err(failure().into());
                }
                profile.append_seconds += append.elapsed().as_secs_f64();
                // Keep the submitted pixel immutable and local to this ordered writer.
                #[cfg(feature = "gpu")]
                {
                    previous = native.then_some(pixel);
                }
                progress(i + 1, count);
            }
            Ok(())
        };
        if let Err(e) = submit() {
            writer.cancelWriting();
            return Err(e);
        }
        // Measure encoder drain separately from accepting the final surface.
        let finish = Instant::now();
        writer.endSessionAtSourceTime(CMTime::new(count as i64 * ticks, scale));
        input.markAsFinished();
        if !writer.finishWriting() {
            return Err(failure().into());
        }
        profile.finish_seconds = finish.elapsed().as_secs_f64();
    }
    Ok(profile)
}

pub(super) fn nv12(
    w: usize,
    h: usize,
    y: &[u8],
    u: &[u8],
    v: &[u8],
) -> Result<CFRetained<CVPixelBuffer>, String> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: Create returns a +1 buffer. Only active bytes of the two locked
    // planes are initialized, accounting for CoreVideo's per-plane row padding.
    unsafe {
        let status = CVPixelBufferCreate(
            None,
            w,
            h,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            None,
            NonNull::from(&mut raw),
        );
        if status != 0 {
            return Err(format!("CVPixelBufferCreate: {status}"));
        }
        let pixel = CFRetained::from_raw(NonNull::new(raw).ok_or("empty CV buffer")?);
        let flags = CVPixelBufferLockFlags::empty();
        if CVPixelBufferLockBaseAddress(&pixel, flags) != 0 {
            return Err("CV lock failed".into());
        }
        let mut valid = true;
        for (plane, rows) in [(0, h), (1, h / 2)] {
            let stride = CVPixelBufferGetBytesPerRowOfPlane(&pixel, plane);
            let base = CVPixelBufferGetBaseAddressOfPlane(&pixel, plane).cast::<u8>();
            if base.is_null() || stride < w || CVPixelBufferGetHeightOfPlane(&pixel, plane) < rows {
                valid = false;
                break;
            }
            for row in 0..rows {
                let dst = base.add(row * stride);
                if plane == 0 {
                    std::ptr::copy_nonoverlapping(y.as_ptr().add(row * w), dst, w)
                } else {
                    for x in 0..w / 2 {
                        let p = row * (w / 2) + x;
                        dst.add(2 * x).write(u[p]);
                        dst.add(2 * x + 1).write(v[p]);
                    }
                }
            }
        }
        if CVPixelBufferUnlockBaseAddress(&pixel, flags) != 0 || !valid {
            return Err("invalid CV planes".into());
        }
        Ok(pixel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_accounts_for_work_between_appends_and_resets_after_a_burst() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut pace = Readiness::default();
        pace.observe(t, false);
        pace.observe(at(10), true);
        assert_eq!(pace.first_retry(at(13)), Duration::from_micros(6500));
        assert_eq!(pace.first_retry(at(25)), Readiness::TICK);
        pace.observe(at(30), false);
        assert_eq!(pace.first_retry(at(30)), Readiness::TICK);
    }

    #[test]
    fn readiness_caps_the_effect_of_an_isolated_stall() {
        let start = Instant::now();
        let end = start + Duration::from_secs(2);
        let mut pace = Readiness::default();
        pace.observe(start, false);
        pace.observe(end, true);
        assert!(pace.first_retry(end) <= Readiness::LIMIT);
        assert!(pace.first_retry(end) > Readiness::TICK);
    }
}
