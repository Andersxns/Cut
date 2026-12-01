//! Ahmia, the search engine for onion services, asked at its own onion
//! address (so only over Tor). Ahmia keeps sites with child sexual abuse
//! material out of its index; privacy::abuse adds Cut's own checks.

use std::sync::{LazyLock, Mutex};

use chrono::{NaiveDate, TimeZone, Utc};
use regex::Regex;
use url::Url;

use super::dom::{self, attr, first, first_text, squashed};
use super::{Engine, OnionHit, Params, SearchFuture};
use crate::net::client::{Fetch, UpResult, Upstream, UpstreamError};
use crate::selectors;
use crate::util::form::Form;
use crate::util::text::{now_ms, squash};

pub const AHMIA_ONION: &str = "http://juhanurmihxlp77nkq76byazcldy2hlmovfu2epvl5ankdibsot4csyd.onion";

// Ahmia's search form carries a hidden field, whose name and value change now
// and then, and a search has to send it back. Without it, Ahmia answers with
// its home page.
static FORM_FIELD: LazyLock<Mutex<Option<(String, String)>>> = LazyLock::new(|| Mutex::new(None));

selectors! {
    HIDDEN_FIELD = "#searchForm input[type=\"hidden\"]";
    RESULTS_MARK = "ol.searchResults, .resultsSubheader";
    RESULT = "li.result";
    RESULT_LINK = "h4 a";
    RESULT_P = "p";
    LAST_SEEN = ".lastSeen";
}

async fn search_field(net: &Upstream, timeout: u64, fresh: bool) -> UpResult<(String, String)> {
    if !fresh && let Some(found) = FORM_FIELD.lock().unwrap().clone() {
        return Ok(found);
    }
    let page = net.text(&format!("{AHMIA_ONION}/"), Fetch::get(timeout)).await?;
    let doc = dom::parse(&page);
    let found = doc.select(&HIDDEN_FIELD).next().map(|input| (attr(input, "name"), attr(input, "value"))).unwrap_or_default();
    *FORM_FIELD.lock().unwrap() = Some(found.clone());
    Ok(found)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

static SEEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]+)\.? (\d{1,2}), (\d{4})(?:, (\d{1,2})(?::(\d{2}))? ?(a\.m\.|p\.m\.)|, (noon|midnight))?").unwrap());

/// When Ahmia last found the site up, as Django writes it: "Oct. 1, 2026,
/// 8:15 a.m.", "Sept. 30, 2026, noon". Read as UTC.
pub fn parse_seen(text: &str) -> i64 {
    let lower = text.trim().to_lowercase();
    let Some(m) = SEEN.captures(&lower) else { return 0 };
    let Some(month) = MONTHS.iter().position(|mo| m[1].starts_with(mo)) else { return 0 };
    let hour = match (m.get(4), m.get(6), m.get(7)) {
        (Some(h), meridiem, _) => h.as_str().parse::<u32>().unwrap_or(0) % 12 + if meridiem.is_some_and(|x| x.as_str() == "p.m.") { 12 } else { 0 },
        (None, _, Some(word)) if word.as_str() == "noon" => 12,
        _ => 0,
    };
    let minute = m.get(5).and_then(|x| x.as_str().parse::<u32>().ok()).unwrap_or(0);
    let (Ok(year), Ok(day)) = (m[3].parse::<i32>(), m[2].parse::<u32>()) else { return 0 };
    NaiveDate::from_ymd_opt(year, month as u32 + 1, day)
        .and_then(|d| d.and_hms_opt(hour, minute, 0))
        .map(|d| Utc.from_utc_datetime(&d).timestamp_millis())
        .unwrap_or(0)
}

const MAX_RESULTS: usize = 200; // Ahmia sends every match on one page, often hundreds

/// v3 addresses only: v2 ones no longer work.
static ONION_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^https?://([a-z0-9-]+\.)*[a-z2-7]{56}\.onion(/|$)").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^no description provided\.?$").unwrap());

