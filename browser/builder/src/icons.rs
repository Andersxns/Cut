//! Draws Cut's icons without image libraries: shapes are "inside" tests in a
//! 256-unit design space, supersampled for smooth edges. The mark is the
//! same geometry as Cut Search's logo.

use std::io::Write;

pub const ORANGE: &str = "#e0552b";
pub const PURPLE: &str = "#7b3fe4";

fn rgb(hex: &str) -> [u8; 3] {
    let p = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    [p(1), p(3), p(5)]
}

// ---------- The mark (48-unit geometry) ----------
//
// A disc of radius R centred on (24, 24), cut along x + y = 48. Each half
// keeps GAP/2 away from the cut, the upper half slides SLIDE units along it,
// and corners are rounded with radius ROUND.

const R: f64 = 21.0;
const GAP: f64 = 4.8;
const SLIDE: f64 = 1.6;
const ROUND: f64 = 3.2;

struct Geometry {
    r: f64,
    m: f64,
    s: f64,
}

fn geometry() -> Geometry {
    let r = R - ROUND;
    let m = GAP / 2.0 + ROUND * std::f64::consts::SQRT_2;
    Geometry { r, m, s: (2.0 * r * r - m * m).sqrt() }
}

fn segment_distance(px: f64, py: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

/// Distance from (u, v), relative to the disc centre, to one inset half.
/// side < 0 is the upper half (u + v <= -m), side > 0 the lower.
fn distance_to_half(u: f64, v: f64, side: i32) -> f64 {
    let Geometry { r, m, s } = geometry();
    let inside = |a: f64, b: f64| if side < 0 { a + b <= -m } else { a + b >= m };
    let length = u.hypot(v);
    if length <= r && inside(u, v) {
        return 0.0;
    }
    let mut best = f64::INFINITY;
    if length > r && inside(u / length * r, v / length * r) {
        best = length - r;
    }
    let chord = if side < 0 {
        (((-m + s) / 2.0, (-m - s) / 2.0), ((-m - s) / 2.0, (-m + s) / 2.0))
    } else {
        (((m + s) / 2.0, (m - s) / 2.0), ((m - s) / 2.0, (m + s) / 2.0))
    };
    best.min(segment_distance(u, v, chord.0, chord.1))
}

/// Whether a point of the 48-unit design space is inside the mark.
pub fn in_mark(u: f64, v: f64) -> bool {
    distance_to_half(u - SLIDE - 24.0, v + SLIDE - 24.0, -1) <= ROUND || distance_to_half(u - 24.0, v - 24.0, 1) <= ROUND
}

pub type Shape = Box<dyn Fn(f64, f64) -> bool + Send + Sync>;

/// The mark, drawn in the box [x0, y0, size] of the 256-unit space.
pub fn mark(x0: f64, y0: f64, size: f64) -> Shape {
    Box::new(move |x, y| in_mark((x - x0) / size * 48.0, (y - y0) / size * 48.0))
}

// ---------- Other shapes ----------

fn round_rect_test(x0: f64, y0: f64, x1: f64, y1: f64, radius: f64, x: f64, y: f64) -> bool {
    let dx = (x0 + radius - x).max(0.0).max(x - (x1 - radius));
    let dy = (y0 + radius - y).max(0.0).max(y - (y1 - radius));
    x >= x0 && x <= x1 && y >= y0 && y <= y1 && dx * dx + dy * dy <= radius * radius
}

pub fn round_rect(x0: f64, y0: f64, x1: f64, y1: f64, radius: f64) -> Shape {
    Box::new(move |x, y| round_rect_test(x0, y0, x1, y1, radius, x, y))
}

// A page whose top-right corner is folded over along x - y = FOLD.
const FOLD: f64 = 140.0;

fn page(inset: f64) -> Shape {
    Box::new(move |x, y| {
        round_rect_test(44.0 + inset, 14.0 + inset, 212.0 - inset, 242.0 - inset, (14.0 - inset).max(2.0), x, y)
            && x - y <= FOLD - inset * std::f64::consts::SQRT_2
    })
}

fn fold() -> Shape {
    Box::new(|x, y| x >= 154.0 && y <= 72.0 && x - y <= FOLD)
}

// ---------- Rasterizing ----------

pub struct Layer {
    pub inside: Shape,
    pub color: [u8; 3],
}

pub fn layer(inside: Shape, color: &str) -> Layer {
    Layer { inside, color: rgb(color) }
}

pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Paints the layers in order onto a square of `size` pixels.
pub fn rasterize(size: usize, layers: &[Layer]) -> Image {
    let ss = if size <= 32 {
        8
    } else if size <= 128 {
        5
    } else {
        3
    };
    let mut px = vec![0u8; size * size * 4];
    for py in 0..size {
        for pxl in 0..size {
            let (mut r0, mut g0, mut b0, mut a0) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (pxl as f64 + (sx as f64 + 0.5) / ss as f64) / size as f64 * 256.0;
                    let y = (py as f64 + (sy as f64 + 0.5) / ss as f64) / size as f64 * 256.0;
                    if let Some(l) = layers.iter().rev().find(|l| (l.inside)(x, y)) {
                        r0 += l.color[0] as u32;
                        g0 += l.color[1] as u32;
                        b0 += l.color[2] as u32;
                        a0 += 1;
                    }
                }
            }
            let i = (py * size + pxl) * 4;
            if a0 > 0 {
                px[i] = (r0 as f64 / a0 as f64).round() as u8;
                px[i + 1] = (g0 as f64 / a0 as f64).round() as u8;
                px[i + 2] = (b0 as f64 / a0 as f64).round() as u8;
            }
            px[i + 3] = (a0 as f64 / (ss * ss) as f64 * 255.0).round() as u8;
        }
    }
    Image { width: size, height: size, rgba: px }
}

