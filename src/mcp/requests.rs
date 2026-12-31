//! Turning a tool's arguments into the body of an API request, as firecrawl-mcp does.

use super::args::{take_list, take_options};
use super::json::{Obj, members, take, take_count};
use crate::cloud::text_at;
use serde_json::Value;

/// Page scrapes get at least this long: a shorter time that an agent picked fails pages that load
/// when given a little more.
const LEAST_TIMEOUT_MS: usize = 45_000;

/// `o` without the members that are null, blank or empty.
pub fn filled(o: Obj) -> Obj {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    o.into_iter().filter(|(_, v)| !empty(v)).collect()
}

/// {"type": kind} and the members of `options`.
fn typed(kind: &str, options: Obj) -> Value {
    let mut o = Obj::new();
    o.insert("type".into(), kind.into());
    o.extend(options.into_iter().filter(|(k, _)| k != "type"));
    o.into()
}

/// Scrape options as the API takes them: each option object goes into its entry of `formats` or
/// `parsers`. A list of parsers that is there but empty stays, because it means "parse nothing".
pub fn api_options(mut args: Obj) -> Obj {
    let given = take_options(&mut args, "formats");
    let pdf = take_options(&mut args, "parsers").into_iter().find_map(|(_, o)| o).map(|o| filled(members(o))).unwrap_or_default();
    let formats = take_list(&mut args, "formats").unwrap_or_default().into_iter().map(|x| {
        let Some((kind, options)) = given.iter().find(|(kind, _)| x == *kind) else { return x };
        let options = options.clone().map(members).unwrap_or_default();
        let always = matches!(*kind, "json" | "query" | "parse" | "network");
        if always || !filled(options.clone()).is_empty() { typed(kind, options) } else { x }
    });
    let formats: Vec<Value> = formats.collect();
    if !formats.is_empty() {
        args.insert("formats".into(), formats.into());
    }
    let mut parsers = take_list(&mut args, "parsers");
    let nothing = pdf.is_empty() && parsers.as_ref().is_some_and(Vec::is_empty);
    if !pdf.is_empty() {
        let rest = parsers.take().unwrap_or_default().into_iter().filter(|x| x != "pdf");
        parsers = Some(std::iter::once(typed("pdf", pdf)).chain(rest).collect());
    }
    if let Some(p) = parsers {
        args.insert("parsers".into(), p.into());
    }
    if args.get("profile").is_some_and(|p| p.get("name").is_some() && text_at(p, "name").trim().is_empty()) {
        take(&mut args, "profile");
    }
    let mut out = filled(args);
    if nothing {
        out.insert("parsers".into(), Value::Array(vec![]));
    }
    out
}

/// What is wrong with the `formats` of scrape options, in firecrawl-mcp's words.
pub fn formats_fault(options: &Obj) -> Option<String> {
    let mut seen = vec![];
    for f in options.get("formats")?.as_array()? {
        let kind = text_at(f, "type");
        if matches!(kind, "parse" | "network") && seen.contains(&kind) {
            return Some(format!("You may only specify one \"{kind}\" format."));
        }
        seen.push(kind);
        let says = match kind {
            "parse" if !good_rules(&f["rules"], 1, &mut 0) => {
                "formats \"parse\" needs parseOptions.rules with a non-empty object mapping valid field names to CSS selector strings (e.g. \"h1\", \"a@href\") or { selector, type: \"item\"|\"list\", output } objects."
            }
            "network" if !good_globs(f) => {
                "formats \"network\" needs networkOptions.urls with 1 to 10 full URL globs starting with http://, https://, or *:// (max 2048 characters, no whitespace or control characters)."
            }
            "json" if text_at(f, "prompt").is_empty() && f.get("schema").is_none() => {
                "formats \"json\" needs jsonOptions with a prompt or a schema. To ask a question about the page, use formats [\"query\"] with queryOptions.prompt instead."
            }
            "query" if text_at(f, "prompt").trim().is_empty() => "formats \"query\" needs queryOptions with a non-empty prompt.",
            _ => continue,
        };
        return Some(says.into());
    }
    None
}

fn good_globs(f: &Value) -> bool {
    let good = |u: &Value| {
        let u = u.as_str().unwrap_or_default();
        let Some(rest) = ["http://", "https://", "*://"].iter().find_map(|s| u.strip_prefix(s)) else { return false };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = host.rsplit('@').next().unwrap_or_default();
        u.chars().count() <= 2048 && !u.bytes().any(|b| b <= 32 || b == 127) && !host.is_empty() && !host.starts_with(':')
    };
    f["urls"].as_array().is_some_and(|urls| (1..=10).contains(&urls.len()) && urls.iter().all(good))
}

fn good_selector(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.chars().count() <= 1000 && !t.starts_with('<')
}

fn good_attribute(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn good_rules(v: &Value, depth: usize, fields: &mut usize) -> bool {
    let Some(o) = v.as_object().filter(|o| !o.is_empty()) else { return false };
    o.iter().all(|(name, rule)| {
        *fields += 1;
        if *fields > 100 || name.trim().is_empty() || matches!(name.as_str(), "__proto__" | "constructor" | "prototype") {
            return false;
        }
        if let Some(rule) = rule.as_str() {
            return match rule.rsplit_once('@') {
                Some((selector, attribute)) => good_selector(selector) && good_attribute(attribute.trim()),
                None => good_selector(rule),
            };
        }
        let Some(parts) = rule.as_object() else { return false };
        parts.keys().all(|k| matches!(k.as_str(), "selector" | "type" | "output"))
            && good_selector(text_at(rule, "selector"))
            && rule.get("type").is_none_or(|t| t == "item" || t == "list")
            && match rule.get("output") {
                None => true,
                Some(Value::String(s)) => s == "text" || s == "html" || s.strip_prefix('@').is_some_and(good_attribute),
                Some(o) => depth < 5 && good_rules(o, depth + 1, fields),
            }
    })
}

/// Raises a timeout that is too short for a page.
pub fn lift_timeout(args: &mut Obj) {
    if args.contains_key("timeout") {
        let ms = take_count(args, "timeout");
        args.insert("timeout".into(), ms.max(LEAST_TIMEOUT_MS).into());
    }
}
