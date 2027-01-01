//! A browser that runs, and the talk with it: JSON over two pipes (the Chrome DevTools Protocol), which
//! nobody else can reach. When the pipes close, because this program ended, the browser ends too.

use crate::workdir::{GroupKill, WorkDir};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};

/// A message that is longer ends the browser: no page is worth that much memory.
const MESSAGE_MAX: usize = 128 << 20;
/// It usually quits in half a second, but takes several when the computer is busy.
const QUITS_MAX: Duration = Duration::from_secs(10);
/// Starts the browser, which reads from file 3 and writes to file 4, and removes its profile after it. The
/// shell does that, as this program may have been killed by then.
const SCRIPT: &str = r#"dir=$1; shift; "$@" 3<&0 4>&1 </dev/null >/dev/null 2>&1; exec <&- >&-; rm -rf -- "$dir""#;

type Answer = Result<Value, String>;

/// Who waits for what.
#[derive(Default, Debug)]
struct Waiting {
    answers: HashMap<u64, oneshot::Sender<Answer>>,
    /// The events of each page, by its session.
    events: HashMap<String, mpsc::UnboundedSender<Value>>,
}

#[derive(Debug)]
struct Shared {
    waiting: Mutex<Waiting>,
    gone: AtomicBool,
}

impl Shared {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub struct Running {
    shared: Arc<Shared>,
    to: mpsc::UnboundedSender<Vec<u8>>,
    next: AtomicU64,
    child: Child,
    /// Its profile. It goes after the browser.
    _profile: WorkDir,
}

impl Drop for Running {
    fn drop(&mut self) {
        // One that is killed leaves files behind, so it is asked first.
        drop(self.send("", "Browser.close", &json!({})));
        if !self.ends_within(QUITS_MAX) {
            drop(GroupKill(self.child.id()));
            self.ends_within(QUITS_MAX);
        }
    }
}

/// How to start it. It is not one that the user sees or has used: no window, a profile of its own that is
/// empty, and no talk with its maker's servers or with devices nearby.
const HOW: [&str; 18] = [
    "--headless=new",
    "--remote-debugging-pipe",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--disable-extensions",
    "--disable-sync",
    "--disable-quic",
    "--disable-features=DialMediaRouteProvider,MediaRouter,OptimizationHints,Translate",
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--force-webrtc-ip-handling-policy",
    "--mute-audio",
    "--password-store=basic",
    "--use-mock-keychain",
    // Until a page has a proxy of its own, nothing can be reached.
    "--proxy-server=http://127.0.0.1:9",
];

impl Running {
    pub fn start(program: &Path) -> Result<Running, String> {
        let profile = WorkDir::create("browser")?;
        let mut c = Command::new("/bin/sh");
        // In a group of its own, Ctrl-C does not reach the shell before it is done.
        c.process_group(0).args(["-c", SCRIPT, "sh"]).arg(&profile.0).arg(program).args(HOW);
        c.arg(format!("--user-data-dir={}", profile.0.display())).arg("about:blank");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let mut child = c.spawn().map_err(|e| crate::text::why(&e))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return Err("it has no pipes".into()) };
        let (to, mut messages) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(m) = messages.recv().await {
                if stdin.write_all(&m).await.is_err() {
                    return;
                }
            }
        });
        let shared = Arc::new(Shared { waiting: Mutex::default(), gone: AtomicBool::new(false) });
        tokio::spawn(listen(stdout, shared.clone()));
        Ok(Running { shared, to, next: AtomicU64::new(1), child, _profile: profile })
    }

    fn ends_within(&mut self, time: Duration) -> bool {
        let end = std::time::Instant::now() + time;
        while matches!(self.child.try_wait(), Ok(None)) {
            if std::time::Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    pub fn is_gone(&self) -> bool {
        self.shared.gone.load(Ordering::SeqCst)
    }

    /// Sends a command, and gives back where its answer will be.
    pub fn send(&self, session: &str, method: &str, params: &Value) -> oneshot::Receiver<Answer> {
        let (tell, answer) = oneshot::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.shared.waiting().answers.insert(id, tell);
        let mut m = json!({"id": id, "method": method, "params": params});
        if !session.is_empty() {
            m["sessionId"] = session.into();
        }
        let mut line = m.to_string().into_bytes();
        line.push(0);
        if self.is_gone() || self.to.send(line).is_err() {
            self.shared.waiting().answers.remove(&id);
        }
        answer
    }

    pub async fn call(&self, session: &str, method: &str, params: &Value) -> Answer {
        self.send(session, method, params).await.unwrap_or_else(|_| Err("the browser ended".into()))
    }

    /// The events of a page from here on.
    pub fn events(&self, session: &str) -> mpsc::UnboundedReceiver<Value> {
        let (tell, events) = mpsc::unbounded_channel();
        self.shared.waiting().events.insert(session.to_owned(), tell);
        events
    }

    pub fn forget(&self, session: &str) {
        self.shared.waiting().events.remove(session);
    }
}

/// The next message, without the zero at its end.
async fn message(from: &mut BufReader<ChildStdout>) -> Option<Vec<u8>> {
    let mut m = Vec::new();
    loop {
        let part = from.fill_buf().await.ok().filter(|p| !p.is_empty())?;
        let end = memchr::memchr(0, part);
        let n = end.unwrap_or(part.len());
        m.extend_from_slice(&part[..n]);
        from.consume(n + usize::from(end.is_some()));
        if end.is_some() {
            return Some(m);
        }
        if m.len() > MESSAGE_MAX {
            return None;
        }
    }
}

async fn listen(stdout: ChildStdout, shared: Arc<Shared>) {
    let mut from = BufReader::with_capacity(1 << 16, stdout);
    while let Some(m) = message(&mut from).await {
        let Ok(mut v) = serde_json::from_slice::<Value>(&m) else { continue };
        let mut w = shared.waiting();
        if let Some(id) = v["id"].as_u64() {
            if let Some(tell) = w.answers.remove(&id) {
                let error = v["error"]["message"].as_str().map(str::to_owned);
                let _ = tell.send(error.map_or_else(|| Ok(v["result"].take()), Err));
            }
        } else if let Some(to) = v["sessionId"].as_str().and_then(|s| w.events.get(s)) {
            let _ = to.send(v);
        }
    }
    shared.gone.store(true, Ordering::SeqCst);
    // Whoever still waits learns that nothing will come.
    *shared.waiting() = Waiting::default();
}
