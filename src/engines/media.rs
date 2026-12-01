//! Images, news and videos. For each, the primary engine answers and the
//! fallback steps in if it fails.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::ddg::{ddg_json, ddg_safe, get_vqd};
use super::dom::{self, attr, closest, field, first, rss_items, squashed};
use super::web::{array, bing_cookie, decode_bing_url, js, num};
use super::{Engine, ImageHit, NewsHit, Params, SearchFuture, VideoHit};
use crate::net::client::{Fetch, UpstreamError};
use crate::selectors;
use crate::util::form::Form;
use crate::util::text::{now_ms, squash, strip_tags, timestamp_from_number, timestamp_from_text};
use crate::util::url::hostname;

pub struct Filter {
    pub key: &'static str,
    pub param: &'static str,
    pub label: &'static str,
    pub options: &'static [(&'static str, &'static str)],
}

/// Image filters, in the positional order DuckDuckGo's `f` parameter expects.
pub const IMAGE_FILTERS: &[Filter] = &[
    Filter {
        key: "time",
        param: "itime",
        label: "Time",
        options: &[("", "Any time"), ("Day", "Past day"), ("Week", "Past week"), ("Month", "Past month"), ("Year", "Past year")],
    },
    Filter {
        key: "size",
        param: "isize",
        label: "Size",
        options: &[("", "All sizes"), ("Small", "Small"), ("Medium", "Medium"), ("Large", "Large"), ("Wallpaper", "Wallpaper")],
    },
    Filter {
        key: "color",
        param: "icolor",
        label: "Color",
        options: &[
            ("", "All colors"),
            ("color", "Color only"),
            ("Monochrome", "Black & white"),
            ("Red", "Red"),
            ("Orange", "Orange"),
            ("Yellow", "Yellow"),
            ("Green", "Green"),
            ("Blue", "Blue"),
            ("Purple", "Purple"),
            ("Pink", "Pink"),
            ("Brown", "Brown"),
            ("Black", "Black"),
            ("Gray", "Gray"),
            ("Teal", "Teal"),
            ("White", "White"),
        ],
    },
    Filter {
        key: "type",
        param: "itype",
        label: "Type",
        options: &[
            ("", "All types"),
            ("photo", "Photograph"),
            ("clipart", "Clipart"),
            ("gif", "Animated GIF"),
            ("transparent", "Transparent"),
            ("line", "Line drawing"),
        ],
    },
    Filter { key: "layout", param: "ilayout", label: "Layout", options: &[("", "All layouts"), ("Square", "Square"), ("Tall", "Tall"), ("Wide", "Wide")] },
    Filter {
        key: "license",
        param: "ilicense",
        label: "License",
        options: &[
            ("", "All licenses"),
            ("Any", "Creative Commons"),
            ("Public", "Public domain"),
            ("Share", "Free to share"),
            ("ShareCommercially", "Share commercially"),
            ("Modify", "Free to modify"),
            ("ModifyCommercially", "Modify commercially"),
        ],
    },
];

pub const VIDEO_FILTERS: &[Filter] = &[
    Filter { key: "publishedAfter", param: "vtime", label: "Time", options: &[("", "Any time"), ("d", "Past day"), ("w", "Past week"), ("m", "Past month")] },
    Filter {
        key: "videoDuration",
        param: "vlen",
        label: "Duration",
        options: &[("", "Any length"), ("short", "Short (< 4 min)"), ("medium", "Medium (4–20 min)"), ("long", "Long (> 20 min)")],
    },
    Filter {
        key: "videoDefinition",
        param: "vres",
        label: "Resolution",
        options: &[("", "Any resolution"), ("high", "High definition"), ("standard", "Standard definition")],
    },
    Filter {
        key: "videoLicense",
        param: "vlic",
        label: "License",
        options: &[("", "Any license"), ("creativeCommon", "Creative Commons"), ("youtube", "YouTube standard")],
    },
];

fn filter_string(filters: &[Filter], p: &Params) -> String {
    filters.iter().map(|f| p.extra.get(f.key).filter(|v| !v.is_empty()).map(|v| format!("{}:{v}", f.key)).unwrap_or_default()).collect::<Vec<_>>().join(",")
}

// ---------- Images ----------

