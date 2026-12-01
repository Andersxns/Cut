//! The router. Note what's missing: there is no request logger. Cut never
//! records who searched for what.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use http::{HeaderMap, HeaderValue, Method, Response, StatusCode, header};
use sha2::Sha256;

use crate::answers::get_instant_answer;
use crate::answers::infobox::get_infobox;
use crate::bangs::{BangResult, resolve_bang, suggest_bangs};
use crate::config::CONFIG;
use crate::ctx::{Ctx, search_url};
use crate::engines::media::{IMAGE_FILTERS, VIDEO_FILTERS};
use crate::engines::torrents::category_ids;
use crate::engines::{Params, torrent_source_ids, web_engine_ids};
use crate::net::client::{Fetch, Upstream, test_connection};
use crate::net::settings::{
    Input, NETWORK_FIXED, RequestOrigin, can_manage_network, describe_network, get_network_settings, save_network_settings, validate_network,
};
use crate::prefs::{
    COOKIE_NAME, Prefs, REGIONS, SAFE_LEVELS, Secrets, cookie_max_age, export_code, get_region, import_code, keep_secrets, merge_prefs, read_prefs,
    serialize_prefs,
};
use crate::privacy::threats::{ensure_threat_lists, threat_list_status};
use crate::proxy::{handle_favicon, handle_image_proxy, warm_favicons};
use crate::respond::{Stream, asset_version, get_static, redirect, send, serve_static};
use crate::search::run::{grace_for, within};
use crate::search::torrents::{search_torrents, sort_ids};
use crate::search::web::search_web;
use crate::search::{prepare_onion_search, search_images, search_news, search_onion, search_videos};
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;
use crate::util::text::significant_tokens;
use crate::util::url::{decode_component, hostname};
use crate::views::pages::{bangs_page, error_page, home_page, privacy_page};
use crate::views::search::{Items, SearchData, results_fragment, search_body, search_shell};
use crate::views::settings::{NetworkView, Notice, SettingsView, settings_page};

const TYPES: &[&str] = &["web", "images", "videos", "news", "torrents", "onion"];

// ---------- Security headers ----------

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self' https:; base-uri 'none'; frame-ancestors 'none'";

/// Adds the headers every response carries, unless the handler set its own.
fn security_headers(headers: &mut HeaderMap, secure: bool) {
    let mut add = |name: &'static str, value: &'static str| {
        if !headers.contains_key(name) {
            headers.insert(name, HeaderValue::from_static(value));
        }
    };
    add("content-security-policy", CSP);
    add("referrer-policy", "no-referrer");
    add("x-content-type-options", "nosniff");
    add("x-frame-options", "DENY");
    add("x-dns-prefetch-control", "off");
    add("cross-origin-opener-policy", "same-origin");
    add("permissions-policy", "interest-cohort=(), browsing-topics=(), attribution-reporting=(), geolocation=(), camera=(), microphone=(), payment=(), usb=()");
    if secure {
        add("strict-transport-security", "max-age=31536000");
    }
}

/// Pages tighten or relax a few policies to match the visitor's settings:
/// the Safest security level forbids all scripts, and loading images directly
/// from their hosts needs remote images allowed.
fn page_policy(ctx: &Ctx) -> Vec<(&'static str, String)> {
    let csp = format!(
        "default-src 'none'; script-src {}; style-src 'self'; img-src 'self' data:{}; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self' https:; base-uri 'none'; frame-ancestors 'none'",
        if ctx.fx.js { "'self'" } else { "'none'" },
        if ctx.fx.proxy_images { "" } else { " https: http:" }
    );
    vec![("Content-Security-Policy", csp), ("Referrer-Policy", if ctx.prefs.str("referrer") == "origin" { "strict-origin" } else { "no-referrer" }.to_string())]
}

/// What a handler needs to know about the request.
struct Req {
    method: Method,
    path: String,
    query: Form,
    headers: HeaderMap,
    remote: Option<SocketAddr>,
    /// Taken once, by `read_form`. A mutex keeps `Req` shareable across awaits.
    body: Mutex<Option<Body>>,
}

