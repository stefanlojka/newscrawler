//! `newscrawler serve`: the Firecrawl v2 API, for SDKs and tools that speak it.

use crate::api::{self, Call, Caller, Config, Fault, Gate, Jobs, Landed, Reply, Request, Step, Support, Task, fault_reply};
use crate::cloud::{Cloud, CloudCall, no_passage, refuses, visible_only, with_sign_in};
use crate::crawl::{run_map, run_task};
use crate::fetch::{VERSION, plain_body};
use crate::login::random;
use crate::scrape::{Tools, document_json, read_call, scrape_page};
use crate::text::why;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::CONTENT_TYPE;
use hyper::{Method, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::future::Future;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

/// Scrapes that may run at once for callers, and as many again for crawls and batches.
const SERVE_WORKERS: usize = 32;
const CONNECTIONS_MAX: usize = 1024;
/// The largest request that is read, and how long it may take to come.
const REQUEST_MAX: usize = 67_108_864;
const REQUEST_TIME: Duration = Duration::from_secs(120);

/// Milliseconds since 1970, for the times in a job's status.
pub fn wall_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What the API says and supports here.
pub fn api_config() -> Config {
    let of = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    Config {
        version: VERSION.into(),
        support: Support {
            formats: of(&["markdown", "html", "rawHtml", "links", "rawBase64"]),
            options: of(&["headers", "includeTags", "excludeTags", "samePageLinks"]),
        },
        ..Config::new(random())
    }
}

/// Answers API calls, and runs the crawls and batches that they start.
pub struct Desk {
    pub config: Config,
    gate: Gate,
    pub tools: Tools,
    pub cloud: Arc<Cloud>,
    jobs: Mutex<Jobs>,
    calls: Semaphore,
    errands: Semaphore,
    epoch_ms: u64,
    started: Instant,
}

fn failed(code: &str, error: impl Into<String>) -> Reply {
    fault_reply(&Fault::new(code, error))
}

/// Ensures that if a spawned errand panics, the job does not hang forever with an in-flight task.
struct ErrandGuard {
    desk: Arc<Desk>,
    id: String,
    task: Option<Task>,
}

impl Drop for ErrandGuard {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            let now = self.desk.now_ms();
            self.desk.jobs().landed(&self.id, &task, Landed::Failed(Fault::new("INTERNAL_ERROR", "Task aborted unexpectedly.")), String::new(), now);
            self.desk.pump(&self.id);
        }
    }
}

impl Desk {
    pub fn new(tools: Tools, cloud: Arc<Cloud>, gate: Gate) -> Arc<Desk> {
        let config = api_config();
        let jobs = Mutex::new(Jobs::new(config.clone()));
        Arc::new(Desk {
            config,
            gate,
            tools,
            cloud,
            jobs,
            calls: Semaphore::new(SERVE_WORKERS),
            errands: Semaphore::new(SERVE_WORKERS),
            epoch_ms: wall_ms(),
            started: Instant::now(),
        })
    }

