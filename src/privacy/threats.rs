//! Dangerous and deceptive site protection. Cut downloads public blocklists
//! and checks result links against them locally — your searches are never
//! sent anywhere to be checked.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

use regex::Regex;
use url::Url;

use crate::engines::TorrentHit;
use crate::net::client::{Fetch, Upstream};
use crate::util::text::now_ms;

struct Feed {
    name: &'static str,
    kind: &'static str,
    url: &'static str,
    parse: fn(&str) -> Vec<String>,
}

const FEEDS: &[Feed] = &[
    Feed {
        name: "URLhaus (abuse.ch)",
        kind: "malware",
        url: "https://urlhaus.abuse.ch/downloads/hostfile/",
        parse: |text| {
            text.lines()
                .filter_map(|l| l.strip_prefix("127.0.0.1"))
                .filter(|rest| rest.starts_with(char::is_whitespace))
                .filter_map(|rest| rest.split_whitespace().next())
                .map(str::to_string)
                .collect()
        },
    },
    Feed {
        name: "Phishing Army",
        kind: "phishing",
        url: "https://phishing.army/download/phishing_army_blocklist.txt",
        parse: |text| text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect(),
    },
    Feed {
        name: "OpenPhish",
        kind: "phishing",
        url: "https://openphish.com/feed.txt",
        parse: |text| {
            text.lines().filter_map(|l| Url::parse(l.trim()).ok()).filter_map(|u| u.host_str().map(str::to_string)).filter(|h| !h.is_empty()).collect()
        },
    },
];

const REFRESH_MS: i64 = 12 * 3_600_000;

#[derive(Default)]
struct Lists {
    hosts: HashMap<String, &'static str>,
    updated: i64,
    last_error: String,
}

static LISTS: LazyLock<RwLock<Lists>> = LazyLock::new(Default::default);
static LOADING: AtomicBool = AtomicBool::new(false);

async fn refresh() {
    let net = Upstream::default();
    let fetches = FEEDS.iter().map(|feed| {
        let net = net.clone();
        async move { (feed, net.text(feed.url, Fetch::get(30_000).header("Accept", "text/plain")).await) }
    });
    let mut next = HashMap::new();
    let mut ok = 0;
    let mut error = String::new();
    for (feed, result) in futures::future::join_all(fetches).await {
        match result {
            Ok(text) => {
                for host in (feed.parse)(&text) {
                    let host = host.to_lowercase();
                    next.insert(host.strip_prefix("www.").unwrap_or(&host).to_string(), feed.kind);
                }
                ok += 1;
            }
            Err(err) => error = format!("{}: {}", feed.name, err.message),
        }
    }
    let mut lists = LISTS.write().unwrap();
    if ok > 0 {
        lists.hosts = next;
        lists.updated = now_ms();
        lists.last_error = if ok == FEEDS.len() { String::new() } else { error };
    } else {
        lists.last_error = error;
    }
}

/// Starts a background refresh when the lists are missing or stale.
pub fn ensure_threat_lists() {
    let stale = now_ms() - LISTS.read().unwrap().updated > REFRESH_MS;
    if stale && !LOADING.swap(true, Ordering::SeqCst) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async {
                refresh().await;
                LOADING.store(false, Ordering::SeqCst);
            });
        } else {
            LOADING.store(false, Ordering::SeqCst);
        }
    }
}

/// "malware" | "phishing" | None for a host name (checks parent domains too).
pub fn threat_for(hostname: &str) -> Option<&'static str> {
    let lists = LISTS.read().unwrap();
    if lists.hosts.is_empty() || hostname.is_empty() {
        return None;
    }
    let lower = hostname.to_lowercase();
    let host = lower.strip_prefix("www.").unwrap_or(&lower);
    let parts: Vec<&str> = host.split('.').collect();
    (0..parts.len().saturating_sub(1)).find_map(|i| lists.hosts.get(&parts[i..].join(".")).copied())
}

pub struct ThreatStatus {
    pub count: usize,
    pub updated: i64,
    pub loading: bool,
    pub error: String,
    pub feeds: Vec<&'static str>,
}

pub fn threat_list_status() -> ThreatStatus {
    let lists = LISTS.read().unwrap();
    ThreatStatus {
        count: lists.hosts.len(),
        updated: lists.updated,
        loading: LOADING.load(Ordering::SeqCst),
        error: lists.last_error.clone(),
        feeds: FEEDS.iter().map(|f| f.name).collect(),
    }
}

// ---------- Dangerous downloads (torrents) ----------

static EXECUTABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(exe|scr|com|bat|cmd|pif|vbs|vbe|jse?|wsf|wsh|msi|lnk|hta|cpl|ps1|reg|apk)$").unwrap());
static DISGUISED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(mp4|mkv|avi|mov|wmv|m4v|mp3|flac|wav|pdf|epub|jpe?g|png|docx?|txt|srt)\s*\.(exe|scr|com|bat|cmd|pif|vbs|js|lnk|msi|hta)$").unwrap()
});
static SCAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(codec (pack )?required|password (in|protected)|click (here|link)|survey|free download now|full crack keygen serial)\b").unwrap()
});

/// A reason when a torrent looks like malware bait.
pub fn download_risk(torrent: &TorrentHit) -> Option<&'static str> {
    let name = &torrent.name;
    if DISGUISED.is_match(name) {
        return Some("Disguised program file");
    }
    if ["video", "audio", "books", "anime"].contains(&torrent.category.as_str()) && EXECUTABLE.is_match(name) {
        return Some("Program file in a media torrent");
    }
    if SCAM.is_match(name) {
        return Some("Wording common in scam torrents");
    }
    if torrent.virus >= 0.5 {
        return Some("Flagged by Knaben’s malware check");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn torrent(name: &str, category: &str, virus: f64) -> TorrentHit {
        TorrentHit { name: name.into(), category: category.into(), virus, ..Default::default() }
    }

    #[test]
    fn suspicious_torrents_are_recognised() {
        assert_eq!(download_risk(&torrent("New.Movie.2026.1080p.mp4.exe", "video", 0.0)), Some("Disguised program file"));
        assert_eq!(download_risk(&torrent("Album 2026 setup.exe", "audio", 0.0)), Some("Program file in a media torrent"));
        assert_eq!(download_risk(&torrent("Movie 2026 [codec required]", "video", 0.0)), Some("Wording common in scam torrents"));
        assert_eq!(download_risk(&torrent("LibreOffice 26.2 x64.msi", "apps", 0.0)), None);
        assert_eq!(download_risk(&torrent("Ubuntu 26.04 Desktop", "apps", 0.8)), Some("Flagged by Knaben’s malware check"));
    }
}
