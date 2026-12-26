//! Glossy, Windows 7 gadget-style drawing: an analog clock, a glass digital
//! clock and dial gauges. All artwork here is drawn in code; text uses the
//! system's Segoe UI font through GDI.

use image::{Rgba, RgbaImage};
use std::f32::consts::PI;
use std::ffi::c_void;
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HANDLE, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush,
    GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, TextOutW, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, TRANSPARENT,
};

type Stops<'a> = &'a [(f32, [u8; 4])];

// ---------------------------------------------------------------- small helpers

fn stops(list: Stops) -> Vec<GradientStop> {
    list.iter().map(|(t, c)| GradientStop::new(*t, Color::from_rgba8(c[0], c[1], c[2], c[3]))).collect()
}

fn solid(c: [u8; 4]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
    paint.anti_alias = true;
    paint
}

/// Top-to-bottom gradient between two heights.
fn vertical(y0: f32, y1: f32, list: Stops) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    if let Some(shader) = LinearGradient::new(
        Point::from_xy(0.0, y0),
        Point::from_xy(0.0, y1),
        stops(list),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        paint.shader = shader;
    }
    paint
}

fn radial(cx: f32, cy: f32, r: f32, list: Stops) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.anti_alias = true;
    if let Some(shader) = RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        r,
        stops(list),
        SpreadMode::Pad,
        Transform::identity(),
    ) {
        paint.shader = shader;
    }
    paint
}

fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    PathBuilder::from_circle(cx, cy, r.max(0.1))
}

fn fill(pm: &mut Pixmap, path: Option<Path>, paint: &Paint, mask: Option<&Mask>) {
    if let Some(path) = path {
        pm.fill_path(&path, paint, FillRule::Winding, Transform::identity(), mask);
    }
}

fn line(pm: &mut Pixmap, from: (f32, f32), to: (f32, f32), width: f32, colour: [u8; 4]) {
    let mut builder = PathBuilder::new();
    builder.move_to(from.0, from.1);
    builder.line_to(to.0, to.1);
    if let Some(path) = builder.finish() {
        let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
        pm.stroke_path(&path, &solid(colour), &stroke, Transform::identity(), None);
    }
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let mut b = PathBuilder::new();
    b.move_to(x + r, y);
    b.line_to(x + w - r, y);
    b.quad_to(x + w, y, x + w, y + r);
    b.line_to(x + w, y + h - r);
    b.quad_to(x + w, y + h, x + w - r, y + h);
    b.line_to(x + r, y + h);
    b.quad_to(x, y + h, x, y + h - r);
    b.line_to(x, y + r);
    b.quad_to(x, y, x + r, y);
    b.close();
    b.finish()
}

/// A point `length` away from the centre, `turn` of a full circle clockwise from 12 o'clock.
fn polar(cx: f32, cy: f32, length: f32, turn: f32) -> (f32, f32) {
    let angle = turn * 2.0 * PI;
    (cx + length * angle.sin(), cy - length * angle.cos())
}

