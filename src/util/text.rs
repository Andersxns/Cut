//! Text helpers: entity decoding, truncation, tokens, highlighting and the
//! number and date formats shown on pages.

use std::collections::HashSet;
use std::sync::LazyLock;

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;

use super::html::{Html, escape_html};

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}

re!(ENTITY, r"(?i)&(#x[0-9a-f]+|#\d+|[a-z][a-z0-9]*);");
re!(TAG, r"<[^>]*>");
re!(SPACE, r"\s+");
re!(WORD, r"[\p{L}\p{N}]+");
re!(TRAIL_PUNCT, r"[\s,.;:–-]+$");
re!(SIZE, r"(?i)([\d.]+)\s*([kmgtp]?)i?b");

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "laquo" => "«",
        "raquo" => "»",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "middot" => "·",
        "bull" => "•",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "times" => "×",
        "divide" => "÷",
        "eacute" => "é",
        "egrave" => "è",
        "aacute" => "á",
        "agrave" => "à",
        "oacute" => "ó",
        "uacute" => "ú",
        "iacute" => "í",
        "ntilde" => "ñ",
        "ouml" => "ö",
        "uuml" => "ü",
        "auml" => "ä",
        "szlig" => "ß",
        "ccedil" => "ç",
        "euro" => "€",
        "pound" => "£",
        _ => return None,
    })
}

pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    ENTITY
        .replace_all(text, |caps: &regex::Captures| {
            let entity = &caps[1];
            if let Some(num) = entity.strip_prefix('#') {
                let code = if let Some(hex) = num.strip_prefix(['x', 'X']) { u32::from_str_radix(hex, 16).ok() } else { num.parse::<u32>().ok() };
                return match code.filter(|c| *c > 0).and_then(char::from_u32) {
                    Some(c) => c.to_string(),
                    None => caps[0].to_string(),
                };
            }
            named_entity(&entity.to_lowercase()).map(str::to_string).unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned()
}

pub fn strip_tags(markup: &str) -> String {
    decode_entities(&TAG.replace_all(markup, ""))
}

pub fn squash(text: &str) -> String {
    SPACE.replace_all(text, " ").trim().to_string()
}

pub fn truncate(text: &str, max: usize) -> String {
    let s = squash(text);
    if s.chars().count() <= max {
        return s;
    }
    let cut: String = s.chars().take(max - 1).collect();
    let space = cut.rfind(' ').map(|i| cut[..i].chars().count());
    let kept = match space {
        Some(n) if n as f64 > max as f64 * 0.6 => cut.chars().take(n).collect::<String>(),
        _ => cut,
    };
    format!("{}…", TRAIL_PUNCT.replace(&kept, ""))
}

/// Lower-cased word tokens, Unicode aware.
pub fn tokenize(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    WORD.find_iter(&lower).map(|m| m.as_str().to_string()).collect()
}

const STOPWORDS: &[&str] = &["a", "an", "the", "of", "and", "or", "in", "on", "to", "for", "is", "at", "by", "with", "from"];

fn unique(list: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    list.into_iter().filter(|t| seen.insert(t.clone())).collect()
}

pub fn significant_tokens(text: &str) -> Vec<String> {
    let tokens = tokenize(text);
    let meaningful: Vec<String> = tokens.iter().filter(|t| !STOPWORDS.contains(&t.as_str())).cloned().collect();
    unique(if meaningful.is_empty() { tokens } else { meaningful })
}

// Words that say little about what a search is about: question words and
// the like, on top of the stopwords.
const WEAK_WORDS: &[&str] = &[
    "how", "what", "why", "when", "where", "who", "which", "whats", "does", "did", "can", "are", "was", "were", "has", "have", "had", "you", "your", "its",
    "this", "that", "these", "those", "there", "their", "they", "not", "should", "would", "could", "will", "best", "top", "get", "make", "about", "into",
    "than", "then", "vs", "versus",
];

/// The words a result should mention to be about a search: significant ones
/// of three letters or more, without question words. "how does overtime
/// work in valorant" → overtime, work, valorant.
pub fn relevance_terms(text: &str) -> Vec<String> {
    let terms: Vec<String> = significant_tokens(text).into_iter().filter(|t| t.chars().count() >= 3).collect();
    let strong: Vec<String> = terms.iter().filter(|t| !WEAK_WORDS.contains(&t.as_str())).cloned().collect();
    if strong.is_empty() { terms } else { strong }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
}

/// Whether `haystack` (lower-cased) mentions `term` at the start of a word.
fn mentions(haystack: &str, term: &str) -> bool {
    haystack.match_indices(term).any(|(at, _)| !haystack[..at].chars().next_back().is_some_and(is_word_char))
}

/// The terms a piece of text mentions, each matched at the start of a word
/// ("league" in "leagues", not "art" in "start").
pub fn mentioned_terms(text: &str, terms: &[String]) -> Vec<String> {
    let haystack = text.to_lowercase();
    terms.iter().filter(|t| mentions(&haystack, t)).cloned().collect()
}

/// Escapes `text`, wrapping query terms (at the start of words) in `<b>`.
pub fn highlight(text: &str, terms: &[String]) -> Html {
    // Each term once, longest first, so "rust" wins over "ru".
    let mut seen = HashSet::new();
    let mut words: Vec<&String> = terms.iter().filter(|t| t.chars().count() > 1 && seen.insert(t.as_str())).collect();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    if words.is_empty() || text.is_empty() {
        return Html::raw(escape_html(text));
    }
    let alternatives = words.iter().map(|w| fancy_regex::escape(w)).collect::<Vec<_>>().join("|");
    let Ok(pattern) = fancy_regex::Regex::new(&format!(r"(?i)(?<![\p{{L}}\p{{N}}])({alternatives})")) else {
        return Html::raw(escape_html(text));
    };
    let mut out = String::new();
    let mut last = 0;
    for found in pattern.find_iter(text).flatten() {
        out.push_str(&escape_html(&text[last..found.start()]));
        out.push_str("<b>");
        out.push_str(&escape_html(found.as_str()));
        out.push_str("</b>");
        last = found.end();
    }
    out.push_str(&escape_html(&text[last..]));
    Html::raw(out)
}

const SIZE_UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];

