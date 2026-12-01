//! User preferences. Stored in a single first-party cookie that holds only the
//! choices you changed — never an identifier — and is sent only to Cut. If
//! everything is at its default, no cookie is stored at all.

use std::sync::LazyLock;

use base64::Engine;
use url::Url;

use crate::util::form::Form;
use crate::util::url::{decode_component, encode_component};

pub struct Named {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
}

pub const THEMES: &[Named] = &[
    Named { id: "system", name: "System", desc: "Match your device" },
    Named { id: "light", name: "Light", desc: "Bright and clean" },
    Named { id: "dark", name: "Dark", desc: "Easy on the eyes" },
    Named { id: "midnight", name: "Midnight", desc: "True black for OLED" },
    Named { id: "terminal", name: "Terminal", desc: "Green phosphor, monospace" },
];

pub const SAFE_LEVELS: &[Named] = &[
    Named { id: "strict", name: "Strict", desc: "Filter explicit results" },
    Named { id: "moderate", name: "Moderate", desc: "Filter explicit images and videos" },
    Named { id: "off", name: "Off", desc: "Show everything" },
];

pub const TIME_RANGES: &[(&str, &str)] = &[("", "Any time"), ("d", "Past day"), ("w", "Past week"), ("m", "Past month"), ("y", "Past year")];

// [DuckDuckGo region code, label, Bing market]
const REGION_TABLE: &[(&str, &str, &str)] = &[
    ("wt-wt", "All regions", "en-US"),
    ("ar-es", "Argentina", "es-AR"),
    ("au-en", "Australia", "en-AU"),
    ("at-de", "Austria", "de-AT"),
    ("be-fr", "Belgium (fr)", "fr-BE"),
    ("be-nl", "Belgium (nl)", "nl-BE"),
    ("br-pt", "Brazil", "pt-BR"),
    ("ca-en", "Canada (en)", "en-CA"),
    ("ca-fr", "Canada (fr)", "fr-CA"),
    ("cl-es", "Chile", "es-CL"),
    ("cn-zh", "China", "zh-CN"),
    ("cz-cs", "Czech Republic", "cs-CZ"),
    ("dk-da", "Denmark", "da-DK"),
    ("fi-fi", "Finland", "fi-FI"),
    ("fr-fr", "France", "fr-FR"),
    ("de-de", "Germany", "de-DE"),
    ("gr-el", "Greece", "el-GR"),
    ("hk-tzh", "Hong Kong", "zh-HK"),
    ("in-en", "India", "en-IN"),
    ("id-id", "Indonesia", "id-ID"),
    ("ie-en", "Ireland", "en-IE"),
    ("il-he", "Israel", "he-IL"),
    ("it-it", "Italy", "it-IT"),
    ("jp-jp", "Japan", "ja-JP"),
    ("kr-kr", "Korea", "ko-KR"),
    ("mx-es", "Mexico", "es-MX"),
    ("nl-nl", "Netherlands", "nl-NL"),
    ("nz-en", "New Zealand", "en-NZ"),
    ("no-no", "Norway", "nb-NO"),
    ("ph-en", "Philippines", "en-PH"),
    ("pl-pl", "Poland", "pl-PL"),
    ("pt-pt", "Portugal", "pt-PT"),
    ("ro-ro", "Romania", "ro-RO"),
    ("ru-ru", "Russia", "ru-RU"),
    ("xa-ar", "Saudi Arabia", "ar-SA"),
    ("sg-en", "Singapore", "en-SG"),
    ("za-en", "South Africa", "en-ZA"),
    ("es-es", "Spain", "es-ES"),
    ("se-sv", "Sweden", "sv-SE"),
    ("ch-de", "Switzerland (de)", "de-CH"),
    ("ch-fr", "Switzerland (fr)", "fr-CH"),
    ("tw-tzh", "Taiwan", "zh-TW"),
    ("th-th", "Thailand", "th-TH"),
    ("tr-tr", "Turkey", "tr-TR"),
    ("ua-uk", "Ukraine", "uk-UA"),
    ("uk-en", "United Kingdom", "en-GB"),
    ("us-en", "United States", "en-US"),
    ("vn-vi", "Vietnam", "vi-VN"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub code: &'static str,
    pub name: &'static str,
    pub market: &'static str,
    pub lang: &'static str,
    pub country: &'static str,
    pub wiki: &'static str,
    pub accept_language: String,
}

pub static REGIONS: LazyLock<Vec<Region>> = LazyLock::new(|| {
    REGION_TABLE
        .iter()
        .map(|(code, name, market)| {
            let (lang, country) = market.split_once('-').unwrap();
            Region {
                code,
                name,
                market,
                lang,
                country,
                wiki: if lang == "nb" { "no" } else { lang },
                accept_language: if lang == "en" { format!("{market},en;q=0.8") } else { format!("{market},{lang};q=0.8,en;q=0.5") },
            }
        })
        .collect()
});

pub fn get_region(code: &str) -> &'static Region {
    REGIONS.iter().find(|r| r.code == code).unwrap_or(&REGIONS[0])
}