fn ddg_images(p: Params) -> SearchFuture<ImageHit> {
    Box::pin(async move {
        let vqd = get_vqd(&p.net, &p.query, p.region, 3000).await?;
        let mut params = Form::from_pairs(&[
            ("l", p.region.code),
            ("o", "json"),
            ("q", &p.query),
            ("vqd", &vqd),
            ("f", &filter_string(IMAGE_FILTERS, &p)),
            ("p", if p.safe == "off" { "-1" } else { "1" }),
        ]);
        if p.page > 1 {
            params.set("s", ((p.page - 1) * 100).to_string());
        }
        let data = ddg_json(&p.net, "i.js", &params, p.region, p.timeout).await?;
        Ok(array(&data["results"])
            .iter()
            .map(|r| ImageHit {
                url: js(&r["url"]),
                title: squash(&js(&r["title"])),
                image: js(&r["image"]),
                thumbnail: js(&r["thumbnail"]),
                width: num(&r["width"]) as u32,
                height: num(&r["height"]) as u32,
                domain: hostname(&js(&r["url"])),
            })
            .collect())
    })
}

pub static DDG_IMAGES: Engine<ImageHit> = Engine::new("duckduckgo", "DuckDuckGo", ddg_images);

selectors! {
    IUSC = "a.iusc";
    IMG_INFO = ".img_info span, .imgpt span";
}

static DIMS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+)\s*[x×]\s*(\d+)").unwrap());

pub fn parse_bing_images(page: &str) -> Vec<ImageHit> {
    let doc = dom::parse(page);
    let mut results = Vec::new();
    for el in doc.select(&IUSC) {
        let Ok(meta) = serde_json::from_str::<Value>(&attr(el, "m")) else { continue };
        let (murl, purl) = (js(&meta["murl"]), js(&meta["purl"]));
        if murl.is_empty() || purl.is_empty() {
            continue;
        }
        let info = closest(el, "li").and_then(|li| first(li, &IMG_INFO)).map(squashed).unwrap_or_default();
        let dims = DIMS.captures(&info);
        let title = Some(js(&meta["t"])).filter(|t| !t.is_empty()).unwrap_or_else(|| js(&meta["desc"]));
        let thumb = Some(js(&meta["turl"])).filter(|t| !t.is_empty()).unwrap_or_else(|| murl.clone());
        results.push(ImageHit {
            domain: hostname(&purl),
            url: purl,
            title: squash(&title),
            image: murl,
            thumbnail: thumb,
            width: dims.as_ref().and_then(|d| d[1].parse().ok()).unwrap_or(0),
            height: dims.as_ref().and_then(|d| d[2].parse().ok()).unwrap_or(0),
        });
    }
    results
}

fn bing_images(p: Params) -> SearchFuture<ImageHit> {
    Box::pin(async move {
        let first = ((p.page - 1) * 35 + 1).to_string();
        let mut params = Form::from_pairs(&[("q", &p.query), ("async", "1"), ("first", &first), ("count", "35"), ("mkt", p.region.market)]);
        let mut qft = Vec::new();
        let extra = |k: &str| p.extra.get(k).map(String::as_str).unwrap_or("");
        if let Some(size) = match extra("size") {
            "Small" => Some("small"),
            "Medium" => Some("medium"),
            "Large" => Some("large"),
            "Wallpaper" => Some("wallpaper"),
            _ => None,
        } {
            qft.push(format!("+filterui:imagesize-{size}"));
        }
        if !extra("layout").is_empty() {
            qft.push(format!("+filterui:aspect-{}", extra("layout").to_lowercase()));
        }
        match extra("type") {
            "" => {}
            "gif" => qft.push("+filterui:photo-animatedgif".into()),
            kind => qft.push(format!("+filterui:photo-{kind}")),
        }
        if !qft.is_empty() {
            params.set("qft", qft.join(""));
        }
        let page = p
            .net
            .text(
                &format!("https://www.bing.com/images/async?{}", params.encode()),
                Fetch::get(p.timeout).lang(&p.region.accept_language).header("Cookie", bing_cookie(p.region, &p.safe)),
            )
            .await?;
        Ok(parse_bing_images(&page))
    })
}

pub static BING_IMAGES: Engine<ImageHit> = Engine { weight: 0.8, ..Engine::new("bing", "Bing", bing_images) };

// ---------- News ----------

