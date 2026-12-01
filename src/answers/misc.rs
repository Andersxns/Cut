//! Small offline answers. Anything random that you might actually use
//! (passwords) is generated in your browser, never on the server.

use std::sync::LazyLock;

use base64::Engine;
use regex::Regex;
use sha2::Digest;

use super::Answer;
use crate::util::text::{iso_string, now_ms};
use crate::util::url::{decode_component, encode_component};

macro_rules! re {
    ($e:expr) => {
        LazyLock::new(|| Regex::new($e).unwrap())
    };
}

/// A uniformly random integer in lo..=hi.
pub fn random_int(lo: i64, hi: i64) -> i64 {
    let span = (hi - lo + 1) as u64;
    let limit = u64::MAX - u64::MAX % span;
    loop {
        let n: u64 = rand::random();
        if n < limit {
            return lo + (n % span) as i64;
        }
    }
}

static COLOR_PREFIX: LazyLock<Regex> = re!(r"(?i)^(colou?r|hex|rgb|hsl)\s+");
static COLOR_WORD: LazyLock<Regex> = re!(r"(?i)^(colou?r|hex)\s");
static HEX: LazyLock<Regex> = re!(r"(?i)^#?([0-9a-f]{3}|[0-9a-f]{6})$");
static RGB: LazyLock<Regex> = re!(r"(?i)^rgba?\(\s*(\d{1,3})\s*[, ]\s*(\d{1,3})\s*[, ]\s*(\d{1,3})\s*(?:[,/]\s*[\d.]+%?\s*)?\)$");
static HSL: LazyLock<Regex> =
    re!(r"(?i)^hsla?\(\s*(\d{1,3}(?:\.\d+)?)(?:deg)?\s*[, ]\s*(\d{1,3}(?:\.\d+)?)%\s*[, ]\s*(\d{1,3}(?:\.\d+)?)%\s*(?:[,/]\s*[\d.]+%?\s*)?\)$");
static COLOR_VALUE_AHEAD: LazyLock<Regex> = re!(r"(?i)^(#|rgb|hsl|[0-9a-f]{6}$)");

fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

fn color(query: &str) -> Option<Answer> {
    let trimmed = query.trim();
    // "color #fff", "hex ff0000": drop the word when a value follows.
    let q = match COLOR_PREFIX.find(trimmed) {
        Some(m) if COLOR_VALUE_AHEAD.is_match(&trimmed[m.end()..]) => &trimmed[m.end()..],
        _ => trimmed,
    };
    let (r, g, b): (u32, u32, u32);
    if let Some(m) = HEX.captures(q).filter(|_| q.starts_with('#') || COLOR_WORD.is_match(query)) {
        let hex: String = if m[1].len() == 3 { m[1].chars().flat_map(|c| [c, c]).collect() } else { m[1].to_string() };
        let part = |i: usize| u32::from_str_radix(&hex[i..i + 2], 16).unwrap();
        (r, g, b) = (part(0), part(2), part(4));
    } else if let Some(m) = RGB.captures(q) {
        let v = |i: usize| m[i].parse::<u32>().unwrap();
        (r, g, b) = (v(1), v(2), v(3));
        if r > 255 || g > 255 || b > 255 {
            return None;
        }
    } else {
        let m = HSL.captures(q)?;
        let h = m[1].parse::<f64>().unwrap() % 360.0;
        let s = m[2].parse::<f64>().unwrap() / 100.0;
        let l = m[3].parse::<f64>().unwrap() / 100.0;
        let k = |n: f64| (n + h / 30.0) % 12.0;
        let a = s * l.min(1.0 - l);
        let f = |n: f64| l - a * (-1f64).max((k(n) - 3.0).min((9.0 - k(n)).min(1.0)));
        let to = |v: f64| js_round(v * 255.0) as u32;
        (r, g, b) = (to(f(0.0)), to(f(8.0)), to(f(4.0)));
    }
    let hex = format!("#{r:02x}{g:02x}{b:02x}");
    let (rn, gn, bn) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = rn.max(gn).max(bn);
    let min = rn.min(gn).min(bn);
    let l = (max + min) / 2.0;
    let d = max - min;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let mut h = 0.0;
    if d != 0.0 {
        h = if max == rn {
            ((gn - bn) / d) % 6.0
        } else if max == gn {
            (bn - rn) / d + 2.0
        } else {
            (rn - gn) / d + 4.0
        };
        h = (js_round(h * 60.0 + 360.0) as i64 % 360) as f64;
    }
    let lin = |v: f64| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let luminance = 0.2126 * lin(rn) + 0.7152 * lin(gn) + 0.0722 * lin(bn);
    let k = 1.0 - max;
    let cmyk: Vec<i64> = if k == 1.0 {
        vec![0, 0, 0, 100]
    } else {
        [rn, gn, bn].iter().map(|v| js_round((1.0 - v - k) / (1.0 - k) * 100.0) as i64).chain([js_round(k * 100.0) as i64]).collect()
    };
    Some(Answer::Color {
        hex,
        rgb: format!("rgb({r}, {g}, {b})"),
        hsl: format!("hsl({}, {}%, {}%)", h, js_round(s * 100.0), js_round(l * 100.0)),
        cmyk: format!("cmyk({}%)", cmyk.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("%, ")),
        ink: if luminance > 0.45 { "#111111" } else { "#ffffff" }.into(),
    })
}