/// Results from Ahmia's results page, or None for any other page.
pub fn parse_ahmia(page: &str) -> Option<Vec<OnionHit>> {
    let doc = dom::parse(page);
    if !dom::exists(&doc, &RESULTS_MARK) {
        return None;
    }
    let base = Url::parse(AHMIA_ONION).unwrap();
    let mut results = Vec::new();
    for item in doc.select(&RESULT) {
        if results.len() >= MAX_RESULTS {
            break;
        }
        let Some(link) = first(item, &RESULT_LINK) else { continue };
        // Links go through Ahmia's click counter; Cut links straight to the site.
        let Ok(href) = base.join(&attr(link, "href")) else { continue };
        let url = href.query_pairs().find(|(k, _)| k == "redirect_url").map(|(_, v)| v.into_owned()).unwrap_or_default();
        if !ONION_URL.is_match(&url) {
            continue;
        }
        let snippet = squash(&first_text(item, &RESULT_P));
        let title = squashed(link);
        results.push(OnionHit {
            title: if title.is_empty() { url.clone() } else { title },
            url,
            snippet: if PLACEHOLDER.is_match(&snippet) { String::new() } else { snippet },
            seen: first(item, &LAST_SEEN).map(|s| parse_seen(&attr(s, "data-timestamp"))).unwrap_or(0),
        });
    }
    Some(results)
}

fn ahmia(p: Params) -> SearchFuture<OnionHit> {
    Box::pin(async move {
        for fresh in [false, true] {
            let (name, value) = search_field(&p.net, p.timeout / 2, fresh).await?;
            let mut params = Form::from_pairs(&[("q", &p.query)]);
            if !name.is_empty() {
                params.set(&name, value);
            }
            if let Some(days) = match p.time.as_str() {
                "d" => Some("1"),
                "w" => Some("7"),
                "m" => Some("30"),
                _ => None,
            } {
                params.set("d", days);
            }
            let page =
                p.net.text(&format!("{AHMIA_ONION}/search/?{}", params.encode()), Fetch::get(p.timeout).header("Referer", format!("{AHMIA_ONION}/"))).await?;
            // None: the field had changed, so fetch it again.
            let Some(results) = parse_ahmia(&page) else { continue };
            let year_ago = now_ms() - 365 * 86_400_000;
            return Ok(if p.time == "y" { results.into_iter().filter(|r| r.seen == 0 || r.seen > year_ago).collect() } else { results });
        }
        Err(UpstreamError::parse("unexpected page"))
    })
}

/// Three times as long over Tor; Ahmia itself takes a few seconds.
pub static AHMIA: Engine<OnionHit> = Engine { timeout: 8000, ..Engine::new("ahmia", "Ahmia", ahmia) };

#[cfg(test)]
mod tests {
    use super::*;

    const ONION: &str = "duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion";

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp_millis()
    }

    #[test]
    fn ahmia_results_link_straight_to_v3_onion_sites() {
        let page = format!(
            r#"<div class="resultsSubheader"><p>Displaying 3 matches</p></div><ol class="searchResults">
    <li class="result"><h4><a href="/search/redirect?search_term=privacy&amp;redirect_url=http://{ONION}/about/"> DuckDuckGo </a></h4>
      <p>Privacy, simplified.</p><cite>{ONION}</cite> — <span class="lastSeen" data-timestamp="Oct. 1, 2026, 8:15 a.m."> 0 minutes </span></li>
    <li class="result"><h4><a href="/search/redirect?search_term=privacy&amp;redirect_url=http://abcdefghijklmnop.onion/">Old address</a></h4><p>A v2 address.</p></li>
    <li class="result"><h4><a href="/search/redirect?search_term=privacy&amp;redirect_url=https://example.com/">Not an onion site</a></h4><p>x</p></li>
  </ol>"#
        );
        assert_eq!(
            parse_ahmia(&page).unwrap(),
            vec![OnionHit {
                url: format!("http://{ONION}/about/"),
                title: "DuckDuckGo".into(),
                snippet: "Privacy, simplified.".into(),
                seen: utc(2026, 10, 1, 8, 15)
            }]
        );
        assert_eq!(parse_ahmia(r#"<form id="searchForm"></form>"#), None, "Ahmia’s home page, sent when the search field has changed");
        let placeholder = format!(
            r#"<ol class="searchResults"><li class="result"><h4><a href="/search/redirect?redirect_url=http://{ONION}/">Untitled</a></h4><p>No description provided</p></li></ol>"#
        );
        assert_eq!(parse_ahmia(&placeholder).unwrap()[0].snippet, "", "Ahmia’s placeholder isn’t a description");
        assert_eq!(parse_seen("Sept. 30, 2026, noon"), utc(2026, 9, 30, 12, 0));
        assert_eq!(parse_seen("March 3, 2026, 4 p.m."), utc(2026, 3, 3, 16, 0));
        assert_eq!(parse_seen("Oct. 1, 2026, 12:05 a.m."), utc(2026, 10, 1, 0, 5));
        assert_eq!(parse_seen("Oct. 1, 2026, midnight"), utc(2026, 10, 1, 0, 0));
        assert_eq!(parse_seen(""), 0);
    }
}
