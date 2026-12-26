//! pixelwidgets.exe: pictures, GIFs, videos, slideshows, a clock and a system
//! monitor pinned to the desktop, in the spirit of Windows 7 gadgets.
//!
//! - Drag a widget to move it, scroll the mouse wheel over it to resize.
//! - Click a GIF or video to play/pause it, a slideshow to skip ahead.
//! - Right-click a widget, the tray icon, or the desktop for the menu.
//! - Drop files or folders onto a widget to add them.

#![windows_subsystem = "windows"]

mod aero;
mod config;
mod draw;
mod install;
mod media;
mod settings_ui;

use config::{Autoplay, Config, Kind, Settings, Style, WidgetCfg};
use media::{Media, VideoStream};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Instant;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    FILETIME, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, DeleteObject, GetMonitorInfoW, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, FileOpenDialog, IFileOpenDialog,
    Shell_NotifyIconW, FOS_PICKFOLDERS, HDROP, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NOTIFYICONDATAW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("PixelWidgetsWindow");
pub const MAIN_TITLE: PCWSTR = w!("PixelWidgets");
const WM_TRAY: u32 = WM_APP + 1;
/// Commands sent by a second copy of the program (desktop menu, settings window).
pub const WM_EXT: u32 = WM_APP + 2;
const WM_VIDEO: u32 = WM_APP + 3;

pub const EXT_ADD_IMAGE: usize = 1;
pub const EXT_ADD_SLIDESHOW: usize = 2;
pub const EXT_ADD_CLOCK: usize = 3;
pub const EXT_ADD_STATS: usize = 4;
pub const EXT_SETTINGS: usize = 5;
pub const EXT_RELOAD: usize = 6;
pub const EXT_QUIT: usize = 7;

const CMD_PLAY: usize = 20;
const CMD_NEXT: usize = 21;
const CMD_BIGGER: usize = 22;
const CMD_SMALLER: usize = 23;
const CMD_REMOVE: usize = 24;
const CMD_LOCK: usize = 25;

/// Pictures this small are treated as pixel art: they resize in whole multiples.
const PIXEL_ART_MAX: u32 = 128;
const SNAP: i32 = 12;

struct Widget {
    hwnd: isize,
    cfg: WidgetCfg,
    media: Media,
    is_video: bool,
    /// Current animation frame.
    frame: usize,
    /// Flipped by clicking: pauses an autoplaying animation, or starts a click-to-play one.
    toggled: bool,
    /// Animation frames already scaled for the current size.
    scaled: Vec<Option<Vec<u8>>>,
    scaled_dims: (u32, u32),
    slides: Vec<PathBuf>,
    slide: usize,
    last_text: String,
    video: Option<VideoStream>,
}

#[derive(Clone, Copy)]
struct Drag {
    hwnd: isize,
    cursor: POINT,
    origin: POINT,
    moved: bool,
}

thread_local! {
    static WIDGETS: RefCell<Vec<Widget>> = const { RefCell::new(Vec::new()) };
    static CONFIG: RefCell<Config> = RefCell::new(Config::default());
    static MAIN: Cell<isize> = const { Cell::new(0) };
    static ON_TOP: Cell<bool> = const { Cell::new(false) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    /// (when, idle ticks, total ticks, percent)
    static CPU: Cell<Option<(Instant, u64, u64, u32)>> = const { Cell::new(None) };
}

fn hwnd_of(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

fn settings() -> Settings {
    CONFIG.with(|c| c.borrow().settings.clone())
}

/// Find the running copy's hidden main window.
pub fn running_instance() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, MAIN_TITLE).ok().filter(|h| !h.0.is_null()) }
}

