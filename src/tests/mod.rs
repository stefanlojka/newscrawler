//! The parts that touch the network, against a site on this machine that every name leads to.

mod cloud;
mod documents;
mod fetch;
mod program;

use crate::api::{self, Scraped};
use crate::cloud::{Cloud, CloudCfg};
use crate::crawl::{CrawlOutcome, run_crawl, run_map};
use crate::documents::Converter;
use crate::fetch::Web;
use crate::net::{Names, Net, NetConfig, Trust};
use crate::scrape::{Tools, scrape_page};
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A request as the site got it.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    pub method: String,
    pub host: String,
    pub path: String,
    pub head: String,
    pub body: String,
}

impl Asked {
    pub fn header(&self, name: &str) -> &str {
        let mut lines = self.head.lines().filter_map(|l| l.split_once(':'));
        lines.find(|(n, _)| n.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v.trim())
    }
}

#[derive(Clone, Debug)]
pub struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    wait: Duration,
}

/// The connection is closed without an answer.
pub const HANGS_UP: u16 = 0;

pub fn reply(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Reply { status, headers: vec![], body: body.into(), wait: Duration::ZERO }
}

impl Reply {
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Reply {
        self.headers.push((name, value.into()));
        self
    }

    /// Sends it only after `wait`. A site that sleeps by itself would hold up a thread of the runtime that it
    /// shares with the client, and with it the client's timeouts.
    pub fn after(mut self, wait: Duration) -> Reply {
        self.wait = wait;
        self
    }
}

pub struct Site {
    pub at: SocketAddr,
    pub log: Arc<Mutex<Vec<Asked>>>,
}

impl Site {
    pub async fn new(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let (answer, seen) = (Arc::new(answer), log.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (answer, seen) = (answer.clone(), seen.clone());
                tokio::spawn(async move {
                    let mut b = vec![];
                    let head_end = loop {
                        if let Some(i) = memchr::memmem::find(&b, b"\r\n\r\n") {
                            break i;
                        }
                        if stream.read_buf(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                    };
                    let head = String::from_utf8_lossy(&b[..head_end]).into_owned();
                    let mut asked = Asked { head, ..Asked::default() };
                    let length: usize = asked.header("content-length").parse().unwrap_or(0);
                    while b.len() < head_end + 4 + length {
                        if stream.read_buf(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    asked.body = String::from_utf8_lossy(&b[head_end + 4..]).into_owned();
                    let first: Vec<String> = asked.head.lines().next().unwrap_or("").split(' ').map(Into::into).collect();
                    (asked.method, asked.path) = (first[0].clone(), first[1].clone());
                    asked.host = asked.header("host").to_owned();
                    seen.lock().unwrap().push(asked.clone());
                    let r = answer(&asked);
                    if !r.wait.is_zero() {
                        tokio::time::sleep(r.wait).await;
                    }
                    if r.status == HANGS_UP {
                        return;
                    }
                    let mut out = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n", r.status, r.body.len()).into_bytes();
                    if !r.headers.iter().any(|(n, _)| *n == "Content-Type") {
                        out.extend(b"Content-Type: text/html\r\n");
                    }
                    r.headers.iter().for_each(|(n, v)| out.extend(format!("{n}: {v}\r\n").bytes()));
                    out.extend(b"\r\n");
                    out.extend(&r.body);
                    let _ = stream.write_all(&out).await;
                });
            }
        });
        Site { at, log }
    }

    /// Pages by their path, and 404 for the rest.
    pub async fn of(pages: &'static [(&'static str, &'static str)]) -> Site {
        Site::new(|a| pages.iter().find(|(p, _)| *p == a.path).map_or(reply(404, ""), |(_, html)| reply(200, *html))).await
    }

    pub fn net(&self) -> Net {
        self.net_with(names)
    }

    pub fn net_with(&self, answers: fn(&str) -> Vec<&'static str>) -> Net {
        let names = Names { fixed: Some(answers), ..Names::default() };
        Net::new(NetConfig { route: Some(self.at), ..NetConfig::new(true, false, Trust::default()) }, Arc::new(names))
    }

    pub fn tools(&self) -> Tools {
        Tools { web: Arc::new(Web::new(Arc::new(self.net()), None)), converter: Converter::default(), known: None, browser: None }
    }

    /// The cloud is the same site.
    pub fn cloud(&self, on: bool) -> Cloud {
        Cloud::new(CloudCfg { on, ..CloudCfg::default() }, self.net(), None)
    }

    pub async fn scrape(&self, url: &str, spec: api::ScrapeSpec, cloud: bool) -> ScrapedPage {
        let spec = Arc::new(spec);
        ScrapedPage::of(url, &spec, &scrape_page(&self.tools(), &self.cloud(cloud), url, &spec).await)
    }

    pub async fn crawl(&self, url: &str, o: CrawlOpts) -> CrawlOutcome {
        let spec = api::CrawlSpec { url: url.into(), limit: o.limit, max_depth: o.max_depth, concurrency: o.concurrency, ..Default::default() };
        run_crawl(&self.tools(), api::Crawl::new(spec).unwrap(), true, false, None).await
    }

    pub async fn map(&self, url: &str, warnings: &mut Vec<String>) -> Vec<String> {
        let crawl = api::Crawl::map(api::MapSpec { url: url.into(), limit: 100, ..Default::default() }).unwrap();
        run_map(&self.tools(), crawl, "", warnings, false).await
    }
}

pub struct CrawlOpts {
    pub limit: usize,
    pub max_depth: usize,
    pub concurrency: usize,
}

impl Default for CrawlOpts {
    fn default() -> Self {
        CrawlOpts { limit: 100, max_depth: 1_000_000, concurrency: 8 }
    }
}

/// What the API answers to a scrape.
#[derive(Debug)]
pub struct ScrapedPage {
    pub json: String,
    pub markdown: String,
    pub warning: String,
    pub error: String,
}

impl ScrapedPage {
    fn of(url: &str, spec: &api::ScrapeSpec, got: &Scraped) -> ScrapedPage {
        let v: Value = serde_json::from_str(&api::scrape_reply(url, spec, got).body).unwrap();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        ScrapedPage { json: v["data"].to_string(), markdown: text(&v["data"]["markdown"]), warning: text(&v["data"]["warning"]), error: text(&v["error"]) }
    }
}

/// A resolver that knows a few names. `split` has a public address too.
pub fn names(host: &str) -> Vec<&'static str> {
    match host {
        "wiki.example.com" => vec!["10.1.2.3"],
        "split.example.com" => vec!["93.184.215.14", "fd00::1"],
        "metadata.example.com" => vec!["169.254.169.254"],
        "proxied.example.com" => vec!["198.18.0.7"],
        "translated.example.com" => vec!["64:ff9b::5db8:d70e"],
        "gone.example.com" => vec![],
        _ => vec!["93.184.215.14"],
    }
}
