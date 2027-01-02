//! Replies, in the API's shape.

use super::{Fault, Fields, Page, Reply, ScrapeSpec, Scraped, quoted};
use serde_json::Value;

/// The HTTP status of a fault, by its code.
pub fn status_of(code: &str) -> u16 {
    match code {
        "BAD_REQUEST" => 400,
        "UNAUTHORIZED" => 401,
        "BLOCKED_TARGET" | "HOST_NOT_ALLOWED" | "CROSS_SITE_REQUEST" => 403,
        "NOT_FOUND" | "JOB_NOT_FOUND" => 404,
        "METHOD_NOT_ALLOWED" => 405,
        "SCRAPE_TIMEOUT" => 408,
        "RESPONSE_TOO_LARGE" | "PAYLOAD_TOO_LARGE" => 413,
        "UNSUPPORTED_CONTENT_TYPE" => 415,
        "DOCUMENT_PARSE_FAILED" => 422,
        "CLOUD_ONLY" => 501,
        _ => 502,
    }
}

impl Reply {
    pub fn ok(body: &Fields) -> Reply {
        Reply { status: 200, body: body.object(), pause_ms: 0 }
    }
}

/// An object that says that the call worked.
pub(super) fn success() -> Fields {
    let mut o = Fields::default();
    o.flag("success", true);
    o
}

pub fn fault_reply(f: &Fault) -> Reply {
    let mut o = Fields::default();
    o.flag("success", false);
    o.text("code", &f.code);
    o.text("error", &f.error);
    Reply { status: status_of(&f.code), body: o.object(), pause_ms: 0 }
}

/// For a call that `read` answers with `Forward`, when the host has no Cloud.
pub fn not_served(path: &str) -> Reply {
    fault_reply(&Fault::new("CLOUD_ONLY", format!("{path} runs on Firecrawl cloud, and this server is set not to pass requests on.")))
}

/// The `data` object of a page. `asked` is the URL that was asked for.
pub fn document(asked: &str, spec: &ScrapeSpec, p: &Page) -> String {
    let mut o = Fields::default();
    for (name, text) in [("markdown", &p.markdown), ("html", &p.html), ("rawHtml", &p.raw_html)] {
        if let Some(text) = text {
            o.text(name, text);
        }
    }
    if let Some(l) = &p.links {
        o.texts("links", l);
    }
    o.join(&p.extra);
    if p.blocked {
        o.flag("blocked", true);
    }
    let warning = sentences(&p.warnings, &spec.warnings);
    if !warning.is_empty() {
        o.text("warning", &warning);
    }
    let mut m = p.metadata.clone();
    m.text("sourceURL", asked);
    m.text("url", if p.url.is_empty() { asked } else { &p.url });
    m.number("statusCode", p.status.into());
    if !p.content_type.is_empty() {
        m.text("contentType", &p.content_type);
    }
    m.text("engine", &p.engine);
    m.number("creditsUsed", 0);
    o.raw("metadata", &m.object());
    if !p.source.is_empty() {
        o.text("source", &p.source);
    }
    o.object()
}

pub(super) fn sentences(a: &[String], b: &[String]) -> String {
    [a, b].concat().join(" ")
}

/// The document of whatever came of a page, or why there is none.
pub fn document_of(asked: &str, spec: &ScrapeSpec, s: &Scraped) -> Result<String, Fault> {
    match s {
        Scraped::Page(p) => Ok(document(asked, spec, p)),
        Scraped::Document(json) if spec.warnings.is_empty() => Ok(json.clone()),
        Scraped::Document(json) => Ok(annotated(json, "", &spec.warnings)),
        Scraped::Failed(f) => Err(f.clone()),
    }
}

/// A document that is JSON already, with `source` set unless that is empty, and `warnings` after its own.
pub fn annotated(json: &str, source: &str, warnings: &[String]) -> String {
    let Ok(Value::Object(members)) = serde_json::from_str(json) else { return json.to_owned() };
    let mut o = Fields::default();
    let mut have = Vec::new();
    for (name, value) in &members {
        if name == "warning" {
            have.extend(value.as_str().map(str::to_owned));
        } else if name != "source" || source.is_empty() {
            o.raw(name, &value.to_string());
        }
    }
    let warning = sentences(&have, warnings);
    if !warning.is_empty() {
        o.text("warning", &warning);
    }
    if !source.is_empty() {
        o.text("source", source);
    }
    o.object()
}

pub fn scrape_reply(asked: &str, spec: &ScrapeSpec, s: &Scraped) -> Reply {
    match document_of(asked, spec, s) {
        Err(f) => fault_reply(&f),
        Ok(doc) => {
            let mut o = success();
            o.raw("data", &doc);
            let pause_ms = if let Scraped::Page(p) = s { p.pause_ms } else { 0 };
            Reply { pause_ms, ..Reply::ok(&o) }
        }
    }
}

pub fn map_reply(links: &[String], warnings: &[String]) -> Reply {
    let list: Vec<String> = links.iter().map(|l| format!("{{\"url\":{}}}", quoted(l))).collect();
    let mut o = success();
    o.raw("links", &format!("[{}]", list.join(",")));
    if !warnings.is_empty() {
        o.text("warning", &warnings.join(" "));
    }
    Reply::ok(&o)
}