fn message_box(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), MAIN_TITLE, MB_OK) };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ext = match args.first().map(String::as_str) {
        Some("--settings") => return settings_ui::run(),
        // Testing aid: pixelwidgets --render <clock|digital|stats|pixel> <size> <out.png>
        Some("--render") => {
            let mut s = Settings { clock_seconds: true, clock_date: true, ..Default::default() };
            let kind = match args.get(1).map(String::as_str) {
                Some("stats") => Kind::Stats,
                Some("digital") => {
                    s.clock_analog = false;
                    Kind::Clock
                }
                Some("pixel") => {
                    s.style = Style::Pixel;
                    Kind::Clock
                }
                _ => Kind::Clock,
            };
            let size = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(180);
            if kind == Kind::Stats {
                cpu_percent(); // first sample; the second gives a real reading
                std::thread::sleep(std::time::Duration::from_millis(1000));
            }
            let _ = live_image(kind, size, &s).save(args.get(3).map(String::as_str).unwrap_or("widget.png"));
            return;
        }
        Some("--install") => return run_install(),
        Some("--uninstall") => return run_uninstall(),
        Some("--add-image") => EXT_ADD_IMAGE,
        Some("--add-slideshow") => EXT_ADD_SLIDESHOW,
        Some("--add-clock") => EXT_ADD_CLOCK,
        Some("--add-stats") => EXT_ADD_STATS,
        Some("--reload") => EXT_RELOAD,
        Some("--quit") => EXT_QUIT,
        _ => 0,
    };

    unsafe {
        if let Some(existing) = running_instance() {
            if ext != 0 {
                // Let the running copy bring its file dialog to the front.
                let mut pid = 0u32;
                GetWindowThreadProcessId(existing, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(existing, WM_EXT, WPARAM(ext), LPARAM(0));
            }
            return;
        }
        if ext == EXT_QUIT || ext == EXT_RELOAD {
            return;
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&class);

        // Hidden window: owns the tray icon and the popup menus.
        let Ok(main) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            MAIN_TITLE,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            instance,
            None,
        ) else {
            return;
        };
        MAIN.set(main.0 as isize);
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        tray(true);

        let config = Config::load().unwrap_or_else(|| Config {
            // First run: start with a clock so there is something to grab.
            widgets: vec![WidgetCfg {
                id: 1,
                kind: Kind::Clock,
                path: String::new(),
                x: 80,
                y: 80,
                size: 0,
                seconds: 0,
            }],
            ..Default::default()
        });
        apply_config(config);
        for (i, arg) in args.iter().filter(|a| !a.starts_with("--")).enumerate() {
            let offset = 40 * i as i32;
            add_path(PathBuf::from(arg), 120 + offset, 120 + offset);
        }
        save_config();
        if ext != 0 {
            let _ = PostMessageW(main, WM_EXT, WPARAM(ext), LPARAM(0));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        save_config();
        WIDGETS.with(|w| w.borrow_mut().clear()); // stops any ffmpeg players
        tray(false);
    }
}

