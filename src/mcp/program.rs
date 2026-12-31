//! `newscrawler mcp`: the program's side of the server.

use super::catalog::Reach;
use super::session::{Host, ServeOptions, Session};
use crate::api::{self, Call, Fault, Fields, Gate, Page, Reply, Request, ScrapeSpec, Scraped, fault_reply};
use crate::charset;
use crate::cloud::{Cloud, CloudCall};
use crate::documents::{Kind, Origin, extension, kind_of, scrape_document};
use crate::fetch::{VERSION, body_text};
use crate::private::is_private_url;
use crate::scrape::{Shape, Tools, conversion_of, mime_of, read_call, scrape_html, selector_fault, shape_of, starts_like_html};
use crate::serve::Desk;
use crate::text::why;
use reqwest::Method;
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

/// Where Firecrawl's own MCP server is, for the tools that run on Firecrawl Cloud.
const HOSTED_MCP: &str = "https://mcp.firecrawl.dev/v2/mcp";
/// The most of a local file that is read.
const FILE_MAX: u64 = 50 << 20;

const ELSEWHERE: &str = "and FIRECRAWL_API_URL is set to something else. Unset it to use this tool";
const TURNED_OFF: &str = "and FIRECRAWL_CLOUD is set so that nothing is sent there. Unset it, or set it to auto, to use this tool";

/// What the Cloud is to `newscrawler mcp`, and why when it is `Off`.
fn cloud_for_tools(cloud: &Cloud) -> (Reach, &'static str) {
    let who = cloud.signed_in();
    if Url::parse(&who.base).ok().and_then(|u| u.host_str().map(|h| h == "api.firecrawl.dev")) != Some(true) {
        return (Reach::Off, ELSEWHERE);
    }
    match (who.on, who.search) {
        (true, _) if !who.key.is_empty() => (Reach::Account, ""),
        (true, _) | (_, true) => (Reach::Open, ""),
        _ => (Reach::Off, TURNED_OFF),
    }
}

struct ForTools(Arc<Desk>);

fn failed(code: &str, error: impl Into<String>) -> Reply {
    fault_reply(&Fault::new(code, error))
}

impl Host for ForTools {
    async fn call(&self, r: Request) -> Reply {
        self.0.answer(&r).await
    }

    async fn hosted(&self, message: String) -> Reply {
        let cloud = &self.0.cloud;
        let call = CloudCall {
            method: Method::POST,
            target: String::new(),
            content_type: "application/json".into(),
            body: message.into(),
            key: cloud.signed_in().key,
            accept: "application/json, text/event-stream",
            timeout: Duration::from_secs(300),
            ..CloudCall::default()
        };
        match cloud.send(HOSTED_MCP, call).await {
            Ok(mut r) => Reply { status: r.status, body: body_text(&mut r).unwrap_or_default() },
            Err(f) => fault_reply(&f),
        }
    }

    async fn parse(&self, path: &str, content_type: &str, options: &str) -> Reply {
        parse_file(&self.0, path, content_type, options).await.unwrap_or_else(|r| r)
    }

    async fn is_private(&self, url: &str) -> bool {
        is_private_url(self.0.tools.web.names(), url).await
    }
}

/// The type of a file that does not say what it is, by the end of its name.
fn type_by_name(ext: &str) -> &'static str {
    match ext {
        "html" | "htm" | "xhtml" => "text/html",
        "txt" | "text" | "md" | "markdown" | "csv" | "tsv" | "log" => "text/plain",
        "json" => "application/json",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "",
    }
}

fn text_page(text: String, blank: Page, spec: &ScrapeSpec) -> Scraped {
    let mut p = blank;
    let none: Vec<&str> = spec.formats.iter().map(|f| f.name.as_str()).filter(|n| *n != "markdown").collect();
    if !none.is_empty() {
        p.warnings.push(format!("This file is plain text, so it has no {}.", none.join(", ")));
    }
    p.markdown = spec.wants("markdown").then_some(text);
    Scraped::Page(Box::new(p))
}

