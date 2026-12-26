//! Shared constants and settings used by both the shell DLL and the CLI.

use std::path::PathBuf;
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

/// COM class for images. Runs in Explorer's isolated thumbnail host.
pub const CLSID_IMAGE: u128 = 0x7A3B5C1E_9D42_4F86_B1A7_3E5D8C2F6A91;
pub const CLSID_IMAGE_STR: &str = "{7A3B5C1E-9D42-4F86-B1A7-3E5D8C2F6A91}";

/// COM class for videos. Needs the real file path so ffmpeg can seek.
pub const CLSID_VIDEO: u128 = 0x7A3B5C1F_9D42_4F86_B1A7_3E5D8C2F6A92;
pub const CLSID_VIDEO_STR: &str = "{7A3B5C1F-9D42-4F86-B1A7-3E5D8C2F6A92}";

/// Formats decoded natively in Rust (anything that fails falls back to ffmpeg).
pub const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "webp", "tga", "tif", "tiff", "dds", "qoi",
    "ppm", "pgm", "pbm", "pnm", "hdr",
    // Decoded through ffmpeg:
    "avif", "jp2", "j2k", "psd", "jxl",
];

pub const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "avi", "mov", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts",
    "3gp", "ogv", "vob",
];

pub const SETTINGS_KEY: &str = r"Software\PixelThumbs";

/// Path to ffmpeg.exe: the one saved at install time, else whatever is on PATH.
pub fn ffmpeg_path() -> PathBuf {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(SETTINGS_KEY)
        .and_then(|k| k.get_value::<String, _>("FfmpegPath"))
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("ffmpeg.exe"))
}

/// Troubleshooting log. Off unless `Software\PixelThumbs\LogFile` names a file.
pub fn log(message: &str) {
    use std::io::Write;
    let Ok(path) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(SETTINGS_KEY)
        .and_then(|k| k.get_value::<String, _>("LogFile"))
    else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}] {}", std::process::id(), message);
    }
}