fn run_install() {
    unsafe {
        if let Some(existing) = running_instance() {
            let _ = PostMessageW(existing, WM_EXT, WPARAM(EXT_QUIT), LPARAM(0));
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
    }
    match install::install() {
        Ok(exe) => {
            let _ = std::process::Command::new(&exe).spawn();
            message_box(
                "PixelWidgets is installed.\n\n\
                 It starts with Windows, lives in the notification area, and has its own \
                 entry when you right-click the desktop.",
            );
        }
        Err(e) => message_box(&format!("Install failed: {e}")),
    }
}

fn run_uninstall() {
    unsafe {
        if let Some(existing) = running_instance() {
            let _ = PostMessageW(existing, WM_EXT, WPARAM(EXT_QUIT), LPARAM(0));
            std::thread::sleep(std::time::Duration::from_millis(1200));
        }
    }
    install::uninstall();
    message_box("PixelWidgets was removed. Your widgets and settings were kept.");
}

// ---------------------------------------------------------------- window procedure

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let raw = hwnd.0 as isize;
    let is_widget = raw != MAIN.get() && MAIN.get() != 0;
    match msg {
        WM_MOUSEACTIVATE if is_widget => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN if is_widget => {
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let origin = POINT { x: rect.left, y: rect.top };
            DRAG.set(Some(Drag { hwnd: raw, cursor, origin, moved: false }));
            SetCapture(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE if is_widget => {
            if let Some(mut drag) = DRAG.get().filter(|d| d.hwnd == raw) {
                let mut cursor = POINT::default();
                let _ = GetCursorPos(&mut cursor);
                let (dx, dy) = (cursor.x - drag.cursor.x, cursor.y - drag.cursor.y);
                if !drag.moved && (dx.abs() > 3 || dy.abs() > 3) {
                    drag.moved = true;
                    DRAG.set(Some(drag));
                }
                let s = settings();
                if drag.moved && !s.lock_widgets {
                    let mut rect = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut rect);
                    let (mut x, mut y) = (drag.origin.x + dx, drag.origin.y + dy);
                    if s.snap_to_edges {
                        (x, y) = snap(x, y, rect.right - rect.left, rect.bottom - rect.top, cursor);
                    }
                    let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP if is_widget => {
            let _ = ReleaseCapture();
            if let Some(drag) = DRAG.take().filter(|d| d.hwnd == raw) {
                if drag.moved {
                    save_config();
                } else {
                    click(raw);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP if is_widget => {
            show_menu(Some(raw));
            LRESULT(0)
        }
        WM_MOUSEWHEEL if is_widget => {
            let delta = (wparam.0 >> 16) as u16 as i16;
            resize(raw, delta > 0);
            LRESULT(0)
        }
        // Stay on the chosen layer: the desktop, or above everything.
        WM_WINDOWPOSCHANGING if is_widget => {
            let pos = lparam.0 as *mut WINDOWPOS;
            if !pos.is_null() {
                (*pos).hwndInsertAfter = if ON_TOP.get() { HWND_TOPMOST } else { HWND_BOTTOM };
            }
            LRESULT(0)
        }
        WM_TIMER if is_widget => {
            tick(raw);
            LRESULT(0)
        }
        WM_VIDEO if is_widget => {
            let frame = WIDGETS.with(|w| {
                let widgets = w.borrow();
                let video = widgets.iter().find(|x| x.hwnd == raw)?.video.as_ref()?;
                let data = video.latest.lock().unwrap().take()?;
                Some((video.w, video.h, data))
            });
            if let Some((w, h, data)) = frame {
                draw::present(hwnd, w, h, &data, settings().opacity);
            }
            LRESULT(0)
        }
        WM_DROPFILES if is_widget => {
            let drop = HDROP(wparam.0 as *mut c_void);
            let count = DragQueryFileW(drop, u32::MAX, None);
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            for i in 0..count {
                let mut buf = [0u16; 1024];
                let len = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
                add_path(path, at.x + 30 * i as i32, at.y + 30 * i as i32);
            }
            DragFinish(drop);
            save_config();
            LRESULT(0)
        }
        WM_TRAY => {
            match lparam.0 as u32 & 0xFFFF {
                WM_LBUTTONUP => handle_ext(EXT_SETTINGS),
                WM_RBUTTONUP => show_menu(None),
                _ => {}
            }
            LRESULT(0)
        }
        WM_EXT => {
            handle_ext(wparam.0);
            LRESULT(0)
        }
        _ => {
            // Explorer restarted: put the tray icon back.
            if msg == TASKBAR_CREATED.get() && msg != 0 && !is_widget {
                tray(true);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

/// Stick to the edges of the screen's work area when close to them.
unsafe fn snap(mut x: i32, mut y: i32, w: i32, h: i32, cursor: POINT) -> (i32, i32) {
    let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        let area = info.rcWork;
        if (x - area.left).abs() < SNAP {
            x = area.left;
        } else if (x + w - area.right).abs() < SNAP {
            x = area.right - w;
        }
        if (y - area.top).abs() < SNAP {
            y = area.top;
        } else if (y + h - area.bottom).abs() < SNAP {
            y = area.bottom - h;
        }
    }
    (x, y)
}

unsafe fn handle_ext(cmd: usize) {
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    match cmd {
        EXT_ADD_IMAGE => {
            for (i, path) in pick_files().into_iter().enumerate() {
                let offset = 30 * i as i32;
                add_new(Kind::Image, path.to_string_lossy().into_owned(), at.x + offset, at.y + offset);
            }
        }
        EXT_ADD_SLIDESHOW => {
            if let Some(folder) = pick_folder() {
                if !add_new(Kind::Slideshow, folder.to_string_lossy().into_owned(), at.x, at.y) {
                    message_box("That folder has no pictures PixelWidgets can show.");
                }
            }
        }
        EXT_ADD_CLOCK => {
            add_new(Kind::Clock, String::new(), at.x, at.y);
        }
        EXT_ADD_STATS => {
            add_new(Kind::Stats, String::new(), at.x, at.y);
        }
        EXT_SETTINGS => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--settings").spawn();
            }
        }
        EXT_RELOAD => {
            if let Some(config) = Config::load() {
                apply_config(config);
            }
        }
        EXT_QUIT => PostQuitMessage(0),
        _ => {}
    }
    if (EXT_ADD_IMAGE..=EXT_ADD_STATS).contains(&cmd) {
        save_config();
    }
}

// ---------------------------------------------------------------- widgets

/// Bring the windows in line with a config (startup, and after the settings window saves).
unsafe fn apply_config(new: Config) {
    CONFIG.with(|c| c.borrow_mut().settings = new.settings.clone());
    ON_TOP.set(new.settings.always_on_top);

    let same = |w: &Widget, n: &WidgetCfg| n.id == w.cfg.id && n.kind == w.cfg.kind && n.path == w.cfg.path;
    let stale: Vec<isize> = WIDGETS.with(|w| {
        w.borrow().iter().filter(|x| !new.widgets.iter().any(|n| same(x, n))).map(|x| x.hwnd).collect()
    });
    for hwnd in stale {
        destroy(hwnd);
    }
    for cfg in &new.widgets {
        let existing = WIDGETS.with(|w| {
            let mut widgets = w.borrow_mut();
            let widget = widgets.iter_mut().find(|x| x.cfg.id == cfg.id)?;
            let size = if cfg.size == 0 { widget.cfg.size } else { cfg.size };
            widget.cfg = WidgetCfg { size, ..cfg.clone() };
            widget.scaled.clear();
            Some(widget.hwnd)
        });
        match existing {
            Some(raw) => {
                let _ = SetWindowPos(hwnd_of(raw), None, cfg.x, cfg.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                restart_video(raw);
                redraw(raw);
                set_timer(raw);
            }
            None => {
                create_widget(cfg.clone());
            }
        }
    }
    let all: Vec<isize> = WIDGETS.with(|w| w.borrow().iter().map(|x| x.hwnd).collect());
    let layer = if ON_TOP.get() { HWND_TOPMOST } else { HWND_BOTTOM };
    for raw in all {
        let _ = SetWindowPos(hwnd_of(raw), layer, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn default_size(media: &Media) -> u32 {
    let img = match media {
        Media::Text => return draw::TEXT_UNIT * 10,
        Media::Still(img) => img,
        Media::Anim(frames) => &frames[0].0,
    };
    let longest = img.width().max(img.height()).max(1);
    if longest <= PIXEL_ART_MAX {
        longest * (PIXEL_ART_MAX / longest)
    } else {
        longest.min(400)
    }
}

/// Create the window for a widget. Returns false if its file could not be loaded.
unsafe fn create_widget(mut cfg: WidgetCfg) -> bool {
    let path = PathBuf::from(&cfg.path);
    let (media, slides, is_video) = match cfg.kind {
        Kind::Image => match media::load(&path) {
            Some(m) => (m, Vec::new(), media::is_video(&path)),
            None => return false,
        },
        Kind::Slideshow => {
            let slides = media::list_slides(&path);
            match slides.iter().find_map(|p| media::load_still(p)) {
                Some(first) => (Media::Still(first), slides, false),
                None => return false,
            }
        }
        Kind::Clock | Kind::Stats => (Media::Text, Vec::new(), false),
    };
    if cfg.size == 0 {
        cfg.size = match (cfg.kind, settings().style) {
            (Kind::Slideshow, _) => 400,
            (Kind::Clock, Style::Aero) => 180,
            (Kind::Stats, Style::Aero) => 260,
            _ => default_size(&media),
        };
    }

    // Owned by the desktop window, so "Show desktop" (Win+D) leaves it visible.
    let desktop = FindWindowW(w!("Progman"), PCWSTR::null()).unwrap_or_default();
    let instance = GetModuleHandleW(None).unwrap_or_default();
    let Ok(hwnd) = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        CLASS,
        w!("PixelWidget"),
        WS_POPUP,
        cfg.x,
        cfg.y,
        1,
        1,
        desktop,
        None,
        instance,
        None,
    ) else {
        return false;
    };
    let raw = hwnd.0 as isize;
    WIDGETS.with(|w| {
        w.borrow_mut().push(Widget {
            hwnd: raw,
            cfg,
            media,
            is_video,
            frame: 0,
            toggled: false,
            scaled: Vec::new(),
            scaled_dims: (0, 0),
            slides,
            slide: 0,
            last_text: String::new(),
            video: None,
        })
    });
    redraw(raw);
    DragAcceptFiles(hwnd, true);
    set_timer(raw);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    if is_video && settings().video_autoplay {
        toggle_video(raw);
    }
    true
}

unsafe fn add_new(kind: Kind, path: String, x: i32, y: i32) -> bool {
    let id = WIDGETS.with(|w| w.borrow().iter().map(|x| x.cfg.id).max().unwrap_or(0)) + 1;
    create_widget(WidgetCfg { id, kind, path, x, y, size: 0, seconds: 0 })
}

/// Add a dropped or command-line path: folders become slideshows.
unsafe fn add_path(path: PathBuf, x: i32, y: i32) -> bool {
    let kind = if path.is_dir() { Kind::Slideshow } else { Kind::Image };
    add_new(kind, path.to_string_lossy().into_owned(), x, y)
}

unsafe fn destroy(raw: isize) {
    let removed = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let index = widgets.iter().position(|x| x.hwnd == raw)?;
        Some(widgets.remove(index))
    });
    drop(removed);
    let _ = DestroyWindow(hwnd_of(raw));
}

unsafe fn redraw(raw: isize) {
    let s = settings();
    let frame = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let x = widgets.iter_mut().find(|x| x.hwnd == raw)?;
        if x.video.is_some() {
            return None; // the video stream paints this window
        }
        let size = x.cfg.size;
        Some(match &x.media {
            Media::Text => {
                x.last_text = text_lines(x.cfg.kind, &s).join("\n");
                let img = live_image(x.cfg.kind, size, &s);
                (img.width(), img.height(), draw::to_bgra(&img))
            }
            Media::Still(src) => {
                let img = draw::compose_image(src, size);
                (img.width(), img.height(), draw::to_bgra(&img))
            }
            Media::Anim(frames) => {
                let index = x.frame % frames.len();
                let (fw, fh) = frames[index].0.dimensions();
                let dims = draw::scaled_dims(fw, fh, size);
                if x.scaled.len() != frames.len() || x.scaled_dims != dims {
                    x.scaled = vec![None; frames.len()];
                    x.scaled_dims = dims;
                }
                if x.scaled[index].is_none() {
                    x.scaled[index] = Some(draw::to_bgra(&draw::compose_image(&frames[index].0, size)));
                }
                (dims.0, dims.1, x.scaled[index].clone().unwrap_or_default())
            }
        })
    });
    if let Some((w, h, data)) = frame {
        draw::present(hwnd_of(raw), w, h, &data, s.opacity);
    }
}

/// Start, retime or stop the widget's timer to match what it shows.
unsafe fn set_timer(raw: isize) {
    let s = settings();
    let ms = WIDGETS.with(|w| {
        let widgets = w.borrow();
        let Some(x) = widgets.iter().find(|x| x.hwnd == raw) else { return 0 };
        match (&x.media, x.cfg.kind) {
            (Media::Text, Kind::Clock) => {
                if s.clock_seconds {
                    250
                } else {
                    1000
                }
            }
            (Media::Text, _) => 1000,
            (Media::Anim(frames), _) => frames[x.frame % frames.len()].1,
            (_, Kind::Slideshow) => {
                let seconds = if x.cfg.seconds > 0 { x.cfg.seconds } else { s.slideshow_seconds };
                seconds.clamp(1, 86_400) * 1000
            }
            _ => 0,
        }
    });
    if ms > 0 {
        SetTimer(hwnd_of(raw), 1, ms, None);
    } else {
        let _ = KillTimer(hwnd_of(raw), 1);
    }
}

enum Tick {
    Nothing,
    Redraw,
    /// Show the next animation frame, then wait this long.
    Frame(u32),
    /// Animation is paused; check again shortly.
    Idle,
    Slide,
}

unsafe fn tick(raw: isize) {
    let s = settings();
    let desktop = desktop_focused();
    let action = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let Some(x) = widgets.iter_mut().find(|x| x.hwnd == raw) else { return Tick::Nothing };
        match &x.media {
            Media::Text => {
                if text_lines(x.cfg.kind, &s).join("\n") != x.last_text {
                    Tick::Redraw
                } else {
                    Tick::Nothing
                }
            }
            Media::Anim(frames) => {
                let play = match s.gif_autoplay {
                    Autoplay::Always => !x.toggled,
                    Autoplay::Desktop => !x.toggled && desktop,
                    Autoplay::Never => x.toggled,
                };
                if play {
                    x.frame = (x.frame + 1) % frames.len();
                    Tick::Frame(frames[x.frame].1)
                } else {
                    Tick::Idle
                }
            }
            Media::Still(_) if x.cfg.kind == Kind::Slideshow => Tick::Slide,
            Media::Still(_) => Tick::Nothing,
        }
    });
    match action {
        Tick::Nothing => {}
        Tick::Redraw => redraw(raw),
        Tick::Frame(ms) => {
            redraw(raw);
            SetTimer(hwnd_of(raw), 1, ms.max(15), None);
        }
        Tick::Idle => {
            SetTimer(hwnd_of(raw), 1, 300, None);
        }
        Tick::Slide => next_slide(raw),
    }
}

/// True while the desktop (or one of our widgets) is the focused window.
unsafe fn desktop_focused() -> bool {
    let foreground = GetForegroundWindow();
    if foreground.0.is_null() {
        return true;
    }
    let mut buf = [0u16; 64];
    let len = GetClassNameW(foreground, &mut buf) as usize;
    let class = String::from_utf16_lossy(&buf[..len]);
    matches!(class.as_str(), "Progman" | "WorkerW" | "PixelWidgetsWindow")
}

unsafe fn next_slide(raw: isize) {
    let shuffle = settings().slideshow_shuffle;
    let next = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let x = widgets.iter_mut().find(|x| x.hwnd == raw)?;
        // Re-read the folder so pictures added later join the rotation.
        let fresh = media::list_slides(&PathBuf::from(&x.cfg.path));
        if !fresh.is_empty() {
            x.slides = fresh;
        }
        let count = x.slides.len();
        if count == 0 {
            return None;
        }
        x.slide = if shuffle && count > 1 {
            let pick = media::random(count);
            if pick == x.slide {
                (pick + 1) % count
            } else {
                pick
            }
        } else {
            (x.slide + 1) % count
        };
        Some(x.slides[x.slide].clone())
    });
    let Some(image) = next.and_then(|p| media::load_still(&p)) else { return };
    WIDGETS.with(|w| {
        if let Some(x) = w.borrow_mut().iter_mut().find(|x| x.hwnd == raw) {
            x.media = Media::Still(image);
        }
    });
    redraw(raw);
}

unsafe fn toggle_video(raw: isize) {
    let start = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let x = widgets.iter_mut().find(|x| x.hwnd == raw)?;
        if x.video.take().is_some() {
            return None; // was playing: now stopped
        }
        let Media::Still(poster) = &x.media else { return None };
        let (w, h) = draw::scaled_dims(poster.width(), poster.height(), x.cfg.size);
        Some((PathBuf::from(&x.cfg.path), w, h))
    });
    match start {
        Some((path, w, h)) => {
            let stream = VideoStream::start(&path, w, h, settings().video_fps, raw, WM_VIDEO);
            WIDGETS.with(|ws| {
                if let Some(x) = ws.borrow_mut().iter_mut().find(|x| x.hwnd == raw) {
                    x.video = stream;
                }
            });
        }
        None => redraw(raw),
    }
}

/// After a resize or settings change, restart a playing video at the new size.
unsafe fn restart_video(raw: isize) {
    let playing = WIDGETS.with(|w| w.borrow().iter().any(|x| x.hwnd == raw && x.video.is_some()));
    if playing {
        toggle_video(raw);
        toggle_video(raw);
    }
}

unsafe fn click(raw: isize) {
    let (is_video, is_anim, is_slideshow) = WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        match widgets.iter_mut().find(|x| x.hwnd == raw) {
            Some(x) => {
                let anim = matches!(x.media, Media::Anim(_));
                if anim {
                    x.toggled = !x.toggled;
                }
                (x.is_video, anim, x.cfg.kind == Kind::Slideshow)
            }
            None => (false, false, false),
        }
    });
    if is_video {
        toggle_video(raw);
    } else if is_anim {
        SetTimer(hwnd_of(raw), 1, 15, None);
    } else if is_slideshow {
        next_slide(raw);
        set_timer(raw);
    }
}

