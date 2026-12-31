//! URLs: one spelling for each page, and which ones belong to a crawl.

use super::{Fault, bad};
use regex::{RegexBuilder, RegexSet, RegexSetBuilder};
use url::{Host, Url};

/// A host without a leading "www." or a final dot, in lower case.
pub fn bare_host(host: &str) -> String {
    let h = host.to_lowercase();
    let h = h.strip_suffix('.').unwrap_or(&h);
    h.strip_prefix("www.").unwrap_or(h).to_owned()
}

/// The host of a URL in that form, or "" when it is not a URL.
pub fn host_key(u: &str) -> String {
    Url::parse(u).map(|p| bare_host(p.host_str().unwrap_or_default())).unwrap_or_default()
}

/// Whether a host, as the URL parser leaves it, is an address and not a name.
fn is_address(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or_default();
    host.starts_with('[') || (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
}

/// The public suffix of `host` and the label before it: example.co.uk for a.example.co.uk. Empty when
/// the host is a suffix itself. `host` is as the URL parser leaves it: lower case, Unicode in punycode.
fn registrable(host: &str) -> &str {
    psl::domain_str(host).unwrap_or_default()
}

/// The site a host is on, by the Public Suffix List: docs.example.co.uk is on example.co.uk, and each
/// someone.github.io is a site of its own.
pub fn site_domain(host: &str) -> String {
    // An address has no domain: 10.0.0.1 and 8.0.0.1 are not neighbours.
    let d = if is_address(host) { "" } else { registrable(host) };
    if d.is_empty() {
        return host.to_owned();
    }
    // host_key drops a leading "www.", also where it is the domain itself: www.gov.uk.
    d.strip_prefix("www.").unwrap_or(d).to_owned()
}

/// `u` without what follows its first `mark`.
pub(super) fn up_to(u: &str, mark: char) -> &str {
    u.split(mark).next().unwrap_or(u)
}

/// No fragment, normalized host/default port, and no trailing slash on non-root paths.
pub fn canonical(u: &str) -> String {
    let t = up_to(u, '#');
    let Ok(mut p) = Url::parse(t) else { return String::new() };
    p.set_fragment(None);
    if p.path() != "/" && p.path().ends_with('/') {
        let trimmed = p.path().trim_end_matches('/').to_owned();
        p.set_path(if trimmed.is_empty() { "/" } else { &trimmed });
    }
    let mut out: String = p.into();
    // Preserve root URLs without a trailing slash when written that way (e.g. "https://e.com" or "https://e.com?q=1").
    let no_root_slash = t.find("://").is_some_and(|i| !t[i + 3..].split('?').next().unwrap_or_default().contains('/'));
    if no_root_slash
        && let Some(i) = out.find("://")
        && let Some(rel) = out[i + 3..].find('/')
    {
        out.remove(i + 3 + rel);
    }
    out
}

fn has_login(u: &Url) -> bool {
    !u.username().is_empty() || u.password().is_some()
}

/// What a caller typed, as a URL to fetch: "example.com" is <https://example.com/>.
pub fn page_url(input: &str) -> Result<String, Fault> {
    let t = input.trim();
    if t.is_empty() {
        return Err(bad("The 'url' field is required."));
    }
    let u = Url::parse(&with_scheme(t)).map_err(|_| invalid_url(t))?;
    if has_login(&u) {
        return Err(bad(
            "A URL with a login in it, as in https://user:password@example.com, is not fetched. Leave the login out and send an Authorization header instead.",
        ));
    }
    if !is_web(&u) {
        return Err(bad(format!("Only http and https URLs can be scraped, not '{}'.", clip(t))));
    }
    Ok(u.into())
}

pub(crate) fn is_web(u: &Url) -> bool {
    matches!(u.scheme(), "http" | "https")
}

fn with_scheme(t: &str) -> String {
    if t.contains("://") { t.to_owned() } else { format!("https://{t}") }
}

/// What stands before an "@" may be a password, so it is not repeated.
pub(super) fn invalid_url(t: &str) -> Fault {
    if t.contains('@') {
        return bad("Invalid URL. If there is a login in it, leave that out and send an Authorization header instead.");
    }
    bad(format!("Invalid URL '{}'.", clip(t)))
}

/// A URL, or what a caller typed for one, without the login before its host. In what is not a URL,
/// everything up to the last "@" may be one.
pub fn without_login(url: &str) -> String {
    let Some(at) = url.rfind('@') else { return url.to_owned() };
    let Ok(mut u) = Url::parse(&with_scheme(url.trim())) else { return format!("***{}", &url[at..]) };
    if !has_login(&u) {
        return url.to_owned();
    }
    // Neither can fail for a URL that has a login.
    let _ = (u.set_username(""), u.set_password(None));
    u.into()
}

/// At most 200 bytes of what a caller sent, for an error message.
pub fn clip(s: &str) -> String {
    if s.len() <= 200 { s.to_owned() } else { format!("{}...", &s[..s.floor_char_boundary(200)]) }
}

/// The path of `u` with its query, which is what robots.txt rules are about.
pub fn robots_target(u: &str) -> String {
    match Url::parse(u) {
        Err(_) => u.to_owned(),
        Ok(p) => match p.query() {
            Some(q) => format!("{}?{q}", p.path()),
            None => p.path().to_owned(),
        },
    }
}

const SKIPPED: [&str; 52] = [
    "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "bmp", "tiff", "avif", "css", "js", "mjs", "map", "woff", "woff2", "ttf", "otf", "eot", "mp3", "mp4",
    "m4a", "mov", "avi", "webm", "wav", "ogg", "zip", "gz", "tar", "tgz", "bz2", "7z", "rar", "dmg", "exe", "msi", "pkg", "deb", "rpm", "apk", "iso", "bin",
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "epub",
];

fn skipped_extension(path: &str) -> bool {
    let name = &path[path.rfind('/').unwrap_or(0)..];
    name.rsplit_once('.').is_some_and(|(before, ext)| !before.is_empty() && SKIPPED.iter().any(|s| s.eq_ignore_ascii_case(ext)))
}

/// The directory a crawl stays under unless the entire domain is asked for (Local's rule).
pub fn scope_prefix(path: &str) -> String {
    if path.ends_with('/') {
        return path.to_owned();
    }
    match path.rfind('/') {
        Some(slash) if path[slash..].contains('.') => path[..=slash].to_owned(),
        None if path.contains('.') => String::new(),
        _ => format!("{path}/"),
    }
}

/// Which links a crawl follows.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub(super) host: String,
    pub(super) domain: String,
    pub(super) path: String,
    pub(super) prefix: String,
    pub(super) entire_domain: bool,
    pub(super) subdomains: bool,
    pub(super) external: bool,
    pub(super) full_url: bool,
    pub(super) includes: RegexSet,
    pub(super) excludes: RegexSet,
}

