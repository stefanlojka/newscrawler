//! The batch tools. Batches of scrapes run on this machine; the rest is the Cloud's.

use super::answer::{Answer, answered, status_code, text_block};
use super::batch::{BATCH_WORKERS, BATCHES_MOST, CreateError, Job, OPS_MOST, Op, Wanted};
use super::calls::{page_of, post};
use super::catalog::{Reach, output_of};
use super::exports::{COLUMNS, FORMATS, MARKDOWN, export_bytes};
use super::fit::{SAYS_ROOM, grouped, shorten};
use super::hosted::cloud_call;
use super::json::{Obj, escaped_len, items, members, or_null, parsed, start_of, take, take_count, text};
use super::requests::{api_options, formats_fault};
use super::session::{Caller, Host, Outcome, Session};
use super::{batch, json as j};
use crate::api::Reply;
use crate::cloud::text_at;
use crate::login::random;
use crate::serve::wall_ms;
use crate::text::why;
use serde_json::{Value, json};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// How long a call waits for its batch before it answers with what there is. Clients give up on a
/// call after two minutes or more.
const WAIT_MOST: Duration = Duration::from_secs(110);
/// Batches with more operations are not waited for, unless the call says so.
const WAITED_OPS: usize = 20;
pub const JOB_TOOLS: &str = "firecrawl_job_";
pub const BATCH_TOOLS: &str = "firecrawl_batch_";

fn hex<const N: usize>() -> String {
    random::<N>().iter().map(|b| format!("{b:02x}")).collect()
}

/// A batch tool's call.
pub struct BatchCall<'a> {
    /// The name it was called by.
    pub name: &'a str,
    /// Whether that is one of the older names.
    pub old: bool,
    /// The arguments as they were sent.
    pub raw: &'a Value,
}

/// Who answers a batch call.
enum Turn {
    Here(Answer),
    Cloud,
}

/// An export that was written.
struct Written {
    json: Value,
    says: Option<String>,
}

/// An operation as it was sent, ready to run; or the member that is wrong and why.
fn op_of(v: &Value, now: u64) -> Result<Op, String> {
    let mut o = members(v.clone());
    let url = text(&o, "url").trim().to_owned();
    if url.is_empty() {
        return Err("url: a \"scrape\" needs a url".into());
    }
    let low = url.to_ascii_lowercase();
    if !low.starts_with("http://") && !low.starts_with("https://") {
        return Err("url: URL must use http or https".into());
    }
    let tag = text(&o, "tag").to_owned();
    take(&mut o, "op");
    take(&mut o, "tag");
    let body = api_options(o);
    if let Some(fault) = formats_fault(&body) {
        return Err(format!("formats: {fault}"));
    }
    let mut key = body.clone();
    key.insert("url".into(), same_url(&url).into());
    Ok(Op::new(format!("op_{}", hex::<8>()), url, tag, v.clone(), json!(body).to_string(), json!(key).to_string(), now))
}

/// `url` without what does not change the page: a fragment, and a lone slash after the host.
fn same_url(url: &str) -> &str {
    let u = url.split('#').next().unwrap_or(url);
    let host = u.strip_suffix('/').filter(|h| h.split_once("://").is_some_and(|(_, rest)| !rest.contains('/')));
    host.unwrap_or(u)
}

fn save(folder: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut make = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(folder)?;
    std::fs::write(path, bytes)
}

/// An operation whose page is too long for an answer on its own.
fn cut_op(op: Value, id: &str, w: &Wanted, says: &mut Vec<String>) -> Value {
    let mut o = members(op);
    let data = take(&mut o, "data").unwrap_or_default();
    let size = data.to_string().len();
    o.insert("dataTruncated".into(), true.into());
    o.insert("dataBytes".into(), size.into());
    o.insert("data".into(), shorten(&data, w.room - (w.room / 2).min(1500)));
    let mut call = whose(id, w);
    call.insert("format".into(), "markdown".into());
    call.insert("inline".into(), false.into());
    says.push(format!(
        "Operation {} has a result of {} bytes, so it was cut. For all of it, call {BATCH_TOOLS}export {} and read the file at export.downloadPath, or firecrawl_scrape {} and read on with its offset.",
        text(&o, "id"),
        grouped(size),
        json!(call),
        json!(text(&o, "target"))
    ));
    o.into()
}