// ---------- Encoders ----------

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

pub fn png(img: &Image) -> Vec<u8> {
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(img.width as u32).to_be_bytes());
    header.extend_from_slice(&(img.height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut rows = Vec::with_capacity(img.height * (img.width * 4 + 1));
    for y in 0..img.height {
        rows.push(0);
        rows.extend_from_slice(&img.rgba[y * img.width * 4..(y + 1) * img.width * 4]);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&rows).unwrap();
    let mut out = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    png_chunk(&mut out, b"IHDR", &header);
    png_chunk(&mut out, b"IDAT", &z.finish().unwrap());
    png_chunk(&mut out, b"IEND", &[]);
    out
}

/// 32-bit DIB for classic icon entries (bottom-up BGRA plus an empty AND mask).
fn dib(img: &Image) -> Vec<u8> {
    let size = img.width;
    let mask_row = size.div_ceil(32) * 4;
    let mut out = vec![0u8; 40 + size * size * 4 + mask_row * size];
    out[0..4].copy_from_slice(&40u32.to_le_bytes());
    out[4..8].copy_from_slice(&(size as i32).to_le_bytes());
    out[8..12].copy_from_slice(&((size * 2) as i32).to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes());
    out[14..16].copy_from_slice(&32u16.to_le_bytes());
    out[20..24].copy_from_slice(&((size * size * 4 + mask_row * size) as u32).to_le_bytes());
    for y in 0..size {
        for x in 0..size {
            let src = ((size - 1 - y) * size + x) * 4;
            let dst = 40 + (y * size + x) * 4;
            out[dst] = img.rgba[src + 2];
            out[dst + 1] = img.rgba[src + 1];
            out[dst + 2] = img.rgba[src];
            out[dst + 3] = img.rgba[src + 3];
        }
    }
    out
}

/// Windows .ico: classic bitmaps for small sizes (or PNG everywhere), PNG for 256.
pub fn ico(images: &[Image], png_only: bool) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = images.iter().map(|img| if png_only || img.width >= 256 { png(img) } else { dib(img) }).collect();
    let mut out = vec![0u8; 6 + images.len() * 16];
    out[2..4].copy_from_slice(&1u16.to_le_bytes());
    out[4..6].copy_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = out.len();
    for (i, (img, body)) in images.iter().zip(&bodies).enumerate() {
        let e = 6 + i * 16;
        let dim = if img.width >= 256 { 0 } else { img.width as u8 };
        out[e] = dim;
        out[e + 1] = dim;
        out[e + 4..e + 6].copy_from_slice(&1u16.to_le_bytes());
        out[e + 6..e + 8].copy_from_slice(&32u16.to_le_bytes());
        out[e + 8..e + 12].copy_from_slice(&(body.len() as u32).to_le_bytes());
        out[e + 12..e + 16].copy_from_slice(&(offset as u32).to_le_bytes());
        offset += body.len();
    }
    for body in bodies {
        out.extend(body);
    }
    out
}

