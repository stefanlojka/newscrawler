//! A page as a flat list of its elements and texts, in document order. An element whose end tag is
//! missing ends where a browser would end it. Nothing recurses, and the work is linear in the page.

use super::*;

/// An element or, with `tag` 0, the text `at..after`. Node 0 stands for the document.
#[derive(Clone, Copy, Default)]
pub(super) struct Node {
    pub tag: u64,
    /// Where its start tag is, where the attributes in that tag start and where its content starts.
    pub at: u32,
    pub attrs: u32,
    pub after: u32,
    /// The first node after it that is not inside it.
    pub end: u32,
    pub parent: u32,
    pub what: u32,
}

impl Node {
    #[inline]
    pub fn at(&self) -> usize {
        self.at as usize
    }
    #[inline]
    pub fn attrs(&self) -> usize {
        self.attrs as usize
    }
    #[inline]
    pub fn after(&self) -> usize {
        self.after as usize
    }
    #[inline]
    pub fn end(&self) -> usize {
        self.end as usize
    }
    #[inline]
    pub fn parent(&self) -> usize {
        self.parent as usize
    }
    #[inline]
    pub fn is(&self, what: u32) -> bool {
        self.what & what != 0
    }
    /// Whether its start tag has room for an attribute.
    pub fn has_attrs(&self) -> bool {
        self.after > self.attrs + 1
    }
    /// The text of a text node.
    #[inline]
    pub fn text<'a>(&self, h: &'a [u8]) -> &'a [u8] {
        &h[self.at()..self.after()]
    }
    /// The text of a text node without the blanks around it.
    #[inline]
    pub fn trimmed<'a>(&self, h: &'a [u8]) -> &'a [u8] {
        self.text(h).trim_ascii()
    }
}

#[derive(Default)]
pub(super) struct Tree {
    pub nodes: Vec<Node>,
    /// The tags that metadata is read from.
    pub notes: Vec<usize>,
    /// The pre, code and math elements, and the main elements.
    pub codes: Vec<usize>,
    pub mains: Vec<usize>,
    pub title: usize,
    pub base: usize,
    /// Bytes inside noscript elements, when they were not read as part of the page.
    pub noscript: usize,
    /// Whether the page has more nodes than are kept.
    pub cut: bool,
}

const NODES_MAX: usize = 4_000_000;
/// As deep as browsers go.
const DEPTH_MAX: usize = 512;

pub(super) const W_VOID: u32 = 1;
pub(super) const W_RAW: u32 = 2;
/// Stands on lines of its own.
pub(super) const W_BLOCK: u32 = 4;
/// The standard's "special" elements: an unmatched end tag inside one ends nothing around it.
const W_SPECIAL: u32 = 8;
const W_ENDS_P: u32 = 16;
/// No end tag inside one ends anything around it.
const W_SCOPE: u32 = 32;
/// Bold, links and the like, which may end while a block that started inside them goes on.
const W_FORMAT: u32 = 64;
/// Holds nothing to read.
pub(super) const W_SKIP: u32 = 128;
/// Ends an svg or math element that it appears in.
const W_BREAKOUT: u32 = 256;
pub(super) const W_IN_HEAD: u32 = 512;
pub(super) const W_HEADING: u32 = 1024;
pub(super) const W_CELL: u32 = 2048;
const W_TABLE: u32 = 4096;
const W_NOTE: u32 = 8192;
pub(super) const W_CODE: u32 = 16384;
pub(super) const W_LIST: u32 = 32768;
const W_ROWS: u32 = 65536;
/// In an svg or math element, where none of the above holds.
pub(super) const W_FOREIGN: u32 = 131_072;

/// Names, by their keys, and what each one is marked with.
pub(super) struct Tags {
    keys: [u64; 512],
    what: [u32; 512],
}

#[inline]
const fn tag_slot(t: u64) -> usize {
    (t.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 55) as usize
}

impl Tags {
    pub const fn new() -> Tags {
        Tags { keys: [0; 512], what: [0; 512] }
    }

