//! The search verticals.

pub mod run;
pub mod torrents;
pub mod web;

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::engines::media::{BING_IMAGES, BING_NEWS, DDG_IMAGES, DDG_NEWS, DDG_VIDEOS, YOUTUBE};
use crate::engines::onion::AHMIA;
use crate::engines::{Engine, ImageHit, NewsHit, OnionHit, Params, VideoHit};
use crate::net::settings::NetworkSettings;
use crate::prefs::Prefs;
use crate::privacy::abuse::{banned_onions, is_banned_onion, is_explicit, mentions_abuse};
use crate::privacy::{Checked, Linked, apply_result_prefs};
use crate::util::url::{clean_url, url_key};
use run::{Outcome, SourceStatus, run_engines, summarize};

impl Linked for ImageHit {
    fn url(&self) -> &str {
        &self.url
    }
}
impl Linked for NewsHit {
    fn url(&self) -> &str {
        &self.url
    }
}
impl Linked for VideoHit {
    fn url(&self) -> &str {
        &self.url
    }
}
impl Linked for OnionHit {
    fn url(&self) -> &str {
        &self.url
    }
}

pub struct MediaData<T> {
    pub results: Vec<Checked<T>>,
    pub sources: Vec<SourceStatus>,
    pub ms: u64,
    pub has_more: bool,
}

/// What media results need for de-duplication.
pub trait Media: Linked + Clone + Send + Sync + 'static {
    fn dedupe_key(&self) -> String;
    fn title_key(&self) -> String {
        String::new()
    }
    fn date(&self) -> i64 {
        0
    }
}

impl Media for ImageHit {
    fn dedupe_key(&self) -> String {
        self.image.clone()
    }
}
impl Media for VideoHit {
    fn dedupe_key(&self) -> String {
        url_key(&clean_url(&self.url))
    }
}

static NON_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap());

impl Media for NewsHit {
    fn dedupe_key(&self) -> String {
        url_key(&clean_url(&self.url))
    }
    fn title_key(&self) -> String {
        NON_WORD.replace_all(&self.title.to_lowercase(), "").into_owned()
    }
    fn date(&self) -> i64 {
        self.date
    }
}

