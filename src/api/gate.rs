//! Who may call a server: a token, and no web pages.

use super::{Fault, Reply, fault_reply};
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, Default)]
pub struct Gate {
    /// When not empty, every request must carry it as a bearer token.
    pub token: String,
    /// Host names that mean this machine, besides localhost and the loopback addresses. As
    /// `host_name` gives them.
    pub hosts: Vec<String>,
}

/// The headers that tell who is calling. Empty when a request does not have one.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    pub host: String,
    pub origin: String,
    /// Sec-Fetch-Site.
    pub fetch_site: String,
    pub authorization: String,
}

/// Parses a strict `host[:port]` or `[ipv6][:port]` authority into its normalized host name.
/// Rejects userinfo (`@`), paths/queries/fragments, whitespace, and non-numeric or out-of-range ports.
fn authority_host(authority: &str) -> Option<String> {
    if authority.is_empty() || authority.bytes().any(|b| b <= 0x20 || b == 0x7f || b"@/?#\\".contains(&b)) {
        return None;
    }
    let a = authority.to_lowercase();
    let valid_port = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok();
    if a.starts_with('[') {
        let close = a.find(']')?;
        let host = &a[..=close];
        let rest = &a[close + 1..];
        if !rest.is_empty() && !rest.strip_prefix(':').is_some_and(valid_port) {
            return None;
        }
        return (host.len() > 2).then(|| host.to_owned());
    }
    if a.contains(['[', ']']) {
        return None;
    }
    let host = match a.split_once(':') {
        Some((h, p)) if valid_port(p) => h,
        Some(_) => return None,
        None => a.as_str(),
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    (!host.is_empty()).then(|| host.to_owned())
}

/// The host of `name:port` or `[address]:port` in lower case, without a final dot.
pub fn host_name(authority: &str) -> String {
    authority_host(authority).unwrap_or_default()
}

fn ours(authority: &str, hosts: &[String]) -> bool {
    let Some(name) = authority_host(authority) else { return false };
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "[::1]") || hosts.contains(&name)
}

/// Whether a request looks like it came from a program and not from a web page in someone's
/// browser: a page sends its own Origin, and one that rebound its name to this machine sends its
/// Host.
pub fn local_caller(host: &str, origin: &str, hosts: &[String]) -> bool {
    let from = origin.to_lowercase();
    let origin_ok =
        if from.is_empty() { true } else { from.strip_prefix("http://").or_else(|| from.strip_prefix("https://")).is_some_and(|page| ours(page, hosts)) };
    // HTTP/1.0 programs may send no Host; browsers always do.
    (host.is_empty() || ours(host, hosts)) && origin_ok
}

/// The token of an Authorization header, or "".
pub fn bearer(authorization: &str) -> &str {
    match authorization.split_at_checked(7) {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("bearer ") => token.trim(),
        _ => "",
    }
}

/// Whether a Sec-Fetch-Site header says that a page of another site sent the request.
pub fn from_elsewhere(fetch_site: &str) -> bool {
    !matches!(fetch_site.trim().to_lowercase().as_str(), "" | "none" | "same-origin")
}

/// Whether a Content-Type is one that a web page cannot send to another site without asking it first.
pub fn is_json_type(content_type: &str) -> bool {
    content_type.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

impl Gate {
    /// Why a request is refused, if it is.
    pub fn refusal(&self, c: &Caller) -> Option<Reply> {
        let no = |code: &str, error: &str| Some(fault_reply(&Fault::new(code, error)));
        if !local_caller(&c.host, "", &self.hosts) {
            return no(
                "HOST_NOT_ALLOWED",
                "This server only answers requests addressed to this machine: the Host header names another. Start it with --allowed-host NAME to accept that name.",
            );
        }
        if !local_caller("", &c.origin, &self.hosts) || (from_elsewhere(&c.fetch_site) && c.origin.is_empty()) {
            return no(
                "CROSS_SITE_REQUEST",
                "This server does not answer web pages: the request comes from another site. Call it from a program, or start it with --allowed-host NAME to accept that site.",
            );
        }
        if !self.token.is_empty() && !bool::from(bearer(&c.authorization).as_bytes().ct_eq(self.token.as_bytes())) {
            return no("UNAUTHORIZED", "Missing or wrong token. Send 'Authorization: Bearer <token>'.");
        }
        None
    }
}