    /// Marks each of `names`, which have a space between them.
    pub const fn with(mut self, names: &str, what: u32) -> Tags {
        let b = names.as_bytes();
        let mut from = 0;
        let mut at = 0;
        while at <= b.len() {
            if at == b.len() || b[at] == b' ' {
                let x = key(b, from, at);
                let mut i = tag_slot(x);
                while self.keys[i] != 0 && self.keys[i] != x {
                    i = (i + 1) & 511;
                }
                self.keys[i] = x;
                self.what[i] |= what;
                from = at + 1;
            }
            at += 1;
        }
        self
    }

    /// The marks of a name on the list, or 0 when it is not on it.
    #[inline]
    pub fn of(&self, x: u64) -> u32 {
        let mut i = tag_slot(x);
        while self.keys[i] != x {
            if self.keys[i] == 0 {
                return 0;
            }
            i = (i + 1) & 511;
        }
        self.what[i]
    }
}

static TAGS: Tags = Tags::new()
    .with("br img hr meta link input source track area base col embed param wbr basefont bgsound frame keygen", W_VOID)
    .with("script style title textarea noscript iframe xmp noembed noframes", W_RAW | W_SKIP)
    .with("head svg canvas object embed select audio video map math button dialog template", W_SKIP)
    .with("html head body title script style noscript template meta link base basefont bgsound noframes", W_IN_HEAD)
    .with("html body p div section article main header footer aside nav figure figcaption address details summary dl dt dd form fieldset center hgroup caption search menu dir listing legend", W_BLOCK)
    .with("h1 h2 h3 h4 h5 h6", W_BLOCK | W_HEADING | W_NOTE)
    .with("ul ol", W_BLOCK | W_LIST)
    .with("li blockquote pre table hr", W_BLOCK)
    .with("table", W_TABLE)
    .with("td th", W_BLOCK | W_CELL)
    .with("tr", W_BLOCK)
    .with("tbody thead tfoot", W_BLOCK | W_ROWS)
    .with("address applet area article aside base basefont bgsound blockquote body br button caption center col colgroup dd details dir div dl dt embed fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hgroup hr html iframe img input keygen li link listing main marquee menu meta nav noembed noframes noscript object ol p param plaintext pre script search section select source style summary table tbody td template textarea tfoot th thead title tr track ul wbr xmp", W_SPECIAL)
    .with("address article aside blockquote center details dialog dir div dl fieldset figcaption figure footer header hgroup main menu nav ol p search section summary ul h1 h2 h3 h4 h5 h6 pre listing form li dd dt plaintext hr xmp table", W_ENDS_P)
    .with("applet caption html table td th marquee object template", W_SCOPE)
    .with("a b big code em font i nobr s small strike strong tt u form", W_FORMAT)
    .with("b big blockquote body br center code dd div dl dt em embed h1 h2 h3 h4 h5 h6 head hr i img li listing menu meta nobr ol p pre ruby s small span strong strike sub sup table tt u ul var", W_BREAKOUT)
    .with("html meta link", W_NOTE)
    .with("pre code math", W_CODE);

#[inline]
fn what_is(t: u64) -> u32 {
    TAGS.of(t)
}

/// An element whose end has not come yet.
#[derive(Clone, Copy, Default)]
struct Open {
    tag: u64,
    what: u32,
    node: usize,
    /// How deep the innermost of these is that a start tag here would end, or 0.
    near_p: usize,
    near_item: usize,
    near_term: usize,
    near_link: usize,
    /// How deep the innermost table is.
    table: usize,
    pre: bool,
    /// Whether what is inside it is svg or math.
    foreign: bool,
}

struct Builder {
    t: Tree,
    /// `open[1..=depth]`; the first stands for the document.
    open: Vec<Open>,
    depth: usize,
    /// Elements that were too deep to be kept open.
    deeper: usize,
    /// Steps left for end tags that look for their element.
    hunt: usize,
    /// How deep the open head is, or 0; whether the page is past its head; and the first node in the
    /// open head that belongs in no head.
    head: usize,
    past_head: bool,
    stray: usize,
    html: bool,
    body: bool,
    after_block: bool,
    /// Whether noscript elements are read as part of the page.
    unscripted: bool,
}