pub fn format_bytes(bytes: f64) -> String {
    if !bytes.is_finite() || bytes <= 0.0 {
        return String::new();
    }
    let exp = ((bytes.ln() / 1024f64.ln()).floor() as usize).min(SIZE_UNITS.len() - 1);
    let value = bytes / 1024f64.powi(exp as i32);
    if value >= 100.0 || exp == 0 { format!("{} {}", value.round(), SIZE_UNITS[exp]) } else { format!("{:.1} {}", value, SIZE_UNITS[exp]) }
}

/// Parses sizes like "389.7 MiB", "1.2 GB", "700MB".
pub fn parse_size(text: &str) -> f64 {
    let text = text.replacen(',', ".", 1);
    let Some(m) = SIZE.captures(&text) else { return 0.0 };
    let factor = match m[2].to_lowercase().as_str() {
        "k" => 1024f64,
        "m" => 1024f64.powi(2),
        "g" => 1024f64.powi(3),
        "t" => 1024f64.powi(4),
        "p" => 1024f64.powi(5),
        _ => 1.0,
    };
    let value = parse_float_prefix(&m[1]);
    if value.is_nan() { 0.0 } else { (value * factor).round() }
}

/// Like JavaScript's `parseFloat`: the longest numeric prefix, or NaN.
pub fn parse_float_prefix(text: &str) -> f64 {
    let text = text.trim_start();
    let mut end = 0;
    let mut seen_dot = false;
    let mut seen_digit = false;
    let mut seen_exp = false;
    let bytes = text.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        i += 1;
    }
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            seen_digit = true;
            end = i + 1;
        } else if b == b'.' && !seen_dot && !seen_exp {
            seen_dot = true;
            if seen_digit {
                end = i + 1;
            }
        } else if (b == b'e' || b == b'E') && seen_digit && !seen_exp {
            seen_exp = true;
            if i + 1 < bytes.len() && (bytes[i + 1] == b'-' || bytes[i + 1] == b'+') {
                i += 1;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !seen_digit {
        return f64::NAN;
    }
    text[..end].trim_end_matches(['e', 'E', '+', '-']).parse().unwrap_or(f64::NAN)
}

/// Groups digits with commas: 1234567.5 → "1,234,567.5". At most
/// `max_fraction` digits after the point (trailing zeros dropped), at least
/// `min_fraction`.
pub fn format_locale(n: f64, min_fraction: usize, max_fraction: usize) -> String {
    if !n.is_finite() {
        return String::new();
    }
    let fixed = format!("{:.*}", max_fraction, n.abs());
    let (int_part, frac_part) = match fixed.split_once('.') {
        Some((i, f)) => (i.to_string(), f.to_string()),
        None => (fixed.clone(), String::new()),
    };
    let mut frac = frac_part.trim_end_matches('0').to_string();
    while frac.len() < min_fraction {
        frac.push('0');
    }
    let mut grouped = String::new();
    for (i, c) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let negative = n < 0.0 && (grouped.chars().any(|c| c != '0' && c != ',') || frac.chars().any(|c| c != '0'));
    let sign = if negative { "-" } else { "" };
    if frac.is_empty() { format!("{sign}{grouped}") } else { format!("{sign}{grouped}.{frac}") }
}

/// `Intl.NumberFormat('en-US')`: grouped, up to three fraction digits.
pub fn format_number(n: f64) -> String {
    format_locale(n, 0, 3)
}

/// "1.2K", "3.4M", "5B".
pub fn format_compact(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    let units = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")];
    let abs = n.abs();
    for (i, (size, suffix)) in units.iter().enumerate() {
        if abs >= *size {
            let value = (n / size * 10.0).round() / 10.0;
            // 999,950 rounds up to 1000K: show it as 1M instead.
            if value.abs() >= 1000.0 && i > 0 {
                let (bigger, bigger_suffix) = units[i - 1];
                return format!("{}{}", format_locale((n / bigger * 10.0).round() / 10.0, 0, 1), bigger_suffix);
            }
            return format!("{}{}", format_locale(value, 0, 1), suffix);
        }
    }
    format_locale(n.round(), 0, 0)
}

pub fn time_ago(timestamp: i64, now: i64) -> String {
    if timestamp <= 0 {
        return String::new();
    }
    let seconds = ((now - timestamp) as f64 / 1000.0).round() as i64;
    if seconds < 60 {
        return "just now".into();
    }
    let units: [(&str, i64); 6] =
        [("year", 365 * 24 * 3600), ("month", 30 * 24 * 3600), ("week", 7 * 24 * 3600), ("day", 24 * 3600), ("hour", 3600), ("minute", 60)];
    for (unit, size) in units {
        let n = seconds / size;
        if n >= 1 {
            return format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
        }
    }
    "just now".into()
}

pub fn datetime(ms: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_millis_opt(ms).single()
}

/// "Oct 1, 2026", in UTC.
pub fn format_date(timestamp: i64) -> String {
    if timestamp <= 0 {
        return String::new();
    }
    datetime(timestamp).map(|d| d.format("%b %-d, %Y").to_string()).unwrap_or_default()
}

/// `Date.prototype.toISOString`.
pub fn iso_string(ms: i64) -> String {
    datetime(ms).map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()).unwrap_or_default()
}

