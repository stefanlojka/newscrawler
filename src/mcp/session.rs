//! The protocol: JSON-RPC messages, one per line, on stdin and stdout.

use super::answer::Answer;
use super::args::{HIDDEN_HOST_SAYS, checked_args, host_hidden};
use super::batch::Batches;
use super::batch_calls::{BATCH_TOOLS, BatchCall, JOB_TOOLS};
use super::catalog::{Place, Reach, about, tool, tool_list};
use super::hosted::cloud_call;
use super::json::{members, text, type_name};
use crate::api::{Reply, Request};
use crate::cloud::text_at;
use crate::text::why;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::time::Instant;

/// The program around the server.
pub trait Host: Send + Sync + 'static {
    /// Answers an API call as `newscrawler serve` would.
    fn call(&self, r: Request) -> impl Future<Output = Reply> + Send;
    /// Sends one JSON-RPC message to Firecrawl's hosted MCP server, with the account's key if there
    /// is one. The body comes back as it was sent: JSON or an event stream.
    fn hosted(&self, message: String) -> impl Future<Output = Reply> + Send;
    /// Converts a file on this machine. `options` is what /v2/parse takes, and so is the reply.
    fn parse(&self, path: &str, content_type: &str, options: &str) -> impl Future<Output = Reply> + Send;
    /// Whether only this machine or its network knows the host of `url`.
    fn is_private(&self, url: &str) -> impl Future<Output = bool> + Send;
}

/// What a tools/call is answered with.
pub enum Outcome {
    Result(Value),
    /// A JSON-RPC error.
    Fault {
        code: i64,
        message: String,
    },
}

/// The revisions of the protocol this server speaks. The last is what it answers with when a client
/// asks for another.
const REVISIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Longer lines are skipped: no call to these tools comes near.
pub const LINE_MOST: usize = 16 << 20;
/// Tool calls that run at once; the rest wait.
const CALLS_MOST: usize = 32;
/// Calls that may wait.
const WAITING_MOST: usize = 1000;
/// How long calls may still run when the client has closed its side.
const LAST_CALLS: Duration = Duration::from_secs(60);

const KEPT_MOST: usize = 8;
const KEPT_BYTES: usize = 64 << 20;
const KEPT_TIME: Duration = Duration::from_secs(15 * 60);

/// Long results that were cut, for a while, so that reading on asks for nothing again.
#[derive(Default)]
pub struct Shelf {
    kept: VecDeque<(String, String, Instant)>,
}

impl Shelf {
    /// Drops what is too old, and the oldest until the rest fits.
    fn trim(&mut self) {
        let mut bytes: usize = self.kept.iter().map(|k| k.1.len()).sum();
        while let Some((_, json, at)) = self.kept.front() {
            if self.kept.len() <= KEPT_MOST && bytes <= KEPT_BYTES && at.elapsed() <= KEPT_TIME {
                break;
            }
            bytes -= json.len();
            self.kept.pop_front();
        }
    }

    pub fn keep(&mut self, key: String, v: Value) {
        self.kept.retain(|k| k.0 != key);
        self.kept.push_back((key, v.to_string(), Instant::now()));
        self.trim();
    }

    pub fn find(&mut self, key: &str) -> Option<Value> {
        self.trim();
        self.kept.iter().find(|k| k.0 == key).and_then(|k| serde_json::from_str(&k.1).ok())
    }
}

/// Lines for the client, and at last nothing.
type Out = mpsc::Sender<Option<String>>;

/// A call that is running or waiting.
struct Open {
    id: Value,
    /// Whether the client no longer wants its answer, or has gone.
    stopped: AtomicBool,
    /// Wakes waiters immediately when cancelled.
    notify: Notify,
}

/// The client that a running tool answers.
pub struct Caller {
    call: Arc<Open>,
    /// What the client wants progress reported under, if it does.
    token: Option<Value>,
    out: Out,
}

impl Caller {
    /// Resolves as soon as the client cancels this call or shuts down.
    pub async fn cancelled(&self) {
        if self.gone() {
            return;
        }
        let notified = self.call.notify.notified();
        if self.gone() {
            return;
        }
        notified.await;
    }

