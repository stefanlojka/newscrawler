//! One page: fetch it, tell what it is, convert it, and hand refused pages to Firecrawl cloud.

use crate::api::{self, Call, Fault, JobCall, Page, ScrapeSpec, Scraped};
use crate::browser::{Asked, Browser, When};
use crate::charset;
use crate::cloud::{Cloud, text_at};
use crate::documents::{Converter, Kind, Origin, kind_of, scrape_document, url_extension};
use crate::fetch::{Web, fault_of, left_until, pause_asked, plain_body, resolve, undecoded};
use crate::known::{Known, Stamp};
use crate::net::Response;
use crate::page::{self, BadSelector, Conversion, LinkUse, convert, decode_entities, each_once, read_selectors};
use base64::Engine;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What it takes to scrape.
#[derive(Clone)]
pub struct Tools {
    pub web: Arc<Web>,
    pub converter: Converter,
    /// The pages of an earlier crawl, to ask only whether they changed.
    pub known: Option<Arc<Known>>,
    /// For pages that need JavaScript, if the user wants that.
    pub browser: Option<Arc<Browser>>,
}

/// What came of one URL.
#[derive(Debug)]
pub struct Landing {
    pub got: Scraped,
    /// Where a redirect leads, when they are not being followed.
    pub moved: Option<String>,
    /// The links of the page, when they were asked for.
    pub links: Vec<String>,
    pub title: String,
    /// How long the site asks to be left alone, in ms; 0 when it does not.
    pub pause_ms: u64,
}

impl Landing {
    fn of(got: Scraped) -> Landing {
        Landing { got, moved: None, links: vec![], title: String::new(), pause_ms: 0 }
    }

    fn page(p: Page) -> Landing {
        Landing::of(Scraped::Page(Box::new(p)))
    }

    fn failed(code: &str, error: impl Into<String>) -> Landing {
        Landing::of(Scraped::Failed(Fault::new(code, error)))
    }

    fn moved(to: String) -> Landing {
        Landing { moved: Some(to), ..Landing::failed("REDIRECT", "") }
    }

    /// The page with the bytes it was made from, as the API's rawBase64.
    fn with_file(mut self, file: &str) -> Landing {
        if let Scraped::Page(p) = &mut self.got
            && !file.is_empty()
        {
            p.extra.text("rawBase64", file);
        }
        self
    }
}

/// Signs that a short page is a bot check or a refusal, not content (Local's list).
const BOT_CHECKS: [&str; 14] = [
    "verify you are human",
    "verifying you are human",
    "checking your browser",
    "verifying your browser",
    "quick browser check",
    "security checkpoint",
    "performing security verification",
    "enable javascript and cookies to continue",
    "attention required! | cloudflare",
    "access denied",
    "are you a robot",
    "captcha",
    "unusual traffic",
    "pardon our interruption",
];

pub fn looks_like_bot_check(md: &str) -> bool {
    if md.len() > 2000 {
        return false;
    }
    let l = md.to_lowercase();
    BOT_CHECKS.iter().any(|s| l.contains(s))
}

pub fn looks_blocked(status: u16, md: &str) -> bool {
    matches!(status, 401 | 403 | 407 | 429 | 503) || looks_like_bot_check(md)
}

/// The type of a Content-Type header, without its parameters, in lower case.
pub fn mime_of(content_type: &str) -> String {
    content_type.split(';').next().unwrap_or_default().trim().to_lowercase()
}

pub(crate) fn starts_like_html(body: &[u8]) -> bool {
    let b = &body[..body.len().min(1024)];
    let head = String::from_utf8_lossy(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b).trim_ascii()).to_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html") || head.contains("<head")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shape {
    Html,
    Text,
    Other,
}

