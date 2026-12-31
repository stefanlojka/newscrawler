//! The `html` format: the page's own HTML without what is not content, the addresses of links and
//! images made whole. What to leave out is decided by the same rules as for Markdown.
//! Note: this produces cleaned content HTML, not XSS-sanitized HTML (original attributes such as
//! event handlers or `javascript:` links are preserved verbatim; sanitize before rendering in a DOM).

use super::links::*;
use super::rules::*;
use super::select::Picks;
use super::tree::*;
use super::*;

struct Cleaner<'a> {
    h: &'a [u8],
    t: &'a Tree,
    site: &'a Site,
    out: Vec<u8>,
    place: Place,
    /// Elements whose end tags have not been written: the node, where it ends, and whether it raised `in_main`.
    open: Vec<(usize, usize, bool)>,
    /// End indices of unchosen `<main>`/`<article>`/`[role=main]` ancestors under `includeTags`.
    main_ends: Vec<usize>,
    /// How many pre and a elements are open.
    pres: usize,
    links: usize,
    heading: usize,
}

/// Pushes ` name="..."` with the value as the page wrote it.
fn push_attr(out: &mut Vec<u8>, name: &[u8], v: &[u8]) {
    out.push(b' ');
    out.extend_from_slice(name);
    out.extend_from_slice(b"=\"");
    for &b in v {
        if b == b'"' { out.extend_from_slice(b"&quot;") } else { out.push(b) }
    }
    out.push(b'"');
}

/// Pushes an address that is not from the page's own text: its ampersands need escaping.
fn push_address(out: &mut Vec<u8>, name: &str, u: &[u8]) {
    let mut v = Vec::with_capacity(u.len() + 16);
    for &b in u {
        if b == b'&' { v.extend_from_slice(b"&amp;") } else { v.push(b) }
    }
    push_attr(out, name.as_bytes(), &v);
}

impl Cleaner<'_> {
    /// Pushes the name of an element: from its start tag, or from its key when a browser put it there.
    fn push_tag(&mut self, x: &Node) {
        if x.attrs() > x.at() + 1 {
            self.out.extend(self.h[x.at() + 1..x.attrs()].iter().map(u8::to_ascii_lowercase));
        } else {
            self.out.extend(x.tag.to_le_bytes().iter().take_while(|&&b| b != 0));
        }
    }

    /// A link or an image, with its address made whole. One that leads nowhere on the web stays as it is.
    fn push_addressed(&mut self, x: &Node, name: &str) {
        let h = self.h;
        let want = k(name);
        let mut u = Vec::new();
        let found = if x.tag == K_IMG {
            push_abs(&mut u, self.site, &image_source(h, x).0, false)
        } else {
            push_abs_attr(&mut u, self.site, h, node_attr(h, x, want), true)
        };
        let mut done = false;
        let mut i = x.attrs();
        while let Some((n, v)) = next_attr(h, &mut i, x.after() - 1) {
            if found && key(h, n.s, n.e) == want {
                if !done {
                    push_address(&mut self.out, name, &u);
                }
                done = true;
            } else {
                push_attr(&mut self.out, n.of(h), v.of(h));
            }
        }
        if found && !done {
            push_address(&mut self.out, name, &u);
        }
    }

    /// Whether an svg is a drawing with words in it and not an icon.
    fn is_diagram(&mut self, i: usize, at: &Attrs) -> bool {
        if self.links > 0 || (at.aria_hidden.on && at.aria_hidden.of(self.h) == b"true") {
            return false;
        }
        for x in &self.t.nodes[i + 1..self.t.nodes[i].end()] {
            if self.place.peek == 0 {
                break;
            }
            if x.tag == K_TEXT {
                return true;
            }
            self.place.peek -= 1;
        }
        false
    }

    /// Whether an element is left out though nobody asked for that.
    fn is_left_out(&mut self, i: usize, x: &Node) -> bool {
        if !self.place.main_only || self.pres > 0 || x.is(W_FOREIGN) {
            return false;
        }
        if matches!(x.tag, K_SELECT | K_INPUT | K_TEXTAREA) {
            return true;
        }
        let (h, t) = (self.h, self.t);
        let at = parse_attrs(h, x);
        if x.tag == K_SVG && !self.is_diagram(i, &at) {
            return true;
        }
        if is_hidden(h, t, i, &at) || is_chrome(&self.place, h, t, i, &at) || is_furniture(&self.place, h, t, i, &at) {
            return true;
        }
        x.tag == K_BUTTON && !button_reads(&mut self.place, h, t, i, self.heading)
    }

    /// Writes the end tags of what ends before node `i`.
    fn close_tags(&mut self, i: usize) {
        while let Some(&end) = self.main_ends.last() {
            if end > i {
                break;
            }
            self.main_ends.pop();
            self.place.in_main -= 1;
        }
        while let Some(&(node, end, is_main)) = self.open.last() {
            if end > i {
                return;
            }
            self.open.pop();
            let x = &self.t.nodes[node];
            self.out.extend_from_slice(b"</");
            self.push_tag(x);
            self.out.push(b'>');
            match x.tag {
                K_PRE => self.pres -= 1,
                K_A => self.links -= 1,
                _ => {}
            }
            if is_main {
                self.place.in_main -= 1;
            }
            if self.heading == node {
                self.heading = 0;
            }
        }
    }

    fn open_tag(&mut self, x: &Node, i: usize) {
        self.out.push(b'<');
        self.push_tag(x);
        let (from, to) = (x.attrs(), x.after());
        if x.has_attrs() {
            match x.tag {
                K_A => self.push_addressed(x, "href"),
                K_IMG => self.push_addressed(x, "src"),
                _ => self.out.extend_from_slice(self.h[from..to - 1].trim_ascii_end()),
            }
        }
        self.out.push(b'>');
        let drawn = x.is(W_FOREIGN) || x.tag == K_SVG || x.tag == K_MATH;
        if x.is(W_VOID) || (x.has_attrs() && self.h[to - 2] == b'/' && x.end() == i + 1 && drawn) {
            return;
        }
        let is_main = matches!(x.tag, K_MAIN | K_ARTICLE) || (x.has_attrs() && node_attr(self.h, x, K_ROLE).of(self.h) == b"main");
        match x.tag {
            K_PRE => self.pres += 1,
            K_A => self.links += 1,
            _ => {}
        }
        if is_main {
            self.place.in_main += 1;
        }
        if x.is(W_HEADING) && self.heading == 0 {
            self.heading = i;
        }
        // Bold and links may end before a block that started inside them.
        let mut j = self.open.len();
        while j > 0 && self.open[j - 1].1 < x.end() {
            j -= 1;
        }
        self.open.insert(j, (i, x.end(), is_main));
    }
}

