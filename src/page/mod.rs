//! HTML to Markdown, clean HTML and metadata: the page is read once into a flat tree, and
//! everything is written from that.

/// Constants for the keys of names.
macro_rules! keys {
    ($($id:ident = $name:literal),* $(,)?) => { $(const $id: u64 = k($name);)* };
}

mod clean;
mod code;
mod edges;
mod escape;
mod formula;
mod head;
mod links;
mod markdown;
mod rules;
pub mod select;
mod tables;
mod tree;

#[cfg(test)]
mod tests;

pub use links::each_once;
pub use select::{BadSelector, Selectors, read_selectors};

use crate::api::Fields;
use links::{Site, links_of, page_site, push_dest, site_of};
use markdown::{Writer, write_page};
use rules::Place;
use select::{Picks, picks_of};
use tree::{Tree, read_page};

#[derive(Default)]
pub struct Page {
    pub title: String,
    pub description: String,
    pub markdown: String,
    /// The cleaned HTML, when it was asked for.
    pub html: String,
    pub links: Vec<String>,
    /// What the page says about itself, as the API writes it.
    pub metadata: Fields,
    /// Whether the page was too large to be converted whole.
    pub cut: bool,
    /// Whether this is what the page has for visitors without JavaScript, and more than a line.
    pub plain: bool,
    /// Whether no main content was found, so that this is the page with its furniture.
    pub whole: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkUse {
    #[default]
    None,
    /// The http and https links, for a crawl to follow.
    Follow,
    /// Also mailto and tel, and none that stay on the page: the `links` format.
    List,
}

/// A byte range of the document. `on` tells an empty value from an absent one.
#[derive(Clone, Copy, Default)]
struct Span {
    s: usize,
    e: usize,
    on: bool,
}

impl Span {
    fn of(self, h: &[u8]) -> &[u8] {
        &h[self.s..self.e]
    }
}

// ---- Bytes ----

/// A tab, a line feed, a form feed, a carriage return or a space.
#[inline]
const fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

#[inline]
const fn is_alpha(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

#[inline]
const fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b':' || b == b'_'
}

/// Where `b` is first in `h[i..e]`, or `e`.
#[inline]
fn find_byte(h: &[u8], i: usize, e: usize, b: u8) -> usize {
    if i >= e {
        return e;
    }
    memchr::memchr(b, &h[i..e]).map_or(e, |x| i + x)
}

#[inline]
fn find_byte2(h: &[u8], i: usize, e: usize, a: u8, b: u8) -> usize {
    if i >= e {
        return e;
    }
    memchr::memchr2(a, b, &h[i..e]).map_or(e, |x| i + x)
}

#[inline]
fn find_byte3(h: &[u8], i: usize, e: usize, a: u8, b: u8, c: u8) -> usize {
    if i >= e {
        return e;
    }
    memchr::memchr3(a, b, c, &h[i..e]).map_or(e, |x| i + x)
}

/// Case-insensitive ASCII substring search for a lowercase `needle` inside `h`.
fn has_ci(h: &[u8], needle: &[u8]) -> bool {
    let n = needle.len();
    if n == 0 || h.len() < n {
        return n == 0;
    }
    let first = needle[0];
    for i in 0..=h.len() - n {
        if (h[i] | 32) == first && h[i..i + n].eq_ignore_ascii_case(needle) {
            return true;
        }
    }
    false
}

/// Where `w` is first in `h[i..e]`, or `e`.
fn find(h: &[u8], i: usize, e: usize, w: &str) -> usize {
    if i >= e {
        return e;
    }
    memchr::memmem::find(&h[i..e], w.as_bytes()).map_or(e, |x| i + x)
}

fn has(h: &[u8], v: Span, w: &str) -> bool {
    find(h, v.s, v.e, w) < v.e
}

const fn lower_word(w: u64) -> u64 {
    let b = w.to_le_bytes();
    let mut out = [0u8; 8];
    let mut i = 0;
    while i < 8 {
        out[i] = b[i].to_ascii_lowercase();
        i += 1;
    }
    u64::from_le_bytes(out)
}

const fn word_at(h: &[u8], s: usize, n: usize) -> u64 {
    let mut w = 0u64;
    let mut i = 0;
    while i < n {
        w |= (h[s + i] as u64) << (8 * i);
        i += 1;
    }
    w
}

/// A name as one integer: up to 8 bytes packed lowercase, longer ones hashed with the top bit set.
const fn key(h: &[u8], s: usize, e: usize) -> u64 {
    if e - s <= 8 {
        return lower_word(word_at(h, s, e - s));
    }
    let mut hash = (e - s) as u64;
    let mut i = s;
    while i < e {
        let n = if e - i < 8 { e - i } else { 8 };
        hash = (hash ^ lower_word(word_at(h, i, n))).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        hash ^= hash >> 29;
        i += n;
    }
    hash | 0x8000_0000_0000_0000
}

const fn k(name: &str) -> u64 {
    key(name.as_bytes(), 0, name.len())
}

fn key_of(h: &[u8]) -> u64 {
    key(h, 0, h.len())
}

keys! {
    K_A = "a", K_ADDRESS = "address", K_ALT = "alt", K_ANNOTATION = "annotation-xml", K_ARTICLE = "article", K_ASIDE = "aside",
    K_B = "b", K_BASE = "base", K_BLOCKQUOTE = "blockquote", K_BODY = "body", K_BR = "br", K_BUTTON = "button",
    K_CAPTION = "caption", K_CLASS = "class", K_CODE = "code", K_COL = "col", K_COLGROUP = "colgroup",
    K_DD = "dd", K_DEL = "del", K_DESC = "desc", K_DETAILS = "details", K_DIV = "div", K_DT = "dt",
    K_EM = "em", K_FOOTER = "footer", K_FOREIGN = "foreignobject", K_FORM = "form", K_FRAME = "frame",
    K_H1 = "h1", K_H2 = "h2", K_HEAD = "head", K_HEADER = "header", K_HR = "hr", K_HREF = "href", K_HTML = "html",
    K_I = "i", K_ID = "id", K_IMG = "img", K_INPUT = "input", K_KBD = "kbd", K_LI = "li", K_LINK = "link",
    K_MAIN = "main", K_MATH = "math", K_META = "meta", K_NAME = "name", K_NAV = "nav", K_NOSCRIPT = "noscript",
    K_OL = "ol", K_OPTGROUP = "optgroup", K_OPTION = "option", K_P = "p", K_PRE = "pre", K_Q = "q",
    K_RP = "rp", K_RT = "rt", K_S = "s", K_SAMP = "samp", K_SCRIPT = "script", K_SECTION = "section", K_SELECT = "select",
    K_SPAN = "span", K_SRC = "src", K_STRIKE = "strike", K_STRONG = "strong", K_STYLE = "style", K_SUB = "sub", K_SUP = "sup", K_SVG = "svg",
    K_TABLE = "table", K_TEMPLATE = "template", K_TEXT = "text", K_TEXTAREA = "textarea", K_TH = "th",
    K_TITLE = "title", K_TR = "tr", K_TT = "tt",
}

// ---- Character references ----

/// The longest name of a character reference.
const ENTITY_MAX: usize = 31;

fn named_entity(name: &[u8]) -> Option<&'static str> {
    let t = &html_escape::NAMED_ENTITIES;
    t.binary_search_by(|(n, _)| (*n).cmp(name)).ok().map(|i| t[i].1)
}

