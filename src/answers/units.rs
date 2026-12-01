//! Unit conversion: "10 km to miles", "72 f in c", "how many feet in a mile".

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::LazyLock;

use regex::Regex;

use super::Answer;
use super::calc::{to_exponential, to_precision};
use crate::util::text::{format_locale, parse_float_prefix};

// (key, factor to base unit, singular, plural, aliases…)
type Row = (&'static str, f64, &'static str, &'static str, &'static [&'static str]);

const LENGTH: &[Row] = &[
    ("nm", 1e-9, "nanometer", "nanometers", &["nanometre", "nanometres"]),
    ("um", 1e-6, "micrometer", "micrometers", &["µm", "μm", "micron", "microns", "micrometre", "micrometres"]),
    ("mm", 1e-3, "millimeter", "millimeters", &["millimetre", "millimetres"]),
    ("cm", 1e-2, "centimeter", "centimeters", &["centimetre", "centimetres"]),
    ("m", 1.0, "meter", "meters", &["metre", "metres"]),
    ("km", 1e3, "kilometer", "kilometers", &["kilometre", "kilometres", "kms"]),
    ("in", 0.0254, "inch", "inches", &["\"", "ins"]),
    ("ft", 0.3048, "foot", "feet", &["'"]),
    ("yd", 0.9144, "yard", "yards", &["yds"]),
    ("mi", 1609.344, "mile", "miles", &[]),
    ("nmi", 1852.0, "nautical mile", "nautical miles", &[]),
    ("au", 1.495978707e11, "astronomical unit", "astronomical units", &[]),
    ("ly", 9.4607304725808e15, "light-year", "light-years", &["light year", "light years", "lightyear", "lightyears"]),
];
const MASS: &[Row] = &[
    ("ug", 1e-9, "microgram", "micrograms", &["µg", "μg", "mcg"]),
    ("mg", 1e-6, "milligram", "milligrams", &[]),
    ("g", 1e-3, "gram", "grams", &["gramme", "grammes", "gr"]),
    ("kg", 1.0, "kilogram", "kilograms", &["kilo", "kilos", "kgs"]),
    ("t", 1000.0, "tonne", "tonnes", &["metric ton", "metric tons"]),
    ("ct", 2e-4, "carat", "carats", &[]),
    ("oz", 0.028349523125, "ounce", "ounces", &[]),
    ("lb", 0.45359237, "pound", "pounds", &["lbs"]),
    ("st", 6.35029318, "stone", "stones", &[]),
    ("ton", 907.18474, "short ton", "short tons", &["ton", "tons", "us ton", "us tons"]),
    ("lt", 1016.0469088, "long ton", "long tons", &["imperial ton", "imperial tons"]),
];
const VOLUME: &[Row] = &[
    ("ml", 1e-3, "milliliter", "milliliters", &["millilitre", "millilitres"]),
    ("cl", 1e-2, "centiliter", "centiliters", &["centilitre", "centilitres"]),
    ("dl", 1e-1, "deciliter", "deciliters", &["decilitre", "decilitres"]),
    ("l", 1.0, "liter", "liters", &["litre", "litres", "ltr"]),
    ("m3", 1000.0, "cubic meter", "cubic meters", &["m³", "cubic metre", "cubic metres"]),
    ("cm3", 1e-3, "cubic centimeter", "cubic centimeters", &["cm³", "cc"]),
    ("tsp", 0.00492892159375, "teaspoon", "teaspoons", &[]),
    ("tbsp", 0.01478676478125, "tablespoon", "tablespoons", &["tbs"]),
    ("floz", 0.0295735295625, "fluid ounce", "fluid ounces", &["fl oz", "fl. oz"]),
    ("cup", 0.2365882365, "cup", "cups", &[]),
    ("pt", 0.473176473, "pint", "pints", &["us pint", "us pints"]),
    ("qt", 0.946352946, "quart", "quarts", &[]),
    ("gal", 3.785411784, "gallon", "gallons", &["us gallon", "us gallons"]),
    ("impgal", 4.54609, "imperial gallon", "imperial gallons", &["uk gallon", "uk gallons"]),
    ("imppt", 0.56826125, "imperial pint", "imperial pints", &["uk pint", "uk pints"]),
    ("ft3", 28.316846592, "cubic foot", "cubic feet", &["ft³", "cu ft"]),
    ("in3", 0.016387064, "cubic inch", "cubic inches", &["in³", "cu in"]),
];
const AREA: &[Row] = &[
    ("mm2", 1e-6, "square millimeter", "square millimeters", &["mm²", "sq mm"]),
    ("cm2", 1e-4, "square centimeter", "square centimeters", &["cm²", "sq cm"]),
    ("m2", 1.0, "square meter", "square meters", &["m²", "sq m", "sqm", "square metre", "square metres"]),
    ("km2", 1e6, "square kilometer", "square kilometers", &["km²", "sq km", "square kilometre", "square kilometres"]),
    ("ha", 1e4, "hectare", "hectares", &[]),
    ("acre", 4046.8564224, "acre", "acres", &["ac"]),
    ("in2", 6.4516e-4, "square inch", "square inches", &["in²", "sq in"]),
    ("ft2", 0.09290304, "square foot", "square feet", &["ft²", "sq ft", "sqft"]),
    ("yd2", 0.83612736, "square yard", "square yards", &["yd²", "sq yd"]),
    ("mi2", 2589988.110336, "square mile", "square miles", &["mi²", "sq mi"]),
];
const SPEED: &[Row] = &[
    ("m/s", 1.0, "meter per second", "meters per second", &["mps", "metre per second", "metres per second"]),
    ("km/h", 1.0 / 3.6, "kilometer per hour", "kilometers per hour", &["kph", "kmh", "kmph", "km per hour", "kilometres per hour"]),
    ("mph", 0.44704, "mile per hour", "miles per hour", &["mi/h"]),
    ("kn", 0.514444, "knot", "knots", &["kt", "kts"]),
    ("ft/s", 0.3048, "foot per second", "feet per second", &["fps"]),
    ("mach", 343.0, "mach", "mach", &[]),
];
const TIME: &[Row] = &[
    ("ns", 1e-9, "nanosecond", "nanoseconds", &[]),
    ("us", 1e-6, "microsecond", "microseconds", &["µs", "μs"]),
    ("ms", 1e-3, "millisecond", "milliseconds", &["msec"]),
    ("s", 1.0, "second", "seconds", &["sec", "secs"]),
    ("min", 60.0, "minute", "minutes", &["mins"]),
    ("h", 3600.0, "hour", "hours", &["hr", "hrs"]),
    ("d", 86400.0, "day", "days", &[]),
    ("wk", 604800.0, "week", "weeks", &["wks"]),
    ("mo", 2629746.0, "month", "months", &[]),
    ("yr", 31556952.0, "year", "years", &["yrs"]),
    ("decade", 315569520.0, "decade", "decades", &[]),
    ("century", 3155695200.0, "century", "centuries", &[]),
];
const DATA: &[Row] = &[
    ("bit", 0.125, "bit", "bits", &[]),
    ("B", 1.0, "byte", "bytes", &[]),
    ("kB", 1e3, "kilobyte", "kilobytes", &["KB", "kb"]),
    ("MB", 1e6, "megabyte", "megabytes", &["mb"]),
    ("GB", 1e9, "gigabyte", "gigabytes", &["gb"]),
    ("TB", 1e12, "terabyte", "terabytes", &["tb"]),
    ("PB", 1e15, "petabyte", "petabytes", &["pb"]),
    ("KiB", 1024.0, "kibibyte", "kibibytes", &["kib"]),
    ("MiB", 1048576.0, "mebibyte", "mebibytes", &["mib"]),
    ("GiB", 1073741824.0, "gibibyte", "gibibytes", &["gib"]),
    ("TiB", 1099511627776.0, "tebibyte", "tebibytes", &["tib"]),
    ("Kb", 125.0, "kilobit", "kilobits", &["kbit"]),
    ("Mb", 125e3, "megabit", "megabits", &["mbit"]),
    ("Gb", 125e6, "gigabit", "gigabits", &["gbit"]),
];
const ENERGY: &[Row] = &[
    ("J", 1.0, "joule", "joules", &[]),
    ("kJ", 1e3, "kilojoule", "kilojoules", &["kj"]),
    ("cal", 4.184, "calorie", "calories", &[]),
    ("kcal", 4184.0, "kilocalorie", "kilocalories", &["kcals"]),
    ("Wh", 3600.0, "watt-hour", "watt-hours", &["wh", "watt hour", "watt hours"]),
    ("kWh", 3.6e6, "kilowatt-hour", "kilowatt-hours", &["kwh", "kilowatt hour", "kilowatt hours"]),
    ("eV", 1.602176634e-19, "electronvolt", "electronvolts", &["ev"]),
    ("BTU", 1055.05585, "BTU", "BTUs", &["btu", "btus"]),
];
const PRESSURE: &[Row] = &[
    ("Pa", 1.0, "pascal", "pascals", &["pa"]),
    ("kPa", 1e3, "kilopascal", "kilopascals", &["kpa"]),
    ("MPa", 1e6, "megapascal", "megapascals", &["mpa"]),
    ("bar", 1e5, "bar", "bar", &["bars"]),
    ("mbar", 100.0, "millibar", "millibars", &["hpa", "hPa"]),
    ("atm", 101325.0, "atmosphere", "atmospheres", &[]),
    ("psi", 6894.757293, "psi", "psi", &[]),
    ("mmHg", 133.322387, "millimeter of mercury", "millimeters of mercury", &["mmhg", "torr"]),
    ("inHg", 3386.389, "inch of mercury", "inches of mercury", &["inhg"]),
];
const ANGLE: &[Row] = &[
    ("deg", PI / 180.0, "degree", "degrees", &["°"]),
    ("rad", 1.0, "radian", "radians", &[]),
    ("grad", PI / 200.0, "gradian", "gradians", &["gon"]),
    ("turn", 2.0 * PI, "turn", "turns", &["revolution", "revolutions", "rev"]),
];

const TABLE: &[(&str, &[Row])] = &[
    ("length", LENGTH),
    ("mass", MASS),
    ("volume", VOLUME),
    ("area", AREA),
    ("speed", SPEED),
    ("time", TIME),
    ("data", DATA),
    ("energy", ENERGY),
    ("pressure", PRESSURE),
    ("angle", ANGLE),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Temp {
    C,
    F,
    K,
}

#[derive(Clone, Copy, Debug)]
struct Unit {
    category: &'static str,
    key: &'static str,
    factor: f64,
    singular: &'static str,
    plural: &'static str,
    temp: Option<Temp>,
}

impl PartialEq for Unit {
    fn eq(&self, other: &Self) -> bool {
        self.category == other.category && self.key == other.key
    }
}

impl Unit {
    fn to_kelvin(self, v: f64) -> f64 {
        match self.temp {
            Some(Temp::C) => v + 273.15,
            Some(Temp::F) => (v - 32.0) * 5.0 / 9.0 + 273.15,
            _ => v,
        }
    }
    fn out_of_kelvin(self, k: f64) -> f64 {
        match self.temp {
            Some(Temp::C) => k - 273.15,
            Some(Temp::F) => (k - 273.15) * 9.0 / 5.0 + 32.0,
            _ => k,
        }
    }
}

const TEMPERATURES: &[(Temp, &str, &str, &[&str])] = &[
    (Temp::C, "degree Celsius", "degrees Celsius", &["c", "°c", "celsius", "centigrade", "degc", "degrees c", "degree c", "degrees celsius", "degree celsius"]),
    (
        Temp::F,
        "degree Fahrenheit",
        "degrees Fahrenheit",
        &["f", "°f", "fahrenheit", "degf", "degrees f", "degree f", "degrees fahrenheit", "degree fahrenheit"],
    ),
    (Temp::K, "kelvin", "kelvins", &["k", "kelvin", "kelvins", "degrees k"]),
];

/// Units by exact name, and by lower-cased name.
type UnitTables = (HashMap<&'static str, Unit>, HashMap<String, Unit>);

// Case-sensitive keys first (so "Mb" ≠ "MB"), then a case-insensitive fallback.
static LOOKUP: LazyLock<UnitTables> = LazyLock::new(|| {
    let mut exact = HashMap::new();
    let mut loose: HashMap<String, Unit> = HashMap::new();
    for (category, rows) in TABLE {
        for (key, factor, singular, plural, aliases) in rows.iter() {
            let unit = Unit { category, key, factor: *factor, singular, plural, temp: None };
            exact.insert(*key, unit);
            for alias in [*singular, *plural].iter().chain(aliases.iter()) {
                loose.entry(alias.to_lowercase()).or_insert(unit);
                if *alias != alias.to_lowercase() {
                    exact.insert(*alias, unit);
                }
            }
            loose.entry(key.to_lowercase()).or_insert(unit);
        }
    }
    for (temp, singular, plural, aliases) in TEMPERATURES {
        let key = match temp {
            Temp::C => "C",
            Temp::F => "F",
            Temp::K => "K",
        };
        let unit = Unit { category: "temperature", key, factor: 1.0, singular, plural, temp: Some(*temp) };
        for alias in aliases.iter() {
            loose.insert(alias.to_string(), unit);
        }
    }
    (exact, loose)
});

static ARTICLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(an? |one )").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

fn find_unit(text: &str) -> Option<Unit> {
    let trimmed = text.trim();
    let cleaned = SPACES.replace_all(trimmed.strip_suffix('.').unwrap_or(trimmed), " ").into_owned();
    let (exact, loose) = &*LOOKUP;
    let lower = cleaned.to_lowercase();
    exact.get(cleaned.as_str()).or_else(|| loose.get(&lower)).or_else(|| loose.get(ARTICLE.replace(&lower, "").as_ref())).copied()
}

static EXP_ZEROS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\.?0+e").unwrap());

pub fn format_quantity(x: f64) -> String {
    if !x.is_finite() {
        return String::new();
    }
    let abs = x.abs();
    if abs != 0.0 && (abs >= 1e15 || abs < 1e-6) {
        let s = EXP_ZEROS.replace(&to_exponential(x, 4), "e").into_owned();
        return s.replacen("e+", " × 10^", 1).replacen("e-", " × 10^-", 1);
    }
    format_locale(to_precision(x, 7), 0, 6)
}

fn label(unit: &Unit, value: f64) -> &'static str {
    if value.abs() == 1.0 { unit.singular } else { unit.plural }
}

fn convert(value: f64, from: &Unit, to: &Unit) -> f64 {
    if from.category == "temperature" {
        return to.out_of_kelvin(from.to_kelvin(value));
    }
    value * from.factor / to.factor
}

static DIRECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:(-?(?:\d[\d,]*\.?\d*|\.\d+))\s*)?(.+?)\s+(?:to|in|into|as|=|->|→)\s+(.+)$").unwrap());
static HOW_MANY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^how many\s+(.+?)\s+(?:are\s+)?(?:in|per)\s+(?:(an?|one|\d[\d,]*\.?\d*)\s+)?(.+)$").unwrap());
static CONVERT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^convert\s+").unwrap());

pub fn convert_units(query: &str) -> Option<Answer> {
    let q = query.trim();
    let q = q.strip_suffix('?').unwrap_or(q);
    let q = CONVERT.replace(q, "").into_owned();
    let (amount, from_text, to_text) = if let Some(m) = HOW_MANY.captures(&q) {
        let amount = m.get(2).map(|a| a.as_str()).filter(|a| a.starts_with(|c: char| c.is_ascii_digit())).unwrap_or("1").to_string();
        (amount, m[3].to_string(), m[1].to_string())
    } else {
        let m = DIRECT.captures(&q)?;
        (m.get(1).map(|a| a.as_str()).unwrap_or("1").to_string(), m[2].to_string(), m[3].to_string())
    };
    let value = parse_float_prefix(&amount.replace(',', ""));
    let from = find_unit(&from_text)?;
    let to = find_unit(&to_text)?;
    if !value.is_finite() || from.category != to.category || from == to {
        return None;
    }
    let result = convert(value, &from, &to);
    if !result.is_finite() {
        return None;
    }
    let unit_rate = convert(1.0, &from, &to);
    Some(Answer::Units {
        category: from.category.to_string(),
        from: (format_quantity(value), label(&from, value).to_string()),
        to: (format_quantity(result), label(&to, result).to_string()),
        rate: if from.category == "temperature" || value == 1.0 {
            String::new()
        } else {
            format!("1 {} = {} {}", from.singular, format_quantity(unit_rate), label(&to, unit_rate))
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(q: &str) -> Option<(String, String)> {
        match convert_units(q) {
            Some(Answer::Units { to, .. }) => Some(to),
            _ => None,
        }
    }

    #[test]
    fn unit_conversion() {
        assert_eq!(to("10 km to miles"), Some(("6.213712".into(), "miles".into())));
        assert_eq!(to("72 f in c").unwrap().0, "22.22222");
        assert_eq!(to("how many feet in a mile").unwrap().0, "5,280");
        assert_eq!(to("100 Mb to MB").unwrap().0, "12.5");
        match convert_units("cm to inches") {
            Some(Answer::Units { from, .. }) => assert_eq!(from.0, "1"),
            other => panic!("{other:?}"),
        }
        assert!(convert_units("move to canada").is_none());
        assert!(convert_units("10 km to kg").is_none());
    }
}
