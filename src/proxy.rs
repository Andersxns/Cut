//! Image & favicon proxy. Thumbnails and site icons are fetched by Cut, so
//! the sites in your results never see your IP address or a Referer.

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use axum::body::Body;
use base64::Engine;
use bytes::Bytes;
use hmac::{Hmac, KeyInit, Mac};
use http::{Response, StatusCode, header};
use reqwest::Method;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::config::CONFIG;
use crate::net::client::{Upstream, effective_timeout};
use crate::prefs::Features;
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;
use crate::util::html::escape_html;
use crate::util::url::{decode_component, encode_component, host_of, is_hostname, is_public_host, parse_url};

fn sign(value: &str) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&CONFIG.secret).expect("HMAC key");
    mac.update(value.as_bytes());
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    encoded[..22].to_string()
}

pub fn signed_image_url(url: &str) -> String {
    if url.is_empty() || parse_url(url).is_none() {
        return String::new();
    }
    format!("/img?u={}&s={}", encode_component(url), sign(url))
}

/// Image source for a results page: proxied through Cut unless the visitor
/// chose to load images directly from their hosts.
pub fn image_src(url: &str, fx: &Features) -> String {
    if !fx.proxy_images {
        return if parse_url(url).is_some() { url.to_string() } else { String::new() };
    }
    signed_image_url(url)
}

fn verify(value: &str, signature: &str) -> bool {
    let expected = sign(value);
    expected.len() == signature.len() && bool::from(expected.as_bytes().ct_eq(signature.as_bytes()))
}

fn proxy_headers(builder: http::response::Builder) -> http::response::Builder {
    builder
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Referrer-Policy", "no-referrer")
}

fn plain(status: StatusCode, message: &'static str) -> Response<Body> {
    proxy_headers(Response::builder().status(status))
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(message))
        .unwrap()
}

fn send_bytes(content_type: &str, body: Bytes, max_age: u64) -> Response<Body> {
    proxy_headers(Response::builder())
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, body.len())
        .header(header::CACHE_CONTROL, format!("public, max-age={max_age}"))
        .body(Body::from(body))
        .unwrap()
}

#[derive(Clone)]
struct Image {
    content_type: String,
    body: Bytes,
}

static IMAGES: LazyLock<TtlCache<String, Image>> = LazyLock::new(|| TtlCache::new(600, Duration::from_secs(6 * 3600)));
const MAX_IMAGE_BYTES: u64 = 12 * 1024 * 1024;
const MAX_CACHED_BYTES: usize = 256 * 1024;

fn upstream_headers(accept: &str) -> Vec<(String, String)> {
    vec![("Accept".into(), accept.into()), ("Accept-Language".into(), "en-US,en;q=0.7".into())]
}

fn content_type(response: &reqwest::Response) -> String {
    response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase()
}

pub async fn handle_image_proxy(query: &Form, net: Upstream) -> Response<Body> {
    let target = query.get("u").unwrap_or("").to_string();
    if !verify(&target, query.get("s").unwrap_or("")) {
        return plain(StatusCode::FORBIDDEN, "Invalid image signature");
    }
    let Some(parsed) = parse_url(&target).filter(|u| is_public_host(&host_of(u))) else {
        return plain(StatusCode::BAD_REQUEST, "Unsupported image address");
    };
    let key = cache_key(&["img", &target]);
    if let Some(cached) = IMAGES.get(&key).await {
        return send_bytes(&cached.content_type, cached.body, 86400);
    }
    let headers = upstream_headers("image/avif,image/webp,image/png,image/*;q=0.8");
    let Ok(mut upstream) = net.fetch_raw(parsed.as_str(), Method::GET, &headers, None, effective_timeout(10_000)).await else {
        return plain(StatusCode::GATEWAY_TIMEOUT, "Image unavailable");
    };
    let kind = content_type(&upstream);
    let length = upstream.content_length().unwrap_or(0);
    if !upstream.status().is_success() || !kind.starts_with("image/") || kind.contains("svg") || length > MAX_IMAGE_BYTES {
        return plain(StatusCode::BAD_GATEWAY, "Image unavailable");
    }
    // Stream the image as it arrives, keeping a copy of small ones.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    let cache_type = kind.clone();
    tokio::spawn(async move {
        let mut total: u64 = 0;
        let mut kept: Vec<u8> = Vec::new();
        loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    total += chunk.len() as u64;
                    if total > MAX_IMAGE_BYTES {
                        let _ = tx.send(Err(std::io::Error::other("image too large"))).await;
                        return;
                    }
                    if total as usize <= MAX_CACHED_BYTES {
                        kept.extend_from_slice(&chunk);
                    }
                    if tx.send(Ok(chunk)).await.is_err() {
                        return;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
                    return;
                }
            }
        }
        if total as usize <= MAX_CACHED_BYTES {
            IMAGES.set(key, Image { content_type: cache_type, body: Bytes::from(kept) }).await;
        }
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|item| (item, rx)) });
    proxy_headers(Response::builder())
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "public, max-age=86400, immutable")
        .body(Body::from_stream(stream))
        .unwrap()
}

