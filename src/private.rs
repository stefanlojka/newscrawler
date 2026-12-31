//! What must stay on this machine: addresses that only it or its network knows, wherever in a
//! request to Firecrawl's cloud they stand.

use crate::addresses::{is_private, stands_for_public};
use crate::api;
use crate::net::{Names, NetError};
use crate::page::decode_entities;
use serde_json::Value;
use std::collections::HashSet;
use std::net::IpAddr;
use url::{Host, Url};

/// Endings that public DNS does not have, so a name with one can only be from this network.
const PRIVATE_ENDINGS: [&str; 9] = [".localhost", ".local", ".internal", ".home.arpa", ".lan", ".home", ".corp", ".intranet", ".private"];

fn ends_privately(host: &str) -> bool {
    PRIVATE_ENDINGS.iter().any(|e| host.ends_with(e))
}

/// Whether `text` is nothing but a name that public DNS cannot have. The rest of the endings above
/// also end names in code, such as "std.private".
fn is_private_name(text: &str) -> bool {
    let t = text.strip_suffix('.').unwrap_or(text).to_ascii_lowercase();
    !t.starts_with('.') && t.bytes().all(host_byte) && PRIVATE_ENDINGS[..5].iter().any(|e| t.len() > e.len() && t.ends_with(e))
}

/// What a URL says about its host without a lookup.
enum Known {
    Private,
    Public,
    Ask(String),
}

fn by_name(url: &str) -> Known {
    let Ok(u) = Url::parse(url) else { return Known::Private };
    let ip = match u.host() {
        Some(Host::Ipv4(a)) => IpAddr::V4(a),
        Some(Host::Ipv6(a)) => IpAddr::V6(a),
        None => return Known::Private,
        Some(Host::Domain(d)) => {
            let host = api::host_name(d);
            if !host.contains('.') || ends_privately(&host) {
                return Known::Private;
            }
            return Known::Ask(host);
        }
    };
    if is_private(ip) { Known::Private } else { Known::Public }
}

/// Whether only this machine or its network knows the host of `url`: a private address, a name that
/// leads to one, or a name that public DNS cannot have. Such a URL is none of the cloud's business.
pub async fn is_private_url(names: &Names, url: &str) -> bool {
    match by_name(url) {
        Known::Private => true,
        Known::Public => false,
        Known::Ask(host) => match names.lookup(&host).await {
            Ok(found) => found.iter().any(|a| is_private(*a) && !stands_for_public(*a)),
            Err(e) => matches!(e, NetError::Private(_)),
        },
    }
}

/// Hosts that one request may name before it is refused as too much to check.
const HOSTS_MAX: usize = 200;
/// How many layers of percent-encoding or character references are undone. What has more is refused.
const CODED_MAX: usize = 8;

/// One look through a request.
#[derive(Default)]
struct Search {
    /// The private address in it.
    found: Option<String>,
    /// What cannot be read here, so that nobody knows what it names.
    unread: Option<String>,
    /// Names to look up, each with how it stood in the request.
    ask: Vec<(String, String)>,
    /// Hosts that were looked at.
    seen: HashSet<String>,
}

/// Why a request to the cloud must stay here, if it must. `body` is read as what `content_type` says
/// it is; files in a form are the caller's to send.
pub async fn kept_here(names: &Names, target: &str, content_type: &str, body: &[u8]) -> Option<String> {
    let mut s = Search::default();
    s.in_text(target);
    if !body.is_empty() && !s.over() {
        let form = content_type.trim_start().to_ascii_lowercase().starts_with("multipart/");
        match param(content_type, "boundary").filter(|b| form && !b.is_empty()) {
            Some(boundary) => s.in_form(body, &boundary),
            None => s.in_body(content_type, body),
        }
    }
    let too_many = s.ask.len() > HOSTS_MAX;
    if !s.over() && !too_many {
        let looks = s.ask.iter().map(|(host, _)| async move { is_private_url(names, &format!("http://{host}/")).await });
        let private = futures_util::future::join_all(looks).await;
        s.found = private.iter().position(|p| *p).map(|i| short_of(&s.ask[i].1));
    }
    if let Some(found) = s.found {
        return Some(format!("{found} can only be reached from this machine or its network, so nothing was sent to Firecrawl cloud."));
    }
    if let Some(what) = s.unread {
        return Some(format!("{what}, so newscrawler cannot check that it names no private address, and nothing was sent to Firecrawl cloud."));
    }
    too_many.then(|| format!("This request names more than {HOSTS_MAX} sites. newscrawler checks that none is private before it sends a request to Firecrawl cloud, so send fewer at a time."))
}

