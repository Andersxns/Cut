//! Installing, updating and removing Cut Browser.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

use crate::process;
use crate::setup::Options;
use crate::shortcuts;

pub const NAME: &str = "Cut Browser";
pub const VENDOR: &str = "Cut";
pub const EXE: &str = "cut.exe";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\CutBrowser";
pub const DESCRIPTION: &str = "A private web browser with Cut Search built in.";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Progress<'a> = &'a (dyn Fn(f64, &str) + Sync);

pub fn known_folder(id: &windows::core::GUID) -> PathBuf {
    use windows::Win32::UI::Shell::{KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
    unsafe {
        match SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) {
            Ok(p) => {
                let path = PathBuf::from(p.to_string().unwrap_or_default());
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                path
            }
            Err(_) => PathBuf::new(),
        }
    }
}

pub fn local_app_data() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_LocalAppData)
}
pub fn roaming_app_data() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_RoamingAppData)
}
pub fn desktop() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop)
}
pub fn programs() -> PathBuf {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Programs)
}

pub fn default_dir() -> PathBuf {
    local_app_data().join("Programs").join(NAME)
}

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

pub fn installed_dir() -> Option<PathBuf> {
    let key = hkcu().open_subkey(UNINSTALL_KEY).ok()?;
    let dir: String = key.get_value("InstallLocation").ok()?;
    let dir = PathBuf::from(dir);
    dir.join(EXE).exists().then_some(dir)
}

/// The taskbar and default-apps identity. Cut Browser reads it from
/// HKCU\Software\Mozilla\Cut\TaskBarIDs, keyed by install folder, and names
/// its file and link handlers after it (FirefoxURL-<id>, ...).
pub fn app_id(dir: &Path) -> String {
    let text = dir.to_string_lossy().trim_end_matches('\\').to_lowercase();
    let hash = Sha256::digest(text.as_bytes());
    format!("CutBrowser-{}", hex::encode_upper(&hash[..4]))
}

fn trim(dir: &Path) -> PathBuf {
    PathBuf::from(dir.to_string_lossy().trim_end_matches('\\'))
}