static FAVICONS: LazyLock<TtlCache<String, Image>> = LazyLock::new(|| TtlCache::new(4000, Duration::from_secs(7 * 24 * 3600)));

fn letter_icon(host: &str) -> Image {
    static PREFIX: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^(www\d?|m)\.").unwrap());
    let name = PREFIX.replace(host, "");
    let letter = name.chars().find(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).unwrap_or('?');
    let mut hash: u32 = 0;
    for ch in name.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
    }
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="9" fill="hsl({} 52% 50%)"/><text x="16" y="21.6" text-anchor="middle" font-family="system-ui,-apple-system,Segoe UI,sans-serif" font-size="17" font-weight="700" fill="#fff">{}</text></svg>"##,
        hash % 360,
        escape_html(&letter.to_string())
    );
    Image { content_type: "image/svg+xml".into(), body: Bytes::from(svg) }
}

async fn fetch_icon(net: &Upstream, url: &str) -> Option<Image> {
    let response = net.fetch_raw(url, Method::GET, &upstream_headers("image/*"), None, effective_timeout(4000)).await.ok()?;
    let kind = content_type(&response);
    if !response.status().is_success() || !(kind.starts_with("image/") || kind == "application/octet-stream") || kind.contains("svg") {
        return None;
    }
    let body = response.bytes().await.ok()?;
    if body.len() < 70 || body.len() > 200_000 {
        return None;
    }
    Some(Image { content_type: if kind == "application/octet-stream" { "image/x-icon".into() } else { kind }, body })
}

async fn get_favicon(net: &Upstream, host: &str) -> Image {
    FAVICONS
        .wrap(host.to_string(), async {
            let mut candidates = vec![format!("https://icons.duckduckgo.com/ip3/{host}.ico")];
            let parts: Vec<&str> = host.split('.').collect();
            let parent = parts[parts.len().saturating_sub(2)..].join(".");
            if parent != host {
                candidates.push(format!("https://icons.duckduckgo.com/ip3/{parent}.ico"));
            }
            for candidate in candidates {
                if let Some(found) = fetch_icon(net, &candidate).await {
                    return Ok::<_, ()>(found);
                }
            }
            Ok(letter_icon(host))
        })
        .await
        .unwrap_or_else(|_| letter_icon(host))
}

/// Starts fetching icons for a results page before the browser asks for them.
pub fn warm_favicons(hosts: impl IntoIterator<Item = String>, net: &Upstream) {
    let unique: HashSet<String> = hosts.into_iter().collect();
    for host in unique {
        if !host.is_empty() && is_hostname(&host) && is_public_host(&host) {
            let net = net.clone();
            tokio::spawn(async move {
                get_favicon(&net, &host).await;
            });
        }
    }
}

pub async fn handle_favicon(raw_host: &str, net: Upstream) -> Response<Body> {
    let host = decode_component(raw_host).unwrap_or_default().to_lowercase();
    if !is_hostname(&host) || !is_public_host(&host) {
        return plain(StatusCode::BAD_REQUEST, "Bad host");
    }
    let icon = get_favicon(&net, &host).await;
    send_bytes(&icon.content_type, icon.body, 7 * 86400)
}
