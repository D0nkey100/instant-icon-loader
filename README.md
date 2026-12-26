# Instant Icon Loader

Two small Windows programs written in Rust:

- **PixelThumbs** — a File Explorer thumbnail handler. Small images such as
  16x16 game textures are scaled up by whole multiples with no smoothing, so
  they stay sharp at large and extra large icon sizes. Videos and less common
  image formats get their thumbnail from ffmpeg.
- **PixelWidgets** — desktop widgets in the spirit of Windows 7 gadgets:
  pictures, slideshows, GIFs and looping videos, an analog or digital clock,
  and a CPU / memory monitor. It lives in the system tray and has a settings
  window.

Tested on Windows 10. Everything is installed per user; no administrator
rights are needed.

## Build

Requires Rust (the `stable-x86_64-pc-windows-gnu` toolchain is what this was
built with) and, for videos, `ffmpeg.exe` on `PATH`.

```powershell
cargo build --release
```

`Cargo.lock` pins a few dependencies to versions that link without `dlltool`
on the GNU toolchain, and `vendor/webbrowser` is a small stand-in for the
`webbrowser` crate for the same reason. Avoid a blanket `cargo update`.

## PixelThumbs

```powershell
target\release\pixelthumbs.exe install       # register for images and videos
target\release\pixelthumbs.exe install --no-video
target\release\pixelthumbs.exe status
target\release\pixelthumbs.exe clear-cache   # restart Explorer, drop old thumbnails
target\release\pixelthumbs.exe uninstall     # restore the previous handlers
target\release\pixelthumbs.exe render <file> [size] [out.png]
```

The DLL is registered from where it was built, so don't move the folder
after installing.

Images: png, jpg, gif, bmp, webp, tga, tiff, dds, qoi, pnm, hdr, and via
ffmpeg avif, jp2, psd, jxl. Videos: mp4, m4v, mkv, webm, avi, mov, wmv, flv,
mpg, ts, 3gp, ogv, vob and similar.

### Files in OneDrive folders

Windows gives thumbnails for files managed by OneDrive (including a Desktop,
Pictures or Documents folder that OneDrive backs up) to OneDrive's own
thumbnail component and never calls this handler for them. Files there keep
the stock behaviour. Keep folders you want sharp thumbnails for outside
OneDrive.

### Troubleshooting

Set the string value `LogFile` under `HKCU\Software\PixelThumbs` to a file
path and the handler appends a line for each request. Delete the value to
turn it off.

## PixelWidgets

```powershell
target\release\pixelwidgets.exe --install    # copy to Programs, start with Windows
target\release\pixelwidgets.exe --uninstall
```

After installing, add widgets from the tray icon or by right-clicking the
desktop. Drag to move, scroll to resize, click a GIF or video to play or
pause it. Settings are stored in `%APPDATA%\PixelWidgets\config.toml`.

## License

[Creative Commons Attribution 4.0 International](LICENSE) (CC BY 4.0).
