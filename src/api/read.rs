//! Requests: which call one is, and what it asks for.

use super::crawl::{BatchSpec, Crawl, CrawlSpec, MapSpec, SitemapUse};
use super::scope::{clip, invalid_url, page_url};
use super::*;
use serde_json::{Map, Value};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct Config {
    /// What the health check calls this program.
    pub engine: String,
    pub version: String,
    pub support: Support,
    /// Random, one for the life of the server: job ids are made from it.
    pub seed: [u8; 32],
    /// How long a job is kept after it ends or was last asked about.
    pub ttl_ms: u64,
    /// Bytes of results to put in one answer about a job. The rest is behind `next`.
    pub page_bytes: usize,
    /// Bytes of results to keep over all jobs. Finished jobs make room, oldest first.
    pub held_bytes: usize,
}

impl Config {
    pub fn new(seed: [u8; 32]) -> Config {
        Config {
            engine: "newscrawler".into(),
            version: String::new(),
            support: Support::default(),
            seed,
            ttl_ms: 3_600_000,
            page_bytes: 10_485_760,
            held_bytes: 1_073_741_824,
        }
    }
}

pub enum Call {
    Reply(Reply),
    /// Scrape it, then answer `scrape_reply`.
    Scrape {
        url: String,
        spec: ScrapeSpec,
    },
    /// Run `crawl`, then answer `map_reply`.
    Map {
        crawl: Box<Crawl>,
        search: String,
        warnings: Vec<String>,
    },
    /// For `Jobs::handle`.
    Job(JobCall),
    /// Not served here. A host with a Cloud may pass it on; otherwise answer `not_served`.
    Forward,
}

pub enum JobCall {
    /// `path` is where its status will be, such as "/v2/crawl".
    Start {
        crawl: Box<Crawl>,
        path: String,
        host: String,
        target: String,
        invalid: Vec<String>,
        warnings: Vec<String>,
    },
    Status {
        id: String,
        path: String,
        host: String,
        skip: usize,
        limit: usize,
    },
    Errors {
        id: String,
        path: String,
    },
    Cancel {
        id: String,
        path: String,
    },
    Active,
}

pub fn bad(error: impl Into<String>) -> Fault {
    Fault::new("BAD_REQUEST", error)
}

/// Routes and reads one request. Pure, so a server needs no lock for it.
pub fn read(c: &Config, r: &Request) -> Call {
    route(c, r).unwrap_or_else(|f| Call::Reply(fault_reply(&f)))
}

type Read<T> = Result<T, Fault>;

