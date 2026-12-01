//! Drives a test instance of the staged Windows build over Marionette,
//! Firefox's remote-control protocol: run code in the browser's chrome and
//! take screenshots.
//!
//!   cut-build session start [--headed] [--fresh] [--size 1400x900]
//!   cut-build session eval "return Services.appinfo.name" [--content]
//!   cut-build session shot out.png [--content]
//!   cut-build session open https://example.com
//!   cut-build session stop
//!   cut-build shoot out.png "script body"

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde_json::{Value, json};

/// Evaluated in the browser window: captures the window as a PNG data URL.
const SNAP_JS: &str = include_str!("../../tools/snap.js");

struct Marionette {
    socket: TcpStream,
    buffer: Vec<u8>,
    next_id: u64,
}

impl Marionette {
    fn connect(port: u16, timeout: Duration) -> Result<Self> {
        let deadline = Instant::now() + timeout;
        loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(socket) => {
                    socket.set_read_timeout(Some(Duration::from_secs(120)))?;
                    let mut client = Marionette { socket, buffer: Vec::new(), next_id: 1 };
                    // The first message is the server's handshake.
                    client.read_message()?;
                    return Ok(client);
                }
                Err(e) if Instant::now() > deadline => bail!("Marionette didn't answer on port {port}: {e}"),
                Err(_) => std::thread::sleep(Duration::from_millis(300)),
            }
        }
    }

    fn read_message(&mut self) -> Result<Value> {
        loop {
            if let Some(colon) = self.buffer.iter().position(|b| *b == b':') {
                let length: usize = std::str::from_utf8(&self.buffer[..colon])?.parse()?;
                if self.buffer.len() >= colon + 1 + length {
                    let message: Value = serde_json::from_slice(&self.buffer[colon + 1..colon + 1 + length])?;
                    self.buffer.drain(..colon + 1 + length);
                    return Ok(message);
                }
            }
            let mut chunk = [0u8; 65536];
            let n = self.socket.read(&mut chunk)?;
            if n == 0 {
                bail!("Marionette closed the connection");
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }

    fn send(&mut self, command: &str, params: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let body = serde_json::to_vec(&json!([0, id, command, params]))?;
        self.socket.write_all(format!("{}:", body.len()).as_bytes())?;
        self.socket.write_all(&body)?;
        loop {
            let message = self.read_message()?;
            let Some(list) = message.as_array() else { continue };
            if list.get(1).and_then(Value::as_u64) != Some(id) {
                continue;
            }
            let error = &list[2];
            if !error.is_null() {
                return Err(anyhow!(
                    "{}: {}{}",
                    error["error"].as_str().unwrap_or(""),
                    error["message"].as_str().unwrap_or(""),
                    error["stacktrace"].as_str().map(|s| format!("\n{s}")).unwrap_or_default()
                ));
            }
            return Ok(list.get(3).cloned().unwrap_or(Value::Null));
        }
    }

    fn session(&mut self) -> Result<()> {
        self.send("WebDriver:NewSession", json!({ "capabilities": { "alwaysMatch": { "acceptInsecureCerts": true } } }))?;
        Ok(())
    }

    fn context(&mut self, value: &str) -> Result<()> {
        self.send("Marionette:SetContext", json!({ "value": value }))?;
        Ok(())
    }

    /// Runs `body` (an async function body) and returns its value.
    fn execute(&mut self, body: &str) -> Result<Value> {
        let script = format!("return (async (...args) => {{\n{body}\n}})(...arguments);");
        Ok(self.send("WebDriver:ExecuteScript", json!({ "script": script, "args": [] }))?["value"].clone())
    }

    fn screenshot(&mut self) -> Result<Vec<u8>> {
        let result = self.send("WebDriver:TakeScreenshot", json!({ "full": false, "hash": false }))?;
        Ok(base64::engine::general_purpose::STANDARD.decode(result["value"].as_str().unwrap_or(""))?)
    }
}

fn browser_dir() -> PathBuf {
    super::browser_dir()
}

fn port() -> u16 {
    // Another port reaches e.g. a Tor window started with --marionette.
    std::env::var("CUT_MARIONETTE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(2829)
}

fn profile() -> PathBuf {
    browser_dir().join(".build").join("test-profile")
}

fn with_session<T>(context: &str, f: impl FnOnce(&mut Marionette) -> Result<T>) -> Result<T> {
    let mut m = Marionette::connect(port(), Duration::from_secs(60))?;
    m.session()?;
    m.context(context)?;
    let result = f(&mut m);
    let _ = m.send("WebDriver:DeleteSession", json!({}));
    result
}

/// The test browser's main process, found by the test profile on its
/// command line. Only this instance (and its own child processes) is ever
/// stopped, so a Cut Browser you have open yourself is left alone.
fn test_browser_pids() -> Vec<u32> {
    let profile = profile().display().to_string().replace('\'', "''");
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name = 'cut.exe'\" | Where-Object {{ $_.CommandLine -and $_.CommandLine.Contains('{profile}') -and -not $_.CommandLine.Contains('-contentproc') }} | ForEach-Object {{ $_.ProcessId }}"
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    out.split_whitespace().filter_map(|p| p.parse().ok()).collect()
}

fn alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    out.split_whitespace().any(|w| w == pid.to_string())
}

pub fn session(args: &[String]) -> Result<()> {
    let has = |f: &str| args.iter().any(|a| a == f);
    let opt = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let context = if has("--content") { "content" } else { "chrome" };
    match args.first().map(String::as_str) {
        Some("start") => {
            let profile = profile();
            if has("--fresh") {
                let _ = std::fs::remove_dir_all(&profile);
            }
            std::fs::create_dir_all(&profile)?;
            std::fs::write(
                profile.join("user.js"),
                format!(
                    "user_pref(\"marionette.port\", {});\nuser_pref(\"browser.sessionstore.resume_from_crash\", false);\nuser_pref(\"remote.prefs.recommended\", false);\n",
                    port()
                ),
            )?;
            let exe =
                std::env::var("CUT_EXE").map(PathBuf::from).unwrap_or_else(|_| browser_dir().join(".build").join("win").join("Cut Browser").join("cut.exe"));
            let mut command = Command::new(&exe);
            command.arg("-profile").arg(&profile).args(["-no-remote", "-purgecaches", "--marionette", "--remote-allow-system-access"]);
            // Newer Firefox also wants this before it lets Marionette into the chrome.
            command.env("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS", "1");
            if !has("--headed") {
                command.arg("--headless");
            }
            let child = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("couldn't start {}", exe.display()))?;
            std::fs::write(browser_dir().join(".build").join("test-session.pid"), child.id().to_string())?;
            let size = opt("--size").unwrap_or_else(|| "1400x900".into());
            let (w, h) = size.split_once('x').context("--size is WIDTHxHEIGHT")?;
            let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
            with_session("chrome", |m| {
                // Right after startup the window may not be ready for commands yet.
                for attempt in 1.. {
                    let tried = m.send("WebDriver:SetWindowRect", json!({ "width": w, "height": h })).and_then(|_| {
                        m.execute("return { name: Services.appinfo.name, vendor: Services.appinfo.vendor, version: Services.appinfo.version, profile: Services.dirsvc.get(\"ProfD\", Ci.nsIFile).path, userData: Services.dirsvc.get(\"DefProfRt\", Ci.nsIFile).path }")
                    });
                    match tried {
                        Ok(mut info) => {
                            info["pid"] = json!(child.id());
                            println!("{}", serde_json::to_string_pretty(&info)?);
                            return Ok(());
                        }
                        Err(e) if attempt >= 10 => return Err(e),
                        Err(_) => std::thread::sleep(Duration::from_millis(1500)),
                    }
                }
                Ok(())
            })
        }
        Some("eval") => {
            let result = with_session(context, |m| m.execute(args.get(1).map(String::as_str).unwrap_or("")))?;
            match result {
                Value::String(s) => println!("{s}"),
                other => println!("{}", serde_json::to_string_pretty(&other)?),
            }
            Ok(())
        }
        Some("shot") => {
            let file = args.get(1).cloned().unwrap_or_else(|| "shot.png".into());
            let png = with_session(context, |m| m.screenshot())?;
            std::fs::write(&file, &png)?;
            println!("{file} ({} bytes)", png.len());
            Ok(())
        }
        Some("open") => {
            let url = args.get(1).context("open needs a URL")?.clone();
            with_session("content", |m| m.send("WebDriver:Navigate", json!({ "url": url })))?;
            println!("ok");
            Ok(())
        }
        Some("stop") => {
            if let Ok(mut m) = Marionette::connect(port(), Duration::from_secs(5)) {
                let _ = m.session();
                let _ = m.send("Marionette:Quit", json!({ "flags": ["eForceQuit"] }));
            }
            // Wait for the test browser to exit, and force only its own
            // process tree (content processes and its Cut Search) if it
            // hangs. The PID started is Firefox's launcher, which hands over
            // to a new main process, so the main process is found by its
            // test-profile command line.
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut pids = test_browser_pids();
            while pids.iter().any(|p| alive(*p)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(400));
                pids.retain(|p| alive(*p));
            }
            for pid in pids.iter().filter(|p| alive(**p)) {
                let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            let _ = std::fs::remove_file(browser_dir().join(".build").join("test-session.pid"));
            std::thread::sleep(Duration::from_millis(500));
            println!("stopped");
            Ok(())
        }
        _ => {
            println!("usage: start | eval <js> | shot <file> | open <url> | stop");
            Ok(())
        }
    }
}

/// Runs a script in the browser window, then snapshots it within the same
/// command (so focus-dependent UI stays open).
pub fn shoot(args: &[String]) -> Result<()> {
    let out = args.first().context("usage: shoot out.png \"script body\"")?;
    let body = args.get(1).map(String::as_str).unwrap_or("");
    let script = format!("{SNAP_JS}\n{body}\nawait new Promise(r => setTimeout(r, 400));\nreturn await cutSnapshot();");
    let shot = with_session("chrome", |m| m.execute(&script))?;
    let data_url = shot.as_str().context("the snapshot didn't come back")?;
    let encoded = data_url.split_once(',').map(|(_, b)| b).unwrap_or("");
    std::fs::write(out, base64::engine::general_purpose::STANDARD.decode(encoded)?)?;
    println!("{out}");
    Ok(())
}