fn to_image(pm: &Pixmap) -> RgbaImage {
    let mut out = RgbaImage::new(pm.width(), pm.height());
    for (dst, src) in out.pixels_mut().zip(pm.pixels()) {
        let c = src.demultiply();
        *dst = Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    out
}

/// Source-over blend of a straight-alpha colour onto a straight-alpha pixel.
fn blend(dst: &mut Rgba<u8>, colour: [u8; 3], alpha: u32) {
    if alpha == 0 {
        return;
    }
    let da = dst.0[3] as u32;
    let rest = da * (255 - alpha) / 255;
    let out = alpha + rest;
    if out == 0 {
        return;
    }
    for i in 0..3 {
        dst.0[i] = ((colour[i] as u32 * alpha + dst.0[i] as u32 * rest) / out) as u8;
    }
    dst.0[3] = out as u8;
}

fn overlay(base: &mut RgbaImage, top: &Pixmap) {
    for (dst, src) in base.pixels_mut().zip(top.pixels()) {
        let c = src.demultiply();
        blend(dst, [c.red(), c.green(), c.blue()], c.alpha() as u32);
    }
}

/// Draw text centred on (cx, cy) in Segoe UI. `weight` is 300 light, 400 regular, 600 semibold.
fn text(img: &mut RgbaImage, value: &str, cx: f32, cy: f32, px: f32, weight: i32, colour: [u8; 3], opacity: u8) {
    let utf16: Vec<u16> = value.encode_utf16().collect();
    if utf16.is_empty() || px < 4.0 {
        return;
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
        // Charset 1 = default, quality 4 = antialiased (greyscale, not ClearType).
        let font = CreateFontW(-(px.round() as i32), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font);
        let mut extent = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &utf16, &mut extent);
        let (tw, th) = (extent.cx.max(1) + 2, extent.cy.max(1));

        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: tw,
            biHeight: -th,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        if let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) {
            if !bits.is_null() {
                let old_bitmap = SelectObject(dc, bitmap);
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FF_FFFF));
                let _ = TextOutW(dc, 1, 0, &utf16);
                let _ = GdiFlush();
                // White text on black: the green channel is the glyph coverage.
                let coverage = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
                let left = (cx - tw as f32 / 2.0).round() as i32;
                let top = (cy - th as f32 / 2.0).round() as i32;
                for y in 0..th {
                    for x in 0..tw {
                        let (ix, iy) = (left + x, top + y);
                        if ix < 0 || iy < 0 || ix >= img.width() as i32 || iy >= img.height() as i32 {
                            continue;
                        }
                        let a = coverage[((y * tw + x) * 4 + 1) as usize] as u32 * opacity as u32 / 255;
                        blend(img.get_pixel_mut(ix as u32, iy as u32), colour, a);
                    }
                }
                SelectObject(dc, old_bitmap);
            }
            let _ = DeleteObject(bitmap);
        }
        SelectObject(dc, old_font);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);
    }
}

/// Chrome ring: bright on top, dark underneath, with an inner bevel going the other way.
fn bezel(pm: &mut Pixmap, cx: f32, cy: f32, r: f32) {
    fill(pm, circle(cx, cy + r * 0.03, r), &solid([0, 0, 0, 70]), None); // soft shadow
    let outer = vertical(cy - r, cy + r, &[(0.0, [250, 251, 252, 255]), (0.5, [176, 182, 190, 255]), (1.0, [92, 98, 108, 255])]);
    fill(pm, circle(cx, cy, r * 0.97), &outer, None);
    let inner = vertical(cy - r, cy + r, &[(0.0, [84, 90, 100, 255]), (1.0, [226, 230, 236, 255])]);
    fill(pm, circle(cx, cy, r * 0.90), &inner, None);
}

/// The curved white reflection across the top of a glass dial.
fn gloss(pm: &mut Pixmap, cx: f32, cy: f32, r: f32) {
    let Some(mut mask) = Mask::new(pm.width(), pm.height()) else { return };
    if let Some(face) = circle(cx, cy, r) {
        mask.fill_path(&face, FillRule::Winding, true, Transform::identity());
    }
    let shine = vertical(cy - r * 1.2, cy - r * 0.05, &[(0.0, [255, 255, 255, 150]), (1.0, [255, 255, 255, 8])]);
    fill(pm, circle(cx, cy - r * 0.95, r * 1.25), &shine, Some(&mask));
}

// ---------------------------------------------------------------- analog clock

