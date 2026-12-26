//! The settings window (`pixelwidgets.exe --settings`).
//!
//! It runs as its own process so the always-running widget host stays small.
//! Every change is written to config.toml at once and the host is told to reload.

use crate::config::{self, Autoplay, Config, Kind, Settings, Style};
use crate::{draw, install};
use eframe::egui::{self, Color32, RichText};
use std::path::Path;
use std::time::{Duration, Instant};

const TITLE: &str = "PixelWidgets Settings";

// Palette shared with the music player's settings page.
const WINDOW: Color32 = Color32::from_rgb(0x12, 0x13, 0x16);
const SIDEBAR: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x0e);
const PANEL: Color32 = Color32::from_rgb(0x1c, 0x1e, 0x23);
const RAISED: Color32 = Color32::from_rgb(0x26, 0x28, 0x2f);
const HOVER: Color32 = Color32::from_rgb(0x30, 0x33, 0x3b);
const LINE: Color32 = Color32::from_rgb(0x2a, 0x2c, 0x33);
const TEXT: Color32 = Color32::from_rgb(0xea, 0xea, 0xed);
const MUTED: Color32 = Color32::from_rgb(0x9a, 0x9d, 0xa6);
const ACCENT: Color32 = Color32::from_rgb(0xff, 0x8a, 0x3d);
const ON_ACCENT: Color32 = Color32::from_rgb(0x16, 0x11, 0x0c);
const BAD: Color32 = Color32::from_rgb(0xff, 0x76, 0x76);

#[derive(Clone, Copy, PartialEq)]
enum Section {
    General,
    Widgets,
    Playback,
    Slideshow,
    Clock,
    About,
}

struct App {
    cfg: Config,
    section: Section,
    autostart: bool,
    desktop_menu: bool,
    last_poll: Instant,
}

pub fn run() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([780.0, 560.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };
    let _ = eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(App {
                cfg: Config::load().unwrap_or_default(),
                section: Section::General,
                autostart: install::autostart_enabled(),
                desktop_menu: install::desktop_menu_enabled(),
                last_poll: Instant::now(),
            }))
        }),
    );
}

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = WINDOW;
    v.window_fill = PANEL;
    v.extreme_bg_color = SIDEBAR;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = egui::Stroke::new(1.0_f32, ON_ACCENT);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, LINE);
    v.widgets.inactive.bg_fill = RAISED;
    v.widgets.inactive.weak_bg_fill = RAISED;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(0x5a, 0x5d, 0x66));
    v.widgets.hovered.bg_fill = HOVER;
    v.widgets.hovered.weak_bg_fill = HOVER;
    v.widgets.active.bg_fill = ACCENT;
    v.widgets.active.weak_bg_fill = ACCENT;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = egui::Rounding::same(8.0);
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.slider_width = 180.0;
    });
}

/// Ask the widget host to do something; starts it if it isn't running.
fn host(flag: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(flag).spawn();
    }
}

/// One settings row: title and explanation on the left, control on the right.
fn row(ui: &mut egui::Ui, title: &str, about: &str, control: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::none().fill(PANEL).rounding(12.0).inner_margin(14.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(14.0));
                if !about.is_empty() {
                    ui.label(RichText::new(about).size(12.0).color(MUTED));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
        });
    });
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(24.0).strong());
    ui.add_space(6.0);
}

fn colour(ui: &mut egui::Ui, value: &mut String) {
    let mut rgb = draw::parse_hex(value, [255, 255, 255]);
    if ui.color_edit_button_srgb(&mut rgb).changed() {
        *value = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
    }
}

fn interval_label(seconds: u32) -> String {
    match seconds {
        0 => "Use the default".into(),
        s if s < 60 => format!("{s} seconds"),
        s if s % 3600 == 0 => format!("{} hour(s)", s / 3600),
        s if s % 60 == 0 => format!("{} minute(s)", s / 60),
        s => format!("{s} seconds"),
    }
}

fn interval_picker(ui: &mut egui::Ui, id: impl std::hash::Hash, value: &mut u32, allow_default: bool) {
    egui::ComboBox::from_id_salt(id).selected_text(interval_label(*value)).show_ui(ui, |ui| {
        if allow_default {
            ui.selectable_value(value, 0, interval_label(0));
        }
        for choice in [5, 10, 30, 60, 300, 900, 3600] {
            ui.selectable_value(value, choice, interval_label(choice));
        }
    });
}

impl App {
    /// Write what changed and tell the widget host. Positions always come from
    /// disk, because the host owns them (you may have dragged a widget since).
    fn commit(&mut self, remove: Option<u32>) {
        let mut disk = Config::load().unwrap_or_default();
        disk.settings = self.cfg.settings.clone();
        for widget in &mut disk.widgets {
            if let Some(mine) = self.cfg.widgets.iter().find(|w| w.id == widget.id) {
                widget.size = mine.size;
                widget.seconds = mine.seconds;
            }
        }
        if let Some(id) = remove {
            disk.widgets.retain(|w| w.id != id);
        }
        disk.save();
        self.cfg = disk;
        host("--reload");
    }

