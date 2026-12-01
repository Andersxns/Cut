//! Torrent sources.

use serde_json::Value;
use url::Url;

use super::{category_from_label, guess_category, hash_from_magnet, normalize_hash};
use crate::engines::dom::{field, rss_items};
use crate::engines::web::{array, js, num};
use crate::engines::{Engine, Params, SearchFuture, TorrentHit};
use crate::net::client::Fetch;
use crate::util::form::Form;
use crate::util::text::{parse_size, squash, timestamp_from_number, timestamp_from_text};
use crate::util::url::encode_component;

pub static SOURCES: &[&Engine<TorrentHit>] = &[&PIRATEBAY, &NYAA, &TORRENTSCSV, &KNABEN, &ARCHIVE, &BT4G];

/// A count, like the original's `int()`: missing or not a number is None.
fn int(value: &Value) -> Option<u64> {
    let n = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) if !s.trim().is_empty() => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if n.is_nan() { None } else { Some(n.max(0.0).trunc() as u64) }
}

fn int_text(value: &str) -> Option<u64> {
    int(&Value::String(value.to_string()))
}

fn tpb_category(code: &Value) -> &'static str {
    let n = num(code) as i64;
    match n {
        102 | 601 | 602 => "books",
        100..=199 => "audio",
        200..=299 => "video",
        300..=399 => "apps",
        400..=499 => "games",
        500..=599 => "xxx",
        _ => "other",
    }
}

fn piratebay(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let url = format!("https://apibay.org/q.php?{}", Form::from_pairs(&[("q", &p.query), ("cat", "0")]).encode());
        let data = p.net.json(&url, Fetch::get(p.timeout).json()).await?;
        Ok(array(&data)
            .iter()
            .filter(|t| js(&t["id"]) != "0" && !normalize_hash(&js(&t["info_hash"])).is_empty())
            .map(|t| {
                let status = js(&t["status"]);
                TorrentHit {
                    name: js(&t["name"]),
                    hash: normalize_hash(&js(&t["info_hash"])),
                    size: num(&t["size"]),
                    seeders: int(&t["seeders"]),
                    leechers: int(&t["leechers"]),
                    date: timestamp_from_number(num(&t["added"])),
                    category: tpb_category(&t["category"]).into(),
                    source: "piratebay",
                    url: format!("https://thepiratebay.org/description.php?id={}", encode_component(&js(&t["id"]))),
                    files: int(&t["num_files"]),
                    uploader: js(&t["username"]),
                    trusted: status == "vip" || status == "trusted",
                    ..Default::default()
                }
            })
            .collect())
    })
}

pub static PIRATEBAY: Engine<TorrentHit> =
    Engine { short: "TPB", description: "Largest general-purpose public index (via its JSON API).", ..Engine::new("piratebay", "The Pirate Bay", piratebay) };

fn nyaa(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let params = Form::from_pairs(&[("page", "rss"), ("q", &p.query), ("c", "0_0"), ("f", "0"), ("s", "seeders"), ("o", "desc")]);
        let xml = p
            .net
            .text(&format!("https://nyaa.si/?{}", params.encode()), Fetch::get(p.timeout).header("Accept", "application/rss+xml, application/xml"))
            .await?;
        Ok(parse_nyaa(&xml))
    })
}

pub fn parse_nyaa(xml: &str) -> Vec<TorrentHit> {
    rss_items(xml)
        .iter()
        .filter_map(|item| {
            let get = |name: &str| field(item, name).trim().to_string();
            let hash = normalize_hash(&get("infoHash"));
            if hash.is_empty() {
                return None;
            }
            let category_id = get("categoryId");
            let (major, minor) = category_id.split_once('_').unwrap_or((&category_id, ""));
            let category = match major {
                "1" => "anime",
                "2" => "audio",
                "3" => "books",
                "4" => "video",
                "6" if minor == "2" => "games",
                "6" => "apps",
                _ => "other",
            };
            Some(TorrentHit {
                name: get("title"),
                hash,
                size: parse_size(&get("size")),
                seeders: int_text(&get("seeders")),
                leechers: int_text(&get("leechers")),
                date: timestamp_from_text(&get("pubDate")),
                category: category.into(),
                source: "nyaa",
                url: get("guid"),
                torrent_url: get("link"),
                trusted: get("trusted") == "Yes",
                ..Default::default()
            })
        })
        .collect()
}