/// Appends what the named reference `&name;` stands for; false when there is no such name. Spaces
/// come out plain, as in Local, and invisible joiners and soft hyphens not at all.
fn push_named(out: &mut Vec<u8>, name: &[u8]) -> bool {
    let Some(text) = named_entity(name) else { return false };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some('\u{a0}' | '\u{2000}'..='\u{200a}'), None) => out.push(b' '),
        (Some('\u{ad}' | '\u{200b}'..='\u{200d}'), None) => {}
        _ => out.extend_from_slice(text.as_bytes()),
    }
    true
}

/// The names that count without their semicolon, as in `&copy 2026`: those of HTML 2 and 3.2.
const BARE: &[&str] = &[
    "aacute", "acirc", "acute", "aelig", "agrave", "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy", "curren", "deg", "divide",
    "eacute", "ecirc", "egrave", "eth", "euml", "frac12", "frac14", "frac34", "gt", "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt",
    "macr", "micro", "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf", "ordm", "oslash", "otilde", "ouml", "para", "plusmn", "pound",
    "quot", "raquo", "reg", "sect", "shy", "sup1", "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc", "ugrave", "uml", "uuml", "yacute", "yen",
    "yuml",
];

/// Appends what `&name` stands for when no semicolon follows; false when that is no reference.
fn push_bare(out: &mut Vec<u8>, name: &[u8]) -> bool {
    if name.len() < 2 || name.len() > 6 || !BARE.iter().any(|b| b.as_bytes().eq_ignore_ascii_case(name)) {
        return false;
    }
    // "Not" and "Gt" are names of other signs, which need the semicolon.
    named_entity(name).is_some_and(|t| t.len() <= 2) && push_named(out, name)
}

