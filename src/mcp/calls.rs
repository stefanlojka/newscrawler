//! The tools that run on this machine, but for the batches.

use super::answer::{Answer, answered};
use super::catalog::output_of;
use super::fit::{Again, fit_list, fit_page, shown_len};
use super::json::{Obj, count_at, items, members, pretty, take, take_count, text};
use super::requests::{api_options, filled, formats_fault, lift_timeout};
use super::session::{Caller, Host, Session};
use crate::api::{Reply, Request};
use crate::cloud::text_at;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::time::Duration;

/// What may stand in a part of a path as it is.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub fn post(path: &str, body: String) -> Request {
    Request { method: "POST".into(), path: path.into(), body, ..Request::default() }
}

fn get(path: String, query: String) -> Request {
    Request { method: "GET".into(), path, query, ..Request::default() }
}

/// The page in a reply to /v2/scrape. A warning beside it goes into it.
pub fn page_of(tool: &str, r: &Reply) -> Result<Value, Answer> {
    let mut all = answered(tool, r)?;
    let beside = text_at(&all, "warning").to_owned();
    let Some(data) = all.get_mut("data") else { return Ok(all) };
    let mut data = data.take();
    if !beside.is_empty() && text_at(&data, "warning").is_empty() && data.is_object() {
        data["warning"] = beside.into();
    }
    Ok(data)
}

