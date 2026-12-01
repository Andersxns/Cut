//! The page frame: document head, top bar, tabs, menu drawer and dialogs.

use super::icons::{icon, logo_mark};
use crate::ctx::{Ctx, search_url};
use crate::html;
use crate::prefs::THEMES;
use crate::util::html::{Html, cx, join, when};

pub const TABS: &[(&str, &str)] = &[("web", "All"), ("images", "Images"), ("videos", "Videos"), ("news", "News"), ("torrents", "Torrents")];

/// Onion sites can be searched when Cut connects through Tor, as it does in
/// a Cut Browser Tor window.
fn tabs_for(ctx: &Ctx) -> Vec<(&'static str, &'static str)> {
    let mut tabs = TABS.to_vec();
    if ctx.network.mode == "tor" {
        tabs.push(("onion", ".onion"));
    }
    tabs
}

pub fn search_form(ctx: &Ctx, variant: &str, autofocus: bool) -> Html {
    let method = if ctx.prefs.bool("post") { "post" } else { "get" };
    let mut hidden: Vec<(String, String)> = Vec::new();
    if variant == "bar" {
        if ctx.kind != "web" {
            hidden.push(("t".into(), ctx.kind.into()));
        }
        for (k, v) in &ctx.explicit {
            if !v.is_empty() {
                hidden.push((k.to_string(), v.clone()));
            }
        }
    }
    html!(
        r#"<form class="{}" action="/search" method="{}" role="search" data-search>
    <div class="search__box">
      <input class="search__input" name="q" type="search" value="{}" placeholder="Search"
        aria-label="Search" autocomplete="off" autocapitalize="off" autocorrect="off" spellcheck="false" enterkeyhint="search" maxlength="500"
        role="combobox" aria-autocomplete="list" aria-expanded="false" aria-controls="ac-{}"{}>
      <button class="search__clear" type="button" data-clear aria-label="Clear"{}>{}</button>
      <button class="search__go" type="submit" aria-label="Search">{}</button>
      <ul class="ac" id="ac-{}" role="listbox" aria-label="Suggestions" hidden></ul>
    </div>
    {}
    {}
  </form>"#,
        cx(&["search", &format!("search--{variant}")]),
        method,
        ctx.query,
        variant,
        when(autofocus, html!(" autofocus")),
        when(ctx.query.is_empty(), html!(" hidden")),
        icon("x"),
        icon("search"),
        variant,
        join(hidden.iter().map(|(k, v)| html!(r#"<input type="hidden" name="{}" value="{}">"#, k, v))),
        when(variant == "hero", mode_picker(ctx)),
    )
}

fn mode_picker(ctx: &Ctx) -> Html {
    let selected = ctx.prefs.str("home");
    html!(
        r#"<fieldset class="modes">
    <legend class="sr-only">Search in</legend>
    {}
  </fieldset>"#,
        join(tabs_for(ctx).into_iter().map(|(id, name)| html!(
            r#"<label class="mode"><input type="radio" name="t" value="{}"{}><span>{}</span></label>"#,
            id,
            when(id == selected, html!(" checked")),
            if id == "web" { "Web" } else { name }
        )))
    )
}

fn menu_button() -> Html {
    html!(r#"<a class="iconbtn" href="/settings" data-menu-open aria-label="Menu" title="Menu">{}</a>"#, icon("menu"))
}

pub fn topbar(ctx: &Ctx, tabs: bool) -> Html {
    html!(
        r#"<header class="topbar">
    <div class="topbar__row wrap">
      <a class="topbar__brand" href="/" aria-label="Cut Search home"><span class="logo-glow logo-glow--sm">{}</span></a>
      {}
      <div class="topbar__actions">{}</div>
    </div>
    {}
  </header>"#,
        logo_mark(30),
        search_form(ctx, "bar", false),
        menu_button(),
        when(tabs, tab_bar(ctx))
    )
}

fn tab_bar(ctx: &Ctx) -> Html {
    html!(
        r#"<nav class="tabs wrap" aria-label="Search type">
    {}
    <a class="tab tab--end" href="/settings">Settings</a>
  </nav>"#,
        join(tabs_for(ctx).into_iter().map(|(id, name)| html!(
            r#"<a class="{}" href="{}"{}>{}</a>"#,
            cx(&["tab", if ctx.kind == id { "is-active" } else { "" }]),
            search_url(ctx, &[("t", Some(id.to_string()))], false),
            when(ctx.kind == id, html!(r#" aria-current="page""#)),
            name
        )))
    )
}

pub fn home_header() -> Html {
    html!(
        r#"<header class="homebar">
    <a href="/bangs">Bangs</a>
    <a href="/privacy">Privacy</a>
    <a href="/settings">Settings</a>
    {}
  </header>"#,
        menu_button()
    )
}

fn drawer(ctx: &Ctx) -> Html {
    let theme = ctx.prefs.str("theme");
    html!(
        r#"<dialog class="drawer" id="drawer" aria-label="Menu">
    <div class="drawer__head">
      <span class="drawer__title">Menu</span>
      <button class="iconbtn" type="button" data-drawer-close aria-label="Close menu">{}</button>
    </div>
    <nav class="drawer__nav">
      <a href="/settings">Settings</a>
      <a href="/privacy">Privacy</a>
      <a href="/bangs">Bangs</a>
      <a href="/opensearch.xml" data-add-search>Add Cut to your browser</a>
      <button type="button" data-shortcuts>Keyboard shortcuts</button>
    </nav>
    <div class="drawer__themes" role="radiogroup" aria-label="Theme">
      <span class="drawer__label">Theme</span>
      {}
    </div>
  </dialog>"#,
        icon("x"),
        join(THEMES.iter().map(|t| html!(
            r#"<button class="{}" type="button" data-set-theme="{}" role="radio" aria-checked="{}">{}</button>"#,
            cx(&["drawer__theme", if theme == t.id { "is-on" } else { "" }]),
            t.id,
            if theme == t.id { "true" } else { "false" },
            t.name
        )))
    )
}

fn shortcuts_dialog() -> Html {
    let keys = [
        ("/", "Focus the search box"),
        ("j / ↓", "Next result"),
        ("k / ↑", "Previous result"),
        ("Enter / o", "Open the selected result"),
        ("Shift + Enter", "Open in a new tab"),
        ("m", "Copy magnet link (torrents)"),
        ("Esc", "Leave the search box"),
        ("?", "Show this list"),
    ];
    html!(
        r#"<dialog class="modal" id="shortcuts" aria-labelledby="shortcuts-title">
    <div class="modal__head"><h2 id="shortcuts-title">Keyboard shortcuts</h2><button class="iconbtn" type="button" data-modal-close aria-label="Close">{}</button></div>
    <table class="keys">{}</table>
  </dialog>"#,
        icon("x"),
        join(keys.iter().map(|(k, d)| html!(
            "<tr><td>{}</td><td>{}</td></tr>",
            join(k.split(" / ").enumerate().map(|(i, part)| html!("{}<kbd>{}</kbd>", if i > 0 { " or " } else { "" }, part))),
            d
        )))
    )
}

pub struct PageOptions<'a> {
    pub title: &'a str,
    pub body_class: &'a str,
    pub robots: &'a str,
    pub description: &'a str,
}

impl<'a> PageOptions<'a> {
    pub fn new(title: &'a str, body_class: &'a str) -> Self {
        PageOptions { title, body_class, robots: "noindex, nofollow", description: "" }
    }
}

pub fn document_start(ctx: &Ctx, o: &PageOptions) -> Html {
    let prefs = &ctx.prefs;
    let theme = prefs.str("theme");
    let flags = [
        ("ac", prefs.str("suggest") != "off"),
        ("newtab", prefs.bool("newTab")),
        ("infinite", prefs.bool("infinite")),
        ("keys", prefs.bool("shortcuts")),
        ("sound", prefs.bool("sound")),
    ];
    let scheme = match theme {
        "light" => "light",
        "system" => "light dark",
        _ => "dark",
    };
    html!(
        r##"<!doctype html>
<html lang="en" data-theme="{}" data-size="{}" data-density="{}"{}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="referrer" content="no-referrer">
<meta name="robots" content="{}">
<meta name="color-scheme" content="{}">
{}
<title>{}</title>
<link rel="icon" href="/static/img/favicon.svg" type="image/svg+xml">
<link rel="icon" href="/favicon.ico" sizes="32x32">
<link rel="apple-touch-icon" href="/static/img/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
<link rel="search" type="application/opensearchdescription+xml" href="/opensearch.xml" title="Cut Search">
{}
<link rel="stylesheet" href="/static/css/cut.css?v={}">
{}
</head>
<body class="{}"{}>
<a class="skip" href="#main">Skip to content</a>
"##,
        theme,
        prefs.str("size"),
        prefs.str("density"),
        when(!ctx.fx.webfont, html!(r#" class="sysfont""#)),
        o.robots,
        scheme,
        when(!o.description.is_empty(), html!(r#"<meta name="description" content="{}">"#, o.description)),
        o.title,
        when(ctx.fx.webfont, html!(r#"<link rel="preload" href="/static/fonts/figtree-latin-wght-normal.woff2" as="font" type="font/woff2" crossorigin>"#)),
        ctx.asset_version,
        when(ctx.fx.js, html!(r#"<script src="/static/js/cut.js?v={}" defer></script>"#, ctx.asset_version)),
        o.body_class,
        join(flags.iter().map(|(k, v)| html!(r#" data-{}="{}""#, *k, if *v { "1" } else { "0" }))),
    )
}

pub fn document_end(ctx: &Ctx) -> Html {
    html!(
        r#"{}{}<div class="toast" role="status" aria-live="polite" hidden></div>
</body>
</html>"#,
        drawer(ctx),
        shortcuts_dialog()
    )
}

pub fn page(ctx: &Ctx, o: &PageOptions, content: Html) -> Html {
    html!("{}{}{}", document_start(ctx, o), content, document_end(ctx))
}