    /// Tells it how far the call is. `total` 0 means not known.
    pub async fn progress(&self, done: usize, total: usize, message: String) {
        let Some(token) = self.token.as_ref().filter(|_| !self.gone()) else { return };
        let mut params = json!({ "progressToken": token, "progress": done });
        if total > 0 {
            params["total"] = total.into();
        }
        params["message"] = message.into();
        say(&self.out, json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": params })).await;
    }

    pub fn gone(&self) -> bool {
        self.call.stopped.load(SeqCst)
    }

    #[cfg(test)]
    pub fn of(gone: bool) -> Caller {
        Caller { call: Arc::new(Open { id: Value::Null, stopped: gone.into(), notify: Notify::new() }), token: None, out: mpsc::channel(1).0 }
    }
}

/// Queues one message for the client.
async fn say(out: &Out, message: Value) {
    let _ = out.send(Some(message.to_string())).await;
}

async fn say_result(out: &Out, id: &Value, result: Value) {
    say(out, json!({ "jsonrpc": "2.0", "id": id, "result": result })).await;
}

async fn say_error(out: &Out, id: &Value, code: i64, message: &str) {
    say(out, json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })).await;
}

/// How to serve.
pub struct ServeOptions {
    /// This program's version.
    pub version: String,
    /// About how many bytes an answer may have; 0 for any number.
    pub max_bytes: usize,
    pub cloud: Reach,
    /// Why nothing goes to Firecrawl Cloud, when `cloud` is `Off`: the rest of the sentence
    /// "firecrawl_search runs on Firecrawl Cloud, ".
    pub no_cloud: String,
}

pub struct Session<H> {
    pub host: H,
    version: String,
    /// How many bytes an answer may have; 0 for any number.
    pub(super) room: usize,
    pub(super) cloud: Reach,
    pub(super) no_cloud: String,
    /// The folder for temporary files.
    pub(super) temp: PathBuf,
    shelf: Mutex<Shelf>,
    book: Mutex<Batches>,
    calls: Mutex<Vec<Arc<Open>>>,
    places: Semaphore,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes a call off the list when it is over, however it ended.
struct Listed<H: Host>(Arc<Session<H>>, Arc<Open>);

impl<H: Host> Drop for Listed<H> {
    fn drop(&mut self) {
        locked(&self.0.calls).retain(|c| !Arc::ptr_eq(c, &self.1));
    }
}

impl<H: Host> Session<H> {
    pub fn new(host: H, o: ServeOptions) -> Arc<Session<H>> {
        Arc::new(Session {
            host,
            version: o.version,
            room: o.max_bytes,
            cloud: o.cloud,
            no_cloud: o.no_cloud,
            temp: std::env::temp_dir(),
            shelf: Mutex::default(),
            book: Mutex::default(),
            calls: Mutex::default(),
            places: Semaphore::new(CALLS_MOST),
        })
    }

    pub(super) fn shelf(&self) -> MutexGuard<'_, Shelf> {
        locked(&self.shelf)
    }