fn route(c: &Config, r: &Request) -> Read<Call> {
    let path = if r.path.len() > 1 { r.path.strip_suffix('/').unwrap_or(&r.path) } else { &r.path };
    let must = |want: &str| {
        if r.method == want { Ok(()) } else { Err(wrong_method(path, want)) }
    };
    match path {
        "/health" | "/" => {
            must("GET")?;
            let mut f = Fields::default();
            f.text("status", "ok");
            f.text("engine", &c.engine);
            f.text("version", &c.version);
            return Ok(Call::Reply(Reply::ok(&f)));
        }
        "/v2/scrape" | "/v1/scrape" => {
            must("POST")?;
            let v = body_object(r)?;
            // Alexandria, the Cloud's data providers, shares this route.
            if path == "/v2/scrape" && v.contains_key("alexandria") {
                return Ok(Call::Forward);
            }
            return Ok(Call::Scrape { url: page_url(text_member(&v, "url")?)?, spec: scrape_spec(&v, &c.support, SCRAPE_OWN)? });
        }
        "/v2/map" => {
            must("POST")?;
            return read_map(&body_object(r)?);
        }
        "/v2/crawl" => {
            must("POST")?;
            return read_crawl(c, r, &body_object(r)?);
        }
        "/v2/batch/scrape" => {
            must("POST")?;
            return read_batch(c, r, &body_object(r)?);
        }
        _ => {}
    }
    for base in ["/v2/crawl", "/v2/batch/scrape"] {
        let Some(rest) = path.strip_prefix(base).and_then(|p| p.strip_prefix('/')) else { continue };
        if base == "/v2/crawl" && (rest == "active" || rest == "ongoing") {
            must("GET")?;
            return Ok(Call::Job(JobCall::Active));
        }
        let (id, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let id = id.to_owned();
        if tail == "/errors" {
            must("GET")?;
            return Ok(Call::Job(JobCall::Errors { id, path: base.into() }));
        }
        if !tail.is_empty() || id == "params-preview" {
            return Ok(Call::Forward);
        }
        return match r.method.as_str() {
            "GET" => Ok(Call::Job(JobCall::Status {
                id,
                path: base.into(),
                host: r.host.clone(),
                skip: query_number(&r.query, "skip", 0)?,
                limit: query_number(&r.query, "limit", usize::MAX)?,
            })),
            "DELETE" => Ok(Call::Job(JobCall::Cancel { id, path: base.into() })),
            _ => Err(wrong_method(path, "GET or DELETE")),
        };
    }
    if path.starts_with("/v2/") {
        return Ok(Call::Forward);
    }
    Err(Fault::new("NOT_FOUND", "This server has the Firecrawl v2 API: /v2/scrape, /v2/map, /v2/crawl and /v2/batch/scrape."))
}

fn wrong_method(path: &str, want: &str) -> Fault {
    Fault::new("METHOD_NOT_ALLOWED", format!("{path} takes {want}."))
}

fn query_number(query: &str, name: &str, fallback: usize) -> Read<usize> {
    match query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')) {
        None => Ok(fallback),
        Some(n) => n.parse().map_err(|_| bad(format!("'{name}' must be a number."))),
    }
}

type Object = Map<String, Value>;

fn body_object(r: &Request) -> Read<Object> {
    match serde_json::from_str(&r.body) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err(bad("The body must be a JSON object.")),
        Err(e) => {
            let before: usize = r.body.split_inclusive('\n').take(e.line().saturating_sub(1)).map(str::len).sum();
            let at = (before + e.column().saturating_sub(1)).min(r.body.len());
            Err(bad(format!("The body must be JSON; it goes wrong at byte {at}.")))
        }
    }
}

fn text_member<'a>(v: &'a Object, name: &str) -> Read<&'a str> {
    let m = v.get(name).ok_or_else(|| bad(format!("The '{name}' field is required.")))?;
    m.as_str().ok_or_else(|| bad(format!("The '{name}' field must be text.")))
}

/// A member that is there and not null.
fn member<'a>(v: &'a Object, name: &str) -> Option<&'a Value> {
    v.get(name).filter(|m| !m.is_null())
}

fn flag(v: &Object, name: &str, fallback: bool) -> Read<bool> {
    member(v, name).map_or(Ok(fallback), |m| m.as_bool().ok_or_else(|| bad(format!("'{name}' must be true or false."))))
}

fn number(v: &Object, name: &str, fallback: u64) -> Read<u64> {
    let Some(m) = member(v, name) else { return Ok(fallback) };
    if let Some(n) = m.as_u64() {
        return Ok(n);
    }
    // SDKs in languages without integers send 5000.0.
    let f = m.as_f64().ok_or_else(|| bad(format!("'{name}' must be a number.")))?;
    if f < 0.0 { Err(bad(format!("'{name}' must be a number from 0."))) } else { Ok(f as u64) }
}

fn count(v: &Object, name: &str, fallback: usize) -> Read<usize> {
    Ok(usize::try_from(number(v, name, fallback as u64)?).unwrap_or(usize::MAX))
}

fn texts(v: &Object, name: &str) -> Read<Vec<String>> {
    let Some(m) = member(v, name) else { return Ok(vec![]) };
    let list = m.as_array().and_then(|l| l.iter().map(|x| x.as_str().map(str::to_owned)).collect());
    list.ok_or_else(|| bad(format!("'{name}' must be a list of text.")))
}

