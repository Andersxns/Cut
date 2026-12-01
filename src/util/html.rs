//! Tiny auto-escaping HTML templating. Every interpolated value is escaped
//! unless it is itself `Html` (the product of `html!` or explicitly `Html::raw`).
//!
//! `html!("<p class=\"{}\">{}</p>", class, text)` fills each `{}` in order.

use std::fmt;

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Html(String);

impl Html {
    pub fn new() -> Self {
        Html(String::new())
    }
    /// Marks markup as safe. Only for markup Cut builds itself.
    pub fn raw(value: impl Into<String>) -> Self {
        Html(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn into_string(self) -> String {
        self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn push(&mut self, value: &dyn Render) {
        value.render(&mut self.0);
    }
}

impl fmt::Display for Html {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    escape_into(value, &mut out);
    out
}

fn escape_into(value: &str, out: &mut String) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
}

/// A value that can be placed in a template.
pub trait Render {
    fn render(&self, out: &mut String);
}

impl Render for Html {
    fn render(&self, out: &mut String) {
        out.push_str(&self.0);
    }
}
impl Render for str {
    fn render(&self, out: &mut String) {
        escape_into(self, out);
    }
}
impl Render for String {
    fn render(&self, out: &mut String) {
        escape_into(self, out);
    }
}
impl Render for char {
    fn render(&self, out: &mut String) {
        escape_into(self.encode_utf8(&mut [0; 4]), out);
    }
}
impl<T: Render + ?Sized> Render for &T {
    fn render(&self, out: &mut String) {
        (**self).render(out);
    }
}
impl<T: Render> Render for Option<T> {
    fn render(&self, out: &mut String) {
        if let Some(v) = self {
            v.render(out);
        }
    }
}
impl<T: Render> Render for Vec<T> {
    fn render(&self, out: &mut String) {
        for v in self {
            v.render(out);
        }
    }
}
impl<T: Render> Render for [T] {
    fn render(&self, out: &mut String) {
        for v in self {
            v.render(out);
        }
    }
}
macro_rules! render_int {
    ($($t:ty),*) => {$(
        impl Render for $t {
            fn render(&self, out: &mut String) {
                out.push_str(&self.to_string());
            }
        }
    )*};
}
render_int!(i32, i64, u8, u16, u32, u64, usize);
impl Render for f64 {
    fn render(&self, out: &mut String) {
        out.push_str(&js_number(*self));
    }
}

/// Formats a number the way JavaScript's `String(n)` does for ordinary values.
pub fn js_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if n == n.trunc() && n.abs() < 1e21 {
        return format!("{}", n as i128);
    }
    format!("{n}")
}

/// Fills each `{}` in `template` with the next argument, escaping as needed.
pub fn render_template(template: &str, args: &[&dyn Render]) -> Html {
    let mut out = String::with_capacity(template.len() + 32 * args.len());
    let mut rest = template;
    let mut args = args.iter();
    while let Some(at) = rest.find("{}") {
        out.push_str(&rest[..at]);
        match args.next() {
            Some(arg) => arg.render(&mut out),
            None => out.push_str("{}"),
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    debug_assert!(args.next().is_none(), "too many arguments for template: {template}");
    Html(out)
}

#[macro_export]
macro_rules! html {
    ($template:expr $(,)?) => {
        $crate::util::html::Html::raw($template)
    };
    ($template:expr, $($arg:expr),+ $(,)?) => {
        $crate::util::html::render_template($template, &[$(&$arg as &dyn $crate::util::html::Render),+])
    };
}

/// Joins class names, skipping empty ones.
pub fn cx(names: &[&str]) -> String {
    names.iter().filter(|n| !n.is_empty()).copied().collect::<Vec<_>>().join(" ")
}

/// `Html` for `cond`, or nothing.
pub fn when(cond: bool, markup: Html) -> Html {
    if cond { markup } else { Html::new() }
}

/// Concatenates rendered items.
pub fn join<I, T>(items: I) -> Html
where
    I: IntoIterator<Item = T>,
    T: Render,
{
    let mut out = String::new();
    for item in items {
        item.render(&mut out);
    }
    Html(out)
}
