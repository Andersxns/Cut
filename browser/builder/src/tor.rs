//! Tor for Cut Browser's Tor windows, from the Tor Project's "expert bundle"
//! (the Tor client and its pluggable transports, as shipped in Tor Browser).
//! Everything lands in the app's tor/ folder:
//!   tor(.exe) and, on Linux, the libraries it needs
//!   pluggable_transports/lyrebird(.exe)   obfs4, meek, Snowflake and WebTunnel bridges
//!   pluggable_transports/pt_config.json   the built-in bridges
//!   geoip, geoip6                          country data for relays
//!   licenses/                              Tor's and its components' licenses

use std::io::Read;
use std::path::Path;

use anyhow::{Result, bail};
use regex::Regex;

const LICENSES: &[&str] = &["tor", "lyrebird", "openssl", "libevent", "zlib"];

pub struct TorFile {
    pub rel: String,
    pub mode: u32,
    pub data: Vec<u8>,
}

/// Maps a path in the expert bundle to its place in tor/, or None to leave
/// it out (debug symbols, tor-gencert and the Conjure transport, which Cut
/// Browser doesn't offer).
fn destination(name: &str) -> Option<String> {
    let binary = Regex::new(r"^tor/(tor(\.exe)?|lib[^/]+\.so[.\d]*)$").unwrap();
    let transport = Regex::new(r"^tor/pluggable_transports/(lyrebird(\.exe)?|pt_config\.json)$").unwrap();
    let geoip = Regex::new(r"^data/geoip6?$").unwrap();
    let license = Regex::new(r"^docs/([a-z]+)\.txt$").unwrap();
    if binary.is_match(name) || transport.is_match(name) {
        return Some(name[4..].to_string());
    }
    if geoip.is_match(name) {
        return Some(name[5..].to_string());
    }
    license.captures(name).filter(|m| LICENSES.contains(&&m[1])).map(|m| format!("licenses/{}.txt", &m[1]))
}

pub fn tor_files(bundle: &Path) -> Result<Vec<TorFile>> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(bundle)?));
    let mut files = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry.path()?.to_string_lossy().replace('\\', "/");
        let name = name.trim_start_matches("./").to_string();
        let Some(rel) = destination(&name) else { continue };
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        let file_name = rel.rsplit('/').next().unwrap();
        let executable = !(file_name.ends_with(".json") || file_name.ends_with(".txt") || file_name == "geoip" || file_name == "geoip6");
        files.push(TorFile { rel, mode: if executable { 0o755 } else { 0o644 }, data });
    }
    for want in ["pluggable_transports/pt_config.json", "geoip", "geoip6"] {
        if !files.iter().any(|f| f.rel == want) {
            bail!("The Tor expert bundle has no {want}");
        }
    }
    if !files.iter().any(|f| f.rel == "tor" || f.rel == "tor.exe") {
        bail!("The Tor expert bundle has no tor executable");
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_paths() {
        assert_eq!(destination("tor/tor.exe").as_deref(), Some("tor.exe"));
        assert_eq!(destination("tor/libevent-2.1.so.7").as_deref(), Some("libevent-2.1.so.7"));
        assert_eq!(destination("tor/pluggable_transports/lyrebird").as_deref(), Some("pluggable_transports/lyrebird"));
        assert_eq!(destination("data/geoip6").as_deref(), Some("geoip6"));
        assert_eq!(destination("docs/openssl.txt").as_deref(), Some("licenses/openssl.txt"));
        assert_eq!(destination("tor/tor-gencert"), None);
        assert_eq!(destination("docs/conjure.txt"), None);
    }
}
