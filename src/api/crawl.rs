//! One crawl, batch or map as a state machine: results go in, the next things to fetch come out.
//! The host decides how to fetch and how many run at once, up to the job's own limit.

use super::pace::{PACE_MOST, PACE_START, Pace, Strain};
use super::robots::{Robots, robots_allowed};
use super::scope::*;
use super::sites::{LEFT_ALONE, Sites, Turn};
use super::{Fault, ScrapeSpec, bad};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SitemapUse {
    #[default]
    Include,
    Skip,
    Only,
}

#[derive(Clone, Debug)]
pub struct CrawlSpec {
    pub url: String,
    pub limit: usize,
    /// Links followed from the start page.
    pub max_depth: usize,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    /// Match the patterns against the whole URL and not only its path.
    pub patterns_on_url: bool,
    pub entire_domain: bool,
    pub subdomains: bool,
    pub external: bool,
    pub sitemap: SitemapUse,
    pub ignore_robots: bool,
    /// Pages that differ only in their query count as one.
    pub ignore_query: bool,
    pub concurrency: usize,
    /// Between pages, instead of the site's own Crawl-delay. 0 keeps to that.
    pub delay_ms: u64,
    pub page: ScrapeSpec,
}

impl Default for CrawlSpec {
    fn default() -> Self {
        CrawlSpec {
            url: String::new(),
            limit: 100,
            max_depth: usize::MAX,
            include_paths: vec![],
            exclude_paths: vec![],
            patterns_on_url: false,
            entire_domain: false,
            subdomains: false,
            external: false,
            sitemap: SitemapUse::Include,
            ignore_robots: false,
            ignore_query: false,
            concurrency: 8,
            delay_ms: 0,
            page: ScrapeSpec::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BatchSpec {
    pub urls: Vec<String>,
    pub concurrency: usize,
    pub page: ScrapeSpec,
}

impl Default for BatchSpec {
    fn default() -> Self {
        BatchSpec { urls: vec![], concurrency: 16, page: ScrapeSpec::default() }
    }
}

#[derive(Clone, Debug)]
pub struct MapSpec {
    pub url: String,
    pub limit: usize,
    /// Links without this in them do not use up the limit. `Crawl::links` leaves them out.
    pub search: String,
    pub subdomains: bool,
    pub sitemap: SitemapUse,
    pub ignore_query: bool,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub patterns_on_url: bool,
}

impl Default for MapSpec {
    fn default() -> Self {
        MapSpec {
            url: String::new(),
            limit: 5000,
            search: String::new(),
            subdomains: true,
            sitemap: SitemapUse::Include,
            ignore_query: false,
            include_paths: vec![],
            exclude_paths: vec![],
            patterns_on_url: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Robots,
    Sitemap,
    Page,
}

/// One thing to fetch.
#[derive(Clone, Debug)]
pub struct Task {
    pub url: String,
    pub purpose: Purpose,
    pub timeout_ms: u64,
    /// Whether to follow redirects. If not, answer `Landed::Moved`.
    pub follow: bool,
    /// Whether the links of the page are of use.
    pub want_links: bool,
    /// The site this job is about, as `site_domain` gives it. A sitemap elsewhere may be read only
    /// over https and never from a private address.
    pub site: String,
    /// Its place in the order pages were found, or in which sitemaps were asked for.
    pub index: usize,
    /// Whether the caller named this site. If not, `is_private_header` says which of the caller's
    /// headers must stay away from it.
    pub named: bool,
}

#[derive(Clone, Debug)]
pub enum Step {
    Fetch(Task),
    /// A crawl delay, or a pause the site asked for: ask again in `ms`.
    Wait {
        ms: u64,
    },
    /// Everything there is to do is being done: ask again after the next `landed`.
    Busy,
    Done,
}

/// What came of a task. For a robots.txt or a sitemap that is not there, use an empty one.
#[derive(Clone, Debug)]
pub enum Landed {
    Robots(Robots),
    Sitemap(Sitemap),
    /// `url` is where the page was in the end.
    Page {
        url: String,
        links: Vec<String>,
    },
    Moved {
        to: String,
    },
    Failed(Fault),
}

#[derive(Clone, Debug, Default)]
pub struct Sitemap {
    pub urls: Vec<String>,
    /// The URLs are of more sitemaps.
    pub is_index: bool,
}

#[derive(Clone, Debug)]
pub struct PageFault {
    pub url: String,
    pub code: String,
    pub error: String,
    pub at_ms: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Crawl,
    Batch,
    Map,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Robots,
    Sitemaps,
    Pages,
    Done,
}

/// What a crawl has to know to go on another time. `Crawl::recall` takes these back in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The next page that was found. Its place in that order is its index.
    Found { url: String, depth: usize, hops: usize },
    /// The page with this index came. The host says so, with what it knows about the page.
    Kept { index: usize },
    /// It came, but the host has lost it since.
    Lost { index: usize },
    /// It led to another address, which was found as well or known already.
    Moved { index: usize },
    /// A link that robots.txt keeps the crawl from.
    Blocked { url: String, depth: usize },
}

/// Whether a page is still to come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fate {
    Open,
    Kept,
    Gone,
}

/// A URL that was accepted, and how many links deep it was found.
#[derive(Clone, Debug)]
struct Stop {
    url: String,
    depth: usize,
    /// Redirects in a row that led here.
    hops: usize,
    /// How often the site put it off, and whether it did so for longer than this job waits.
    put_off: usize,
    refused: bool,
    /// Only while notes are taken.
    fate: Fate,
}

impl Stop {
    fn at(url: String, depth: usize, hops: usize) -> Stop {
        Stop { url, depth, hops, put_off: 0, refused: false, fate: Fate::Open }
    }
}

/// The sets hash with a random key, so that a site cannot make its links collide.
#[derive(Debug)]
pub struct Crawl {
    kind: Kind,
    spec: CrawlSpec,
    /// Finds out how many pages to fetch at once, unless the caller says it.
    pace: Option<Pace>,
    /// Whether its width was asked for, and not found out.
    fixed: bool,
    /// Only for a batch: the sites its pages are on, and which page is next.
    sites: Option<Sites>,
    scope: Scope,
    robots: Robots,
    /// Per-origin robots.txt cache for subdomains and external hosts when robots.txt is obeyed.
    other_robots: HashMap<String, Robots>,
    /// Origins whose `/robots.txt` still needs to be fetched before their queued URLs are evaluated.
    need_robots: VecDeque<String>,
    /// Queued `(url, depth, hops)` waiting on their origin's `/robots.txt`.
    pending_robots: HashMap<String, Vec<(String, usize, usize)>>,
    stage: Stage,
    sitemaps: Vec<String>,
    sitemap_at: usize,
    sitemaps_read: HashSet<String>,
    /// Sitemaps are fetched side by side, but read in the order they were asked for, so that a crawl finds
    /// its pages in the same order every time. How many were asked for, how many of them were read, how
    /// many are on their way, and those that came before their turn.
    maps_sent: usize,
    maps_in: usize,
    maps_out: usize,
    maps_early: BTreeMap<usize, Sitemap>,
    /// How many of those that were read list pages and not sitemaps.
    leaves: usize,
    /// Page URLs from the sitemaps. With a search or patterns, only those that they keep.
    listed: Vec<String>,
    listed_cap: usize,
    /// How many the sitemaps had in all, and when the search among them ends.
    seen: usize,
    search_until_ms: u64,
    needle: String,
    /// Whether that search ended before the last sitemap.
    cut_short: bool,
    stops: Vec<Stop>,
    sent: usize,
    active: usize,
    kept: usize,
    /// Links as written, so that one repeated on every page is parsed once.
    raw: HashSet<String>,
    /// Links in their canonical form.
    visited: HashSet<String>,
    next_at_ms: u64,
    /// What the site put off: pages by their index, and sitemaps.
    again: VecDeque<usize>,
    /// Pages that gave no answer, and how many were asked for before each, for another try.
    later: VecDeque<(usize, usize)>,
    sitemap_again: VecDeque<(usize, String)>,
    /// Until when nothing is fetched, how long that was for in all, and how many answers in a row
    /// asked for more than there is.
    paused_until_ms: u64,
    paused_ms: u64,
    refusals: usize,
    /// Set once `give_up` triggers so concurrently in-flight pages cannot revive the crawl.
    gave_up: bool,
    /// What a person who waits for this job should hear. The host takes the lines out.
    pub told: Vec<String>,
    /// A map's links, in the order found.
    candidates: Vec<String>,
    pub errors: Vec<PageFault>,
    /// What robots.txt kept the crawl from.
    pub blocked: Vec<String>,
    /// Whether `notes` are taken. The host takes them out.
    noting: bool,
    pub notes: Vec<Note>,
    /// Links that robots.txt forbade in an earlier run, to ask about again.
    held: Vec<(String, usize)>,
    /// How many pages, from the first, are settled, and which ones will not come, in order.
    front: usize,
    gone: Vec<usize>,
}

const HOPS_MAX: usize = 10;
const OTHER_ROBOTS_MAX: usize = 1000;
const SITEMAPS_MAX: usize = 50;
/// The most sitemaps to fetch at once.
const SITEMAPS_WIDTH: usize = 4;
const SITEMAPS_QUEUED: usize = 1000;
/// How long sitemaps are read for the sake of a search or a pattern alone.
const SEARCH_MS: u64 = 10_000;
/// The most addresses that one sitemap may hold, by their protocol. A search looks at no more of one.
const SITEMAP_URLS: usize = 50_000;
/// The most that all pauses for Retry-After may come to.
const PAUSES_MS: u64 = 30_000;
pub(super) const PAUSES_AT_OWN_PACE_MS: u64 = 300_000;
/// Each page that comes then allows so much more: a site that gives its pages in portions is worth the wait.
pub(super) const PAUSE_EARNED_MS: u64 = 5000;
/// How often one page may be put off.
pub(super) const PUT_OFF_MAX: usize = 5;
/// After so many answers in a row that ask for a longer pause, the site is left alone.
pub(super) const REFUSALS_MAX: usize = 3;
const ROBOTS_TIMEOUT_MS: u64 = 10_000;
const SITEMAP_TIMEOUT_MS: u64 = 15_000;

fn origin_of(url: &str) -> String {
    Url::parse(url).map(|p| p.origin().ascii_serialization()).unwrap_or_default()
}

fn allows_with(robots: &Robots, url: &str, k: &str) -> bool {
    robots_allowed(robots, &robots_target(url)) && robots_allowed(robots, &robots_target(k))
}

/// `url`, and the scope of a job that starts there.
fn start_at(url: &str) -> Result<(String, Scope), Fault> {
    let url = page_url(url)?;
    let p = Url::parse(&url).map_err(|_| bad("Invalid URL."))?;
    let host = bare_host(p.host_str().unwrap_or_default());
    let scope = Scope { domain: site_domain(&host), host, path: p.path().to_owned(), prefix: scope_prefix(p.path()), ..Scope::default() };
    Ok((url, scope))
}

impl Crawl {
    fn machine(kind: Kind, spec: CrawlSpec, scope: Scope, stage: Stage, listed_cap: usize) -> Crawl {
        Crawl {
            kind,
            spec,
            pace: None,
            fixed: false,
            sites: None,
            scope,
            robots: Robots::default(),
            other_robots: HashMap::new(),
            need_robots: VecDeque::new(),
            pending_robots: HashMap::new(),
            stage,
            sitemaps: vec![],
            sitemap_at: 0,
            sitemaps_read: HashSet::new(),
            maps_sent: 0,
            maps_in: 0,
            maps_out: 0,
            maps_early: BTreeMap::new(),
            leaves: 0,
            listed: vec![],
            listed_cap,
            seen: 0,
            search_until_ms: 0,
            needle: String::new(),
            cut_short: false,
            stops: vec![],
            sent: 0,
            active: 0,
            kept: 0,
            raw: HashSet::new(),
            visited: HashSet::new(),
            next_at_ms: 0,
            again: VecDeque::new(),
            later: VecDeque::new(),
            sitemap_again: VecDeque::new(),
            paused_until_ms: 0,
            paused_ms: 0,
            refusals: 0,
            gave_up: false,
            told: vec![],
            candidates: vec![],
            errors: vec![],
            blocked: vec![],
            noting: false,
            notes: vec![],
            held: vec![],
            front: 0,
            gone: vec![],
        }
    }

    pub fn new(mut spec: CrawlSpec) -> Result<Crawl, Fault> {
        let (url, scope) = start_at(&spec.url)?;
        let scope = Scope {
            entire_domain: spec.entire_domain,
            subdomains: spec.subdomains,
            external: spec.external,
            full_url: spec.patterns_on_url,
            includes: patterns(&spec.include_paths)?,
            excludes: patterns(&spec.exclude_paths)?,
            ..scope
        };
        spec.url = url;
        spec.limit = spec.limit.max(1);
        spec.concurrency = spec.concurrency.clamp(1, 64);
        let cap = spec.limit.saturating_mul(4);
        let ignore_robots = spec.ignore_robots;
        let mut c = Crawl::machine(Kind::Crawl, spec, scope, Stage::Robots, cap);
        if ignore_robots {
            c.start_sitemaps();
        }
        Ok(c)
    }

    /// Pages that are known beforehand. A URL given twice is fetched twice, as the caller asked.
    pub fn batch(b: BatchSpec) -> Crawl {
        let spec = CrawlSpec { limit: b.urls.len(), concurrency: b.concurrency.clamp(1, 128), page: b.page, ..CrawlSpec::default() };
        let mut c = Crawl::machine(Kind::Batch, spec, Scope::default(), Stage::Pages, 0);
        let mut sites = Sites::new(c.spec.concurrency);
        b.urls.iter().enumerate().for_each(|(i, u)| sites.add(i, u, 0));
        c.sites = Some(sites);
        c.stops = b.urls.into_iter().map(|u| Stop::at(u, 0, 0)).collect();
        c.sent = c.stops.len();
        c
    }

    /// The URLs of a site, from its sitemaps and its start page. Read them with `Crawl::links`.
    pub fn map(m: MapSpec) -> Result<Crawl, Fault> {
        let (url, scope) = start_at(&m.url)?;
        let scope = Scope {
            entire_domain: true,
            subdomains: m.subdomains,
            full_url: m.patterns_on_url,
            includes: patterns(&m.include_paths)?,
            excludes: patterns(&m.exclude_paths)?,
            ..scope
        };
        let limit = m.limit.clamp(1, 100_000_000);
        let spec = CrawlSpec { url, limit, sitemap: m.sitemap, ignore_query: m.ignore_query, concurrency: SITEMAPS_WIDTH, ..CrawlSpec::default() };
        let mut c = Crawl::machine(Kind::Map, spec, scope, Stage::Robots, limit * 2);
        c.needle = m.search.to_lowercase();
        Ok(c)
    }

    /// Takes notes from here on. Call it before the first `next`.
    pub fn take_notes(&mut self) {
        self.noting = true;
    }

    fn note(&mut self, n: Note) {
        if self.noting {
            self.notes.push(n);
        }
    }

    /// Takes back a note of an earlier run of the same crawl, after `take_notes` and before the first
    /// `next`. Answers whether it can be one: a page of another site can't. What was found and didn't come
    /// is asked for again, and so are robots.txt and the sitemaps. `counts` doesn't know such a crawl.
    pub fn recall(&mut self, n: &Note) -> bool {
        if !self.noting {
            return false;
        }
        match n {
            Note::Found { url, depth, hops } => {
                if without_login(url) != *url {
                    return false;
                }
                let k = canonical(url);
                if k.is_empty() || *hops > HOPS_MAX {
                    return false;
                }
                let key = self.visit_key(&k);
                let is_start = self.stops.is_empty() && key == self.visit_key(&canonical(&self.spec.url));
                if !is_start && !self.scope.allows(url) {
                    return false;
                }
                // A page that redirected to its own address is the only one found twice.
                if !self.visited.insert(key) && (*hops == 0 || !self.visited.insert(format!("redirect {url}"))) {
                    return false;
                }
                self.stops.push(Stop::at(url.clone(), *depth, *hops));
            }
            Note::Kept { index } => {
                if !self.is_open(*index) {
                    return false;
                }
                self.stops[*index].fate = Fate::Kept;
                self.kept += 1;
            }
            Note::Lost { index } => {
                let Some(s) = self.stops.get_mut(*index).filter(|s| s.fate == Fate::Kept) else { return false };
                s.fate = Fate::Open;
                self.kept -= 1;
            }
            Note::Moved { index } => {
                if !self.is_open(*index) {
                    return false;
                }
                self.lose(*index);
            }
            Note::Blocked { url, depth } => {
                if without_login(url) != *url || canonical(url).is_empty() || !self.scope.allows(url) {
                    return false;
                }
                self.held.push((url.clone(), *depth));
            }
        }
        true
    }

    fn is_open(&self, index: usize) -> bool {
        self.stops.get(index).is_some_and(|s| s.fate == Fate::Open)
    }

    /// The page with this index will not come.
    fn lose(&mut self, index: usize) {
        if self.noting {
            self.stops[index].fate = Fate::Gone;
            self.gone.insert(self.gone_before(index), index);
        }
    }

    fn gone_before(&self, index: usize) -> usize {
        self.gone.partition_point(|&g| g < index)
    }

    /// How many pages were found.
    pub fn found(&self) -> usize {
        self.stops.len()
    }

    /// How many of them, from the first, have come or will not come. Needs notes, as `place` does.
    pub fn settled(&mut self) -> usize {
        while self.stops.get(self.front).is_some_and(|s| s.fate != Fate::Open) {
            self.front += 1;
        }
        self.front
    }

    /// How many pages come before the one with this index, if all come that still may. It is certain once
    /// `settled` has passed the index.
    pub fn place(&self, index: usize) -> usize {
        index - self.gone_before(index)
    }

    /// The most pages to fetch at once.
    pub fn width(&self) -> usize {
        if self.delay_ms() > 0 { 1 } else { self.pace.as_ref().map_or(self.spec.concurrency, Pace::width) }
    }

    /// Finds out from here on how many pages to fetch at once, by how the site takes it. The host asks
    /// `once_more` about each page that comes.
    pub fn find_pace(&mut self) {
        self.pace = Some(Pace::default());
        self.fixed = false;
    }

    /// Keeps to the number of pages at once that was asked for, unless the site says that there are too many
    /// requests. The host asks `once_more` here too.
    pub fn give_way(&mut self) {
        self.pace = Some(Pace::up_to(self.spec.concurrency));
        self.fixed = true;
    }

    /// Whether a page is fetched again, because it may have failed only for too many at once. If so, there
    /// is no need for `landed`. It is never so without a pace, but for a batch, whose sites have one each.
    pub fn once_more(&mut self, task: &Task, got: &Landed, now_ms: u64) -> bool {
        if self.sites.is_some() {
            return matches!(got, Landed::Failed(f) if f.code == "HTTP_ERROR" && f.error == "HTTP 429") && self.site_refused(task, 0, now_ms);
        }
        let was = (self.width(), self.a_minute());
        let (Some(pace), Landed::Failed(f), Purpose::Page) = (&mut self.pace, got, task.purpose) else { return false };
        let how = match (f.code.as_str(), f.error.as_str()) {
            ("HTTP_ERROR", "HTTP 429") => Strain::TooMany,
            ("HTTP_ERROR", "HTTP 502" | "HTTP 503" | "HTTP 504") | ("SCRAPE_TIMEOUT" | "FETCH_FAILED", _) => Strain::Failing,
            _ => return false,
        };
        let worth = pace.strained(task.index, how, now_ms);
        let wait = pace.wait_ms();
        self.tell_pace(was);
        let Some(stop) = self.stops.get_mut(task.index) else { return false };
        if !worth || self.stage == Stage::Done || self.gave_up || self.active == 0 {
            return false;
        }
        if how == Strain::TooMany {
            let Some(wait) = wait else {
                stop.refused = true;
                self.refusals += 1;
                return false;
            };
            return self.hold(task, wait, now_ms, false);
        }
        self.active -= 1;
        self.later.push_back((task.index, self.sent));
        true
    }

    /// The site of a page of a batch says that there are too many requests. Answers whether the page is
    /// fetched again.
    fn site_refused(&mut self, task: &Task, wait_ms: u64, now_ms: u64) -> bool {
        let Some(sites) = self.sites.as_mut().filter(|_| self.stage != Stage::Done && self.active > 0) else { return false };
        let r = sites.refused(task.index, wait_ms, now_ms);
        self.told.extend(r.told);
        for i in r.left {
            self.miss(i, Fault::new("HTTP_ERROR", LEFT_ALONE), now_ms);
        }
        if r.again {
            self.active -= 1;
        }
        r.again
    }

    /// Takes back pages that failed, when they no longer meet the same crowd: when the width went down
    /// since, others have had their turn, or there are no others.
    fn take_back(&mut self) {
        let Some(pace) = &self.pace else { return };
        let none_left = self.again.is_empty() && self.sent == self.stops.len() && self.active < PACE_START;
        while let Some(&(index, sent)) = self.later.front() {
            if !none_left && pace.width() > PACE_START && self.sent < sent + 2 * PACE_MOST {
                return;
            }
            self.later.pop_front();
            self.again.push_back(index);
        }
    }

    fn a_minute(&self) -> Option<u64> {
        self.pace.as_ref().and_then(Pace::a_minute)
    }

    /// Tells when there are fewer at once or in a minute than there `was`.
    fn tell_pace(&mut self, was: (usize, Option<u64>)) {
        match (was.1, self.a_minute()) {
            (None, Some(n)) => self.told.push(format!("The site seems to allow about {n} pages a minute, so it is asked for no more.")),
            (Some(was), Some(n)) if n < was => self.told.push(format!("The site allows fewer, so it is asked for {n} pages a minute.")),
            _ => {
                let now = self.width();
                if now < was.0 {
                    self.told.push(format!("The site can't take {} pages at once, so it is asked for {now}.", was.0));
                }
            }
        }
    }

    /// How long a job waits for a site in all. One that finds its own pace has to find it out first.
    fn pauses_max(&self) -> u64 {
        if self.pace.is_some() { PAUSES_AT_OWN_PACE_MS } else { PAUSES_MS }
    }

    /// The address it starts from.
    pub fn start(&self) -> &str {
        &self.spec.url
    }

    /// How its pages are to be scraped.
    pub fn page_spec(&self) -> &ScrapeSpec {
        &self.spec.page
    }

    /// Pages known so far that fit in the limit, and those already here.
    pub fn counts(&self) -> (usize, usize) {
        let pending: usize = self.pending_robots.values().map(Vec::len).sum();
        let reading = usize::from(self.stage == Stage::Sitemaps && self.maps_out > 0);
        let of_sites = self.sites.as_ref().map_or(0, Sites::waiting);
        let waiting = self.active + of_sites + reading + self.again.len() + self.later.len() + (self.stops.len() - self.sent) + pending;
        let total = (self.kept + waiting).min(self.spec.limit.max(self.kept));
        (if self.stage == Stage::Done { self.kept } else { total }, self.kept)
    }

    /// All pages it was asked for, when they were known beforehand, or else those that came back.
    pub fn final_count(&self) -> usize {
        if self.kind == Kind::Batch { self.stops.len() } else { self.kept }
    }

    pub fn is_done(&self) -> bool {
        self.stage == Stage::Done
    }

    /// Ends the job: `next` answers `Done`, and what is still on its way is ignored.
    pub fn stop(&mut self) {
        self.stage = Stage::Done;
    }

    fn delay_ms(&self) -> u64 {
        if self.spec.delay_ms > 0 { self.spec.delay_ms } else { self.robots.delay_ms }
    }

    fn delay_for(&self, url: &str) -> u64 {
        if self.spec.delay_ms > 0 {
            return self.spec.delay_ms;
        }
        self.robots_for(url).map_or(self.robots.delay_ms, |r| r.delay_ms)
    }

    /// The wait between pages that the site's robots.txt asked for and gets, or 0.
    pub fn site_delay_ms(&self) -> u64 {
        if self.spec.delay_ms > 0 { 0 } else { self.robots.delay_ms }
    }

    fn origin(&self) -> String {
        origin_of(&self.spec.url)
    }

    fn robots_for(&self, url: &str) -> Option<&Robots> {
        if self.spec.ignore_robots {
            return Some(&self.robots);
        }
        let orig = origin_of(url);
        if orig.is_empty() || orig == self.origin() { Some(&self.robots) } else { self.other_robots.get(&orig) }
    }

    /// Evaluates `url` against its origin's `robots.txt` once known, or queues that origin's
    /// `/robots.txt` to be fetched first.
    fn queue_with_robots(&mut self, url: String, k: &str, depth: usize, hops: usize) {
        if let Some(r) = self.robots_for(&url) {
            if allows_with(r, &url, k) {
                self.find(url, depth, hops);
            } else {
                self.block(url, depth);
            }
            return;
        }
        let orig = origin_of(&url);
        if self.other_robots.len() + self.pending_robots.len() >= OTHER_ROBOTS_MAX && !self.pending_robots.contains_key(&orig) {
            self.block(url, depth);
            return;
        }
        let entry = self.pending_robots.entry(orig.clone()).or_default();
        if entry.is_empty() {
            self.need_robots.push_back(orig);
        }
        entry.push((url, depth, hops));
    }

    fn start_sitemaps(&mut self) {
        self.stage = Stage::Sitemaps;
        let skip_for_depth = self.kind == Kind::Crawl && self.spec.sitemap != SitemapUse::Only && self.spec.max_depth == 0;
        if self.spec.sitemap != SitemapUse::Skip && !skip_for_depth {
            self.sitemaps = self.robots.sitemaps.clone();
            self.sitemaps.push(format!("{}/sitemap.xml", self.origin()));
        }
    }

    /// How many sitemaps may be asked for before the first of them is read. The first one is fetched
    /// alone: many hold more pages than are wanted, and then no other is needed. After it, as many as it
    /// takes if the others are like those before.
    fn sitemaps_width(&self) -> usize {
        if self.delay_ms() > 0 || self.leaves == 0 {
            return 1;
        }
        let left = self.listed_cap - self.listed.len();
        let needed = if self.listed.is_empty() { usize::MAX } else { left.saturating_mul(self.leaves).div_ceil(self.listed.len()) };
        needed.min(SITEMAPS_WIDTH).min(self.spec.concurrency)
    }

    /// The next sitemap to ask for, and its place in their order.
    fn take_sitemap(&mut self) -> Option<(usize, String)> {
        if let Some(again) = self.sitemap_again.pop_front() {
            return Some(again);
        }
        if self.maps_sent - self.maps_in >= self.sitemaps_width() {
            return None;
        }
        while self.sitemap_at < self.sitemaps.len() {
            if self.sitemaps_read.len() >= SITEMAPS_MAX {
                // Those on their way may still have all that is wanted.
                self.cut_short |= self.maps_out == 0;
                return None;
            }
            let raw = self.sitemaps[self.sitemap_at].clone();
            self.sitemap_at += 1;
            let u = without_login(raw.trim());
            let valid = Url::parse(&u).is_ok_and(|p| is_web(&p));
            if valid && self.sitemaps_read.insert(u.clone()) {
                self.maps_sent += 1;
                return Some((self.maps_sent - 1, u));
            }
        }
        None
    }

    /// What to do about the sitemaps, or `None` when it is time for the pages. A sitemap that is still on
    /// its way then is of no use any more.
    fn next_sitemap(&mut self, now_ms: u64) -> Option<Step> {
        if self.listed.len() >= self.listed_cap || self.refusals >= REFUSALS_MAX {
            return None;
        }
        if self.paused_until_ms > now_ms {
            return Some(Step::Wait { ms: self.paused_until_ms - now_ms });
        }
        let next = self.take_sitemap();
        if next.is_none() && self.maps_out == 0 {
            return None;
        }
        let left = if self.search_until_ms == 0 { u64::MAX } else { self.search_until_ms.saturating_sub(now_ms) };
        if left == 0 {
            self.cut_short = true;
            return None;
        }
        let Some((index, url)) = next else {
            return Some(if left == u64::MAX { Step::Busy } else { Step::Wait { ms: left } });
        };
        self.maps_out += 1;
        Some(Step::Fetch(Task { index, ..self.site_task(url, Purpose::Sitemap, left.min(SITEMAP_TIMEOUT_MS), false) }))
    }

    /// Takes a sitemap that came, and reads those whose turn it is.
    fn sitemap_came(&mut self, index: usize, s: Sitemap, now_ms: u64) {
        if self.stage != Stage::Sitemaps {
            return;
        }
        self.maps_early.insert(index, s);
        while let Some(s) = self.maps_early.remove(&self.maps_in) {
            self.maps_in += 1;
            self.read(s, now_ms);
        }
    }

    /// A task for a file about the site.
    fn site_task(&self, url: String, purpose: Purpose, timeout_ms: u64, follow: bool) -> Task {
        Task { url, purpose, timeout_ms, follow, want_links: false, site: self.scope.domain.clone(), index: 0, named: true }
    }

    fn start_pages(&mut self) {
        self.stage = Stage::Pages;
        let listed = std::mem::take(&mut self.listed);
        let start = self.spec.url.clone();
        let from_start = self.spec.sitemap != SitemapUse::Only;
        if self.kind == Kind::Map {
            self.candidates = listed;
            if from_start {
                self.stops.push(Stop::at(start, 0, 0));
            }
            return;
        }
        // The start page is asked about like any other.
        let start_k = canonical(&start);
        if from_start && self.visited.insert(self.visit_key(&start_k)) {
            if self.allows(&start, &start_k) { self.find(start, 0, 0) } else { self.blocked.push(start) }
        }
        self.go_on();
        if self.spec.sitemap == SitemapUse::Only || self.spec.max_depth > 0 {
            for u in listed {
                self.offer(&u, 1);
            }
        }
    }

    /// Asks robots.txt again about what an earlier run found.
    fn go_on(&mut self) {
        if !self.noting {
            return;
        }
        for i in 0..self.stops.len() {
            let s = &self.stops[i];
            let k = if s.depth > 0 && s.hops == 0 { canonical(&s.url) } else { s.url.clone() };
            if s.fate != Fate::Open || self.allows(&s.url, &k) {
                continue;
            }
            self.blocked.push(s.url.clone());
            self.lose(i);
        }
        for (url, depth) in std::mem::take(&mut self.held) {
            let k = canonical(&url);
            if self.allows(&url, &k) {
                self.offer(&url, depth);
            } else if self.scope.allows(&url) && self.visited.insert(self.visit_key(&k)) {
                self.blocked.push(url);
            }
        }
        self.pass_settled();
    }

    /// Goes past pages that an earlier run settled.
    fn pass_settled(&mut self) {
        while self.stops.get(self.sent).is_some_and(|s| s.fate != Fate::Open) {
            self.sent += 1;
        }
    }

    /// The index of the next page that nobody has asked for.
    fn take_next(&mut self) -> usize {
        let i = self.sent;
        self.sent += 1;
        self.pass_settled();
        i
    }

    /// Whether robots.txt allows a link, also in its canonical form `k`, without its final slash: that is
    /// what a host may try next.
    fn allows(&self, url: &str, k: &str) -> bool {
        self.robots_for(url).is_none_or(|r| allows_with(r, url, k))
    }

    /// Queues a page.
    fn find(&mut self, url: String, depth: usize, hops: usize) {
        self.note(Note::Found { url: url.clone(), depth, hops });
        self.stops.push(Stop::at(url, depth, hops));
    }

    fn block(&mut self, url: String, depth: usize) {
        self.note(Note::Blocked { url: url.clone(), depth });
        self.blocked.push(url);
    }

    /// `k` without its query, when that does not count.
    fn page_of<'a>(&self, k: &'a str) -> &'a str {
        if self.spec.ignore_query { up_to(k, '?') } else { k }
    }

    /// The same for every spelling of a page: "https://e.com" is "https://e.com/".
    fn visit_key(&self, k: &str) -> String {
        let p = self.page_of(k);
        let Some(host) = p.find("://").map(|i| i + 3) else { return p.to_owned() };
        let end = p[host..].find(['/', '?']).map_or(p.len(), |i| host + i);
        if p[end..].starts_with('/') { p.to_owned() } else { format!("{}/{}", &p[..end], &p[end..]) }
    }

    /// Queues a link if it is new, in scope and allowed. A login in it is left out.
    fn offer(&mut self, found: &str, depth: usize) {
        if !self.raw.insert(found.to_owned()) {
            return;
        }
        let link = without_login(found);
        if !self.scope.allows(&link) {
            return;
        }
        let k = canonical(&link);
        if k.is_empty() || !self.visited.insert(self.visit_key(&k)) {
            return;
        }
        let url = up_to(&link, '#').to_owned();
        self.queue_with_robots(url, &k, depth, 0);
    }

    /// What to do now. Call it until it stops answering `Fetch`.
    pub fn next(&mut self, now_ms: u64) -> Step {
        if self.stage == Stage::Robots {
            if self.active > 0 {
                return Step::Busy;
            }
            if self.paused_until_ms > now_ms {
                return Step::Wait { ms: self.paused_until_ms - now_ms };
            }
            self.active = 1;
            return Step::Fetch(self.site_task(format!("{}/robots.txt", self.origin()), Purpose::Robots, ROBOTS_TIMEOUT_MS, true));
        }
        if self.stage == Stage::Sitemaps {
            if let Some(step) = self.next_sitemap(now_ms) {
                return step;
            }
            self.maps_early.clear();
            self.start_pages();
        }
        if self.stage == Stage::Done {
            return Step::Done;
        }
        if !self.need_robots.is_empty() && !self.gave_up && self.kept < self.spec.limit {
            if self.active >= self.width() {
                return Step::Busy;
            }
            if self.paused_until_ms > now_ms {
                return Step::Wait { ms: self.paused_until_ms - now_ms };
            }
            let orig = self.need_robots.pop_front().expect("checked non-empty");
            self.active += 1;
            return Step::Fetch(Task {
                url: format!("{orig}/robots.txt"),
                purpose: Purpose::Robots,
                timeout_ms: ROBOTS_TIMEOUT_MS,
                follow: true,
                want_links: false,
                site: self.scope.domain.clone(),
                index: 0,
                named: false,
            });
        }
        if let Some(sites) = self.sites.as_mut().filter(|_| self.active < self.spec.concurrency) {
            match sites.take(now_ms) {
                Turn::Page(index) => return Step::Fetch(self.page_task(index)),
                Turn::Rest { until_ms } => return Step::Wait { ms: until_ms - now_ms },
                Turn::Nothing => {}
            }
        }
        self.take_back();
        if !self.gave_up && (!self.again.is_empty() || self.sent < self.stops.len()) && self.kept + self.active < self.spec.limit {
            if self.active >= self.width() {
                return Step::Busy;
            }
            let at_ms = self.next_at_ms.max(self.paused_until_ms).max(self.pace.as_ref().map_or(0, Pace::next_ms));
            if at_ms > now_ms {
                return Step::Wait { ms: at_ms - now_ms };
            }
            let index = self.again.pop_front().unwrap_or_else(|| self.take_next());
            let task = self.page_task(index);
            if let Some(p) = &mut self.pace {
                p.began(index, self.active, now_ms);
            }
            return Step::Fetch(task);
        }
        if self.active > 0 {
            return Step::Busy;
        }
        self.stage = Stage::Done;
        if let Some(p) = self.pace.as_ref().filter(|_| !self.fixed && self.delay_ms() == 0) {
            self.told.push(format!("Up to {} pages were fetched at once.", p.peak()));
        }
        Step::Done
    }

    /// The task for a page, which is on its way from here on.
    fn page_task(&mut self, index: usize) -> Task {
        self.active += 1;
        let stop = &self.stops[index];
        Task {
            url: stop.url.clone(),
            purpose: Purpose::Page,
            timeout_ms: self.spec.page.timeout_ms,
            follow: self.kind != Kind::Crawl,
            want_links: match self.kind {
                Kind::Crawl => stop.depth < self.spec.max_depth && self.spec.sitemap != SitemapUse::Only,
                Kind::Batch => false,
                Kind::Map => true,
            },
            site: self.scope.domain.clone(),
            index,
            named: self.kind == Kind::Batch || is_same_site(&self.spec.url, &stop.url),
        }
    }

    /// How many tasks like this are on their way. Sitemaps have a count of their own, because the pages
    /// do not wait for those that came too late.
    fn out(&mut self, purpose: Purpose) -> &mut usize {
        if purpose == Purpose::Sitemap { &mut self.maps_out } else { &mut self.active }
    }

    /// Takes a result. Answers whether the page counts, which it does not when the job was stopped.
    pub fn landed(&mut self, task: &Task, got: Landed, now_ms: u64) -> bool {
        if self.stage == Stage::Done || *self.out(task.purpose) == 0 {
            return false;
        }
        *self.out(task.purpose) -= 1;
        match task.purpose {
            Purpose::Robots => {
                let r = match got {
                    Landed::Robots(r) => r,
                    _ => Robots::default(),
                };
                if self.stage == Stage::Robots {
                    self.robots = r;
                    self.start_sitemaps();
                } else {
                    let orig = origin_of(&task.url);
                    let waiting = self.pending_robots.remove(&orig).unwrap_or_default();
                    self.other_robots.insert(orig, r);
                    for (url, depth, hops) in waiting {
                        let k = canonical(&url);
                        if self.allows(&url, &k) {
                            self.find(url, depth, hops);
                        } else {
                            self.block(url, depth);
                        }
                    }
                }
                return false;
            }
            Purpose::Sitemap => {
                let s = if let Landed::Sitemap(s) = got { s } else { Sitemap::default() };
                self.sitemap_came(task.index, s, now_ms);
                return false;
            }
            Purpose::Page => {}
        }
        if let Some(sites) = &mut self.sites {
            sites.came(task.index, now_ms);
        }
        if let Some(p) = &mut self.pace {
            p.came(task.index, now_ms);
            self.paused_ms = self.paused_ms.saturating_sub(PAUSE_EARNED_MS);
        }
        let Some(stop) = self.stops.get(task.index) else { return false };
        let (refused, depth) = (stop.refused, stop.depth);
        let delay = self.delay_for(&stop.url);
        if delay > 0 {
            self.next_at_ms = now_ms.saturating_add(delay);
        }
        if !refused {
            self.refusals = 0;
        }
        let mut counts = false;
        match got {
            Landed::Page { url, links } => {
                counts = true;
                self.kept += 1;
                self.stops[task.index].fate = Fate::Kept;
                if self.kind == Kind::Map {
                    self.candidates.push(url);
                    self.candidates.extend(links);
                } else if task.want_links && !self.gave_up {
                    for l in &links {
                        self.offer(l, depth + 1);
                    }
                }
            }
            Landed::Moved { to } => {
                if !self.gave_up {
                    self.moved(task.index, to, now_ms);
                }
            }
            Landed::Failed(f) => self.miss(task.index, f, now_ms),
            Landed::Robots(_) | Landed::Sitemap(_) => {}
        }
        if refused && self.refusals >= REFUSALS_MAX {
            self.give_up(now_ms);
        }
        counts
    }

    /// For a task that the site answered with "come back in `wait_ms`". Answers whether the job does: it
    /// then fetches nothing until that is over, and asks for the same thing again. If it does not, hand in
    /// what came with `landed`. In a batch only that site waits, and the others go on.
    pub fn put_off(&mut self, task: &Task, wait_ms: u64, now_ms: u64) -> bool {
        self.hold(task, wait_ms, now_ms, true)
    }

    /// The same, and whether the site `asked` for just this pause.
    fn hold(&mut self, task: &Task, wait_ms: u64, now_ms: u64, asked: bool) -> bool {
        if self.sites.is_some() {
            return self.site_refused(task, wait_ms, now_ms);
        }
        if self.stage == Stage::Done || *self.out(task.purpose) == 0 {
            return false;
        }
        let page = task.purpose == Purpose::Page;
        let put_off_max = if self.pace.is_some() { 2 * PUT_OFF_MAX } else { PUT_OFF_MAX };
        if task.purpose == Purpose::Robots && self.stage != Stage::Robots {
            return false;
        }
        if page && (self.stops.get(task.index).is_none_or(|s| s.put_off >= put_off_max) || site_domain(&host_key(&task.url)) != self.scope.domain) {
            return false;
        }
        let was = (self.width(), self.a_minute());
        if page && let Some(p) = &mut self.pace {
            p.strained(task.index, Strain::TooMany, now_ms);
            self.tell_pace(was);
        }
        let most = self.pauses_max();
        // Pages that were fetched side by side share one pause.
        let until = now_ms.saturating_add(wait_ms.max(1000));
        let more = until.saturating_sub(self.paused_until_ms.max(now_ms));
        if self.paused_ms.saturating_add(more) > most {
            self.refusals += 1;
            if page {
                self.stops[task.index].refused = true;
            } else if task.purpose == Purpose::Robots || self.stage == Stage::Sitemaps {
                self.told.push(format!("{} asks for a longer pause than newscrawler makes ({} s in all), so it was not read.", clip(&task.url), most / 1000));
            }
            return false;
        }
        self.paused_ms += more;
        self.paused_until_ms = self.paused_until_ms.max(until);
        if more >= 1000 {
            let why = if asked { "asks for a pause" } else { "refuses requests for now" };
            self.told.push(format!("The site {why}, so nothing is fetched for {} s.", (until - now_ms).div_ceil(1000)));
        }
        *self.out(task.purpose) -= 1;
        match task.purpose {
            Purpose::Robots => {}
            Purpose::Sitemap => self.sitemap_again.push_back((task.index, task.url.clone())),
            Purpose::Page => {
                self.next_at_ms = now_ms.saturating_add(self.delay_ms());
                self.stops[task.index].put_off += 1;
                self.again.push_back(task.index);
            }
        }
        true
    }

    /// Leaves the site alone: what was not fetched yet is an error.
    fn give_up(&mut self, now_ms: u64) {
        self.gave_up = true;
        self.need_robots.clear();
        self.pending_robots.clear();
        let mut left: Vec<usize> = std::mem::take(&mut self.again).into();
        left.extend(std::mem::take(&mut self.later).into_iter().map(|(i, _)| i));
        while self.sent < self.stops.len() {
            left.push(self.take_next());
        }
        if left.is_empty() {
            return;
        }
        for &i in &left {
            self.miss(i, Fault::new("HTTP_ERROR", LEFT_ALONE), now_ms);
        }
        self.told.push(format!(
            "The site asks for a longer pause than newscrawler makes ({} s in all), so {} more page(s) were not fetched.",
            self.pauses_max() / 1000,
            left.len()
        ));
    }

    /// With a search or patterns, an address that they drop does not count towards the limit. What is read
    /// beyond the point where it would have counted is for the search alone, which has a limit of its own.
    fn read(&mut self, s: Sitemap, now_ms: u64) {
        if !s.urls.is_empty() {
            self.refusals = 0;
        }
        self.leaves += usize::from(!s.is_index);
        let choosy = self.is_choosy();
        let most = if choosy { SITEMAP_URLS.max(self.listed_cap) } else { usize::MAX };
        self.cut_short |= s.urls.len() > most;
        for u in s.urls.into_iter().take(most) {
            if s.is_index {
                if self.sitemaps.len() < SITEMAPS_QUEUED {
                    self.sitemaps.push(u);
                }
                continue;
            }
            self.seen += 1;
            if self.listed.len() < self.listed_cap && self.wants(&u) {
                self.listed.push(u);
            }
        }
        if self.seen >= self.listed_cap && self.search_until_ms == 0 {
            self.search_until_ms = now_ms.saturating_add(SEARCH_MS);
        }
    }

    fn is_choosy(&self) -> bool {
        !self.needle.is_empty() || self.scope.has_patterns()
    }

    fn wants(&self, u: &str) -> bool {
        if self.kind == Kind::Map { self.link_of(u, &self.needle).is_some() } else { self.scope.allows(&without_login(u)) }
    }

    /// The address under which a map lists `u`, if it does.
    fn link_of(&self, u: &str, needle: &str) -> Option<String> {
        let bare = without_login(u);
        if !self.scope.on_site(&bare) {
            return None;
        }
        let k = canonical(&bare);
        let k = self.page_of(&k);
        (!k.is_empty() && (needle.is_empty() || k.to_lowercase().contains(needle))).then(|| k.to_owned())
    }

    /// A redirect is a new page to ask about: in scope, allowed, and not fetched before.
    fn moved(&mut self, index: usize, to: String, now_ms: u64) {
        let from = self.stops[index].clone();
        let bare = without_login(&to);
        let refused = if from.hops >= HOPS_MAX {
            Some(format!("more than {HOPS_MAX} redirects"))
        } else if !self.scope.allows(&bare) {
            Some(format!("redirects to {}, which is outside this crawl", clip(&bare)))
        } else if bare != to {
            Some(format!("redirects to {} with a login in the address, which is not fetched", clip(&bare)))
        } else {
            None
        };
        if let Some(why) = refused {
            return self.miss(index, Fault::new("REDIRECT", why), now_ms);
        }
        let to = up_to(&to, '#').to_owned();
        let k = canonical(&to);
        // To its own address with a slash, a query under ignoreQueryParameters, or a cookie: worth one more try.
        let key = if self.visit_key(&k) == self.visit_key(&canonical(&from.url)) { format!("redirect {to}") } else { self.visit_key(&k) };
        if self.visited.insert(key) {
            self.queue_with_robots(to, &k, from.depth, from.hops + 1);
        }
        // Last, so that whoever reads only the first of these notes asks for this page again.
        self.lose(index);
        self.note(Note::Moved { index });
    }

    /// A page that could not be had. No note says so: the next run asks for it again.
    fn miss(&mut self, index: usize, f: Fault, now_ms: u64) {
        self.lose(index);
        self.errors.push(PageFault { url: self.stops[index].url.clone(), code: f.code, error: f.error, at_ms: now_ms });
    }

    /// What a map found, each once, with `search` in it, up to the limit.
    pub fn links(&mut self, search: &str) -> Vec<String> {
        let needle = search.to_lowercase();
        let mut out = Vec::new();
        for u in std::mem::take(&mut self.candidates) {
            if out.len() >= self.spec.limit {
                break;
            }
            if self.raw.contains(&u) {
                continue;
            }
            if let Some(k) = self.link_of(&u, &needle)
                && self.visited.insert(self.visit_key(&k))
            {
                out.push(k);
            }
            self.raw.insert(u);
        }
        if self.cut_short && self.is_choosy() && out.len() < self.spec.limit {
            self.told.push("This site has more sitemaps than newscrawler searches, so some addresses that match may be missing.".into());
        }
        out
    }
}

/// Strips `<!-- ... -->` XML comments so commented tags and `<loc>` entries are ignored.
fn strip_xml_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some((before, after)) = rest.split_once("<!--") {
        out.push_str(before);
        match after.split_once("-->") {
            Some((_, tail)) => rest = tail,
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Decodes a `<loc>` body, keeping `<![CDATA[...]]>` segments literal (without entity decoding)
/// while decoding XML entities in non-CDATA text.
fn loc_text(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw.trim();
    while let Some((before, after)) = rest.split_once("<![CDATA[") {
        out.push_str(&xml_text(before));
        match after.split_once("]]>") {
            Some((literal, tail)) => {
                out.push_str(literal);
                rest = tail;
            }
            None => {
                out.push_str(after);
                return out.trim().to_owned();
            }
        }
    }
    out.push_str(&xml_text(rest));
    out.trim().to_owned()
}

/// Whether `name` (with optional namespace prefix like `sm:loc`) equals `want` (ASCII case-insensitive).
fn xml_tag_is(name: &str, want: &str) -> bool {
    let local = name.rsplit(':').next().unwrap_or(name);
    local.eq_ignore_ascii_case(want)
}

/// The URLs in a sitemap or a sitemap index.
pub fn read_sitemap(xml: &str) -> Sitemap {
    let clean = strip_xml_comments(xml);
    let mut urls = Vec::new();
    let mut is_index = false;
    let mut seen_root = false;
    let mut rest = clean.as_str();
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        if rest.starts_with('?') || rest.starts_with('!') {
            let Some(gt) = rest.find('>') else { break };
            rest = &rest[gt + 1..];
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[..gt];
        rest = &rest[gt + 1..];
        let trimmed = tag.trim();
        if trimmed.is_empty() || trimmed.starts_with('/') {
            continue;
        }
        let self_closing = trimmed.ends_with('/');
        let name = trimmed.trim_end_matches('/').split(|c: char| c.is_ascii_whitespace()).next().unwrap_or_default();
        if !seen_root {
            seen_root = true;
            is_index = xml_tag_is(name, "sitemapindex");
        }
        if !self_closing && xml_tag_is(name, "loc") {
            // Find matching closing tag `</...loc>`.
            let mut scan = rest;
            let mut end_at = None;
            while let Some(pos) = scan.find("</") {
                let after_close = &scan[pos + 2..];
                if let Some(close_gt) = after_close.find('>') {
                    let close_name = after_close[..close_gt].trim();
                    if xml_tag_is(close_name, "loc") {
                        let body_len = rest.len() - scan.len() + pos;
                        end_at = Some((body_len, body_len + 2 + close_gt + 1));
                        break;
                    }
                    scan = &after_close[close_gt + 1..];
                } else {
                    break;
                }
            }
            if let Some((body_len, next_pos)) = end_at {
                urls.push(loc_text(&rest[..body_len]));
                rest = &rest[next_pos..];
            } else {
                break;
            }
        }
    }
    Sitemap { urls, is_index }
}

/// The five entities of XML, and character numbers.
fn xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let known = after.split_once(';').filter(|(name, _)| name.len() < 10).and_then(|(name, more)| Some((entity(name)?, more)));
        rest = match known {
            Some((c, more)) => {
                out.push(c);
                more
            }
            None => {
                out.push('&');
                after
            }
        };
    }
    out + rest
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        _ => {}
    }
    let digits = name.strip_prefix('#')?;
    let n = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => digits.parse(),
    };
    n.ok().filter(|&n| n > 0).and_then(char::from_u32)
}
