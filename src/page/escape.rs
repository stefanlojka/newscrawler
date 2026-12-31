//! Text between our own Markdown: what in it would be read as Markdown or HTML, and where a mark
//! for bold or italics has to stand to count as one.

use super::links::settle;
use super::markdown::*;
use super::*;

/// What stands next to a mark, as CommonMark sees it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Blank,
    Sign,
    Letter,
}

/// Ranges of characters from U+00A1 that are punctuation or symbols.
const SIGNS: [(u32, u32); 34] = [
    (0xa1, 0xa9),
    (0xab, 0xb1),
    (0xb4, 0xb4),
    (0xb6, 0xb8),
    (0xbb, 0xbb),
    (0xbf, 0xbf),
    (0xd7, 0xd7),
    (0xf7, 0xf7),
    (0x5be, 0x5be),
    (0x5c0, 0x5c0),
    (0x5c3, 0x5c3),
    (0x5f3, 0x5f4),
    (0x60c, 0x60c),
    (0x61b, 0x61b),
    (0x61f, 0x61f),
    (0x66a, 0x66d),
    (0x6d4, 0x6d4),
    (0x964, 0x965),
    (0x2010, 0x2027),
    (0x2030, 0x205e),
    (0x20a0, 0x20cf),
    (0x2190, 0x245f),
    (0x2500, 0x2bff),
    (0x2e00, 0x2e7f),
    (0x3001, 0x3003),
    (0x3008, 0x3020),
    (0x3030, 0x303f),
    (0x30fb, 0x30fb),
    (0xfe10, 0xfe6b),
    (0xff01, 0xff0f),
    (0xff1a, 0xff20),
    (0xff3b, 0xff40),
    (0xff5b, 0xff65),
    (0x1f000, 0x1faff),
];

pub(super) fn side_of(ch: u32) -> Side {
    if ch < 128 {
        let b = ch as u8;
        return if b <= b' ' {
            Side::Blank
        } else if b.is_ascii_alphanumeric() {
            Side::Letter
        } else {
            Side::Sign
        };
    }
    if matches!(ch, 0xa0 | 0x1680 | 0x2000..=0x200a | 0x202f | 0x205f | 0x3000) {
        return Side::Blank;
    }
    if SIGNS.iter().any(|&(from, to)| (from..=to).contains(&ch)) { Side::Sign } else { Side::Letter }
}

/// The character that starts at `i`, and its length.
pub(super) fn char_at(h: &[u8], i: usize) -> (u32, usize) {
    let b = u32::from(h[i]);
    let n = match b {
        0..0xc0 => 1,
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        _ => 4,
    };
    if n == 1 || i + n > h.len() {
        return (b, 1);
    }
    let first = b & [0x1f, 0xf, 7][n - 2];
    (h[i + 1..i + n].iter().fold(first, |ch, &x| ch << 6 | u32::from(x & 0x3f)), n)
}

/// The character that ends at `e`, and its length.
pub(super) fn char_before(b: &[u8], e: usize) -> (u32, usize) {
    if e == 0 {
        return (10, 0);
    }
    let mut s = e - 1;
    while s > 0 && e - s < 4 && b[s] & 0xc0 == 0x80 {
        s -= 1;
    }
    char_at(&b[s..e], 0)
}

/// Moves `out[at..]` behind `sign`.
pub(super) fn put_before(out: &mut Vec<u8>, at: usize, sign: &str) {
    let rest = out.split_off(at);
    if last(out) == b'\\' {
        settle(out);
    }
    out.extend_from_slice(sign.as_bytes());
    out.extend_from_slice(&rest);
}

/// Pushes a backslash that is one, whatever stands before it.
pub(super) fn push_escape(t: &mut Vec<u8>) {
    if last(t) == b'\\' {
        settle(t);
    }
    t.push(b'\\');
}

