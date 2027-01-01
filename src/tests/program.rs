use super::*;
use crate::crawl::file_name_for;
use crate::fetch::wire_url;
use crate::text::one_line;

#[test]
fn crawl_file_names_follow_locals() {
    assert_eq!(file_name_for("https://docs.example.com/a/b?x=1", 1), "0001-docs.example.com_a_b_x_1.md");
    assert_eq!(file_name_for(&format!("http://e.com/{}", "a".repeat(200)), 12345).len(), "12345-".len() + 120 + ".md".len());
    assert_eq!(file_name_for("http://e.com/é/", 7), "0007-e.com.md");
}

#[test]
fn unicode_urls_go_out_percent_encoded() {
    assert_eq!(wire_url("https://ru.wikipedia.org/wiki/Веб"), "https://ru.wikipedia.org/wiki/%D0%92%D0%B5%D0%B1");
    assert_eq!(wire_url("https://bücher.example/"), "https://xn--bcher-kva.example/");
}

#[test]
fn what_a_site_wrote_is_printed_without_control_characters() {
    assert_eq!(one_line("  Café\tdocs\n日本 ünïcode "), "Café docs 日本 ünïcode");
    assert_eq!(one_line("a\u{1b}[2J\u{9b}31m\r\nb"), "a [2J 31m  b");
    assert_eq!(one_line("ñandú €"), "ñandú €");
}

const PAGES: &[(&str, &str)] = &[
    ("/robots.txt", "User-agent: *\nDisallow: /secret\n"),
    (
        "/",
        "<main><p>Home</p><a href=\"/a\">a</a><a href=\"/b/\">b</a><a href=\"/secret/x\">s</a><a href=\"/gone\">g</a><a href=\"https://other.com/\">o</a></main>",
    ),
    ("/a", "<main><p>Page A</p><a href=\"/b\">b again</a><a href=\"/c\">c</a></main>"),
    ("/b", "<main><p>Page B</p></main>"),
    ("/c", "<main><p>Page C</p></main>"),
];

#[tokio::test(flavor = "multi_thread")]
async fn a_crawl_visits_each_page_once_and_keeps_out_of_what_robots_txt_forbids() {
    let site = Site::of(PAGES).await;
    let r = site.crawl("https://e.com/", CrawlOpts { concurrency: 4, ..CrawlOpts::default() }).await;
    assert_eq!(r.pages.len(), 4);
    assert_eq!(r.pages[0].url, "https://e.com/");
    assert!(r.pages[3].markdown.contains("Page C"));
    assert_eq!((r.robots_blocked.len(), r.errors.len()), (1, 1));
    assert!(site.log.lock().unwrap().iter().all(|a| a.host == "e.com"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crawl_stops_at_the_limit_and_a_failed_page_gives_its_place_back() {
    let site = Site::of(PAGES).await;
    for (limit, max_depth, pages) in [(2, 9, 2), (4, 9, 4), (100, 0, 1)] {
        assert_eq!(site.crawl("https://e.com/", CrawlOpts { limit, max_depth, concurrency: 8 }).await.pages.len(), pages);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sitemap_on_another_site_is_read_over_https_only_and_never_from_a_private_address() {
    for (at, pages) in
        [("https://cdn.example.net", 2), ("http://cdn.example.net", 1), ("https://wiki.example.com", 1), ("https://10.0.0.8", 1), ("https://nas.local", 1)]
    {
        let site = Site::new(move |a| match a.path.as_str() {
            "/robots.txt" => reply(200, format!("Sitemap: {at}/far.xml\n")),
            "/far.xml" => reply(200, "<urlset><url><loc>https://e.com/found</loc></url><url><loc>https://other.com/no</loc></url></urlset>"),
            "/" => reply(200, "<main><p>Home</p></main>"),
            "/found" | "/no" => reply(200, "<main><p>There</p></main>"),
            _ => reply(404, ""),
        })
        .await;
        assert_eq!(site.crawl("https://e.com/", CrawlOpts::default()).await.pages.len(), pages, "{at}");
        assert_eq!(site.log.lock().unwrap().iter().any(|a| a.path == "/far.xml"), pages == 2, "{at}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_map_keeps_to_the_start_pages_site_where_many_share_a_suffix() {
    let site = Site::of(&[
        ("/robots.txt", "Sitemap: https://meta.github.io/theirs.xml\n"),
        ("/theirs.xml", "<urlset><url><loc>https://facebook.github.io/from-theirs</loc></url><url><loc>https://meta.github.io/theirs</loc></url></urlset>"),
        ("/sitemap.xml", "<urlset><url><loc>https://facebook.github.io/a</loc></url><url><loc>https://meta.github.io/b</loc></url></urlset>"),
        ("/", "<main><p>Home</p><a href=\"/c\">c</a><a href=\"https://docs.facebook.github.io/d\">d</a><a href=\"https://meta.github.io/e\">e</a></main>"),
    ])
    .await;
    let want = [
        "https://facebook.github.io/from-theirs",
        "https://facebook.github.io/a",
        "https://facebook.github.io/",
        "https://facebook.github.io/c",
        "https://docs.facebook.github.io/d",
    ];
    assert_eq!(site.map("https://facebook.github.io/", &mut vec![]).await, want);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_url_that_only_this_network_knows_is_never_sent_to_the_cloud() {
    for status in [401, HANGS_UP] {
        let site = Site::new(
            move |a| if a.path == "/v2/scrape" { reply(200, "{\"data\":{\"markdown\":\"from the cloud\"}}") } else { reply(status, "<p>Sign in</p>") },
        )
        .await;
        for u in [
            "http://10.0.0.8/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://[fd00::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://169.254.169.254/",
            "http://wiki/",
            "http://app.localhost/",
            "http://printer.local/",
            "http://db.internal/",
            "http://nas.home.arpa/",
            "http://box.lan./",
            "https://wiki.example.com/",
            "https://split.example.com/",
            "https://metadata.example.com/",
        ] {
            // Nothing is at these addresses, and finding that out may take a while.
            let s = site.scrape(u, api::ScrapeSpec { timeout_ms: 150, ..Default::default() }, true).await;
            assert!(!s.json.contains("from the cloud") && !s.warning.contains("cloud") && !s.error.contains("cloud"), "{u}: {s:?}");
        }
        for u in [
            "https://example.com/",
            "https://proxied.example.com/",
            "https://translated.example.com/",
            "https://gone.example.com/",
            "https://local.example.com/",
        ] {
            assert_eq!(site.scrape(u, api::ScrapeSpec::default(), true).await.markdown, "from the cloud", "{u}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn while_private_addresses_are_closed_no_name_and_no_redirect_leads_there() {
    let site = Site::new(|a| if a.path == "/to" { reply(302, "").with("Location", "http://10.0.0.8/") } else { reply(200, "<p>in</p>") }).await;
    let names = Names { fixed: Some(names), ..Names::default() };
    let net = Net::new(NetConfig { route: Some(site.at), ..NetConfig::new(false, false, Trust::default()) }, Arc::new(names));
    let web = Web::new(Arc::new(net), None);
    let code = async |u: &str| web.fetch(u, std::time::Duration::from_secs(5)).await.map(|r| r.status).map_err(|e| crate::fetch::fault_of(&e).code);
    assert_eq!(code("http://e.com/").await, Ok(200));
    for u in ["http://wiki.example.com/", "http://metadata.example.com/", "http://10.0.0.8/", "http://[::1]/", "http://2130706433/", "http://e.com/to"] {
        assert_eq!(code(u).await, Err("BLOCKED_TARGET".into()), "{u}");
    }
}
