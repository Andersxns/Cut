//! Privacy and security applied to results.

pub mod abuse;
pub mod links;
pub mod threats;

use links::{LinkPrefs, clean_link, is_ad_domain, matches_domain};
use threats::{ensure_threat_lists, threat_for};

use crate::prefs::Prefs;
use crate::util::url::hostname;

/// A result that links somewhere.
pub trait Linked {
    fn url(&self) -> &str;
    fn score(&self) -> f64 {
        0.0
    }
}

/// A result after the visitor's privacy and security preferences: a cleaned
/// link, and what Cut knows about where it goes.
#[derive(Clone, Debug)]
pub struct Checked<T> {
    pub item: T,
    pub url: String,
    pub insecure: bool,
    pub threat: Option<&'static str>,
    pub boosted: bool,
    pub score: f64,
}

impl<T> std::ops::Deref for Checked<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.item
    }
}

/// Link cleaning, site blocking and preferring, ad-domain filtering and
/// dangerous-site protection, for any list of results.
pub fn apply_result_prefs<T: Linked>(results: Vec<T>, prefs: &Prefs, rerank: bool) -> Vec<Checked<T>> {
    let safe_browsing = prefs.str("safeBrowsing");
    let check_threats = safe_browsing != "off";
    if check_threats {
        ensure_threat_lists();
    }
    let link_prefs = LinkPrefs::from(prefs);
    let block = prefs.list("blockSites");
    let boost = prefs.list("boostSites");
    let mut out = Vec::new();
    for result in results {
        let original_host = hostname(result.url());
        let (url, insecure) = clean_link(result.url(), &link_prefs);
        let host = hostname(&url);
        if block.iter().any(|d| matches_domain(&original_host, d) || matches_domain(&host, d)) {
            continue;
        }
        if prefs.bool("adblock") && is_ad_domain(&original_host) {
            continue;
        }
        let threat = if check_threats { threat_for(&original_host).or_else(|| threat_for(&host)) } else { None };
        if threat.is_some() && safe_browsing == "hide" {
            continue;
        }
        let boosted = boost.iter().any(|d| matches_domain(&original_host, d));
        let score = result.score();
        out.push(Checked { item: result, url, insecure, threat, boosted, score });
    }
    if rerank && !boost.is_empty() {
        for r in &mut out {
            if r.boosted && r.score != 0.0 {
                r.score *= 1.8;
            }
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::{Prefs, merge_prefs, parse_domains};
    use crate::util::form::Form;

    struct R(&'static str, f64);
    impl Linked for R {
        fn url(&self) -> &str {
            self.0
        }
        fn score(&self) -> f64 {
            self.1
        }
    }

    #[test]
    fn site_lists_ad_domains_and_boosting() {
        assert_eq!(parse_domains("https://www.Pinterest.com/pin/1\n*.example.org, bad value, example.org", 40), vec!["pinterest.com", "example.org"]);
        assert!(is_ad_domain("ad.doubleclick.net"));
        assert!(!is_ad_domain("example.com"));
        let results = vec![
            R("https://www.pinterest.com/a", 5.0),
            R("https://ad.doubleclick.net/x", 4.0),
            R("https://example.com/a", 3.0),
            R("https://en.wikipedia.org/wiki/X", 1.0),
        ];
        let p = merge_prefs(
            &Prefs::default(),
            &Form::parse(b"etp=strict&blockSites=pinterest.com&boostSites=wikipedia.org&safeBrowsing=off"),
            &["duckduckgo", "bing"],
            &["nyaa"],
        );
        let out = apply_result_prefs(results, &p, true);
        assert_eq!(out.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(), vec!["https://example.com/a", "https://en.wikipedia.org/wiki/X"]);
    }
}
