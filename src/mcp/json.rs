//! Reading and changing JSON values.

use serde_json::{Map, Value};

pub type Obj = Map<String, Value>;

/// The members of `v`; none when it is not an object.
pub fn members(v: Value) -> Obj {
    if let Value::Object(o) = v { o } else { Obj::new() }
}

/// The items of an array; none when it is something else.
pub fn items(v: Value) -> Vec<Value> {
    if let Value::Array(a) = v { a } else { vec![] }
}

/// A member as text; empty when it is missing or something else.
pub fn text<'a>(o: &'a Obj, key: &str) -> &'a str {
    o.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Takes a member out, and leaves the others in their order.
pub fn take(o: &mut Obj, key: &str) -> Option<Value> {
    o.shift_remove(key)
}

/// `v` as JSON.stringify(v, null, 2) writes it.
pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// How many bytes `b` takes inside a JSON string.
pub fn escaped(b: u8) -> usize {
    match b {
        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
        0..32 => 6,
        _ => 1,
    }
}

pub fn escaped_len(s: &str) -> usize {
    s.bytes().map(escaped).sum()
}

/// What JavaScript calls the type of `v`, as zod writes it.
pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The number in `v`, whole and not negative; 0 otherwise.
pub fn count_of(v: &Value) -> usize {
    let n = v.as_f64().unwrap_or(0.0);
    if (1.0..9.0e15).contains(&n) { n as usize } else { 0 }
}

/// The count in the member `key` of `v`; 0 when there is none.
pub fn count_at(v: &Value, key: &str) -> usize {
    v.get(key).map_or(0, count_of)
}

/// Takes the count `key` out of `o`; 0 when there is none.
pub fn take_count(o: &mut Obj, key: &str) -> usize {
    take(o, key).as_ref().map_or(0, count_of)
}

/// `s` as JSON; nothing when it is not.
pub fn parsed(s: &str) -> Option<Value> {
    serde_json::from_str(s).ok()
}

pub fn or_null(s: &str) -> Value {
    if s.is_empty() { Value::Null } else { s.into() }
}

/// The start of `s`, in at most `most` bytes.
pub fn start_of(s: &str, most: usize) -> &str {
    &s[..s.floor_char_boundary(most)]
}
