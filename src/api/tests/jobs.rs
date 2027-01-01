use super::*;

fn jobs() -> Jobs {
    Jobs::new(Config { ttl_ms: 1000, page_bytes: 50, held_bytes: 200, ..Config::new([1; 32]) })
}

fn call(j: &mut Jobs, method: &str, path: &str, query: &str, body: &str, now_ms: u64) -> (Reply, String) {
    let r = Request { method: method.into(), path: path.into(), query: query.into(), body: body.into(), host: "h:1".into() };
    match read(&Config::new([1; 32]), &r) {
        Call::Job(c) => {
            let (p, id) = j.handle(c, now_ms);
            (p, id.unwrap_or_default())
        }
        Call::Reply(p) => (p, String::new()),
        _ => panic!("neither a job nor a reply"),
    }
}

fn get(j: &mut Jobs, path: &str, now_ms: u64) -> Reply {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    call(j, "GET", path, query, "", now_ms).0
}

fn start(j: &mut Jobs, n: usize) -> String {
    let urls: Vec<String> = (0..n).map(|i| format!("\"https://e.com/{i}\"")).collect();
    call(j, "POST", "/v2/batch/scrape", "", &format!("{{\"urls\":[{}]}}", urls.join(",")), 0).1
}

/// Lands every page of job `id` as `doc`.
fn finish(j: &mut Jobs, id: &str, doc: &str, now_ms: u64) {
    while let Step::Fetch(t) = j.next(id, now_ms) {
        j.landed(id, &t, Landed::Page { url: t.url.clone(), links: vec![] }, doc.into(), now_ms);
    }
}

#[test]
fn a_job_from_start_to_end() {
    let mut j = jobs();
    let (started, id) = call(&mut j, "POST", "/v2/batch/scrape", "", "{\"urls\":[\"https://e.com/a\",\"ftp://x\"],\"waitFor\":5}", 0);
    assert!(started.status == 200 && id.len() == 36 && id.as_bytes()[14] == b'4');
    assert_eq!(
        started.body,
        format!(
            "{{\"success\":true,\"id\":\"{id}\",\"url\":\"http://h:1/v2/batch/scrape/{id}\",\"invalidURLs\":[\"ftp://x\"],\"warning\":\"These options are not supported by this server and were ignored: waitFor.\"}}"
        )
    );
    let path = format!("/v2/batch/scrape/{id}");
    let running = get(&mut j, &path, 10).body;
    assert!(running.starts_with("{\"success\":true,\"status\":\"scraping\",\"total\":1,\"completed\":0,\"creditsUsed\":0,\"expiresInSeconds\":1,\"expiresAt\":\"1970-01-01T00:00:01.01Z"), "{running}");
    finish(&mut j, &id, "{\"markdown\":\"a\"}", 20);
    let done = get(&mut j, &path, 30).body;
    assert!(done.contains("\"status\":\"completed\",\"total\":1,\"completed\":1,"));
    assert!(done.ends_with("\"data\":[{\"markdown\":\"a\"}]}"));
    // A crawl's address does not show a batch.
    assert_eq!(get(&mut j, &format!("/v2/crawl/{id}"), 30).status, 404);
}

#[test]
fn times_are_rfc_3339() {
    for (ms, want) in [
        (0, "1970-01-01T00:00:00Z"),
        (951_782_400_000, "2000-02-29T00:00:00Z"),
        (1_798_675_199_120, "2026-12-30T23:59:59.12Z"),
        (4_107_542_400_001, "2100-03-01T00:00:00.001Z"),
    ] {
        assert_eq!(time_text(ms), want);
    }
}

#[test]
fn ids_differ_from_each_other_and_from_another_servers() {
    let mut j = jobs();
    let (a, b) = (start(&mut j, 1), start(&mut j, 1));
    let c = start(&mut Jobs::new(Config::new([2; 32])), 1);
    assert!(a != b && a != c);
}

#[test]
fn large_results_come_in_pages_that_fit_together() {
    let mut j = jobs();
    let id = start(&mut j, 5);
    finish(&mut j, &id, "{\"markdown\":\"twenty\"}", 0);
    let path = format!("/v2/batch/scrape/{id}");
    assert!(get(&mut j, &path, 0).body.contains(&format!("\"next\":\"http://h:1{path}?skip=2\"")));
    assert!(get(&mut j, &format!("{path}?skip=2"), 0).body.contains("?skip=4\""));
    let three = get(&mut j, &format!("{path}?skip=4"), 0).body;
    assert!(!three.contains("\"next\"") && three.ends_with("\"data\":[{\"markdown\":\"twenty\"}]}"));
    assert!(get(&mut j, &format!("{path}?skip=1&limit=1"), 0).body.contains("?skip=2&limit=1\""));
    assert!(get(&mut j, &format!("{path}?skip=99"), 0).body.ends_with("\"data\":[]}"));
    assert_eq!(get(&mut j, &format!("{path}?skip=x"), 0).status, 400);
    assert!(!get(&mut j, &format!("{path}?limit=0"), 0).body.contains("\"next\""));
}

