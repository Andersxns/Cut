//! Every request to an upstream engine goes through here. Cut talks to
//! engines on your behalf, so they only ever see the server — or its proxy or
//! Tor exit — never you.
//!
//! The HTTP client for each request is picked according to the server's
//! network settings. Tor gets one SOCKS "identity" per isolation key, which
//! makes Tor build a separate circuit for it.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Client, Method, Proxy, Response};
use url::Url;

use super::doh;
use super::settings::{NetworkSettings, doh_endpoint, fixed_timeout, get_network_settings, network_version, timeout_factor, user_agent_string};
use crate::config::CONFIG;
use crate::util::url::{encode_component, host_of};

/// Why an upstream request failed. `code` is shown to people as "Bing timed out".
#[derive(Clone, Debug)]
pub struct UpstreamError {
    pub code: &'static str,
    pub message: String,
    pub status: Option<u16>,
}

impl UpstreamError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        UpstreamError { code, message: message.into(), status: None }
    }
    pub fn with_status(code: &'static str, message: impl Into<String>, status: u16) -> Self {
        UpstreamError { code, message: message.into(), status: Some(status) }
    }
    pub fn parse(message: impl Into<String>) -> Self {
        Self::new("parse", message)
    }
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} — {}", self.code, self.message)
    }
}

impl std::error::Error for UpstreamError {}

pub type UpResult<T> = Result<T, UpstreamError>;

pub fn describe_error(code: &str) -> &'static str {
    match code {
        "timeout" => "timed out",
        "late" => "was too slow",
        "offtopic" => "returned unrelated results",
        "ratelimit" => "rate limited",
        "blocked" => "blocked the request",
        "captcha" => "asked for a CAPTCHA",
        "parse" => "returned an unexpected page",
        "network" => "unreachable",
        "proxy" => "couldn’t be reached through the proxy",
        "http" => "returned an error",
        "key" => "didn’t accept your API key",
        "quota" => "has no searches left on your plan",
        _ => "failed",
    }
}

pub fn to_upstream_error(err: &reqwest::Error) -> UpstreamError {
    if err.is_timeout() {
        return UpstreamError::new("timeout", "timed out");
    }
    let mut chain = String::new();
    let mut source: Option<&dyn std::error::Error> = Some(err);
    while let Some(e) = source {
        chain.push_str(&e.to_string());
        chain.push(' ');
        source = e.source();
    }
    let lower = chain.to_lowercase();
    if lower.contains("proxy") || lower.contains("socks") {
        return UpstreamError::new("proxy", chain.trim().to_string());
    }
    if lower.contains("timed out") {
        return UpstreamError::new("timeout", "timed out");
    }
    UpstreamError::new("network", chain.trim().to_string())
}

// ---------- Clients ----------

const MAX_ISOLATED: usize = 24;

struct Pool {
    version: u64,
    direct: Client,
    system: Option<Client>,
    proxy: Option<Client>,
    tor: VecDeque<(String, Client)>,
    session_key: String,
    session_started: Instant,
}

fn base_builder() -> reqwest::ClientBuilder {
    Client::builder().redirect(reqwest::redirect::Policy::limited(10)).connect_timeout(Duration::from_secs(30)).pool_idle_timeout(Duration::from_secs(20))
}

fn random_key() -> String {
    hex::encode(rand::random::<[u8; 8]>())
}

fn build(s: &NetworkSettings) -> Pool {
    let mut direct = base_builder().no_proxy();
    if s.doh != "off" {
        direct = direct.dns_resolver(doh::resolver(doh_endpoint(s), s.doh == "strict"));
    }
    let direct = direct.build().expect("HTTP client");
    let system = (s.mode == "system").then(|| base_builder().build().expect("HTTP client"));
    let proxy = (s.mode == "manual").then(|| manual_proxy(s)).flatten();
    Pool { version: network_version(), direct, system, proxy, tor: VecDeque::new(), session_key: random_key(), session_started: Instant::now() }
}

fn bracket(host: &str) -> String {
    if host.contains(':') { format!("[{host}]") } else { host.to_string() }
}

