//! Decoding and scaling. No Windows shell types here, so the CLI can test it.

use crate::config::IMAGE_EXTS;
use crate::ffmpeg::{self, Input};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use std::io::Cursor;
use std::path::PathBuf;

pub enum Source {
    Bytes(Vec<u8>),
    Path(PathBuf),
}

/// Produce a thumbnail no larger than `cx` on its longest side.
pub fn thumbnail(source: &Source, cx: u32) -> Option<RgbaImage> {
    Some(fit(load(source, cx)?, cx))
}

/// Decode a file (or grab a video frame) without resizing it to a thumbnail.
/// `cx` only caps the size of frames that come from ffmpeg.
pub fn load(source: &Source, cx: u32) -> Option<DynamicImage> {
    Some(match source {
        Source::Bytes(bytes) => decode_image(bytes, cx)?,
        Source::Path(path) => {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if IMAGE_EXTS.contains(&ext.as_str()) {
                decode(&std::fs::read(path).ok()?).or_else(|| {
                    decode(&ffmpeg::grab_frame(Input::Path(path), cx, None, true)?)
                })?
            } else {
                // Video: skip a few seconds in to dodge black intro frames,
                // and fall back to the very first frame for short clips.
                let frame = ffmpeg::grab_frame(Input::Path(path), cx, Some(3), false)
                    .or_else(|| ffmpeg::grab_frame(Input::Path(path), cx, None, false))?;
                decode(&frame)?
            }
        }
    })
}

fn decode_image(bytes: &[u8], cx: u32) -> Option<DynamicImage> {
    decode(bytes)
        .or_else(|| decode(&ffmpeg::grab_frame(Input::Bytes(bytes), cx, None, true)?))
        .or_else(|| decode(&via_temp_file(bytes, cx)?))
}

/// Some formats need seeking, which a pipe can't do; give ffmpeg a real file.
fn via_temp_file(bytes: &[u8], cx: u32) -> Option<Vec<u8>> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!("pixelthumbs-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, bytes).ok()?;
    let frame = ffmpeg::grab_frame(Input::Path(&path), cx, None, true);
    let _ = std::fs::remove_file(&path);
    frame
}

/// Decode with the pure-Rust decoders, honouring EXIF rotation.
pub fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img)
}

/// Scale to fit `cx`.
/// - Larger than `cx`: smooth downscale.
/// - Half of `cx` or smaller (pixel art, 16x16 textures): whole-number
///   nearest-neighbour upscale so every source pixel becomes a crisp square,
///   centred on a transparent canvas when the multiple doesn't land on `cx`.
/// - In between: returned untouched.
pub fn fit(img: DynamicImage, cx: u32) -> RgbaImage {
    let cx = cx.max(1);
    let (w, h) = (img.width(), img.height());
    let longest = w.max(h);
    if longest == 0 {
        return RgbaImage::new(1, 1);
    }
    if longest > cx {
        return img.thumbnail(cx, cx).into_rgba8();
    }
    let k = cx / longest;
    let src = img.into_rgba8();
    if k < 2 {
        return src;
    }
    let scaled = upscale_nearest(&src, k);
    if longest * k == cx {
        return scaled;
    }
    // Pad so the longest side is exactly `cx`; otherwise Explorer would stretch
    // the bitmap the last few pixels and blur it.
    let (sw, sh) = scaled.dimensions();
    let cw = sw.max((w as u64 * cx as u64 / longest as u64) as u32);
    let ch = sh.max((h as u64 * cx as u64 / longest as u64) as u32);
    let mut canvas = RgbaImage::new(cw, ch);
    image::imageops::replace(&mut canvas, &scaled, ((cw - sw) / 2) as i64, ((ch - sh) / 2) as i64);
    canvas
}

fn upscale_nearest(src: &RgbaImage, k: u32) -> RgbaImage {
    let (w, h) = src.dimensions();
    let k = k as usize;
    let row_len = w as usize * k * 4;
    let mut out = vec![0u8; row_len * h as usize * k];
    let pixels = src.as_raw();
    for y in 0..h as usize {
        let first = y * k * row_len;
        for x in 0..w as usize {
            let p = &pixels[(y * w as usize + x) * 4..][..4];
            for i in 0..k {
                out[first + (x * k + i) * 4..][..4].copy_from_slice(p);
            }
        }
        for i in 1..k {
            out.copy_within(first..first + row_len, first + i * row_len);
        }
    }
    RgbaImage::from_raw(w * k as u32, h * k as u32, out).expect("buffer size matches")
}
