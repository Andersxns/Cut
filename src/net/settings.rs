//! How Cut's server reaches search engines: directly, through a proxy, or over
//! Tor, plus DNS-over-HTTPS and the identity it presents. These settings are
//! for the whole server, so they live in data/network.json and can only be
//! changed from the computer running Cut (or with CUT_ADMIN_TOKEN).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use url::Url;

use crate::config::{CONFIG, env};
use crate::util::url::decode_component;

pub struct Choice {
    pub id: &'static str,
    pub name: &'static str,
    pub value: &'static str,
}

pub const USER_AGENTS: &[Choice] = &[
    Choice { id: "firefox", name: "Firefox on Windows", value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:143.0) Gecko/20100101 Firefox/143.0" },
    Choice {
        id: "chrome",
        name: "Chrome on Windows",
        value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
    },
    Choice {
        id: "safari",
        name: "Safari on macOS",
        value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.6 Safari/605.1.15",
    },
    Choice { id: "tor", name: "Tor Browser", value: "Mozilla/5.0 (Windows NT 10.0; rv:128.0) Gecko/20100101 Firefox/128.0" },
    Choice { id: "custom", name: "Custom", value: "" },
];

pub const DOH_PROVIDERS: &[Choice] = &[
    Choice { id: "cloudflare", name: "Cloudflare", value: "https://1.1.1.1/dns-query" },
    Choice { id: "quad9", name: "Quad9", value: "https://9.9.9.9/dns-query" },
    Choice { id: "mullvad", name: "Mullvad", value: "https://dns.mullvad.net/dns-query" },
    Choice { id: "adguard", name: "AdGuard", value: "https://dns.adguard-dns.com/dns-query" },
    Choice { id: "nextdns", name: "NextDNS", value: "https://dns.nextdns.io/dns-query" },
    Choice { id: "google", name: "Google", value: "https://8.8.8.8/dns-query" },
    Choice { id: "custom", name: "Custom", value: "" },
];

fn choice<'a>(list: &'a [Choice], id: &str) -> Option<&'a Choice> {
    list.iter().find(|c| c.id == id)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkSettings {
    /// direct | system | manual | tor
    pub mode: String,
    /// http | https | socks4 | socks5
    pub proxy_type: String,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub proxy_user: String,
    pub proxy_pass: String,
    pub remote_dns: bool,
    pub tor_host: String,
    pub tor_port: u16,
    /// search | session | none
    pub isolation: String,
    pub bypass: String,
    /// off | fallback | strict
    pub doh: String,
    pub doh_provider: String,
    pub doh_url: String,
    pub user_agent: String,
    pub custom_user_agent: String,
    /// auto | 3 | 5 | 8 | 12 | 20
    pub timeout: String,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        NetworkSettings {
            mode: "direct".into(),
            proxy_type: "socks5".into(),
            proxy_host: String::new(),
            proxy_port: 1080,
            proxy_user: String::new(),
            proxy_pass: String::new(),
            remote_dns: true,
            tor_host: "127.0.0.1".into(),
            tor_port: 9050,
            isolation: "search".into(),
            bypass: "localhost, 127.0.0.1, ::1".into(),
            doh: "off".into(),
            doh_provider: "cloudflare".into(),
            doh_url: String::new(),
            user_agent: "firefox".into(),
            custom_user_agent: String::new(),
            timeout: "auto".into(),
        }
    }
}

const MODES: &[&str] = &["direct", "system", "manual", "tor"];
const PROXY_TYPES: &[&str] = &["http", "https", "socks4", "socks5"];
const ISOLATIONS: &[&str] = &["search", "session", "none"];
const DOH_MODES: &[&str] = &["off", "fallback", "strict"];
const TIMEOUTS: &[&str] = &["auto", "3", "5", "8", "12", "20"];

/// Raw values to validate: a submitted form, a saved file or the environment.
pub type Input = HashMap<String, String>;