/// Writes a page as HTML, and says whether it was too large to be written whole.
pub(super) fn write_html(h: &[u8], t: &Tree, site: &Site, place: Place, picks: &Picks) -> (String, bool) {
    let out = Vec::with_capacity((h.len() / 4 + 1024).min(1 << 20));
    let mut c = Cleaner { h, t, site, out, place, open: vec![], main_ends: vec![], pres: 0, links: 0, heading: 0 };
    let room = room_for(h);
    let n = t.nodes.len();
    let (mut i, mut inside) = (1, 0);
    let mut cut = false;
    while i < n {
        c.close_tags(i);
        if c.out.len() > room {
            cut = true;
            break;
        }
        let x = &t.nodes[i];
        let next = x.end();
        if picks.is_out(i) {
            i = next;
            continue;
        }
        let chosen = picks.is_chosen(i);
        if !picks.include.is_empty() && i >= inside {
            if !chosen {
                if x.tag == K_TEMPLATE || x.tag == K_HEAD || x.is(W_RAW) {
                    i = next;
                    continue;
                }
                if matches!(x.tag, K_MAIN | K_ARTICLE) || (x.has_attrs() && node_attr(h, x, K_ROLE).of(h) == b"main") {
                    c.place.in_main += 1;
                    let mut j = c.main_ends.len();
                    while j > 0 && c.main_ends[j - 1] < next {
                        j -= 1;
                    }
                    c.main_ends.insert(j, next);
                }
                i += 1;
                continue;
            }
            inside = next;
            if !c.out.is_empty() {
                c.out.push(b'\n');
            }
        }
        if x.tag == 0 {
            c.out.extend_from_slice(x.text(h));
            i += 1;
        } else if x.tag == K_NOSCRIPT && x.what == 0 {
            i += 1;
        } else if x.tag == K_SCRIPT || x.tag == K_STYLE || (x.is(W_IN_HEAD) && x.tag != K_HTML && x.tag != K_BODY) || (!chosen && c.is_left_out(i, x)) {
            i = next;
        } else {
            c.open_tag(x, i);
            i += 1;
        }
    }
    c.close_tags(n);
    (text_of(c.out), cut)
}
