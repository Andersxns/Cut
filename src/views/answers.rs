//! Instant-answer cards and the knowledge panel.

use chrono::{Datelike, NaiveDate};

use super::icons::icon;
use crate::answers::infobox::Infobox;
use crate::answers::{Answer, Weather};
use crate::ctx::Ctx;
use crate::html;
use crate::proxy::image_src;
use crate::util::html::{Html, cx, join, when};
use crate::util::text::{format_date, format_locale, timestamp_from_text};

fn copy_btn(value: &str, label: &str) -> Html {
    html!(
        r#"<button class="iconbtn iconbtn--sm answer__copy" type="button" data-copy="{}" aria-label="{}" title="{}">{}</button>"#,
        value,
        label,
        label,
        icon("copy")
    )
}

struct Card {
    kind: &'static str,
    caption: String,
    body: Html,
    foot: Html,
    copy: Html,
    attrs: Html,
}

impl Card {
    fn new(kind: &'static str, body: Html) -> Self {
        Card { kind, caption: String::new(), body, foot: Html::new(), copy: Html::new(), attrs: Html::new() }
    }
    fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = caption.into();
        self
    }
    fn foot(mut self, foot: Html) -> Self {
        self.foot = foot;
        self
    }
    fn copy(mut self, copy: Html) -> Self {
        self.copy = copy;
        self
    }
    fn attrs(mut self, attrs: Html) -> Self {
        self.attrs = attrs;
        self
    }
    fn render(self) -> Html {
        html!(
            r#"<section class="{}"{}>
    {}
    {}
    {}
    {}
  </section>"#,
            cx(&["answer", &format!("answer--{}", self.kind)]),
            self.attrs,
            self.copy,
            when(!self.caption.is_empty(), html!(r#"<p class="answer__caption">{}</p>"#, self.caption)),
            self.body,
            when(!self.foot.is_empty(), html!(r#"<p class="answer__foot">{}</p>"#, self.foot))
        )
    }
}

fn js_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

fn temp(c: f64, imperial: bool) -> i64 {
    js_round(if imperial { c * 9.0 / 5.0 + 32.0 } else { c })
}

fn weekday(date: &str, i: usize) -> String {
    if i == 0 {
        return "Today".into();
    }
    NaiveDate::parse_from_str(date, "%Y-%m-%d").map(|d| d.weekday().to_string()).unwrap_or_default()
}

fn weather_card(a: &Weather) -> Html {
    let unit = if a.imperial { "F" } else { "C" };
    let t = |c: f64| html!(r#"<span data-temp="{}">{}</span>"#, c, temp(c, a.imperial));
    let wind = if a.imperial { a.wind / 1.609 } else { a.wind };
    Card::new(
        "weather",
        html!(
            r#"<div class="wx__head">
        <h3 class="wx__place">{}</h3>
        <span class="wx__units" role="group" aria-label="Temperature unit"><button type="button" data-temp-unit="C" aria-pressed="{}">°C</button><button type="button" data-temp-unit="F" aria-pressed="{}">°F</button></span>
      </div>
      <div class="wx__now">
        <span class="wx__icon">{}</span>
        <span class="wx__temp">{}°</span>
        <span class="wx__cond">{}<br><span class="wx__detail">Feels like {}° · Humidity {}% · Wind <span data-wind="{}">{}</span> <span data-wind-unit>{}</span></span></span>
      </div>
      <table class="wx__days">
        <tr>{}</tr>
        <tr>{}</tr>
        <tr>{}</tr>
        <tr class="wx__rain">{}</tr>
      </table>"#,
            a.place,
            if a.imperial { "false" } else { "true" },
            if a.imperial { "true" } else { "false" },
            icon(a.icon),
            t(a.temp),
            a.condition,
            t(a.feels),
            js_round(a.humidity),
            a.wind,
            js_round(wind),
            if a.imperial { "mph" } else { "km/h" },
            join(a.days.iter().enumerate().map(|(i, d)| html!("<th>{}</th>", weekday(&d.date, i)))),
            join(a.days.iter().map(|d| html!(r#"<td title="{}">{}</td>"#, d.condition, icon(d.icon)))),
            join(a.days.iter().map(|d| html!("<td><b>{}°</b> {}°</td>", t(d.max), t(d.min)))),
            join(a.days.iter().map(|d| html!("<td>{}</td>", d.rain.map(|r| format!("{}%", crate::util::html::js_number(r))).unwrap_or_default())))
        ),
    )
    .attrs(html!(r#" data-weather data-unit="{}""#, unit))
    .foot(html!(r#"Forecast from <a href="https://open-meteo.com/" rel="noopener noreferrer">Open-Meteo</a>."#))
    .render()
}

pub fn answer_card(answer: &Answer) -> Html {
    match answer {
        Answer::Calc { expression, result, .. } => Card::new("calc", html!(r#"<p class="answer__sub mono">{} =</p><p class="answer__big">{}</p>"#, expression, result))
            .copy(copy_btn(&result.replace(',', ""), "Copy result"))
            .render(),
        Answer::Units { from, to, rate, .. } => Card::new(
            "units",
            html!(r#"<p class="answer__sub">{} {} =</p><p class="answer__big">{} <span class="answer__unit">{}</span></p>"#, from.0, from.1, to.0, to.1),
        )
        .copy(copy_btn(&to.0.replace(',', ""), "Copy result"))
        .foot(html!("{}", rate))
        .render(),
        Answer::Currency { from, to, rate, date, .. } => Card::new(
            "currency",
            html!(r#"<p class="answer__sub">{} {} ({}) =</p><p class="answer__big">{} <span class="answer__unit">{}</span></p>"#, from.2, from.0, from.1, to.2, to.0),
        )
        .copy(copy_btn(&to.2.replace(',', ""), "Copy result"))
        .foot(html!(
            "1 {} = {} {} · European Central Bank reference rate{}",
            from.0,
            rate,
            to.0,
            when(!date.is_empty(), html!(", {}", format_date(timestamp_from_text(date))))
        ))
        .render(),
        Answer::Weather(w) => weather_card(w),
        Answer::WeatherNeedsPlace => Card::new(
            "weather",
            html!(r#"<p>Add a place to get a forecast, for example <a href="/search?q=weather+in+Berlin">weather in Berlin</a>. Cut doesn’t look up your location from your IP address.</p>"#),
        )
        .render(),
        Answer::Clock { place, timezone, time, date, offset } => Card::new(
            "clock",
            html!(r#"<p class="answer__big" data-clock-time>{}</p><p class="answer__sub"><span data-clock-date>{}</span> · {}</p>"#, time, date, offset),
        )
        .caption(format!("Local time in {place}"))
        .attrs(html!(r#" data-clock="{}""#, timezone))
        .render(),
        Answer::Define { word, meanings, url } => Card::new(
            "define",
            html!(
                r#"<h3 class="dict__word">{}</h3>
          {}"#,
                word,
                join(meanings.iter().map(|m| html!(
                    r#"<p class="dict__pos">{}</p><ol class="dict__defs">{}</ol>"#,
                    m.part_of_speech,
                    join(m.definitions.iter().map(|(text, example)| html!(
                        "<li>{}{}</li>",
                        text,
                        when(!example.is_empty(), html!(r#"<span class="dict__ex">“{}”</span>"#, example))
                    )))
                )))
            ),
        )
        .foot(html!(r#"From <a href="{}" rel="noopener noreferrer">Wiktionary</a>"#, url))
        .render(),
        Answer::Color { hex, rgb, hsl, cmyk, .. } => Card::new(
            "color",
            html!(
                r#"<div class="color">
          <svg class="color__swatch" viewBox="0 0 64 64" aria-hidden="true"><rect width="64" height="64" fill="{}"/></svg>
          <table class="color__values">
            {}
          </table>
        </div>"#,
                hex,
                join([("HEX", hex), ("RGB", rgb), ("HSL", hsl), ("CMYK", cmyk)].iter().map(|(k, v)| html!(
                    r#"<tr><th>{}</th><td class="mono">{}</td><td><button class="linkbtn" type="button" data-copy="{}">Copy</button></td></tr>"#,
                    *k,
                    *v,
                    *v
                )))
            ),
        )
        .render(),
        Answer::Code { title, output, .. } => {
            Card::new("code", html!(r#"<pre class="answer__code">{}</pre>"#, output)).caption(title.clone()).copy(copy_btn(output, "Copy output")).render()
        }
        Answer::Uuid(value) => Card::new(
            "uuid",
            html!(r#"<p class="answer__big mono" data-gen-out>{}</p><p><button class="btn btn--sm" type="button" data-regen="uuid">Generate another</button></p>"#, value),
        )
        .caption("Random UUID (version 4)")
        .copy(copy_btn(value, "Copy UUID"))
        .render(),
        Answer::Password(length) => {
            let shown = (*length).min(64);
            Card::new(
                "password",
                html!(
                    r#"<p class="answer__big mono answer__wrap" data-gen-out>&nbsp;</p>
          <noscript><p>Enable JavaScript to generate a password. Cut never generates passwords on its server.</p></noscript>
          <div class="pwopts">
            <label>Length <input type="range" min="8" max="64" value="{}" data-pw-length> <output data-pw-length-out>{}</output></label>
            <label><input type="checkbox" data-pw-symbols checked> Symbols</label>
            <label><input type="checkbox" data-pw-ambiguous> Avoid look-alike characters</label>
            <button class="btn btn--sm" type="button" data-regen="password">Generate another</button>
          </div>"#,
                    shown,
                    shown
                ),
            )
            .caption("Random password, generated in your browser")
            .attrs(html!(r#" data-password data-length="{}""#, *length))
            .copy(html!(
                r#"<button class="iconbtn iconbtn--sm answer__copy" type="button" data-copy-from="[data-gen-out]" aria-label="Copy password" title="Copy password">{}</button>"#,
                icon("copy")
            ))
            .render()
        }
        Answer::Coin(value) => Card::new(
            "coin",
            html!(r#"<p class="answer__big" data-gen-out>{}</p><p><button class="btn btn--sm" type="button" data-regen="coin">Flip again</button></p>"#, *value),
        )
        .caption("Coin flip")
        .render(),
        Answer::Dice { count, sides, rolls, total } => Card::new(
            "dice",
            html!(
                r#"<p class="dice" data-dice-faces>{}</p>
          {}
          <p><button class="btn btn--sm" type="button" data-regen="dice">Roll again</button></p>"#,
                join(rolls.iter().map(|r| html!(r#"<span class="die">{}</span>"#, *r))),
                when(*count > 1, html!(r#"<p class="answer__sub">Total: <b data-dice-total>{}</b></p>"#, *total))
            ),
        )
        .caption(format!("{count} × d{sides}"))
        .attrs(html!(r#" data-dice data-count="{}" data-sides="{}""#, *count, *sides))
        .render(),
        Answer::Random { lo, hi, value } => Card::new(
            "random",
            html!(
                r#"<p class="answer__big" data-gen-out>{}</p><p><button class="btn btn--sm" type="button" data-regen="random">Again</button></p>"#,
                format_locale(*value as f64, 0, 3)
            ),
        )
        .caption(format!("Random number between {lo} and {hi}"))
        .attrs(html!(r#" data-random data-lo="{}" data-hi="{}""#, *lo, *hi))
        .render(),
        Answer::Stopwatch => Card::new(
            "stopwatch",
            html!(
                r#"<div class="watch"><p class="answer__big mono" data-watch-time>00:00.00</p>
          <p class="watch__btns"><button class="btn btn--sm" type="button" data-watch-start>Start</button> <button class="btn btn--sm" type="button" data-watch-lap disabled>Lap</button> <button class="btn btn--sm" type="button" data-watch-reset>Reset</button></p>
          <ol class="watch__laps" data-watch-laps></ol>
          <noscript><p>The stopwatch needs JavaScript.</p></noscript></div>"#
            ),
        )
        .caption("Stopwatch")
        .attrs(html!(" data-stopwatch"))
        .render(),
        Answer::Timer(seconds) => {
            let hours = if *seconds >= 3600 { format!("{}:", seconds / 3600) } else { String::new() };
            // Minutes are not wrapped at the hour, as in the original page.
            let clock = format!("{hours}{:02}:{:02}", seconds / 60, seconds % 60);
            Card::new(
                "timer",
                html!(
                    r#"<div class="watch"><p class="answer__big mono" data-timer-time>{}</p>
          <p class="watch__btns"><button class="btn btn--sm" type="button" data-timer-start>Start</button> <button class="btn btn--sm" type="button" data-timer-add="60">+1 min</button> <button class="btn btn--sm" type="button" data-timer-reset>Reset</button></p>
          <noscript><p>The timer needs JavaScript.</p></noscript></div>"#,
                    clock
                ),
            )
            .caption("Timer")
            .attrs(html!(r#" data-timer data-seconds="{}""#, *seconds))
            .render()
        }
        Answer::Lorem(paragraphs) => Card::new("lorem", html!(r#"<div class="lorem">{}</div>"#, join(paragraphs.iter().map(|p| html!("<p>{}</p>", *p)))))
            .caption("Lorem ipsum")
            .copy(copy_btn(&paragraphs.join("\n\n"), "Copy text"))
            .render(),
        Answer::Timestamp { live: true, value, .. } => Card::new("timestamp", html!(r#"<p class="answer__big mono" data-epoch-out>{}</p>"#, *value))
            .caption("Current Unix timestamp (seconds since 1 January 1970 UTC)")
            .attrs(html!(" data-epoch"))
            .copy(copy_btn(&value.to_string(), "Copy timestamp"))
            .render(),
        Answer::Timestamp { value, iso, utc, .. } => Card::new("timestamp", html!(r#"<p class="answer__big">{}</p><p class="answer__sub mono">{}</p>"#, utc, iso))
            .caption(format!("Unix timestamp {value}"))
            .copy(copy_btn(iso, "Copy ISO date"))
            .render(),
    }
}

pub fn infobox_view(b: &Infobox, ctx: &Ctx) -> Html {
    let target = when(ctx.prefs.bool("newTab"), html!(r#" target="_blank""#));
    let img = if !b.image.is_empty() && ctx.fx.thumbnails { image_src(&b.image, &ctx.fx) } else { String::new() };
    let rel = if ctx.prefs.str("referrer") == "origin" { "noopener" } else { "noopener noreferrer" };
    html!(
        r#"<article class="infobox">
    {}
    <h2 class="infobox__title">{}</h2>
    {}
    <p class="infobox__text">{} {}</p>
    {}
    {}
  </article>"#,
        when(
            !img.is_empty(),
            html!(
                r#"<div class="{}"><img src="{}" alt="" loading="lazy" decoding="async"></div>"#,
                cx(&["infobox__media", if b.logo { "infobox__media--logo" } else { "" }]),
                img
            )
        ),
        b.title,
        when(!b.subtitle.is_empty(), html!(r#"<p class="infobox__subtitle">{}</p>"#, b.subtitle)),
        b.description,
        when(!b.url.is_empty(), html!(r#"<a href="{}" rel="{}"{}>{}</a>"#, b.url, rel, target.clone(), b.source)),
        when(
            !b.facts.is_empty(),
            html!(r#"<table class="infobox__facts">{}</table>"#, join(b.facts.iter().map(|(k, v)| html!("<tr><th>{}</th><td>{}</td></tr>", k, v))))
        ),
        when(
            !b.links.is_empty(),
            html!(
                r#"<p class="infobox__links">{}</p>"#,
                join(b.links.iter().enumerate().map(|(i, (name, url))| html!(
                    r#"{}<a href="{}" rel="{}"{}>{}</a>"#,
                    if i > 0 { " · " } else { "" },
                    url,
                    rel,
                    target.clone(),
                    name
                )))
            )
        )
    )
}
