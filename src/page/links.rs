//! Addresses on a page: joining them to its own, and writing them where Markdown wants one.

use super::rules::Place;
use super::tree::*;
use super::*;
use percent_encoding::percent_decode;
use url::Url;

/// What the links of a page are joined to.
#[derive(Clone)]
pub(super) struct Site {
    pub base: String,
    url: Option<Url>,
    origin: String,
    /// The address up to its last slash.
    dir: String,
    /// How long the address is without its fragment.
    pub page: usize,
    /// Whether links to a place on the page are kept.
    pub same_page: bool,
}

impl Site {
    /// Whether the path starts right behind the origin. It does not when there is a login in the address.
    fn has_root(&self) -> bool {
        self.dir.strip_prefix(&self.origin).is_some_and(|path| path.starts_with('/'))
    }
}

/// Whether every byte of `v[from..]` survives URL serialisation unchanged and no segment starts
/// with a dot (or an escaped one), so the URL can be joined by copying.
fn is_plain_url(v: &[u8], from: usize) -> bool {
    let v = &v[from..];
    // Letters, and what is from # to ; but for the apostrophe.
    let odd = |b: u8| {
        let fine = ((b | 32).wrapping_sub(b'a') < 26)
            | ((b.wrapping_sub(b'#') < 25) & (b != b'\''))
            | (b == b'!')
            | (b == b'=')
            | (b == b'?')
            | (b == b'@')
            | (b == b'_')
            | (b == b'~');
        !fine
    };
    if any_byte(v, odd) {
        return false;
    }
    let mut i = 0;
    while let Some(n) = memchr::memchr(b'/', &v[i..]) {
        i += n + 1;
        if matches!(v[i..], [b'.', ..] | [b'%', b'2', ..]) {
            return false;
        }
    }
    true
}

/// `dir` and what is left of `v` when the `../` at its start are followed, as `/a/` and `c` for
/// `/a/b/` and `../c`. No way leads out of the root, which is at `root`.
fn climb<'a, 'b>(mut dir: &'a [u8], root: usize, mut v: &'b [u8]) -> (&'a [u8], &'b [u8]) {
    while let Some(rest) = v.strip_prefix(b"../") {
        v = rest;
        if dir.len() > root + 1 {
            let to = memchr::memrchr(b'/', &dir[..dir.len() - 1]).map_or(root, |i| i);
            dir = &dir[..=to];
        }
    }
    (dir, v)
}

/// The end of a plain lowercase ASCII host starting at `from`, or 0 when it needs the URL parser.
fn plain_host_end(v: &[u8], from: usize) -> usize {
    let (mut i, mut label) = (from, from);
    while i < v.len() && v[i] != b'/' {
        let b = v[i];
        if b == b'.' {
            if i == label {
                return 0;
            }
            label = i + 1;
        } else if !(b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') || (i == label && b == b'x' && v.get(i + 1) == Some(&b'n')) {
            return 0;
        }
        i += 1;
    }
    if i == from || i == label || !v[label].is_ascii_lowercase() { 0 } else { i }
}

fn push_both(out: &mut Vec<u8>, a: &[u8], b: &[u8]) {
    out.reserve(a.len() + b.len());
    out.extend_from_slice(a);
    out.extend_from_slice(b);
}

/// Resolves `raw` against `base` as browsers do.
fn resolve(site: &Site, raw: &[u8]) -> Option<Url> {
    let t = String::from_utf8_lossy(raw);
    match &site.url {
        Some(base) => base.join(&t).ok(),
        None => Url::parse(&t).ok(),
    }
}

/// Appends `raw` resolved against the page; false (and nothing appended) unless it comes out as
/// http or https, or as mailto or tel when `contact`. The common shapes are joined by copying,
/// everything else goes through the URL parser, and only its answer says what the scheme is:
/// `JavaScript:` and `java\tscript:` are both javascript.
pub(super) fn push_abs(out: &mut Vec<u8>, c: &Site, raw: &[u8], contact: bool) -> bool {
    let v = raw.trim_ascii();
    // A shortcut, not the check: inline images are too long to parse for nothing.
    if v.is_empty() || v.starts_with(b"javascript:") || v.starts_with(b"data:") {
        return false;
    }
    if !c.origin.is_empty() {
        if v[0] == b'/' {
            if v.get(1) != Some(&b'/') && is_plain_url(v, 0) {
                push_both(out, c.origin.as_bytes(), v);
                return true;
            }
        } else if v[0] == b'#' {
            if is_plain_url(v, 0) {
                push_both(out, &c.base.as_bytes()[..c.page], v);
                return true;
            }
        } else if v.starts_with(b"https://") || v.starts_with(b"http://") {
            let he = plain_host_end(v, if v[4] == b's' { 8 } else { 7 });
            if he > 0 && is_plain_url(v, he) {
                out.extend_from_slice(v);
                if he == v.len() {
                    out.push(b'/');
                }
                return true;
            }
        } else if (is_alpha(v[0]) || (v.starts_with(b"../") && c.has_root())) && !c.dir.is_empty() {
            let (dir, v) = climb(c.dir.as_bytes(), c.origin.len(), v);
            if v.first().is_some_and(|&b| is_alpha(b)) && is_plain_url(v, 0) && !v.contains(&b':') {
                push_both(out, dir, v);
                return true;
            }
        }
    }
    let Some(u) = resolve(c, v) else { return false };
    let ok = matches!(u.scheme(), "http" | "https") || (contact && matches!(u.scheme(), "mailto" | "tel"));
    if ok {
        out.extend_from_slice(u.as_str().as_bytes());
    }
    ok
}

