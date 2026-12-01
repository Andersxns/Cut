//! Web engines.

use std::sync::LazyLock;
use std::time::Duration;

use base64::Engine as _;
use regex::Regex;
use reqwest::Method;
use serde_json::Value;
use url::Url;

use super::ddg::{ddg_safe, is_ddg_ad, looks_like_captcha, unwrap_ddg_url};
use super::dom::{self, attr, closest, first, has_class, next_element, squashed, text_without};
use super::{Engine, Params, SearchFuture, WebHit};
use crate::net::client::{Fetch, UpResult, UpstreamError, effective_timeout, to_upstream_error};
use crate::selectors;
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;
use crate::util::text::{decode_entities, mentioned_terms, relevance_terms, squash, strip_tags};
use crate::util::url::encode_component;

pub static ENGINES: &[&Engine<WebHit>] = &[&DUCKDUCKGO, &BING, &BRAVE, &RIGHTDAO, &WIKIPEDIA, &MARGINALIA, &MWMBL, &WIBY];

/// A JSON value as text ("" when missing).
pub fn js(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// A JSON value as a number (0 when missing or not numeric), like `Number(x) || 0`.
pub fn num(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn array(value: &Value) -> &[Value] {
    value.as_array().map(|a| a.as_slice()).unwrap_or(&[])
}

// ---------- DuckDuckGo ----------

// DuckDuckGo's no-JS endpoint. Follow-up pages must replay the exact "Next"
// form (including its vqd token) from the previous page, so those forms are
// kept briefly in memory.
static NEXT_FORMS: LazyLock<TtlCache<String, Form>> = LazyLock::new(|| TtlCache::new(500, Duration::from_secs(20 * 60)));

fn form_key(p: &Params, page: u32) -> String {
    cache_key(&["ddg-form", &p.query, p.region.code, &p.safe, &p.time, &page.to_string()])
}

fn ddg_cookie(p: &Params) -> String {
    let mut parts = vec![format!("kl={}", p.region.code), format!("kp={}", ddg_safe(&p.safe))];
    if !p.time.is_empty() {
        parts.push(format!("df={}", p.time));
    }
    parts.join("; ")
}

async fn ddg_post(endpoint: &str, p: &Params, form: &Form) -> UpResult<String> {
    let origin = if endpoint.starts_with("https://lite") { "https://lite.duckduckgo.com" } else { "https://html.duckduckgo.com" };
    let page = p
        .net
        .text(
            endpoint,
            Fetch::post(p.timeout, form.encode())
                .lang(&p.region.accept_language)
                .header("Content-Type", "application/x-www-form-urlencoded")
                .header("Origin", origin)
                .header("Referer", format!("{origin}/"))
                .header("Cookie", ddg_cookie(p))
                .header("Sec-Fetch-Dest", "document")
                .header("Sec-Fetch-Mode", "navigate")
                .header("Sec-Fetch-Site", "same-origin")
                .header("Sec-Fetch-User", "?1"),
        )
        .await?;
    if looks_like_captcha(&page) {
        return Err(UpstreamError::new("captcha", "captcha"));
    }
    Ok(page)
}

selectors! {
    DDG_RESULT = "div.result";
    DDG_AD_BADGE = ".badge--ad";
    DDG_LINK = "a.result__a";
    DDG_SNIPPET = ".result__snippet";
    DDG_NAV_FORM = "div.nav-link form";
    DDG_SUBMIT = "input[type=submit]";
    DDG_HIDDEN = "input[type=hidden]";
    LITE_LINK = "a.result-link";
    LITE_SNIPPET = "td.result-snippet";
}

pub fn parse_ddg_html(page: &str) -> (Vec<WebHit>, Option<Form>) {
    let doc = dom::parse(page);
    let mut results = Vec::new();
    for item in doc.select(&DDG_RESULT) {
        if has_class(item, "result--ad") || first(item, &DDG_AD_BADGE).is_some() {
            continue;
        }
        let Some(link) = first(item, &DDG_LINK) else { continue };
        let url = unwrap_ddg_url(&attr(link, "href"));
        if url.is_empty() || is_ddg_ad(&url) {
            continue;
        }
        let snippet = item.select(&DDG_SNIPPET).map(dom::text).collect::<String>();
        results.push(WebHit { url, title: squashed(link), snippet: squash(&snippet), site_name: String::new() });
    }
    let mut next = None;
    for form in doc.select(&DDG_NAV_FORM) {
        let label = first(form, &DDG_SUBMIT).map(|i| attr(i, "value")).unwrap_or_default();
        if !label.to_lowercase().contains("next") {
            continue;
        }
        let mut fields = Form::default();
        for input in form.select(&DDG_HIDDEN) {
            fields.set(&attr(input, "name"), attr(input, "value"));
        }
        next = Some(fields);
    }
    (results, next)
}

fn parse_ddg_lite(page: &str) -> Vec<WebHit> {
    let doc = dom::parse(page);
    let mut results = Vec::new();
    for link in doc.select(&LITE_LINK) {
        let row = closest(link, "tr");
        if row.is_some_and(|r| has_class(r, "result-sponsored")) {
            continue;
        }
        let url = unwrap_ddg_url(&attr(link, "href"));
        if url.is_empty() || is_ddg_ad(&url) {
            continue;
        }
        let snippet = row.and_then(|r| next_element(r, "tr")).map(|r| r.select(&LITE_SNIPPET).map(dom::text).collect::<String>()).unwrap_or_default();
        results.push(WebHit { url, title: squashed(link), snippet: squash(&snippet), site_name: String::new() });
    }
    results
}

const DDG_HTML: &str = "https://html.duckduckgo.com/html/";

async fn ddg_first_page(p: &Params) -> UpResult<Vec<WebHit>> {
    let form = Form::from_pairs(&[("q", &p.query), ("b", ""), ("kl", p.region.code), ("df", &p.time), ("kp", ddg_safe(&p.safe))]);
    match ddg_post(DDG_HTML, p, &form).await {
        Ok(page) => {
            let (results, next) = parse_ddg_html(&page);
            if let Some(next) = next {
                NEXT_FORMS.set(form_key(p, 2), next).await;
            }
            Ok(results)
        }
        // The lite endpoint often keeps working when the HTML one is throttled.
        Err(err) if matches!(err.code, "captcha" | "blocked" | "ratelimit") => {
            let form = Form::from_pairs(&[("q", &p.query), ("kl", p.region.code), ("df", &p.time)]);
            Ok(parse_ddg_lite(&ddg_post("https://lite.duckduckgo.com/lite/", p, &form).await?))
        }
        Err(err) => Err(err),
    }
}

fn duckduckgo(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        if p.page == 1 {
            return ddg_first_page(&p).await;
        }
        let mut form = NEXT_FORMS.get(&form_key(&p, p.page)).await;
        if form.is_none() && p.page <= 4 {
            // Walk forward from page 1 to recover the continuation token.
            ddg_first_page(&p).await?;
            let mut page = 2;
            while page < p.page {
                let Some(current) = NEXT_FORMS.get(&form_key(&p, page)).await else { break };
                let (_, next) = parse_ddg_html(&ddg_post(DDG_HTML, &p, &current).await?);
                if let Some(next) = next {
                    NEXT_FORMS.set(form_key(&p, page + 1), next).await;
                }
                page += 1;
            }
            form = NEXT_FORMS.get(&form_key(&p, p.page)).await;
        }
        let Some(form) = form else { return Ok(vec![]) };
        let (results, next) = parse_ddg_html(&ddg_post(DDG_HTML, &p, &form).await?);
        if let Some(next) = next {
            NEXT_FORMS.set(form_key(&p, p.page + 1), next).await;
        }
        Ok(results)
    })
}

