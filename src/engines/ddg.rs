//! What DuckDuckGo's web, image, news and video endpoints share.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use url::Url;

use crate::net::client::{Fetch, UpResult, Upstream, UpstreamError};
use crate::prefs::Region;
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;

pub fn ddg_safe(safe: &str) -> &'static str {
    match safe {
        "strict" => "1",
        "off" => "-2",
        _ => "-1",
    }
}

/// Unwraps DuckDuckGo's redirect links (//duckduckgo.com/l/?uddg=...).
pub fn unwrap_ddg_url(href: &str) -> String {
    if href.is_empty() {
        return String::new();
    }
    let url = if href.starts_with("//") { format!("https:{href}") } else { href.to_string() };
    let Ok(parsed) = Url::parse("https://duckduckgo.com").and_then(|base| base.join(&url)) else { return String::new() };
    if parsed.host_str().is_some_and(|h| h.ends_with("duckduckgo.com")) && parsed.path() == "/l/" {
        return parsed.query_pairs().find(|(k, _)| k == "uddg").map(|(_, v)| v.into_owned()).unwrap_or_default();
    }
    url
}

static AD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"duckduckgo\.com/y\.js|[?&]ad_domain=|[?&]ad_provider=").unwrap());
static CAPTCHA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)anomaly-modal|challenge-form|bots use DuckDuckGo too|g-recaptcha").unwrap());
static VQD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"vqd=["']?(\d-[\d-]+)["']?"#).unwrap());
static VQD_JSON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""vqd":"(\d-[\d-]+)""#).unwrap());

pub fn is_ddg_ad(url: &str) -> bool {
    AD.is_match(url)
}

pub fn looks_like_captcha(page: &str) -> bool {
    CAPTCHA.is_match(page)
}

// The JSON endpoints (images, news, videos) need a per-query "vqd" token
// that DuckDuckGo embeds in its regular search page.
static VQD_CACHE: LazyLock<TtlCache<String, String>> = LazyLock::new(|| TtlCache::new(1000, Duration::from_secs(20 * 60)));

pub async fn get_vqd(net: &Upstream, query: &str, region: &Region, timeout: u64) -> UpResult<String> {
    let key = cache_key(&["vqd", query, region.code]);
    VQD_CACHE
        .wrap(key, async {
            let params = Form::from_pairs(&[("q", query), ("ia", "web")]).encode();
            let page = net.text(&format!("https://duckduckgo.com/?{params}"), Fetch::get(timeout).lang(&region.accept_language)).await?;
            let found = VQD.captures(&page).or_else(|| VQD_JSON.captures(&page));
            match found {
                Some(m) => Ok(m[1].to_string()),
                None => Err(UpstreamError::new(if looks_like_captcha(&page) { "captcha" } else { "parse" }, "no vqd token")),
            }
        })
        .await
}

pub async fn ddg_json(net: &Upstream, endpoint: &str, params: &Form, region: &Region, timeout: u64) -> UpResult<serde_json::Value> {
    let url = format!("https://duckduckgo.com/{endpoint}?{}", params.encode());
    net.json(
        &url,
        Fetch::get(timeout)
            .lang(&region.accept_language)
            .header("Accept", "application/json, text/javascript, */*; q=0.01")
            .header("Referer", "https://duckduckgo.com/")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-origin"),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_and_ads() {
        assert_eq!(unwrap_ddg_url("//duckduckgo.com/l/?uddg=https%3A%2F%2Fkernel.org&rut=x"), "https://kernel.org");
        assert!(is_ddg_ad("https://duckduckgo.com/y.js?ad_domain=x"));
    }
}
