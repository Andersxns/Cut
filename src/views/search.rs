//! Results pages.

use std::collections::BTreeMap;

use super::answers::{answer_card, infobox_view};
use super::icons::{icon, icon_with};
use super::layout::{PageOptions, document_end, document_start, topbar};
use crate::answers::Answer;
use crate::answers::infobox::Infobox;
use crate::ctx::{Ctx, Override, plain_search_url, search_url};
use crate::engines::media::{IMAGE_FILTERS, VIDEO_FILTERS};
use crate::engines::onion::AHMIA_ONION;
use crate::engines::torrents::CATEGORIES;
use crate::engines::{ImageHit, NewsHit, OnionHit, VideoHit, engine_name, source_short};
use crate::html;
use crate::net::client::describe_error;
use crate::prefs::{REGIONS, SAFE_LEVELS, TIME_RANGES};
use crate::privacy::Checked;
use crate::proxy::image_src;
use crate::search::run::SourceStatus;
use crate::search::torrents::{SORTS, Torrent};
use crate::search::web::MergedWeb;
use crate::util::html::{Html, cx, join, when};
use crate::util::text::{format_bytes, format_compact, format_date, format_number, highlight, iso_string, now_ms, time_ago, tokenize, truncate};
use crate::util::url::{breadcrumb, hostname, url_key};

pub enum Items {
    Web(Vec<Checked<MergedWeb>>),
    Torrents(Vec<Torrent>),
    Images(Vec<Checked<ImageHit>>),
    News(Vec<Checked<NewsHit>>),
    Videos(Vec<Checked<VideoHit>>),
    Onion(Vec<Checked<OnionHit>>),
}

impl Items {
    pub fn is_empty(&self) -> bool {
        match self {
            Items::Web(l) => l.is_empty(),
            Items::Torrents(l) => l.is_empty(),
            Items::Images(l) => l.is_empty(),
            Items::News(l) => l.is_empty(),
            Items::Videos(l) => l.is_empty(),
            Items::Onion(l) => l.is_empty(),
        }
    }
    pub fn empty(kind: &str) -> Self {
        match kind {
            "torrents" => Items::Torrents(vec![]),
            "images" => Items::Images(vec![]),
            "news" => Items::News(vec![]),
            "videos" => Items::Videos(vec![]),
            "onion" => Items::Onion(vec![]),
            _ => Items::Web(vec![]),
        }
    }
}

pub struct SearchData {
    pub items: Items,
    pub sources: Vec<SourceStatus>,
    pub ms: u64,
    pub has_more: bool,
    pub error: bool,
    pub counts: BTreeMap<String, usize>,
    pub answer: Option<Answer>,
    pub infobox: Option<Infobox>,
    pub related: Vec<String>,
    pub unavailable: bool,
    pub refused: bool,
}

impl SearchData {
    pub fn new(items: Items) -> Self {
        SearchData {
            items,
            sources: vec![],
            ms: 0,
            has_more: false,
            error: false,
            counts: BTreeMap::new(),
            answer: None,
            infobox: None,
            related: vec![],
            unavailable: false,
            refused: false,
        }
    }
    pub fn failed(kind: &str) -> Self {
        SearchData { error: true, ..SearchData::new(Items::empty(kind)) }
    }
}

fn cat_name(id: &str) -> &'static str {
    match id {
        "all" => "All",
        "video" => "Video",
        "audio" => "Audio",
        "apps" => "Software",
        "games" => "Games",
        "books" => "Books",
        "anime" => "Anime",
        "xxx" => "Adult",
        _ => "Other",
    }
}

