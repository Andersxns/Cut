//! A small, safe calculator: tokenizer + recursive-descent parser. No eval.
//!
//!   expr    := term (('+' | '-') term)*
//!   term    := unary (('*' | '/' | 'mod' | implicit) unary)*
//!   unary   := ('-' | '+') unary | power
//!   power   := postfix ('^' unary)?
//!   postfix := primary ('!' | '%' | '°')*
//!   primary := number | constant | func '(' expr ')' | func primary | '(' expr ')'

use std::f64::consts::{E, PI};
use std::sync::LazyLock;

use regex::Regex;

use super::Answer;
use crate::util::text::format_locale;

fn func(name: &str) -> Option<fn(f64) -> f64> {
    Some(match name {
        "sqrt" => f64::sqrt,
        "cbrt" => f64::cbrt,
        "abs" => f64::abs,
        // JavaScript's Math.round rounds halves up.
        "round" => |x: f64| (x + 0.5).floor(),
        "floor" => f64::floor,
        "ceil" => f64::ceil,
        "sin" => f64::sin,
        "cos" => f64::cos,
        "tan" => f64::tan,
        "asin" => f64::asin,
        "acos" => f64::acos,
        "atan" => f64::atan,
        "sinh" => f64::sinh,
        "cosh" => f64::cosh,
        "tanh" => f64::tanh,
        "exp" => f64::exp,
        "ln" => f64::ln,
        "log" | "log10" => f64::log10,
        "log2" => f64::log2,
        _ => return None,
    })
}

fn constant(name: &str) -> Option<f64> {
    let phi = (1.0 + 5f64.sqrt()) / 2.0;
    Some(match name {
        "pi" | "π" => PI,
        "e" => E,
        "tau" | "τ" => 2.0 * PI,
        "phi" | "φ" => phi,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Num(f64, bool), // value, is a named constant
    Op(&'static str),
    Fn(String),
}

static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:(\d+(?:\.\d*)?(?:e[+-]?\d+)?|\.\d+(?:e[+-]?\d+)?)|(\*\*|[-+*/^%!()°])|(log10|log2|[a-zπτφ]+))").unwrap());

fn tokenize(src: &str) -> Result<Vec<Token>, ()> {
    let mut tokens = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        let Some(m) = TOKEN.captures(rest) else {
            if rest.trim().is_empty() {
                break;
            }
            return Err(());
        };
        if let Some(n) = m.get(1) {
            tokens.push(Token::Num(n.as_str().parse().map_err(|_| ())?, false));
        } else if let Some(op) = m.get(2) {
            tokens.push(Token::Op(match op.as_str() {
                "**" | "^" => "^",
                "-" => "-",
                "+" => "+",
                "*" => "*",
                "/" => "/",
                "%" => "%",
                "!" => "!",
                "(" => "(",
                ")" => ")",
                _ => "°",
            }));
        } else {
            let word = &m[3];
            if word == "mod" {
                tokens.push(Token::Op("mod"));
            } else if word == "deg" {
                tokens.push(Token::Op("°"));
            } else if func(word).is_some() {
                tokens.push(Token::Fn(word.to_string()));
            } else if let Some(c) = constant(word) {
                tokens.push(Token::Num(c, true));
            } else {
                return Err(());
            }
        }
        rest = &rest[m.get(0).unwrap().end()..];
    }
    Ok(tokens)
}

fn factorial(n: f64) -> Result<f64, ()> {
    if n.fract() != 0.0 || !(0.0..=170.0).contains(&n) {
        return Err(());
    }
    Ok((2..=n as u32).fold(1.0, |acc, i| acc * i as f64))
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
    ops: u32,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.i)
    }
    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Token::Op(o)) if *o == op)
    }
    /// Implicit multiplication only before constants, functions and brackets
    /// ("2pi", "3(4+5)") — never between two bare numbers.
    fn starts_operand(&self) -> bool {
        matches!(self.peek(), Some(Token::Num(_, true)) | Some(Token::Fn(_)) | Some(Token::Op("(")))
    }
    fn expect_close(&mut self, value: f64) -> Result<f64, ()> {
        if self.is_op(")") {
            self.i += 1;
        } else if self.peek().is_some() {
            return Err(());
        }
        Ok(value)
    }
    fn primary(&mut self) -> Result<f64, ()> {
        let token = self.tokens.get(self.i).cloned().ok_or(())?;
        self.i += 1;
        match token {
            Token::Num(v, _) => Ok(v),
            Token::Fn(name) => {
                self.ops += 1;
                let arg = if self.is_op("(") {
                    self.i += 1;
                    let inner = self.expr()?;
                    self.expect_close(inner)?
                } else {
                    self.power()?
                };
                Ok(func(&name).unwrap()(arg))
            }
            Token::Op("(") => {
                let inner = self.expr()?;
                self.expect_close(inner)
            }
            Token::Op(_) => Err(()),
        }
    }
    fn postfix(&mut self) -> Result<f64, ()> {
        let mut v = self.primary()?;
        loop {
            if self.is_op("!") {
                self.i += 1;
                self.ops += 1;
                v = factorial(v)?;
            } else if self.is_op("°") {
                self.i += 1;
                self.ops += 1;
                v = v * PI / 180.0;
            } else if self.is_op("%") {
                // "10 % 3" is modulo; a trailing "50%" is a percentage.
                if matches!(self.tokens.get(self.i + 1), Some(Token::Num(..)) | Some(Token::Fn(_)) | Some(Token::Op("("))) {
                    break;
                }
                self.i += 1;
                self.ops += 1;
                v /= 100.0;
            } else {
                break;
            }
        }
        Ok(v)
    }
    fn power(&mut self) -> Result<f64, ()> {
        let base = self.postfix()?;
        if self.is_op("^") {
            self.i += 1;
            self.ops += 1;
            return Ok(base.powf(self.unary()?));
        }
        Ok(base)
    }
    fn unary(&mut self) -> Result<f64, ()> {
        if self.is_op("-") {
            self.i += 1;
            return Ok(-self.unary()?);
        }
        if self.is_op("+") {
            self.i += 1;
            return self.unary();
        }
        self.power()
    }
    fn term(&mut self) -> Result<f64, ()> {
        let mut v = self.unary()?;
        loop {
            if self.is_op("*") || self.is_op("/") || self.is_op("%") || self.is_op("mod") {
                let Some(Token::Op(op)) = self.peek().cloned() else { unreachable!() };
                self.i += 1;
                self.ops += 1;
                let rhs = self.unary()?;
                match op {
                    "*" => v *= rhs,
                    "/" => v /= rhs,
                    _ => v %= rhs,
                }
            } else if self.starts_operand() {
                self.ops += 1;
                v *= self.unary()?; // implicit multiplication: 2pi, 3(4+5)
            } else {
                break;
            }
        }
        Ok(v)
    }
    fn expr(&mut self) -> Result<f64, ()> {
        let mut v = self.term()?;
        while self.is_op("+") || self.is_op("-") {
            let plus = self.is_op("+");
            self.i += 1;
            self.ops += 1;
            let rhs = self.term()?;
            v = if plus { v + rhs } else { v - rhs };
        }
        Ok(v)
    }
}