fn sitemap_use(v: &Object) -> Read<SitemapUse> {
    match member(v, "sitemap").map(|m| m.as_str().unwrap_or_default()) {
        None | Some("include") => Ok(SitemapUse::Include),
        Some("skip") => Ok(SitemapUse::Skip),
        Some("only") => Ok(SitemapUse::Only),
        _ => Err(bad("'sitemap' must be \"include\", \"skip\" or \"only\".")),
    }
}

/// Members of a scrape request that are not options, or that `scrape_spec` reads itself.
pub(super) const SCRAPE_OWN: &[&str] = &["url", "formats", "onlyMainContent", "timeout", "origin", "integration", "zeroDataRetention"];
const BATCH_OWN: &[&str] =
    &["urls", "formats", "onlyMainContent", "timeout", "origin", "integration", "zeroDataRetention", "maxConcurrency", "ignoreInvalidURLs"];

/// Whether an option asks for nothing but what happens anyway, or can only make a page faster.
fn harmless(name: &str, v: &Value) -> bool {
    match (name, v) {
        (_, Value::Null) => true,
        ("fastMode" | "blockAds" | "maxAge" | "storeInCache", _) => true,
        ("removeBase64Images" | "samePageLinks", _) => v.as_bool().unwrap_or(false),
        ("waitFor" | "minAge", _) => v.as_f64() == Some(0.0),
        ("proxy", _) => matches!(v.as_str(), Some("auto" | "basic")),
        ("timeoutBehavior", _) => matches!(v.as_str(), Some("fail")),
        ("parsers", _) => v.as_array().is_some_and(|l| !l.is_empty() && l.iter().all(Value::is_string)),
        (_, Value::Array(l)) => l.is_empty(),
        (_, Value::Object(o)) => o.is_empty(),
        _ => v.as_bool() == Some(false),
    }
}

/// The options of one page, from a request or from `scrapeOptions`.
pub(super) fn scrape_spec(v: &Object, support: &Support, own: &[&str]) -> Read<ScrapeSpec> {
    let mut s = ScrapeSpec {
        raw: Value::Object(v.clone()).to_string(),
        only_main_content: flag(v, "onlyMainContent", true)?,
        timeout_ms: number(v, "timeout", 30_000)?.min(3_600_000),
        ..ScrapeSpec::default()
    };
    if s.timeout_ms == 0 {
        return Err(bad("'timeout' must be more than 0 milliseconds."));
    }
    read_formats(&mut s, v, support)?;
    let mut ignored = Vec::new();
    for (name, value) in v {
        if own.contains(&name.as_str()) || value.is_null() {
            continue;
        }
        if support.options.contains(name) {
            match name.as_str() {
                "includeTags" => s.include_tags = texts(v, name)?,
                "excludeTags" => s.exclude_tags = texts(v, name)?,
                "samePageLinks" => s.same_page_links = flag(v, name, true)?,
                "waitFor" => s.wait_for_ms = number(v, name, 0)?,
                "headers" => s.headers = read_headers(value)?,
                _ if !harmless(name, value) => s.other.push((name.clone(), value.to_string())),
                _ => {}
            }
            continue;
        }
        if !harmless(name, value) {
            ignored.push(clip(name));
        }
    }
    if !ignored.is_empty() {
        s.warnings.push(ignored_warning(&ignored));
    }
    Ok(s)
}

/// At most 20 names, so that a request cannot make its answer long.
fn ignored_warning(names: &[String]) -> String {
    format!("These options are not supported by this server and were ignored: {}.", listing(names))
}

fn listing(names: &[String]) -> String {
    let shown = names[..names.len().min(20)].join(", ");
    if names.len() > 20 { format!("{shown} and {} more", names.len() - 20) } else { shown }
}