unsafe fn resize(raw: isize, bigger: bool) {
    let pixel_style = settings().style == Style::Pixel;
    WIDGETS.with(|w| {
        let mut widgets = w.borrow_mut();
        let Some(x) = widgets.iter_mut().find(|x| x.hwnd == raw) else { return };
        // Pixel art and text move in whole multiples so they stay crisp.
        let unit = match (&x.media, x.cfg.kind) {
            (Media::Text, _) => Some(draw::TEXT_UNIT).filter(|_| pixel_style),
            (Media::Still(img), Kind::Image) if !x.is_video => {
                Some(img.width().max(img.height()).max(1)).filter(|l| *l <= PIXEL_ART_MAX)
            }
            (Media::Anim(frames), _) => {
                let (fw, fh) = frames[0].0.dimensions();
                Some(fw.max(fh).max(1)).filter(|l| *l <= PIXEL_ART_MAX)
            }
            _ => None,
        };
        x.cfg.size = match unit {
            Some(unit) => {
                let k = (x.cfg.size / unit).max(1);
                let k = if bigger { k + 1 } else { k.saturating_sub(1).max(1) };
                (unit * k).min(4096.max(unit))
            }
            None => {
                let s = x.cfg.size as f32 * if bigger { 1.1 } else { 1.0 / 1.1 };
                (s.round() as u32).clamp(32, 4096)
            }
        };
        x.scaled.clear();
    });
    restart_video(raw);
    redraw(raw);
    save_config();
}