/// How `tag` stands inside `up`, at `depth`.
fn opened(up: &Open, depth: usize, node: usize, tag: u64, what: u32) -> Open {
    let foreign = tag == K_SVG || tag == K_MATH || (up.foreign && tag != K_FOREIGN && tag != K_DESC && tag != K_TITLE && tag != K_ANNOTATION);
    let mut o = Open { tag, what, node, foreign, table: if up.foreign { 0 } else { up.table }, ..*up };
    if tag == K_DIV || what & (W_SPECIAL | W_SCOPE | W_FORMAT) == 0 {
        return o;
    }
    if what & W_SCOPE != 0 {
        o.near_p = 0;
        o.near_link = 0;
    }
    if what & W_SPECIAL != 0 && tag != K_P && tag != K_ADDRESS {
        o.near_item = 0;
        o.near_term = 0;
    }
    match tag {
        K_P => o.near_p = depth,
        K_LI => o.near_item = depth,
        K_A => o.near_link = depth,
        K_DD | K_DT => o.near_term = depth,
        K_BUTTON => o.near_p = 0,
        K_TABLE => o.table = depth,
        K_TEMPLATE => o.table = 0,
        K_PRE => o.pre = true,
        _ => {}
    }
    o
}

impl Builder {
    fn top(&self) -> Open {
        self.open[self.depth]
    }

    fn add(&mut self, node: Node) -> usize {
        let i = self.t.nodes.len();
        self.t.nodes.push(Node { end: i as u32 + 1, parent: self.open[self.depth].node as u32, ..node });
        i
    }

    /// Ends the open elements deeper than `to`.
    fn leave(&mut self, to: usize) {
        let n = self.t.nodes.len() as u32;
        while self.depth > to {
            let x = self.open[self.depth].node;
            self.t.nodes[x].end = n;
            self.depth -= 1;
        }
    }

    /// Ends the open element at `d` alone; what is open inside it goes on.
    fn drop_open(&mut self, d: usize) {
        let x = self.open[d].node;
        self.t.nodes[x].end = self.t.nodes.len() as u32;
        self.depth -= 1;
        for i in d..=self.depth {
            let o = self.open[i + 1];
            self.open[i] = opened(&self.open[i - 1], i, o.node, o.tag, o.what);
        }
    }

    /// Ends the bold, link or form at `d`: with all that is open inside it, unless a block is.
    fn end_format(&mut self, d: usize) {
        if self.open[d + 1..=self.depth].iter().any(|o| o.what & W_SPECIAL != 0) {
            self.drop_open(d);
        } else {
            self.leave(d - 1);
        }
    }

    /// How deep the innermost open `tag` is, or 0 when an element with a mark in `wall` comes first.
    fn find_open(&mut self, tag: u64, wall: u32) -> usize {
        let mut d = self.depth;
        while d > 0 && self.hunt > 0 {
            let o = &self.open[d];
            if o.tag == tag {
                return d;
            }
            if o.what & wall != 0 {
                return 0;
            }
            self.hunt -= 1;
            d -= 1;
        }
        0
    }

    /// Ends the open head before the first node that does not belong in it.
    fn end_head(&mut self) {
        let d = self.head;
        if d > 0 {
            let x = self.open[d].node;
            if self.stray == 0 {
                self.leave(d - 1);
            } else {
                self.drop_open(d);
                let up = self.t.nodes[x].parent;
                self.t.nodes[x].end = self.stray as u32;
                for n in &mut self.t.nodes[self.stray..] {
                    if n.parent as usize == x {
                        n.parent = up;
                    }
                }
            }
        }
        self.head = 0;
        self.past_head = true;
    }