fn read_headers(v: &Value) -> Read<Vec<(String, String)>> {
    let members = v.as_object().ok_or_else(|| bad("'headers' must be an object."))?;
    let read = |(name, value): (&String, &Value)| {
        let value = value.as_str().ok_or_else(|| bad(format!("The header '{}' must be text.", clip(name))))?;
        if !header_name(name) || value.bytes().any(|b| (b < 32 && b != 9) || b == 127) {
            return Err(bad(format!("The header '{}' is not a valid HTTP header.", clip(name))));
        }
        Ok((name.clone(), value.to_owned()))
    };
    members.iter().map(read).collect()
}

/// Whether `s` is a token, as a header's name has to be (RFC 9110).
pub fn header_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn read_formats(s: &mut ScrapeSpec, v: &Object, support: &Support) -> Read<()> {
    let Some(list) = member(v, "formats") else { return Ok(()) };
    let list = list.as_array().ok_or_else(|| bad("'formats' must be a list."))?;
    let mut known: Vec<Format> = Vec::new();
    let mut skipped = Vec::new();
    let mut skipped_seen = HashSet::new();
    for x in list {
        let mut f = match (x.as_str(), x.get("type").and_then(Value::as_str)) {
            (Some(name), _) => Format::named(name),
            (None, Some(name)) => Format { name: name.to_owned(), options: x.to_string() },
            _ => Format::default(),
        };
        match f.name.as_str() {
            "" => return Err(bad("Each entry of 'formats' must be a name or an object with a 'type'.")),
            "raw_html" | "rawhtml" => f.name = "rawHtml".into(),
            "screenshot@fullPage" => f = Format { name: "screenshot".into(), options: "{\"type\":\"screenshot\",\"fullPage\":true}".into() },
            _ => {}
        }
        if !support.formats.contains(&f.name) {
            let n = clip(&f.name);
            if skipped_seen.insert(n.clone()) {
                skipped.push(n);
            }
        } else if !known.iter().any(|k| k.name == f.name) {
            known.push(f);
        }
    }
    if known.is_empty() && skipped.is_empty() {
        return Ok(());
    }
    s.formats = known;
    if !skipped.is_empty() {
        s.warnings.push(format!("These formats are not produced by the local engine and were skipped: {}.", listing(&skipped)));
    }
    Ok(())
}

const CRAWL_OWN: &[&str] = &[
    "url",
    "origin",
    "integration",
    "zeroDataRetention",
    "scrapeOptions",
    "limit",
    "maxDiscoveryDepth",
    "maxDepth",
    "includePaths",
    "excludePaths",
    "regexOnFullURL",
    "crawlEntireDomain",
    "allowSubdomains",
    "allowExternalLinks",
    "sitemap",
    "ignoreRobotsTxt",
    "ignoreQueryParameters",
    "maxConcurrency",
    "delay",
];

const MAP_OWN: &[&str] = &[
    "url",
    "origin",
    "integration",
    "zeroDataRetention",
    "limit",
    "includePaths",
    "excludePaths",
    "regexOnFullURL",
    "sitemap",
    "ignoreQueryParameters",
    "search",
    "includeSubdomains",
];

const LIMIT_MAX: usize = 100_000;

/// A warning about options of a crawl or map that have no effect here.
fn unread(v: &Object, own: &[&str]) -> Vec<String> {
    let ignored: Vec<String> = v.iter().filter(|(n, x)| !own.contains(&n.as_str()) && !harmless(n, x)).map(|(n, _)| clip(n)).collect();
    if ignored.is_empty() { vec![] } else { vec![ignored_warning(&ignored)] }
}

/// Seconds, as Firecrawl's API has it.
fn delay_ms(v: &Object) -> Read<u64> {
    let Some(m) = member(v, "delay") else { return Ok(0) };
    let s = m.as_f64().ok_or_else(|| bad("'delay' must be a number of seconds."))?;
    if !(0.0..=60.0).contains(&s) {
        return Err(bad("'delay' is in seconds, from 0 to 60."));
    }
    Ok((s * 1000.0) as u64)
}

