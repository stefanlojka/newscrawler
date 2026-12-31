//! CSS selectors for includeTags and excludeTags. Every selector on a list is matched in one walk
//! over the tree, so that neither a page nor a selector can make it slow.

use super::tree::*;
use super::*;
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Match {
    Present,
    Equal,
    Word,
    Dash,
    Start,
    End,
    Within,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Relation {
    None,
    Inside,
    Child,
    Next,
    After,
}

/// One condition on an element.
#[derive(Clone, Debug)]
enum Test {
    Id(String),
    Class(String),
    Attribute {
        name: u64,
        how: Match,
        value: String,
        any_case: bool,
    },
    /// `step * n + offset`, counted from the first or the last, over all siblings or its own kind.
    Nth {
        step: i64,
        offset: i64,
        from_end: bool,
        of_type: bool,
    },
    Empty,
    Root,
    /// Whether one of the alternatives holds is `want`.
    OneOf {
        of: Vec<Compound>,
        want: bool,
    },
}

/// What is asked of one element: `tag` 0 is any.
#[derive(Clone, Default, Debug)]
struct Compound {
    tag: u64,
    tests: Vec<Test>,
}

/// A compound, and how it stands to the one before it. `last` ends a selector.
#[derive(Clone, Debug)]
struct Part {
    relation: Relation,
    want: Compound,
    last: bool,
}

/// Up to 64 parts: one bit each in what is known about an element.
#[derive(Clone, Default, Debug)]
pub struct Selectors {
    parts: Vec<Part>,
    /// Whether siblings are counted, and those of the same kind.
    counts: bool,
    kinds: bool,
    /// Whether any selector in this chunk checks `id` or `class`.
    uses_id: bool,
    uses_class: bool,
}

/// A selector that cannot be used, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadSelector {
    pub selector: String,
    pub why: String,
}

const PARTS_MAX: usize = 64;
const SELECTORS_MAX: usize = 1000;
const NESTING_MAX: usize = 4;

/// Reads the selectors of includeTags or excludeTags.
pub fn read_selectors<S: AsRef<str>>(list: &[S]) -> Result<Vec<Selectors>, BadSelector> {
    let mut out = Vec::new();
    let mut now = Selectors::default();
    let mut seen = 0;
    for text in list {
        let mut p = Reader { text: text.as_ref(), t: text.as_ref().as_bytes(), at: 0, counts: false, kinds: false, uses_id: false, uses_class: false };
        p.blanks();
        if p.done() {
            continue;
        }
        loop {
            seen += 1;
            if seen > SELECTORS_MAX {
                return Err(p.bad(format!("there are more than {SELECTORS_MAX} selectors")));
            }
            let parts = p.complex()?;
            if parts.len() > PARTS_MAX {
                return Err(p.bad(format!("it has more than {PARTS_MAX} parts")));
            }
            if now.parts.len() + parts.len() > PARTS_MAX {
                out.push(std::mem::take(&mut now));
            }
            now.parts.extend(parts);
            now.counts |= p.counts;
            now.kinds |= p.kinds;
            now.uses_id |= p.uses_id;
            now.uses_class |= p.uses_class;
            if p.done() {
                break;
            }
            p.at += 1;
            p.blanks();
        }
    }
    if !now.parts.is_empty() {
        out.push(now);
    }
    Ok(out)
}

struct Reader<'a> {
    text: &'a str,
    t: &'a [u8],
    at: usize,
    counts: bool,
    kinds: bool,
    uses_id: bool,
    uses_class: bool,
}

fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80
}

type Read<T> = Result<T, BadSelector>;

