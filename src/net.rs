//! The way out to the network: name lookups with the guard against link-local and metadata
//! addresses, certificates, and one HTTP request at a time.

use crate::addresses::{is_private, never_reachable, stands_for_public};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use std::collections::HashMap;
use std::error::Error as StdError;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// Which addresses a connection may go to. Every connection is held to this, and nothing else says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reach {
    Public,
    /// Public ones, and those that some networks give for a public name.
    Outside,
    /// Private ones too.
    All,
}

impl Reach {
    fn of(open: bool) -> Reach {
        if open { Reach::All } else { Reach::Public }
    }

    /// `looked_up` says that the address was found for a name, and not given itself.
    fn allows(self, ip: IpAddr, looked_up: bool) -> bool {
        !never_reachable(ip)
            && match self {
                Reach::Public => !is_private(ip),
                Reach::Outside => !is_private(ip) || (looked_up && stands_for_public(ip)),
                Reach::All => true,
            }
    }
}

/// How a request failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetError {
    Timeout,
    /// The host leads to an address that this client does not go to.
    Private(String),
    InvalidUrl(String),
    /// No connection: refused, reset before anything was sent, or its name not found.
    Connect(String),
    /// The certificate comes from an authority this client does not know.
    UnknownCa(String),
    Tls(String),
    /// The site, or somebody on the way to it, refused the TLS handshake.
    Refused(String),
    Redirect(String),
    TooLarge(usize),
    /// The connection broke after the request may have arrived.
    Broken(String),
    InvalidHeader,
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Timeout => write!(f, "the request timed out"),
            NetError::Private(host) => write!(f, "{host} is an address this program does not go to"),
            NetError::InvalidUrl(why) => write!(f, "this is not a URL to fetch: {why}"),
            NetError::Connect(why) => write!(f, "could not connect: {why}"),
            NetError::UnknownCa(why) => write!(f, "no secure connection: unknown CA, {why}"),
            NetError::Tls(why) | NetError::Refused(why) => write!(f, "no secure connection: {why}"),
            NetError::Redirect(why) => write!(f, "bad redirect: {why}"),
            NetError::TooLarge(max) => write!(f, "the response is larger than {} MB", max / 1_048_576),
            NetError::Broken(why) => write!(f, "the connection broke: {why}"),
            NetError::InvalidHeader => write!(f, "a header has a character that a header cannot hold"),
        }
    }
}

impl StdError for NetError {}

/// How long an address is remembered.
const DNS_TTL: Duration = Duration::from_secs(60);
const DNS_KEPT: usize = 4096;

/// Name lookups. Link-local and metadata addresses are dropped from every answer, so no policy can
/// reach them.
#[derive(Default)]
pub struct Names {
    pub(crate) known: Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>,
    /// The system's answers, unless a test has its own.
    #[cfg(test)]
    pub fixed: Option<fn(&str) -> Vec<&'static str>>,
}

impl Names {
    async fn ask(&self, host: &str) -> Result<Vec<IpAddr>, NetError> {
        #[cfg(test)]
        if let Some(answer) = self.fixed {
            return Ok(answer(host).iter().map(|a| a.parse().expect("an address")).collect());
        }
        match tokio::net::lookup_host((host, 0)).await {
            Ok(found) => Ok(found.map(|a| a.ip()).collect()),
            Err(e) => Err(NetError::Connect(format!("no address for {host}: {e}"))),
        }
    }

    pub async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, NetError> {
        if let Some((at, found)) = self.known.lock().expect("no one panics with it").get(host)
            && at.elapsed() < DNS_TTL
        {
            return Ok(found.clone());
        }
        let all = self.ask(host).await?;
        if all.is_empty() {
            return Err(NetError::Connect(format!("no address for {host}")));
        }
        let kept: Vec<IpAddr> = all.into_iter().filter(|a| Reach::All.allows(*a, true)).collect();
        if kept.is_empty() {
            return Err(NetError::Private(host.to_owned()));
        }
        let mut known = self.known.lock().expect("no one panics with it");
        if known.len() >= DNS_KEPT {
            known.retain(|_, (at, _)| at.elapsed() < DNS_TTL);
        }
        if known.len() < DNS_KEPT {
            known.insert(host.to_owned(), (Instant::now(), kept.clone()));
        }
        Ok(kept)
    }
}

/// `Names` for one client: with `open`, private addresses are fine too.
struct Guarded {
    names: Arc<Names>,
    open: bool,
    #[cfg(test)]
    route: Option<SocketAddr>,
}

