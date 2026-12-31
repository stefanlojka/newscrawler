//! The language of a code block, when the page says it.

use super::tree::*;
use super::*;

/// Class prefixes that name a language (Local's list).
const LANGUAGE_CLASS: [&str; 9] =
    ["mw-highlight-lang-", "language-", "lang-", "highlight-source-", "highlight-", "brush:", "sourceCode-", "hljs-language-", "source-"];
const NO_LANGUAGE: [&str; 10] = ["none", "text", "plain", "plaintext", "default", "notranslate", "highlight", "code", "wrap", "nohighlight"];

keys! { K_DATA_LANG = "data-lang", K_DATA_LANGUAGE = "data-language" }

fn language_byte(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'#')
}

/// A language's name in lower case, or "" when it is not one.
pub(super) fn clean_language(t: &[u8]) -> String {
    let Some(s) = t.iter().position(language_byte) else { return String::new() };
    let e = t.iter().rposition(language_byte).map_or(s, |i| i + 1);
    let name = &t[s..e];
    if name.len() > 24 || !name.iter().all(|b| language_byte(b) || matches!(b, b'-' | b'_')) {
        return String::new();
    }
    let name = String::from_utf8_lossy(name).to_lowercase();
    if NO_LANGUAGE.contains(&name.as_str()) { String::new() } else { name }
}

/// What the attributes of one tag say. The language a page is written in, `lang`, is something else.
pub(super) fn tag_language(h: &[u8], x: &Node) -> String {
    if !x.has_attrs() {
        return String::new();
    }
    let mut i = x.attrs();
    while let Some((n, v)) = next_attr(h, &mut i, x.after() - 1) {
        match key(h, n.s, n.e) {
            K_DATA_LANG | K_DATA_LANGUAGE => {
                let name = clean_language(v.of(h));
                if !name.is_empty() {
                    return name;
                }
            }
            K_CLASS => {
                for class in v.of(h).split(|&b| is_ws(b)) {
                    for prefix in LANGUAGE_CLASS {
                        let Some(rest) = class.strip_prefix(prefix.as_bytes()) else { continue };
                        let name = clean_language(rest);
                        if !name.is_empty() {
                            return name;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    String::new()
}

/// The language of the pre element `i`: from its own tag, from a code element that its text is in,
/// or from up to three elements around it.
pub(super) fn code_language(h: &[u8], t: &Tree, i: usize) -> String {
    let own = tag_language(h, &t.nodes[i]);
    if !own.is_empty() {
        return own;
    }
    let end = t.nodes[i].end().min(i + 32);
    let mut inner = i + 1;
    while inner < end && t.nodes[inner].tag != K_CODE {
        let x = &t.nodes[inner];
        if x.tag == 0 && !x.trimmed(h).is_empty() {
            break;
        }
        inner = if x.is(W_SKIP) { x.end().max(inner + 1) } else { inner + 1 };
    }
    if inner < end && t.nodes[inner].tag == K_CODE {
        let name = tag_language(h, &t.nodes[inner]);
        if !name.is_empty() {
            return name;
        }
    }
    let mut up = t.nodes[i].parent();
    for _ in 0..3 {
        if up == 0 {
            break;
        }
        let name = tag_language(h, &t.nodes[up]);
        if !name.is_empty() {
            return name;
        }
        if is_sphinx_python(h, t, up, i) {
            return "python".into();
        }
        up = t.nodes[up].parent();
    }
    String::new()
}

/// Sphinx marks code that nobody gave a language as "default": Python, unless its text does not
/// read as that, and then it has no colours.
fn is_sphinx_python(h: &[u8], t: &Tree, up: usize, i: usize) -> bool {
    let class = node_attr(h, &t.nodes[up], K_CLASS);
    class.on
        && has(h, class, "highlight-default")
        && t.nodes[i + 1..t.nodes[i].end().min(i + 20)].iter().any(|x| x.tag == K_SPAN && node_attr(h, x, K_CLASS).on)
}