/// The types of documents by the end of their names, for servers that send no useful type.
const DOCUMENTS: [(&str, &str); 12] = [
    ("doc", "application/msword"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xls", "application/vnd.ms-excel"),
    ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("ppt", "application/vnd.ms-powerpoint"),
    ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("rtf", "application/rtf"),
    ("epub", "application/epub+zip"),
    ("csv", "text/csv"),
];

/// The original file as an embedded resource, and what else is known of the page as the text.
fn file_answer(url: &str, doc: Value, code: &str) -> Answer {
    let mut o = members(doc);
    let blob = take(&mut o, "rawBase64").unwrap_or_default();
    let blob = blob.as_str().unwrap_or_default();
    if blob.is_empty() {
        return Answer::refused(
            code,
            format!("The original file could not be returned. Download it directly from {url}. To read its content, use formats [\"markdown\"]."),
        );
    }
    let meta = o.get("metadata").cloned().unwrap_or_default();
    let sent = text_at(&meta, "contentType");
    let kind = crate::scrape::mime_of(sent);
    let page = text_at(&meta, "url");
    let ext = crate::documents::url_extension(if page.is_empty() { url } else { page });
    let vague = matches!(kind.as_str(), "" | "application/octet-stream" | "binary/octet-stream");
    // %PDF- in base64.
    let mime = if blob.starts_with("JVBERi0") {
        Some("application/pdf")
    } else if kind == "text/rtf" {
        Some("text/rtf")
    } else {
        DOCUMENTS.iter().find(|d| d.1 == kind || (vague && d.0 == ext)).map(|d| d.1)
    };
    let Some(mime) = mime else {
        let sent = if sent.is_empty() { "another kind of content" } else { sent };
        return Answer::refused(
            code,
            format!(
                "formats \"file\" needs a URL that serves a PDF or a document file, and this one returned {sent}. Use formats [\"markdown\"] for its content."
            ),
        );
    };
    let file = json!({ "type": "resource", "resource": { "uri": url, "mimeType": mime, "blob": blob } });
    Answer { more: vec![file], ..Answer::shown(o.into(), output_of("firecrawl_scrape"), false) }
}

/// How many pages of a crawl are asked for at once.
const STEP: usize = 20;

impl<H: Host> Session<H> {
    /// The long result that a call reads on in: kept from before, or asked for now.
    async fn whole(&self, key: &str, offset: usize, ask: impl Future<Output = Result<Value, Answer>>) -> Result<Value, Answer> {
        let kept = if offset > 0 { self.shelf().find(key) } else { None };
        match kept {
            Some(v) => Ok(v),
            None => ask.await,
        }
    }

    fn keep_if_cut(&self, key: String, v: &Value) {
        if self.room > 0 && pretty(v).len() > self.room {
            self.shelf().keep(key, v.clone());
        }
    }

    /// Scrapes one page.
    pub(super) async fn scrape(&self, mut args: Obj) -> Result<Answer, Answer> {
        let offset = take_count(&mut args, "offset");
        let again = Again::of("firecrawl_scrape", args.clone());
        lift_timeout(&mut args);
        let formats = args.get("formats").and_then(Value::as_array).cloned().unwrap_or_default();
        let pdf_only = formats.iter().any(|x| x == "pdf");
        let file = pdf_only || formats.iter().any(|x| x == "file");
        if file {
            if formats.len() > 1 {
                return Err(Answer::refused(
                    "invalid_request",
                    "formats \"file\" returns the original file and cannot be combined with other formats. Call firecrawl_scrape again for parsed content.",
                ));
            }
            let parsers = take(&mut args, "parsers").is_some_and(|p| !items(p).is_empty());
            let pdf = take(&mut args, "pdfOptions").is_some_and(|p| !filled(members(p)).is_empty());
            if parsers || pdf {
                return Err(Answer::refused(
                    "invalid_request",
                    "formats \"file\" returns the file unparsed and cannot be combined with parsers or pdfOptions.",
                ));
            }
            args.insert("formats".into(), json!(["rawBase64"]));
        }
        let body = api_options(args);
        if let Some(fault) = formats_fault(&body) {
            return Err(Answer::refused("invalid_request", fault));
        }
        let asked = json!(body).to_string();
        let key = format!("scrape {asked}");
        let doc = self.whole(&key, offset, async { page_of("firecrawl_scrape", &self.host.call(post("/v2/scrape", asked)).await) }).await?;
        if file {
            return Ok(file_answer(text(&body, "url"), doc, if pdf_only { "not_a_pdf" } else { "not_a_file" }));
        }
        self.keep_if_cut(key, &doc);
        Ok(Answer::shown(fit_page(doc, offset, self.room, &again), output_of("firecrawl_scrape"), false))
    }

    pub(super) async fn map(&self, mut args: Obj) -> Result<Answer, Answer> {
        let offset = take_count(&mut args, "offset");
        let again = Again::of("firecrawl_map", args.clone());
        let body = json!(filled(args)).to_string();
        let key = format!("map {body}");
        let v = self.whole(&key, offset, async { answered("firecrawl_map", &self.host.call(post("/v2/map", body)).await) }).await?;
        self.keep_if_cut(key, &v);
        let mut o = members(v);
        take(&mut o, "success");
        let all = take(&mut o, "links").map(items).unwrap_or_default();
        let total = all.len();
        let links = all.into_iter().skip(offset).map(|x| if x.is_string() { json!({ "url": x }) } else { x }).collect();
        Ok(Answer::shown(fit_list(o, "links", links, offset, total, "links", self.room, &again), output_of("firecrawl_map"), false))
    }

    /// Starts a crawl, waits for its end and answers with what it found.
    pub(super) async fn crawl(&self, mut args: Obj, caller: &Caller) -> Result<Answer, Answer> {
        if let Some(o) = take(&mut args, "scrapeOptions") {
            let options = api_options(members(o));
            if let Some(fault) = formats_fault(&options) {
                return Err(Answer::refused("invalid_request", fault));
            }
            args.insert("scrapeOptions".into(), options.into());
        }
        let headers = take(&mut args, "webhookHeaders").filter(|h| h.as_object().is_some_and(|h| !h.is_empty()));
        if let Some(h) = headers.filter(|_| !text(&args, "webhook").is_empty()) {
            let hook = json!({ "url": text(&args, "webhook"), "headers": h });
            args.insert("webhook".into(), hook);
        }
        let tool = "firecrawl_crawl";
        let started = answered(tool, &self.host.call(post("/v2/crawl", json!(filled(args)).to_string())).await)?;
        let id = text_at(&started, "id").to_owned();
        if id.is_empty() {
            return Ok(Answer::shown(started, output_of(tool), false));
        }
        let path = format!("/v2/crawl/{}", utf8_percent_encode(&id, COMPONENT));
        let (mut wait, mut last) = (50, 0);
        loop {
            let v = answered(tool, &self.host.call(get(path.clone(), "limit=1".into())).await)?;
            if text_at(&v, "status") != "scraping" {
                break;
            }
            if caller.gone() {
                self.host.call(Request { method: "DELETE".into(), path: path.clone(), ..Request::default() }).await;
                return Err(Answer::told("The crawl was cancelled."));
            }
            let (done, total) = (count_at(&v, "completed"), count_at(&v, "total"));
            if done > last {
                last = done;
                caller.progress(done, total, format!("{done} of {total} pages")).await;
            }
            tokio::select! {
                _ = caller.cancelled() => {
                    self.host.call(Request { method: "DELETE".into(), path: path.clone(), ..Request::default() }).await;
                    return Err(Answer::told("The crawl was cancelled."));
                }
                () = tokio::time::sleep(Duration::from_millis(wait)) => {}
            }
            wait = (wait + wait / 4).min(1000);
        }
        self.crawl_answer(tool, &id, 0, text_at(&started, "warning")).await
    }

    pub(super) async fn crawl_status(&self, mut args: Obj) -> Result<Answer, Answer> {
        let offset = take_count(&mut args, "offset");
        self.crawl_answer("firecrawl_check_crawl_status", text(&args, "id"), offset, "").await
    }

    /// A crawl's state and as many of its pages from number `offset` on as fit in an answer.
    async fn crawl_answer(&self, tool: &str, id: &str, offset: usize, warning: &str) -> Result<Answer, Answer> {
        let path = format!("/v2/crawl/{}", utf8_percent_encode(id, COMPONENT));
        let mut docs: Vec<Value> = vec![];
        let mut size = 0;
        let mut state = loop {
            let query = format!("skip={}&limit={STEP}", offset + docs.len());
            let mut state = members(answered(tool, &self.host.call(get(path.clone(), query)).await)?);
            let got = take(&mut state, "data").map(items).unwrap_or_default();
            let n = got.len();
            size += got.iter().map(shown_len).sum::<usize>();
            docs.extend(got);
            if n < STEP || (self.room > 0 && size > self.room) {
                break state;
            }
        };
        let total = state.get("completed").map_or(0, super::json::count_of).max(offset + docs.len());
        let mut o = Obj::new();
        if !warning.is_empty() {
            o.insert("warning".into(), warning.into());
        }
        o.insert("id".into(), id.into());
        for k in ["status", "completed", "total", "creditsUsed", "expiresAt", "warning"] {
            if let Some(v) = take(&mut state, k).filter(|v| !v.is_null()) {
                o.insert(k.into(), v);
            }
        }
        o.insert("next".into(), Value::Null);
        let again = Again::of("firecrawl_check_crawl_status", members(json!({ "id": id })));
        Ok(Answer::shown(fit_list(o, "data", docs, offset, total, "pages", self.room, &again), output_of(tool), false))
    }

    /// Reads a document on this machine.
    pub(super) async fn parse(&self, mut args: Obj) -> Result<Answer, Answer> {
        let offset = take_count(&mut args, "offset");
        let again = Again::of("firecrawl_parse", args.clone());
        let [path, _, kind, _] = ["filePath", "uploadRef", "contentType", "declaredSizeBytes"].map(|k| take(&mut args, k).unwrap_or_default());
        let (path, kind) = (path.as_str().unwrap_or_default(), kind.as_str().unwrap_or_default());
        let body = api_options(args);
        if let Some(fault) = formats_fault(&body) {
            return Err(Answer::refused("invalid_request", fault));
        }
        let options = json!(body).to_string();
        let key = format!("parse {kind} {path} {options}");
        let mut v = self.whole(&key, offset, async { answered("firecrawl_parse", &self.host.parse(path, kind, &options).await) }).await?;
        let parse_room = self.room.saturating_sub(self.room / 20);
        if parse_room > 0 && pretty(&v).len() > parse_room {
            self.shelf().keep(key, v.clone());
        }
        if let Some(d) = v.get_mut("data") {
            *d = fit_page(d.take(), offset, parse_room, &again);
        }
        Ok(Answer::shown(v, output_of("firecrawl_parse"), false))
    }
}
