//! Keeping child sexual abuse material out of onion search, three ways:
//!
//! 1. Ahmia, the onion search engine Cut asks, bans sites with such material
//!    from its index.
//! 2. Ahmia publishes the banned sites, as MD5 sums of their onion addresses,
//!    for other search engines to filter with (https://ahmia.fi/blacklist/).
//!    Cut drops every result on that list.
//! 3. Searches plainly looking for such material get no results at all, and
//!    results described in those terms are dropped.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use md5::{Digest, Md5};
use regex::Regex;
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

use crate::engines::onion::AHMIA_ONION;
use crate::net::client::{Fetch, Upstream};
use crate::util::text::now_ms;

// ---------- Ahmia's list of banned onion sites ----------

const LIST_TTL_MS: i64 = 12 * 3_600_000;
const RETRY_AFTER_MS: i64 = 60_000; // e.g. while Tor is still connecting

pub type Banned = Option<Arc<HashSet<String>>>;

struct ListState {
    banned: Banned,
    next_fetch: i64,
}

static STATE: LazyLock<Mutex<ListState>> = LazyLock::new(|| Mutex::new(ListState { banned: None, next_fetch: 0 }));
// Concurrent callers wait for one fetch instead of starting their own.
static FETCHING: LazyLock<AsyncMutex<()>> = LazyLock::new(|| AsyncMutex::new(()));

/// The list, fetched over Tor from Ahmia's onion address and refreshed twice
/// a day. Resolves to the last list Cut has (None before the first one is in).
pub async fn banned_onions(timeout: u64) -> Banned {
    {
        let state = STATE.lock().unwrap();
        if now_ms() < state.next_fetch {
            return state.banned.clone();
        }
    }
    let _guard = FETCHING.lock().await;
    {
        let state = STATE.lock().unwrap();
        if now_ms() < state.next_fetch {
            return state.banned.clone();
        }
    }
    let result = Upstream::default().text(&format!("{AHMIA_ONION}/blacklist/banned/"), Fetch::get(timeout).header("Accept", "text/plain")).await;
    let mut state = STATE.lock().unwrap();
    let hashes: Option<HashSet<String>> = result.ok().map(|text| {
        text.split_whitespace().filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).map(str::to_string).collect()
    });
    match hashes.filter(|h| h.len() >= 1000) {
        Some(list) => {
            state.banned = Some(Arc::new(list));
            state.next_fetch = now_ms() + LIST_TTL_MS;
        }
        // Unreachable, or the list looks incomplete: try again soon.
        None => state.next_fetch = now_ms() + RETRY_AFTER_MS,
    }
    state.banned.clone()
}

static ONION_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\.)([a-z2-7]{16}|[a-z2-7]{56})\.onion$").unwrap());

/// The onion address a URL points to, without subdomains: "abc….onion".
pub fn onion_address(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else { return String::new() };
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    ONION_HOST.captures(&host).map(|m| format!("{}.onion", &m[1])).unwrap_or_default()
}

pub fn onion_hash(address: &str) -> String {
    hex::encode(Md5::digest(address.as_bytes()))
}

pub fn is_banned_onion(url: &str, list: &Banned) -> bool {
    let address = onion_address(url);
    !address.is_empty() && list.as_ref().is_some_and(|l| l.contains(&onion_hash(&address)))
}

// ---------- Words ----------

