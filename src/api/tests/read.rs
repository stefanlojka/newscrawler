use super::super::read::{SCRAPE_OWN, scrape_spec};
use super::*;

fn config() -> Config {
    Config { version: "0.6.0".into(), ..Config::new([7; 32]) }
}

fn ask(method: &str, path: &str, body: &str) -> String {
    let r = Request { method: method.into(), path: path.into(), body: body.into(), host: "localhost:3002".into(), ..Request::default() };
    match read(&config(), &r) {
        Call::Reply(p) => format!("{} {}", p.status, p.body),
        Call::Scrape { url, spec } => format!("scrape {url} {} {}", names(&spec), spec.warnings.len()),
        Call::Map { search, .. } => format!("map {search}"),
        Call::Job(_) => "job".into(),
        Call::Forward => "forward".into(),
    }
}

fn post(path: &str, body: &str) -> String {
    ask("POST", path, body)
}

fn names(s: &ScrapeSpec) -> String {
    s.formats.iter().map(|f| format!("{},", f.name)).collect()
}

fn read_spec(options: &str, own: &[&str]) -> Result<ScrapeSpec, Fault> {
    let support = Support { options: strings(own), ..Support::default() };
    scrape_spec(&serde_json::from_str(options).unwrap(), &support, SCRAPE_OWN)
}

fn spec_of(options: &str) -> ScrapeSpec {
    read_spec(options, &["headers", "includeTags", "excludeTags"]).unwrap()
}

#[test]
fn routes() {
    assert_eq!(ask("GET", "/health", ""), "200 {\"status\":\"ok\",\"engine\":\"newscrawler\",\"version\":\"0.6.0\"}");
    assert_eq!(post("/v2/scrape", "{\"url\":\"example.com\"}"), "scrape https://example.com/ markdown, 0");
    assert_eq!(post("/v1/scrape/", "{\"url\":\" http://example.com/a b \"}"), "scrape http://example.com/a%20b markdown, 0");
    assert_eq!(post("/v2/map", "{\"url\":\"example.com\",\"search\":\"docs\"}"), "map docs");
    assert_eq!(post("/v2/crawl", "{\"url\":\"example.com\"}"), "job");
    assert_eq!(post("/v2/batch/scrape", "{\"urls\":[\"example.com\"]}"), "job");
    for path in ["/v2/crawl/abc", "/v2/crawl/abc/errors", "/v2/crawl/active"] {
        assert_eq!(ask("GET", path, ""), "job");
    }
    assert_eq!(ask("DELETE", "/v2/batch/scrape/abc", ""), "job");
}

#[test]
fn what_is_not_served_here_is_the_clouds_or_nobodys() {
    for path in ["/v2/search", "/v2/agent/123", "/v2/crawl/params-preview", "/v2/monitor/"] {
        assert_eq!(post(path, "{}"), "forward");
    }
    assert_eq!(post("/v2/scrape", "{\"alexandria\":[]}"), "forward");
    assert!(post("/v3/scrape", "{}").starts_with("404 {\"success\":false,\"code\":\"NOT_FOUND\""));
    assert!(ask("GET", "/v2/scrape", "").starts_with("405 "));
    assert!(ask("PUT", "/v2/crawl/abc", "").starts_with("405 "));
}

#[test]
fn requests_that_make_no_sense_are_a_400_that_says_why() {
    for (path, body, why) in [
        ("/v2/scrape", "", "must be JSON"),
        ("/v2/scrape", "[1]", "must be a JSON object"),
        ("/v2/scrape", "{}", "'url' field is required"),
        ("/v2/scrape", "{\"url\":5}", "'url' field must be text"),
        ("/v2/scrape", "{\"url\":\"  \"}", "'url' field is required"),
        ("/v2/scrape", "{\"url\":\"about:blank\"}", "Invalid URL"),
        ("/v2/scrape", "{\"url\":\"file:///etc/passwd\"}", "Only http and https"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"formats\":\"markdown\"}", "'formats' must be a list"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"formats\":[{}]}", "a name or an object"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"timeout\":\"5\"}", "'timeout' must be a number"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"timeout\":0}", "more than 0"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"timeout\":-1}", "'timeout' must be a number"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"includeTags\":[1]}", "'includeTags' must be a list of text"),
        ("/v2/scrape", "{\"url\":\"a.com\",\"headers\":{\"X\":\"a\\r\\nY: b\"}}", "not a valid HTTP header"),
        ("/v2/crawl", "{\"url\":\"a.com\",\"sitemap\":\"maybe\"}", "'sitemap' must be"),
        ("/v2/crawl", "{\"url\":\"a.com\",\"delay\":1000}", "'delay' is in seconds"),
        ("/v2/crawl", "{\"url\":\"a.com\",\"includePaths\":[\"(\"]}", "Invalid path pattern '('"),
        ("/v2/crawl", "{\"url\":\"a.com\",\"excludePaths\":[\"a(?=b)\"]}", "Invalid path pattern"),
        ("/v2/crawl", "{\"url\":\"a.com\",\"scrapeOptions\":[]}", "'scrapeOptions' must be an object"),
        ("/v2/batch/scrape", "{\"urls\":[]}", "at least one URL"),
        ("/v2/batch/scrape", "{\"urls\":[\"a.com\",\"ftp://b\"],\"ignoreInvalidURLs\":false}", "Invalid URL 'ftp://b'"),
    ] {
        let got = post(path, body);
        assert!(got.starts_with("400 {\"success\":false,\"code\":\"BAD_REQUEST\"") && got.contains(why), "{body}: {got}");
    }
}