pub const DEFAULT_WEB_ENGINES: &[&str] = &["duckduckgo", "bing", "rightdao", "wikipedia", "marginalia"];
pub const DEFAULT_TORRENT_SOURCES: &[&str] = &["piratebay", "nyaa", "torrentscsv", "knaben", "archive"];
pub const SEARCH_TYPES: &[&str] = &["web", "images", "videos", "news", "torrents"];
pub const FRONTEND_SERVICES: &[&str] = &["youtube", "reddit", "twitter", "medium"];

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Bool(bool),
    Str(String),
    List(Vec<String>),
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Bool,
    Enum(&'static [&'static str]),
    Ids,
    Domains,
    Origin,
    Key,
}

pub struct Spec {
    pub name: &'static str,
    pub key: &'static str,
    pub kind: Kind,
    pub default: Default_,
    /// API keys: never put in settings codes.
    pub secret: bool,
}

#[derive(Clone, Copy)]
pub enum Default_ {
    Bool(bool),
    Str(&'static str),
    List(&'static [&'static str]),
}

impl Default_ {
    fn value(self) -> Val {
        match self {
            Default_::Bool(b) => Val::Bool(b),
            Default_::Str(s) => Val::Str(s.to_string()),
            Default_::List(l) => Val::List(l.iter().map(|s| s.to_string()).collect()),
        }
    }
}

const fn boolean(name: &'static str, key: &'static str, value: bool) -> Spec {
    Spec { name, key, kind: Kind::Bool, default: Default_::Bool(value), secret: false }
}
const fn one_of(name: &'static str, key: &'static str, values: &'static [&'static str], value: &'static str) -> Spec {
    Spec { name, key, kind: Kind::Enum(values), default: Default_::Str(value), secret: false }
}
const fn other(name: &'static str, key: &'static str, kind: Kind, default: Default_) -> Spec {
    Spec { name, key, kind, default, secret: false }
}

const THEME_IDS: &[&str] = &["system", "light", "dark", "midnight", "terminal"];
const SAFE_IDS: &[&str] = &["strict", "moderate", "off"];
const REGION_CODES: &[&str] = &[
    "wt-wt", "ar-es", "au-en", "at-de", "be-fr", "be-nl", "br-pt", "ca-en", "ca-fr", "cl-es", "cn-zh", "cz-cs", "dk-da", "fi-fi", "fr-fr", "de-de", "gr-el",
    "hk-tzh", "in-en", "id-id", "ie-en", "il-he", "it-it", "jp-jp", "kr-kr", "mx-es", "nl-nl", "nz-en", "no-no", "ph-en", "pl-pl", "pt-pt", "ro-ro", "ru-ru",
    "xa-ar", "sg-en", "za-en", "es-es", "se-sv", "ch-de", "ch-fr", "tw-tzh", "th-th", "tr-tr", "ua-uk", "uk-en", "us-en", "vn-vi",
];

