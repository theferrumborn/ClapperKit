//! Apple hardware AVC with asynchronous sample delivery. No host executable.
use super::{
    Delivery, WriterProfile,
    avc::{Format, Result},
    segments::Sink,
};
use objc2_av_foundation::{
    AVVideoColorPrimaries_ITU_R_709_2, AVVideoTransferFunction_ITU_R_709_2,
    AVVideoYCbCrMatrix_ITU_R_709_2,
};
use objc2_core_media::CMTime;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use std::{
    ffi::c_void,
    ptr::null,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::Instant,
};
type Ptr = *const c_void;
type Callback = unsafe extern "C" fn(Ptr, Ptr, i32, u32, Ptr);
#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn VTCompressionSessionCreate(
        a: Ptr,
        w: i32,
        h: i32,
        codec: u32,
        spec: Ptr,
        attrs: Ptr,
        alloc: Ptr,
        cb: Callback,
        ctx: Ptr,
        out: *mut Ptr,
    ) -> i32;
    fn VTCompressionSessionPrepareToEncodeFrames(session: Ptr) -> i32;
    fn VTCompressionSessionEncodeFrame(
        session: Ptr,
        image: Ptr,
        pts: CMTime,
        duration: CMTime,
        options: Ptr,
        source: Ptr,
        flags: *mut u32,
    ) -> i32;
    fn VTCompressionSessionCompleteFrames(session: Ptr, until: CMTime) -> i32;
    fn VTCompressionSessionInvalidate(session: Ptr);
    fn VTSessionSetProperty(session: Ptr, key: Ptr, value: Ptr) -> i32;
    static kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: &'static NSString;
    static kVTCompressionPropertyKey_AverageBitRate: Ptr;
    static kVTCompressionPropertyKey_Quality: Ptr;
    static kVTCompressionPropertyKey_AllowFrameReordering: Ptr;
    static kVTCompressionPropertyKey_ExpectedFrameRate: Ptr;
    static kVTCompressionPropertyKey_ColorPrimaries: Ptr;
    static kVTCompressionPropertyKey_TransferFunction: Ptr;
    static kVTCompressionPropertyKey_YCbCrMatrix: Ptr;
}
#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMSampleBufferGetDataBuffer(sample: Ptr) -> Ptr;
    fn CMSampleBufferGetFormatDescription(sample: Ptr) -> Ptr;
    fn CMSampleBufferGetPresentationTimeStamp(sample: Ptr) -> CMTime;
    fn CMFormatDescriptionGetExtension(desc: Ptr, key: Ptr) -> Ptr;
    static kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms: Ptr;
    static kCMTimeInvalid: CMTime;
    fn CMBlockBufferGetDataLength(data: Ptr) -> usize;
    fn CMBlockBufferCopyDataBytes(data: Ptr, offset: usize, n: usize, out: *mut u8) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(p: Ptr);
    fn CFDictionaryGetValue(p: Ptr, key: Ptr) -> Ptr;
    fn CFDataGetLength(data: Ptr) -> isize;
    fn CFDataGetBytePtr(data: Ptr) -> *const u8;
    static kCFBooleanFalse: Ptr;
}
fn ptr<T>(v: &T) -> Ptr {
    std::ptr::from_ref(v).cast()
}
fn check(code: i32, op: &str) -> Result<()> {
    if code != 0 {
        return Err(format!("VideoToolbox {op} failed ({code})").into());
    }
    Ok(())
}
struct Session(Ptr);
impl Drop for Session {
    fn drop(&mut self) {
        // Stop callbacks before releasing their context, including on early return.
        unsafe {
            VTCompressionSessionInvalidate(self.0);
            CFRelease(self.0)
        }
    }
}
struct Output {
    sink: Sink,
    format: Format,
    next: u64,
    error: Option<String>,
}
impl Output {
    unsafe fn receive(&mut self, status: i32, flags: u32, sample: Ptr) -> Result<()> {
        check(status, "callback")?;
        if sample.is_null() || flags & 2 != 0 {
            return Err("encoder dropped a frame".into());
        }
        // SAFETY: VT lends the format and block for the duration of this callback.
        unsafe {
            let pts = CMSampleBufferGetPresentationTimeStamp(sample);
            if pts.timescale <= 0
                || i128::from(pts.value) * i128::from(self.format.rate)
                    != i128::from(self.next)
                        * i128::from(self.format.tick)
                        * i128::from(pts.timescale)
            {
                return Err("unexpected AVC timestamp".into());
            }
            let desc = CMSampleBufferGetFormatDescription(sample);
            let data = CMSampleBufferGetDataBuffer(sample);
            if desc.is_null() || data.is_null() {
                return Err("missing compressed sample".into());
            }
            let atoms = CMFormatDescriptionGetExtension(
                desc,
                kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms,
            );
            if atoms.is_null() {
                return Err("missing AVC extensions".into());
            }
            let config = CFDictionaryGetValue(
                atoms,
                ptr(&*NSString::from_str(if &self.format.codec == b"hvc1" {
                    "hvcC"
                } else {
                    "avcC"
                })),
            );
            if config.is_null() {
                return Err("missing avcC".into());
            }
            let len = usize::try_from(CFDataGetLength(config))?;
            if !(7..=4096).contains(&len) {
                return Err("invalid avcC size".into());
            }
            let cfg = std::slice::from_raw_parts(CFDataGetBytePtr(config), len);
            let n = CMBlockBufferGetDataLength(data);
            if !(5..=64 * 1024 * 1024).contains(&n) {
                return Err("invalid AVC sample size".into());
            }
            let mut bytes = vec![0; n];
            check(
                CMBlockBufferCopyDataBytes(data, 0, n, bytes.as_mut_ptr()),
                "copy sample",
            )?;
            self.sink.push(
                cfg,
                if &self.format.codec == b"avc1" {
                    without_private_timing(&bytes)
                } else {
                    &bytes
                },
            )?;
            self.next += 1;
        }
        Ok(())
    }
}
unsafe extern "C" fn receive(ctx: Ptr, _source: Ptr, status: i32, flags: u32, sample: Ptr) {
    // A panic poisons the mutex and fails publication, never crosses the ABI.
    let _ = std::panic::catch_unwind(|| {
        let shared = unsafe { &*ctx.cast::<Mutex<Output>>() };
        if let Ok(mut output) = shared.lock()
            && output.error.is_none()
        {
            if let Err(e) = unsafe { output.receive(status, flags, sample) } {
                output.error = Some(e.to_string());
            }
        }
    });
}
pub(super) fn run(
    f: Format,
    count: u64,
    rx: Receiver<Delivery>,
    sink: Sink,
    cancel: &AtomicBool,
) -> Result<(Sink, WriterProfile)> {
    let setup = Instant::now();
    let mut profile = WriterProfile::default();
    let output = Box::new(Mutex::new(Output {
        sink,
        format: f,
        next: 0,
        error: None,
    }));
    let scale = i32::try_from(f.rate)?;
    let tick = i64::from(f.tick);
    // SAFETY: immutable properties and borrowed inputs live through their calls.
    // The heap context stays at a stable address until session invalidation.
    let session = unsafe {
        let spec = NSDictionary::from_slices(
            &[kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder],
            &[&*NSNumber::new_bool(true)],
        );
        let mut raw = null();
        check(
            VTCompressionSessionCreate(
                null(),
                f.w as i32,
                f.h as i32,
                u32::from_be_bytes(f.codec),
                ptr(&*spec),
                null(),
                null(),
                receive,
                ptr(&*output),
                &mut raw,
            ),
            "create hardware session",
        )?;
        if raw.is_null() {
            return Err("missing AVC session".into());
        }
        let session = Session(raw);
        let set = |k, v| check(VTSessionSetProperty(raw, k, v), "set property");
        set(
            kVTCompressionPropertyKey_AllowFrameReordering,
            kCFBooleanFalse,
        )?;
        if let Some(q) = f.quality {
            set(
                kVTCompressionPropertyKey_Quality,
                ptr(&*NSNumber::new_f64(q)),
            )?;
        } else {
            set(
                kVTCompressionPropertyKey_AverageBitRate,
                ptr(&*NSNumber::new_u64(f.bitrate)),
            )?;
        }
        set(
            kVTCompressionPropertyKey_ExpectedFrameRate,
            ptr(&*NSNumber::new_f64(f.rate as f64 / f.tick as f64)),
        )?;
        set(
            kVTCompressionPropertyKey_ColorPrimaries,
            ptr(AVVideoColorPrimaries_ITU_R_709_2.ok_or("missing BT709")?),
        )?;
        set(
            kVTCompressionPropertyKey_TransferFunction,
            ptr(AVVideoTransferFunction_ITU_R_709_2.ok_or("missing transfer")?),
        )?;
        set(
            kVTCompressionPropertyKey_YCbCrMatrix,
            ptr(AVVideoYCbCrMatrix_ITU_R_709_2.ok_or("missing matrix")?),
        )?;
        check(VTCompressionSessionPrepareToEncodeFrames(raw), "prepare")?;
        session
    };
    let ready = Instant::now();
    profile.native_setup = Some((setup, ready));
    profile.setup_seconds = ready.duration_since(setup).as_secs_f64();
    let mut yuv = Vec::new();
    #[cfg(feature = "gpu")]
    let mut previous = None;
    for i in 0..count {
        if cancel.load(Ordering::Acquire) {
            return Err("export cancelled".into());
        }
        let receive = Instant::now();
        let delivery = rx.recv()?;
        profile.receive_seconds += receive.elapsed().as_secs_f64();
        let resolve = Instant::now();
        #[cfg(feature = "gpu")]
        let native = matches!(delivery, Delivery::Native(_) | Delivery::Repeat);
        let pixel = match delivery {
            #[cfg(feature = "gpu")]
            Delivery::Native(surface) => surface.into_pixel()?,
            #[cfg(feature = "gpu")]
            Delivery::Repeat => {
                profile.repeated_surfaces += 1;
                previous.take().ok_or("missing previous NV12")?
            }
            other => {
                let image = rve_render::Frame {
                    width: f.w,
                    height: f.h,
                    rgba: other.wait()?,
                };
                let (w, h) = (f.w as usize, f.h as usize);
                yuv.resize(w * h * 3 / 2, 0u8);
                let (y, uv) = yuv.split_at_mut(w * h);
                let (u, v) = uv.split_at_mut(w * h / 4);
                rve_media::rgba_frame_to_bt709_yuv420(&image, [y, u, v], cancel)?;
                super::apple::nv12(w, h, y, u, v)?
            }
        };
        profile.resolve_seconds += resolve.elapsed().as_secs_f64();
        let start = Instant::now();
        // CoreVideo retains submitted surfaces until asynchronous compression completes.
        let timestamp = i64::try_from(i)?
            .checked_mul(tick)
            .ok_or("timestamp overflow")?;
        let pts = unsafe { CMTime::new(timestamp, scale) };
        let mut flags = 0;
        unsafe {
            check(
                VTCompressionSessionEncodeFrame(
                    session.0,
                    ptr(&*pixel),
                    pts,
                    CMTime::new(tick, scale),
                    null(),
                    null(),
                    &mut flags,
                ),
                "encode",
            )?;
        }
        if flags & 2 != 0 {
            return Err("dropped AVC input".into());
        }
        profile.append_seconds += start.elapsed().as_secs_f64();
        #[cfg(feature = "gpu")]
        {
            previous = native.then_some(pixel);
        }
    }
    let finish = Instant::now();
    unsafe {
        check(
            VTCompressionSessionCompleteFrames(session.0, kCMTimeInvalid),
            "drain",
        )?;
    }
    drop(session);
    let out = output.into_inner().map_err(|_| "AVC callback panic")?;
    if let Some(error) = out.error {
        return Err(error.into());
    }
    if out.next != count {
        return Err("incomplete AVC output".into());
    }
    profile.finish_seconds = finish.elapsed().as_secs_f64();
    Ok((out.sink, profile))
}