/// Keeps a link at the start of a line from being the address of a reference, as in "[`]:`](/a)". A
/// backslash would end the link and a blank would not help.
pub(super) const NO_REFERENCE: &str = "\u{200b}";

/// Whether marks are of both kinds: stars and tildes side by side are punctuation to each other.
fn mixed(marks: &[ClosedMark]) -> bool {
    let struck = marks.iter().filter(|m| m.kind == MarkKind::Struck).count();
    struck > 0 && struck < marks.len()
}

/// Whether the stars around `at` are three.
fn three_at(out: &[u8], at: usize) -> bool {
    let (mut s, mut e) = (at, at);
    while s > 0 && at - s < 3 && out[s - 1] == b'*' {
        s -= 1;
    }
    while e < out.len() && e - s < 3 && out[e] == b'*' {
        e += 1;
    }
    e - s >= 3
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TagStart {
    No,
    Yes,
    Open,
}

/// Whether the `<` at `i` could start a tag, a comment or an address in angle brackets. At the
/// end of a text the next one decides.
pub(super) fn opens_tag(h: &[u8], i: usize) -> TagStart {
    let mut j = i + 1;
    if j == h.len() {
        return TagStart::Open;
    }
    if matches!(h[j], b'/' | b'!' | b'?') {
        return TagStart::Yes;
    }
    if !is_alpha(h[j]) {
        return TagStart::No;
    }
    while j < h.len() && (is_name_byte(h[j]) || h[j] == b'.' || h[j] == b'+') {
        if h[j] == b':' {
            return TagStart::Yes;
        }
        j += 1;
    }
    if j == h.len() {
        TagStart::Open
    } else if matches!(h[j], b'>' | b'/' | b'@') || side_of(char_at(h, j).0) == Side::Blank {
        TagStart::Yes
    } else {
        TagStart::No
    }
}

/// Whether the backticks in a text pair up to inline code there. Others are escaped.
fn ticks_pair(h: &[u8]) -> bool {
    let (mut size, mut runs, mut i) = (0, 0, 0);
    loop {
        i = find_byte(h, i, h.len(), b'`');
        if i == h.len() {
            break;
        }
        let s = i;
        while i < h.len() && h[i] == b'`' {
            i += 1;
        }
        if (runs > 0 && i - s != size) || (s > 0 && h[s - 1] == b'\\') {
            return false;
        }
        size = i - s;
        runs += 1;
    }
    // A block of code cannot start in a text.
    runs % 2 == 0 && size < 3
}

/// Where a text at the start of a line needs a backslash, so as not to be something else than a
/// paragraph: a heading, a block of code or the address of a reference, and right below other text
/// (`under`) also what makes a heading or the header of a table of that. What reads the same either
/// way, as a quote or an item does, stays as it is. Returns the length of the text when there is no
/// such place, and whether it is nothing but the signs of quotes and items.
pub(super) fn block_at(h: &[u8], under: bool) -> (usize, bool) {
    let n = h.len();
    let at_if = |yes: bool, i: usize| (if yes { i } else { n }, false);
    let mut i = 0;
    let mut below = under;
    while i < n {
        let b = h[i];
        let mut j = i + 1;
        match b {
            b'#' => {
                while j < n && h[j] == b'#' {
                    j += 1;
                }
                return at_if(j - i <= 6 && (j == n || h[j] == b' '), i);
            }
            b'~' => return at_if(h[i..].starts_with(b"~~~"), i),
            b'[' => {
                while j < n && h[j] != b'[' && h[j] != b']' {
                    j += if h[j] == b'\\' { 2 } else { 1 };
                }
                return at_if(j + 1 < n && h[j] == b']' && h[j + 1] == b':', i);
            }
            _ => {}
        }
        if below && matches!(b, b'-' | b'=' | b'|' | b':') && h[i..].iter().all(|x| matches!(x, b'-' | b'=' | b'|' | b':' | b' ')) {
            return (i, false);
        }
        if b.is_ascii_digit() {
            while j < n && j - i < 10 && h[j].is_ascii_digit() {
                j += 1;
            }
            if j == n || (h[j] != b'.' && h[j] != b')') {
                return (n, false);
            }
            j += 1;
        } else if !matches!(b, b'>' | b'-' | b'+' | b'*') {
            return (n, false);
        }
        if j < n && b != b'>' && h[j] != b' ' {
            return (n, false);
        }
        while j < n && h[j] == b' ' {
            j += 1;
        }
        i = j;
        below = false;
    }
    (n, true)
}

/// Whether nothing but the signs of quotes and items stands before `i` on its line.
fn starts_at(out: &[u8], i: usize) -> bool {
    let mut s = i;
    while s > 0 && i - s < 64 && out[s - 1] != b'\n' {
        s -= 1;
    }
    block_at(out[s..i].trim_ascii(), false).1
}

/// Whether the last "[" before `e` starts its line, so that a "]:" would make a reference of it.
fn in_label(out: &[u8], e: usize) -> bool {
    let from = e.saturating_sub(1000);
    out[from..e].iter().rposition(|&b| b == b'[').is_some_and(|i| starts_at(out, from + i))
}

/// Whether every square bracket in `h` has its partner there too. With `code`, what stands between
/// backticks does not count.
pub(super) fn balanced(h: &[u8], code: bool) -> bool {
    let mut open = 0usize;
    let mut inside = false;
    for (i, &b) in h.iter().enumerate() {
        if code && b == b'`' && (i == 0 || h[i - 1] != b'`') {
            inside = !inside;
        }
        if inside {
            continue;
        }
        if b == b'[' {
            open += 1;
        } else if b == b']' {
            if open == 0 {
                return false;
            }
            open -= 1;
        }
    }
    open == 0
}

impl Writer {
    /// Takes a mark of `n` bytes out before `from`. What it kept apart may not become a link, an
    /// image or the start of a block.
    fn take_out(&mut self, from: usize, n: usize) {
        let rest = self.out.split_off(from);
        self.out.truncate(from - n);
        if !rest.is_empty() {
            let l = last(&self.out);
            if l == b'*' && rest[0] == b'*' && !self.opens_at(from - n) {
                // The end of bold and the start of more: it goes on.
                let before = self.out.iter().rev().take(3).take_while(|&&b| b == b'*').count();
                let mut after = rest.iter().take(3).take_while(|&&b| b == b'*').count();
                if before == after {
                    self.out.truncate(self.out.len() - before);
                } else {
                    self.out.push(b' ');
                    after = 0;
                }
                self.out.extend_from_slice(&rest[after..]);
                self.ours = self.ours.min(self.out.len());
                return;
            }
            let link = rest[0] == b'[' && find(&rest, 0, rest.len(), "](") < rest.len();
            if l == b'!' && link {
                self.out.pop();
                push_escape(&mut self.out);
                self.out.push(b'!');
            } else if l == b'`' && rest[0] == b'`' {
                self.out.push(b' ');
            } else if l == b']' && matches!(rest[0], b'(' | b':') {
                push_escape(&mut self.out);
            }
            let mut at = if l == 0 || is_ws(l) { block_at(&rest, true).0 } else { rest.len() };
            if at < rest.len() && !starts_at(&self.out, self.out.len()) {
                at = rest.len();
            }
            self.out.extend_from_slice(&rest[..at]);
            if at < rest.len() {
                self.out.extend_from_slice(if link { NO_REFERENCE } else { "\\" }.as_bytes());
            }
            self.out.extend_from_slice(&rest[at..]);
        }
        self.ours = self.ours.min(self.out.len());
    }

    /// Whether the text of a mark starts at `at`, open or just closed.
    fn opens_at(&self, at: usize) -> bool {
        self.marks.iter().any(|m| m.on && m.from == at) || self.closed.iter().any(|m| m.from == at)
    }

    /// Closes bold, italics or struck text. Blanks and stars at its end stay behind the mark, as a mark
    /// after a blank closes nothing, and what holds nothing else gets none.
    pub(super) fn close_emphasis(&mut self, m: InlineMark) {
        let sign = sign_of(m.kind);
        let low = m.from.max(self.ours);
        let mut at = self.out.len();
        while at > low {
            let (ch, n) = char_before(&self.out, at);
            let star = ch == u32::from(b'*');
            if !star && side_of(ch) != Side::Blank {
                break;
            }
            at -= n;
            if star && at > low && self.out[at - 1] == b'\\' {
                at -= 1;
            }
        }
        if at <= m.from {
            return self.take_out(m.from, sign.len());
        }
        let whole = at == self.out.len();
        if !whole || self.closed_at != at {
            self.closed.clear();
            self.ours_before = self.ours;
        }
        let before = self.out.len();
        put_before(&mut self.out, at, sign);
        self.ours = at + (self.out.len() - before);
        if !whole {
            return;
        }
        self.ours = self.out.len();
        self.closed.push(ClosedMark { kind: m.kind, from: m.from });
        self.closed_at = self.out.len();
    }

    /// How long the marks that closed last are together, when nothing has come since.
    pub(super) fn closed_len(&self) -> usize {
        if self.closed_at != self.out.len() || self.gap > 0 {
            return 0;
        }
        self.closed.iter().map(|m| sign_of(m.kind).len()).sum()
    }

    /// The character before the marks that closed last.
    fn before_closed(&self) -> u32 {
        char_before(&self.out, self.out.len() - self.closed_len()).0
    }

    /// Whether the marks that closed last do not count when a letter comes next.
    fn closing_fails(&self, h: &[u8], at: usize) -> bool {
        if self.closed_len() == 0 || side_of(char_at(h, at).0) != Side::Letter {
            return false;
        }
        mixed(&self.closed) || side_of(self.before_closed()) == Side::Sign
    }

    /// Marks that closed behind punctuation count for nothing when a letter comes next, as in
    /// "**Note:**text". The punctuation goes behind them, or they go.
    fn mend_closing(&mut self) {
        let e = self.out.len() - self.closed_len();
        let low = self.closed.iter().map(|m| m.from).fold(self.ours_before, usize::max);
        let mut at = e;
        while at > low {
            let (ch, n) = char_before(&self.out, at);
            if side_of(ch) != Side::Sign || (at - n > low && self.out[at - n - 1] == b'\\') {
                break;
            }
            at -= n;
        }
        // A "<" at the end meets the next text now.
        let angle = if self.angle_end == e { e - e.min(self.angle_at) } else { 0 };
        let closed = std::mem::take(&mut self.closed);
        let moves = at > low && side_of(char_before(&self.out, at).0) == Side::Letter && !mixed(&closed);
        if moves {
            let tail = self.out[at..e].to_vec();
            self.out.truncate(at);
            for m in &closed {
                self.out.extend_from_slice(sign_of(m.kind).as_bytes());
            }
            self.out.extend_from_slice(&tail);
        } else {
            self.out.truncate(e);
            self.closed = closed;
            for i in 0..self.closed.len() {
                let m = self.closed[i];
                self.take_out(m.from, sign_of(m.kind).len());
            }
            self.closed.clear();
        }
        self.closed_at = 0;
        self.ours = self.out.len();
        self.angle_end = if angle > 0 { self.out.len() } else { 0 };
        self.angle_at = self.out.len() - angle;
    }

    /// Whether the first of the marks to open would run into the ones that have just closed: stars of
    /// two kinds side by side are told apart by nobody.
    fn runs_together(&self, kinds: &[ClosedMark]) -> bool {
        if self.closed_len() == 0 {
            return false;
        }
        for (m, c) in kinds.iter().zip(self.closed.iter().rev()) {
            if c.kind != m.kind {
                return c.kind != MarkKind::Struck && m.kind != MarkKind::Struck;
            }
        }
        false
    }

    /// Whether a link or code inside the mark `j` is open already, so that the mark has to wait.
    pub(super) fn around_open(&self, j: usize) -> bool {
        self.marks[j + 1..].iter().any(|m| m.on)
    }

    /// Whether what is open began with three stars. One or two more right behind a word would close a
    /// part of them.
    fn in_three(&self) -> bool {
        self.marks.iter().any(|m| m.on && !matches!(m.kind, MarkKind::Link | MarkKind::Code) && three_at(&self.out, m.from))
            || (self.closed_len() > 0 && self.closed.iter().any(|m| three_at(&self.out, m.from)))
    }

    /// Gets bold and italics ready for the word `h[w..e]` of node `at`: a mark opens only before a
    /// letter, or behind a blank or punctuation. Returns where the text goes on that they may open for.
    /// `block` is where a word that would start a block needs a backslash.
    pub(super) fn before_marks(&mut self, h: &[u8], w: usize, e: usize, at: usize, block: usize) -> usize {
        let mut kinds = Vec::new();
        // Whether a link or code opens too: around the marks, or inside them.
        let (mut outer, mut inner) = (false, false);
        for (j, m) in self.marks.iter().enumerate() {
            // Those that are open close at the end of a line.
            if (m.on && self.gap < LINE) || m.spent || at < m.waits {
                continue;
            }
            if !matches!(m.kind, MarkKind::Link | MarkKind::Code) {
                if self.gap < LINE && self.around_open(j) {
                    continue;
                }
                kinds.push(ClosedMark { kind: m.kind, from: 0 });
            } else if kinds.is_empty() {
                outer = true;
            } else {
                inner = true;
            }
        }
        if !outer && !inner && self.closing_fails(h, w) {
            self.mend_closing();
        }
        if kinds.is_empty() {
            return w;
        }
        // A mark that has just closed and one that opens here count as one.
        let side = if outer || self.gap > 0 { Side::Blank } else { side_of(self.before_closed()) };
        let tight = side == Side::Letter;
        // The stars of a "*args" in italics, or right before them.
        let signs = matches!(h[w], b'*' | b'~') || (self.gap == 0 && !outer && self.closed_at != self.out.len() && matches!(last(&self.out), b'*' | b'~'));
        let mut to = w;
        if signs || (!outer && self.runs_together(&kinds)) || (tight && (inner || mixed(&kinds))) || ((side != Side::Blank || mixed(&kinds)) && self.in_three())
        {
            to = e;
        } else {
            while to < e {
                let (ch, n) = char_at(h, to);
                let next = side_of(ch);
                if next == Side::Letter || (next == Side::Sign && !tight && ch != u32::from(b'*') && ch != u32::from(b'~')) {
                    break;
                }
                to = (to + n).min(e);
            }
        }
        if to == w {
            return w;
        }
        self.ready_held(at);
        self.push_word(h, w, to, block);
        to
    }

    /// Writes the word `h[w..e]`, with a backslash at `block` when nothing stands before it on its line.
    pub(super) fn push_word(&mut self, h: &[u8], w: usize, e: usize, block: usize) {
        let to = if block >= w && block < e && self.starts_line() { block } else { e };
        self.out.extend_from_slice(&h[w..to]);
        if to < e {
            self.out.push(b'\\');
            self.out.extend_from_slice(&h[to..e]);
        }
    }

    /// Whether the stars in a text could end the bold or italics it is in. A name such as "*args" that is
    /// all there is stays outside of them.
    fn ends_marks(&self, h: &[u8], at: usize) -> bool {
        let word = h.trim_ascii();
        let name = word.first() == Some(&b'*') && !word.iter().any(|&b| is_ws(b));
        self.marks.iter().any(|m| matches!(m.kind, MarkKind::Strong | MarkKind::Emphasis) && !m.spent && at >= m.waits && (m.on || !name))
    }

    /// Text on its way to [`Writer::words`], with a backslash before what would be read as Markdown or HTML:
    /// tags, backticks without a partner, the end of a link. Inside a link, brackets that have no
    /// partner get one too; balanced ones stay, as `[Talk [video]](url)` is a link. Stars get one in
    /// bold and italics, where they would end them. Elsewhere they and underscores stay as they are, for
    /// the sake of those who read the Markdown itself.
    pub(super) fn put_text(&mut self, h: &[u8], at: usize) {
        let n = h.len();
        if n == 0 {
            return;
        }
        let plain = !self.in_code;
        let bars = self.in_grid && h.contains(&b'|');
        let linked = plain && self.in_link(at);
        let starred = plain && !self.marks.is_empty() && h.contains(&b'*') && self.ends_marks(h, at);
        // "](", "]:" and "~~~" may also come from two texts.
        let mut split = false;
        if self.gap == 0 && plain && matches!(h[0], b'(' | b':' | b'~') {
            let e = self.out.len() - self.closed_len();
            split =
                if h[0] == b'~' { last(&self.out) == b'~' } else { char_before(&self.out, e).0 == u32::from(b']') && (h[0] == b'(' || in_label(&self.out, e)) };
        }
        if !bars && !split && !starred && (!plain || find_byte3(h, 0, n, b'<', b'`', b']') == n) && !(linked && h.contains(&b'[')) {
            return self.words(h, at);
        }
        let mut t = Vec::with_capacity(n + 8);
        if !plain {
            for &b in h {
                if b == b'|' {
                    push_escape(&mut t);
                }
                t.push(b);
            }
            return self.words(&t, at);
        }
        if self.gap == 0 && last(&self.out) == b'\\' {
            settle(&mut self.out);
        }
        if split {
            t.push(b'\\');
        }
        let pair = ticks_pair(h) && !(h[0] == b'`' && self.gap == 0 && self.before_closed() == u32::from(b'`'));
        let keep = linked && balanced(h, pair);
        let mut inside = false;
        let mut open = 0;
        for i in 0..n {
            let b = h[i];
            match b {
                b'`' => {
                    if !pair {
                        push_escape(&mut t);
                    } else if i == 0 || h[i - 1] != b'`' {
                        inside = !inside;
                    }
                }
                b'|' => {
                    if bars {
                        push_escape(&mut t);
                    }
                }
                _ if inside => {}
                b'*' => {
                    let blank_before = if i == 0 { self.gap > 0 } else { is_ws(h[i - 1]) };
                    if starred && !(blank_before && i + 1 < n && is_ws(h[i + 1])) {
                        push_escape(&mut t);
                    }
                }
                b'<' => {
                    let start = opens_tag(h, i);
                    // "<div" alone on a line starts HTML as well.
                    let alone = start == TagStart::Open && i + 1 < n && block_at(h[..i].trim_ascii(), false).1;
                    if start == TagStart::Yes || alone {
                        push_escape(&mut t);
                    } else if start == TagStart::Open {
                        open = n - i;
                    }
                }
                b'[' | b']' if linked => {
                    if !keep {
                        push_escape(&mut t);
                    } else if last(&t) == b'\\' {
                        settle(&mut t);
                    }
                }
                b']' if h.get(i + 1) == Some(&b':') && !h[..i].contains(&b'[') && in_label(&self.out, self.out.len()) => push_escape(&mut t),
                _ => {}
            }
            t.push(b);
            if b == b']' && !inside && h.get(i + 1) == Some(&b'(') {
                t.push(b'\\');
            }
        }
        let before_words = self.out.len();
        self.words(&t, at);
        if open > 0
            && let Some(rel) = self.out[before_words..].iter().rposition(|&b| b == b'<')
        {
            self.angle_at = before_words + rel;
            self.angle_end = self.out.len();
        }
    }
}