impl Reader<'_> {
    fn bad(&self, why: impl Into<String>) -> BadSelector {
        let t = self.text;
        let selector = if t.len() > 200 { format!("{}...", &t[..t.floor_char_boundary(200)]) } else { t.to_owned() };
        BadSelector { selector, why: why.into() }
    }

    fn unexpected(&self) -> BadSelector {
        let c = self.text.get(self.at..).and_then(|r| r.chars().next()).unwrap_or('\u{fffd}');
        self.bad(format!("'{c}' is not expected there"))
    }

    fn done(&self) -> bool {
        self.at >= self.t.len()
    }

    /// The byte at the reader, or 0 at the end.
    fn peek(&self) -> u8 {
        self.t.get(self.at).copied().unwrap_or(0)
    }

    fn blanks(&mut self) {
        while self.at < self.t.len() && is_ws(self.t[self.at]) {
            self.at += 1;
        }
    }

    fn take(&mut self, b: u8) -> bool {
        let is = !self.done() && self.peek() == b;
        self.at += usize::from(is);
        is
    }

    /// A name, with its escapes undone: `md\:flex`, `\31 23`.
    fn name(&mut self) -> Read<String> {
        let mut out = Vec::new();
        while !self.done() {
            let b = self.peek();
            if name_byte(b) {
                out.push(b);
                self.at += 1;
                continue;
            }
            if b != b'\\' || self.at + 1 >= self.t.len() {
                break;
            }
            self.at += 1;
            let (mut code, mut digits) = (0, 0);
            while digits < 6
                && let Some(v) = (self.peek() as char).to_digit(16)
            {
                code = code * 16 + v;
                digits += 1;
                self.at += 1;
            }
            if digits > 0 {
                let c = if code == 0 { '\u{fffd}' } else { char::from_u32(code).unwrap_or('\u{fffd}') };
                push_char(&mut out, c);
                if !self.done() && is_ws(self.peek()) {
                    self.at += 1;
                }
            } else {
                out.push(self.peek());
                self.at += 1;
            }
        }
        if out.is_empty() { Err(self.bad("a name is missing")) } else { Ok(text_of(out)) }
    }

    /// A selector up to a comma or the end.
    fn complex(&mut self) -> Read<Vec<Part>> {
        let mut out = Vec::new();
        let mut relation = Relation::None;
        loop {
            let want = self.compound(0)?;
            out.push(Part { relation, want, last: false });
            let from = self.at;
            self.blanks();
            if self.done() || self.peek() == b',' {
                break;
            }
            relation = match self.peek() {
                b'>' => Relation::Child,
                b'+' => Relation::Next,
                b'~' => Relation::After,
                _ => Relation::Inside,
            };
            if relation != Relation::Inside {
                self.at += 1;
            } else if self.at == from {
                return Err(self.unexpected());
            }
            self.blanks();
        }
        if let Some(p) = out.last_mut() {
            p.last = true;
        }
        Ok(out)
    }

    fn compound(&mut self, depth: usize) -> Read<Compound> {
        let mut c = Compound::default();
        let from = self.at;
        if !self.take(b'*') && (name_byte(self.peek()) || self.peek() == b'\\') {
            c.tag = k(&self.name()?);
        }
        loop {
            let b = self.peek();
            if !matches!(b, b'#' | b'.' | b'[' | b':') {
                break;
            }
            self.at += 1;
            c.tests.push(match b {
                b'#' => {
                    self.uses_id = true;
                    Test::Id(self.name()?)
                }
                b'.' => {
                    self.uses_class = true;
                    Test::Class(self.name()?)
                }
                b'[' => self.attribute()?,
                _ => self.pseudo(depth)?,
            });
        }
        if self.at == from {
            return Err(if self.done() { self.bad("it ends too early") } else { self.unexpected() });
        }
        Ok(c)
    }

    fn attribute(&mut self) -> Read<Test> {
        self.blanks();
        let name = k(&self.name()?);
        self.blanks();
        if self.take(b']') {
            return Ok(Test::Attribute { name, how: Match::Present, value: String::new(), any_case: false });
        }
        let how = match self.peek() {
            b'~' => Match::Word,
            b'|' => Match::Dash,
            b'^' => Match::Start,
            b'$' => Match::End,
            b'*' => Match::Within,
            _ => Match::Equal,
        };
        if how != Match::Equal {
            self.at += 1;
        }
        if !self.take(b'=') {
            return Err(self.bad("an attribute test needs '='"));
        }
        self.blanks();
        let q = self.peek();
        let value = if q == b'"' || q == b'\'' {
            self.at += 1;
            let mut out = Vec::new();
            let mut closed = false;
            while !self.done() {
                let ch = self.peek();
                if ch == q {
                    self.at += 1;
                    closed = true;
                    break;
                }
                if ch == b'\\' && self.at + 1 < self.t.len() {
                    self.at += 1;
                    out.push(self.peek());
                    self.at += 1;
                    continue;
                }
                out.push(ch);
                self.at += 1;
            }
            if !closed {
                return Err(self.bad("a quote is not closed"));
            }
            String::from_utf8_lossy(&out).into_owned()
        } else {
            self.name()?
        };
        self.blanks();
        let any_case = self.take(b'i') || self.take(b'I');
        if !any_case {
            let _ = self.take(b's') || self.take(b'S');
        }
        self.blanks();
        if !self.take(b']') {
            return Err(self.bad("a ']' is missing"));
        }
        let value = if any_case && how == Match::Within { value.to_lowercase() } else { value };
        Ok(Test::Attribute { name, how, value, any_case })
    }

    fn pseudo(&mut self, depth: usize) -> Read<Test> {
        let name = self.name()?.to_lowercase();
        let end = |from_end, of_type| Test::Nth { step: 0, offset: 1, from_end, of_type };
        match name.as_str() {
            "first-child" | "last-child" => {
                self.counts = true;
                return Ok(end(name == "last-child", false));
            }
            "first-of-type" | "last-of-type" => {
                self.kinds = true;
                return Ok(end(name == "last-of-type", true));
            }
            "empty" => return Ok(Test::Empty),
            "root" => return Ok(Test::Root),
            _ => {}
        }
        if !self.take(b'(') {
            return Err(self.bad(format!("':{name}' is not supported")));
        }
        let asked = match name.as_str() {
            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                let of_type = name.ends_with("of-type");
                if of_type {
                    self.kinds = true
                } else {
                    self.counts = true
                }
                let (step, offset) = self.every()?;
                Test::Nth { step, offset, from_end: name.contains("last"), of_type }
            }
            "not" | "is" | "where" => {
                if depth >= NESTING_MAX {
                    return Err(self.bad("its brackets are nested too deep"));
                }
                let mut of = Vec::new();
                loop {
                    self.blanks();
                    of.push(self.compound(depth + 1)?);
                    self.blanks();
                    if !self.take(b',') {
                        break;
                    }
                }
                Test::OneOf { of, want: name != "not" }
            }
            _ => return Err(self.bad(format!("':{name}()' is not supported"))),
        };
        self.blanks();
        if self.take(b')') { Ok(asked) } else { Err(self.bad("a ')' is missing")) }
    }

    /// `odd`, `even`, `3`, `2n+1`, `-n + 3`.
    fn every(&mut self) -> Read<(i64, i64)> {
        self.blanks();
        let e = find_byte(self.t, self.at, self.t.len(), b')');
        let raw = &self.t[self.at..e];
        self.at = e;
        // Reject missing +/- sign separated by whitespace, e.g. `2n 1`.
        if let Some(n_pos) = raw.iter().position(|&b| b == b'n' || b == b'N') {
            let after_n = raw[n_pos + 1..].trim_ascii_start();
            if !after_n.is_empty() && !matches!(after_n[0], b'+' | b'-') {
                return Err(self.bad(format!("'{}' is not a rule", String::from_utf8_lossy(raw.trim_ascii()))));
            }
        }
        let s = text_of(raw.iter().filter(|&&b| !is_ws(b)).map(u8::to_ascii_lowercase).collect());
        if s == "odd" {
            return Ok((2, 1));
        }
        if s == "even" {
            return Ok((2, 0));
        }
        let Some((step, rest)) = s.split_once('n') else {
            return small_number(&s).map(|n| (0, n)).ok_or_else(|| self.bad(format!("'{s}' is not a number")));
        };
        let step = match step {
            "" | "+" => Some(1),
            "-" => Some(-1),
            _ => small_number(step),
        };
        let offset = if rest.is_empty() { Some(0) } else { small_number(rest) };
        step.zip(offset).ok_or_else(|| self.bad(format!("'{s}' is not a rule")))
    }
}

