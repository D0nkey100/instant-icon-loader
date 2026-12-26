//! Settings and widget layout, stored as TOML in %APPDATA%\PixelWidgets\config.toml.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Autoplay {
    /// Animate all the time.
    Always,
    /// Animate only while the desktop itself is focused.
    Desktop,
    /// Animate only after a click.
    Never,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Glossy dials and glass, like Windows 7 gadgets.
    Aero,
    /// Chunky pixel text on a flat panel.
    Pixel,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    /// Look of the clock and system monitor.
    pub style: Style,
    /// Aero style only: a round clock face instead of digits.
    pub clock_analog: bool,
    pub lock_widgets: bool,
    pub snap_to_edges: bool,
    /// Whole-widget opacity, percent.
    pub opacity: u8,
    pub always_on_top: bool,

    pub gif_autoplay: Autoplay,
    pub video_autoplay: bool,
    pub video_fps: u32,

    pub slideshow_seconds: u32,
    pub slideshow_shuffle: bool,

    pub clock_24h: bool,
    pub clock_seconds: bool,
    pub clock_date: bool,

    /// "#rrggbb" colours for the clock and system monitor.
    pub text_color: String,
    pub panel_color: String,
    pub panel_opacity: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: Style::Aero,
            clock_analog: true,
            lock_widgets: false,
            snap_to_edges: true,
            opacity: 100,
            always_on_top: false,
            gif_autoplay: Autoplay::Desktop,
            video_autoplay: false,
            video_fps: 30,
            slideshow_seconds: 30,
            slideshow_shuffle: false,
            clock_24h: false,
            clock_seconds: false,
            clock_date: false,
            text_color: "#ffffff".into(),
            panel_color: "#16161e".into(),
            panel_opacity: 85,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A picture, animated GIF/WebP/APNG, or video.
    Image,
    /// A folder of pictures shown one after another.
    Slideshow,
    Clock,
    /// Processor and memory use.
    Stats,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct WidgetCfg {
    pub id: u32,
    pub kind: Kind,
    #[serde(default)]
    pub path: String,
    pub x: i32,
    pub y: i32,
    /// Longest side in screen pixels; 0 picks a sensible size on first show.
    pub size: u32,
    /// Slideshow interval; 0 uses the global setting.
    #[serde(default)]
    pub seconds: u32,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    pub settings: Settings,
    #[serde(rename = "widget")]
    pub widgets: Vec<WidgetCfg>,
}

pub fn dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PIXELWIDGETS_DIR") {
        return Some(PathBuf::from(p));
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("PixelWidgets"))
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("config.toml"))
}

impl Config {
    /// Returns the saved config, or None when there isn't one yet (first run).
    pub fn load() -> Option<Config> {
        let text = std::fs::read_to_string(path()?).ok()?;
        toml::from_str(&text).ok()
    }

    pub fn save(&self) {
        let (Some(dir), Some(path)) = (dir(), path()) else { return };
        let _ = std::fs::create_dir_all(dir);
        if let Ok(text) = toml::to_string_pretty(self) {
            // Write then rename, so a reader never sees a half-written file.
            let tmp = path.with_extension("toml.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}