    /// Monotonic wall-clock milliseconds so timestamps stay RFC 3339 while rate limits cannot stall on NTP steps.
    fn now_ms(&self) -> u64 {
        self.epoch_ms.saturating_add(self.started.elapsed().as_millis() as u64)
    }

    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts what job `id` wants done, and comes back to it when its crawl delay or a pause is over.
    fn pump(self: &Arc<Self>, id: &str) {
        loop {
            let now = self.now_ms();
            let step = self.jobs().next(id, now);
            match step {
                Step::Fetch(task) => _ = tokio::spawn(self.clone().errand(id.to_owned(), task)),
                Step::Wait { ms } => {
                    if !self.jobs().wakes(id, now + ms, now) {
                        return;
                    }
                    let (desk, id) = (self.clone(), id.to_owned());
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        desk.pump(&id);
                    });
                    return;
                }
                Step::Busy | Step::Done => return,
            }
        }
    }

    /// One task of a crawl or batch.
    fn errand(self: Arc<Self>, id: String, task: Task) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let mut guard = ErrandGuard { desk: self.clone(), id: id.clone(), task: Some(task.clone()) };
            let _place = self.errands.acquire().await;
            let Some(spec) = self.jobs().page_spec(&id).map(Arc::new) else {
                guard.task = None;
                return;
            };
            let b = run_task(&self.tools, &task, &spec, false).await;
            guard.task = None;
            let now = self.now_ms();
            let later = if b.pause_ms > 0 { self.jobs().put_off(&id, &task, b.pause_ms, now) } else { self.jobs().once_more(&id, &task, &b.landed, now) };
            if !later {
                let json = b.page.map(|l| document_json(&task.url, &spec, &l.got)).unwrap_or_default();
                self.jobs().landed(&id, &task, b.landed, json, self.now_ms());
            }
            self.pump(&id);
        })
    }

    /// Answers one API call, running what it asks for.
    pub async fn answer(self: &Arc<Self>, r: &Request) -> Reply {
        self.run(read_call(&self.config, r), &r.path).await
    }

    async fn run(self: &Arc<Self>, call: Call, path: &str) -> Reply {
        match call {
            Call::Reply(reply) => reply,
            Call::Scrape { url, spec } => {
                let _place = self.calls.acquire().await;
                let spec = Arc::new(spec);
                let got = scrape_page(&self.tools, &self.cloud, &url, &spec).await;
                api::scrape_reply(&url, &spec, &got)
            }
            Call::Map { crawl, search, mut warnings } => {
                let _place = self.calls.acquire().await;
                let links = run_map(&self.tools, *crawl, &search, &mut warnings, false).await;
                api::map_reply(&links, &warnings)
            }
            Call::Job(call) => {
                let (reply, started) = self.jobs().handle(call, self.now_ms());
                if let Some(id) = started {
                    self.pump(&id);
                }
                reply
            }
            Call::Forward => api::not_served(path),
        }
    }

    /// Passes a request that this program does not serve on to the cloud, and its answer back.
    async fn pass_on(&self, method: Method, r: &Request, h: &Head, body: Bytes) -> Answer {
        if let Some(f) = no_passage(&r.path, &self.cloud.cfg) {
            return fault_reply(&f).into();
        }
        let from_page = !h.caller.origin.is_empty() || api::from_elsewhere(&h.caller.fetch_site);
        if from_page && !api::is_json_type(&h.content_type) {
            return failed("CROSS_SITE_REQUEST", "newscrawler does not pass requests from web pages on to Firecrawl cloud. Call it from a program.").into();
        }
        if !matches!(h.coding.trim().to_ascii_lowercase().as_str(), "" | "identity") {
            return failed("UNSUPPORTED_CONTENT_TYPE", "Send this request without Content-Encoding. newscrawler reads what it passes on to Firecrawl cloud.")
                .into();
        }
        let whom = self.cloud.signed_in();
        // With a token set, the caller's bearer is that token, which is nobody else's business.
        let key = match (whom.key.is_empty(), self.gate.token.is_empty()) {
            (false, _) => whom.key,
            (true, true) => api::bearer(&h.caller.authorization).to_owned(),
            (true, false) => String::new(),
        };
        let keyless = key.is_empty();
        let call = CloudCall {
            method,
            target: if r.query.is_empty() { r.path.clone() } else { format!("{}?{}", r.path, r.query) },
            content_type: h.content_type.clone(),
            body: body.into(),
            key,
            origin: visible_only(&h.origin_name),
            timeout: Duration::from_secs(190),
            ..CloudCall::default()
        };
        let mut r = match self.cloud.send(&whom.base, call).await {
            Ok(r) => r,
            Err(f) => return fault_reply(&f).into(),
        };
        let Some(mut body) = plain_body(&mut r) else {
            return failed("CLOUD_ERROR", "Firecrawl cloud's answer is damaged.").into();
        };
        if keyless && refuses(r.status) {
            body = with_sign_in(r.status, body);
        }
        Answer { status: r.status, content_type: r.header("content-type"), body: body.into() }
    }

    async fn serve(self: Arc<Self>, req: hyper::Request<Incoming>) -> Answer {
        let h = Head::of(&req);
        if let Some(no) = self.gate.refusal(&h.caller) {
            return no.into();
        }
        let method = req.method().clone();
        if ![Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE].contains(&method) {
            return failed("METHOD_NOT_ALLOWED", "This server does not take this method.").into();
        }
        let mut r = Request {
            method: method.to_string(),
            path: req.uri().path().to_owned(),
            query: req.uri().query().unwrap_or_default().to_owned(),
            body: String::new(),
            host: if h.caller.host.is_empty() { "localhost".into() } else { h.caller.host.clone() },
        };
        let body = match tokio::time::timeout(REQUEST_TIME, Limited::new(req.into_body(), REQUEST_MAX).collect()).await {
            Ok(Ok(b)) => b.to_bytes(),
            Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => {
                return failed("PAYLOAD_TOO_LARGE", format!("A request may have {} MB at most.", REQUEST_MAX >> 20)).into();
            }
            _ => return failed("BAD_REQUEST", "The request did not come whole.").into(),
        };
        let trimmed = if r.path.len() > 1 { r.path.strip_suffix('/').unwrap_or(&r.path) } else { &r.path };
        let needs_text_body = method == Method::POST && matches!(trimmed, "/v2/scrape" | "/v1/scrape" | "/v2/map" | "/v2/crawl" | "/v2/batch/scrape");
        if needs_text_body {
            r.body = String::from_utf8_lossy(&body).into_owned();
        }
        match read_call(&self.config, &r) {
            Call::Forward => self.pass_on(method, &r, &h, body).await,
            call => self.run(call, &r.path).await.into(),
        }
    }
}