static HASH: LazyLock<Regex> = re!(r"(?is)^(md5|sha-?1|sha-?256|sha-?384|sha-?512)(?:\s+hash)?\s+(.+)$");

fn hash(query: &str) -> Option<Answer> {
    let m = HASH.captures(query)?;
    let input = m[2].to_string();
    let bytes = input.as_bytes();
    let (name, output) = match m[1].to_lowercase().replace('-', "").as_str() {
        "md5" => ("MD5", hex::encode(md5::Md5::digest(bytes))),
        "sha1" => ("SHA1", hex::encode(sha1::Sha1::digest(bytes))),
        "sha256" => ("SHA256", hex::encode(sha2::Sha256::digest(bytes))),
        "sha384" => ("SHA384", hex::encode(sha2::Sha384::digest(bytes))),
        _ => ("SHA512", hex::encode(sha2::Sha512::digest(bytes))),
    };
    Some(Answer::Code { title: format!("{name} hash"), input, output })
}

static BASE64_CMD: LazyLock<Regex> = re!(r"(?is)^(?:base64\s+(encode|decode)|(encode|decode)\s+base64)\s+(.+)$");
static URL_CMD: LazyLock<Regex> = re!(r"(?is)^(?:url\s?(encode|decode)|(encode|decode)\s+url)\s+(.+)$");
static BASE64_TEXT: LazyLock<Regex> = re!(r"^[A-Za-z0-9+/_-]+=*$");

fn codec(query: &str) -> Option<Answer> {
    if let Some(m) = BASE64_CMD.captures(query) {
        let mode = m.get(1).or(m.get(2)).unwrap().as_str().to_lowercase();
        let input = m[3].to_string();
        if mode == "encode" {
            let output = base64::engine::general_purpose::STANDARD.encode(input.as_bytes());
            return Some(Answer::Code { title: "Base64 encoded".into(), input, output });
        }
        let trimmed = input.trim();
        if !BASE64_TEXT.is_match(trimmed) {
            return None;
        }
        // Node accepts either alphabet, with or without padding.
        let mut normalized: String = trimmed.trim_end_matches('=').replace('-', "+").replace('_', "/");
        if normalized.len() % 4 == 1 {
            normalized.pop();
        }
        let bytes =
            base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, base64::engine::general_purpose::NO_PAD.with_decode_allow_trailing_bits(true))
                .decode(normalized)
                .ok()?;
        let output = String::from_utf8_lossy(&bytes).into_owned();
        if output.contains('\u{fffd}') {
            return None;
        }
        return Some(Answer::Code { title: "Base64 decoded".into(), input, output });
    }
    let m = URL_CMD.captures(query)?;
    let mode = m.get(1).or(m.get(2)).unwrap().as_str().to_lowercase();
    let input = m[3].to_string();
    let (title, output) = if mode == "encode" { ("URL encoded", encode_component(&input)) } else { ("URL decoded", decode_component(&input)?) };
    Some(Answer::Code { title: title.into(), input, output })
}