fn target_attr(ctx: &Ctx) -> Html {
    when(ctx.prefs.bool("newTab"), html!(r#" target="_blank""#))
}

/// "Origin only" referrers need links without noreferrer.
fn rel(ctx: &Ctx) -> &'static str {
    if ctx.prefs.str("referrer") == "origin" { "noopener" } else { "noopener noreferrer" }
}

fn hl(text: &str, ctx: &Ctx) -> Html {
    if ctx.prefs.bool("bold") { highlight(text, &ctx.terms) } else { html!("{}", text) }
}

fn favicon(host: &str, ctx: &Ctx) -> Html {
    if !ctx.fx.favicons || host.is_empty() {
        return Html::new();
    }
    html!(r#"<img class="favicon" src="/fav/{}" alt="" width="16" height="16" loading="lazy" decoding="async">"#, host)
}

/// Short relative age for dense tables: "3d", "5mo", "2y".
fn short_age(ts: i64) -> String {
    if ts == 0 {
        return "—".into();
    }
    let days = (now_ms() - ts) as f64 / 86_400_000.0;
    let round = |x: f64| (x + 0.5).floor() as i64;
    if days < 1.0 {
        format!("{}h", round(days * 24.0).max(1))
    } else if days < 31.0 {
        format!("{}d", round(days))
    } else if days < 365.0 {
        format!("{}mo", round(days / 30.4))
    } else {
        format!("{}y", (days / 365.0).floor() as i64)
    }
}

fn set(key: &'static str, value: impl Into<String>) -> Override<'static> {
    (key, Some(value.into()))
}

fn unset(key: &'static str) -> Override<'static> {
    (key, None)
}

/// Some(value) unless empty.
fn opt(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

// ---------- Filters ----------

struct DdOption {
    label: String,
    href: String,
    selected: bool,
}

fn dropdown(label: &str, value: &str, options: Vec<DdOption>, active: bool, filterable: bool) -> Html {
    html!(
        r#"<details class="{}" data-dd{}>
    <summary class="dd__btn">{}{}{}</summary>
    <div class="dd__menu" role="menu">
      {}
    </div>
  </details>"#,
        cx(&["dd", if active { "is-active" } else { "" }]),
        when(filterable, html!(" data-dd-filter")),
        when(!label.is_empty(), html!(r#"<span class="dd__label">{}:</span> "#, label)),
        value,
        icon_with("chevronDown", "dd__caret"),
        join(options.iter().map(|o| html!(
            r#"<a class="{}" role="menuitemradio" aria-checked="{}" href="{}" rel="nofollow">{}</a>"#,
            cx(&["dd__item", if o.selected { "is-on" } else { "" }]),
            if o.selected { "true" } else { "false" },
            o.href,
            o.label
        )))
    )
}

fn options_for(ctx: &Ctx, param: &'static str, list: &[(&str, &str)], current: &str) -> Vec<DdOption> {
    list.iter()
        .map(|(id, label)| DdOption { label: label.to_string(), href: search_url(ctx, &[(param, opt(id)), unset("p")], true), selected: *id == current })
        .collect()
}

fn filter_bar(ctx: &Ctx) -> Html {
    let mut items: Vec<Html> = Vec::new();
    // Onion sites have no region.
    if ctx.kind != "onion" {
        items.push(dropdown(
            "",
            ctx.region.name,
            REGIONS
                .iter()
                .map(|r| DdOption { label: r.name.into(), href: search_url(ctx, &[set("kl", r.code), unset("p")], true), selected: r.code == ctx.region.code })
                .collect(),
            ctx.region.code != "wt-wt",
            true,
        ));
    }
    items.push(dropdown(
        "Safe search",
        SAFE_LEVELS.iter().find(|s| s.id == ctx.safe).map(|s| s.name).unwrap_or("Moderate"),
        SAFE_LEVELS
            .iter()
            .map(|s| DdOption { label: s.name.into(), href: search_url(ctx, &[set("kp", s.id), unset("p")], true), selected: s.id == ctx.safe })
            .collect(),
        ctx.safe != "moderate",
        false,
    ));
    if matches!(ctx.kind, "web" | "news" | "torrents" | "onion") {
        let ranges: Vec<&(&str, &str)> = TIME_RANGES.iter().filter(|(id, _)| ctx.kind != "news" || *id != "y").collect();
        items.push(dropdown(
            "",
            TIME_RANGES.iter().find(|(id, _)| *id == ctx.time).map(|(_, n)| *n).unwrap_or("Any time"),
            ranges
                .iter()
                .map(|(id, name)| DdOption { label: name.to_string(), href: search_url(ctx, &[("df", opt(id)), unset("p")], true), selected: *id == ctx.time })
                .collect(),
            !ctx.time.is_empty(),
            false,
        ));
    }
    let type_filters = match ctx.kind {
        "images" => IMAGE_FILTERS,
        "videos" => VIDEO_FILTERS,
        _ => &[],
    };
    for f in type_filters {
        let current = ctx.filters.get(f.key).map(String::as_str).unwrap_or("");
        let value = f.options.iter().find(|(id, _)| *id == current).map(|(_, n)| *n).unwrap_or(f.options[0].1);
        items.push(dropdown("", value, options_for(ctx, f.param, f.options, current), !current.is_empty(), false));
    }
    if ctx.kind == "news" {
        let newest = ctx.sort == "newest";
        items.push(dropdown(
            "Sort",
            if newest { "Newest" } else { "Relevance" },
            options_for(ctx, "sort", &[("", "Relevance"), ("newest", "Newest")], if newest { "newest" } else { "" }),
            newest,
            false,
        ));
    }
    if ctx.kind == "torrents" {
        items.push(dropdown(
            "Sort",
            SORTS.iter().find(|(id, _)| *id == ctx.sort).map(|(_, n)| *n).unwrap_or(""),
            SORTS
                .iter()
                .map(|(id, name)| DdOption {
                    label: name.to_string(),
                    href: search_url(ctx, &[("sort", if *id == ctx.default_sort { None } else { opt(id) }), unset("p")], true),
                    selected: *id == ctx.sort,
                })
                .collect(),
            ctx.sort != "best",
            false,
        ));
    }
    let has_type_filters = ctx.kind != "torrents" && ctx.type_params.iter().any(|(_, v)| !v.is_empty());
    html!(
        r#"<div class="filters wrap">{}{}</div>"#,
        items,
        when(has_type_filters, html!(r#"<a class="filters__reset" href="{}">Clear filters</a>"#, search_url(ctx, &[], false)))
    )
}

// ---------- Shared bits ----------

fn skeleton(kind: &str) -> Html {
    if kind == "images" || kind == "videos" {
        return html!(r#"<div class="sk-grid">{}</div>"#, join((0..12).map(|_| html!(r#"<span class="sk sk-block"></span>"#))));
    }
    html!(
        r#"<div class="sk-list">{}</div>"#,
        join((0..5).map(|_| html!(r#"<div class="sk-row"><span class="sk sk-a"></span><span class="sk sk-b"></span><span class="sk sk-c"></span></div>"#)))
    )
}

fn more_button(ctx: &Ctx, has_more: bool, label: &str) -> Html {
    if !has_more {
        return Html::new();
    }
    html!(
        r#"<div class="more"><a class="btn btn--more" href="{}" data-more rel="nofollow"><span>{}</span></a></div>"#,
        search_url(ctx, &[set("p", (ctx.page + 1).to_string())], true),
        label
    )
}

fn empty_state(ctx: &Ctx, data: &SearchData) -> Html {
    let failed = data.error || (!data.sources.is_empty() && data.sources.iter().all(|s| !s.ok));
    let none = !data.error && data.sources.is_empty();
    let alternatives: Vec<(&str, String)> = match ctx.kind {
        "onion" => vec![],
        "torrents" => vec![("The Pirate Bay", format!("!tpb {}", ctx.query)), ("Internet Archive", format!("!ia {}", ctx.query))],
        _ => vec![("Google", format!("{} !g", ctx.query)), ("Bing", format!("{} !b", ctx.query)), ("Wikipedia", format!("{} !w", ctx.query))],
    };
    let retry = search_url(ctx, &[], true);
    let message = if none {
        html!(r#"<p><strong>No sources are enabled.</strong> Turn some on in <a href="/settings">Settings</a>.</p>"#)
    } else if failed && ctx.kind == "onion" {
        html!(
            r#"<p><strong>Ahmia, the onion search engine, didn’t answer.</strong> Onion services can be slow to reach. <a href="{}">Try again</a></p>"#,
            retry
        )
    } else if failed && ctx.network.mode != "direct" {
        html!(
            r#"<p><strong>None of the sources responded.</strong> Cut is set to connect {}. Make sure it’s running, or check <a href="/settings#connection">connection settings</a>. <a href="{}">Try again</a></p>"#,
            if ctx.network.mode == "tor" { "through Tor" } else { "through a proxy" },
            retry
        )
    } else if failed {
        html!(r#"<p><strong>None of the sources responded.</strong> This is usually temporary. <a href="{}">Try again</a></p>"#, retry)
    } else {
        html!(
            r#"<p>No results found for <strong>{}</strong>.</p><p class="empty__hint">Check the spelling, try fewer or different words, or remove filters.</p>"#,
            ctx.query
        )
    };
    html!(
        r#"<div class="empty">
    {}
    {}
  </div>"#,
        message,
        when(
            !alternatives.is_empty(),
            html!(
                r#"<p class="empty__hint">Search elsewhere: {}</p>"#,
                join(alternatives.iter().enumerate().map(|(i, (name, query))| html!(
                    r#"{}<a href="{}">{}</a>"#,
                    if i > 0 { " · " } else { "" },
                    plain_search_url(query),
                    *name
                )))
            )
        )
    )
}

// ---------- Web ----------

/// Warnings from dangerous-site protection and HTTPS-only mode.
fn link_labels(threat: Option<&str>, insecure: bool) -> Html {
    html!(
        "{}{}",
        match threat {
            Some(kind) => html!(r#"<span class="label label--danger">{}</span>"#, if kind == "phishing" { "Deceptive site" } else { "Dangerous site" }),
            None => Html::new(),
        },
        when(insecure, html!(r#"<span class="label label--warn" title="This link doesn’t use HTTPS">Not secure</span>"#))
    )
}

fn threat_warning(threat: Option<&str>) -> Html {
    match threat {
        Some(kind) => html!(
            r#"<p class="warning">Cut’s blocklists list this site as {}. <a href="/settings#security">Protection settings</a></p>"#,
            if kind == "phishing" { "a phishing site that may try to steal passwords or payment details" } else { "a source of malware" }
        ),
        None => Html::new(),
    }
}

fn web_result(r: &Checked<MergedWeb>, ctx: &Ctx) -> Html {
    let (host, parts) = breadcrumb(&r.url);
    html!(
        r#"<li class="{}" data-key="{}">
    <div class="result__url">{}<span class="result__host">{}</span>{}{}{}</div>
    <h2 class="result__title"><a href="{}" rel="{}"{} data-result-link>{}</a></h2>
    {}
    {}
  </li>"#,
        cx(&["result", if r.threat.is_some() { "result--danger" } else { "" }]),
        r.item.key,
        favicon(&host, ctx),
        host,
        join(parts.iter().map(|p| html!(r#"<span class="result__path"> › {}</span>"#, p))),
        when(r.item.official, html!(r#"<span class="label">Official site</span>"#)),
        link_labels(r.threat, r.insecure),
        r.url,
        rel(ctx),
        target_attr(ctx),
        r.item.title,
        threat_warning(r.threat),
        when(!r.item.snippet.is_empty(), html!(r#"<p class="result__snippet">{}</p>"#, hl(&truncate(&r.item.snippet, 300), ctx)))
    )
}

fn related(ctx: &Ctx, phrases: &[String]) -> Html {
    let own = tokenize(&ctx.query);
    let words = |phrase: &str| {
        // Split keeping the spaces, bolding the words the search didn't have.
        let mut out = Html::new();
        let mut word = String::new();
        let flush = |word: &mut String, out: &mut Html| {
            if !word.is_empty() {
                if own.contains(&word.to_lowercase()) {
                    out.push(&word.as_str());
                } else {
                    out.push(&html!("<b>{}</b>", word.as_str()));
                }
                word.clear();
            }
        };
        for c in phrase.chars() {
            if c.is_whitespace() {
                flush(&mut word, &mut out);
                out.push(&c);
            } else {
                word.push(c);
            }
        }
        flush(&mut word, &mut out);
        out
    };
    html!(
        r#"<section class="related" aria-labelledby="related-title">
    <h2 class="related__title" id="related-title">Related searches</h2>
    <ul class="related__list">
      {}
    </ul>
  </section>"#,
        join(phrases.iter().map(|p| html!(r#"<li><a href="{}">{}</a></li>"#, search_url(ctx, &[set("q", p.as_str()), unset("p")], true), words(p))))
    )
}

/// Says so when an engine you gave an API key to turns the key down or has
/// run out of searches, instead of leaving it out silently.
fn key_notice(ctx: &Ctx, data: &SearchData) -> Html {
    let engine = if ctx.page == 1 { data.sources.iter().find(|s| s.error == "key" || s.error == "quota") } else { None };
    let Some(engine) = engine else { return Html::new() };
    html!(
        r#"<p class="notice notice--warn">{} {}{}</p>"#,
        engine.name,
        describe_error(engine.error),
        if engine.error == "key" {
            html!(r#". <a href="/settings#engines">Check it in Settings</a>."#)
        } else {
            html!(", so your other engines answered this search.")
        }
    )
}

fn web_content(ctx: &Ctx, data: &SearchData, results: &[Checked<MergedWeb>]) -> Html {
    let answer = data.answer.as_ref().map(answer_card).unwrap_or_default();
    if results.is_empty() {
        return html!("{}{}{}", key_notice(ctx, data), answer, empty_state(ctx, data));
    }
    html!(
        r#"{}{}
    <ol class="results" data-results>{}</ol>
    {}
    {}"#,
        key_notice(ctx, data),
        answer,
        join(results.iter().map(|r| web_result(r, ctx))),
        more_button(ctx, data.has_more, "More results"),
        when(!data.related.is_empty(), related(ctx, &data.related))
    )
}

// ---------- Torrents ----------

fn sort_header(ctx: &Ctx, label: &str, sort_id: &str, class: &str) -> Html {
    let on = ctx.sort == sort_id;
    html!(
        r#"<th class="{}"{}><a href="{}" rel="nofollow">{}{}</a></th>"#,
        class,
        when(on, html!(r#" aria-sort="descending""#)),
        search_url(ctx, &[("sort", if sort_id == ctx.default_sort { None } else { opt(sort_id) }), unset("p")], true),
        label,
        if on { " ▾" } else { "" }
    )
}

fn torrent_row(t: &Torrent, ctx: &Ctx) -> Html {
    let sources = t.sources.iter().map(|s| source_short(s.id)).collect::<Vec<_>>().join(", ");
    html!(
        r#"<tr class="torrent" data-key="{}">
    <td class="tt-name">
      <details class="torrent__details">
        <summary><span class="torrent__title">{}</span></summary>
        <dl class="tinfo">
          <dt>Info hash</dt><dd><code>{}</code> <button class="linkbtn" type="button" data-copy="{}" data-copy-label="Info hash copied">Copy</button></dd>
          {}
          {}
          {}
          {}
          <dt>Found on</dt><dd>{}</dd>
        </dl>
      </details>
      <div class="tt-sub">{} · {}{}{}</div>
    </td>
    <td class="tt-size">{}</td>
    <td class="tt-age" title="{}">{}</td>
    {}
    <td class="tt-act">
      <a class="iconbtn iconbtn--sm" href="{}" data-magnet title="Magnet link" aria-label="Magnet link">{}</a>
      <button class="iconbtn iconbtn--sm" type="button" data-copy="{}" data-copy-label="Magnet link copied" title="Copy magnet link" aria-label="Copy magnet link">{}</button>
      {}
    </td>
  </tr>"#,
        t.hash,
        t.name,
        t.hash,
        t.hash,
        when(!t.uploader.is_empty(), html!("<dt>Uploader</dt><dd>{}{}</dd>", t.uploader, if t.trusted { " (trusted)" } else { "" })),
        when(t.date != 0, html!("<dt>Added</dt><dd>{}</dd>", format_date(t.date))),
        match t.files {
            Some(n) if n > 0 => html!("<dt>Files</dt><dd>{}</dd>", format_number(n as f64)),
            _ => Html::new(),
        },
        when(t.webseed, html!("<dt>Availability</dt><dd>Web-seeded by the Internet Archive; downloads even with no peers.</dd>")),
        join(t.sources.iter().enumerate().map(|(i, s)| {
            let name = engine_name(s.id);
            html!(
                r#"{}<a href="{}" rel="{}"{}>{}</a>{}"#,
                if i > 0 { ", " } else { "" },
                s.url,
                rel(ctx),
                target_attr(ctx),
                name.as_str(),
                when(!s.via.is_empty() && s.via != name, html!(" (via {})", s.via))
            )
        })),
        cat_name(&t.category),
        sources,
        if t.trusted { " · Trusted" } else { "" },
        match t.risk {
            Some(risk) => html!(r#"<span class="label label--danger" title="{}">Suspicious: {}</span>"#, risk, risk.to_lowercase()),
            None => Html::new(),
        },
        Some(format_bytes(t.size)).filter(|s| !s.is_empty()).unwrap_or_else(|| "—".into()),
        if t.date != 0 { format_date(t.date) } else { String::new() },
        short_age(t.date),
        match t.seeders {
            Some(seeders) => html!(
                r#"<td class="tt-num seeds">{}</td><td class="tt-num tt-leech peers">{}</td>"#,
                format_number(seeders as f64),
                format_number(t.leechers.unwrap_or(0) as f64)
            ),
            None => html!(r#"<td class="tt-num tt-na">{}</td><td class="tt-num tt-leech"></td>"#, if t.webseed { "Web seed" } else { "—" }),
        },
        t.magnet,
        icon("magnet"),
        t.magnet,
        icon("copy"),
        when(
            !t.torrent_url.is_empty(),
            html!(
                r#"<a class="iconbtn iconbtn--sm" href="{}" rel="{}" title="Download .torrent file" aria-label="Download .torrent file">{}</a>"#,
                t.torrent_url,
                rel(ctx),
                icon("download")
            )
        )
    )
}

fn torrents_content(ctx: &Ctx, data: &SearchData, results: &[Torrent]) -> Html {
    let count = |id: &str| data.counts.get(id).copied().unwrap_or(0);
    let cats: Vec<&str> =
        CATEGORIES.iter().filter(|c| (!c.adult || ctx.safe == "off") && (c.id == "all" || count(c.id) > 0 || c.id == ctx.cat)).map(|c| c.id).collect();
    let cat_bar = html!(
        r#"<nav class="cats" aria-label="Category">
    {}
  </nav>"#,
        join(cats.iter().map(|id| html!(
            r#"<a class="{}" href="{}"{}>{} <span class="cat__n">{}</span></a>"#,
            cx(&["cat", if ctx.cat == *id { "is-on" } else { "" }]),
            search_url(ctx, &[("cat", if *id == "all" { None } else { opt(id) }), unset("p")], true),
            when(ctx.cat == *id, html!(r#" aria-current="true""#)),
            cat_name(id),
            format_number(count(id) as f64)
        )))
    );
    if results.is_empty() {
        return html!("{}{}", cat_bar, empty_state(ctx, data));
    }
    html!(
        r#"{}
    <table class="ttable">
      <thead><tr>
        {}
        {}
        {}
        {}
        <th class="tt-num tt-leech">Leech</th>
        <th class="tt-act"><span class="sr-only">Links</span></th>
      </tr></thead>
      <tbody data-results>{}</tbody>
    </table>
    {}"#,
        cat_bar,
        sort_header(ctx, "Name", "best", "tt-name"),
        sort_header(ctx, "Size", "largest", "tt-size"),
        sort_header(ctx, "Age", "newest", "tt-age"),
        sort_header(ctx, "Seed", "seeders", "tt-num"),
        join(results.iter().map(|t| torrent_row(t, ctx))),
        more_button(ctx, data.has_more, "More torrents")
    )
}

// ---------- Images ----------

fn aspect_class(w: u32, h: u32) -> String {
    let ratio = if w > 0 && h > 0 { w as f64 / h as f64 } else { 1.5 };
    format!("r{}", ((ratio * 10.0 + 0.5).floor() as i64).clamp(5, 25))
}

fn image_tile(img: &Checked<ImageHit>, ctx: &Ctx) -> Html {
    let dims = if img.width > 0 { format!(" · {}×{}", img.width, img.height) } else { String::new() };
    if !ctx.fx.images {
        return html!(
            r#"<li class="textlist__item" data-key="{}"><a href="{}" rel="{}"{}>{}</a> <span class="textlist__meta">{}{} · <a href="{}" rel="{}"{}>image file</a></span></li>"#,
            img.image,
            img.url,
            rel(ctx),
            target_attr(ctx),
            if img.title.is_empty() { img.domain.as_str() } else { img.title.as_str() },
            img.domain,
            dims,
            img.image,
            rel(ctx),
            target_attr(ctx)
        );
    }
    let thumb = image_src(if img.thumbnail.is_empty() { &img.image } else { &img.thumbnail }, &ctx.fx);
    html!(
        r#"<a class="{}" href="{}" rel="{}" data-key="{}" data-tile
      data-full="{}" data-thumb="{}" data-src="{}" data-title="{}" data-domain="{}" data-w="{}" data-h="{}">
    <img src="{}" alt="{}" loading="lazy" decoding="async">
    <span class="tile__cap">{}{}</span>
  </a>"#,
        cx(&["tile", &aspect_class(img.width, img.height), if img.threat.is_some() { "tile--danger" } else { "" }]),
        img.url,
        rel(ctx),
        img.image,
        image_src(&img.image, &ctx.fx),
        thumb,
        img.image,
        img.title,
        img.domain,
        img.width,
        img.height,
        thumb,
        img.title,
        img.domain,
        dims
    )
}

fn images_content(ctx: &Ctx, data: &SearchData, results: &[Checked<ImageHit>]) -> Html {
    if results.is_empty() {
        return empty_state(ctx, data);
    }
    let tiles = join(results.iter().map(|img| image_tile(img, ctx)));
    if !ctx.fx.images {
        return html!(
            r#"<p class="notice">Images aren’t loaded at the Safest security level. <a href="/settings#security">Change it</a></p>
      <ol class="textlist" data-results>{}</ol>{}"#,
            tiles,
            more_button(ctx, data.has_more, "More images")
        );
    }
    html!(r#"<div class="igrid" data-results>{}</div>{}"#, tiles, more_button(ctx, data.has_more, "More images"))
}

fn lightbox() -> Html {
    html!(
        r##"<dialog class="lightbox" id="lightbox" aria-label="Image preview">
    <div class="lightbox__stage">
      <button class="lightbox__nav lightbox__nav--prev" type="button" data-lb-prev aria-label="Previous image">{}</button>
      <img class="lightbox__img" data-lb-img alt="">
      <button class="lightbox__nav lightbox__nav--next" type="button" data-lb-next aria-label="Next image">{}</button>
    </div>
    <aside class="lightbox__info">
      <button class="iconbtn lightbox__close" type="button" data-lb-close aria-label="Close">{}</button>
      <h2 class="lightbox__title" data-lb-title></h2>
      <p class="lightbox__meta"><span data-lb-domain></span> <span data-lb-dims></span></p>
      <p class="lightbox__links"><a data-lb-page href="#" rel="noopener noreferrer">Visit page</a> · <a data-lb-src href="#" rel="noopener noreferrer">View image</a></p>
    </aside>
  </dialog>"##,
        icon("chevronLeft"),
        icon("chevronRight"),
        icon("x")
    )
}

// ---------- News ----------

fn news_item(n: &Checked<NewsHit>, ctx: &Ctx) -> Html {
    let host = hostname(&n.url);
    html!(
        r#"<li class="story" data-key="{}">
    <div class="story__body">
      <div class="story__meta">{}<span class="story__source">{}</span>{}{}</div>
      <h2 class="story__title"><a href="{}" rel="{}"{} data-result-link>{}</a></h2>
      {}
      {}
    </div>
    {}
  </li>"#,
        url_key(&n.url),
        favicon(&host, ctx),
        n.source,
        when(n.date != 0, html!(r#" · <time datetime="{}" title="{}">{}</time>"#, iso_string(n.date), format_date(n.date), time_ago(n.date, now_ms()))),
        link_labels(n.threat, n.insecure),
        n.url,
        rel(ctx),
        target_attr(ctx),
        n.title,
        threat_warning(n.threat),
        when(!n.excerpt.is_empty(), html!(r#"<p class="story__excerpt">{}</p>"#, hl(&truncate(&n.excerpt, 240), ctx))),
        when(
            !n.image.is_empty() && ctx.fx.thumbnails,
            html!(
                r#"<a class="story__thumb" href="{}" rel="{}"{} tabindex="-1" aria-hidden="true"><img src="{}" alt="" loading="lazy" decoding="async"></a>"#,
                n.url,
                rel(ctx),
                target_attr(ctx),
                image_src(&n.image, &ctx.fx)
            )
        )
    )
}

fn news_content(ctx: &Ctx, data: &SearchData, results: &[Checked<NewsHit>]) -> Html {
    if results.is_empty() {
        return empty_state(ctx, data);
    }
    html!(r#"<ol class="news" data-results>{}</ol>{}"#, join(results.iter().map(|n| news_item(n, ctx))), more_button(ctx, data.has_more, "More news"))
}

// ---------- Videos ----------

fn video_card(v: &Checked<VideoHit>, ctx: &Ctx) -> Html {
    let meta = [
        v.uploader.clone(),
        if v.views > 0 { format!("{} views", format_compact(v.views as f64)) } else { String::new() },
        if v.date != 0 { time_ago(v.date, now_ms()) } else { String::new() },
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    if !ctx.fx.thumbnails {
        let line = [v.publisher.clone(), meta].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        return html!(
            r#"<li class="textlist__item" data-key="{}"><a href="{}" rel="{}"{} data-result-link>{}</a>{}{} <span class="textlist__meta">{}</span></li>"#,
            url_key(&v.url),
            v.url,
            rel(ctx),
            target_attr(ctx),
            v.title,
            if v.duration.is_empty() { String::new() } else { format!(" ({})", v.duration) },
            link_labels(v.threat, v.insecure),
            line
        );
    }
    html!(
        r#"<li class="vcard" data-key="{}">
    <a class="vcard__link" href="{}" rel="{}"{} data-result-link>
      <span class="vcard__thumb">{}{}</span>
      <span class="vcard__title">{}</span>
    </a>
    <p class="vcard__meta">{}{}</p>
  </li>"#,
        url_key(&v.url),
        v.url,
        rel(ctx),
        target_attr(ctx),
        when(!v.thumbnail.is_empty(), html!(r#"<img src="{}" alt="" loading="lazy" decoding="async">"#, image_src(&v.thumbnail, &ctx.fx))),
        when(!v.duration.is_empty(), html!(r#"<span class="vcard__dur">{}</span>"#, v.duration)),
        v.title,
        when(!v.publisher.is_empty(), html!("{}{}", v.publisher, if meta.is_empty() { "" } else { " · " })),
        meta
    )
}

fn videos_content(ctx: &Ctx, data: &SearchData, results: &[Checked<VideoHit>]) -> Html {
    if results.is_empty() {
        return empty_state(ctx, data);
    }
    let cards = join(results.iter().map(|v| video_card(v, ctx)));
    let list_class = if ctx.fx.thumbnails { "vgrid" } else { "textlist" };
    html!(r#"<ol class="{}" data-results>{}</ol>{}"#, list_class, cards, more_button(ctx, data.has_more, "More videos"))
}

// ---------- Onion sites ----------

// The whole address is shown, so it can be checked: copies of onion sites at
// look-alike addresses are common.
fn onion_result(r: &Checked<OnionHit>, ctx: &Ctx) -> Html {
    let (host, parts) = breadcrumb(&r.url);
    html!(
        r#"<li class="{}" data-key="{}">
    <div class="result__url">{}<span class="result__host">{}</span>{}{}</div>
    <h2 class="result__title"><a href="{}" rel="{}"{} data-result-link>{}</a></h2>
    {}
    {}
    {}
  </li>"#,
        cx(&["result", if r.threat.is_some() { "result--danger" } else { "" }]),
        url_key(&r.url),
        icon_with("onion", "result__onion"),
        host,
        join(parts.iter().map(|p| html!(r#"<span class="result__path"> › {}</span>"#, p))),
        link_labels(r.threat, r.insecure),
        r.url,
        rel(ctx),
        target_attr(ctx),
        r.title,
        threat_warning(r.threat),
        when(!r.snippet.is_empty(), html!(r#"<p class="result__snippet">{}</p>"#, hl(&truncate(&r.snippet, 300), ctx))),
        when(r.seen != 0, html!(r#"<p class="result__seen">Last seen online {}</p>"#, time_ago(r.seen, now_ms())))
    )
}

/// What a search plainly looking for sexual material involving children gets
/// instead of results.
fn abuse_refusal(ctx: &Ctx) -> Html {
    let link = |href: &str, text: &str| html!(r#"<a href="{}" rel="{}"{}>{}</a>"#, href, rel(ctx), target_attr(ctx), text);
    html!(
        r#"<div class="empty">
    <p><strong>Cut Search doesn’t search for sexual material involving children.</strong> Viewing or sharing it is a crime, and it shows real children being abused.</p>
    <p class="empty__hint">If you’ve come across such material, report it to the {} or the {}. If you’re worried about your own thoughts or behaviour, {} offers confidential help.</p>
  </div>"#,
        link("https://report.cybertip.org/", "NCMEC CyberTipline"),
        link("https://report.iwf.org.uk/", "Internet Watch Foundation"),
        link("https://www.stopitnow.org/", "Stop It Now")
    )
}

fn onion_content(ctx: &Ctx, data: &SearchData, results: &[Checked<OnionHit>]) -> Html {
    if data.unavailable {
        return html!(
            r#"<div class="empty"><p><strong>Onion sites can only be searched over Tor.</strong> Search from a Cut Browser Tor window, or connect Cut Search through Tor in <a href="/settings#connection">connection settings</a>.</p></div>"#
        );
    }
    if data.refused {
        return abuse_refusal(ctx);
    }
    if results.is_empty() {
        return empty_state(ctx, data);
    }
    html!(
        r#"{}
    <ol class="results" data-results>{}</ol>
    {}"#,
        when(
            ctx.page == 1,
            html!(
                r#"<p class="onion-note">Found by <a href="{}/" rel="{}"{}>Ahmia</a>. Sites with child sexual abuse material are left out.</p>"#,
                AHMIA_ONION,
                rel(ctx),
                target_attr(ctx)
            )
        ),
        join(results.iter().map(|r| onion_result(r, ctx))),
        more_button(ctx, data.has_more, "More results")
    )
}

fn content(ctx: &Ctx, data: &SearchData) -> Html {
    match &data.items {
        Items::Web(r) => web_content(ctx, data, r),
        Items::Torrents(r) => torrents_content(ctx, data, r),
        Items::Images(r) => images_content(ctx, data, r),
        Items::News(r) => news_content(ctx, data, r),
        Items::Videos(r) => videos_content(ctx, data, r),
        Items::Onion(r) => onion_content(ctx, data, r),
    }
}

// ---------- Page assembly ----------

/// First chunk: everything up to the results, streamed before engines answer.
pub fn search_shell(ctx: &Ctx) -> Html {
    let title = if ctx.prefs.bool("hideQuery") { "Cut Search".to_string() } else { format!("{} at Cut Search", ctx.query) };
    let body_class = format!("serp-page serp-page--{}", ctx.kind);
    html!(
        r#"{}
{}
{}
<main class="{}" id="main">
<div class="serp__main">
<div class="loading" aria-hidden="true">{}</div>
"#,
        document_start(ctx, &PageOptions::new(&title, &body_class)),
        topbar(ctx, true),
        filter_bar(ctx),
        cx(&["serp", "wrap", &format!("serp--{}", ctx.kind)]),
        skeleton(ctx.kind)
    )
}

pub fn search_body(ctx: &Ctx, data: &SearchData) -> Html {
    html!(
        r#"<div class="serp__content">{}</div>
</div>
{}
</main>
{}
{}"#,
        content(ctx, data),
        when(
            ctx.kind == "web",
            html!(
                r#"<aside class="serp__side" aria-label="About this topic">{}</aside>"#,
                data.infobox.as_ref().map(|b| infobox_view(b, ctx)).unwrap_or_default()
            )
        ),
        when(ctx.kind == "images" && ctx.fx.js, lightbox()),
        document_end(ctx)
    )
}

/// "More results" fragments: just the new items.
pub fn results_fragment(ctx: &Ctx, data: &SearchData) -> String {
    let items = match &data.items {
        Items::Web(r) => join(r.iter().map(|x| web_result(x, ctx))),
        Items::Torrents(r) => join(r.iter().map(|x| torrent_row(x, ctx))),
        Items::Images(r) => join(r.iter().map(|x| image_tile(x, ctx))),
        Items::News(r) => join(r.iter().map(|x| news_item(x, ctx))),
        Items::Videos(r) => join(r.iter().map(|x| video_card(x, ctx))),
        Items::Onion(r) => join(r.iter().map(|x| onion_result(x, ctx))),
    };
    items.into_string()
}

