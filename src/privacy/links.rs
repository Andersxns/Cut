//! Everything Cut does to a result link before you see it, in order:
//! unwrap redirect wrappers → restore AMP pages → strip trackers → HTTPS →
//! privacy-friendly front-ends. Each step is a setting.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::engines::web::decode_bing_url;
use crate::prefs::Prefs;
use crate::util::url::{decode_component, host_of, parse_url, query_pairs, set_query_pairs};

const KNOWN_TRACKERS: &[&str] = &[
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
    "li_fat_id",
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
    "irclickid",
    "irgwc",
    "clickid",
    "click_id",
    "ttd_id",
];

// Strict mode also removes referral, affiliate and campaign parameters. These
// are occasionally used by a site itself, so this can rarely break a link.
const AGGRESSIVE: &[&str] = &[
    "ref",
    "ref_",
    "referrer",
    "referer",
    "source",
    "src",
    "campaign",
    "cmp",
    "affiliate",
    "aff",
    "aff_id",
    "affid",
    "aff_sub",
    "partner",
    "partnerid",
    "linkcode",
    "linkid",
    "creative",
    "creativeasin",
    "ascsubtag",
    "camp",
    "smid",
    "psc",
    "sprefix",
    "crid",
    "qid",
    "sr",
    "dib",
    "dib_tag",
    "content-id",
    "feature",
    "pp",
    "ab_channel",
    "from",
    "share",
    "shared",
    "via",
    "mkt",
    "cm_mmc",
    "cm_ven",
    "cm_cat",
    "cm_pla",
    "cm_ite",
    "tracking",
    "trackingid",
];

macro_rules! re {
    ($e:expr) => {
        LazyLock::new(|| Regex::new($e).unwrap())
    };
}

struct Redirector {
    host: LazyLock<Regex>,
    path: LazyLock<Regex>,
    /// Query parameters holding the target; None: the whole query is the target.
    params: Option<&'static [&'static str]>,
}

static REDIRECTORS: [Redirector; 12] = [
    Redirector { host: re!(r"(^|\.)google\.[a-z.]+$"), path: re!(r"^/url$"), params: Some(&["q", "url"]) },
    Redirector { host: re!(r"^(l|lm)\.facebook\.com$"), path: re!(r"^/l\.php$"), params: Some(&["u"]) },
    Redirector { host: re!(r"^l\.instagram\.com$"), path: re!(r"^/$"), params: Some(&["u"]) },
    Redirector { host: re!(r"^out\.reddit\.com$"), path: re!(r"."), params: Some(&["url"]) },
    Redirector { host: re!(r"(^|\.)youtube\.com$"), path: re!(r"^/redirect$"), params: Some(&["q"]) },
    Redirector { host: re!(r"^t\.umblr\.com$"), path: re!(r"^/redirect$"), params: Some(&["z"]) },
    Redirector { host: re!(r"^steamcommunity\.com$"), path: re!(r"^/linkfilter/?$"), params: Some(&["url", "u"]) },
    Redirector { host: re!(r"duckduckgo\.com$"), path: re!(r"^/l/?$"), params: Some(&["uddg"]) },
    Redirector { host: re!(r"(^|\.)linkedin\.com$"), path: re!(r"^/redir/redirect/?$"), params: Some(&["url"]) },
    Redirector { host: re!(r"^click\.linksynergy\.com$"), path: re!(r"."), params: Some(&["murl"]) },
    Redirector { host: re!(r"(^|\.)awin1\.com$"), path: re!(r"^/cread\.php$"), params: Some(&["ued"]) },
    Redirector { host: re!(r"^(www\.)?deviantart\.com$"), path: re!(r"^/users/outgoing$"), params: None },
];

static BING_HOST: LazyLock<Regex> = re!(r"(^|\.)bing\.com$");
static GOOGLE_HOST: LazyLock<Regex> = re!(r"(^|\.)google\.[a-z.]+$");
static AMAZON_HOST: LazyLock<Regex> = re!(r"(^|\.)amazon\.[a-z.]+$");
static YOUTUBE_SHARE_HOST: LazyLock<Regex> = re!(r"(^|\.)(youtube\.com|youtu\.be)$");
static GOOGLE_AMP: LazyLock<Regex> = re!(r"^/amp/(s/)?(.+)$");
static AMP_CACHE: LazyLock<Regex> = re!(r"^/[a-z]+/(s/)?(.+)$");
static ASIN: LazyLock<Regex> = re!(r"/(?:dp|gp/product)/([A-Z0-9]{10})");

