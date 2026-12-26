use std::collections::HashMap;

/// A paragraph of a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub text: String,
    /// [x0, y0, x1, y1] on the displayed page in points (y up).
    pub rect: [f64; 4],
    /// Font size in points.
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    /// Text fill colour as sRGB components in 0..=1 (black when unknown).
    pub color: [f64; 3],
    /// Counterclockwise baseline angle in user space (degrees).
    pub rotation: f64,
    /// Whether the source had a word space just before (`[0]`) and just after (`[1]`) `text`,
    /// which `text` leaves out. A block that continues this one on its line is a run of the same
    /// paragraph, and these say whether a space separates them (#4158).
    pub space_around: [bool; 2],
}

/// An image of a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    /// "png" or "jpg".
    pub ext: &'static str,
    /// Shared: a picture drawn in many places is held once.
    pub bytes: std::sync::Arc<[u8]>,
    pub rect: [f64; 4],
    /// Width and height before rotation, in points.
    pub size: [f64; 2],
    /// Counterclockwise rotation in user space (degrees).
    pub rotation: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub blocks: Vec<Block>,
    pub images: Vec<Image>,
    /// The colour the whole page is painted before its content (a page background), as sRGB
    /// components in 0..=1; `None` for a page with no background of its own.
    pub background: Option<[f64; 3]>,
    /// The ruled lines the page draws (horizontal and vertical strokes, thin filled bars), each
    /// as its box [x0, y0, x1, y1] on the displayed page in points (y up).
    pub rules: Vec<[f64; 4]>,
}

/// One cell of a detected table. `span` is how many grid columns the cell covers (a header
/// row that stretches over sub-columns).
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub text: String,
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    /// Text fill colour as sRGB components in 0..=1.
    pub color: [f64; 3],
    pub span: usize,
}

/// A table detected from the page's text layout: rows of cells, and the left edge of each
/// grid column (user space, y up) so the writers can size the columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub rect: [f64; 4],
    pub cols: Vec<f64>,
    pub rows: Vec<Vec<Cell>>,
    /// `Some` when the page's ruled lines separate every pair of neighbouring cells, so the
    /// writers draw the inside borders; it holds which outer edges (top, left, bottom, right) the
    /// lines also draw, as only those get a border.
    pub ruled: Option<[bool; 4]>,
}