static UUID: LazyLock<Regex> = re!(r"^(uuid|guid|uuid ?v?4|random uuid|generate (a )?uuid|uuid generator)$");
static PASSWORD: LazyLock<Regex> =
    re!(r"^(?:generate (?:a )?|random |strong |secure )?(?:password|passphrase|pw)(?: generator)?(?:\s+(\d{1,3}))?(?: (?:chars|characters))?$");
static COIN: LazyLock<Regex> = re!(r"^(flip a coin|coin flip|flip coin|coin toss|toss a coin|heads or tails\??)$");
static DICE: LazyLock<Regex> = re!(r"^(?:roll\s+)?(?:(\d{1,2})\s*)?d(\d{1,3})$|^roll(?: (?:a|one|(\d{1,2})))? (?:die|dice|d6)$|^(?:dice roll|roll the dice)$");
static RANDOM: LazyLock<Regex> =
    re!(r"^(?:random number|random integer|rng|pick a number)(?:\s+(?:between|from)\s+(-?\d{1,9})\s+(?:and|to|-)\s+(-?\d{1,9}))?$");
static STOPWATCH: LazyLock<Regex> = re!(r"^(stopwatch|online stopwatch|start stopwatch)$");
static TIMER: LazyLock<Regex> = re!(
    r"^(?:set (?:a )?)?timer(?:\s+(?:for\s+)?(\d{1,4})\s*(s|sec|secs|seconds?|m|min|mins|minutes?|h|hr|hrs|hours?)?)?$|^(\d{1,4})\s*(s|sec|secs|seconds?|m|min|mins|minutes?|h|hr|hrs|hours?)\s+timer$"
);

fn generators(query: &str) -> Option<Answer> {
    let q = query.trim().to_lowercase();
    if UUID.is_match(&q) {
        return Some(Answer::Uuid(uuid::Uuid::new_v4().to_string()));
    }
    if let Some(m) = PASSWORD.captures(&q) {
        let length = m.get(1).and_then(|n| n.as_str().parse::<u32>().ok()).filter(|n| *n > 0).unwrap_or(20);
        return Some(Answer::Password(length.clamp(6, 128)));
    }
    if COIN.is_match(&q) {
        return Some(Answer::Coin(if random_int(0, 1) == 1 { "Heads" } else { "Tails" }));
    }
    if let Some(m) = DICE.captures(&q) {
        let n = |i: usize| m.get(i).and_then(|x| x.as_str().parse::<u32>().ok());
        let explicit = n(1).or(n(3)).filter(|c| *c > 0);
        let count = explicit.unwrap_or(if q.contains("dice") && m.get(1).is_none() { 2 } else { 1 }).min(20);
        let sides = n(2).filter(|s| *s > 0).unwrap_or(6).clamp(2, 1000);
        let rolls: Vec<u32> = (0..count).map(|_| random_int(1, sides as i64) as u32).collect();
        let total = rolls.iter().sum();
        return Some(Answer::Dice { count, sides, rolls, total });
    }
    if let Some(m) = RANDOM.captures(&q) {
        let (mut lo, mut hi) = match (m.get(1), m.get(2)) {
            (Some(a), Some(b)) => (a.as_str().parse::<i64>().unwrap(), b.as_str().parse::<i64>().unwrap()),
            _ => (1, 100),
        };
        if lo > hi {
            std::mem::swap(&mut lo, &mut hi);
        }
        return Some(Answer::Random { lo, hi, value: random_int(lo, hi) });
    }
    if STOPWATCH.is_match(&q) {
        return Some(Answer::Stopwatch);
    }
    if let Some(m) = TIMER.captures(&q) {
        let n = m.get(1).or(m.get(3)).and_then(|x| x.as_str().parse::<u64>().ok()).filter(|n| *n > 0).unwrap_or(5);
        let unit = m.get(2).or(m.get(4)).map(|u| u.as_str().chars().next().unwrap()).unwrap_or('m');
        let seconds = (n * match unit {
            's' => 1,
            'h' => 3600,
            _ => 60,
        })
        .min(24 * 3600);
        return Some(Answer::Timer(seconds));
    }
    None
}

