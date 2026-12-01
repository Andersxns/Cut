//! Official daily reference rates from the European Central Bank. No API
//! key, no account, refreshed every few hours.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use super::Answer;
use crate::net::client::{Fetch, UpResult, Upstream, UpstreamError};
use crate::util::cache::TtlCache;
use crate::util::text::{format_locale, parse_float_prefix};

const CURRENCIES: &[(&str, &str)] = &[
    ("EUR", "Euro"),
    ("USD", "US dollar"),
    ("JPY", "Japanese yen"),
    ("CZK", "Czech koruna"),
    ("DKK", "Danish krone"),
    ("GBP", "British pound"),
    ("HUF", "Hungarian forint"),
    ("PLN", "Polish złoty"),
    ("RON", "Romanian leu"),
    ("SEK", "Swedish krona"),
    ("CHF", "Swiss franc"),
    ("ISK", "Icelandic króna"),
    ("NOK", "Norwegian krone"),
    ("TRY", "Turkish lira"),
    ("AUD", "Australian dollar"),
    ("BRL", "Brazilian real"),
    ("CAD", "Canadian dollar"),
    ("CNY", "Chinese yuan"),
    ("HKD", "Hong Kong dollar"),
    ("IDR", "Indonesian rupiah"),
    ("ILS", "Israeli shekel"),
    ("INR", "Indian rupee"),
    ("KRW", "South Korean won"),
    ("MXN", "Mexican peso"),
    ("MYR", "Malaysian ringgit"),
    ("NZD", "New Zealand dollar"),
    ("PHP", "Philippine peso"),
    ("SGD", "Singapore dollar"),
    ("THB", "Thai baht"),
    ("ZAR", "South African rand"),
    ("BGN", "Bulgarian lev"),
];

const ALIASES: &[(&str, &str)] = &[
    ("$", "USD"),
    ("us$", "USD"),
    ("dollar", "USD"),
    ("dollars", "USD"),
    ("buck", "USD"),
    ("bucks", "USD"),
    ("€", "EUR"),
    ("euro", "EUR"),
    ("euros", "EUR"),
    ("£", "GBP"),
    ("pound", "GBP"),
    ("pounds", "GBP"),
    ("quid", "GBP"),
    ("sterling", "GBP"),
    ("¥", "JPY"),
    ("yen", "JPY"),
    ("yuan", "CNY"),
    ("rmb", "CNY"),
    ("renminbi", "CNY"),
    ("₹", "INR"),
    ("rupee", "INR"),
    ("rupees", "INR"),
    ("₩", "KRW"),
    ("won", "KRW"),
    ("₺", "TRY"),
    ("lira", "TRY"),
    ("₪", "ILS"),
    ("shekel", "ILS"),
    ("shekels", "ILS"),
    ("฿", "THB"),
    ("baht", "THB"),
    ("franc", "CHF"),
    ("francs", "CHF"),
    ("real", "BRL"),
    ("reais", "BRL"),
    ("r$", "BRL"),
    ("peso", "MXN"),
    ("pesos", "MXN"),
    ("rand", "ZAR"),
    ("krona", "SEK"),
    ("kronor", "SEK"),
    ("krone", "NOK"),
    ("kroner", "NOK"),
    ("zloty", "PLN"),
    ("zł", "PLN"),
    ("forint", "HUF"),
    ("ringgit", "MYR"),
    ("rupiah", "IDR"),
    ("c$", "CAD"),
    ("ca$", "CAD"),
    ("a$", "AUD"),
    ("au$", "AUD"),
    ("nz$", "NZD"),
    ("hk$", "HKD"),
    ("s$", "SGD"),
];

fn name_of(code: &str) -> &'static str {
    CURRENCIES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or("")
}

#[derive(Clone)]
struct Rates {
    rates: HashMap<String, f64>,
    date: String,
}

