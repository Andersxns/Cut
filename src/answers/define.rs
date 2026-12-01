//! Definitions from Wiktionary.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use super::{Answer, Meaning};
use crate::engines::web::{array, js};
use crate::net::client::{Fetch, UpResult, Upstream};
use crate::util::cache::{TtlCache, cache_key};
use crate::util::text::{squash, strip_tags};
use crate::util::url::encode_component;

static CACHE: LazyLock<TtlCache<String, Value>> = LazyLock::new(|| TtlCache::new(500, Duration::from_secs(24 * 3600)));

macro_rules! re {
    ($e:expr) => {
        LazyLock::new(|| Regex::new($e).unwrap())
    };
}

static PATTERNS: [LazyLock<Regex>; 5] = [
    re!(r"(?i)^define[:\s]+(.+)$"),
    re!(r"(?i)^(?:meaning|definition|define) of\s+(.+)$"),
    re!(r"(?i)^what does\s+(.+?)\s+mean\??$"),
    re!(r"(?i)^(.+?)\s+(?:meaning|definition|define)$"),
    re!(r"(?i)^dictionary\s+(.+)$"),
];
static QUOTES: LazyLock<Regex> = re!(r#"^["']|["']$"#);
static WORDLIKE: LazyLock<Regex> = re!(r"^[\p{L}' -]+$");

async fn lookup(net: &Upstream, word: &str) -> UpResult<Value> {
    let url = format!("https://en.wiktionary.org/api/rest_v1/page/definition/{}", encode_component(word));
    match net.json(&url, Fetch::get(2500).json()).await {
        Ok(data) => Ok(data["en"].clone()),
        Err(err) if err.status == Some(404) => Ok(Value::Null),
        Err(err) => Err(err),
    }
}

pub struct DefineQuery(String);

pub fn match_definition(query: &str) -> Option<DefineQuery> {
    let q = query.trim();
    let word = PATTERNS.iter().find_map(|re| re.captures(q)).map(|m| QUOTES.replace_all(m[1].trim(), "").into_owned())?;
    if word.chars().count() > 40 || word.split_whitespace().count() > 3 || !WORDLIKE.is_match(&word) {
        return None;
    }
    Some(DefineQuery(word))
}

impl DefineQuery {
    pub async fn run(self, net: &Upstream) -> Option<Answer> {
        let word = self.0;
        let entries = CACHE
            .wrap(cache_key(&["define", &word.to_lowercase()]), async {
                let found = lookup(net, &word).await?;
                if found.is_array() {
                    return Ok(found);
                }
                let lower = lookup(net, &word.to_lowercase()).await?;
                Ok::<Value, crate::net::client::UpstreamError>(if lower.is_array() { lower } else { Value::Array(vec![]) })
            })
            .await
            .ok()?;
        let meanings: Vec<Meaning> = array(&entries)
            .iter()
            .map(|entry| Meaning {
                part_of_speech: js(&entry["partOfSpeech"]),
                definitions: array(&entry["definitions"])
                    .iter()
                    .map(|d| (squash(&strip_tags(&js(&d["definition"]))), squash(&strip_tags(&array(&d["examples"]).first().map(js).unwrap_or_default()))))
                    .filter(|(text, _)| text.chars().count() > 1)
                    .take(3)
                    .collect(),
            })
            .filter(|m| !m.definitions.is_empty())
            .take(3)
            .collect();
        if meanings.is_empty() {
            return None;
        }
        let url = format!("https://en.wiktionary.org/wiki/{}", encode_component(&word.replace(' ', "_")));
        Some(Answer::Define { word, meanings, url })
    }
}