pub fn clock(size: u32, hour: u32, minute: u32, second: u32, show_seconds: bool, date: Option<&str>) -> RgbaImage {
    let size = size.max(48);
    let Some(mut base) = Pixmap::new(size, size) else { return RgbaImage::new(1, 1) };
    let c = size as f32 / 2.0;
    let r = c - 1.0;
    let face_r = r * 0.86;

    bezel(&mut base, c, c, r);
    let face = radial(c, c - r * 0.2, r * 1.1, &[(0.0, [255, 255, 255, 255]), (0.75, [236, 241, 247, 255]), (1.0, [198, 208, 220, 255])]);
    fill(&mut base, circle(c, c, face_r), &face, None);

    for i in 0..60 {
        let turn = i as f32 / 60.0;
        let (inner, width, colour) = if i % 5 == 0 {
            (0.86, r * 0.022, [40, 44, 52, 255])
        } else {
            (0.93, r * 0.010, [120, 128, 140, 255])
        };
        line(&mut base, polar(c, c, face_r * inner, turn), polar(c, c, face_r * 0.97, turn), width.max(1.0), colour);
    }

    let mut img = to_image(&base);
    for n in 1..=12u32 {
        let (x, y) = polar(c, c, face_r * 0.70, n as f32 / 12.0);
        text(&mut img, &n.to_string(), x, y, r * 0.20, 400, [30, 34, 42], 255);
    }
    if let Some(date) = date {
        text(&mut img, date, c, c + face_r * 0.36, r * 0.13, 600, [96, 104, 118], 255);
    }

    let Some(mut top) = Pixmap::new(size, size) else { return img };
    let minutes = minute as f32 + if show_seconds { second as f32 / 60.0 } else { 0.0 };
    let hour_turn = ((hour % 12) as f32 + minutes / 60.0) / 12.0;
    let minute_turn = minutes / 60.0;
    let dark = [28, 30, 36, 255];
    // A faint offset copy first, as each hand's shadow.
    for (shadow, offset) in [(true, r * 0.02), (false, 0.0)] {
        let colour = if shadow { [0, 0, 0, 50] } else { dark };
        line(&mut top, polar(c + offset, c + offset, -face_r * 0.10, hour_turn), polar(c + offset, c + offset, face_r * 0.50, hour_turn), r * 0.065, colour);
        line(&mut top, polar(c + offset, c + offset, -face_r * 0.12, minute_turn), polar(c + offset, c + offset, face_r * 0.74, minute_turn), r * 0.045, colour);
    }
    if show_seconds {
        let turn = second as f32 / 60.0;
        line(&mut top, polar(c, c, -face_r * 0.20, turn), polar(c, c, face_r * 0.80, turn), (r * 0.016).max(1.0), [214, 52, 44, 255]);
    }
    fill(&mut top, circle(c, c, r * 0.065), &solid(dark), None);
    fill(&mut top, circle(c, c, r * 0.028), &solid([214, 52, 44, 255]), None);
    gloss(&mut top, c, c, face_r);
    overlay(&mut img, &top);
    img
}

// ---------------------------------------------------------------- glass digital clock

pub fn digital(size: u32, time: &str, date: Option<&str>, ink: [u8; 3], panel: [u8; 3], panel_opacity: u8) -> RgbaImage {
    let w = size.max(80);
    let h = (w as f32 * if date.is_some() { 0.52 } else { 0.38 }) as u32;
    let Some(mut pm) = Pixmap::new(w, h) else { return RgbaImage::new(1, 1) };
    let (wf, hf) = (w as f32, h as f32);
    let radius = hf * 0.16;
    let alpha = (panel_opacity.min(100) as u32 * 255 / 100) as u8;

    fill(&mut pm, rounded_rect(0.5, 0.5, wf - 1.0, hf - 1.0, radius), &solid([panel[0], panel[1], panel[2], alpha]), None);
    // Glass: a light band over the top half and a thin bright rim.
    let sheen = vertical(0.0, hf * 0.5, &[(0.0, [255, 255, 255, 70]), (1.0, [255, 255, 255, 12])]);
    fill(&mut pm, rounded_rect(1.5, 1.5, wf - 3.0, hf * 0.5, radius), &sheen, None);
    if let Some(rim) = rounded_rect(0.5, 0.5, wf - 1.0, hf - 1.0, radius) {
        let stroke = Stroke { width: 1.0, ..Default::default() };
        pm.stroke_path(&rim, &solid([255, 255, 255, 90]), &stroke, Transform::identity(), None);
    }

    let mut img = to_image(&pm);
    // Size the time to fit the panel's width however many characters it has.
    let time_px = (wf * 1.75 / time.chars().count().max(4) as f32).min(hf * if date.is_some() { 0.56 } else { 0.78 });
    match date {
        Some(date) => {
            text(&mut img, time, wf / 2.0, hf * 0.38, time_px, 300, ink, 255);
            text(&mut img, date, wf / 2.0, hf * 0.78, hf * 0.19, 400, ink, 200);
        }
        None => text(&mut img, time, wf / 2.0, hf * 0.48, time_px, 300, ink, 255),
    }
    img
}