fn ddg_news(p: Params) -> SearchFuture<NewsHit> {
    Box::pin(async move {
        let vqd = get_vqd(&p.net, &p.query, p.region, 3000).await?;
        let mut params = Form::from_pairs(&[("l", p.region.code), ("o", "json"), ("noamp", "1"), ("q", &p.query), ("vqd", &vqd), ("p", ddg_safe(&p.safe))]);
        if !p.time.is_empty() && p.time != "y" {
            params.set("df", p.time.clone());
        }
        if p.page > 1 {
            params.set("s", ((p.page - 1) * 30).to_string());
        }
        let data = ddg_json(&p.net, "news.js", &params, p.region, p.timeout).await?;
        Ok(array(&data["results"])
            .iter()
            .map(|r| {
                let url = js(&r["url"]);
                NewsHit {
                    title: squash(&js(&r["title"])),
                    excerpt: squash(&strip_tags(&js(&r["excerpt"]))),
                    source: Some(js(&r["source"])).filter(|s| !s.is_empty()).unwrap_or_else(|| hostname(&url)),
                    date: match &r["date"] {
                        Value::Number(n) => timestamp_from_number(n.as_f64().unwrap_or(0.0)),
                        other => timestamp_from_text(&js(other)),
                    },
                    image: js(&r["image"]),
                    url,
                }
            })
            .collect())
    })
}

pub static DDG_NEWS: Engine<NewsHit> = Engine::new("duckduckgo", "DuckDuckGo", ddg_news);

pub fn parse_bing_news(xml: &str) -> Vec<NewsHit> {
    rss_items(xml)
        .iter()
        .filter_map(|item| {
            let url = decode_bing_url(field(item, "link").trim());
            if url.is_empty() {
                return None;
            }
            let image = field(item, "Image").trim().replace("&amp;", "&");
            let image = if image.is_empty() {
                String::new()
            } else if image.contains('?') {
                format!("{image}&w=300&h=180&c=7")
            } else {
                image
            };
            let source = squash(field(item, "Source"));
            Some(NewsHit {
                title: squash(field(item, "title")),
                excerpt: squash(&strip_tags(field(item, "description"))),
                source: if source.is_empty() { hostname(&url) } else { source },
                date: timestamp_from_text(field(item, "pubDate")),
                image,
                url,
            })
        })
        .collect()
}

fn bing_news(p: Params) -> SearchFuture<NewsHit> {
    Box::pin(async move {
        let mut params =
            Form::from_pairs(&[("q", &p.query), ("format", "rss"), ("setlang", p.region.lang), ("cc", p.region.country), ("mkt", p.region.market)]);
        if p.page > 1 {
            params.set("first", ((p.page - 1) * 10 + 1).to_string());
        }
        if let Some(interval) = match p.time.as_str() {
            "d" => Some("interval=\"7\""),
            "w" => Some("interval=\"8\""),
            "m" => Some("interval=\"9\""),
            _ => None,
        } {
            params.set("qft", interval);
        }
        let xml = p
            .net
            .text(
                &format!("https://www.bing.com/news/search?{}", params.encode()),
                Fetch::get(p.timeout)
                    .lang(&p.region.accept_language)
                    .header("Accept", "application/rss+xml, application/xml")
                    .header("Cookie", bing_cookie(p.region, &p.safe)),
            )
            .await?;
        Ok(parse_bing_news(&xml))
    })
}

pub static BING_NEWS: Engine<NewsHit> = Engine { weight: 0.8, ..Engine::new("bing", "Bing News", bing_news) };

// ---------- Videos ----------

fn ddg_videos(p: Params) -> SearchFuture<VideoHit> {
    Box::pin(async move {
        let vqd = get_vqd(&p.net, &p.query, p.region, 3000).await?;
        let mut params = Form::from_pairs(&[
            ("l", p.region.code),
            ("o", "json"),
            ("q", &p.query),
            ("vqd", &vqd),
            ("f", &filter_string(VIDEO_FILTERS, &p)),
            ("p", if p.safe == "off" { "-1" } else { "1" }),
        ]);
        if p.page > 1 {
            params.set("s", ((p.page - 1) * 60).to_string());
        }
        let data = ddg_json(&p.net, "v.js", &params, p.region, p.timeout).await?;
        Ok(array(&data["results"])
            .iter()
            .map(|r| {
                let images = &r["images"];
                let thumbnail = ["large", "medium", "small"].iter().map(|k| js(&images[*k])).find(|s| !s.is_empty()).unwrap_or_default();
                VideoHit {
                    url: js(&r["content"]),
                    title: squash(&js(&r["title"])),
                    description: squash(&js(&r["description"])),
                    duration: js(&r["duration"]),
                    thumbnail,
                    publisher: js(&r["publisher"]),
                    uploader: js(&r["uploader"]),
                    date: timestamp_from_text(&js(&r["published"])),
                    views: num(&r["statistics"]["viewCount"]) as u64,
                }
            })
            .collect())
    })
}