// ---------------------------------------------------------------- live text

/// "FRI 25 DEC" -> "Fri 25 Dec"
fn title_case(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_string() + &chars.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Draw the clock or system monitor in the chosen style.
fn live_image(kind: Kind, size: u32, s: &Settings) -> image::RgbaImage {
    let ink = draw::parse_hex(&s.text_color, [255, 255, 255]);
    let panel = draw::parse_hex(&s.panel_color, [22, 22, 30]);
    let lines = text_lines(kind, s);
    if s.style == Style::Pixel {
        return draw::compose_text(&lines, size, ink, panel, s.panel_opacity);
    }
    match kind {
        Kind::Stats => aero::meters(size, cpu_percent(), memory_percent()),
        _ => {
            let date = lines.get(1).map(|d| title_case(d));
            if s.clock_analog {
                let t = unsafe { GetLocalTime() };
                aero::clock(size, t.wHour as u32, t.wMinute as u32, t.wSecond as u32, s.clock_seconds, date.as_deref())
            } else {
                aero::digital(size, &lines[0], date.as_deref(), ink, panel, s.panel_opacity)
            }
        }
    }
}

fn text_lines(kind: Kind, s: &Settings) -> Vec<String> {
    match kind {
        Kind::Stats => vec![format!("CPU {}%", cpu_percent()), format!("RAM {}%", memory_percent())],
        _ => {
            let t = unsafe { GetLocalTime() };
            let mut time = if s.clock_24h {
                format!("{:02}:{:02}", t.wHour, t.wMinute)
            } else {
                let hour = match t.wHour % 12 {
                    0 => 12,
                    h => h,
                };
                format!("{}:{:02}", hour, t.wMinute)
            };
            if s.clock_seconds {
                time += &format!(":{:02}", t.wSecond);
            }
            let mut lines = vec![time];
            if s.clock_date {
                const DAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
                const MONTHS: [&str; 12] =
                    ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
                lines.push(format!(
                    "{} {} {}",
                    DAYS[t.wDayOfWeek as usize % 7],
                    t.wDay,
                    MONTHS[(t.wMonth as usize + 11) % 12]
                ));
            }
            lines
        }
    }
}

fn filetime(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

/// Processor use since the last sample, refreshed at most about once a second.
fn cpu_percent() -> u32 {
    let previous = CPU.get();
    if let Some((when, _, _, percent)) = previous {
        if when.elapsed().as_millis() < 900 {
            return percent;
        }
    }
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
        return 0;
    }
    let idle = filetime(idle);
    let total = filetime(kernel) + filetime(user); // kernel time includes idle
    let percent = match previous {
        Some((_, last_idle, last_total, _)) if total > last_total => {
            let busy = (total - last_total).saturating_sub(idle - last_idle);
            (busy * 100 / (total - last_total)) as u32
        }
        _ => 0,
    };
    CPU.set(Some((Instant::now(), idle, total, percent)));
    percent
}

fn memory_percent() -> u32 {
    let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.dwMemoryLoad,
        Err(_) => 0,
    }
}