/// Every preference: cookie key, type, default and allowed values.
pub const SCHEMA: &[Spec] = &[
    // General
    one_of("home", "hm", SEARCH_TYPES, "web"),
    boolean("newTab", "nt", false),
    boolean("infinite", "is", false),
    boolean("shortcuts", "ks", true),
    // Appearance
    one_of("theme", "th", THEME_IDS, "system"),
    one_of("size", "fs", &["s", "m", "l"], "m"),
    one_of("density", "dn", &["comfortable", "compact"], "comfortable"),
    // Search
    one_of("region", "kl", REGION_CODES, "wt-wt"),
    one_of("safe", "kp", SAFE_IDS, "moderate"),
    one_of("suggest", "ac", &["ddg", "bangs", "off"], "ddg"),
    boolean("instant", "ia", true),
    boolean("infobox", "ib", true),
    boolean("related", "rs", true),
    boolean("bold", "hl", true),
    boolean("favicons", "fi", true),
    other("engines", "we", Kind::Ids, Default_::List(DEFAULT_WEB_ENGINES)),
    Spec { name: "braveKey", key: "bk", kind: Kind::Key, default: Default_::Str(""), secret: true },
    other("blockSites", "bs", Kind::Domains, Default_::List(&[])),
    other("boostSites", "bo", Kind::Domains, Default_::List(&[])),
    // Privacy & security
    one_of("etp", "tp", &["standard", "strict", "custom"], "standard"),
    one_of("strip", "sp", &["known", "aggressive", "off"], "known"),
    boolean("unwrap", "uw", true),
    boolean("amp", "am", true),
    boolean("adblock", "ab", false),
    one_of("https", "hs", &["upgrade", "mark", "off"], "upgrade"),
    one_of("fe_youtube", "fy", &["off", "invidious", "piped"], "off"),
    one_of("fe_reddit", "fr", &["off", "old", "redlib"], "off"),
    one_of("fe_twitter", "fx", &["off", "nitter", "xcancel"], "off"),
    one_of("fe_medium", "fm", &["off", "scribe"], "off"),
    other("fi_youtube", "yi", Kind::Origin, Default_::Str("")),
    other("fi_reddit", "ri", Kind::Origin, Default_::Str("")),
    other("fi_twitter", "xi", Kind::Origin, Default_::Str("")),
    other("fi_medium", "mi", Kind::Origin, Default_::Str("")),
    boolean("gpc", "gp", true),
    boolean("dnt", "dt", false),
    one_of("referrer", "rf", &["none", "origin"], "none"),
    one_of("keep", "kd", &["365", "30", "session"], "365"),
    boolean("post", "po", false),
    boolean("hideQuery", "nq", false),
    boolean("sound", "sd", true),
    boolean("proxyImages", "pi", true),
    one_of("safeBrowsing", "sb", &["warn", "hide", "off"], "warn"),
    one_of("safeDownloads", "sl", &["warn", "hide", "off"], "warn"),
    one_of("level", "lv", &["standard", "safer", "safest"], "standard"),
    // Torrents
    other("torrents", "ts", Kind::Ids, Default_::List(DEFAULT_TORRENT_SOURCES)),
    one_of("torrentSort", "to", &["best", "seeders", "newest", "largest", "smallest"], "best"),
    one_of("minSeeders", "tm", &["0", "1", "5", "20"], "0"),
    boolean("trackers", "tt", true),
];

fn index(name: &str) -> usize {
    SCHEMA.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("unknown preference {name}"))
}

pub const COOKIE_NAME: &str = "cut";

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    values: Vec<Val>,
}

pub static DEFAULT_PREFS: LazyLock<Prefs> = LazyLock::new(|| {
    let mut prefs = Prefs { values: SCHEMA.iter().map(|s| s.default.value()).collect() };
    prefs.derive();
    prefs
});

impl Default for Prefs {
    fn default() -> Self {
        DEFAULT_PREFS.clone()
    }
}

impl Prefs {
    pub fn get(&self, name: &str) -> &Val {
        &self.values[index(name)]
    }
    pub fn set(&mut self, name: &str, value: Val) {
        self.values[index(name)] = value;
    }
    pub fn bool(&self, name: &str) -> bool {
        match self.get(name) {
            Val::Bool(b) => *b,
            _ => panic!("{name} isn't a yes/no preference"),
        }
    }
    pub fn str(&self, name: &str) -> &str {
        match self.get(name) {
            Val::Str(s) => s,
            _ => panic!("{name} isn't a text preference"),
        }
    }
    pub fn list(&self, name: &str) -> &[String] {
        match self.get(name) {
            Val::List(l) => l,
            _ => panic!("{name} isn't a list preference"),
        }
    }
    pub fn set_bool(&mut self, name: &str, value: bool) {
        self.set(name, Val::Bool(value));
    }
    pub fn set_str(&mut self, name: &str, value: &str) {
        self.set(name, Val::Str(value.to_string()));
    }
    pub fn set_list(&mut self, name: &str, value: &[&str]) {
        self.set(name, Val::List(value.iter().map(|s| s.to_string()).collect()));
    }

    /// The front-end chosen for a service ("off", "invidious", …).
    pub fn frontend(&self, service: &str) -> &str {
        self.str(&format!("fe_{service}"))
    }
    /// Your own server for a service's front-end, or "".
    pub fn frontend_instance(&self, service: &str) -> &str {
        self.str(&format!("fi_{service}"))
    }