/// The parameter `name` of a header such as Content-Type, without its quotes.
fn param(header: &str, name: &str) -> Option<String> {
    let (mut quoted, mut escaped) = (false, false);
    let parts = header.split(|c| {
        if escaped {
            escaped = false;
            return false;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
        c == ';' && !quoted
    });
    let mut found = parts.filter_map(|p| p.split_once('=')).filter(|(k, _)| k.trim().eq_ignore_ascii_case(name));
    found.next().map(|(_, v)| v.trim().trim_matches('"').to_owned())
}

/// `body` as text, if it is UTF-8 and nothing calls it something else. ASCII in UTF-16 passes for
/// UTF-8 with zeros in it.
fn read_text<'a>(content_type: &str, body: &'a [u8]) -> Option<&'a str> {
    let charset = param(content_type, "charset").unwrap_or_else(|| "utf-8".into()).to_ascii_lowercase();
    if !matches!(charset.as_str(), "utf-8" | "utf8" | "us-ascii") || body.contains(&0) {
        return None;
    }
    std::str::from_utf8(body).ok()
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(&hay[from..], needle).map(|i| from + i)
}

/// The value of the header `name` in the head of a part of a form.
fn part_header<'a>(head: &'a str, name: &str) -> &'a str {
    let mut lines = head.split('\n').filter_map(|l| l.split_once(':'));
    lines.find(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()).unwrap_or_default()
}

fn names_address(key: &str) -> bool {
    let k = key.to_lowercase();
    ["url", "uri", "link", "href", "domain", "host", "site", "webhook", "endpoint"].iter().any(|w| k.contains(w))
}

fn undone(t: &str) -> String {
    let plain = if t.contains('&') { decode_entities(t) } else { t.to_owned() };
    if plain.contains('%') { percent_encoding::percent_decode_str(&plain).decode_utf8_lossy().into_owned() } else { plain }
}

fn host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_') || b >= 0x80
}

/// What stands between a "//" and the path, without a user name.
fn authority_of(rest: &str) -> &str {
    let ends = |c: char| c <= ' ' || "/?#\\\"'<>`)|,".contains(c);
    let a = &rest[..rest.find(ends).unwrap_or(rest.len())];
    a.rsplit('@').next().unwrap_or(a)
}

fn short_of(s: &str) -> String {
    api::clip(s)
}

fn ends_in(b: &[u8], word: &str) -> bool {
    b.len() >= word.len() && b[b.len() - word.len()..].eq_ignore_ascii_case(word.as_bytes())
}

impl Search {
    fn over(&self) -> bool {
        self.found.is_some() || self.unread.is_some()
    }

    fn in_body(&mut self, content_type: &str, body: &[u8]) {
        let Some(text) = read_text(content_type, body) else {
            self.unread = Some("This request is not in UTF-8".into());
            return;
        };
        // Also as it stands: an object may have the same name twice, and only one of them is read.
        self.in_text(text);
        match serde_json::from_str(text) {
            Ok(v) => self.in_json(&v),
            Err(e) if e.to_string().contains("recursion limit") => self.unread = Some("This request is nested too deeply".into()),
            Err(_) => {}
        }
    }

    /// The fields of a form that are not files.
    fn in_form(&mut self, body: &[u8], boundary: &str) {
        let mark = format!("--{boundary}");
        let Some(mut at) = find(body, 0, mark.as_bytes()) else { return self.in_body("", body) };
        while !self.over() {
            let from = at + mark.len();
            let next = find(body, from, mark.as_bytes());
            let part = &body[from..next.unwrap_or(body.len())];
            let head_end = find(part, 0, b"\r\n\r\n").unwrap_or(part.len());
            let head = String::from_utf8_lossy(&part[..head_end]);
            self.in_text(&head);
            let disposition = part_header(&head, "content-disposition");
            let is_file = param(disposition, "filename").is_some() || param(disposition, "filename*").is_some();
            if head_end < part.len() && !is_file {
                let coding = part_header(&head, "content-transfer-encoding").to_ascii_lowercase();
                if !matches!(coding.as_str(), "" | "7bit" | "8bit" | "binary") {
                    self.unread = Some(format!("A field of this form is encoded as {}", short_of(&coding)));
                    return;
                }
                self.in_body(part_header(&head, "content-type"), &part[head_end + 4..]);
            }
            match next {
                Some(n) => at = n,
                None => return,
            }
        }
    }

