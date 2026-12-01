//! Downloads into the cache once, verifying each file against the checksum
//! its publisher lists. A file that is already cached is re-verified, not
//! fetched again.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256, Sha512};

fn client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder().user_agent("cut-build").timeout(None).connect_timeout(Duration::from_secs(30)).build().expect("HTTP client")
}

pub fn fetch_text(url: &str) -> Result<String> {
    let response = client().get(url).timeout(Duration::from_secs(60)).send().with_context(|| url.to_string())?;
    if !response.status().is_success() {
        bail!("{url}: HTTP {}", response.status().as_u16());
    }
    Ok(response.text()?)
}

#[derive(Clone, Copy)]
pub enum Algorithm {
    Sha256,
    Sha512,
}

enum Hasher {
    Sha256(Sha256),
    Sha512(Sha512),
}

impl Hasher {
    fn new(a: Algorithm) -> Self {
        match a {
            Algorithm::Sha256 => Hasher::Sha256(Sha256::new()),
            Algorithm::Sha512 => Hasher::Sha512(Sha512::new()),
        }
    }
    fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Sha256(h) => h.update(data),
            Hasher::Sha512(h) => h.update(data),
        }
    }
    fn hex(self) -> String {
        match self {
            Hasher::Sha256(h) => hex::encode(h.finalize()),
            Hasher::Sha512(h) => hex::encode(h.finalize()),
        }
    }
}

fn hash_file(file: &Path, algorithm: Algorithm) -> Result<String> {
    let mut hasher = Hasher::new(algorithm);
    let mut f = File::open(file)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.hex())
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1048576.0)
}

pub fn download(url: &str, dest: &Path, algorithm: Algorithm, digest: &str) -> Result<PathBuf> {
    fs::create_dir_all(dest.parent().unwrap())?;
    let name = dest.file_name().unwrap().to_string_lossy().into_owned();
    if dest.exists() {
        if hash_file(dest, algorithm)? == digest {
            println!("  ✓ {name} (cached)");
            return Ok(dest.to_path_buf());
        }
        println!("  ! {name} is damaged; downloading again");
        fs::remove_file(dest)?;
    }
    let mut response = client().get(url).send().with_context(|| url.to_string())?;
    if !response.status().is_success() {
        bail!("{url}: HTTP {}", response.status().as_u16());
    }
    let total = response.content_length().unwrap_or(0);
    let part = dest.with_extension("part");
    let mut out = File::create(&part)?;
    let mut hasher = Hasher::new(algorithm);
    let mut done = 0u64;
    let mut last = Instant::now();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        done += n as u64;
        if last.elapsed() > Duration::from_secs(5) {
            last = Instant::now();
            println!("    {name}: {}{}", mb(done), if total > 0 { format!(" of {}", mb(total)) } else { String::new() });
        }
    }
    drop(out);
    let got = hasher.hex();
    if got != digest {
        let _ = fs::remove_file(&part);
        bail!("{name}: checksum mismatch (expected {}…, got {}…)", &digest[..16], &got[..16]);
    }
    fs::rename(&part, dest)?;
    println!("  ✓ {name} ({}, {} verified)", mb(done), if matches!(algorithm, Algorithm::Sha256) { "sha256" } else { "sha512" });
    Ok(dest.to_path_buf())
}

/// Parses "<digest>  <path>" checksum lists (SHA512SUMS, sha256sums).
pub fn parse_sums(text: &str) -> HashMap<String, String> {
    let re = regex::Regex::new(r"^([0-9a-f]{64,128})\s+\*?(.+?)\s*$").unwrap();
    text.lines().filter_map(|l| re.captures(l)).map(|m| (m[2].to_string(), m[1].to_string())).collect()
}