pub(super) fn push_abs_attr(out: &mut Vec<u8>, c: &Site, h: &[u8], v: Span, contact: bool) -> bool {
    if !v.on {
        return false;
    }
    if !v.of(h).contains(&b'&') {
        return push_abs(out, c, v.of(h), contact);
    }
    let mut t = Vec::new();
    push_decoded(&mut t, h, v.s, v.e);
    push_abs(out, c, &t, contact)
}

/// `href` as a whole address, or "".
pub(super) fn whole(page: &Site, href: &str) -> String {
    let mut out = Vec::new();
    if push_abs(&mut out, page, href.as_bytes(), true) {
        return text_of(out);
    }
    match resolve(page, href.as_bytes()) {
        Some(u) if !matches!(u.scheme(), "javascript" | "data") => u.into(),
        _ => String::new(),
    }
}

/// Appends a URL where markdown expects one, with whatever could end it early percent-encoded:
/// parentheses, as in Local, and the backslashes, backticks, pipes, spaces and angle brackets that
/// the URL parser leaves in some part of some URL.
pub(super) fn push_dest(out: &mut Vec<u8>, u: &[u8]) {
    let ends = |b: u8| (b == b'(') | (b == b')') | (b == b'\\') | (b == b'`') | (b == b'|') | (b == b' ') | (b == b'<') | (b == b'>');
    if !any_byte(u, ends) {
        return out.extend_from_slice(u);
    }
    for &b in u {
        if matches!(b, b'(' | b')' | b'\\' | b'`' | b'|' | b' ' | b'<' | b'>') {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.extend_from_slice(&[b'%', HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]]);
        } else {
            out.push(b);
        }
    }
}

/// Doubles a backslash left over at the end, which would escape the bracket written next. A run too
/// long to count for every link on the page is cut off with a space.
pub(super) fn settle(out: &mut Vec<u8>) {
    let run = out.iter().rev().take(64).take_while(|&&b| b == b'\\').count();
    if run == 64 {
        out.push(b' ');
    } else if run % 2 == 1 {
        out.push(b'\\');
    }
}

/// The site of a page at `u`.
pub(super) fn site_of(u: &str) -> Site {
    let url = Url::parse(u).ok();
    let web = u.starts_with("https://") || u.starts_with("http://");
    let Some(p) = url.as_ref().filter(|_| web) else {
        return Site { base: u.to_owned(), url, origin: String::new(), dir: String::new(), page: u.find('#').unwrap_or(u.len()), same_page: true };
    };
    let base = p.as_str().to_owned();
    let b = base.as_bytes();
    let mut i = find_byte2(b, 0, b.len(), b'?', b'#');
    while i > 0 && b[i - 1] != b'/' {
        i -= 1;
    }
    Site {
        origin: p.origin().ascii_serialization(),
        dir: if i > 8 { base[..i].to_owned() } else { String::new() },
        page: base.find('#').unwrap_or(base.len()),
        base,
        url,
        same_page: true,
    }
}

/// The fragment of the address `href` when that is a place on the page.
pub(super) fn place_on_page<'a>(c: &Site, href: &'a [u8]) -> Option<&'a [u8]> {
    href.strip_prefix(&c.base.as_bytes()[..c.page])?.strip_prefix(b"#")
}

/// Whether the place `name` is the heading `i` itself: it is in there, or nothing with text stands
/// between the two, as with a section and the heading that opens it.
pub(super) fn is_own_heading(c: &mut Place, h: &[u8], t: &Tree, i: usize, name: &[u8]) -> bool {
    let want = percent_decode(name).decode_utf8_lossy();
    for x in &t.nodes[i..t.nodes[i].end()] {
        if c.peek == 0 {
            break;
        }
        if is_named(c, h, x, &want) {
            return true;
        }
    }
    let mut j = i;
    while j > 1 && c.peek > 0 {
        j -= 1;
        let x = &t.nodes[j];
        if x.tag == 0 && !t.nodes[x.parent()].is(W_SKIP) && !x.trimmed(h).is_empty() {
            return false;
        }
        if is_named(c, h, x, &want) {
            return true;
        }
    }
    false
}