fn parse(tokens: Vec<Token>) -> Result<(f64, u32), ()> {
    let mut parser = Parser { tokens, i: 0, ops: 0 };
    let value = parser.expr()?;
    if parser.i < parser.tokens.len() {
        return Err(());
    }
    Ok((value, parser.ops))
}

macro_rules! re {
    ($e:expr) => {
        LazyLock::new(|| Regex::new($e).unwrap())
    };
}
static LEAD: LazyLock<Regex> = re!(r"^(what\s+is|what's|whats|calculate|calc|compute|solve|evaluate)\s+");
static TRAIL: LazyLock<Regex> = re!(r"[=?]+\s*$");
static TIMES_SIGN: LazyLock<Regex> = re!(r"[×✕·]");
static MINUS_SIGN: LazyLock<Regex> = re!(r"[−–]");
static THOUSANDS: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"(\d),(?=\d{3}(?!\d))").unwrap());
static X_TIMES: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"(\d)\s*x\s*(?=[\d(.])").unwrap());
static PERCENT_OF: LazyLock<Regex> = re!(r"(\d+(?:\.\d+)?)\s*%\s*of\s+");
static SQUARE_ROOT: LazyLock<Regex> = re!(r"\bsquare root of\s*");
static WORD_TIMES: LazyLock<Regex> = re!(r"\btimes\b");
static WORD_DIVIDED: LazyLock<Regex> = re!(r"\b(divided by|over)\b");
static WORD_PLUS: LazyLock<Regex> = re!(r"\bplus\b");
static WORD_MINUS: LazyLock<Regex> = re!(r"\bminus\b");
static WORD_POWER: LazyLock<Regex> = re!(r"\bto the power of\b");
static SPACES: LazyLock<Regex> = re!(r"\s+");
static HAS_NUMBER: LazyLock<Regex> = re!(r"[\dπτφ]|pi|tau|phi");
static NOT_MATH: LazyLock<Regex> = re!(r"^\d{4}-\d{1,2}-\d{1,2}$|^\d{3}-\d{3,4}$|^\+?\d+(-\d+){2,}$|^\d+$");
static PRETTY_OP: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"(?<=\S)([+^])(?=\S)").unwrap());
static PRETTY_MINUS: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"(?<=[\d)])-(?=\S)").unwrap());

