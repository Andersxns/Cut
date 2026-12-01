//! Instant answers shown above web results. Local answers are computed
//! immediately; network-backed ones (currency, weather, clock, dictionary)
//! get a short deadline so they never hold up the page.

pub mod calc;
pub mod currency;
pub mod define;
pub mod infobox;
pub mod misc;
pub mod units;
pub mod weather;

use std::time::Duration;

use crate::net::client::Upstream;
use crate::prefs::Region;

#[derive(Clone, Debug)]
pub struct Day {
    pub date: String,
    pub max: f64,
    pub min: f64,
    pub rain: Option<f64>,
    pub condition: &'static str,
    pub icon: &'static str,
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub imperial: bool,
    pub place: String,
    pub temp: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub condition: &'static str,
    pub icon: &'static str,
    pub days: Vec<Day>,
}

#[derive(Clone, Debug)]
pub struct Meaning {
    pub part_of_speech: String,
    /// (definition, example)
    pub definitions: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub enum Answer {
    Calc {
        expression: String,
        result: String,
        value: f64,
    },
    /// from/to: (value, unit)
    Units {
        category: String,
        from: (String, String),
        to: (String, String),
        rate: String,
    },
    /// from/to: (code, name, amount)
    Currency {
        from: (String, String, String),
        to: (String, String, String),
        rate: String,
        inverse: String,
        date: String,
    },
    Weather(Weather),
    WeatherNeedsPlace,
    Clock {
        place: String,
        timezone: String,
        time: String,
        date: String,
        offset: String,
    },
    Define {
        word: String,
        meanings: Vec<Meaning>,
        url: String,
    },
    Color {
        hex: String,
        rgb: String,
        hsl: String,
        cmyk: String,
        ink: String,
    },
    Code {
        title: String,
        input: String,
        output: String,
    },
    Uuid(String),
    Password(u32),
    Coin(&'static str),
    Dice {
        count: u32,
        sides: u32,
        rolls: Vec<u32>,
        total: u32,
    },
    Random {
        lo: i64,
        hi: i64,
        value: i64,
    },
    Stopwatch,
    Timer(u64),
    Lorem(Vec<&'static str>),
    Timestamp {
        live: bool,
        value: i64,
        iso: String,
        utc: String,
    },
}

const DEADLINE: Duration = Duration::from_secs(3);

pub async fn get_instant_answer(net: &Upstream, query: &str, region: &'static Region) -> Option<Answer> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 300 {
        return None;
    }
    if let Some(answer) = misc::misc_answer(query).or_else(|| units::convert_units(query)).or_else(|| calc::calculate(query)) {
        return Some(answer);
    }
    let deadline = |future| async move { tokio::time::timeout(DEADLINE, future).await.ok().flatten() };
    if let Some(q) = currency::match_currency(query) {
        return deadline(Box::pin(q.run(net)) as std::pin::Pin<Box<dyn std::future::Future<Output = Option<Answer>> + Send + '_>>).await;
    }
    if let Some(q) = weather::match_weather(query, region) {
        return deadline(Box::pin(q.run(net))).await;
    }
    if let Some(q) = weather::match_world_clock(query) {
        return deadline(Box::pin(q.run(net))).await;
    }
    if let Some(q) = define::match_definition(query) {
        return deadline(Box::pin(q.run(net))).await;
    }
    None
}
