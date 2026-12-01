//! Web search: every enabled engine at once, merged by weighted
//! reciprocal-rank fusion. A page that several engines agree on rises; a page
//! only one engine ranks low stays low.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;

use super::run::{Outcome, SourceStatus, run_engines, summarize};
use crate::engines::{Engine, Params, WebHit, web_engines};
use crate::prefs::Prefs;
use crate::privacy::{Checked, Linked, apply_result_prefs};
use crate::util::text::{mentioned_terms, relevance_terms};
use crate::util::url::{clean_url, hostname, parse_url, url_key};

const RRF_K: f64 = 6.0;

#[derive(Clone, Debug)]
pub struct MergedWeb {
    pub url: String,
    pub key: String,
    pub title: String,
    pub snippet: String,
    pub site_name: String,
    pub engines: Vec<&'static str>,
    pub score: f64,
    pub official: bool,
}

impl Linked for MergedWeb {
    fn url(&self) -> &str {
        &self.url
    }
    fn score(&self) -> f64 {
        self.score
    }
}

static URL_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[/._\-+=?&#:%]+").unwrap());
static OFFICIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^official (site|website)$").unwrap());

/// What a result is judged on: its title, snippet and address (the address's
/// separators read as spaces, so /rocket-league/ counts).
fn result_text(title: &str, snippet: &str, url: &str) -> String {
    format!("{title} {snippet} {}", URL_SEPARATORS.replace_all(url, " "))
}

pub fn merge_web(outcomes: &[Outcome<WebHit>], query: &str) -> Vec<MergedWeb> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, MergedWeb> = HashMap::new();
    for outcome in outcomes {
        for (rank, result) in outcome.results.iter().enumerate() {
            if result.url.is_empty() || parse_url(&result.url).is_none() {
                continue;
            }
            let url = clean_url(&result.url);
            let key = url_key(&url);
            let official = OFFICIAL.is_match(&result.title);
            let is_new = !by_key.contains_key(&key);
            if is_new {
                order.push(key.clone());
                by_key.insert(
                    key.clone(),
                    MergedWeb {
                        url: url.clone(),
                        key: key.clone(),
                        title: if official { String::new() } else { result.title.clone() },
                        snippet: result.snippet.clone(),
                        site_name: result.site_name.clone(),
                        engines: vec![],
                        score: 0.0,
                        official,
                    },
                );
            }
            let entry = by_key.get_mut(&key).unwrap();
            if !is_new {
                // A page an engine already returned: fill in what it lacks.
                if official {
                    entry.official = true;
                } else if entry.title.is_empty() {
                    entry.title = result.title.clone();
                }
                if result.snippet.chars().count() > entry.snippet.chars().count() {
                    entry.snippet = result.snippet.clone();
                }
                if entry.site_name.is_empty() && !result.site_name.is_empty() {
                    entry.site_name = result.site_name.clone();
                }
                if url.starts_with("https:") && entry.url.starts_with("http:") {
                    entry.url = url.clone();
                }
            }
            if !entry.engines.contains(&outcome.engine.id) {
                entry.engines.push(outcome.engine.id);
                entry.score += outcome.engine.weight / (RRF_K + rank as f64 + 1.0);
            }
        }
    }

    let mut list: Vec<MergedWeb> = order.into_iter().filter_map(|k| by_key.remove(&k)).collect();
    // Results that mention more of the search's words rank higher. One that
    // mentions a single word of a longer search sinks: it's usually about
    // something else that shares the word ("overtime pay" for "overtime in
    // rocket league").
    let terms = relevance_terms(query);
    for entry in &mut list {
        if entry.title.is_empty() {
            entry.title = if entry.site_name.is_empty() { hostname(&entry.url) } else { entry.site_name.clone() };
        }
        if entry.engines.len() > 1 {
            entry.score *= 1.0 + 0.15 * (entry.engines.len() - 1) as f64;
        }
        if terms.len() >= 2 {
            let mentioned = mentioned_terms(&result_text(&entry.title, &entry.snippet, &entry.url), &terms).len();
            entry.score *= 0.5 + (0.5 * mentioned as f64) / terms.len() as f64;
        }
    }
    list.sort_by(|a, b| b.score.total_cmp(&a.score));

    // Gentle domain diversity: the third and later hits from one site sink a bit.
    let mut per_host: HashMap<String, i32> = HashMap::new();
    for entry in &mut list {
        let n = per_host.entry(hostname(&entry.url)).or_insert(0);
        *n += 1;
        if *n > 2 {
            entry.score *= 0.75f64.powi(*n - 2);
        }
    }
    list.sort_by(|a, b| b.score.total_cmp(&a.score));
    list
}

/// Some engines answer traffic they take for a bot with unrelated results
/// (Bing will return household chemicals for "rust ownership") instead of an
/// error. An answer in which almost nothing mentions any word of the query is
/// treated as a failed request. Returns a reason, or None if it looks fine.
pub fn off_topic(results: &[WebHit], query: &str) -> Option<String> {
    let terms = relevance_terms(query);
    if terms.is_empty() || results.len() < 4 {
        return None;
    }
    let on_topic = results.iter().filter(|r| !mentioned_terms(&result_text(&r.title, &r.snippet, &r.url), &terms).is_empty()).count();
    ((on_topic as f64 / results.len() as f64) < 0.2).then(|| format!("{} of {} results were unrelated to the query", results.len() - on_topic, results.len()))
}