    /// Enhanced Tracking Protection presets. "Custom" keeps individual choices.
    fn derive(&mut self) {
        let (strip, unwrap, amp, adblock) = match self.str("etp") {
            "standard" => ("known", true, true, false),
            "strict" => ("aggressive", true, true, true),
            _ => return,
        };
        self.set_str("strip", strip);
        self.set_bool("unwrap", unwrap);
        self.set_bool("amp", amp);
        self.set_bool("adblock", adblock);
    }
}

pub fn parse_origin(value: &str) -> String {
    let Ok(url) = Url::parse(value.trim()) else { return String::new() };
    if url.scheme() != "https" {
        return String::new();
    }
    let origin = url.origin().ascii_serialization();
    let valid = origin.strip_prefix("https://").is_some_and(|rest| {
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) if !h.ends_with(']') || !p.is_empty() => (h, Some(p)),
            _ => (rest, None),
        };
        !host.is_empty()
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            && port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
    });
    if valid { origin } else { String::new() }
}

fn valid_domain(entry: &str) -> bool {
    entry.len() <= 253 && {
        let labels: Vec<&str> = entry.split('.').collect();
        labels.len() >= 2 && labels.iter().all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    }
}

/// Normalises a user-entered list of sites ("example.com, *.foo.org\nbar.net").
pub fn parse_domains(value: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in value.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        let mut entry = raw.trim().to_lowercase();
        if let Some(at) = entry.find("://")
            && at > 0
            && entry[..at].bytes().all(|b| b.is_ascii_lowercase())
        {
            entry = entry[at + 3..].to_string();
        }
        if let Some(rest) = entry.strip_prefix("*.") {
            entry = rest.to_string();
        }
        if let Some(at) = entry.find('/') {
            entry.truncate(at);
        }
        if let Some(rest) = entry.strip_prefix("www.") {
            entry = rest.to_string();
        }
        if !entry.is_empty() && valid_domain(&entry) && !out.contains(&entry) {
            out.push(entry);
        }
        if out.len() >= max {
            break;
        }
    }
    out
}