// Apple's standalone, unregistered SEI carries session-specific timing.
// Keep codec timing, captions, unknown UUIDs and all picture data intact.
fn without_private_timing(bytes: &[u8]) -> &[u8] {
    const UUID: [u8; 16] = [
        0x47, 0x56, 0x4a, 0xdc, 0x5c, 0x4c, 0x43, 0x3f, 0x94, 0xef, 0xc5, 0x11, 0x3c, 0xd1, 0x43,
        0xa8,
    ];
    if bytes.len() > 23 && bytes[4..7] == [6, 5, 45] && bytes[7..23] == UUID {
        let n = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        if (49..=72).contains(&n) && bytes.get(3 + n) == Some(&128) && bytes.len() > 4 + n {
            let rbsp = &bytes[7..3 + n];
            if rbsp.len() - rbsp.windows(3).filter(|v| *v == [0, 0, 3]).count() == 45 {
                return &bytes[4 + n..];
            }
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remove_only_known_isolated_private_sei() {
        let mut a = vec![
            0, 0, 0, 49, 6, 5, 45, 0x47, 0x56, 0x4a, 0xdc, 0x5c, 0x4c, 0x43, 0x3f, 0x94, 0xef,
            0xc5, 0x11, 0x3c, 0xd1, 0x43, 0xa8,
        ];
        a.extend([1; 29]);
        a.push(128);
        a.extend([0, 0, 0, 2, 101, 1]);
        assert_eq!(without_private_timing(&a), &a[53..]);
        for i in [4, 5, 6, 7, 52] {
            a[i] ^= 1;
            assert_eq!(without_private_timing(&a), a);
            a[i] ^= 1;
        }
        for n in 0..54 {
            assert_eq!(without_private_timing(&a[..n]), &a[..n]);
        }
    }
}
