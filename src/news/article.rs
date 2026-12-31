//! An article as a feed or the archive names it, before it is read.

use crate::api;
use crate::page::decode_entities;
use crate::text::one_line;
use jiff::Timestamp;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;
use url::Url;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Article {
    pub url: String,
    pub title: String,
    /// Who published it: the name of the feed, or the site.
    pub source: String,
    /// The section of the feed; empty for one from the archive.
    pub section: String,
    /// The few sentences that a feed has about it.
    pub teaser: String,
    pub at: Option<Timestamp>,
}

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[a-zA-Z/!?][^<>]*>").expect("a valid pattern"));

/// At most `max` bytes of `s`, with "..." where something is missing.
pub fn cut(s: &str, max: usize) -> String {
    if s.len() <= max { s.to_owned() } else { format!("{}...", s[..s.floor_char_boundary(max)].trim_end()) }
}

/// What a feed wrote, perhaps as HTML, as text on one line.
pub fn plain(s: &str, max: usize) -> String {
    let text = decode_entities(&TAG.replace_all(s, " "));
    // HTML in a feed is often escaped once more.
    let text = decode_entities(&TAG.replace_all(&text, " "));
    cut(&one_line(&text).split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// The address without what only counts visitors, or `None` when it is not one of the web.
pub fn clean_url(url: &str) -> Option<String> {
    let mut u = Url::parse(url.trim()).ok().filter(|u| api::is_web(u) && u.username().is_empty() && u.password().is_none())?;
    u.set_fragment(None);
    let counts = |k: &str| k.starts_with("utm_") || k.starts_with("at_") || matches!(k, "fbclid" | "gclid" | "ref" | "cmp" | "CMP" | "traffic_source");
    if u.query().is_some() {
        let kept: Vec<(String, String)> = u.query_pairs().filter(|(k, _)| !counts(k)).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        if kept.is_empty() {
            u.set_query(None);
        } else if kept.len() < u.query_pairs().count() {
            u.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    Some(u.into())
}

/// Each article once: the same address, or the same title, as when an agency's text is on many sites.
pub fn each_article_once(all: Vec<Article>) -> Vec<Article> {
    let mut seen = HashSet::new();
    let key = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    all.into_iter()
        .filter(|a| {
            let url_key = api::canonical(&a.url);
            if seen.contains(&url_key) {
                return false;
            }
            let title = key(&a.title);
            // Short titles, such as "Live", say too little.
            if title.chars().count() >= 20 && seen.contains(&title) {
                return false;
            }
            seen.insert(url_key);
            if title.chars().count() >= 20 {
                seen.insert(title);
            }
            true
        })
        .collect()
}