/// Pages sent as text/plain are common, so the first bytes count for more than the type.
pub(crate) fn shape_of(mime: &str, body: &[u8]) -> Shape {
    match mime {
        "text/html" | "application/xhtml+xml" => Shape::Html,
        _ if mime.contains("json") => Shape::Text,
        _ if mime.starts_with("text/") || mime.contains("xml") => {
            if starts_like_html(body) {
                Shape::Html
            } else {
                Shape::Text
            }
        }
        // No type at all: a page, unless it is binary.
        "" if !body[..body.len().min(1024)].contains(&0) => Shape::Html,
        _ => Shape::Other,
    }
}

/// Characters in `b` that are not blank.
fn visible(b: &[u8]) -> usize {
    b.iter().filter(|&&x| x > 32 && (x & 0xc0) != 0x80).count()
}

const ASKS_FOR_JS: [&str; 5] = ["enable javascript", "requires javascript", "javascript is disabled", "javascript is required", "need to enable javascript"];
const MOUNTS: [&str; 13] = [
    "id=\"root\"",
    "id=\"app\"",
    "id=\"__next\"",
    "id=\"__nuxt\"",
    "id=\"svelte\"",
    "id=\"___gatsby\"",
    "ng-version",
    "<app-root",
    "data-reactroot",
    "ng-app",
    "ng-view",
    "id=\"q-app\"",
    "id=\"elm\"",
];

/// Whether a page builds its content with JavaScript, so that little of it is here (Local's rule).
pub fn needs_browser(page: &str, md: &str) -> bool {
    let seen = visible(md.as_bytes());
    // More text than that is a page, or a menu without one when nearly all of it is links.
    if seen >= 12_000 || (seen >= 1500 && link_share(md) <= 60) {
        return false;
    }
    let head = page[..page.floor_char_boundary(200_000)].to_lowercase();
    let mounted = |n: usize| MOUNTS[..n].iter().any(|m| head.contains(m));
    if seen >= 1500 {
        return mounted(8);
    }
    if !head.contains("<script") {
        return false;
    }
    mounted(MOUNTS.len())
        || ASKS_FOR_JS.iter().any(|w| head.contains(w))
        || (page.len() > 20_000 && seen * 100 < page.len())
        || seen < 60
        || (seen < 300 && seen * 100 < page.len() * 3)
}

/// How much of the visible text is link text, in percent.
fn link_share(md: &str) -> usize {
    let b = md.as_bytes();
    let (mut total, mut linked, mut depth, mut pending, mut i) = (0, 0, 0, 0, 0);
    loop {
        let next = memchr::memchr2(b'[', b']', &b[i..]).map_or(b.len(), |n| i + n);
        let n = visible(&b[i..next]);
        total += n;
        if depth > 0 {
            pending += n;
        }
        if next >= b.len() {
            break;
        }
        i = next + 1;
        if b[next] == b'[' {
            depth += 1;
            pending = 0;
            continue;
        }
        if depth == 0 {
            total += 1;
            continue;
        }
        depth -= 1;
        if b.get(i) == Some(&b'(') {
            linked += pending;
            i = memchr::memchr(b')', &b[i..]).map_or(b.len(), |n| i + n + 1);
        }
        pending = 0;
    }
    (linked * 100).checked_div(total).unwrap_or(0)
}

/// The value of attribute `name` in the text of a tag. `low` is the tag in lower case, letter for letter.
fn attr_in<'a>(tag: &'a str, low: &str, name: &str) -> &'a str {
    let Some(at) = low.find(&format!("{name}=")) else { return "" };
    let v = tag[at + name.len() + 1..].trim();
    match v.chars().next() {
        Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or_default(),
        _ => v.split(' ').next().unwrap_or_default(),
    }
}

