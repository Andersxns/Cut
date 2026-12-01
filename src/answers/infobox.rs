//! The knowledge panel beside web results. DuckDuckGo's Instant Answer API
//! decides whether a query is about a well-known "thing"; Wikipedia fills in
//! for other languages or when DuckDuckGo has nothing.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::engines::web::{array, js, num};
use crate::net::client::{Fetch, UpResult, Upstream};
use crate::prefs::Region;
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;
use crate::util::text::{squash, tokenize, truncate};
use crate::util::url::encode_component;

#[derive(Clone, Debug, Default)]
pub struct Infobox {
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub source: String,
    pub url: String,
    pub image: String,
    pub logo: bool,
    pub facts: Vec<(String, String)>,
    pub links: Vec<(String, String)>,
}

static CACHE: LazyLock<TtlCache<String, Option<Infobox>>> = LazyLock::new(|| TtlCache::new(1000, Duration::from_secs(6 * 3600)));

fn profile_link(kind: &str, v: &str) -> Option<(String, String)> {
    let (name, url) = match kind {
        "twitter_profile" => ("X (Twitter)", format!("https://x.com/{v}")),
        "instagram_profile" => ("Instagram", format!("https://www.instagram.com/{v}")),
        "facebook_profile" => ("Facebook", format!("https://www.facebook.com/{v}")),
        "youtube_channel" => ("YouTube", format!("https://www.youtube.com/channel/{v}")),
        "github_profile" => ("GitHub", format!("https://github.com/{v}")),
        "imdb_id" => ("IMDb", format!("https://www.imdb.com/{}/{v}", if v.starts_with("nm") { "name" } else { "title" })),
        "spotify_artist_id" => ("Spotify", format!("https://open.spotify.com/artist/{v}")),
        "soundcloud_id" => ("SoundCloud", format!("https://soundcloud.com/{v}")),
        "rotten_tomatoes" => ("Rotten Tomatoes", format!("https://www.rottentomatoes.com/{v}")),
        "wikidata_id" => ("Wikidata", format!("https://www.wikidata.org/wiki/{v}")),
        _ => return None,
    };
    Some((name.to_string(), url))
}

static OFFICIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^official site").unwrap());

async fn from_duckduckgo(net: &Upstream, query: &str) -> UpResult<Option<Infobox>> {
    let params = Form::from_pairs(&[("q", query), ("format", "json"), ("no_html", "1"), ("skip_disambig", "1"), ("no_redirect", "1")]);
    let data = net.json(&format!("https://api.duckduckgo.com/?{}", params.encode()), Fetch::get(2500).json()).await?;
    if js(&data["AbstractText"]).is_empty() || js(&data["Type"]) == "D" {
        return Ok(None);
    }
    let content = array(&data["Infobox"]["content"]);
    let facts: Vec<(String, String)> = content
        .iter()
        .filter(|c| js(&c["data_type"]) == "string" && !js(&c["label"]).is_empty() && !js(&c["value"]).is_empty() && js(&c["value"]).chars().count() < 140)
        .take(8)
        .map(|c| (js(&c["label"]), squash(&js(&c["value"]))))
        .collect();
    let mut links = Vec::new();
    let official = array(&data["Results"])
        .iter()
        .find(|r| OFFICIAL.is_match(&js(&r["Text"])))
        .map(|r| js(&r["FirstURL"]))
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| js(&data["OfficialWebsite"]));
    if !official.is_empty() {
        links.push(("Official site".to_string(), official));
    }
    for c in content {
        let value = js(&c["value"]);
        if links.len() < 7
            && !value.is_empty()
            && let Some(link) = profile_link(&js(&c["data_type"]), &value)
        {
            links.push(link);
        }
    }
    let image = js(&data["Image"]);
    let image = if image.starts_with('/') { format!("https://duckduckgo.com{image}") } else { image };
    // Bare abstracts with no picture, facts or entity type are usually a
    // literal title match on something obscure ("python" → a Cold War plan).
    if image.is_empty() && facts.is_empty() && js(&data["Entity"]).is_empty() {
        return Ok(None);
    }
    let source = js(&data["AbstractSource"]);
    Ok(Some(Infobox {
        title: js(&data["Heading"]),
        subtitle: String::new(),
        description: truncate(&js(&data["AbstractText"]), 520),
        source: if source.is_empty() { "Wikipedia".into() } else { source },
        url: js(&data["AbstractURL"]),
        image,
        logo: num(&data["ImageIsLogo"]) == 1.0,
        facts,
        links,
    }))
}

fn norm(s: &str) -> String {
    tokenize(s).join(" ")
}

static PARENTHESES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(.*\)$").unwrap());

async fn from_wikipedia(net: &Upstream, query: &str, lang: &str) -> UpResult<Option<Infobox>> {
    let params = Form::from_pairs(&[("action", "opensearch"), ("search", query), ("limit", "1"), ("namespace", "0"), ("format", "json")]);
    let search = net.json(&format!("https://{lang}.wikipedia.org/w/api.php?{}", params.encode()), Fetch::get(2500).json()).await?;
    let title = js(&search[1][0]);
    // Only show a panel when the article is clearly *the* subject of the query.
    if title.is_empty() || norm(&PARENTHESES.replace(&title, "")) != norm(query) {
        return Ok(None);
    }
    let summary = net
        .json(&format!("https://{lang}.wikipedia.org/api/rest_v1/page/summary/{}", encode_component(&title.replace(' ', "_"))), Fetch::get(2500).json())
        .await?;
    let extract = js(&summary["extract"]);
    if extract.is_empty() || js(&summary["type"]) == "disambiguation" {
        return Ok(None);
    }
    let page = js(&summary["content_urls"]["desktop"]["page"]);
    Ok(Some(Infobox {
        title: js(&summary["title"]),
        subtitle: js(&summary["description"]),
        description: truncate(&extract, 520),
        source: "Wikipedia".into(),
        url: if page.is_empty() { format!("https://{lang}.wikipedia.org/wiki/{}", encode_component(&title)) } else { page },
        image: js(&summary["thumbnail"]["source"]),
        logo: false,
        facts: vec![],
        links: vec![],
    }))
}

static QUESTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(how|why|what|when|where|who|which|is|are|can|does|do)\s").unwrap());

pub async fn get_infobox(net: &Upstream, query: &str, region: &Region) -> Option<Infobox> {
    if query.split_whitespace().count() > 7 || query.chars().count() > 80 || QUESTION.is_match(query) {
        return None;
    }
    let wiki = region.wiki;
    CACHE
        .wrap(cache_key(&["infobox", &query.to_lowercase(), wiki]), async {
            let found = if wiki != "en" {
                match from_wikipedia(net, query, wiki).await.ok().flatten() {
                    Some(b) => Some(b),
                    None => from_duckduckgo(net, query).await.ok().flatten(),
                }
            } else {
                match from_duckduckgo(net, query).await.ok().flatten() {
                    Some(b) => Some(b),
                    None => from_wikipedia(net, query, "en").await.ok().flatten(),
                }
            };
            Ok::<_, ()>(found)
        })
        .await
        .ok()
        .flatten()
}