impl Req {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
    }
    fn secure(&self) -> bool {
        CONFIG.trust_proxy && self.header("x-forwarded-proto") == "https"
    }
    fn origin(&self) -> String {
        let host = self.header("host");
        let valid = !host.is_empty()
            && host.split_once(':').is_none_or(|(_, p)| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
            && host.split(':').next().unwrap().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        let safe_host = if valid { host.to_string() } else { format!("localhost:{}", CONFIG.port) };
        format!("{}://{safe_host}", if self.secure() { "https" } else { "http" })
    }
    fn cookie(&self) -> &str {
        self.header("cookie")
    }
    fn wants_json(&self) -> bool {
        self.header("accept").contains("application/json")
    }
    async fn read_form(&self) -> Result<Form, StatusCode> {
        let body = self.body.lock().unwrap().take().unwrap_or_else(Body::empty);
        let bytes = axum::body::to_bytes(body, 16 * 1024).await.map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        Ok(Form::parse(&bytes))
    }
    /// Cross-site request protection for settings. Browsers send
    /// Sec-Fetch-Site on every request, and pages can't forge it. (The Origin
    /// header isn't enough on its own: with Referrer-Policy: no-referrer, form
    /// posts send "Origin: null".)
    fn same_origin(&self) -> bool {
        let site = self.header("sec-fetch-site");
        if !site.is_empty() {
            return site == "same-origin";
        }
        let origin = self.header("origin");
        origin.is_empty() || origin == self.origin()
    }
    fn network_origin(&self) -> RequestOrigin<'_> {
        let proxied = ["x-forwarded-for", "forwarded", "x-real-ip"].iter().any(|h| !self.header(h).is_empty());
        RequestOrigin { remote: self.remote, host_header: self.header("host"), proxied }
    }
}

fn known() -> (Vec<&'static str>, Vec<&'static str>) {
    (web_engine_ids(), torrent_source_ids())
}

fn prefs_of(req: &Req) -> Prefs {
    let (engines, sources) = known();
    read_prefs(req.cookie(), &engines, &sources)
}

fn base_context(req: &Req) -> Ctx {
    Ctx::new(prefs_of(req), get_network_settings(), asset_version())
}

fn html_page(req: &Req, status: StatusCode, ctx: &Ctx, markup: crate::util::html::Html, extra: &[(&str, String)]) -> Response<Body> {
    let mut headers = page_policy(ctx);
    headers.extend(extra.iter().map(|(k, v)| (*k, v.clone())));
    send(&req.headers, status, markup.into_string(), "text/html; charset=utf-8", &headers)
}

fn json(req: &Req, status: StatusCode, data: &serde_json::Value, content_type: &str) -> Response<Body> {
    send(&req.headers, status, data.to_string(), content_type, &[])
}

const JSON: &str = "application/json; charset=utf-8";

// ---------- Rate limiting (hashed, in memory, rotating salt) ----------

struct Limiter {
    salt: [u8; 16],
    day: String,
    buckets: HashMap<String, (f64, Instant)>,
}

static LIMITER: LazyLock<Mutex<Limiter>> = LazyLock::new(|| Mutex::new(Limiter { salt: rand::random(), day: today(), buckets: HashMap::new() }));

fn today() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

fn allow(req: &Req, kind: &str) -> bool {
    if !CONFIG.rate_limit.enabled {
        return true;
    }
    let per_minute = if kind == "suggest" { CONFIG.rate_limit.suggest_per_minute } else { CONFIG.rate_limit.search_per_minute };
    let mut limiter = LIMITER.lock().unwrap();
    let day = today();
    if day != limiter.day {
        limiter.day = day;
        limiter.salt = rand::random();
        limiter.buckets.clear();
    }
    let forwarded = if CONFIG.trust_proxy { req.header("x-forwarded-for").split(',').next().unwrap_or("").trim().to_string() } else { String::new() };
    let address = if forwarded.is_empty() { req.remote.map(|a| a.ip().to_string()).unwrap_or_default() } else { forwarded };
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&limiter.salt).unwrap();
    mac.update(address.as_bytes());
    let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())[..16].to_string();
    let now = Instant::now();
    let bucket = limiter.buckets.entry(format!("{kind}:{id}")).or_insert((per_minute, now));
    bucket.0 = (bucket.0 + now.duration_since(bucket.1).as_secs_f64() / 60.0 * per_minute).min(per_minute);
    bucket.1 = now;
    if bucket.0 < 1.0 {
        return false;
    }
    bucket.0 -= 1.0;
    true
}

