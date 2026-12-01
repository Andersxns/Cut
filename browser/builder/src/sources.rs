//! Where Cut Browser's ingredients come from. FIREFOX_VERSION and TOR_VERSION
//! pin a version; otherwise the newest Firefox release and the Tor from the
//! newest Tor Browser release are used. (Cut Search is built from this
//! repository, so there is no runtime to fetch for it.)

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::Target;
use crate::download::{Algorithm, download, fetch_text, parse_sums};

const MOZ: &str = "https://archive.mozilla.org/pub/firefox/releases";
const TOR: &str = "https://archive.torproject.org/tor-package-archive/torbrowser";

#[derive(Clone, Debug, serde::Serialize)]
pub struct Versions {
    pub firefox: String,
    pub tor: String,
}

pub fn resolve_versions() -> Result<Versions> {
    let firefox = match std::env::var("FIREFOX_VERSION").ok().filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            let data: Value = serde_json::from_str(&fetch_text("https://product-details.mozilla.org/1.0/firefox_versions.json")?)?;
            data["LATEST_FIREFOX_VERSION"].as_str().context("no LATEST_FIREFOX_VERSION")?.to_string()
        }
    };
    // Tor's "expert bundle" is published with each Tor Browser release.
    let tor = match std::env::var("TOR_VERSION").ok().filter(|v| !v.is_empty()) {
        Some(v) => v,
        None => {
            let data: Value = serde_json::from_str(&fetch_text("https://aus1.torproject.org/torbrowser/update_3/release/download-linux-x86_64.json")?)?;
            data["version"].as_str().context("no Tor Browser version")?.to_string()
        }
    };
    Ok(Versions { firefox, tor })
}

pub struct Sources {
    pub firefox: PathBuf,
    pub tor: PathBuf,
}

fn encode_path(path: &str) -> String {
    path.split('/').map(|p| p.replace(' ', "%20")).collect::<Vec<_>>().join("/")
}

pub fn fetch_sources(cache: &Path, v: &Versions, target: Target) -> Result<Sources> {
    let moz_sums = parse_sums(&fetch_text(&format!("{MOZ}/{}/SHA512SUMS", v.firefox))?);
    let tor_sums = parse_sums(&fetch_text(&format!("{TOR}/{}/sha256sums-signed-build.txt", v.tor))?);
    let (moz, file, tor) = match target {
        Target::Windows => (
            format!("win64/en-US/Firefox Setup {}.exe", v.firefox),
            format!("firefox-{}-win64.exe", v.firefox),
            format!("tor-expert-bundle-windows-x86_64-{}.tar.gz", v.tor),
        ),
        Target::Linux => (
            format!("linux-x86_64/en-US/firefox-{}.tar.xz", v.firefox),
            format!("firefox-{}-linux-x86_64.tar.xz", v.firefox),
            format!("tor-expert-bundle-linux-x86_64-{}.tar.gz", v.tor),
        ),
    };
    let moz_digest = moz_sums.get(&moz).with_context(|| format!("SHA512SUMS has no entry for {moz}"))?;
    let firefox = download(&format!("{MOZ}/{}/{}", v.firefox, encode_path(&moz)), &cache.join(&file), Algorithm::Sha512, moz_digest)?;
    let tor_digest = tor_sums.get(&tor).with_context(|| format!("Tor's sha256sums-signed-build.txt has no entry for {tor}"))?;
    let tor = download(&format!("{TOR}/{}/{tor}", v.tor), &cache.join(&tor), Algorithm::Sha256, tor_digest)?;
    Ok(Sources { firefox, tor })
}