fn manual_proxy(s: &NetworkSettings) -> Option<Client> {
    let host = bracket(&s.proxy_host);
    let proxy = match s.proxy_type.as_str() {
        "http" | "https" => {
            let mut p = Proxy::all(format!("{}://{host}:{}", s.proxy_type, s.proxy_port)).ok()?;
            if !s.proxy_user.is_empty() {
                p = p.basic_auth(&s.proxy_user, &s.proxy_pass);
            }
            p
        }
        kind => {
            // With remote DNS the proxy resolves host names, so lookups never
            // leak outside the tunnel.
            let scheme = match (kind, s.remote_dns) {
                ("socks4", true) => "socks4a",
                ("socks4", false) => "socks4",
                (_, true) => "socks5h",
                (_, false) => "socks5",
            };
            let auth = if s.proxy_user.is_empty() && s.proxy_pass.is_empty() {
                String::new()
            } else {
                format!("{}:{}@", encode_component(&s.proxy_user), encode_component(&s.proxy_pass))
            };
            Proxy::all(format!("{scheme}://{auth}{host}:{}", s.proxy_port)).ok()?
        }
    };
    base_builder().proxy(proxy).build().ok()
}

/// A client whose connections go through Tor with SOCKS credentials of their
/// own: Tor isolates streams by credentials, so each key gets its own circuit.
fn tor_client(s: &NetworkSettings, key: &str) -> Client {
    let proxy = Proxy::all(format!("socks5h://cut-{key}:{key}@{}:{}", bracket(&s.tor_host), s.tor_port)).expect("Tor proxy");
    base_builder().proxy(proxy).build().expect("HTTP client")
}

static POOL: LazyLock<Mutex<Option<Pool>>> = LazyLock::new(|| Mutex::new(None));

fn bypassed(host: &str, list: &str) -> bool {
    let host = host.to_lowercase();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    list.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .map(|e| if let Some(rest) = e.strip_prefix("*.") { format!(".{rest}") } else { e })
        .any(|entry| match entry.strip_prefix('.') {
            Some(bare) => host.ends_with(&entry) || host == bare,
            None => host == entry,
        })
}

/// The client to use for `url`, given the request's isolation key.
pub fn client_for(url: &Url, isolation: Option<&str>) -> Client {
    let s = get_network_settings();
    let mut guard = POOL.lock().unwrap();
    if guard.as_ref().is_none_or(|p| p.version != network_version()) {
        *guard = Some(build(&s));
    }
    let pool = guard.as_mut().unwrap();
    if s.mode == "direct" || bypassed(&host_of(url), &s.bypass) {
        return pool.direct.clone();
    }
    match s.mode.as_str() {
        "system" => pool.system.clone().unwrap_or_else(|| pool.direct.clone()),
        "tor" => {
            if pool.session_started.elapsed() > Duration::from_secs(600) {
                pool.session_key = random_key();
                pool.session_started = Instant::now();
            }
            let key = match s.isolation.as_str() {
                "none" => "shared".to_string(),
                "session" => pool.session_key.clone(),
                _ => isolation.map(str::to_string).unwrap_or_else(|| pool.session_key.clone()),
            };
            if let Some(at) = pool.tor.iter().position(|(k, _)| *k == key) {
                let entry = pool.tor.remove(at).unwrap();
                let client = entry.1.clone();
                pool.tor.push_back(entry);
                return client;
            }
            let client = tor_client(&s, &key);
            pool.tor.push_back((key, client.clone()));
            while pool.tor.len() > MAX_ISOLATED {
                pool.tor.pop_front();
            }
            client
        }
        _ => pool.proxy.clone().unwrap_or_else(|| pool.direct.clone()),
    }
}

pub fn effective_timeout(ms: u64) -> Duration {
    let s = get_network_settings();
    Duration::from_millis(fixed_timeout(&s).unwrap_or_else(|| (ms as f64 * timeout_factor(&s).unwrap_or(1.0)).round() as u64))
}

// ---------- Requests ----------

/// The per-search context for upstream requests: a Tor isolation key (a
/// fresh circuit per search) and the visitor's privacy signals.
#[derive(Clone, Debug, Default)]
pub struct Upstream {
    pub isolation: Option<String>,
    pub gpc: bool,
    pub dnt: bool,
}

pub struct Fetch {
    pub method: Method,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout_ms: u64,
    pub lang: Option<String>,
}

impl Fetch {
    pub fn get(timeout_ms: u64) -> Self {
        Fetch { method: Method::GET, headers: vec![], body: None, timeout_ms, lang: None }
    }
    pub fn post(timeout_ms: u64, body: impl Into<String>) -> Self {
        Fetch { method: Method::POST, body: Some(body.into()), ..Fetch::get(timeout_ms) }
    }
    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }
    pub fn lang(mut self, lang: &str) -> Self {
        self.lang = Some(lang.to_string());
        self
    }
    pub fn json(self) -> Self {
        self.header("Accept", "application/json")
    }
}

