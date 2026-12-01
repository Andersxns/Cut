//! Cut Browser installer and uninstaller for Windows.
//!
//! One program does both: with the browser appended to it by the build
//! (cut-build), it installs; without, as uninstall.exe in the browser's
//! folder, it uninstalls.
//!
//! Installs per user into %LOCALAPPDATA%\Programs\Cut Browser, so it never
//! asks for administrator rights. Command line:
//!   Setup.exe [/S] [/D=<folder>] [/NoShortcut] [/NoLaunch]
//!   Setup.exe /Update /D=<folder> [/WaitFor=<pid>] [/Relaunch]
//!   uninstall.exe [/S] [/RemoveData]
//!
//! /Update is how Cut Browser updates itself (app/chrome/CutUpdate.sys.mjs):
//! silently, after the browser with process ID <pid> has quit, and once
//! every Cut Browser window (Tor windows too) has closed. Nothing is closed
//! for it, except with /Relaunch ("Restart to update"), which also starts
//! the new version afterwards.

use std::path::PathBuf;

use crate::{gui, installer};

#[derive(Clone, Debug)]
pub struct Options {
    pub silent: bool,
    pub uninstall: bool,
    pub remove_data: bool,
    pub desktop_shortcut: bool,
    pub launch: bool,
    pub update: bool,
    pub relaunch: bool,
    pub wait_for: u32,
    pub install_dir: Option<PathBuf>,
    /// Set when the uninstaller runs from %TEMP%.
    pub temp_uninstall_for: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            silent: false,
            uninstall: false,
            remove_data: false,
            desktop_shortcut: true,
            launch: true,
            update: false,
            relaunch: false,
            wait_for: 0,
            install_dir: None,
            temp_uninstall_for: None,
        }
    }
}

impl Options {
    fn parse(args: &[String], uninstaller: bool) -> Self {
        let mut o = Options { uninstall: uninstaller, ..Options::default() };
        for raw in args {
            let a = raw.trim();
            let lower = a.to_lowercase();
            let value = |n: usize| PathBuf::from(a[n..].trim_matches('"'));
            match lower.as_str() {
                "/s" | "--silent" => o.silent = true,
                "/removedata" => o.remove_data = true,
                "/noshortcut" => o.desktop_shortcut = false,
                "/nolaunch" => o.launch = false,
                "/update" => o.update = true,
                "/relaunch" => o.relaunch = true,
                _ if lower.starts_with("/d=") => o.install_dir = Some(value(3)),
                _ if lower.starts_with("/uninstall-for=") => {
                    o.uninstall = true;
                    o.temp_uninstall_for = Some(value(15));
                }
                _ if lower.starts_with("/waitfor=") => o.wait_for = a[9..].parse().unwrap_or(0),
                _ => {}
            }
        }
        if o.update {
            o.silent = true;
            // An update keeps the shortcuts you have: the desktop one only if it's there.
            o.desktop_shortcut = installer::desktop().join(format!("{}.lnk", installer::NAME)).exists();
        }
        if o.silent {
            o.launch = false;
        }
        o
    }

    fn target_dir(&self) -> PathBuf {
        self.install_dir.clone().or_else(installer::installed_dir).unwrap_or_else(installer::default_dir)
    }
}

fn quiet(_: f64, _: &str) {}

/// The uninstaller can't delete the folder it runs from, so it copies itself
/// to %TEMP% and continues from there.
fn relaunch_from_temp(args: &[String]) -> std::io::Result<()> {
    let me = std::env::current_exe()?;
    let dir = me.parent().unwrap().to_path_buf();
    let suffix: String = format!("{:08x}", std::process::id() ^ (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos()));
    let copy = std::env::temp_dir().join(format!("CutBrowserUninstall-{suffix}.exe"));
    std::fs::copy(&me, &copy)?;
    std::process::Command::new(copy).args(args).arg(format!("/uninstall-for={}", dir.display())).spawn()?;
    Ok(())
}

fn schedule_self_delete() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(me) = std::env::current_exe() {
        let _ = std::process::Command::new("cmd.exe")
            .raw_arg(format!("/c ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"", me.display()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

/// One update at a time: one may already be waiting for a Tor window to
/// close when Cut Browser quits again.
fn first_updater() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::w;
    unsafe {
        // Held (leaked) until this process exits.
        match CreateMutexW(None, true, w!("Local\\CutBrowserUpdate")) {
            Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => false,
        }
    }
}

pub fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = Options::parse(&args, !installer::has_payload());

    if options.uninstall && options.temp_uninstall_for.is_none() {
        let _ = relaunch_from_temp(&args);
        return;
    }

    let mut exit_code = 0;
    if options.update {
        if !first_updater() {
            return;
        }
        let dir = options.target_dir();
        if let Err(e) = installer::install(&dir, &options, &quiet) {
            eprintln!("{e}");
            exit_code = 1;
        }
        if options.relaunch {
            installer::launch(&dir);
        }
    } else if options.silent {
        let result = if options.uninstall {
            installer::uninstall(options.temp_uninstall_for.as_deref().unwrap(), &options, &quiet)
        } else {
            installer::install(&options.target_dir(), &options, &quiet)
        };
        if let Err(e) = result {
            eprintln!("{e}");
            exit_code = 1;
        }
    } else {
        gui::run(options.clone());
    }
    if options.temp_uninstall_for.is_some() {
        schedule_self_delete();
    }
    std::process::exit(exit_code);
}
