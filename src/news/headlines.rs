//! The reports without an LLM: headlines with their links and teasers, by section or by date.

use super::archive::{Archive, Search};
use super::article::{Article, cut, each_article_once};
use super::report::{line, link};
use super::sources::Source;
use super::when::Span;
use super::{Wish, find_by_words};
use crate::scrape::Tools;
use crate::text::env;
use jiff::tz::TimeZone;
use std::cmp::Reverse;
use std::fmt::Write;

const PER_SECTION: u64 = 20;
const PER_TOPIC: u64 = 100;
const TEASER_MAX: usize = 300;
const OFF: &str = "The LLM is off, so nothing is chosen or summarised.";

fn with_teaser(a: &Article, tz: &TimeZone) -> String {
    let teaser = line(&cut(&a.teaser, TEASER_MAX));
    let more = if teaser.is_empty() || teaser == line(&a.title) { String::new() } else { format!("  {teaser}\n") };
    link(a, true, tz) + &more
}

/// The newest articles of each section.
pub fn of_today(all: &[Article], sections: &[String], limit: Option<u64>, label: &str, about: &str, tz: &TimeZone) -> String {
    let limit = limit.unwrap_or(PER_SECTION).clamp(1, 1000) as usize;
    let mut out = format!("# News, {label}\n\n*{about} {OFF}*\n\n");
    for section in sections {
        let mut of: Vec<&Article> = all.iter().filter(|a| a.section == *section).collect();
        of.sort_by_key(|a| Reverse(a.at));
        if !of.is_empty() {
            let lines: String = of.iter().take(limit).map(|a| with_teaser(a, tz)).collect();
            let _ = write!(out, "## {}\n\n{lines}\n", line(section));
        }
    }
    out
}

const SMALL_WORDS: [&str; 20] =
    ["the", "a", "an", "of", "and", "or", "in", "on", "for", "to", "at", "by", "with", "der", "die", "das", "und", "von", "im", "zu"];

/// A search for all words of a topic. With an abbreviation such as "EU" in it, which the archive does not
/// take as a word, the topic is looked for as a phrase.
pub fn search_of(topic: &str) -> Search {
    let words: Vec<&str> = topic.split_whitespace().filter(|w| !SMALL_WORDS.contains(&w.to_lowercase().as_str())).collect();
    let phrase = words.is_empty() || words.iter().any(|w| w.chars().count() < 3);
    let groups = if phrase { vec![vec![topic.to_owned()]] } else { words.iter().map(|w| vec![(*w).to_owned()]).collect() };
    Search { groups, languages: vec![] }
}

/// The articles that have the words of a topic, the oldest first.
pub async fn of_topic(tools: &Tools, w: &Wish, sources: &[Source], span: &Span, tz: &TimeZone) -> Result<String, String> {
    eprintln!("Searching a news archive and {} feeds...", sources.len());
    let archive = Archive::new(&tools.web, env("NEWSCRAWLER_NEWS_API"));
    let (found, partly) = find_by_words(tools, sources, &archive, &[search_of(&w.topic)], span, std::future::pending()).await;
    let mut all = each_article_once(found);
    all.retain(|a| a.at.is_some_and(|t| span.holds(t)));
    let (label, topic) = (span.label(tz), line(&w.topic));
    let lacking = if partly { " The news archive gave no full answer, so some may be missing." } else { "" };
    if all.is_empty() {
        return Err(format!("Found no news with the words '{topic}' from {label}.{lacking} With an LLM, more is found: see --llm."));
    }
    let found = all.len();
    // Keep the newest `limit` articles before ordering them oldest-first for the report.
    all.sort_by_key(|a| Reverse(a.at));
    all.truncate(w.limit.unwrap_or(PER_TOPIC).clamp(1, 1000) as usize);
    all.sort_by_key(|a| a.at);
    let shown = if all.len() < found { format!(" {} of them are shown.", all.len()) } else { String::new() };
    let lines: String = all.iter().map(|a| with_teaser(a, tz)).collect();
    Ok(format!("# {topic}\n\n*{label}. {found} articles have these words.{shown}{lacking} {OFF}*\n\n{lines}"))
}