/// Where a page sends its visitors at once with a meta refresh, if it does (Local's rule: within 5 s).
pub fn refresh_target(page: &str, base: &str) -> Option<String> {
    if page.len() > 100_000 {
        return None;
    }
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(after_comment) = rest.strip_prefix("<!--") {
            let end = after_comment.find("-->")?;
            rest = &after_comment[end + 3..];
            continue;
        }
        let b = rest.as_bytes();
        // Skip raw-text containers where `<meta>` is not an active HTML element.
        let mut skipped = false;
        for raw in ["script", "style", "noscript", "textarea"] {
            let end_name = 1 + raw.len();
            if b.get(1..end_name).is_some_and(|n| n.eq_ignore_ascii_case(raw.as_bytes())) && b.get(end_name).is_none_or(|c| !c.is_ascii_alphanumeric()) {
                let ends = |i: &usize| b[i + 2..].get(..raw.len()).is_some_and(|n| n.eq_ignore_ascii_case(raw.as_bytes()));
                let pos = memchr::memmem::find_iter(b, "</").find(ends)?;
                rest = &rest[pos + 2 + raw.len()..];
                skipped = true;
                break;
            }
        }
        if skipped {
            continue;
        }
        if !b.get(1..5).is_some_and(|n| n.eq_ignore_ascii_case(b"meta")) || b.get(5).is_some_and(|c| c.is_ascii_alphanumeric()) {
            rest = &rest[1..];
            continue;
        }
        let (tag, after) = rest.split_at(rest.find('>').unwrap_or(rest.len()));
        rest = after;
        let low = tag.to_ascii_lowercase();
        if !attr_in(tag, &low, "http-equiv").trim().eq_ignore_ascii_case("refresh") {
            continue;
        }
        let value = decode_entities(attr_in(tag, &low, "content"));
        let wait: f64 = value.split([';', ',']).next()?.trim().parse().ok()?;
        let low_val = value.to_ascii_lowercase();
        let url_pos = low_val.find("url")?;
        let after_url = value[url_pos + 3..].trim_start();
        let to = after_url.strip_prefix('=')?.trim().trim_matches(['"', '\'']).trim();
        if !(0.0..=5.0).contains(&wait) || to.is_empty() {
            return None;
        }
        return resolve(base, to).filter(|next| api::is_web(next) && next.as_str() != base).map(Into::into);
    }
    None
}

const REFRESHES_MAX: usize = 3;
const JS_WARNING: &str =
    "This page builds its content with JavaScript, so this result is probably incomplete. With --browser auto, newscrawler loads such pages in Chrome.";

/// How to go about a scrape. `follow` goes where redirects lead; without it the first one ends the
/// scrape, as `Landing::moved`. `want_links` is for a crawl, whatever the formats. `named` says that
/// the caller's headers are for this site.
#[derive(Clone, Copy)]
pub struct Way {
    pub follow: bool,
    pub want_links: bool,
    pub named: bool,
}

/// Scrapes `url` on this machine.
pub async fn scrape_local(tools: &Tools, url: &str, spec: &Arc<ScrapeSpec>, way: Way) -> Landing {
    let mut away = !way.named;
    let mut pause = 0;
    let mut l = scrape_from(tools, url, spec, way, &mut away, &mut pause).await;
    if let Some(b) = tools.browser.as_ref().filter(|b| wants_browser(b, &l)) {
        l = in_browser(b, l, spec, way, away).await;
    }
    l.pause_ms = pause;
    if let Scraped::Page(p) = &mut l.got {
        p.pause_ms = pause;
    }
    let kept: Vec<&str> = spec.headers.iter().filter(|(n, _)| away && api::is_private_header(n)).map(|(n, _)| n.as_str()).collect();
    if let Scraped::Page(p) = &mut l.got
        && !kept.is_empty()
    {
        p.warnings
            .push(format!("These headers were not sent to this page, because it is on another site than the one you gave them for: {}.", kept.join(", ")));
    }
    l
}

/// Whether a page is to be loaded in the browser. One that refuses this program is not.
fn wants_browser(b: &Browser, l: &Landing) -> bool {
    let Scraped::Page(p) = &l.got else { return false };
    let is_web = matches!(mime_of(&p.content_type).as_str(), "text/html" | "application/xhtml+xml");
    (200..300).contains(&p.status) && !p.blocked && is_web && (p.scripted || b.when() == When::Always)
}