const BASE_HEADERS: [(&str, &str); 3] =
    [("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"), ("Accept-Language", "en-US,en;q=0.7"), ("Upgrade-Insecure-Requests", "1")];

impl Upstream {
    /// A context with its own isolation key.
    pub fn isolated(gpc: bool, dnt: bool) -> Self {
        Upstream { isolation: Some(random_key()), gpc, dnt }
    }

    /// Low-level fetch through the configured network path (proxy, Tor, DoH).
    /// `headers` override the defaults by name.
    pub async fn fetch_raw(&self, url: &str, method: Method, headers: &[(String, String)], body: Option<String>, timeout: Duration) -> UpResult<Response> {
        let target = Url::parse(url).map_err(|_| UpstreamError::new("network", "invalid URL"))?;
        let client = client_for(&target, self.isolation.as_deref());
        let mut merged: Vec<(String, String)> = vec![("User-Agent".into(), user_agent_string(&get_network_settings()))];
        if self.gpc {
            merged.push(("Sec-GPC".into(), "1".into()));
        }
        if self.dnt {
            merged.push(("DNT".into(), "1".into()));
        }
        for (name, value) in headers {
            merged.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            merged.push((name.clone(), value.clone()));
        }
        let mut request = client.request(method, target).timeout(timeout);
        for (name, value) in merged {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        request.send().await.map_err(|e| to_upstream_error(&e))
    }

    /// A successful response, with the usual browser headers.
    pub async fn response(&self, url: &str, opts: Fetch) -> UpResult<Response> {
        let mut headers: Vec<(String, String)> = BASE_HEADERS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        if let Some(lang) = &opts.lang {
            headers.push(("Accept-Language".into(), lang.clone()));
        }
        headers.extend(opts.headers);
        let response = self.fetch_raw(url, opts.method, &headers, opts.body, effective_timeout(opts.timeout_ms)).await?;
        let status = response.status().as_u16();
        match status {
            429 => Err(UpstreamError::with_status("ratelimit", "rate limited", 429)),
            403 => Err(UpstreamError::with_status("blocked", "blocked", 403)),
            _ if !response.status().is_success() => Err(UpstreamError::with_status("http", format!("HTTP {status}"), status)),
            _ => Ok(response),
        }
    }

    pub async fn text(&self, url: &str, opts: Fetch) -> UpResult<String> {
        let response = self.response(url, opts).await?;
        response.text().await.map_err(|e| to_upstream_error(&e))
    }

    pub async fn json(&self, url: &str, opts: Fetch) -> UpResult<serde_json::Value> {
        let response = self.response(url, opts).await?;
        let bytes = response.bytes().await.map_err(|e| to_upstream_error(&e))?;
        serde_json::from_slice(&bytes).map_err(|_| UpstreamError::parse("invalid JSON"))
    }
}

pub fn debug_log(message: impl FnOnce() -> String) {
    if CONFIG.debug {
        eprintln!("{}", message());
    }
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum TestResult {
    Ok { ok: bool, tor: bool, ip: String, ms: u64 },
    Failed { ok: bool, error: String, ms: u64 },
}

/// Fetches Tor Project's check endpoint through the current settings and
/// reports the exit address. Used by the "Test connection" button.
pub async fn test_connection() -> TestResult {
    let started = Instant::now();
    let upstream = Upstream::default();
    let headers = vec![("Accept".to_string(), "application/json".to_string())];
    let ms = || started.elapsed().as_millis() as u64;
    // The check gets thirty seconds whatever the engine timeouts are.
    let outcome = async {
        let response = upstream.fetch_raw("https://check.torproject.org/api/ip", Method::GET, &headers, None, Duration::from_secs(30)).await?;
        response.json::<serde_json::Value>().await.map_err(|e| to_upstream_error(&e))
    }
    .await;
    match outcome {
        Ok(data) => TestResult::Ok { ok: true, tor: data["IsTor"].as_bool().unwrap_or(false), ip: data["IP"].as_str().unwrap_or("").to_string(), ms: ms() },
        Err(err) => TestResult::Failed { ok: false, error: err.message, ms: ms() },
    }
}
