//! Fetching a page: a browser's headers, redirects, a second try for HTML alone, compressed bodies,
//! and Retry-After.

use crate::api::{self, Fault};
use crate::charset;
use crate::net::{Names, Net, NetError, Request, Response};
use reqwest::Method;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};
use url::Url;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The User-Agent, unless the caller has another.
pub const UA: &str = concat!(
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36 Newscrawler/",
    env!("CARGO_PKG_VERSION")
);
/// Pages may come as markdown. Some sites answer 404 to any request that says so.
const ACCEPT_PAGE: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,text/markdown;q=0.9,*/*;q=0.8";
const ACCEPT_HTML: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
pub const MAX_BODY: usize = 33_554_432;
const MAX_UNPACKED: usize = MAX_BODY * 2;

pub type Headers = [(String, String)];

/// The program's way to sites.
pub struct Web {
    net: Arc<Net>,
    /// The caller's User-Agent, in place of this program's own.
    agent: Option<String>,
}

/// Headers that say how the request itself is framed or coded. A caller's would break it.
fn ours_to_set(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "host" | "content-length" | "transfer-encoding" | "connection" | "accept-encoding" | "expect" | "te" | "upgrade")
}

/// How long until `deadline`.
pub fn left_until(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

pub const HOPS_MAX: usize = 10;

impl Web {
    pub fn new(net: Arc<Net>, agent: Option<String>) -> Web {
        Web { net, agent }
    }

    pub fn names(&self) -> &Names {
        self.net.names()
    }

    /// A GET with a browser's headers. The caller's `headers` replace ours of the same name.
    fn request(&self, url: &str, timeout: Duration, accept: &str, headers: &Headers) -> Request {
        let mut req = Request::new(Method::GET, wire_url(url), timeout, MAX_BODY);
        let agent = self.agent.as_deref().unwrap_or(UA);
        let own = [("User-Agent", agent), ("Accept", accept), ("Accept-Language", "en-US,en;q=0.9"), ("Accept-Encoding", "gzip")];
        let theirs = headers.iter().filter(|(n, _)| !ours_to_set(n)).map(|(n, v)| (n.as_str(), v.as_str()));
        for (name, value) in own.into_iter().chain(theirs) {
            // What cannot be a header was refused when the call was read.
            let _ = req.set(name, value);
        }
        req
    }

    /// One GET, without its redirects.
    pub async fn get(&self, url: &str, timeout: Duration) -> Result<Response, NetError> {
        self.net.send(&self.request(url, timeout, ACCEPT_HTML, &[])).await
    }

    /// GET with up to 10 redirects. Like Local, an https page may redirect to http.
    pub async fn fetch(&self, url: &str, timeout: Duration) -> Result<Response, NetError> {
        self.send_until(self.request(url, timeout, ACCEPT_HTML, &[]), Instant::now() + timeout, true, &mut false).await
    }

    /// Sends a GET, following up to 10 redirects when `follow`, all of it by `deadline`. The reply's
    /// `url` says where it ended. A redirect to another site leaves private headers behind and sets `away`.
    async fn send_until(&self, mut req: Request, deadline: Instant, follow: bool, away: &mut bool) -> Result<Response, NetError> {
        let mut hops = 0;
        loop {
            let r = self.net.send(&req).await?;
            let to = r.header("location");
            if !follow || !(300..400).contains(&r.status) || r.status == 304 || to.is_empty() {
                return Ok(r);
            }
            if hops == HOPS_MAX {
                return Err(NetError::Redirect(format!("more than {HOPS_MAX} in a row")));
            }
            hops += 1;
            req.timeout = left_until(deadline);
            if req.timeout.is_zero() {
                return Err(NetError::Timeout);
            }
            let next = resolve(&req.url, &to).ok_or_else(|| NetError::Redirect("the Location header is not a URL".into()))?;
            if !api::is_web(&next) {
                return Err(NetError::Redirect(format!("it leads to a {} address", next.scheme())));
            }
            if !api::is_same_site(&req.url, next.as_str()) {
                *away = true;
                let private: Vec<_> = req.headers.keys().filter(|n| api::is_private_header(n.as_str()) && !ours_to_set(n.as_str())).cloned().collect();
                for name in private {
                    req.headers.remove(name);
                }
            }
            req.url = next.into();
        }
    }

    /// GET of a page to convert, markdown welcome. A site that refuses with a 4xx is asked once more
    /// for HTML alone, unless it said to slow down; if that is refused too, the first reply stands,
    /// except when the second asks for a pause.
    /// `away` says that `url` is not on the site the headers are for, and afterwards that the reply isn't.
    pub async fn fetch_page(&self, url: &str, timeout: Duration, follow: bool, headers: &Headers, away: &mut bool) -> Result<Response, NetError> {
        let deadline = Instant::now() + timeout;
        let mine: Vec<(String, String)> = headers.iter().filter(|(n, _)| !*away || !api::is_private_header(n)).cloned().collect();
        let r = self.send_until(self.request(url, timeout, ACCEPT_PAGE, &mine), deadline, follow, away).await?;
        let refused = (400..500).contains(&r.status) && r.status != 429;
        let left = left_until(deadline);
        if !refused || left.is_zero() || headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("accept")) {
            return Ok(r);
        }
        // Nor does it matter this time whether the page changed.
        let mine: Vec<(String, String)> = mine.into_iter().filter(|(n, _)| !n.to_ascii_lowercase().starts_with("if-")).collect();
        match self.send_until(self.request(url, left, ACCEPT_HTML, &mine), deadline, follow, away).await {
            Ok(html) if html.status < 400 || pause_asked(&html) > 0 => Ok(html),
            _ => Ok(r),
        }
    }
}

/// WHATWG serialisation: Unicode paths go out percent-encoded and Unicode hosts as punycode.
pub fn wire_url(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), Into::into)
}

/// Where `to` leads from `base`.
pub fn resolve(base: &str, to: &str) -> Option<Url> {
    Url::parse(base).ok()?.join(to).ok()
}

/// All that `from` gives, unless that is more than `limit` bytes.
fn unpacked_max(from: impl Read, limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    from.take(limit as u64 + 1).read_to_end(&mut out).ok()?;
    (out.len() <= limit).then_some(out)
}

pub fn is_gzip(b: &[u8]) -> bool {
    b.starts_with(&[0x1f, 0x8b])
}

/// A gzip file may have several parts, one after another.
pub fn gunzip(b: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut rest) = (Vec::new(), b);
    while is_gzip(rest) {
        let left = MAX_UNPACKED.saturating_sub(out.len());
        let mut part = flate2::bufread::GzDecoder::new(rest);
        out.append(&mut unpacked_max(&mut part, left)?);
        rest = part.into_inner();
    }
    (!is_gzip(b) || !out.is_empty() || rest.is_empty()).then_some(out)
}

/// The body with any gzip or deflate undone. `None` when it is damaged, unpacks to more than twice
/// `MAX_BODY` or is coded some other way. Empties `r.body`.
pub fn plain_body(r: &mut Response) -> Option<Vec<u8>> {
    let enc = r.header("content-encoding").to_ascii_lowercase();
    let b = std::mem::take(&mut r.body);
    if !b.is_empty() && is_foreign(&enc) {
        return None;
    }
    if enc.contains("gzip") {
        // Some say gzip and send the page as it is.
        return if is_gzip(&b) { gunzip(&b) } else { Some(b) };
    }
    if enc.contains("deflate") && !b.is_empty() {
        // With zlib's wrapping, as the standard says, or without, as some servers have it.
        return unpacked_max(flate2::read::ZlibDecoder::new(&b[..]), MAX_UNPACKED)
            .or_else(|| unpacked_max(flate2::read::DeflateDecoder::new(&b[..]), MAX_UNPACKED));
    }
    // Servers write all sorts here ("none", "utf-8") over a body that is not coded at all.
    Some(b)
}

/// Whether a body is compressed in a way that is never asked for and can't be read.
fn is_foreign(enc: &str) -> bool {
    enc.contains("br") || enc.contains("zstd") || enc.contains("compress")
}

/// Why `plain_body` had nothing for a body that came with this Content-Encoding.
pub fn undecoded(encoding: &str) -> String {
    let enc = encoding.to_ascii_lowercase();
    if !enc.contains("gzip") && !enc.contains("deflate") && is_foreign(&enc) {
        return format!("The site sent the page compressed as '{}', which newscrawler did not ask for and can't read.", encoding.trim());
    }
    "The compressed body is damaged or too large.".into()
}

/// The body as text, in the charset the page declares. Empties `r.body`.
pub fn body_text(r: &mut Response) -> Option<String> {
    let content_type = r.header("content-type");
    plain_body(r).map(|b| charset::text(b, &content_type))
}

/// What a failed request comes to, by Local's codes.
pub fn fault_of(e: &NetError) -> Fault {
    match e {
        NetError::Timeout => Fault::new("SCRAPE_TIMEOUT", "The scrape timed out."),
        NetError::Private(host) => Fault::new(
            "BLOCKED_TARGET",
            format!("{host} is an address this program does not go to: a private one while those are off, a link-local or a metadata one."),
        ),
        NetError::InvalidUrl(_) => Fault::new("BAD_REQUEST", sentence(e)),
        NetError::TooLarge(max) => Fault::new("RESPONSE_TOO_LARGE", format!("The response is larger than {} MB.", max / 1_048_576)),
        _ => Fault::new("FETCH_FAILED", sentence(e)),
    }
}

fn sentence(e: &NetError) -> String {
    let text = e.to_string();
    let first = text.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", text.chars().skip(1).collect::<String>().trim_end_matches('.'))
}

/// Retry-After: the wait that a 429 or a 503 asks for, in milliseconds, and 0 when it asks for none. A
/// date counts from the reply's own Date, so that it does not matter whether the clocks agree.
pub fn pause_asked(r: &Response) -> u64 {
    let v = r.header("retry-after");
    let v = v.trim();
    if (r.status != 429 && r.status != 503) || v.is_empty() {
        return 0;
    }
    let seconds = if v.bytes().all(|b| b.is_ascii_digit()) {
        v.parse().unwrap_or(u64::MAX)
    } else {
        match (httpdate::parse_http_date(v), httpdate::parse_http_date(&r.header("date"))) {
            (Ok(until), Ok(now)) => until.duration_since(now).map_or(0, |d| d.as_secs()),
            _ => return 0,
        }
    };
    // "0" is an answer too.
    seconds.saturating_mul(1000).max(1)
}