pub fn delete_dir(dir: &Path) {
    for _ in 0..10 {
        if !dir.exists() {
            return;
        }
        if fs::remove_dir_all(dir).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// An update waits for the browser that started it to quit (so it can save
/// your session), then for every other Cut Browser window, Tor windows too,
/// to be closed: for up to a day. After "Restart to update" (/Relaunch) the
/// rest are closed instead.
pub fn wait_until_closed(dir: &Path, options: &Options) -> bool {
    if options.wait_for > 0 {
        process::wait_for_exit_if_from(options.wait_for, dir, Duration::from_secs(600));
    }
    if options.relaunch {
        process::close_running(dir);
    }
    let deadline = Instant::now() + Duration::from_secs(24 * 3600);
    while process::is_running(dir) {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    true
}

/// Swaps the new version in. Windows lets a folder be moved while a program
/// in it runs (which would break that program), so a copy started in the
/// meantime is waited for first.
fn swap_in(dir: &Path, staging: &Path, previous: &Path) -> Result<(), String> {
    for attempt in 1.. {
        if !wait_until_closed(dir, &Options::default()) {
            return Err("Cut Browser didn't close, so the update wasn't installed.".into());
        }
        let moved = (|| -> std::io::Result<()> {
            if dir.exists() {
                fs::rename(dir, previous)?;
            }
            fs::rename(staging, dir)
        })();
        match moved {
            Ok(()) => return Ok(()),
            Err(e) => {
                // If only the first move happened, the old version goes back.
                if !dir.exists() && previous.exists() {
                    let _ = fs::rename(previous, dir);
                }
                if attempt >= 5 {
                    return Err(e.to_string());
                }
                std::thread::sleep(Duration::from_secs(3)); // e.g. a virus scanner still reading the new files
            }
        }
    }
    unreachable!()
}

/// The part of a file that holds the browser.
struct Slice {
    file: fs::File,
    start: u64,
    len: u64,
    pos: u64,
}

impl Read for Slice {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        let n = (buf.len() as u64).min(left) as usize;
        if n == 0 {
            return Ok(0);
        }
        self.file.seek(SeekFrom::Start(self.start + self.pos))?;
        let read = self.file.read(&mut buf[..n])?;
        self.pos += read as u64;
        Ok(read)
    }
}

impl Seek for Slice {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::End(n) => self.len as i64 + n,
            SeekFrom::Current(n) => self.pos as i64 + n,
        };
        if next < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

const MAGIC: &[u8; 8] = b"CUTSETUP";

/// The browser appended to this program by the build, if there is one.
fn payload() -> Option<Slice> {
    let exe = std::env::current_exe().ok()?;
    let mut file = fs::File::open(exe).ok()?;
    let total = file.metadata().ok()?.len();
    if total < 16 {
        return None;
    }
    file.seek(SeekFrom::End(-16)).ok()?;
    let mut trailer = [0u8; 16];
    file.read_exact(&mut trailer).ok()?;
    if &trailer[8..] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(trailer[..8].try_into().unwrap());
    let start = total.checked_sub(16 + len)?;
    Some(Slice { file, start, len, pos: 0 })
}

pub fn has_payload() -> bool {
    payload().is_some()
}

/// Extracts the embedded browser next to the install folder, then swaps it
/// in, so a failed install never leaves a half-updated browser.
pub fn install(dir: &Path, options: &Options, progress: Progress) -> Result<(), String> {
    let dir = std::path::absolute(trim(dir)).map_err(|e| e.to_string())?;
    let staging = PathBuf::from(format!("{}.new", dir.display()));
    let previous = PathBuf::from(format!("{}.old", dir.display()));
    delete_dir(&staging);
    delete_dir(&previous);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    progress(0.0, "Unpacking Cut Browser…");
    let slice = payload().ok_or("This installer is incomplete (no browser inside).")?;
    let mut zip = zip::ZipArchive::new(slice).map_err(|e| e.to_string())?;
    let total: u64 = (0..zip.len()).filter_map(|i| zip.by_index(i).ok().map(|f| f.size())).sum::<u64>().max(1);
    let mut done = 0u64;
    let mut buffer = vec![0u8; 1 << 20];
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let target = staging.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
        let mut out = fs::File::create(&target).map_err(|e| e.to_string())?;
        loop {
            let n = entry.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut out, &buffer[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            progress(0.9 * done as f64 / total as f64, "Unpacking Cut Browser…");
        }
    }

    if options.update {
        if !wait_until_closed(&dir, options) {
            return Err("Cut Browser didn't close, so the update wasn't installed.".into());
        }
        swap_in(&dir, &staging, &previous)?;
    } else {
        progress(0.92, "Closing the old version…");
        process::close_running(&dir);
        if dir.exists() {
            fs::rename(&dir, &previous).map_err(|e| e.to_string())?;
        }
        fs::rename(&staging, &dir).map_err(|e| e.to_string())?;
    }
    delete_dir(&previous);

    progress(0.95, "Adding Cut Browser to Windows…");
    register(&dir, options).map_err(|e| e.to_string())?;
    progress(1.0, "Done");
    Ok(())
}

const FILE_TYPES: [&str; 8] = [".htm", ".html", ".shtml", ".xht", ".xhtml", ".svg", ".webp", ".avif"];

fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(items) = fs::read_dir(dir) {
        for item in items.flatten() {
            match item.file_type() {
                Ok(t) if t.is_dir() => total += dir_size(&item.path()),
                Ok(_) => total += item.metadata().map(|m| m.len()).unwrap_or(0),
                Err(_) => {}
            }
        }
    }
    total
}

fn register_prog_id(prog_id: &str, name: &str, exe: &str, icon_id: &str, command: &str, is_url: bool) -> std::io::Result<()> {
    let (key, _) = hkcu().create_subkey(format!(r"Software\Classes\{prog_id}"))?;
    key.set_value("", &name)?;
    key.set_value("FriendlyTypeName", &name)?;
    if is_url {
        key.set_value("URL Protocol", &"")?;
    }
    key.set_value("EditFlags", &2u32)?;
    key.create_subkey("DefaultIcon")?.0.set_value("", &format!("{exe},{icon_id}"))?;
    key.create_subkey(r"shell\open\command")?.0.set_value("", &command)?;
    let (app, _) = key.create_subkey("Application")?;
    app.set_value("ApplicationName", &NAME)?;
    app.set_value("ApplicationIcon", &format!("{exe},0"))?;
    app.set_value("ApplicationDescription", &DESCRIPTION)?;
    Ok(())
}

/// The Firefox version the installed browser is built on, from its application.ini.
fn firefox_version(dir: &Path) -> String {
    fs::read_to_string(dir.join("application.ini"))
        .ok()
        .and_then(|ini| ini.lines().find_map(|l| l.strip_prefix("Version=").map(|v| v.trim().to_string())))
        .unwrap_or_default()
}

pub fn register(dir: &Path, options: &Options) -> std::io::Result<()> {
    let exe = dir.join(EXE).display().to_string();
    let dir_text = dir.display().to_string();
    let id = app_id(dir);
    let command = format!("\"{exe}\" -osint -url \"%1\"");
    let size_kb = (dir_size(dir) / 1024).min(u32::MAX as u64) as u32;
    let uninstall = dir.join("uninstall.exe").display().to_string();

    // Apps & features.
    let (key, _) = hkcu().create_subkey(UNINSTALL_KEY)?;
    key.set_value("DisplayName", &NAME)?;
    key.set_value("DisplayVersion", &VERSION)?;
    key.set_value("DisplayIcon", &format!("{exe},0"))?;
    key.set_value("Publisher", &VENDOR)?;
    key.set_value("Comments", &format!("{DESCRIPTION} Built on Firefox {}.", firefox_version(dir)))?;
    key.set_value("InstallLocation", &dir_text)?;
    key.set_value("UninstallString", &format!("\"{uninstall}\""))?;
    key.set_value("QuietUninstallString", &format!("\"{uninstall}\" /S"))?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    key.set_value("EstimatedSize", &size_kb)?;
    key.set_value("AppId", &id)?;

    // Taskbar identity (read by the browser itself).
    hkcu().create_subkey(r"Software\Mozilla\Cut\TaskBarIDs")?.0.set_value(&dir_text, &id)?;

    // "Run" box and command line: typing "cut" opens the browser.
    let (key, _) = hkcu().create_subkey(format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{EXE}"))?;
    key.set_value("", &exe)?;
    key.set_value("Path", &dir_text)?;

    // Link and file handlers, named the way the browser looks for them.
    register_prog_id(&format!("FirefoxURL-{id}"), "Cut Browser URL", &exe, "-1", &command, true)?;
    register_prog_id(&format!("FirefoxHTML-{id}"), "Cut Browser HTML Document", &exe, "-2", &command, false)?;
    register_prog_id(&format!("FirefoxPDF-{id}"), "Cut Browser PDF Document", &exe, "-6", &command, false)?;

    let client = format!(r"Software\Clients\StartMenuInternet\{id}");
    let (key, _) = hkcu().create_subkey(&client)?;
    key.set_value("", &NAME)?;
    key.create_subkey("DefaultIcon")?.0.set_value("", &format!("{exe},0"))?;
    key.create_subkey(r"shell\open\command")?.0.set_value("", &format!("\"{exe}\""))?;
    let (caps, _) = key.create_subkey("Capabilities")?;
    caps.set_value("ApplicationName", &NAME)?;
    caps.set_value("ApplicationDescription", &DESCRIPTION)?;
    caps.set_value("ApplicationIcon", &format!("{exe},0"))?;
    caps.create_subkey("StartMenu")?.0.set_value("StartMenuInternet", &id)?;
    let (urls, _) = caps.create_subkey("URLAssociations")?;
    urls.set_value("http", &format!("FirefoxURL-{id}"))?;
    urls.set_value("https", &format!("FirefoxURL-{id}"))?;
    let (files, _) = caps.create_subkey("FileAssociations")?;
    for ext in FILE_TYPES {
        files.set_value(ext, &format!("FirefoxHTML-{id}"))?;
    }
    files.set_value(".pdf", &format!("FirefoxPDF-{id}"))?;
    hkcu().create_subkey(r"Software\RegisteredApplications")?.0.set_value(NAME, &format!(r"{client}\Capabilities"))?;

    // "Open with" lists.
    for ext in FILE_TYPES.iter().chain([".pdf"].iter()) {
        let prefix = if *ext == ".pdf" { "FirefoxPDF-" } else { "FirefoxHTML-" };
        hkcu().create_subkey(format!(r"Software\Classes\{ext}\OpenWithProgids"))?.0.set_value(format!("{prefix}{id}"), &"")?;
    }

    // Shortcuts carry the same identity, so a pinned taskbar icon and the
    // running browser group together.
    let exe_path = dir.join(EXE);
    let _ = shortcuts::create(&programs().join(format!("{NAME}.lnk")), &exe_path, dir, &id, DESCRIPTION);
    if options.desktop_shortcut {
        let _ = shortcuts::create(&desktop().join(format!("{NAME}.lnk")), &exe_path, dir, &id, DESCRIPTION);
    }
    shortcuts::notify_associations_changed();
    Ok(())
}

fn delete_value(path: &str, name: &str) {
    if let Ok(key) = hkcu().open_subkey_with_flags(path, KEY_WRITE) {
        let _ = key.delete_value(name);
    }
}

fn delete_key_if_empty(path: &str) {
    let empty = hkcu().open_subkey_with_flags(path, KEY_READ).ok().and_then(|k| k.query_info().ok()).is_some_and(|i| i.values == 0 && i.sub_keys == 0);
    if empty {
        let _ = hkcu().delete_subkey(path);
    }
}

pub fn uninstall(dir: &Path, options: &Options, progress: Progress) -> Result<(), String> {
    let dir = trim(dir);
    let id = app_id(&dir);
    progress(0.05, "Closing Cut Browser…");
    process::close_running(&dir);
    progress(0.2, "Removing Cut Browser from Windows…");
    for key in [
        format!(r"Software\Classes\FirefoxURL-{id}"),
        format!(r"Software\Classes\FirefoxHTML-{id}"),
        format!(r"Software\Classes\FirefoxPDF-{id}"),
        format!(r"Software\Clients\StartMenuInternet\{id}"),
        format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{EXE}"),
        UNINSTALL_KEY.to_string(),
    ] {
        let _ = hkcu().delete_subkey_all(key);
    }
    delete_value(r"Software\RegisteredApplications", NAME);
    delete_value(r"Software\Mozilla\Cut\TaskBarIDs", &dir.display().to_string());
    delete_key_if_empty(r"Software\Mozilla\Cut\TaskBarIDs");
    delete_key_if_empty(r"Software\Mozilla\Cut");
    for ext in FILE_TYPES.iter().chain([".pdf"].iter()) {
        let prefix = if *ext == ".pdf" { "FirefoxPDF-" } else { "FirefoxHTML-" };
        delete_value(&format!(r"Software\Classes\{ext}\OpenWithProgids"), &format!("{prefix}{id}"));
    }
    for folder in [programs(), desktop()] {
        let _ = fs::remove_file(folder.join(format!("{NAME}.lnk")));
    }
    progress(0.45, "Deleting files…");
    delete_dir(&dir);
    if options.remove_data {
        progress(0.8, "Deleting your browsing data…");
        delete_dir(&roaming_app_data().join("Cut"));
        delete_dir(&local_app_data().join("Cut"));
        let _ = hkcu().delete_subkey_all(r"Software\Mozilla\Cut");
    }
    shortcuts::notify_associations_changed();
    progress(1.0, "Done");
    Ok(())
}

pub fn launch(dir: &Path) {
    let _ = std::process::Command::new(dir.join(EXE)).current_dir(dir).spawn();
}

pub fn open_default_apps_settings() {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::HSTRING;
    let uri = format!("ms-settings:defaultapps?registeredAppUser={}", NAME.replace(' ', "%20"));
    unsafe {
        let result = ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL);
        if result.0 as isize <= 32 {
            ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from("ms-settings:defaultapps"), None, None, SW_SHOWNORMAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_match_the_original_installer() {
        // SHA-256 of the lower-cased folder, first four bytes in upper-case hex.
        let id = app_id(Path::new(r"C:\Users\x\AppData\Local\Programs\Cut Browser\"));
        assert!(id.starts_with("CutBrowser-") && id.len() == 19, "{id}");
        assert_eq!(id, app_id(Path::new(r"c:\users\x\appdata\local\programs\cut browser")));
    }
}