/// Forgets buckets nobody has used for two minutes.
pub fn start_limiter_cleanup() {
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            let cutoff = Duration::from_secs(120);
            LIMITER.lock().unwrap().buckets.retain(|_, (_, updated)| updated.elapsed() < cutoff);
        }
    });
}

// ---------- Context ----------

fn normalize_query(q: &str) -> String {
    let cleaned: String = q.chars().map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { ' ' } else { c }).collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(500).collect()
}

fn search_context(req: &Req, form: Option<&Form>) -> Ctx {
    let mut ctx = base_context(req);
    let get = |key: &str| form.and_then(|f| f.get(key)).or_else(|| req.query.get(key)).unwrap_or("").to_string();
    let t = get("t");
    let kind = TYPES.iter().find(|k| **k == t).copied().unwrap_or("web");
    let mut explicit = Vec::new();
    let kl = get("kl");
    if REGIONS.iter().any(|r| r.code == kl) {
        explicit.push(("kl", kl));
    }
    let kp = get("kp");
    if SAFE_LEVELS.iter().any(|s| s.id == kp) {
        explicit.push(("kp", kp));
    }
    let df = get("df");
    if ["d", "w", "m", "y"].contains(&df.as_str()) {
        explicit.push(("df", df));
    }
    let mut type_params = Vec::new();
    let filter_set = match kind {
        "images" => IMAGE_FILTERS,
        "videos" => VIDEO_FILTERS,
        _ => &[],
    };
    for f in filter_set {
        let value = get(f.param);
        if !value.is_empty() && f.options.iter().any(|(id, _)| *id == value) {
            type_params.push((f.param.to_string(), value.clone()));
            ctx.filters.insert(f.key.to_string(), value);
        }
    }
    let default_sort = ctx.default_sort.clone();
    let mut cat = "all".to_string();
    let mut sort = if kind == "torrents" { default_sort.clone() } else { String::new() };
    if kind == "torrents" {
        let c = get("cat");
        if category_ids().contains(&c.as_str()) && c != "all" {
            cat = c.clone();
            type_params.push(("cat".into(), c));
        }
        let s = get("sort");
        if sort_ids().contains(&s.as_str()) {
            sort = s;
        }
        if sort != default_sort {
            type_params.push(("sort".into(), sort.clone()));
        }
    }
    if kind == "news" && get("sort") == "newest" {
        sort = "newest".into();
        type_params.push(("sort".into(), sort.clone()));
    }
    let query = normalize_query(&get("q"));
    let explicit_value = |key: &str| explicit.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
    ctx.region = get_region(&explicit_value("kl").unwrap_or_else(|| ctx.prefs.str("region").to_string()));
    ctx.safe = explicit_value("kp").unwrap_or_else(|| ctx.prefs.str("safe").to_string());
    ctx.time = explicit_value("df").unwrap_or_default();
    ctx.page = get("p").trim().parse::<i64>().ok().filter(|p| *p >= 1).unwrap_or(1).min(20) as u32;
    ctx.terms = significant_tokens(&query);
    ctx.query = query;
    ctx.kind = kind;
    ctx.explicit = explicit;
    ctx.type_params = type_params;
    ctx.cat = cat;
    ctx.sort = sort;
    ctx.fragment = get("frag") == "1";
    ctx
}

/// Every upstream request made while handling one search shares an isolation
/// key (a fresh Tor circuit per search) and the visitor's privacy signals.
fn upstream_for(prefs: &Prefs) -> Upstream {
    Upstream::isolated(prefs.bool("gpc"), prefs.bool("dnt"))
}

/// Image and icon fetches carry the visitor's privacy signals too.
fn signals(req: &Req) -> Upstream {
    let prefs = read_prefs(req.cookie(), &[], &[]);
    Upstream { isolation: None, gpc: prefs.bool("gpc"), dnt: prefs.bool("dnt") }
}

fn params_for(ctx: &Ctx, net: Upstream) -> Params {
    let mut p = Params::new(&ctx.query, ctx.page, ctx.region, &ctx.safe, &ctx.time, net);
    p.extra = ctx.filters.clone();
    p
}

// ---------- Suggestions ----------

static SUGGESTIONS: LazyLock<TtlCache<String, Vec<String>>> = LazyLock::new(|| TtlCache::new(3000, Duration::from_secs(30 * 60)));

