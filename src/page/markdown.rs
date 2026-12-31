//! A page's tree written as Markdown, in one walk over its nodes. Blanks, line breaks, list markers
//! and opening marks wait until there is text to go behind them, so nothing has to be taken back.

use super::code::*;
use super::escape::*;
use super::links::*;
use super::rules::*;
use super::select::Picks;
use super::tables::Grid;
use super::tree::*;
use super::*;

/// What stands between the last text and the next. A larger gap takes the place of a smaller one.
pub(super) const SPACE: u8 = 1;
pub(super) const LINE: u8 = 2;
pub(super) const BLANK_LINE: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MarkKind {
    Strong,
    Emphasis,
    Struck,
    Code,
    Link,
}

/// Bold, a link and so on, open around the text.
#[derive(Clone, Copy)]
pub(super) struct InlineMark {
    pub kind: MarkKind,
    node: usize,
    /// Whether its opening is written, and where the text after it starts.
    pub on: bool,
    pub from: usize,
    /// A link that waits for the text of this node, and one that has had its text.
    pub waits: usize,
    pub spent: bool,
}

/// A mark that has closed, and where the text in it starts.
#[derive(Clone, Copy)]
pub(super) struct ClosedMark {
    pub kind: MarkKind,
    pub from: usize,
}

/// What the end of an element changes, with what is needed to know then.
#[derive(Clone, Copy)]
pub(super) enum Ending {
    Block,
    Main,
    Heading,
    Mark { node: usize },
    List,
    Item { prefix: usize },
    Quote { prefix: usize },
    Pre { node: usize },
    Table,
    Row,
    Cell { wide: usize },
    Sign(u8),
}

#[derive(Clone, Copy)]
struct ListState {
    ordered: bool,
    next: u64,
    /// Whether one of its items has been written, and the number of the last one that was.
    begun: bool,
    last: u64,
    /// What stands behind its numbers.
    sign: u8,
}

/// The list that a renderer sees in the last lines of a quote, an item or the page. The next line goes on
/// with it when it starts with the same sign, whatever its number is.
#[derive(Clone, Copy, Default)]
struct ListAbove {
    /// '-', '+', '*', '.' or ')', and 0 when there is none.
    sign: u8,
    /// Whether it is a list of the page, and not text that looks like one.
    listed: bool,
    /// The number that a renderer gives its next item.
    next: u64,
    /// Where the lines start that hold its last items, if they are text.
    from: usize,
    /// How long the prefix of its lines is.
    depth: usize,
}

/// The marker of an item that has no text yet. The item's own indentation is `at..to` of the prefix.
#[derive(Clone, Copy, Default)]
struct Marker {
    on: bool,
    ordered: bool,
    number: u64,
    at: usize,
    to: usize,
    /// What stands in the checkbox of a task, or 0 when there is none.
    task: u8,
}

pub(super) struct Writer {
    pub out: Vec<u8>,
    site: Site,
    pub place: Place,
    /// Bytes the Markdown may have.
    room: usize,
    pub cut: bool,
    pub gap: u8,
    /// How much of the prefix holds for a blank line in the gap.
    low: usize,
    /// What every line starts with: quote marks and the indentation of lists.
    prefix: Vec<u8>,
    levels: usize,
    marker: Marker,
    above: ListAbove,
    /// Where the text of the open line starts, how long its prefix is, and whether it stands right below
    /// other text. DONE once [`Writer::end_line`] has seen it.
    line_at: usize,
    line_depth: usize,
    line_under: bool,
    hashes: usize,
    /// How many elements that keep to one line are open: headings, cells and inline code.
    pub flat: usize,
    heading: usize,
    pub in_code: bool,
    /// Whether the open inline code is a code block in a cell.
    pre_cell: bool,
    pub marks: Vec<InlineMark>,
    /// The address of the open link.
    href: Vec<u8>,
    /// Room for the next one.
    spare: Vec<u8>,
    /// Bold and italics that closed one right behind the other, innermost first, and where that was.
    pub closed: Vec<ClosedMark>,
    pub closed_at: usize,
    /// Where the text of the last inline code starts, how many backticks more than one it took, and
    /// where it ended.
    span_from: usize,
    span_ticks: usize,
    span_end: usize,
    /// Where the last piece of our own Markdown ended, and the last one before those marks.
    pub ours: usize,
    pub ours_before: usize,
    /// Where a "<" stands that the next text may make a tag of, and where the text behind it ended.
    pub angle_at: usize,
    pub angle_end: usize,
    /// Where the last link starts, and where the signs of quotes and items end that text starts with.
    link_at: usize,
    lead_end: usize,
    /// Whether bold and italics stay closed for the text being written.
    hold: bool,
    /// Elements whose end changes something, and where they end.
    live: Vec<(usize, Ending)>,
    lists: Vec<ListState>,
    /// The text of the open code block, and whether its next text starts a new line.
    pub pre: bool,
    code: Vec<u8>,
    code_line: bool,
    /// Whether it may have hidden elements in it.
    hides: bool,
    /// The code element that is all there is to the open code block, and an element that names its
    /// language.
    only: usize,
    label: usize,
    /// Where the last element that is a line of it ends, and where its text starts.
    line_end: usize,
    line_from: usize,
    /// Where a pre element ends that holds the same code in several languages.
    versions: usize,
    pub grid: Grid,
    pub in_grid: bool,
    /// How much text the class and id rules dropped.
    pub dropped: usize,
}

const DONE: usize = usize::MAX;

/// Lists and quotes deeper than this are written at this depth.
const LEVELS_MAX: usize = 10;

pub(super) fn last(b: &[u8]) -> u8 {
    b.last().copied().unwrap_or(0)
}

pub(super) fn sign_of(kind: MarkKind) -> &'static str {
    match kind {
        MarkKind::Strong => "**",
        MarkKind::Emphasis => "*",
        MarkKind::Struck => "~~",
        MarkKind::Code => "`",
        MarkKind::Link => "[",
    }
}

/// The sign of an item that the line from `s` starts with, as the place where it stands, and the number
/// before it.
fn item_at(out: &[u8], s: usize) -> Option<(usize, u64)> {
    let digits = out[s..].iter().take(10).take_while(|b| b.is_ascii_digit()).count();
    let i = s + digits;
    if i == out.len() || digits > 9 {
        return None;
    }
    let sign = if digits > 0 { matches!(out[i], b'.' | b')') } else { matches!(out[i], b'-' | b'+' | b'*') };
    if !sign || out.get(i + 1).is_some_and(|&b| !is_ws(b)) {
        return None;
    }
    Some((i, out[s..i].iter().fold(0, |n, b| n * 10 + u64::from(b - b'0'))))
}

