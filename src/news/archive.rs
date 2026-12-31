//! GDELT, an open archive of the world's news since 2017: finds articles by words and time.
//! <https://blog.gdeltproject.org/gdelt-doc-2-0-api-debuts/>

use super::article::{Article, clean_url, plain};
use super::when::Span;
use crate::fetch::{Web, body_text, fault_of};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::{Instant, sleep, sleep_until};
use url::Url;

const API: &str = "https://api.gdeltproject.org/api/v2/doc/doc";
/// The service asks for no more than a request every 5 seconds.
const PACE: Duration = Duration::from_millis(5500);
const TIMEOUT: Duration = Duration::from_secs(30);
const PER_SEARCH: usize = 75;

/// What to look for: one of the words in each group, in articles in one of the languages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Search {
    pub groups: Vec<Vec<String>>,
    pub languages: Vec<String>,
}

/// Words as the service takes them: no quotes or brackets, which have a meaning there.
fn words(s: &str) -> String {
    let kept: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '.' | '&' | '\'') { c } else { ' ' }).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn one_of(all: Vec<String>) -> Option<String> {
    match all.len() {
        0 => None,
        1 => all.into_iter().next(),
        _ => Some(format!("({})", all.join(" OR "))),
    }
}

impl Search {
    /// The query in the service's language, or `None` when there is nothing to look for.
    pub fn query(&self) -> Option<String> {
        let quoted = |g: &Vec<String>| {
            let all = g.iter().map(|w| words(w)).filter(|w| w.chars().count() >= 3);
            one_of(all.map(|w| if w.contains([' ', '-', '.', '&', '\'']) { format!("\"{w}\"") } else { w }).collect())
        };
        let mut parts: Vec<String> = self.groups.iter().filter_map(quoted).collect();
        if parts.is_empty() {
            return None;
        }
        let named = self.languages.iter().map(|l| l.to_lowercase()).filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_lowercase()));
        parts.extend(one_of(named.map(|l| format!("sourcelang:{l}")).collect()));
        Some(parts.join(" "))
    }

    /// Whether a text has one of the words of each non-empty group.
    pub fn matches(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        // At the start of a word: "tax" is in "taxes" and not in "syntax".
        let has = |w: &String| {
            let w = w.trim().to_lowercase();
            !w.is_empty() && text.match_indices(&w).any(|(at, _)| !text[..at].ends_with(char::is_alphanumeric))
        };
        let active: Vec<&Vec<String>> = self.groups.iter().filter(|g| !g.is_empty()).collect();
        !active.is_empty() && active.iter().all(|g| g.iter().any(has))
    }
}

fn stamp(t: Timestamp) -> String {
    t.to_zoned_datetime(TimeZone::UTC).strftime("%Y%m%d%H%M%S").to_string()
}

