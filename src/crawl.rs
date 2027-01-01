//! `map` and `crawl`: runs an `api::Crawl` with the network, several pages at a time.

use crate::api::{self, Crawl, Fault, Landed, PageFault, Purpose, Robots, ScrapeSpec, Scraped, Step, Task, read_sitemap};
use crate::charset;
use crate::fetch::{HOPS_MAX, body_text, gunzip, is_gzip, left_until, pause_asked, plain_body, resolve};
use crate::folder::{Folder, Shelf, Unsaved};
use crate::net::Response;
use crate::private::is_private_url;
use crate::scrape::{Landing, Tools, Way, document_json, scrape_local};
use crate::text::one_line;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use url::Url;

/// A sitemap, and how long the site asks to be left alone first, in ms. One on another site, such as a
/// CDN, is read only over https and never from a private address, so that a stranger's robots.txt cannot
/// poke at this network.
async fn fetch_sitemap(tools: &Tools, t: &Task) -> (String, u64) {
    let deadline = Instant::now() + Duration::from_millis(t.timeout_ms);
    let nothing = |pause| (String::new(), pause);
    let mut at = t.url.clone();
    for _ in 0..=HOPS_MAX {
        let Ok(u) = Url::parse(&at) else { return nothing(0) };
        let elsewhere = api::site_domain(&api::bare_host(u.host_str().unwrap_or_default())) != t.site;
        if !api::is_web(&u) || (elsewhere && (u.scheme() != "https" || is_private_url(tools.web.names(), &at).await)) {
            return nothing(0);
        }
        let Ok(r) = tools.web.get(&at, left_until(deadline)).await else { return nothing(0) };
        if r.is_ok() {
            return (sitemap_text(r), 0);
        }
        let pause = pause_asked(&r);
        if !(300..400).contains(&r.status) {
            return nothing(pause);
        }
        match resolve(&at, &r.header("location")) {
            Some(next) => at = next.into(),
            None => return nothing(pause),
        }
    }
    nothing(0)
}

/// Many sites keep theirs as a .gz file.
fn sitemap_text(mut r: Response) -> String {
    let content_type = r.header("content-type");
    let body = plain_body(&mut r).unwrap_or_default();
    let body = if is_gzip(&body) { gunzip(&body).unwrap_or_default() } else { body };
    charset::text(body, &content_type)
}

/// Scrapes a page. When the site has none at an address that ends in a slash, the same without it
/// may be one.
async fn scrape_stop(tools: &Tools, t: &Task, spec: &Arc<ScrapeSpec>) -> Landing {
    let way = Way { follow: t.follow, want_links: t.want_links, named: t.named };
    let l = scrape_local(tools, &t.url, spec, way).await;
    let status = |l: &Landing| if let Scraped::Page(p) = &l.got { p.status } else { 0 };
    let bare = api::canonical(&t.url);
    if status(&l) != 404 || bare == t.url || t.url.contains('#') {
        return l;
    }
    let other = scrape_local(tools, &bare, spec, way).await;
    if (1..400).contains(&status(&other)) || other.pause_ms > 0 { other } else { l }
}

/// What a task brought.
pub struct Brought {
    pub landed: Landed,
    pub page: Option<Landing>,
    /// How long the site asks to be left alone, in ms, for `Crawl::put_off`.
    pub pause_ms: u64,
}