/// Bing also answers such traffic with results for just one word of the
/// search: "overtime in rocket league" gets overtime pay and sports apparel.
/// Those mention a word of the query, so they pass `off_topic`; but they never
/// mention words that the other engines' results are full of. An engine whose
/// answer misses such a word was answering a different search, and is left
/// out (unless every engine would be, when there's nothing to compare).
pub fn drop_outliers(outcomes: Vec<Outcome<WebHit>>, query: &str) -> Vec<Outcome<WebHit>> {
    let terms = relevance_terms(query);
    let answered: Vec<usize> = outcomes.iter().enumerate().filter(|(_, o)| o.ok && o.results.len() >= 3).map(|(i, _)| i).collect();
    if terms.len() < 2 || answered.len() < 2 {
        return outcomes;
    }
    let mentions: HashMap<usize, Vec<Vec<String>>> = answered
        .iter()
        .map(|i| (*i, outcomes[*i].results.iter().map(|r| mentioned_terms(&result_text(&r.title, &r.snippet, &r.url), &terms)).collect()))
        .collect();
    let outliers: HashSet<usize> = answered
        .iter()
        .copied()
        .filter(|i| {
            let others: Vec<&Vec<String>> = answered.iter().filter(|j| *j != i).flat_map(|j| mentions[j].iter()).collect();
            if others.len() < 4 {
                return false;
            }
            let own = &mentions[i];
            terms.iter().any(|t| !own.iter().any(|m| m.contains(t)) && others.iter().filter(|m| m.contains(t)).count() as f64 >= 0.4 * others.len() as f64)
        })
        .collect();
    if outliers.is_empty() || outliers.len() == answered.len() {
        return outcomes;
    }
    outcomes
        .into_iter()
        .enumerate()
        .map(|(i, o)| if outliers.contains(&i) { Outcome { ok: false, error: "offtopic", results: Arc::new(vec![]), ..o } } else { o })
        .collect()
}

/// The engines a search asks: the ones you turned on (and gave a key, if
/// they need one) that can answer this page and time filter.
pub fn web_engines_for(prefs: &Prefs, page: u32, time: &str) -> Vec<&'static Engine<WebHit>> {
    let enabled = prefs.list("engines");
    web_engines()
        .iter()
        .copied()
        .filter(|e| {
            enabled.iter().any(|id| id == e.id)
                && e.key_pref.is_none_or(|k| !prefs.str(k).is_empty())
                && (page == 1 || e.paging)
                && (time.is_empty() || e.supports_time)
        })
        .collect()
}

pub struct WebData {
    pub results: Vec<Checked<MergedWeb>>,
    pub sources: Vec<SourceStatus>,
    pub ms: u64,
    pub has_more: bool,
}

