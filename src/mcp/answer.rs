//! What a tool call is answered with.

use super::json::{members, parsed, pretty};
use crate::api::Reply;
use crate::cloud::text_at;
use serde_json::{Value, json};

/// A tool's result, before it is written as MCP has it.
#[derive(Debug, Default)]
pub struct Answer {
    pub text: String,
    pub structured: Option<Value>,
    pub failed: bool,
    /// More blocks for `content`.
    pub more: Vec<Value>,
}

pub fn text_block(words: &str) -> Value {
    json!({ "type": "text", "text": words })
}

impl Answer {
    /// The result of a tools/call.
    pub fn result(self) -> Value {
        let mut content = vec![text_block(&self.text)];
        content.extend(self.more);
        let mut o = json!({ "content": content });
        if let Some(s) = self.structured {
            o["structuredContent"] = s;
        }
        if self.failed {
            o["isError"] = true.into();
        }
        o
    }

    /// A plain refusal, without a code.
    pub fn told(message: impl Into<String>) -> Answer {
        Answer { text: message.into(), failed: true, ..Answer::default() }
    }

    /// A call refused before anything was asked of the API.
    pub fn refused(code: &str, message: impl Into<String>) -> Answer {
        let text = message.into();
        let structured = failure(json!({ "code": code, "message": text }));
        Answer { structured: Some(structured), ..Answer::told(text) }
    }

    /// `v` as text, and as the structured result without the members that the tool does not declare.
    pub fn shown(v: Value, output: &[String], compact: bool) -> Answer {
        let text = if compact { v.to_string() } else { pretty(&v) };
        let structured = v.is_object().then(|| members(v).into_iter().filter(|(k, _)| output.contains(k)).collect());
        Answer { text, structured, ..Answer::default() }
    }
}

fn failure(error: Value) -> Value {
    json!({ "success": false, "error": error })
}

/// The code for an HTTP status, when the API gave none.
pub fn status_code(status: u16) -> String {
    match status {
        400 | 422 => "invalid_request",
        401 => "unauthorized",
        402 => "insufficient_credits",
        403 => "forbidden",
        404 => "not_found",
        408 => "timeout",
        409 => "conflict",
        413 => "payload_too_large",
        429 => "rate_limited",
        500.. => "server_error",
        _ => return format!("http_{status}"),
    }
    .into()
}

fn is_api_code(code: &str) -> bool {
    (3..=64).contains(&code.len()) && code.starts_with(|c: char| c.is_ascii_alphabetic()) && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// What the API answered: its JSON, or the failure to report.
pub fn answered(tool: &str, r: &Reply) -> Result<Value, Answer> {
    let v = parsed(&r.body).unwrap_or_default();
    if (200..300).contains(&r.status) && v["success"] != false && v.is_object() {
        return Ok(v);
    }
    let message = match text_at(&v, "error") {
        "" => format!("Firecrawl request failed (HTTP {})", r.status),
        said => said.to_owned(),
    };
    let said = text_at(&v, "code");
    let code = if is_api_code(said) { said.to_owned() } else { status_code(r.status) };
    let structured = failure(json!({ "code": code, "status": r.status, "message": message }));
    Err(Answer { structured: Some(structured), ..Answer::told(format!("Tool '{tool}' execution failed: {message}")) })
}