/// What goes into the output, in order.
pub(crate) enum Item<'a> {
    /// A paragraph's runs (at least one) and its heading level.
    Para(Vec<Run<'a>>, u8),
    /// Owned: tables are detected per page inside [`items`], so they cannot borrow.
    Table(Table),
    Img(&'a Image),
    PageBreak,
}

#[cfg(test)]
thread_local! {
    /// Entries read to find a font size's or a colour's slot, for the tests that keep it constant.
    pub(crate) static LOOKUP_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Candidate probes spent in [`reading_order`], for tests that keep fast-path pruning intact.
    static READING_ORDER_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts `n` entries read by a lookup (tests only).
#[inline]
pub(crate) fn count_lookup_steps(_n: usize) {
    #[cfg(test)]
    LOOKUP_STEPS.with(|c| c.set(c.get().saturating_add(_n)));
}

/// Counts one inner-loop probe inside [`reading_order`] (tests only).
#[inline]
fn count_reading_order_probe() {
    #[cfg(test)]
    READING_ORDER_PROBES.with(|c| c.set(c.get().saturating_add(1)));
}

/// The body text size: the size most of the document's characters are set in.
pub(crate) fn body_size(pages: &[Page]) -> f64 {
    // Sizes in first-seen order (which breaks ties), and where each one is in it.
    let mut by: Vec<(i64, usize)> = Vec::new();
    let mut slot: HashMap<i64, usize> = HashMap::new();
    for b in pages.iter().flat_map(|p| &p.blocks) {
        let k = (b.size * 2.0).round() as i64;
        count_lookup_steps(1);
        let i = *slot.entry(k).or_insert_with(|| {
            by.push((k, 0));
            by.len() - 1
        });
        by[i].1 = by[i].1.saturating_add(b.text.len());
    }
    by.into_iter().max_by_key(|e| e.1).map_or(11.0, |e| e.0 as f64 / 2.0)
}

/// Heading level for a block: 1 for ≥ 1.6× the body size, 2 for ≥ 1.25×, 0 for body text.
fn level(b: &Block, body: f64) -> u8 {
    let short = b.text.len() < 200;
    if short && b.size >= body * 1.6 {
        1
    } else if short && (b.size >= body * 1.25 || (b.bold && b.size >= body && b.text.len() < 80 && !b.text.ends_with('.'))) {
        2
    } else {
        0
    }
}

/// How far two cell left edges may drift (points) and still be the same grid column.
const COL_TOL: f64 = 4.0;

/// More grid columns than this isn't a table. It is Word's limit: a .docx whose table has 64 or
/// more columns doesn't open. It also bounds a table's size: every row is materialized to all
/// its columns, so a hostile page laid out as a staircase of blocks would otherwise make
/// (blocks / 2)² cells.
pub(crate) const MAX_COLS: usize = 63;

/// Two blocks in a row this close (as a fraction of their font size) are one line of running
/// text that changed font or colour, such as a link inside a sentence, not two table cells.
const INLINE_GAP: f64 = 0.5;

/// How many blocks ending near a block's start are looked at to find the one it continues; a
/// page laid out so that many end at the same place stays quick.
const CONTINUATION_PROBE: usize = 64;

/// How far (as a fraction of the font size) the block before may end past where a block starts
/// and still be the one it continues: a slanted italic's box leans into the next word by about a
/// quarter of its size.
const OVERHANG: f64 = 0.3;

/// [`OVERHANG`] in points for a block of `size`: at least a point (rounding), at most six.
fn overhang(size: f64) -> f64 {
    if size.is_finite() { (OVERHANG * size).clamp(1.0, 6.0) } else { 1.0 }
}

/// Per block, whether it continues another on the same line: it starts where that one ends (up to
/// [`INLINE_GAP`] later, or up to [`overhang`] earlier, as a slanted italic leans into the word
/// after it), so it is the same line of text running on (a link inside a sentence, a
/// superscript), not a cell of its own.
fn continuations(blocks: &[Block]) -> Vec<bool> {
    continued_from(blocks).into_iter().map(|from| from.is_some()).collect()
}

/// Per block, the block it continues on the same line (see [`continuations`]): of those it could
/// continue, the one that ends nearest to where it starts. A list item's text continues its
/// bullet, a tab stop before it (`flow::bullet_items`).
fn continued_from(blocks: &[Block]) -> Vec<Option<usize>> {
    let mut by_end: Vec<(f64, usize)> = blocks.iter().enumerate().map(|(i, b)| (b.rect[2], i)).collect();
    by_end.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut from: Vec<Option<usize>> = blocks
        .iter()
        .enumerate()
        .map(|(bi, b)| {
            if b.rotation.abs() > 0.1 {
                return None;
            }
            let k = by_end.partition_point(|(end, _)| *end < b.rect[0] - INLINE_GAP * b.size);
            by_end
                .get(k..)
                .unwrap_or_default()
                .iter()
                .take_while(|(end, _)| *end <= b.rect[0] + overhang(b.size))
                .take(CONTINUATION_PROBE)
                .filter_map(|(_, ai)| blocks.get(*ai).filter(|_| *ai != bi).map(|a| (*ai, a)))
                .filter(|(_, a)| {
                    a.rotation.abs() <= 0.1
                        && a.rect[3].min(b.rect[3]) - a.rect[1].max(b.rect[1]) > 0.5 * (a.rect[3] - a.rect[1]).min(b.rect[3] - b.rect[1])
                })
                .min_by(|(_, a), (_, c)| (a.rect[2] - b.rect[0]).abs().total_cmp(&(c.rect[2] - b.rect[0]).abs()))
                .map(|(ai, _)| ai)
        })
        .collect();
    for (bullet, text) in super::flow::bullet_items(blocks) {
        if let Some(slot @ None) = from.get_mut(text) {
            *slot = Some(bullet);
        }
    }
    from
}

/// A gap between two runs wider than this (as a fraction of the font size) is a word space the
/// text left out. It is the gap the reading-block grouping uses for the same purpose.
const WORD_GAP: f64 = 0.12;

/// One run of a paragraph: a block, and the text it contributes (its own, plus the word space
/// before the next run when the source had one there or the page shows a gap, but the text has
/// none).
pub(crate) struct Run<'a> {
    pub(crate) block: &'a Block,
    pub(crate) text: String,
}

/// A page's paragraphs, each a list of runs from left to right along its line. A block that
/// continues another on the same line ([`continued_from`]: an italic case name, a link, a
/// superscript) is a run in its own style inside that block's paragraph, not a paragraph of its
/// own (#4158). Blocks marked in `skip` (table cells, a slide title) are left out and join
/// nothing. Paragraphs come in the order of their first runs in `blocks`.
pub(crate) fn paragraphs<'a>(blocks: &'a [Block], skip: &[bool]) -> Vec<Vec<Run<'a>>> {
    let skipped = |i: usize| skip.get(i).copied().unwrap_or(false);
    let from = continued_from(blocks);
    // Left to right. A block joins only one that starts strictly further left (in `total_cmp`'s
    // order, NaN included), so that one is visited first and has its paragraph already, and the
    // links cannot form a cycle.
    let mut order: Vec<(f64, usize)> = blocks.iter().enumerate().filter(|(i, _)| !skipped(*i)).map(|(i, b)| (b.rect[0], i)).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    // Each block's paragraph, named by its first block, and each paragraph's blocks in order.
    let mut head: Vec<usize> = (0..blocks.len()).collect();
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); blocks.len()];
    for &(x0, bi) in &order {
        let Some(b) = blocks.get(bi) else { continue };
        let joined = from
            .get(bi)
            .copied()
            .flatten()
            .filter(|ai| !skipped(*ai))
            .filter(|ai| blocks.get(*ai).is_some_and(|a| a.rect[0].total_cmp(&x0).is_lt() && (a.rotation - b.rotation).abs() <= 0.1))
            .and_then(|ai| head.get(ai).copied());
        let h = joined.unwrap_or(bi);
        head[bi] = h;
        members[h].push(bi);
    }
    members
        .into_iter()
        .filter(|m| !m.is_empty())
        .map(|m| {
            let mut runs: Vec<Run<'a>> = Vec::with_capacity(m.len());
            for b in m.into_iter().filter_map(|bi| blocks.get(bi)) {
                if let Some(prev) = runs.last_mut()
                    && !prev.text.ends_with(char::is_whitespace)
                    && !b.text.starts_with(char::is_whitespace)
                    && (prev.block.space_around[1] || b.space_around[0] || b.rect[0] - prev.block.rect[2] > b.size * WORD_GAP)
                {
                    prev.text.push(' ');
                }
                runs.push(Run { block: b, text: b.text.clone() });
            }
            runs
        })
        .collect()
}

/// [`paragraphs`] as the flowing writers lay them out, top to bottom: a paragraph that wraps onto
/// the next line is joined to it (`flow::join_wrapped`). `body` is the body text size.
pub(crate) fn flowing_paragraphs<'a>(blocks: &'a [Block], skip: &[bool], body: f64) -> Vec<Vec<Run<'a>>> {
    super::flow::join_wrapped(paragraphs(blocks, skip), |runs| para_level(runs, body))
}

/// A paragraph's heading level: the lowest of its runs', so body text that runs on after a bold
/// lead-in on the same line keeps the paragraph body text. A marker set smaller than the first run
/// (a footnote number, "st" in "1st") does not count, so a heading keeps its footnote marker.
fn para_level(runs: &[Run], body: f64) -> u8 {
    let Some(first) = runs.first() else { return 0 };
    let marker = |r: &Run| r.block.size < first.block.size * 0.9 && r.block.text.trim().chars().count() <= 3;
    runs.iter().filter(|r| !marker(r)).map(|r| level(r.block, body)).min().unwrap_or(0)
}

/// A cell is short: taller blocks are body text (or a multi-column layout), not table cells.
fn is_cell_like(b: &Block) -> bool {
    (b.rect[3] - b.rect[1]) <= b.size * 5.0 && !b.text.trim().is_empty()
}

/// A rule at most this thick (points) is a line, not a filled area.
const RULE_THICK: f64 = 3.0;

/// Rule comparisons one page may spend deciding whether its tables are ruled; past it a table
/// counts as unruled, so a hostile page of many rules and cells stays quick.
const RULE_BUDGET: usize = 4_000_000;

