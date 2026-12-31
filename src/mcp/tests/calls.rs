use super::super::args::{checked_args, host_hidden};
use super::super::catalog::{Place, Reach, about, tool, tool_list, tools};
use super::super::fit::{Again, fit_list, fit_page, grouped};
use super::super::json::{Obj, members, pretty};
use super::super::session::{Caller, Shelf};
use super::{Fake, lines, next_offset, session_of};
use crate::cloud::text_at;
use serde_json::{Value, json};
use std::time::Duration;

/// What a call to `tool` is refused for, or its arguments as they are after the check.
fn checked(name: &str, args: Value) -> String {
    checked_args(&tool(name).unwrap().input, args).map_or_else(|e| e, |v| v.to_string())
}

// The refusals are firecrawl-mcp 3.47.0's own, word for word.
#[test]
fn arguments_are_refused_in_firecrawl_mcps_words() {
    let names = [
        "markdown",
        "html",
        "rawHtml",
        "screenshot",
        "links",
        "images",
        "emails",
        "phoneNumbers",
        "summary",
        "changeTracking",
        "branding",
        "json",
        "parse",
        "query",
        "audio",
        "network",
        "file",
        "pdf",
    ];
    let formats = names.map(|n| format!("\"{n}\"")).join("|");
    let scrape = |more: Value| {
        let mut args = json!({ "url": "https://a.com" });
        args.as_object_mut().unwrap().extend(members(more));
        checked("firecrawl_scrape", args)
    };
    assert_eq!(scrape(json!({ "url": 5 })), "url: Invalid input: expected string, received number");
    assert_eq!(scrape(json!({ "url": "ftp://x" })), "url: Invalid URL");
    assert_eq!(scrape(json!({ "url": "x y" })), "url: Invalid URL");
    assert_eq!(
        scrape(json!({ "formats": ["nope"], "waitFor": "x" })),
        format!("formats.0: Invalid option: expected one of {formats}, waitFor: Invalid input: expected number, received string")
    );
    assert_eq!(scrape(json!({ "formats": "markdown" })), "formats: Invalid input: expected array, received string");
    assert_eq!(scrape(json!({ "formats": [{ "type": "json", "bad": 1 }] })), format!("formats.0: Invalid option: expected one of {formats}"));
    assert_eq!(scrape(json!({ "pdfOptions": { "maxPages": 0 } })), "pdfOptions.maxPages: Too small: expected number to be >=1");
    assert_eq!(scrape(json!({ "pdfOptions": { "maxPages": 1.5 } })), "pdfOptions.maxPages: Invalid input: expected int, received number");
    assert_eq!(scrape(json!({ "networkOptions": { "urls": [] } })), "networkOptions.urls: Too small: expected array to have >=1 items");
    assert_eq!(scrape(json!({ "networkOptions": {} })), "networkOptions.urls: Invalid input: expected array, received undefined");
    assert_eq!(scrape(json!({ "mobile": "yes" })), "mobile: Invalid input: expected boolean, received string");
    assert_eq!(checked("firecrawl_map", json!({})), "url: Invalid input: expected string, received undefined");
    assert_eq!(
        checked("firecrawl_map", json!({ "url": "https://a.com", "sitemap": "x" })),
        "sitemap: Invalid option: expected one of \"include\"|\"skip\"|\"only\""
    );
    let create = |args| checked("firecrawl_batch_create", args);
    assert_eq!(create(json!({ "ops": [] })), "ops: Too small: expected array to have >=1 items");
    assert_eq!(create(json!({ "ops": [{ "op": "scrape", "url": "nope" }] })), "ops.0.url: Invalid URL");
    assert_eq!(create(json!({ "ops": [{ "op": "zip" }] })), "ops.0.op: Invalid option: expected one of \"search\"|\"scrape\"|\"pipe\"|\"alexandria\"");
    assert_eq!(create(json!({ "label": "" })), "label: Too small: expected string to have >=1 characters");
    assert_eq!(create(json!({ "concurrency": 501 })), "concurrency: Too big: expected number to be <=500");
    assert_eq!(
        checked("firecrawl_batch_run", json!({ "jobId": "my-job", "ops": [{ "op": "scrape", "url": "https://a.com" }] })),
        "jobId: jobId must be an opaque job_... handle returned by firecrawl_batch_create, or \"new\" to create a new job and run ops in one call (never an invented name or slug)."
    );
}