pub static DDG_VIDEOS: Engine<VideoHit> = Engine::new("duckduckgo", "DuckDuckGo", ddg_videos);

/// Pulls every `videoRenderer` object out of YouTube's embedded page data.
fn collect_renderers<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    match node {
        Value::Array(list) => list.iter().for_each(|child| collect_renderers(child, out)),
        Value::Object(map) => {
            if let Some(renderer) = map.get("videoRenderer") {
                out.push(renderer);
            }
            for (key, child) in map {
                if key != "videoRenderer" {
                    collect_renderers(child, out);
                }
            }
        }
        _ => {}
    }
}

fn yt_text(t: &Value) -> String {
    let simple = js(&t["simpleText"]);
    if !simple.is_empty() {
        return squash(&simple);
    }
    squash(&array(&t["runs"]).iter().map(|r| js(&r["text"])).collect::<String>())
}

static RELATIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+)\s+(second|minute|hour|day|week|month|year)").unwrap());

fn parse_relative(label: &str) -> i64 {
    let Some(m) = RELATIVE.captures(label) else { return 0 };
    let unit: i64 = match &m[2] {
        "second" => 1,
        "minute" => 60,
        "hour" => 3600,
        "day" => 86400,
        "week" => 604800,
        "month" => 2629746,
        _ => 31556952,
    };
    now_ms() - m[1].parse::<i64>().unwrap_or(0) * unit * 1000
}

pub fn parse_youtube(page: &str) -> Result<Vec<VideoHit>, UpstreamError> {
    const MARKER: &str = "var ytInitialData = ";
    let start = page.find(MARKER).ok_or_else(|| UpstreamError::parse("no data"))?;
    let rest = &page[start + MARKER.len()..];
    let end = rest.find(";</script>").unwrap_or(rest.len());
    let data: Value = serde_json::from_str(&rest[..end]).map_err(|_| UpstreamError::parse("bad data"))?;
    let mut renderers = Vec::new();
    collect_renderers(&data, &mut renderers);
    Ok(renderers
        .into_iter()
        .map(|v| {
            let thumbs = array(&v["thumbnail"]["thumbnails"]);
            let description = array(&v["detailedMetadataSnippets"]).first().map(|s| &s["snippetText"]).unwrap_or(&v["descriptionSnippet"]);
            let views: String = yt_text(&v["viewCountText"]).chars().filter(|c| c.is_ascii_digit()).collect();
            VideoHit {
                url: format!("https://www.youtube.com/watch?v={}", js(&v["videoId"])),
                title: yt_text(&v["title"]),
                description: yt_text(description),
                duration: yt_text(&v["lengthText"]),
                thumbnail: thumbs.last().map(|t| js(&t["url"]).split('?').next().unwrap_or("").to_string()).unwrap_or_default(),
                publisher: "YouTube".into(),
                uploader: yt_text(&v["ownerText"]),
                date: parse_relative(&yt_text(&v["publishedTimeText"])),
                views: views.parse().unwrap_or(0),
            }
        })
        .collect())
}

fn youtube(p: Params) -> SearchFuture<VideoHit> {
    Box::pin(async move {
        if p.page > 1 {
            return Ok(vec![]);
        }
        let params = Form::from_pairs(&[("search_query", &p.query), ("hl", "en"), ("gl", p.region.country)]);
        let page = p
            .net
            .text(&format!("https://www.youtube.com/results?{}", params.encode()), Fetch::get(p.timeout).header("Cookie", "CONSENT=YES+cb; SOCS=CAI"))
            .await?;
        parse_youtube(&page)
    })
}

pub static YOUTUBE: Engine<VideoHit> = Engine { weight: 0.8, ..Engine::new("youtube", "YouTube", youtube) };