/// Whether `rules` separate every pair of neighbouring cells of a table whose rows are `rows`
/// (block indices, top to bottom) and whose columns start at `edges` and end at `right`: between
/// two columns a vertical rule beside each row (unless a cell of that row spans across), and
/// between two rows a horizontal rule under each column. Every check spends `budget`. When they
/// do, says which outer edges (top, left, bottom, right) are ruled too: a rule over every column
/// above the first row or below the last, or beside every row left of the first column or right
/// of the last, no farther from the cells than the next row or column is.
fn ruled(blocks: &[Block], rules: &[[f64; 4]], rows: &[Vec<usize>], edges: &[f64], right: f64, budget: &mut usize) -> Option<[bool; 4]> {
    let vertical: Vec<&[f64; 4]> = rules.iter().filter(|r| r[2] - r[0] <= RULE_THICK && r[3] - r[1] > RULE_THICK).collect();
    let horizontal: Vec<&[f64; 4]> = rules.iter().filter(|r| r[3] - r[1] <= RULE_THICK && r[2] - r[0] > RULE_THICK).collect();
    let mut find = |set: &[&[f64; 4]], hit: &dyn Fn(&[f64; 4]) -> bool| -> bool {
        set.iter().any(|r| {
            *budget = budget.saturating_sub(1);
            *budget > 0 && hit(r)
        })
    };
    // Each row's vertical span.
    let spans: Vec<[f64; 2]> = rows
        .iter()
        .map(|row| {
            let bs = || row.iter().filter_map(|&i| blocks.get(i));
            [bs().map(|b| b.rect[1]).fold(f64::INFINITY, f64::min), bs().map(|b| b.rect[3]).fold(f64::NEG_INFINITY, f64::max)]
        })
        .collect();
    for (row, span) in rows.iter().zip(&spans) {
        let mid = (span[0] + span[1]) / 2.0;
        for pair in edges.windows(2) {
            let (lo, hi) = (pair[0], pair[1]);
            let cells = || row.iter().filter_map(|&i| blocks.get(i));
            if cells().any(|b| b.rect[0] < hi - COL_TOL && b.rect[2] > hi + COL_TOL) {
                continue;
            }
            let clear = |x: f64| !cells().any(|b| b.rect[0] + COL_TOL < x && x < b.rect[2] - COL_TOL);
            if !find(&vertical, &|r| {
                let x = (r[0] + r[2]) / 2.0;
                lo + COL_TOL < x && x <= hi + COL_TOL && r[1] <= mid && mid <= r[3] && clear(x)
            }) {
                return None;
            }
        }
    }
    let mids: Vec<f64> = edges.iter().zip(edges.iter().skip(1).chain(std::iter::once(&right))).map(|(a, b)| (a + b) / 2.0).collect();
    for pair in spans.windows(2) {
        let (below_top, above_bottom) = (pair[1][1], pair[0][0]);
        for &x in &mids {
            if !find(&horizontal, &|r| {
                let y = (r[1] + r[3]) / 2.0;
                below_top - COL_TOL <= y && y <= above_bottom + COL_TOL && r[0] <= x && x <= r[2]
            }) {
                return None;
            }
        }
    }
    let (Some(first), Some(last), Some(&left), Some(&last_col)) = (spans.first(), spans.last(), edges.first(), edges.last()) else {
        return Some([false; 4]);
    };
    // How far the next row or column is: an outer rule farther out than that frames something else.
    let row_gap = |a: Option<&[f64; 2]>, b: Option<&[f64; 2]>, side: usize| a.zip(b).map_or(0.0, |(a, b)| (a[side] - b[side]).abs());
    let top_gap = row_gap(Some(first), spans.get(1), 1);
    let bottom_gap = row_gap(spans.len().checked_sub(2).and_then(|i| spans.get(i)), Some(last), 0);
    let left_gap = edges.get(1).map_or(0.0, |e| e - left);
    let right_gap = edges.len().checked_sub(2).and_then(|i| edges.get(i)).map_or(0.0, |e| last_col - e);
    let mut over_columns = |lo: f64, hi: f64| {
        mids.iter().all(|&x| {
            find(&horizontal, &|r| {
                let y = (r[1] + r[3]) / 2.0;
                lo <= y && y <= hi && r[0] <= x && x <= r[2]
            })
        })
    };
    let top = over_columns(first[1] - COL_TOL, first[1] + top_gap + COL_TOL);
    let bottom = over_columns(last[0] - bottom_gap - COL_TOL, last[0] + COL_TOL);
    let mut beside_rows = |lo: f64, hi: f64| {
        spans.iter().all(|span| {
            let mid = (span[0] + span[1]) / 2.0;
            find(&vertical, &|r| {
                let x = (r[0] + r[2]) / 2.0;
                lo <= x && x <= hi && r[1] <= mid && mid <= r[3]
            })
        })
    };
    let left_ruled = beside_rows(left - left_gap - COL_TOL, left + COL_TOL);
    let right_ruled = beside_rows(right - COL_TOL, right.max(last_col + right_gap) + COL_TOL);
    Some([top, left_ruled, bottom, right_ruled])
}