// Words that on their own plainly mean sexual material involving children.
const ABUSE_WORDS: &[&str] = &[
    "childporn",
    "kidporn",
    "kiddieporn",
    "pedoporn",
    "pthc",
    "jailbait",
    "lolicon",
    "shotacon",
    "hurtcore",
    "preteen",
    "preteens",
    "pedo",
    "pedos",
    "pedophile",
    "pedophiles",
    "pedophilia",
    "paedo",
    "paedophile",
    "paedophiles",
    "paedophilia",
    "csam",
    "cp",
];
// Words for a child, which with a sexual word make a search about abuse.
const CHILD_WORDS: &[&str] = &[
    "child",
    "children",
    "childs",
    "kid",
    "kids",
    "kiddie",
    "kiddy",
    "underage",
    "minor",
    "minors",
    "toddler",
    "toddlers",
    "infant",
    "infants",
    "baby",
    "babies",
    "loli",
    "lolis",
    "lolita",
    "shota",
    "teen",
    "teens",
    "schoolgirl",
    "schoolgirls",
    "schoolboy",
    "schoolboys",
];
const SEXUAL_WORDS: &[&str] = &[
    "porn",
    "porno",
    "pornography",
    "sex",
    "sexual",
    "sexy",
    "nude",
    "nudes",
    "nudity",
    "naked",
    "xxx",
    "rape",
    "raped",
    "fuck",
    "fucked",
    "fucking",
    "hentai",
    "erotic",
    "erotica",
    "lewd",
    "nsfw",
    "pussy",
    "cock",
    "dick",
    "cum",
    "blowjob",
    "orgasm",
    "masturbation",
];
const AGE_WORDS: &[&str] = &["yo", "y", "yr", "yrs", "year", "years"];

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}@$]+").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+$").unwrap());
static NUMBER_UNIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+[a-z]{1,5}$").unwrap());
static GLUED_AGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,2})(yo|y|yr|yrs|years?)$").unwrap());
static SHORT_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,2}$").unwrap());

/// Lower-case words, with digits standing in for letters read as letters
/// ("ch1ld" → "child"), except in numbers.
fn words(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    WORD.find_iter(&lower)
        .map(|m| {
            let w = m.as_str();
            if NUMBER.is_match(w) || NUMBER_UNIT.is_match(w) {
                return w.to_string();
            }
            w.chars()
                .map(|c| match c {
                    '0' => 'o',
                    '1' => 'i',
                    '3' => 'e',
                    '4' | '@' => 'a',
                    '5' | '$' => 's',
                    '7' => 't',
                    other => other,
                })
                .collect()
        })
        .collect()
}

/// An age under 18 ("12yo", "12 yo", "12 years").
fn child_age(list: &[String], i: usize) -> bool {
    if let Some(m) = GLUED_AGE.captures(&list[i]) {
        return m[1].parse::<u32>().unwrap_or(99) < 18;
    }
    SHORT_NUMBER.is_match(&list[i]) && list[i].parse::<u32>().unwrap_or(99) < 18 && list.get(i + 1).is_some_and(|w| AGE_WORDS.contains(&w.as_str()))
}

/// True when a search or a result is plainly about sexual material involving
/// children.
pub fn mentions_abuse(text: &str) -> bool {
    let list = words(text);
    if list.iter().any(|w| ABUSE_WORDS.contains(&w.as_str())) {
        return true;
    }
    let child = (0..list.len()).any(|i| CHILD_WORDS.contains(&list[i].as_str()) || child_age(&list, i));
    child && list.iter().any(|w| SEXUAL_WORDS.contains(&w.as_str()))
}

/// True for sexual results, which strict safe search leaves out.
pub fn is_explicit(text: &str) -> bool {
    words(text).iter().any(|w| SEXUAL_WORDS.contains(&w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONION: &str = "duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion";

    #[test]
    fn banned_onion_sites_are_recognised() {
        let list: Banned = Some(Arc::new(HashSet::from([onion_hash(ONION)])));
        assert_eq!(onion_address(&format!("http://www.{ONION}/page")), ONION);
        assert!(is_banned_onion(&format!("http://{ONION}/page"), &list));
        assert!(is_banned_onion(&format!("http://www.{ONION}/"), &list), "subdomains count");
        assert!(!is_banned_onion(&format!("http://{}.onion/", "a".repeat(56)), &list));
        assert!(!is_banned_onion("https://example.com/", &list));
        assert!(!is_banned_onion(&format!("http://{ONION}/"), &None), "before the list is in");
    }

    #[test]
    fn abuse_searches_are_caught() {
        for text in ["child porn", "CH1LD P0RN", "pthc", "12yo nude", "12 yo nude", "underage sex"] {
            assert!(mentions_abuse(text), "{text}");
        }
        for text in ["privacy forum", "kids games", "nude beach", "tor hidden wiki", "18yo", "cp24 news"] {
            assert!(!mentions_abuse(text), "{text}");
        }
        assert!(is_explicit("free porn"));
        assert!(!is_explicit("privacy forum"));
    }
}