/// Appends the text `h[s..e]` with character references decoded, no-break spaces made plain and soft
/// hyphens left out, however the page writes them.
pub(super) fn push_text(out: &mut Vec<u8>, h: &[u8], s: usize, e: usize) {
    let mut run = s;
    let mut i = find_byte(h, s, e, 0xc2);
    while i + 1 < e {
        if h[i + 1] == 0xa0 || h[i + 1] == 0xad {
            push_decoded(out, h, run, i);
            if h[i + 1] == 0xa0 {
                out.push(b' ');
            }
            run = i + 2;
        }
        i = find_byte(h, i + 2, e, 0xc2);
    }
    push_decoded(out, h, run, e);
}

/// A place in the run of words from `i` up to which they are a single space apart, and no space stands
/// behind a bracket. It may stop short of the end of the run.
#[inline]
fn plain_run(h: &[u8], mut i: usize) -> usize {
    // Of two bytes that follow each other: whether the run may end there.
    let ends = |a: u8, b: u8| ((a <= b' ') & (a != b' ')) | ((a == b' ') & (b <= b' ')) | ((a == b'[') & (b == b' '));
    while let (Some(a), Some(b)) = (h.get(i..i + LANES), h.get(i + 1..i + 1 + LANES)) {
        if a.iter().zip(b).fold(false, |any, (&a, &b)| any | ends(a, b)) {
            break;
        }
        i += LANES;
    }
    // Not at a space, which is for the caller to look at.
    if i > 0 && h.get(i) == Some(&b' ') { i - 1 } else { i }
}

/// How much of a text counts as prose: all of it when it is longer than a menu entry would be.
fn prose_in(h: &[u8], t: &Tree, x: &Node) -> usize {
    let n = x.trimmed(h).len();
    if n < 40 || t.nodes[x.parent()].tag == K_A { 0 } else { n }
}

/// The longest run of three or more backticks, or 0.
fn longest_ticks(t: &[u8]) -> usize {
    t.split(|&b| b != b'`').map(<[u8]>::len).filter(|&n| n >= 3).max().unwrap_or(0)
}

keys! { K_TYPE = "type", K_DISABLED = "disabled", K_CHECKED = "checked", K_START = "start" }

/// What to put in the checkbox of a task list, which nobody can tick on the page: 0 for others.
fn task_state(h: &[u8], x: &Node) -> u8 {
    if node_attr(h, x, K_TYPE).of(h) != b"checkbox" || !node_attr(h, x, K_DISABLED).on {
        return 0;
    }
    if node_attr(h, x, K_CHECKED).on { b'x' } else { b' ' }
}

fn first_number(h: &[u8], x: &Node) -> u64 {
    let digits = node_attr(h, x, K_START).of(h).trim_ascii();
    if digits.is_empty() {
        return 1;
    }
    let mut n = 0;
    for b in digits {
        if !b.is_ascii_digit() || n > 99_999_999 {
            return 1;
        }
        n = n * 10 + u64::from(b - b'0');
    }
    n
}

/// How many bytes of text the nodes `i..end` have.
fn text_between(h: &[u8], t: &Tree, i: usize, end: usize) -> usize {
    t.nodes[i..end.max(i)].iter().filter(|x| x.tag == 0).map(|x| x.trimmed(h).len()).sum()
}

/// Whether a pre element holds the same code in several languages, of which the page shows one at a
/// time: code elements that each name their own, and at most a short label behind them.
fn has_versions(h: &[u8], t: &Tree, i: usize) -> bool {
    let (at, n) = t.first_inside(&t.codes, i);
    if n < 2 {
        return false;
    }
    let end = t.nodes[i].end();
    let mut said: Vec<String> = Vec::new();
    let mut j = i + 1;
    for &code in t.codes[at..].iter().take_while(|&&x| x < end) {
        let x = &t.nodes[code];
        if x.tag != K_CODE || x.parent() != i || code > j + 4 || said.len() == 8 || text_between(h, t, j, code) > 0 {
            return false;
        }
        let language = tag_language(h, x);
        if language.is_empty() || said.contains(&language) {
            return false;
        }
        said.push(language);
        j = x.end();
    }
    end <= j + 100 && text_between(h, t, j, end) <= 40
}

/// The code element of a code block when there is one and everything else in the block is in short
/// elements of their own, such as the name of the language and a "Try it" link; 0 otherwise.
fn only_code(h: &[u8], t: &Tree, i: usize) -> usize {
    let end = t.nodes[i].end();
    let (at, n) = t.first_inside(&t.codes, i);
    if n != 1 || t.nodes[t.codes[at]].tag != K_CODE {
        return 0;
    }
    let code = t.codes[at];
    let code_end = t.nodes[code].end();
    let mut text = 0;
    let mut j = i + 1;
    while j < end {
        if j == code {
            j = code_end;
            continue;
        }
        if (j > i + 100 && j < code) || j > code_end + 100 {
            return 0;
        }
        let x = &t.nodes[j];
        if x.tag == 0 {
            let words = x.trimmed(h).len();
            text += words;
            if words > 0 && (x.parent() == i || text > 40) {
                return 0;
            }
        }
        j += 1;
    }
    if text == 0 { 0 } else { code }
}

/// What the text of a link says about it.
struct LinkText {
    /// "Skip to ..." or only a sign for "link to here".
    noise: bool,
    /// The node whose text becomes the link when there are blocks inside: a heading, else the first
    /// text long enough to be a title, else the longest. 0 when the link is a line of text.
    title: usize,
}

fn read_link_text(c: &mut Place, h: &[u8], t: &Tree, i: usize) -> LinkText {
    let (mut blocks, mut heading, mut long, mut longest) = (false, 0, 0, 0);
    let (mut first, mut skips, mut signs, mut images) = (true, false, true, false);
    let mut at = i + 1;
    let end = t.nodes[i].end();
    while at < end && c.peek > 0 {
        let x = &t.nodes[at];
        c.peek -= 1;
        if x.tag == 0 {
            let text = x.trimmed(h);
            if !text.is_empty() {
                if first {
                    skips = says_skip(text);
                    first = false;
                }
                signs = signs && is_sign(text);
                if text.len() > longest && longest < 16 {
                    longest = text.len();
                    long = at;
                }
            }
        } else if x.is(W_HEADING) {
            if heading == 0 && letters(c, h, t, at, 1) > 0 {
                heading = at;
            }
            blocks = true;
        } else if x.is(W_BLOCK) {
            blocks = true;
        } else if x.tag == K_IMG {
            images = true;
        }
        at = if x.is(W_SKIP) { x.end() } else { at + 1 };
    }
    let title = match (blocks, heading) {
        (false, _) => 0,
        (true, 0) => long,
        (true, _) => heading,
    };
    LinkText { noise: skips || (signs && !images), title }
}