const PATTERN_MAX: usize = 2000;
const PATTERNS_MAX: usize = 1000;
const PATTERNS_SIZE_MAX: usize = 2 * 1024 * 1024;

/// Patterns are searched for anywhere in the path unless they are anchored, and run in linear time.
/// Compiled together into one `RegexSet` with a bounded total NFA/DFA memory budget.
pub(super) fn patterns<S: AsRef<str>>(list: &[S]) -> Result<RegexSet, Fault> {
    if list.len() > PATTERNS_MAX {
        return Err(bad(format!("At most {PATTERNS_MAX} path patterns are taken.")));
    }
    let refused = |p: &str, why: &str| bad(format!("Invalid path pattern '{}': {why}.", clip(p)));
    for p in list {
        let p = p.as_ref();
        if p.len() > PATTERN_MAX {
            return Err(refused(p, &format!("it is longer than {PATTERN_MAX} bytes")));
        }
    }
    match RegexSetBuilder::new(list).size_limit(PATTERNS_SIZE_MAX).dfa_size_limit(PATTERNS_SIZE_MAX).build() {
        Ok(set) => Ok(set),
        Err(_) => {
            for p in list {
                let p = p.as_ref();
                if let Err(e) = RegexBuilder::new(p).size_limit(PATTERNS_SIZE_MAX).dfa_size_limit(PATTERNS_SIZE_MAX).build() {
                    let text = e.to_string();
                    let last = text.lines().last().unwrap_or_default().trim();
                    return Err(refused(p, last.strip_prefix("error: ").unwrap_or(last).trim_end_matches('.')));
                }
            }
            Err(bad("The path patterns are too complex."))
        }
    }
}

pub(super) fn any_match(list: &RegexSet, text: &str) -> bool {
    list.is_match(text)
}

impl Scope {
    /// Whether `host`, as the URL parser leaves it, is the one the job is about, or on its site.
    fn same_site(&self, p: &Url) -> bool {
        let host = bare_host(p.host_str().unwrap_or_default());
        host == self.host || (self.subdomains && site_domain(&host) == self.domain)
    }

    /// Whether a map lists `u`.
    pub fn on_site(&self, u: &str) -> bool {
        Url::parse(u).is_ok_and(|p| is_web(&p) && self.same_site(&p) && self.chosen(u, p.path()))
    }

    /// Whether a crawl follows `u`.
    pub fn allows(&self, u: &str) -> bool {
        let Ok(p) = Url::parse(u) else { return false };
        let path = p.path();
        if !is_web(&p) || skipped_extension(path) {
            return false;
        }
        let same = self.same_site(&p);
        if !same && !self.external {
            return false;
        }
        let under = path == self.path || path.starts_with(&self.prefix) || self.prefix.strip_suffix('/') == Some(path);
        (!same || self.entire_domain || under) && self.chosen(u, path)
    }

    pub fn has_patterns(&self) -> bool {
        !self.includes.is_empty() || !self.excludes.is_empty()
    }

    fn chosen(&self, url: &str, path: &str) -> bool {
        let text = if self.full_url { url } else { path };
        !any_match(&self.excludes, text) && (self.includes.is_empty() || any_match(&self.includes, text))
    }
}

/// Headers that every site may see. A caller gives any other for the site it names.
const PUBLIC_HEADERS: [&str; 6] = ["accept", "accept-language", "cache-control", "dnt", "pragma", "user-agent"];

pub fn is_private_header(name: &str) -> bool {
    !PUBLIC_HEADERS.iter().any(|p| p.eq_ignore_ascii_case(name))
}

/// Whether what was meant for `named` may go to `url`: to the same origin, or from http to https on
/// the same host.
pub fn is_same_site(named: &str, url: &str) -> bool {
    let (Ok(a), Ok(b)) = (Url::parse(named), Url::parse(url)) else { return false };
    let plain = |u: &Url, scheme: &str| u.scheme() == scheme && u.port().is_none();
    let host = |u: &Url| u.host().map(|h: Host<&str>| h.to_owned());
    a.origin() == b.origin() || (plain(&a, "http") && plain(&b, "https") && host(&a) == host(&b))
}