pub static NYAA: Engine<TorrentHit> =
    Engine { short: "Nyaa", description: "The main index for anime, manga and East Asian media.", ..Engine::new("nyaa", "Nyaa", nyaa) };

fn torrentscsv(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let url = format!("https://torrents-csv.com/service/search?{}", Form::from_pairs(&[("q", &p.query), ("size", "50")]).encode());
        let data = p.net.json(&url, Fetch::get(p.timeout).json()).await?;
        Ok(array(&data["torrents"])
            .iter()
            .filter(|t| !normalize_hash(&js(&t["infohash"])).is_empty())
            .map(|t| {
                let name = js(&t["name"]);
                TorrentHit {
                    hash: normalize_hash(&js(&t["infohash"])),
                    size: num(&t["size_bytes"]),
                    seeders: int(&t["seeders"]),
                    leechers: int(&t["leechers"]),
                    date: timestamp_from_number(num(&t["created_unix"])),
                    category: guess_category(&name).into(),
                    source: "torrentscsv",
                    url: format!("https://torrents-csv.com/search?q={}", encode_component(&name)),
                    name,
                    ..Default::default()
                }
            })
            .collect())
    })
}

pub static TORRENTSCSV: Engine<TorrentHit> =
    Engine { short: "CSV", description: "Open, community-maintained database of healthy torrents.", ..Engine::new("torrentscsv", "Torrents-CSV", torrentscsv) };

fn knaben(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let body = serde_json::json!({
            "search_type": "100%",
            "search_field": "title",
            "query": p.query,
            "order_by": "seeders",
            "order_direction": "desc",
            "size": 30,
            "hide_unsafe": true,
            "hide_xxx": p.safe != "off",
        });
        let data = p.net.json("https://api.knaben.org/v1", Fetch::post(p.timeout, body.to_string()).json().header("Content-Type", "application/json")).await?;
        Ok(array(&data["hits"])
            .iter()
            .filter_map(|t| {
                let hash = Some(normalize_hash(&js(&t["hash"]))).filter(|h| !h.is_empty()).unwrap_or_else(|| hash_from_magnet(&js(&t["magnetUrl"])));
                if hash.is_empty() {
                    return None;
                }
                let origin = Url::parse(&js(&t["link"]))
                    .ok()
                    .and_then(|u| u.query_pairs().find(|(k, _)| k == "knabensource").map(|(_, v)| v.into_owned()))
                    .unwrap_or_default();
                let title = js(&t["title"]);
                Some(TorrentHit {
                    hash,
                    size: num(&t["bytes"]),
                    seeders: int(&t["seeders"]),
                    leechers: int(&t["peers"]),
                    date: match &t["date"] {
                        Value::Number(n) => timestamp_from_number(n.as_f64().unwrap_or(0.0)),
                        other => timestamp_from_text(&js(other)),
                    },
                    category: category_from_label(&js(&t["category"]), &title).into(),
                    source: "knaben",
                    via: js(&t["tracker"]),
                    virus: num(&t["virusDetection"]),
                    url: if origin.starts_with("http://") || origin.starts_with("https://") { origin } else { js(&t["details"]) },
                    name: title,
                    ..Default::default()
                })
            })
            .collect())
    })
}

pub static KNABEN: Engine<TorrentHit> =
    Engine { short: "Knaben", description: "Meta-index that aggregates many public trackers at once.", ..Engine::new("knaben", "Knaben", knaben) };

const IA_TRACKERS: &[&str] = &["http://bt1.archive.org:6969/announce", "http://bt2.archive.org:6969/announce"];

fn lucene_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "+-&|!(){}[]^\"~*?:\\/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn first_of(value: &Value) -> String {
    match value {
        Value::Array(a) => a.first().map(js).unwrap_or_default(),
        other => js(other),
    }
}