#[test]
fn a_cancelled_job_stops_and_cancelling_a_finished_one_changes_nothing() {
    let mut j = jobs();
    let (_, id) = call(&mut j, "POST", "/v2/crawl", "", "{\"url\":\"e.com\"}", 0);
    let path = format!("/v2/crawl/{id}");
    let t = fetch(j.next(&id, 0));
    assert!(get(&mut j, "/v2/crawl/active", 0).body.contains(&id));
    assert_eq!(call(&mut j, "DELETE", &path, "", "", 0).0.body, "{\"success\":true,\"status\":\"cancelled\"}");
    assert!(matches!(j.next(&id, 0), Step::Done));
    assert!(!j.landed(&id, &t, Landed::Robots(Robots::default()), String::new(), 0));
    assert!(get(&mut j, &path, 0).body.contains("\"status\":\"cancelled\""));
    assert_eq!(get(&mut j, "/v2/crawl/active", 0).body, "{\"success\":true,\"crawls\":[]}");
    let b = start(&mut j, 1);
    finish(&mut j, &b, "{}", 0);
    let cancelled = call(&mut j, "DELETE", &format!("/v2/batch/scrape/{b}"), "", "", 0).0.body;
    assert_eq!(cancelled, "{\"success\":true,\"status\":\"completed\"}");
    assert_eq!(call(&mut j, "DELETE", "/v2/crawl/nope", "", "", 0).0.status, 404);
}

#[test]
fn a_job_is_dropped_when_nobody_has_asked_for_it_for_a_while() {
    let mut j = jobs();
    let id = start(&mut j, 1);
    let path = format!("/v2/batch/scrape/{id}");
    assert_eq!(get(&mut j, &path, 999).status, 200);
    assert_eq!(get(&mut j, &path, 1998).status, 200);
    let gone = get(&mut j, &path, 2998);
    assert!(gone.status == 404 && gone.body.contains("JOB_NOT_FOUND"));
    assert!(matches!(j.next(&id, 2998), Step::Done) && j.held() == 0);
}

#[test]
fn results_that_do_not_fit_in_memory_end_the_job_and_say_so() {
    let mut j = jobs();
    let doc = format!("{{\"markdown\":\"{}\"}}", "x".repeat(80));
    let old = start(&mut j, 1);
    finish(&mut j, &old, &doc, 0);
    let id = start(&mut j, 9);
    finish(&mut j, &id, &doc, 0);
    // The finished job made room first.
    assert_eq!(get(&mut j, &format!("/v2/batch/scrape/{old}"), 0).status, 404);
    let r = get(&mut j, &format!("/v2/batch/scrape/{id}"), 0).body;
    assert!(r.contains("\"status\":\"failed\",\"total\":9,\"completed\":3") && r.contains("Stopped early"), "{r}");
}

#[test]
fn errors_and_what_robots_txt_forbade() {
    let mut j = jobs();
    let (_, id) = call(&mut j, "POST", "/v2/crawl", "", "{\"url\":\"e.com\",\"sitemap\":\"skip\"}", 0);
    let r = fetch(j.next(&id, 0));
    j.landed(&id, &r, Landed::Robots(parse_robots("User-agent: *\nDisallow: /\n")), String::new(), 0);
    assert!(matches!(j.next(&id, 0), Step::Done));
    assert_eq!(get(&mut j, &format!("/v2/crawl/{id}/errors"), 0).body, "{\"success\":true,\"errors\":[],\"robotsBlocked\":[\"https://e.com/\"]}");
    assert!(get(&mut j, &format!("/v2/crawl/{id}"), 0).body.contains("robots.txt does not allow"));
    let b = start(&mut j, 1);
    let t = fetch(j.next(&b, 0));
    j.landed(&b, &t, Landed::Failed(Fault::new("FETCH_FAILED", "no")), String::new(), 0);
    let errors = get(&mut j, &format!("/v2/batch/scrape/{b}/errors"), 0).body;
    assert!(errors.contains(&format!(
        "\"errors\":[{{\"id\":\"{b}-0\",\"url\":\"https://e.com/0\",\"code\":\"FETCH_FAILED\",\"error\":\"no\",\"timestamp\":\"1970-01-01T"
    )));
    // Cross-endpoint errors and cancel must return 404.
    assert_eq!(get(&mut j, &format!("/v2/crawl/{b}/errors"), 0).status, 404);
    assert_eq!(call(&mut j, "DELETE", &format!("/v2/crawl/{b}"), "", "", 0).0.status, 404);
}

#[test]
fn failed_job_from_memory_limit_refreshes_expiry_timestamp() {
    let mut j = jobs();
    let doc = format!("{{\"markdown\":\"{}\"}}", "x".repeat(80));
    let id = start(&mut j, 9);
    // Land at t = 900 (near ttl = 1000); failure must refresh touched_ms to 900, not leave it at 0.
    finish(&mut j, &id, &doc, 900);
    assert_eq!(get(&mut j, &format!("/v2/batch/scrape/{id}"), 1500).status, 200);
}

#[test]
fn a_waiting_job_has_one_alarm_and_says_no_more_than_needed() {
    let mut j = jobs();
    let id = start(&mut j, 1);
    assert!(j.wakes(&id, 1000, 0));
    // It comes back before that anyway.
    assert!(!j.wakes(&id, 1000, 10) && !j.wakes(&id, 5000, 999));
    assert!(j.wakes(&id, 500, 10), "sooner than planned");
    assert!(j.wakes(&id, 2000, 500), "the last one has rung");
    assert!(!j.wakes("nobody", 1, 0));
    let lines = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
    assert_eq!(super::super::jobs::told(&lines(6)), lines(6));
    assert_eq!(super::super::jobs::told(&lines(9)), ["0", "1", "2", "(4 more like these.)", "7", "8"]);
}
