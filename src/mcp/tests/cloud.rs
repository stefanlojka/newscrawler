use super::super::catalog::Reach;
use super::super::fit::fit_result;
use super::super::hosted::{cloud_call, private_url, unpacked};
use super::super::json::pretty;
use super::super::session::Outcome;
use super::{Fake, Site, lines, site};
use crate::cloud::text_at;
use base64::Engine;
use serde_json::{Value, json};

async fn call(host: &Site, cloud: Reach, room: usize, tool: &str, args: Value) -> Value {
    match cloud_call(host, cloud, room, tool, &args).await {
        Outcome::Result(v) => v,
        Outcome::Fault { code, message } => json!({ "fault": code, "message": message }),
    }
}

#[tokio::test]
async fn private_addresses_are_found_wherever_they_are() {
    let host = site(Fake::Cloud);
    for (args, want) in [
        (json!({ "a": [{ "b": "see HTTP://localhost:3000/x) now" }] }), "HTTP://localhost:3000/x"),
        (json!({ "url": "localhost:8080" }), "localhost:8080"),
        (json!({ "url": "192.168.1.5/admin" }), "192.168.1.5/admin"),
        (json!({ "url": "[::1]:80" }), "[::1]:80"),
        (json!({ "code": "await page.goto('https://wiki.intra.example/a')" }), "https://wiki.intra.example/a"),
        (json!({ "u": "https://user:pw@10.0.0.1/" }), "https://user:pw@10.0.0.1/"),
        (json!({ "includeDomains": ["example.com", "a.b.org"], "query": "localhost refused 192.168.1.1", "n": 1 }), ""),
    ] {
        assert_eq!(private_url(&host, &args).await.unwrap_or_default(), want);
    }
    // Benign dotted/colon/bracket tokens must not trigger fail-closed private_address refusals or query DNS lookups.
    let names = std::sync::Arc::new(crate::net::Names { fixed: Some(|_| vec!["93.184.215.14"]), ..crate::net::Names::default() });
    struct RealPrivate(std::sync::Arc<crate::net::Names>);
    impl super::super::session::Host for RealPrivate {
        async fn call(&self, _: crate::api::Request) -> crate::api::Reply {
            unreachable!()
        }
        async fn hosted(&self, _: String) -> crate::api::Reply {
            unreachable!()
        }
        async fn parse(&self, _: &str, _: &str, _: &str) -> crate::api::Reply {
            unreachable!()
        }
        async fn is_private(&self, url: &str) -> bool {
            crate::private::is_private_url(&self.0, url).await
        }
    }
    let real = RealPrivate(names);
    for benign in [
        json!({ "query": "main.rs:foo" }),
        json!({ "query": "Error.code:ECONNREFUSED" }),
        json!({ "query": "v1.0:beta" }),
        json!({ "query": "[Vec]" }),
        json!({ "query": "Cargo.toml" }),
        json!({ "text": "main.rs:foo" }),
    ] {
        assert_eq!(private_url(&real, &benign).await, None, "{benign}");
    }
    assert_eq!(private_url(&real, &json!({ "query": "localhost" })).await.as_deref(), Some("localhost"));
    assert_eq!(private_url(&real, &json!({ "query": "http://127.0.0.1/a" })).await.as_deref(), Some("http://127.0.0.1/a"));
}

#[tokio::test]
async fn a_host_is_looked_up_once() {
    let host = site(Fake::Cloud);
    assert_eq!(private_url(&host, &json!(["https://a.com/1", "https://a.com/2", "http://a.com?x"])).await, None);
    assert_eq!(host.count("lookup"), 1);
}

#[tokio::test]
async fn a_call_with_a_private_address_stays_here() {
    let host = site(Fake::Cloud);
    let v = call(&host, Reach::Account, 40_000, "firecrawl_interact", json!({ "url": "http://localhost/" })).await;
    assert!(v.to_string().contains("private_address") && v["isError"] == true);
    assert_eq!(host.count("{"), 0);
}

#[tokio::test]
async fn a_cloud_result_comes_out_of_the_event_stream_with_its_long_texts_cut() {
    let host = site(Fake::Cloud);
    let v = call(&host, Reach::Account, 40_000, "firecrawl_search", json!({ "query": "q" })).await;
    assert_eq!(host.first(), r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"firecrawl_search","arguments":{"query":"q"}}}"#);
    let s = &v["structuredContent"];
    assert!((30_001..=40_000).contains(&pretty(s).len()));
    assert!(text_at(&s["web"][0], "markdown").contains("... [cut here: ") && s["web"][1]["markdown"] == "short");
    let whole = call(&host, Reach::Account, 0, "firecrawl_search", json!({})).await;
    assert!(whole.to_string().len() > 200_000);
}