pub fn valid_host(value: &str) -> bool {
    if value.parse::<IpAddr>().is_ok() {
        return true;
    }
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn printable(value: &str, max: usize) -> bool {
    value.chars().count() <= max && value.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

fn https_url(value: &str) -> Option<String> {
    Url::parse(value).ok().filter(|u| u.scheme() == "https").map(|u| u.to_string())
}

fn is_truthy(value: &str) -> bool {
    matches!(value, "1" | "on" | "true")
}

/// Validates raw values on top of `base`. Returns the settings and any errors.
pub fn validate_network(input: &Input, base: &NetworkSettings, full_form: bool) -> (NetworkSettings, Vec<String>) {
    let mut out = base.clone();
    let mut errors = Vec::new();
    let enums: [(&str, &[&str], &mut String); 7] = [
        ("mode", MODES, &mut out.mode),
        ("proxyType", PROXY_TYPES, &mut out.proxy_type),
        ("isolation", ISOLATIONS, &mut out.isolation),
        ("doh", DOH_MODES, &mut out.doh),
        ("dohProvider", &["cloudflare", "quad9", "mullvad", "adguard", "nextdns", "google", "custom"], &mut out.doh_provider),
        ("userAgent", &["firefox", "chrome", "safari", "tor", "custom"], &mut out.user_agent),
        ("timeout", TIMEOUTS, &mut out.timeout),
    ];
    for (key, allowed, slot) in enums {
        if let Some(value) = input.get(key) {
            if allowed.contains(&value.as_str()) {
                *slot = value.clone();
            } else {
                errors.push(format!("Unknown value for {key}."));
            }
        }
    }
    for (key, slot) in [("proxyHost", &mut out.proxy_host), ("torHost", &mut out.tor_host)] {
        if let Some(value) = input.get(key) {
            let trimmed = value.trim().trim_start_matches('[').trim_end_matches(']').to_string();
            if trimmed.is_empty() || valid_host(&trimmed) {
                *slot = trimmed;
            } else {
                errors.push(format!("“{trimmed}” isn’t a valid host name or IP address."));
            }
        }
    }
    for (key, slot) in [("proxyPort", &mut out.proxy_port), ("torPort", &mut out.tor_port)] {
        if let Some(value) = input.get(key).filter(|v| !v.is_empty()) {
            match value.trim().parse::<u32>() {
                Ok(n) if n > 0 && n < 65536 => *slot = n as u16,
                _ => errors.push("Ports must be between 1 and 65535.".into()),
            }
        }
    }
    for (key, max, slot) in [
        ("proxyUser", 255, &mut out.proxy_user),
        ("proxyPass", 255, &mut out.proxy_pass),
        ("customUserAgent", 400, &mut out.custom_user_agent),
        ("bypass", 600, &mut out.bypass),
    ] {
        if let Some(value) = input.get(key) {
            if printable(value, max) {
                *slot = value.trim().to_string();
            } else {
                errors.push(
                    match key {
                        "customUserAgent" => "The user agent must be plain text.",
                        "bypass" => "The “No proxy for” list must be plain text.",
                        _ => "Proxy credentials must be plain text.",
                    }
                    .into(),
                );
            }
        }
    }
    match input.get("remoteDns") {
        Some(v) => out.remote_dns = is_truthy(v),
        None if full_form => out.remote_dns = false,
        None => {}
    }
    if let Some(url) = input.get("dohUrl") {
        if url.is_empty() {
            out.doh_url = String::new();
        } else if let Some(valid) = https_url(url) {
            out.doh_url = valid;
        } else {
            errors.push("The DNS-over-HTTPS address must start with https://.".into());
        }
    }
    if out.mode == "manual" && out.proxy_host.is_empty() {
        errors.push("Enter the proxy’s host name or IP address.".into());
    }
    if out.doh != "off" && out.doh_provider == "custom" && out.doh_url.is_empty() {
        errors.push("Enter a DNS-over-HTTPS address, or pick a provider.".into());
    }
    if out.user_agent == "custom" && out.custom_user_agent.is_empty() {
        errors.push("Enter a custom user agent, or pick a preset.".into());
    }
    (out, errors)
}

/// CUT_NETWORK_FIXED=1: the connection comes from the environment alone and
/// can't be changed from the settings page. Cut Browser's Tor windows run
/// their own Cut Search this way, so their searches always go through Tor.
pub static NETWORK_FIXED: LazyLock<bool> =
    LazyLock::new(|| matches!(env("CUT_NETWORK_FIXED").unwrap_or_default().to_lowercase().as_str(), "1" | "true" | "yes"));

/// Seeds from environment variables, e.g. CUT_PROXY=socks5h://127.0.0.1:9050
/// or CUT_TOR=1 (Tor on 127.0.0.1:9050) or CUT_TOR=127.0.0.1:9150.
pub fn from_environment(get: impl Fn(&str) -> Option<String>) -> Input {
    let mut seed = Input::new();
    let mut set = |k: &str, v: String| {
        seed.insert(k.to_string(), v);
    };
    if let Some(proxy) = get("CUT_PROXY").filter(|p| !p.is_empty()) {
        match Url::parse(&proxy) {
            Ok(url) => {
                let kind = match url.scheme() {
                    "http" => Some("http"),
                    "https" => Some("https"),
                    "socks4" | "socks4a" => Some("socks4"),
                    "socks5" | "socks5h" | "socks" => Some("socks5"),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let default_port = match kind {
                        "http" => 8080,
                        "https" => 443,
                        _ => 1080,
                    };
                    set("mode", "manual".into());
                    set("proxyType", kind.into());
                    set("proxyHost", url.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']').into());
                    set("proxyPort", url.port().unwrap_or(default_port).to_string());
                    set("proxyUser", decode_component(url.username()).unwrap_or_default());
                    set("proxyPass", decode_component(url.password().unwrap_or("")).unwrap_or_default());
                    set("remoteDns", (url.scheme() != "socks5" && url.scheme() != "socks4").to_string());
                }
            }
            Err(_) => eprintln!("[cut] Ignoring CUT_PROXY: not a valid proxy URL"),
        }
    }
    let tor = get("CUT_TOR").unwrap_or_default().trim().to_string();
    let lower = tor.to_lowercase();
    if matches!(lower.as_str(), "1" | "true" | "yes") {
        set("mode", "tor".into());
    } else if let Some((host, port)) = tor_address(&tor) {
        set("mode", "tor".into());
        set("torHost", host);
        set("torPort", port.to_string());
    } else if !tor.is_empty() && !matches!(lower.as_str(), "0" | "false" | "no") {
        eprintln!("[cut] Ignoring CUT_TOR: use 1, or the address of Tor’s SOCKS port (host:port)");
    }
    if let Some(agent) = get("CUT_USER_AGENT").filter(|a| !a.is_empty() && printable(a, 400)) {
        set("userAgent", "custom".into());
        set("customUserAgent", agent);
    }
    if let Some(doh) = get("CUT_DOH").filter(|d| !d.is_empty()) {
        let provider = doh.to_lowercase();
        if provider == "off" {
            set("doh", "off".into());
        } else if choice(DOH_PROVIDERS, &provider).is_some_and(|c| c.id != "custom") {
            set("doh", "fallback".into());
            set("dohProvider", provider);
        } else if let Some(url) = https_url(&doh) {
            set("doh", "fallback".into());
            set("dohProvider", "custom".into());
            set("dohUrl", url);
        }
    }
    seed
}

/// "host:port" or "[v6]:port".
fn tor_address(value: &str) -> Option<(String, u16)> {
    let (host, port) = value.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u32 = port.parse().ok()?;
    (valid_host(host) && port > 0 && port < 65536).then(|| (host.to_string(), port as u16))
}

fn settings_file() -> PathBuf {
    CONFIG.data_dir.join("network.json")
}

/// Reads stored values as raw strings, so they pass the same validation as a form.
fn stored_input() -> Input {
    let mut input = Input::new();
    if *NETWORK_FIXED {
        return input;
    }
    let file = settings_file();
    match std::fs::read_to_string(&file) {
        Ok(text) => match serde_json::from_str::<HashMap<String, serde_json::Value>>(&text) {
            Ok(map) => {
                for (k, v) in map {
                    let s = match v {
                        serde_json::Value::String(s) => s,
                        serde_json::Value::Null => continue,
                        other => other.to_string(),
                    };
                    input.insert(k, s);
                }
            }
            Err(err) => eprintln!("[cut] Couldn't read {}: {err}", file.display()),
        },
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => eprintln!("[cut] Couldn't read {}: {err}", file.display()),
        Err(_) => {}
    }
    input
}

struct State {
    settings: Arc<NetworkSettings>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| RwLock::new(State { settings: Arc::new(load()) }));
static VERSION: AtomicU64 = AtomicU64::new(1);

fn load() -> NetworkSettings {
    let mut input = stored_input();
    let environment = from_environment(env);
    // A fixed Tor connection sends everything to Tor, local addresses included
    // (Tor refuses those), rather than letting some requests go around it.
    let fixed_tor = *NETWORK_FIXED && environment.get("mode").is_some_and(|m| m == "tor");
    input.extend(environment);
    if fixed_tor {
        input.insert("bypass".into(), String::new());
    }
    validate_network(&input, &NetworkSettings::default(), false).0
}

pub fn get_network_settings() -> Arc<NetworkSettings> {
    STATE.read().unwrap().settings.clone()
}

pub fn network_version() -> u64 {
    VERSION.load(Ordering::SeqCst)
}

/// Applies the settings at once, then saves them. Returns false when they
/// couldn't be written (e.g. a read-only disk), so they last until restart.
pub fn save_network_settings(next: NetworkSettings) -> bool {
    if *NETWORK_FIXED {
        return false;
    }
    let text = serde_json::to_string_pretty(&next).unwrap_or_default() + "\n";
    STATE.write().unwrap().settings = Arc::new(next);
    VERSION.fetch_add(1, Ordering::SeqCst);
    let file = settings_file();
    let result = (|| -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(&file, text.as_bytes())
    })();
    match result {
        Ok(()) => true,
        Err(err) => {
            eprintln!("[cut] Couldn't save {}: {err}", file.display());
            false
        }
    }
}

