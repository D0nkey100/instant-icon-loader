//! PixelThumbs: a Windows Explorer thumbnail provider.
//!
//! Explorer loads this DLL, hands it a file, and asks for a bitmap of a given
//! size. Small images are scaled up with nearest-neighbour so pixel art stays
//! sharp; videos get a frame from ffmpeg.

#![allow(non_snake_case)]

pub mod config;
pub mod ffmpeg;
pub mod render;

use render::Source;
use std::ffi::c_void;
use std::panic::catch_unwind;
use std::path::PathBuf;
use std::sync::Mutex;
use windows::core::{implement, Error, Interface, Result, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, E_UNEXPECTED,
    HANDLE, S_FALSE,
};
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl, IStream};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IInitializeWithFile, IInitializeWithFile_Impl, IInitializeWithStream,
    IInitializeWithStream_Impl,
};
use windows::Win32::UI::Shell::{
    IThumbnailProvider, IThumbnailProvider_Impl, WTSAT_ARGB, WTSAT_RGB, WTS_ALPHATYPE,
};

/// Refuse to slurp absurdly large files into memory through the stream path.
const MAX_STREAM_BYTES: usize = 512 * 1024 * 1024;

/// Images: Explorer hands over the file contents as a stream.
#[implement(IThumbnailProvider, IInitializeWithStream)]
struct Provider {
    source: Mutex<Option<Source>>,
}

/// Videos: only the file path is accepted. If a stream were offered too,
/// Explorer would pick it, and ffmpeg cannot seek in a pipe, which breaks
/// files that keep their index at the end (most .mov, many .mp4).
#[implement(IThumbnailProvider, IInitializeWithFile)]
struct VideoProvider {
    source: Mutex<Option<Source>>,
}

impl IInitializeWithStream_Impl for Provider_Impl {
    fn Initialize(&self, pstream: Option<&IStream>, _grfmode: u32) -> Result<()> {
        let stream = pstream.ok_or_else(|| Error::from(E_POINTER))?;
        let mut data = Vec::new();
        let mut chunk = vec![0u8; 1 << 16];
        loop {
            let mut read = 0u32;
            let hr = unsafe {
                stream.Read(chunk.as_mut_ptr() as *mut c_void, chunk.len() as u32, Some(&mut read))
            };
            if hr.is_err() {
                config::log(&format!("stream read failed {hr:?} after {} bytes", data.len()));
                return Err(hr.into());
            }
            if read == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..read as usize]);
            if data.len() > MAX_STREAM_BYTES {
                return Err(E_FAIL.into());
            }
        }
        config::log(&format!("init stream {} bytes", data.len()));
        *self.source.lock().unwrap() = Some(Source::Bytes(data));
        Ok(())
    }
}

impl IInitializeWithFile_Impl for VideoProvider_Impl {
    fn Initialize(&self, pszfilepath: &PCWSTR, _grfmode: u32) -> Result<()> {
        let path = unsafe { pszfilepath.to_string() }.map_err(|_| Error::from(E_FAIL))?;
        config::log(&format!("init file {path}"));
        *self.source.lock().unwrap() = Some(Source::Path(PathBuf::from(path)));
        Ok(())
    }
}

impl IThumbnailProvider_Impl for Provider_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        get_thumbnail(&self.source, cx, phbmp, pdwalpha)
    }
}

impl IThumbnailProvider_Impl for VideoProvider_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        get_thumbnail(&self.source, cx, phbmp, pdwalpha)
    }
}

fn get_thumbnail(
    source: &Mutex<Option<Source>>,
    cx: u32,
    phbmp: *mut HBITMAP,
    pdwalpha: *mut WTS_ALPHATYPE,
) -> Result<()> {
    {
        if phbmp.is_null() || pdwalpha.is_null() {
            return Err(E_POINTER.into());
        }
        let guard = source.lock().unwrap();
        let source = guard.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
        // A panic must never cross into Explorer.
        let thumb = catch_unwind(std::panic::AssertUnwindSafe(|| render::thumbnail(source, cx)))
            .ok()
            .flatten();
        config::log(&format!("thumbnail {cx} -> {:?}", thumb.as_ref().map(|t| t.dimensions())));
        let thumb = thumb.ok_or_else(|| Error::from(E_FAIL))?;
        let (hbmp, has_alpha) = to_hbitmap(&thumb)?;
        unsafe {
            *phbmp = hbmp;
            *pdwalpha = if has_alpha { WTSAT_ARGB } else { WTSAT_RGB };
        }
        Ok(())
    }
}

/// Copy RGBA pixels into a 32-bit top-down DIB as premultiplied BGRA.
pub fn to_hbitmap(img: &image::RgbaImage) -> Result<(HBITMAP, bool)> {
    let (w, h) = img.dimensions();
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32),
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbmp = unsafe {
        CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0)?
    };
    if bits.is_null() {
        return Err(E_FAIL.into());
    }
    let dst = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize) };
    let mut has_alpha = false;
    for (d, s) in dst.chunks_exact_mut(4).zip(img.as_raw().chunks_exact(4)) {
        let a = s[3] as u32;
        if a == 255 {
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        } else {
            has_alpha = true;
            d[0] = ((s[2] as u32 * a + 127) / 255) as u8;
            d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
            d[2] = ((s[0] as u32 * a + 127) / 255) as u8;
            d[3] = a as u8;
        }
    }
    Ok((hbmp, has_alpha))
}

#[implement(IClassFactory)]
struct Factory {
    video: bool,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: IThumbnailProvider = if self.video {
            VideoProvider { source: Mutex::new(None) }.into()
        } else {
            Provider { source: Mutex::new(None) }.into()
        };
        unsafe { provider.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    let clsid = *rclsid;
    config::log(&format!("class object {clsid:?}"));
    let video = clsid == GUID::from_u128(config::CLSID_VIDEO);
    if !video && clsid != GUID::from_u128(config::CLSID_IMAGE) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory { video }.into();
    factory.query(riid, ppv)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // Stay loaded; the thumbnail host process is short-lived anyway.
    S_FALSE
}