/// What the numbers 128 to 159 stand for: the signs of windows-1252, as in browsers.
const C1: [u32; 32] = [
    0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039, 0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d,
    0x2022, 0x2013, 0x2014, 0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
];

fn push_char(out: &mut Vec<u8>, c: char) {
    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

/// Appends the character of the reference `&#...` whose number starts at `i`, and gives the end of
/// it; `i` itself when there is no number or it is out of range.
fn push_numbered(out: &mut Vec<u8>, h: &[u8], i: usize, e: usize) -> usize {
    let hex = i < e && h[i] | 32 == b'x';
    let from = if hex { i + 1 } else { i };
    let mut j = from;
    let mut v = 0u32;
    while j < e {
        let Some(d) = (h[j] as char).to_digit(if hex { 16 } else { 10 }) else { break };
        v = (v * (if hex { 16 } else { 10 }) + d).min(0x11_0000);
        j += 1;
    }
    if j == from || v == 0 || v > 0x10_ffff {
        return i;
    }
    if (128..160).contains(&v) {
        v = C1[v as usize - 128];
    }
    match v {
        0xa0 | 0x2000..=0x200a => out.push(b' '),
        0xad | 0x200b..=0x200d => {}
        _ => push_char(out, char::from_u32(v).unwrap_or('\u{fffd}')),
    }
    if j < e && h[j] == b';' { j + 1 } else { j }
}

/// Appends `h[s..e]` with character references decoded; unknown ones pass through.
fn push_decoded(out: &mut Vec<u8>, h: &[u8], s: usize, e: usize) {
    let (mut i, mut run) = (s, s);
    loop {
        i = find_byte(h, i, e, b'&');
        if i >= e {
            break;
        }
        out.extend_from_slice(&h[run..i]);
        run = i;
        if i + 1 < e && h[i + 1] == b'#' {
            let after = push_numbered(out, h, i + 2, e);
            if after > i + 2 {
                i = after;
                run = after;
            } else {
                i += 2;
            }
            continue;
        }
        let mut j = i + 1;
        while j < e && j <= i + ENTITY_MAX && h[j].is_ascii_alphanumeric() {
            j += 1;
        }
        let name = &h[i + 1..j];
        let ends = j < e && h[j] == b';';
        // In an address, "&copy=1" and "&reg_id=1" are parameters.
        let known = !name.is_empty() && if ends { push_named(out, name) } else { (j >= e || (h[j] != b'=' && h[j] != b'_')) && push_bare(out, name) };
        if known {
            i = if ends { j + 1 } else { j };
            run = i;
        } else {
            i += 1;
        }
    }
    if run < e {
        out.extend_from_slice(&h[run..e]);
    }
}

fn text_of(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `s` with character references decoded.
pub fn decode_entities(s: &str) -> String {
    let mut b = Vec::with_capacity(s.len());
    push_decoded(&mut b, s.as_bytes(), 0, s.len());
    text_of(b)
}

/// The value of an attribute, its character references decoded.
fn value(h: &[u8], v: Span) -> String {
    let mut b = Vec::with_capacity(v.e - v.s);
    push_decoded(&mut b, h, v.s, v.e);
    text_of(b)
}

/// At most `max` characters of `t`, its whitespace collapsed.
fn one_spaced(t: &[u8], max: usize) -> String {
    let mut out = Vec::new();
    let mut chars = 0usize;
    let mut gap = false;
    for &b in t {
        if is_ws(b) {
            gap = chars > 0;
            continue;
        }
        // Only whole characters: one ends where the next begins.
        if b & 0xc0 != 0x80 {
            if chars + usize::from(gap) >= max {
                break;
            }
            if gap {
                out.push(b' ');
                chars += 1;
                gap = false;
            }
            chars += 1;
        }
        out.push(b);
    }
    text_of(out)
}

// ---- Converting ----

/// What to make of a page.
pub struct Conversion {
    pub main_only: bool,
    pub links: LinkUse,
    /// Whether links to a place on the same page are kept in the Markdown. Without, their text is.
    pub same_page_links: bool,
    /// Whether the cleaned HTML is wanted too.
    pub html: bool,
    /// The only elements to take, and those to leave out in any case.
    pub include: Vec<Selectors>,
    pub exclude: Vec<Selectors>,
}

impl Default for Conversion {
    fn default() -> Self {
        Conversion { main_only: true, links: LinkUse::None, same_page_links: true, html: false, include: vec![], exclude: vec![] }
    }
}

/// Text shorter than this may be all there is of a page whose content is in noscript elements.
const THIN: usize = 400;
/// What such elements hold beyond a line that asks for JavaScript.
const CONTENT: usize = 80;

fn has_text(md: &[u8]) -> bool {
    !md.trim_ascii().is_empty()
}

/// Whether a short text is only there to ask for JavaScript.
fn asks_for_scripts(md: &[u8]) -> bool {
    md.len() < 1000 && String::from_utf8_lossy(md).to_lowercase().contains("javascript")
}

/// Converts an HTML document to Markdown, resolving links against `base`, and reads its metadata.
/// `links` also collects every link on the page, furniture included.
pub fn convert(html: &str, base: &str, how: &Conversion) -> Page {
    let h = html.as_bytes();
    let mut t = read_page(h, false);
    let mut site = page_site(h, &t, base);
    site.same_page = how.same_page_links;
    let mut picks = picks_of(h, &t, how);
    let mut w = write_main(h, &t, &site, how.main_only, &picks);
    let title = title_of(h, &t);
    let own = site_of(base);
    let (metadata, description) = head::read_head(h, &t, &title, if t.base == 0 { &site } else { &own });
    let mut from_noscript = false;
    // Forums and the like put the whole page there for visitors without JavaScript.
    if w.out.len() < THIN && t.noscript > CONTENT {
        let plain = read_page(h, true);
        let from_plain = picks_of(h, &plain, how);
        let again = write_main(h, &plain, &site, how.main_only, &from_plain);
        if again.out.len() > w.out.len() * 2 + CONTENT && !asks_for_scripts(&again.out) {
            from_noscript = again.out.len() >= THIN;
            w = again;
            t = plain;
            picks = from_plain;
        }
    }
    let mut main_only = how.main_only;
    if main_only && how.include.is_empty() && !has_text(&w.out) {
        w = write_main(h, &t, &site, false, &picks);
        main_only = false;
    }
    let mut page = Page {
        title,
        description,
        metadata,
        links: links_of(h, &t, &site, how.links),
        cut: t.cut || w.cut,
        plain: from_noscript,
        whole: how.main_only && !main_only,
        ..Page::default()
    };
    if how.html {
        let place = Place { main_only, class_rules: w.place.class_rules, in_main: 0, peek: h.len() + 100_000 };
        let (clean, cut) = clean::write_html(h, &t, &site, place, &picks);
        page.html = clean;
        page.cut |= cut;
    }
    let mut md = w.out;
    if main_only && picks.include.is_empty() {
        let mut here = Vec::new();
        push_dest(&mut here, &site.base.as_bytes()[..site.page]);
        here.push(b'#');
        md = edges::strip_edges(md, &here);
    }
    page.markdown = text_of(md);
    page
}

/// Writes a page. Local's rule for one whose class names mislead: when the class and id rules
/// dropped most of a long page's text, it is written again without them.
fn write_main(h: &[u8], t: &Tree, site: &Site, main_only: bool, picks: &Picks) -> Writer {
    let place = Place { main_only, class_rules: true, in_main: 0, peek: h.len() + 100_000 };
    let w = write_page(h, t, site, place, picks);
    let kept = w.out.len();
    if !picks.include.is_empty() || w.dropped.saturating_add(kept) < 2000 || (kept as u64) * 100 >= (w.dropped as u64 + kept as u64) * 35 {
        return w;
    }
    let again = write_page(h, t, site, Place { class_rules: false, ..place }, picks);
    if again.out.len() > kept { again } else { w }
}

fn title_of(h: &[u8], t: &Tree) -> String {
    if t.title == 0 || t.nodes[t.title].end() == t.title + 1 {
        return String::new();
    }
    let x = &t.nodes[t.title + 1];
    one_spaced(value(h, Span { s: x.at(), e: x.after(), on: true }).as_bytes(), usize::MAX)
}

pub fn to_markdown(html: &str, base: &str, main_only: bool) -> Page {
    convert(html, base, &Conversion { main_only, links: LinkUse::Follow, ..Conversion::default() })
}

/// Bytes that what is written of a page may have: far more than any real page needs, but a page
/// can ask for a long address to be written many times.
fn room_for(h: &[u8]) -> usize {
    h.len() * 8 + 1_048_576
}
