//! The settings page, laid out like Firefox's.

use super::layout::{PageOptions, page, topbar};
use crate::ctx::Ctx;
use crate::engines::{Engine, WebHit, torrent_sources, web_engines};
use crate::html;
use crate::net::settings::{DOH_PROVIDERS, NetworkSettings, USER_AGENTS};
use crate::prefs::{Prefs, REGIONS, SAFE_LEVELS, SEARCH_TYPES, THEMES};
use crate::privacy::links::FRONTENDS;
use crate::privacy::threats::ThreatStatus;
use crate::search::torrents::SORTS;
use crate::util::html::{Html, cx, join, when};
use crate::util::text::{format_number, now_ms, time_ago};

// ---------- Controls ----------

fn checked(on: bool) -> Html {
    when(on, html!(" checked"))
}

fn selected(on: bool) -> Html {
    when(on, html!(" selected"))
}

fn check(name: &str, label: &str, desc: Html, on: bool) -> Html {
    html!(
        r#"<label class="row row--check" data-row>
    <input type="checkbox" name="{}" value="1"{}>
    <span class="row__text"><span class="row__label">{}</span>{}</span>
  </label>"#,
        name,
        checked(on),
        label,
        when(!desc.is_empty(), html!(r#"<span class="row__desc">{}</span>"#, desc))
    )
}

fn text(desc: &str) -> Html {
    html!("{}", desc)
}

fn radios(name: &str, options: &[(&str, &str, &str)], current: &str, stacked: bool, label: &str) -> Html {
    html!(
        r#"<fieldset class="{}" data-row>
    {}
    {}
  </fieldset>"#,
        cx(&["radios", if stacked { "radios--stacked" } else { "" }]),
        when(!label.is_empty(), html!(r#"<legend class="row__label">{}</legend>"#, label)),
        join(options.iter().map(|(value, label, desc)| html!(
            r#"<label class="radio">
        <input type="radio" name="{}" value="{}"{}>
        <span class="row__text"><span>{}</span>{}</span>
      </label>"#,
            name,
            *value,
            checked(*value == current),
            *label,
            when(!desc.is_empty(), html!(r#"<span class="row__desc">{}</span>"#, *desc))
        )))
    )
}

fn select(name: &str, label: &str, options: &[(String, String)], current: &str, desc: &str) -> Html {
    html!(
        r#"<div class="row row--field" data-row>
    <span class="row__text"><label class="row__label" for="f-{}">{}</label>{}</span>
    <select id="f-{}" name="{}">{}</select>
  </div>"#,
        name,
        label,
        when(!desc.is_empty(), html!(r#"<span class="row__desc">{}</span>"#, desc)),
        name,
        name,
        join(options.iter().map(|(value, text)| html!(r#"<option value="{}"{}>{}</option>"#, value, selected(value == current), text)))
    )
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn group(title: &str, content: Html, id: &str, desc: Html) -> Html {
    html!(
        r#"<div class="group" data-group{}>
  <h3 class="group__title">{}</h3>
  {}
  {}
</div>"#,
        when(!id.is_empty(), html!(r#" id="{}""#, id)),
        title,
        when(!desc.is_empty(), html!(r#"<p class="group__desc">{}</p>"#, desc)),
        content
    )
}

fn simple_group(title: &str, content: Html) -> Html {
    group(title, content, "", Html::new())
}

fn pane(id: &str, title: &str, content: Html) -> Html {
    html!(r#"<section class="pane" id="{}" data-pane><h2 class="pane__title">{}</h2>{}</section>"#, id, title, content)
}

/// The API key for an engine used through its own API, shown while the
/// engine is on. Brave is the only one so far.
fn key_help(id: &str) -> Html {
    match id {
        "brave" => html!(
            r#"Make one with <a href="https://brave.com/search/api/" rel="noopener noreferrer" target="_blank">Brave’s Search API</a>; the credit its plans include each month covers about 1,000 searches. Brave sees your searches with your key, so it can link them to your Brave account. The key stays in Cut’s cookie on this device and is never put in settings codes."#
        ),
        _ => Html::new(),
    }
}

fn key_field(engine: &Engine<WebHit>, p: &Prefs) -> Html {
    let pref = engine.key_pref.unwrap_or("");
    let help = key_help(engine.id);
    html!(
        r#"<div class="subrows" data-engine-key data-row>
    <div class="row row--area">
      <label class="row__label" for="f-key-{}">{} API key</label>
      <input id="f-key-{}" type="password" name="{}" value="{}" placeholder="Paste your key" autocomplete="off" spellcheck="false">
      {}
    </div>
  </div>"#,
        engine.id,
        engine.name,
        engine.id,
        pref,
        p.str(pref),
        when(!help.is_empty(), html!(r#"<span class="row__desc">{}</span>"#, help))
    )
}

// ---------- Panes ----------

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn general_pane(p: &Prefs) -> Html {
    let types: Vec<(String, String)> = SEARCH_TYPES.iter().map(|t| (t.to_string(), if *t == "web" { "Web".into() } else { capitalize(t) })).collect();
    pane(
        "general",
        "General",
        simple_group(
            "Search page",
            html!(
                "{}\n{}\n{}\n{}",
                select("home", "Search type selected on the home page", &types, p.str("home"), ""),
                check("newTab", "Open results in a new tab", Html::new(), p.bool("newTab")),
                check("infinite", "Load more results automatically as you scroll", text("Instead of pressing “More results”."), p.bool("infinite")),
                check("shortcuts", "Keyboard shortcuts", html!("Press <kbd>?</kbd> on any page to see them."), p.bool("shortcuts"))
            ),
        ),
    )
}

fn search_pane(p: &Prefs) -> Html {
    let regions: Vec<(String, String)> = REGIONS.iter().map(|r| (r.code.to_string(), r.name.to_string())).collect();
    let safe: Vec<(&str, &str, &str)> = SAFE_LEVELS.iter().map(|s| (s.id, s.name, s.desc)).collect();
    let engines = join(web_engines().iter().map(|e| {
        html!(
            r#"<label class="row row--check" data-row><input type="checkbox" name="engines" value="{}"{}><span class="row__text"><span class="row__label">{}</span><span class="row__desc">{}</span></span></label>{}"#,
            e.id,
            checked(p.list("engines").iter().any(|id| id == e.id)),
            e.name,
            e.description,
            if e.key_pref.is_some() { key_field(e, p) } else { Html::new() }
        )
    }));
    pane(
        "search",
        "Search",
        html!(
            "{}\n{}\n{}\n{}\n{}",
            simple_group(
                "Region and safe search",
                html!(
                    "{}\n{}",
                    select("region", "Region", &regions, p.str("region"), "“All regions” gives the most neutral results."),
                    radios("safe", &safe, p.str("safe"), true, "Safe search")
                )
            ),
            simple_group(
                "Search suggestions",
                radios(
                    "suggest",
                    &[
                        ("ddg", "Show suggestions as you type", "Fetched from DuckDuckGo by Cut’s server, so the provider never sees you."),
                        ("bangs", "Only suggest !bang shortcuts", "Nothing you type leaves Cut."),
                        ("off", "Don’t show suggestions", ""),
                    ],
                    p.str("suggest"),
                    true,
                    ""
                )
            ),
            simple_group(
                "Results page",
                html!(
                    "{}\n{}\n{}\n{}\n{}",
                    check("instant", "Instant answers", text("Calculator, conversions, weather, definitions and more."), p.bool("instant")),
                    check("infobox", "Information panel", text("A summary from Wikipedia beside results about people, places and things."), p.bool("infobox")),
                    check("related", "Related searches", Html::new(), p.bool("related")),
                    check("bold", "Bold your search terms in results", Html::new(), p.bool("bold")),
                    check("favicons", "Site icons", text("Loaded through Cut’s image proxy."), p.bool("favicons"))
                )
            ),
            group("Search engines", engines, "engines", text("Cut asks every enabled engine at the same time and merges the results.")),
            group(
                "Site preferences",
                html!(
                    r#"<div class="row row--area" data-row>
        <label class="row__label" for="f-block">Never show results from</label>
        <textarea id="f-block" name="blockSites" rows="3" placeholder="pinterest.com&#10;example.org" spellcheck="false">{}</textarea>
      </div>
      <div class="row row--area" data-row>
        <label class="row__label" for="f-boost">Rank these sites higher</label>
        <textarea id="f-boost" name="boostSites" rows="3" placeholder="wikipedia.org&#10;stackoverflow.com" spellcheck="false">{}</textarea>
      </div>"#,
                    p.list("blockSites").join("\n"),
                    p.list("boostSites").join("\n")
                ),
                "",
                text("One site per line. Subdomains are included. Up to 40 sites each.")
            )
        ),
    )
}

fn privacy_pane(p: &Prefs, threats: &ThreatStatus) -> Html {
    let etp = p.str("etp");
    let etp_card = |value: &str, title: &str, desc: &str, items: &[&str]| {
        html!(
            r#"<label class="{}">
    <input type="radio" name="etp" value="{}"{} data-etp>
    <span class="choice__title">{}</span>
    <span class="choice__desc">{}</span>
    {}
  </label>"#,
            cx(&["choice", if etp == value { "is-on" } else { "" }]),
            value,
            checked(etp == value),
            title,
            desc,
            when(!items.is_empty(), html!(r#"<ul class="choice__list">{}</ul>"#, join(items.iter().map(|i| html!("<li>{}</li>", *i)))))
        )
    };
    let status = if threats.count > 0 {
        format!("{} sites from {}. Updated {}.", format_number(threats.count as f64), threats.feeds.join(", "), time_ago(threats.updated, now_ms()))
    } else if threats.loading {
        "Downloading the lists…".into()
    } else if !threats.error.is_empty() {
        format!("The lists couldn’t be downloaded ({}). Cut will try again later.", threats.error)
    } else {
        "The lists are downloaded when first needed.".into()
    };
    let frontends = join(FRONTENDS.iter().map(|service| {
        let current = p.frontend(service.id);
        html!(
            r#"<div class="row row--frontend" data-row>
          <label class="row__label" for="f-fe-{}">Open {} links with</label>
          <select id="f-fe-{}" name="fe_{}">
            <option value="off"{}>{} itself</option>
            {}
          </select>
          <input type="url" name="fi_{}" value="{}" placeholder="Default server, or your own https://…" aria-label="{} alternative server" spellcheck="false">
        </div>"#,
            service.id,
            service.name,
            service.id,
            service.id,
            selected(current == "off"),
            service.name,
            join(service.options.iter().map(|o| html!(r#"<option value="{}"{}>{}</option>"#, o.id, selected(current == o.id), o.name))),
            service.id,
            p.frontend_instance(service.id),
            service.name
        )
    }));
    let levels = join(
        [
            ("standard", "Standard", "All of Cut’s features are enabled."),
            ("safer", "Safer", "No site icons, thumbnails or web fonts. Pages use only text and Cut’s own files."),
            ("safest", "Safest", "Also turns off JavaScript and shows images as links. Pages are text only."),
        ]
        .iter()
        .map(|(value, title, desc)| {
            let on = p.str("level") == *value;
            html!(
                r#"<label class="{}">
            <input type="radio" name="level" value="{}"{}>
            <span class="choice__title">{}</span><span class="choice__desc">{}</span>
          </label>"#,
                cx(&["choice", if on { "is-on" } else { "" }]),
                *value,
                checked(on),
                *title,
                *desc
            )
        }),
    );
    let strip_options =
        pairs(&[("known", "Known trackers (utm_*, fbclid, gclid…)"), ("aggressive", "Trackers, referral and affiliate codes"), ("off", "Don’t change links")]);
    pane(
        "privacy",
        "Privacy & Security",
        html!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            group(
                "Enhanced Tracking Protection",
                html!(
                    r#"<div class="choices">
        {}
        {}
        {}
      </div>
      <div class="subrows" data-etp-custom>
        {}
        {}
        {}
        {}
      </div>"#,
                    etp_card(
                        "standard",
                        "Standard",
                        "Balanced for protection and compatibility.",
                        &["Tracking parameters removed from links", "Click-tracking redirects undone", "AMP pages replaced with the original"]
                    ),
                    etp_card(
                        "strict",
                        "Strict",
                        "Stronger protection. A few links may break.",
                        &["Everything in Standard", "Referral and affiliate parameters removed", "Results from ad and tracking domains hidden"]
                    ),
                    etp_card("custom", "Custom", "Choose exactly what to remove.", &[]),
                    select("strip", "Remove tracking from links", &strip_options, p.str("strip"), ""),
                    check(
                        "unwrap",
                        "Undo click-tracking redirects",
                        text("Links go straight to the page instead of through Google, Facebook or Bing redirects."),
                        p.bool("unwrap")
                    ),
                    check("amp", "Replace AMP pages with the original", text("Avoids Google’s AMP cache."), p.bool("amp")),
                    check(
                        "adblock",
                        "Hide results from ad and tracking domains",
                        text("DoubleClick, Taboola, Outbrain, link shorteners with ads and similar."),
                        p.bool("adblock")
                    )
                ),
                "tracking",
                text("Cut cleans every result link before you see it. Choose Custom to pick each protection yourself.")
            ),
            group(
                "Privacy-friendly alternatives",
                frontends,
                "frontends",
                text("Rewrites result links to open-source front-ends that don’t track you. Public servers come and go; you can enter your own.")
            ),
            simple_group(
                "Website Privacy Preferences",
                html!(
                    "{}\n{}\n{}",
                    check(
                        "gpc",
                        "Tell search engines not to sell or share my data",
                        text("Sends the Global Privacy Control signal with every request Cut makes."),
                        p.bool("gpc")
                    ),
                    check("dnt", "Send a “Do Not Track” request", text("An older signal that most sites ignore."), p.bool("dnt")),
                    radios(
                        "referrer",
                        &[
                            ("none", "Don’t tell sites where you came from", "Recommended. Sites can’t see that you came from a search."),
                            ("origin", "Send only “from Cut”", "Sites see the address of this Cut server, but never your search."),
                        ],
                        p.str("referrer"),
                        true,
                        "When you open a result"
                    )
                )
            ),
            simple_group(
                "Cookies and Site Data",
                html!(
                    r#"{}
      <p class="row__desc">Cut’s only cookie holds these settings — no identifier. With every setting at its default, there is no cookie at all.</p>
      <p><button class="btn btn--sm" type="submit" form="clear-form">Clear all Cut data</button></p>"#,
                    radios(
                        "keep",
                        &[
                            ("365", "Keep my settings for a year", ""),
                            ("30", "Keep my settings for 30 days", ""),
                            ("session", "Forget my settings when I close the browser", "")
                        ],
                        p.str("keep"),
                        true,
                        ""
                    )
                )
            ),
            simple_group(
                "History",
                html!(
                    "{}\n{}",
                    check(
                        "post",
                        "Use POST requests",
                        text("Keeps searches out of the address bar and browser history. Result pages can’t be bookmarked."),
                        p.bool("post")
                    ),
                    check(
                        "hideQuery",
                        "Hide searches from page titles",
                        text("Tabs and history show “Cut Search” instead of what you searched for."),
                        p.bool("hideQuery")
                    )
                )
            ),
            simple_group(
                "Permissions",
                html!(
                    r#"<p class="row__desc">Cut never asks for your location, camera, microphone or notifications, and blocks them for good measure.</p>
      {}"#,
                    check("sound", "Play a sound when a timer ends", Html::new(), p.bool("sound"))
                )
            ),
            simple_group(
                "Images",
                check(
                    "proxyImages",
                    "Load images through Cut",
                    text("Thumbnails and previews come from Cut, so image hosts never see your IP address. Turning this off is faster but less private."),
                    p.bool("proxyImages")
                )
            ),
            group(
                "Security",
                html!(
                    r#"{}
      <p class="row__desc">{} Checks happen on Cut’s server; nothing you search is sent anywhere.</p>
      {}
      {}"#,
                    radios(
                        "safeBrowsing",
                        &[
                            ("warn", "Warn me about dangerous and deceptive sites", ""),
                            ("hide", "Hide dangerous and deceptive sites", ""),
                            ("off", "Don’t check", "")
                        ],
                        p.str("safeBrowsing"),
                        true,
                        "Deceptive content and dangerous software protection"
                    ),
                    status,
                    radios(
                        "safeDownloads",
                        &[
                            ("warn", "Warn me about suspicious torrents", "Disguised program files, malware bait and torrents flagged by Knaben."),
                            ("hide", "Hide suspicious torrents", ""),
                            ("off", "Don’t check", ""),
                        ],
                        p.str("safeDownloads"),
                        true,
                        "Dangerous downloads"
                    ),
                    radios(
                        "https",
                        &[
                            ("upgrade", "Upgrade result links to HTTPS", "Links to http:// pages open over an encrypted connection."),
                            ("mark", "Label links that don’t use HTTPS", ""),
                            ("off", "Leave links as they are", ""),
                        ],
                        p.str("https"),
                        true,
                        "HTTPS-Only Mode"
                    )
                ),
                "security",
                Html::new()
            ),
            group(
                "Security level",
                html!(r#"<div class="choices">{}</div>"#, levels),
                "",
                text("Like Tor Browser’s security levels: turn off features that could be used against you.")
            ),
            simple_group(
                "Data collection",
                html!(r#"<p class="row__desc">Cut collects nothing: no telemetry, crash reports, studies or analytics. There’s nothing to switch off.</p>"#)
            )
        ),
    )
}

fn torrents_pane(p: &Prefs) -> Html {
    let sorts = pairs(SORTS);
    let seeders = pairs(&[("0", "Show all"), ("1", "1 (hide dead torrents)"), ("5", "5"), ("20", "20")]);
    pane(
        "torrents",
        "Torrents",
        html!(
            "{}\n{}",
            simple_group(
                "Results",
                html!(
                    "{}\n{}\n{}",
                    select("torrentSort", "Sort torrents by", &sorts, p.str("torrentSort"), ""),
                    select("minSeeders", "Hide torrents with fewer seeders than", &seeders, p.str("minSeeders"), ""),
                    check("trackers", "Add public trackers to magnet links", text("Helps torrents find peers faster. Trackers can see which torrents you download."), p.bool("trackers"))
                )
            ),
            simple_group(
                "Torrent sources",
                join(torrent_sources().iter().map(|s| html!(
                    r#"<label class="row row--check" data-row><input type="checkbox" name="torrents" value="{}"{}><span class="row__text"><span class="row__label">{}</span><span class="row__desc">{}</span></span></label>"#,
                    s.id,
                    checked(p.list("torrents").iter().any(|id| id == s.id)),
                    s.name,
                    s.description
                )))
            )
        ),
    )
}

fn appearance_pane(p: &Prefs) -> Html {
    let themes: Vec<(&str, &str, &str)> = THEMES.iter().map(|t| (t.id, t.name, t.desc)).collect();
    pane(
        "appearance",
        "Appearance",
        html!(
            "{}\n{}\n{}",
            simple_group("Theme", radios("theme", &themes, p.str("theme"), true, "")),
            simple_group("Text size", radios("size", &[("s", "Small", ""), ("m", "Default", ""), ("l", "Large", "")], p.str("size"), false, "")),
            simple_group("Density", radios("density", &[("comfortable", "Comfortable", ""), ("compact", "Compact", "")], p.str("density"), false, ""))
        ),
    )
}

pub struct NetworkView {
    pub settings: NetworkSettings,
    pub description: String,
    pub can_manage: bool,
    pub token_allowed: bool,
    pub fixed: bool,
    pub errors: Vec<String>,
}

fn notice_text(key: &str) -> &'static str {
    match key {
        "saved" => "Settings saved.",
        "cleared" => "All Cut data on this device was cleared.",
        "import:ok" => "Settings imported.",
        "network:saved" => "Connection settings saved.",
        "network:denied" => "Connection settings can only be changed on the computer running Cut.",
        "network:unsaved" => "Connection settings are in use, but Cut couldn’t write them to data/network.json, so they’ll reset when Cut restarts.",
        _ => "",
    }
}

/// After a save the page lands on this pane, so its notices are shown here.
fn connection_pane(network: &NetworkView, status: &str) -> Html {
    let s = &network.settings;
    let locked = network.fixed || (!network.can_manage && !network.token_allowed);
    let status_text = notice_text(&format!("network:{status}"));
    let locked_text = if network.fixed && s.mode == "tor" {
        "This Cut Search belongs to a Cut Browser Tor window, so its searches always go through Tor."
    } else if network.fixed {
        "This Cut Search’s connection is set by whoever started it."
    } else {
        "These settings apply to the whole server, so they can only be changed on the computer running Cut."
    };
    let input = |name: &str, value: &str, attrs: Html| html!(r#"<input name="{}" value="{}"{}>"#, name, value, attrs);
    let proxy_types = [("http", "HTTP"), ("https", "HTTPS"), ("socks4", "SOCKS v4"), ("socks5", "SOCKS v5")];
    let timeouts = pairs(&[
        ("auto", "Automatic (longer over Tor)"),
        ("3", "3 seconds"),
        ("5", "5 seconds"),
        ("8", "8 seconds"),
        ("12", "12 seconds"),
        ("20", "20 seconds"),
    ]);
    pane(
        "connection",
        "Connection",
        html!(
            r#"<form class="netform" method="post" action="/settings/network" data-network>
      <input type="hidden" name="_full" value="1">
      {}
      <p class="notice notice--quiet">Currently: <strong>{}</strong></p>
      {}
      {}
      <fieldset class="netform__body"{}>
        {}
        {}
        {}
        {}
        <p class="actions">
          <button class="btn btn--primary" type="submit">Save connection settings</button>
          <button class="btn" type="button" data-network-test>Test connection</button>
          <span class="actions__status" data-network-status role="status" aria-live="polite"></span>
        </p>
      </fieldset>
    </form>"#,
            when(
                !status_text.is_empty(),
                html!(r#"<p class="{}">{}</p>"#, if status == "denied" || status == "unsaved" { "notice notice--warn" } else { "notice" }, status_text)
            ),
            network.description,
            when(
                !network.errors.is_empty(),
                html!(r#"<ul class="notice notice--error">{}</ul>"#, join(network.errors.iter().map(|e| html!("<li>{}</li>", e))))
            ),
            when(locked, html!(r#"<p class="notice">{}</p>"#, locked_text)),
            when(locked, html!(" disabled")),
            simple_group(
                "Connection settings",
                html!(
                    r#"<fieldset class="radios radios--stacked" data-row>
            <legend class="row__label">How Cut connects to search engines</legend>
            <label class="radio"><input type="radio" name="mode" value="direct"{}><span class="row__text"><span>No proxy</span></span></label>
            <label class="radio"><input type="radio" name="mode" value="system"{}><span class="row__text"><span>Use system proxy settings</span><span class="row__desc">From the HTTP_PROXY, HTTPS_PROXY and NO_PROXY environment variables.</span></span></label>
            <label class="radio"><input type="radio" name="mode" value="manual"{}><span class="row__text"><span>Manual proxy configuration</span></span></label>
            <div class="subrows" data-mode-panel="manual">
              <div class="fields">
                <label>Type <select name="proxyType">{}</select></label>
                <label class="fields__grow">Host {}</label>
                <label>Port {}</label>
              </div>
              <div class="fields">
                <label class="fields__grow">Username {}</label>
                <label class="fields__grow">Password <input type="password" name="proxyPass" value="{}" autocomplete="new-password"></label>
              </div>
              <label class="radio"><input type="checkbox" name="remoteDns" value="1"{}><span class="row__text"><span>Proxy DNS when using SOCKS</span><span class="row__desc">Recommended. Host names are looked up by the proxy, not on this computer.</span></span></label>
            </div>
            <label class="radio"><input type="radio" name="mode" value="tor"{}><span class="row__text"><span>Tor</span><span class="row__desc">Needs Tor running on this computer: the Tor service (port 9050) or Tor Browser (port 9150).</span></span></label>
            <div class="subrows" data-mode-panel="tor">
              <div class="fields">
                <label class="fields__grow">Tor SOCKS host {}</label>
                <label>Port {}</label>
                <datalist id="tor-ports"><option value="9050">Tor service</option><option value="9150">Tor Browser</option></datalist>
              </div>
              {}
            </div>
          </fieldset>
          <div class="row row--field" data-row>
            <span class="row__text"><label class="row__label" for="f-bypass">No proxy for</label><span class="row__desc">Separate with commas. “.example.com” includes subdomains.</span></span>
            {}
          </div>"#,
                    checked(s.mode == "direct"),
                    checked(s.mode == "system"),
                    checked(s.mode == "manual"),
                    join(proxy_types.iter().map(|(v, t)| html!(r#"<option value="{}"{}>{}</option>"#, *v, selected(s.proxy_type == *v), *t))),
                    input("proxyHost", &s.proxy_host, html!(r#" placeholder="proxy.example.com" spellcheck="false" autocomplete="off""#)),
                    input("proxyPort", &s.proxy_port.to_string(), html!(r#" type="number" min="1" max="65535" class="port""#)),
                    input("proxyUser", &s.proxy_user, html!(r#" autocomplete="off" spellcheck="false""#)),
                    s.proxy_pass,
                    checked(s.remote_dns),
                    checked(s.mode == "tor"),
                    input("torHost", &s.tor_host, html!(r#" spellcheck="false""#)),
                    input("torPort", &s.tor_port.to_string(), html!(r#" type="number" min="1" max="65535" class="port" list="tor-ports""#)),
                    radios(
                        "isolation",
                        &[
                            ("search", "New circuit for every search", "Engines can’t link one search to the next. Slightly slower."),
                            ("session", "Change circuit every 10 minutes", ""),
                            ("none", "Share one circuit", "Tor still changes circuits on its own schedule."),
                        ],
                        &s.isolation,
                        true,
                        "Circuits"
                    ),
                    input("bypass", &s.bypass, html!(r#" id="f-bypass" spellcheck="false""#))
                )
            ),
            simple_group(
                "DNS over HTTPS",
                html!(
                    r#"{}
          <div class="fields">
            <label>Provider <select name="dohProvider">{}</select></label>
            <label class="fields__grow">Custom address {}</label>
          </div>
          <p class="row__desc">Applies to direct connections. With a proxy or Tor, look-ups happen at the proxy.</p>"#,
                    radios(
                        "doh",
                        &[
                            ("off", "Off", "Use this computer’s normal DNS."),
                            ("fallback", "Default protection", "Look up engines over HTTPS; use normal DNS only if that fails."),
                            ("strict", "Max protection", "Always use DNS over HTTPS. If it fails, the search fails."),
                        ],
                        &s.doh,
                        true,
                        ""
                    ),
                    join(DOH_PROVIDERS.iter().map(|c| html!(r#"<option value="{}"{}>{}</option>"#, c.id, selected(s.doh_provider == c.id), c.name))),
                    input("dohUrl", &s.doh_url, html!(r#" type="url" placeholder="https://dns.example/dns-query" spellcheck="false""#))
                )
            ),
            simple_group(
                "Identity and timeouts",
                html!(
                    r#"<div class="fields">
            <label>User agent sent to engines <select name="userAgent">{}</select></label>
            <label class="fields__grow">Custom user agent {}</label>
          </div>
          {}"#,
                    join(USER_AGENTS.iter().map(|c| html!(r#"<option value="{}"{}>{}</option>"#, c.id, selected(s.user_agent == c.id), c.name))),
                    input("customUserAgent", &s.custom_user_agent, html!(r#" spellcheck="false""#)),
                    select("timeout", "Wait for each engine", &timeouts, &s.timeout, "")
                )
            ),
            when(
                !network.can_manage && network.token_allowed,
                html!(
                    r#"<div class="row row--field"><label class="row__label" for="f-token">Admin token</label><input id="f-token" type="password" name="admin_token" autocomplete="off"></div>"#
                )
            )
        ),
    )
}

fn data_pane(code: &str, cookie: &str, import_invalid: bool) -> Html {
    pane(
        "data",
        "Your data",
        html!(
            "{}\n{}",
            group(
                "Settings code",
                html!(
                    r#"<div class="row row--area" data-row>
        <label class="row__label" for="f-code">Your settings as a code</label>
        <textarea id="f-code" rows="2" readonly spellcheck="false" data-code>{}</textarea>
        <p><button class="btn btn--sm" type="button" data-copy-from="[data-code]" data-copy-label="Settings code copied">Copy code</button></p>
      </div>
      <form class="row row--area" method="post" action="/settings/import" data-row>
        <label class="row__label" for="f-import">Paste a code from another device</label>
        <textarea id="f-import" name="code" rows="2" spellcheck="false" placeholder="cut1.…"></textarea>
        <p><button class="btn btn--sm" type="submit">Import settings</button> {}</p>
      </form>"#,
                    code,
                    when(import_invalid, html!(r#"<span class="warning">That isn’t a valid settings code.</span>"#))
                ),
                "",
                text("Move your settings to another browser without an account. The code contains only your settings.")
            ),
            simple_group(
                "Stored on this device",
                html!(
                    r#"{}
      <p><button class="btn btn--sm" type="submit" form="clear-form">Clear all Cut data</button></p>"#,
                    if cookie.is_empty() {
                        html!(r#"<p class="row__desc">Nothing. Your settings are all at their defaults, so Cut doesn’t store a cookie.</p>"#)
                    } else {
                        html!(r#"<pre class="cookie">{}</pre>"#, cookie)
                    }
                )
            )
        ),
    )
}

#[derive(Default)]
pub struct Notice {
    pub saved: bool,
    pub cleared: bool,
    /// "ok" or "invalid"
    pub import: String,
    pub network: String,
    pub return_to: String,
}

pub struct SettingsView<'a> {
    pub notice: &'a Notice,
    pub code: String,
    pub cookie: String,
    pub threats: ThreatStatus,
    pub network: NetworkView,
}

pub fn settings_page(ctx: &Ctx, view: &SettingsView) -> Html {
    let p = &ctx.prefs;
    let n = view.notice;
    let message = if n.saved {
        notice_text("saved")
    } else if n.cleared {
        notice_text("cleared")
    } else if n.import == "ok" {
        notice_text("import:ok")
    } else {
        ""
    };
    let nav = [
        ("general", "General"),
        ("search", "Search"),
        ("privacy", "Privacy & Security"),
        ("torrents", "Torrents"),
        ("appearance", "Appearance"),
        ("connection", "Connection"),
        ("data", "Your data"),
    ];
    page(
        ctx,
        &PageOptions::new("Settings · Cut Search", "doc-page prefs-page"),
        html!(
            r##"{}
<div class="prefs wrap">
  <aside class="prefs__side">
    <input class="prefs__find" type="search" placeholder="Find in settings" aria-label="Find in settings" data-prefs-find>
    <nav class="prefs__nav" aria-label="Settings sections">{}</nav>
  </aside>
  <main class="prefs__main" id="main">
    {}
    <p class="prefs__empty" data-prefs-empty hidden>No settings match your search.</p>
    <form method="post" action="/settings" data-settings>
      <input type="hidden" name="_full" value="1">
      {}
      {}
      {}
      {}
      {}
      {}
      <div class="prefs__bar">
        <button class="btn btn--primary" type="submit">Save</button>
        <button class="btn" type="submit" name="reset" value="1">Reset to defaults</button>
        <span class="actions__status" data-settings-status role="status" aria-live="polite"></span>
      </div>
    </form>
    {}
    {}
  </main>
</div>
<form id="clear-form" method="post" action="/settings/clear" hidden></form>"##,
            topbar(ctx, false),
            join(nav.iter().map(|(id, name)| html!(r##"<a href="#{}">{}</a>"##, *id, *name))),
            when(!message.is_empty(), html!(r#"<p class="notice">{}</p>"#, message)),
            when(!n.return_to.is_empty(), html!(r#"<input type="hidden" name="return" value="{}">"#, n.return_to)),
            general_pane(p),
            search_pane(p),
            privacy_pane(p, &view.threats),
            torrents_pane(p),
            appearance_pane(p),
            connection_pane(&view.network, &n.network),
            data_pane(&view.code, &view.cookie, n.import == "invalid")
        ),
    )
}
