//! Weather from Open-Meteo. Cut never guesses your location from your IP:
//! you name the place, Cut looks up that place.

use std::sync::LazyLock;
use std::time::Duration;

use chrono::{Offset, TimeZone, Utc};
use regex::Regex;
use serde_json::Value;

use super::{Answer, Day, Weather};
use crate::engines::web::{array, js};
use crate::net::client::{Fetch, UpResult, Upstream};
use crate::prefs::Region;
use crate::util::cache::{TtlCache, cache_key};
use crate::util::form::Form;

static GEO: LazyLock<TtlCache<String, Option<Value>>> = LazyLock::new(|| TtlCache::new(500, Duration::from_secs(24 * 3600)));
static FORECAST: LazyLock<TtlCache<String, Value>> = LazyLock::new(|| TtlCache::new(500, Duration::from_secs(15 * 60)));

pub fn wmo(code: i64) -> (&'static str, &'static str) {
    match code {
        0 => ("Clear sky", "sun"),
        1 => ("Mainly clear", "sun"),
        2 => ("Partly cloudy", "cloudSun"),
        3 => ("Overcast", "cloud"),
        45 => ("Fog", "fog"),
        48 => ("Freezing fog", "fog"),
        51 => ("Light drizzle", "drizzle"),
        53 => ("Drizzle", "drizzle"),
        55 => ("Heavy drizzle", "drizzle"),
        56 | 57 => ("Freezing drizzle", "drizzle"),
        61 => ("Light rain", "rain"),
        63 => ("Rain", "rain"),
        65 => ("Heavy rain", "rain"),
        66 | 67 => ("Freezing rain", "rain"),
        71 => ("Light snow", "snow"),
        73 => ("Snow", "snow"),
        75 => ("Heavy snow", "snow"),
        77 => ("Snow grains", "snow"),
        80 | 81 => ("Rain showers", "rain"),
        82 => ("Violent rain showers", "rain"),
        85 => ("Snow showers", "snow"),
        86 => ("Heavy snow showers", "snow"),
        95 => ("Thunderstorm", "storm"),
        96 | 99 => ("Thunderstorm with hail", "storm"),
        _ => ("Unknown", "cloud"),
    }
}

pub async fn geocode(net: &Upstream, place: &str) -> UpResult<Option<Value>> {
    GEO.wrap(cache_key(&["geo", &place.to_lowercase()]), async {
        let params = Form::from_pairs(&[("name", place), ("count", "1"), ("language", "en"), ("format", "json")]);
        let data = net.json(&format!("https://geocoding-api.open-meteo.com/v1/search?{}", params.encode()), Fetch::get(2500).json()).await?;
        Ok(array(&data["results"]).first().cloned())
    })
    .await
}

macro_rules! re {
    ($e:expr) => {
        LazyLock::new(|| Regex::new($e).unwrap())
    };
}

static PATTERNS: [LazyLock<Regex>; 4] = [
    re!(r"(?i)^(?:weather|forecast|temperature)(?:\s+(?:forecast|today|now|tomorrow))?\s+(?:in|for|at|of)\s+(.+?)\??$"),
    re!(r"(?i)^(?:weather|forecast)(?:\s+(?:forecast|today|now|tomorrow))?\s+(.+?)\??$"),
    re!(r"(?i)^(?:what(?:'s| is) the )?(?:weather|forecast|temperature)\s+(?:like\s+)?(?:in|for|at)\s+(.+?)\??$"),
    re!(r"(?i)^(.+?)\s+(?:weather|forecast)(?:\s+(?:today|now|tomorrow|this week|forecast))?\??$"),
];
static BARE: LazyLock<Regex> = re!(r"(?i)^(weather|forecast|weather forecast)$");
static HERE: LazyLock<Regex> = re!(r"(?i)^(local|current|my|here|near me|today|now|tomorrow)$");
static NOT_A_PLACE: LazyLock<Regex> =
    re!(r"(?i)^(the|app|api|apps|channel|radar|map|maps|forecast|widget|station|underground|network|report)$|^(what|how|why|is|best|free|live)\b");

pub enum WeatherQuery {
    NeedsPlace,
    Place { place: String, imperial: bool },
}