pub async fn get_suggestions(net: &Upstream, query: &str, region: &crate::prefs::Region) -> Vec<String> {
    SUGGESTIONS
        .wrap(cache_key(&["ac", &query.to_lowercase(), region.code]), async {
            let params = Form::from_pairs(&[("q", query), ("kl", region.code)]);
            let data = net.json(&format!("https://duckduckgo.com/ac/?{}", params.encode()), Fetch::get(1500).json()).await?;
            Ok::<_, crate::net::client::UpstreamError>(
                data.as_array()
                    .map(|list| list.iter().filter_map(|item| item["phrase"].as_str()).filter(|s| !s.is_empty()).take(8).map(str::to_string).collect())
                    .unwrap_or_default(),
            )
        })
        .await
        .unwrap_or_default()
}

async fn handle_suggest(req: Req) -> Response<Body> {
    let q: String = normalize_query(req.query.get("q").unwrap_or("")).chars().take(120).collect();
    let list = req.query.get("type") == Some("list");
    if !allow(&req, "suggest") {
        let body = if list { serde_json::json!([q, []]) } else { serde_json::json!({ "q": q, "suggestions": [] }) };
        return json(&req, StatusCode::TOO_MANY_REQUESTS, &body, JSON);
    }
    let prefs = read_prefs(req.cookie(), &[], &[]);
    let suggest = prefs.str("suggest");
    if suggest == "off" {
        let body = if list { serde_json::json!([q, []]) } else { serde_json::json!({ "q": q, "suggestions": [], "bangs": [] }) };
        return json(&req, StatusCode::OK, &body, JSON);
    }
    let mut suggestions: Vec<String> = Vec::new();
    let mut bangs = Vec::new();
    // A bang being typed: the last word starts with "!".
    let last = q.rsplit(' ').next().unwrap_or("");
    if let Some(prefix) = last.strip_prefix('!').filter(|_| !last.is_empty()) {
        bangs = suggest_bangs(prefix, 8);
    } else if !q.is_empty() && suggest == "ddg" {
        let net = Upstream { isolation: None, gpc: prefs.bool("gpc"), dnt: prefs.bool("dnt") };
        suggestions = get_suggestions(&net, &q, get_region(prefs.str("region"))).await;
    }
    if list {
        return json(&req, StatusCode::OK, &serde_json::json!([q, suggestions]), "application/x-suggestions+json; charset=utf-8");
    }
    json(&req, StatusCode::OK, &serde_json::json!({ "q": q, "suggestions": suggestions, "bangs": bangs }), JSON)
}

// ---------- Search ----------

async fn run_search(ctx: &Ctx) -> SearchData {
    let net = upstream_for(&ctx.prefs);
    prepare_onion_search(&ctx.network);
    let data = search_for(ctx, net.clone()).await;
    if ctx.fx.favicons && matches!(ctx.kind, "web" | "news" | "videos") {
        let hosts: Vec<String> = match &data.items {
            Items::Web(r) => r.iter().map(|x| hostname(&x.url)).collect(),
            Items::News(r) => r.iter().map(|x| hostname(&x.url)).collect(),
            Items::Videos(r) => r.iter().map(|x| hostname(&x.url)).collect(),
            _ => vec![],
        };
        warm_favicons(hosts, &net);
    }
    data
}

async fn search_for(ctx: &Ctx, net: Upstream) -> SearchData {
    let prefs = &ctx.prefs;
    let params = params_for(ctx, net.clone());
    match ctx.kind {
        "torrents" => {
            let d = search_torrents(prefs, params, &ctx.cat, &ctx.sort).await;
            SearchData { sources: d.sources, ms: d.ms, has_more: d.has_more, counts: d.counts, ..SearchData::new(Items::Torrents(d.results)) }
        }
        "onion" => {
            let d = search_onion(prefs, &ctx.network, params).await;
            SearchData {
                sources: d.sources,
                ms: d.ms,
                has_more: d.has_more,
                unavailable: d.unavailable,
                refused: d.refused,
                ..SearchData::new(Items::Onion(d.results))
            }
        }
        "images" => {
            let d = search_images(prefs, params).await;
            SearchData { sources: d.sources, ms: d.ms, has_more: d.has_more, ..SearchData::new(Items::Images(d.results)) }
        }
        "videos" => {
            let d = search_videos(prefs, params).await;
            SearchData { sources: d.sources, ms: d.ms, has_more: d.has_more, ..SearchData::new(Items::Videos(d.results)) }
        }
        "news" => {
            let d = search_news(prefs, params, ctx.sort == "newest").await;
            SearchData { sources: d.sources, ms: d.ms, has_more: d.has_more, ..SearchData::new(Items::News(d.results)) }
        }
        _ => search_web_page(ctx, net, params).await,
    }
}

