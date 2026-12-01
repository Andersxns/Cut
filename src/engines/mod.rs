//! Search engines and sources, and what they return.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use crate::net::client::{UpResult, Upstream};
use crate::prefs::Region;

pub mod ddg;
pub mod dom;
pub mod media;
pub mod onion;
pub mod torrents;
pub mod web;

/// What every engine is asked with.
#[derive(Clone, Debug)]
pub struct Params {
    pub query: String,
    pub page: u32,
    pub region: &'static Region,
    pub safe: String,
    pub time: String,
    /// Image and video filters, by key.
    pub extra: BTreeMap<String, String>,
    /// API keys, by engine id.
    pub keys: BTreeMap<String, String>,
    /// The engine's own timeout, in milliseconds.
    pub timeout: u64,
    pub net: Upstream,
}

impl Params {
    pub fn new(query: &str, page: u32, region: &'static Region, safe: &str, time: &str, net: Upstream) -> Self {
        Params {
            query: query.to_string(),
            page,
            region,
            safe: safe.to_string(),
            time: time.to_string(),
            extra: BTreeMap::new(),
            keys: BTreeMap::new(),
            timeout: 5000,
            net,
        }
    }
}

pub type SearchFuture<T> = Pin<Box<dyn Future<Output = UpResult<Vec<T>>> + Send>>;
pub type SearchFn<T> = fn(Params) -> SearchFuture<T>;

pub struct Engine<T> {
    pub id: &'static str,
    pub name: &'static str,
    /// Short name for dense tables ("TPB").
    pub short: &'static str,
    pub description: &'static str,
    pub weight: f64,
    /// Results wait for core engines; others get a grace period.
    pub core: bool,
    pub timeout: u64,
    pub paging: bool,
    /// Honours the time filter; the rest are skipped while it is on.
    pub supports_time: bool,
    /// The preference that holds this engine's API key, if it needs one.
    pub key_pref: Option<&'static str>,
    pub search: SearchFn<T>,
}

impl<T> Engine<T> {
    pub const fn new(id: &'static str, name: &'static str, search: SearchFn<T>) -> Self {
        Engine { id, name, short: name, description: "", weight: 1.0, core: false, timeout: 5000, paging: true, supports_time: false, key_pref: None, search }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebHit {
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub site_name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageHit {
    pub url: String,
    pub title: String,
    pub image: String,
    pub thumbnail: String,
    pub width: u32,
    pub height: u32,
    pub domain: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewsHit {
    pub url: String,
    pub title: String,
    pub excerpt: String,
    pub source: String,
    pub date: i64,
    pub image: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoHit {
    pub url: String,
    pub title: String,
    pub description: String,
    pub duration: String,
    pub thumbnail: String,
    pub publisher: String,
    pub uploader: String,
    pub date: i64,
    pub views: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OnionHit {
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub seen: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TorrentHit {
    pub name: String,
    pub hash: String,
    pub size: f64,
    pub seeders: Option<u64>,
    pub leechers: Option<u64>,
    pub date: i64,
    pub category: String,
    pub source: &'static str,
    pub url: String,
    pub torrent_url: String,
    pub files: Option<u64>,
    pub uploader: String,
    pub trusted: bool,
    pub webseed: bool,
    pub via: String,
    pub virus: f64,
    pub downloads: Option<u64>,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
}

pub fn web_engines() -> &'static [&'static Engine<WebHit>] {
    web::ENGINES
}

pub fn torrent_sources() -> &'static [&'static Engine<TorrentHit>] {
    torrents::sources::SOURCES
}

pub fn web_engine_ids() -> Vec<&'static str> {
    web_engines().iter().map(|e| e.id).collect()
}

pub fn torrent_source_ids() -> Vec<&'static str> {
    torrent_sources().iter().map(|e| e.id).collect()
}

pub fn engine_name(id: &str) -> String {
    web_engines()
        .iter()
        .map(|e| (e.id, e.name))
        .chain(torrent_sources().iter().map(|e| (e.id, e.name)))
        .find(|(i, _)| *i == id)
        .map(|(_, n)| n.to_string())
        .unwrap_or_else(|| id.to_string())
}

pub fn source_short(id: &str) -> String {
    torrent_sources().iter().find(|e| e.id == id).map(|e| e.short.to_string()).unwrap_or_else(|| engine_name(id))
}
