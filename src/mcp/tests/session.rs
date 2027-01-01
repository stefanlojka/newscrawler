use super::super::session::LINE_MOST;
use super::{Fake, session_of};
use crate::cloud::text_at;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::AsyncWrite;

#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl AsyncWrite for Kept {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(b);
        Poll::Ready(Ok(b.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// What a session answers to `input`, one message per line.
async fn answers(input: &str) -> Vec<String> {
    let out = Kept::default();
    let s = session_of(Fake::Api, 40_000, "and it is off");
    assert_eq!(s.serve(input.as_bytes(), out.clone()).await, 0);
    let all = out.0.lock().unwrap();
    std::str::from_utf8(&all).unwrap().lines().map(Into::into).collect()
}

fn request(id: Value, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string() + "\n"
}

fn call(name: &str, args: Value) -> String {
    request(json!(1), "tools/call", json!({ "name": name, "arguments": args }))
}

fn error_of(line: &str) -> String {
    let v: Value = serde_json::from_str(line).unwrap();
    v.get("error").map(|e| format!("{} {}", e["code"], text_at(e, "message"))).unwrap_or_default()
}

#[tokio::test(start_paused = true)]
async fn a_session_says_hello_lists_its_tools_and_answers_calls() {
    let input = [
        request(json!(0), "initialize", json!({ "protocolVersion": "2025-06-18" })),
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\r\n\n".into(),
        request(json!(1), "tools/list", json!({})),
        request(json!("p"), "ping", json!({})),
        request(json!("a"), "tools/call", json!({ "name": "firecrawl_scrape", "arguments": { "url": "a.com" } })),
    ];
    let got = answers(&input.concat()).await;
    assert_eq!(got.len(), 4);
    assert!(
        got[0].starts_with(r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"firecrawl""#)
    );
    assert!(got[1].starts_with(r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"#));
    assert_eq!(got[2], r#"{"jsonrpc":"2.0","id":"p","result":{}}"#);
    assert!(got[3].starts_with(r#"{"jsonrpc":"2.0","id":"a","result":{"content":[{"type":"text","text":"{\n  \"markdown\": \"Hello\""#), "{}", got[3]);
}

#[tokio::test(start_paused = true)]
async fn what_is_not_a_request_gets_the_right_error() {
    let input = [
        "nonsense\n[]\n5\n{\"id\":3}\n{\"id\":null,\"method\":\"ping\"}\n{\"id\":4,\"result\":{}}\n".into(),
        request(json!(5), "resources/list", json!({})),
        request(json!(6), "tools/call", json!({})),
        request(json!(7), "tools/call", json!({ "name": "firecrawl_map", "arguments": [] })),
        "{\"id\":1.5,\"method\":\"ping\"}\n[{\"id\":8,\"method\":\"ping\"},{\"method\":\"x\"},{\"id\":9,\"method\":\"ping\"}]".into(),
    ];
    let got = answers(&input.concat()).await;
    assert_eq!(
        got.iter().map(|l| error_of(l)).collect::<Vec<_>>(),
        [
            "-32700 Parse error: this line is not JSON",
            "-32600 Invalid Request: the array is empty",
            "-32600 Invalid Request: a message is a JSON object",
            "-32600 Invalid Request: there is no method",
            "-32600 Invalid Request: an id is a string or a number",
            "-32601 Method not found",
            "-32602 Invalid tools/call request: params.name must be the name of a tool",
            "-32602 Invalid tools/call request: params.arguments must be an object, and is array",
            "",
            "",
            "",
        ]
    );
    assert!(got[8] == r#"{"jsonrpc":"2.0","id":1.5,"result":{}}"# && got[10].contains("\"id\":9"));
}

#[tokio::test(start_paused = true)]
async fn calls_are_checked_in_firecrawl_mcps_words_and_say_why_there_is_no_cloud() {
    let one = async |input: String| answers(&input).await[0].clone();
    let bad = one(request(json!(1), "tools/call", json!({ "name": "firecrawl_scrape" }))).await;
    assert_eq!(
        error_of(&bad),
        "-32602 MCP error -32602: Tool 'firecrawl_scrape' parameter validation failed: root: Provide a url. Please check the parameter types and values according to the tool's schema."
    );
    assert_eq!(error_of(&one(call("nope", json!({}))).await), "-32601 MCP error -32601: Unknown tool: nope");
    let search = one(call("firecrawl_search", json!({ "query": "q" }))).await;
    assert!(search.contains("\"code\":\"CLOUD_ONLY\"") && search.contains("firecrawl_search runs on Firecrawl Cloud, and it is off."));
    let batch = one(call("firecrawl_batch_create", json!({ "ops": [{ "op": "search", "query": "q" }] }))).await;
    assert!(batch.contains("runs on Firecrawl Cloud, and it is off."));
    assert!(one(call("firecrawl_scrape", json!({ "url": "https://<scrubbed-url-domain>/a" }))).await.contains("\"code\":\"invalid_input\""));
}

#[tokio::test(start_paused = true)]
async fn a_crawl_reports_its_progress_under_the_clients_token() {
    let params = json!({ "name": "firecrawl_crawl", "arguments": { "url": "a.com" }, "_meta": { "progressToken": "t" } });
    let got = answers(&request(json!(1), "tools/call", params)).await;
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[0],
        r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":"t","progress":1,"total":45,"message":"1 of 45 pages"}}"#
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn many_calls_at_once_are_each_answered_once() {
    let map = |i: i32| request(json!(i), "tools/call", json!({ "name": "firecrawl_map", "arguments": { "url": "a.com" } }));
    let got = answers(&(0..300).map(map).collect::<String>()).await;
    let ids: HashSet<String> = got.iter().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].to_string()).collect();
    assert_eq!((got.len(), ids.len()), (300, 300));
}

#[tokio::test(start_paused = true)]
async fn a_line_that_is_too_long_is_skipped() {
    let got = answers(&format!("{}\n{}", "x".repeat(LINE_MOST + 100), request(json!(1), "ping", json!({})))).await;
    assert!(got.len() == 2 && error_of(&got[0]).starts_with("-32600") && got[1].contains("\"id\":1"));
}

#[tokio::test(start_paused = true)]
async fn reach_open_only_forwards_open_tools_and_blocks_account_and_unknown_tools() {
    let s = session_of(Fake::Keyless, 40_000, "and FIRECRAWL_CLOUD is set to search");
    let out = Kept::default();
    let input = [
        call("firecrawl_search", json!({ "query": "rust" })),
        call("firecrawl_interact", json!({ "code": "x" })),
        call("firecrawl_scrape", json!({ "url": "https://a.com", "alexandria": [] })),
        call("totally_unknown", json!({})),
    ]
    .concat();
    s.serve(input.as_bytes(), out.clone()).await;
    let raw = out.0.lock().unwrap().clone();
    let lines: Vec<String> = String::from_utf8(raw).unwrap().lines().map(Into::into).collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].contains("Create an API key"), "search forwarded: {}", lines[0]);
    assert!(lines[1].contains("\"code\":\"CLOUD_ONLY\"") && lines[1].contains("set to search"), "{}", lines[1]);
    assert!(lines[2].contains("\"code\":\"CLOUD_ONLY\"") && lines[2].contains("set to search"), "{}", lines[2]);
    assert_eq!(error_of(&lines[3]), "-32601 MCP error -32601: Unknown tool: totally_unknown");
}

#[tokio::test(start_paused = true)]
async fn protocol_validation_additional_properties_fit_list_and_program_helpers() {
    use super::super::fit::{Again, fit_list, fit_page};
    use super::super::json::members;
    use super::super::program::{cloud_for_tools, parse_file, read_file};
    // Non-string method -> -32600; wrong jsonrpc version -> -32600; invalid UTF-8 -> -32700.
    let bad_method = answers("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":123}\n").await;
    assert!(error_of(&bad_method[0]).starts_with("-32600 "), "{}", bad_method[0]);
    let bad_ver = answers("{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}\n").await;
    assert!(error_of(&bad_ver[0]).starts_with("-32600 "), "{}", bad_ver[0]);
    let s = session_of(Fake::Api, 40_000, "and it is off");
    let out = Kept::default();
    s.serve(&b"\xff\xfe\n"[..], out.clone()).await;
    let utf8_err = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
    assert!(utf8_err.contains("-32700"), "{utf8_err}");

    // additionalProperties object schema validation (webhookHeaders must have string values).
    let bad_wh = answers(&call("firecrawl_crawl", json!({ "url": "https://a.com", "webhookHeaders": { "X-Auth": 123 } }))).await;
    assert!(error_of(&bad_wh[0]).starts_with("-32602 "), "{}", bad_wh[0]);

    // fit_list with empty entries and offset < total must not emit "1 to 0".
    let again = Again::of("firecrawl_check_crawl_status", members(json!({ "id": "c1" })));
    let empty_zero = fit_list(members(json!({})), "data", vec![], 0, 5, "pages", 40_000, &again);
    assert!(empty_zero.get("warning").is_none(), "{empty_zero}");
    let empty_off = fit_list(members(json!({})), "data", vec![], 2, 5, "pages", 40_000, &again);
    assert!(empty_off["warning"].as_str().unwrap().contains("past the end"), "{empty_off}");

    // fit_page with small room (< 4000) does not emit an empty "warning": "".
    let small_page = fit_page(json!({ "markdown": "x".repeat(2500) }), 0, 2000, &Again::of("firecrawl_scrape", members(json!({ "url": "https://a.com" }))));
    assert!(small_page.get("warning").is_none(), "{small_page}");

    // program.rs unit tests: cloud_for_tools, read_file, parse_file.
    let names = Arc::new(crate::net::Names::default());
    let net = || crate::net::Net::new(crate::net::NetConfig::new(true, true, crate::net::Trust::default()), names.clone());
    let c_search = crate::cloud::Cloud::new(crate::cloud::CloudCfg { on: false, search: true, base: String::new(), key: "fc-k".into() }, net(), None);
    let (reach, why) = cloud_for_tools(&c_search);
    assert_eq!(reach, super::super::catalog::Reach::Open);
    assert!(why.contains("search"), "{why}");
    let dir = std::env::temp_dir().join(format!("newscrawler-mcp-prog-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sample = dir.join("sample.html");
    std::fs::write(&sample, "<main><h1>Hi</h1><p>World</p></main>").unwrap();
    assert_eq!(read_file(sample.to_str().unwrap()).unwrap().len(), 36);
    assert_eq!(read_file(dir.to_str().unwrap()).unwrap_err().status, 400);
    let tools = crate::scrape::Tools {
        web: Arc::new(crate::fetch::Web::new(Arc::new(net()), None)),
        converter: crate::documents::Converter::default(),
        known: None,
        browser: None,
    };
    let desk = crate::serve::Desk::new(tools, Arc::new(c_search), crate::api::Gate::default());
    let parsed = parse_file(&desk, sample.to_str().unwrap(), "", "{}").await.unwrap();
    assert!(parsed.status == 200 && parsed.body.contains("# Hi"), "{}", parsed.body);
    let _ = std::fs::remove_dir_all(&dir);
}
