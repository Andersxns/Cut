//! Cut Browser's installer and uninstaller (see setup.rs). It is for
//! Windows; elsewhere the program only says so.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod installer;
#[cfg(windows)]
mod process;
#[cfg(windows)]
mod setup;
#[cfg(windows)]
mod shortcuts;

#[cfg(windows)]
fn main() {
    setup::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Cut Browser's installer is for Windows. On Linux, use the .deb or the .tar.xz with install.sh.");
    std::process::exit(1);
}
