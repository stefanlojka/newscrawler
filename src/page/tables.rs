//! Tables: which ones hold data, and how those are written.

use super::markdown::*;
use super::rules::*;
use super::tree::*;
use super::*;

keys! { K_COLSPAN = "colspan", K_ROWSPAN = "rowspan" }

/// Wider tables are written without filling up their rows.
const COLUMNS_MAX: usize = 400;

fn span_of(h: &[u8], x: &Node, name: u64) -> usize {
    let v = node_attr(h, x, name);
    let mut n = 0;
    for b in v.of(h).trim_ascii() {
        if !b.is_ascii_digit() || n > 100 {
            break;
        }
        n = n * 10 + usize::from(b - b'0');
    }
    n.clamp(1, 50)
}

/// How many columns a table has, 0 when it only arranges the page, and whether it has header cells.
#[derive(Clone, Copy, Default)]
struct TableShape {
    columns: usize,
    headed: bool,
}

/// How much text a block in a cell counts for when a cell is weighed.
const BLOCK_WEIGHT: usize = 150;
/// What a cell of data does not weigh.
const HEAVY: usize = 400;

/// What the cells of a table weigh.
#[derive(Default)]
struct Weights {
    /// The open cell, and how much of that is the paragraph it starts with, which may be around all
    /// of its text.
    now: usize,
    lead: usize,
    heavy: usize,
    /// How many are heavy without that paragraph.
    heavy_inside: usize,
    heaviest: usize,
}

impl Weights {
    fn end_cell(&mut self) {
        self.heavy += usize::from(self.now > HEAVY);
        self.heavy_inside += usize::from(self.now - self.lead > HEAVY);
        self.heaviest = self.heaviest.max(self.now);
        self.now = 0;
        self.lead = 0;
    }
}

