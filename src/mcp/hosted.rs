//! Passing a call on to Firecrawl's hosted MCP server.

use super::answer::{Answer, answered, text_block};
use super::catalog::Reach;
use super::fit::fit_result;
use super::json::{items, members, parsed, start_of, take};
use super::session::{Host, Outcome};
use crate::cloud::text_at;
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashSet;
use url::{Host as UrlHost, Url};

const HOSTS_MAX: usize = 200;

/// The hosted server says how to give it a key, which is not how newscrawler gets one.
const KEY_HINT: &str = "With newscrawler, put the key into FIRECRAWL_API_KEY in this server's environment (the entry's \"env\" in your tool's MCP settings) and start a new session.";

/// Calls `tool` on Firecrawl Cloud, unless its arguments hold an address the Cloud must not see.
pub async fn cloud_call<H: Host>(host: &H, cloud: Reach, room: usize, tool: &str, args: &Value) -> Outcome {
    if let Some(private) = private_url(host, args).await {
        let why = format!(
            "{private} can only be reached from this machine or its network, so newscrawler did not send this call to Firecrawl Cloud. firecrawl_scrape, firecrawl_crawl and firecrawl_map run on this machine and can read it."
        );
        return Outcome::Result(Answer::refused("private_address", why).result());
    }
    let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    let r = host.hosted(message.to_string()).await;
    let Some(mut message) = message_in(&r.body) else {
        return Outcome::Result(answered(tool, &r).map_or_else(|a| a, |v| Answer::shown(v, &[], true)).result());
    };
    if let Some(e) = message.get("error").filter(|e| e.is_object()) {
        return Outcome::Fault { code: e["code"].as_i64().unwrap_or(-32603), message: text_at(e, "message").into() };
    }
    let mut result = unpacked(message["result"].take());
    if cloud == Reach::Open && result["isError"] == true && result.to_string().contains("API key") {
        let mut content = items(result["content"].take());
        content.push(text_block(KEY_HINT));
        result["content"] = content.into();
    }
    Outcome::Result(fit_result(result, room))
}

/// The JSON-RPC answer in a body that is JSON or an event stream.
fn message_in(body: &str) -> Option<Value> {
    let answer = |s: &str| {
        parsed(s)
            .filter(|m| m.get("jsonrpc").and_then(Value::as_str) == Some("2.0") && (m.get("result").is_some() || m.get("error").is_some_and(Value::is_object)))
    };
    if start_of(body, 64).trim_start().starts_with('{') {
        return answer(body);
    }
    let (mut found, mut data) = (None, String::new());
    for line in body.lines().chain([""]) {
        if let Some(more) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(more.strip_prefix(' ').unwrap_or(more));
        } else if line.is_empty() {
            found = answer(&data).or(found);
            data.clear();
        }
    }
    found
}

/// The first address in any text of `v` whose host only this machine or its network knows.
pub async fn private_url<H: Host>(host: &H, v: &Value) -> Option<String> {
    let mut all = vec![];
    addresses(v, false, &mut all);
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for (shown, at) in all {
        if seen.insert(at.clone()) {
            unique.push((shown, at));
            if unique.len() > HOSTS_MAX {
                return Some(format!("more than {HOSTS_MAX} sites"));
            }
        }
    }
    let checks = unique.iter().map(|(_, at)| async move { host.is_private(&format!("http://{at}/")).await });
    let results = futures_util::future::join_all(checks).await;
    results.into_iter().position(|p| p).map(|i| unique[i].0.clone())
}

/// Adds the addresses in the texts of `v`: each as it is written there, and its host.
fn addresses(v: &Value, is_query: bool, all: &mut Vec<(String, String)>) {
    match v {
        Value::String(s) => addresses_in(s, is_query, all),
        Value::Array(a) => a.iter().for_each(|x| addresses(x, is_query, all)),
        Value::Object(o) => o.iter().for_each(|(k, x)| addresses(x, k == "query", all)),
        _ => {}
    }
}