#[test]
fn an_address_with_a_login_is_refused_and_the_answer_does_not_repeat_it() {
    for url in [
        "https://user:secret@e.com/",
        "user:secret@e.com",
        "https://secret@e.com/a",
        "https://:secret@e.com/",
        "https://user:s@secret@e.com/",
        " HTTP://user:secret@e.com ",
        "ftp://user:secret@e.com/",
        "https://user:secret/@e.com/",
        "https://user:secret#@e.com/",
        "https://user:secret@",
    ] {
        let one = format!("{{\"url\":\"{url}\"}}");
        for (path, body) in [
            ("/v2/scrape", one.clone()),
            ("/v2/map", one.clone()),
            ("/v2/crawl", one),
            ("/v2/batch/scrape", format!("{{\"urls\":[\"{url}\"]}}")),
            ("/v2/batch/scrape", format!("{{\"urls\":[\"e.com\",\"{url}\"],\"ignoreInvalidURLs\":false}}")),
        ] {
            let got = post(path, &body);
            let good = got.starts_with("400 ") && got.contains("login") && got.contains("Authorization header");
            assert!(good && !got.contains("secret"), "{body}: {got}");
        }
        assert!(!without_login(url).contains("secret"), "{url}");
    }
    assert_eq!(without_login("user:secret@e.com/a?b=c@d#e"), "https://e.com/a?b=c@d#e");
    for url in ["https://e.com/@user", "https://e.com/?mail=a@b.c", "e.com/@user", "https://e.com/#a@b"] {
        assert_eq!(without_login(url), url);
        assert!(post("/v2/scrape", &format!("{{\"url\":\"{url}\"}}")).starts_with("scrape https://e.com/"));
    }
}

#[test]
fn formats_names_objects_aliases_and_a_warning_for_the_rest() {
    let s = spec_of("{\"formats\":[\"markdown\",{\"type\":\"json\",\"schema\":{}},\"links\",\"summary\",\"markdown\",\"raw_html\"]}");
    assert_eq!(names(&s), "markdown,links,rawHtml,");
    assert_eq!(s.warnings, ["These formats are not produced by the local engine and were skipped: json, summary."]);
    assert_eq!(names(&spec_of("{\"formats\":[]}")), "markdown,");
    assert_eq!(names(&spec_of("{\"formats\":null}")), "markdown,");
    assert_eq!(names(&spec_of("{\"formats\":[\"screenshot@fullPage\"]}")), "");
}

#[test]
fn options_that_do_nothing_here_are_named_and_defaults_are_not() {
    let s = spec_of("{\"url\":\"x\",\"waitFor\":500,\"mobile\":true,\"actions\":[{\"type\":\"wait\"}],\"location\":{\"country\":\"DE\"},\"nonsense\":1}");
    assert_eq!(s.warnings, ["These options are not supported by this server and were ignored: waitFor, mobile, actions, location, nonsense."]);
    let quiet = spec_of(
        "{\"waitFor\":0,\"mobile\":false,\"actions\":[],\"fastMode\":true,\"blockAds\":false,\"proxy\":\"auto\",\"maxAge\":3600000,\"storeInCache\":true,\"removeBase64Images\":true,\"parsers\":[\"pdf\"],\"skipTlsVerification\":false,\"location\":null,\"origin\":\"js-sdk@4\",\"integration\":\"x\"}",
    );
    assert!(quiet.warnings.is_empty());
    assert_eq!(spec_of("{\"parsers\":[]}").warnings.len(), 1);
    let many: String = (0..500).map(|i| format!("\"o{i}\":1,")).collect();
    assert!(spec_of(&format!("{{{many}\"z\":1}}")).warnings[0].ends_with("and 481 more."));
}

