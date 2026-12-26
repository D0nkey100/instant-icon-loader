//! Loading pictures and animations, slideshow folders, and looping video playback.

use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::{AnimationDecoder, Frames, RgbaImage};
use pixelthumbs_shell::config::{ffmpeg_path, VIDEO_EXTS};
use pixelthumbs_shell::render::{self, Source};
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Animations that would need more memory than this show their first frame only.
const MAX_ANIMATION_BYTES: usize = 256 * 1024 * 1024;

const SLIDE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "webp", "tga", "tif", "tiff", "qoi", "dds",
    "avif",
];

pub enum Media {
    Still(RgbaImage),
    /// Frames with their display time in milliseconds.
    Anim(Vec<(RgbaImage, u32)>),
    /// Drawn from live data (clock, system monitor).
    Text,
}

pub fn ext_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub fn is_video(path: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(path).as_str())
}

/// Load a picture, an animation, or a video's poster frame.
pub fn load(path: &Path) -> Option<Media> {
    if let Some(anim) = load_animation(path) {
        return Some(anim);
    }
    let img = render::load(&Source::Path(path.to_path_buf()), 1024)?;
    Some(Media::Still(img.into_rgba8()))
}

/// Like `load`, but animations collapse to their first frame.
pub fn load_still(path: &Path) -> Option<RgbaImage> {
    let img = render::load(&Source::Path(path.to_path_buf()), 1024)?;
    Some(img.into_rgba8())
}

fn load_animation(path: &Path) -> Option<Media> {
    let open = || File::open(path).ok().map(BufReader::new);
    let frames = match ext_of(path).as_str() {
        "gif" => GifDecoder::new(open()?).ok()?.into_frames(),
        "webp" => {
            let decoder = WebPDecoder::new(open()?).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames()
        }
        "png" => {
            let decoder = PngDecoder::new(open()?).ok()?;
            if !decoder.is_apng().ok()? {
                return None;
            }
            decoder.apng().ok()?.into_frames()
        }
        _ => return None,
    };
    collect(frames)
}

fn collect(frames: Frames) -> Option<Media> {
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for frame in frames {
        let Ok(frame) = frame else { break };
        let (num, den) = frame.delay().numer_denom_ms();
        let mut ms = if den == 0 { 0 } else { num / den };
        if ms <= 10 {
            ms = 100; // same convention browsers use for "as fast as possible" GIFs
        }
        let buffer = frame.into_buffer();
        bytes += buffer.as_raw().len();
        if bytes > MAX_ANIMATION_BYTES {
            return None;
        }
        out.push((buffer, ms));
    }
    (out.len() > 1).then_some(Media::Anim(out))
}

/// Picture files in a folder, sorted by name.
pub fn list_slides(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && SLIDE_EXTS.contains(&ext_of(p).as_str()))
        .collect();
    files.sort();
    files
}

/// A small random number; good enough for shuffling slides.
pub fn random(below: usize) -> usize {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut x = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    (x % below.max(1) as u64) as usize
}

/// A silent, looping video decoded by ffmpeg into raw frames.
pub struct VideoStream {
    child: Child,
    pub latest: Arc<Mutex<Option<Vec<u8>>>>,
    pub w: u32,
    pub h: u32,
}

impl VideoStream {
    /// Starts playback. Each decoded frame is stored in `latest` and announced
    /// to `hwnd` with `message`.
    pub fn start(path: &Path, w: u32, h: u32, fps: u32, hwnd: isize, message: u32) -> Option<Self> {
        let filter = format!("scale={w}:{h}:flags=bilinear,fps={}", fps.clamp(1, 60));
        let mut child = Command::new(ffmpeg_path())
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(["-stream_loop", "-1", "-re", "-i"])
            .arg(path)
            .args(["-an", "-sn", "-vf", &filter])
            .args(["-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let latest = Arc::new(Mutex::new(None));
        let shared = latest.clone();
        let frame_len = (w * h * 4) as usize;
        std::thread::spawn(move || {
            let mut frame = vec![0u8; frame_len];
            while stdout.read_exact(&mut frame).is_ok() {
                *shared.lock().unwrap() = Some(frame.clone());
                let target = HWND(hwnd as *mut std::ffi::c_void);
                if unsafe { PostMessageW(target, message, WPARAM(0), LPARAM(0)) }.is_err() {
                    break; // window is gone
                }
            }
        });
        Some(Self { child, latest, w, h })
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