/// The page as the browser has it, or `l` when that is no better.
async fn in_browser(b: &Browser, mut l: Landing, spec: &Arc<ScrapeSpec>, way: Way, away: bool) -> Landing {
    let Scraped::Page(before) = &mut l.got else { return l };
    let (timeout, wait) = (Duration::from_millis(spec.timeout_ms), Duration::from_millis(spec.wait_for_ms));
    let asked = Asked { url: &before.url, headers: &spec.headers, named: !away, timeout, wait };
    let r = match b.load(&asked).await {
        Ok(r) => r,
        Err(why) => {
            before.warnings.push(format!("It could not be loaded in a browser: {why}."));
            return l;
        }
    };
    if !way.follow && api::canonical(&r.url) != api::canonical(&before.url) {
        return Landing::moved(r.url);
    }
    let blank = Page { url: r.url, status: r.status, content_type: before.content_type.clone(), ..Page::default() };
    let (spec, want_links) = (spec.clone(), way.want_links);
    let made = tokio::task::spawn_blocking(move || conversion_of(&spec, want_links).ok().map(|how| scrape_html(r.html, blank, &spec, &how))).await;
    let Ok(Some(mut new)) = made else { return l };
    if let Scraped::Page(p) = &mut new.got {
        p.warnings.retain(|w| w != JS_WARNING);
        p.extra = std::mem::take(&mut before.extra);
    }
    new
}

/// What a response turned out to be.
enum Digest {
    Done(Landing),
    /// The page sends its visitors on to this address.
    Refresh(String),
    Document {
        kind: Kind,
        body: Vec<u8>,
        file: String,
    },
}

async fn scrape_from(tools: &Tools, url: &str, spec: &Arc<ScrapeSpec>, way: Way, away: &mut bool, pause: &mut u64) -> Landing {
    let deadline = Instant::now() + Duration::from_millis(spec.timeout_ms);
    let mut at = url.to_owned();
    let mut refreshes = 0;
    // What is known is of one address, not of where it may lead.
    let known = tools.known.as_ref().filter(|_| !way.follow);
    let own = spec.headers.iter().any(|(n, _)| n.to_ascii_lowercase().starts_with("if-"));
    let mut before = known.filter(|_| !own).and_then(|k| k.page(url, way.want_links));
    let mut headers = before.as_ref().map(|b| b.stamp.headers()).unwrap_or_default();
    headers.extend_from_slice(&spec.headers);
    loop {
        let r = match tools.web.fetch_page(&at, left_until(deadline), way.follow, &headers, away).await {
            Ok(r) => r,
            Err(e) => return Landing::of(Scraped::Failed(fault_of(&e))),
        };
        at.clone_from(&r.url);
        *pause = pause_asked(&r);
        if r.status == 304
            && let (Some(k), Some(b)) = (known, before.take())
        {
            k.same_again();
            return b.landing();
        }
        let stamp = known.and_then(|_| Stamp::of(&r));
        let kept = |l: Landing| {
            // What a browser makes of it may change while the page stays the same.
            if let Some(k) = known.filter(|_| !tools.browser.as_ref().is_some_and(|b| wants_browser(b, &l))) {
                k.keep(url, stamp, way.want_links, &l);
            }
            l
        };
        let to = r.header("location");
        if !way.follow && (300..400).contains(&r.status) && !to.is_empty() {
            return match resolve(&at, &to) {
                Some(next) => Landing::moved(next.into()),
                None => Landing::failed("FETCH_FAILED", "The site redirects to something that is not a URL."),
            };
        }
        let (status, content_type) = (r.status, r.header("content-type"));
        let (for_it, refresh) = (spec.clone(), refreshes < REFRESHES_MAX);
        // Unpacking and converting take a while, so other fetches go on meanwhile.
        let digest = tokio::task::spawn_blocking(move || digest(r, &for_it, way.want_links, refresh)).await;
        match digest {
            Err(_) => return Landing::failed("FETCH_FAILED", "This page could not be converted."),
            Ok(Digest::Done(l)) => return kept(l),
            Ok(Digest::Document { kind, body, file }) => {
                let from = Origin { url: &at, status, content_type: &content_type };
                return kept(Landing::of(scrape_document(&tools.converter, kind, body, from, spec, deadline).await).with_file(&file));
            }
            Ok(Digest::Refresh(next)) => {
                if !way.follow {
                    return Landing::moved(next);
                }
                refreshes += 1;
                *away |= !api::is_same_site(&at, &next);
                at = next;
            }
        }
    }
}

