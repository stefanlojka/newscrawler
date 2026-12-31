//! Keeping answers short enough for a model: what does not fit is left out, and the answer says what
//! is missing and which call brings it.

use super::json::{Obj, escaped, escaped_len, items, members, pretty, start_of, take, text};
use crate::cloud::text_at;
use serde_json::{Value, json};

/// How to ask for what was cut: a tool and the arguments it had.
pub struct Again {
    pub tool: &'static str,
    pub args: Obj,
    /// Whether the call starts over instead of reading on.
    pub whole: bool,
}

impl Again {
    pub fn of(tool: &'static str, args: Obj) -> Again {
        Again { tool, args, whole: false }
    }

    /// The call with one argument changed. One with very long arguments is described, not repeated.
    fn with(&self, key: &str, v: Value) -> String {
        let changed = format!("{}: {v}", json!(key));
        let mut args = self.args.clone();
        args.insert(key.into(), v);
        let call = Value::from(args).to_string();
        if call.len() > 700 { format!("the same {} call and {changed}", self.tool) } else { format!("{} {call}", self.tool) }
    }

    fn rest(&self, offset: usize) -> String {
        if self.whole {
            return format!("Read the whole page with {} {}.", self.tool, json!(self.args));
        }
        format!("Read on with {}.", self.with("offset", offset.into()))
    }
}

/// Room kept for the sentences that say what was cut.
pub const SAYS_ROOM: usize = 1200;
/// Metadata longer than this is cut, whatever else there is room for.
const METADATA_ROOM: usize = 6000;
pub const METADATA_FIRST: [&str; 9] = ["title", "description", "language", "sourceURL", "url", "statusCode", "contentType", "error", "numPages"];
/// What to show first of a page that has several formats.
const TEXTS: [&str; 4] = ["markdown", "html", "rawHtml", "summary"];

/// How many bytes `v` takes in an answer, inside an object.
pub fn shown_len(v: &Value) -> usize {
    if let Value::String(s) = v {
        return escaped_len(s) + 2;
    }
    let p = pretty(v);
    // Every line moves two spaces to the right.
    p.len() + 2 * p.bytes().filter(|&b| b == b'\n').count()
}

/// The end of the longest piece of `s` from `from` on that takes at most `room` bytes in JSON. It ends
/// at a paragraph, a line or a word where there is one near.
fn piece_end(s: &str, from: usize, room: usize) -> usize {
    let mut used = 0;
    let fits = s.as_bytes()[from..].iter().position(|&b| {
        used += escaped(b);
        used > room
    });
    let Some(most) = fits else { return s.len() };
    let end = s.floor_char_boundary(from + most);
    let far = from + most / 5 * 4;
    for mark in ["\n\n", "\n", " "] {
        if let Some(pos) = s[from..end].rfind(mark) {
            let at = from + pos + mark.len();
            if at > far {
                return at;
            }
        }
    }
    end
}

/// `metadata` within its room, and how many members were left out: those that matter most come first,
/// and long texts are cut.
fn fit_metadata(v: Value) -> (Value, usize) {
    if shown_len(&v) <= METADATA_ROOM || !v.is_object() {
        return (v, 0);
    }
    let from = members(v);
    let first = METADATA_FIRST.iter().filter_map(|k| from.get_key_value(*k));
    let rest = from.iter().filter(|(k, _)| !METADATA_FIRST.contains(&k.as_str()));
    let (mut to, mut used) = (Obj::new(), 0);
    // A page can have any number of them, and only so many fit.
    for (k, m) in first.chain(rest).take(1000) {
        let m = match m {
            Value::String(s) if s.len() > 600 => format!("{}...", start_of(s, 500)).into(),
            m => m.clone(),
        };
        let size = k.len() + shown_len(&m) + 8;
        if used + size <= METADATA_ROOM {
            used += size;
            to.insert(k.clone(), m);
        }
    }
    let left = from.len() - to.len();
    (to.into(), left)
}

/// The member that a long answer is cut in: a page's text if it has one, else the longest member.
fn main_member(o: &Obj) -> String {
    if let Some(k) = TEXTS.iter().find(|k| o.get(**k).is_some_and(Value::is_string)) {
        return (*k).into();
    }
    let sizes = o.iter().filter(|(k, _)| *k != "metadata" && *k != "warning").map(|(k, v)| (k, shown_len(v)));
    let longest = sizes.reduce(|a, b| if b.1 > a.1 { b } else { a });
    longest.map(|(k, _)| k.clone()).unwrap_or_default()
}

