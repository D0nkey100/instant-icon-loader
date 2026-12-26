//! pixelthumbs.exe: installs, removes and tests the Explorer thumbnail provider.
//! Everything is registered per-user (HKEY_CURRENT_USER); no admin rights needed.

use pixelthumbs_shell::config::{
    ffmpeg_path, CLSID_IMAGE_STR, CLSID_VIDEO_STR, IMAGE_EXTS, SETTINGS_KEY, VIDEO_EXTS,
};
use pixelthumbs_shell::render::{self, Source};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

/// The shell's "thumbnail provider" handler slot.
const THUMB_SLOT: &str = "{e357fccd-a995-4576-b01f-234630154e96}";
const DLL_NAME: &str = "pixelthumbs_shell.dll";
const BACKUP_KEY: &str = r"Software\PixelThumbs\Backup";

const USAGE: &str = "\
pixelthumbs - fast, pixel-perfect Explorer thumbnails

  pixelthumbs install [--no-video]   register for images (and videos)
  pixelthumbs uninstall              remove and restore previous handlers
  pixelthumbs status                 show what is registered
  pixelthumbs render <file> [size] [out.png]
                                     make a thumbnail without Explorer (testing)
  pixelthumbs clear-cache            restart Explorer and wipe its thumbnail cache";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("install") => install(!args.iter().any(|a| a == "--no-video")),
        Some("uninstall") => uninstall(),
        Some("status") => status(),
        Some("render") => render_cmd(&args[1..]),
        Some("clear-cache") => clear_cache(),
        _ => {
            println!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn dll_path() -> io::Result<PathBuf> {
    let dll = std::env::current_exe()?.with_file_name(DLL_NAME);
    if !dll.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} not found next to pixelthumbs.exe", DLL_NAME),
        ));
    }
    Ok(dll)
}

/// Every registry key (under HKCU) where a file extension names its thumbnail provider.
fn slot_keys(ext: &str) -> [String; 2] {
    [
        format!(r"Software\Classes\.{ext}\ShellEx\{THUMB_SLOT}"),
        format!(r"Software\Classes\SystemFileAssociations\.{ext}\ShellEx\{THUMB_SLOT}"),
    ]
}

fn is_ours(value: &str) -> bool {
    value.eq_ignore_ascii_case(CLSID_IMAGE_STR) || value.eq_ignore_ascii_case(CLSID_VIDEO_STR)
}

fn find_ffmpeg() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).map(|d| d.join("ffmpeg.exe")).find(|p| p.is_file())
    });
    on_path.or_else(|| {
        std::fs::read_dir(r"C:\ffmpeg").ok()?.flatten().find_map(|e| {
            let p = e.path().join("bin").join("ffmpeg.exe");
            p.is_file().then_some(p)
        })
    })
}

fn register_class(clsid: &str, name: &str, dll: &Path, in_explorer: bool) -> io::Result<()> {
    let (key, _) = hkcu().create_subkey(format!(r"Software\Classes\CLSID\{clsid}"))?;
    key.set_value("", &name)?;
    if in_explorer {
        // Videos need the real file path (ffmpeg has to seek), which Explorer
        // only hands to providers that opt out of the isolated host process.
        key.set_value("DisableProcessIsolation", &1u32)?;
    }
    let (server, _) = key.create_subkey("InprocServer32")?;
    server.set_value("", &dll.to_string_lossy().as_ref())?;
    server.set_value("ThreadingModel", &"Apartment")?;
    Ok(())
}

fn register_ext(ext: &str, clsid: &str) -> io::Result<()> {
    for path in slot_keys(ext) {
        let (key, _) = hkcu().create_subkey(&path)?;
        if let Ok(old) = key.get_value::<String, _>("") {
            if !old.is_empty() && !is_ours(&old) {
                let (backup, _) = hkcu().create_subkey(BACKUP_KEY)?;
                backup.set_value(&path, &old)?;
            }
        }
        key.set_value("", &clsid)?;
    }
    Ok(())
}

