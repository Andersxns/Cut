//! What a page knows about the request: preferences, the search and its filters.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::net::settings::NetworkSettings;
use crate::prefs::{Features, Prefs, Region, features, get_region};
use crate::util::form::Form;
use crate::util::url::encode_component;

#[derive(Clone)]
pub struct Ctx {
    pub prefs: Prefs,
    pub fx: Features,
    pub network: Arc<NetworkSettings>,
    pub asset_version: String,
    pub query: String,
    pub kind: &'static str,
    /// Region, safe search and time chosen in the URL (kl, kp, df), in that order.
    pub explicit: Vec<(&'static str, String)>,
    /// The current tab's own filters, as URL parameters, in the order they were read.
    pub type_params: Vec<(String, String)>,
    /// Image and video filters, by filter key.
    pub filters: BTreeMap<String, String>,
    pub page: u32,
    pub region: &'static Region,
    pub safe: String,
    pub time: String,
    pub cat: String,
    pub sort: String,
    pub default_sort: String,
    pub terms: Vec<String>,
    pub fragment: bool,
}

impl Ctx {
    pub fn new(prefs: Prefs, network: Arc<NetworkSettings>, asset_version: String) -> Self {
        let fx = features(&prefs);
        let region = get_region(prefs.str("region"));
        let safe = prefs.str("safe").to_string();
        let default_sort = prefs.str("torrentSort").to_string();
        Ctx {
            prefs,
            fx,
            network,
            asset_version,
            query: String::new(),
            kind: "web",
            explicit: vec![],
            type_params: vec![],
            filters: BTreeMap::new(),
            page: 1,
            region,
            safe,
            time: String::new(),
            cat: "all".into(),
            sort: String::new(),
            default_sort,
            terms: vec![],
            fragment: false,
        }
    }
}

/// A change to the current search's URL: Some(value) sets a parameter, None removes it.
pub type Override<'a> = (&'a str, Option<String>);

/// Builds a search URL that keeps the explicit filters in the current URL.
pub fn search_url(ctx: &Ctx, overrides: &[Override], keep_type_params: bool) -> String {
    let get = |key: &str| overrides.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
    let kind = get("t").flatten().unwrap_or_else(|| ctx.kind.to_string());
    let query = get("q").flatten().unwrap_or_else(|| ctx.query.clone());
    let mut params = Form::default();
    params.set("q", query);
    if kind != "web" {
        params.set("t", kind.clone());
    }
    // Sticky values first, in their order; overrides replace them in place or follow.
    let mut merged: Vec<(String, Option<String>)> = ctx.explicit.iter().map(|(k, v)| (k.to_string(), Some(v.clone()))).collect();
    if keep_type_params && kind == ctx.kind {
        for (k, v) in &ctx.type_params {
            match merged.iter_mut().find(|(key, _)| key == k) {
                Some(slot) => slot.1 = Some(v.clone()),
                None => merged.push((k.clone(), Some(v.clone()))),
            }
        }
    }
    for (k, v) in overrides {
        match merged.iter_mut().find(|(key, _)| key == k) {
            Some(slot) => slot.1 = v.clone(),
            None => merged.push((k.to_string(), v.clone())),
        }
    }
    for (key, value) in merged {
        if key == "q" || key == "t" {
            continue;
        }
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            params.set(&key, value);
        }
    }
    format!("/search?{}", params.encode())
}

/// "/search?q=…" for a query typed elsewhere (empty-state links).
pub fn plain_search_url(query: &str) -> String {
    format!("/search?q={}", encode_component(query))
}