fn small_number(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || s.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Which parts an element matches, which its ancestors do, and which its children so far do.
#[derive(Clone, Copy, Default)]
struct Seen {
    here: u64,
    above: u64,
    last_child: u64,
    children: u64,
}

/// Its place among its siblings, from 1, counted from the first and from the last.
#[derive(Clone, Copy, Default)]
struct Sibling {
    nth: u32,
    nth_last: u32,
    kind: u32,
    kind_last: u32,
}

/// The places of all elements. Sorting keeps a page from choosing how long this takes.
fn count(t: &Tree, kinds: bool) -> Vec<Sibling> {
    let mut out = vec![Sibling::default(); t.nodes.len()];
    let mut children = vec![0u32; t.nodes.len()];
    let mut order = Vec::new();
    for (i, x) in t.nodes.iter().enumerate().skip(1).filter(|(_, x)| x.tag != 0) {
        children[x.parent()] += 1;
        out[i].nth = children[x.parent()];
        if kinds {
            order.push(i);
        }
    }
    for (i, x) in t.nodes.iter().enumerate().skip(1).filter(|(_, x)| x.tag != 0) {
        out[i].nth_last = children[x.parent()] + 1 - out[i].nth;
    }
    let kind = |i: &usize| (t.nodes[*i].parent, t.nodes[*i].tag);
    order.sort_unstable_by_key(|i| (kind(i), *i));
    for same in order.chunk_by(|a, b| kind(a) == kind(b)) {
        for (j, &i) in same.iter().enumerate() {
            out[i].kind = j as u32 + 1;
            out[i].kind_last = (same.len() - j) as u32;
        }
    }
    out
}

/// What a selector may ask about one element.
struct Subject<'a> {
    h: &'a [u8],
    node: &'a Node,
    id: Span,
    class: Span,
    place: Sibling,
    childless: bool,
}

fn attr_str<'a>(h: &'a [u8], span: Span) -> Cow<'a, str> {
    let raw = span.of(h);
    if !raw.contains(&b'&')
        && let Ok(s) = std::str::from_utf8(raw)
    {
        return Cow::Borrowed(s);
    }
    Cow::Owned(value(h, span))
}