    /// Goes through JSON. Under a name that says so, a text is an address even without its "https://".
    /// What to search for may be any word.
    fn in_json(&mut self, v: &Value) {
        let mut left = vec![(v, false, false)];
        while let Some((x, is_url, is_query)) = left.pop()
            && !self.over()
        {
            match x {
                Value::String(value) => {
                    self.in_text(value);
                    let t = value.trim();
                    if !is_query && !self.over() && is_private_name(t) {
                        self.found = Some(short_of(t));
                    }
                    if is_url && !t.is_empty() && !t.contains("://") && !t.contains(' ') {
                        self.check_host(t, authority_of(t.trim_matches(['/', '\\'])));
                    }
                }
                Value::Array(items) => left.extend(items.iter().map(|i| (i, is_url, is_query))),
                Value::Object(members) => {
                    for (k, m) in members {
                        self.in_text(k);
                        left.push((m, names_address(k), k == "query"));
                    }
                }
                _ => {}
            }
        }
    }

    /// Looks through `text` as it is, and with its percent-encoding and character references undone.
    fn in_text(&mut self, text: &str) {
        let mut t = text.to_owned();
        for _ in 0..CODED_MAX {
            self.in_plain(&t);
            let next = undone(&t);
            if self.over() || next == t {
                return;
            }
            t = next;
        }
        self.unread = Some(format!("A text in this request is encoded more than {CODED_MAX} times over"));
    }

    /// Notes `shown` when `authority`, a host with or without a port, is private, and has it looked up
    /// when its name does not tell.
    fn check_host(&mut self, shown: &str, authority: &str) {
        let a = authority.trim_matches(['.', ';', ':', '!', '*']);
        // What no host has in it, such as "$HOST" in a piece of code, leads nowhere.
        if a.is_empty() || self.over() || !a.bytes().all(|b| host_byte(b) || b":[]%".contains(&b)) || !self.seen.insert(a.to_owned()) {
            return;
        }
        let url = format!("http://{a}/");
        if Url::parse(&url).is_err() {
            return;
        }
        match by_name(&url) {
            Known::Private => self.found = Some(short_of(shown)),
            Known::Public => {}
            Known::Ask(_) => self.ask.push((a.to_owned(), shown.to_owned())),
        }
    }

    /// Addresses in running text: after "http:" or "https:", or standing alone where they can be
    /// nothing else, as an IP address or a private name with a port or a path.
    fn in_plain(&mut self, text: &str) {
        let b = text.as_bytes();
        let slash = |i: usize| matches!(b.get(i), Some(b'/' | b'\\'));
        let mut i = 0;
        while i < b.len() && !self.over() {
            let starts = (host_byte(b[i]) || b[i] == b':' || b[i] == b'[') && (i == 0 || !(host_byte(b[i - 1]) || b[i - 1] == b':'));
            if !starts {
                i += 1;
                continue;
            }
            let j = if b[i] == b'[' { i + 1 } else { i };
            let mut e = j;
            while e < b.len() && (host_byte(b[e]) || b[e] == b':') {
                e += 1;
            }
            let word = &b[j..e];
            let scheme = word.strip_suffix(b":").filter(|_| slash(e));
            if scheme.is_some_and(|s| s.eq_ignore_ascii_case(b"file")) {
                self.found = Some(short_of(&format!("file:{}", authority_of(&text[e..]))));
                return;
            }
            if scheme.is_some_and(|s| ["http", "https", "ws", "wss", "ftp"].iter().any(|w| ends_in(s, w))) {
                while slash(e) {
                    e += 1;
                }
                let a = authority_of(&text[e..]);
                self.check_host(&format!("http://{a}"), a);
                i = e;
                continue;
            }
            self.in_word(&text[j..e], slash(e));
            i = e.max(i + 1);
        }
    }

    /// A run of letters, digits, dots and colons that could be a host.
    fn in_word(&mut self, word: &str, has_path: bool) {
        if !(3..=300).contains(&word.len()) {
            return;
        }
        let w = word.trim_matches('.').to_lowercase();
        let private_ip = |s: &str| s.parse::<IpAddr>().map(is_private).ok();
        if w.matches(':').count() >= 2 {
            if w != "::" && private_ip(&w) == Some(true) {
                self.found = Some(w);
            }
            return;
        }
        let (name, after) = w.split_once(':').unwrap_or((&w, ""));
        let hit = match private_ip(name) {
            Some(private) => private,
            None => {
                let port = after.starts_with(|c: char| c.is_ascii_digit());
                private_ip(after) == Some(true) || ((port || has_path) && (name == "localhost" || ends_privately(name)))
            }
        };
        if hit {
            self.found = Some(w);
        }
    }
}
