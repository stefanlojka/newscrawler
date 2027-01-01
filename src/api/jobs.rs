//! The crawls and batches of one server, kept in memory.

use super::crawl::{Crawl, Landed, PageFault, Step, Task};
use super::reply::success;
use super::*;
use hmac::{Hmac, KeyInit, Mac};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Scraping,
    Completed,
    Failed,
    Cancelled,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Scraping => "scraping",
            State::Completed => "completed",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }
}

struct Job {
    id: String,
    crawl: Box<Crawl>,
    path: String,
    target: String,
    state: State,
    docs: Vec<String>,
    held: usize,
    created_ms: u64,
    /// When it ended or was last asked about: it is dropped `ttl_ms` later.
    touched_ms: u64,
    warnings: Vec<String>,
    /// When somebody will ask what it wants next, if it waits.
    wakes_ms: Option<u64>,
}

pub struct Jobs {
    config: Config,
    made: u64,
    held: usize,
    /// Oldest first.
    jobs: Vec<Job>,
}

fn job_missing() -> Reply {
    fault_reply(&Fault::new("JOB_NOT_FOUND", "Job not found."))
}

/// `ms` since 1970 as RFC 3339, without the zeros at the end of its fraction.
pub fn time_text(ms: u64) -> String {
    let ms = ms.min(9_000_000_000_000);
    let (days, rest) = (ms / 86_400_000, ms % 86_400_000);
    // Days since 0000-03-01, in eras of 400 years.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (s, frac) = (rest / 1000, format!(".{:03}", rest % 1000));
    let frac = frac.trim_end_matches('0').trim_end_matches('.');
    format!("{year:04}-{month:02}-{:02}T{:02}:{:02}:{:02}{frac}Z", doy - (153 * mp + 2) / 5 + 1, s / 3600, s / 60 % 60, s % 60)
}

fn fault_fields(e: &PageFault) -> Fields {
    let mut o = Fields::default();
    o.text("url", &e.url);
    o.text("code", &e.code);
    o.text("error", &e.error);
    o
}

fn list_of(items: &[String]) -> String {
    format!("[{}]", items.join(","))
}

/// What a crawl had to tell, without the middle when that is long: a site that refuses again and again
/// gives many lines, and the last ones say how things are.
pub(super) fn told(all: &[String]) -> Vec<String> {
    const FIRST: usize = 3;
    const LAST: usize = 2;
    if all.len() <= FIRST + LAST + 1 {
        return all.to_vec();
    }
    let left_out = all.len() - FIRST - LAST;
    let middle = format!("({left_out} more like these.)");
    all[..FIRST].iter().cloned().chain([middle]).chain(all[all.len() - LAST..].iter().cloned()).collect()
}

/// Maximum jobs kept in memory at once. Finished jobs are evicted oldest-first when full.
const JOBS_MAX: usize = 1000;

impl Jobs {
    pub fn new(config: Config) -> Jobs {
        Jobs { config, made: 0, held: 0, jobs: vec![] }
    }

    /// A version 4 UUID that nobody without the seed can guess.
    fn new_id(&mut self) -> String {
        self.made += 1;
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&self.config.seed).expect("any length of key will do");
        mac.update(self.made.to_string().as_bytes());
        let mut h = mac.finalize().into_bytes();
        h[6] = (h[6] & 0x0f) | 0x40;
        h[8] = (h[8] & 0x3f) | 0x80;
        let hex: String = h[..16].iter().map(|b| format!("{b:02x}")).collect();
        [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
    }