pub static DUCKDUCKGO: Engine<WebHit> = Engine {
    description: "Broad web index with its own crawler plus partner results.",
    core: true,
    timeout: 4000,
    supports_time: true,
    ..Engine::new("duckduckgo", "DuckDuckGo", duckduckgo)
};

// ---------- Bing ----------

/// Node's base64url decoder: lenient about padding and stray characters.
pub fn decode_base64url_lenient(value: &str) -> Vec<u8> {
    let cleaned: String = value.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '+' || *c == '/').collect();
    let mut cleaned = cleaned.replace('+', "-").replace('/', "_");
    // A lone trailing character carries no whole byte.
    if cleaned.len() % 4 == 1 {
        cleaned.pop();
    }
    base64::engine::GeneralPurpose::new(&base64::alphabet::URL_SAFE, base64::engine::general_purpose::NO_PAD.with_decode_allow_trailing_bits(true))
        .decode(&cleaned)
        .unwrap_or_default()
}

/// Bing wraps every result in a click-tracking redirect:
/// https://www.bing.com/ck/a?...&u=a1<base64url(target)>. Decoding it means
/// the link you click goes straight to the site.
pub fn decode_bing_url(href: &str) -> String {
    if href.is_empty() {
        return String::new();
    }
    let Ok(url) = Url::parse("https://www.bing.com").and_then(|base| base.join(href)) else { return String::new() };
    let bing = url.host_str().is_some_and(|h| h.ends_with("bing.com"));
    let param = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned()).unwrap_or_default();
    if bing && url.path().starts_with("/ck/a") {
        let u = param("u");
        return match u.strip_prefix("a1") {
            Some(encoded) => String::from_utf8_lossy(&decode_base64url_lenient(encoded)).into_owned(),
            None => String::new(),
        };
    }
    if bing && url.path().starts_with("/news/apiclick") {
        return param("url");
    }
    url.to_string()
}