/// Thousands apart, as in 1,234,567.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// Takes a warning out, as the first thing to say.
fn take_warning(o: &mut Obj) -> Vec<String> {
    match take(o, "warning") {
        Some(Value::String(s)) if !s.is_empty() => vec![s],
        _ => vec![],
    }
}

/// A page, or anything else with one long text, in at most `most` bytes (0 for any number), read from
/// byte `offset` of that text.
pub fn fit_page(v: Value, offset: usize, most: usize, again: &Again) -> Value {
    if offset == 0 && (most == 0 || pretty(&v).len() <= most) {
        return v;
    }
    let mut from = members(v);
    let name = main_member(&from);
    let main = take(&mut from, &name).unwrap_or_default();
    if let Value::Array(all) = main {
        let total = all.len();
        return fit_list(from, &name, all.into_iter().skip(offset).collect(), offset, total, &name, most, again);
    }
    let mut says = take_warning(&mut from);
    says.iter_mut().for_each(|s| *s = start_of(s, 500).to_owned());
    let room = if most == 0 { usize::MAX / 2 } else { most.max(4000) };
    let mut used = SAYS_ROOM;
    let mut rest = Obj::new();
    if offset == 0 {
        if let Some(m) = take(&mut from, "metadata") {
            let (kept, left) = fit_metadata(m);
            used += shown_len(&kept) + 20;
            rest.insert("metadata".into(), kept);
            if left > 0 {
                says.push(format!("{left} metadata members were left out."));
            }
        }
        for (k, v) in from {
            let size = shown_len(&v);
            if used + size > room / 3 {
                says.push(format!("`{k}` ({} bytes) was left out: get it alone with {}.", grouped(size), again.with("formats", json!([k]))));
            } else {
                used += size + k.len() + 8;
                rest.insert(k, v);
            }
        }
    }
    let whole = if let Value::String(s) = main { s } else { pretty(&main) };
    let start = whole.floor_char_boundary(offset);
    let end = piece_end(&whole, start, room - used.min(room - 1000));
    if offset > 0 && start >= whole.len() {
        says.push(format!("Offset {} is past the end: `{name}` has {} bytes.", grouped(offset), grouped(whole.len())));
    } else if end < whole.len() || start > 0 {
        says.push(format!("This is `{name}` from byte {} to {} of {}.", grouped(start), grouped(end), grouped(whole.len())));
        says.push(if end < whole.len() { again.rest(end) } else { "It ends here.".into() });
    }
    let mut out = Obj::new();
    if !says.is_empty() {
        out.insert("warning".into(), says.join(" ").into());
    }
    if !name.is_empty() {
        out.insert(name, whole[start..end].into());
    }
    out.extend(rest);
    out.into()
}

/// How many of `items` fit in `room` bytes, one at least.
fn fitting(items: &[Value], room: usize) -> usize {
    let mut used = 0;
    let over = items.iter().position(|x| {
        // Two levels deeper than on its own.
        used += shown_len(x) + 6;
        used > room
    });
    over.map_or(items.len(), |n| n.max(1))
}

/// An answer whose member `name` is a list. `entries` are its items from number `offset` on, and
/// `total` is how many there are in all. `what` is what they are called.
#[allow(clippy::too_many_arguments)]
pub fn fit_list(mut o: Obj, name: &str, entries: Vec<Value>, offset: usize, total: usize, what: &str, room: usize, again: &Again) -> Value {
    take(&mut o, name);
    let mut says = take_warning(&mut o);
    let used = shown_len(&json!(o)) + SAYS_ROOM + says.first().map_or(0, String::len);
    let left = if room == 0 { usize::MAX / 2 } else { room.saturating_sub(used).max(4000) };
    let n = fitting(&entries, left);
    let shown: Vec<Value> = entries.into_iter().take(n).map(|x| if n == 1 && x.is_object() { fit_entry(x, left) } else { x }).collect();
    if n == 0 {
        if offset > 0 {
            says.push(format!("Offset {} is past the end: there are {} {what}.", grouped(offset), grouped(total)));
        }
    } else if offset + n < total || offset > 0 {
        says.push(format!("These are {what} {} to {} of {}.", grouped(offset + 1), grouped(offset + n), grouped(total)));
        if offset + n < total {
            says.push(again.rest(offset + n));
        }
    }
    let mut out = Obj::new();
    if !says.is_empty() {
        out.insert("warning".into(), says.join(" ").into());
    }
    out.extend(o);
    out.insert(name.into(), shown.into());
    out.into()
}

