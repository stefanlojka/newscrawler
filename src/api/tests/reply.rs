use super::*;
use serde_json::Value;

#[test]
fn a_document_has_what_was_filled_in_and_the_members_the_api_writes_itself() {
    let mut p = Page {
        url: "https://e.com/b".into(),
        content_type: "text/html".into(),
        source: "local".into(),
        markdown: Some("# Hi \"there\"\n".into()),
        links: Some(strings(&["https://e.com/c"])),
        warnings: strings(&["First."]),
        ..Page::default()
    };
    p.metadata.text("title", "Hi");
    p.extra.text("screenshot", "data:");
    let spec = ScrapeSpec { warnings: strings(&["Second."]), ..ScrapeSpec::default() };
    assert_eq!(
        document("https://e.com/a", &spec, &p),
        "{\"markdown\":\"# Hi \\\"there\\\"\\n\",\"links\":[\"https://e.com/c\"],\"screenshot\":\"data:\",\"warning\":\"First. Second.\",\"metadata\":{\"title\":\"Hi\",\"sourceURL\":\"https://e.com/a\",\"url\":\"https://e.com/b\",\"statusCode\":200,\"contentType\":\"text/html\",\"engine\":\"local-fetch\",\"creditsUsed\":0},\"source\":\"local\"}"
    );
    assert_eq!(
        document("https://e.com/a", &ScrapeSpec::default(), &Page::default()),
        "{\"metadata\":{\"sourceURL\":\"https://e.com/a\",\"url\":\"https://e.com/a\",\"statusCode\":200,\"engine\":\"local-fetch\",\"creditsUsed\":0}}"
    );
}

#[test]
fn a_document_that_is_json_already_keeps_its_own_warning() {
    let spec = ScrapeSpec { warnings: strings(&["Ours."]), ..ScrapeSpec::default() };
    let theirs = Scraped::Document("{\"markdown\":\"x\",\"warning\":\"Theirs.\"}".into());
    assert_eq!(scrape_reply("https://e.com/", &spec, &theirs).body, "{\"success\":true,\"data\":{\"markdown\":\"x\",\"warning\":\"Theirs. Ours.\"}}");
    let plain = Scraped::Document("{\"a\":1}".into());
    assert_eq!(scrape_reply("https://e.com/", &ScrapeSpec::default(), &plain).body, "{\"success\":true,\"data\":{\"a\":1}}");
}

#[test]
fn faults_carry_their_status() {
    let r = scrape_reply("https://e.com/", &ScrapeSpec::default(), &Scraped::Failed(Fault::new("SCRAPE_TIMEOUT", "The scrape timed out.")));
    assert_eq!((r.status, r.body.as_str()), (408, "{\"success\":false,\"code\":\"SCRAPE_TIMEOUT\",\"error\":\"The scrape timed out.\"}"));
    assert_eq!(status_of("SOMETHING_ELSE"), 502);
}

#[test]
fn a_maps_reply() {
    assert_eq!(map_reply(&[], &[]).body, "{\"success\":true,\"links\":[]}");
    assert_eq!(
        map_reply(&strings(&["https://a/", "https://b/"]), &strings(&["Note."])).body,
        "{\"success\":true,\"links\":[{\"url\":\"https://a/\"},{\"url\":\"https://b/\"}],\"warning\":\"Note.\"}"
    );
}

#[test]
fn every_reply_is_json_whatever_a_page_wrote() {
    let nasty = "\u{0}\u{1f}\u{7f}\u{2028}é\\\"";
    let mut p = Page { markdown: Some(nasty.into()), ..Page::default() };
    p.metadata.text("a\"b\\", "\n");
    let v: Value = serde_json::from_str(&scrape_reply("https://e.com/", &ScrapeSpec::default(), &Scraped::Page(Box::new(p))).body).unwrap();
    assert_eq!(v["data"]["markdown"], nasty);
    assert_eq!(v["data"]["metadata"]["a\"b\\"], "\n");
}

