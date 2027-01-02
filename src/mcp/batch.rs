//! Batches of scrapes that run on this machine, in memory, for as long as the session.

use super::json::{Obj, or_null, parsed};
use crate::api::{LEFT_ALONE, Sites, Turn, time_text};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Completed => "completed",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }

    fn ended(self) -> bool {
        !matches!(self, State::Queued | State::Running)
    }
}

/// One scrape of a batch.
#[derive(Clone, Debug)]
pub struct Op {
    pub id: String,
    pub url: String,
    /// Empty when it has none.
    pub tag: String,
    /// The operation as it was sent.
    pub input: Value,
    /// The body for /v2/scrape.
    pub body: String,
    /// Two operations of a batch with the same key are done once.
    pub key: String,
    /// The place of the operation whose result this one shares.
    pub source: Option<usize>,
    pub state: State,
    /// Milliseconds since 1970; 0 for not yet.
    pub created: u64,
    pub started: u64,
    pub ended: u64,
    /// The page, as JSON.
    data: String,
    pub error: String,
    code: String,
}

impl Op {
    pub fn new(id: String, url: String, tag: String, input: Value, body: String, key: String, now: u64) -> Op {
        let none = String::new;
        Op { id, url, tag, input, body, key, source: None, state: State::Queued, created: now, started: 0, ended: 0, data: none(), error: none(), code: none() }
    }
}

#[derive(Clone)]
pub struct Batch {
    pub id: String,
    pub label: Value,
    created: u64,
    updated: u64,
    /// Scrapes at once.
    limit: usize,
    running: usize,
    /// Which queued operation is next, by how their sites take it.
    sites: Sites,
    pub ops: Vec<Op>,
    /// Where an operation with this key is.
    places: HashMap<String, usize>,
    /// What was exported.
    exports: Vec<Value>,
    bytes: usize,
}

/// Why `Batches::create_with_ops` could not create a batch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CreateError {
    TooManyBatches,
    TooManyOps,
}

/// A scrape to run now.
pub struct Job {
    batch: String,
    op: usize,
    pub body: String,
}

/// Which operations to show.
#[derive(Default)]
pub struct Wanted {
    /// The first operation to look at.
    pub from: usize,
    pub tag: String,
    pub offset: usize,
    pub limit: usize,
    pub data: bool,
    /// How many bytes they may take; 0 for any number.
    pub room: usize,
}

/// Some of a batch's operations.
pub struct Page {
    pub job: Value,
    pub ops: Vec<Value>,
    /// How many there are with the tag that was asked for.
    pub total: usize,
    /// Whether some that belong to the page had no room.
    pub cut: bool,
    /// Operations with that tag that are still to end.
    pub left: usize,
    pub exports: Vec<Value>,
}

/// Scrapes at once in a batch that does not say, in one that does, and in all of them.
const BATCH_DEFAULT: usize = 8;
pub const BATCH_WORKERS: usize = 16;
pub const BATCHES_MOST: usize = 100;
pub const OPS_MOST: usize = 10_000;
/// Results that are kept, in bytes.
const RESULTS_MOST: usize = 256 << 20;
const BATCH_LIFE_MS: u64 = 24 * 60 * 60 * 1000;
/// A batch's state lists this many of its tags.
const TAGS_SHOWN: usize = 40;
const EXPORTS_SHOWN: usize = 5;

/// The batches of a session.
#[derive(Default)]
pub struct Batches {
    all: Vec<Batch>,
    /// When somebody will ask for the next scrape, if all sites rest.
    wakes_ms: Option<u64>,
}

