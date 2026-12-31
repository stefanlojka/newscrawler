//! Menus and copyright lines at the top and the bottom of the finished Markdown.

use super::*;

#[derive(Clone, Copy, Default)]
struct Block {
    s: usize,
    e: usize,
    visible: usize,
    link_text: usize,
    links: usize,
    code: bool,
    prose: bool,
}

/// How much prose a page needs to have its edges looked at.
const ENOUGH: usize = 500;

/// Counts a markdown block's visible characters, characters inside link text, and links, as far as
/// they matter: code is never dropped, and neither is what has this much text outside links. A link
/// that starts with `page` stays on the page, so it counts as text: a table of contents is no menu.
fn measure(m: &[u8], page: &[u8], b: &mut Block) {
    if b.code {
        return;
    }
    let mut i = b.s;
    let mut depth = 0;
    // The characters inside link text before the open link.
    let mut before = 0;
    let mut line_start = true;
    while i < b.e {
        let ch = m[i];
        if ch == b'\n' {
            line_start = true;
            i += 1;
            continue;
        }
        if line_start && (ch == b'-' || ch == b'>') && i + 1 < b.e && m[i + 1] == b' ' {
            i += 2;
            line_start = false;
            continue;
        }
        line_start = false;
        if ch == b'[' {
            if depth == 0 {
                before = b.link_text;
            }
            depth += 1;
            i += 1;
            continue;
        }
        if ch == b']' && depth > 0 {
            depth -= 1;
            i += 1;
            if i < b.e && m[i] == b'(' {
                let mut par = 0;
                let mut j = i;
                while j < b.e {
                    if m[j] == b'(' {
                        par += 1;
                    }
                    if m[j] == b')' {
                        par -= 1;
                        if par == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                if depth == 0 {
                    if !page.is_empty() && m[i + 1..b.e].starts_with(page) { b.link_text = before } else { b.links += 1 }
                }
                i = j + 1;
            }
            continue;
        }
        i += 1;
        if is_ws(ch) || matches!(ch, b'*' | b'`' | b'|' | b'!') {
            continue;
        }
        b.visible += 1;
        if depth > 0 {
            b.link_text += 1;
        } else if b.visible >= b.link_text + ENOUGH {
            break;
        }
    }
    let first = m[b.s];
    let listish = matches!(first, b'-' | b'|' | b'#') || first.is_ascii_digit();
    b.prose = !listish && b.visible >= b.link_text + 60;
}

/// How many backticks the line opens with, behind a list or quote mark perhaps, when that is
/// enough for a fence.
fn fence_run(line: &[u8]) -> usize {
    let n = line.iter().skip_while(|b| matches!(b, b' ' | b'-' | b'>')).take_while(|&&b| b == b'`').count();
    if n >= 3 { n } else { 0 }
}

fn split_blocks(m: &[u8]) -> Vec<Block> {
    let mut out = Vec::new();
    // The length of the open fence, or 0.
    let mut fence = 0;
    let mut open = None;
    let block = |s: usize, e: usize| Block { s, e, code: m[s..].starts_with(b"```"), ..Block::default() };
    let mut i = 0;
    while i <= m.len() {
        let nl = find_byte(m, i, m.len(), b'\n');
        let ticks = fence_run(&m[i..nl]);
        if ticks > 0 {
            if fence == 0 {
                fence = ticks;
            } else if ticks >= fence {
                fence = 0;
            }
        }
        if nl == i && fence == 0 {
            if let Some(s) = open.take() {
                out.push(block(s, i - 1));
            }
        } else if open.is_none() {
            open = Some(i);
        }
        i = nl + 1;
    }
    if let Some(s) = open {
        out.push(block(s, m.len()));
    }
    out
}

/// Local's strip_edge_link_blocks on markdown: before the first and after the last paragraph of
/// prose, drop short blocks that are nearly all short links, and a closing copyright line. A
/// block introduced by a subheading stays, and pages without real prose are left alone. Only the
/// blocks at the edges are measured on a page with enough prose. Links to a place on the page start
/// with `page`.
pub(super) fn strip_edges(m: Vec<u8>, page: &[u8]) -> Vec<u8> {
    let mut bs = split_blocks(&m);
    let n = bs.len();
    let mut look = |i: usize| {
        measure(&m, page, &mut bs[i]);
        bs[i]
    };
    let Some(first) = (0..n).find(|&i| look(i).prose) else { return m };
    let Some(tail) = (first + 1..n).rev().find(|&i| look(i).prose) else { return m };
    let mut chars: usize = [first, tail].iter().map(|&i| bs[i].visible - bs[i].link_text).sum();
    for b in &mut bs[first + 1..tail] {
        if chars >= ENOUGH {
            break;
        }
        measure(&m, page, b);
        if b.prose {
            chars += b.visible - b.link_text;
        }
    }
    if chars < ENOUGH {
        return m;
    }
    let drops = |i: usize| {
        let b = &bs[i];
        let after_sub = i > 0 && m[bs[i - 1].s..].starts_with(b"##");
        if after_sub || b.code || m[b.s] == b'#' || b.visible == 0 {
            return false;
        }
        let link_row =
            b.links >= 3 && b.visible <= ENOUGH && b.link_text * 100 >= b.visible * 80 && b.link_text / b.links <= 30 && find(&m, b.s, b.e, "![") >= b.e;
        if link_row || i <= tail || b.visible > 200 || b.links > 6 {
            return link_row;
        }
        let low = String::from_utf8_lossy(&m[b.s..b.e]).to_lowercase();
        low.contains('\u{a9}') || low.contains("all rights reserved") || low.contains("(c) 20")
    };
    let keep: Vec<(usize, usize)> = (0..first)
        .filter(|&i| !drops(i))
        .map(|i| (bs[i].s, bs[i].e))
        .chain([(bs[first].s, bs[tail].e)])
        .chain((tail + 1..n).filter(|&i| !drops(i)).map(|i| (bs[i].s, bs[i].e)))
        .collect();
    if keep.len() == first + 1 + n - 1 - tail {
        return m;
    }
    let parts: Vec<&[u8]> = keep.into_iter().map(|(s, e)| &m[s..e]).collect();
    parts.join(&b"\n\n"[..])
}