/// "20261106T080000Z"
fn seen_at(text: &str) -> Option<Timestamp> {
    let t = DateTime::strptime("%Y%m%dT%H%M%SZ", text).ok()?;
    Some(t.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
}

/// Sanitizes stray control characters and invalid JSON backslash escapes while preserving valid
/// JSON escapes (`\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`, `\uXXXX`).
fn clean_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_control() {
            out.push(' ');
        } else if c == '\\' {
            match chars.peek().copied() {
                Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {
                    out.push('\\');
                    if let Some(esc) = chars.next() {
                        out.push(esc);
                    }
                }
                Some('u') => {
                    let mut look = chars.clone();
                    look.next();
                    let hex_ok = (0..4).all(|_| look.next().is_some_and(|h| h.is_ascii_hexdigit()));
                    if hex_ok {
                        out.push('\\');
                        out.push(chars.next().unwrap());
                        for _ in 0..4 {
                            if let Some(h) = chars.next() {
                                out.push(h);
                            }
                        }
                    } else {
                        out.push(' ');
                    }
                }
                _ => out.push(' '),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The articles in an answer; when it has none to give, what the service says.
pub fn read_answer(text: &str) -> Result<Vec<Article>, String> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    // Titles are sometimes in it with a stray backslash or control character.
    let v: Value = serde_json::from_str(text).or_else(|_| serde_json::from_str(&clean_json(text))).map_err(|_| plain(text, 200))?;
    let articles = v["articles"].as_array().map(Vec::as_slice).unwrap_or_default();
    let of = |a: &Value| {
        let text = |k: &str| a[k].as_str().unwrap_or_default().to_owned();
        let title = plain(&text("title"), 300);
        // The service puts spaces around punctuation.
        let title = title.replace(" : ", ": ").replace(" , ", ", ").replace(" ?", "?").replace(" !", "!");
        Some(Article { url: clean_url(&text("url"))?, title, source: plain(&text("domain"), 80), at: seen_at(&text("seendate")), ..Article::default() })
    };
    Ok(articles.iter().filter_map(of).filter(|a| !a.title.is_empty()).collect())
}

/// What the searches of the archive brought.
#[derive(Debug, Default)]
pub struct Found {
    pub articles: Vec<Article>,
    /// Whether a search was not answered.
    pub partly: bool,
}

/// Why a search has no answer.
enum No {
    /// The service wants fewer requests, or can't be reached.
    Busy(String),
    /// It does not take the query.
    Refused(String),
}

pub struct Archive<'a> {
    pub web: &'a Web,
    /// Another address of the service, for tests.
    pub api: Option<String>,
    pub pace: Duration,
    pub silence: Duration,
}

/// The archive is one of several sources, so nobody waits longer for it.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long it may be silent once the others have found something. Between two answers is `PACE`.
const SILENCE: Duration = Duration::from_secs(12);

impl<'a> Archive<'a> {
    pub fn new(web: &'a Web, api: Option<String>) -> Archive<'a> {
        let (pace, silence) = if api.is_some() { (Duration::from_millis(10), Duration::from_secs(1)) } else { (PACE, SILENCE) };
        Archive { web, api, pace, silence }
    }

    fn address(&self, query: &str, span: &Span) -> Option<String> {
        let mut u = Url::parse(self.api.as_deref().unwrap_or(API)).ok()?;
        u.query_pairs_mut()
            .append_pair("query", query)
            .append_pair("mode", "artlist")
            .append_pair("format", "json")
            .append_pair("sort", "hybridrel")
            .append_pair("maxrecords", &PER_SEARCH.to_string())
            .append_pair("startdatetime", &stamp(span.from))
            .append_pair("enddatetime", &stamp(span.to));
        Some(u.into())
    }

    async fn ask(&self, url: &str) -> Result<Vec<Article>, No> {
        match self.web.fetch(url, TIMEOUT).await {
            Ok(mut r) if r.is_ok() => read_answer(&body_text(&mut r).unwrap_or_default()).map_err(No::Refused),
            Ok(r) if r.status == 429 => Err(No::Busy("it wants fewer requests from this address".into())),
            Ok(r) => Err(No::Busy(format!("HTTP {}", r.status))),
            Err(e) => Err(No::Busy(fault_of(&e).error)),
        }
    }

    /// Looks for each of `searches` in each part of `span`, one after the other. A service that is busy
    /// is asked once more, after a longer pause, and then left alone.
    async fn find_all(&self, searches: &[Search], span: &Span, found: &mut Found, heard: &Mutex<Instant>) {
        let mut asked = false;
        for query in searches.iter().filter_map(Search::query) {
            for part in span.parts() {
                let Some(url) = self.address(&query, &part) else {
                    eprintln!("warning: NEWSCRAWLER_NEWS_API is not a valid URL, so the news archive was skipped");
                    found.partly = true;
                    return;
                };
                if asked {
                    sleep(self.pace).await;
                }
                asked = true;
                let mut answer = self.ask(&url).await;
                if matches!(answer, Err(No::Busy(_))) {
                    sleep(self.pace * 3).await;
                    answer = self.ask(&url).await;
                }
                match answer {
                    Ok(articles) => {
                        found.articles.extend(articles);
                        *heard.lock().expect("no thread panics with it") = Instant::now();
                    }
                    Err(No::Refused(why)) => {
                        eprintln!("warning: the news archive did not take a search: {why}");
                        found.partly = true;
                        break;
                    }
                    Err(No::Busy(why)) => {
                        eprintln!("warning: the news archive gives no answer: {why}");
                        found.partly = true;
                        return;
                    }
                }
            }
        }
    }

    /// What the archive has. When `others` ends, they have found something, and a silent archive is not
    /// waited for any longer.
    pub async fn find(&self, searches: &[Search], span: &Span, others: impl Future<Output = ()>) -> Found {
        let mut found = Found::default();
        let heard = Mutex::new(Instant::now());
        let silent = async {
            others.await;
            loop {
                let until = *heard.lock().expect("no thread panics with it") + self.silence;
                if until <= Instant::now() {
                    break;
                }
                sleep_until(until).await;
            }
        };
        let all = tokio::select! {
            r = tokio::time::timeout(PATIENCE, self.find_all(searches, span, &mut found, &heard)) => r.is_ok(),
            () = silent => false,
        };
        found.partly |= !all;
        found
    }
}