// ---------------------------------------------------------------- menu, dialogs, tray

unsafe fn show_menu(target: Option<isize>) {
    let (is_playable, is_slideshow) = WIDGETS.with(|w| {
        let widgets = w.borrow();
        match target.and_then(|t| widgets.iter().find(|x| x.hwnd == t)) {
            Some(x) => (x.is_video || matches!(x.media, Media::Anim(_)), x.cfg.kind == Kind::Slideshow),
            None => (false, false),
        }
    });
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |id: usize, text: PCWSTR| {
        let _ = AppendMenuW(menu, MF_STRING, id, text);
    };
    let separator = || {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    };
    add(EXT_ADD_IMAGE, w!("Add image, GIF or video..."));
    add(EXT_ADD_SLIDESHOW, w!("Add slideshow folder..."));
    add(EXT_ADD_CLOCK, w!("Add clock"));
    add(EXT_ADD_STATS, w!("Add system monitor"));
    if target.is_some() {
        separator();
        if is_playable {
            add(CMD_PLAY, w!("Play / pause\t(click)"));
        }
        if is_slideshow {
            add(CMD_NEXT, w!("Next picture\t(click)"));
        }
        add(CMD_BIGGER, w!("Bigger\t(wheel up)"));
        add(CMD_SMALLER, w!("Smaller\t(wheel down)"));
        add(CMD_REMOVE, w!("Remove this widget"));
    }
    separator();
    let lock = if settings().lock_widgets { MF_STRING | MF_CHECKED } else { MF_STRING };
    let _ = AppendMenuW(menu, lock, CMD_LOCK, w!("Lock widgets in place"));
    add(EXT_SETTINGS, w!("Settings..."));
    add(EXT_QUIT, w!("Exit PixelWidgets"));

    let main = hwnd_of(MAIN.get());
    let mut at = POINT::default();
    let _ = GetCursorPos(&mut at);
    // Needed so the menu closes when you click elsewhere.
    let _ = SetForegroundWindow(main);
    let chosen =
        TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, main, None).0 as usize;
    let _ = DestroyMenu(menu);

    match (chosen, target) {
        (CMD_PLAY, Some(t)) | (CMD_NEXT, Some(t)) => click(t),
        (CMD_BIGGER, Some(t)) => resize(t, true),
        (CMD_SMALLER, Some(t)) => resize(t, false),
        (CMD_REMOVE, Some(t)) => {
            destroy(t);
            save_config();
        }
        (CMD_LOCK, _) => {
            CONFIG.with(|c| {
                let mut config = c.borrow_mut();
                config.settings.lock_widgets = !config.settings.lock_widgets;
            });
            save_config();
        }
        (0, _) => {}
        (other, _) => handle_ext(other),
    }
}

