//! Torrent search: every source at once, merged by info hash.

use std::collections::{BTreeMap, HashMap};

use super::run::{Outcome, SourceStatus, run_engines, summarize};
use crate::engines::torrents::{build_magnet, guess_category};
use crate::engines::{Params, TorrentHit, torrent_sources};
use crate::prefs::Prefs;
use crate::privacy::threats::download_risk;
use crate::util::text::{now_ms, significant_tokens, tokenize};

pub const SORTS: &[(&str, &str)] =
    &[("best", "Best match"), ("seeders", "Most seeders"), ("newest", "Newest"), ("largest", "Largest"), ("smallest", "Smallest")];
pub const PAGE_SIZE: usize = 30;

pub fn sort_ids() -> Vec<&'static str> {
    SORTS.iter().map(|(id, _)| *id).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRef {
    pub id: &'static str,
    pub url: String,
    pub via: String,
}

#[derive(Clone, Debug)]
pub struct Torrent {
    pub item: TorrentHit,
    pub sources: Vec<SourceRef>,
    pub score: f64,
    pub magnet: String,
    pub risk: Option<&'static str>,
}

impl std::ops::Deref for Torrent {
    type Target = TorrentHit;
    fn deref(&self) -> &TorrentHit {
        &self.item
    }
}

fn max_or_none(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(a), Some(b)) => Some(a.max(b)),
    }
}

/// Several sources often index the same torrent; merge them by info hash.
pub fn merge_torrents(outcomes: &[Outcome<TorrentHit>]) -> Vec<Torrent> {
    let mut order: Vec<String> = Vec::new();
    let mut by_hash: HashMap<String, Torrent> = HashMap::new();
    for outcome in outcomes {
        for item in outcome.results.iter() {
            let reference = SourceRef { id: item.source, url: item.url.clone(), via: item.via.clone() };
            let Some(entry) = by_hash.get_mut(&item.hash) else {
                order.push(item.hash.clone());
                by_hash.insert(item.hash.clone(), Torrent { item: item.clone(), sources: vec![reference], score: 0.0, magnet: String::new(), risk: None });
                continue;
            };
            if !entry.sources.iter().any(|s| s.id == reference.id) {
                entry.sources.push(reference);
            }
            let e = &mut entry.item;
            e.seeders = max_or_none(e.seeders, item.seeders);
            e.leechers = max_or_none(e.leechers, item.leechers);
            if e.size == 0.0 && item.size != 0.0 {
                e.size = item.size;
            }
            if item.date != 0 && (e.date == 0 || item.date < e.date) {
                e.date = item.date;
            }
            if e.category == "other" && item.category != "other" {
                e.category = item.category.clone();
            }
            if e.torrent_url.is_empty() {
                e.torrent_url = item.torrent_url.clone();
            }
            if e.files.is_none() {
                e.files = item.files;
            }
            if e.uploader.is_empty() {
                e.uploader = item.uploader.clone();
            }
            e.trusted |= item.trusted;
            e.webseed |= item.webseed;
            e.virus = e.virus.max(item.virus);
            for t in &item.trackers {
                if !e.trackers.contains(t) {
                    e.trackers.push(t.clone());
                }
            }
            if !item.webseeds.is_empty() {
                e.webseeds = item.webseeds.clone();
            }
        }
    }
    order.into_iter().filter_map(|h| by_hash.remove(&h)).collect()
}

fn relevance(name: &str, terms: &[String]) -> f64 {
    if terms.is_empty() {
        return 1.0;
    }
    let lower = name.to_lowercase();
    let words = tokenize(name);
    // Short or numeric terms ("24", "04") must match a whole word; longer
    // ones may match inside a word ("ubuntu" in "ubuntu-desktop").
    let hits = terms
        .iter()
        .filter(|term| words.contains(term) || (term.chars().count() > 3 && !term.bytes().all(|b| b.is_ascii_digit()) && lower.contains(term.as_str())))
        .count();
    hits as f64 / terms.len() as f64
}

pub struct RankOptions<'a> {
    pub min_seeders: u64,
    pub safe_downloads: &'a str,
    pub public_trackers: bool,
}

impl Default for RankOptions<'_> {
    fn default() -> Self {
        RankOptions { min_seeders: 0, safe_downloads: "off", public_trackers: true }
    }
}

/// Drops off-topic, dead, dangerous and (unless safe search is off) adult
/// items, then scores what's left.
pub fn rank_torrents(list: Vec<Torrent>, query: &str, safe: &str, options: &RankOptions) -> Vec<Torrent> {
    let terms = significant_tokens(query);
    let threshold = if terms.len() <= 2 { 1.0 } else { 0.6 };
    let mut ranked = Vec::new();
    for mut t in list {
        if safe != "off" && (t.category == "xxx" || guess_category(&t.name) == "xxx") {
            continue;
        }
        if options.min_seeders > 0 && !t.webseed && t.seeders.unwrap_or(0) < options.min_seeders {
            continue;
        }
        let rel = relevance(&t.name, &terms);
        if rel < threshold {
            continue;
        }
        t.risk = if options.safe_downloads != "off" { download_risk(&t.item) } else { None };
        if t.risk.is_some() && options.safe_downloads == "hide" {
            continue;
        }
        let seeds = t.seeders.unwrap_or(if t.webseed { 8 } else { 0 }) as f64;
        t.score = rel * 4.0 + (seeds + 1.0).log10() + (t.sources.len() as f64 - 1.0) * 0.3 + if t.trusted { 0.2 } else { 0.0 };
        t.magnet = build_magnet(&t.hash, &t.name, &t.trackers, &t.webseeds, options.public_trackers);
        ranked.push(t);
    }
    ranked
}