static RATES: LazyLock<TtlCache<&'static str, Rates>> = LazyLock::new(|| TtlCache::new(1, Duration::from_secs(6 * 3600)));
static RATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"currency=['"]([A-Z]{3})['"]\s+rate=['"]([\d.]+)['"]"#).unwrap());
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"time=['"](\d{4}-\d{2}-\d{2})['"]"#).unwrap());

async fn get_rates(net: &Upstream) -> UpResult<Rates> {
    RATES
        .wrap("ecb", async {
            let xml = net.text("https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml", Fetch::get(3000)).await?;
            let mut rates = HashMap::from([("EUR".to_string(), 1.0)]);
            for m in RATE.captures_iter(&xml) {
                rates.insert(m[1].to_string(), parse_float_prefix(&m[2]));
            }
            let date = DATE.captures(&xml).map(|m| m[1].to_string()).unwrap_or_default();
            if rates.len() < 10 {
                return Err(UpstreamError::parse("unexpected ECB response"));
            }
            Ok(Rates { rates, date })
        })
        .await
}

fn resolve(text: &str) -> Option<&'static str> {
    let t = text.trim().to_lowercase();
    let t = t.strip_suffix('.').unwrap_or(&t);
    if t.len() == 3 && t.bytes().all(|b| b.is_ascii_lowercase()) {
        let upper = t.to_uppercase();
        if let Some((code, _)) = CURRENCIES.iter().find(|(c, _)| *c == upper) {
            return Some(code);
        }
    }
    ALIASES.iter().find(|(a, _)| *a == t).map(|(_, c)| *c)
}

const SYMBOLS: &str = r"[$€£¥₹₩₺₪฿]|[a-z]{1,2}\$|zł";
static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:convert\s+)?(?:({SYMBOLS})?\s*(\d[\d,]*\.?\d*|\.\d+)\s*)?({SYMBOLS}|[a-z]{{3,9}})?\s+(?:to|in|into|as|=|->|→)\s+({SYMBOLS}|[a-z]{{3,9}})\??$"
    ))
    .unwrap()
});

pub struct CurrencyQuery {
    from: &'static str,
    to: &'static str,
    amount: f64,
}

/// None when the query isn't a currency conversion; no network call.
pub fn match_currency(query: &str) -> Option<CurrencyQuery> {
    let m = PATTERN.captures(query.trim())?;
    let from_text = m.get(1).or(m.get(3)).map(|x| x.as_str()).unwrap_or("");
    let from = resolve(from_text)?;
    let to = resolve(&m[4])?;
    if from == to {
        return None;
    }
    let amount = match m.get(2) {
        Some(a) => parse_float_prefix(&a.as_str().replace(',', "")),
        None => 1.0,
    };
    amount.is_finite().then_some(CurrencyQuery { from, to, amount })
}

fn money(n: f64, code: &str) -> String {
    let digits = if ["JPY", "KRW", "IDR", "ISK", "HUF"].contains(&code) { 0 } else { 2 };
    format_locale(n, digits, digits)
}

fn precision(n: f64, digits: usize) -> String {
    // `n.toPrecision(digits)` for ordinary magnitudes.
    let magnitude = if n == 0.0 { 0 } else { n.abs().log10().floor() as i32 };
    let decimals = (digits as i32 - 1 - magnitude).max(0) as usize;
    format!("{:.*}", decimals, n)
}

impl CurrencyQuery {
    pub async fn run(self, net: &Upstream) -> Option<Answer> {
        let Rates { rates, date } = get_rates(net).await.ok()?;
        let rate = rates.get(self.to)? / rates.get(self.from)?;
        Some(Answer::Currency {
            from: (self.from.to_string(), name_of(self.from).to_string(), money(self.amount, self.from)),
            to: (self.to.to_string(), name_of(self.to).to_string(), money(self.amount * rate, self.to)),
            rate: precision(rate, 5),
            inverse: precision(1.0 / rate, 5),
            date,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn currency_queries_are_recognised_without_a_network_call() {
        assert!(match_currency("100 usd to eur").is_some());
        assert!(match_currency("€50 in dollars").is_some());
        assert!(match_currency("gbp to jpy").is_some());
        assert!(match_currency("usd to usd").is_none());
        assert!(match_currency("go to school").is_none());
        assert_eq!(precision(0.92345678, 5), "0.92346");
        assert_eq!(precision(156.123, 5), "156.12");
    }
}
