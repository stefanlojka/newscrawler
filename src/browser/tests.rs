use super::proxy::{Proxy, Wanted, wanted};
use super::*;
use crate::net::{Names, Net, NetConfig, NetError, Trust};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[test]
fn a_proxy_reads_where_to_go() {
    let tunnel = |to: &str| wanted(&format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n\r\n"));
    let to = |host: &str, port| Some(Wanted { host: host.into(), port, head: vec![] });
    assert_eq!(tunnel("e.com:443"), to("e.com", 443));
    assert_eq!(tunnel("e.com:80"), to("e.com", 80));
    assert_eq!(tunnel("[::1]:8443"), to("[::1]", 8443));
    // Other spellings of an address are that address.
    assert_eq!(tunnel("2130706433:80"), to("127.0.0.1", 80));
    assert_eq!(tunnel("0x7f.1:80"), to("127.0.0.1", 80));
    assert!(tunnel("e.com").is_none() && tunnel("e.com:x").is_none() && tunnel("").is_none());
    let w = wanted("GET http://e.com:8080/a?b=c HTTP/1.1\r\nHost: e.com:8080\r\nProxy-Connection: keep-alive\r\nX: y\r\n\r\n").unwrap();
    assert_eq!((w.host.as_str(), w.port), ("e.com", 8080));
    assert_eq!(String::from_utf8(w.head).unwrap(), "GET /a?b=c HTTP/1.1\r\nConnection: close\r\nHost: e.com:8080\r\nX: y\r\n\r\n");
    assert!(wanted("GET /a HTTP/1.1\r\n\r\n").is_none() && wanted("GET ftp://e.com/ HTTP/1.1\r\n\r\n").is_none() && wanted("\r\n\r\n").is_none());
}

#[test]
fn a_login_stays_with_the_site_it_is_for() {
    let asked = |named| Asked { url: "https://e.com/app", headers: &[], named, timeout: Duration::ZERO, wait: Duration::ZERO };
    assert!(goes_along("Authorization", &asked(true), "https://e.com/api"));
    assert!(!goes_along("Authorization", &asked(true), "https://cdn.com/x.js"));
    assert!(!goes_along("Authorization", &asked(true), "https://api.e.com/"));
    assert!(!goes_along("Cookie", &asked(false), "https://e.com/api"));
    assert!(goes_along("Accept-Language", &asked(false), "https://cdn.com/x.js"));
}

fn net(open: bool) -> Arc<Net> {
    fn answers(host: &str) -> Vec<&'static str> {
        match host {
            "metadata.com" => vec!["169.254.169.254"],
            // Some networks hand out such an address for a public name.
            "through-a-tunnel.com" => vec!["198.18.0.7"],
            _ => vec!["127.0.0.1"],
        }
    }
    let names = Names { fixed: Some(answers), ..Names::default() };
    Arc::new(Net::new(NetConfig::new(open, false, Trust::default()), Arc::new(names)))
}

#[tokio::test]
async fn a_page_of_the_internet_does_not_reach_this_network_through_the_browser() {
    let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = site.local_addr().unwrap().port();
    let refused = |r: Result<TcpStream, NetError>| matches!(r, Err(NetError::Private(_)));
    for host in ["127.0.0.1", "[::1]", "[::ffff:127.0.0.1]", "rebound.com"] {
        assert!(refused(net(true).dial(host, port, false).await), "{host}");
        // Nor does one on this network when nothing private may be reached at all.
        assert!(refused(net(false).dial(host, port, true).await), "{host}");
    }
    for host in ["169.254.169.254", "metadata.com", "198.18.0.7"] {
        assert!(refused(net(true).dial(host, port, false).await), "{host}");
    }
    assert!(refused(net(true).dial("metadata.com", port, true).await));
    assert!(net(true).dial("127.0.0.1", port, true).await.is_ok());

    for (open, answer) in [(false, "HTTP/1.1 502"), (true, "HTTP/1.1 200")] {
        let p = Proxy::start(net(true), open).await.unwrap();
        let mut c = TcpStream::connect(p.address.strip_prefix("http://").unwrap()).await.unwrap();
        c.write_all(format!("CONNECT rebound.com:{port} HTTP/1.1\r\n\r\n").as_bytes()).await.unwrap();
        let mut got = [0; 12];
        c.read_exact(&mut got).await.unwrap();
        assert_eq!(std::str::from_utf8(&got).unwrap(), answer);
    }
}

#[test]
fn a_mode_keeps_its_name() {
    for when in [When::Never, When::Needed, When::Always] {
        assert_eq!(When::named(when.name()), Some(when));
    }
    assert_eq!((When::named("OFF"), When::named("sometimes"), When::default()), (Some(When::Never), None, When::Never));
}