    /// Opens a row, a cell or another part of a table where it belongs. Outside a table a browser
    /// ignores these tags.
    fn table_part(&mut self, node: Node) {
        let t = self.top().table;
        if t == 0 {
            return;
        }
        if node.tag == K_COL || node.tag == K_COLGROUP {
            return self.leave(t);
        }
        let mut rows = t;
        if (node.tag == K_TR || node.is(W_CELL)) && self.depth > t && self.open[t + 1].what & W_ROWS != 0 {
            rows = t + 1;
        }
        if !node.is(W_CELL) {
            self.leave(rows);
        } else if self.depth > rows && self.open[rows + 1].tag == K_TR {
            self.leave(rows + 1);
        } else {
            self.leave(rows);
            self.enter(Node { tag: K_TR, at: node.at, attrs: node.at, after: node.at, what: what_is(K_TR), ..Node::default() });
        }
        self.enter(node);
    }

    fn enter(&mut self, node: Node) {
        let i = self.add(node);
        if self.depth >= DEPTH_MAX {
            self.deeper += 1;
            return;
        }
        self.depth += 1;
        let d = self.depth;
        let o = opened(&self.open[d - 1], d, i, node.tag, node.what);
        if d < self.open.len() {
            self.open[d] = o;
        } else {
            self.open.push(o);
        }
    }

    /// Ends what the start tag of `node` ends, by the standard's rules.
    fn make_way(&mut self, node: &Node) {
        let tag = node.tag;
        let o = self.top();
        if tag == K_LI && o.near_item > 0 {
            self.leave(o.near_item - 1);
        } else if (tag == K_DD || tag == K_DT) && o.near_term > 0 {
            self.leave(o.near_term - 1);
        } else if tag == K_TABLE && (o.what & (W_TABLE | W_ROWS) != 0 || o.tag == K_TR) && o.table > 0 {
            self.leave(o.table - 1);
        }
        if node.is(W_ENDS_P) {
            let p = self.top().near_p;
            if p > 0 {
                self.leave(p - 1);
            }
        }
        if node.is(W_HEADING) && self.top().what & W_HEADING != 0 {
            self.leave(self.depth - 1);
        }
        if tag == K_A {
            let d = self.top().near_link;
            if d > 0 {
                self.end_format(d);
            }
        }
        if (tag == K_OPTION || tag == K_OPTGROUP) && o.tag == K_OPTION && self.depth > 0 {
            self.leave(self.depth - 1);
        }
        if tag == K_BUTTON {
            let d = self.find_open(tag, W_SCOPE);
            if d > 0 {
                self.leave(d - 1);
            }
        }
    }

    /// Takes in a start tag that is not raw text.
    fn start_tag(&mut self, node: Node, closed: bool) {
        let what = node.what;
        if self.top().foreign {
            if what & W_BREAKOUT == 0 {
                let x = Node { what: W_FOREIGN, ..node };
                if closed {
                    self.add(x);
                } else {
                    self.enter(x);
                }
                return;
            }
            let mut d = self.depth;
            while d > 0 && self.open[d].foreign {
                d -= 1;
            }
            self.leave(d);
        }
        if node.tag == K_HTML {
            if self.html {
                return;
            }
            self.html = true;
        } else if node.tag == K_HEAD {
            // Inside anything but html it is a stray tag, as in browsers.
            if self.past_head || self.head > 0 || self.depth > 1 || (self.depth == 1 && self.open[1].tag != K_HTML) {
                return;
            }
            self.enter(node);
            self.head = self.depth;
            return;
        } else if node.tag == K_BODY {
            self.end_head();
            if self.body {
                return;
            }
            self.body = true;
        } else if self.head > 0 && self.stray == 0 && what & W_IN_HEAD == 0 {
            self.stray = self.t.nodes.len();
        }
        if what & (W_CELL | W_ROWS) != 0 || matches!(node.tag, K_TR | K_CAPTION | K_COL | K_COLGROUP) {
            return self.table_part(node);
        }
        if node.tag == K_SELECT {
            // One inside another only ends it.
            let d = self.find_open(K_SELECT, W_SCOPE);
            if d > 0 {
                return self.leave(d - 1);
            }
        }
        if what & (W_SPECIAL | W_FORMAT) != 0 || node.tag == K_OPTION || node.tag == K_OPTGROUP {
            self.make_way(&node);
        }
        if what & W_VOID != 0 || (closed && (node.tag == K_SVG || node.tag == K_MATH)) {
            self.add(node);
        } else {
            self.enter(node);
        }
    }