/// One page of a crawl that is too long for an answer on its own.
fn fit_entry(v: Value, room: usize) -> Value {
    let args = members(json!({ "url": text_at(&v["metadata"], "sourceURL") }));
    fit_page(v, 0, room, &Again { tool: "firecrawl_scrape", args, whole: true })
}

/// `result` of a Cloud tool with its longest texts cut until it fits. Files and images stay whole.
pub fn fit_result(v: Value, room: usize) -> Value {
    if room == 0 || !v.is_object() {
        return v;
    }
    let mut o = members(v);
    let (files, texts): (Vec<Value>, Vec<Value>) = o.get("content").cloned().map(items).unwrap_or_default().into_iter().partition(is_file);
    let mut content = if let Some(s) = o.get("structuredContent").filter(|s| s.is_object()) {
        if shown_len(s) <= room && texts.iter().map(shown_len).sum::<usize>() <= room {
            return o.into();
        }
        let mut short = members(shorten(s, room.saturating_sub(SAYS_ROOM)));
        let said = match text(&short, "warning") {
            "" => CUT.into(),
            first => format!("{first} {CUT}"),
        };
        short.insert("warning".into(), said.into());
        let words = json!(short).to_string();
        o.insert("structuredContent".into(), short.into());
        vec![super::answer::text_block(&words)]
    } else {
        let all = Value::Array(texts);
        if shown_len(&all) <= room {
            return o.into();
        }
        items(shorten(&all, room))
    };
    content.extend(files);
    o.insert("content".into(), content.into());
    o.into()
}

/// Whether a block holds a file or an image in base64, which is worth nothing with a part missing.
fn is_file(block: &Value) -> bool {
    block.get("data").is_some() || block["resource"].get("blob").is_some()
}

const CUT: &str = "This answer was too long: texts that end in \"[cut here: ...]\" go on, and the metadata of pages is left out but for its main members. To read a page in full, call firecrawl_scrape with its url.";

/// `v` with its longest texts cut to one length, the longest at which all of it fits in `room` bytes.
pub fn shorten(v: &Value, room: usize) -> Value {
    let bare = without_metadata(v);
    let mut low = 40;
    let mut high = room.max(low);
    while low + 64 < high {
        let mid = low + (high - low) / 2;
        if shown_len(&clipped(&bare, mid)) <= room { low = mid } else { high = mid }
    }
    clipped(&bare, low)
}

/// `v` with only the main members of its pages' metadata, which can be longer than the pages.
fn without_metadata(v: &Value) -> Value {
    match v {
        Value::Array(a) => a.iter().map(without_metadata).collect(),
        Value::Object(o) => {
            let about_page = |k: &str, v: &Value| k == "metadata" && v.get("sourceURL").is_some();
            o.iter().map(|(k, v)| (k.clone(), if about_page(k, v) { main_members(v) } else { without_metadata(v) })).collect()
        }
        v => v.clone(),
    }
}

fn main_members(metadata: &Value) -> Value {
    METADATA_FIRST.iter().filter_map(|k| Some(((*k).to_owned(), metadata.get(k)?.clone()))).collect()
}

fn clipped(v: &Value, most: usize) -> Value {
    match v {
        Value::String(s) => {
            // Half an address is worth nothing.
            let address = s.len() <= 2000 && s.starts_with("http") && !s.contains(' ');
            if s.len() <= most + 100 || address {
                return v.clone();
            }
            let start = start_of(s, most);
            format!("{start}... [cut here: {} more bytes]", grouped(s.len() - start.len())).into()
        }
        Value::Array(a) => a.iter().map(|x| clipped(x, most)).collect(),
        Value::Object(o) => o.iter().map(|(k, x)| (k.clone(), clipped(x, most))).collect(),
        v => v.clone(),
    }
}
