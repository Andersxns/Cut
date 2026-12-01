//! Finding, closing and waiting for the processes Cut Browser runs.

use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
use windows::core::{BOOL, PWSTR};

/// Every process Cut Browser starts out of its own folder: the browser (a
/// Tor window is a second copy of it), Cut Search, and Tor with its bridge
/// client. tor and lyrebird come last so the browser is closed first: Tor
/// then quits by itself, and nothing restarts it.
const RUNNING_NAMES: [&str; 4] = ["cut.exe", "cut-search.exe", "tor.exe", "lyrebird.exe"];

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn inside(path: &str, dir: &Path) -> bool {
    let prefix = format!("{}\\", dir.display()).to_lowercase();
    path.to_lowercase().starts_with(&prefix)
}

/// Process IDs of Cut Browser's processes running from `dir`, in the order above.
pub fn running_from(dir: &Path) -> Vec<u32> {
    let mut found: Vec<(usize, u32)> = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            if let Some(rank) = RUNNING_NAMES.iter().position(|n| *n == name) {
                // Not ours to inspect means not ours to close either.
                if image_path(entry.th32ProcessID).is_some_and(|p| inside(&p, dir)) {
                    found.push((rank, entry.th32ProcessID));
                }
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, pid)| pid).collect()
}

pub fn is_running(dir: &Path) -> bool {
    !running_from(dir).is_empty()
}

unsafe extern "system" fn close_windows_of(hwnd: HWND, pid: LPARAM) -> BOOL {
    let mut owner = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == pid.0 as u32 && IsWindowVisible(hwnd).as_bool() {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    BOOL(1)
}

fn kill(pid: u32) {
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
            let _ = TerminateProcess(handle, 1);
            WaitForSingleObject(handle, 5000);
            let _ = CloseHandle(handle);
        }
    }
}

/// Asks Cut Browser's windows to close (so it can save your session), then
/// stops whatever is still running.
pub fn close_running(dir: &Path) {
    for pid in running_from(dir) {
        unsafe {
            let _ = EnumWindows(Some(close_windows_of), LPARAM(pid as isize));
        }
    }
    std::thread::sleep(Duration::from_millis(1500));
    for pid in running_from(dir) {
        kill(pid);
    }
}

/// Waits (up to `wait`) for process `pid` to exit, if it runs from `dir`.
pub fn wait_for_exit_if_from(pid: u32, dir: &Path, wait: Duration) {
    if !image_path(pid).is_some_and(|p| inside(&p, dir)) {
        return; // already gone, or not ours
    }
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(handle, wait.as_millis() as u32);
            let _ = CloseHandle(handle);
        }
    }
}

