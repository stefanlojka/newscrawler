//! Reads the articles that were chosen, as far as their sites let it.

use super::article::{Article, cut};
use crate::api::{Robots, ScrapeSpec, Scraped, parse_robots, robots_allowed, robots_target};
use crate::fetch::body_text;
use crate::scrape::{Tools, Way, scrape_local};
use futures_util::StreamExt;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OnceCell;
use url::Url;

const TIMEOUT_MS: u64 = 20_000;
/// The most of an article that is summarised, in bytes. News says first what matters most.
const TEXT_MAX: usize = 7000;
/// Less than this is a notice about cookies or a subscription, not an article.
const TEXT_MIN: usize = 500;

#[derive(Default)]
pub struct Reader {
    robots: Mutex<HashMap<String, Arc<OnceCell<Robots>>>>,
}

impl Reader {
    /// Whether the robots.txt of its site lets this program read `url`.
    async fn may(&self, tools: &Tools, url: &str) -> bool {
        let Ok(at) = Url::parse(url).and_then(|u| u.join("/robots.txt")) else { return false };
        let cell = self.robots.lock().expect("no thread panics with it").entry(at.to_string()).or_default().clone();
        let fetch = async {
            match tools.web.fetch(at.as_str(), Duration::from_millis(TIMEOUT_MS)).await {
                Ok(mut r) if r.is_ok() => parse_robots(&body_text(&mut r).unwrap_or_default()),
                _ => Robots::default(),
            }
        };
        robots_allowed(cell.get_or_init(|| fetch).await, &robots_target(url))
    }

    /// The text of an article, or `None` when there is none to get. Re-checks `robots.txt` on every
    /// redirect hop so shortlinks/redirectors cannot bypass a destination site's rules.
    async fn text(&self, tools: &Tools, url: &str) -> Option<Read> {
        let spec = Arc::new(ScrapeSpec { timeout_ms: TIMEOUT_MS, ..ScrapeSpec::default() });
        let mut at = url.to_owned();
        for _ in 0..=crate::fetch::HOPS_MAX {
            if !self.may(tools, &at).await {
                return None;
            }
            let l = scrape_local(tools, &at, &spec, Way { follow: false, want_links: false, named: false }).await;
            if let Some(next) = l.moved {
                at = next;
                continue;
            }
            let Scraped::Page(p) = l.got else { return None };
            let at = published(&serde_json::from_str(&p.metadata.object()).unwrap_or_default());
            let text = p.markdown.filter(|_| !p.blocked && p.status < 400)?;
            return (text.trim().len() >= TEXT_MIN).then(|| Read { text: cut(text.trim(), TEXT_MAX), at });
        }
        None
    }

    /// What `articles` say, in their order.
    pub async fn read(&self, tools: &Tools, articles: &[&Article]) -> Vec<Option<Read>> {
        futures_util::stream::iter(articles.iter().map(|a| self.text(tools, &a.url))).buffered(16).collect().await
    }
}

/// An article that was read.
#[derive(Clone, Debug)]
pub struct Read {
    pub text: String,
    /// When it was published, as the page says.
    pub at: Option<Timestamp>,
}

/// When a page was published, by its metadata.
pub fn published(metadata: &Value) -> Option<Timestamp> {
    let names = ["publishedTime", "article:published_time", "datePublished", "date", "dcDate", "dc.date"];
    names.iter().find_map(|n| moment_of(metadata[*n].as_str()?))
}

/// A moment, or the middle of a day when only that is given.
pub fn moment_of(text: &str) -> Option<Timestamp> {
    let text = text.trim();
    let of_day = || {
        let day: Date = text.get(..10)?.parse().ok()?;
        Some(day.at(12, 0, 0, 0).to_zoned_datetime(TimeZone::UTC).ok()?.timestamp())
    };
    text.parse().ok().or_else(of_day)
}