    fn end_tag(&mut self, tag: u64, what: u32, at: u32) {
        if tag == K_HTML || tag == K_BODY {
            return;
        }
        if tag == K_HEAD {
            if self.head > 0 {
                self.leave(self.head - 1);
                self.head = 0;
            }
            self.past_head = true;
            return;
        }
        if self.deeper > 0 {
            self.deeper -= 1;
            return;
        }
        let o = self.top();
        if self.depth > 0 && o.tag == tag {
            return self.leave(self.depth - 1);
        }
        if tag == K_P || tag == K_BR {
            if tag == K_P && o.near_p > 0 {
                self.leave(o.near_p - 1);
            } else {
                self.add(Node { tag, at, attrs: at, after: at, what, ..Node::default() });
            }
            return;
        }
        if what & W_VOID != 0 || self.depth == 0 {
            return;
        }
        if o.foreign {
            let mut d = self.depth;
            while d > 0 && (self.open[d].what & W_FOREIGN != 0 || self.open[d].foreign) && self.hunt > 0 {
                if self.open[d].tag == tag {
                    return self.leave(d - 1);
                }
                self.hunt -= 1;
                d -= 1;
            }
        }
        if what & W_HEADING != 0 {
            let mut d = self.depth;
            while d > 0 && self.open[d].what & (W_HEADING | W_SCOPE) == 0 && self.hunt > 0 {
                self.hunt -= 1;
                d -= 1;
            }
            if d > 0 && self.open[d].what & W_HEADING != 0 {
                self.leave(d - 1);
            }
            return;
        }
        let wall = if what & W_FORMAT != 0 {
            W_SCOPE
        } else if tag == K_LI {
            W_SCOPE | W_LIST
        } else if what & (W_CELL | W_ROWS | W_TABLE) != 0 || tag == K_TR || tag == K_CAPTION {
            W_TABLE
        } else if what & W_SPECIAL != 0 {
            W_SCOPE
        } else {
            W_SPECIAL
        };
        let d = self.find_open(tag, wall);
        if d == 0 {
            return;
        }
        if what & W_FORMAT != 0 { self.end_format(d) } else { self.leave(d - 1) }
    }

    fn add_text(&mut self, h: &[u8], s: usize, e: usize) {
        if h[s..e].iter().all(|&b| is_ws(b)) {
            // Blanks next to a block make no difference.
            if self.after_block && !self.top().pre {
                return;
            }
        } else {
            self.after_block = false;
            if self.head > 0 && self.stray == 0 {
                self.stray = self.t.nodes.len();
            }
        }
        self.add(Node { at: s as u32, after: e as u32, ..Node::default() });
    }

    /// Takes in one tag or comment starting at `<` and returns the index after it.
    fn on_markup(&mut self, h: &[u8], at: usize) -> usize {
        let n = h.len();
        let b1 = h[at + 1];
        if h[at..].starts_with(b"<!--") {
            if h.get(at + 4) == Some(&b'>') {
                return at + 5;
            }
            if h[at + 4..].starts_with(b"->") {
                return at + 6;
            }
            let e = find(h, at + 4, n, "-->");
            return if e >= n { n } else { e + 3 };
        }
        if b1 == b'!' || b1 == b'?' {
            let data = self.top().foreign && h[at..].starts_with(b"<![CDATA[");
            let e = if data { find(h, at, n, "]]>") } else { find_byte(h, at, n, b'>') };
            return if e >= n {
                n
            } else if data {
                e + 3
            } else {
                e + 1
            };
        }
        let closing = b1 == b'/';
        let s = if closing { at + 2 } else { at + 1 };
        let mut i = s;
        while i < n && is_name_byte(h[i]) {
            i += 1;
        }
        let tag = key(h, s, i);
        let what = what_is(tag);
        if closing {
            if i > s {
                self.end_tag(tag, what, at as u32);
            }
            if what & W_BLOCK != 0 {
                self.after_block = true;
            }
            let e = find_byte(h, i, n, b'>');
            return if e >= n { n } else { e + 1 };
        }
        let end = tag_end(h, i, n);
        // A page cut off inside a tag.
        if end >= n {
            return n;
        }
        let after = end + 1;
        let mut node = Node { tag, at: at as u32, attrs: i as u32, after: after as u32, what, ..Node::default() };
        if what & W_RAW != 0 && !self.top().foreign {
            if tag == K_NOSCRIPT && self.unscripted {
                node.what = 0;
                self.start_tag(node, false);
                return after;
            }
            return self.raw_text(h, node, i - s);
        }
        self.start_tag(node, end > i && h[end - 1] == b'/');
        if what & W_BLOCK != 0 {
            self.after_block = true;
        }
        if what & (W_NOTE | W_CODE) != 0 || tag == K_BASE || tag == K_MAIN {
            self.note(h, tag, at as u32);
        }
        after
    }