#[cfg(unix)]
fn write_private(file: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(file: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(file, bytes)
}

pub fn user_agent_string(s: &NetworkSettings) -> String {
    if s.user_agent == "custom" && !s.custom_user_agent.is_empty() {
        return s.custom_user_agent.clone();
    }
    choice(USER_AGENTS, &s.user_agent).filter(|c| !c.value.is_empty()).unwrap_or(&USER_AGENTS[0]).value.to_string()
}

pub fn doh_endpoint(s: &NetworkSettings) -> String {
    if s.doh_provider == "custom" { s.doh_url.clone() } else { choice(DOH_PROVIDERS, &s.doh_provider).map(|c| c.value.to_string()).unwrap_or_default() }
}

/// Engines get more time when traffic goes through Tor or a proxy.
pub fn timeout_factor(s: &NetworkSettings) -> Option<f64> {
    if s.timeout != "auto" {
        return None;
    }
    Some(match s.mode.as_str() {
        "tor" => 3.0,
        "direct" => 1.0,
        _ => 1.6,
    })
}

pub fn fixed_timeout(s: &NetworkSettings) -> Option<u64> {
    if s.timeout == "auto" { None } else { s.timeout.parse::<u64>().ok().map(|n| n * 1000) }
}

pub fn describe_network(s: &NetworkSettings) -> String {
    let dns = if s.doh == "off" {
        String::new()
    } else {
        format!(" · DNS over HTTPS ({})", choice(DOH_PROVIDERS, &s.doh_provider).filter(|c| c.id != "custom").map(|c| c.name).unwrap_or("custom"))
    };
    match s.mode.as_str() {
        "tor" => format!("Tor via {}:{}{dns}", s.tor_host, s.tor_port),
        "manual" => format!("{} proxy {}:{}{dns}", s.proxy_type.to_uppercase(), s.proxy_host, s.proxy_port),
        "system" => format!("System proxy settings{dns}"),
        _ => format!("Direct connection{dns}"),
    }
}

/// What `can_manage_network` needs to know about a request.
pub struct RequestOrigin<'a> {
    pub remote: Option<SocketAddr>,
    pub host_header: &'a str,
    pub proxied: bool,
}