unsafe fn pick_files() -> Vec<PathBuf> {
    let filter: Vec<u16> = "Images and videos\0*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.webp;*.tga;*.tif;*.tiff;*.dds;*.qoi;*.avif;*.psd;*.mp4;*.mkv;*.webm;*.mov;*.avi;*.m4v;*.wmv\0All files\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut buf = vec![0u16; 16 * 1024];
    let main = hwnd_of(MAIN.get());
    let _ = SetForegroundWindow(main);
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: main,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT,
        ..Default::default()
    };
    if !GetOpenFileNameW(&mut dialog).as_bool() {
        return Vec::new();
    }
    // One file: "full\path". Several: "folder", "name1", "name2", ...
    let parts: Vec<String> = buf
        .split(|c| *c == 0)
        .take_while(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    match parts.as_slice() {
        [] => Vec::new(),
        [single] => vec![PathBuf::from(single)],
        [folder, names @ ..] => names.iter().map(|n| PathBuf::from(folder).join(n)).collect(),
    }
}

unsafe fn pick_folder() -> Option<PathBuf> {
    let main = hwnd_of(MAIN.get());
    let _ = SetForegroundWindow(main);
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let options = dialog.GetOptions().ok()?;
    dialog.SetOptions(options | FOS_PICKFOLDERS).ok()?;
    dialog.Show(main).ok()?;
    let item = dialog.GetResult().ok()?;
    let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok().map(PathBuf::from);
    CoTaskMemFree(Some(name.0 as *const c_void));
    path
}