#[test]
fn options_the_host_supports_are_read() {
    let s = read_spec(
        "{\"waitFor\":250,\"mobile\":true,\"headers\":{\"X-A\":\"1\"},\"includeTags\":[\"article\"],\"excludeTags\":[\".ad\"],\"timeout\":5000.0,\"onlyMainContent\":false}",
        &["waitFor", "mobile", "headers", "includeTags", "excludeTags"],
    )
    .unwrap();
    assert!(s.wait_for_ms == 250 && s.timeout_ms == 5000 && !s.only_main_content && s.warnings.is_empty());
    assert_eq!(s.other, [("mobile".to_owned(), "true".to_owned())]);
    assert_eq!(s.headers, [("X-A".to_owned(), "1".to_owned())]);
    assert_eq!((s.include_tags, s.exclude_tags), (strings(&["article"]), strings(&[".ad"])));
}

#[test]
fn same_page_links_is_read_by_a_host_that_has_it_and_named_by_one_that_does_not() {
    for (options, kept) in [("{}", true), ("{\"samePageLinks\":null}", true), ("{\"samePageLinks\":true}", true), ("{\"samePageLinks\":false}", false)] {
        let s = read_spec(options, &["samePageLinks"]).unwrap();
        assert!(s.same_page_links == kept && s.warnings.is_empty() && s.other.is_empty());
        let without = read_spec(options, &[]).unwrap();
        assert!(without.same_page_links && without.warnings.is_empty() == kept);
    }
    for value in ["\"no\"", "0", "[]"] {
        let wrong = read_spec(&format!("{{\"samePageLinks\":{value}}}"), &["samePageLinks"]).unwrap_err();
        assert_eq!(wrong.error, "'samePageLinks' must be true or false.");
    }
}

#[test]
fn batch_invalid_urls_redacts_logins_when_ignored_by_default() {
    let r = Request {
        method: "POST".into(),
        path: "/v2/batch/scrape".into(),
        body: "{\"urls\":[\"https://user:secret@e.com/\",\"https://e.com/ok\"]}".into(),
        host: "localhost:3002".into(),
        ..Request::default()
    };
    let Call::Job(JobCall::Start { target, invalid, .. }) = read(&config(), &r) else { panic!("expected batch job") };
    assert_eq!(target, "https://e.com/ok");
    assert_eq!(invalid, ["https://e.com/"]);
    assert!(!invalid[0].contains("secret"));
}

#[test]
fn routing_methods_supported_option_types_and_endpoint_specific_options() {
    // Non-GET /errors returns 405 instead of forwarding; DELETE /v2/crawl/active returns 405; POST /health returns 405.
    assert!(ask("POST", "/v2/crawl/abc/errors", "").starts_with("405 "));
    assert!(ask("DELETE", "/v2/crawl/active", "").starts_with("405 "));
    assert!(ask("POST", "/health", "").starts_with("405 "));
    // Supported options must not have type errors swallowed by harmless().
    assert!(read_spec("{\"headers\":false}", &["headers"]).is_err());
    assert!(read_spec("{\"headers\":[]}", &["headers"]).is_err());
    assert!(read_spec("{\"includeTags\":false}", &["includeTags"]).is_err());
    assert!(read_spec("{\"includeTags\":{}}", &["includeTags"]).is_err());
    assert!(read_spec("{\"excludeTags\":false}", &["excludeTags"]).is_err());
    // Valid empty defaults still work cleanly.
    assert!(read_spec("{\"headers\":{},\"includeTags\":[]}", &["headers", "includeTags"]).unwrap().warnings.is_empty());
    // proxy and timeoutBehavior value domains are not conflated.
    assert_eq!(spec_of("{\"proxy\":\"fail\"}").warnings.len(), 1);
    assert_eq!(spec_of("{\"timeoutBehavior\":\"auto\"}").warnings.len(), 1);
    // Crawl warns on map-only options; map warns on crawl-only options.
    let Call::Job(JobCall::Start { warnings, target, .. }) = read(
        &config(),
        &Request {
            method: "POST".into(),
            path: "/v2/crawl".into(),
            body: "{\"url\":\" example.com \",\"includeSubdomains\":true}".into(),
            host: "localhost".into(),
            ..Request::default()
        },
    ) else {
        panic!("expected crawl");
    };
    assert_eq!(target, "https://example.com/");
    assert!(warnings.iter().any(|w| w.contains("includeSubdomains")));
    let Call::Map { warnings: map_w, .. } = read(
        &config(),
        &Request {
            method: "POST".into(),
            path: "/v2/map".into(),
            body: "{\"url\":\"example.com\",\"allowSubdomains\":true}".into(),
            host: "localhost".into(),
            ..Request::default()
        },
    ) else {
        panic!("expected map");
    };
    assert!(map_w.iter().any(|w| w.contains("allowSubdomains")));
}