pub fn bing_cookie(region: &crate::prefs::Region, safe: &str) -> String {
    let adult = match safe {
        "strict" => "STRICT",
        "off" => "OFF",
        _ => "DEMOTE",
    };
    let mkt = region.market.to_lowercase();
    format!("SRCHHPGUSR=ADLT={adult}; _EDGE_CD=m={mkt}&u={mkt}; _EDGE_S=mkt={mkt}&ui={mkt}")
}

fn bing_time_filter(time: &str) -> Option<String> {
    match time {
        "" => None,
        "y" => {
            let today = chrono::Utc::now().timestamp_millis() / 86_400_000;
            Some(format!("ex1:\"ez5_{}_{today}\"", today - 365))
        }
        "d" => Some("ex1:\"ez1\"".into()),
        "w" => Some("ex1:\"ez2\"".into()),
        "m" => Some("ex1:\"ez3\"".into()),
        _ => None,
    }
}

selectors! {
    BING_RESULTS = "#b_results";
    BING_ALGO = "#b_results > li.b_algo";
    BING_LINK = "h2 a";
    BING_CAPTION = ".b_caption p";
    ANY_P = "p";
    BING_CAPTION_JUNK = ".news_dt, .algoSlug_icon, a.b_algoReadMore";
    BING_SITE = ".tptt";
}

static CAPTCHA_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)captcha|challenge").unwrap());
static LEADING_DOTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[·\s]+").unwrap());

pub fn parse_bing(page: &str) -> UpResult<Vec<WebHit>> {
    let doc = dom::parse(page);
    if !dom::exists(&doc, &BING_RESULTS) {
        return Err(UpstreamError::new(if CAPTCHA_WORD.is_match(page) { "captcha" } else { "parse" }, "unexpected page"));
    }
    let mut results = Vec::new();
    for item in doc.select(&BING_ALGO) {
        let Some(link) = first(item, &BING_LINK) else { continue };
        let url = decode_bing_url(&attr(link, "href"));
        if url.is_empty() || !(url.starts_with("http:") || url.starts_with("https:")) {
            continue;
        }
        let caption = first(item, &BING_CAPTION).or_else(|| first(item, &ANY_P));
        let snippet = caption.map(|c| squash(&text_without(c, &BING_CAPTION_JUNK))).unwrap_or_default();
        let snippet = LEADING_DOTS.replace(&snippet, "").into_owned();
        let site_name = first(item, &BING_SITE).map(squashed).unwrap_or_default();
        results.push(WebHit { url, title: squashed(link), snippet, site_name });
    }
    Ok(results)
}

fn bing(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        let first = ((p.page - 1) * 10 + 1).to_string();
        let adlt = if p.safe == "moderate" { "moderate" } else { p.safe.as_str() };
        let mut params = Form::from_pairs(&[
            ("q", &p.query),
            ("setlang", p.region.lang),
            ("cc", p.region.country),
            ("mkt", p.region.market),
            ("first", &first),
            ("FORM", if p.page > 1 { "PERE" } else { "QBLH" }),
            ("adlt", adlt),
        ]);
        if let Some(filter) = bing_time_filter(&p.time) {
            params.set("filters", filter);
        }
        let page = p
            .net
            .text(
                &format!("https://www.bing.com/search?{}", params.encode()),
                Fetch::get(p.timeout).lang(&p.region.accept_language).header("Cookie", bing_cookie(p.region, &p.safe)),
            )
            .await?;
        parse_bing(&page)
    })
}

