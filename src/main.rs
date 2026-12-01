//! Starts Cut Search.

use std::net::SocketAddr;
use std::time::Duration;

use cut_search::app;
use cut_search::config::CONFIG;

/// Exit code Cut Browser reads as "port taken, try the next one".
const EXIT_PORT_IN_USE: i32 = 3;

#[tokio::main]
async fn main() {
    let address = format!("{}:{}", CONFIG.host, CONFIG.port);
    let listener = match tokio::net::TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("[cut] Port {} is already in use", CONFIG.port);
            std::process::exit(EXIT_PORT_IN_USE);
        }
        Err(err) => {
            eprintln!("[cut] {err}");
            std::process::exit(1);
        }
    };
    app::warm_up();
    let host = if CONFIG.host == "0.0.0.0" || CONFIG.host == "::" { "localhost" } else { CONFIG.host.as_str() };
    if CONFIG.embedded {
        // Cut Browser waits for this exact line to know the server is ready.
        println!("CUT_READY {}", CONFIG.port);
    } else {
        println!("\n  Cut is running → http://{host}:{}{}\n", CONFIG.port, if CONFIG.dev { "  (dev mode)" } else { "" });
    }
    if let Some(parent) = CONFIG.parent_pid {
        watch_parent(parent);
    }
    let service = app::router().into_make_service_with_connect_info::<SocketAddr>();
    if let Err(err) = axum::serve(listener, service).with_graceful_shutdown(shutdown()).await {
        eprintln!("[cut] {err}");
        std::process::exit(1);
    }
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    // Searches in flight don't hold up the exit.
    std::process::exit(0);
}

/// Inside Cut Browser the server lives only as long as the browser does,
/// even if the browser crashes and can't stop it.
fn watch_parent(pid: u32) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if !process_alive(pid) {
                std::process::exit(0);
            }
        }
    });
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    // Signal 0 checks for the process without touching it; EPERM means it
    // exists but belongs to someone else.
    let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            // Access denied still means it exists.
            return std::io::Error::last_os_error().raw_os_error() == Some(5);
        }
        let alive = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        CloseHandle(handle);
        alive
    }
}
