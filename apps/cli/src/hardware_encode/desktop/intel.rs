//! oneVPL hardware AVC. Bindgen supplies type layout only. Calls resolve at runtime.
use super::*;
use libloading::Library;
use std::ptr::null_mut;
use vpl_sys::{consts::*, raw::*};
type Close = unsafe extern "C" fn(mfxSession) -> i32;
struct Session {
    raw: mfxSession,
    close: Close,
    stop: Close,
    started: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        // Session destruction precedes all planes and the runtime library.
        unsafe {
            if self.started {
                (self.stop)(self.raw);
            }
            (self.close)(self.raw);
        }
    }
}
pub(super) fn encode(s: &mut Stream<'_>, count: u64) -> Result<()> {
    #[cfg(windows)]
    let names = ["libvpl.dll", "libmfxhw64.dll"];
    #[cfg(not(windows))]
    let names = ["libvpl.so.2", "libmfx.so.1"];
    // SAFETY: load only system driver names. The session holds no pointers
    // beyond the lifetime of the library, the bitstream and pinned surfaces.
    let lib = names
        .iter()
        .find_map(|name| unsafe { Library::new(*name).ok() })
        .ok_or("oneVPL runtime not found")?;
    let f = s.fmt;
    let (w, h) = (f.w as usize, f.h as usize);
    let pitch = w.next_multiple_of(16);
    let rows = h.next_multiple_of(16);
    let size = pitch * rows * 3 / 2;
    let mut info = mfxFrameInfo {
        FourCC: MFX_FOURCC_NV12,
        FrameRateExtN: f.rate,
        FrameRateExtD: f.tick,
        ChromaFormat: MFX_CHROMAFORMAT_YUV420,
        PicStruct: MFX_PICSTRUCT_PROGRESSIVE,
        ..Default::default()
    };
    info.__bindgen_anon_1.__bindgen_anon_1 = mfxFrameInfo__bindgen_ty_1__bindgen_ty_1 {
        Width: pitch.try_into()?,
        Height: rows.try_into()?,
        CropW: w.try_into()?,
        CropH: h.try_into()?,
        ..Default::default()
    };
    let mut settings = mfxInfoMFX__bindgen_ty_1__bindgen_ty_1 {
        TargetUsage: MFX_TARGETUSAGE_BALANCED,
        GopRefDist: 1,
        RateControlMethod: 2,
        ..Default::default()
    };
    settings.__bindgen_anon_2.TargetKbps = (f.bitrate / 1000).try_into()?;
    settings.__bindgen_anon_3.MaxKbps = (2 * f.bitrate / 1000).min(65535) as u16;
    let mut codec = mfxInfoMFX {
        CodecId: MFX_CODEC_AVC,
        CodecProfile: 100,
        FrameInfo: info,
        ..Default::default()
    };
    codec.__bindgen_anon_1.__bindgen_anon_1 = settings;
    let mut param = mfxVideoParam {
        AsyncDepth: 1,
        IOPattern: MFX_IOPATTERN_IN_SYSTEM_MEMORY,
        ..Default::default()
    };
    param.__bindgen_anon_1.mfx = codec;
    let mut inputs: Vec<(Box<mfxFrameSurface1>, Vec<u8>)> = Vec::new();
    let mut storage = vec![0u8; size.max(2 * 1024 * 1024) + 32];
    let offset = storage.as_ptr().align_offset(32);
    let mut bs = mfxBitstream {
        Data: storage[offset..].as_mut_ptr(),
        MaxLength: (storage.len() - offset).try_into()?,
        ..Default::default()
    };
    let pts = |i: u64| (i as u128 * 90_000 * f.tick as u128 / f.rate as u128) as u64;
    // The oneVPL 1.x compatibility ABI uses system-memory NV12, no software selector.
    unsafe {
        let init = lib.get::<unsafe extern "C" fn(i32, *mut mfxVersion, *mut mfxSession) -> i32>(
            b"MFXInit\0",
        )?;
        let close = *lib.get::<Close>(b"MFXClose\0")?;
        let stop = *lib.get::<Close>(b"MFXVideoENCODE_Close\0")?;
        let start = lib.get::<unsafe extern "C" fn(mfxSession, *mut mfxVideoParam) -> i32>(
            b"MFXVideoENCODE_Init\0",
        )?;
        let encode = lib.get::<unsafe extern "C" fn(
            mfxSession,
            *mut mfxEncodeCtrl,
            *mut mfxFrameSurface1,
            *mut mfxBitstream,
            *mut mfxSyncPoint,
        ) -> i32>(b"MFXVideoENCODE_EncodeFrameAsync\0")?;
        let sync = lib.get::<unsafe extern "C" fn(mfxSession, mfxSyncPoint, u32) -> i32>(
            b"MFXVideoCORE_SyncOperation\0",
        )?;
        let mut raw = null_mut();
        let mut version = mfxVersion {
            Version: (1 << 16) | 1,
        };
        let code = init(MFX_IMPL_HARDWARE_ANY, &mut version, &mut raw);
        if code < 0 || raw.is_null() {
            return Err(format!("oneVPL hardware session {code}").into());
        }
        let mut session = Session {
            raw,
            close,
            stop,
            started: false,
        };
        let code = start(raw, &mut param);
        session.started = code >= 0;
        if code != 0 {
            return Err(format!("oneVPL rejected exact AVC configuration {code}").into());
        }
        s.ready();
        let mut i = 0;
        loop {
            s.check()?;
            let drain = i >= count;
            let bytes = if drain { None } else { Some(s.input()?) };
            let t = Instant::now();
            let surface = if let Some(bytes) = bytes {
                // Keep delayed frames alive until the runtime unlocks them.
                let idx = inputs
                    .iter()
                    .position(|(v, _)| v.Data.Locked == 0)
                    .unwrap_or(inputs.len());
                if idx == inputs.len() {
                    if idx >= 16 || (idx + 1) * size > 512 * 1024 * 1024 {
                        return Err("oneVPL surface budget exhausted".into());
                    }
                    inputs.push((Box::default(), vec![0; size + 32]));
                }
                let (surf, buf) = &mut inputs[idx];
                let off = buf.as_ptr().align_offset(32);
                let (y, uv) = buf[off..off + size].split_at_mut(pitch * rows);
                for (plane, src) in [
                    (y.as_mut(), &bytes[..w * h]),
                    (uv.as_mut(), &bytes[w * h..]),
                ] {
                    for (dst, row) in plane.chunks_exact_mut(pitch).zip(src.chunks_exact(w)) {
                        dst[..w].copy_from_slice(row);
                    }
                }
                surf.Info = info;
                surf.Data.__bindgen_anon_2.Pitch = pitch as u16;
                surf.Data.__bindgen_anon_3.Y = y.as_mut_ptr();
                surf.Data.__bindgen_anon_4.UV = uv.as_mut_ptr();
                surf.Data.TimeStamp = pts(i);
                i += 1;
                std::ptr::from_mut(&mut **surf)
            } else {
                null_mut()
            };
            bs.DataOffset = 0;
            bs.DataLength = 0;
            let mut fence = null_mut();
            let code = loop {
                let status = encode(raw, null_mut(), surface, &mut bs, &mut fence);
                if status != MFX_WRN_DEVICE_BUSY {
                    break status;
                }
                s.check()?;
                if t.elapsed() > Duration::from_secs(15) {
                    return Err("oneVPL submit timeout".into());
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            if code == MFX_ERR_MORE_DATA {
                if drain {
                    break;
                }
                continue;
            }
            if code < 0 || fence.is_null() {
                return Err(format!("oneVPL submission {code}").into());
            }
            if sync(raw, fence, 15000) != 0 {
                return Err("oneVPL synchronization failed".into());
            }
            if bs.TimeStamp != pts(s.frames) {
                return Err("oneVPL reordered output".into());
            }
            let from = offset + bs.DataOffset as usize;
            s.packet(
                storage
                    .get(from..from + bs.DataLength as usize)
                    .ok_or("invalid oneVPL bitstream")?,
            )?;
            if drain {
                s.profile.finish_seconds += t.elapsed().as_secs_f64()
            } else {
                s.profile.append_seconds += t.elapsed().as_secs_f64()
            }
        }
    }
    Ok(())
}