#[test]
fn shapes_agents_often_send_are_put_right() {
    for (name, args, want) in [
        (
            "map",
            r#"{"url":" example.com/a ","limit":"10","search":null,"includeSubdomains":"True","junk":1}"#,
            r#"{"url":"https://example.com/a","includeSubdomains":true,"limit":10}"#,
        ),
        ("map", r#"{"url":"HTTPS:/example.com"}"#, r#"{"url":"HTTPS://example.com"}"#),
        ("map", r#"{"url":"//example.com","limit":"-1.50"}"#, r#"{"url":"https://example.com","limit":-1.5}"#),
        ("scrape", r#"{"url":"a.com","formats":"[\"html\"]"}"#, r#"{"url":"https://a.com","formats":["html"]}"#),
        (
            "scrape",
            r#"{"url":"a.com","formats":[{"type":"markdown"},{"type":"json","prompt":"p"}]}"#,
            r#"{"url":"https://a.com","formats":["markdown","json"],"jsonOptions":{"prompt":"p"}}"#,
        ),
        (
            "crawl",
            r#"{"url":"a.com","scrapeOptions":{"formats":[{"type":"links","includeText":true}],"mobile":null}}"#,
            r#"{"url":"https://a.com","scrapeOptions":{"formats":["links"],"linksOptions":{"includeText":true}}}"#,
        ),
        ("scrape", r#"{"url":"a.com","queryOptions":"{\"prompt\":\"q\"}"}"#, r#"{"url":"https://a.com","queryOptions":{"prompt":"q","mode":"freeform"}}"#),
        ("batch_export", r#"{"jobId":"job_1"}"#, r#"{"jobId":"job_1","format":"markdown"}"#),
    ] {
        assert_eq!(checked(&format!("firecrawl_{name}"), serde_json::from_str(args).unwrap()), want);
    }
}

#[test]
fn a_host_the_client_hid_is_noticed_wherever_it_is() {
    assert!(host_hidden(&json!({ "a": [{ "url": "https://<scrubbed-url-domain>/x" }] })));
    assert!(!host_hidden(&json!({ "a": ["https://example.com"], "b": null })));
}

// ---- catalog ----

#[test]
fn every_listing_names_only_tools_it_lists() {
    for (cloud, count) in [(Reach::Off, 10), (Reach::Open, 11), (Reach::Account, 37)] {
        let list = tool_list(cloud);
        let shown = list["tools"].as_array().unwrap();
        assert_eq!(shown.len(), count);
        for t in tools() {
            if t.name.starts_with("firecrawl_monitor") || shown.iter().any(|s| text_at(s, "name") == t.name) {
                continue;
            }
            assert!(!shown.iter().any(|s| text_at(s, "description").contains(&t.name)), "{}", t.name);
            assert!(!about(cloud).contains(&t.name), "{}", t.name);
        }
        for s in shown {
            let here = tool(text_at(s, "name")).unwrap().place == Place::Here;
            // Answers of the Cloud are not held to a schema.
            assert_eq!(s.get("outputSchema").is_some(), here);
            assert!(s["outputSchema"].get("additionalProperties").is_none());
        }
    }
    assert_eq!(tools().iter().filter(|t| t.place == Place::Here && t.input.is_object()).count(), 10);
}

// ---- fitting ----

fn page(markdown: &str) -> Value {
    json!({ "markdown": markdown, "metadata": { "title": "T", "url": "https://a.com/" } })
}

fn again() -> Again {
    Again::of("firecrawl_scrape", members(json!({ "url": "https://a.com/" })))
}

#[test]
fn a_page_that_fits_is_left_alone() {
    assert_eq!(fit_page(page("short"), 0, 40_000, &again()), page("short"));
    let long = page(&lines(9000));
    assert_eq!(fit_page(long.clone(), 0, 0, &again()), long);
}

#[test]
fn reading_on_gives_back_every_byte_once() {
    let whole = lines(9000);
    let (mut got, mut offset, mut calls) = (String::new(), 0, 0);
    loop {
        let v = fit_page(page(&whole), offset, 40_000, &again());
        assert!(pretty(&v).len() <= 40_000);
        got += text_at(&v, "markdown");
        calls += 1;
        offset = next_offset(text_at(&v, "warning"));
        if offset == 0 {
            assert!(text_at(&v, "warning").ends_with("It ends here."));
            break;
        }
    }
    assert!(got == whole && calls < 7, "{calls}");
}

#[test]
fn what_else_was_asked_for_is_named_when_it_is_left_out() {
    let mut p = page(&lines(3000));
    p["html"] = lines(5000).into();
    p["summary"] = "small".into();
    let v = fit_page(p, 0, 40_000, &again());
    let says = text_at(&v, "warning");
    assert!(says.contains("`html` (") && says.contains("get it alone with firecrawl_scrape {\"url\":\"https://a.com/\",\"formats\":[\"html\"]}"), "{says}");
    assert!(text_at(&v, "summary") == "small" && v.get("html").is_none());
}

#[test]
fn an_offset_past_the_end_says_so() {
    assert_eq!(fit_page(page("abc"), 99, 40_000, &again())["warning"], "Offset 99 is past the end: `markdown` has 3 bytes.");
}

#[test]
fn a_huge_metadata_block_keeps_what_matters() {
    let mut meta: Obj = (0..3000).map(|i| (format!("og:tag{i}"), "some value here".into())).collect();
    meta.extend(members(json!({ "title": lines(500), "sourceURL": "https://a.com/" })));
    let got = fit_page(json!({ "markdown": "m", "metadata": meta }), 0, 40_000, &again());
    assert!(pretty(&got).len() < 12_000);
    assert_eq!(got["metadata"]["sourceURL"], "https://a.com/");
    assert!(text_at(&got, "warning").contains("metadata members were left out"));
}

#[test]
fn a_list_is_cut_between_entries_and_read_on_by_number() {
    let links: Vec<Value> = (0..5000).map(|i| format!("https://example.com/some/page/{i}").into()).collect();
    let first = fit_list(members(json!({ "success": true, "links": links })), "links", links, 0, 5000, "links", 40_000, &again());
    assert!(pretty(&first).len() <= 40_000);
    let n = first["links"].as_array().unwrap().len();
    assert!((501..5000).contains(&n));
    assert_eq!(next_offset(text_at(&first, "warning")), n);
    assert!(text_at(&first, "warning").contains(&format!("These are links 1 to {} of 5,000.", grouped(n))));
}

#[test]
fn a_crawls_first_page_is_shown_in_part_when_it_is_too_long_alone() {
    let v = fit_list(Obj::new(), "data", vec![page(&lines(9000)), page("second")], 0, 2, "pages", 40_000, &again());
    assert!(pretty(&v).len() <= 40_000);
    assert_eq!((v["data"].as_array().unwrap().len(), next_offset(text_at(&v, "warning"))), (1, 1));
    assert!(text_at(&v["data"][0], "warning").contains("Read the whole page with firecrawl_scrape"));
}

// ---- calls ----

const ROOM: usize = 40_000;

fn args(v: Value) -> Obj {
    members(v)
}

#[tokio::test]
async fn a_scrape_is_the_page_with_what_is_not_declared_left_out_of_the_structured_part() {
    let s = session_of(Fake::Api, ROOM, "");
    let asked = json!({ "url": "https://a.com/x", "timeout": 1000, "formats": ["markdown", "links"], "linksOptions": { "includeText": true }, "parsers": [], "includeTags": [] });
    let a = s.scrape(args(asked)).await.unwrap();
    assert!(!a.failed);
    assert_eq!(a.structured.unwrap().to_string(), r#"{"markdown":"Hello","metadata":{"sourceURL":"https://a.com/x","statusCode":200},"warning":"beside"}"#);
    assert!(a.text.starts_with("{\n  \"markdown\": \"Hello\",") && a.text.contains("\"source\": \"local\""));
    assert_eq!(
        s.host.first(),
        r#"POST /v2/scrape {"url":"https://a.com/x","timeout":45000,"formats":["markdown",{"type":"links","includeText":true}],"parsers":[]}"#
    );
}

#[tokio::test]
async fn reading_on_in_a_long_page_asks_for_it_once() {
    let s = session_of(Fake::Api, ROOM, "");
    let (mut got, mut offset) = (String::new(), 0);
    loop {
        let a = s.scrape(args(json!({ "url": "https://a.com/long", "offset": offset }))).await.unwrap();
        assert!(a.text.len() <= ROOM);
        let v: Value = serde_json::from_str(&a.text).unwrap();
        got += text_at(&v, "markdown");
        offset = next_offset(text_at(&v, "warning"));
        if offset == 0 {
            break;
        }
    }
    assert_eq!(got, lines(5000));
    assert_eq!(s.host.count("POST"), 1);
}

#[tokio::test(start_paused = true)]
async fn long_results_are_kept_for_a_while_and_only_the_newest() {
    let mut shelf = Shelf::default();
    (0..9).for_each(|i| shelf.keep(format!("k{i}"), json!(i)));
    assert_eq!((shelf.find("k0"), shelf.find("k1"), shelf.find("k8")), (None, Some(json!(1)), Some(json!(8))));
    tokio::time::advance(Duration::from_secs(16 * 60)).await;
    assert_eq!(shelf.find("k8"), None);
}

#[tokio::test]
async fn an_api_failure_keeps_its_code_and_its_words() {
    let s = session_of(Fake::Api, ROOM, "");
    let a = s.scrape(args(json!({ "url": "https://down.com" }))).await.unwrap_err();
    assert!(a.failed && a.text == "Tool 'firecrawl_scrape' execution failed: could not connect");
    assert_eq!(a.structured.unwrap().to_string(), r#"{"success":false,"error":{"code":"FETCH_FAILED","status":502,"message":"could not connect"}}"#);
    let b = s.scrape(args(json!({ "url": "https://odd.com" }))).await.unwrap_err();
    assert_eq!(
        b.structured.unwrap().to_string(),
        r#"{"success":false,"error":{"code":"server_error","status":500,"message":"Firecrawl request failed (HTTP 500)"}}"#
    );
}

#[tokio::test]
async fn options_that_make_no_sense_are_refused_before_anything_is_fetched() {
    let s = session_of(Fake::Api, ROOM, "");
    for bad in [
        json!({ "formats": ["json"] }),
        json!({ "formats": ["query"], "queryOptions": { "prompt": " " } }),
        json!({ "formats": ["parse"], "parseOptions": { "rules": { "a": "<b>" } } }),
        json!({ "formats": ["network"], "networkOptions": { "urls": ["https://"] } }),
        json!({ "formats": ["file", "markdown"] }),
        json!({ "formats": ["file"], "pdfOptions": { "maxPages": 2 } }),
    ] {
        let mut o = args(bad);
        o.insert("url".into(), "https://a.com".into());
        assert_eq!(s.scrape(o).await.unwrap_err().structured.unwrap()["error"]["code"], "invalid_request");
    }
    let bad = json!({ "url": "https://a.com", "scrapeOptions": { "formats": ["json"] } });
    assert!(s.crawl(args(bad), &Caller::of(false)).await.unwrap_err().failed);
    assert_eq!(s.host.count(""), 0);
}

#[tokio::test]
async fn a_document_comes_back_as_it_is() {
    let s = session_of(Fake::Api, ROOM, "");
    let a = s.scrape(args(json!({ "url": "https://a.com/x.pdf", "formats": ["file"] }))).await.unwrap();
    assert_eq!(a.more, [json!({ "type": "resource", "resource": { "uri": "https://a.com/x.pdf", "mimeType": "application/pdf", "blob": "JVBERi0xLjc=" } })]);
    let b = s.scrape(args(json!({ "url": "https://a.com/x", "formats": ["file"] }))).await.unwrap();
    assert!(b.failed && b.structured.unwrap()["error"]["code"] == "not_a_file");
}

#[tokio::test]
async fn links_are_objects_and_the_warning_stays() {
    let a = session_of(Fake::Api, ROOM, "").map(args(json!({ "url": "https://a.com" }))).await.unwrap();
    assert_eq!(a.structured.unwrap().to_string(), r#"{"warning":"few","links":[{"url":"https://a.com/1"},{"url":"https://a.com/2","title":"Two"}]}"#);
}

#[tokio::test(start_paused = true)]
async fn a_crawl_is_waited_for_and_all_of_its_pages_come_back() {
    let s = session_of(Fake::Api, ROOM, "");
    let v = s.crawl(args(json!({ "url": "https://a.com", "limit": 45 })), &Caller::of(false)).await.unwrap().structured.unwrap();
    assert_eq!((v["data"].as_array().unwrap().len(), text_at(&v, "status"), text_at(&v, "id")), (45, "completed", "c1"));
    let v = s.crawl_status(args(json!({ "id": "c1", "offset": 44 }))).await.unwrap().structured.unwrap();
    assert_eq!((v["data"].as_array().unwrap().len(), text_at(&v, "warning")), (1, "These are pages 45 to 45 of 45."));
    let a = s.crawl_status(args(json!({ "id": "../x" }))).await.unwrap_err();
    assert_eq!(a.structured.unwrap()["error"]["code"], "JOB_NOT_FOUND");
    assert_eq!(s.host.count("GET /v2/crawl/..%2Fx?"), 1);
}

#[tokio::test]
async fn a_crawl_nobody_waits_for_is_stopped() {
    let s = session_of(Fake::Api, ROOM, "");
    assert!(s.crawl(args(json!({ "url": "https://a.com" })), &Caller::of(true)).await.unwrap_err().failed);
    assert_eq!(s.host.count("DELETE /v2/crawl/c1"), 1);
}

#[tokio::test]
async fn a_parsed_file_is_cut_inside_its_data() {
    let s = session_of(Fake::Api, ROOM, "");
    let a = s.parse(args(json!({ "filePath": "a.pdf", "contentType": "application/pdf" }))).await.unwrap();
    assert!(a.text.len() <= ROOM);
    let data = &a.structured.unwrap()["data"];
    assert!(text_at(data, "markdown").starts_with("application/pdf Line 0"));
    assert!(text_at(data, "warning").contains(r#"Read on with firecrawl_parse {"filePath":"a.pdf","contentType":"application/pdf","offset":"#));
    assert_eq!(s.parse(args(json!({ "filePath": "gone.pdf" }))).await.unwrap_err().text, "Tool 'firecrawl_parse' execution failed: gone.pdf: no such file");
}