fn normalize(query: &str) -> String {
    let mut s = query.to_lowercase();
    s = LEAD.replace(&s, "").into_owned();
    s = TRAIL.replace(&s, "").into_owned();
    s = TIMES_SIGN.replace_all(&s, "*").into_owned();
    s = s.replace('÷', "/");
    s = MINUS_SIGN.replace_all(&s, "-").into_owned();
    s = THOUSANDS.replace_all(&s, "$1").into_owned();
    s = X_TIMES.replace_all(&s, "$1*").into_owned();
    s = PERCENT_OF.replace_all(&s, "($1/100)*").into_owned();
    s = SQUARE_ROOT.replace_all(&s, "sqrt ").into_owned();
    s = WORD_TIMES.replace_all(&s, "*").into_owned();
    s = WORD_DIVIDED.replace_all(&s, "/").into_owned();
    s = WORD_PLUS.replace_all(&s, "+").into_owned();
    s = WORD_MINUS.replace_all(&s, "-").into_owned();
    s = WORD_POWER.replace_all(&s, "^").into_owned();
    s = SPACES.replace_all(&s, " ").into_owned();
    s.trim().to_string()
}

/// `Number(x.toPrecision(digits))`.
pub fn to_precision(x: f64, digits: usize) -> f64 {
    format!("{:.*e}", digits - 1, x).parse().unwrap_or(x)
}

/// `x.toExponential(digits)`: "1.2345e+21".
pub fn to_exponential(x: f64, digits: usize) -> String {
    let s = format!("{:.*e}", digits, x);
    match s.split_once('e') {
        Some((mantissa, exp)) if !exp.starts_with('-') => format!("{mantissa}e+{exp}"),
        _ => s,
    }
}

static EXP_ZEROS: LazyLock<Regex> = re!(r"\.?0+e");

pub fn format_result(x: f64) -> String {
    let x = if x == 0.0 { 0.0 } else { x };
    if x.fract() == 0.0 && x.abs() < 1e21 {
        return format_locale(x, 0, 0);
    }
    let p = to_precision(x, 12);
    if p.abs() >= 1e21 || (p != 0.0 && p.abs() < 1e-7) {
        return EXP_ZEROS.replace(&to_exponential(p, 8), "e").into_owned();
    }
    format_locale(p, 0, 10)
}

pub fn calculate(query: &str) -> Option<Answer> {
    let src = normalize(query);
    if src.is_empty() || src.chars().count() > 200 || !HAS_NUMBER.is_match(&src) {
        return None;
    }
    // Things that are numbers-with-dashes but not sums: dates, phone numbers.
    if NOT_MATH.is_match(&src) {
        return None;
    }
    let (value, ops) = parse(tokenize(&src).ok()?).ok()?;
    if ops == 0 || !value.is_finite() {
        return None;
    }
    let pretty = src.replace('*', " × ").replace('/', " ÷ ");
    let pretty = PRETTY_OP.replace_all(&pretty, " $1 ").into_owned();
    let pretty = PRETTY_MINUS.replace_all(&pretty, " − ").into_owned();
    let pretty = SPACES.replace_all(&pretty, " ").into_owned();
    Some(Answer::Calc { expression: pretty, result: format_result(value), value })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(q: &str) -> Option<f64> {
        match calculate(q) {
            Some(Answer::Calc { value, .. }) => Some(value),
            _ => None,
        }
    }

    #[test]
    fn calculator_evaluates_expressions_safely() {
        assert_eq!(value("2+2*3"), Some(8.0));
        assert_eq!(value("(1+2)(3+4)"), Some(21.0));
        assert_eq!(value("2^10"), Some(1024.0));
        assert_eq!(value("-2^2"), Some(-4.0));
        assert_eq!(value("5!"), Some(120.0));
        assert_eq!(value("15% of 200"), Some(30.0));
        assert_eq!(value("200 * 15%"), Some(30.0));
        assert_eq!(value("10 mod 3"), Some(1.0));
        assert_eq!(value("what is 7 x 6"), Some(42.0));
        assert_eq!(value("log10(1000)"), Some(3.0));
        assert_eq!((value("sin(30 deg)").unwrap() * 1e9).round() / 1e9, 0.5);
        match calculate("0.1+0.2") {
            Some(Answer::Calc { result, .. }) => assert_eq!(result, "0.3"),
            other => panic!("{other:?}"),
        }
        for not_math in ["windows 10", "2024", "2024-10-12", "1-800-555-1234", "2 3", "pi", "-5", "constructor", "process.exit()"] {
            assert!(calculate(not_math).is_none(), "{not_math}");
        }
        assert_eq!(format_result(1e22), "1e+22");
        assert_eq!(format_result(1234567.0), "1,234,567");
    }
}