async fn search_web_page(ctx: &Ctx, net: Upstream, params: Params) -> SearchData {
    let extras = ctx.page == 1 && !ctx.fragment;
    let started = Instant::now();
    let (query, region) = (ctx.query.clone(), ctx.region);
    // The infobox and related searches are extras: once the results are in
    // they get a short grace period instead of holding up the page. They keep
    // running and land in their caches, so a repeat search shows them.
    let infobox = (extras && ctx.prefs.bool("infobox")).then(|| {
        let (net, query) = (net.clone(), query.clone());
        tokio::spawn(async move { get_infobox(&net, &query, region).await })
    });
    let related = (extras && ctx.prefs.bool("related")).then(|| {
        let (net, query) = (net.clone(), query.clone());
        tokio::spawn(async move { get_suggestions(&net, &query, region).await })
    });
    let instant = extras && ctx.prefs.bool("instant");
    let (web, answer) = tokio::join!(search_web(&ctx.prefs, params), async { if instant { get_instant_answer(&net, &query, region).await } else { None } });
    let grace = grace_for(started.elapsed().as_millis() as u64);
    let infobox = match infobox {
        Some(task) => within(async { task.await.ok().flatten() }, grace, None).await,
        None => None,
    };
    let related = match related {
        Some(task) => within(async { task.await.unwrap_or_default() }, grace, vec![]).await,
        None => vec![],
    };
    let lower = query.to_lowercase();
    SearchData {
        sources: web.sources,
        ms: web.ms,
        has_more: web.has_more,
        // Every instant answer stands on its own, without a knowledge panel.
        infobox: if answer.is_some() { None } else { infobox },
        answer,
        related: related.into_iter().filter(|s| s.to_lowercase() != lower).take(8).collect(),
        ..SearchData::new(Items::Web(web.results))
    }
}

async fn handle_search(req: Req) -> Result<Response<Body>, StatusCode> {
    let form = if req.method == Method::POST { Some(req.read_form().await?) } else { None };
    let mut ctx = search_context(&req, form.as_ref());
    if ctx.query.is_empty() {
        return Ok(redirect("/", StatusCode::FOUND));
    }
    let bang = resolve_bang(&ctx.query);
    let mut lucky = None;
    match bang {
        Some(BangResult::Redirect(url)) => return Ok(redirect(&url, StatusCode::FOUND)),
        Some(BangResult::Internal { kind, query }) => {
            if query.is_empty() {
                return Ok(redirect("/", StatusCode::FOUND));
            }
            ctx.kind = kind;
            ctx.terms = significant_tokens(&query);
            ctx.query = query;
            ctx.type_params.clear();
            ctx.filters.clear();
            ctx.cat = "all".into();
            ctx.sort = if kind == "torrents" { "best".into() } else { String::new() };
        }
        Some(BangResult::Lucky(query)) => lucky = Some(query),
        None => {}
    }
    if !allow(&req, "search") {
        let markup = error_page(&ctx, 429, "Slow down a little", "You’re searching faster than our upstream engines allow. Wait a few seconds and try again.");
        return Ok(html_page(&req, StatusCode::TOO_MANY_REQUESTS, &ctx, markup, &[("Retry-After", "10".into())]));
    }
    if let Some(query) = lucky {
        let mut params = params_for(&ctx, upstream_for(&ctx.prefs));
        params.query = query.clone();
        params.page = 1;
        let data = search_web(&ctx.prefs, params).await;
        if let Some(top) = data.results.iter().find(|r| r.threat.is_none()) {
            return Ok(redirect(&top.url, StatusCode::FOUND));
        }
        ctx.terms = significant_tokens(&query);
        ctx.query = query;
    }

    if ctx.fragment {
        let data = run_search(&ctx).await;
        let next =
            if data.has_more { serde_json::Value::String(search_url(&ctx, &[("p", Some((ctx.page + 1).to_string()))], true)) } else { serde_json::Value::Null };
        return Ok(json(&req, StatusCode::OK, &serde_json::json!({ "html": results_fragment(&ctx, &data), "next": next }), JSON));
    }

    let (mut stream, response) = Stream::open(&req.headers, &page_policy(&ctx));
    tokio::spawn(async move {
        stream.send(search_shell(&ctx).as_str()).await;
        let data = run_search(&ctx).await;
        stream.end(search_body(&ctx, &data).as_str()).await;
    });
    Ok(response)
}