fn seed_rank(t: &Torrent) -> i64 {
    match t.seeders {
        Some(n) => n as i64,
        None if t.webseed => 0,
        None => -1,
    }
}

fn sort(list: &mut [Torrent], how: &str) {
    match how {
        "seeders" => list.sort_by(|a, b| seed_rank(b).cmp(&seed_rank(a)).then(b.score.total_cmp(&a.score))),
        "newest" => list.sort_by_key(|t| std::cmp::Reverse(t.date)),
        "largest" => list.sort_by(|a, b| b.size.total_cmp(&a.size)),
        "smallest" => list.sort_by(|a, b| match (a.size != 0.0, b.size != 0.0) {
            (true, true) => a.size.total_cmp(&b.size),
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => std::cmp::Ordering::Equal,
        }),
        _ => list.sort_by(|a, b| b.score.total_cmp(&a.score)),
    }
}

pub struct TorrentData {
    pub results: Vec<Torrent>,
    pub total: usize,
    pub counts: BTreeMap<String, usize>,
    pub sources: Vec<SourceStatus>,
    pub ms: u64,
    pub has_more: bool,
}

pub async fn search_torrents(prefs: &Prefs, params: Params, cat: &str, sort_by: &str) -> TorrentData {
    let enabled = prefs.list("torrents");
    let sources: Vec<_> = torrent_sources().iter().copied().filter(|s| enabled.iter().any(|id| id == s.id)).collect();
    let time = params.time.clone();
    let page = params.page as usize;
    // Sources are always asked for every category; filtering happens here so
    // switching category or sort is instant and served from cache.
    let ask = Params { page: 1, time: String::new(), ..params.clone() };
    let (outcomes, ms) = run_engines("torrent", &sources, &ask, None).await;
    let options = RankOptions {
        min_seeders: prefs.str("minSeeders").parse().unwrap_or(0),
        safe_downloads: prefs.str("safeDownloads"),
        public_trackers: prefs.bool("trackers"),
    };
    let mut all = rank_torrents(merge_torrents(&outcomes), &params.query, &params.safe, &options);
    let window: Option<i64> = match time.as_str() {
        "d" => Some(86_400_000),
        "w" => Some(7 * 86_400_000),
        "m" => Some(31 * 86_400_000),
        "y" => Some(366 * 86_400_000),
        _ => None,
    };
    if let Some(window) = window {
        let since = now_ms() - window;
        all.retain(|t| t.date >= since);
    }
    let mut counts = BTreeMap::new();
    counts.insert("all".to_string(), all.len());
    for t in &all {
        *counts.entry(t.category.clone()).or_insert(0) += 1;
    }
    let mut filtered: Vec<Torrent> = if cat == "all" { all } else { all.into_iter().filter(|t| t.category == cat).collect() };
    sort(&mut filtered, sort_by);
    let start = (page - 1) * PAGE_SIZE;
    let total = filtered.len();
    TorrentData {
        results: filtered.into_iter().skip(start).take(PAGE_SIZE).collect(),
        total,
        counts,
        sources: summarize(&outcomes),
        ms,
        has_more: start + PAGE_SIZE < total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::torrents::sources::KNABEN;
    use crate::engines::torrents::sources::PIRATEBAY;
    use std::sync::Arc;

    #[allow(clippy::too_many_arguments)]
    fn hit(name: &str, hash: &str, size: f64, seeders: u64, date: i64, category: &str, source: &'static str, url: &str) -> TorrentHit {
        TorrentHit {
            name: name.into(),
            hash: hash.into(),
            size,
            seeders: Some(seeders),
            leechers: Some(1),
            date,
            category: category.into(),
            source,
            url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn torrents_are_merged_filtered_and_ranked() {
        let hash = "a".repeat(40);
        let outcomes = vec![
            Outcome {
                engine: &PIRATEBAY,
                ok: true,
                error: "",
                ms: 0,
                results: Arc::new(vec![hit("Ubuntu 24.04 Desktop ISO", &hash, 6e9, 10, 2, "apps", "piratebay", "u1")]),
            },
            Outcome {
                engine: &KNABEN,
                ok: true,
                error: "",
                ms: 0,
                results: Arc::new(vec![
                    hit("Ubuntu 24.04 Desktop ISO", &hash, 0.0, 25, 1, "other", "knaben", "u2"),
                    hit("Something unrelated", &"b".repeat(40), 0.0, 900, 0, "video", "knaben", "u3"),
                    hit("Ubuntu xxx edition", &"c".repeat(40), 0.0, 5, 0, "xxx", "knaben", "u4"),
                ]),
            },
        ];
        let merged = merge_torrents(&outcomes);
        let ubuntu = merged.iter().find(|t| t.hash == hash).unwrap();
        assert_eq!(ubuntu.seeders, Some(25));
        assert_eq!(ubuntu.size, 6e9);
        assert_eq!(ubuntu.date, 1);
        assert_eq!(ubuntu.category, "apps");
        assert_eq!(ubuntu.sources.iter().map(|s| s.id).collect::<Vec<_>>(), vec!["piratebay", "knaben"]);
        let ranked = rank_torrents(merged, "ubuntu", "moderate", &RankOptions::default());
        assert_eq!(ranked.iter().map(|t| t.hash.clone()).collect::<Vec<_>>(), vec![hash]);
        assert!(ranked[0].magnet.starts_with("magnet:?xt=urn:btih:"));
        assert_eq!(rank_torrents(merge_torrents(&outcomes), "ubuntu", "off", &RankOptions::default()).len(), 2);
    }
}