/// Fetches what one task of a crawl, a batch or a map asks for. With `strict`, a page that is not
/// there is an error; otherwise it is what the site answered. To a crawl, "too many requests" is never a
/// page: it asks again, unless it is a batch, whose addresses are on many sites.
pub async fn run_task(tools: &Tools, t: &Task, spec: &Arc<ScrapeSpec>, strict: bool) -> Brought {
    let only = |landed, pause_ms| Brought { landed, page: None, pause_ms };
    match t.purpose {
        Purpose::Robots => {
            let Ok(mut r) = tools.web.fetch(&t.url, Duration::from_millis(t.timeout_ms)).await else {
                return only(Landed::Robots(Robots::default()), 0);
            };
            let robots = if r.is_ok() { api::parse_robots(&body_text(&mut r).unwrap_or_default()) } else { Robots::default() };
            only(Landed::Robots(robots), pause_asked(&r))
        }
        Purpose::Sitemap => {
            let (text, pause) = fetch_sitemap(tools, t).await;
            only(Landed::Sitemap(read_sitemap(&text)), pause)
        }
        Purpose::Page => {
            let mut l = scrape_stop(tools, t, spec).await;
            if let Some(to) = l.moved {
                return only(Landed::Moved { to }, 0);
            }
            let of_one_site = !t.follow;
            let url = match &l.got {
                Scraped::Page(p) if (strict && p.status >= 400) || (of_one_site && p.status == 429) => {
                    return only(Landed::Failed(Fault::new("HTTP_ERROR", format!("HTTP {}", p.status))), l.pause_ms);
                }
                Scraped::Failed(f) => return only(Landed::Failed(f.clone()), l.pause_ms),
                Scraped::Page(p) => p.url.clone(),
                Scraped::Document(_) => t.url.clone(),
            };
            let links = std::mem::take(&mut l.links);
            Brought { landed: Landed::Page { url, links }, pause_ms: l.pause_ms, page: Some(l) }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CrawlPage {
    pub url: String,
    pub title: String,
    /// The API's document, unless only the markdown was asked for.
    pub json: String,
    pub markdown: String,
    pub order: usize,
}

#[derive(Debug, Default)]
pub struct CrawlOutcome {
    pub pages: Vec<CrawlPage>,
    pub errors: Vec<PageFault>,
    pub robots_blocked: Vec<String>,
    /// Why its pages could not be saved, which ended it.
    pub unsaved: Option<String>,
}

fn page_made(t: &Task, spec: &ScrapeSpec, l: Landing, as_json: bool) -> CrawlPage {
    let mut out = CrawlPage { url: t.url.clone(), title: l.title, order: t.index, ..CrawlPage::default() };
    if as_json {
        out.json = document_json(&t.url, spec, &l.got);
    } else if let Scraped::Page(p) = l.got {
        out.url = p.url;
        out.markdown = p.markdown.unwrap_or_default();
    }
    out
}

/// A crawl at work, and what it brought so far.
pub struct Run {
    pub crawl: Crawl,
    pages: Vec<CrawlPage>,
    /// The folder that its pages go to when they come. Without one they stay here.
    shelf: Option<Shelf>,
    unsaved: Option<String>,
}

impl Run {
    pub fn new(crawl: Crawl, shelf: Option<Shelf>) -> Run {
        Run { crawl, pages: vec![], shelf, unsaved: None }
    }

    /// Tells the crawl what a task brought, and keeps the page. `put` is how `Folder::put` went.
    pub fn bring_in(&mut self, t: &Task, landed: Landed, page: Option<CrawlPage>, put: Result<(), Unsaved>, now_ms: u64) {
        let followed = put.and_then(|()| {
            let counts = self.crawl.landed(t, landed, now_ms);
            let (kept, dropped) = if counts { (page, None) } else { (None, page) };
            match &mut self.shelf {
                Some(s) => {
                    if let Some(p) = dropped {
                        s.at.forget(p.order);
                    }
                    s.follow(&mut self.crawl, kept)
                }
                None => {
                    self.pages.extend(kept);
                    Ok(())
                }
            }
        });
        if let Err(Unsaved(why)) = followed {
            // The crawl ends here: what it would fetch now has no place to go.
            self.unsaved.get_or_insert(why);
            self.crawl.stop();
        }
    }

    /// What the crawl brought, once nothing works on it any more.
    pub fn close(mut self) -> CrawlOutcome {
        if let (Some(s), None) = (&mut self.shelf, &self.unsaved) {
            match s.finish(&mut self.crawl) {
                Ok(pages) => self.pages = pages,
                Err(Unsaved(why)) => self.unsaved = Some(why),
            }
        }
        self.pages.sort_by_key(|p| p.order);
        CrawlOutcome { pages: self.pages, errors: self.crawl.errors, robots_blocked: self.crawl.blocked, unsaved: self.unsaved }
    }
}

/// What one task of a crawl ends with.
struct Finished {
    task: Task,
    landed: Landed,
    page: Option<CrawlPage>,
    put: Result<(), Unsaved>,
    pause_ms: u64,
}

async fn work(tools: Tools, task: Task, spec: Arc<ScrapeSpec>, strict: bool, as_json: bool, at: Option<Arc<Folder>>) -> Finished {
    let Brought { landed, page, pause_ms } = run_task(&tools, &task, &spec, strict).await;
    let page = page.map(|l| page_made(&task, &spec, l, as_json));
    let put = match (&at, &page) {
        // A page that the site wants to be asked for again is not kept yet.
        (Some(at), Some(p)) if pause_ms == 0 => at.put(p),
        _ => Ok(()),
    };
    Finished { task, landed, page, put, pause_ms }
}

fn say_lines(c: &mut Crawl) {
    for line in std::mem::take(&mut c.told) {
        eprintln!("{}", one_line(&line));
    }
}

/// Runs a crawl or a batch to its end. Pages come back in the order they were queued. With a `shelf`
/// they go to its folder when they come.
pub async fn run_crawl(tools: &Tools, crawl: Crawl, strict: bool, as_json: bool, shelf: Option<Shelf>) -> CrawlOutcome {
    let spec = Arc::new(crawl.page_spec().clone());
    let at = shelf.as_ref().map(|s| s.at.clone());
    let mut run = Run::new(crawl, shelf);
    let mut tasks: JoinSet<Finished> = JoinSet::new();
    let started = Instant::now();
    let now = || started.elapsed().as_millis() as u64;
    let mut told_slow = false;
    loop {
        let wait = loop {
            let step = run.crawl.next(now());
            say_lines(&mut run.crawl);
            let slow = run.crawl.site_delay_ms();
            if slow > 0 && !told_slow {
                told_slow = true;
                eprintln!(
                    "This site's robots.txt asks for {} s between pages, so they are fetched one at a time. --delay SECONDS sets another pace.",
                    slow as f64 / 1000.0
                );
            }
            match step {
                Step::Fetch(t) => _ = tasks.spawn(work(tools.clone(), t, spec.clone(), strict, as_json, at.clone())),
                Step::Wait { ms } => break Some(Duration::from_millis(ms)),
                Step::Busy => break None,
                Step::Done => {
                    tasks.abort_all();
                    while let Some(done) = tasks.join_next().await {
                        if let (Ok(Finished { page: Some(p), .. }), Some(at)) = (done, &at) {
                            at.forget(p.order);
                        }
                    }
                    return run.close();
                }
            }
        };
        tokio::select! {
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                let f = done.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
                let later = if f.pause_ms > 0 { run.crawl.put_off(&f.task, f.pause_ms, now()) } else { run.crawl.once_more(&f.task, &f.landed, now()) };
                if later {
                    continue;
                }
                let put = match (&at, &f.page) {
                    (Some(at), Some(p)) if f.pause_ms > 0 => at.put(p),
                    _ => f.put,
                };
                run.bring_in(&f.task, f.landed, f.page, put, now());
            }
            () = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
            else => return run.close(),
        }
    }
}

/// Runs a map. Adds to `warnings` why its page could not be read.
pub async fn run_map(tools: &Tools, mut crawl: Crawl, search: &str, warnings: &mut Vec<String>, aloud: bool) -> Vec<String> {
    let spec = Arc::new(ScrapeSpec::default());
    let started = Instant::now();
    let now = || started.elapsed().as_millis() as u64;
    let say = |c: &mut Crawl| if aloud { say_lines(c) } else { c.told.clear() };
    let mut tasks: JoinSet<(Task, Brought)> = JoinSet::new();
    loop {
        let wait = match crawl.next(now()) {
            Step::Fetch(t) => {
                let (tools, spec) = (tools.clone(), spec.clone());
                tasks.spawn(async move {
                    let b = run_task(&tools, &t, &spec, true).await;
                    (t, b)
                });
                continue;
            }
            Step::Wait { ms } => Some(Duration::from_millis(ms)),
            Step::Busy => None,
            Step::Done => break,
        };
        tokio::select! {
            Some(done) = tasks.join_next(), if !tasks.is_empty() => {
                let (t, b) = done.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
                if b.pause_ms == 0 || !crawl.put_off(&t, b.pause_ms, now()) {
                    crawl.landed(&t, b.landed, now());
                }
                say(&mut crawl);
            }
            () = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
            else => break,
        }
    }
    warnings.extend(crawl.errors.iter().map(|e| format!("{} could not be read, so its links are missing: {}", e.url, e.error)));
    let links = crawl.links(search);
    warnings.append(&mut crawl.told);
    links
}

/// Local's file name: a 4-digit number, from 1, and the URL with unsafe characters as underscores.
pub fn file_name_for(url: &str, number: usize) -> String {
    format!("{number:04}-{}.md", slug_of(url))
}

/// At most 120 letters, digits, hyphens, dots and underscores.
pub fn slug_of(url: &str) -> String {
    let s = url.strip_prefix("https://").or(url.strip_prefix("http://")).unwrap_or(url);
    let slug: String = s.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'.' { b as char } else { '_' }).collect();
    let slug = slug.trim_matches('_');
    slug[..slug.len().min(120)].to_owned()
}