fn digest(mut r: Response, spec: &ScrapeSpec, want_links: bool, refresh: bool) -> Digest {
    let how = match conversion_of(spec, want_links) {
        Ok(how) => how,
        Err(b) => return Digest::Done(Landing::of(Scraped::Failed(selector_fault(&b)))),
    };
    let content_type = r.header("content-type");
    let mime = mime_of(&content_type);
    let Some(body) = plain_body(&mut r) else {
        return Digest::Done(Landing::failed("FETCH_FAILED", undecoded(&r.header("content-encoding"))));
    };
    let blank = Page { url: r.url.clone(), status: r.status, content_type: content_type.clone(), ..Page::default() };
    let file = if spec.wants("rawBase64") { base64::engine::general_purpose::STANDARD.encode(&body) } else { String::new() };
    if !file.is_empty() && spec.formats.len() == 1 {
        return Digest::Done(Landing::page(Page { blocked: looks_blocked(r.status, ""), ..blank }).with_file(&file));
    }
    let kind = kind_of(&body, &mime, &url_extension(&r.url));
    if kind != Kind::Web {
        return Digest::Document { kind, body, file };
    }
    let shape = shape_of(&mime, &body);
    if shape == Shape::Other {
        return Digest::Done(Landing::failed("UNSUPPORTED_CONTENT_TYPE", format!("newscrawler does not parse '{mime}'.")));
    }
    let text = charset::text(body, &content_type);
    if shape == Shape::Text {
        let raw_html = spec.wants("rawHtml").then(|| text.clone());
        let markdown = spec.wants("markdown").then_some(text);
        return Digest::Done(Landing::page(Page { markdown, raw_html, ..blank }).with_file(&file));
    }
    if refresh && let Some(next) = refresh_target(&text, &r.url) {
        return Digest::Refresh(next);
    }
    Digest::Done(scrape_html(text, blank, spec, &how).with_file(&file))
}

/// What `spec` asks to be made of a page.
pub(crate) fn conversion_of(spec: &ScrapeSpec, want_links: bool) -> Result<Conversion, BadSelector> {
    Ok(Conversion {
        main_only: spec.only_main_content,
        links: match (spec.wants("links"), want_links) {
            (true, _) => LinkUse::List,
            (_, true) => LinkUse::Follow,
            _ => LinkUse::None,
        },
        same_page_links: spec.same_page_links,
        html: spec.wants("html"),
        include: read_selectors(&spec.include_tags)?,
        exclude: read_selectors(&spec.exclude_tags)?,
    })
}

pub(crate) fn selector_fault(b: &BadSelector) -> Fault {
    api::bad(format!("Cannot use the selector '{}': {}.", b.selector, b.why))
}

/// Reads a call, and refuses one with selectors that cannot be used before anything is fetched.
pub fn read_call(c: &api::Config, r: &api::Request) -> Call {
    let call = api::read(c, r);
    let spec = match &call {
        Call::Scrape { spec, .. } => Some(spec),
        Call::Job(JobCall::Start { crawl, .. }) => Some(crawl.page_spec()),
        _ => None,
    };
    match spec.map(|s| conversion_of(s, false)) {
        Some(Err(b)) => Call::Reply(api::fault_reply(&selector_fault(&b))),
        _ => call,
    }
}