fn archive(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let terms = p.query.split_whitespace().map(lucene_escape).collect::<Vec<_>>().join(" ");
        if terms.is_empty() {
            return Ok(vec![]);
        }
        let mut params = Form::from_pairs(&[
            ("q", &format!("title:({terms}) AND btih:* AND -mediatype:(collection OR account OR web)")),
            ("rows", "40"),
            ("output", "json"),
        ]);
        for field in ["identifier", "title", "btih", "item_size", "mediatype", "downloads", "publicdate", "creator"] {
            params.append("fl[]", field);
        }
        params.append("sort[]", "downloads desc");
        let data = p.net.json(&format!("https://archive.org/advancedsearch.php?{}", params.encode()), Fetch::get(p.timeout).json()).await?;
        Ok(array(&data["response"]["docs"])
            .iter()
            .filter(|d| !normalize_hash(&js(&d["btih"])).is_empty())
            .map(|d| {
                let identifier = js(&d["identifier"]);
                let id = encode_component(&identifier);
                let title = squash(&first_of(&d["title"]));
                TorrentHit {
                    name: if title.is_empty() { identifier.clone() } else { title },
                    hash: normalize_hash(&js(&d["btih"])),
                    size: num(&d["item_size"]),
                    seeders: None,
                    leechers: None,
                    date: timestamp_from_text(&js(&d["publicdate"])),
                    category: match js(&d["mediatype"]).as_str() {
                        "movies" => "video",
                        "audio" | "etree" => "audio",
                        "texts" => "books",
                        "software" => "apps",
                        _ => "other",
                    }
                    .into(),
                    source: "archive",
                    url: format!("https://archive.org/details/{id}"),
                    torrent_url: format!("https://archive.org/download/{id}/{id}_archive.torrent"),
                    uploader: first_of(&d["creator"]),
                    downloads: int(&d["downloads"]),
                    webseed: true,
                    trackers: IA_TRACKERS.iter().map(|s| s.to_string()).collect(),
                    webseeds: vec!["https://archive.org/download/".into()],
                    ..Default::default()
                }
            })
            .collect())
    })
}

pub static ARCHIVE: Engine<TorrentHit> = Engine {
    short: "Archive",
    description: "Public-domain films, music, books and software — always web-seeded.",
    ..Engine::new("archive", "Internet Archive", archive)
};

fn bt4g(p: Params) -> SearchFuture<TorrentHit> {
    Box::pin(async move {
        let params = Form::from_pairs(&[("q", &p.query), ("page", "rss"), ("orderby", "seeders")]);
        let xml = p
            .net
            .text(&format!("https://bt4gprx.com/search?{}", params.encode()), Fetch::get(p.timeout).header("Accept", "application/rss+xml, application/xml"))
            .await?;
        let comma = regex::Regex::new(r",(\S)").unwrap();
        let br = regex::Regex::new(r"(?i)<br\s*/?>").unwrap();
        Ok(rss_items(&xml)
            .iter()
            .filter_map(|item| {
                let magnet = field(item, "link").trim();
                let hash = hash_from_magnet(magnet);
                if hash.is_empty() {
                    return None;
                }
                let parts: Vec<String> = br.split(field(item, "description")).map(|s| s.trim().to_string()).collect();
                let name = field(item, "title").trim().to_string();
                let part = |i: usize| parts.get(i).cloned().unwrap_or_default();
                Some(TorrentHit {
                    hash,
                    size: parse_size(&part(1)),
                    seeders: None,
                    leechers: None,
                    date: timestamp_from_text(&comma.replace(field(item, "pubDate"), ", $1")),
                    category: category_from_label(&part(2), &name).into(),
                    source: "bt4g",
                    url: field(item, "guid").trim().to_string(),
                    name,
                    ..Default::default()
                })
            })
            .collect())
    })
}

pub static BT4G: Engine<TorrentHit> =
    Engine { short: "BT4G", description: "Huge DHT-crawled index. Finds rare files, but reports no seed counts.", ..Engine::new("bt4g", "BT4G", bt4g) };