/// A JSON number (seconds or milliseconds) as milliseconds.
pub fn timestamp_from_number(value: f64) -> i64 {
    if !value.is_finite() || value == 0.0 {
        return 0;
    }
    if value < 1e12 { (value * 1000.0) as i64 } else { value as i64 }
}

/// `Date.parse` for the formats engines send; 0 when unreadable.
pub fn timestamp_from_text(value: &str) -> i64 {
    let v = value.trim();
    if v.is_empty() {
        return 0;
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(v) {
        return d.timestamp_millis();
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(v) {
        return d.timestamp_millis();
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S %z"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(v, format) {
            return d.and_utc().timestamp_millis();
        }
        if let Ok(d) = DateTime::parse_from_str(v, format) {
            return d.timestamp_millis();
        }
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%d %H:%M:%S%z", "%a, %d %b %Y %H:%M:%S %Z"] {
        if let Ok(d) = DateTime::parse_from_str(v, format) {
            return d.timestamp_millis();
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(v, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
    }
    // RSS dates sometimes name the zone ("GMT", "UTC") where RFC 2822 wants an offset.
    for zone in [" GMT", " UTC", " Z"] {
        if let Some(stripped) = v.strip_suffix(zone)
            && let Ok(d) = NaiveDateTime::parse_from_str(stripped, "%a, %d %b %Y %H:%M:%S")
        {
            return d.and_utc().timestamp_millis();
        }
    }
    if let Ok(n) = v.parse::<f64>() {
        return timestamp_from_number(n);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(format_number(1234567.0), "1,234,567");
        assert_eq!(format_locale(0.3, 0, 10), "0.3");
        assert_eq!(format_locale(-1234.5, 2, 2), "-1,234.50");
        assert_eq!(format_compact(1234.0), "1.2K");
        assert_eq!(format_compact(999_950.0), "1M");
        assert_eq!(format_compact(15.0), "15");
        assert_eq!(parse_float_prefix("12.5abc"), 12.5);
        assert!(parse_float_prefix("abc").is_nan());
    }

    #[test]
    fn dates() {
        assert_eq!(timestamp_from_text("Thu, 01 Oct 2026 08:15:00 GMT"), 1790842500000);
        assert_eq!(timestamp_from_text("2026-10-01T08:15:00Z"), 1790842500000);
        assert_eq!(format_date(1790842500000), "Oct 1, 2026");
        assert_eq!(truncate("one two three four five", 12), "one two thr…");
        assert_eq!(truncate("alpha beta gamma delta", 14), "alpha beta…");
    }
}