pub static BING: Engine<WebHit> = Engine {
    description: "Microsoft's web index — strong coverage and fresh results.",
    core: true,
    timeout: 4000,
    supports_time: true,
    ..Engine::new("bing", "Bing", bing)
};

// ---------- Brave Search (API) ----------

// Brave's own index, through its official Search API. It needs an API key of
// your own (Settings › Search engines); without one it isn't asked.

const BRAVE_COUNTRIES: &[&str] = &[
    "AR", "AU", "AT", "BE", "BR", "CA", "CL", "DK", "FI", "FR", "DE", "HK", "IN", "ID", "IT", "JP", "KR", "MY", "MX", "NL", "NZ", "NO", "CN", "PL", "PT", "PH",
    "RU", "SA", "ZA", "ES", "SE", "CH", "TW", "TR", "GB", "US",
];
const BRAVE_LANGUAGES: &[&str] = &[
    "ar", "eu", "bn", "bg", "ca", "zh-hans", "zh-hant", "hr", "cs", "da", "nl", "en", "en-gb", "et", "fi", "fr", "gl", "de", "gu", "he", "hi", "hu", "is",
    "it", "jp", "kn", "ko", "lv", "lt", "ms", "ml", "mr", "nb", "pl", "pt-br", "pt-pt", "pa", "ro", "ru", "sr", "sk", "sl", "es", "sv", "ta", "te", "th", "tr",
    "uk", "vi",
];

fn brave_language(region: &crate::prefs::Region) -> String {
    let code = match (region.lang, region.country) {
        ("ja", _) => "jp".to_string(),
        ("zh", "CN") => "zh-hans".to_string(),
        ("zh", _) => "zh-hant".to_string(),
        ("pt", country) => format!("pt-{}", country.to_lowercase()),
        ("en", "GB") => "en-gb".to_string(),
        (lang, _) => lang.to_string(),
    };
    if BRAVE_LANGUAGES.contains(&code.as_str()) { code } else { String::new() }
}

const BRAVE_PAGE_SIZE: u32 = 20; // the most Brave sends at once; every request counts against your plan

pub fn brave_params(p: &Params) -> Form {
    let query: String = p.query.chars().take(400).collect();
    let mut params = Form::from_pairs(&[
        ("q", &query),
        ("count", &BRAVE_PAGE_SIZE.to_string()),
        ("offset", &(p.page - 1).to_string()),
        ("safesearch", &p.safe),
        ("text_decorations", "false"),
        ("result_filter", "web,query"),
    ]);
    let everywhere = p.region.code == "wt-wt";
    params.set("country", if !everywhere && BRAVE_COUNTRIES.contains(&p.region.country) { p.region.country } else { "ALL" });
    let lang = if everywhere { String::new() } else { brave_language(p.region) };
    if !lang.is_empty() {
        params.set("search_lang", lang);
    }
    if !p.time.is_empty() {
        params.set("freshness", format!("p{}", p.time));
    }
    params
}

// Text comes plain (text_decorations=false), but may still carry entities or
// the <strong> Brave highlights with.
fn brave_plain(value: &Value) -> String {
    squash(&decode_entities(&js(value).replace("<strong>", "").replace("</strong>", "")))
}

pub fn parse_brave(data: &Value) -> Vec<WebHit> {
    array(&data["web"]["results"])
        .iter()
        .filter(|item| {
            let url = js(&item["url"]);
            url.starts_with("http:") || url.starts_with("https:")
        })
        .map(|item| {
            let url = js(&item["url"]);
            let title = brave_plain(&item["title"]);
            WebHit {
                title: if title.is_empty() { url.clone() } else { title },
                url,
                snippet: brave_plain(&item["description"]),
                site_name: brave_plain(&item["profile"]["name"]),
            }
        })
        .collect()
}

static BRAVE_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)TOKEN|SUBSCRIPTION|AUTH").unwrap());
static BRAVE_QUOTA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)QUOTA|CREDIT|PLAN|BILLING|PAYMENT").unwrap());

