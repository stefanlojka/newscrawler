//! The browser's way to the network: a proxy on this machine that holds the browser to the same rules
//! as this program. Without it, a page could have the browser ask this network for things.

use crate::net::Net;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use url::Url;

const HEAD_MAX: usize = 65_536;
const PATIENCE: Duration = Duration::from_secs(15);

/// It ends with this value.
#[derive(Debug)]
pub struct Proxy {
    pub address: String,
    work: JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.work.abort();
    }
}

impl Proxy {
    /// With `open`, private addresses can be reached as well.
    pub async fn start(net: Arc<Net>, open: bool) -> std::io::Result<Proxy> {
        let door = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = format!("http://{}", door.local_addr()?);
        let work = tokio::spawn(async move {
            loop {
                match door.accept().await {
                    Ok((from, _)) => _ = tokio::spawn(serve(from, net.clone(), open)),
                    // Too many files are open, say.
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        });
        Ok(Proxy { address, work })
    }
}

/// What the first request on a connection wants: where to go, and what to say there.
#[derive(Debug, PartialEq, Eq)]
pub struct Wanted {
    pub host: String,
    pub port: u16,
    /// Empty for a tunnel.
    pub head: Vec<u8>,
}

/// Reads the head of a request to a proxy.
pub fn wanted(head: &str) -> Option<Wanted> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    if method == "CONNECT" {
        let u = Url::parse(&format!("http://{target}")).ok()?;
        // A URL leaves out the usual port.
        let port = target.rsplit_once(':')?.1.parse().ok()?;
        return Some(Wanted { host: u.host_str()?.to_owned(), port, head: vec![] });
    }
    let u = Url::parse(target).ok().filter(|u| u.scheme() == "http")?;
    let query = u.query().map(|q| format!("?{q}")).unwrap_or_default();
    // One request for each connection, as the next may be for another site.
    let mut out = format!("{method} {}{query} {version}\r\nConnection: close\r\n", u.path());
    for l in lines.take_while(|l| !l.is_empty()) {
        let name = l.split(':').next().unwrap_or_default().to_ascii_lowercase();
        if !matches!(name.as_str(), "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive") {
            out += l;
            out += "\r\n";
        }
    }
    out += "\r\n";
    Some(Wanted { host: u.host_str()?.to_owned(), port: u.port_or_known_default()?, head: out.into_bytes() })
}

async fn serve(mut from: TcpStream, net: Arc<Net>, open: bool) {
    let mut got = Vec::new();
    let read = async {
        loop {
            if let Some(i) = memchr::memmem::find(&got, b"\r\n\r\n") {
                return Some(i + 4);
            }
            if got.len() > HEAD_MAX || !matches!(from.read_buf(&mut got).await, Ok(n) if n > 0) {
                return None;
            }
        }
    };
    let Ok(Some(end)) = tokio::time::timeout(PATIENCE, read).await else { return };
    let Some(want) = std::str::from_utf8(&got[..end]).ok().and_then(wanted) else {
        let _ = from.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return;
    };
    let Ok(Ok(mut to)) = tokio::time::timeout(PATIENCE, net.dial(&want.host, want.port, open)).await else {
        let _ = from.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return;
    };
    let _ = to.set_nodelay(true);
    let _ = from.set_nodelay(true);
    let begun = if want.head.is_empty() { from.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await } else { to.write_all(&want.head).await };
    if begun.is_ok() && to.write_all(&got[end..]).await.is_ok() {
        let _ = copy_bidirectional(&mut from, &mut to).await;
    }
}