    /// Puts the node that was just added on the list it belongs on.
    fn note(&mut self, h: &[u8], tag: u64, at: u32) {
        let i = self.t.nodes.len() - 1;
        let x = self.t.nodes[i];
        if x.tag != tag || x.at != at || x.is(W_FOREIGN) {
            return;
        }
        if x.is(W_CODE) {
            self.t.codes.push(i);
        } else if tag == K_MAIN {
            self.t.mains.push(i);
        } else if tag == K_BASE {
            if self.t.base == 0 && node_attr(h, &x, K_HREF).on {
                self.t.base = i;
            }
        } else if self.t.notes.len() < NOTES_MAX {
            self.t.notes.push(i);
        }
    }

    /// An element whose content is text whatever it looks like. Its text is its only child.
    fn raw_text(&mut self, h: &[u8], node: Node, name_len: usize) -> usize {
        let n = h.len();
        let from = node.after();
        if self.head > 0 && self.stray == 0 && !node.is(W_IN_HEAD) {
            self.stray = self.t.nodes.len();
        }
        let i = self.add(node);
        let to = raw_end(h, node.tag, name_len, from);
        if to > from {
            self.t.nodes[i].end = i as u32 + 2;
            self.t.nodes.push(Node { at: node.after, after: to as u32, end: i as u32 + 2, parent: i as u32, ..Node::default() });
        }
        if node.tag == K_TITLE && self.t.title == 0 {
            self.t.title = i;
        }
        if node.tag == K_NOSCRIPT {
            self.t.noscript += to - from;
        }
        if node.tag == K_SCRIPT && self.t.notes.len() < NOTES_MAX && has_ci(&h[node.attrs()..from], b"ld+json") {
            self.t.notes.push(i);
        }
        if to >= n {
            return n;
        }
        let e = find_byte(h, to, n, b'>');
        if e >= n { n } else { e + 1 }
    }
}

const NOTES_MAX: usize = 8000;

/// The end of the start tag whose attributes start at `a`: where its `>` is, or `n`. A quote opens a
/// value only after "=". Anywhere else it is a stray character.
fn tag_end(h: &[u8], a: usize, n: usize) -> usize {
    let mut i = a;
    // Up to where the blanks before a quote have been looked through.
    let mut seen = a;
    while i < n {
        i = find_byte3(h, i, n, b'>', b'"', b'\'');
        if i >= n || h[i] == b'>' {
            return i;
        }
        let mut p = i;
        while p > seen && is_ws(h[p - 1]) {
            p -= 1;
        }
        if p > seen && h[p - 1] == b'=' {
            i = find_byte(h, i + 1, n, h[i]);
        }
        i += 1;
        seen = i.min(n);
    }
    n
}

/// The `</name` that closes raw text starting at `from`, or the end of the document.
fn raw_end(h: &[u8], t: u64, len: usize, from: usize) -> usize {
    let mut i = from;
    loop {
        i = find(h, i, h.len(), "</");
        let e = i + 2 + len;
        if e > h.len() {
            return h.len();
        }
        if key(h, i + 2, e) == t && e < h.len() && (is_ws(h[e]) || h[e] == b'/' || h[e] == b'>') {
            return i;
        }
        i += 2;
    }
}

