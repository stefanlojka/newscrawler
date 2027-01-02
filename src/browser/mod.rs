//! Pages that build their content with JavaScript, loaded in the Chrome, Edge, Brave or Chromium that is
//! on this machine.

#[cfg(unix)]
mod pipe;
#[cfg_attr(not(unix), allow(dead_code))]
mod proxy;
#[cfg(test)]
mod tests;

#[cfg(any(unix, test))]
use crate::api::{self, is_same_site};
use crate::fetch::Headers;
use crate::net::Net;
use std::sync::Arc;
use std::time::Duration;

#[cfg(unix)]
use {
    pipe::Running,
    proxy::Proxy,
    serde_json::{Value, json},
    std::collections::HashSet,
    std::path::PathBuf,
    tokio::sync::{Mutex, Semaphore, mpsc},
    tokio::time::Instant,
    url::Url,
};

/// The most pages that are open at once: each takes the memory of a browser tab.
#[cfg(unix)]
const PAGES_MAX: usize = 4;

/// How long it may take to start: on a busy computer that is long.
#[cfg(unix)]
const STARTS_MAX: Duration = Duration::from_secs(60);

/// After so long a browser that did not start is tried again.
#[cfg(unix)]
const FAILED_FOR: Duration = Duration::from_secs(300);
/// A page is done when it has asked for nothing for so long.
#[cfg(unix)]
const QUIET: Duration = Duration::from_millis(500);
/// Some never stop asking. After their own content is there, they get so much longer.
#[cfg(unix)]
const AFTER_LOAD: Duration = Duration::from_secs(8);
/// For what has to be said and read at the end.
#[cfg(unix)]
const AT_THE_END: Duration = Duration::from_secs(5);

/// Which pages are loaded in the browser.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum When {
    #[default]
    Never,
    /// Those that lack their content without it.
    Needed,
    Always,
}

impl When {
    /// What the user calls it.
    pub fn named(name: &str) -> Option<When> {
        match name.to_lowercase().as_str() {
            "never" | "off" => Some(When::Never),
            "auto" => Some(When::Needed),
            "always" => Some(When::Always),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            When::Never => "never",
            When::Needed => "auto",
            When::Always => "always",
        }
    }
}

/// A page as the browser had it in the end.
#[derive(Debug)]
pub struct Rendered {
    pub url: String,
    pub status: u16,
    pub html: String,
}

/// What a page is asked for with.
pub struct Asked<'a> {
    pub url: &'a str,
    pub headers: &'a Headers,
    /// Whether the headers are for this site.
    pub named: bool,
    pub timeout: Duration,
    /// How much longer to wait once it is done.
    pub wait: Duration,
}

/// Whether a header of the caller goes along with a request that a page makes.
#[cfg(any(unix, test))]
fn goes_along(name: &str, asked: &Asked, to: &str) -> bool {
    (asked.named && is_same_site(asked.url, to)) || !api::is_private_header(name)
}

/// Where browsers of this kind are.
#[cfg(unix)]
fn places() -> Vec<PathBuf> {
    if let Some(p) = crate::text::env("NEWSCRAWLER_BROWSER") {
        return vec![p.into()];
    }
    let mut all = vec![];
    if cfg!(target_os = "macos") {
        let home = crate::text::env("HOME").map(PathBuf::from).unwrap_or_default();
        for name in ["Google Chrome", "Chromium", "Microsoft Edge", "Brave Browser"] {
            for base in [PathBuf::from("/Applications"), home.join("Applications")] {
                all.push(base.join(format!("{name}.app/Contents/MacOS/{name}")));
            }
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).filter(|d| d.is_absolute()).collect();
    for name in ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "microsoft-edge", "brave-browser"] {
        all.extend(dirs.iter().map(|d| d.join(name)));
    }
    all
}

/// The browser that runs, or why it did not start, and when.
#[cfg(unix)]
type Started = Result<Arc<Open>, (String, Instant)>;

pub struct Browser {
    when: When,
    #[cfg(unix)]
    net: Arc<Net>,
    /// The User-Agent.
    #[cfg(unix)]
    agent: String,
    #[cfg(unix)]
    places: Semaphore,
    /// The browser, once a page needed it, or why there is none.
    #[cfg(unix)]
    running: Mutex<Option<Started>>,
}

/// The browser and its two ways to the network.
#[cfg(unix)]
struct Open {
    browser: Running,
    closed: Proxy,
    open: Proxy,
}

impl Browser {
    /// It goes where `net` may go, and says that it is `agent`.
    #[cfg_attr(not(unix), allow(unused_variables))]
    pub fn new(when: When, net: Arc<Net>, agent: String) -> Browser {
        Browser {
            when,
            #[cfg(unix)]
            net,
            #[cfg(unix)]
            agent,
            #[cfg(unix)]
            places: Semaphore::new(PAGES_MAX),
            #[cfg(unix)]
            running: Mutex::new(None),
        }
    }

    pub fn when(&self) -> When {
        self.when
    }
}

