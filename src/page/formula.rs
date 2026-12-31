//! Formulas, and small raised and lowered text.

use super::escape::{balanced, char_at};
use super::links::settle;
use super::markdown::*;
use super::rules::Place;
use super::tree::*;
use super::*;

keys! {
    K_NOTE = "annotation", K_ENCODING = "encoding", K_ALTTEXT = "alttext", K_MSUP = "msup", K_MSUB = "msub", K_MSUBSUP = "msubsup",
    K_MOVER = "mover", K_MUNDER = "munder", K_MUNDEROVER = "munderover", K_MFRAC = "mfrac", K_MSQRT = "msqrt",
}

/// LaTeX without the blanks around it and the "{\displaystyle ...}" that Wikipedia puts there.
fn bare_tex(s: &[u8]) -> &[u8] {
    let v = s.trim_ascii();
    v.strip_prefix(b"{\\displaystyle").and_then(|r| r.strip_suffix(b"}")).map_or(v, <[u8]>::trim_ascii)
}

/// Whether the square brackets of a formula can stand in the text of a link.
fn brackets_fit(tex: &[u8]) -> bool {
    let mut i = 0;
    while i + 1 < tex.len() {
        if tex[i] == b'\\' {
            if matches!(tex[i + 1], b'[' | b']') {
                return false;
            }
            i += 1;
        }
        i += 1;
    }
    balanced(tex, false)
}

/// Pushes LaTeX on one line, with nothing in it that Markdown or HTML would take for its own.
fn push_tex(out: &mut Vec<u8>, v: &[u8], in_table: bool, balanced: bool) {
    let mut bs_run = 0usize;
    for &b in v {
        let escaped = bs_run % 2 == 1;
        match b {
            _ if is_ws(b) => {
                if last(out) != b' ' {
                    out.push(b' ');
                }
            }
            b'<' => out.extend_from_slice(b"\\lt "),
            b'`' => out.extend_from_slice("\\text{\u{2018}}".as_bytes()),
            b'|' if in_table => out.extend_from_slice(if escaped { b"Vert " } else { b"\\vert " }),
            b'[' if !balanced => out.extend_from_slice(b"\\lbrack "),
            b']' if !balanced => out.extend_from_slice(b"\\rbrack "),
            b'$' if !escaped => out.extend_from_slice(b"\\$"),
            _ => {
                // "](" would end a link.
                if matches!(b, b'(' | b':') && last(out) == b']' {
                    out.push(b' ');
                }
                out.push(b);
            }
        }
        bs_run = if b == b'\\' { bs_run + 1 } else { 0 };
    }
    // One left at the end would take the dollar sign with it.
    if last(out) == b'\\' {
        out.push(b' ');
    }
}

/// Pushes the LaTeX source that a formula carries with it.
fn push_annotation(c: &mut Place, out: &mut Vec<u8>, h: &[u8], t: &Tree, i: usize) -> bool {
    for j in i + 1..t.nodes[i].end() {
        if c.peek == 0 {
            break;
        }
        let x = &t.nodes[j];
        c.peek -= 1;
        if x.tag != K_NOTE {
            continue;
        }
        let kind = node_attr(h, x, K_ENCODING);
        if kind.on && has(h, kind, "tex") && x.end() == j + 2 && t.nodes[j + 1].tag == 0 {
            push_text(out, h, t.nodes[j + 1].at(), t.nodes[j + 1].after());
            return true;
        }
    }
    false
}

/// Pushes the text of a formula, with its powers, indices, fractions and roots as LaTeX has them.
fn push_parts(c: &mut Place, out: &mut Vec<u8>, h: &[u8], t: &Tree, i: usize) {
    // Where the braces that are open end.
    let mut open: Vec<usize> = Vec::new();
    let end = t.nodes[i].end();
    let mut j = i + 1;
    while j < end && c.peek > 0 {
        while open.last().is_some_and(|&e| e <= j) {
            out.push(b'}');
            open.pop();
        }
        let x = &t.nodes[j];
        c.peek -= 1;
        if x.tag == K_NOTE || x.tag == K_ANNOTATION {
            j = x.end().max(j + 1);
            continue;
        }
        if x.tag == 0 {
            let mut decoded = Vec::new();
            push_text(&mut decoded, h, x.at(), x.after());
            out.extend(decoded.trim_ascii().iter().filter(|&&b| b != b'{' && b != b'}'));
            j += 1;
            continue;
        }
        let up = t.nodes[x.parent()].tag;
        let part = part_of(t, j);
        if part < 4 {
            let upper = up == K_MSUP || up == K_MOVER || part == 3;
            let script = matches!(up, K_MSUP | K_MSUB | K_MSUBSUP | K_MOVER | K_MUNDER | K_MUNDEROVER) && part > 1;
            if script {
                out.push(if upper { b'^' } else { b'_' });
            }
            if script || up == K_MFRAC {
                out.push(b'{');
                open.push(x.end());
            }
        }
        if x.tag == K_MFRAC {
            out.extend_from_slice(b"\\frac");
        }
        if x.tag == K_MSQRT {
            out.extend_from_slice(b"\\sqrt{");
            open.push(x.end());
        }
        j += 1;
    }
    out.extend(open.iter().map(|_| b'}'));
}

