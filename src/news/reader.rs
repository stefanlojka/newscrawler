//! Reads the articles that were chosen, as far as their sites let it.

use super::article::{Article, cut};
use crate::api::{Fault, Robots, ScrapeSpec, Scraped, parse_robots, robots_allowed, robots_target};
use crate::fetch::body_text;
use crate::scrape::{Tools, Way, scrape_local};
use futures_util::StreamExt;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OnceCell;
use tokio::time::timeout;
use url::Url;

const TIMEOUT_MS: u64 = 20_000;
/// The most of an article that is summarised, in bytes. News says first what matters most.
const TEXT_MAX: usize = 7000;
/// Less than this is a notice about cookies or a subscription, not an article.
const TEXT_MIN: usize = 500;

/// How long nothing may come before the articles that are left are given up, once some are there.
/// Some sites take a request and never answer it.
const SILENCE: Duration = Duration::from_secs(10);
/// The same once three quarters are there.
const SILENCE_AT_THE_END: Duration = Duration::from_secs(3);

const NO_ANSWER: &str = "no answer in time";

/// Why a page did not come, in few words.
fn reason(f: &Fault) -> String {
    match f.code.as_str() {
        "SCRAPE_TIMEOUT" => NO_ANSWER.into(),
        _ => cut(f.error.trim_end_matches('.'), 100),
    }
}

/// A line for each source of which several articles were asked for and none could be read, with the usual
/// reason. One alone may be a video.
pub fn silent(articles: &[&Article], read: &[Result<Read, String>]) -> Vec<String> {
    let mut by: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
    for (a, r) in articles.iter().zip(read) {
        by.entry(&a.source).or_default().push(r.as_ref().err().map(String::as_str));
    }
    let of_one = |(source, whys): (&str, Vec<Option<&str>>)| {
        let whys: Vec<&str> = whys.into_iter().collect::<Option<_>>()?;
        let usual = whys.iter().max_by_key(|w| whys.iter().filter(|x| x == w).count())?;
        (whys.len() > 1).then(|| format!("{source}: none of its {} articles could be read ({usual}).", whys.len()))
    };
    by.into_iter().filter_map(of_one).collect()
}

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

    /// The text of an article, or why there is none to get. Re-checks `robots.txt` on every
    /// redirect hop so shortlinks/redirectors cannot bypass a destination site's rules.
    async fn text(&self, tools: &Tools, url: &str) -> Result<Read, String> {
        let spec = Arc::new(ScrapeSpec { timeout_ms: TIMEOUT_MS, ..ScrapeSpec::default() });
        let mut at = url.to_owned();
        for _ in 0..=crate::fetch::HOPS_MAX {
            if !self.may(tools, &at).await {
                return Err("its robots.txt forbids it".into());
            }
            let l = scrape_local(tools, &at, &spec, Way { follow: false, want_links: false, named: false }).await;
            if let Some(next) = l.moved {
                at = next;
                continue;
            }
            let p = match l.got {
                Scraped::Page(p) => p,
                Scraped::Failed(f) => return Err(reason(&f)),
                Scraped::Document(_) => return Err("there is no text".into()),
            };
            let at = published(&serde_json::from_str(&p.metadata.object()).unwrap_or_default());
            if p.blocked {
                return Err("the site refuses programs".into());
            }
            if p.status >= 400 {
                return Err(format!("HTTP {}", p.status));
            }
            let text = p.markdown.unwrap_or_default();
            if text.trim().len() < TEXT_MIN {
                return Err(if p.scripted { "it needs JavaScript".into() } else { "there is hardly any text".into() });
            }
            return Ok(Read { text: cut(text.trim(), TEXT_MAX), at });
        }
        Err("too many redirects".into())
    }

    /// What `articles` say, in their order, or why that is not known. The few whose sites are silent are not waited for.
    pub async fn read(&self, tools: &Tools, articles: &[&Article]) -> Vec<Result<Read, String>> {
        let all = articles.len();
        let mut texts = vec![Err(NO_ANSWER.to_owned()); all];
        let one = |(i, a): (usize, &&Article)| {
            let url = a.url.clone();
            async move { (i, self.text(tools, &url).await) }
        };
        let mut coming = futures_util::stream::iter(articles.iter().enumerate().map(one)).buffer_unordered(16);
        for done in 0..all {
            let silence = match done {
                0 => Duration::MAX,
                _ if done >= all - all / 4 => SILENCE_AT_THE_END,
                _ => SILENCE,
            };
            match timeout(silence, coming.next()).await {
                Ok(Some((i, text))) => texts[i] = text,
                Ok(None) => break,
                Err(_) => {
                    eprintln!("{} of {all} articles did not come in time, so only their headlines are used.", all - done);
                    break;
                }
            }
        }
        texts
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