/// Brave answers problems with a JSON error. A key it doesn't accept, or a
/// plan with no searches left, is reported as such so Cut can say so.
pub fn brave_error(status: u16, body: &[u8]) -> UpstreamError {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let error = parsed.as_ref().map(|b| &b["error"]);
    let code = error.map(|e| js(&e["code"])).unwrap_or_default();
    let detail = error.map(|e| js(&e["detail"])).filter(|d| !d.is_empty()).unwrap_or_else(|| format!("HTTP {status}"));
    if BRAVE_KEY.is_match(&code) || status == 401 {
        return UpstreamError::with_status("key", detail, status);
    }
    if BRAVE_QUOTA.is_match(&code) || status == 402 {
        return UpstreamError::with_status("quota", detail, status);
    }
    if status == 429 {
        return UpstreamError::with_status("ratelimit", detail, 429);
    }
    UpstreamError::with_status("http", detail, status)
}

fn brave(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        let Some(key) = p.keys.get("brave").filter(|k| !k.is_empty()).cloned() else { return Ok(vec![]) };
        if p.page > 10 {
            return Ok(vec![]); // Brave pages through ten pages at most
        }
        let url = format!("https://api.search.brave.com/res/v1/web/search?{}", brave_params(&p).encode());
        let headers = vec![("Accept".to_string(), "application/json".to_string()), ("X-Subscription-Token".to_string(), key)];
        let response = p.net.fetch_raw(&url, Method::GET, &headers, None, effective_timeout(p.timeout)).await?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(|e| to_upstream_error(&e))?;
        if !(200..300).contains(&status) {
            return Err(brave_error(status, &body));
        }
        let data: Value = serde_json::from_slice(&body).map_err(|_| UpstreamError::parse("invalid JSON"))?;
        Ok(parse_brave(&data))
    })
}

pub static BRAVE: Engine<WebHit> = Engine {
    description: "Brave’s own independent web index, through its official API. Needs an API key from Brave.",
    core: true,
    timeout: 4000,
    supports_time: true,
    key_pref: Some("braveKey"),
    ..Engine::new("brave", "Brave Search", brave)
};

// ---------- Right Dao ----------

// Right Dao: an independent web index from the US, with its own crawler. Free
// and without a key. Its results are in English and can be a few years old,
// and it has no safe search, so it sits out searches with safe search set to
// Strict.

const RIGHTDAO_PAGE_SIZE: u32 = 12; // what Right Dao shows on a page

selectors! {
    RD_RESULTS = ".results";
    RD_ITEM = "div.item";
    RD_LINK = "div.title a";
    RD_DESCRIPTION = "div.description";
    RD_DATE = "span.date";
}

pub fn parse_rightdao(page: &str) -> UpResult<Vec<WebHit>> {
    let doc = dom::parse(page);
    if !dom::exists(&doc, &RD_RESULTS) {
        return Err(UpstreamError::parse("unexpected page"));
    }
    let mut results = Vec::new();
    for item in doc.select(&RD_ITEM) {
        let Some(link) = first(item, &RD_LINK) else { continue };
        let url = attr(link, "href");
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        let snippet = first(item, &RD_DESCRIPTION).map(|d| text_without(d, &RD_DATE)).unwrap_or_default().replace('\u{200b}', "");
        let title = squashed(link);
        results.push(WebHit { title: if title.is_empty() { url.clone() } else { title }, url, snippet: squash(&snippet), site_name: String::new() });
    }
    Ok(results)
}

fn rightdao(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        if p.safe == "strict" {
            return Ok(vec![]);
        }
        let mut params = Form::from_pairs(&[("q", &p.query)]);
        if p.page > 1 {
            params.set("start", ((p.page - 1) * RIGHTDAO_PAGE_SIZE + 1).to_string());
        }
        let page = p.net.text(&format!("https://rightdao.com/search?{}", params.encode()), Fetch::get(p.timeout).lang(&p.region.accept_language)).await?;
        parse_rightdao(&page)
    })
}

pub static RIGHTDAO: Engine<WebHit> = Engine {
    description: "Independent web index with its own crawler. Results in English.",
    weight: 0.6,
    timeout: 3000,
    ..Engine::new("rightdao", "Right Dao", rightdao)
};

// ---------- Wikipedia and independent indexes ----------