    fn general(&mut self, ui: &mut egui::Ui) {
        heading(ui, "General");
        row(ui, "Start with Windows", "Show your widgets as soon as you sign in.", |ui| {
            if ui.checkbox(&mut self.autostart, "").changed() {
                install::set_autostart(self.autostart);
            }
        });
        row(ui, "Desktop right-click menu", "Adds a PixelWidgets entry when you right-click the desktop.", |ui| {
            if ui.checkbox(&mut self.desktop_menu, "").changed() {
                install::set_desktop_menu(self.desktop_menu);
            }
        });
        let s = &mut self.cfg.settings;
        row(ui, "Lock widgets in place", "Stops widgets from being dragged by accident.", |ui| {
            ui.checkbox(&mut s.lock_widgets, "");
        });
        row(ui, "Snap to screen edges", "Widgets stick to the edge of the screen when dragged close.", |ui| {
            ui.checkbox(&mut s.snap_to_edges, "");
        });
        row(ui, "Keep widgets on top", "Off: widgets sit on the desktop, under your windows.", |ui| {
            ui.checkbox(&mut s.always_on_top, "");
        });
        row(ui, "Opacity", "How solid every widget looks.", |ui| {
            ui.add(egui::Slider::new(&mut s.opacity, 20..=100).suffix("%"));
        });
    }

