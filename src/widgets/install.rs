//! Start-with-Windows, the desktop right-click menu, and install/uninstall.
//! Everything is per-user; nothing here needs admin rights.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "PixelWidgets";
const MENU_KEY: &str = r"Software\Classes\DesktopBackground\Shell\PixelWidgets";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PixelWidgets";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn this_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

// ---- start with Windows

pub fn autostart_enabled() -> bool {
    hkcu().open_subkey(RUN_KEY).and_then(|k| k.get_value::<String, _>(RUN_NAME)).is_ok()
}

pub fn set_autostart(on: bool) {
    set_autostart_for(on, &this_exe());
}

fn set_autostart_for(on: bool, exe: &Path) {
    let Ok((key, _)) = hkcu().create_subkey(RUN_KEY) else { return };
    if on {
        let _ = key.set_value(RUN_NAME, &format!("\"{}\"", exe.display()));
    } else {
        let _ = key.delete_value(RUN_NAME);
    }
}

// ---- "PixelWidgets" entry when you right-click the desktop

pub fn desktop_menu_enabled() -> bool {
    hkcu().open_subkey(MENU_KEY).is_ok()
}

pub fn set_desktop_menu(on: bool) {
    let _ = set_desktop_menu_for(on, &this_exe());
}

fn set_desktop_menu_for(on: bool, exe: &Path) -> io::Result<()> {
    if !on {
        let _ = hkcu().delete_subkey_all(MENU_KEY);
        return Ok(());
    }
    let exe = exe.display().to_string();
    let (key, _) = hkcu().create_subkey(MENU_KEY)?;
    key.set_value("MUIVerb", &"PixelWidgets")?;
    key.set_value("SubCommands", &"")?;
    key.set_value("Icon", &exe)?;
    let entries = [
        ("1image", "Add image, GIF or video...", "--add-image"),
        ("2slideshow", "Add slideshow folder...", "--add-slideshow"),
        ("3clock", "Add clock", "--add-clock"),
        ("4stats", "Add system monitor", "--add-stats"),
        ("5settings", "Settings...", "--settings"),
    ];
    for (name, label, arg) in entries {
        let (item, _) = key.create_subkey(format!(r"shell\{name}"))?;
        item.set_value("", &label)?;
        let (command, _) = item.create_subkey("command")?;
        command.set_value("", &format!("\"{exe}\" {arg}"))?;
    }
    Ok(())
}

// ---- install as a program

fn install_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("PixelWidgets"))
}

fn shortcut_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join(r"Microsoft\Windows\Start Menu\Programs\PixelWidgets.lnk"),
    )
}

fn create_shortcut(target: &Path, link: &Path) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell_link.SetPath(&HSTRING::from(target.as_os_str()))?;
        shell_link.SetDescription(&HSTRING::from("Images, slideshows and clocks on your desktop"))?;
        let file: IPersistFile = shell_link.cast()?;
        file.Save(&HSTRING::from(link.as_os_str()), true)
    }
}

/// Copy the program into your user Programs folder and wire it into Windows.
/// Returns the installed exe.
pub fn install() -> io::Result<PathBuf> {
    let dir = install_dir().ok_or_else(|| io::Error::other("LOCALAPPDATA is not set"))?;
    std::fs::create_dir_all(&dir)?;
    let target = dir.join("pixelwidgets.exe");
    let source = this_exe();
    if source != target {
        std::fs::copy(&source, &target)?;
    }
    if let Some(link) = shortcut_path() {
        create_shortcut(&target, &link).map_err(|e| io::Error::other(e.to_string()))?;
    }
    set_autostart_for(true, &target);
    set_desktop_menu_for(true, &target)?;

    let (key, _) = hkcu().create_subkey(UNINSTALL_KEY)?;
    let exe = target.display().to_string();
    key.set_value("DisplayName", &"PixelWidgets")?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    key.set_value("DisplayIcon", &exe)?;
    key.set_value("InstallLocation", &dir.display().to_string())?;
    key.set_value("UninstallString", &format!("\"{exe}\" --uninstall"))?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    Ok(target)
}

/// Undo `install`. Your widgets and settings are kept.
pub fn uninstall() {
    set_autostart_for(false, Path::new(""));
    let _ = set_desktop_menu_for(false, Path::new(""));
    let _ = hkcu().delete_subkey_all(UNINSTALL_KEY);
    if let Some(link) = shortcut_path() {
        let _ = std::fs::remove_file(link);
    }
    if let Some(dir) = install_dir() {
        if this_exe().starts_with(&dir) {
            // A running program can't delete itself; let cmd do it a moment later.
            let script = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
            let _ = Command::new("cmd")
                .raw_arg(format!("/c {script}"))
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        } else {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