    pub(super) fn book(&self) -> MutexGuard<'_, Batches> {
        locked(&self.book)
    }

    /// Answers one message, or starts a tool call.
    async fn receive(self: &Arc<Self>, out: &Out, m: Value) {
        if !m.is_object() {
            return say_error(out, &Value::Null, -32600, "Invalid Request: a message is a JSON object").await;
        }
        if m.get("jsonrpc").is_some_and(|v| v.as_str() != Some("2.0")) {
            let id = m.get("id").filter(|i| i.is_number() || i.is_string()).unwrap_or(&Value::Null);
            return say_error(out, id, -32600, "Invalid Request: jsonrpc must be \"2.0\"").await;
        }
        let id = m.get("id").filter(|i| i.is_number() || i.is_string());
        let params = m.get("params").unwrap_or(&Value::Null);
        let Some(method) = m.get("method") else {
            // An answer to something this server never asked is none of its business.
            if m.get("result").is_none() && m.get("error").is_none() {
                say_error(out, id.unwrap_or(&Value::Null), -32600, "Invalid Request: there is no method").await;
            }
            return;
        };
        let Some(method) = method.as_str() else {
            return say_error(out, id.unwrap_or(&Value::Null), -32600, "Invalid Request: method must be a string").await;
        };
        let Some(id) = id else {
            if m.get("id").is_some() {
                say_error(out, &Value::Null, -32600, "Invalid Request: an id is a string or a number").await;
            } else if let ("notifications/cancelled", Some(which)) = (method, params.get("requestId")) {
                locked(&self.calls).iter().filter(|c| c.id == *which).for_each(|c| {
                    c.stopped.store(true, SeqCst);
                    c.notify.notify_waiters();
                });
            }
            return;
        };
        match method {
            "initialize" => say_result(out, id, self.hello(text_at(params, "protocolVersion"))).await,
            "ping" => say_result(out, id, json!({})).await,
            "tools/list" => say_result(out, id, tool_list(self.cloud)).await,
            "tools/call" => self.call_tool(out, id, params).await,
            _ => say_error(out, id, -32601, "Method not found").await,
        }
    }

    fn hello(&self, asked: &str) -> Value {
        let revision = REVISIONS.iter().find(|r| **r == asked).unwrap_or(&REVISIONS[REVISIONS.len() - 1]);
        json!({
            "protocolVersion": revision,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "firecrawl", "title": "Firecrawl", "version": self.version },
            "instructions": about(self.cloud),
        })
    }

    async fn call_tool(self: &Arc<Self>, out: &Out, id: &Value, params: &Value) {
        let name = text_at(params, "name").to_owned();
        if name.is_empty() {
            return say_error(out, id, -32602, "Invalid tools/call request: params.name must be the name of a tool").await;
        }
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        if !args.is_object() {
            let says = format!("Invalid tools/call request: params.arguments must be an object, and is {}", type_name(&args));
            return say_error(out, id, -32602, &says).await;
        }
        let call = Arc::new(Open { id: id.clone(), stopped: false.into(), notify: Notify::new() });
        let fits = {
            let mut calls = locked(&self.calls);
            let fits = calls.len() < WAITING_MOST;
            if fits {
                calls.push(call.clone());
            }
            fits
        };
        if !fits {
            let says = format!("More than {WAITING_MOST} calls are waiting. Send this one again when others have been answered.");
            return say_result(out, id, Answer::refused("too_many_calls", says).result()).await;
        }
        let token = params["_meta"].get("progressToken").filter(|t| t.is_string() || t.is_number()).cloned();
        let caller = Caller { call: call.clone(), token, out: out.clone() };
        let listed = Listed(self.clone(), call);
        tokio::spawn(async move {
            let s = &listed.0;
            let _place = tokio::select! {
                _ = caller.cancelled() => return,
                permit = s.places.acquire() => permit,
            };
            if caller.gone() {
                return;
            }
            let done = s.run(&name, args, &caller).await;
            if caller.gone() {
                return;
            }
            match done {
                Outcome::Result(v) => say_result(&caller.out, &caller.call.id, v).await,
                Outcome::Fault { code, message } => say_error(&caller.out, &caller.call.id, code, &message).await,
            }
        });
    }

    /// Runs one tool.
    pub(super) async fn run(self: &Arc<Self>, name: &str, args: Value, caller: &Caller) -> Outcome {
        if host_hidden(&args) {
            return Outcome::Result(Answer::refused("invalid_input", HIDDEN_HOST_SAYS).result());
        }
        let old = name.strip_prefix(JOB_TOOLS);
        let found = old.map_or_else(|| tool(name), |t| tool(&format!("{BATCH_TOOLS}{t}")));
        // A provider's data is the Cloud's, also when it is asked for in the way of older versions.
        let provider = name == "firecrawl_scrape" && args.get("alexandria").is_some();
        let Some(here) = found.filter(|t| t.place == Place::Here && !provider) else {
            let forward = match self.cloud {
                Reach::Account => true,
                Reach::Open => !provider && found.is_some_and(|t| t.place == Place::Open),
                Reach::Off => false,
            };
            if forward {
                return tokio::select! {
                    _ = caller.cancelled() => Outcome::Result(Answer::told("The call was cancelled.").result()),
                    res = cloud_call(&self.host, self.cloud, self.room, name, &args) => res,
                };
            }
            if found.is_none() {
                return Outcome::Fault { code: -32601, message: format!("MCP error -32601: Unknown tool: {name}") };
            }
            let why = if self.no_cloud.is_empty() { "which needs an account: set FIRECRAWL_API_KEY" } else { &self.no_cloud };
            return Outcome::Result(Answer::refused("CLOUD_ONLY", format!("{name} runs on Firecrawl Cloud, {why}.")).result());
        };
        let bad_args = |wrong: &str| Outcome::Fault {
            code: -32602,
            message: format!(
                "MCP error -32602: Tool '{name}' parameter validation failed: {wrong}. Please check the parameter types and values according to the tool's schema."
            ),
        };
        let checked = match checked_args(&here.input, args.clone()) {
            Ok(v) => members(v),
            Err(wrong) => return bad_args(&wrong),
        };
        if let Some(t) = here.name.strip_prefix(BATCH_TOOLS) {
            return self.batch(BatchCall { name, old: old.is_some(), raw: &args }, t, checked, caller).await;
        }
        let done = match name {
            "firecrawl_scrape" if text(&checked, "url").is_empty() => return bad_args("root: Provide a url"),
            "firecrawl_crawl" => self.crawl(checked, caller).await,
            "firecrawl_scrape" => tokio::select! {
                _ = caller.cancelled() => Err(Answer::told("The scrape was cancelled.")),
                res = self.scrape(checked) => res,
            },
            "firecrawl_map" => tokio::select! {
                _ = caller.cancelled() => Err(Answer::told("The map was cancelled.")),
                res = self.map(checked) => res,
            },
            "firecrawl_check_crawl_status" => tokio::select! {
                _ = caller.cancelled() => Err(Answer::told("The call was cancelled.")),
                res = self.crawl_status(checked) => res,
            },
            _ => tokio::select! {
                _ = caller.cancelled() => Err(Answer::told("The call was cancelled.")),
                res = self.parse(checked) => res,
            },
        };
        Outcome::Result(done.unwrap_or_else(|a| a).result())
    }

    /// How many calls the client still wants an answer to.
    fn wanted(&self) -> usize {
        locked(&self.calls).iter().filter(|c| !c.stopped.load(SeqCst)).count()
    }

    /// Serves until `input` closes. Gives back the exit code.
    pub async fn serve(self: Arc<Self>, input: impl AsyncRead + Unpin, output: impl AsyncWrite + Send + Unpin + 'static) -> u8 {
        let (out, queue) = mpsc::channel(256);
        let writer = tokio::spawn(write_all(queue, output));
        let mut lines = Lines(BufReader::with_capacity(65_536, input));
        let code = loop {
            match lines.next().await {
                Ok(Line::Text(b)) => {
                    for m in messages(&out, &b).await {
                        self.receive(&out, m).await;
                    }
                }
                Ok(Line::TooLong) => {
                    let says = format!("Invalid Request: a message has at most {} MB", LINE_MOST >> 20);
                    say_error(&out, &Value::Null, -32600, &says).await;
                }
                Ok(Line::End) => break 0,
                Err(e) => {
                    eprintln!("mcp: cannot read from stdin: {}", why(&e));
                    break 1;
                }
            }
        };
        let until = Instant::now() + LAST_CALLS;
        while self.wanted() > 0 && !out.is_closed() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        locked(&self.calls).iter().for_each(|c| {
            c.stopped.store(true, SeqCst);
            c.notify.notify_waiters();
        });
        let _ = out.send(None).await;
        let _ = writer.await;
        code
    }
}