/// Detect tables in a page's blocks from their text layout: columns are left edges shared by
/// several short blocks, rows are blocks whose vertical spans overlap. Two columns of two rows
/// are a table only when `rules` (the page's ruled lines) draw its grid. Returns the tables and,
/// per block, whether a table consumed it (so `items` can drop it from the paragraph flow).
pub(crate) fn tables(blocks: &[Block], rules: &[[f64; 4]]) -> (Vec<Table>, Vec<bool>) {
    let mut budget = RULE_BUDGET;
    let mut consumed = vec![false; blocks.len()];
    // A list's bullets are not cells: beside their items' text they read as a two-column table.
    let mut bullet = vec![false; blocks.len()];
    for (i, _) in super::flow::bullet_items(blocks) {
        bullet[i] = true;
    }
    let cell_like = |i: usize, b: &Block| is_cell_like(b) && !bullet.get(i).copied().unwrap_or(false);
    // Candidate columns: cluster the left edges of cell-like blocks.
    let mut xs: Vec<(f64, usize)> = blocks.iter().enumerate().filter(|(i, b)| cell_like(*i, b)).map(|(i, b)| (b.rect[0], i)).collect();
    xs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cols: Vec<(f64, Vec<usize>)> = Vec::new(); // (left edge, member block indices)
    for (x, i) in xs {
        match cols.last_mut() {
            Some((e, m)) if (x - *e).abs() <= COL_TOL => {
                *e = (*e * m.len() as f64 + x) / (m.len() + 1) as f64;
                m.push(i);
            }
            _ => cols.push((x, vec![i])),
        }
    }
    let cols: Vec<(f64, Vec<usize>)> = cols.into_iter().filter(|(_, m)| m.len() >= 2).collect();
    if cols.len() < 2 {
        return (Vec::new(), consumed);
    }
    // Each block's column (an index into `cols`), so lookups stay linear on pages with many blocks.
    let mut col_of: Vec<Option<usize>> = vec![None; blocks.len()];
    for (ci, (_, members)) in cols.iter().enumerate() {
        for &i in members {
            col_of[i] = Some(ci);
        }
    }
    // The column whose edge is within tolerance of `x` (edges are in ascending order).
    let column_at = |x: f64| -> Option<usize> {
        let k = cols.partition_point(|(e, _)| *e < x - COL_TOL);
        cols.get(k).filter(|(e, _)| (*e - x).abs() <= COL_TOL).map(|_| k)
    };
    // Assign every cell-like block to its nearest column (within tolerance).
    let mut rows: Vec<Vec<(usize, usize)>> = Vec::new(); // (column index, block index), top to bottom
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    order.sort_by(|a, b| blocks[*b].rect[3].total_cmp(&blocks[*a].rect[3]).then(blocks[*a].rect[0].total_cmp(&blocks[*b].rect[0])));
    for &bi in &order {
        let b = &blocks[bi];
        if !cell_like(bi, b) {
            continue;
        }
        let Some(ci) = column_at(b.rect[0]) else { continue };
        let joins = rows
            .last()
            .and_then(|row| row.first())
            .map(|(_, fi)| {
                let rb = &blocks[*fi];
                let overlap = rb.rect[3].min(b.rect[3]) - rb.rect[1].max(b.rect[1]);
                overlap > 0.5 * (rb.rect[3] - rb.rect[1]).min(b.rect[3] - b.rect[1])
            })
            .unwrap_or(false);
        if let Some(row) = rows.last_mut().filter(|_| joins) {
            row.push((ci, bi));
        } else {
            rows.push(vec![(ci, bi)]);
        }
    }
    // Runs of consecutive rows that have two or more distinct columns are tables.
    let mut out = Vec::new();
    let flush = |run: &mut Vec<Vec<(usize, usize)>>, out: &mut Vec<Table>, consumed: &mut Vec<bool>, budget: &mut usize| {
        if run.len() < 2 {
            run.clear();
            return;
        }
        let mut used: Vec<usize> = run.iter().flatten().map(|(_, i)| *i).collect();
        used.sort_unstable();
        used.dedup();
        let mut edges: Vec<f64> = used.iter().filter_map(|&i| col_of.get(i).copied().flatten()).filter_map(|ci| cols.get(ci)).map(|c| c.0).collect();
        edges.sort_by(f64::total_cmp);
        edges.dedup_by(|a, b| (*a - *b).abs() <= COL_TOL);
        let ncols = edges.len();
        let right = used.iter().map(|&i| blocks[i].rect[2]).fold(f64::MIN, f64::max) + COL_TOL;
        let frame = if (2..=MAX_COLS).contains(&ncols) && !rules.is_empty() {
            let row_blocks: Vec<Vec<usize>> = run.iter().map(|row| row.iter().map(|(_, i)| *i).collect()).collect();
            ruled(blocks, rules, &row_blocks, &edges, right, budget)
        } else {
            None
        };
        let ok = (ncols >= 3 || (ncols == 2 && (run.len() >= 3 || frame.is_some()))) && ncols <= MAX_COLS;
        if !ok {
            run.clear();
            return;
        }
        let mut rows_out = Vec::new();
        let mut slots: Vec<Option<(Cell, Vec<usize>)>> = vec![None; ncols];
        for row in run.drain(..) {
            for slot in slots.iter_mut() {
                *slot = None;
            }
            for (_ci, bi) in row {
                let b = &blocks[bi];
                let Some(slot) = edges.iter().position(|e| (*e - b.rect[0]).abs() <= COL_TOL) else { continue };
                let span = edges[slot + 1..].iter().filter(|e| **e > b.rect[0] + COL_TOL && **e < b.rect[2] - COL_TOL).count() + 1;
                let cell = Cell { text: b.text.trim().to_string(), size: b.size, bold: b.bold, italic: b.italic, color: b.color, span };
                match &mut slots[slot] {
                    Some((c, sources)) => {
                        c.text.push(' ');
                        c.text.push_str(&cell.text);
                        sources.push(bi);
                    }
                    empty @ None => *empty = Some((cell, vec![bi])),
                }
            }
            let mut materialized = Vec::with_capacity(ncols);
            let mut column = 0;
            while column < ncols {
                match slots.get_mut(column).and_then(Option::take) {
                    Some((mut cell, sources)) => {
                        // A spanning cell can skip later slots. Only consume source blocks
                        // when their text is emitted, leaving covered text in paragraph flow.
                        for bi in sources {
                            consumed[bi] = true;
                        }
                        cell.span = cell.span.min(ncols - column).max(1);
                        column += cell.span;
                        materialized.push(cell);
                    }
                    None => {
                        column += 1;
                        materialized.push(Cell { text: String::new(), size: 11.0, bold: false, italic: false, color: [0.0; 3], span: 1 });
                    }
                }
            }
            while materialized.last().is_some_and(|cell| cell.text.is_empty()) && materialized.iter().any(|cell| cell.span > 1) {
                materialized.pop();
            }
            rows_out.push(materialized);
        }
        let rect = [
            edges[0],
            used.iter().map(|&i| blocks[i].rect[1]).fold(f64::MAX, f64::min),
            right,
            used.iter().map(|&i| blocks[i].rect[3]).fold(f64::MIN, f64::max),
        ];
        out.push(Table { rect, cols: edges, rows: rows_out, ruled: frame });
    };
    // Runs of consecutive multi-column rows are tables. Rows on either side of a run that
    // hold a single cell wide enough to span two columns (a header band, a totals row) join
    // the table; other single-column rows (captions, following text) stay paragraphs.
    let spans_run = |edges: &[f64], bi: usize| -> bool {
        let b = &blocks[bi];
        edges.iter().any(|e| (*e - b.rect[0]).abs() <= COL_TOL) && edges.iter().any(|e| *e > b.rect[0] + COL_TOL && *e < b.rect[2] - COL_TOL)
    };
    let run_edges = |run: &[Vec<(usize, usize)>]| -> Vec<f64> {
        let mut es: Vec<f64> =
            run.iter().flatten().filter_map(|(_, i)| col_of.get(*i).copied().flatten()).filter_map(|ci| cols.get(ci)).map(|c| c.0).collect();
        es.sort_by(f64::total_cmp);
        es.dedup_by(|a, b| (*a - *b).abs() <= COL_TOL);
        es
    };
    let cont = continuations(blocks);
    let qual: Vec<bool> = rows
        .iter()
        .map(|row| {
            // A block that continues another adds no column of its own, and the cells of a table row
            // sit side by side: blocks that overlap are a paragraph's lines, not cells (#2806).
            let cells: Vec<(usize, usize)> = row.iter().copied().filter(|(_, bi)| !cont.get(*bi).copied().unwrap_or(false)).collect();
            let mut spans: Vec<[f64; 2]> = cells.iter().filter_map(|(_, bi)| blocks.get(*bi)).map(|b| [b.rect[0], b.rect[2]]).collect();
            spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let apart = spans.windows(2).all(|w| w[1][0] >= w[0][1] - COL_TOL);
            let mut cs: Vec<usize> = cells.iter().map(|(c, _)| *c).collect();
            cs.sort_unstable();
            cs.dedup();
            apart && cs.len() >= 2
        })
        .collect();
    let mut i = 0;
    while i < rows.len() {
        if !qual[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() && qual[i] {
            i += 1;
        }
        let end = i; // run = rows[start..end]
        let mut pieces: Vec<Vec<(usize, usize)>> = Vec::new();
        if start > 0 && rows[start - 1].len() == 1 && spans_run(&run_edges(&rows[start..end]), rows[start - 1][0].1) {
            pieces.push(rows[start - 1].clone());
        }
        pieces.extend(rows[start..end].iter().cloned());
        if end < rows.len() && rows[end].len() == 1 && spans_run(&run_edges(&rows[start..end]), rows[end][0].1) {
            pieces.push(rows[end].clone());
        }
        flush(&mut pieces, &mut out, &mut consumed, &mut budget);
    }
    (out, consumed)
}

/// The dominant text rotation on `page` (in degrees, counterclockwise), weighted by character
/// count, or `0.0` when the page's text is upright.
fn page_rotation(page: &Page) -> f64 {
    let mut by: Vec<(i64, f64, usize)> = Vec::new();
    for b in &page.blocks {
        if !b.rotation.is_finite() {
            continue;
        }
        let k = b.rotation.round() as i64;
        if let Some(e) = by.iter_mut().find(|e| e.0 == k) {
            e.2 = e.2.saturating_add(b.text.len());
        } else {
            by.push((k, b.rotation, b.text.len()));
        }
    }
    by.into_iter().max_by_key(|e| e.2).filter(|e| e.1.abs() > 0.1).map_or(0.0, |e| e.1)
}

/// Transform `rect` (`[x0, y0, x1, y1]`, `y` up) into the reading frame of text turned by
/// `rotation` degrees counterclockwise (`[along0, across0, along1, across1]`). For upright text
/// (`0°`), this is `rect` itself; for text turned 90° clockwise (`-90°`), `across` decreases from
/// right to left so lines read in their natural order (#3657).
fn in_reading_frame(rect: [f64; 4], rotation: f64) -> [f64; 4] {
    if rotation.abs() <= 0.1 || !rotation.is_finite() {
        return rect;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let corners = [(rect[0], rect[1]), (rect[2], rect[1]), (rect[0], rect[3]), (rect[2], rect[3])];
    let mut out = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (x, y) in corners {
        let along = x * cos + y * sin;
        let across = y * cos - x * sin;
        out = [out[0].min(along), out[1].min(across), out[2].max(along), out[3].max(across)];
    }
    out
}

/// Put a page's items (`(rect, line_height, item)`) into reading order (#3657):
/// - coordinates are projected into the page's reading frame so turned text reads from first line
///   to last line rather than left-to-right across vertical lines;
/// - a column continues across a paragraph gap (up to 3.5 line heights below the previous item)
///   before jumping to the top of the next column on its right, unless an unread item sits above
///   the continuation in its own horizontal span, sits to its left, or continues the previous
///   item on the same line.
pub(crate) fn reading_order<T>(page: &Page, parts: Vec<([f64; 4], f64, T)>) -> Vec<T> {
    let rot = page_rotation(page);
    let mut parts: Vec<([f64; 4], f64, T)> = parts.into_iter().map(|(r, h, item)| (in_reading_frame(r, rot), h.clamp(1.0, 200.0), item)).collect();
    if parts.len() <= 1 {
        return parts.into_iter().map(|x| x.2).collect();
    }
    const MAX_COLUMN_ORDER: usize = 2000;
    if parts.len() > MAX_COLUMN_ORDER {
        parts.sort_by(|a, b| b.0[3].total_cmp(&a.0[3]).then(a.0[0].total_cmp(&b.0[0])));
        return parts.into_iter().map(|x| x.2).collect();
    }
    let n = parts.len();
    let beside_left = |cb: &[f64; 4], lb: &[f64; 4]| {
        let v = lb[3].min(cb[3]) - lb[1].max(cb[1]);
        lb[2] <= cb[0] + COL_TOL && v > 0.5 * (lb[3] - lb[1]).min(cb[3] - cb[1])
    };
    let inline_after = |pb: &[f64; 4], ph: f64, rb: &[f64; 4]| {
        let v = rb[3].min(pb[3]) - rb[1].max(pb[1]);
        rb[0] >= pb[2] - 1.0 && rb[0] <= pb[2] + INLINE_GAP * ph && v > 0.5 * (rb[3] - rb[1]).min(pb[3] - pb[1])
    };
    // Index items in descending top (y1), ascending left (x0) order. Rects and heights are stored
    // contiguously in this order so `top`, continuation candidates and `blocked`/`beside_left`
    // scans avoid `remaining.retain()` and stop once `y1` drops past the active range.
    let mut by_top: Vec<usize> = (0..n).collect();
    // Break exact (y1, x0) ties by largest original index first to match `Iterator::max_by`.
    by_top.sort_by(|&a, &b| parts[b].0[3].total_cmp(&parts[a].0[3]).then(parts[a].0[0].total_cmp(&parts[b].0[0])).then(b.cmp(&a)));
    let rects: Vec<[f64; 4]> = by_top.iter().map(|&i| parts[i].0).collect();
    let heights: Vec<f64> = by_top.iter().map(|&i| parts[i].1).collect();
    let finite_ordered = rects.iter().all(|r| r.iter().all(|v| v.is_finite()) && r[1] <= r[3]);
    // Secondary index sorted by x0 for `inline_after` range lookups (typically 0-3 probes).
    let by_x0: Vec<(f64, usize)> = if finite_ordered {
        let mut v: Vec<(f64, usize)> = rects.iter().enumerate().map(|(pos, r)| (r[0], pos)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    } else {
        Vec::new()
    };

    let mut alive = vec![true; n];
    let mut order: Vec<usize> = Vec::with_capacity(n);
    let mut top_cursor = 0usize;
    let mut prev: Option<usize> = None;
    // Each pass takes 1 item, so `n` passes take them all.
    for _ in 0..n {
        let Some(taken) = alive[top_cursor..].iter().position(|&a| a) else { break };
        top_cursor += taken;
        let top = top_cursor;
        let next_in_column = prev.and_then(|p| {
            let (pb, ph) = (rects[p], heights[p]);
            let has_inline = if finite_ordered {
                let (x_lo, x_hi) = (pb[2] - 1.0, pb[2] + INLINE_GAP * ph);
                let start = by_x0.partition_point(|&(x, _)| x < x_lo);
                by_x0[start..].iter().take_while(|&&(x, _)| x <= x_hi).any(|&(_, r)| {
                    count_reading_order_probe();
                    alive[r] && inline_after(&pb, ph, &rects[r])
                })
            } else {
                (top_cursor..n).any(|r| {
                    count_reading_order_probe();
                    alive[r] && inline_after(&pb, ph, &rects[r])
                })
            };
            if has_inline {
                return None;
            }
            let tol = ph * 0.5;
            let cand_start = if finite_ordered { top_cursor + rects[top_cursor..].partition_point(|r| r[3] > pb[1] + tol) } else { top_cursor };
            let mut c = None;
            for r in cand_start..n {
                count_reading_order_probe();
                if !alive[r] {
                    continue;
                }
                let cb = rects[r];
                if finite_ordered && pb[1] - cb[3] > ph * 3.5 {
                    break;
                }
                let overlap = cb[2].min(pb[2]) - cb[0].max(pb[0]);
                let minw = (cb[2] - cb[0]).min(pb[2] - pb[0]).max(1.0);
                if cb[3] <= pb[1] + tol && pb[1] - cb[3] <= ph * 3.5 && overlap > minw * 0.3 {
                    c = Some(r);
                    break;
                }
            }
            let c = c?;
            let cb = rects[c];
            let mut blocked = false;
            for r in top_cursor..n {
                count_reading_order_probe();
                if finite_ordered && rects[r][3] <= cb[1] {
                    break;
                }
                if !alive[r] || r == c {
                    continue;
                }
                let rb = rects[r];
                if (rb[3] > cb[3] + tol && rb[2].min(cb[2]) > rb[0].max(cb[0])) || beside_left(&cb, &rb) {
                    blocked = true;
                    break;
                }
            }
            (!blocked).then_some(c)
        });
        let pick = next_in_column.unwrap_or_else(|| {
            let tb = rects[top];
            let mut best = top;
            let mut has_left = false;
            for r in top_cursor..n {
                count_reading_order_probe();
                if finite_ordered && rects[r][3] <= tb[1] {
                    break;
                }
                if !alive[r] {
                    continue;
                }
                let rb = rects[r];
                if beside_left(&tb, &rb) {
                    let x_cmp = rb[0].total_cmp(&rects[best][0]);
                    // `by_top` holds equal items last first, so a later tie is earlier in the input.
                    let tie_win = x_cmp.is_eq() && rb[3].total_cmp(&rects[best][3]).is_eq();
                    if !has_left || x_cmp.is_lt() || tie_win {
                        best = r;
                        has_left = true;
                    }
                }
            }
            best
        });
        alive[pick] = false;
        prev = Some(pick);
        order.push(by_top[pick]);
    }
    let mut slots: Vec<Option<T>> = parts.into_iter().map(|(_, _, item)| Some(item)).collect();
    order.into_iter().filter_map(|i| slots.get_mut(i).and_then(Option::take)).collect()
}

pub(crate) fn items(pages: &[Page]) -> Vec<Item<'_>> {
    let body = body_size(pages);
    let mut out = Vec::new();
    for (i, p) in pages.iter().enumerate() {
        if i > 0 {
            out.push(Item::PageBreak);
        }
        let (tables, consumed) = tables(&p.blocks, &p.rules);
        // A paragraph sits where its first run does: its other runs follow along its line and the
        // lines it wraps onto.
        let mut parts: Vec<([f64; 4], f64, Item)> = flowing_paragraphs(&p.blocks, &consumed, body)
            .into_iter()
            .filter_map(|runs| {
                let first = runs.first()?.block;
                let x1 = runs.iter().map(|r| r.block.rect[2]).fold(first.rect[2], f64::max);
                let lvl = para_level(&runs, body);
                Some(([first.rect[0], first.rect[1], x1, first.rect[3]], first.size, Item::Para(runs, lvl)))
            })
            .collect();
        parts.extend(tables.into_iter().map(|t| (t.rect, body, Item::Table(t))));
        parts.extend(p.images.iter().map(|im| (im.rect, (im.rect[3] - im.rect[1]).max(body), Item::Img(im))));
        out.extend(reading_order(p, parts));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Block, continued_from, ruled, tables};

    fn blk(text: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> Block {
        Block {
            text: text.into(),
            rect: [x0, y0, x1, y1],
            size: 12.0,
            bold: false,
            italic: false,
            color: [0.0; 3],
            rotation: 0.0,
            space_around: [false; 2],
        }
    }

    #[test]
    fn layout_edge_cases_bullets_ruled_tables_and_duplicate_cell_slots() {
        // Bullet whose text already continues it within INLINE_GAP leaves `from[text]` already `Some`.
        let blocks = vec![blk("\u{2022}", 72.0, 700.0, 78.0, 712.0), blk("Item", 80.0, 700.0, 110.0, 712.0)];
        assert_eq!(continued_from(&blocks), [None, Some(0)]);

        // Empty `ruled` input returns `Some([false; 4])`.
        assert_eq!(ruled(&[], &[], &[], &[], 0.0, &mut 10), Some([false; 4]));

        // 2x2 table with vertical rule but no horizontal rule is not ruled.
        let grid = vec![
            blk("A", 72.0, 700.0, 120.0, 712.0),
            blk("B", 200.0, 700.0, 250.0, 712.0),
            blk("C", 72.0, 680.0, 120.0, 692.0),
            blk("D", 200.0, 680.0, 250.0, 692.0),
        ];
        let vrule = [160.0, 675.0, 161.0, 715.0];
        assert!(tables(&grid, &[vrule]).0.is_empty());

        // Ruled 2x2 table where row 0 spans across column 1 skips the interior vertical rule check.
        let spanned = vec![
            blk("Header", 72.0, 700.0, 250.0, 712.0),
            blk("C", 72.0, 680.0, 120.0, 692.0),
            blk("D", 200.0, 680.0, 250.0, 692.0),
            blk("E", 72.0, 660.0, 120.0, 672.0),
            blk("F", 200.0, 660.0, 250.0, 672.0),
        ];
        let rules = [[160.0, 655.0, 161.0, 695.0], [70.0, 695.0, 260.0, 696.0], [70.0, 675.0, 260.0, 676.0]];
        let (ts, _) = tables(&spanned, &rules);
        assert_eq!(ts.len(), 1);
        assert!(ts[0].ruled.is_some());

        // Two blocks in the same column slot on one row concatenate into one cell.
        let dup = vec![
            blk("A1", 72.0, 700.0, 75.0, 712.0),
            blk("A2", 75.5, 700.0, 90.0, 712.0),
            blk("B", 200.0, 700.0, 240.0, 712.0),
            blk("C", 320.0, 700.0, 360.0, 712.0),
            blk("D", 72.0, 680.0, 100.0, 692.0),
            blk("E", 200.0, 680.0, 240.0, 692.0),
            blk("F", 320.0, 680.0, 360.0, 692.0),
        ];
        let (ts, _) = tables(&dup, &[]);
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].rows[0][0].text, "A1 A2");
    }

    fn naive_reading_order(parts: &[([f64; 4], f64, usize)]) -> Vec<usize> {
        let parts: Vec<([f64; 4], f64, usize)> = parts.iter().map(|&(r, h, i)| (r, h.clamp(1.0, 200.0), i)).collect();
        let beside_left = |cb: &[f64; 4], lb: &[f64; 4]| {
            let v = lb[3].min(cb[3]) - lb[1].max(cb[1]);
            lb[2] <= cb[0] + super::COL_TOL && v > 0.5 * (lb[3] - lb[1]).min(cb[3] - cb[1])
        };
        let inline_after = |pb: &[f64; 4], ph: f64, rb: &[f64; 4]| {
            let v = rb[3].min(pb[3]) - rb[1].max(pb[1]);
            rb[0] >= pb[2] - 1.0 && rb[0] <= pb[2] + super::INLINE_GAP * ph && v > 0.5 * (rb[3] - rb[1]).min(pb[3] - pb[1])
        };
        let mut remaining: Vec<usize> = (0..parts.len()).collect();
        let mut order: Vec<usize> = Vec::with_capacity(parts.len());
        while let Some(&top) =
            remaining.iter().max_by(|&&a, &&b| parts[a].0[3].total_cmp(&parts[b].0[3]).then(parts[b].0[0].total_cmp(&parts[a].0[0])))
        {
            let next_in_column = order.last().and_then(|&prev| {
                let (pb, ph) = (parts[prev].0, parts[prev].1);
                if remaining.iter().any(|&r| inline_after(&pb, ph, &parts[r].0)) {
                    return None;
                }
                let tol = ph * 0.5;
                let c = remaining
                    .iter()
                    .copied()
                    .filter(|&c| {
                        let cb = parts[c].0;
                        let overlap = cb[2].min(pb[2]) - cb[0].max(pb[0]);
                        let minw = (cb[2] - cb[0]).min(pb[2] - pb[0]).max(1.0);
                        cb[3] <= pb[1] + tol && pb[1] - cb[3] <= ph * 3.5 && overlap > minw * 0.3
                    })
                    .max_by(|&a, &b| parts[a].0[3].total_cmp(&parts[b].0[3]).then(parts[b].0[0].total_cmp(&parts[a].0[0])))?;
                let cb = parts[c].0;
                let blocked = remaining.iter().any(|&r| {
                    if r == c {
                        return false;
                    }
                    let rb = parts[r].0;
                    (rb[3] > cb[3] + tol && rb[2].min(cb[2]) > rb[0].max(cb[0])) || beside_left(&cb, &rb)
                });
                (!blocked).then_some(c)
            });
            let pick = next_in_column.unwrap_or_else(|| {
                let tb = parts[top].0;
                remaining
                    .iter()
                    .copied()
                    .filter(|&c| beside_left(&tb, &parts[c].0))
                    .min_by(|&a, &b| parts[a].0[0].total_cmp(&parts[b].0[0]).then(parts[b].0[3].total_cmp(&parts[a].0[3])))
                    .unwrap_or(top)
            });
            remaining.retain(|&r| r != pick);
            order.push(pick);
        }
        order.into_iter().map(|i| parts[i].2).collect()
    }

    #[test]
    fn reading_order_matches_naive_reference_across_layouts_and_edge_cases() {
        let page = super::Page::default();
        // Empty and single-element pages.
        assert!(super::reading_order::<usize>(&page, Vec::new()).is_empty());
        assert_eq!(super::reading_order(&page, vec![([0.0, 0.0, 10.0, 10.0], 10.0, 42)]), vec![42]);

        // Deterministic handcrafted cases covering ties, inline continuation, vertical gap break,
        // blocked continuation (above overlap and beside_left), and narrow self-beside_left item.
        let cases: Vec<Vec<([f64; 4], f64, usize)>> = vec![
            vec![
                ([10.0, 700.0, 100.0, 712.0], 12.0, 0),
                ([10.0, 680.0, 100.0, 692.0], 12.0, 1),
                ([10.0, 620.0, 100.0, 632.0], 12.0, 2), // beyond 3.5 * 12 gap
                ([200.0, 700.0, 300.0, 712.0], 12.0, 3),
                ([200.0, 680.0, 300.0, 692.0], 12.0, 4),
            ],
            vec![
                ([10.0, 700.0, 50.0, 712.0], 12.0, 0),
                ([52.0, 700.0, 90.0, 712.0], 12.0, 1), // inline after 0
                ([10.0, 680.0, 90.0, 692.0], 12.0, 2),
                ([10.0, 660.0, 90.0, 672.0], 12.0, 3),
            ],
            vec![
                ([100.0, 700.0, 102.0, 712.0], 12.0, 0), // narrow item (width <= COL_TOL)
                ([50.0, 700.0, 90.0, 712.0], 12.0, 1),   // beside_left of 0
                ([150.0, 690.0, 200.0, 712.0], 12.0, 2),
                ([150.0, 660.0, 200.0, 672.0], 12.0, 3),
            ],
            // Inline item at exact x_lo (pb[2] - 1.0 = 49.0), disjoint from continuation 2 (x1=48.0).
            // Without has_inline, 0 would continue to 2 before 1.
            vec![([10.0, 700.0, 50.0, 712.0], 12.0, 0), ([49.0, 700.0, 90.0, 711.0], 12.0, 1), ([10.0, 680.0, 48.0, 692.0], 12.0, 2)],
            // Inline item near x_hi (pb[2] + INLINE_GAP * ph = 56.0), disjoint from 2.
            vec![([10.0, 700.0, 50.0, 712.0], 12.0, 0), ([55.5, 700.0, 90.0, 711.0], 12.0, 1), ([10.0, 680.0, 48.0, 692.0], 12.0, 2)],
            // Dead item (3, taller so picked first) overlaps 0 inline in x range [49.0, 56.0]:
            // kills mutating `alive[r] && inline_after(...)` to `||`.
            vec![
                ([10.0, 700.0, 50.0, 712.0], 12.0, 0),
                ([10.0, 680.0, 48.0, 692.0], 12.0, 1),
                ([200.0, 700.0, 260.0, 711.0], 12.0, 2),
                ([52.0, 700.0, 90.0, 730.0], 30.0, 3),
            ],
            // Continuation at exact cb[3] == pb[1] + tol (706.0) and exact max gap (694 - 42 = 652).
            vec![
                ([10.0, 700.0, 100.0, 712.0], 12.0, 0),
                ([10.0, 694.0, 100.0, 706.0], 12.0, 1),
                ([10.0, 640.0, 100.0, 652.0], 12.0, 2),
                ([200.0, 700.0, 300.0, 711.0], 12.0, 3),
            ],
            // Exact (y1, x0) ties for top, continuation and beside_left (matches max_by/min_by).
            vec![
                ([200.0, 700.0, 300.0, 712.0], 12.0, 0),
                ([200.0, 700.0, 300.0, 712.0], 12.0, 1),
                ([50.0, 700.0, 100.0, 712.0], 12.0, 2),
                ([50.0, 700.0, 100.0, 712.0], 12.0, 3),
                ([200.0, 680.0, 300.0, 692.0], 12.0, 4),
                ([200.0, 680.0, 300.0, 692.0], 12.0, 5),
            ],
            // 2 identical items to the left of the top one: the first in input order is read first.
            vec![([200.0, 700.0, 300.0, 713.0], 12.0, 0), ([50.0, 700.0, 100.0, 712.0], 12.0, 1), ([50.0, 700.0, 100.0, 712.0], 12.0, 2)],
            // Items 0 and 1 overlap by exactly 0.3 of the narrower one, which is not enough to continue.
            vec![([7.0, 700.0, 30.0, 712.0], 12.0, 0), ([0.0, 680.0, 10.0, 692.0], 12.0, 1), ([100.0, 700.0, 130.0, 711.0], 12.0, 2)],
            // Item 2 is above the continuation but only touches its right edge, so 0 continues to 1.
            vec![([10.0, 700.0, 100.0, 712.0], 12.0, 0), ([10.0, 680.0, 100.0, 692.0], 12.0, 1), ([100.0, 690.0, 150.0, 702.0], 12.0, 2)],
            // Item 1 is upside down (y0 above y1). Item 2 is above its top edge, so 0 doesn't continue to it.
            vec![([10.0, 700.0, 100.0, 712.0], 12.0, 0), ([60.0, 720.0, 200.0, 692.0], 12.0, 1), ([150.0, 700.0, 250.0, 711.0], 12.0, 2)],
            // Non-finite and inverted rects exercise the fallback (no early break) paths.
            vec![
                ([10.0, 712.0, 100.0, 700.0], 12.0, 0), // inverted y
                ([10.0, 680.0, 100.0, 692.0], 12.0, 1),
                ([10.0, 660.0, 100.0, 672.0], f64::NAN, 2),
                ([200.0, 700.0, 250.0, 712.0], 12.0, 3),
            ],
        ];
        for case in cases {
            assert_eq!(super::reading_order(&page, case.clone()), naive_reading_order(&case));
        }

        // Randomized multi-column pages with ties and varying heights.
        let mut seed: u64 = 0x5EED_CAFE_1234_5678;
        let mut next = |bound: u64| -> u64 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % bound
        };
        for _ in 0..30 {
            let count = 10 + next(45) as usize;
            let mut items = Vec::with_capacity(count);
            for i in 0..count {
                let col = (next(3) as f64) * 180.0;
                let x0 = col + (next(30) as f64);
                let w = 20.0 + (next(130) as f64);
                let h = 8.0 + (next(16) as f64);
                let y0 = (next(40) as f64) * 14.0;
                items.push(([x0, y0, x0 + w, y0 + h], h, i));
            }
            assert_eq!(super::reading_order(&page, items.clone()), naive_reading_order(&items));
            // The same page with 1 item upside down, and with 1 coordinate that is not a number.
            let odd = next(count as u64) as usize;
            let upright = items[odd].0;
            items[odd].0 = [upright[0], upright[3], upright[2], upright[1]];
            assert_eq!(super::reading_order(&page, items.clone()), naive_reading_order(&items));
            items[odd].0 = upright;
            items[odd].0[next(4) as usize] = f64::NAN;
            assert_eq!(super::reading_order(&page, items.clone()), naive_reading_order(&items));
        }
    }

    #[test]
    fn reading_order_fast_path_bounds_probes() {
        let page = super::Page::default();
        let measure = |items: Vec<([f64; 4], f64, usize)>| -> usize {
            super::READING_ORDER_PROBES.with(|c| c.set(0));
            let out = super::reading_order(&page, items);
            let probes = super::READING_ORDER_PROBES.with(std::cell::Cell::get);
            assert!(!out.is_empty());
            assert!(probes > 0);
            probes
        };
        // Tight 1-column page (200 items): continuation + blocked + beside_left all prune early.
        let tight: Vec<_> = (0..200)
            .map(|i| {
                let y1 = (200 - i) as f64 * 16.0;
                ([10.0, y1 - 12.0, 50.0, y1], 12.0, i)
            })
            .collect();
        let p_tight = measure(tight);
        assert!(p_tight < 1_000, "tight 1-col used {p_tight} probes");

        // Wide-gap 1-column page (gap > 3.5 * 12): gap break + beside_left break prune in O(1) per row.
        let wide: Vec<_> = (0..200)
            .map(|i| {
                let y1 = (200 - i) as f64 * 80.0;
                ([10.0, y1 - 12.0, 50.0, y1], 12.0, i)
            })
            .collect();
        let p_wide = measure(wide);
        assert!(p_wide < 1_000, "wide-gap 1-col used {p_wide} probes");

        // Decoys sitting just past x_hi (pb[2] + 6.0 = 56.0, decoys at x=60.0) are skipped by by_x0.
        let mut with_decoys: Vec<_> = (0..100)
            .map(|i| {
                let y1 = (100 - i) as f64 * 16.0;
                ([10.0, y1 - 12.0, 50.0, y1], 12.0, i)
            })
            .collect();
        for i in 0..100 {
            let y1 = (100 - i) as f64 * 16.0;
            with_decoys.push(([60.0, y1 - 12.0, 120.0, y1], 12.0, 100 + i));
        }
        let p_decoys = measure(with_decoys);
        assert!(p_decoys < 12_000, "decoy x_hi page used {p_decoys} probes");
    }
}
