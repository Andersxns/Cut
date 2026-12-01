//! Builds Cut Browser.
//!
//!   cut-build                       Windows and Linux packages for this system's platform
//!   cut-build --target win          Windows only (or: linux)
//!   cut-build --stage-only          stop after assembling the app folder
//!   cut-build --interface-only      re-apply the interface to a staged build
//!   cut-build --fetch-only          just download (and verify) the sources
//!   cut-build icons                 redraw Cut Search's icons in public/img
//!   cut-build session …             drive a test instance of the staged build
//!   cut-build shoot out.png "js"    run a script in it and take a screenshot
//!
//! Cut Search and the Windows installer are built from this workspace with
//! cargo; --cut-search <file> and --setup <file> use binaries built earlier.
//! FIREFOX_VERSION / TOR_VERSION pin versions; by default the newest Firefox
//! release and the newest Tor Browser's Tor are used, so rebuilding picks up
//! security fixes.

mod binaries;
mod download;
mod icons;
mod linux;
mod omni;
mod product;
mod session;
mod sources;
mod tor;
mod windows;
mod zip;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, bail};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Windows,
    Linux,
}

impl Target {
    /// The Rust target Cut Search is built for. On Linux it's linked
    /// statically (musl), so it runs on any distribution.
    fn rust_target(self) -> &'static str {
        match self {
            Target::Windows => "x86_64-pc-windows-msvc",
            Target::Linux => "x86_64-unknown-linux-musl",
        }
    }
}

/// The browser/ folder, where app/, installer/ and the build folders live.
fn browser_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn repo_root() -> PathBuf {
    browser_dir().parent().unwrap().to_path_buf()
}

struct Args {
    list: Vec<String>,
}

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.list.iter().any(|a| a == name)
    }
    fn option(&self, name: &str) -> Option<String> {
        self.list.iter().position(|a| a == name).and_then(|i| self.list.get(i + 1)).cloned()
    }
}

fn step(message: &str) {
    println!("\n▸ {message}");
}

/// Builds one of this workspace's programs with cargo and returns its path.
fn cargo_build(package: &str, binary: &str, target: Target) -> Result<PathBuf> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let rust_target = target.rust_target();
    let status = Command::new(&cargo)
        .current_dir(repo_root())
        .args(["build", "--release", "--locked", "-p", package, "--bin", binary, "--target", rust_target])
        .status()
        .with_context(|| format!("couldn't run {cargo}"))?;
    if !status.success() {
        bail!("building {package} for {rust_target} failed (is the target installed? rustup target add {rust_target})");
    }
    let target_dir = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| repo_root().join("target"));
    let exe = if target == Target::Windows { format!("{binary}.exe") } else { binary.to_string() };
    Ok(target_dir.join(rust_target).join("release").join(exe))
}

fn cut_search_binary(args: &Args, target: Target) -> Result<PathBuf> {
    match args.option("--cut-search") {
        Some(path) => Ok(PathBuf::from(path)),
        None => cargo_build("cut-search", "cut-search", target),
    }
}

fn main() -> Result<()> {
    let args = Args { list: std::env::args().skip(1).collect() };
    match args.list.first().map(String::as_str) {
        Some("icons") => return write_site_icons(),
        Some("session") => return session::session(&args.list[1..]),
        Some("shoot") => return session::shoot(&args.list[1..]),
        _ => {}
    }
    let here = browser_dir();
    let app_dir = here.join("app");
    let cache = here.join(".cache");
    // CUT_BUILD_DIR builds somewhere else, e.g. while a staged copy is running.
    let build_dir = std::env::var("CUT_BUILD_DIR").map(PathBuf::from).unwrap_or_else(|_| here.join(".build"));
    let dist = here.join("dist");
    let default_targets = if cfg!(windows) { "win" } else { "linux" };
    let targets: Vec<Target> = args
        .option("--target")
        .unwrap_or_else(|| default_targets.into())
        .split(',')
        .map(|t| match t.trim() {
            "win" | "windows" => Ok(Target::Windows),
            "linux" => Ok(Target::Linux),
            other => bail!("unknown target {other} (use win or linux)"),
        })
        .collect::<Result<_>>()?;
    let started = Instant::now();

    if args.flag("--interface-only") {
        step("Re-applying the interface to the Windows build");
        let cut_search = cut_search_binary(&args, Target::Windows)?;
        println!("  {}", windows::reapply_interface(&build_dir.join("win"), &app_dir, &cut_search)?.display());
        return Ok(());
    }

    let versions = sources::resolve_versions()?;
    println!("{} {} on Firefox {}, with Tor from Tor Browser {}", product::NAME, product::VERSION, versions.firefox, versions.tor);

    step("Fetching sources");
    let fetched: Vec<(Target, sources::Sources)> = targets.iter().map(|t| Ok((*t, sources::fetch_sources(&cache, &versions, *t)?))).collect::<Result<_>>()?;
    if args.flag("--fetch-only") {
        return Ok(());
    }
    std::fs::create_dir_all(&dist)?;
    // What went into these packages; the release workflow puts it in the notes.
    let summary = serde_json::json!({ "cutBrowser": product::VERSION, "firefox": versions.firefox, "tor": versions.tor });
    std::fs::write(dist.join("versions.json"), format!("{}\n", serde_json::to_string_pretty(&summary)?))?;

    for (target, src) in fetched {
        match target {
            Target::Windows => {
                if !cfg!(windows) {
                    bail!("Windows builds need Windows (Mozilla's installer is unpacked with Windows' tar).");
                }
                step("Building Cut Search for Windows");
                let cut_search = cut_search_binary(&args, target)?;
                step("Assembling Cut Browser for Windows");
                let work = build_dir.join("win");
                let staged = windows::stage_windows(&src.firefox, &src.tor, &cut_search, &work, &app_dir)?;
                println!("  {} (Firefox {})", staged.stage.display(), staged.version);
                if !args.flag("--stage-only") {
                    step("Building the Windows installer");
                    let setup = match args.option("--setup") {
                        Some(path) => PathBuf::from(path),
                        None => cargo_build("cut-setup", "cut-setup", target)?,
                    };
                    let manifest = here.join("installer").join("windows").join("app.manifest");
                    println!("  {}", windows::build_windows_installer(&staged.stage, &setup, &manifest, &work, &dist)?.display());
                }
            }
            Target::Linux => {
                step("Building Cut Search for Linux");
                let cut_search = cut_search_binary(&args, target)?;
                step("Building Cut Browser for Linux");
                for out in linux::build_linux(&src.firefox, &src.tor, &cut_search, &build_dir.join("linux"), &app_dir, &dist, &versions)? {
                    println!("  {}", out.display());
                }
            }
        }
    }
    println!("\nDone in {} s.", started.elapsed().as_secs());
    Ok(())
}

/// Redraws Cut Search's favicon and app icons (public/img).
fn write_site_icons() -> Result<()> {
    let out = repo_root().join("public").join("img");
    std::fs::create_dir_all(&out)?;
    for (name, data) in icons::site_icons() {
        std::fs::write(out.join(name), &data)?;
        println!("  {name:<22} {} bytes", data.len());
    }
    Ok(())
}
