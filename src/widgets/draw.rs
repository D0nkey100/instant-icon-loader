//! Pixel drawing: image scaling, the 3x5 pixel font, and layered-window output.

use image::{imageops, Rgba, RgbaImage};
use std::ffi::c_void;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

/// Text widgets are sized in multiples of this many font pixels.
pub const TEXT_UNIT: u32 = 21;

pub fn scaled_dims(w: u32, h: u32, size: u32) -> (u32, u32) {
    let longest = w.max(h).max(1) as u64;
    let nw = ((w as u64 * size as u64 / longest) as u32).max(1);
    let nh = ((h as u64 * size as u64 / longest) as u32).max(1);
    (nw, nh)
}

/// Scale so the longest side is `size`: nearest-neighbour when growing (crisp
/// pixels), smooth when shrinking.
pub fn compose_image(src: &RgbaImage, size: u32) -> RgbaImage {
    let (w, h) = src.dimensions();
    let (nw, nh) = scaled_dims(w, h, size);
    if (nw, nh) == (w, h) {
        src.clone()
    } else if size >= w.max(h) {
        imageops::resize(src, nw, nh, imageops::FilterType::Nearest)
    } else {
        imageops::thumbnail(src, nw, nh)
    }
}

/// Premultiplied BGRA, ready for a layered window. Fully transparent pixels get
/// alpha 1: invisible, but still clickable so the widget is easy to grab.
pub fn to_bgra(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.as_raw().len());
    for p in img.as_raw().chunks_exact(4) {
        let a = p[3] as u32;
        if a == 255 {
            out.extend_from_slice(&[p[2], p[1], p[0], 255]);
        } else if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 1]);
        } else {
            let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            out.extend_from_slice(&[m(p[2]), m(p[1]), m(p[0]), a as u8]);
        }
    }
    out
}

/// Show premultiplied BGRA pixels in a per-pixel-alpha window.
pub unsafe fn present(hwnd: HWND, w: u32, h: u32, bgra: &[u8], opacity_percent: u8) {
    if w == 0 || h == 0 || bgra.len() < (w * h * 4) as usize {
        return;
    }
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: -(h as i32),
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(bitmap) =
        CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0)
    else {
        return;
    };
    if bits.is_null() {
        let _ = DeleteObject(bitmap);
        return;
    }
    std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, (w * h * 4) as usize);

    let screen = GetDC(None);
    let mem = CreateCompatibleDC(screen);
    let old = SelectObject(mem, bitmap);
    let size = SIZE { cx: w as i32, cy: h as i32 };
    let origin = POINT::default();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: (opacity_percent.clamp(10, 100) as u32 * 255 / 100) as u8,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = UpdateLayeredWindow(
        hwnd,
        screen,
        None,
        Some(&size),
        mem,
        Some(&origin),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    );
    SelectObject(mem, old);
    let _ = DeleteObject(bitmap);
    let _ = DeleteDC(mem);
    ReleaseDC(None, screen);
}

pub fn parse_hex(text: &str, fallback: [u8; 3]) -> [u8; 3] {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 {
        return fallback;
    }
    match u32::from_str_radix(t, 16) {
        Ok(v) => [(v >> 16) as u8, (v >> 8) as u8, v as u8],
        Err(_) => fallback,
    }
}