pub fn match_weather(query: &str, region: &Region) -> Option<WeatherQuery> {
    let q = query.trim();
    if BARE.is_match(q) {
        return Some(WeatherQuery::NeedsPlace);
    }
    let place = PATTERNS.iter().find_map(|re| re.captures(q)).map(|m| m[1].trim().to_string())?;
    if place.chars().count() > 60 {
        return None;
    }
    if HERE.is_match(&place) {
        return Some(WeatherQuery::NeedsPlace);
    }
    if NOT_A_PLACE.is_match(&place) {
        return None;
    }
    Some(WeatherQuery::Place { place, imperial: region.code == "us-en" })
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

impl WeatherQuery {
    pub async fn run(self, net: &Upstream) -> Option<Answer> {
        let (place, imperial) = match self {
            WeatherQuery::NeedsPlace => return Some(Answer::WeatherNeedsPlace),
            WeatherQuery::Place { place, imperial } => (place, imperial),
        };
        let loc = geocode(net, &place).await.ok()??;
        let (lat, lon) = (js(&loc["latitude"]), js(&loc["longitude"]));
        let data = FORECAST
            .wrap(cache_key(&["wx", &lat, &lon]), async {
                let params = Form::from_pairs(&[
                    ("latitude", &lat),
                    ("longitude", &lon),
                    ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,is_day"),
                    ("daily", "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max"),
                    ("timezone", "auto"),
                    ("forecast_days", "7"),
                ]);
                net.json(&format!("https://api.open-meteo.com/v1/forecast?{}", params.encode()), Fetch::get(3000).json()).await
            })
            .await
            .ok()?;
        let cur = &data["current"];
        if !cur.is_object() {
            return None;
        }
        let (condition, icon) = wmo(cur["weather_code"].as_i64().unwrap_or(-1));
        let (name, admin1, country) = (js(&loc["name"]), js(&loc["admin1"]), js(&loc["country"]));
        let place = [name.clone(), if !admin1.is_empty() && admin1 != name { admin1 } else { String::new() }, country]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let daily = &data["daily"];
        let days = array(&daily["time"])
            .iter()
            .enumerate()
            .map(|(i, date)| {
                let (condition, icon) = wmo(daily["weather_code"][i].as_i64().unwrap_or(-1));
                Day {
                    date: js(date),
                    max: number(&daily["temperature_2m_max"][i]),
                    min: number(&daily["temperature_2m_min"][i]),
                    rain: daily["precipitation_probability_max"][i].as_f64(),
                    condition,
                    icon,
                }
            })
            .collect();
        Some(Answer::Weather(Weather {
            imperial,
            place,
            temp: number(&cur["temperature_2m"]),
            feels: number(&cur["apparent_temperature"]),
            humidity: number(&cur["relative_humidity_2m"]),
            wind: number(&cur["wind_speed_10m"]),
            condition,
            icon: if cur["is_day"].as_i64() == Some(0) && icon == "sun" { "moon" } else { icon },
            days,
        }))
    }
}

// "time in tokyo" → local time there, via the same geocoder.
static CLOCK: LazyLock<Regex> = re!(r"(?i)^(?:what(?:'s| is) the )?(?:current |local )?time\s+(?:is it\s+)?(?:in|at)\s+(.+?)\??$");

pub struct ClockQuery(String);

pub fn match_world_clock(query: &str) -> Option<ClockQuery> {
    CLOCK.captures(query.trim()).map(|m| ClockQuery(m[1].trim().to_string()))
}

/// "GMT+9", "GMT+5:30", "GMT-3", "GMT".
pub fn short_offset(seconds: i32) -> String {
    if seconds == 0 {
        return "GMT".into();
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let abs = seconds.abs();
    let (hours, minutes) = (abs / 3600, abs % 3600 / 60);
    if minutes == 0 { format!("GMT{sign}{hours}") } else { format!("GMT{sign}{hours}:{minutes:02}") }
}

impl ClockQuery {
    pub async fn run(self, net: &Upstream) -> Option<Answer> {
        let loc = geocode(net, &self.0).await.ok()??;
        let timezone = js(&loc["timezone"]);
        let tz: chrono_tz::Tz = timezone.parse().ok()?;
        let now = tz.from_utc_datetime(&Utc::now().naive_utc());
        let place = [js(&loc["name"]), js(&loc["country"])].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
        Some(Answer::Clock {
            place,
            time: now.format("%-I:%M %p").to_string(),
            date: now.format("%A, %B %-d, %Y").to_string(),
            offset: short_offset(now.offset().fix().local_minus_utc()),
            timezone,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::get_region;

    #[test]
    fn weather_and_clock_queries() {
        let region = get_region("wt-wt");
        assert!(matches!(match_weather("weather in Berlin", region), Some(WeatherQuery::Place { place, .. }) if place == "Berlin"));
        assert!(matches!(match_weather("weather", region), Some(WeatherQuery::NeedsPlace)));
        assert!(match_weather("weather app", region).is_none());
        assert!(match_world_clock("time in tokyo").is_some());
        assert_eq!(short_offset(9 * 3600), "GMT+9");
        assert_eq!(short_offset(19800), "GMT+5:30");
        assert_eq!(short_offset(-3 * 3600), "GMT-3");
    }
}