#[cfg(not(unix))]
impl Browser {
    pub async fn load(&self, _asked: &Asked<'_>) -> Result<Rendered, String> {
        Err("newscrawler can't use a browser on Windows yet".into())
    }
}

#[cfg(unix)]
impl Browser {
    async fn running(&self) -> Result<Arc<Open>, String> {
        let mut r = self.running.lock().await;
        match &*r {
            Some(Ok(b)) if !b.browser.is_gone() => return Ok(b.clone()),
            Some(Err((why, at))) if at.elapsed() < FAILED_FOR => return Err(why.clone()),
            _ => {}
        }
        let made = self.start().await.map(Arc::new);
        // One that ended is started again, but one that can't start would keep each page waiting.
        *r = Some(made.clone().map_err(|why| (why, Instant::now())));
        made
    }

    async fn start(&self) -> Result<Open, String> {
        let program = places().into_iter().find(|p| p.is_file());
        let program = program.ok_or("no Chrome, Edge, Brave or Chromium was found; NEWSCRAWLER_BROWSER can name one")?;
        let proxy = |open| Proxy::start(self.net.clone(), open);
        let (closed, open) = tokio::try_join!(proxy(false), proxy(true)).map_err(|e| crate::text::why(&e))?;
        let failed = |why: String| format!("{} did not start: {why}", program.display());
        let browser = Running::start(&program).map_err(failed)?;
        let nothing = json!({});
        match tokio::time::timeout(STARTS_MAX, browser.call("", "Browser.getVersion", &nothing)).await {
            Ok(Ok(_)) => Ok(Open { browser, closed, open }),
            Ok(Err(why)) => Err(failed(why)),
            Err(_) => Err(failed("it does not answer".into())),
        }
    }

    /// Loads a page, and gives back what is there when it is done.
    pub async fn load(&self, asked: &Asked<'_>) -> Result<Rendered, String> {
        let _place = self.places.acquire().await.map_err(|e| e.to_string())?;
        let open = self.running().await?;
        // Only a page that is on this network itself may ask it for things.
        let inside = self.net.is_open() && crate::private::is_private_url(self.net.names(), asked.url).await;
        let proxy = if inside { &open.open } else { &open.closed };
        let b = &open.browser;
        // Not with disposeOnDetach: Chrome 159 then does not end when this program has.
        let made = json!({"proxyServer": proxy.address, "proxyBypassList": "<-loopback>"});
        let context = Context { b, id: b.call("", "Target.createBrowserContext", &made).await?["browserContextId"].clone() };
        let end = Instant::now() + asked.timeout;
        let done = tokio::time::timeout(asked.timeout + AT_THE_END, in_context(b, &self.agent, asked, &context.id, end)).await;
        done.unwrap_or_else(|_| Err("it took too long".into()))
    }
}

/// What one page has for itself: its cookies, its storage and its way to the network. All of it goes with
/// this value, also when nobody waits for the page any more.
#[cfg(unix)]
struct Context<'a> {
    b: &'a Running,
    id: Value,
}

#[cfg(unix)]
impl Drop for Context<'_> {
    fn drop(&mut self) {
        drop(self.b.send("", "Target.disposeBrowserContext", &json!({"browserContextId": self.id})));
    }
}

#[cfg(unix)]
async fn in_context(b: &Running, agent: &str, asked: &Asked<'_>, context: &Value, end: Instant) -> Result<Rendered, String> {
    let no_files = json!({"behavior": "deny", "browserContextId": context});
    b.call("", "Browser.setDownloadBehavior", &no_files).await?;
    let target = b.call("", "Target.createTarget", &json!({"url": "about:blank", "browserContextId": context})).await?;
    let attached = b.call("", "Target.attachToTarget", &json!({"targetId": target["targetId"], "flatten": true})).await?;
    let session = attached["sessionId"].as_str().ok_or("it opened no page")?;
    let mut events = b.events(session);
    let done = in_page(b, agent, asked, session, target["targetId"].as_str().unwrap_or_default(), &mut events, end).await;
    b.forget(session);
    done
}

/// What is known of a page while it loads.
#[cfg(unix)]
struct Loading<'a> {
    b: &'a Running,
    asked: &'a Asked<'a>,
    session: &'a str,
    /// The page itself and not a frame in it.
    frame: &'a str,
    out: HashSet<String>,
    /// Whether the page itself has come. Before that, what loads is the blank page it starts from.
    answered: bool,
    status: u16,
    content_type: String,
    loaded: Option<Instant>,
    /// Since when nothing is on its way.
    quiet: Instant,
    failed: Option<String>,
}