fn wikipedia(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        if p.page > 1 {
            return Ok(vec![]);
        }
        let lang = p.region.wiki;
        let params = Form::from_pairs(&[
            ("action", "query"),
            ("list", "search"),
            ("srsearch", &p.query),
            ("srlimit", "4"),
            ("srprop", "snippet|timestamp"),
            ("format", "json"),
            ("utf8", "1"),
        ]);
        let data = p.net.json(&format!("https://{lang}.wikipedia.org/w/api.php?{}", params.encode()), Fetch::get(p.timeout).json()).await?;
        // Wikipedia searches the whole text of its articles, so a longer search
        // also turns up articles that merely mention its words somewhere ("6-7"
        // for "overtime fortnite"). Only articles whose title is about one of
        // the words are kept.
        let terms = relevance_terms(&p.query);
        Ok(array(&data["query"]["search"])
            .iter()
            .filter(|item| terms.is_empty() || !mentioned_terms(&js(&item["title"]), &terms).is_empty())
            .map(|item| {
                let title = js(&item["title"]);
                WebHit {
                    url: format!("https://{lang}.wikipedia.org/wiki/{}", encode_component(&title.replace(' ', "_"))),
                    title: format!("{title} - Wikipedia"),
                    snippet: squash(&strip_tags(&js(&item["snippet"]))),
                    site_name: "Wikipedia".into(),
                }
            })
            .collect())
    })
}

pub static WIKIPEDIA: Engine<WebHit> = Engine {
    description: "Encyclopedia articles in your region’s language.",
    weight: 0.7,
    timeout: 3000,
    paging: false,
    ..Engine::new("wikipedia", "Wikipedia", wikipedia)
};

fn titled(url: String, title: &str, snippet: &str) -> WebHit {
    let title = squash(title);
    WebHit { title: if title.is_empty() { url.clone() } else { title }, url, snippet: squash(snippet), site_name: String::new() }
}

fn marginalia(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        let url = format!("https://api.marginalia.nu/public/search/{}?count=10&page={}", encode_component(&p.query), p.page);
        let data = p.net.json(&url, Fetch::get(p.timeout).json()).await?;
        Ok(array(&data["results"]).iter().map(|item| titled(js(&item["url"]), &js(&item["title"]), &js(&item["description"]))).collect())
    })
}

pub static MARGINALIA: Engine<WebHit> = Engine {
    description: "Independent index of the non-commercial, human-made web.",
    weight: 0.35,
    timeout: 3000,
    ..Engine::new("marginalia", "Marginalia", marginalia)
};

fn mwmbl(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        if p.page > 1 {
            return Ok(vec![]);
        }
        let url = format!("https://api.mwmbl.org/search?{}", Form::from_pairs(&[("s", &p.query)]).encode());
        let data = p.net.json(&url, Fetch::get(p.timeout).json()).await?;
        let join = |parts: &Value| array(parts).iter().map(|x| js(&x["value"])).collect::<String>();
        Ok(array(&data).iter().take(10).map(|item| titled(js(&item["url"]), &join(&item["title"]), &join(&item["extract"]))).collect())
    })
}

pub static MWMBL: Engine<WebHit> = Engine {
    description: "Open-source, community-crawled non-profit search index.",
    weight: 0.3,
    timeout: 3000,
    paging: false,
    ..Engine::new("mwmbl", "Mwmbl", mwmbl)
};

fn wiby(p: Params) -> SearchFuture<WebHit> {
    Box::pin(async move {
        let url = format!("https://wiby.me/json/?{}", Form::from_pairs(&[("q", &p.query), ("p", &p.page.to_string())]).encode());
        let data = p.net.json(&url, Fetch::get(p.timeout).json()).await?;
        Ok(array(&data).iter().take(10).map(|item| titled(js(&item["URL"]), &js(&item["Title"]), &js(&item["Snippet"]))).collect())
    })
}