fn install(video: bool) -> io::Result<()> {
    let dll = dll_path()?;
    let (settings, _) = hkcu().create_subkey(SETTINGS_KEY)?;
    match find_ffmpeg() {
        Some(p) => {
            settings.set_value("FfmpegPath", &p.to_string_lossy().as_ref())?;
            println!("ffmpeg: {}", p.display());
        }
        None => println!("ffmpeg: not found (videos and AVIF/PSD/JXL will have no thumbnail)"),
    }

    register_class(CLSID_IMAGE_STR, "PixelThumbs Image Thumbnails", &dll, false)?;
    for ext in IMAGE_EXTS {
        register_ext(ext, CLSID_IMAGE_STR)?;
    }
    println!("registered {} image types", IMAGE_EXTS.len());

    if video {
        register_class(CLSID_VIDEO_STR, "PixelThumbs Video Thumbnails", &dll, true)?;
        for ext in VIDEO_EXTS {
            register_ext(ext, CLSID_VIDEO_STR)?;
        }
        println!("registered {} video types", VIDEO_EXTS.len());
    }

    notify_shell();
    println!("\nDone. Thumbnails Explorer already cached keep their old look until you run:");
    println!("  pixelthumbs clear-cache");
    Ok(())
}

fn uninstall() -> io::Result<()> {
    let backup = hkcu().open_subkey(BACKUP_KEY).ok();
    for ext in IMAGE_EXTS.iter().chain(VIDEO_EXTS) {
        for path in slot_keys(ext) {
            let Ok(key) = hkcu().open_subkey(&path) else { continue };
            let current: String = key.get_value("").unwrap_or_default();
            if !is_ours(&current) {
                continue; // someone else owns it now; leave it alone
            }
            drop(key);
            match backup.as_ref().and_then(|b| b.get_value::<String, _>(&path).ok()) {
                Some(old) => hkcu().create_subkey(&path)?.0.set_value("", &old)?,
                None => hkcu().delete_subkey_all(&path)?,
            }
        }
    }
    for clsid in [CLSID_IMAGE_STR, CLSID_VIDEO_STR] {
        let _ = hkcu().delete_subkey_all(format!(r"Software\Classes\CLSID\{clsid}"));
    }
    let _ = hkcu().delete_subkey_all(SETTINGS_KEY);
    notify_shell();
    println!("Uninstalled. Run `pixelthumbs clear-cache` to drop thumbnails made by PixelThumbs.");
    Ok(())
}

fn status() -> io::Result<()> {
    let registered = |exts: &[&str]| -> Vec<String> {
        exts.iter()
            .filter(|ext| {
                hkcu()
                    .open_subkey(&slot_keys(ext)[0])
                    .and_then(|k| k.get_value::<String, _>(""))
                    .map(|v| is_ours(&v))
                    .unwrap_or(false)
            })
            .map(|e| format!(".{e}"))
            .collect()
    };
    let server = hkcu()
        .open_subkey(format!(r"Software\Classes\CLSID\{CLSID_IMAGE_STR}\InprocServer32"))
        .and_then(|k| k.get_value::<String, _>(""));
    match server {
        Ok(dll) => println!("installed: {dll}"),
        Err(_) => println!("not installed"),
    }
    println!("images: {}", registered(IMAGE_EXTS).join(" "));
    println!("videos: {}", registered(VIDEO_EXTS).join(" "));
    println!("ffmpeg: {}", ffmpeg_path().display());
    Ok(())
}

fn render_cmd(args: &[String]) -> io::Result<()> {
    let Some(file) = args.first() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "render needs a file"));
    };
    let size: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(256);
    let out = args.get(2).cloned().unwrap_or_else(|| "thumb.png".into());
    let started = Instant::now();
    let thumb = render::thumbnail(&Source::Path(PathBuf::from(file)), size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "could not make a thumbnail"))?;
    let elapsed = started.elapsed();
    thumb.save(&out).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    println!("{}x{} in {:.1} ms -> {}", thumb.width(), thumb.height(), elapsed.as_secs_f64() * 1e3, out);
    Ok(())
}

fn clear_cache() -> io::Result<()> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    let dir = PathBuf::from(local).join(r"Microsoft\Windows\Explorer");
    println!("Restarting Explorer (open folder windows will close)...");
    let _ = Command::new("taskkill").args(["/f", "/im", "explorer.exe"]).output();
    let mut removed = 0;
    for entry in std::fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.starts_with("thumbcache_") && name.ends_with(".db") {
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    Command::new("explorer.exe").spawn()?;
    println!("Removed {removed} cache files.");
    Ok(())
}

fn notify_shell() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}
