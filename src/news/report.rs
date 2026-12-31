//! The finished report, as Markdown. Its links are always those of the articles that were found, and
//! never what the summary says: a page could have talked Claude into writing another.

use super::article::Article;
use super::when::{day, long_date};
use crate::text::one_line;
use jiff::tz::TimeZone;
use regex::Regex;
use std::sync::LazyLock;

static ADDRESS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?P<pre>^|[^a-z0-9+.-])(?:[a-z][a-z0-9+.-]*://|www\.|mailto:)\S+").expect("a valid pattern"));

/// Text on one line, in which nothing is a link, an image or HTML.
pub fn line(s: &str) -> String {
    let mut out = String::new();
    for c in ADDRESS.replace_all(&one_line(s), "$pre").chars() {
        if matches!(c, '[' | ']' | '<' | '>' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same for text of several paragraphs. None of them starts a heading.
pub fn paragraphs(s: &str) -> String {
    s.lines().map(|l| line(l).trim_start_matches(|c: char| c == '#' || c.is_whitespace()).to_owned()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn target(url: &str) -> String {
    url.replace('(', "%28").replace(')', "%29").replace('<', "%3C").replace('>', "%3E").replace(' ', "%20")
}

/// "- [Title](url), BBC News, 3 November 2026"
pub fn link(a: &Article, was_read: bool, tz: &TimeZone) -> String {
    let when = a.at.map(|t| format!(", {}", long_date(t, tz))).unwrap_or_default();
    let note = if was_read { "" } else { " (headline only)" };
    format!("- [{}]({}), {}{when}{note}\n", line(&a.title), target(&a.url), line(&a.source))
}

/// One article in the material for Claude, by its number.
pub fn entry(n: usize, a: &Article, tz: &TimeZone) -> String {
    let when = a.at.map_or("no date".into(), |t| day(t, tz));
    let teaser = if a.teaser.is_empty() { String::new() } else { format!(" | {}", super::article::cut(&a.teaser, 180)) };
    let section = if a.section.is_empty() { String::new() } else { format!(" | {}", a.section) };
    format!("[{n}] {}{section} | {when} | {}{teaser}\n", a.source, a.title)
}

/// An article with its text, or with what is known of it.
pub fn full(n: usize, a: &Article, text: Option<&str>, tz: &TimeZone) -> String {
    let when = a.at.map_or("no date".into(), |t| day(t, tz));
    let body = match text {
        Some(t) => t.to_owned(),
        None if a.teaser.is_empty() => "(Only the headline is known.)".into(),
        None => format!("(Only the headline and this teaser are known.) {}", a.teaser),
    };
    format!("=== Article [{n}] {} | {when} | {}\n{body}\n\n", a.source, a.title)
}