    fn widgets(&mut self, ui: &mut egui::Ui) -> Option<u32> {
        heading(ui, "Widgets");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add image, GIF or video").clicked() {
                host("--add-image");
            }
            if ui.button("Add slideshow folder").clicked() {
                host("--add-slideshow");
            }
            if ui.button("Add clock").clicked() {
                host("--add-clock");
            }
            if ui.button("Add system monitor").clicked() {
                host("--add-stats");
            }
        });
        ui.add_space(4.0);
        if self.cfg.widgets.is_empty() {
            ui.label(RichText::new("No widgets yet.").color(MUTED));
        }
        let mut remove = None;
        for widget in &mut self.cfg.widgets {
            let name = match widget.kind {
                Kind::Clock => "Clock".to_string(),
                Kind::Stats => "System monitor".to_string(),
                Kind::Image | Kind::Slideshow => Path::new(&widget.path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| widget.path.clone()),
            };
            let about = match widget.kind {
                Kind::Image => "Picture, animation or video",
                Kind::Slideshow => "Slideshow folder",
                Kind::Clock => "Time, with optional seconds and date",
                Kind::Stats => "Processor and memory use",
            };
            row(ui, &name, about, |ui| {
                if ui.button(RichText::new("Remove").color(BAD)).clicked() {
                    remove = Some(widget.id);
                }
                ui.add(egui::DragValue::new(&mut widget.size).range(16..=4096).suffix(" px"));
                ui.label(RichText::new("Size").color(MUTED));
                if widget.kind == Kind::Slideshow {
                    interval_picker(ui, ("interval", widget.id), &mut widget.seconds, true);
                }
            });
        }
        remove
    }

    fn playback(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Playback");
        let s = &mut self.cfg.settings;
        row(ui, "Animated pictures", "GIF, animated WebP and APNG. Click one to pause or play it.", |ui| {
            let label = |a: Autoplay| match a {
                Autoplay::Always => "Always play",
                Autoplay::Desktop => "Play while the desktop is focused",
                Autoplay::Never => "Play only when clicked",
            };
            egui::ComboBox::from_id_salt("gif").selected_text(label(s.gif_autoplay)).show_ui(ui, |ui| {
                for choice in [Autoplay::Desktop, Autoplay::Always, Autoplay::Never] {
                    ui.selectable_value(&mut s.gif_autoplay, choice, label(choice));
                }
            });
        });
        row(ui, "Play videos automatically", "Off: a video shows a still frame until you click it. Videos loop without sound.", |ui| {
            ui.checkbox(&mut s.video_autoplay, "");
        });
        row(ui, "Video frame rate", "Lower is lighter on the processor.", |ui| {
            ui.add(egui::Slider::new(&mut s.video_fps, 5..=60).suffix(" fps"));
        });
    }

    fn slideshow(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Slideshow");
        let s = &mut self.cfg.settings;
        row(ui, "Change picture every", "The default; each slideshow can have its own under Widgets.", |ui| {
            interval_picker(ui, "default-interval", &mut s.slideshow_seconds, false);
        });
        row(ui, "Random order", "Off: pictures follow each other by file name.", |ui| {
            ui.checkbox(&mut s.slideshow_shuffle, "");
        });
        ui.label(RichText::new("Click a slideshow to skip to the next picture.").color(MUTED));
    }

    fn clock(&mut self, ui: &mut egui::Ui) {
        heading(ui, "Clock and monitor");
        let s = &mut self.cfg.settings;
        row(ui, "Style", "How the clock and system monitor are drawn.", |ui| {
            let label = |style: Style| match style {
                Style::Aero => "Windows 7 gadgets",
                Style::Pixel => "Pixel",
            };
            egui::ComboBox::from_id_salt("style").selected_text(label(s.style)).show_ui(ui, |ui| {
                for choice in [Style::Aero, Style::Pixel] {
                    ui.selectable_value(&mut s.style, choice, label(choice));
                }
            });
        });
        if s.style == Style::Aero {
            row(ui, "Round clock face", "Off: a glass panel with digits.", |ui| {
                ui.checkbox(&mut s.clock_analog, "");
            });
        }
        row(ui, "24-hour clock", "", |ui| {
            ui.checkbox(&mut s.clock_24h, "");
        });
        row(ui, "Show seconds", "", |ui| {
            ui.checkbox(&mut s.clock_seconds, "");
        });
        row(ui, "Show the date", "Adds a second line, like FRI 25 DEC.", |ui| {
            ui.checkbox(&mut s.clock_date, "");
        });
        row(ui, "Text colour", "For the pixel style and the glass digital clock.", |ui| colour(ui, &mut s.text_color));
        row(ui, "Panel colour", "The box behind the text.", |ui| colour(ui, &mut s.panel_color));
        row(ui, "Panel opacity", "0% leaves only the text.", |ui| {
            ui.add(egui::Slider::new(&mut s.panel_opacity, 0..=100).suffix("%"));
        });
    }

    fn about(&mut self, ui: &mut egui::Ui) {
        heading(ui, "About");
        row(ui, "PixelWidgets", concat!("Version ", env!("CARGO_PKG_VERSION")), |_| {});
        let ffmpeg = pixelthumbs_shell::config::ffmpeg_path();
        let found = ffmpeg.is_file();
        row(
            ui,
            "FFmpeg",
            if found { "Used for videos and a few picture formats." } else { "Not found: videos will not play." },
            |ui| {
                ui.label(RichText::new(ffmpeg.display().to_string()).size(12.0).color(MUTED));
            },
        );
        row(ui, "Data folder", "Where your widget layout and settings are kept.", |ui| {
            if ui.button("Open").clicked() {
                if let Some(dir) = config::dir() {
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            }
        });
        row(ui, "Install on this PC", "Copies the program to your user Programs folder with a Start menu entry.", |ui| {
            if ui.button("Install").clicked() {
                host("--install");
            }
        });
        row(ui, "Reset settings", "Back to the defaults. Your widgets stay.", |ui| {
            if ui.button("Reset").clicked() {
                self.cfg.settings = Settings::default();
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Pick up widgets added or moved outside this window.
        if self.last_poll.elapsed() > Duration::from_secs(1) && !ctx.is_using_pointer() {
            self.last_poll = Instant::now();
            if let Some(disk) = Config::load() {
                if disk != self.cfg {
                    self.cfg = disk;
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));

        egui::SidePanel::left("sections")
            .exact_width(190.0)
            .resizable(false)
            .frame(egui::Frame::none().fill(SIDEBAR).inner_margin(14.0))
            .show(ctx, |ui| {
                ui.label(RichText::new("PixelWidgets").size(18.0).strong().color(ACCENT));
                ui.add_space(10.0);
                let sections = [
                    (Section::General, "General"),
                    (Section::Widgets, "Widgets"),
                    (Section::Playback, "Playback"),
                    (Section::Slideshow, "Slideshow"),
                    (Section::Clock, "Clock and monitor"),
                    (Section::About, "About"),
                ];
                for (section, name) in sections {
                    let selected = self.section == section;
                    let text = RichText::new(name).size(14.0).color(if selected { ON_ACCENT } else { TEXT });
                    if ui.add_sized([162.0, 32.0], egui::SelectableLabel::new(selected, text)).clicked() {
                        self.section = section;
                    }
                }
            });

        let before = self.cfg.clone();
        let mut remove = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(WINDOW).inner_margin(22.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.section {
                    Section::General => self.general(ui),
                    Section::Widgets => remove = self.widgets(ui),
                    Section::Playback => self.playback(ui),
                    Section::Slideshow => self.slideshow(ui),
                    Section::Clock => self.clock(ui),
                    Section::About => self.about(ui),
                });
            });
        if self.cfg != before || remove.is_some() {
            self.commit(remove);
        }
    }
}
