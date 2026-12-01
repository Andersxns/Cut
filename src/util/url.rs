//! URL helpers: tracker stripping, de-duplication keys and display breadcrumbs.

use std::sync::LazyLock;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use regex::Regex;
use url::Url;

const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "utm_name",
    "utm_brand",
    "utm_social",
    "utm_social-type",
    "utm_reader",
    "utm_viz_id",
    "utm_pubreferrer",
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "msclkid",
    "yclid",
    "twclid",
    "ttclid",
    "mc_cid",
    "mc_eid",
    "_hsenc",
    "_hsmi",
    "__hsfp",
    "__hssc",
    "__hstc",
    "hsctatracking",
    "igshid",
    "igsh",
    "ref_src",
    "ref_url",
    "s_cid",
    "ocid",
    "cvid",
    "ncid",
    "_ga",
    "_gl",
    "oly_anon_id",
    "oly_enc_id",
    "rb_clickid",
    "vero_id",
    "vero_conv",
    "wickedid",
    "spm",
    "scm",
    "sr_share",
    "trk",
    "trkcampaign",
    "mkt_tok",
    "epik",
    "at_medium",
    "at_campaign",
    "at_custom1",
    "cmpid",
    "ito",
    "itm_source",
    "itm_medium",
    "itm_campaign",
    "mbid",
    "pd_rd_r",
    "pd_rd_w",
    "pd_rd_wg",
    "pf_rd_p",
    "pf_rd_r",
    "pk_campaign",
    "pk_kwd",
    "pk_source",
    "pk_medium",
    "mtm_campaign",
    "mtm_source",
    "mtm_medium",
    "mtm_keyword",
    "guccounter",
    "guce_referrer",
    "guce_referrer_sig",
    "soc_src",
    "soc_trk",
    "srsltid",
    "zanpid",
    "xtor",
];

static YOUTUBE_HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|\.)(youtube\.com|youtu\.be)$").unwrap());

/// Characters `encodeURIComponent` escapes.
pub const COMPONENT: &AsciiSet =
    &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');

/// JavaScript's `encodeURIComponent`.
pub fn encode_component(value: &str) -> String {
    utf8_percent_encode(value, COMPONENT).to_string()
}

/// JavaScript's `decodeURIComponent`, or None for malformed input.
pub fn decode_component(value: &str) -> Option<String> {
    percent_decode_str(value).decode_utf8().ok().map(|s| s.into_owned())
}

/// An http(s) URL, or None.
pub fn parse_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// The host as JavaScript's `URL.hostname` has it (IPv6 in brackets).
pub fn host_of(url: &Url) -> String {
    url.host_str().unwrap_or("").to_string()
}

/// The query's key/value pairs.
pub fn query_pairs(url: &Url) -> Vec<(String, String)> {
    url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

/// Replaces the query with `pairs` (form-encoded, as URLSearchParams writes
/// it); no pairs leaves no `?`.
pub fn set_query_pairs(url: &mut Url, pairs: &[(String, String)]) {
    if pairs.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
}

/// Removes known tracking parameters. YouTube's `si` share tracker is stripped too.
pub fn clean_url(value: &str) -> String {
    let Some(mut url) = parse_url(value) else { return value.to_string() };
    if url.query().is_none() {
        return value.to_string();
    }
    let host = host_of(&url);
    let pairs = query_pairs(&url);
    let kept: Vec<(String, String)> = pairs
        .iter()
        .filter(|(k, _)| {
            let lower = k.to_lowercase();
            let youtube_share = lower == "si" && YOUTUBE_HOST.is_match(&host);
            !(TRACKING_PARAMS.contains(&lower.as_str()) || lower.starts_with("utm_") || youtube_share)
        })
        .cloned()
        .collect();
    if kept.len() == pairs.len() {
        return value.to_string();
    }
    set_query_pairs(&mut url, &kept);
    url.to_string()
}

static KEY_HOST_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(www\d?|m|mobile)\.").unwrap());
static KEY_PATH_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/(index\.(html?|php))?$").unwrap());

/// Key used to merge the same page returned by different engines.
pub fn url_key(value: &str) -> String {
    let cleaned = clean_url(value);
    let Some(url) = parse_url(&cleaned) else { return value.to_string() };
    let host = KEY_HOST_PREFIX.replace(&host_of(&url), "").into_owned();
    let path = decode_component(url.path()).unwrap_or_else(|| url.path().to_string());
    let path = KEY_PATH_SUFFIX.replace(&path, "").into_owned();
    let mut params = query_pairs(&url);
    params.sort_by(|a, b| a.0.cmp(&b.0));
    let query = if params.is_empty() { String::new() } else { format!("?{}", params.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")) };
    format!("{host}{path}{query}").to_lowercase()
}

pub fn hostname(value: &str) -> String {
    parse_url(value).map(|u| host_of(&u).trim_start_matches("www.").to_string()).unwrap_or_default()
}

/// Breadcrumb for display: "example.com › docs › guide".
pub fn breadcrumb(value: &str) -> (String, Vec<String>) {
    let Some(url) = parse_url(value) else { return (value.to_string(), vec![]) };
    let path = decode_component(url.path()).unwrap_or_else(|| url.path().to_string());
    let parts = path
        .split('/')
        .filter(|p| !p.is_empty())
        .take(4)
        .map(|p| if p.chars().count() > 32 { format!("{}…", p.chars().take(30).collect::<String>()) } else { p.to_string() })
        .collect();
    (host_of(&url).trim_start_matches("www.").to_string(), parts)
}

/// A syntactically valid DNS host name with at least two labels.
pub fn is_hostname(value: &str) -> bool {
    if value.is_empty() || value.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = value.split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

static PRIVATE_V4: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(127\.|10\.|192\.168\.|169\.254\.|0\.)|^172\.(1[6-9]|2\d|3[01])\.").unwrap());
static PRIVATE_V6: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(::1?|fc|fd|fe80:)").unwrap());

/// Rejects obviously internal destinations for the image proxy.
pub fn is_public_host(host: &str) -> bool {
    let h = host.to_lowercase();
    let h = h.trim_start_matches('[').trim_end_matches(']');
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") || h.ends_with(".internal") {
        return false;
    }
    !(PRIVATE_V4.is_match(h) || PRIVATE_V6.is_match(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_parameters_are_stripped_and_urls_keyed() {
        assert_eq!(clean_url("https://ex.com/a?utm_source=x&id=7&fbclid=abc"), "https://ex.com/a?id=7");
        assert_eq!(clean_url("https://youtu.be/abc?si=tracker"), "https://youtu.be/abc");
        assert_eq!(clean_url("https://example.org/?si=keep"), "https://example.org/?si=keep");
        assert_eq!(url_key("https://www.kernel.org/"), url_key("http://kernel.org"));
        assert_eq!(url_key("https://ex.com/a?b=2&a=1"), url_key("https://ex.com/a?a=1&b=2&utm_medium=email"));
        assert_eq!(breadcrumb("https://www.github.com/torvalds/linux"), ("github.com".into(), vec!["torvalds".into(), "linux".into()]));
        assert!(!is_public_host("192.168.1.10"));
        assert!(!is_public_host("localhost"));
        assert!(is_public_host("tse1.mm.bing.net"));
        assert_eq!(encode_component("Ada Lovelace/é"), "Ada%20Lovelace%2F%C3%A9");
    }
}