/// Whether link text opens with "skip to" or "jump to".
fn says_skip(t: &[u8]) -> bool {
    t.get(..7).is_some_and(|w| w.eq_ignore_ascii_case(b"skip to") || w.eq_ignore_ascii_case(b"jump to"))
}

/// Whether text is only a sign that stands for "link to this place".
fn is_sign(t: &[u8]) -> bool {
    if t.len() > 12 {
        return false;
    }
    let mut b = Vec::new();
    push_decoded(&mut b, t, 0, t.len());
    text_of(b).chars().all(|ch| {
        ch <= ' '
            || matches!(ch, '#' | '\u{b6}' | '\u{a7}' | '\u{a4}' | '\u{1f517}' | '\u{1f516}' | '\u{26d3}' | '\u{2693}' | '\u{ad}')
            || matches!(ch, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{fe0e}' | '\u{fe0f}' | '\u{e000}'..='\u{f8ff}')
    })
}

/// Whether nothing but blanks comes between node `end` and `outer`.
fn ends_with(h: &[u8], t: &Tree, end: usize, outer: usize) -> bool {
    end == outer || (end + 1 == outer && t.nodes[end].tag == 0 && t.nodes[end].trimmed(h).is_empty())
}

/// An image's alt text, its line breaks and brackets made spaces as in Local.
fn push_alt(out: &mut Vec<u8>, alt: &str, in_table: bool) {
    let a = alt.as_bytes();
    let mut t = Vec::with_capacity(a.len());
    for (i, &b) in a.iter().enumerate() {
        if b == b'`' || (in_table && b == b'|') || (b == b'<' && opens_tag(a, i) != TagStart::No) {
            push_escape(&mut t);
        }
        t.push(if matches!(b, b'\n' | b'\r' | b'[' | b']') { b' ' } else { b });
    }
    out.extend_from_slice(t.trim_ascii());
    settle(out);
}

impl Writer {
    pub(super) fn raise(&mut self, gap: u8) {
        let g = if self.flat > 0 { gap.min(SPACE) } else { gap };
        // An item's text goes right behind its marker.
        if g <= self.gap || self.marker.on {
            return;
        }
        if g == BLANK_LINE {
            self.low = self.prefix.len();
        }
        self.gap = g;
    }

    /// Whether the next text is in another quote than the last, which only a blank line tells apart.
    fn apart(&self) -> bool {
        self.gap == BLANK_LINE && self.low < self.prefix.len()
    }

    fn shorten_prefix(&mut self, to: usize) {
        self.prefix.truncate(to);
        self.low = self.low.min(to);
    }

    /// Looks at the line that is finished. Text that would become an item of a list on the page, or be shown
    /// with another number than it has, gets a backslash.
    fn end_line(&mut self) {
        let s = std::mem::replace(&mut self.line_at, DONE);
        if s >= self.out.len() {
            return;
        }
        let item = item_at(&self.out, s);
        let sign = item.map_or(0, |(at, _)| self.out[at]);
        let counts = sign == b'.' || sign == b')';
        let same = sign == self.above.sign;
        if let Some((at, number)) = item
            && !(same && (self.above.listed || (counts && number != self.above.next)))
        {
            // Only a list that starts with 1 may begin right below a paragraph.
            if counts && self.line_under && self.above.sign == 0 && (number != 1 || at + 1 == self.out.len()) {
                return;
            }
            let from = if self.line_under && self.above.sign != 0 && !self.above.listed { self.above.from } else { s };
            self.above = ListAbove { sign, listed: false, next: number + 1, from, depth: self.line_depth };
            return;
        }
        if let Some((at, _)) = item {
            put_before(&mut self.out, at, "\\");
            if self.angle_end > at {
                self.angle_at += 1;
                self.angle_end += 1;
            }
        }
        // Right below an item, it is more text of that.
        if !self.line_under {
            self.above = ListAbove::default();
        }
    }

    /// Puts a backslash into every line from `r.from` that starts like an item of the list `r`.
    fn escape_items(&mut self, r: ListAbove) {
        let rest = self.out.split_off(r.from);
        let mut s = 0;
        while s < rest.len() {
            let e = find_byte(&rest, s, rest.len(), b'\n');
            let next = (e + 1 + r.depth).min(rest.len());
            if let Some((at, _)) = item_at(&rest, s)
                && rest[at] == r.sign
            {
                self.out.extend_from_slice(&rest[s..at]);
                self.out.push(b'\\');
                s = at;
            }
            self.out.extend_from_slice(&rest[s..next]);
            s = next;
        }
    }

    /// Keeps the item `m` apart from what stands above it, and returns the sign for its number. Text that looks
    /// like an item of its list gets a backslash. A number that does not follow gets another sign than the
    /// one before, which starts a new list, and right below text it needs a blank line for that.
    fn sign_for(&mut self, m: Marker) -> u8 {
        let sign = if m.ordered { self.lists.last().map_or(b'.', |l| l.sign) } else { b'-' };
        let r = self.above;
        let same = r.sign == sign && r.depth == m.at;
        if same && !r.listed {
            self.escape_items(r);
            self.above = ListAbove::default();
        }
        if !m.ordered {
            return sign;
        }
        if m.number != 1 && self.above.sign == 0 && self.gap == LINE {
            self.low = m.at;
            self.gap = BLANK_LINE;
        }
        if !same || !r.listed || m.number == r.next {
            return sign;
        }
        let sign = if sign == b'.' { b')' } else { b'.' };
        if let Some(l) = self.lists.last_mut() {
            l.sign = sign;
        }
        sign
    }

    /// Writes the closing of a mark that has been opened.
    fn close_mark(&mut self, j: usize) {
        let m = self.marks[j];
        self.marks[j].on = false;
        match m.kind {
            MarkKind::Strong | MarkKind::Emphasis | MarkKind::Struck => return self.close_emphasis(m),
            MarkKind::Code => self.close_code_span(m.from),
            MarkKind::Link => {
                settle(&mut self.out);
                self.keep_link();
                self.out.extend_from_slice(b"](");
                push_dest(&mut self.out, &self.href);
                self.out.push(b')');
                self.marks[j].spent = true;
            }
        }
        self.ours = self.out.len();
    }

    /// Mends a link whose code makes the address of a reference of it.
    fn keep_link(&mut self) {
        let s = self.link_at;
        if s >= self.out.len() || (s > 0 && !is_ws(self.out[s - 1])) || block_at(&self.out[s..], false).0 > 0 {
            return;
        }
        let text = self.out.split_off(s);
        self.out.extend_from_slice(NO_REFERENCE.as_bytes());
        self.out.extend_from_slice(&text);
    }

    /// Closes the marks from the innermost to `j`. They open again with the next text.
    pub(super) fn close_marks(&mut self, j: usize) {
        for i in (j..self.marks.len()).rev() {
            if self.marks[i].on {
                self.close_mark(i);
            }
        }
    }

    /// Ends inline code from `from`: with as many backticks as it takes, one more than any run inside.
    fn close_code_span(&mut self, from: usize) {
        let most = self.out[from..].split(|&b| b != b'`').map(<[u8]>::len).max().unwrap_or(0);
        self.span_from = from;
        self.span_ticks = most;
        if most == 0 {
            self.out.push(b'`');
        } else {
            let text = self.out.split_off(from);
            self.out.pop();
            self.out.extend(std::iter::repeat_n(b'`', most + 1));
            self.out.push(b' ');
            self.out.extend_from_slice(&text);
            self.out.push(b' ');
            self.out.extend(std::iter::repeat_n(b'`', most + 1));
        }
        self.span_end = self.out.len();
    }

    /// Goes on with the inline code that has just ended, as two of them side by side read as neither.
    fn reopen_code_span(&mut self) {
        let n = self.span_ticks;
        self.out.truncate(self.out.len() - if n == 0 { 1 } else { n + 2 });
        if n > 0 {
            let text = self.out.split_off(self.span_from + n + 1);
            self.out.truncate(self.span_from);
            self.out.extend_from_slice(&text);
        }
    }

    fn open_marks(&mut self, at: usize) {
        for j in 0..self.marks.len() {
            let m = self.marks[j];
            if m.on || m.spent || at < m.waits {
                continue;
            }
            if m.kind == MarkKind::Link {
                if self.around_open(j) {
                    self.close_marks(j + 1);
                }
                let l = last(&self.out);
                // Right before the bracket, "Wow!" would make this an image and a backslash no link.
                if l == b'!' {
                    self.out.pop();
                }
                if l == b'!' || l == b'\\' {
                    settle(&mut self.out);
                }
                if l == b'!' {
                    self.out.extend_from_slice(b"\\!");
                }
                self.link_at = self.out.len();
                self.out.push(b'[');
            } else {
                if m.kind != MarkKind::Code && (self.hold || self.around_open(j)) {
                    continue;
                }
                let sign = sign_of(m.kind);
                if m.kind == MarkKind::Code && last(&self.out) == b'`' {
                    // Each time the code is read again, so a long one is left alone.
                    if self.span_end == self.out.len() && self.span_end - self.span_from < 4096 {
                        self.reopen_code_span();
                        self.marks[j].from = self.span_from;
                        self.marks[j].on = true;
                        continue;
                    }
                    self.out.push(b' ');
                }
                // Goes on from the one that has just been closed.
                if self.closed_at == self.out.len()
                    && let Some(shut) = self.closed.last().copied().filter(|x| x.kind == m.kind)
                {
                    self.out.truncate(self.closed_at - sign.len());
                    self.marks[j].from = shut.from;
                    self.marks[j].on = true;
                    self.closed.pop();
                    let more = !self.closed.is_empty();
                    self.closed_at = if more { self.out.len() } else { 0 };
                    self.ours = if more { self.out.len() } else { self.ours_before };
                    continue;
                }
                if last(&self.out) == b'\\' {
                    settle(&mut self.out);
                }
                self.out.extend_from_slice(sign.as_bytes());
            }
            self.marks[j].on = true;
            self.marks[j].from = self.out.len();
        }
    }

    /// Remembers where a line starts. The list above goes on only in the quote or item that it is in.
    fn start_line(&mut self, item: bool) {
        self.line_at = self.out.len();
        self.line_depth = self.prefix.len();
        if item || self.above.depth != self.line_depth {
            self.above = ListAbove::default();
        }
    }

    /// Whether a link or code starts with the text of the node `at`.
    fn opens_other(&self, at: usize) -> bool {
        self.marks.iter().any(|m| matches!(m.kind, MarkKind::Link | MarkKind::Code) && !m.on && !m.spent && at >= m.waits)
    }

    /// [`Writer::ready`], with bold and italics staying closed.
    pub(super) fn ready_held(&mut self, at: usize) {
        self.hold = true;
        self.ready(at);
        self.hold = false;
    }

    /// Writes everything that waits for the next text, which comes from the node `at`. For what is not
    /// part of a paragraph, `at` is 0 and marks stay closed.
    pub(super) fn ready(&mut self, at: usize) {
        if self.angle_end > 0 {
            let shut = self.closed_len();
            if self.gap < BLANK_LINE && !self.marker.on && self.out.len() == self.angle_end + shut && !self.opens_other(at) {
                put_before(&mut self.out, self.angle_at, "\\");
                if shut > 0 {
                    self.closed_at = self.out.len();
                    self.ours = self.out.len();
                }
            }
            self.angle_end = 0;
        }
        if self.gap >= LINE {
            self.next_line();
        } else {
            if at == 0 {
                self.close_marks(0);
            }
            if self.gap == SPACE {
                if !matches!(last(&self.out), 0 | b' ' | b'\n' | b'[') {
                    self.out.push(b' ');
                }
            } else if self.out.is_empty() {
                self.out.extend_from_slice(&self.prefix);
                self.start_line(false);
            }
        }
        self.gap = 0;
        if self.hashes > 0 {
            self.out.extend(std::iter::repeat_n(b'#', self.hashes));
            self.out.push(b' ');
            self.hashes = 0;
        }
        if at > 0 {
            self.open_marks(at);
        }
    }

    fn next_line(&mut self) {
        self.close_marks(0);
        self.end_line();
        self.line_under = self.gap == LINE && !self.out.is_empty();
        let sign = if self.marker.on { self.sign_for(self.marker) } else { 0 };
        if !self.out.is_empty() {
            if self.gap == BLANK_LINE {
                self.out.push(b'\n');
                self.out.extend_from_slice(self.prefix[..self.low].trim_ascii_end());
            }
            self.out.push(b'\n');
        }
        if !self.marker.on {
            self.out.extend_from_slice(&self.prefix);
            return self.start_line(false);
        }
        let m = self.marker;
        self.out.extend_from_slice(&self.prefix[..m.at]);
        if m.ordered {
            self.out.extend_from_slice(m.number.to_string().as_bytes());
        }
        self.out.extend_from_slice(&[sign, b' ']);
        self.out.extend_from_slice(&self.prefix[m.to..]);
        self.start_line(true);
        if m.task > 0 {
            self.out.extend_from_slice(&[b'[', m.task, b']', b' ']);
        }
        self.marker.on = false;
        if let Some(l) = self.lists.last_mut() {
            l.begun = true;
            l.last = m.number;
        }
    }

    /// Text with whitespace collapsed. Words a single space apart are copied together.
    pub(super) fn words(&mut self, h: &[u8], at: usize) {
        let e = h.len();
        let mut i = 0;
        while i < e {
            if is_ws(h[i]) {
                self.raise(SPACE);
                i += 1;
                continue;
            }
            let mut w = i;
            i = plain_run(h, i);
            loop {
                while i < e && !is_ws(h[i]) {
                    i += 1;
                }
                if i + 1 < e && h[i] == b' ' && !is_ws(h[i + 1]) && h[i - 1] != b'[' {
                    i += 1;
                } else {
                    break;
                }
            }
            let waiting = self.gap > 0
                || !self.marks.is_empty()
                || self.hashes > 0
                || self.out.is_empty()
                || self.closed_at == self.out.len()
                || self.angle_end > 0
                || self.lead_end > 0;
            if !waiting {
                self.out.extend_from_slice(&h[w..i]);
                continue;
            }
            let mut block = i;
            let mut lead = false;
            let starts = self.gap >= LINE || self.out.is_empty() || (self.lead_end == self.out.len() && (self.gap == SPACE || last(&self.out) == b'>'));
            if starts && self.heading == 0 && !self.in_code {
                let (n, signs) = block_at(&h[w..i], self.gap == LINE);
                block = w + n;
                lead = signs;
            }
            self.lead_end = 0;
            if !self.marks.is_empty() || self.closed_at == self.out.len() {
                w = self.before_marks(h, w, i, at, block);
            }
            if w < i {
                self.ready(at);
                self.push_word(h, w, i, block);
            }
            if lead && self.starts_line() {
                self.lead_end = self.out.len();
            }
        }
    }

    /// Whether nothing but the prefix and a marker stands on the line so far.
    pub(super) fn starts_line(&self) -> bool {
        !self.marks.iter().any(|m| m.on)
    }

    /// Whether text from the node `at` is inside a link that is written as one.
    pub(super) fn in_link(&self, at: usize) -> bool {
        self.marks.iter().find(|m| m.kind == MarkKind::Link).is_some_and(|m| !m.spent && at >= m.waits)
    }

    fn on_text(&mut self, h: &[u8], s: usize, e: usize, at: usize) {
        if self.pre {
            // The line break behind a block may be in the text already.
            if self.code_line && !self.code.is_empty() && last(&self.code) != b'\n' && h[s] != b'\n' && h[s] != b'\r' {
                self.code.push(b'\n');
            }
            self.code_line = false;
            push_text(&mut self.code, h, s, e);
            return;
        }
        let mut i = s;
        // Each line of a code block in a cell is inline code of its own.
        while self.in_code && self.in_grid && self.pre_cell && i < e {
            let nl = find_byte(h, i, e, b'\n');
            if nl == e {
                break;
            }
            self.put_decoded(h, i, nl, at);
            self.end_code_line();
            i = nl + 1;
        }
        self.put_decoded(h, i, e, at);
    }

    /// Ends inline code at the end of its line. The next text opens it again.
    fn end_code_line(&mut self) {
        if let Some(j) = self.marks.iter().position(|m| m.kind == MarkKind::Code) {
            self.close_marks(j);
        }
        self.raise(SPACE);
    }

    fn put_decoded(&mut self, h: &[u8], s: usize, e: usize, at: usize) {
        if find_byte2(h, s, e, b'&', 0xc2) >= e {
            return self.put_text(&h[s..e], at);
        }
        let mut t = Vec::with_capacity(e - s);
        push_text(&mut t, h, s, e);
        self.put_text(&t, at);
    }

    /// Remembers that the element ending at `end` changes something then. Bold and links may end before
    /// a block that started inside them, so the list is kept in the order of the ends.
    pub(super) fn ends(&mut self, end: usize, ending: Ending) {
        let mut i = self.live.len();
        while i > 0 && self.live[i - 1].0 < end {
            i -= 1;
        }
        self.live.insert(i, (end, ending));
    }

    fn open_mark(&mut self, kind: MarkKind, node: usize, end: usize, waits: usize) {
        if self.marks.iter().any(|m| m.kind == kind) {
            return;
        }
        self.marks.push(InlineMark { kind, node, on: false, from: 0, waits, spent: false });
        self.ends(end, Ending::Mark { node });
    }

    fn end_mark(&mut self, node: usize) {
        let Some(j) = self.marks.iter().rposition(|m| m.node == node) else { return };
        if self.marks[j].on {
            self.close_marks(j);
        }
        if self.marks[j].kind == MarkKind::Code {
            self.in_code = false;
            self.flat -= 1;
        }
        self.marks.remove(j);
    }

    /// Starts a quote or a list item: `more` goes before each of its lines.
    fn deepen(&mut self, more: &str) -> usize {
        let at = self.prefix.len();
        self.levels += 1;
        if self.levels <= LEVELS_MAX {
            self.prefix.extend_from_slice(more.as_bytes());
        }
        at
    }

    fn open_item(&mut self, end: usize) {
        if self.flat > 0 {
            self.raise(SPACE);
            // Items on one line need something between them.
            let after = matches!(last(&self.out), b';' | b',' | b'.' | b':' | b'!' | b'?');
            if self.in_grid && !self.in_code && self.out.len() > self.grid.from && !after {
                self.out.push(b';');
            }
            return;
        }
        let list = self.lists.last().copied().unwrap_or(ListState { ordered: false, next: 0, begun: false, last: 0, sign: b'.' });
        // An item that holds nothing but another list gives its place to it.
        if self.marker.on {
            self.shorten_prefix(self.marker.at);
            self.marker.on = false;
        } else if list.begun {
            self.gap = LINE;
        } else {
            self.raise(LINE);
        }
        let wide = if list.ordered { list.next.to_string().len() + 2 } else { 2 };
        let at = self.deepen(&" ".repeat(wide.min(14)));
        if let Some(l) = self.lists.last_mut() {
            l.next += 1;
        }
        self.marker = Marker { on: true, ordered: list.ordered, number: list.next, at, to: self.prefix.len(), task: 0 };
        self.ends(end, Ending::Item { prefix: at });
    }

    /// Writes the finished code block, as a fence that is longer than any inside it.
    fn end_code(&mut self, h: &[u8], t: &Tree, i: usize) {
        self.pre = false;
        self.code_line = false;
        let code = std::mem::take(&mut self.code);
        let all = code.trim_ascii_end();
        let body = &all[all.iter().position(|b| !matches!(b, b'\n' | b'\r')).unwrap_or(all.len())..];
        if !body.is_empty() {
            let fence = "`".repeat((longest_ticks(body) + 1).max(3));
            self.ready(0);
            self.out.extend_from_slice(fence.as_bytes());
            let mut language = code_language(h, t, i);
            if language.is_empty() && self.label > 0 && t.nodes[self.label].end() == self.label + 2 && t.nodes[self.label + 1].tag == 0 {
                let mut decoded = Vec::new();
                push_text(&mut decoded, h, t.nodes[self.label + 1].at(), t.nodes[self.label + 1].after());
                language = clean_language(&decoded);
            }
            self.out.extend_from_slice(language.as_bytes());
            for line in body.split(|&b| b == b'\n') {
                if self.out.len() >= self.room {
                    self.cut = true;
                    break;
                }
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                self.out.push(b'\n');
                self.out.extend_from_slice(if line.is_empty() { self.prefix.trim_ascii_end() } else { &self.prefix });
                self.out.extend_from_slice(line);
            }
            self.out.push(b'\n');
            self.out.extend_from_slice(&self.prefix);
            self.out.extend_from_slice(fence.as_bytes());
        }
        self.raise(BLANK_LINE);
    }

    /// Takes in the element `i` and returns the node to go on with: the one after it when the element
    /// is left out. One that was `chosen` by the caller is not, whatever the rules say.
    fn on_element(&mut self, h: &[u8], t: &Tree, i: usize, chosen: bool) -> usize {
        let x = &t.nodes[i];
        let tag = x.tag;
        let next = x.end();
        if self.pre {
            return self.in_code_block(h, t, i);
        }
        // The label of a code block in several languages, which says it once more.
        if next <= self.versions && tag != K_CODE {
            return next;
        }
        if tag == K_MATH {
            self.on_math(h, t, i);
            return next;
        }
        if x.is(W_SKIP) && tag != K_BUTTON && !(chosen && !x.is(W_RAW)) {
            return next;
        }
        let at = parse_attrs(h, x);
        if !chosen {
            if is_hidden(h, t, i, &at) || is_chrome(&self.place, h, t, i, &at) {
                return next;
            }
            // The button in the header of a table names its column or row.
            if tag == K_BUTTON && !(self.grid.th && self.out.len() == self.grid.from) && !button_reads(&mut self.place, h, t, i, self.heading) {
                return next;
            }
            // The cells of a table with a header are data, whatever they are called.
            if !(self.in_grid && self.grid.headed && self.flat == 0) && is_furniture(&self.place, h, t, i, &at) {
                self.dropped += t.nodes[i..next].iter().filter(|y| y.tag == 0).map(|y| prose_in(h, t, y)).sum::<usize>();
                return next;
            }
        }
        if tag == K_SPAN || x.is(W_FOREIGN) {
            return i + 1;
        }
        if at.role.on && tag != K_MAIN && tag != K_ARTICLE && at.role.of(h) == b"main" {
            self.place.in_main += 1;
            self.ends(next, Ending::Main);
        }
        match tag {
            K_DIV | K_P => return self.open_block(i, next, Ending::Block),
            K_A => return self.open_link(h, t, i, &at),
            _ if x.is(W_HEADING) => return self.open_heading(h, t, i, &at),
            K_LI => {
                self.open_item(next);
                return i + 1;
            }
            _ if x.is(W_LIST) => {
                if self.flat > 0 {
                    self.raise(SPACE);
                    return i + 1;
                }
                if self.lists.is_empty() {
                    self.raise(BLANK_LINE);
                } else if !self.marker.on && !self.apart() {
                    self.gap = LINE;
                }
                let ordered = tag == K_OL;
                self.lists.push(ListState { ordered, next: if ordered { first_number(h, x) } else { 0 }, begun: false, last: 0, sign: b'.' });
                self.ends(next, Ending::List);
                return i + 1;
            }
            K_STRONG | K_B => {
                // Headings are bold as they are.
                if !self.in_code && self.heading == 0 && !self.grid.th {
                    self.open_mark(MarkKind::Strong, i, next, 0);
                }
                return i + 1;
            }
            K_EM | K_I | K_DEL | K_S | K_STRIKE => {
                if !self.in_code {
                    self.open_mark(if tag == K_EM || tag == K_I { MarkKind::Emphasis } else { MarkKind::Struck }, i, next, 0);
                }
                return i + 1;
            }
            K_BR => {
                if self.in_code {
                    self.end_code_line();
                } else {
                    self.raise(match self.gap {
                        _ if self.in_link(i) => SPACE,
                        LINE.. => BLANK_LINE,
                        _ => LINE,
                    });
                }
                return i + 1;
            }
            K_IMG => {
                self.on_image(h, x, i);
                return i + 1;
            }
            K_FRAME => {
                self.on_frame(h, x, i);
                return i + 1;
            }
            K_PRE if self.flat == 0 && has_versions(h, t, i) => {
                self.versions = next;
                return self.open_block(i, next, Ending::Block);
            }
            K_PRE if self.flat == 0 => return self.open_pre(h, t, i),
            K_CODE if next <= self.versions => return self.open_pre(h, t, i),
            K_CODE | K_KBD | K_SAMP | K_TT | K_PRE => {
                if !self.in_code {
                    if tag == K_PRE {
                        self.raise(SPACE);
                    }
                    self.open_mark(MarkKind::Code, i, next, 0);
                    self.pre_cell = tag == K_PRE;
                    self.in_code = true;
                    self.flat += 1;
                }
                return i + 1;
            }
            K_HR => {
                self.raise(BLANK_LINE);
                if self.flat == 0 {
                    self.ready(0);
                    self.out.extend_from_slice(b"---");
                    self.raise(BLANK_LINE);
                }
                return i + 1;
            }
            K_BLOCKQUOTE if self.flat == 0 => {
                self.raise(BLANK_LINE);
                let prefix = self.deepen("> ");
                self.ends(next, Ending::Quote { prefix });
                return i + 1;
            }
            K_TABLE => return self.open_table(h, t, i, &at),
            K_TR if self.in_grid && self.flat == 0 => return self.open_row(t, i),
            _ if x.is(W_CELL) && self.in_grid && self.flat == 0 => return self.open_cell(h, i, x),
            K_MAIN | K_ARTICLE => {
                self.place.in_main += 1;
                return self.open_block(i, next, Ending::Main);
            }
            _ if x.is(W_BLOCK) => return self.open_block(i, next, Ending::Block),
            K_SUP | K_SUB => return self.on_raised(h, t, i),
            K_INPUT => {
                if self.marker.on && !at.href.on {
                    self.marker.task = task_state(h, x);
                }
            }
            // A browser puts quotes around one, and shows the reading of a word above it.
            K_Q => {
                self.put_text(b"\"", i);
                self.ends(next, Ending::Sign(b'"'));
            }
            K_RT if !(t.nodes[i - 1].tag == 0 && t.nodes[t.nodes[i - 1].parent()].tag == K_RP) => {
                self.put_text(b"(", i);
                self.ends(next, Ending::Sign(b')'));
            }
            _ => {}
        }
        i + 1
    }

    fn open_block(&mut self, i: usize, end: usize, ending: Ending) -> usize {
        self.raise(BLANK_LINE);
        self.ends(end, ending);
        i + 1
    }

    fn open_heading(&mut self, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> usize {
        let end = t.nodes[i].end();
        if self.flat > 0 {
            if self.in_grid && !self.grid.th {
                self.raise(SPACE);
                self.open_mark(MarkKind::Strong, i, end, 0);
            }
            return self.open_block(i, end, Ending::Block);
        }
        self.raise(BLANK_LINE);
        self.hashes = heading_level(t.nodes[i].tag);
        self.flat += 1;
        self.heading = i;
        self.ends(end, Ending::Heading);
        if at.label.on && reads_as_label(h, t, i) {
            self.put_decoded(h, at.label.s, at.label.e, i + 1);
            return end;
        }
        i + 1
    }

    fn open_pre(&mut self, h: &[u8], t: &Tree, i: usize) -> usize {
        self.raise(BLANK_LINE);
        self.pre = true;
        self.code.clear();
        self.label = 0;
        self.line_end = 0;
        let (s, next) = (t.nodes[i].after(), t.nodes[i].end());
        let e = t.nodes.get(next).map_or(h.len(), |x| x.at().max(s));
        self.hides = has_ci(&h[s..e], b"none") || has_ci(&h[s..e], b"hidden");
        self.only = only_code(h, t, i);
        self.ends(next, Ending::Pre { node: i });
        i + 1
    }

    /// Elements in a code block: only their text counts, and whether they stand on their own lines.
    fn in_code_block(&mut self, h: &[u8], t: &Tree, i: usize) -> usize {
        let x = &t.nodes[i];
        let next = x.end();
        if x.tag == K_BR {
            self.code.push(b'\n');
            return i + 1;
        }
        if x.is(W_SKIP) || x.tag == K_SVG {
            return next;
        }
        let class = node_attr(h, x, K_CLASS);
        let marks = if class.on { name_marks(&CLASSES, h, class) } else { 0 };
        if marks & N_GUTTER != 0 {
            return next;
        }
        if self.hides && x.tag != K_CODE && x.has_attrs() {
            let at = parse_attrs(h, x);
            if at.hidden || (at.style.on && style_hides(h, at.style)) {
                return next;
            }
        }
        if self.only > 0 && (next <= self.only || i >= t.nodes[self.only].end()) {
            if class.on && has(h, class, "lang") {
                self.label = i;
            }
            return next;
        }
        if x.is(W_BLOCK) {
            self.code_line = true;
            self.ends(next, Ending::Block);
        } else if marks & N_LINE != 0 {
            // Lines with nothing between them are put below each other by the page's style.
            if self.line_end == i && !self.code.is_empty() && (self.code.len() == self.line_from || last(&self.code) != b'\n') {
                self.code.push(b'\n');
            }
            self.line_end = next;
            self.line_from = self.code.len();
        }
        i + 1
    }

    fn open_link(&mut self, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> usize {
        let end = t.nodes[i].end();
        if self.in_code {
            return i + 1;
        }
        let mut href = std::mem::take(&mut self.spare);
        href.clear();
        let mut leads = push_abs_attr(&mut href, &self.site, h, at.href, true);
        let text = read_link_text(&mut self.place, h, t, i);
        // Of links to a place on the page, those that lead somewhere are kept. "#" and "#!" are for scripts.
        if leads && let Some(name) = place_on_page(&self.site, &href) {
            leads = self.site.same_page
                && !text.noise
                && !name.is_empty()
                && name != b"!"
                && !(self.heading > 0 && is_own_heading(&mut self.place, h, t, self.heading, name));
        }
        if !leads {
            self.spare = href;
            return if text.noise && at.href.on { end } else { i + 1 };
        }
        // Only table cells can put one link inside another. The outer one is given up, unless it is
        // written already.
        if let Some(j) = self.marks.iter().position(|m| m.kind == MarkKind::Link) {
            if self.marks[j].on {
                return i + 1;
            }
            self.marks.remove(j);
        }
        self.spare = std::mem::replace(&mut self.href, href);
        self.open_mark(MarkKind::Link, i, end, text.title);
        // Bold around nothing but the link goes inside it: "[**text**](url)" also counts when letters
        // stand right before and behind it.
        let mut p = self.marks.len() - 1;
        while p > 0 && !self.marks[p - 1].on && ends_with(h, t, end, t.nodes[self.marks[p - 1].node].end()) {
            self.marks.swap(p - 1, p);
            p -= 1;
        }
        i + 1
    }

    fn on_image(&mut self, h: &[u8], x: &Node, i: usize) {
        if self.in_code {
            return;
        }
        let mut u = Vec::new();
        let (src, alt) = image_source(h, x);
        if !push_abs(&mut u, &self.site, &src, false) {
            return;
        }
        self.ready_held(i);
        settle(&mut self.out);
        self.out.extend_from_slice(b"![");
        if alt.on {
            push_alt(&mut self.out, &value(h, alt), self.in_grid);
        }
        self.out.extend_from_slice(b"](");
        push_dest(&mut self.out, &u);
        self.out.push(b')');
        self.ours = self.out.len();
    }

    /// Writes a frame, which shows a page of its own, as a link to that.
    fn on_frame(&mut self, h: &[u8], x: &Node, i: usize) {
        let mut href = Vec::new();
        if !self.marks.is_empty() || !push_abs_attr(&mut href, &self.site, h, node_attr(h, x, K_SRC), false) {
            return;
        }
        let mut name = node_attr(h, x, K_TITLE);
        if name.e == name.s {
            name = node_attr(h, x, K_NAME);
        }
        self.raise(BLANK_LINE);
        self.href = href;
        self.open_mark(MarkKind::Link, i, x.end(), 0);
        if name.e > name.s {
            self.put_decoded(h, name.s, name.e, i)
        } else {
            self.put_text(b"frame", i)
        }
        self.raise(BLANK_LINE);
    }

    fn end_element(&mut self, h: &[u8], t: &Tree, ending: Ending) {
        match ending {
            Ending::Mark { node } => self.end_mark(node),
            Ending::Block if self.pre => self.code_line = true,
            Ending::Block => self.raise(BLANK_LINE),
            Ending::Main => {
                self.place.in_main -= 1;
                self.raise(BLANK_LINE);
            }
            Ending::Heading => {
                self.flat -= 1;
                self.heading = 0;
                self.hashes = 0;
                self.raise(BLANK_LINE);
            }
            Ending::List => {
                self.lists.pop();
                self.raise(BLANK_LINE);
            }
            Ending::Item { prefix } => {
                self.close_marks(0);
                self.end_line();
                let list = self.lists.last().copied().unwrap_or(ListState { ordered: false, next: 1, begun: true, last: 0, sign: b'.' });
                // One without text of its own has given its place to what is in it, or left none.
                if list.begun && list.last + 1 == list.next {
                    let sign = if list.ordered { list.sign } else { b'-' };
                    self.above = ListAbove { sign, listed: true, next: list.last + 1, from: 0, depth: prefix };
                }
                if self.marker.on && self.marker.at == prefix {
                    self.marker.on = false;
                }
                self.levels -= 1;
                self.shorten_prefix(prefix.min(self.prefix.len()));
                if self.gap == BLANK_LINE && !self.apart() {
                    self.gap = LINE;
                }
                self.raise(LINE);
            }
            Ending::Quote { prefix } => {
                self.close_marks(0);
                self.end_line();
                if self.above.depth > prefix {
                    self.above = ListAbove::default();
                }
                self.levels -= 1;
                self.shorten_prefix(prefix.min(self.prefix.len()));
                self.raise(BLANK_LINE);
            }
            Ending::Pre { node } => self.end_code(h, t, node),
            Ending::Table => {
                self.in_grid = false;
                self.raise(BLANK_LINE);
            }
            Ending::Row => self.end_row(),
            Ending::Sign(b) => self.put_text(&[b], 0),
            Ending::Cell { wide } => self.end_cell(wide),
        }
    }
}

/// The level of a heading from the key of its name: its second byte is the digit.
pub(super) fn heading_level(tag: u64) -> usize {
    (tag >> 8) as usize - 48
}

/// Writes a page. `place` says which rules apply, and `picks` what the caller wants of it.
pub(super) fn write_page(h: &[u8], t: &Tree, site: &Site, place: Place, picks: &Picks) -> Writer {
    let mut c = Writer {
        out: Vec::with_capacity((h.len() / 16 + 1024).min(1 << 20)),
        site: site.clone(),
        place,
        room: room_for(h),
        cut: false,
        gap: 0,
        low: 0,
        prefix: vec![],
        levels: 0,
        marker: Marker::default(),
        above: ListAbove::default(),
        line_at: DONE,
        line_depth: 0,
        line_under: false,
        hashes: 0,
        flat: 0,
        heading: 0,
        in_code: false,
        pre_cell: false,
        marks: vec![],
        href: vec![],
        spare: vec![],
        closed: vec![],
        closed_at: 0,
        span_from: 0,
        span_ticks: 0,
        span_end: 0,
        ours: 0,
        ours_before: 0,
        angle_at: 0,
        angle_end: 0,
        link_at: 0,
        lead_end: 0,
        hold: false,
        live: vec![],
        lists: vec![],
        pre: false,
        code: vec![],
        code_line: false,
        hides: false,
        only: 0,
        label: 0,
        line_end: 0,
        line_from: 0,
        versions: 0,
        grid: Grid::default(),
        in_grid: false,
        dropped: 0,
    };
    let n = t.nodes.len();
    let (mut i, mut inside) = (1, 0);
    while i < n {
        while let Some((_, ending)) = c.live.pop_if(|x| x.0 <= i) {
            c.end_element(h, t, ending);
        }
        if c.out.len() > c.room {
            c.cut = true;
            break;
        }
        let x = &t.nodes[i];
        if picks.is_out(i) {
            i = x.end();
            continue;
        }
        let chosen = picks.is_chosen(i);
        if !picks.include.is_empty() && i >= inside {
            if !chosen {
                if x.tag == K_TEMPLATE || x.tag == K_HEAD || x.is(W_RAW) {
                    i = x.end();
                    continue;
                }
                if x.tag == K_MAIN || x.tag == K_ARTICLE || (x.has_attrs() && node_attr(h, x, K_ROLE).of(h) == b"main") {
                    c.place.in_main += 1;
                    c.ends(x.end(), Ending::Main);
                }
                i += 1;
                continue;
            }
            inside = x.end();
            c.raise(BLANK_LINE);
        }
        if x.tag == 0 {
            c.on_text(h, x.at(), x.after(), i);
            i += 1;
        } else {
            i = c.on_element(h, t, i, chosen);
        }
    }
    while let Some((_, ending)) = c.live.pop() {
        c.end_element(h, t, ending);
    }
    c.end_line();
    c
}