/// A small four-tile icon drawn in code, so the program needs no icon file.
unsafe fn make_icon() -> HICON {
    let mut art = image::RgbaImage::new(16, 16);
    let tiles = [
        (2, 2, [0xff, 0x8a, 0x3d]),
        (9, 2, [0x66, 0xec, 0xe8]),
        (2, 9, [0x5f, 0xc8, 0x8f]),
        (9, 9, [0xff, 0x9a, 0xe4]),
    ];
    for (left, top, c) in tiles {
        for y in top..top + 5 {
            for x in left..left + 5 {
                art.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
            }
        }
    }
    let art = image::imageops::resize(&art, 32, 32, image::imageops::FilterType::Nearest);
    let fallback = || LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
    let Ok((color, _)) = pixelthumbs_shell::to_hbitmap(&art) else { return fallback() };
    let mask = CreateBitmap(32, 32, 1, 1, None);
    let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info);
    let _ = DeleteObject(color);
    let _ = DeleteObject(mask);
    icon.unwrap_or_else(|_| fallback())
}

unsafe fn tray(add: bool) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd_of(MAIN.get()),
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: if add { make_icon() } else { HICON::default() },
        ..Default::default()
    };
    for (slot, c) in data.szTip.iter_mut().zip("PixelWidgets".encode_utf16()) {
        *slot = c;
    }
    let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
}

// ---------------------------------------------------------------- saved layout

unsafe fn save_config() {
    let widgets: Vec<WidgetCfg> = WIDGETS.with(|w| {
        w.borrow_mut()
            .iter_mut()
            .map(|x| {
                let mut rect = RECT::default();
                if GetWindowRect(hwnd_of(x.hwnd), &mut rect).is_ok() {
                    x.cfg.x = rect.left;
                    x.cfg.y = rect.top;
                }
                x.cfg.clone()
            })
            .collect()
    });
    CONFIG.with(|c| {
        let mut config = c.borrow_mut();
        config.widgets = widgets;
        config.save();
    });
}