fn search_of(url: &Url) -> String {
    url.query().map(|q| format!("?{q}")).unwrap_or_default()
}

fn unwrap(mut url: Url) -> Url {
    for _ in 0..3 {
        let host = host_of(&url);
        if BING_HOST.is_match(&host) && url.path().starts_with("/ck/a") {
            match parse_url(&decode_bing_url(url.as_str())) {
                Some(next) => {
                    url = next;
                    continue;
                }
                None => return url,
            }
        }
        let Some(rule) = REDIRECTORS.iter().find(|r| r.host.is_match(&host) && r.path.is_match(url.path())) else { return url };
        let raw = match rule.params {
            None => decode_component(url.query().unwrap_or("")),
            Some(names) => {
                let pairs = query_pairs(&url);
                names.iter().find_map(|n| pairs.iter().find(|(k, v)| k == n && !v.is_empty()).map(|(_, v)| v.clone()))
            }
        };
        match raw.and_then(|r| parse_url(&r)) {
            Some(next) => url = next,
            None => return url,
        }
    }
    url
}

// https://www.google.com/amp/s/example.com/story → https://example.com/story
// https://example-com.cdn.ampproject.org/c/s/example.com/story → same
fn de_amp(url: Url) -> Url {
    let host = host_of(&url);
    let pattern = if GOOGLE_HOST.is_match(&host) {
        &GOOGLE_AMP
    } else if host.ends_with(".cdn.ampproject.org") {
        &AMP_CACHE
    } else {
        return url;
    };
    let Some(m) = pattern.captures(url.path()) else { return url };
    let scheme = if m.get(1).is_some() { "https" } else { "http" };
    parse_url(&format!("{scheme}://{}{}", &m[2], search_of(&url))).unwrap_or(url)
}

fn strip_params(mut url: Url, level: &str) -> Url {
    if level == "off" {
        return url;
    }
    let host = host_of(&url);
    // Amazon product links: keep only the product path.
    if level == "aggressive"
        && AMAZON_HOST.is_match(&host)
        && let Some(asin) = ASIN.captures(url.path())
        && let Ok(clean) = Url::parse(&format!("https://{host}/dp/{}", &asin[1]))
    {
        return clean;
    }
    if url.query().is_none() {
        return url;
    }
    let pairs = query_pairs(&url);
    let kept: Vec<(String, String)> = pairs
        .iter()
        .filter(|(key, _)| {
            let lower = key.to_lowercase();
            let youtube_share = lower == "si" && YOUTUBE_SHARE_HOST.is_match(&host);
            let amazon_tag = lower == "tag" && AMAZON_HOST.is_match(&host);
            !(KNOWN_TRACKERS.contains(&lower.as_str())
                || lower.starts_with("utm_")
                || youtube_share
                || (level == "aggressive" && (AGGRESSIVE.contains(&lower.as_str()) || amazon_tag)))
        })
        .cloned()
        .collect();
    if kept.len() != pairs.len() {
        set_query_pairs(&mut url, &kept);
    }
    url
}

pub struct FrontendOption {
    pub id: &'static str,
    pub name: &'static str,
    pub instance: &'static str,
}

pub struct Frontend {
    pub id: &'static str,
    pub name: &'static str,
    hosts: LazyLock<Regex>,
    pub options: &'static [FrontendOption],
    rewrite: fn(&Url, &Url) -> Option<Url>,
}

fn same_path(url: &Url, base: &Url) -> Option<Url> {
    base.join(&format!("{}{}", url.path(), search_of(url))).ok()
}