// ---------- Settings ----------

/// The preferences cookie — or its removal when everything is default.
fn prefs_cookie(req: &Req, prefs: &Prefs) -> String {
    let value = serialize_prefs(prefs, Secrets::Keep);
    let secure = if req.secure() { "; Secure" } else { "" };
    if value.is_empty() {
        return format!("{COOKIE_NAME}=; Path=/; Max-Age=0; SameSite=Lax; HttpOnly{secure}");
    }
    let max_age = cookie_max_age(prefs).map(|a| format!(" Max-Age={a};")).unwrap_or_default();
    format!("{COOKIE_NAME}={value}; Path=/;{max_age} SameSite=Lax; HttpOnly{secure}")
}

fn cookie_text(prefs: &Prefs) -> String {
    decode_component(&serialize_prefs(prefs, Secrets::Mask)).unwrap_or_default().split('&').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

fn safe_return(value: &str) -> String {
    let ok = value.starts_with('/') && !value[1..].starts_with(['/', '\\']) && !value.chars().any(char::is_whitespace);
    if ok { value.to_string() } else { String::new() }
}

fn with_cookie(mut response: Response<Body>, cookie: String) -> Response<Body> {
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

fn render_settings(
    req: &Req,
    status: StatusCode,
    notice: &Notice,
    errors: Vec<String>,
    draft: Option<crate::net::settings::NetworkSettings>,
) -> Response<Body> {
    let ctx = base_context(req);
    let current = get_network_settings();
    let view = SettingsView {
        notice,
        code: export_code(&ctx.prefs),
        cookie: cookie_text(&ctx.prefs),
        threats: threat_list_status(),
        network: NetworkView {
            settings: draft.unwrap_or_else(|| (*current).clone()),
            description: describe_network(&current),
            can_manage: can_manage_network(&req.network_origin(), None),
            token_allowed: crate::config::env("CUT_ADMIN_TOKEN").is_some_and(|t| !t.is_empty()) && !*NETWORK_FIXED,
            fixed: *NETWORK_FIXED,
            errors,
        },
    };
    let markup = settings_page(&ctx, &view);
    html_page(req, status, &ctx, markup, &[])
}

async fn handle_settings(req: Req) -> Result<Response<Body>, StatusCode> {
    let path = req.path.clone();
    if req.method != Method::POST {
        let q = |k: &str| req.query.get(k).unwrap_or("").to_string();
        let notice = Notice {
            saved: !q("saved").is_empty(),
            cleared: !q("cleared").is_empty(),
            import: q("import"),
            network: q("network"),
            return_to: safe_return(&q("return")),
        };
        return Ok(render_settings(&req, StatusCode::OK, &notice, vec![], None));
    }
    if !req.same_origin() {
        let ctx = base_context(&req);
        let markup = error_page(&ctx, 403, "Not allowed", "Settings can only be changed from Cut itself.");
        return Ok(html_page(&req, StatusCode::FORBIDDEN, &ctx, markup, &[]));
    }
    let form = req.read_form().await?;
    let current = prefs_of(&req);
    let (engines, sources) = known();

    match path.as_str() {
        "/settings" => {
            let next = if form.get("reset") == Some("1") { keep_secrets(Prefs::default(), &current) } else { merge_prefs(&current, &form, &engines, &sources) };
            let cookie = prefs_cookie(&req, &next);
            let response = if req.wants_json() {
                json(
                    &req,
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "theme": next.str("theme"), "cookie": cookie_text(&next), "code": export_code(&next) }),
                    JSON,
                )
            } else {
                let back = safe_return(form.get("return").unwrap_or(""));
                redirect(if back.is_empty() { "/settings?saved=1" } else { &back }, StatusCode::SEE_OTHER)
            };
            return Ok(with_cookie(response, cookie));
        }
        "/settings/import" => {
            let Some(imported) = import_code(form.get("code").unwrap_or(""), &engines, &sources) else {
                return Ok(redirect("/settings?import=invalid#data", StatusCode::SEE_OTHER));
            };
            let cookie = prefs_cookie(&req, &keep_secrets(imported, &current));
            return Ok(with_cookie(redirect("/settings?import=ok#data", StatusCode::SEE_OTHER), cookie));
        }
        "/settings/clear" => {
            let secure = if req.secure() { "; Secure" } else { "" };
            return Ok(with_cookie(
                redirect("/settings?cleared=1#data", StatusCode::SEE_OTHER),
                format!("{COOKIE_NAME}=; Path=/; Max-Age=0; SameSite=Lax; HttpOnly{secure}"),
            ));
        }
        _ => {}
    }

    // Server-wide connection settings: only from the machine running Cut.
    if !can_manage_network(&req.network_origin(), form.get("admin_token")) {
        if req.wants_json() {
            return Ok(json(
                &req,
                StatusCode::FORBIDDEN,
                &serde_json::json!({ "ok": false, "error": "Connection settings can only be changed on the computer running Cut." }),
                JSON,
            ));
        }
        return Ok(redirect("/settings?network=denied#connection", StatusCode::SEE_OTHER));
    }
    if path == "/settings/network/test" {
        return Ok(json(&req, StatusCode::OK, &serde_json::to_value(test_connection().await).unwrap(), JSON));
    }
    let input: Input = form.0.iter().filter(|(k, _)| k != "_full" && k != "admin_token").map(|(k, v)| (k.clone(), v.clone())).collect();
    let full = form.get("_full") == Some("1");
    let (settings, errors) = validate_network(&input, &get_network_settings(), full);
    if !errors.is_empty() {
        if req.wants_json() {
            return Ok(json(&req, StatusCode::BAD_REQUEST, &serde_json::json!({ "ok": false, "errors": errors }), JSON));
        }
        return Ok(render_settings(&req, StatusCode::BAD_REQUEST, &Notice::default(), errors, Some(settings)));
    }
    let description = describe_network(&settings);
    let saved = save_network_settings(settings);
    if req.wants_json() {
        return Ok(json(&req, StatusCode::OK, &serde_json::json!({ "ok": true, "saved": saved, "description": description }), JSON));
    }
    Ok(redirect(&format!("/settings?network={}#connection", if saved { "saved" } else { "unsaved" }), StatusCode::SEE_OTHER))
}