pub(crate) fn scrape_html(text: String, blank: Page, spec: &ScrapeSpec, how: &Conversion) -> Landing {
    let c = convert(&text, &blank.url, how);
    let status = blank.status;
    let mut p = Page { metadata: c.metadata, ..blank };
    if how.links == LinkUse::List {
        p.links = Some(each_once(c.links.clone()));
    }
    // Of a page that lacks what was asked for, the rest says why.
    let missing = !how.include.is_empty() && c.markdown.is_empty();
    let whole = if missing { page::to_markdown(&text, &p.url, true).markdown } else { String::new() };
    let seen = if missing { &whole } else { &c.markdown };
    if looks_blocked(status, seen) {
        p.blocked = true;
        p.warnings.push(format!("This site did not serve the page to this machine (status {status}), so the content is missing or is a bot check."));
    } else if (200..400).contains(&status) && (how.include.is_empty() || missing) && !c.plain && needs_browser(&text, if c.whole { "" } else { seen }) {
        p.scripted = true;
        p.warnings.push(JS_WARNING.into());
    }
    if missing {
        p.warnings.push("Nothing with text on this page matches 'includeTags'.".into());
    }
    if c.cut {
        p.warnings.push("This page is too large to be converted whole, so its end is missing.".into());
    }
    p.raw_html = spec.wants("rawHtml").then_some(text);
    p.html = how.html.then_some(c.html);
    p.markdown = spec.wants("markdown").then_some(c.markdown);
    Landing { links: c.links, title: c.title, ..Landing::page(p) }
}

/// The document of a page that was scraped, as JSON.
pub fn document_json(url: &str, spec: &ScrapeSpec, got: &Scraped) -> String {
    api::document_of(url, spec, got).unwrap_or_else(|f| api::fault_reply(&f).body)
}

/// Why what the cloud made of a file that has no text here is no better, if it isn't.
fn no_better(json: &str, spec: &ScrapeSpec) -> Option<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Some("Firecrawl cloud's answer is damaged.".into()) };
    let status = v["metadata"]["statusCode"].as_u64().unwrap_or(200);
    if status >= 400 {
        return Some(format!("Firecrawl cloud did not get this file: the site answered it with status {status}."));
    }
    (spec.wants("markdown") && text_at(&v, "markdown").trim().is_empty()).then(|| "Firecrawl cloud found no text in it either.".into())
}

/// Scrapes `url` here, and through Firecrawl cloud when that is on and this machine was refused or
/// could read no page of a scan.
pub async fn scrape_page(tools: &Tools, cloud: &Cloud, url: &str, spec: &Arc<ScrapeSpec>) -> Scraped {
    let mut got = scrape_local(tools, url, spec, Way { follow: true, want_links: false, named: true }).await.got;
    let (retry, scan) = match &got {
        Scraped::Page(p) => (p.blocked || p.unread, p.unread),
        // The cloud may do better with what went wrong here, unless nobody may go there.
        Scraped::Failed(f) => (f.code != "BLOCKED_TARGET" && f.code != "BAD_REQUEST", false),
        Scraped::Document(_) => (false, false),
    };
    let mut refusal = None;
    if retry && !crate::private::is_private_url(tools.web.names(), url).await {
        if cloud.cfg.on {
            match cloud.scrape(url, spec).await {
                Scraped::Failed(f) => {
                    refusal = Some(format!("Firecrawl cloud did not {} it either: {}", if scan { "read" } else { "fetch" }, f.error));
                }
                Scraped::Document(json) => match no_better(&json, spec).filter(|_| scan) {
                    None => return Scraped::Document(json),
                    why => refusal = why,
                },
                page => return page,
            }
        } else if !scan && matches!(got, Scraped::Page(_)) {
            refusal = Some("Firecrawl cloud can fetch pages like this when FIRECRAWL_CLOUD is auto.".into());
        }
    }
    match &mut got {
        Scraped::Page(p) => {
            p.source = "local".into();
            p.warnings.extend(refusal);
        }
        Scraped::Failed(f) => {
            if let Some(why) = refusal {
                f.error = format!("{} {why}", f.error);
            }
        }
        Scraped::Document(_) => {}
    }
    got
}
