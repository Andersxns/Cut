//! Building responses: compression, streaming and static files.

use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, LazyLock, Mutex};

use axum::body::Body;
use base64::Engine;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Response, StatusCode, header};
use include_dir::{Dir, include_dir};
use sha1::{Digest, Sha1};

use crate::config::CONFIG;

static PUBLIC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/public");

#[derive(Clone, Copy, PartialEq)]
pub enum Encoding {
    Brotli,
    Gzip,
}

pub fn pick_encoding(headers: &HeaderMap) -> Option<Encoding> {
    let accepted = headers.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("");
    let has = |name: &str| accepted.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == name);
    if has("br") {
        Some(Encoding::Brotli)
    } else if has("gzip") {
        Some(Encoding::Gzip)
    } else {
        None
    }
}

fn encoding_name(e: Encoding) -> &'static str {
    match e {
        Encoding::Brotli => "br",
        Encoding::Gzip => "gzip",
    }
}

pub fn compress(data: &[u8], encoding: Encoding, best: bool) -> Vec<u8> {
    match encoding {
        Encoding::Brotli => {
            let mut out = Vec::new();
            {
                let mut w = brotli::CompressorWriter::new(&mut out, 4096, if best { 11 } else { 5 }, 22);
                w.write_all(data).unwrap();
            }
            out
        }
        Encoding::Gzip => {
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(if best { 9 } else { 6 }));
            w.write_all(data).unwrap();
            w.finish().unwrap()
        }
    }
}

/// A complete response body, compressed when that's worth it.
pub fn send(req_headers: &HeaderMap, status: StatusCode, body: impl Into<Vec<u8>>, content_type: &str, extra: &[(&str, String)]) -> Response<Body> {
    let mut body: Vec<u8> = body.into();
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::VARY, "Accept-Encoding");
    let textual = ["text", "json", "javascript", "xml", "svg"].iter().any(|t| content_type.contains(t));
    if body.len() > 1024
        && textual
        && let Some(encoding) = pick_encoding(req_headers)
    {
        body = compress(&body, encoding, false);
        builder = builder.header(header::CONTENT_ENCODING, encoding_name(encoding));
    }
    for (name, value) in extra {
        builder = builder.header(*name, value);
    }
    builder.header(header::CONTENT_LENGTH, body.len()).body(Body::from(body)).unwrap()
}

pub fn redirect(location: &str, status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::LOCATION, HeaderValue::from_str(location).unwrap_or_else(|_| HeaderValue::from_static("/")))
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, 0)
        .body(Body::empty())
        .unwrap()
}

// ---------- Streaming ----------

/// A writer whose output can be taken a piece at a time.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn take(&self) -> Bytes {
        Bytes::from(std::mem::take(&mut *self.0.lock().unwrap()))
    }
}

enum Encoder {
    Plain,
    Gzip(Box<flate2::write::GzEncoder<Shared>>),
    Brotli(Box<brotli::CompressorWriter<Shared>>),
}

/// An HTML page sent in pieces: the shell goes out immediately, results follow.
pub struct Stream {
    out: Shared,
    encoder: Encoder,
    tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
}

impl Stream {
    pub fn open(req_headers: &HeaderMap, extra: &[(&str, String)]) -> (Stream, Response<Body>) {
        let encoding = pick_encoding(req_headers);
        let out = Shared::default();
        let encoder = match encoding {
            Some(Encoding::Brotli) => Encoder::Brotli(Box::new(brotli::CompressorWriter::new(out.clone(), 4096, 5, 22))),
            Some(Encoding::Gzip) => Encoder::Gzip(Box::new(flate2::write::GzEncoder::new(out.clone(), flate2::Compression::new(6)))),
            None => Encoder::Plain,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let mut builder = Response::builder()
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::VARY, "Accept-Encoding")
            .header("X-Accel-Buffering", "no");
        if let Some(e) = encoding {
            builder = builder.header(header::CONTENT_ENCODING, encoding_name(e));
        }
        for (name, value) in extra {
            builder = builder.header(*name, value);
        }
        let stream =
            futures::stream::unfold(
                rx,
                |mut rx: tokio::sync::mpsc::Receiver<Result<Bytes, std::io::Error>>| async move { rx.recv().await.map(|item| (item, rx)) },
            );
        (Stream { out, encoder, tx }, builder.body(Body::from_stream(stream)).unwrap())
    }

    fn write_raw(&mut self, chunk: &[u8]) {
        let _ = match &mut self.encoder {
            Encoder::Plain => self.out.write_all(chunk),
            Encoder::Gzip(w) => w.write_all(chunk),
            Encoder::Brotli(w) => w.write_all(chunk),
        };
    }