// ---------------------------------------------------------------- dial gauges

/// Fraction of a full turn for a gauge reading: the scale sweeps 270 degrees,
/// from lower-left (0%) over the top to lower-right (100%).
fn gauge_turn(percent: f32) -> f32 {
    (-135.0 + 270.0 * percent.clamp(0.0, 100.0) / 100.0) / 360.0
}

fn dial_base(pm: &mut Pixmap, cx: f32, cy: f32, r: f32) {
    bezel(pm, cx, cy, r);
    let face_r = r * 0.86;
    let face = radial(cx, cy - r * 0.25, r * 1.15, &[(0.0, [74, 84, 98, 255]), (0.6, [30, 35, 43, 255]), (1.0, [10, 12, 16, 255])]);
    fill(pm, circle(cx, cy, face_r), &face, None);
    for i in 0..=20 {
        let percent = i as f32 * 5.0;
        let turn = gauge_turn(percent);
        let major = i % 2 == 0;
        let colour = if percent >= 80.0 { [255, 96, 80, 255] } else { [226, 233, 242, 255] };
        let inner = if major { 0.78 } else { 0.86 };
        let width = if major { r * 0.030 } else { r * 0.016 };
        line(pm, polar(cx, cy, face_r * inner, turn), polar(cx, cy, face_r * 0.94, turn), width.max(1.0), colour);
    }
}

fn dial_top(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, percent: u32) {
    let face_r = r * 0.86;
    let turn = gauge_turn(percent as f32);
    line(pm, polar(cx, cy, -face_r * 0.16, turn), polar(cx, cy, face_r * 0.74, turn), (r * 0.040).max(1.5), [255, 138, 61, 255]);
    fill(pm, circle(cx, cy, r * 0.11), &vertical(cy - r * 0.11, cy + r * 0.11, &[(0.0, [236, 240, 245, 255]), (1.0, [110, 118, 130, 255])]), None);
    fill(pm, circle(cx, cy, r * 0.05), &solid([40, 44, 52, 255]), None);
    gloss(pm, cx, cy, face_r);
}

/// Two dials in the manner of the classic CPU meter: a large processor dial
/// with a smaller memory dial tucked in beside it.
pub fn meters(size: u32, cpu: u32, ram: u32) -> RgbaImage {
    let w = size.max(96);
    let h = (w as f32 * 0.64) as u32;
    let Some(mut base) = Pixmap::new(w, h) else { return RgbaImage::new(1, 1) };
    let wf = w as f32;
    let big = (wf * 0.31, wf * 0.31, wf * 0.30);
    let small = (wf * 0.805, wf * 0.43, wf * 0.19);

    dial_base(&mut base, small.0, small.1, small.2);
    dial_base(&mut base, big.0, big.1, big.2);
    let mut img = to_image(&base);
    for ((cx, cy, r), label, percent) in [(small, "RAM", ram), (big, "CPU", cpu)] {
        text(&mut img, label, cx, cy - r * 0.34, r * 0.20, 600, [150, 162, 178], 255);
        text(&mut img, &format!("{}%", percent.min(100)), cx, cy + r * 0.50, r * 0.30, 600, [240, 244, 248], 255);
    }

    let Some(mut top) = Pixmap::new(w, h) else { return img };
    dial_top(&mut top, small.0, small.1, small.2, ram);
    dial_top(&mut top, big.0, big.1, big.2, cpu);
    overlay(&mut img, &top);
    img
}