/// The bytes of a file that is not too large.
fn read_file(path: &str) -> Result<Vec<u8>, Reply> {
    let cannot = |e: std::io::Error| failed("BAD_REQUEST", format!("cannot read {path}: {}", why(&e)));
    let stat = std::fs::metadata(path).map_err(cannot)?;
    if !stat.is_file() {
        return Err(failed("BAD_REQUEST", format!("{path} is not a file")));
    }
    if stat.len() > FILE_MAX {
        return Err(failed("PAYLOAD_TOO_LARGE", format!("{path} has more than {} MB", FILE_MAX >> 20)));
    }
    std::fs::read(path).map_err(cannot)
}

/// Reads a document on this machine, as a scrape reads one from the web.
async fn parse_file(d: &Desk, path: &str, content_type: &str, options: &str) -> Result<Reply, Reply> {
    let Ok(v) = serde_json::from_str::<Value>(options) else { return Err(failed("BAD_REQUEST", "The options must be JSON.")) };
    let Value::Object(members) = v else { return Err(failed("BAD_REQUEST", "The options must be a JSON object.")) };
    // The options are a scrape's, so they are read as one's, for an address that stands for the file.
    let mut o = Fields::default();
    members.iter().filter(|(k, _)| *k != "url").for_each(|(k, v)| o.raw(k, &v.to_string()));
    o.text("url", "http://localhost/");
    let spec = match read_call(&d.config, &Request { method: "POST".into(), path: "/v2/scrape".into(), body: o.object(), ..Request::default() }) {
        Call::Scrape { spec, .. } => spec,
        Call::Reply(r) => return Err(r),
        _ => return Err(failed("BAD_REQUEST", "These options are not for a file.")),
    };
    let how = conversion_of(&spec, false).map_err(|b| fault_reply(&selector_fault(&b)))?;
    let from = path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || read_file(&from)).await.unwrap_or_else(|_| Err(failed("INTERNAL_ERROR", "The file could not be read.")))?;
    let ext = extension(path);
    let content_type = if content_type.is_empty() { type_by_name(&ext) } else { content_type };
    let mime = mime_of(content_type);
    let at = format!("file://{path}");
    let kind = kind_of(&bytes, &mime, &ext);
    let got = if kind == Kind::Web {
        let shape = shape_of(&mime, &bytes);
        if shape == Shape::Other || (mime.is_empty() && !starts_like_html(&bytes)) {
            return Err(failed("UNSUPPORTED_CONTENT_TYPE", format!("newscrawler cannot read this kind of file: {path}")));
        }
        let blank = Page { url: at, status: 200, content_type: content_type.into(), ..Page::default() };
        let text = charset::text(bytes, content_type);
        if shape == Shape::Html { scrape_html(text, blank, &spec, &how).got } else { text_page(text, blank, &spec) }
    } else {
        let deadline = Instant::now() + Duration::from_millis(spec.timeout_ms);
        scrape_document(&d.tools.converter, kind, bytes, Origin { url: &at, status: 200, content_type }, &spec, deadline).await
    };
    Ok(api::scrape_reply(path, &spec, &got))
}

/// `newscrawler mcp`. `max_bytes` 0 means answers of any size.
pub async fn cmd_mcp(tools: Tools, cloud: Arc<Cloud>, max_bytes: usize) -> u8 {
    let (reach, no_cloud) = cloud_for_tools(&cloud);
    if no_cloud == ELSEWHERE {
        eprintln!("newscrawler mcp: FIRECRAWL_API_URL is not Firecrawl Cloud, so only the tools that run on this machine are listed");
    }
    let options = ServeOptions { version: VERSION.into(), max_bytes, cloud: reach, no_cloud: no_cloud.into() };
    Session::new(ForTools(Desk::new(tools, cloud, Gate::default())), options).serve(tokio::io::stdin(), tokio::io::stdout()).await
}
