//! Writing JSON objects member by member.

use std::fmt::Write;

/// A JSON object's members, written as they are added. The caller adds a name once.
#[derive(Clone, Default, Debug)]
pub struct Fields {
    json: String,
}

/// `s` as a JSON string.
pub fn quoted(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

impl Fields {
    fn key(&mut self, name: &str) {
        if !self.json.is_empty() {
            self.json.push(',');
        }
        let _ = write!(self.json, "{}:", quoted(name));
    }

    /// A string member.
    pub fn text(&mut self, name: &str, value: &str) {
        self.raw(name, &quoted(value));
    }

    pub fn number(&mut self, name: &str, value: u64) {
        self.raw(name, &value.to_string());
    }

    /// A member whose value is already JSON.
    pub fn raw(&mut self, name: &str, json: &str) {
        self.key(name);
        self.json.push_str(json);
    }

    pub fn flag(&mut self, name: &str, value: bool) {
        self.raw(name, if value { "true" } else { "false" });
    }

    pub fn texts<S: AsRef<str>>(&mut self, name: &str, values: &[S]) {
        self.raw(name, &format!("[{}]", values.iter().map(|v| quoted(v.as_ref())).collect::<Vec<_>>().join(",")));
    }

    /// The members of `more` after those of `self`.
    pub fn join(&mut self, more: &Fields) {
        if !more.json.is_empty() && !self.json.is_empty() {
            self.json.push(',');
        }
        self.json.push_str(&more.json);
    }

    /// The object as JSON.
    pub fn object(&self) -> String {
        format!("{{{}}}", self.json)
    }

    pub fn is_empty(&self) -> bool {
        self.json.is_empty()
    }
}

/// Whether the API writes the metadata member `name` itself.
pub fn reserved(name: &str) -> bool {
    matches!(name, "sourceURL" | "url" | "statusCode" | "contentType" | "engine" | "creditsUsed")
}
