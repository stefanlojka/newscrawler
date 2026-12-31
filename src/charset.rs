//! Text from bytes in the charset a page declares, as browsers read it: a byte-order mark, then the
//! Content-Type header, then the page's own tags, then UTF-8.

use encoding_rs::{Encoding, REPLACEMENT, UTF_8, UTF_16BE, UTF_16LE};

fn named(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.as_bytes()).filter(|e| *e != REPLACEMENT)
}

/// The label after `key=` in `s`, which is in lower case, without its quotes.
fn label_after<'a>(s: &'a str, key: &str) -> &'a str {
    let mut rest = s;
    while let Some((_, after)) = rest.split_once(key) {
        rest = after.trim_ascii_start();
        if let Some(value) = rest.strip_prefix('=') {
            let value = value.trim_ascii_start();
            let value = value.strip_prefix(['"', '\'']).unwrap_or(value).trim_ascii_start();
            let ends = |c: char| c.is_ascii_whitespace() || "\"';>/?".contains(c);
            return &value[..value.find(ends).unwrap_or(value.len())];
        }
    }
    ""
}

/// The charset an HTML or XML page names in its `<meta>` tags or its XML declaration.
fn named_in(head: &str) -> Option<&'static Encoding> {
    let mut rest = head;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            let Some(end) = comment.find("-->") else { break };
            rest = &comment[end..];
            continue;
        }
        if rest.starts_with("<meta") {
            let Some(end) = rest.find('>') else { break };
            let tag = &rest[..end];
            // Other tags may mention a charset in their text.
            if (!tag.contains("content=") || tag.contains("content-type"))
                && let Some(e) = named(label_after(tag, "charset"))
            {
                return Some(e);
            }
        }
        rest = &rest[1..];
    }
    let declaration = head.strip_prefix("<?xml")?;
    named(label_after(&declaration[..declaration.find('>')?], "encoding"))
}

/// The charset of `b`: the one its Content-Type names, else the one the page does, else UTF-8.
fn declared(b: &[u8], content_type: &str) -> &'static Encoding {
    let kind = content_type.to_ascii_lowercase();
    if let Some(e) = named(label_after(&kind, "charset")) {
        return e;
    }
    if !kind.is_empty() && !kind.contains("html") && !kind.contains("xml") {
        return UTF_8;
    }
    let head = String::from_utf8_lossy(&b[..b.len().min(4096)]).to_ascii_lowercase();
    match named_in(&head) {
        // Tags that can be read one byte at a time are not in UTF-16, whatever they say.
        Some(e) if e != UTF_16BE && e != UTF_16LE => e,
        _ => UTF_8,
    }
}

pub fn text(b: Vec<u8>, content_type: &str) -> String {
    let (encoding, from) = Encoding::for_bom(&b).unwrap_or_else(|| (declared(&b, content_type), 0));
    if encoding == UTF_8 && from == 0 {
        // The usual case, without a copy.
        return String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    }
    encoding.decode_without_bom_handling(&b[from..]).0.into_owned()
}