fn host_of(rest: &str) -> &str {
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

fn addresses_in(s: &str, is_query: bool, all: &mut Vec<(String, String)>) {
    let t = s.trim();
    if !t.contains("://") && names_host(t, is_query) {
        all.push((t.into(), host_of(t).into()));
    }
    let mut done = 0;
    for (mark, _) in s.match_indices("://") {
        if mark < done {
            continue;
        }
        let rest = &s[mark + 3..];
        let end = rest.find(|c: char| c <= ' ' || "\"'<>`)|\\".contains(c)).unwrap_or(rest.len());
        let before = &s[done..mark];
        let start = mark - (before.len() - before.trim_end_matches(|c: char| c.is_ascii_alphabetic()).len());
        // Whatever stands before "http" in a run of letters belongs to the text.
        let scheme = s[start..mark].to_ascii_lowercase();
        let host = host_of(&rest[..end]);
        if (scheme.ends_with("http") || scheme.ends_with("https")) && !host.is_empty() && Url::parse(&format!("http://{host}/")).is_ok() {
            all.push((s[start..mark + 3 + end].into(), host.into()));
        }
        done = mark + 3;
    }
}

/// Whether all of `t` reads as a valid host, with or without a port and a path.
/// Under a free-text `query` field, only IP literals, `localhost`, and private TLDs count as bare hosts
/// so benign dotted tokens like `"main.rs"` or `"Cargo.toml"` do not trigger live DNS lookups.
fn names_host(t: &str, is_query: bool) -> bool {
    let host = host_of(t);
    if host.is_empty() || host.len() > 300 || !host.chars().all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || ".-:[]_".contains(c)) {
        return false;
    }
    let Ok(u) = Url::parse(&format!("http://{host}/")) else { return false };
    match u.host() {
        Some(UrlHost::Ipv4(_) | UrlHost::Ipv6(_)) => true,
        Some(UrlHost::Domain(d)) => {
            let low = d.strip_suffix('.').unwrap_or(d).to_ascii_lowercase();
            if low == "localhost" {
                return true;
            }
            if is_query {
                return [".localhost", ".local", ".internal", ".home.arpa", ".lan"].iter().any(|e| low.len() > e.len() && low.ends_with(e));
            }
            !low.starts_with('.') && low.rsplit_once('.').is_some_and(|(_, end)| !end.is_empty())
        }
        None => false,
    }
}

/// `result` with the answer itself where the hosted server put it into an attached file. It does so
/// with long answers, and shows a preview without any of the content in their place.
pub fn unpacked(result: Value) -> Value {
    let blocks = result["content"].as_array().map_or(&[][..], Vec::as_slice);
    let Some((at, answer)) = blocks.iter().enumerate().find_map(|(i, b)| Some((i, attached(b)?))) else { return result };
    let rest = blocks.iter().enumerate().filter(|(i, b)| *i != at && text_at(b, "type") != "text").map(|(_, b)| b.clone());
    let rest: Vec<Value> = rest.collect();
    let mut o = members(result);
    take(&mut o, "structuredContent");
    // An answer that was only text comes as {"text": ...}.
    let plain = answer.as_object().filter(|a| a.len() == 1).and_then(|a| a.get("text")?.as_str());
    let words = plain.map_or_else(|| answer.to_string(), Into::into);
    if plain.is_none() && answer.is_object() {
        o.insert("structuredContent".into(), answer);
    }
    o.insert("content".into(), std::iter::once(text_block(&words)).chain(rest).collect());
    o.into()
}

/// The JSON in a block that holds an answer as a file.
fn attached(block: &Value) -> Option<Value> {
    let r = block.get("resource")?;
    if !text_at(r, "uri").starts_with("firecrawl://results/") || text_at(r, "mimeType") != "application/json" {
        return None;
    }
    serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(text_at(r, "blob")).ok()?).ok()
}