    /// Answers a call about a job. When it started one, also its id: run it with `next` and `landed`.
    pub fn handle(&mut self, call: JobCall, now_ms: u64) -> (Reply, Option<String>) {
        self.expire(now_ms);
        let reply = match call {
            JobCall::Start { crawl, path, host, target, invalid, warnings } => {
                if self.jobs.len() >= JOBS_MAX {
                    if let Some(pos) = self.jobs.iter().position(|j| j.state != State::Scraping) {
                        let old = self.jobs.remove(pos);
                        self.held = self.held.saturating_sub(old.held);
                    } else {
                        return (fault_reply(&Fault::new("TOO_MANY_JOBS", format!("This server runs at most {JOBS_MAX} jobs at once."))), None);
                    }
                }
                let id = self.new_id();
                let mut o = success();
                o.text("id", &id);
                o.text("url", &format!("http://{host}{path}/{id}"));
                if !invalid.is_empty() {
                    o.texts("invalidURLs", &invalid);
                }
                if !warnings.is_empty() {
                    o.text("warning", &warnings.join(" "));
                }
                let state = State::Scraping;
                self.jobs.push(Job {
                    id: id.clone(),
                    crawl,
                    path,
                    target,
                    state,
                    docs: vec![],
                    held: 0,
                    created_ms: now_ms,
                    touched_ms: now_ms,
                    warnings,
                    wakes_ms: None,
                });
                return (Reply::ok(&o), Some(id));
            }
            JobCall::Status { id, path, host, skip, limit } => self.status(&id, &path, &host, skip, limit, now_ms),
            JobCall::Errors { id, path } => self.errors(&id, &path, now_ms),
            JobCall::Cancel { id, path } => self.cancel(&id, &path, now_ms),
            JobCall::Active => self.active(),
        };
        (reply, None)
    }

    fn find(&mut self, id: &str) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    /// A job that somebody asks about.
    fn touch(&mut self, id: &str, now_ms: u64) -> Option<&mut Job> {
        let job = self.find(id)?;
        job.touched_ms = now_ms;
        Some(job)
    }

    fn expire(&mut self, now_ms: u64) {
        let ttl = self.config.ttl_ms;
        self.jobs.retain(|j| now_ms.saturating_sub(j.touched_ms) < ttl);
        self.held = self.jobs.iter().map(|j| j.held).sum();
    }

    fn status(&mut self, id: &str, path: &str, host: &str, skip: usize, limit: usize, now_ms: u64) -> Reply {
        let (ttl, room) = (self.config.ttl_ms, self.config.page_bytes);
        let Some(job) = self.touch(id, now_ms).filter(|j| j.path == path) else { return job_missing() };
        let n = job.docs.len();
        let total = if job.state == State::Scraping { job.crawl.counts().0 } else { job.crawl.final_count() };
        let mut o = success();
        o.text("status", job.state.name());
        o.number("total", total.max(n) as u64);
        o.number("completed", n as u64);
        o.number("creditsUsed", 0);
        o.number("expiresInSeconds", ttl / 1000);
        o.text("expiresAt", &time_text(now_ms.saturating_add(ttl)));
        o.raw("errors", &list_of(&job.crawl.errors.iter().map(|e| fault_fields(e).object()).collect::<Vec<_>>()));
        let mut notes = job.warnings.clone();
        notes.extend(told(&job.crawl.told));
        if !job.crawl.blocked.is_empty() && n == 0 && job.state == State::Completed {
            notes.push("The site's robots.txt does not allow this crawl, so there are no pages. ignoreRobotsTxt crawls it anyway.".into());
        }
        if !notes.is_empty() {
            o.text("warning", &notes.join(" "));
        }
        let from = skip.min(n);
        let mut to = from;
        let mut bytes: usize = 0;
        // Always one, however large.
        while to < n && to - from < limit && (to == from || bytes.saturating_add(job.docs[to].len()) <= room) {
            bytes = bytes.saturating_add(job.docs[to].len());
            to += 1;
        }
        if to < n && limit > 0 {
            let more = if limit == usize::MAX { String::new() } else { format!("&limit={limit}") };
            o.text("next", &format!("http://{host}{path}/{id}?skip={to}{more}"));
        }
        o.raw("data", &list_of(&job.docs[from..to]));
        Reply::ok(&o)
    }