/// Which child node `j` is of the element around it, up to the third; 4 for any other.
fn part_of(t: &Tree, j: usize) -> usize {
    let mut at = t.nodes[j].parent() + 1;
    let mut n = 1;
    for _ in 0..6 {
        if at == j {
            return n;
        }
        if at > j {
            break;
        }
        n += usize::from(t.nodes[at].tag != 0);
        at = t.nodes[at].end();
    }
    4
}

/// Raised and lowered digits, signs and letters have characters of their own. Words stay plain
/// text, as in "4th", and so do letters that stand alone in "XIVe" or for a note.
const RAISED: &str =
    "0\u{2070}1\u{b9}2\u{b2}3\u{b3}4\u{2074}5\u{2075}6\u{2076}7\u{2077}8\u{2078}9\u{2079}+\u{207a}-\u{207b}\u{2212}\u{207b}=\u{207c}(\u{207d})\u{207e}";
const LOWERED: &str =
    "0\u{2080}1\u{2081}2\u{2082}3\u{2083}4\u{2084}5\u{2085}6\u{2086}7\u{2087}8\u{2088}9\u{2089}+\u{208a}-\u{208b}\u{2212}\u{208b}=\u{208c}(\u{208d})\u{208e}";
const RAISED_LETTERS: &str = "i\u{2071}j\u{2b2}k\u{1d4f}m\u{1d50}n\u{207f}p\u{1d56}t\u{1d57}u\u{1d58}v\u{1d5b}x\u{2e3}y\u{2b8}z\u{1dbb}T\u{1d40}";
const LOWERED_LETTERS: &str =
    "a\u{2090}e\u{2091}h\u{2095}i\u{1d62}j\u{2c7c}k\u{2096}l\u{2097}m\u{2098}n\u{2099}o\u{2092}p\u{209a}r\u{1d63}s\u{209b}t\u{209c}u\u{1d64}v\u{1d65}x\u{2093}";
const RAISED_IN_SUM: &str = "a\u{1d43}b\u{1d47}c\u{1d9c}d\u{1d48}e\u{1d49}f\u{1da0}g\u{1d4d}h\u{2b0}l\u{2e1}o\u{1d52}r\u{2b3}s\u{2e2}w\u{2b7}";

/// The partner of `ch` in a list of pairs.
fn partner(pairs: &str, ch: u32) -> Option<char> {
    let mut chars = pairs.chars();
    while let (Some(from), Some(to)) = (chars.next(), chars.next()) {
        if u32::from(from) == ch {
            return Some(to);
        }
    }
    None
}

impl Writer {
    /// Writes a formula as LaTeX between dollar signs: the source that the page gives for it, or what
    /// its parts come to.
    pub(super) fn on_math(&mut self, h: &[u8], t: &Tree, i: usize) {
        if self.in_code || self.pre {
            return;
        }
        let mut source = Vec::new();
        let alt = node_attr(h, &t.nodes[i], K_ALTTEXT);
        if alt.on {
            push_text(&mut source, h, alt.s, alt.e);
        } else if !push_annotation(&mut self.place, &mut source, h, t, i) {
            push_parts(&mut self.place, &mut source, h, t, i);
        }
        let tex = bare_tex(&source);
        if tex.is_empty() {
            return;
        }
        self.ready_held(i);
        if last(&self.out) == b'\\' {
            settle(&mut self.out);
        }
        self.out.push(b'$');
        push_tex(&mut self.out, tex, self.in_grid, brackets_fit(tex));
        self.out.push(b'$');
        self.ours = self.out.len();
    }

    /// Takes in a sup or sub element that holds one short text, and returns the node to go on with.
    pub(super) fn on_raised(&mut self, h: &[u8], t: &Tree, i: usize) -> usize {
        self.raised(h, t, i).unwrap_or(i + 1)
    }

    fn raised(&mut self, h: &[u8], t: &Tree, i: usize) -> Option<usize> {
        let x = &t.nodes[i];
        let end = x.end();
        if self.in_code || end > i + 4 {
            return None;
        }
        let mut text = Vec::new();
        let mut node = 0;
        for (j, y) in t.nodes.iter().enumerate().take(end).skip(i + 1) {
            if y.tag == 0 {
                if y.after() - y.at() > 40 {
                    return None;
                }
                push_text(&mut text, h, y.at(), y.after());
                node = j;
            } else if !matches!(y.tag, K_I | K_EM | K_SPAN | K_B) {
                return None;
            }
        }
        let v = text.trim_ascii();
        if v.is_empty() || v.len() > 12 {
            return None;
        }
        let up = x.tag == K_SUP;
        let (signs, letters) = if up { (RAISED, RAISED_LETTERS) } else { (LOWERED, LOWERED_LETTERS) };
        let mut out = Vec::new();
        let mut at = 0;
        let mut word = false;
        while at < v.len() {
            let (ch, n) = char_at(v, at);
            let sign = partner(signs, ch);
            let letter = sign.is_none();
            // A letter with no other beside it, and right behind what it belongs to.
            let to = sign.or_else(|| {
                if word || self.gap > 0 {
                    return None;
                }
                partner(letters, ch).or_else(|| if up && n < v.len() { partner(RAISED_IN_SUM, ch) } else { None })
            })?;
            push_char(&mut out, to);
            word = letter;
            at += n;
        }
        self.put_text(&out, node);
        Some(end)
    }
}
