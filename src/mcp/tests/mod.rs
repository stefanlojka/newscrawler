//! The tests of the original, against an API and a Cloud that are made up.

mod batch;
mod calls;
mod cloud;
mod session;
mod settings;

use super::catalog::Reach;
use super::session::{Host, ServeOptions, Session};
use crate::api::{Reply, Request};
use crate::cloud::text_at;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// What stands in for Firecrawl Cloud.
#[derive(Clone, Copy, PartialEq)]
pub enum Fake {
    /// Nothing: the calls are answered here.
    Api,
    /// One that answers in an event stream.
    Cloud,
    /// One that no longer serves people without a key.
    Keyless,
}

/// An API with a page per address, a list of links and one crawl that ends at the third look.
pub struct Site {
    fake: Fake,
    asked: Mutex<Vec<String>>,
}

impl Site {
    fn note(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    /// How many requests start like this.
    pub fn count(&self, start: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| a.starts_with(start)).count()
    }

    pub fn first(&self) -> String {
        self.asked.lock().unwrap().first().cloned().unwrap_or_default()
    }
}

fn ok(v: Value) -> Reply {
    Reply { status: 200, body: v.to_string(), pause_ms: 0 }
}

fn number(query: &str, name: &str) -> usize {
    query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')?.parse().ok()).unwrap_or(0)
}

fn scraped(url: &str) -> Reply {
    if url.contains("down") {
        return Reply { status: 502, body: json!({ "success": false, "code": "FETCH_FAILED", "error": "could not connect" }).to_string(), pause_ms: 0 };
    }
    if url.contains("odd") {
        return Reply { status: 500, body: "<html>".into(), pause_ms: 0 };
    }
    if url.contains(".pdf") {
        return ok(json!({ "success": true, "data": { "rawBase64": "JVBERi0xLjc=", "metadata": { "contentType": "application/octet-stream" } } }));
    }
    let md = if url.contains("long") { lines(5000) } else { "Hello".into() };
    ok(json!({ "success": true, "warning": "beside", "data": { "markdown": md, "metadata": { "sourceURL": url, "statusCode": 200 }, "source": "local" } }))
}

impl Host for Site {
    async fn call(&self, r: Request) -> Reply {
        let looks = self.count("GET /v2/crawl/c1");
        let query = if r.query.is_empty() { String::new() } else { format!("?{}", r.query) };
        self.note(format!("{} {}{query} {}", r.method, r.path, r.body));
        match (r.method.as_str(), r.path.as_str()) {
            (_, "/v2/scrape") => scraped(text_at(&serde_json::from_str(&r.body).unwrap(), "url")),
            (_, "/v2/map") => ok(json!({ "success": true, "links": ["https://a.com/1", { "url": "https://a.com/2", "title": "Two" }], "warning": "few" })),
            (_, "/v2/crawl") => ok(json!({ "success": true, "id": "c1", "url": "http://localhost/v2/crawl/c1" })),
            ("DELETE", "/v2/crawl/c1") => ok(json!({ "success": true })),
            (_, "/v2/crawl/c1") if looks < 2 => ok(json!({ "success": true, "status": "scraping", "completed": looks, "total": 45, "data": [] })),
            (_, "/v2/crawl/c1") => {
                let skip = number(&r.query, "skip");
                let docs = (skip..45.min(skip + number(&r.query, "limit")))
                    .map(|i| json!({ "markdown": format!("page {i}"), "metadata": { "sourceURL": format!("https://a.com/{i}") } }));
                ok(
                    json!({ "success": true, "status": "completed", "completed": 45, "total": 45, "creditsUsed": 0, "expiresAt": "later", "data": docs.collect::<Vec<_>>() }),
                )
            }
            _ => Reply { status: 404, body: json!({ "success": false, "code": "JOB_NOT_FOUND", "error": "No such crawl." }).to_string(), pause_ms: 0 },
        }
    }

    async fn hosted(&self, message: String) -> Reply {
        self.note(message.clone());
        if self.fake == Fake::Keyless {
            let content = json!([{ "type": "text", "text": "Create an API key." }]);
            return ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "content": content, "isError": message.contains("blood") } }));
        }
        if message.contains("nokey") {
            return Reply { status: 401, body: json!({ "success": false, "error": "Unauthorized: Invalid token" }).to_string(), pause_ms: 0 };
        }
        if message.contains("noerr") {
            return ok(json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32602, "message": "bad" } }));
        }
        let long = lines(5000);
        let found = json!({ "id": "s1", "web": [{ "url": "https://a.com", "markdown": long }, { "markdown": "short" }, { "markdown": long }] });
        let result = json!({ "content": [{ "type": "text", "text": "x" }], "structuredContent": found });
        let body = format!(
            ": hello\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\n\nevent: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":1,\ndata: \"result\":{result}}}\n\n"
        );
        Reply { status: 200, body, pause_ms: 0 }
    }

    async fn parse(&self, path: &str, content_type: &str, _options: &str) -> Reply {
        if path == "gone.pdf" {
            return Reply { status: 400, body: json!({ "success": false, "code": "BAD_REQUEST", "error": "gone.pdf: no such file" }).to_string(), pause_ms: 0 };
        }
        ok(json!({ "success": true, "data": { "markdown": format!("{content_type} {}", lines(5000)) } }))
    }

    async fn is_private(&self, url: &str) -> bool {
        self.note(format!("lookup {url}"));
        ["localhost", "192.168.", "10.0.", "[::1]", "intra.example"].iter().any(|p| url.contains(p))
    }
}

pub fn site(fake: Fake) -> Site {
    Site { fake, asked: Mutex::default() }
}

pub fn session_of(fake: Fake, room: usize, no_cloud: &str) -> Arc<Session<Site>> {
    let cloud = match fake {
        Fake::Api => Reach::Off,
        Fake::Cloud => Reach::Account,
        Fake::Keyless => Reach::Open,
    };
    Session::new(site(fake), ServeOptions { version: "1.2.3".into(), max_bytes: room, cloud, no_cloud: no_cloud.into() })
}

pub fn lines(n: usize) -> String {
    (0..n).map(|i| format!("Line {i} of \"é\".\n")).collect()
}

/// The offset that a warning says to read on from; 0 when it ends there.
pub fn next_offset(warning: &str) -> usize {
    let Some((_, rest)) = warning.split_once("\"offset\":") else { return 0 };
    rest.split('}').next().and_then(|n| n.parse().ok()).unwrap_or(0)
}