pub async fn search_web(prefs: &Prefs, params: Params) -> WebData {
    let engines = web_engines_for(prefs, params.page, &params.time);
    let mut params = params;
    for engine in &engines {
        if let Some(pref) = engine.key_pref {
            params.keys.insert(engine.id.to_string(), prefs.str(pref).to_string());
        }
    }
    let query = params.query.clone();
    let validate_query = query.clone();
    let (outcomes, ms) = run_engines("web", &engines, &params, Some(Arc::new(move |results: &[WebHit]| off_topic(results, &validate_query)))).await;
    let kept = drop_outliers(outcomes, &query);
    let has_more = kept.iter().any(|o| o.ok && o.engine.paging && o.results.len() >= 5);
    WebData { results: apply_result_prefs(merge_web(&kept, &query), prefs, true), sources: summarize(&kept), ms, has_more }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::SearchFuture;
    use crate::prefs::Prefs;

    fn none(_: Params) -> SearchFuture<WebHit> {
        Box::pin(async { Ok(vec![]) })
    }
    static DDG: Engine<WebHit> = Engine::new("duckduckgo", "DuckDuckGo", none);
    static BING: Engine<WebHit> = Engine::new("bing", "Bing", none);
    static WIKI: Engine<WebHit> = Engine::new("wikipedia", "Wikipedia", none);
    static MARGINALIA: Engine<WebHit> = Engine::new("marginalia", "Marginalia", none);

    fn hit(url: &str, title: &str, snippet: &str) -> WebHit {
        WebHit { url: url.into(), title: title.into(), snippet: snippet.into(), site_name: String::new() }
    }

    fn outcome(engine: &'static Engine<WebHit>, results: Vec<WebHit>) -> Outcome<WebHit> {
        Outcome { engine, ok: true, error: "", results: Arc::new(results), ms: 0 }
    }

    #[test]
    fn results_are_merged_by_consensus() {
        let outcomes = vec![
            outcome(&DDG, vec![hit("https://a.com/x?utm_source=t", "A", "short"), hit("https://only-ddg.com", "D", "")]),
            outcome(&BING, vec![hit("https://b.com", "B", ""), hit("http://www.a.com/x", "Official site", "a much longer snippet")]),
        ];
        let merged = merge_web(&outcomes, "");
        assert_eq!(merged[0].url, "https://a.com/x");
        assert_eq!(merged[0].engines, vec!["duckduckgo", "bing"]);
        assert_eq!(merged[0].snippet, "a much longer snippet");
        assert!(merged[0].official);
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn unrelated_answers_are_set_aside() {
        let junk: Vec<WebHit> = ["Metal Processing Corporation", "About Us - Metal Processing", "Industrial coatings", "Steel supplier", "Contact us"]
            .iter()
            .map(|t| hit("https://example.com/", t, ""))
            .collect();
        assert!(off_topic(&junk, "rust ownership").unwrap().contains("unrelated"));
        let good = vec![
            hit("https://example.com/", "Understanding Ownership - The Rust Book", ""),
            hit("https://doc.rust-lang.org/book/", "What is ownership?", ""),
            hit("https://example.com/", "Rust borrow checker explained", ""),
            hit("https://example.com/", "Ownership and borrowing", ""),
            hit("https://example.com/", "Stack Overflow", ""),
        ];
        assert_eq!(off_topic(&good, "rust ownership"), None);
        assert_eq!(off_topic(&junk[..3], "rust ownership"), None, "too few results to judge");
        assert_eq!(off_topic(&junk, "yt"), None, "short queries are not judged");
    }

    fn titles(engine: &'static Engine<WebHit>, titles: &[&str]) -> Outcome<WebHit> {
        outcome(engine, titles.iter().map(|t| hit("https://example.com/", t, "")).collect())
    }

    fn labels(outcomes: &[Outcome<WebHit>]) -> Vec<String> {
        outcomes.iter().map(|o| if o.ok { o.engine.id.to_string() } else { format!("{}:{}", o.engine.id, o.error) }).collect()
    }

    #[test]
    fn an_engine_answering_for_one_word_is_left_out() {
        let bing = titles(&BING, &["Overtime Official Shop", "Overtime pay - Department of Labor", "Overtime - Wikipedia", "OVERTIME | Cambridge Dictionary"]);
        let ddg = titles(
            &DDG,
            &[
                "Longest overtime in Rocket League history",
                "Rocket League overtime explained",
                "What is overtime in Rocket League?",
                "Rocket League ranked overtime rules",
            ],
        );
        let wiki = titles(&WIKI, &["Rocket League - Wikipedia", "Overtime (sports) - Wikipedia", "Psyonix - Wikipedia"]);
        let kept = drop_outliers(vec![bing.clone(), ddg.clone(), wiki], "overtime in rocket league");
        assert_eq!(labels(&kept), vec!["bing:offtopic", "duckduckgo", "wikipedia"]);
        assert_eq!(labels(&drop_outliers(vec![bing.clone(), ddg], "overtime")), vec!["bing", "duckduckgo"], "one-word searches are not judged");
        // With two engines that disagree, there's nothing to tell which is right.
        let other = titles(&MARGINALIA, &["Rocket League", "Rocket League patch notes", "Rocket League review", "Rocket League codes"]);
        assert_eq!(labels(&drop_outliers(vec![bing, other], "overtime in rocket league")), vec!["bing", "marginalia"]);
    }

    #[test]
    fn results_that_mention_more_of_the_search_rank_higher() {
        let outcomes = vec![outcome(
            &DDG,
            vec![
                hit("https://shop.example/", "Overtime Official Shop", "Sports apparel"),
                hit("https://example.com/rocket-league/longest-overtime", "The longest overtime", "in Rocket League history"),
            ],
        )];
        assert_eq!(merge_web(&outcomes, "")[0].url, "https://shop.example/", "without a query, engine order stands");
        assert_eq!(merge_web(&outcomes, "overtime in rocket league")[0].url, "https://example.com/rocket-league/longest-overtime");
        assert_eq!(relevance_terms("how does overtime work in valorant"), vec!["overtime", "work", "valorant"]);
        assert_eq!(mentioned_terms("Rocket Leagues, restart", &["league".into(), "art".into()]), vec!["league"], "terms match at the start of words");
    }

    #[test]
    fn an_engine_that_needs_a_key_runs_only_with_one() {
        let ids = |query: &str| {
            let p = crate::prefs::merge_prefs(&Prefs::default(), &crate::util::form::Form::parse(query.as_bytes()), &crate::engines::web_engine_ids(), &[]);
            web_engines_for(&p, 1, "").iter().map(|e| e.id).collect::<Vec<_>>()
        };
        assert!(!ids("engines=duckduckgo&engines=brave").contains(&"brave"), "turned on without a key");
        assert!(ids("engines=duckduckgo&engines=brave&braveKey=BSAtestkey123").contains(&"brave"));
        assert!(!ids("braveKey=BSAtestkey123").contains(&"brave"), "a key alone doesn’t turn it on");
    }
}