pub static FRONTENDS: [Frontend; 4] = [
    Frontend {
        id: "youtube",
        name: "YouTube",
        hosts: re!(r"^(www\.|m\.|music\.)?youtube\.com$|^youtu\.be$|^(www\.)?youtube-nocookie\.com$"),
        options: &[
            FrontendOption { id: "invidious", name: "Invidious", instance: "https://yewtu.be" },
            FrontendOption { id: "piped", name: "Piped", instance: "https://piped.video" },
        ],
        rewrite: |url, base| {
            if url.host_str() == Some("youtu.be") {
                let extra = url.query().map(|q| format!("&{q}")).unwrap_or_default();
                return base.join(&format!("/watch?v={}{extra}", &url.path()[1..])).ok();
            }
            same_path(url, base)
        },
    },
    Frontend {
        id: "reddit",
        name: "Reddit",
        hosts: re!(r"^(www\.|new\.|m\.|np\.|amp\.)?reddit\.com$"),
        options: &[
            FrontendOption { id: "old", name: "old.reddit.com", instance: "https://old.reddit.com" },
            FrontendOption { id: "redlib", name: "Redlib", instance: "https://safereddit.com" },
        ],
        rewrite: same_path,
    },
    Frontend {
        id: "twitter",
        name: "X (Twitter)",
        hosts: re!(r"^(www\.|mobile\.)?(twitter|x)\.com$"),
        options: &[
            FrontendOption { id: "nitter", name: "Nitter", instance: "https://nitter.net" },
            FrontendOption { id: "xcancel", name: "XCancel", instance: "https://xcancel.com" },
        ],
        rewrite: same_path,
    },
    Frontend {
        id: "medium",
        name: "Medium",
        hosts: re!(r"^(www\.)?medium\.com$|^[a-z0-9-]+\.medium\.com$"),
        options: &[FrontendOption { id: "scribe", name: "Scribe", instance: "https://scribe.rip" }],
        rewrite: |url, base| {
            let host = host_of(url);
            let user = host.strip_suffix(".medium.com").filter(|u| *u != "www" && !u.is_empty() && !u.contains('.'));
            let path = match user {
                Some(user) => format!("/@{user}{}", url.path()),
                None => url.path().to_string(),
            };
            base.join(&path).ok()
        },
    },
];

fn frontend(url: Url, prefs: &Prefs) -> Url {
    let host = host_of(&url);
    for service in &FRONTENDS {
        let choice = prefs.frontend(service.id);
        if choice == "off" || !service.hosts.is_match(&host) {
            continue;
        }
        let custom = prefs.frontend_instance(service.id);
        let base = if custom.is_empty() { service.options.iter().find(|o| o.id == choice).map(|o| o.instance).unwrap_or("") } else { custom };
        let Ok(base) = Url::parse(base) else { return url };
        return (service.rewrite)(&url, &base).unwrap_or(url);
    }
    url
}

/// The link settings `clean_link` needs.
pub struct LinkPrefs<'a> {
    pub unwrap: bool,
    pub amp: bool,
    pub strip: &'a str,
    pub https: &'a str,
    pub prefs: Option<&'a Prefs>,
}

impl<'a> LinkPrefs<'a> {
    pub fn from(prefs: &'a Prefs) -> Self {
        LinkPrefs { unwrap: prefs.bool("unwrap"), amp: prefs.bool("amp"), strip: prefs.str("strip"), https: prefs.str("https"), prefs: Some(prefs) }
    }
}

static LOCAL: LazyLock<Regex> = re!(r"^(localhost|127\.|\[::1\])");

/// The cleaned link, and whether it is insecure under HTTPS "mark" mode.
pub fn clean_link(href: &str, p: &LinkPrefs) -> (String, bool) {
    let Some(mut url) = parse_url(href) else { return (href.to_string(), false) };
    if p.unwrap {
        url = unwrap(url);
    }
    if p.amp {
        url = de_amp(url);
    }
    url = strip_params(url, p.strip);
    // Onion sites are encrypted end to end by Tor, and most don't serve HTTPS.
    let onion = host_of(&url).ends_with(".onion");
    if url.scheme() == "http" && p.https == "upgrade" && !onion && !LOCAL.is_match(&host_of(&url)) {
        let _ = url.set_scheme("https");
    }
    if let Some(prefs) = p.prefs {
        url = frontend(url, prefs);
    }
    let insecure = url.scheme() == "http" && p.https == "mark" && !onion;
    (url.to_string(), insecure)
}

// Advertising and tracking domains hidden by "Hide results from ad and tracking domains".
const AD_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "googleadservices.com",
    "googlesyndication.com",
    "adservice.google.com",
    "googletagmanager.com",
    "google-analytics.com",
    "adnxs.com",
    "taboola.com",
    "outbrain.com",
    "criteo.com",
    "criteo.net",
    "adsrvr.org",
    "amazon-adsystem.com",
    "scorecardresearch.com",
    "quantserve.com",
    "moatads.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "adform.net",
    "smartadserver.com",
    "zemanta.com",
    "revcontent.com",
    "mgid.com",
    "clickbank.net",
    "adf.ly",
    "linkvertise.com",
    "ouo.io",
    "shorte.st",
    "propellerads.com",
    "popads.net",
    "adcash.com",
    "exoclick.com",
    "trafficjunky.com",
    "bat.bing.com",
    "ads.linkedin.com",
    "ads.twitter.com",
];

