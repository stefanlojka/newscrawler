//! Checking a call's arguments, as firecrawl-mcp does: shapes that agents often send are put right
//! first, then the tool's schema decides.

use super::json::{Obj, items, members, parsed, take, type_name};
use crate::api::is_web;
use crate::cloud::text_at;
use serde_json::Value;
use url::Url;

/// Options that belong to an entry of a list, and the member this server takes them in.
pub const OPTION_FIELDS: [(&str, &str, &str); 7] = [
    ("formats", "json", "jsonOptions"),
    ("formats", "query", "queryOptions"),
    ("formats", "parse", "parseOptions"),
    ("formats", "links", "linksOptions"),
    ("formats", "network", "networkOptions"),
    ("formats", "screenshot", "screenshotOptions"),
    ("parsers", "pdf", "pdfOptions"),
];

const HIDDEN_HOST: &str = "<scrubbed-url-domain>";
pub const HIDDEN_HOST_SAYS: &str = "The client replaced the website's domain in this URL with <scrubbed-url-domain> before sending it, so Firecrawl cannot tell which site to use. Call the tool again with the same URL written without \"https://\" (for example www.example.com/page); Firecrawl reads it as an https URL.";

/// Whether any text in `v` holds an address whose host the client took out.
pub fn host_hidden(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains(HIDDEN_HOST),
        Value::Array(a) => a.iter().any(host_hidden),
        Value::Object(o) => o.values().any(host_hidden),
        _ => false,
    }
}

/// The arguments of a call to a tool with this schema, put right and checked. What is wrong comes
/// back as one line, in the words firecrawl-mcp uses.
pub fn checked_args(schema: &Value, args: Value) -> Result<Value, String> {
    let mut wrong = vec![];
    let v = check(schema, normal(schema, args), "", &mut wrong);
    if wrong.is_empty() { Ok(v) } else { Err(wrong.join(", ")) }
}

fn is_true(schema: &Value, key: &str) -> bool {
    schema[key] == true
}

fn required(schema: &Value, key: &str) -> bool {
    schema["required"].as_array().is_some_and(|names| names.iter().any(|n| n == key))
}

/// `v` with the shapes put right that agents often send.
fn normal(schema: &Value, mut v: Value) -> Value {
    if is_true(schema, "x-url") {
        return v.as_str().map(web_url).map_or(v, Value::String);
    }
    let kind = text_at(schema, "type");
    if let Some(s) = v.as_str() {
        let t = s.trim();
        match kind {
            "number" | "integer" if is_decimal(t) => return as_number(t),
            "boolean" if t.eq_ignore_ascii_case("true") => return true.into(),
            "boolean" if t.eq_ignore_ascii_case("false") => return false.into(),
            _ => {}
        }
        let opens = if kind == "array" { '[' } else { '{' };
        if (kind != "array" && !is_true(schema, "x-json")) || !t.starts_with(opens) {
            return v;
        }
        match parsed(t) {
            Some(inside) => v = inside,
            None => return v,
        }
    }
    match (kind, v) {
        ("array", Value::Array(a)) if schema.get("items").is_some() => a.into_iter().map(|x| normal(&schema["items"], x)).collect(),
        ("object", Value::Object(o)) => Value::Object(normal_object(schema, o)),
        (_, v) => v,
    }
}

fn normal_object(schema: &Value, mut o: Obj) -> Obj {
    let Some(shape) = schema["properties"].as_object() else { return o };
    lift_options(shape, &mut o);
    for (key, of) in shape {
        let Some(at) = o.get_mut(key) else { continue };
        if !at.is_null() {
            *at = normal(of, at.take());
        } else if !required(schema, key) && (of.get("type").is_some() || of.get("enum").is_some()) {
            // A field without a type takes anything at all, null included.
            take(&mut o, key);
        }
    }
    o
}