// ---------- Cut Browser's icon set ----------

/// The app icon is the bare mark, like Firefox's own icon has no plate.
pub fn app_layers(color: &str) -> Vec<Layer> {
    vec![layer(mark(10.0, 10.0, 236.0), color)]
}

pub fn document_layers() -> Vec<Layer> {
    vec![layer(page(0.0), "#c9c9d1"), layer(page(4.0), "#ffffff"), layer(fold(), "#dcdce2"), layer(mark(76.0, 92.0, 104.0), ORANGE)]
}

/// A bowl that is square on its left side and round on its right (P and D).
fn bowl(x0: f64, y0: f64, x1: f64, y1: f64, radius: f64, stroke: f64) -> impl Fn(f64, f64) -> bool {
    let mid = (x0 + x1) / 2.0;
    let boxed = |x0: f64, y0: f64, x1: f64, y1: f64, x: f64, y: f64| x >= x0 && x <= x1 && y >= y0 && y <= y1;
    move |x, y| {
        let outer = round_rect_test(x0, y0, x1, y1, radius, x, y) || boxed(x0, y0, mid, y1, x, y);
        let inner = round_rect_test(x0 + stroke, y0 + stroke, x1 - stroke, y1 - stroke, (radius - stroke).max(1.0), x, y)
            || boxed(x0 + stroke, y0 + stroke, mid, y1 - stroke, x, y);
        outer && !inner
    }
}

fn letters() -> Shape {
    let bar = |x0: f64, y0: f64, x1: f64, y1: f64, x: f64, y: f64| round_rect_test(x0, y0, x1, y1, 2.0, x, y);
    let p_bowl = bowl(66.0, 162.0, 112.0, 198.0, 17.0, 13.0);
    let d_bowl = bowl(118.0, 162.0, 166.0, 214.0, 24.0, 14.0);
    Box::new(move |x, y| {
        bar(66.0, 162.0, 80.0, 214.0, x, y)
            || p_bowl(x, y)
            || d_bowl(x, y)
            || bar(174.0, 162.0, 188.0, 214.0, x, y)
            || bar(174.0, 162.0, 206.0, 175.0, x, y)
            || bar(174.0, 183.0, 200.0, 196.0, x, y)
    })
}

pub fn pdf_layers() -> Vec<Layer> {
    vec![
        layer(page(0.0), "#c9c9d1"),
        layer(page(4.0), "#ffffff"),
        layer(fold(), "#dcdce2"),
        layer(mark(92.0, 58.0, 72.0), ORANGE),
        layer(round_rect(44.0, 150.0, 212.0, 226.0, 6.0), "#d92d20"),
        layer(letters(), "#ffffff"),
    ]
}

pub const WINDOWS_ICON_SIZES: [usize; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

pub fn app_ico(color: &str) -> Vec<u8> {
    ico(&WINDOWS_ICON_SIZES.iter().map(|s| rasterize(*s, &app_layers(color))).collect::<Vec<_>>(), false)
}

pub fn document_ico() -> Vec<u8> {
    ico(&[16, 24, 32, 48, 64, 256].iter().map(|s| rasterize(*s, &document_layers())).collect::<Vec<_>>(), false)
}

pub fn pdf_ico() -> Vec<u8> {
    ico(&[16, 24, 32, 48, 64, 256].iter().map(|s| rasterize(*s, &pdf_layers())).collect::<Vec<_>>(), false)
}

pub fn app_png(size: usize, color: &str) -> Vec<u8> {
    png(&rasterize(size, &app_layers(color)))
}

/// A mark centred in a wider canvas (e.g. branding/about.png, 300×236).
pub fn centred_png(width: usize, height: usize, mark_size: f64) -> Vec<u8> {
    let side = width.max(height);
    let scale = mark_size / side as f64;
    let img = rasterize(side, &[layer(mark(128.0 - scale * 128.0, 128.0 - scale * 128.0, scale * 256.0), ORANGE)]);
    let (ox, oy) = ((side - width) / 2, (side - height) / 2);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let start = ((y + oy) * side + ox) * 4;
        rgba.extend_from_slice(&img.rgba[start..start + width * 4]);
    }
    png(&Image { width, height, rgba })
}