#[test]
fn only_programs_on_this_machine_may_use_serve() {
    for h in ["127.0.0.1:3002", "localhost", "LOCALHOST.:80", "[::1]:3002", ""] {
        assert!(local_caller(h, "", &[]), "{h}");
    }
    for h in ["example.org", "127.0.0.1.example.org", "localhost.example.org", "[::1].example.org", "10.0.0.1"] {
        assert!(!local_caller(h, "", &[]), "{h}");
    }
    for o in ["http://localhost:5173", "https://localhost"] {
        assert!(local_caller("localhost", o, &[]), "{o}");
    }
    for o in ["null", "file://", "https://example.org", "http://localhost.example.org"] {
        assert!(!local_caller("localhost", o, &[]), "{o}");
    }
}

#[test]
fn serve_answers_to_a_name_given_with_allowed_host_and_only_to_that_name() {
    let docker = [host_name("Host.Docker.Internal:3002")];
    for h in ["host.docker.internal:3002", "HOST.docker.internal.", "localhost:3002"] {
        assert!(local_caller(h, "", &docker));
    }
    for h in ["docker.internal", "host.docker.internal.example.org", "example.org"] {
        assert!(!local_caller(h, "", &docker));
    }
    assert!(local_caller("host.docker.internal", "http://host.docker.internal:8080", &docker));
    assert!(!local_caller("host.docker.internal", "https://example.org", &docker));
}

/// Host, Origin, Sec-Fetch-Site, Authorization.
fn verdict(g: &Gate, c: [&str; 4]) -> u16 {
    let [host, origin, fetch_site, authorization] = c.map(str::to_owned);
    g.refusal(&Caller { host, origin, fetch_site, authorization }).map_or(200, |r| r.status)
}

#[test]
fn a_token_is_asked_of_everybody() {
    let g = Gate { token: "s3cret".into(), ..Gate::default() };
    for (authorization, want) in [("", 401), ("Bearer s3cre", 401), ("s3cret", 401), ("Bearer s3cret", 200), ("bearer s3cret", 200), ("Bearé", 401)] {
        assert_eq!(verdict(&g, ["localhost", "", "", authorization]), want, "{authorization}");
    }
    assert_eq!(verdict(&Gate::default(), ["localhost", "", "", "Bearer fc-anything"]), 200);
}

#[test]
fn a_web_page_is_refused_also_when_its_request_says_no_origin() {
    let open = Gate::default();
    assert_eq!(verdict(&open, ["localhost", "", "cross-site", ""]), 403);
    assert_eq!(verdict(&open, ["localhost", "", "same-site", ""]), 403);
    assert_eq!(verdict(&open, ["localhost", "", "none", ""]), 200);
    assert_eq!(verdict(&open, ["localhost", "https://evil.example", "cross-site", ""]), 403);
    // A page served from this machine, on another port.
    assert_eq!(verdict(&open, ["localhost:3002", "http://localhost:5173", "same-site", ""]), 200);
    assert_eq!(verdict(&open, ["evil.example", "", "", ""]), 403);
    assert_eq!(verdict(&Gate { hosts: strings(&["10.0.0.5"]), ..Gate::default() }, ["10.0.0.5:3002", "", "", ""]), 200);
}

#[test]
fn authority_injection_and_malformed_ports_are_refused() {
    let open = Gate::default();
    for h in [
        "localhost:80@evil.com",
        "[::1]:80@evil.com",
        "localhost:abc",
        "localhost:99999",
        "localhost:80/path",
        "localhost:80?x=1",
        "localhost:80#frag",
        "127.0.0.1:80@evil.com",
        "[::1]extra",
        "localhost:",
    ] {
        assert_eq!(verdict(&open, [h, "", "", ""]), 403, "{h}");
    }
    for o in ["http://localhost:80@evil.com", "https://[::1]:80@evil.com", "http://localhost:80/foo", "localhost", "ftp://localhost"] {
        assert_eq!(verdict(&open, ["localhost", o, "", ""]), 403, "{o}");
    }
    assert!(is_json_type("application/json"));
    assert!(is_json_type("application/json; charset=utf-8"));
    assert!(!is_json_type("application/jsonx"));
}
