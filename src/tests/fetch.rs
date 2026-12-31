use super::*;
use crate::fetch::{fault_of, pause_asked, undecoded};
use crate::net::{NetError, Request, Response};
use flate2::{Compression, write::GzEncoder};
use reqwest::Method;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// A site that gives those who take markdown the reply `any`, and those who do not `html`.
async fn picky(any: u16, html: u16) -> Site {
    Site::new(move |a| {
        let status = if a.header("accept").contains("markdown") { any } else { html };
        reply(status, if status >= 400 { "<p>Not here</p>" } else { "<p>Welcome</p><a href=\"/next\">next</a>" })
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_site_that_answers_404_to_anyone_who_takes_markdown_is_scraped_crawled_and_mapped() {
    let site = picky(404, 200).await;
    let s = site.scrape("https://e.com/", api::ScrapeSpec::default(), false).await;
    assert!(s.markdown.contains("Welcome") && s.json.contains("\"statusCode\":200"));
    assert_eq!(site.crawl("https://e.com/", CrawlOpts { limit: 1, ..CrawlOpts::default() }).await.pages.len(), 1);
    assert!(site.map("https://e.com/", &mut vec![]).await.contains(&"https://e.com/next".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_4xx_is_asked_about_again_and_only_a_better_reply_replaces_it() {
    for (any, html, want) in [
        (406, 200, 200),
        (404, 302, 302),
        (200, 500, 200),
        (429, 200, 429),
        (503, 200, 503),
        (404, 410, 404),
        (404, 503, 404),
        (404, HANGS_UP, 404),
        (HANGS_UP, 200, 0),
    ] {
        let site = picky(any, html).await;
        let r = site.tools().web.fetch_page("https://e.com/", Duration::from_secs(5), true, &[], &mut false).await;
        assert_eq!(r.map_or(0, |r| r.status), want, "{any} {html}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_breaks_is_tried_once_more_unless_that_could_do_something_twice() {
    for (breaks, method, want) in [(0, Method::GET, 200), (1, Method::GET, 200), (2, Method::GET, 0), (1, Method::POST, 0)] {
        let n = AtomicUsize::new(0);
        let site = Site::new(move |_| reply(if n.fetch_add(1, Ordering::SeqCst) < breaks { HANGS_UP } else { 200 }, "")).await;
        let r = site.net().send(&Request::new(method.clone(), "https://e.com/", Duration::from_secs(5), 100)).await;
        assert_eq!(r.map_or(0, |r| r.status), want, "{breaks} {method}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_covers_the_whole_exchange_and_a_large_body_is_cut_off() {
    let site = Site::new(|a| {
        if a.path == "/slow" {
            std::thread::sleep(Duration::from_millis(400));
        }
        reply(200, vec![b'x'; 5000])
    })
    .await;
    let get = |path: &str, ms, max| Request::new(Method::GET, format!("http://e.com{path}"), Duration::from_millis(ms), max);
    assert_eq!(site.net().send(&get("/slow", 100, 9000)).await.unwrap_err(), NetError::Timeout);
    assert_eq!(site.net().send(&get("/", 5000, 4999)).await.unwrap_err(), NetError::TooLarge(4999));
    assert_eq!(site.net().send(&get("/", 5000, 5000)).await.unwrap().body.len(), 5000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_map_whose_page_cannot_be_read_says_why() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let site = Site { at: nobody, log: Arc::default() };
    let mut warnings = vec!["Before.".to_owned()];
    assert!(site.map("https://e.com/", &mut warnings).await.is_empty());
    assert_eq!(warnings.len(), 2);
    assert!(warnings[1].starts_with("https://e.com/ could not be read, so its links are missing: Could not connect: "), "{}", warnings[1]);
}

/// The markdown of a page of `body` that came with the Content-Type `content_type`.
async fn read_as(content_type: &str, body: &[u8], gz: bool) -> String {
    let (kind, body) = (content_type.to_owned(), body.to_vec());
    let site = Site::new(move |_| {
        if !gz {
            return reply(200, body.clone()).with("Content-Type", kind.clone());
        }
        let mut z = GzEncoder::new(vec![], Compression::default());
        z.write_all(&body).unwrap();
        reply(200, z.finish().unwrap()).with("Content-Type", kind.clone()).with("Content-Encoding", "gzip")
    })
    .await;
    site.scrape("https://e.com/", api::ScrapeSpec { only_main_content: false, ..Default::default() }, false).await.markdown
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charset_name_that_is_not_ascii_is_one_nobody_knows() {
    for name in ["é", "utf-8é", "\u{130}", "漢字"] {
        for page in [
            format!("<meta charset={name}><p>café</p>"),
            format!("<meta http-equiv=content-type content='text/html;charset={name}'><p>café</p>"),
            format!("<?xml version='1.0' encoding='{name}'?><p>café</p>"),
        ] {
            assert_eq!(read_as("text/html", page.as_bytes(), false).await, "café", "{page}");
        }
        assert_eq!(read_as(&format!("text/html; charset={name}"), "<p>café</p>".as_bytes(), false).await, "café");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_read_in_the_charset_its_header_names() {
    let cases: [(&str, &[u8], bool, &str); 9] = [
        ("text/html; charset=Shift_JIS", b"<p>\x88\xa2\x95\x94 \x8a\xb0</p>", false, "阿部 寛"),
        ("text/html;charset=\"EUC-JP\"", b"<p>\xc6\xfc\xcb\xdc</p>", true, "日本"),
        ("text/html; charset=iso-8859-1", b"<p>caf\xe9 \x93hi\x94 \x80</p>", false, "café “hi” €"),
        ("text/html; charset=gb2312", b"<p>\xd6\xd0\xce\xc4 \x81\x30\x81\x30</p>", true, "中文 \u{80}"),
        ("text/html; charset=big5", b"<p>\xa4\xa4\xa4\xe5 \x87\x40</p>", false, "中文 䏰"),
        ("text/html; charset=euc-kr", b"<p>\xc7\xd1\xb1\xdb</p>", false, "한글"),
        ("text/html; charset=windows-1251", b"<p>\xcf\xf0\xe8\xe2\xe5\xf2</p>", false, "Привет"),
        ("text/html; charset=iso-2022-jp", b"<p>\x1b$BF|K\\\x1b(B</p>", false, "日本"),
        ("text/plain; charset=koi8-r", b"\xf0\xd2\xc9\xd7\xc5\xd4", false, "Привет"),
    ];
    for (kind, body, gz, want) in cases {
        assert_eq!(read_as(kind, body, gz).await, want, "{kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_read_in_the_charset_it_names_itself_when_its_header_names_none_that_is_known() {
    for head in [
        "<meta charset=shift_jis>",
        "<META HTTP-EQUIV='Content-Type' CONTENT='text/html; charset=Shift_JIS'>",
        "<!-- <meta charset=big5> --><script charset=\"euc-kr\"></script><meta charset = \"x-sjis\" />",
        "<meta name=\"description\" content=\"the euc-jp charset=euc-jp\"><meta charset=\"sjis\">",
        "<?xml version=\"1.0\" encoding=\"Shift_JIS\"?>",
    ] {
        let page = [head.as_bytes(), b"<p>\x93\xfa\x96\x7b</p>"].concat();
        assert_eq!(read_as("text/html", &page, false).await, "日本", "{head}");
        assert_eq!(read_as("text/html; charset=nonsense", &page, true).await, "日本", "{head}");
        // The header has the last word.
        assert_eq!(read_as("text/html; charset=windows-1252", &page, false).await, "“ú–{", "{head}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_byte_order_mark_outranks_the_header_and_utf_8_is_the_default() {
    let cases: [(&str, &[u8], &str); 7] = [
        ("text/html; charset=shift_jis", b"\xef\xbb\xbf<p>\xe6\x97\xa5\xe6\x9c\xac</p>", "日本"),
        ("text/html", b"\xff\xfe<\x00p\x00>\x00\xe5\x65\x2c\x67", "日本"),
        ("text/plain", b"\xfe\xff\x65\xe5\x67\x2c", "日本"),
        ("text/html", b"<p>\xe6\x97\xa5\xe6\x9c\xac</p>", "日本"),
        ("text/html", b"<meta charset=utf-16><p>\xe6\x97\xa5\xe6\x9c\xac</p>", "日本"),
        ("text/html; charset=utf-8", b"<meta charset=shift_jis><p>\xe6\x97\xa5\xff</p>", "日\u{fffd}"),
        ("text/markdown", b"`<meta charset=big5>` \xe6\x97\xa5", "`<meta charset=big5>` 日"),
    ];
    for (kind, body, want) in cases {
        assert_eq!(read_as(kind, body, false).await, want);
    }
    for c in ["shift_jis", "euc-jp", "gbk", "big5", "euc-kr"] {
        assert_eq!(read_as(&format!("text/html; charset={c}"), b"<p>one\x88</p><p>two</p>", false).await, "one\u{fffd}\n\ntwo", "{c}");
    }
}

#[tokio::test]
async fn an_address_is_looked_up_once_and_a_bad_one_is_refused_every_time() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let names = Names {
        fixed: Some(|host| {
            ASKED.fetch_add(1, Ordering::SeqCst);
            if host == "e.com" { vec!["93.184.215.14", "fe80::1"] } else { names(host) }
        }),
        ..Names::default()
    };
    for _ in 0..50 {
        assert_eq!(names.lookup("e.com").await.unwrap(), ["93.184.215.14".parse::<std::net::IpAddr>().unwrap()]);
    }
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        assert_eq!(names.lookup("metadata.example.com").await, Err(NetError::Private("metadata.example.com".into())));
        assert!(matches!(names.lookup("gone.example.com").await, Err(NetError::Connect(_))));
    }
}

#[test]
fn a_body_that_cannot_be_unpacked_says_whose_fault_it_is() {
    assert_eq!(undecoded("gzip"), "The compressed body is damaged or too large.");
    assert!(undecoded("br").contains("'br'"));
    assert_eq!(undecoded("gzip, br"), "The compressed body is damaged or too large.");
}

#[test]
fn failures_have_locals_codes() {
    for (e, code) in [
        (NetError::Timeout, "SCRAPE_TIMEOUT"),
        (NetError::Private("x".into()), "BLOCKED_TARGET"),
        (NetError::TooLarge(33_554_432), "RESPONSE_TOO_LARGE"),
        (NetError::Tls("x".into()), "FETCH_FAILED"),
    ] {
        assert_eq!(fault_of(&e).code, code);
    }
    assert_eq!(fault_of(&NetError::TooLarge(33_554_432)).error, "The response is larger than 32 MB.");
}

fn wait_for(status: u16, after: &str, date: &str) -> u64 {
    let mut r = Response { status, ..Response::default() };
    r.headers.insert("retry-after", after.parse().unwrap());
    r.headers.insert("date", date.parse().unwrap());
    pause_asked(&r)
}

#[test]
fn retry_after_is_seconds_or_a_date_next_to_the_replys_own() {
    let now = "Sun, 06 Nov 1994 08:49:37 GMT";
    for (after, ms) in [
        ("5", 5000),
        (" 5 ", 5000),
        ("0", 1),
        ("", 0),
        ("soon", 0),
        ("-1", 0),
        ("1.5", 0),
        ("99999999999999999999999", u64::MAX),
        ("Sun, 06 Nov 1994 08:49:57 GMT", 20_000),
        ("Mon, 07 Nov 1994 08:49:37 GMT", 86_400_000),
        ("Sun, 06 Nov 1994 08:49:30 GMT", 1),
        ("Sun, 99 Nov 1994 08:49:57 GMT", 0),
        ("Sun, 06 Anf 1994 08:49:57 GMT", 0),
        ("Sun, 06 Nov 1994 25:49:57 GMT", 0),
        ("Sun, 06 Nov 1994", 0),
        (",", 0),
    ] {
        assert_eq!(wait_for(429, after, now), ms, "{after}");
    }
    assert_eq!(wait_for(503, "7", ""), 7000);
    assert_eq!((wait_for(200, "7", ""), wait_for(404, "7", ""), wait_for(429, now, "")), (0, 0, 0));
}

#[test]
fn files_of_certificate_authorities_that_are_missing_empty_or_not_pem_are_refused() {
    let dir = std::env::temp_dir().join(format!("newscrawler-ca-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, text: &str| {
        let at = dir.join(name);
        std::fs::write(&at, text).unwrap();
        at.display().to_string()
    };
    let cut_off = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    for bad in
        [file("empty.pem", ""), file("junk.pem", "this is not a certificate\n"), file("trunc.pem", cut_off), dir.join("missing.pem").display().to_string()]
    {
        assert!(crate::net::certificates_in(std::slice::from_ref(&bad)).unwrap_err().contains(&bad));
    }
    assert!(crate::net::certificates_in(&[]).unwrap().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn strict_net_refuses_plaintext_http_for_non_loopback_hosts() {
    let names = Arc::new(Names { fixed: Some(|_| vec!["93.184.215.14"]), ..Names::default() });
    let strict = crate::net::Net::new(crate::net::NetConfig::new(true, true, crate::net::Trust::default()), names);
    let err = strict.send(&Request::new(Method::GET, "http://api.example.com/v2/scrape", Duration::from_secs(5), 1024)).await.unwrap_err();
    assert!(matches!(err, NetError::Tls(_)), "{err:?}");
}

#[test]
fn meta_refresh_ignores_comments_scripts_and_negative_waits() {
    use crate::scrape::refresh_target;
    assert_eq!(refresh_target("<!-- <meta http-equiv='refresh' content='0;url=/x'> --><p>ok</p>", "https://e.com/"), None);
    assert_eq!(refresh_target("<script>var s = '<meta http-equiv=refresh content=0;url=/x>';</script>", "https://e.com/"), None);
    assert_eq!(refresh_target("<meta http-equiv='refresh' content='-1;url=/x'>", "https://e.com/"), None);
    assert_eq!(refresh_target("<meta http-equiv='refresh' content='0; URL = /next'>", "https://e.com/").as_deref(), Some("https://e.com/next"));
}