/// Turns {"type":"json","schema":{...}} in a list into "json" and the member beside the list that
/// holds its options.
fn lift_options(shape: &Obj, o: &mut Obj) {
    for list in ["formats", "parsers"] {
        if !shape.contains_key(list) {
            continue;
        }
        let given = match o.get(list) {
            Some(Value::String(s)) if s.trim().starts_with('[') => parsed(s),
            Some(v @ Value::Array(_)) => Some(v.clone()),
            _ => None,
        };
        let Some(Value::Array(given)) = given else { continue };
        let mut out = vec![];
        for item in given {
            let kind = text_at(&item, "type").to_owned();
            if kind.is_empty() {
                out.push(item);
                continue;
            }
            let mut options = members(item.clone());
            take(&mut options, "type");
            if options.is_empty() {
                out.push(kind.into());
                continue;
            }
            let beside = OPTION_FIELDS.iter().find(|f| f.0 == list && f.1 == kind).map(|f| f.2);
            let free = beside.filter(|b| o.get(*b).is_none_or(Value::is_null) && knows_all(shape, b, &options));
            match free {
                Some(beside) => {
                    o.insert(beside.into(), options.into());
                    out.push(kind.into());
                }
                None => out.push(item),
            }
        }
        o.insert(list.into(), out.into());
    }
}

/// Whether the object schema in `shape` under `field` has a property for every member of `options`.
fn knows_all(shape: &Obj, field: &str, options: &Obj) -> bool {
    shape.get(field).and_then(|s| s["properties"].as_object()).is_some_and(|p| options.keys().all(|k| p.contains_key(k)))
}

/// An address as an agent wrote it, with https:// when it names no scheme.
fn web_url(s: &str) -> String {
    let t = s.trim();
    for scheme in ["https:", "http:"] {
        if t.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)) {
            return format!("{}//{}", &t[..scheme.len()], t[scheme.len()..].trim_start_matches('/'));
        }
    }
    if t.is_empty() || has_scheme(t) || (t.starts_with('/') && !t.starts_with("//")) {
        s.to_owned()
    } else if t.starts_with("//") {
        format!("https:{t}")
    } else {
        format!("https://{t}")
    }
}

/// Whether `t` starts with a scheme and "://".
fn has_scheme(t: &str) -> bool {
    let Some((scheme, _)) = t.split_once("://") else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
}