/// (width, rows) of a glyph; each row's most significant used bit is the left pixel.
fn glyph(c: char) -> (u32, [u8; 5]) {
    let wide = |rows: [u8; 5]| (3, rows);
    match c.to_ascii_uppercase() {
        '0' => wide([0b111, 0b101, 0b101, 0b101, 0b111]),
        '1' => wide([0b010, 0b110, 0b010, 0b010, 0b111]),
        '2' => wide([0b111, 0b001, 0b111, 0b100, 0b111]),
        '3' => wide([0b111, 0b001, 0b111, 0b001, 0b111]),
        '4' => wide([0b101, 0b101, 0b111, 0b001, 0b001]),
        '5' => wide([0b111, 0b100, 0b111, 0b001, 0b111]),
        '6' => wide([0b111, 0b100, 0b111, 0b101, 0b111]),
        '7' => wide([0b111, 0b001, 0b001, 0b001, 0b001]),
        '8' => wide([0b111, 0b101, 0b111, 0b101, 0b111]),
        '9' => wide([0b111, 0b101, 0b111, 0b001, 0b111]),
        'A' => wide([0b010, 0b101, 0b111, 0b101, 0b101]),
        'B' => wide([0b110, 0b101, 0b110, 0b101, 0b110]),
        'C' => wide([0b011, 0b100, 0b100, 0b100, 0b011]),
        'D' => wide([0b110, 0b101, 0b101, 0b101, 0b110]),
        'E' => wide([0b111, 0b100, 0b110, 0b100, 0b111]),
        'F' => wide([0b111, 0b100, 0b110, 0b100, 0b100]),
        'G' => wide([0b011, 0b100, 0b101, 0b101, 0b011]),
        'H' => wide([0b101, 0b101, 0b111, 0b101, 0b101]),
        'I' => wide([0b111, 0b010, 0b010, 0b010, 0b111]),
        'J' => wide([0b001, 0b001, 0b001, 0b101, 0b010]),
        'K' => wide([0b101, 0b101, 0b110, 0b101, 0b101]),
        'L' => wide([0b100, 0b100, 0b100, 0b100, 0b111]),
        'M' => wide([0b101, 0b111, 0b111, 0b101, 0b101]),
        'N' => wide([0b110, 0b101, 0b101, 0b101, 0b101]),
        'O' => wide([0b010, 0b101, 0b101, 0b101, 0b010]),
        'P' => wide([0b110, 0b101, 0b110, 0b100, 0b100]),
        'Q' => wide([0b010, 0b101, 0b101, 0b110, 0b011]),
        'R' => wide([0b110, 0b101, 0b110, 0b101, 0b101]),
        'S' => wide([0b011, 0b100, 0b010, 0b001, 0b110]),
        'T' => wide([0b111, 0b010, 0b010, 0b010, 0b010]),
        'U' => wide([0b101, 0b101, 0b101, 0b101, 0b111]),
        'V' => wide([0b101, 0b101, 0b101, 0b101, 0b010]),
        'W' => wide([0b101, 0b101, 0b111, 0b111, 0b101]),
        'X' => wide([0b101, 0b101, 0b010, 0b101, 0b101]),
        'Y' => wide([0b101, 0b101, 0b010, 0b010, 0b010]),
        'Z' => wide([0b111, 0b001, 0b010, 0b100, 0b111]),
        '%' => wide([0b101, 0b001, 0b010, 0b100, 0b101]),
        '-' => wide([0b000, 0b000, 0b111, 0b000, 0b000]),
        '/' => wide([0b001, 0b001, 0b010, 0b100, 0b100]),
        ':' => (1, [0, 1, 0, 1, 0]),
        '.' => (1, [0, 0, 0, 0, 1]),
        _ => (1, [0; 5]), // space and anything unknown
    }
}

fn line_width(line: &str) -> u32 {
    let glyphs: u32 = line.chars().map(|c| glyph(c).0).sum();
    glyphs + line.chars().count().saturating_sub(1) as u32
}

/// Draw lines of pixel text on a rounded panel, scaled in whole multiples.
pub fn compose_text(
    lines: &[String],
    size: u32,
    ink: [u8; 3],
    panel: [u8; 3],
    panel_opacity: u8,
) -> RgbaImage {
    let widest = lines.iter().map(|l| line_width(l)).max().unwrap_or(1);
    let gw = widest + 4;
    let gh = lines.len() as u32 * 5 + (lines.len() as u32).saturating_sub(1) * 2 + 4;
    let alpha = (panel_opacity.min(100) as u32 * 255 / 100) as u8;
    let mut grid = RgbaImage::from_pixel(gw, gh, Rgba([panel[0], panel[1], panel[2], alpha]));
    for (x, y) in [(0, 0), (gw - 1, 0), (0, gh - 1), (gw - 1, gh - 1)] {
        grid.put_pixel(x, y, Rgba([0, 0, 0, 0]));
    }
    let ink = Rgba([ink[0], ink[1], ink[2], 255]);
    for (i, line) in lines.iter().enumerate() {
        let mut x = (gw - line_width(line)) / 2;
        let y = 2 + i as u32 * 7;
        for c in line.chars() {
            let (width, rows) = glyph(c);
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..width {
                    if bits & (1 << (width - 1 - col)) != 0 {
                        grid.put_pixel(x + col, y + row as u32, ink);
                    }
                }
            }
            x += width + 1;
        }
    }
    let k = (size / TEXT_UNIT).max(1);
    imageops::resize(&grid, gw * k, gh * k, imageops::FilterType::Nearest)
}