impl Batches {
    pub fn find(&self, id: &str) -> Option<&Batch> {
        self.all.iter().find(|b| b.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Batch> {
        self.all.iter_mut().find(|b| b.id == id)
    }

    /// Drops finished batches that are too old, then the oldest until there is room for `more` bytes.
    fn trim(&mut self, now: u64, more: usize, but: &str) {
        let mut bytes = more + self.all.iter().map(|b| b.bytes).sum::<usize>();
        let mut count = self.all.len();
        self.all.retain(|b| {
            let full = bytes > RESULTS_MOST || count > BATCHES_MOST;
            let goes = (full || now > b.created + BATCH_LIFE_MS) && b.id != but && !b.working();
            if goes {
                bytes -= b.bytes;
                count -= 1;
            }
            !goes
        });
    }

    /// Opens a batch. False when there are too many that still run.
    pub fn create(&mut self, id: &str, label: Value, now: u64) -> bool {
        self.all.push(Batch {
            id: id.into(),
            label,
            created: now,
            updated: now,
            limit: BATCH_DEFAULT,
            running: 0,
            sites: Sites::new(BATCH_WORKERS),
            ops: vec![],
            places: HashMap::new(),
            exports: vec![],
            bytes: 0,
        });
        self.trim(now, 0, id);
        let fits = self.all.len() <= BATCHES_MOST;
        if !fits {
            self.all.pop();
        }
        fits
    }

    /// Atomically creates a batch and adds its initial operations under a single lock, avoiding
    /// any eviction race between `create` and `add`.
    pub fn create_with_ops(&mut self, id: &str, label: Value, ops: Vec<Op>, limit: usize, now: u64) -> Result<usize, CreateError> {
        if ops.len() > OPS_MOST {
            return Err(CreateError::TooManyOps);
        }
        if !self.create(id, label, now) {
            return Err(CreateError::TooManyBatches);
        }
        self.add(id, ops, limit, now).ok_or(CreateError::TooManyOps)
    }

    /// Adds operations. `limit` 0 leaves the batch's as it is. Gives back the place of the first;
    /// nothing when the batch is gone or would have too many.
    pub fn add(&mut self, id: &str, ops: Vec<Op>, limit: usize, now: u64) -> Option<usize> {
        let b = self.find_mut(id).filter(|b| b.ops.len() + ops.len() <= OPS_MOST)?;
        let first = b.ops.len();
        if limit > 0 {
            b.limit = limit;
        }
        b.add(ops, now);
        Some(first)
    }

    /// The next scrape to run: from the batch that runs the fewest, within its limit.
    pub fn take(&mut self, now: u64) -> Option<Job> {
        if self.all.iter().map(|b| b.running).sum::<usize>() >= BATCH_WORKERS {
            return None;
        }
        self.all.iter_mut().filter_map(|b| matches!(b.turn(now), Turn::Page(_)).then_some(b)).min_by_key(|b| b.running).and_then(|b| b.take(now))
    }

    /// When to ask `take` again although nothing landed: once a site has rested. It says so only once.
    pub fn wakes(&mut self, now: u64) -> Option<u64> {
        let rested = self.all.iter_mut().filter_map(|b| if let Turn::Rest { until_ms } = b.turn(now) { Some(until_ms) } else { None }).min()?;
        if self.wakes_ms.is_some_and(|w| now < w && w <= rested) {
            return None;
        }
        self.wakes_ms = Some(rested);
        Some(rested)
    }

    /// The site says that there are too many requests, and asks to be left alone for `pause` ms if that is
    /// not 0. Answers whether the scrape is done again. If not, `land` takes what came.
    pub fn refused(&mut self, job: &Job, pause: u64, now: u64) -> bool {
        self.find_mut(&job.batch).is_some_and(|b| b.refused(job.op, pause, now))
    }

    /// Notes how a scrape ended: with `data`, or with an error and its code.
    pub fn land(&mut self, job: &Job, done: Result<String, (String, String)>, now: u64) {
        let size = done.as_ref().map_or(0, String::len);
        self.trim(now, size, &job.batch);
        let full = size + self.all.iter().map(|b| b.bytes).sum::<usize>() > RESULTS_MOST;
        let done = if full {
            let why = format!(
                "This server keeps at most {} MB of batch results, and they are full. Export this batch and run the rest in a new one.",
                RESULTS_MOST >> 20
            );
            Err((why, "BATCH_TOO_LARGE".into()))
        } else {
            done
        };
        if let Some(b) = self.find_mut(&job.batch) {
            b.land(job.op, done, now);
        }
    }

    /// Cancels queued operations in `from..to` (or `from..` when `to` is `None`).
    /// When cancelling a subrange, any still-queued duplicate outside that range whose `source`
    /// was cancelled is promoted to a primary op so it does not hang forever.
    pub fn cancel(&mut self, id: &str, from: usize, to: Option<usize>, now: u64) -> usize {
        let Some(b) = self.find_mut(id) else { return 0 };
        b.updated = now;
        let end = to.unwrap_or(b.ops.len()).min(b.ops.len());
        let start = from.min(end);
        let mut cancelled = 0;
        let mut cancelled_sources = Vec::new();
        for (k, op) in b.ops.iter_mut().enumerate().take(end).skip(start) {
            if op.state == State::Queued {
                (op.state, op.ended) = (State::Cancelled, now);
                cancelled += 1;
                if op.source.is_none() {
                    cancelled_sources.push(k);
                }
            }
        }
        // Promote the earliest still-queued dependent outside the cancelled slice.
        for src in cancelled_sources {
            if let Some(promoted) = (0..b.ops.len()).find(|&m| b.ops[m].state == State::Queued && b.ops[m].source == Some(src)) {
                b.ops[promoted].source = None;
                let key = b.ops[promoted].key.clone();
                b.places.insert(key, promoted);
                for m in (promoted + 1)..b.ops.len() {
                    if b.ops[m].source == Some(src) {
                        b.ops[m].source = Some(promoted);
                    }
                }
                b.sites.add(promoted, &b.ops[promoted].url, now);
            }
        }
        b.sites.keep(|k| b.ops[k].state == State::Queued, now);
        cancelled
    }

    /// How many operations in `from..to` (or `from..` when `to` is `None`) are still to end.
    pub fn left(&self, id: &str, from: usize, to: Option<usize>) -> usize {
        self.find(id).map_or(0, |b| {
            let end = to.unwrap_or(b.ops.len()).min(b.ops.len());
            let start = from.min(end);
            b.ops[start..end].iter().filter(|o| !o.state.ended()).count()
        })
    }

    /// The newest first.
    pub fn list(&self, limit: usize, now: u64) -> Vec<Value> {
        self.all.iter().rev().take(limit).map(|b| b.json(now)).collect()
    }

    pub fn exported(&mut self, id: &str, export: Value, now: u64) {
        if let Some(b) = self.find_mut(id) {
            b.exports.push(export);
            b.updated = now;
        }
    }
}

impl Batch {
    /// Whether an operation of it is still to end.
    fn working(&self) -> bool {
        self.running > 0 || self.ops.iter().any(|o| !o.state.ended())
    }

    /// An operation that was asked for before is not done again, unless it failed.
    fn add(&mut self, ops: Vec<Op>, now: u64) {
        self.updated = now;
        for mut o in ops {
            let place = self.ops.len();
            let first = self.places.get(&o.key).copied().filter(|&f| !matches!(self.ops[f].state, State::Failed | State::Cancelled));
            if let Some(first) = first {
                o.source = Some(first);
                match self.ops[first].state {
                    State::Completed => (o.state, o.started, o.ended) = (State::Completed, now, now),
                    State::Running => (o.state, o.started) = (State::Running, now),
                    _ => {}
                }
            } else {
                self.places.insert(o.key.clone(), place);
                self.sites.add(place, &o.url, now);
            }
            self.ops.push(o);
        }
    }

    /// What is next, within the limit.
    fn turn(&mut self, now: u64) -> Turn {
        if self.running < self.limit { self.sites.turn(now) } else { Turn::Nothing }
    }

    /// An operation and those that share its result go from one state to another.
    fn pass(&mut self, op: usize, from: State, to: State, started: u64) {
        for (k, o) in self.ops.iter_mut().enumerate().skip(op) {
            if (k == op || o.source == Some(op)) && o.state == from {
                (o.state, o.started) = (to, started);
            }
        }
    }

    fn take(&mut self, now: u64) -> Option<Job> {
        let Turn::Page(n) = self.sites.take(now) else { return None };
        self.running += 1;
        self.pass(n, State::Queued, State::Running, now);
        Some(Job { batch: self.id.clone(), op: n, body: self.ops[n].body.clone() })
    }

    fn refused(&mut self, op: usize, pause: u64, now: u64) -> bool {
        let r = self.sites.refused(op, pause, now);
        for k in r.left {
            self.end(k, Err((LEFT_ALONE.into(), "HTTP_ERROR".into())), now);
        }
        if r.again {
            self.running -= 1;
            self.updated = now;
            self.pass(op, State::Running, State::Queued, 0);
        }
        r.again
    }

    fn land(&mut self, op: usize, done: Result<String, (String, String)>, now: u64) {
        self.running -= 1;
        self.sites.came(op, now);
        self.end(op, done, now);
    }

    fn end(&mut self, op: usize, done: Result<String, (String, String)>, now: u64) {
        self.updated = now;
        let (state, data, (error, code)) = match done {
            Ok(data) => (State::Completed, data, Default::default()),
            Err(why) => (State::Failed, String::new(), why),
        };
        self.bytes += data.len();
        for (k, o) in self.ops.iter_mut().enumerate().skip(op) {
            if (k == op || o.source == Some(op)) && !o.state.ended() {
                (o.state, o.ended) = (state, now);
                o.error.clone_from(&error);
                o.code.clone_from(&code);
            }
        }
        self.ops[op].data = data;
    }

    /// The page of an operation, as JSON; empty if there is none.
    pub fn data_of(&self, at: usize) -> &str {
        let op = &self.ops[at];
        if op.state == State::Completed { &self.ops[op.source.unwrap_or(at)].data } else { "" }
    }

    /// The batch as `job` in an answer.
    pub fn json(&self, now: u64) -> Value {
        let mut all = Tally::default();
        let (mut by_tag, mut codes) = (Named::<Tally>::default(), Named::<usize>::default());
        let (mut shared, mut spent, mut measured) = (0, 0, 0);
        for o in &self.ops {
            all.count(o.state);
            if o.source.is_some() {
                shared += 1;
            } else if o.ended > 0 && o.started > 0 {
                spent += o.ended.saturating_sub(o.started);
                measured += 1;
            }
            if !o.tag.is_empty() {
                by_tag.at(&o.tag).count(o.state);
            }
            if !o.code.is_empty() {
                *codes.at(&o.code) += 1;
            }
        }
        let status = match all {
            Tally { total: 0, .. } => "idle",
            Tally { queued: 1.., .. } | Tally { running: 1.., .. } => "running",
            Tally { total, cancelled, .. } if total == cancelled => "cancelled",
            Tally { total, completed, .. } if total == completed => "completed",
            Tally { completed: 0, failed: 1.., .. } => "failed",
            _ => "partial",
        };
        let mut counts = all.members();
        counts.insert("deduped".into(), shared.into());
        let tags = by_tag.names.len();
        let tagged: Obj = by_tag.names.into_iter().take(TAGS_SHOWN).map(|(k, t)| (k, t.members().into())).collect();
        let mut o = json!({
            "id": self.id,
            "label": self.label,
            "status": status,
            "createdAt": iso(self.created),
            "updatedAt": iso(self.updated),
            "expiresAt": iso(self.created + BATCH_LIFE_MS),
            "concurrencyLimit": self.limit,
            "counts": counts,
            "byTag": tagged,
        });
        if tags > TAGS_SHOWN {
            o["moreTags"] = (tags - TAGS_SHOWN).into();
        }
        o["pricing"] = json!({
            "billingMode": "local", "listCredits": 0, "billedCredits": 0, "discountCredits": 0,
            "effectiveDiscountPct": 0, "thirdPartyCredits": 0, "alexandriaCredits": 0,
        });
        o["estimate"] =
            if status == "running" { estimate(all.queued + all.running, self.limit, spent.checked_div(measured).unwrap_or(0), now) } else { Value::Null };
        if !codes.names.is_empty() {
            o["errorCodes"] = codes.names.into_iter().map(|(k, n)| (k, Value::from(n))).collect();
        }
        o
    }

    pub fn op_json(&self, at: usize, with_data: bool) -> Value {
        let op = &self.ops[at];
        let data = self.data_of(at);
        let mut o = json!({
            "id": op.id,
            "index": at,
            "op": "scrape",
            "tag": or_null(&op.tag),
            "status": op.state.name(),
            "deduped": op.source.is_some(),
            "dedupSourceOpId": op.source.map(|s| &self.ops[s].id),
            "createdAt": iso(op.created),
            "startedAt": iso(op.started),
            "completedAt": iso(op.ended),
            "latencyMs": (op.started > 0 && op.ended > 0).then(|| op.ended.saturating_sub(op.started)),
            "listCredits": 0,
            "billedCredits": 0,
            "thirdPartyCredits": 0,
            "resultSizeBytes": data.len(),
            "error": or_null(&op.error),
            "errorCode": or_null(&op.code),
            "target": op.url,
        });
        if with_data {
            o["data"] = parsed(data).unwrap_or_default();
        }
        o
    }

    pub fn page(&self, w: &Wanted, now: u64) -> Page {
        // The last exports, because an answer has little room for them.
        let exports = self.exports[self.exports.len().saturating_sub(EXPORTS_SHOWN)..].to_vec();
        let mut page = Page { job: self.json(now), ops: vec![], total: 0, cut: false, left: 0, exports };
        let mut used = 0;
        for k in w.from..self.ops.len() {
            if !w.tag.is_empty() && self.ops[k].tag != w.tag {
                continue;
            }
            let n = page.total;
            page.total += 1;
            page.left += usize::from(!self.ops[k].state.ended());
            if page.cut || n < w.offset || n - w.offset >= w.limit {
                continue;
            }
            let op = self.op_json(k, w.data);
            used += op.to_string().len() + 1;
            if w.room > 0 && used > w.room && !page.ops.is_empty() {
                page.cut = true;
            } else {
                page.ops.push(op);
            }
        }
        page
    }
}

/// Values by a name, in the order in which the names came.
#[derive(Default)]
struct Named<T> {
    names: Vec<(String, T)>,
    places: HashMap<String, usize>,
}

impl<T: Default> Named<T> {
    fn at(&mut self, name: &str) -> &mut T {
        let i = match self.places.get(name) {
            Some(&i) => i,
            None => {
                self.names.push((name.into(), T::default()));
                self.places.insert(name.into(), self.names.len() - 1);
                self.names.len() - 1
            }
        };
        &mut self.names[i].1
    }
}

/// An instant as JavaScript writes it: 2026-12-28T19:23:38.740Z.
pub fn iso(ms: u64) -> Value {
    if ms == 0 {
        return Value::Null;
    }
    let whole = time_text(ms / 1000 * 1000);
    format!("{}.{:03}Z", whole.trim_end_matches('Z'), ms % 1000).into()
}

/// How many operations are in each state.
#[derive(Clone, Copy, Default)]
struct Tally {
    total: usize,
    queued: usize,
    running: usize,
    completed: usize,
    failed: usize,
    cancelled: usize,
}

impl Tally {
    fn count(&mut self, s: State) {
        self.total += 1;
        *match s {
            State::Queued => &mut self.queued,
            State::Running => &mut self.running,
            State::Completed => &mut self.completed,
            State::Failed => &mut self.failed,
            State::Cancelled => &mut self.cancelled,
        } += 1;
    }

    fn members(self) -> Obj {
        super::json::members(json!({
            "total": self.total, "queued": self.queued, "running": self.running,
            "completed": self.completed, "failed": self.failed, "cancelled": self.cancelled,
        }))
    }
}

/// When the rest will be done, from how long scrapes took so far. `average` 0 means that none ended yet.
fn estimate(left: usize, limit: usize, average: u64, now: u64) -> Value {
    let each = if average > 0 { average } else { 1000 };
    let ms = (left as u64 * each / limit.max(1) as u64).max(100);
    json!({
        "remainingOps": left,
        "concurrencyLimit": limit,
        "avgOpDurationMs": each,
        "estimatedRemainingMs": ms,
        "estimatedRemainingSeconds": ms.div_ceil(1000),
        "estimatedCompletionAt": iso(now + ms),
        "basis": if average > 0 { "observed" } else { "heuristic" },
    })
}