// ---------- Misc routes ----------

fn handle_opensearch(req: &Req) -> Response<Body> {
    let base = req.origin();
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/" xmlns:moz="http://www.mozilla.org/2006/browser/search/">
  <ShortName>Cut Search</ShortName>
  <Description>Private search for the web and torrents</Description>
  <InputEncoding>UTF-8</InputEncoding>
  <Image width="32" height="32" type="image/x-icon">{base}/favicon.ico</Image>
  <Url type="text/html" method="get" template="{base}/search?q={{searchTerms}}"/>
  <Url type="application/x-suggestions+json" method="get" template="{base}/ac?type=list&amp;q={{searchTerms}}"/>
  <Url type="application/opensearchdescription+xml" rel="self" template="{base}/opensearch.xml"/>
  <moz:SearchForm>{base}/</moz:SearchForm>
</OpenSearchDescription>"#
    );
    send(&req.headers, StatusCode::OK, xml, "application/opensearchdescription+xml; charset=utf-8", &[("Cache-Control", "public, max-age=86400".into())])
}

const ROBOTS: &str = "User-agent: *\nDisallow: /search\nDisallow: /ac\nDisallow: /img\nDisallow: /fav/\nAllow: /\n";

fn not_found(req: &Req) -> Response<Body> {
    let ctx = base_context(req);
    let markup = error_page(&ctx, 404, "Nothing here", "That page doesn’t exist. Maybe search for it instead?");
    html_page(req, StatusCode::NOT_FOUND, &ctx, markup, &[])
}

fn text(req: &Req, status: StatusCode, body: &'static str, extra: &[(&str, String)]) -> Response<Body> {
    send(&req.headers, status, body, "text/plain; charset=utf-8", extra)
}

