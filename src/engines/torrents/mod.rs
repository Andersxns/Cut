//! Shared torrent helpers: info-hash normalisation, magnet links, categories.

use std::sync::LazyLock;

use regex::Regex;

use crate::util::url::encode_component;

pub mod sources;

pub struct Category {
    pub id: &'static str,
    pub name: &'static str,
    pub adult: bool,
}

pub const CATEGORIES: &[Category] = &[
    Category { id: "all", name: "All", adult: false },
    Category { id: "video", name: "Movies & TV", adult: false },
    Category { id: "audio", name: "Music & Audio", adult: false },
    Category { id: "apps", name: "Software", adult: false },
    Category { id: "games", name: "Games", adult: false },
    Category { id: "books", name: "Books", adult: false },
    Category { id: "anime", name: "Anime", adult: false },
    Category { id: "other", name: "Other", adult: false },
    Category { id: "xxx", name: "Adult", adult: true },
];

pub fn category_ids() -> Vec<&'static str> {
    CATEGORIES.iter().map(|c| c.id).collect()
}

pub const PUBLIC_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://tracker.bittor.pw:1337/announce",
];

const BASE32: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Accepts a 40-char hex or 32-char base32 BTIH and returns lower-case hex.
pub fn normalize_hash(value: &str) -> String {
    let hash = value.trim();
    if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return hash.to_lowercase();
    }
    if hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)) {
        let mut bits = String::new();
        for ch in hash.to_uppercase().chars() {
            bits.push_str(&format!("{:05b}", BASE32.find(ch).unwrap_or(0)));
        }
        let mut hex = String::new();
        let mut i = 0;
        while i + 4 <= bits.len() {
            hex.push_str(&format!("{:x}", u8::from_str_radix(&bits[i..i + 4], 2).unwrap()));
            i += 4;
        }
        return hex.chars().take(40).collect();
    }
    String::new()
}

static BTIH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)urn:btih:([a-z0-9]+)").unwrap());

pub fn hash_from_magnet(magnet: &str) -> String {
    BTIH.captures(magnet).map(|m| normalize_hash(&m[1])).unwrap_or_default()
}

pub fn build_magnet(hash: &str, name: &str, trackers: &[String], webseeds: &[String], public_trackers: bool) -> String {
    let mut list: Vec<String> = Vec::new();
    for t in trackers.iter().cloned().chain(if public_trackers { PUBLIC_TRACKERS.iter().map(|s| s.to_string()).collect() } else { vec![] }) {
        if !list.contains(&t) {
            list.push(t);
        }
    }
    list.truncate(12);
    let display = if name.is_empty() { hash } else { name };
    let mut out = format!("magnet:?xt=urn:btih:{hash}&dn={}", encode_component(display));
    for t in list {
        out.push_str(&format!("&tr={}", encode_component(&t)));
    }
    for w in webseeds {
        out.push_str(&format!("&ws={}", encode_component(w)));
    }
    out
}

static RULES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("xxx", r"(?i)\b(xxx|porn|brazzers|onlyfans|hentai|18\+ only|jav\s?\d)\b"),
        ("anime", r"(?i)^\s*\[[^\]]{2,40}\]\s*\S|\b(anime|subsplease|erai-raws|horriblesubs|judas)\b"),
        (
            "games",
            r"(?i)\b(fitgirl|dodi|codex|skidrow|plaza|reloaded|elamigos|tenoke|empress|flt|rune|gog|repack|nsw|nsp|xci|ps[2-5]|xbox|switch|pc game|game of the year|goty)\b",
        ),
        (
            "video",
            r"(?i)\b(2160p|1080p|720p|480p|4k|uhd|x26[45]|h\.?26[45]|hevc|av1|bluray|blu-ray|bdrip|brrip|web-?dl|webrip|hdtv|dvdrip|hdrip|xvid|divx|remux|s\d{1,2}e\d{1,3}|season \d+|complete series|\.(mkv|mp4|avi|m4v))\b",
        ),
        ("audio", r"(?i)\b(flac|mp3|aac|ogg|opus|alac|320\s?kbps|v0|discography|album|lossless|24bit|16bit|vinyl|soundtrack|ost)\b"),
        ("books", r"(?i)\b(epub|pdf|mobi|azw3|ebook|e-book|audiobook|m4b|cbr|cbz|comics?|magazine|textbook|manga)\b"),
        (
            "apps",
            r"(?i)\b(x64|x86|amd64|arm64|win(dows)?\s?(1[01]|7|8)?|macos|mac os|linux|\.iso|iso|portable|setup|installer|apk|android|\.exe|\.dmg|ubuntu|debian|fedora|distro)\b",
        ),
    ]
    .into_iter()
    .map(|(id, re)| (id, Regex::new(re).unwrap()))
    .collect()
});

pub fn guess_category(name: &str) -> &'static str {
    RULES.iter().find(|(_, re)| re.is_match(name)).map(|(id, _)| *id).unwrap_or("other")
}

static LABELS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    [
        ("xxx", r"xxx|adult|porn"),
        ("anime", r"anime"),
        ("games", r"game|console|ps\d|xbox|nintendo|wii"),
        ("video", r"movie|tv|video|film|series|episode|live action|documentar"),
        ("audio", r"audio|music|mp3|flac|lossless|lossy|podcast"),
        ("books", r"book|comic|literature|magazine|text|\bdoc\b"),
        ("apps", r"software|app|pc|mac|linux|windows|android|ios|unix|os"),
    ]
    .into_iter()
    .map(|(id, re)| (id, Regex::new(re).unwrap()))
    .collect()
});

/// Maps free-text category labels (Knaben, Nyaa, ...) to Cut's categories.
pub fn category_from_label(label: &str, name: &str) -> &'static str {
    let l = label.to_lowercase();
    LABELS.iter().find(|(_, re)| re.is_match(&l)).map(|(id, _)| *id).unwrap_or_else(|| guess_category(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_hashes_and_magnets() {
        let hex = "df1f5ca98deb5f6821453edc6e9357c1f0be40aa";
        assert_eq!(normalize_hash(&hex.to_uppercase()), hex);
        assert_eq!(normalize_hash("34PVZKMN5NPWQIKFH3OG5E2XYHYL4QFK"), hex);
        assert_eq!(normalize_hash("nope"), "");
        let magnet = build_magnet(hex, "Ubuntu ISO", &[], &["https://archive.org/download/".into()], true);
        assert!(magnet.starts_with(&format!("magnet:?xt=urn:btih:{hex}&dn=Ubuntu%20ISO&tr=")));
        assert!(magnet.contains("&ws=https%3A%2F%2Farchive.org%2Fdownload%2F"));
        assert_eq!(hash_from_magnet(&magnet), hex);
        assert_eq!(guess_category("Movie.2020.1080p.BluRay.x264"), "video");
        assert_eq!(guess_category("Artist - Album (2019) [FLAC]"), "audio");
        assert_eq!(guess_category("[SubsPlease] Frieren - 01 (1080p).mkv"), "anime");
        assert_eq!(guess_category("Some Book.epub"), "books");
    }
}