/// What the headers of a request say.
struct Head {
    caller: Caller,
    content_type: String,
    coding: String,
    origin_name: String,
}

impl Head {
    fn of(req: &hyper::Request<Incoming>) -> Head {
        let get = |name: &str| req.headers().get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default();
        Head {
            caller: Caller { host: get("host"), origin: get("origin"), fetch_site: get("sec-fetch-site"), authorization: get("authorization") },
            content_type: get("content-type"),
            coding: get("content-encoding"),
            origin_name: get("x-origin"),
        }
    }
}

/// An answer to an HTTP request.
struct Answer {
    status: u16,
    content_type: String,
    body: Bytes,
}

impl From<Reply> for Answer {
    fn from(r: Reply) -> Self {
        Answer { status: r.status, content_type: "application/json".into(), body: r.body.into() }
    }
}

impl Answer {
    fn response(self) -> Response<Full<Bytes>> {
        let mut out = Response::new(Full::new(self.body));
        *out.status_mut() = hyper::StatusCode::from_u16(self.status).unwrap_or(hyper::StatusCode::BAD_GATEWAY);
        if let Ok(v) = self.content_type.parse() {
            out.headers_mut().insert(CONTENT_TYPE, v);
        }
        out
    }
}

pub struct ServeConfig {
    /// An IP address or "localhost".
    pub host: String,
    pub port: u16,
    pub gate: Gate,
}

/// The address that `--host` names.
fn bind_address(host: &str) -> Result<IpAddr, String> {
    let name = host.trim().trim_matches(['[', ']']);
    let name = if name.eq_ignore_ascii_case("localhost") { "127.0.0.1" } else { name };
    name.parse().map_err(|_| format!("--host {host}: give an IP address of this machine, or 0.0.0.0 for all of them"))
}

/// The port of a server that has just stopped can stay taken for a moment, so one that is taken is
/// tried again for a second.
async fn listen(at: SocketAddr) -> Result<TcpListener, String> {
    let mut tries = 20;
    loop {
        match TcpListener::bind(at).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == ErrorKind::AddrInUse && tries > 0 => tries -= 1,
            Err(e) => return Err(format!("could not listen on {at}: {}", why(&e))),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn serve_api(o: ServeConfig, tools: Tools, cloud: Arc<Cloud>) -> Result<(), String> {
    let ip = bind_address(&o.host)?;
    if !ip.is_loopback() && o.gate.token.is_empty() {
        return Err(format!(
            "other machines can reach {ip}, so callers need a token. Start it with --token TOKEN or set FIRECRAWL_LOCAL_TOKEN, or leave out --host to serve this machine alone."
        ));
    }
    let at = SocketAddr::new(ip, o.port);
    let mut gate = o.gate;
    let unnamed = gate.hosts.is_empty();
    if !ip.is_unspecified() {
        gate.hosts.push(if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() });
    }
    let listener = listen(at).await?;
    let bound = listener.local_addr().unwrap_or(at);
    let desk = Desk::new(tools, cloud, gate);
    eprintln!("newscrawler {VERSION} serving the Firecrawl v2 API on http://{bound}");
    if ip.is_unspecified() && unnamed {
        eprintln!("Callers on other machines are refused until you name this one, as in --allowed-host my-server.local or --allowed-host 192.0.2.10.");
    }
    let places = Arc::new(Semaphore::new(CONNECTIONS_MAX));
    loop {
        let place = places.clone().acquire_owned().await;
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            // Out of file handles, or a caller that hung up at once: the next one may do better.
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
        };
        let desk = desk.clone();
        tokio::spawn(async move {
            let _place = place;
            let service = hyper::service::service_fn(move |req| {
                let desk = desk.clone();
                async move { Ok::<_, Infallible>(desk.serve(req).await.response()) }
            });
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(60));
            // A caller that hangs up is no concern of the server's.
            let _ = http.serve_connection(TokioIo::new(stream), service).await;
        });
    }
}

/// Serves until killed.
pub async fn cmd_serve(o: ServeConfig, tools: Tools, cloud: Arc<Cloud>) -> u8 {
    if let Err(why) = serve_api(o, tools, cloud).await {
        eprintln!("serve: {why}");
        return 1;
    }
    0
}