fn simple_page(req: &Req, view: fn(&Ctx) -> crate::util::html::Html) -> Response<Body> {
    let ctx = base_context(req);
    let markup = view(&ctx);
    html_page(req, StatusCode::OK, &ctx, markup, &[])
}

const POST_ROUTES: &[&str] = &["/search", "/settings", "/settings/import", "/settings/clear", "/settings/network", "/settings/network/test"];

fn static_file(req: &Req, rel: &str) -> Response<Body> {
    match get_static(rel) {
        Some(file) => serve_static(&req.headers, &file),
        None => not_found(req),
    }
}

async fn route(req: Req) -> Result<Response<Body>, StatusCode> {
    let path = req.path.clone();
    if ![Method::GET, Method::HEAD, Method::POST].contains(&req.method) {
        return Ok(text(&req, StatusCode::METHOD_NOT_ALLOWED, "Method not allowed", &[("Allow", "GET, HEAD, POST".into())]));
    }
    if req.method == Method::POST && !POST_ROUTES.contains(&path.as_str()) {
        return Ok(text(&req, StatusCode::METHOD_NOT_ALLOWED, "Method not allowed", &[]));
    }
    if let Some(rel) = path.strip_prefix("/static/") {
        return Ok(static_file(&req, rel));
    }
    if let Some(host) = path.strip_prefix("/fav/") {
        let host = host.to_string();
        return Ok(handle_favicon(&host, signals(&req)).await);
    }
    if path.starts_with("/settings/") && POST_ROUTES.contains(&path.as_str()) {
        return if req.method == Method::POST { handle_settings(req).await } else { Ok(redirect("/settings", StatusCode::FOUND)) };
    }
    match path.as_str() {
        "/" if req.query.get("q").is_some_and(|q| !q.is_empty()) => handle_search(req).await,
        "/" => Ok(simple_page(&req, home_page)),
        "/search" | "/html" => handle_search(req).await,
        "/ac" => Ok(handle_suggest(req).await),
        "/img" => {
            let net = signals(&req);
            Ok(handle_image_proxy(&req.query, net).await)
        }
        "/settings" => handle_settings(req).await,
        "/privacy" => Ok(simple_page(&req, privacy_page)),
        "/bangs" => Ok(simple_page(&req, bangs_page)),
        "/opensearch.xml" => Ok(handle_opensearch(&req)),
        "/robots.txt" => Ok(text(&req, StatusCode::OK, ROBOTS, &[("Cache-Control", "public, max-age=86400".into())])),
        "/favicon.ico" => Ok(static_file(&req, "img/favicon.ico")),
        "/site.webmanifest" => Ok(static_file(&req, "site.webmanifest")),
        "/healthz" => Ok(text(&req, StatusCode::OK, "ok", &[("X-Cut-Search", "1".into())])),
        _ => Ok(not_found(&req)),
    }
}

async fn handle(ConnectInfo(remote): ConnectInfo<SocketAddr>, request: Request) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let query = Form::parse(parts.uri.query().unwrap_or("").as_bytes());
    let req =
        Req { method: parts.method, path: parts.uri.path().to_string(), query, headers: parts.headers, remote: Some(remote), body: Mutex::new(Some(body)) };
    let secure = req.secure();
    // Kept for the error page, which needs the visitor's settings.
    let headers = req.headers.clone();
    let mut response = match route(req).await {
        Ok(response) => response,
        Err(status) => {
            // Never log request details — only what broke.
            eprintln!("[cut] {status}");
            let fallback = Req { method: Method::GET, path: String::new(), query: Form::default(), headers, remote: Some(remote), body: Mutex::new(None) };
            let status = if status == StatusCode::PAYLOAD_TOO_LARGE { status } else { StatusCode::INTERNAL_SERVER_ERROR };
            let ctx = base_context(&fallback);
            let markup = error_page(&ctx, status.as_u16(), "Something went wrong", "Cut hit an unexpected error. Nothing about your search was stored.");
            html_page(&fallback, status, &ctx, markup, &[])
        }
    };
    security_headers(response.headers_mut(), secure);
    response
}

pub fn router() -> Router {
    Router::new().fallback(handle)
}

/// Dangerous-site lists are on by default; fetch them shortly after start-up.
pub fn warm_up() {
    LazyLock::force(&crate::respond::ASSET_VERSION);
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        ensure_threat_lists();
    });
    start_limiter_cleanup();
}