/// Whether links lead to the element `x` by `name`. Takes what it reads from what `c` may look through.
fn is_named(c: &mut Place, h: &[u8], x: &Node, name: &str) -> bool {
    c.peek -= c.peek.min(x.after() - x.at() + 1);
    if x.tag == 0 {
        return false;
    }
    let id = node_attr(h, x, K_ID);
    if id.on && value(h, id) == name {
        return true;
    }
    if x.tag != K_A {
        return false;
    }
    let old = node_attr(h, x, K_NAME);
    old.on && value(h, old) == name
}

/// The links of a page in their order, wherever they are on it.
pub(super) fn links_of(h: &[u8], t: &Tree, site: &Site, links: LinkUse) -> Vec<String> {
    let mut out = Vec::new();
    if links == LinkUse::None {
        return out;
    }
    let mut room = room_for(h);
    let listed = links == LinkUse::List;
    for x in &t.nodes {
        if (x.tag != K_A && x.tag != K_FRAME) || x.is(W_FOREIGN) {
            continue;
        }
        let href = node_attr(h, x, if x.tag == K_A { K_HREF } else { K_SRC });
        if listed && href.of(h).trim_ascii_start().first() == Some(&b'#') {
            continue;
        }
        let mut u = Vec::new();
        if !push_abs_attr(&mut u, site, h, href, listed) {
            continue;
        }
        if u.len() > room {
            break;
        }
        room -= u.len();
        out.push(text_of(u));
    }
    out
}

/// `list` without what came before in it.
pub fn each_once(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(list.len());
    list.into_iter().filter(|x| seen.insert(x.clone())).collect()
}

/// What the links of a page are joined to: its first `<base>` with an address, or its own. One that
/// is no use changes nothing, and a later one is not looked at, as in a browser.
pub(super) fn page_site(h: &[u8], t: &Tree, base: &str) -> Site {
    let site = site_of(base);
    if t.base == 0 {
        return site;
    }
    let mut u = Vec::new();
    if push_abs_attr(&mut u, &site, h, node_attr(h, &t.nodes[t.base], K_HREF), false) { site_of(&text_of(u)) } else { site }
}

keys! { K_SRCSET = "srcset", K_DATA_SRCSET = "data-srcset", K_DATA_SRC = "data-src", K_LAZY_SRC = "data-lazy-src", K_ORIGINAL = "data-original" }

/// The address of an image as it is written on the page, and its alt text. Like Local, the largest
/// image on offer counts, then the one that a script would load later.
pub(super) fn image_source(h: &[u8], x: &Node) -> (Vec<u8>, Span) {
    let none = Span::default();
    let (mut src, mut alt, mut later, mut set, mut later_set) = (none, none, none, none, none);
    let to = x.after() - 1;
    let mut i = x.attrs();
    while let Some((n, v)) = next_attr(h, &mut i, to) {
        let slot = match key(h, n.s, n.e) {
            K_SRC => &mut src,
            K_ALT => &mut alt,
            K_SRCSET => &mut set,
            K_DATA_SRCSET => &mut later_set,
            K_DATA_SRC | K_LAZY_SRC | K_ORIGINAL => &mut later,
            _ => continue,
        };
        if !slot.on {
            *slot = v;
        }
    }
    let mut own = Vec::new();
    push_decoded(&mut own, h, src.s, src.e);
    for s in [set, later_set] {
        if s.e == s.s {
            continue;
        }
        let mut list = Vec::new();
        push_decoded(&mut list, h, s.s, s.e);
        let best = largest(&list, &own);
        if !best.is_empty() {
            return (best.to_vec(), alt);
        }
    }
    if later.of(h).trim_ascii().is_empty() {
        return (own, alt);
    }
    let mut out = Vec::new();
    push_decoded(&mut out, h, later.s, later.e);
    (out, alt)
}

/// The largest image in a srcset, or `src` when the sizes are densities and none is above it.
fn largest<'a>(set: &'a [u8], src: &'a [u8]) -> &'a [u8] {
    let mut best = &set[..0];
    let mut most = 0.0;
    let mut widths = false;
    let mut i = 0;
    while i < set.len() {
        while i < set.len() && (is_ws(set[i]) || set[i] == b',') {
            i += 1;
        }
        let s = i;
        while i < set.len() && !is_ws(set[i]) {
            i += 1;
        }
        let mut e = i;
        while e > s && set[e - 1] == b',' {
            e -= 1;
        }
        let mut size = 1.0;
        if e == i {
            let to = find_byte(set, i, set.len(), b',');
            let d = set[i..to].trim_ascii();
            i = to;
            match d {
                [n @ .., unit @ (b'w' | b'x')] if !n.is_empty() => {
                    widths |= *unit == b'w';
                    size = std::str::from_utf8(n).ok().and_then(|n| n.parse::<f64>().ok()).unwrap_or(0.0);
                }
                [] => {}
                _ => continue,
            }
        }
        if e > s && size > most {
            best = &set[s..e];
            most = size;
        }
    }
    if !widths && most <= 1.0 && !src.trim_ascii().is_empty() { src } else { best }
}