// ---------- Vector versions ----------

pub fn mark_svg(color: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="48" height="48">
  <g fill="{color}" stroke="{color}" stroke-width="6.4" stroke-linejoin="round">
    <path d="M34.238 6.836A17.8 17.8 0 0 0 10.036 31.038Z"/>
    <path d="M39.564 15.362A17.8 17.8 0 0 1 15.362 39.564Z"/>
  </g>
</svg>
"#
    )
}

/// "Cut Browser" set in the system UI face: "Cut" bold, the product name
/// lighter, as on Cut Search's home page.
pub fn wordmark_svg(fill: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 540 80">
  <text x="0" y="64" fill="{fill}" font-family="'Segoe UI Variable Display', 'Segoe UI', 'SF Pro Display', Cantarell, Ubuntu, 'Noto Sans', 'DejaVu Sans', sans-serif" font-size="76" font-weight="650" letter-spacing="-1.5">Cut<tspan font-weight="400" fill-opacity="0.66"> Browser</tspan></text>
</svg>
"#
    )
}

// ---------- Cut Search's site icons (public/img) ----------

/// The mark filling `scale` of a square, over an optional background.
fn site_icon(size: usize, scale: f64, background: Option<&str>) -> Vec<u8> {
    let color = rgb(ORANGE);
    let bg = background.map(rgb);
    const SS: usize = 6;
    let mark_size = size as f64 * scale;
    let offset = (size as f64 - mark_size) / 2.0;
    let mut rgba = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f64 + (sx as f64 + 0.5) / SS as f64 - offset) / mark_size * 48.0;
                    let y = (py as f64 + (sy as f64 + 0.5) / SS as f64 - offset) / mark_size * 48.0;
                    if in_mark(x, y) {
                        hits += 1;
                    }
                }
            }
            let coverage = hits as f64 / (SS * SS) as f64;
            let i = (py * size + px) * 4;
            for k in 0..3 {
                rgba[i + k] = match bg {
                    Some(bg) => (color[k] as f64 * coverage + bg[k] as f64 * (1.0 - coverage)).round() as u8,
                    None if hits > 0 => color[k],
                    None => 0,
                };
            }
            rgba[i + 3] = if bg.is_some() { 255 } else { (coverage * 255.0).round() as u8 };
        }
    }
    png(&Image { width: size, height: size, rgba })
}

/// Cut Search's favicon and app icons, by file name.
pub fn site_icons() -> Vec<(&'static str, Vec<u8>)> {
    let favicon_pngs: Vec<(usize, Vec<u8>)> = [16, 32, 48].iter().map(|s| (*s, site_icon(*s, 1.0, None))).collect();
    // favicon.ico holds PNG images (supported everywhere ICO is).
    let mut ico_bytes = vec![0u8; 6 + favicon_pngs.len() * 16];
    ico_bytes[2] = 1;
    ico_bytes[4] = favicon_pngs.len() as u8;
    let mut offset = ico_bytes.len();
    for (i, (size, data)) in favicon_pngs.iter().enumerate() {
        let e = 6 + i * 16;
        ico_bytes[e] = *size as u8;
        ico_bytes[e + 1] = *size as u8;
        ico_bytes[e + 4] = 1;
        ico_bytes[e + 6] = 32;
        ico_bytes[e + 8..e + 12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        ico_bytes[e + 12..e + 16].copy_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in &favicon_pngs {
        ico_bytes.extend_from_slice(data);
    }
    vec![
        ("favicon.ico", ico_bytes),
        ("apple-touch-icon.png", site_icon(180, 0.7, Some("#ffffff"))),
        ("icon-192.png", site_icon(192, 0.92, None)),
        ("icon-512.png", site_icon(512, 0.92, None)),
        ("icon-maskable-512.png", site_icon(512, 0.62, Some("#ffffff"))),
    ]
}