impl Resolve for Guarded {
    fn resolve(&self, name: Name) -> Resolving {
        let (names, open) = (self.names.clone(), self.open);
        #[cfg(test)]
        let route = self.route;
        Box::pin(async move {
            let mut found = names.lookup(name.as_str()).await?;
            found.retain(|a| Reach::of(open).allows(*a, true));
            if found.is_empty() {
                return Err(NetError::Private(name.as_str().to_owned()).into());
            }
            #[cfg(test)]
            if let Some(to) = route {
                return Ok(Box::new(std::iter::once(to)) as Addrs);
            }
            Ok(Box::new(found.into_iter().map(|ip| SocketAddr::new(ip, 0))) as Addrs)
        })
    }
}

/// Which certificate authorities a client trusts.
#[derive(Clone, Default)]
pub struct Trust {
    /// From `SSL_CERT_FILE`, in place of all others.
    pub only: Option<Vec<CertificateDer<'static>>>,
    /// From `--ca-file` and `NEWSCRAWLER_CA_FILE`, besides the others.
    pub extra: Vec<CertificateDer<'static>>,
    /// The system's authorities alone, without the ones that are compiled in.
    pub system: bool,
}

/// The certificates in the PEM files at `paths`, each of which must have one.
pub fn certificates_in(paths: &[String]) -> Result<Vec<CertificateDer<'static>>, String> {
    let mut all = Vec::new();
    for p in paths {
        let raw = std::fs::read(p).map_err(|e| format!("cannot read CA file {p}: {e}"))?;
        let found: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&raw).collect();
        let found = found.map_err(|_| format!("CA file {p} is not a valid PEM certificate bundle"))?;
        let mut store = rustls::RootCertStore::empty();
        if store.add_parsable_certificates(found.iter().cloned()).0 == 0 {
            return Err(format!("CA file {p} holds no usable certificate"));
        }
        all.extend(found);
    }
    Ok(all)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Roots {
    Mozilla,
    System,
}

impl Trust {
    /// Mozilla's authorities are compiled in: asking the macOS Keychain costs more than the rest of a
    /// scrape. Elsewhere the system's come first.
    fn first(&self) -> Roots {
        if cfg!(target_os = "macos") && !self.system { Roots::Mozilla } else { Roots::System }
    }

    fn store(&self, from: Roots) -> rustls::RootCertStore {
        let mut store = rustls::RootCertStore::empty();
        match (&self.only, from) {
            (Some(only), _) => _ = store.add_parsable_certificates(only.iter().cloned()),
            (None, Roots::System) => _ = store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs),
            (None, Roots::Mozilla) => {}
        }
        // A system without any, such as a small container, gets Mozilla's.
        if self.only.is_none() && (from == Roots::Mozilla || (store.is_empty() && !self.system)) {
            store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        store.add_parsable_certificates(self.extra.iter().cloned());
        store
    }
}

pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    /// For all of it, from the lookup to the last byte.
    pub timeout: Duration,
    pub max_body: usize,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>, timeout: Duration, max_body: usize) -> Request {
        Request { method, url: url.into(), headers: HeaderMap::new(), body: vec![], timeout, max_body }
    }

    /// Replaces the header `name`.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), NetError> {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| NetError::InvalidHeader)?;
        let value = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| NetError::InvalidHeader)?;
        self.headers.insert(name, value);
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Response {
    /// Where it came from, after redirects.
    pub url: String,
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    /// A header as text, or "". What is not UTF-8 in it is replaced.
    pub fn header(&self, name: &str) -> String {
        self.headers.get(name).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default()
    }

    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

#[derive(Clone)]
pub struct NetConfig {
    /// Whether private addresses may be reached.
    pub open: bool,
    /// Nothing older than TLS 1.3, for requests that carry the API key.
    pub strict: bool,
    pub trust: Trust,
    /// Where every site is in a test.
    #[cfg(test)]
    pub route: Option<SocketAddr>,
}

impl NetConfig {
    pub fn new(open: bool, strict: bool, trust: Trust) -> NetConfig {
        NetConfig {
            open,
            strict,
            trust,
            #[cfg(test)]
            route: None,
        }
    }
}

#[cfg(test)]
impl NetConfig {
    /// `url` as it goes to the test's site, which has no certificate.
    fn routed(&self, mut url: Url) -> Url {
        if self.route.is_some() && url.scheme() == "https" {
            let _ = url.set_scheme("http");
        }
        url
    }
}

/// Sends requests, without following redirects.
pub struct Net {
    config: NetConfig,
    names: Arc<Names>,
    first: Clients,
    /// With the system's certificate authorities, for sites whose own is not compiled in.
    second: OnceLock<Clients>,
}

/// Two clients that trust the same authorities.
struct Clients {
    tls: rustls::ClientConfig,
    /// Keeps its connections for the next request.
    keeping: Client,
    /// Opens a connection for each request.
    fresh: OnceLock<Client>,
}

impl Clients {
    fn new(config: &NetConfig, names: &Arc<Names>, roots: Roots) -> Clients {
        let tls = tls_config(config, roots);
        Clients { keeping: client(config, names, tls.clone(), 64), fresh: OnceLock::new(), tls }
    }
}

fn tls_config(config: &NetConfig, roots: Roots) -> rustls::ClientConfig {
    let versions: &[&rustls::SupportedProtocolVersion] =
        if config.strict { &[&rustls::version::TLS13] } else { &[&rustls::version::TLS13, &rustls::version::TLS12] };
    rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_protocol_versions(versions)
        .expect("the provider has ciphers for both versions")
        .with_root_certificates(config.trust.store(roots))
        .with_no_client_auth()
}

/// A client that keeps at most `kept` idle connections to a host.
fn client(config: &NetConfig, names: &Arc<Names>, tls: rustls::ClientConfig, kept: usize) -> Client {
    Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        // Through a proxy, nobody here would see which address a name leads to.
        .no_proxy()
        .pool_max_idle_per_host(kept)
        // As browsers write them, for sites that look.
        .http1_title_case_headers()
        .dns_resolver(Arc::new(Guarded {
            names: names.clone(),
            open: config.open,
            #[cfg(test)]
            route: config.route,
        }))
        .build()
        .expect("the client's settings are fixed")
}

/// A connection that failed is tried once more after this long.
const AGAIN_AFTER: Duration = Duration::from_millis(250);

impl Net {
    pub fn new(config: NetConfig, names: Arc<Names>) -> Net {
        let first = Clients::new(&config, &names, config.trust.first());
        Net { config, names, first, second: OnceLock::new() }
    }

    /// Whether private addresses may be reached.
    pub fn is_open(&self) -> bool {
        self.config.open
    }

    /// A connection to `host` for someone else's requests, by the same rules as this program's own. They
    /// reach private addresses only with `open`.
    pub async fn dial(&self, host: &str, port: u16, open: bool) -> Result<tokio::net::TcpStream, NetError> {
        let reach = if self.config.open && !open { Reach::Outside } else { Reach::of(self.config.open) };
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let (mut found, looked_up) = match bare.parse::<IpAddr>() {
            Ok(ip) => (vec![ip], false),
            Err(_) => (self.names.lookup(bare).await?, true),
        };
        found.retain(|a| reach.allows(*a, looked_up));
        let mut last = NetError::Private(host.to_owned());
        for ip in found {
            match tokio::net::TcpStream::connect((ip, port)).await {
                Ok(s) => return Ok(s),
                Err(e) => last = NetError::Connect(e.to_string()),
            }
        }
        Err(last)
    }

    pub fn names(&self) -> &Names {
        &self.names
    }

    /// Sends a request. When the connection itself failed, tries once more a moment later: such things
    /// are often over by then. What may have arrived is not sent twice unless that changes nothing. The
    /// second try gets a connection of its own, because the site may be closing all those that were kept.
    pub async fn send(&self, req: &Request) -> Result<Response, NetError> {
        let end = Instant::now() + req.timeout;
        let e = match self.once(req, req.timeout, false).await {
            Err(e) => e,
            ok => return ok,
        };
        let again = matches!(e, NetError::Connect(_) | NetError::Refused(_)) || (matches!(e, NetError::Broken(_)) && req.method.is_safe());
        if !again || end.saturating_duration_since(Instant::now()) <= AGAIN_AFTER {
            return Err(e);
        }
        tokio::time::sleep(AGAIN_AFTER).await;
        self.once(req, end.saturating_duration_since(Instant::now()), true).await
    }

    async fn once(&self, req: &Request, time: Duration, fresh: bool) -> Result<Response, NetError> {
        let work = async {
            match self.through(&self.first, req, fresh).await {
                Err(NetError::UnknownCa(_)) if self.config.trust.only.is_none() && self.config.trust.first() == Roots::Mozilla => {
                    let second = match self.second.get() {
                        Some(c) => c,
                        None => {
                            let (cfg, names) = (self.config.clone(), self.names.clone());
                            let made = tokio::task::spawn_blocking(move || Clients::new(&cfg, &names, Roots::System))
                                .await
                                .map_err(|e| NetError::Tls(format!("could not load system certificates: {e}")))?;
                            self.second.get_or_init(|| made)
                        }
                    };
                    self.through(second, req, fresh).await
                }
                done => done,
            }
        };
        tokio::time::timeout(time, work).await.unwrap_or(Err(NetError::Timeout))
    }

    async fn through(&self, clients: &Clients, req: &Request, fresh: bool) -> Result<Response, NetError> {
        let url = Url::parse(&req.url).map_err(|e| NetError::InvalidUrl(e.to_string()))?;
        if self.config.strict && url.scheme() != "https" && !is_loopback_url(&url) {
            return Err(NetError::Tls("this request requires HTTPS (TLS 1.3)".into()));
        }
        #[cfg(test)]
        let url = self.config.routed(url);
        // An address instead of a name is never looked up.
        let ip = match url.host() {
            Some(Host::Ipv4(a)) => Some(IpAddr::V4(a)),
            Some(Host::Ipv6(a)) => Some(IpAddr::V6(a)),
            _ => None,
        };
        if ip.is_some_and(|ip| !Reach::of(self.config.open).allows(ip, false)) {
            return Err(NetError::Private(url.host_str().unwrap_or_default().to_owned()));
        }
        let client = if fresh { clients.fresh.get_or_init(|| client(&self.config, &self.names, clients.tls.clone(), 0)) } else { &clients.keeping };
        let mut sent = client.request(req.method.clone(), url).headers(req.headers.clone());
        if !req.body.is_empty() || req.method == Method::POST {
            sent = sent.body(req.body.clone());
        }
        let mut r = sent.send().await.map_err(|e| kind_of(&e))?;
        if r.status() == reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return Err(NetError::Broken("the site switched to another protocol, which nobody asked for".into()));
        }
        let too_large = NetError::TooLarge(req.max_body);
        if r.content_length().is_some_and(|n| n > req.max_body as u64) {
            return Err(too_large);
        }
        let mut body = Vec::with_capacity(r.content_length().unwrap_or(0).min(1 << 20) as usize);
        while let Some(chunk) = r.chunk().await.map_err(|e| kind_of(&e))? {
            if body.len() + chunk.len() > req.max_body {
                return Err(too_large);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Response { url: req.url.clone(), status: r.status().as_u16(), headers: r.headers().clone(), body })
    }
}

/// Whether `url` explicitly targets loopback (used to permit local mock servers in strict mode).
fn is_loopback_url(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(a)) => a.is_loopback(),
        Some(Host::Ipv6(a)) => a.is_loopback(),
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// An error of the kind `T` among the causes of `e`, also where one is wrapped in an I/O error.
fn cause<'a, T: StdError + 'static>(e: &'a (dyn StdError + 'static)) -> Option<&'a T> {
    let mut at = Some(e);
    while let Some(e) = at {
        if let Some(found) = e.downcast_ref::<T>() {
            return Some(found);
        }
        if let Some(inner) = e.downcast_ref::<std::io::Error>().and_then(std::io::Error::get_ref)
            && let Some(found) = cause::<T>(inner)
        {
            return Some(found);
        }
        at = e.source();
    }
    None
}

fn kind_of(e: &reqwest::Error) -> NetError {
    if let Some(known) = cause::<NetError>(e) {
        return known.clone();
    }
    if let Some(tls) = cause::<rustls::Error>(e) {
        use rustls::{AlertDescription, CertificateError, Error};
        let why = tls.to_string();
        return match tls {
            Error::InvalidCertificate(CertificateError::UnknownIssuer) => NetError::UnknownCa(why),
            Error::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }) => {
                NetError::Tls(format!("the certificate is for another hostname ({why})"))
            }
            Error::AlertReceived(AlertDescription::ProtocolVersion) | Error::PeerIncompatible(_) => {
                NetError::Refused(format!("the site took neither a TLS 1.3 nor a TLS 1.2 connection ({why})"))
            }
            Error::AlertReceived(_) => NetError::Refused(why),
            _ => NetError::Tls(why),
        };
    }
    // The last cause says what happened, those before it only where.
    let mut last: &dyn StdError = e;
    while let Some(next) = last.source() {
        last = next;
    }
    let why = last.to_string();
    if e.is_timeout() {
        NetError::Timeout
    } else if e.is_connect() {
        NetError::Connect(why)
    } else {
        NetError::Broken(why)
    }
}
