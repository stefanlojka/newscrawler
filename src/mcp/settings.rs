//! Changing one entry of a settings file and leaving every other byte of it alone.

use super::json::{Obj, items, members, parsed, pretty, text};
use crate::cloud::text_at;
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value as Toml};

/// How the server is started, as a settings file says it.
#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub command: String,
    pub args: Vec<String>,
    /// Variables of the shell that the tool passes on only when the entry names them.
    pub pass: Vec<String>,
}

/// A settings file with the entry in it.
#[derive(Debug)]
pub struct Edited {
    pub text: String,
    /// Whether there was an entry for this server before.
    pub had: bool,
    /// Whether the entry that is there now is switched off.
    pub off: bool,
    /// The names of other entries that also run Firecrawl.
    pub also: Vec<String>,
    /// The variables that the entry sets itself.
    pub env: Vec<String>,
}

const UNSAFE: &str = "newscrawler could not change it safely";

/// `s` with comments, commas before a closing bracket and a byte order mark turned into spaces, so
/// that it is JSON of the same length. Nothing when a comment does not end.
fn blanked(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    if s.starts_with('\u{feff}') {
        out[..3].fill(b' ');
        i = 3;
    }
    // The last byte that is not a space, where it is, and the one before it.
    let (mut last, mut last_at, mut before_last) = (0, 0, 0);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i = string_end(b, i);
                (before_last, last, last_at) = (last, b'"', i - 1);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = memchr::memchr2(b'\n', b'\r', &b[i..]).map_or(b.len(), |n| i + n);
                out[i..end].fill(b' ');
                i = end;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = i + 2 + s.get(i + 2..)?.find("*/")? + 2;
                out[i..end].iter_mut().filter(|c| !matches!(c, b'\n' | b'\r')).for_each(|c| *c = b' ');
                i = end;
                continue;
            }
            b'}' | b']' if last == b',' && !matches!(before_last, b'{' | b'[' | b',' | b':') => out[last_at] = b' ',
            _ => {}
        }
        if !blank(b[i]) {
            (before_last, last, last_at) = (last, b[i], i);
        }
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Where the string that starts at `at` ends: after its closing quote.
fn string_end(b: &[u8], at: usize) -> usize {
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// Where the JSON value that starts at `at` ends.
fn value_end(b: &[u8], at: usize) -> usize {
    let mut depth = 0;
    let mut i = at;
    while i < b.len() {
        match b[i] {
            b'"' => {
                i = string_end(b, i);
                if depth == 0 {
                    return i;
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return i,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            c if depth == 0 && (c == b',' || blank(c)) => return i,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn skip_blank(b: &[u8], at: usize) -> usize {
    at + b[at.min(b.len())..].iter().take_while(|&&c| blank(c)).count()
}

/// A member of an object: where its key and its value are.
struct Member {
    key: String,
    start: usize,
    at: usize,
    end: usize,
}

/// The members of the object that opens at `open` in `s`, which is JSON.
fn members_at(s: &str, open: usize) -> Vec<Member> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = open + 1;
    loop {
        i = skip_blank(b, i);
        if b.get(i) != Some(&b'"') {
            return out;
        }
        let start = i;
        i = string_end(b, i);
        let key = parsed(&s[start..i]).and_then(|k| k.as_str().map(Into::into)).unwrap_or_default();
        let at = skip_blank(b, skip_blank(b, i) + 1);
        let end = value_end(b, at);
        out.push(Member { key, start, at, end });
        i = skip_blank(b, end);
        if b.get(i) != Some(&b',') {
            return out;
        }
        i += 1;
    }
}

/// Where the object at `path` opens; nothing when it is not there.
fn object_at(s: &str, path: &[&str]) -> Option<usize> {
    let mut open = skip_blank(s.as_bytes(), 0);
    for key in path {
        // Of two members with one name the last counts.
        open = members_at(s, open).into_iter().rfind(|m| m.key == *key)?.at;
    }
    (s.as_bytes().get(open) == Some(&b'{')).then_some(open)
}

/// The spaces that the line of byte `at` starts with.
fn indent_at(s: &str, at: usize) -> &str {
    let start = s[..at].rfind('\n').map_or(0, |n| n + 1);
    let line = &s[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// What one level is indented by.
fn indent_unit(json: &str) -> &str {
    let open = skip_blank(json.as_bytes(), 0);
    match members_at(json, open).first() {
        Some(m) if json[open..m.start].contains('\n') && !indent_at(json, m.start).is_empty() => indent_at(json, m.start),
        _ => "  ",
    }
}

/// Position just after a comma between `from` and `to` (ignoring whitespace and block comments).
fn comma_after(s: &str, from: usize, to: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i < to {
        if b[i].is_ascii_whitespace() {
            i += 1;
        } else if b[i..to].starts_with(b"/*") {
            let close = memchr::memmem::find(&b[i + 2..to], b"*/")?;
            i += 2 + close + 2;
        } else if b[i..to].starts_with(b"//") {
            return None;
        } else if b[i] == b',' {
            return Some(i + 1);
        } else {
            return None;
        }
    }
    None
}

/// Sets the member `key` of the object at `path`. `path` must be there.
fn put_member(s: &str, path: &[&str], key: &str, v: &Value) -> String {
    let Some(json) = blanked(s) else { return s.into() };
    let Some(open) = object_at(&json, path) else { return s.into() };
    let all = members_at(&json, open);
    let line = if s.contains("\r\n") { "\r\n" } else { "\n" };
    let unit = indent_unit(&json);
    // What is in one line stays in it.
    let flat = match all.first() {
        Some(m) => !json[open..m.start].contains('\n'),
        None => !path.is_empty() && !json[skip_blank(json.as_bytes(), 0)..open].contains('\n'),
    };
    let own = match all.first() {
        Some(m) if !flat => indent_at(&json, m.start).to_owned(),
        _ => format!("{}{unit}", indent_at(&json, open)),
    };
    let written = if flat { v.to_string() } else { indented(v, unit, &own, line) };
    if let Some(m) = all.iter().rfind(|m| m.key == key) {
        return format!("{}{written}{}", &s[..m.at], &s[m.end..]);
    }
    let member = format!("{}: {written}", json!(key));
    let Some(last) = all.last() else {
        let close = skip_blank(s.as_bytes(), open + 1);
        let empty = s.as_bytes().get(close) == Some(&b'}');
        if flat && empty {
            return format!("{}{member}{}", &s[..=open], &s[close..]);
        }
        // A comment in it stays.
        let rest = if empty { format!("{line}{}{}", indent_at(&json, open), &s[close..]) } else { s[open + 1..].into() };
        return format!("{}{line}{own}{member}{rest}", &s[..=open]);
    };
    let end = last.end;
    if flat {
        return format!("{}, {member}{}", &s[..end], &s[end..]);
    }
    // After a comma that is there already, and a comment on the same line.
    let next = skip_blank(json.as_bytes(), end);
    let same_line = s[end..next.max(end)].find('\n').map_or(next, |n| end + n);
    let comma = comma_after(s, end, same_line);
    let at = comma.unwrap_or(end);
    let tail = &s[at..same_line];
    let has_open_block = tail.rfind("/*").is_some_and(|open_pos| tail[open_pos + 2..].rfind("*/").is_none());
    let after = if !has_open_block && (tail.contains("//") || tail.contains("*/")) { at + tail.trim_end_matches('\r').len() } else { at };
    format!("{}{}{}{line}{own}{member}{}", &s[..end], if comma.is_some() { "" } else { "," }, &s[end..after], &s[after..])
}

/// `v` over several lines, the way the file is written.
fn indented(v: &Value, unit: &str, own: &str, line: &str) -> String {
    let text = pretty(v);
    let lines = text.lines().enumerate().map(|(i, l)| {
        let rest = l.trim_start_matches(' ');
        format!("{}{}{rest}", if i > 0 { own } else { "" }, unit.repeat((l.len() - rest.len()) / 2))
    });
    lines.collect::<Vec<_>>().join(line)
}

/// Takes the member `key` out of the object at `path`.
fn drop_member(s: &str, path: &[&str], key: &str) -> String {
    let mut out = s.to_owned();
    loop {
        let Some(json) = blanked(&out) else { return out };
        let Some(open) = object_at(&json, path) else { return out };
        let all = members_at(&json, open);
        let Some(i) = all.iter().rposition(|m| m.key == key) else { return out };
        let (mut start, mut end) = (all[i].start, all[i].end);
        let mut comma = None;
        if i + 1 < all.len() {
            end = skip_blank(json.as_bytes(), end) + 1;
        } else {
            if let Some(after_comma) = comma_after(&out, end, out.len()) {
                end = after_comma;
            }
            if i > 0 {
                // The comma before it goes too, but not what stands between them.
                comma = Some(skip_blank(json.as_bytes(), all[i - 1].end));
            }
        }
        // The whole line, when nothing else is on it.
        let first = out[..start].trim_end_matches([' ', '\t']).len();
        let last = out.len() - out[end..].trim_start_matches([' ', '\t', '\r']).len();
        if out[..first].ends_with('\n') && out[last..].starts_with('\n') {
            (start, end) = (first, last + 1);
        }
        out.replace_range(start..end, "");
        if let Some(c) = comma {
            out.replace_range(c..=c, "");
        }
    }
}

/// What an entry for a server at an address has, and one for a program has not.
const REMOTE: [&str; 5] = ["url", "serverUrl", "httpUrl", "headers", "type"];
const CODEX_REMOTE: [&str; 5] = ["url", "bearer_token_env_var", "bearer_token", "http_headers", "env_http_headers"];

/// The names of a program that starts this server: this one, and the one it was rewritten from.
const PROGRAMS: [&str; 2] = ["newscrawler", "fcb"];

fn base_program(command: &str) -> String {
    let name = command.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

/// The arguments to start with: those that are there, when they already start this server.
fn args_for(old: &Obj, want: &Entry) -> Vec<String> {
    let now = old.get("args").cloned().map(items).unwrap_or_default();
    let mut now: Vec<String> = now.iter().filter_map(|x| x.as_str().map(ToOwned::to_owned)).collect();
    let command = text(old, "command");
    let program = base_program(command);
    if (!PROGRAMS.contains(&program.as_str()) && command != want.command) || now.first().is_none_or(|a| a != "mcp") {
        return want.args.clone();
    }
    for a in &want.args {
        if !now.contains(a) {
            now.push(a.clone());
        }
    }
    now
}

/// The shell's variable `name` in Gemini CLI's settings: its name, never its value. Empty when it is not set.
fn from_shell(name: &str) -> Value {
    format!("${{{name}:-}}").into()
}

/// Whether an entry runs one of Firecrawl's servers.
fn runs_firecrawl(v: &Value) -> bool {
    let cmd = text_at(v, "command");
    let program = base_program(cmd);
    let mut at = cmd.to_owned();
    let urls = ["url", "serverUrl", "httpUrl"].iter().map(|k| text_at(v, k));
    let args = v["args"].as_array().into_iter().flatten().map(|x| x.as_str().unwrap_or_default());
    urls.chain(args).filter(|p| !p.is_empty()).for_each(|p| at += &format!(" {p}"));
    at.contains("firecrawl")
        || (PROGRAMS.contains(&program.as_str()) && v["args"].as_array().and_then(|a| a.first()).and_then(Value::as_str) == Some("mcp"))
        || PROGRAMS.iter().any(|p| at.ends_with(&format!("/{p} mcp")) || at.ends_with(&format!("\\{p} mcp")) || at.starts_with(&format!("{p} ")))
}

fn others(servers: &Obj, name: &str) -> Vec<String> {
    servers.iter().filter(|(k, v)| *k != name && runs_firecrawl(v)).map(|(k, _)| k.clone()).collect()
}

fn names_in(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

/// Puts the entry into JSON settings with comments, under `mcpServers`. An error says why not.
pub fn edit_json(file: &str, name: &str, want: &Entry) -> Result<Edited, String> {
    let mut s = if file.trim().is_empty() { "{}\n".to_owned() } else { file.to_owned() };
    let json = blanked(&s).ok_or("a comment in it does not end")?;
    let root: Value =
        serde_json::from_str(&json).map_err(|e| format!("it is not valid JSON (line {}, column {})", e.line(), e.column() + usize::from(e.is_eof())))?;
    let Value::Object(mut whole) = root else { return Err("it does not hold a JSON object".into()) };
    let mut servers = match whole.get("mcpServers") {
        Some(Value::Object(o)) => o.clone(),
        Some(_) => return Err("its mcpServers is not an object".into()),
        None => {
            s = put_member(&s, &[], "mcpServers", &json!({}));
            Obj::new()
        }
    };
    let (had, mut entry) = match servers.get(name) {
        Some(Value::Object(o)) => (true, o.clone()),
        Some(_) => return Err(format!("its entry {} is not an object", json!(name))),
        None => (false, Obj::new()),
    };
    let args = json!(args_for(&entry, want));
    let path = ["mcpServers", name];
    let has_env = entry.contains_key("env");
    let mut env = entry.get("env").cloned().map(members).unwrap_or_default();
    // An `env` that is not an object is left as it is.
    let odd = has_env && !entry["env"].is_object();
    let missing: Vec<&String> = want.pass.iter().filter(|v| !odd && !env.contains_key(*v)).collect();
    missing.iter().for_each(|v| _ = env.insert((*v).clone(), from_shell(v)));
    if !had {
        entry.insert("command".into(), want.command.clone().into());
        entry.insert("args".into(), args);
        if !missing.is_empty() {
            entry.insert("env".into(), env.into());
        }
        s = put_member(&s, &path[..1], name, &json!(entry));
    } else {
        for k in REMOTE {
            if entry.contains_key(k) && (k != "type" || text(&entry, "type") != "stdio") {
                entry.shift_remove(k);
                s = drop_member(&s, &path, k);
            }
        }
        for (k, v) in [("command", json!(want.command)), ("args", args)] {
            if entry.get(k) != Some(&v) {
                s = put_member(&s, &path, k, &v);
                entry.insert(k.into(), v);
            }
        }
        if !missing.is_empty() {
            if has_env {
                missing.iter().for_each(|v| s = put_member(&s, &["mcpServers", name, "env"], v, &from_shell(v)));
            } else {
                s = put_member(&s, &path, "env", &json!(env));
            }
            entry.insert("env".into(), env.into());
        }
    }
    let off = entry.get("disabled") == Some(&Value::Bool(true));
    let also = others(&servers, name);
    let env = names_in(entry.get("env"));
    servers.insert(name.into(), entry.into());
    whole.insert("mcpServers".into(), servers.into());
    // Nothing is written unless the new text reads as exactly the settings that were meant.
    if blanked(&s).and_then(|j| parsed(&j)) != Some(whole.into()) {
        return Err(UNSAFE.into());
    }
    Ok(Edited { text: s, had, off, also, env })
}

/// How long Codex waits for a tool, in seconds. A crawl takes longer than its own limit.
const CODEX_SECONDS: i64 = 600;

/// Puts the entry into Codex's TOML settings, under `mcp_servers`.
pub fn edit_toml(s: &str, name: &str, want: &Entry) -> Result<Edited, String> {
    let doc: DocumentMut = s.parse().map_err(|e: toml_edit::TomlError| {
        let at = &s[..s.floor_char_boundary(e.span().map_or(0, |r| r.start))];
        let column = at.len() - at.rfind('\n').map_or(0, |n| n + 1) + 1;
        format!("it is not valid TOML (line {}, column {column})", at.matches('\n').count() + 1)
    })?;
    let whole = toml_json(doc.as_item());
    let servers = members(whole["mcp_servers"].clone());
    let had = servers.contains_key(name);
    let mut entry = servers.get(name).cloned().map(members).unwrap_or_default();
    let args = args_for(&entry, want);
    let pass = env_vars(&entry, want);
    let list = |items: &[String]| Toml::Array(items.iter().collect::<Array>());
    let mut set = vec![("command", Toml::from(want.command.as_str())), ("args", list(&args))];
    entry.insert("command".into(), want.command.clone().into());
    entry.insert("args".into(), json!(args));
    if !pass.is_empty() {
        set.push(("env_vars", list(&pass)));
        entry.insert("env_vars".into(), json!(pass));
    }
    if !had {
        set.push(("tool_timeout_sec", CODEX_SECONDS.into()));
        entry.insert("tool_timeout_sec".into(), CODEX_SECONDS.into());
    }
    CODEX_REMOTE.iter().for_each(|k| _ = entry.shift_remove(*k));
    let fine = |out: &str| out.parse::<DocumentMut>().is_ok_and(|d| only_changed(toml_json(d.as_item()), &whole, name, &entry));
    let mut out = s.to_owned();
    if !had {
        let line = if s.contains("\r\n") { "\r\n" } else { "\n" };
        if !out.is_empty() {
            out += if out.ends_with('\n') {
                line
            } else if line == "\n" {
                "\n\n"
            } else {
                "\r\n\r\n"
            };
        }
        out += &format!("[mcp_servers.{name}]{line}");
        set.iter().for_each(|(k, v)| out += &format!("{k} = {}{line}", v.to_string().trim()));
    }
    if !fine(&out) {
        // It is there already, or `mcp_servers` is written in one line, which no table can add to.
        out = with_entry(doc, name, set).ok_or(UNSAFE)?;
        if s.contains("\r\n") && !out.contains("\r\n") {
            out = out.replace('\n', "\r\n");
        }
        if !fine(&out) {
            return Err(UNSAFE.into());
        }
    }
    let off = entry.get("enabled") == Some(&Value::Bool(false));
    Ok(Edited { text: out, had, off, also: others(&servers, name), env: names_in(entry.get("env")) })
}

/// The table `name` in `t`, which is made if it is not there, in the way that `t` is written.
fn table_in<'a>(t: &'a mut dyn TableLike, name: &str, flat: bool) -> Option<&'a mut dyn TableLike> {
    if t.get(name).is_none() {
        t.insert(name, if flat { Item::Value(InlineTable::new().into()) } else { Item::Table(Table::new()) });
    }
    t.get_mut(name)?.as_table_like_mut()
}

/// The settings with the members `set` in the entry, and without those of a server at an address.
fn with_entry(mut doc: DocumentMut, name: &str, set: Vec<(&str, Toml)>) -> Option<String> {
    let flat = doc.get("mcp_servers").is_some_and(Item::is_inline_table);
    let servers = table_in(doc.as_table_mut(), "mcp_servers", false)?;
    let entry = table_in(servers, name, flat)?;
    for (k, mut v) in set {
        if let Some(old) = entry.get(k).and_then(Item::as_value) {
            *v.decor_mut() = old.decor().clone();
        }
        entry.insert(k, Item::Value(v));
    }
    CODEX_REMOTE.iter().for_each(|k| _ = entry.remove(k));
    Some(doc.to_string())
}

/// The entry's `env_vars` with the ones it has to pass on; empty when nothing has to be added.
fn env_vars(entry: &Obj, want: &Entry) -> Vec<String> {
    let mut now = vec![];
    for x in entry.get("env_vars").cloned().map(items).unwrap_or_default() {
        // Codex also takes tables here. Those are their writer's business.
        let Some(name) = x.as_str() else { return vec![] };
        now.push(name.to_owned());
    }
    let set = names_in(entry.get("env"));
    let more: Vec<String> = want.pass.iter().filter(|v| !now.contains(v) && !set.contains(v)).cloned().collect();
    if more.is_empty() {
        return more;
    }
    now.extend(more);
    now
}

/// What TOML says, as JSON. Dates and odd numbers become texts that no string has.
fn toml_json(item: &Item) -> Value {
    fn table(t: &dyn TableLike) -> Value {
        t.iter().map(|(k, v)| (k.to_owned(), toml_json(v))).collect()
    }
    fn value(v: &Toml) -> Value {
        match v {
            Toml::String(s) => s.value().as_str().into(),
            Toml::Integer(n) => (*n.value()).into(),
            Toml::Float(n) if n.value().is_finite() => (*n.value()).into(),
            Toml::Float(n) => format!("\0{}", n.value()).into(),
            Toml::Boolean(b) => (*b.value()).into(),
            Toml::Datetime(d) => format!("\0{}", d.value()).into(),
            Toml::Array(a) => a.iter().map(value).collect(),
            Toml::InlineTable(t) => table(t),
        }
    }
    match item {
        Item::None => Value::Null,
        Item::Value(v) => value(v),
        Item::Table(t) => table(t),
        Item::ArrayOfTables(a) => a.iter().map(|t| table(t)).collect(),
    }
}

/// Whether `now` has exactly the entry `meant`, and otherwise says what `before` says.
fn only_changed(now: Value, before: &Value, name: &str, meant: &Obj) -> bool {
    let parts = |whole: Value| {
        let mut whole = members(whole);
        let mut servers = whole.shift_remove("mcp_servers").map(members).unwrap_or_default();
        let entry = servers.shift_remove(name);
        (entry, servers, whole)
    };
    let (entry, servers, rest) = parts(now);
    let (_, servers_before, rest_before) = parts(before.clone());
    entry == Some(Value::Object(meant.clone())) && servers == servers_before && rest == rest_before
}