/// The messages in a line: one, or each of an array.
async fn messages(out: &Out, line: &[u8]) -> Vec<Value> {
    let Ok(s) = std::str::from_utf8(line) else {
        say_error(out, &Value::Null, -32700, "Parse error: this line is not valid UTF-8").await;
        return vec![];
    };
    if s.trim().is_empty() {
        return vec![];
    }
    match serde_json::from_str(s) {
        Err(_) => say_error(out, &Value::Null, -32700, "Parse error: this line is not JSON").await,
        Ok(Value::Array(a)) if a.is_empty() => say_error(out, &Value::Null, -32600, "Invalid Request: the array is empty").await,
        Ok(Value::Array(a)) => return a,
        Ok(v) => return vec![v],
    }
    vec![]
}

/// Writes every message out, until there are no more or nobody reads them.
async fn write_all(mut queue: mpsc::Receiver<Option<String>>, mut output: impl AsyncWrite + Unpin) {
    while let Some(Some(mut line)) = queue.recv().await {
        line.push('\n');
        if output.write_all(line.as_bytes()).await.is_err() || (queue.is_empty() && output.flush().await.is_err()) {
            return;
        }
    }
    let _ = output.flush().await;
}

enum Line {
    Text(Vec<u8>),
    TooLong,
    End,
}

/// Cuts the input into lines.
struct Lines<R>(BufReader<R>);

impl<R: AsyncRead + Unpin> Lines<R> {
    async fn next(&mut self) -> std::io::Result<Line> {
        let (mut line, mut any, mut long) = (vec![], false, false);
        loop {
            let b = self.0.fill_buf().await?;
            let end = memchr::memchr(b'\n', b);
            let part = &b[..end.unwrap_or(b.len())];
            let done = end.is_some() || b.is_empty();
            any |= !b.is_empty();
            long |= line.len() + part.len() > LINE_MOST;
            if long {
                line = vec![];
            } else {
                line.extend_from_slice(part);
            }
            let used = part.len() + usize::from(end.is_some());
            self.0.consume(used);
            if done {
                return Ok(if long {
                    Line::TooLong
                } else if any {
                    Line::Text(line)
                } else {
                    Line::End
                });
            }
        }
    }
}