/// A table arranges the page when it has one column, holds other tables or says so. One without a
/// header also does when many of its cells read like parts of a page: long, or of several blocks.
fn table_shape(c: &mut Place, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> TableShape {
    let layout = TableShape::default();
    if at.role.on && matches!(at.role.of(h).trim_ascii(), b"presentation" | b"none") {
        return layout;
    }
    // The last column that a cell starts in, the one the next cell does, and how many rows each
    // column is still covered for by cells above.
    let (mut most, mut row) = (0, 0);
    let mut covered = Vec::new();
    let (mut rows, mut cells) = (0, 0);
    let mut headed = false;
    let mut cell_end = 0;
    let mut w = Weights::default();
    // Whether there is anything in it.
    let mut full = false;
    // Where the open code block ends, and whether some of its text has come.
    let mut code_end = 0;
    let (mut code, mut lines) = (false, false);
    let mut j = i + 1;
    let end = t.nodes[i].end();
    while j < end {
        if c.peek == 0 {
            return layout;
        }
        c.peek -= 1;
        let x = &t.nodes[j];
        if x.tag == 0 {
            let words = x.trimmed(h);
            if !words.is_empty() && j >= cell_end {
                return layout;
            }
            w.now += words.len();
            // Code of several lines does not fit in a cell.
            lines |= j < code_end && (words.contains(&b'\n') || (code && j + 1 < code_end && x.text(h).contains(&b'\n')));
            code |= !words.is_empty();
        } else if x.tag == K_TABLE {
            return layout;
        } else if x.tag == K_FORM && c.main_only && only_asks(h, t, j) {
            j = x.end();
            continue;
        } else if x.tag == K_IMG {
            full = true;
        } else if x.tag == K_TR {
            let all = covered.len();
            c.peek -= c.peek.min(uncover(&mut covered, row, all));
            row = 0;
            rows += 1;
        } else if x.is(W_CELL) {
            w.end_cell();
            cell_end = x.end();
            if x.has_attrs() {
                let own = parse_attrs(h, x);
                if is_hidden(h, t, j, &own) || (!(headed || x.tag == K_TH) && is_furniture(c, h, t, j, &own)) {
                    j = cell_end;
                    continue;
                }
            }
            headed |= x.tag == K_TH;
            row = uncover(&mut covered, row, 0);
            cells += 1;
            most = most.max(row + 1);
            let wide = span_of(h, x, K_COLSPAN);
            cover(&mut covered, row, wide, span_of(h, x, K_ROWSPAN));
            row += wide;
        } else if x.tag == K_CAPTION {
            cell_end = x.end();
            w.now = 0;
            w.lead = 0;
        } else if x.tag == K_PRE {
            w.now += BLOCK_WEIGHT;
            code_end = x.end();
            code = false;
        } else if x.is(W_LIST | W_HEADING) || x.tag == K_P || x.tag == K_BLOCKQUOTE {
            if w.now == 0 && x.tag == K_P {
                w.lead = BLOCK_WEIGHT;
            }
            w.now += BLOCK_WEIGHT;
        }
        j = if x.is(W_SKIP) { x.end() } else { j + 1 };
    }
    w.end_cell();
    // A few rows with paragraphs in them are more often a list or the head of a page.
    let heavy = if rows > 3 { w.heavy_inside } else { w.heavy };
    let page = lines || (heavy > 0 && heavy * 4 >= cells) || (rows < 6 && w.heaviest > 5 * HEAVY) || (rows == 1 && w.heaviest > 100);
    if most < 2 || (page && !headed) || (w.heaviest == 0 && !full) { layout } else { TableShape { columns: most, headed } }
}

/// Goes past the columns from `row` that a cell further up covers, and past all before `to`.
fn uncover(covered: &mut [usize], row: usize, to: usize) -> usize {
    let mut i = row;
    while i < covered.len() && (i < to || covered[i] > 0) {
        covered[i] = covered[i].saturating_sub(1);
        i += 1;
    }
    i
}

/// Remembers a cell of `wide` columns from `at` and `high` rows.
fn cover(covered: &mut Vec<usize>, at: usize, wide: usize, high: usize) {
    let need = at + wide;
    if high < 2 || need > COLUMNS_MAX {
        return;
    }
    if covered.len() < need {
        covered.resize(need, 0);
    }
    covered[at..need].fill(high - 1);
}

/// Whether a row has a cell.
fn has_cell(t: &Tree, i: usize) -> bool {
    let mut j = i + 1;
    while j < t.nodes[i].end() {
        if t.nodes[j].is(W_CELL) {
            return true;
        }
        j = t.nodes[j].end().max(j + 1);
    }
    false
}

/// The table being written.
#[derive(Default)]
pub(super) struct Grid {
    columns: usize,
    pub headed: bool,
    /// Whether the open cell is a header, and where its text starts.
    pub th: bool,
    pub from: usize,
    rows: usize,
    column: usize,
    /// For each column, how many rows a cell from above still covers.
    covered: Vec<usize>,
}

impl Writer {
    pub(super) fn open_table(&mut self, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> usize {
        let end = t.nodes[i].end();
        let shape = if self.flat > 0 || self.in_grid { TableShape::default() } else { table_shape(&mut self.place, h, t, i, at) };
        self.raise(BLANK_LINE);
        if shape.columns == 0 {
            self.ends(end, Ending::Block);
            return i + 1;
        }
        self.grid = Grid { columns: shape.columns, headed: shape.headed, ..Grid::default() };
        self.in_grid = true;
        self.ends(end, Ending::Table);
        i + 1
    }

    pub(super) fn open_row(&mut self, t: &Tree, i: usize) -> usize {
        let end = t.nodes[i].end();
        if !has_cell(t, i) {
            return end;
        }
        if self.grid.rows > 0 {
            self.gap = LINE;
        }
        self.grid.column = 0;
        self.ready(0);
        self.out.push(b'|');
        self.ends(end, Ending::Row);
        i + 1
    }

    /// Leaves out the columns that a cell further up covers.
    fn skip_covered(&mut self) {
        let from = self.grid.column;
        self.grid.column = uncover(&mut self.grid.covered, from, 0);
        self.push_columns(self.grid.column - from);
    }

    fn push_columns(&mut self, n: usize) {
        for _ in 0..n {
            self.out.extend_from_slice(b" |");
        }
    }

    pub(super) fn open_cell(&mut self, h: &[u8], i: usize, x: &Node) -> usize {
        self.skip_covered();
        // A cell may cover columns that no cell starts in.
        let g = &mut self.grid;
        let left = g.columns.max(g.column + 1) - g.column;
        let wide = span_of(h, x, K_COLSPAN).min(left);
        cover(&mut g.covered, g.column, wide, span_of(h, x, K_ROWSPAN));
        g.column += wide;
        self.out.push(b' ');
        self.gap = 0;
        self.flat += 1;
        self.grid.th = x.tag == K_TH;
        self.grid.from = self.out.len();
        self.ends(x.end(), Ending::Cell { wide });
        i + 1
    }

    pub(super) fn end_cell(&mut self, wide: usize) {
        self.close_marks(0);
        self.angle_end = 0;
        if last(&self.out) != b' ' {
            self.out.push(b' ');
        }
        self.out.push(b'|');
        self.push_columns(wide - 1);
        self.gap = 0;
        self.flat -= 1;
        self.grid.th = false;
    }

    pub(super) fn end_row(&mut self) {
        self.skip_covered();
        if self.grid.columns <= COLUMNS_MAX && self.grid.column < self.grid.columns {
            self.push_columns(self.grid.columns - self.grid.column);
            self.grid.column = self.grid.columns;
        }
        self.grid.rows += 1;
        self.gap = LINE;
        if self.grid.rows > 1 {
            return;
        }
        let columns = self.grid.column;
        self.ready(0);
        self.out.push(b'|');
        for _ in 0..columns {
            self.out.extend_from_slice(b" --- |");
        }
        self.gap = LINE;
    }
}
