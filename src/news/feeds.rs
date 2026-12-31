//! Reads RSS and Atom feeds.

use super::article::{Article, clean_url, plain};
use super::sources::Source;
use crate::fetch::{Web, fault_of, plain_body, undecoded};
use feed_rs::model::Entry;
use feed_rs::parser::Builder;
use futures_util::StreamExt;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);
const TITLE_MAX: usize = 300;
const TEASER_MAX: usize = 600;

fn article_of(e: Entry, from: &Source) -> Option<Article> {
    let link = e.links.iter().find(|l| l.rel.as_deref().is_none_or(|r| r == "alternate")).or(e.links.first())?;
    let url = clean_url(&link.href)?;
    let title = plain(&e.title?.content, TITLE_MAX);
    let teaser = e.summary.map(|t| t.content).or(e.content.and_then(|c| c.body)).unwrap_or_default();
    let at = e.published.or(e.updated).map(|z| z.timestamp());
    (!title.is_empty()).then(|| Article { url, title, source: from.name.clone(), section: from.section.clone(), teaser: plain(&teaser, TEASER_MAX), at })
}

/// The articles in a feed.
pub fn read_feed(body: &[u8], from: &Source) -> Result<Vec<Article>, String> {
    let feed = Builder::new().base_uri(Some(&from.url)).build().parse(body).map_err(|_| "this is not an RSS or Atom feed".to_owned())?;
    Ok(feed.entries.into_iter().filter_map(|e| article_of(e, from)).collect())
}

async fn fetch_feed(web: &Web, from: &Source) -> Result<Vec<Article>, String> {
    let mut r = web.fetch(&from.url, TIMEOUT).await.map_err(|e| fault_of(&e).error)?;
    if !r.is_ok() {
        return Err(format!("HTTP {}", r.status));
    }
    let body = plain_body(&mut r).ok_or_else(|| undecoded(&r.header("content-encoding")))?;
    read_feed(&body, from)
}

/// The articles of all feeds, in the order of the feeds, and how many feeds answered.
pub async fn fetch_all(web: &Web, sources: &[Source]) -> (Vec<Article>, usize) {
    let got: Vec<_> = futures_util::stream::iter(sources.iter().map(|s| fetch_feed(web, s))).buffered(16).collect().await;
    let mut all = vec![];
    let mut answered = 0;
    for (from, got) in sources.iter().zip(got) {
        match got {
            Ok(articles) => {
                answered += 1;
                all.extend(articles);
            }
            Err(why) => eprintln!("warning: {} could not be read: {why}", from.name),
        }
    }
    (all, answered)
}