pub static WIBY: Engine<WebHit> =
    Engine { description: "Search engine for the classic, lightweight web.", weight: 0.2, timeout: 3000, ..Engine::new("wiby", "Wiby", wiby) };

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::Upstream;
    use crate::prefs::get_region;

    fn params(query: &str, page: u32, safe: &str, time: &str, region: &str) -> Params {
        Params::new(query, page, get_region(region), safe, time, Upstream::default())
    }

    #[test]
    fn bing_redirects_are_decoded() {
        let target = "https://www.kernel.org/";
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(target);
        assert_eq!(decode_bing_url(&format!("https://www.bing.com/ck/a?!&&p=abc&u=a1{encoded}&ntb=1")), target);
    }

    #[test]
    fn brave_requests() {
        let p = params("overtime in rocket league", 2, "strict", "w", "jp-jp");
        let form = brave_params(&p);
        assert_eq!(form.get("offset"), Some("1"));
        assert_eq!(form.get("country"), Some("JP"));
        assert_eq!(form.get("search_lang"), Some("jp"), "Brave calls Japanese \"jp\"");
        assert_eq!(form.get("safesearch"), Some("strict"));
        assert_eq!(form.get("freshness"), Some("pw"));
        let everywhere = brave_params(&params("x", 1, "strict", "", "wt-wt"));
        assert_eq!(everywhere.get("country"), Some("ALL"));
        assert!(!everywhere.has("search_lang"));
        assert!(!everywhere.has("freshness"));
        assert_eq!(brave_params(&params("x", 1, "strict", "", "gr-el")).get("country"), Some("ALL"), "a country Brave lacks searches everywhere");
        assert_eq!(brave_params(&params("x", 1, "strict", "", "br-pt")).get("search_lang"), Some("pt-br"));
    }

    #[test]
    fn brave_answers_and_errors() {
        let answer = serde_json::json!({ "web": { "results": [
            { "title": "Overtime &amp; <strong>Rocket</strong> League", "url": "https://example.com/ot", "description": "How <strong>overtime</strong> works", "profile": { "name": "Example" } },
            { "title": "Not a page", "url": "javascript:alert(1)", "description": "" },
        ] } });
        assert_eq!(
            parse_brave(&answer),
            vec![WebHit {
                url: "https://example.com/ot".into(),
                title: "Overtime & Rocket League".into(),
                snippet: "How overtime works".into(),
                site_name: "Example".into()
            }]
        );
        assert_eq!(parse_brave(&serde_json::json!({})), vec![]);
        let error = |status: u16, code: &str| {
            brave_error(
                status,
                serde_json::json!({ "error": { "code": code, "detail": "x", "status": status }, "type": "ErrorResponse" }).to_string().as_bytes(),
            )
            .code
        };
        assert_eq!(error(422, "SUBSCRIPTION_TOKEN_INVALID"), "key");
        assert_eq!(error(429, "QUOTA_LIMITED"), "quota");
        assert_eq!(error(429, "RATE_LIMITED"), "ratelimit");
        assert_eq!(error(422, "VALIDATION"), "http");
        assert_eq!(brave_error(502, b"<html>").code, "http");
    }

    #[tokio::test]
    async fn brave_needs_a_key_and_has_ten_pages() {
        assert_eq!(brave(params("x", 1, "strict", "", "wt-wt")).await.unwrap(), vec![], "without a key, Brave isn’t asked");
        let mut p = params("x", 11, "strict", "", "wt-wt");
        p.keys.insert("brave".into(), "BSAtestkey123".into());
        assert_eq!(brave(p).await.unwrap(), vec![], "Brave has ten pages");
    }

    #[tokio::test]
    async fn right_dao() {
        let page = r#"<div class="results">
    <div class="item"><div class="title"><a href="https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html" target="_blank"><div class="ellipsis-lg">Understanding <span class="em">Ownership</span><s></s></div></a></div>
      <div class="description"><span class="date">Sep 13, 2023 - </span>Ownership is Rust’s most unique feature.&#8203;</div>
      <div class="info"><span class="url">https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html</span></div></div>
    <div class="item"><div class="title"><a href="/search/advanced">Advanced Search</a></div></div>
  </div>"#;
        assert_eq!(
            parse_rightdao(page).unwrap(),
            vec![WebHit {
                url: "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html".into(),
                title: "Understanding Ownership".into(),
                snippet: "Ownership is Rust’s most unique feature.".into(),
                site_name: String::new(),
            }]
        );
        assert_eq!(parse_rightdao(r#"<div class="results">Your search returns no result.</div>"#).unwrap(), vec![]);
        assert_eq!(parse_rightdao("<html><body>Please wait…</body></html>").unwrap_err().code, "parse", "any other page is a failure, not \"no results\"");
        assert_eq!(rightdao(params("x", 1, "strict", "", "wt-wt")).await.unwrap(), vec![], "it has no safe search, so it sits out Strict");
    }
}