fn read_crawl(c: &Config, r: &Request, v: &Object) -> Read<Call> {
    let url = text_member(v, "url")?;
    let mut page = match member(v, "scrapeOptions") {
        None => ScrapeSpec::default(),
        Some(Value::Object(o)) => scrape_spec(o, &c.support, SCRAPE_OWN)?,
        Some(_) => return Err(bad("'scrapeOptions' must be an object.")),
    };
    let mut warnings = unread(v, CRAWL_OWN);
    warnings.append(&mut page.warnings);
    let spec = CrawlSpec {
        url: url.to_owned(),
        limit: count(v, "limit", 100)?.min(LIMIT_MAX),
        max_depth: count(v, "maxDiscoveryDepth", count(v, "maxDepth", usize::MAX)?)?,
        include_paths: texts(v, "includePaths")?,
        exclude_paths: texts(v, "excludePaths")?,
        patterns_on_url: flag(v, "regexOnFullURL", false)?,
        entire_domain: flag(v, "crawlEntireDomain", false)?,
        subdomains: flag(v, "allowSubdomains", false)?,
        external: flag(v, "allowExternalLinks", false)?,
        sitemap: sitemap_use(v)?,
        ignore_robots: flag(v, "ignoreRobotsTxt", false)?,
        ignore_query: flag(v, "ignoreQueryParameters", false)?,
        concurrency: count(v, "maxConcurrency", 8)?,
        delay_ms: delay_ms(v)?,
        page,
    };
    let mut crawl = Box::new(Crawl::new(spec)?);
    crawl.give_way();
    let target = crawl.start().to_owned();
    Ok(Call::Job(JobCall::Start { crawl, path: "/v2/crawl".into(), host: r.host.clone(), target, invalid: vec![], warnings }))
}

fn read_batch(c: &Config, r: &Request, v: &Object) -> Read<Call> {
    let asked = texts(v, "urls")?;
    if asked.is_empty() {
        return Err(bad("The 'urls' field needs at least one URL."));
    }
    if asked.len() > LIMIT_MAX {
        return Err(bad(format!("A batch takes at most {LIMIT_MAX} URLs.")));
    }
    let mut urls = Vec::new();
    let mut invalid = Vec::new();
    let mut first_bad: Option<&str> = None;
    for u in &asked {
        match page_url(u) {
            Ok(good) => urls.push(good),
            Err(_) => {
                first_bad.get_or_insert(u);
                invalid.push(without_login(u));
            }
        }
    }
    if let Some(bad_url) = first_bad
        && (!flag(v, "ignoreInvalidURLs", true)? || urls.is_empty())
    {
        return Err(invalid_url(bad_url));
    }
    let mut page = scrape_spec(v, &c.support, BATCH_OWN)?;
    let warnings = std::mem::take(&mut page.warnings);
    let target = urls[0].clone();
    let crawl = Box::new(Crawl::batch(BatchSpec { urls, concurrency: count(v, "maxConcurrency", 16)?, page }));
    Ok(Call::Job(JobCall::Start { crawl, path: "/v2/batch/scrape".into(), host: r.host.clone(), target, invalid, warnings }))
}

fn read_map(v: &Object) -> Read<Call> {
    let warnings = unread(v, MAP_OWN);
    let search = if member(v, "search").is_some() { text_member(v, "search")?.to_owned() } else { String::new() };
    let spec = MapSpec {
        url: text_member(v, "url")?.to_owned(),
        limit: count(v, "limit", 5000)?.min(LIMIT_MAX),
        search: search.clone(),
        subdomains: flag(v, "includeSubdomains", true)?,
        sitemap: sitemap_use(v)?,
        ignore_query: flag(v, "ignoreQueryParameters", false)?,
        include_paths: texts(v, "includePaths")?,
        exclude_paths: texts(v, "excludePaths")?,
        patterns_on_url: flag(v, "regexOnFullURL", false)?,
    };
    Ok(Call::Map { crawl: Box::new(Crawl::map(spec)?), search, warnings })
}
