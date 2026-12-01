//! Server configuration from the environment.

use std::sync::LazyLock;
use std::time::Duration;

pub struct RateLimit {
    pub enabled: bool,
    pub search_per_minute: f64,
    pub suggest_per_minute: f64,
}

pub struct Config {
    pub port: u16,
    /// Bind to localhost by default. Set HOST=0.0.0.0 to expose Cut on your network.
    pub host: String,
    /// Signs image-proxy URLs so the proxy can't be abused as an open relay.
    /// A random secret per process is fine: links simply expire on restart.
    pub secret: Vec<u8>,
    /// Only honour X-Forwarded-* headers when running behind your own reverse proxy.
    pub trust_proxy: bool,
    /// Logs upstream engine failures (never queries or client addresses).
    pub debug: bool,
    /// Development mode: static files are re-read on every request.
    pub dev: bool,
    pub rate_limit: RateLimit,
    pub result_ttl: Duration,
    /// Cut Browser starts Cut Search with CUT_EMBEDDED=1 and waits for "CUT_READY <port>".
    pub embedded: bool,
    /// Cut Browser's process: Cut Search exits when it does.
    pub parent_pid: Option<u32>,
    /// Where data/network.json lives.
    pub data_dir: std::path::PathBuf,
}

pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn flag(name: &str, fallback: bool) -> bool {
    match env(name) {
        None => fallback,
        Some(v) => matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on"),
    }
}

fn number(name: &str) -> Option<f64> {
    env(name).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| *n > 0.0)
}

pub static CONFIG: LazyLock<Config> = LazyLock::new(|| Config {
    port: env("PORT").and_then(|p| p.parse().ok()).filter(|p| *p > 0).unwrap_or(8080),
    host: env("HOST").filter(|h| !h.is_empty()).unwrap_or_else(|| "127.0.0.1".into()),
    secret: env("CUT_SECRET").map(|s| s.into_bytes()).unwrap_or_else(|| rand::random::<[u8; 32]>().to_vec()),
    trust_proxy: flag("TRUST_PROXY", false),
    debug: flag("DEBUG", false),
    dev: std::env::args().any(|a| a == "--dev") || flag("CUT_DEV", false),
    rate_limit: RateLimit {
        enabled: flag("RATE_LIMIT", true),
        search_per_minute: number("RATE_LIMIT_SEARCH").unwrap_or(40.0),
        suggest_per_minute: number("RATE_LIMIT_SUGGEST").unwrap_or(300.0),
    },
    result_ttl: Duration::from_secs(10 * 60),
    embedded: flag("CUT_EMBEDDED", false),
    parent_pid: env("CUT_PARENT_PID").and_then(|p| p.parse().ok()).filter(|p| *p > 0),
    data_dir: env("CUT_DATA_DIR").filter(|d| !d.is_empty()).map(Into::into).unwrap_or_else(|| "data".into()),
});