pub const LOREM: [&str; 5] = [
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat.",
    "Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim id est laborum.",
    "Sed ut perspiciatis unde omnis iste natus error sit voluptatem accusantium doloremque laudantium, totam rem aperiam, eaque ipsa quae ab illo inventore veritatis et quasi architecto beatae vitae dicta sunt explicabo.",
    "Nemo enim ipsam voluptatem quia voluptas sit aspernatur aut odit aut fugit, sed quia consequuntur magni dolores eos qui ratione voluptatem sequi nesciunt. Neque porro quisquam est, qui dolorem ipsum quia dolor sit amet.",
    "At vero eos et accusamus et iusto odio dignissimos ducimus qui blanditiis praesentium voluptatum deleniti atque corrupti quos dolores et quas molestias excepturi sint occaecati cupiditate non provident.",
];

static LOREM_Q: LazyLock<Regex> = re!(r"^lorem(?: ipsum)?(?: generator)?(?:\s+(\d{1,2}))?(?: paragraphs?)?$");
static NOW_Q: LazyLock<Regex> = re!(r"^(unix time(stamp)?|current (unix )?timestamp|epoch( time)?|timestamp)$");
static AT_Q: LazyLock<Regex> = re!(r"^(?:unix|timestamp|epoch|unix timestamp)\s+(-?\d{1,13})$");

fn text(query: &str) -> Option<Answer> {
    let q = query.trim().to_lowercase();
    if let Some(m) = LOREM_Q.captures(&q) {
        let count = m.get(1).and_then(|n| n.as_str().parse::<usize>().ok()).filter(|n| *n > 0).unwrap_or(2).clamp(1, 10);
        return Some(Answer::Lorem((0..count).map(|i| LOREM[i % LOREM.len()]).collect()));
    }
    if NOW_Q.is_match(&q) {
        return Some(Answer::Timestamp { live: true, value: now_ms() / 1000, iso: String::new(), utc: String::new() });
    }
    let m = AT_Q.captures(&q)?;
    let n: i64 = m[1].parse().ok()?;
    let ms = if n.abs() >= 100_000_000_000 { n } else { n * 1000 };
    let date = crate::util::text::datetime(ms)?;
    Some(Answer::Timestamp { live: false, value: n, iso: iso_string(ms), utc: date.format("%a, %d %b %Y %H:%M:%S GMT").to_string() })
}

pub fn misc_answer(query: &str) -> Option<Answer> {
    color(query).or_else(|| hash(query)).or_else(|| codec(query)).or_else(|| generators(query)).or_else(|| text(query))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_answers() {
        match misc_answer("#ff8000") {
            Some(Answer::Color { hex, rgb, hsl, .. }) => {
                assert_eq!(hex, "#ff8000");
                assert_eq!(rgb, "rgb(255, 128, 0)");
                assert_eq!(hsl, "hsl(30, 100%, 50%)");
            }
            other => panic!("{other:?}"),
        }
        match misc_answer("md5 hello") {
            Some(Answer::Code { output, .. }) => assert_eq!(output, "5d41402abc4b2a76b9719d911017c592"),
            other => panic!("{other:?}"),
        }
        match misc_answer("base64 decode aGVsbG8") {
            Some(Answer::Code { output, .. }) => assert_eq!(output, "hello"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(misc_answer("roll 3d6"), Some(Answer::Dice { count: 3, sides: 6, .. })));
        assert!(matches!(misc_answer("timer 10 min"), Some(Answer::Timer(600))));
        assert!(matches!(misc_answer("lorem ipsum 3"), Some(Answer::Lorem(p)) if p.len() == 3));
        assert!(misc_answer("rust ownership").is_none());
    }
}