/// Reads a page. With `unscripted`, noscript elements are read as part of it.
pub(super) fn read_page(h: &[u8], unscripted: bool) -> Tree {
    let n = h.len();
    let mut nodes = Vec::with_capacity(n / 128 + 64);
    nodes.push(Node { end: 1, ..Node::default() });
    let mut b = Builder {
        t: Tree { nodes, ..Tree::default() },
        open: vec![Open::default()],
        depth: 0,
        deeper: 0,
        hunt: n * 4 + 100_000,
        head: 0,
        past_head: false,
        stray: 0,
        html: false,
        body: false,
        after_block: true,
        unscripted,
    };
    // Nodes hold their places in 32 bits.
    if n > u32::MAX as usize {
        b.t.cut = true;
        return b.t;
    }
    let (mut i, mut text_start) = (0, 0);
    while i < n {
        i = find_byte(h, i, n, b'<');
        if i + 1 >= n {
            break;
        }
        let nb = h[i + 1];
        if is_alpha(nb) || nb == b'/' || nb == b'!' || nb == b'?' {
            if i > text_start {
                b.add_text(h, text_start, i);
            }
            if b.t.nodes.len() >= NODES_MAX {
                b.t.cut = true;
                break;
            }
            i = b.on_markup(h, i);
            text_start = i;
        } else {
            i += 1;
        }
    }
    if n > text_start && !b.t.cut {
        b.add_text(h, text_start, n);
    }
    if b.head > 0 {
        b.end_head();
    }
    b.leave(0);
    b.t.nodes[0].end = b.t.nodes.len() as u32;
    b.t
}

impl Tree {
    /// Whether one of the nodes in `list`, which is in order, is inside `i`.
    pub fn holds(&self, list: &[usize], i: usize) -> bool {
        self.first_inside(list, i).1 > 0
    }

    /// Where in `list` the first node inside `i` is, and how many are inside: 0, 1, or 2 for more.
    pub fn first_inside(&self, list: &[usize], i: usize) -> (usize, usize) {
        let end = self.nodes[i].end();
        let lo = list.partition_point(|&x| x <= i);
        (lo, list[lo..].iter().take(2).take_while(|&&x| x < end).count())
    }
}

/// The value of an attribute, given the key of its name.
pub(super) fn node_attr(h: &[u8], x: &Node, name: u64) -> Span {
    if !x.has_attrs() {
        return Span::default();
    }
    attr(h, x.attrs(), x.after() - 1, name)
}

/// The attribute at `i`, as its name and value, and where the next one starts.
pub(super) fn next_attr(h: &[u8], i: &mut usize, to: usize) -> Option<(Span, Span)> {
    while *i < to && (is_ws(h[*i]) || h[*i] == b'/') {
        *i += 1;
    }
    if *i >= to {
        return None;
    }
    let mut name = Span { s: *i, e: *i, on: true };
    while *i < to && !is_ws(h[*i]) && h[*i] != b'/' && (h[*i] != b'=' || *i == name.s) {
        *i += 1;
    }
    name.e = *i;
    while *i < to && is_ws(h[*i]) {
        *i += 1;
    }
    let mut v = Span { s: *i, e: *i, on: true };
    if *i < to && h[*i] == b'=' {
        *i += 1;
        while *i < to && is_ws(h[*i]) {
            *i += 1;
        }
        if *i < to && (h[*i] == b'"' || h[*i] == b'\'') {
            v.s = *i + 1;
            v.e = find_byte(h, *i + 1, to, h[*i]);
            *i = if v.e < to { v.e + 1 } else { to };
        } else {
            v.s = *i;
            while *i < to && !is_ws(h[*i]) {
                *i += 1;
            }
            v.e = *i;
        }
    }
    Some((name, v))
}

/// The value of the attribute `want` in `s..e`; the first of a repeated one counts.
fn attr(h: &[u8], s: usize, e: usize, want: u64) -> Span {
    let mut i = s;
    while let Some((name, v)) = next_attr(h, &mut i, e) {
        if key(h, name.s, name.e) == want {
            return v;
        }
    }
    Span::default()
}