#[tokio::test]
async fn errors_of_the_cloud_keep_their_words() {
    let host = site(Fake::Cloud);
    let v = call(&host, Reach::Account, 40_000, "nokey", json!({})).await.to_string();
    assert!(v.contains("Unauthorized: Invalid token") && v.contains("\"code\":\"unauthorized\""));
    assert_eq!(call(&host, Reach::Account, 40_000, "noerr", json!({})).await, json!({ "fault": -32602, "message": "bad" }));
}

#[tokio::test]
async fn without_a_key_the_answer_says_where_newscrawler_takes_one() {
    let host = site(Fake::Keyless);
    let v = call(&host, Reach::Open, 40_000, "firecrawl_search", json!({ "query": "blood" })).await;
    assert!(v["isError"] == true && v.to_string().contains("Create an API key.") && v.to_string().contains("FIRECRAWL_API_KEY"));
    let fine = call(&host, Reach::Open, 40_000, "firecrawl_search", json!({ "query": "b" })).await;
    assert!(!fine.to_string().contains("FIRECRAWL_API_KEY"));
}

/// A result the way the hosted server sends a long one: a preview, and `answer` in a file.
fn as_file(answer: &Value, more: &[Value]) -> Value {
    let blob = base64::engine::general_purpose::STANDARD.encode(answer.to_string());
    let mut content = vec![
        json!({ "type": "text", "text": "This text is only a preview" }),
        json!({ "type": "resource", "resource": { "uri": "firecrawl://results/firecrawl_search-1.json", "mimeType": "application/json", "blob": blob } }),
    ];
    content.extend_from_slice(more);
    json!({ "content": content, "structuredContent": { "preview": true, "rows_shown": 0 } })
}

#[test]
fn a_long_answer_comes_out_of_its_file_and_is_cut_like_any_other() {
    let answer = json!({ "id": "s1", "web": [{ "url": "https://a.com/é", "markdown": lines(5000) }] });
    let v = fit_result(unpacked(as_file(&answer, &[])), 40_000);
    let s = &v["structuredContent"];
    assert!(s.get("preview").is_none() && s["id"] == "s1" && s["web"][0]["url"] == "https://a.com/é");
    assert!(text_at(&s["web"][0], "markdown").contains("... [cut here: "));
    assert!((30_001..=40_000).contains(&pretty(s).len()));
    assert_eq!(v["content"], json!([{ "type": "text", "text": s.to_string() }]));
    let v = unpacked(as_file(&json!({ "text": "one\ntwo" }), &[]));
    assert_eq!(v.to_string(), r#"{"content":[{"type":"text","text":"one\ntwo"}]}"#);
}

#[test]
fn images_stay_whole_and_a_file_that_cannot_be_read_stays_as_it_came() {
    let picture = json!({ "type": "image", "mimeType": "image/png", "data": "A".repeat(60_000) });
    let text = json!({ "type": "text", "text": lines(5000) });
    for v in [unpacked(as_file(&json!({ "a": lines(5000) }), std::slice::from_ref(&picture))), json!({ "content": [text, picture] })] {
        let v = fit_result(v, 40_000);
        assert_eq!(v["content"].as_array().unwrap().len(), 2);
        assert!(text_at(&v["content"][0], "text").contains("[cut here: ") && v["content"][1] == picture);
    }
    let file = |uri: &str, blob: &str| json!({ "content": [{ "type": "resource", "resource": { "uri": uri, "mimeType": "application/json", "blob": blob } }], "structuredContent": { "preview": true } });
    for odd in [file("firecrawl://results/x.json", "%%%"), file("https://a.com/x.json", "e30=")] {
        assert_eq!(unpacked(odd.clone()), odd);
    }
}

#[test]
fn a_long_answer_keeps_its_addresses_and_the_text_of_its_pages_not_their_metadata() {
    let address = format!("https://a.com/{}", "p".repeat(900));
    let page = json!({ "url": address, "markdown": lines(2000), "metadata": { "jsonLd": ["x ".repeat(9000)], "title": "T", "sourceURL": address } });
    let v = fit_result(json!({ "structuredContent": { "warning": "First.", "web": [page, page, page] } }), 40_000);
    let s = &v["structuredContent"];
    assert!((30_001..=40_000).contains(&pretty(s).len()));
    assert!(text_at(s, "warning").starts_with("First. This answer was too long"));
    for w in s["web"].as_array().unwrap() {
        assert!(w["url"] == address && text_at(w, "markdown").len() > 9000);
        assert_eq!(w["metadata"], json!({ "title": "T", "sourceURL": address }));
    }
}