/// Only the machine running Cut may change server-wide network settings,
/// unless the operator set CUT_ADMIN_TOKEN and the request carries it.
pub fn can_manage_network(req: &RequestOrigin, admin_token: Option<&str>) -> bool {
    if *NETWORK_FIXED {
        return false;
    }
    if let (Some(token), Some(given)) = (env("CUT_ADMIN_TOKEN").filter(|t| !t.is_empty()), admin_token)
        && token.len() == given.len()
        && bool::from(token.as_bytes().ct_eq(given.as_bytes()))
    {
        return true;
    }
    let loopback = req.remote.map(|a| a.ip()).is_some_and(|ip| match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
    });
    // A loopback connection with a foreign Host header is a DNS-rebinding page.
    let host = req.host_header.to_lowercase();
    let host = match host.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) && !port.is_empty() => h.to_string(),
        _ => host,
    };
    let local_host = ["localhost", "127.0.0.1", "[::1]", "::1"].contains(&host.as_str());
    loopback && !req.proxied && local_host
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(query: &str) -> (Input, bool) {
        let mut input = Input::new();
        for (k, v) in form_urlencoded::parse(query.as_bytes()) {
            input.insert(k.into_owned(), v.into_owned());
        }
        let full = input.get("_full").is_some_and(|v| v == "1");
        (input, full)
    }

    fn validate(query: &str) -> (NetworkSettings, Vec<String>) {
        let (input, full) = form(query);
        validate_network(&input, &NetworkSettings::default(), full)
    }

    #[test]
    fn connection_settings_are_validated() {
        let (ok, errors) = validate("mode=manual&proxyType=socks5&proxyHost=127.0.0.1&proxyPort=9050&_full=1&remoteDns=1");
        assert!(errors.is_empty());
        assert_eq!(ok.proxy_port, 9050);
        assert!(ok.remote_dns);
        assert!(!validate("mode=manual&proxyHost=").1.is_empty(), "manual mode needs a host");
        assert!(!validate("proxyPort=70000").1.is_empty());
        assert!(!validate("proxyHost=bad host!").1.is_empty());
        assert!(!validate("doh=strict&dohProvider=custom&dohUrl=http://insecure").1.is_empty());
        assert_eq!(validate("mode=warp-drive").0.mode, "direct");
    }

    fn env_of(pairs: &[(&str, &str)]) -> Input {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        from_environment(|k| map.get(k).cloned())
    }

    fn input(pairs: &[(&str, &str)]) -> Input {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn tor_and_proxies_from_the_environment() {
        assert_eq!(env_of(&[("CUT_TOR", "1")]), input(&[("mode", "tor")]));
        assert_eq!(env_of(&[("CUT_TOR", "127.0.0.1:9150")]), input(&[("mode", "tor"), ("torHost", "127.0.0.1"), ("torPort", "9150")]));
        assert_eq!(env_of(&[("CUT_TOR", "[::1]:39217")]), input(&[("mode", "tor"), ("torHost", "::1"), ("torPort", "39217")]));
        assert_eq!(env_of(&[("CUT_TOR", "no")]), Input::new());
        assert_eq!(env_of(&[("CUT_TOR", "127.0.0.1:99999")]), Input::new(), "an impossible port is ignored");
        let proxy = env_of(&[("CUT_PROXY", "socks5h://user:pa%20ss@10.0.0.2:1080")]);
        assert_eq!(proxy["proxyHost"], "10.0.0.2");
        assert_eq!(proxy["proxyPass"], "pa ss");
        assert_eq!(proxy["remoteDns"], "true");
        let (settings, errors) = validate_network(&proxy, &NetworkSettings::default(), false);
        assert!(errors.is_empty());
        assert!(settings.remote_dns);
    }
}