    fn errors(&mut self, id: &str, path: &str, now_ms: u64) -> Reply {
        let Some(job) = self.touch(id, now_ms).filter(|j| j.path == path) else { return job_missing() };
        let faults: Vec<String> = job
            .crawl
            .errors
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut o = Fields::default();
                o.text("id", &format!("{id}-{i}"));
                o.join(&fault_fields(e));
                o.text("timestamp", &time_text(e.at_ms));
                o.object()
            })
            .collect();
        let mut o = success();
        o.raw("errors", &list_of(&faults));
        o.texts("robotsBlocked", &job.crawl.blocked);
        Reply::ok(&o)
    }

    fn cancel(&mut self, id: &str, path: &str, now_ms: u64) -> Reply {
        let Some(job) = self.touch(id, now_ms).filter(|j| j.path == path) else { return job_missing() };
        if job.state == State::Scraping {
            job.state = State::Cancelled;
            job.crawl.stop();
        }
        let mut o = success();
        o.text("status", job.state.name());
        Reply::ok(&o)
    }

    /// The crawls that are running.
    fn active(&self) -> Reply {
        let running = self.jobs.iter().filter(|j| j.state == State::Scraping && j.path == "/v2/crawl");
        let list: Vec<String> = running
            .map(|job| {
                let mut o = Fields::default();
                o.text("id", &job.id);
                o.text("teamId", "local");
                o.text("url", &job.target);
                o.text("created_at", &time_text(job.created_ms));
                o.object()
            })
            .collect();
        let mut o = success();
        o.raw("crawls", &list_of(&list));
        Reply::ok(&o)
    }

    /// What job `id` wants done now. A job that was cancelled or dropped is `Done`.
    pub fn next(&mut self, id: &str, now_ms: u64) -> Step {
        let Some(job) = self.find(id) else { return Step::Done };
        let step = job.crawl.next(now_ms);
        if matches!(step, Step::Done) && job.state == State::Scraping {
            job.state = State::Completed;
            job.touched_ms = now_ms;
        }
        step
    }

    /// How the pages of a job are to be scraped.
    pub fn page_spec(&mut self, id: &str) -> Option<ScrapeSpec> {
        self.find(id).map(|j| j.crawl.page_spec().clone())
    }

    /// Takes a result; `doc` is the page as JSON, from `document`, and empty for anything else. Answers
    /// whether it was kept.
    pub fn landed(&mut self, id: &str, task: &Task, got: Landed, doc: String, now_ms: u64) -> bool {
        let Some(job) = self.find(id) else { return false };
        if !job.crawl.landed(task, got, now_ms) {
            return false;
        }
        let size = doc.len();
        job.docs.push(doc);
        job.held += size;
        self.held += size;
        if self.held > self.config.held_bytes {
            self.make_room(id, now_ms);
        }
        true
    }

    /// Whether the host is to come back to job `id` at `at_ms`, where it waits. It need not when it comes
    /// before that anyway.
    pub fn wakes(&mut self, id: &str, at_ms: u64, now_ms: u64) -> bool {
        let Some(job) = self.find(id) else { return false };
        if job.wakes_ms.is_some_and(|w| now_ms < w && w <= at_ms) {
            return false;
        }
        job.wakes_ms = Some(at_ms);
        true
    }

    /// Whether `task` is fetched again, and `got` is not for `landed`: `Crawl::once_more` of job `id`.
    pub fn once_more(&mut self, id: &str, task: &Task, got: &Landed, now_ms: u64) -> bool {
        self.find(id).is_some_and(|j| j.crawl.once_more(task, got, now_ms))
    }

    /// The site put `task` off for `wait_ms`: `Crawl::put_off` of job `id`.
    pub fn put_off(&mut self, id: &str, task: &Task, wait_ms: u64, now_ms: u64) -> bool {
        self.find(id).is_some_and(|j| j.crawl.put_off(task, wait_ms, now_ms))
    }

    /// Drops finished jobs, oldest first, and stops job `id` when that is not enough.
    fn make_room(&mut self, id: &str, now_ms: u64) {
        let most = self.config.held_bytes;
        let mut held = self.held;
        self.jobs.retain(|j| {
            let goes = held > most && j.id != id && j.state != State::Scraping;
            held -= if goes { j.held } else { 0 };
            !goes
        });
        self.held = held;
        if held > most
            && let Some(job) = self.find(id)
        {
            job.state = State::Failed;
            job.touched_ms = now_ms;
            job.crawl.stop();
            let cap = if most >= 1_048_576 { format!("{} MB", most / 1_048_576) } else { format!("{most} bytes") };
            job.warnings.push(format!("Stopped early: this server keeps at most {cap} of results in memory."));
        }
    }

    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.held
    }
}