/// Images and videos ask the primary engine; if it fails or comes back
/// empty, they ask the fallback. News blends both for wider coverage.
async fn search_media<T: Media>(
    engines: [&'static Engine<T>; 2],
    blend: bool,
    kind: &'static str,
    prefs: &Prefs,
    params: Params,
    newest: bool,
) -> MediaData<T> {
    let [primary, fallback] = engines;
    let first = run_engines(kind, if blend { &engines[..] } else { &engines[..1] }, &params, None).await;
    let mut outcomes: Vec<Outcome<T>> = first.0;
    let mut ms = first.1;
    if !blend && (!outcomes[0].ok || outcomes[0].results.is_empty()) {
        let second = run_engines(kind, &[fallback], &params, None).await;
        outcomes.extend(second.0);
        ms += second.1;
    }
    let _ = primary;

    let lists: Vec<&Vec<T>> = outcomes.iter().filter(|o| o.ok).map(|o| o.results.as_ref()).collect();
    let mut merged: Vec<T> = Vec::new();
    if blend {
        // Interleave the feeds, dropping duplicates.
        let longest = lists.iter().map(|l| l.len()).max().unwrap_or(0);
        for i in 0..longest {
            for list in &lists {
                if let Some(item) = list.get(i) {
                    merged.push(item.clone());
                }
            }
        }
    } else {
        merged = lists.iter().flat_map(|l| l.iter().cloned()).collect();
    }
    let mut seen = HashSet::new();
    merged.retain(|r| {
        if r.url().is_empty() {
            return false;
        }
        let key = r.dedupe_key();
        let title_key = r.title_key();
        if seen.contains(&key) || (!title_key.is_empty() && seen.contains(&title_key)) {
            return false;
        }
        seen.insert(key);
        if !title_key.is_empty() {
            seen.insert(title_key);
        }
        true
    });
    let mut results = apply_result_prefs(merged, prefs, false);
    if newest {
        results.sort_by_key(|r| std::cmp::Reverse(r.item.date()));
    }
    let has_more = results.len() >= 20;
    MediaData { results, sources: summarize(&outcomes), ms, has_more }
}

pub async fn search_images(prefs: &Prefs, params: Params) -> MediaData<ImageHit> {
    search_media([&DDG_IMAGES, &BING_IMAGES], false, "images", prefs, params, false).await
}

pub async fn search_videos(prefs: &Prefs, params: Params) -> MediaData<VideoHit> {
    search_media([&DDG_VIDEOS, &YOUTUBE], false, "videos", prefs, params, false).await
}

pub async fn search_news(prefs: &Prefs, params: Params, newest: bool) -> MediaData<NewsHit> {
    search_media([&DDG_NEWS, &BING_NEWS], true, "news", prefs, params, newest).await
}

// ---------- Onion sites ----------

// Onion sites, found by Ahmia. Only over Tor: Cut asks Ahmia at its onion
// address, and onion sites open only through Tor anyway.

const ONION_PAGE_SIZE: usize = 20;

pub fn onion_available(network: &NetworkSettings) -> bool {
    network.mode == "tor"
}

/// Ahmia's list of banned sites is 2 MB, which takes a while over Tor; over
/// Tor, the first search of any kind starts fetching it.
pub fn prepare_onion_search(network: &NetworkSettings) {
    if onion_available(network)
        && let Ok(handle) = tokio::runtime::Handle::try_current()
    {
        handle.spawn(async {
            banned_onions(AHMIA.timeout).await;
        });
    }
}

pub struct OnionData {
    pub results: Vec<Checked<OnionHit>>,
    pub sources: Vec<SourceStatus>,
    pub ms: u64,
    pub has_more: bool,
    pub unavailable: bool,
    pub refused: bool,
}

pub async fn search_onion(prefs: &Prefs, network: &NetworkSettings, params: Params) -> OnionData {
    let empty = |unavailable, refused| OnionData { results: vec![], sources: vec![], ms: 0, has_more: false, unavailable, refused };
    if !onion_available(network) {
        return empty(true, false);
    }
    if mentions_abuse(&params.query) {
        return empty(false, true);
    }
    // Ahmia answers with every match at once, so each page after the first
    // comes out of the same (cached) answer.
    let page = params.page as usize;
    let safe = params.safe.clone();
    let ask = Params { page: 1, ..params };
    let engines = [&AHMIA];
    let ((outcomes, ms), banned) = tokio::join!(run_engines("onion", &engines, &ask, None), banned_onions(AHMIA.timeout));
    let mut seen = HashSet::new();
    let kept: Vec<OnionHit> = outcomes[0]
        .results
        .iter()
        .filter(|r| {
            let text = format!("{} {} {}", r.title, r.snippet, r.url);
            // Ahmia lists some pages twice.
            if !seen.insert(url_key(&r.url)) {
                return false;
            }
            !is_banned_onion(&r.url, &banned) && !mentions_abuse(&text) && (safe != "strict" || !is_explicit(&text))
        })
        .cloned()
        .collect();
    let start = (page - 1) * ONION_PAGE_SIZE;
    let has_more = kept.len() > start + ONION_PAGE_SIZE;
    let slice: Vec<OnionHit> = kept.into_iter().skip(start).take(ONION_PAGE_SIZE).collect();
    OnionData { results: apply_result_prefs(slice, prefs, false), sources: summarize(&outcomes), ms, has_more, unavailable: false, refused: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::Upstream;
    use crate::prefs::get_region;

    #[tokio::test]
    async fn onion_search_only_over_tor_and_never_for_abuse_material() {
        let params = |query: &str| Params::new(query, 1, get_region("wt-wt"), "moderate", "", Upstream::default());
        let direct = NetworkSettings::default();
        let tor = NetworkSettings { mode: "tor".into(), ..NetworkSettings::default() };
        assert!(search_onion(&Prefs::default(), &direct, params("privacy forum")).await.unavailable);
        let refused = search_onion(&Prefs::default(), &tor, params("child porn")).await;
        assert!(refused.refused);
        assert!(refused.results.is_empty());
    }
}