/// The arguments that name a batch and the tag that was asked for.
fn whose(id: &str, w: &Wanted) -> Obj {
    let mut o = members(json!({ "jobId": id }));
    if !w.tag.is_empty() {
        o.insert("tag".into(), w.tag.clone().into());
    }
    o
}

impl<H: Host> Session<H> {
    /// Starts the scrapes of batches that have a place.
    fn pump_batches(self: &Arc<Self>) {
        loop {
            let now = wall_ms();
            let job = self.book().take(now);
            if let Some(job) = job {
                tokio::spawn(self.clone().batch_scrape(job));
                continue;
            }
            let wakes = self.book().wakes(now);
            if let Some(at) = wakes {
                let s = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(at - now)).await;
                    s.pump_batches();
                });
            }
            return;
        }
    }

    fn batch_scrape(self: Arc<Self>, job: Job) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let r = self.host.call(post("/v2/scrape", job.body.clone())).await;
            let page = page_of("firecrawl_scrape", &r);
            let too_many = page.as_ref().is_ok_and(|v| v["metadata"]["statusCode"] == 429);
            if (too_many || r.pause_ms > 0) && self.book().refused(&job, r.pause_ms, wall_ms()) {
                self.pump_batches();
                return;
            }
            let done = page.map(|v| v.to_string()).map_err(|_| {
                let v = parsed(&r.body).unwrap_or_default();
                let error = match text_at(&v, "error") {
                    "" => format!("The scrape failed (HTTP {})", r.status),
                    said => start_of(said, 2000).to_owned(),
                };
                let code = text_at(&v, "code");
                (error, if code.is_empty() { status_code(r.status) } else { code.into() })
            });
            let done = if too_many { Err(("The site says that there are too many requests (HTTP 429).".into(), "HTTP_ERROR".into())) } else { done };
            self.book().land(&job, done, wall_ms());
            self.pump_batches();
        })
    }

    /// Answers a batch tool. `tool` is its name after "firecrawl_batch_".
    pub(super) async fn batch(self: &Arc<Self>, c: BatchCall<'_>, tool: &str, args: Obj, caller: &Caller) -> Outcome {
        let turn = match tool {
            "create" | "run" => self.batch_run(&c, args, tool == "create", caller).await,
            "status" => self.batch_status(&c, args, caller).await,
            "export" => self.batch_export(&c, &args).await,
            _ => self.batch_cancel(&c, &args),
        };
        match turn {
            Turn::Here(mut a) => {
                if c.old {
                    a.more.push(text_block(&format!("Deprecated. Use {BATCH_TOOLS}{tool} when available. Existing job IDs still work.")));
                }
                Outcome::Result(a.result())
            }
            Turn::Cloud => cloud_call(&self.host, self.cloud, self.room, c.name, c.raw).await,
        }
    }

    /// An error as the API would give it.
    fn api_error(c: &BatchCall<'_>, status: u16, message: impl Into<String>) -> Turn {
        let message = message.into();
        let body = json!({ "success": false, "error": message }).to_string();
        Turn::Here(answered(c.name, &Reply { status, body, pause_ms: 0 }).err().unwrap_or_else(|| Answer::told(message)))
    }

    /// For a batch this session does not have.
    fn elsewhere(&self, c: &BatchCall<'_>) -> Turn {
        if self.cloud == Reach::Account {
            return Turn::Cloud;
        }
        Self::api_error(c, 404, "Job not found. Batches on this machine end with the session that started them.")
    }

    fn has_batch(&self, id: &str) -> bool {
        self.book().find(id).is_some()
    }

    async fn batch_run(self: &Arc<Self>, c: &BatchCall<'_>, mut args: Obj, create: bool, caller: &Caller) -> Turn {
        let told = |s: String| Turn::Here(Answer::told(s));
        let sent = take(&mut args, "ops").map(items).unwrap_or_default();
        let export = take(&mut args, "export");
        let is_async = args.get("async").and_then(Value::as_bool);
        if export.is_some() && is_async == Some(true) {
            return told(format!(
                "export cannot be combined with async: true; wait for completion with {BATCH_TOOLS}status(wait: true) and call {BATCH_TOOLS}export."
            ));
        }
        if export.is_some() && sent.is_empty() {
            return told(format!("export requires initial ops on {BATCH_TOOLS}create."));
        }
        let mut id = text(&args, "jobId").to_owned();
        let fresh = create || id == "new";
        if !fresh && !self.has_batch(&id) {
            return self.elsewhere(c);
        }
        if let Some((i, op)) = sent.iter().enumerate().find(|(_, op)| text_at(op, "op") != "scrape") {
            let kind = text_at(op, "op");
            if !fresh {
                return Self::api_error(
                    c,
                    400,
                    format!(
                        "ops.{i}.op: this batch runs on this machine, and \"{kind}\" runs on Firecrawl Cloud. Use jobId \"new\" to run it in another batch."
                    ),
                );
            }
            let why = match self.cloud {
                Reach::Account => return Turn::Cloud,
                Reach::Off => &self.no_cloud,
                Reach::Open if !self.no_cloud.is_empty() => &self.no_cloud,
                Reach::Open => "which needs an account: set FIRECRAWL_API_KEY",
            };
            return Self::api_error(c, 400, format!("ops.{i}.op: \"{kind}\" runs on Firecrawl Cloud, {why}. This machine runs \"scrape\"."));
        }
        let now = wall_ms();
        let mut ops = vec![];
        for (i, v) in sent.iter().enumerate() {
            match op_of(v, now) {
                Ok(op) => ops.push(op),
                Err(fault) => return Self::api_error(c, 400, format!("ops.{i}.{fault}")),
            }
        }
        let count = ops.len();
        let limit = take_count(&mut args, "concurrency").min(BATCH_WORKERS);
        let first = if fresh {
            id = format!("job_{}", hex::<12>());
            match self.book().create_with_ops(&id, take(&mut args, "label").unwrap_or_default(), ops, limit, now) {
                Ok(first) => first,
                Err(CreateError::TooManyBatches) => {
                    return Self::api_error(c, 429, format!("{BATCHES_MOST} batches are still running. Wait for one, or cancel one with {BATCH_TOOLS}cancel."));
                }
                Err(CreateError::TooManyOps) => {
                    return Self::api_error(c, 400, format!("A batch has at most {} operations. Use jobId \"new\" for more.", grouped(OPS_MOST)));
                }
            }
        } else {
            let Some(first) = self.book().add(&id, ops, limit, now) else {
                return Self::api_error(c, 400, format!("A batch has at most {} operations. Use jobId \"new\" for more.", grouped(OPS_MOST)));
            };
            first
        };
        let end = first + count;
        self.pump_batches();
        let wait = !is_async.unwrap_or(count > WAITED_OPS && export.is_none());
        if wait {
            self.wait_for(&id, first, Some(end), count, WAIT_MOST, caller).await;
            if caller.gone() {
                self.book().cancel(&id, first, Some(end), wall_ms());
                return told("The batch was cancelled.".into());
            }
        }
        let mut o = Obj::new();
        let mut says = vec![];
        if let Some(e) = export {
            match self.write_export(&id, &members(e), self.room / 2).await {
                Ok(done) => {
                    o.insert("export".into(), done.json);
                    says.extend(done.says);
                }
                Err(fault) => {
                    return told(format!(
                        "Job {id} operations completed, but inline export failed: {fault}. Retry with {BATCH_TOOLS}export using jobId \"{id}\"."
                    ));
                }
            }
        }
        let w = Wanted { from: first, limit: count.max(1), data: wait && count > 0, ..Wanted::default() };
        Turn::Here(self.ops_answer(c, &id, o, says, w))
    }

    /// Waits until the operations of a batch in `first..to` have ended, for `most` at most.
    async fn wait_for(&self, id: &str, first: usize, to: Option<usize>, count: usize, most: Duration, caller: &Caller) {
        let until = Instant::now() + most;
        let (mut pause, mut last) = (2, 0);
        loop {
            let left = self.book().left(id, first, to);
            if left == 0 || caller.gone() || Instant::now() >= until {
                return;
            }
            let done = count.saturating_sub(left);
            if done > last {
                last = done;
                caller.progress(done, count, format!("{done} of {count} operations")).await;
            }
            tokio::select! {
                _ = caller.cancelled() => return,
                () = tokio::time::sleep(Duration::from_millis(pause)) => {}
            }
            pause = (pause + pause / 2).min(100);
        }
    }

    async fn batch_status(&self, c: &BatchCall<'_>, mut args: Obj, caller: &Caller) -> Turn {
        let id = text(&args, "jobId").to_owned();
        let limit = take_count(&mut args, "limit");
        if id.is_empty() {
            if limit > 100 {
                return Turn::Here(Answer::told("limit must be at most 100 when listing recent jobs without a jobId."));
            }
            return Turn::Here(self.batch_list(c, if limit == 0 { 20 } else { limit }).await);
        }
        if !self.has_batch(&id) {
            return self.elsewhere(c);
        }
        if args.get("wait") == Some(&Value::Bool(true)) {
            let ms = match take_count(&mut args, "timeoutMs") {
                0 => 15_000,
                asked => asked.clamp(100, 30_000),
            };
            let left = self.book().left(&id, 0, None);
            self.wait_for(&id, 0, None, left, Duration::from_millis(ms as u64), caller).await;
        }
        // The older tool sends the results unless it is told not to.
        let data = (c.old && c.raw.get("includeData").is_none()) || args.get("includeData") == Some(&Value::Bool(true));
        let w = Wanted {
            tag: text(&args, "tag").into(),
            offset: take_count(&mut args, "offset"),
            limit: if limit == 0 { 100 } else { limit },
            data,
            ..Wanted::default()
        };
        Turn::Here(self.ops_answer(c, &id, Obj::new(), vec![], w))
    }

    /// The batches of this session, then the account's on the Cloud.
    async fn batch_list(&self, c: &BatchCall<'_>, limit: usize) -> Answer {
        let mut jobs = self.book().list(limit, wall_ms());
        let mut says = vec![];
        if self.cloud == Reach::Account && jobs.len() < limit {
            let (block, found) = match cloud_call(&self.host, self.cloud, 0, c.name, c.raw).await {
                Outcome::Fault { message, .. } => (message, None),
                Outcome::Result(mut theirs) => {
                    let block = text_at(&theirs["content"][0], "text").to_owned();
                    let failed = theirs["isError"] == true;
                    let mut found = theirs.get_mut("structuredContent").map_or_else(|| parsed(&block).unwrap_or_default(), Value::take);
                    let theirs = found.get_mut("jobs").filter(|_| !failed).map(Value::take);
                    (block, theirs)
                }
            };
            match found {
                Some(theirs) => {
                    let room = limit - jobs.len();
                    jobs.extend(items(theirs).into_iter().take(room));
                }
                None if block.is_empty() => says.push("Firecrawl Cloud did not list its batches".into()),
                None => says.push(format!("Firecrawl Cloud did not list its batches: {}", start_of(&block, 300))),
            }
        }
        let total = jobs.len();
        let mut used = SAYS_ROOM;
        let over = jobs.iter().position(|j| {
            used += j.to_string().len() + 1;
            self.room > 0 && used > self.room
        });
        jobs.truncate(over.map_or(total, |n| n.max(1)));
        if jobs.len() < total {
            says.push(format!("These are the newest {} of {total} batches: more do not fit in one answer.", jobs.len()));
        }
        let mut o = members(json!({ "success": true }));
        if !says.is_empty() {
            o.insert("notice".into(), says.join(" ").into());
        }
        o.insert("jobs".into(), jobs.into());
        Answer::shown(o.into(), output_of("firecrawl_batch_status"), true)
    }

    fn page(&self, id: &str, w: &Wanted) -> Option<batch::Page> {
        self.book().find(id).map(|b| b.page(w, wall_ms()))
    }

    /// Finishes an answer about a batch with the operations that were asked for and have room.
    fn ops_answer(&self, c: &BatchCall<'_>, id: &str, o: Obj, mut says: Vec<String>, mut w: Wanted) -> Answer {
        let status = c.name.ends_with("_status");
        let used = json!(o).to_string().len() + SAYS_ROOM + 1500;
        w.room = if self.room == 0 { 0 } else { self.room.saturating_sub(used).max(4000) };
        let Some(mut page) = self.page(id, &w) else { return Answer::told("Job not found.") };
        // Its state can be long as well, when it has many tags.
        let state = page.job.to_string().len();
        if w.room > 0 && state > 1500 {
            w.room = (w.room + 1500).saturating_sub(state).max(4000);
            page = self.page(id, &w).unwrap_or(page);
        }
        let n = page.ops.len();
        let next = w.offset + n;
        if w.data && page.left > 0 {
            let mut again = whose(id, &w);
            again.insert("wait".into(), true.into());
            again.insert("includeData".into(), true.into());
            says.push(format!("{} of {} operations are still to end. Get their results with {BATCH_TOOLS}status {}.", page.left, page.total, json!(again)));
        }
        let long = |op: &Value| n == 1 && w.room > 0 && op.to_string().len() > w.room;
        let ops: Vec<Value> = page.ops.into_iter().map(|op| if long(&op) { cut_op(op, id, &w, &mut says) } else { op }).collect();
        if page.cut {
            let mut rest = whose(id, &w);
            if w.data {
                rest.insert("includeData".into(), true.into());
            }
            rest.insert("offset".into(), (w.from + next).into());
            says.push(format!(
                "These are operations {} to {}: more do not fit in one answer. Read on with {BATCH_TOOLS}status {}.",
                w.from + w.offset + 1,
                w.from + next,
                json!(rest)
            ));
        }
        let mut out = members(json!({ "success": true }));
        if !says.is_empty() {
            out.insert("notice".into(), says.join(" ").into());
        }
        out.insert("job".into(), page.job);
        out.insert("ops".into(), ops.into());
        out.extend(o);
        if status {
            let more = next < page.total;
            let pagination = json!({
                "offset": w.offset,
                "limit": if page.cut { n } else { w.limit },
                "total": page.total,
                "hasMore": more,
                "nextOffset": more.then_some(next),
            });
            out.insert("pagination".into(), pagination);
            out.insert("exports".into(), page.exports.into());
        }
        let tool = c.name.rsplit('_').next().unwrap_or_default();
        Answer::shown(out.into(), output_of(&format!("{BATCH_TOOLS}{tool}")), true)
    }

    async fn batch_export(&self, c: &BatchCall<'_>, args: &Obj) -> Turn {
        let id = text(args, "jobId");
        if !self.has_batch(id) {
            return self.elsewhere(c);
        }
        let done = match self.write_export(id, args, self.room).await {
            Ok(w) => w,
            Err(fault) => return Self::api_error(c, 400, fault),
        };
        let mut o = members(json!({ "success": true }));
        if let Some(says) = done.says {
            o.insert("notice".into(), says.into());
        }
        o.insert("export".into(), done.json);
        self.with_job(o, id, "firecrawl_batch_export")
    }

    /// Finishes an answer with the state of its batch.
    fn with_job(&self, mut o: Obj, id: &str, tool: &str) -> Turn {
        if let Some(b) = self.book().find(id) {
            o.insert("job".into(), b.json(wall_ms()));
        }
        Turn::Here(Answer::shown(o.into(), output_of(tool), true))
    }

    /// Writes an export to a file that only this user can read, and describes it. The text is in the
    /// description if it fits in `room` bytes and was not declined.
    async fn write_export(&self, id: &str, options: &Obj, room: usize) -> Result<Written, String> {
        let kind = FORMATS.iter().find(|f| f.name == text(options, "format")).unwrap_or(&MARKDOWN);
        let columns = options.get("columns").cloned().map(j::items).unwrap_or_default();
        let mut columns: Vec<String> = columns.iter().map(|c| c.as_str().unwrap_or_default().to_owned()).collect();
        if let Some(k) = columns.iter().find(|k| !COLUMNS.contains(&k.as_str())) {
            return Err(format!("columns: there is no column {}. The columns are {}.", json!(k), COLUMNS.join(", ")));
        }
        if columns.is_empty() {
            columns = COLUMNS.map(Into::into).to_vec();
        }
        let tag = text(options, "tag");
        let all = text(options, "status") == "all";
        let now = wall_ms();
        // Snapshot under lock so serialization and file I/O never block other batch tasks or Tokio workers.
        let (snapshot, places) = {
            let book = self.book();
            let b = book.find(id).ok_or("Job not found.")?;
            let wanted = |o: &Op| (all || o.state == batch::State::Completed) && (tag.is_empty() || o.tag == tag);
            let places: Vec<usize> = (0..b.ops.len()).filter(|&k| wanted(&b.ops[k])).collect();
            (b.clone(), places)
        };
        let rows = places.len();
        let name = format!("{id}.{}", kind.ending);
        let export_id = format!("exp_{}", hex::<12>());
        let folder = self.temp.join(format!("firecrawl-{export_id}"));
        let path = folder.join(&name);
        let (folder_bg, path_bg) = (folder.clone(), path.clone());
        let bytes = tokio::task::spawn_blocking(move || {
            let bytes = export_bytes(&snapshot, &places, kind, &columns, now);
            save(&folder_bg, &path_bg, &bytes).map_err(|e| format!("cannot write {}: {}", path_bg.display(), why(&e)))?;
            Ok::<Vec<u8>, String>(bytes)
        })
        .await
        .map_err(|_| "export task failed".to_owned())??;
        let mut o = json!({
            "id": export_id,
            "jobId": id,
            "format": kind.name,
            "contentType": kind.mime,
            "filename": name,
            "bytes": bytes.len(),
            "rowCount": rows,
            "tag": or_null(tag),
            "downloadPath": path.display().to_string(),
            "downloadUrl": url::Url::from_file_path(&path).map(String::from).unwrap_or_default(),
            "createdAt": batch::iso(now),
        });
        self.book().exported(id, o.clone(), now);
        let done = |json, says| Ok(Written { json, says });
        if !kind.is_text || options.get("inline") == Some(&Value::Bool(false)) {
            return done(o, None);
        }
        let content = String::from_utf8_lossy(&bytes);
        if room > 0 && escaped_len(&content) + 3000 > room {
            let says = format!(
                "The export has {} bytes, too many for an answer. Read the file at export.downloadPath, narrow it with tag or columns, or read the results with {BATCH_TOOLS}status {{\"jobId\":\"{id}\",\"includeData\":true}}.",
                grouped(bytes.len())
            );
            return done(o, Some(says));
        }
        o["encoding"] = "utf8".into();
        o["content"] = content.into();
        done(o, None)
    }

    fn batch_cancel(&self, c: &BatchCall<'_>, args: &Obj) -> Turn {
        let id = text(args, "jobId");
        if !self.has_batch(id) {
            return self.elsewhere(c);
        }
        let cancelled = self.book().cancel(id, 0, None, wall_ms());
        self.with_job(members(json!({ "success": true, "cancelledOps": cancelled })), id, "firecrawl_batch_cancel")
    }
}