    /// Writes a piece and sends everything written so far.
    pub async fn send(&mut self, chunk: &str) {
        self.write_raw(chunk.as_bytes());
        let _ = match &mut self.encoder {
            Encoder::Plain => Ok(()),
            Encoder::Gzip(w) => w.flush(),
            Encoder::Brotli(w) => w.flush(),
        };
        let bytes = self.out.take();
        if !bytes.is_empty() {
            let _ = self.tx.send(Ok(bytes)).await;
        }
    }

    pub async fn end(mut self, chunk: &str) {
        self.write_raw(chunk.as_bytes());
        match std::mem::replace(&mut self.encoder, Encoder::Plain) {
            Encoder::Plain => {}
            Encoder::Gzip(w) => {
                let _ = w.finish();
            }
            Encoder::Brotli(w) => drop(w), // finishes the stream
        }
        let bytes = self.out.take();
        if !bytes.is_empty() {
            let _ = self.tx.send(Ok(bytes)).await;
        }
    }
}

// ---------- Static files ----------

pub struct StaticFile {
    body: Bytes,
    content_type: &'static str,
    etag: String,
    br: Option<Bytes>,
    gzip: Option<Bytes>,
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

fn load(rel: &str) -> Option<StaticFile> {
    // In development, files are read from disk so edits show up on reload.
    let body = if CONFIG.dev {
        std::fs::read(std::path::Path::new("public").join(rel)).ok().or_else(|| PUBLIC.get_file(rel).map(|f| f.contents().to_vec()))?
    } else {
        PUBLIC.get_file(rel)?.contents().to_vec()
    };
    let content_type = mime(rel);
    let compressible = ["text", "javascript", "svg", "manifest"].iter().any(|t| content_type.contains(t));
    let digest = Sha1::digest(&body);
    let etag = format!("\"{}\"", &base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)[..16]);
    Some(StaticFile {
        br: compressible.then(|| Bytes::from(compress(&body, Encoding::Brotli, true))),
        gzip: compressible.then(|| Bytes::from(compress(&body, Encoding::Gzip, true))),
        body: Bytes::from(body),
        content_type,
        etag,
    })
}

static STATIC: LazyLock<Mutex<HashMap<String, Arc<StaticFile>>>> = LazyLock::new(Default::default);

/// A file under /static/, by its path after /static/.
pub fn get_static(rel: &str) -> Option<Arc<StaticFile>> {
    if rel.contains("..") {
        return None;
    }
    if !CONFIG.dev
        && let Some(file) = STATIC.lock().unwrap().get(rel)
    {
        return Some(file.clone());
    }
    let file = Arc::new(load(rel)?);
    STATIC.lock().unwrap().insert(rel.to_string(), file.clone());
    Some(file)
}

pub fn asset_hash() -> String {
    let mut hash = Sha1::new();
    for rel in ["css/cut.css", "js/cut.js"] {
        if let Some(file) = get_static(rel) {
            hash.update(&file.body);
        }
    }
    hex::encode(hash.finalize())[..10].to_string()
}

pub static ASSET_VERSION: LazyLock<String> = LazyLock::new(asset_hash);

pub fn asset_version() -> String {
    if CONFIG.dev { asset_hash() } else { ASSET_VERSION.clone() }
}

pub fn serve_static(req_headers: &HeaderMap, file: &StaticFile) -> Response<Body> {
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, file.content_type)
        .header(header::ETAG, &file.etag)
        .header(header::CACHE_CONTROL, if CONFIG.dev { "no-cache" } else { "public, max-age=31536000, immutable" })
        .header(header::VARY, "Accept-Encoding")
        .header("Cross-Origin-Resource-Policy", "same-origin");
    if req_headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(file.etag.as_str()) {
        return builder.status(StatusCode::NOT_MODIFIED).body(Body::empty()).unwrap();
    }
    let (body, encoding) = match pick_encoding(req_headers) {
        Some(Encoding::Brotli) if file.br.is_some() => (file.br.clone().unwrap(), Some("br")),
        Some(Encoding::Gzip) if file.gzip.is_some() => (file.gzip.clone().unwrap(), Some("gzip")),
        _ => (file.body.clone(), None),
    };
    let mut builder = builder.header(header::CONTENT_LENGTH, body.len());
    if let Some(e) = encoding {
        builder = builder.header(header::CONTENT_ENCODING, e);
    }
    builder.body(Body::from(body)).unwrap()
}