fn is_decimal(t: &str) -> bool {
    let parts: Vec<&str> = t.strip_prefix('-').unwrap_or(t).split('.').collect();
    parts.len() <= 2 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn as_number(t: &str) -> Value {
    if let Ok(n) = t.parse::<i64>() {
        return n.into();
    }
    let n: f64 = t.parse().unwrap_or(0.0);
    if n.fract() == 0.0 && n.abs() < 9.0e15 { (n as i64).into() } else { n.into() }
}

type Wrong = Vec<String>;

/// `v` as the schema has it: members it does not name are dropped and defaults filled in. Everything
/// wrong is added to `wrong` as "where: what".
fn check(schema: &Value, v: Value, at: &str, wrong: &mut Wrong) -> Value {
    if is_true(schema, "x-url") {
        let Some(s) = v.as_str() else {
            expected("string", &v, at, wrong);
            return v;
        };
        let t = s.trim();
        if !Url::parse(t).is_ok_and(|u| is_web(&u)) {
            blame(wrong, at, "Invalid URL");
        }
        return t.into();
    }
    if let Some(options) = schema["enum"].as_array() {
        if !options.contains(&v) {
            let names: Vec<String> = options.iter().map(Value::to_string).collect();
            blame(wrong, at, &format!("Invalid option: expected one of {}", names.join("|")));
        }
        return v;
    }
    match (text_at(schema, "type"), v) {
        ("string", v) => {
            check_text(schema, &v, at, wrong);
            v
        }
        (kind @ ("number" | "integer"), v) => {
            check_number(schema, kind, &v, at, wrong);
            v
        }
        ("array", Value::Array(a)) => {
            let n = a.len() as f64;
            let Some(item) = schema.get("items") else { return a.into() };
            let out: Vec<Value> = a.into_iter().enumerate().map(|(i, x)| check(item, x, &inside(at, &i.to_string()), wrong)).collect();
            check_size(schema, ["minItems", "maxItems"], n, "array to have", " items", at, wrong);
            out.into()
        }
        ("object", Value::Object(o)) => check_object(schema, o, at, wrong),
        ("boolean", v @ Value::Bool(_)) => v,
        (kind @ ("boolean" | "array" | "object"), v) => {
            expected(kind, &v, at, wrong);
            v
        }
        (_, v) => v,
    }
}

fn blame(wrong: &mut Wrong, at: &str, what: &str) {
    if wrong.len() < 20 {
        wrong.push(format!("{}: {what}", if at.is_empty() { "root" } else { at }));
    }
}

fn expected(kind: &str, v: &Value, at: &str, wrong: &mut Wrong) {
    blame(wrong, at, &format!("Invalid input: expected {kind}, received {}", type_name(v)));
}

/// Checks a size against the least and the most, which the schema may hold.
fn check_size(schema: &Value, limits: [&str; 2], n: f64, what: &str, unit: &str, at: &str, wrong: &mut Wrong) {
    let [least, most] = limits.map(|l| schema[l].as_f64());
    if let Some(min) = least.filter(|&min| n < min) {
        blame(wrong, at, &format!("Too small: expected {what} >={min}{unit}"));
    }
    if let Some(max) = most.filter(|&max| n > max) {
        blame(wrong, at, &format!("Too big: expected {what} <={max}{unit}"));
    }
}

fn check_text(schema: &Value, v: &Value, at: &str, wrong: &mut Wrong) {
    let Some(s) = v.as_str() else { return expected("string", v, at, wrong) };
    check_size(schema, ["minLength", "maxLength"], s.chars().count() as f64, "string to have", " characters", at, wrong);
    if text_at(schema, "format") == "uri" && Url::parse(s.trim()).is_err() {
        blame(wrong, at, "Invalid URL");
    }
    if schema.get("pattern").is_some() && !is_job_name(s) {
        blame(wrong, at, text_at(schema, "x-message"));
    }
}

/// The only pattern a schema here has: ^new$|^job_[a-zA-Z0-9_-]+$
fn is_job_name(s: &str) -> bool {
    let id = s.strip_prefix("job_").unwrap_or_default();
    s == "new" || (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
}

fn check_number(schema: &Value, kind: &str, v: &Value, at: &str, wrong: &mut Wrong) {
    let Some(n) = v.as_f64() else { return expected("number", v, at, wrong) };
    if kind == "integer" && n.fract() != 0.0 {
        return blame(wrong, at, "Invalid input: expected int, received number");
    }
    check_size(schema, ["minimum", "maximum"], n, "number to be", "", at, wrong);
}

fn check_object(schema: &Value, mut o: Obj, at: &str, wrong: &mut Wrong) -> Value {
    let mut out = Obj::new();
    for (key, of) in schema["properties"].as_object().into_iter().flatten() {
        if let Some(v) = take(&mut o, key) {
            out.insert(key.clone(), check(of, v, &inside(at, key), wrong));
        } else if let Some(d) = of.get("default") {
            out.insert(key.clone(), d.clone());
        } else if required(schema, key) {
            // zod names the choices, not the type, when a choice is missing.
            if of.get("enum").is_some() {
                check(of, Value::Null, &inside(at, key), wrong);
            } else {
                let kind = text_at(of, "type");
                let kind = if kind == "integer" { "number" } else { kind };
                blame(wrong, &inside(at, key), &format!("Invalid input: expected {kind}, received undefined"));
            }
        }
    }
    let more = &schema["additionalProperties"];
    if more.is_object() {
        for (k, v) in o {
            out.insert(k.clone(), check(more, v, &inside(at, &k), wrong));
        }
    } else if *more == true {
        out.extend(o);
    }
    out.into()
}

fn inside(at: &str, key: &str) -> String {
    if at.is_empty() { key.to_owned() } else { format!("{at}.{key}") }
}

/// Takes the option object of every entry out of `args`: each kind with what was given for it.
pub fn take_options(args: &mut Obj, list: &str) -> Vec<(&'static str, Option<Value>)> {
    OPTION_FIELDS.iter().filter(|f| f.0 == list).map(|f| (f.1, take(args, f.2))).collect()
}

/// The entries of a list member that is taken out.
pub fn take_list(args: &mut Obj, key: &str) -> Option<Vec<Value>> {
    take(args, key).map(items)
}
