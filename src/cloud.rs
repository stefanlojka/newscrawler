//! Firecrawl cloud fallback, as in Firecrawl Local: a page this machine could not get is retried
//! through the Firecrawl API, keyless unless FIRECRAWL_API_KEY is set.

use crate::api::{self, Fault, Fields, ScrapeSpec, Scraped};
use crate::fetch::{VERSION, body_text};
use crate::login::Saved;
use crate::net::{Net, NetError, Request, Response};
use crate::private::kept_here;
use crate::text::{env, one_line};
use reqwest::Method;
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// What may be asked of Firecrawl's cloud, and as whom.
#[derive(Clone, Debug)]
pub struct CloudCfg {
    /// Whether everything may go there that this program cannot do, or only searches.
    pub on: bool,
    pub search: bool,
    /// FIRECRAWL_API_URL and FIRECRAWL_API_KEY. Empty for those of the saved login, if there is one.
    pub base: String,
    pub key: String,
}

impl Default for CloudCfg {
    fn default() -> Self {
        CloudCfg { on: true, search: true, base: String::new(), key: String::new() }
    }
}

const CLOUD_BASE: &str = "https://api.firecrawl.dev";

impl CloudCfg {
    /// FIRECRAWL_CLOUD read the way Local reads it: unset means on, and a value that is not understood
    /// means off, since whoever set it wanted less than everything.
    pub fn from_env() -> CloudCfg {
        let raw = env("FIRECRAWL_CLOUD").unwrap_or_default().to_lowercase();
        let (on, search) = match raw.as_str() {
            "" | "on" | "auto" | "fallback" | "true" | "1" | "yes" | "enabled" | "enable" => (true, true),
            "search" | "search-only" => (false, true),
            "off" | "false" | "0" | "none" | "no" | "disabled" | "disable" => (false, false),
            _ => {
                eprintln!("FIRECRAWL_CLOUD={} is not a setting newscrawler knows (off, search or auto), so the cloud stays off.", one_line(&raw));
                (false, false)
            }
        };
        CloudCfg { on, search, base: env("FIRECRAWL_API_URL").unwrap_or_default(), key: env("FIRECRAWL_API_KEY").unwrap_or_default() }
    }

    /// These settings with the saved login where they say nothing themselves.
    fn signed_in(&self, saved: &Saved) -> CloudCfg {
        let its_base = without_slash(if saved.base.is_empty() { CLOUD_BASE } else { &saved.base });
        let base = without_slash(if self.base.is_empty() { its_base } else { &self.base });
        // A saved key goes nowhere but to the API that gave it.
        let key = match (self.key.as_str(), base == its_base) {
            ("", true) => &saved.key,
            (own, _) => own,
        };
        CloudCfg { base: base.into(), key: key.into(), ..*self }
    }
}

pub fn without_slash(s: &str) -> &str {
    s.trim_end_matches('/')
}