#[cfg(unix)]
impl Loading<'_> {
    fn say(&self, method: &str, params: &Value) {
        // Whether it was of use shows in what comes.
        drop(self.b.send(self.session, method, params));
    }

    /// Lets a request of the page go, or not.
    fn passes(&self, p: &Value) {
        let id = &p["requestId"];
        if matches!(p["resourceType"].as_str(), Some("Image" | "Media" | "Font")) {
            return self.say("Fetch.failRequest", &json!({"requestId": id, "errorReason": "BlockedByClient"}));
        }
        let url = p["request"]["url"].as_str().unwrap_or_default();
        let mine: Vec<&(String, String)> = self.asked.headers.iter().filter(|(n, _)| goes_along(n, self.asked, url)).collect();
        if mine.is_empty() {
            return self.say("Fetch.continueRequest", &json!({"requestId": id}));
        }
        let theirs = p["request"]["headers"].as_object().into_iter().flatten();
        let mut all: Vec<Value> =
            theirs.filter(|(n, _)| !mine.iter().any(|(m, _)| m.eq_ignore_ascii_case(n))).map(|(n, v)| json!({"name": n, "value": v})).collect();
        all.extend(mine.iter().map(|(n, v)| json!({"name": n, "value": v})));
        self.say("Fetch.continueRequest", &json!({"requestId": id, "headers": all}));
    }

    fn take(&mut self, e: &Value) {
        let p = &e["params"];
        let id = || p["requestId"].as_str().unwrap_or_default().to_owned();
        match e["method"].as_str().unwrap_or_default() {
            "Fetch.requestPaused" => self.passes(p),
            "Network.requestWillBeSent" => _ = self.out.insert(id()),
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.out.remove(&id());
                if self.out.is_empty() {
                    self.quiet = Instant::now();
                }
            }
            "Network.responseReceived" if p["type"] == "Document" && p["frameId"] == self.frame => {
                self.answered = true;
                self.status = p["response"]["status"].as_u64().and_then(|s| u16::try_from(s).ok()).unwrap_or(200);
                self.content_type = p["response"]["mimeType"].as_str().unwrap_or_default().to_owned();
            }
            // It may go elsewhere by itself, which starts all anew.
            "Page.frameStartedLoading" if p["frameId"] == self.frame => self.loaded = None,
            "Page.loadEventFired" if self.answered => self.loaded = Some(Instant::now()),
            "Page.javascriptDialogOpening" => self.say("Page.handleJavaScriptDialog", &json!({"accept": false})),
            "Inspector.targetCrashed" => self.failed = Some("the page crashed".into()),
            _ => {}
        }
    }

    /// When to look at it, unless something happens before.
    fn done_at(&self, end: Instant) -> Instant {
        let Some(loaded) = self.loaded else { return end };
        let still = loaded + AFTER_LOAD;
        if self.out.is_empty() { (self.quiet.max(loaded) + QUIET).min(still).min(end) } else { still.min(end) }
    }
}

#[cfg(unix)]
async fn in_page(
    b: &Running,
    agent: &str,
    asked: &Asked<'_>,
    session: &str,
    frame: &str,
    events: &mut mpsc::UnboundedReceiver<Value>,
    end: Instant,
) -> Result<Rendered, String> {
    let agent = json!({"userAgent": agent, "acceptLanguage": "en-US,en;q=0.9"});
    let ready = [
        ("Page.enable", json!({})),
        ("Network.enable", json!({})),
        ("Network.setUserAgentOverride", agent),
        ("Network.setBypassServiceWorker", json!({"bypass": true})),
        ("Fetch.enable", json!({"patterns": [{"urlPattern": "*"}]})),
    ];
    for (method, params) in &ready {
        b.call(session, method, params).await?;
    }
    let now = Instant::now();
    let mut l = Loading {
        b,
        asked,
        session,
        frame,
        out: HashSet::new(),
        answered: false,
        status: 200,
        content_type: String::new(),
        loaded: None,
        quiet: now,
        failed: None,
    };
    let mut going = b.send(session, "Page.navigate", &json!({"url": asked.url}));
    let mut gone = false;
    loop {
        tokio::select! {
            biased;
            e = events.recv() => match e {
                Some(e) => l.take(&e),
                None => return Err("the browser ended".into()),
            },
            went = &mut going, if !gone => {
                gone = true;
                let went = went.unwrap_or_else(|_| Err("the browser ended".into()))?;
                if let Some(why) = went["errorText"].as_str().filter(|w| !w.is_empty()) {
                    return Err(why.to_owned());
                }
            }
            () = tokio::time::sleep_until(l.done_at(end)) => break,
        }
        if let Some(why) = l.failed.take() {
            return Err(why);
        }
    }
    if !gone {
        return Err("it took too long".into());
    }
    let until = (Instant::now() + asked.wait).min(end);
    while let Ok(Some(e)) = tokio::time::timeout_at(until, events.recv()).await {
        l.take(&e);
    }
    if !(l.content_type.is_empty() || l.content_type.contains("html")) {
        return Err(format!("the page became something else ({})", l.content_type));
    }
    let root = b.call(session, "DOM.getDocument", &json!({"depth": 0})).await?;
    let html = b.call(session, "DOM.getOuterHTML", &json!({"nodeId": root["root"]["nodeId"]})).await?;
    let url =
        root["root"]["documentURL"].as_str().filter(|u| Url::parse(u).is_ok_and(|u| api::is_web(&u))).ok_or("the page went somewhere that is not the web")?;
    Ok(Rendered { url: url.to_owned(), status: l.status, html: html["outerHTML"].as_str().unwrap_or_default().to_owned() })
}