fn unique(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Parses one stored or submitted value; None when invalid.
fn parse_value(spec: &Spec, value: &str, allowed: &[&str]) -> Option<Val> {
    match spec.kind {
        Kind::Bool => match value {
            "1" | "on" => Some(Val::Bool(true)),
            "0" => Some(Val::Bool(false)),
            _ => None,
        },
        Kind::Enum(values) => {
            if spec.key == "ac" && (value == "1" || value == "0") {
                // older cookies
                return Some(Val::Str(if value == "1" { "ddg" } else { "off" }.into()));
            }
            values.contains(&value).then(|| Val::Str(value.to_string()))
        }
        Kind::Ids => {
            Some(Val::List(if value.is_empty() { vec![] } else { unique(value.split(['.', ',']).filter(|id| allowed.contains(id)).map(str::to_string)) }))
        }
        Kind::Domains => Some(Val::List(parse_domains(value, 40))),
        Kind::Origin => {
            if value.is_empty() {
                Some(Val::Str(String::new()))
            } else {
                let origin = parse_origin(value);
                (!origin.is_empty()).then_some(Val::Str(origin))
            }
        }
        Kind::Key => {
            let key = value.trim();
            let ok = key.is_empty() || ((8..=128).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
            ok.then(|| Val::Str(key.to_string()))
        }
    }
}

fn allowed_for<'a>(name: &str, known_engines: &'a [&'a str], known_sources: &'a [&'a str]) -> &'a [&'a str] {
    match name {
        "engines" => known_engines,
        "torrents" => known_sources,
        _ => &[],
    }
}

pub fn parse_cookies(header: &str) -> Vec<(String, String)> {
    header
        .split(';')
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            let key = key.trim();
            (!key.is_empty()).then(|| (key.to_string(), value.trim().to_string()))
        })
        .collect()
}

fn from_params(params: &Form, known_engines: &[&str], known_sources: &[&str]) -> Prefs {
    let mut prefs = Prefs { values: Vec::with_capacity(SCHEMA.len()) };
    for spec in SCHEMA {
        let value = params.get(spec.key).and_then(|raw| parse_value(spec, raw, allowed_for(spec.name, known_engines, known_sources)));
        prefs.values.push(value.unwrap_or_else(|| spec.default.value()));
    }
    prefs.derive();
    prefs
}

pub fn read_prefs(cookie_header: &str, known_engines: &[&str], known_sources: &[&str]) -> Prefs {
    let Some((_, raw)) = parse_cookies(cookie_header).into_iter().find(|(k, _)| k == COOKIE_NAME) else {
        return DEFAULT_PREFS.clone();
    };
    match decode_component(&raw) {
        Some(decoded) => from_params(&Form::parse(decoded.as_bytes()), known_engines, known_sources),
        None => DEFAULT_PREFS.clone(),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Secrets {
    Keep,
    Omit,
    Mask,
}

/// Only values that differ from the defaults are written. Secrets (API keys)
/// are written as they are for the cookie, left out of settings codes
/// (`Omit`) and shown only by their end (`Mask`).
pub fn serialize_prefs(prefs: &Prefs, secrets: Secrets) -> String {
    let mut params = Form::default();
    for (spec, value) in SCHEMA.iter().zip(&prefs.values) {
        if *value == spec.default.value() {
            continue;
        }
        if spec.secret && secrets == Secrets::Omit {
            continue;
        }
        let text = match (spec.kind, value) {
            (_, Val::Bool(b)) => if *b { "1" } else { "0" }.to_string(),
            (Kind::Ids, Val::List(l)) => l.join("."),
            (_, Val::List(l)) => l.join(","),
            (_, Val::Str(s)) if spec.secret && secrets == Secrets::Mask => {
                let tail: String = s.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                format!("****{tail}")
            }
            (_, Val::Str(s)) => s.clone(),
        };
        params.set(spec.key, text);
    }
    encode_component(&params.encode())
}

/// Settings codes and "Reset to defaults" leave your API keys as they are.
pub fn keep_secrets(mut prefs: Prefs, current: &Prefs) -> Prefs {
    for (i, spec) in SCHEMA.iter().enumerate() {
        if spec.secret {
            prefs.values[i] = current.values[i].clone();
        }
    }
    prefs
}

/// Applies submitted form fields on top of existing prefs. A full settings
/// form sends `_full=1`, meaning unchecked boxes and empty lists count as "off".
pub fn merge_prefs(current: &Prefs, form: &Form, known_engines: &[&str], known_sources: &[&str]) -> Prefs {
    let mut next = current.clone();
    let full = form.get("_full") == Some("1");
    for (i, spec) in SCHEMA.iter().enumerate() {
        let allowed = allowed_for(spec.name, known_engines, known_sources);
        if let Kind::Ids = spec.kind {
            if full || form.has(spec.name) {
                next.values[i] = Val::List(unique(form.get_all(spec.name).into_iter().filter(|id| allowed.contains(id)).map(str::to_string)));
            }
            continue;
        }
        let Some(raw) = form.get(spec.name) else {
            if full && matches!(spec.kind, Kind::Bool) {
                next.values[i] = Val::Bool(false);
            }
            continue;
        };
        let value = match spec.kind {
            Kind::Bool => Some(Val::Bool(raw == "1" || raw == "on")),
            _ => parse_value(spec, raw, allowed),
        };
        if let Some(value) = value {
            next.values[i] = value;
        }
    }
    next.derive();
    next
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Portable settings code: move settings between browsers without an account.
/// It never holds your API keys, so a code can be shared safely.
pub fn export_code(prefs: &Prefs) -> String {
    let params = decode_component(&serialize_prefs(prefs, Secrets::Omit)).unwrap_or_default();
    format!("cut1.{}", B64.encode(params))
}

pub fn import_code(code: &str, known_engines: &[&str], known_sources: &[&str]) -> Option<Prefs> {
    let body = code.trim().strip_prefix("cut1.")?;
    if !body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return None;
    }
    // Node's decoder is lenient about trailing bits; so is this one.
    let bytes = base64::engine::GeneralPurpose::new(&base64::alphabet::URL_SAFE, base64::engine::general_purpose::NO_PAD.with_decode_allow_trailing_bits(true))
        .decode(body)
        .ok()?;
    Some(from_params(&Form::parse(&bytes), known_engines, known_sources))
}

/// What the security level and image settings actually allow on a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Features {
    pub js: bool,
    pub webfont: bool,
    pub favicons: bool,
    pub thumbnails: bool,
    pub images: bool,
    pub proxy_images: bool,
}

pub fn features(prefs: &Prefs) -> Features {
    let level = prefs.str("level");
    Features {
        js: level != "safest",
        webfont: level == "standard",
        favicons: prefs.bool("favicons") && level == "standard",
        thumbnails: level == "standard",
        images: level != "safest",
        proxy_images: prefs.bool("proxyImages"),
    }
}

pub fn cookie_max_age(prefs: &Prefs) -> Option<u64> {
    prefs.str("keep").parse::<u64>().ok().map(|days| days * 86400)
}