pub fn text_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The options of a scrape that the cloud is asked for: what this program could not get, in the
/// formats it would have made. A caller's headers are for the site, so they stay here.
fn cloud_body(url: &str, spec: &ScrapeSpec) -> String {
    let mut o = Fields::default();
    o.text("url", url);
    o.texts("formats", &spec.formats.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
    o.flag("onlyMainContent", spec.only_main_content);
    if !spec.include_tags.is_empty() {
        o.texts("includeTags", &spec.include_tags);
    }
    if !spec.exclude_tags.is_empty() {
        o.texts("excludeTags", &spec.exclude_tags);
    }
    o.text("origin", ORIGIN);
    o.object()
}

/// One request to the cloud. `key` is empty for a caller without an account.
pub struct CloudCall {
    pub method: Method,
    /// With its query.
    pub target: String,
    pub content_type: String,
    pub body: Vec<u8>,
    pub key: String,
    pub origin: String,
    pub accept: &'static str,
    pub timeout: Duration,
}

impl Default for CloudCall {
    fn default() -> Self {
        CloudCall {
            method: Method::POST,
            target: String::new(),
            content_type: "application/json".into(),
            body: vec![],
            key: String::new(),
            origin: String::new(),
            accept: "*/*",
            timeout: Duration::from_secs(120),
        }
    }
}

const ORIGIN: &str = concat!("newscrawler@rust-", env!("CARGO_PKG_VERSION"));
const CLOUD_ANSWER_MAX: usize = 268_435_456;
pub const SIGN_IN_HINT: &str = "Run `newscrawler login`, or set FIRECRAWL_API_KEY.";

/// The program's way to Firecrawl's cloud, apart from its way to sites. Requests that may hold the
/// API key go over TLS 1.3 or not at all.
pub struct Cloud {
    pub cfg: CloudCfg,
    net: Net,
    /// The file with the login. It is read each time, so that signing in helps a server that is running
    /// already.
    login: Option<PathBuf>,
}

/// Whether a status can mean that a caller without an account wanted too much.
pub fn refuses(status: u16) -> bool {
    matches!(status, 401 | 402 | 403 | 429)
}

/// Why a request for `path` may not be passed on, if it may not.
pub fn no_passage(path: &str, cfg: &CloudCfg) -> Option<Fault> {
    let plain = path.to_ascii_lowercase().replace("%2e", ".").replace("%2f", "/").replace("%5c", "/").replace('\\', "/");
    if plain.split('/').any(|p| p == "." || p == "..") {
        return Some(api::bad("The path may not contain '.' or '..' segments."));
    }
    if cfg.on || (cfg.search && (path == "/v2/search" || path.starts_with("/v2/search/"))) {
        return None;
    }
    Some(Fault::new(
        "CLOUD_ONLY",
        format!(
            "{path} runs on Firecrawl cloud, and FIRECRAWL_CLOUD is set so that it is not passed on. Unset it, or set it to auto, to pass these requests on."
        ),
    ))
}

/// The first 100 visible ASCII characters of `s`.
pub fn visible_only(s: &str) -> String {
    s.chars().filter(char::is_ascii_graphic).take(100).collect()
}

/// What the cloud said to a caller without an account, with what to do about it here. It writes
/// for people who call it themselves. Refusals with another reason stay as they are.
pub fn with_sign_in(status: u16, body: Vec<u8>) -> Vec<u8> {
    let Ok(v @ Value::Object(_)) = serde_json::from_slice::<Value>(&body) else { return body };
    let error = text_at(&v, "error");
    let low = error.to_ascii_lowercase();
    let about = status == 401
        || v.get("signup_url").is_some()
        || v.get("signupUrl").is_some()
        || ["keyless", "api key", "unauthorized", "authenticate with"].iter().any(|w| low.contains(w));
    if !about || error.is_empty() {
        return body;
    }
    let said = if low.contains("alexandria") && low.contains("api key") {
        "Data providers need a free Firecrawl account."
    } else {
        error[..low.find("then authenticate with").unwrap_or(error.len())].trim()
    };
    let run = if said.contains("http") { "\n\nOr run" } else { " Run" };
    let mut o = Fields::default();
    for (name, value) in v.as_object().into_iter().flatten() {
        if name == "error" {
            o.text(name, &format!("{said}{run} `newscrawler login`, which signs you in with your browser and saves the key."));
        } else {
            o.raw(name, &value.to_string());
        }
    }
    o.object().into_bytes()
}

impl Cloud {
    pub fn new(cfg: CloudCfg, net: Net, login: Option<PathBuf>) -> Cloud {
        Cloud { cfg, net, login }
    }

    /// As whom requests go now.
    pub fn signed_in(&self) -> CloudCfg {
        let asks = self.cfg.key.is_empty() || self.cfg.base.is_empty();
        self.cfg.signed_in(&if asks { Saved::read(self.login.as_deref()) } else { Saved::default() })
    }

    pub fn net(&self) -> &Net {
        &self.net
    }

    /// Sends a request to the cloud at `base`, unless it names an address that is none of its business.
    /// This is the only way there.
    pub async fn send(&self, base: &str, c: CloudCall) -> Result<Response, Fault> {
        if let Some(why) = kept_here(self.net.names(), &c.target, &c.content_type, &c.body).await {
            return Err(Fault::new("BLOCKED_TARGET", why));
        }
        let has_body = !c.body.is_empty() || c.method == Method::POST;
        let mut req = Request::new(c.method, format!("{base}{}", c.target), c.timeout, CLOUD_ANSWER_MAX);
        req.body = c.body;
        let mut headers = vec![
            ("x-origin", if c.origin.is_empty() { ORIGIN.to_owned() } else { c.origin }),
            ("User-Agent", format!("newscrawler/{VERSION}")),
            ("Accept", c.accept.to_owned()),
        ];
        if has_body && !c.content_type.is_empty() {
            headers.push(("Content-Type", c.content_type));
        }
        if !c.key.is_empty() {
            headers.push(("Authorization", format!("Bearer {}", c.key)));
        }
        for (name, value) in headers {
            req.set(name, &value).map_err(|_| api::bad("FIRECRAWL_API_KEY or a header has a character that a header cannot hold."))?;
        }
        self.net.send(&req).await.map_err(|e: NetError| Fault::new("CLOUD_ERROR", format!("could not reach Firecrawl cloud: {e}")))
    }

    /// POSTs JSON to the cloud and gives back what it answered, or its refusal in words that help here.
    async fn post(&self, cfg: &CloudCfg, target: &str, body: String, timeout: Duration) -> Result<Value, Fault> {
        let call = CloudCall { target: target.into(), body: body.into_bytes(), key: cfg.key.clone(), timeout, ..CloudCall::default() };
        let mut r = self.send(&cfg.base, call).await?;
        let status = r.status;
        let v: Value = serde_json::from_str(&body_text(&mut r).unwrap_or_default()).unwrap_or(Value::Null);
        if r.is_ok() && v.is_object() {
            return Ok(v);
        }
        let reason = one_line(text_at(&v, "error").lines().next().unwrap_or_default());
        let error = if cfg.key.is_empty() && refuses(status) {
            let link = [text_at(&v, "signupUrl"), text_at(&v, "signup_url")].into_iter().find(|l| !l.is_empty());
            let or = link.map(|l| format!(" Or sign up at {}", one_line(l))).unwrap_or_default();
            let reason = if reason.is_empty() { status.to_string() } else { reason };
            format!("Firecrawl cloud needs a sign-in for this ({reason}). {SIGN_IN_HINT}{or}")
        } else if status == 401 {
            format!("Firecrawl rejected the key ({reason}). It may have been rotated or revoked. Run `newscrawler login` again, or update FIRECRAWL_API_KEY.")
        } else if reason.is_empty() {
            format!("Firecrawl cloud returned {status}")
        } else {
            format!("Firecrawl cloud returned {status}: {reason}")
        };
        Err(Fault::new("CLOUD_ERROR", error))
    }

    /// POST /v2/scrape on Firecrawl cloud.
    pub async fn scrape(&self, url: &str, spec: &ScrapeSpec) -> Scraped {
        let v = match self.post(&self.signed_in(), "/v2/scrape", cloud_body(url, spec), Duration::from_secs(120)).await {
            Ok(v) => v,
            Err(f) => return Scraped::Failed(f),
        };
        let Some(data) = v.get("data") else { return Scraped::Failed(Fault::new("CLOUD_ERROR", "Firecrawl cloud sent no data")) };
        let mut notes = vec![];
        if !spec.headers.is_empty() {
            notes.push("Your request headers were not sent to Firecrawl cloud, which fetched this page.".to_owned());
        }
        Scraped::Document(api::annotated(&data.to_string(), "firecrawl-cloud", &notes))
    }

    /// Runs a command that only the cloud can: `target` and `body` as its API takes them. Answers the
    /// whole reply as JSON, marked with where it came from.
    async fn ask(&self, what: &str, needs_account: bool, target: &str, mut body: Fields, seconds: u64) -> Result<String, Fault> {
        if no_passage(target, &self.cfg).is_some() {
            return Err(Fault::new("CLOUD_ONLY", format!("{what} on Firecrawl cloud, and FIRECRAWL_CLOUD is set so that this is not passed on.")));
        }
        let whom = self.signed_in();
        if needs_account && whom.key.is_empty() {
            return Err(Fault::new(
                "UNAUTHORIZED",
                format!("{what} on Firecrawl cloud and needs a free account. {SIGN_IN_HINT} The same call works after that."),
            ));
        }
        body.text("origin", ORIGIN);
        let v = self.post(&whom, target, body.object(), Duration::from_secs(seconds)).await?;
        Ok(api::annotated(&v.to_string(), "firecrawl-cloud", &[]))
    }

    pub async fn search(&self, query: &str, limit: u64) -> Result<String, Fault> {
        let mut o = Fields::default();
        o.text("query", query);
        o.number("limit", limit.clamp(1, 50));
        self.ask("Web search runs", false, "/v2/search", o, 60).await
    }

    /// One call to a data provider, or to the catalogue of them. `options` is JSON.
    async fn data(&self, what: &str, needs_account: bool, provider: &str, capability: &str, options: &str) -> Result<String, Fault> {
        let mut call = Fields::default();
        call.text("provider", provider);
        call.text("capability", capability);
        call.raw("options", options);
        let mut o = Fields::default();
        o.raw("alexandria", &format!("[{}]", call.object()));
        self.ask(what, needs_account, "/v2/scrape", o, 190).await
    }

    pub async fn find_tools(&self, query: &str, limit: u64) -> Result<String, Fault> {
        let mut o = Fields::default();
        o.text("query", query);
        o.number("limit", limit);
        self.data("The catalogue of data providers is", false, "firecrawl", "find-tools", &o.object()).await
    }

    pub async fn provider(&self, provider: &str, capability: &str, options: &str) -> Result<String, Fault> {
        self.data("Data providers run", true, provider, capability, options).await
    }
}