pub fn matches_domain(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

pub fn is_ad_domain(host: &str) -> bool {
    AD_DOMAINS.iter().any(|d| matches_domain(host, d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::{Prefs, merge_prefs};
    use crate::util::form::Form;

    fn prefs(query: &str) -> Prefs {
        merge_prefs(&Prefs::default(), &Form::parse(query.as_bytes()), &["duckduckgo", "bing"], &["nyaa"])
    }
    fn clean(url: &str, p: &Prefs) -> String {
        clean_link(url, &LinkPrefs::from(p)).0
    }

    #[test]
    fn redirect_wrappers_are_undone() {
        let p = prefs("");
        assert_eq!(clean("https://www.google.com/url?q=https://example.com/a&sa=D", &p), "https://example.com/a");
        assert_eq!(clean("https://l.facebook.com/l.php?u=https%3A%2F%2Fexample.org%2F&h=AT0", &p), "https://example.org/");
        assert_eq!(clean("https://out.reddit.com/t3_x?url=https%3A%2F%2Fexample.net%2Fpage&token=1", &p), "https://example.net/page");
        assert_eq!(
            clean("https://www.google.com/url?q=https://example.com/a", &prefs("etp=custom&unwrap=0")),
            "https://www.google.com/url?q=https://example.com/a"
        );
    }

    #[test]
    fn amp_pages_are_replaced() {
        let p = prefs("");
        assert_eq!(clean("https://www.google.com/amp/s/www.bbc.co.uk/news/world-1", &p), "https://www.bbc.co.uk/news/world-1");
        assert_eq!(clean("https://www-bbc-co-uk.cdn.ampproject.org/c/s/www.bbc.co.uk/news/x", &p), "https://www.bbc.co.uk/news/x");
    }

    #[test]
    fn tracking_parameters_standard_vs_strict() {
        let url = "https://ex.com/p?utm_source=a&ref=b&id=1&fbclid=z";
        assert_eq!(clean(url, &prefs("")), "https://ex.com/p?ref=b&id=1");
        assert_eq!(clean(url, &prefs("etp=strict")), "https://ex.com/p?id=1");
        assert_eq!(clean(url, &prefs("etp=custom&strip=off")), url);
        assert_eq!(
            clean("https://www.amazon.com/Some-Thing/dp/B0ABCDEFGH/ref=sr_1_1?crid=X&tag=aff-20", &prefs("etp=strict")),
            "https://www.amazon.com/dp/B0ABCDEFGH"
        );
    }

    #[test]
    fn https_only_mode() {
        assert_eq!(clean("http://example.com/a", &prefs("")), "https://example.com/a");
        assert_eq!(clean_link("http://example.com/a", &LinkPrefs::from(&prefs("https=mark"))), ("http://example.com/a".into(), true));
        assert_eq!(clean("http://example.com/a", &prefs("https=off")), "http://example.com/a");
    }

    #[test]
    fn privacy_friendly_front_ends() {
        assert_eq!(clean("https://www.youtube.com/watch?v=abc123", &prefs("fe_youtube=invidious")), "https://yewtu.be/watch?v=abc123");
        assert_eq!(clean("https://youtu.be/abc123?t=5", &prefs("fe_youtube=piped")), "https://piped.video/watch?v=abc123&t=5");
        assert_eq!(
            clean("https://www.youtube.com/watch?v=abc", &prefs("fe_youtube=invidious&fi_youtube=https://inv.example.org")),
            "https://inv.example.org/watch?v=abc"
        );
        assert_eq!(clean("https://www.reddit.com/r/linux/comments/1", &prefs("fe_reddit=old")), "https://old.reddit.com/r/linux/comments/1");
        assert_eq!(clean("https://x.com/user/status/1", &prefs("fe_twitter=nitter")), "https://nitter.net/user/status/1");
        assert_eq!(clean("https://someone.medium.com/a-post-123", &prefs("fe_medium=scribe")), "https://scribe.rip/@someone/a-post-123");
        // Invalid custom servers are ignored rather than used.
        assert_eq!(prefs("fe_youtube=invidious&fi_youtube=javascript:alert(1)").frontend_instance("youtube"), "");
    }

    #[test]
    fn onion_links_stay_as_they_are() {
        let onion = "http://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/";
        let upgrade = LinkPrefs { unwrap: true, amp: true, strip: "known", https: "upgrade", prefs: None };
        assert_eq!(clean_link(onion, &upgrade).0, onion, "onion sites are encrypted by Tor, and most don’t serve HTTPS");
        assert!(!clean_link(onion, &LinkPrefs { https: "mark", ..upgrade }).1);
        let upgrade = LinkPrefs { unwrap: true, amp: true, strip: "known", https: "upgrade", prefs: None };
        assert_eq!(clean_link("http://example.com/", &upgrade).0, "https://example.com/");
    }
}