fn value_matches(v: &str, how: Match, want: &str, any_case: bool) -> bool {
    let same = |a: &[u8]| if any_case { a.eq_ignore_ascii_case(want.as_bytes()) } else { a == want.as_bytes() };
    let (b, n) = (v.as_bytes(), want.len());
    match how {
        Match::Present => true,
        Match::Equal => same(b),
        Match::Word => b.split(|&b| is_ws(b)).any(|w| !w.is_empty() && same(w)),
        Match::Dash => same(b) || (b.get(n) == Some(&b'-') && same(&b[..n])),
        Match::Start => n > 0 && b.len() >= n && same(&b[..n]),
        Match::End => n > 0 && b.len() >= n && same(&b[b.len() - n..]),
        Match::Within if n == 0 => false,
        // `want` is already pre-lowercased at parse time for `any_case`.
        Match::Within if any_case => {
            if want.is_ascii() {
                has_ci(b, want.as_bytes())
            } else {
                v.to_lowercase().contains(want)
            }
        }
        Match::Within => v.contains(want),
    }
}

fn is_match(s: &Subject, c: &Compound) -> bool {
    if c.tag != 0 && c.tag != s.node.tag {
        return false;
    }
    c.tests.iter().all(|x| match x {
        Test::Id(id) => s.id.on && attr_str(s.h, s.id) == id.as_str(),
        Test::Class(name) => s.class.on && value_matches(&attr_str(s.h, s.class), Match::Word, name, false),
        Test::Attribute { name, how, value: want, any_case } => {
            let v = node_attr(s.h, s.node, *name);
            v.on && value_matches(&attr_str(s.h, v), *how, want, *any_case)
        }
        Test::Nth { step, offset, from_end, of_type } => {
            let place = match (of_type, from_end) {
                (true, true) => s.place.kind_last,
                (true, false) => s.place.kind,
                (false, true) => s.place.nth_last,
                (false, false) => s.place.nth,
            };
            let n = i64::from(place) - offset;
            if *step == 0 { n == 0 } else { n % step == 0 && n / step >= 0 }
        }
        Test::Empty => s.childless,
        Test::Root => s.node.tag == K_HTML,
        Test::OneOf { of, want } => of.iter().any(|y| is_match(s, y)) == *want,
    })
}

/// The nodes that one of the selectors matches.
pub(super) fn select(h: &[u8], t: &Tree, sets: &[Selectors]) -> Vec<bool> {
    let mut out = vec![false; t.nodes.len()];
    let kinds = sets.iter().any(|s| s.kinds);
    let places = if kinds || sets.iter().any(|s| s.counts) { count(t, kinds) } else { vec![] };
    for s in sets {
        let mut seen = vec![Seen::default(); t.nodes.len()];
        for (i, node) in t.nodes.iter().enumerate().skip(1) {
            if node.tag == 0 {
                continue;
            }
            let up = seen[node.parent()];
            let x = Subject {
                h,
                node,
                id: if s.uses_id { node_attr(h, node, K_ID) } else { Span::default() },
                class: if s.uses_class { node_attr(h, node, K_CLASS) } else { Span::default() },
                place: places.get(i).copied().unwrap_or_default(),
                childless: node.end() == i + 1,
            };
            let mut here = 0u64;
            for (j, p) in s.parts.iter().enumerate() {
                let before = if j == 0 { 0 } else { 1u64 << (j - 1) };
                let reached = match p.relation {
                    Relation::None => true,
                    Relation::Inside => (up.above | up.here) & before != 0,
                    Relation::Child => up.here & before != 0,
                    Relation::Next => up.last_child & before != 0,
                    Relation::After => up.children & before != 0,
                };
                if reached && is_match(&x, &p.want) {
                    here |= 1 << j;
                    out[i] |= p.last;
                }
            }
            seen[i] = Seen { here, above: up.above | up.here, ..Seen::default() };
            let parent = &mut seen[node.parent()];
            parent.last_child = here;
            parent.children |= here;
        }
    }
    out
}

/// Which elements includeTags and excludeTags chose. A list is empty when its option is not used.
#[derive(Default)]
pub(super) struct Picks {
    pub include: Vec<bool>,
    exclude: Vec<bool>,
}

pub(super) fn picks_of(h: &[u8], t: &Tree, how: &Conversion) -> Picks {
    let of = |sets: &[Selectors]| if sets.is_empty() { vec![] } else { select(h, t, sets) };
    Picks { include: of(&how.include), exclude: of(&how.exclude) }
}

impl Picks {
    pub fn is_out(&self, i: usize) -> bool {
        self.exclude.get(i).copied().unwrap_or(false)
    }

    pub fn is_chosen(&self, i: usize) -> bool {
        self.include.get(i).copied().unwrap_or(false)
    }
}
