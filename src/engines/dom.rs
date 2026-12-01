//! Small helpers on top of `scraper` for reading engines' pages.

use scraper::{ElementRef, Html as Doc, Node, Selector};

use crate::util::text::squash;

pub use scraper::Html as Document;

pub fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap_or_else(|_| panic!("bad selector {css}"))
}

/// Declares lazily parsed selectors.
#[macro_export]
macro_rules! selectors {
    ($($name:ident = $css:expr;)*) => {
        $(static $name: std::sync::LazyLock<scraper::Selector> = std::sync::LazyLock::new(|| $crate::engines::dom::sel($css));)*
    };
}

pub fn parse(page: &str) -> Doc {
    Doc::parse_document(page)
}

pub fn first<'a>(el: ElementRef<'a>, selector: &Selector) -> Option<ElementRef<'a>> {
    el.select(selector).next()
}

pub fn text(el: ElementRef) -> String {
    el.text().collect()
}

pub fn first_text(el: ElementRef, selector: &Selector) -> String {
    first(el, selector).map(text).unwrap_or_default()
}

pub fn attr(el: ElementRef, name: &str) -> String {
    el.value().attr(name).unwrap_or("").to_string()
}

/// The element's text, leaving out elements that match `exclude` (cheerio's
/// `find(...).remove()` followed by `text()`).
pub fn text_without(el: ElementRef, exclude: &Selector) -> String {
    fn walk(node: ego_tree::NodeRef<Node>, exclude: &Selector, out: &mut String) {
        for child in node.children() {
            match child.value() {
                Node::Text(t) => out.push_str(t),
                Node::Element(_) => {
                    if let Some(element) = ElementRef::wrap(child)
                        && !exclude.matches(&element)
                    {
                        walk(child, exclude, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = String::new();
    walk(*el, exclude, &mut out);
    out
}

/// The nearest ancestor (or the element itself) with this tag name.
pub fn closest<'a>(el: ElementRef<'a>, tag: &str) -> Option<ElementRef<'a>> {
    let mut node = Some(*el);
    while let Some(n) = node {
        if let Some(e) = ElementRef::wrap(n)
            && e.value().name() == tag
        {
            return Some(e);
        }
        node = n.parent();
    }
    None
}

/// The next sibling element, if it has this tag name (cheerio's `next('tr')`).
pub fn next_element<'a>(el: ElementRef<'a>, tag: &str) -> Option<ElementRef<'a>> {
    let mut node = el.next_sibling();
    while let Some(n) = node {
        if let Some(e) = ElementRef::wrap(n) {
            return (e.value().name() == tag).then_some(e);
        }
        node = n.next_sibling();
    }
    None
}

pub fn has_class(el: ElementRef, class: &str) -> bool {
    el.value().has_class(class, scraper::CaseSensitivity::AsciiCaseInsensitive)
}

/// Whether the document has any element matching `selector`.
pub fn exists(doc: &Doc, selector: &Selector) -> bool {
    doc.select(selector).next().is_some()
}

pub fn squashed(el: ElementRef) -> String {
    squash(&text(el))
}

// ---------- XML (RSS) ----------

/// Reads `<item>`s from an RSS feed: each as (local tag name → text) for its
/// direct children. Namespaced tags keep only their local name.
pub fn rss_items(xml: &str) -> Vec<Vec<(String, String)>> {
    let Ok(doc) = roxmltree::Document::parse_with_options(xml, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }) else {
        return vec![];
    };
    doc.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
        .map(|item| item.children().filter(|c| c.is_element()).map(|c| (c.tag_name().name().to_string(), c.text().unwrap_or("").to_string())).collect())
        .collect()
}

pub fn field<'a>(item: &'a [(String, String)], name: &str) -> &'a str {
    item.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("")
}
