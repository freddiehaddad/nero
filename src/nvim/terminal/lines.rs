//! The lines that a terminal writes into its buffer: one for each line that its program printed,
//! the rows that a line wraps onto joined into it (#971). Not in upstream, whose terminal writes a
//! buffer line for each row.
//!
//! `Published` remembers which rows each buffer line shows, as the terminal last wrote them. A
//! refresh compares that layout with the emulator's rows and plans the edits that turn the old
//! lines into the new ones: the rows keep their numbers (`sb_rows`, #759) while the program
//! writes, so a row's piece of its line is the same row before and after, and a line that starts
//! or stops wrapping is joined or split where its rows meet, as `:join` and a line break would do,
//! with the marks on its text. A resize re-wraps the rows, so after one the lines are matched by
//! their text instead, which re-wrapping keeps. The planners only decide; `terminal.rs` applies
//! the edits to the buffer, its marks and its extmarks, and then writes each line's text once.
#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::ops::Range;

/// The rows that each buffer line of a terminal showed when the terminal last wrote its buffer.
/// Rows are numbered as `sb_rows` numbers them (#759).
#[derive(Debug, Default)]
pub(crate) struct Published {
    /// The number of the first row that a line shows.
    first: u64,
    /// For each row from `first`, the byte of its line's text where the row's text starts: 0 for
    /// the first row of a line.
    pieces: VecDeque<u32>,
    /// The number of the first row of each line.
    starts: VecDeque<u64>,
    /// The number of the screen's first row.
    pub(crate) screen: u64,
    /// Whether the lines of the screen were the alternate screen's.
    pub(crate) alt: bool,
}

impl Published {
    /// The number of lines.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.starts.len()
    }

    /// The number of the row after the last row that a line shows.
    #[inline]
    pub(crate) fn end(&self) -> u64 {
        self.first + self.pieces.len() as u64
    }

    /// The number of the first row that a line shows.
    #[inline]
    pub(crate) fn first(&self) -> u64 {
        self.first
    }

    /// The rows of line `line`, counting lines from 0.
    pub(crate) fn rows(&self, line: usize) -> Range<u64> {
        let start = self.starts[line];
        let end = self
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or_else(|| self.end());
        start..end
    }

    /// The line, counting from 0, that shows row `row`, if a line shows it.
    pub(crate) fn line_of(&self, row: u64) -> Option<usize> {
        if row < self.first || row >= self.end() {
            return None;
        }
        Some(self.starts.partition_point(|&start| start <= row) - 1)
    }

    /// The byte where the text of row `row` starts in its line.
    #[cfg(test)]
    pub(crate) fn piece(&self, row: u64) -> u32 {
        self.pieces[(row - self.first) as usize]
    }

    /// The byte where the text of each row of line `line` starts in the line.
    pub(crate) fn line_pieces(&self, line: usize) -> Vec<u32> {
        let rows = self.rows(line);
        let at = (rows.start - self.first) as usize;
        self.pieces
            .range(at..at + (rows.end - rows.start) as usize)
            .copied()
            .collect()
    }

    /// Whether there are no lines.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Whether row `row` starts a line.
    pub(crate) fn starts_line(&self, row: u64) -> bool {
        self.line_of(row)
            .is_some_and(|line| self.starts[line] == row)
    }

    /// The first rows of the lines that start at row `row` or after it, in order.
    pub(crate) fn starts_from(&self, row: u64) -> impl Iterator<Item = u64> + '_ {
        let line = self.starts.partition_point(|&start| start < row);
        self.starts.range(line..).copied()
    }

    /// Whether a line shows exactly the rows `rows`.
    pub(crate) fn has_line(&self, rows: &Range<u64>) -> bool {
        self.line_of(rows.start)
            .is_some_and(|line| self.rows(line) == *rows)
    }

    /// Forgets the first line.
    pub(crate) fn pop_front(&mut self) {
        let rows = self.rows(0);
        self.starts.pop_front();
        self.pieces.drain(..(rows.end - rows.start) as usize);
        self.first = rows.end;
        if self.starts.is_empty() {
            self.pieces.clear();
        }
    }

    /// Replaces line `from` and every line after it with `new`, whose rows follow those of the
    /// lines before. `new` gives each line's rows and the byte where each row's text starts.
    pub(crate) fn replace_tail(&mut self, from: usize, new: &[NewLine]) {
        let keep_rows = if from < self.len() {
            (self.starts[from] - self.first) as usize
        } else {
            self.pieces.len()
        };
        self.starts.truncate(from);
        self.pieces.truncate(keep_rows);
        if self.starts.is_empty() {
            self.first = new.first().map_or(self.first, |line| line.rows.start);
            self.pieces.clear();
        }
        for line in new {
            debug_assert_eq!(
                line.rows.start,
                self.end(),
                "lines without rows between them"
            );
            self.starts.push_back(line.rows.start);
            self.pieces.extend(line.pieces.iter().copied());
        }
    }

    /// Replaces lines `from..to` with `new`, whose rows follow those of the lines before and end
    /// where the rows of the lines after start.
    pub(crate) fn replace(&mut self, from: usize, to: usize, new: &[NewLine]) {
        // A refresh that changed no line replaces none; copying every line after them would cost
        // each such refresh the whole history.
        if from == to && new.is_empty() {
            return;
        }
        let (tail_starts, tail_pieces): (Vec<u64>, Vec<u32>) = if to < self.len() {
            let at = (self.starts[to] - self.first) as usize;
            (
                self.starts.range(to..).copied().collect(),
                self.pieces.range(at..).copied().collect(),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        self.replace_tail(from, new);
        if let Some(&start) = tail_starts.first() {
            if self.starts.is_empty() {
                self.first = start;
                self.pieces.clear();
            }
            debug_assert_eq!(start, self.end(), "lines without rows between them");
            self.starts.extend(tail_starts);
            self.pieces.extend(tail_pieces);
        }
    }
}

/// A line as the terminal will write it: its rows, the byte where the text of each starts, and its
/// text, and whether the terminal writes it even if the buffer already has its text, as it does
/// for a row that the program changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NewLine {
    pub(crate) rows: Range<u64>,
    pub(crate) pieces: Vec<u32>,
    pub(crate) text: Vec<u8>,
    pub(crate) force: bool,
}

impl NewLine {
    /// The bytes of the text of row `row`, one of the line's rows.
    fn piece_len(&self, row: u64) -> u32 {
        let k = (row - self.rows.start) as usize;
        let end = self
            .pieces
            .get(k + 1)
            .copied()
            .unwrap_or(self.text.len() as u32);
        end - self.pieces[k]
    }
}

/// A line as the terminal last wrote it: its rows, the byte where the text of each starts, and the
/// length of the line in the buffer, which the user may have changed with 'modifiable'.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OldLine {
    pub(crate) rows: Range<u64>,
    pub(crate) pieces: Vec<u32>,
    pub(crate) len: u32,
}

impl OldLine {
    /// The bytes of the line's text that row `row` gives, as `start..end`, clamped to the line.
    fn piece(&self, row: u64) -> (u32, u32) {
        let k = (row - self.rows.start) as usize;
        let start = self.pieces[k].min(self.len);
        let end = self.pieces.get(k + 1).copied().unwrap_or(self.len);
        (start, end.clamp(start, self.len))
    }
}

/// An edit of the lines of a terminal's buffer, in the order in which it applies: each counts lines
/// as the edits before it left them. Edits change the number of lines and move the marks with
/// their text; the text of each line is written afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineOp {
    /// Line `lnum + 1` joins the end of line `lnum`, whose text is then `col` bytes long, as
    /// `:join!` joins it: its marks move to the end of line `lnum`.
    Join { lnum: i32, col: i32 },
    /// Line `lnum` splits before byte `col`, as a line break typed there splits it: the marks from
    /// `col` on move to the new line after it.
    Split { lnum: i32, col: i32 },
    /// Bytes `col..col + old_len` of line `lnum` become `new_len` bytes: the marks after them move
    /// with the text after them. Marks in them keep their columns, as when the terminal rewrites a
    /// line.
    Resize {
        lnum: i32,
        col: i32,
        old_len: i32,
        new_len: i32,
    },
    /// `count` lines are added after line `after`.
    Insert { after: i32, count: i32 },
    /// Lines `lnum..lnum + count` are deleted, and their marks with them.
    Delete { lnum: i32, count: i32 },
}

/// Plans the edits that turn `old`, the lines that the terminal last wrote from line `lnum` on,
/// into `new`, the lines that the same rows make now: the program wrote the rows without moving
/// them, so each row is the same row in both, and only the lines that its rows make differ. A line
/// that starts in `old` before the first row of `new` lost its first rows, which history dropped.
pub(crate) fn plan_rows(old: &[OldLine], new: &[NewLine], lnum: i32, ops: &mut Vec<LineOp>) {
    let mut lnum = lnum;
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        let (gi, gj) = (i, j);
        if i == old.len() {
            let count = (new.len() - j) as i32;
            ops.push(LineOp::Insert {
                after: lnum - 1,
                count,
            });
            return;
        }
        if j == new.len() {
            ops.push(LineOp::Delete {
                lnum,
                count: (old.len() - i) as i32,
            });
            return;
        }
        // The lines of each side up to the first row where both end a line, or where one side
        // ends.
        let mut end_old = old[i].rows.end;
        let mut end_new = new[j].rows.end;
        i += 1;
        j += 1;
        while end_old != end_new {
            if end_old < end_new && i < old.len() && old[i].rows.start == end_old {
                end_old = old[i].rows.end;
                i += 1;
            } else if end_new < end_old && j < new.len() && new[j].rows.start == end_new {
                end_new = new[j].rows.end;
                j += 1;
            } else {
                break;
            }
        }
        plan_group(&old[gi..i], &new[gj..j], lnum, ops);
        lnum += (j - gj) as i32;
    }
}

/// Plans the edits that turn `old`, lines from line `lnum` on, into `new`, which make the same
/// rows, except that `old` may start before `new` or end after it, and `new` may end after `old`:
/// join the old lines, give each row's text its new length, from the last row, and split the line
/// where the new lines start, from the last.
fn plan_group(old: &[OldLine], new: &[NewLine], lnum: i32, ops: &mut Vec<LineOp>) {
    // Where each old line starts in the joined line.
    let mut bases = Vec::with_capacity(old.len());
    let mut joined = 0;
    for (k, line) in old.iter().enumerate() {
        if k > 0 {
            ops.push(LineOp::Join {
                lnum,
                col: joined as i32,
            });
        }
        bases.push(joined);
        joined += line.len;
    }
    let first = old[0].rows.start.min(new[0].rows.start);
    let last = old[old.len() - 1].rows.end.max(new[new.len() - 1].rows.end);
    // From the last row, so the rows before keep their bytes.
    let mut new_line = new.len();
    let mut old_line = old.len();
    for row in (first..last).rev() {
        while new_line > 0 && new[new_line - 1].rows.start > row {
            new_line -= 1;
        }
        while old_line > 0 && old[old_line - 1].rows.start > row {
            old_line -= 1;
        }
        let new_len = match new_line.checked_sub(1) {
            Some(k) if new[k].rows.contains(&row) => new[k].piece_len(row),
            _ => 0,
        };
        let (col, old_len) = match old_line.checked_sub(1) {
            Some(k) if old[k].rows.contains(&row) => {
                let (start, end) = old[k].piece(row);
                (bases[k] + start, end - start)
            }
            // A row after the old lines adds its text at the end.
            _ if row >= old[old.len() - 1].rows.end => (joined, 0),
            _ => (0, 0),
        };
        // Only the marks of the rows after it move, so a row at the end of the joined line, whose
        // marks after its text stay where they are as on any line that the terminal rewrites,
        // needs no edit.
        if new_len != old_len && col + old_len < joined {
            ops.push(LineOp::Resize {
                lnum,
                col: col as i32,
                old_len: old_len as i32,
                new_len: new_len as i32,
            });
        }
    }
    let mut starts = Vec::with_capacity(new.len());
    let mut at = 0;
    for line in new {
        starts.push(at);
        at += line.text.len() as i32;
    }
    for &col in starts.iter().skip(1).rev() {
        ops.push(LineOp::Split { lnum, col });
    }
}

/// Plans the edits that turn `old`, the text of the lines from line `lnum` on, into `new`, after a
/// resize re-wrapped the rows: the lines keep their text, so the lines at either end whose text is
/// the same stay, and between them, if the new lines are the old ones broken elsewhere, the old
/// lines are joined and split, without the spaces that ended a row where the new lines end. Lines
/// that differ otherwise are replaced in order, and the old or the new ones left over are deleted
/// or added.
pub(crate) fn plan_text(old: &[&[u8]], new: &[&[u8]], lnum: i32, ops: &mut Vec<LineOp>) {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(old, new)| old == new)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];
    let lnum = lnum + prefix as i32;
    if old_mid.is_empty() && new_mid.is_empty() {
        return;
    }
    if !old_mid.is_empty()
        && !new_mid.is_empty()
        && let Some(pads) = rewrapped(old_mid, new_mid)
    {
        let mut joined = 0;
        for (k, line) in old_mid.iter().enumerate() {
            if k > 0 {
                ops.push(LineOp::Join {
                    lnum,
                    col: joined as i32,
                });
            }
            joined += line.len();
        }
        // The spaces before each new line after the first, which end the line before, where
        // they are in the joined line, and where each new line starts once they are gone.
        let mut at = 0;
        let mut kept = 0;
        let mut pad_at = Vec::with_capacity(new_mid.len());
        let mut splits = Vec::with_capacity(new_mid.len());
        for (k, line) in new_mid.iter().enumerate() {
            if k > 0 {
                pad_at.push((at, pads[k - 1]));
                at += pads[k - 1];
                splits.push(kept);
            }
            at += line.len();
            kept += line.len();
        }
        for &(col, pad) in pad_at.iter().rev() {
            if pad > 0 {
                ops.push(LineOp::Resize {
                    lnum,
                    col: col as i32,
                    old_len: pad as i32,
                    new_len: 0,
                });
            }
        }
        for &col in splits.iter().rev() {
            ops.push(LineOp::Split {
                lnum,
                col: col as i32,
            });
        }
        return;
    }
    let paired = old_mid.len().min(new_mid.len()) as i32;
    if old_mid.len() > new_mid.len() {
        ops.push(LineOp::Delete {
            lnum: lnum + paired,
            count: (old_mid.len() - new_mid.len()) as i32,
        });
    } else if new_mid.len() > old_mid.len() {
        ops.push(LineOp::Insert {
            after: lnum + paired - 1,
            count: (new_mid.len() - old_mid.len()) as i32,
        });
    }
}

/// If `new` is the text of `old` broken into lines elsewhere, the spaces that `old` has before
/// each new line after the first: a row that a line wrapped from gives its blank cells as spaces,
/// which the last row of a line leaves out. Spaces may also end the last line.
fn rewrapped(old: &[&[u8]], new: &[&[u8]]) -> Option<Vec<usize>> {
    let joined: Vec<u8> = old.concat();
    let mut pos = 0;
    let mut pads = Vec::with_capacity(new.len().saturating_sub(1));
    for (k, line) in new.iter().enumerate() {
        if k > 0 {
            // The fewest spaces after which the next line follows.
            let mut pad = 0;
            while !joined[pos + pad..].starts_with(line) {
                if joined.get(pos + pad) != Some(&b' ') {
                    return None;
                }
                pad += 1;
            }
            pads.push(pad);
            pos += pad;
        }
        if !joined[pos..].starts_with(line) {
            return None;
        }
        pos += line.len();
    }
    joined[pos..].iter().all(|&b| b == b' ').then_some(pads)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A buffer of lines whose marks are positions, to which the edits apply as `terminal.rs`
    /// applies them to a buffer's marks; the text of each line is then written as the new lines'.
    struct Model {
        lines: Vec<Vec<u8>>,
        marks: Vec<(i32, i32)>,
    }

    impl Model {
        fn new(lines: &[&str], marks: &[(i32, i32)]) -> Self {
            Self {
                lines: lines.iter().map(|l| l.as_bytes().to_vec()).collect(),
                marks: marks.to_vec(),
            }
        }

        /// Applies `ops`, which move only the marks and the number of lines, then writes `new`
        /// from line `lnum`.
        fn apply(&mut self, ops: &[LineOp], lnum: i32, new: &[&str]) {
            for &op in ops {
                match op {
                    LineOp::Join { lnum, col } => {
                        for m in &mut self.marks {
                            if m.0 == lnum + 1 {
                                *m = (lnum, m.1 + col);
                            } else if m.0 > lnum + 1 {
                                m.0 -= 1;
                            }
                        }
                        self.lines.remove(lnum as usize);
                    }
                    LineOp::Split { lnum, col } => {
                        for m in &mut self.marks {
                            if m.0 > lnum {
                                m.0 += 1;
                            } else if m.0 == lnum && m.1 >= col {
                                *m = (lnum + 1, m.1 - col);
                            }
                        }
                        self.lines.insert(lnum as usize, Vec::new());
                    }
                    LineOp::Resize {
                        lnum,
                        col,
                        old_len,
                        new_len,
                    } => {
                        for m in &mut self.marks {
                            if m.0 == lnum && m.1 >= col + old_len {
                                m.1 += new_len - old_len;
                            }
                        }
                    }
                    LineOp::Insert { after, count } => {
                        for m in &mut self.marks {
                            if m.0 > after {
                                m.0 += count;
                            }
                        }
                        for _ in 0..count {
                            self.lines.insert(after as usize, Vec::new());
                        }
                    }
                    LineOp::Delete { lnum, count } => {
                        self.marks.retain(|m| !(lnum..lnum + count).contains(&m.0));
                        for m in &mut self.marks {
                            if m.0 >= lnum + count {
                                m.0 -= count;
                            }
                        }
                        for _ in 0..count {
                            self.lines.remove((lnum - 1) as usize);
                        }
                    }
                }
            }
            let start = (lnum - 1) as usize;
            assert_eq!(self.lines.len(), start + new.len(), "line count");
            for (k, text) in new.iter().enumerate() {
                self.lines[start + k] = text.as_bytes().to_vec();
            }
        }
    }

    /// Lines of rows from `first` on: each line is the texts of its rows.
    fn rows_lines(first: u64, lines: &[&[&str]]) -> (Vec<OldLine>, Vec<NewLine>) {
        let mut old = Vec::new();
        let mut new = Vec::new();
        let mut row = first;
        for rows in lines {
            let mut pieces = Vec::new();
            let mut text = Vec::new();
            for piece in *rows {
                pieces.push(text.len() as u32);
                text.extend_from_slice(piece.as_bytes());
            }
            let range = row..row + rows.len() as u64;
            row = range.end;
            old.push(OldLine {
                rows: range.clone(),
                pieces: pieces.clone(),
                len: text.len() as u32,
            });
            new.push(NewLine {
                rows: range,
                pieces,
                text,
                force: false,
            });
        }
        (old, new)
    }

    fn texts(lines: &[&[&str]]) -> Vec<String> {
        lines.iter().map(|rows| rows.concat()).collect()
    }

    fn check_rows(
        before: &[&[&str]],
        after: &[&[&str]],
        after_first: u64,
        marks: &[(i32, i32)],
        expected: &[(i32, i32)],
    ) {
        let (old, _) = rows_lines(0, before);
        let (_, new) = rows_lines(after_first, after);
        let mut ops = Vec::new();
        plan_rows(&old, &new, 1, &mut ops);
        let before_texts = texts(before);
        let mut model = Model::new(
            &before_texts.iter().map(String::as_str).collect::<Vec<_>>(),
            marks,
        );
        let after_texts = texts(after);
        model.apply(
            &ops,
            1,
            &after_texts.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        assert_eq!(model.marks, expected, "marks after {ops:?}");
    }

    #[test]
    fn unchanged_rows_plan_nothing() {
        let lines: &[&[&str]] = &[&["abc", "de"], &["f"]];
        let (old, new) = rows_lines(0, lines);
        let mut ops = Vec::new();
        plan_rows(&old, &new, 1, &mut ops);
        assert!(ops.is_empty(), "{ops:?}");
    }

    #[test]
    fn a_wrap_joins_the_next_line_with_its_marks() {
        // `abc` wraps onto the row that was the line `xy`, which now reads `de`.
        check_rows(
            &[&["abc"], &["xy"], &["g"]],
            &[&["abc", "de"], &["g"]],
            0,
            &[(1, 1), (2, 1), (3, 0)],
            &[(1, 1), (1, 4), (2, 0)],
        );
    }

    #[test]
    fn an_ended_wrap_splits_the_line_with_its_marks() {
        check_rows(
            &[&["abc", "TAIL"], &["g"]],
            &[&["abc"], &["TAIL"], &["g"]],
            0,
            &[(1, 1), (1, 4), (2, 0)],
            &[(1, 1), (2, 1), (3, 0)],
        );
    }

    #[test]
    fn a_shorter_row_moves_the_marks_of_the_rows_after_it() {
        // A wrapped wide character's row: `a`, padding, then `字` on the next row. Ending the
        // wrap drops the padding that a row gives the line it wraps.
        check_rows(
            &[&["a   ", "字"]],
            &[&["a"], &["字"]],
            0,
            &[(1, 0), (1, 4)],
            &[(1, 0), (2, 0)],
        );
        // Join, then a first row with fewer bytes, then a split: the mark stays on `T`.
        check_rows(
            &[&["éabc", "TAIL"]],
            &[&["    "], &["TAIL"]],
            0,
            &[(1, 5)],
            &[(2, 0)],
        );
    }

    #[test]
    fn rows_that_history_dropped_leave_the_line() {
        // The line's first row is gone: its text goes, and the marks after it move back.
        check_rows(
            &[&["abc", "def"], &["g"]],
            &[&["def"], &["g"]],
            1,
            &[(1, 4), (2, 0)],
            &[(1, 1), (2, 0)],
        );
    }

    #[test]
    fn new_rows_add_lines_or_extend_the_last() {
        check_rows(
            &[&["ab"]],
            &[&["ab", "cd"], &["e"]],
            0,
            &[(1, 1)],
            &[(1, 1)],
        );
        // Fewer rows: the lines past the new last row go.
        check_rows(
            &[&["a"], &["b"], &["c"]],
            &[&["a"]],
            0,
            &[(1, 0), (3, 0)],
            &[(1, 0)],
        );
    }

    #[test]
    fn interleaved_boundaries_make_one_group() {
        // Old lines [r0 r1][r2 r3]; new lines [r0][r1 r2][r3].
        check_rows(
            &[&["ab", "cd"], &["ef", "gh"]],
            &[&["ab"], &["cd", "ef"], &["gh"]],
            0,
            &[(1, 0), (1, 2), (2, 0), (2, 2)],
            &[(1, 0), (2, 0), (2, 2), (3, 0)],
        );
    }

    fn check_text(before: &[&str], after: &[&str], marks: &[(i32, i32)], expected: &[(i32, i32)]) {
        let old: Vec<&[u8]> = before.iter().map(|l| l.as_bytes()).collect();
        let new: Vec<&[u8]> = after.iter().map(|l| l.as_bytes()).collect();
        let mut ops = Vec::new();
        plan_text(&old, &new, 1, &mut ops);
        let mut model = Model::new(before, marks);
        model.apply(&ops, 1, after);
        assert_eq!(model.marks, expected, "marks after {ops:?}");
    }

    #[test]
    fn a_resize_keeps_lines_with_the_same_text() {
        check_text(&["a", "b", "c"], &["a", "b", "c"], &[(2, 0)], &[(2, 0)]);
        // Lines that the hidden main screen pushed into history while the alternate one shows.
        check_text(&["a", "b"], &["a", "x", "y", "b"], &[(2, 0)], &[(4, 0)]);
    }

    #[test]
    fn a_resize_that_breaks_a_line_elsewhere_keeps_its_marks() {
        // The line that wraps from history onto the screen is cut at 10,000 cells in another
        // place after the resize pushes it into history again.
        check_text(
            &["head", "abcdefgh", "B"],
            &["head", "abcde", "fgh", "B"],
            &[(2, 6), (3, 0)],
            &[(3, 1), (4, 0)],
        );
        // A row that a line wrapped from gave its blank cells as spaces.
        check_text(&["a   字"], &["a", "字"], &[(1, 4)], &[(2, 0)]);
        check_text(&["a", "字"], &["a字"], &[(2, 0)], &[(1, 1)]);
    }

    #[test]
    fn a_resize_replaces_other_lines_in_order() {
        check_text(&["a", "b"], &["c"], &[(1, 0), (2, 0)], &[(1, 0)]);
        check_text(&["a"], &["c", "d"], &[(1, 0)], &[(1, 0)]);
    }

    /// A line of rows `rows` whose texts start at `pieces`.
    fn line(rows: Range<u64>, pieces: &[u32]) -> NewLine {
        NewLine {
            rows,
            pieces: pieces.to_vec(),
            text: Vec::new(),
            force: false,
        }
    }

    #[test]
    fn published_replace_keeps_the_lines_after() {
        let mut p = Published::default();
        p.replace_tail(
            0,
            &[
                line(10..12, &[0, 3]),
                line(12..13, &[0]),
                line(13..15, &[0, 4]),
            ],
        );
        p.replace(1, 2, &[line(12..13, &[0])]);
        assert_eq!((p.len(), p.first(), p.end()), (3, 10, 15));
        assert_eq!(p.rows(2), 13..15);
        assert_eq!(p.piece(14), 4);
        assert!(p.has_line(&(12..13)));
        assert!(!p.has_line(&(12..14)));
        // The first lines go.
        p.replace(0, 2, &[]);
        assert_eq!((p.len(), p.first(), p.end()), (1, 13, 15));
        assert_eq!(p.piece(14), 4);
    }

    #[test]
    fn published_rows_and_lines() {
        let mut published = Published::default();
        let (_, new) = rows_lines(5, &[&["ab", "c"], &["d"], &["e", "f", "g"]]);
        published.replace_tail(0, &new);
        assert_eq!(published.len(), 3);
        assert_eq!(published.first(), 5);
        assert_eq!(published.end(), 11);
        assert_eq!(published.line_of(4), None);
        assert_eq!(published.line_of(6), Some(0));
        assert_eq!(published.line_of(7), Some(1));
        assert_eq!(published.line_of(10), Some(2));
        assert_eq!(published.line_of(11), None);
        assert_eq!(published.piece(6), 2);
        assert!(published.starts_line(8) && !published.starts_line(9));
        let starts_from = |row| published.starts_from(row).collect::<Vec<_>>();
        assert_eq!(starts_from(4), [5, 7, 8]);
        assert_eq!(starts_from(6), [7, 8]);
        assert_eq!(starts_from(8), [8]);
        assert!(starts_from(9).is_empty());
        published.pop_front();
        assert_eq!((published.first(), published.len()), (7, 2));
        let (_, tail) = rows_lines(8, &[&["x"], &["y"]]);
        published.replace_tail(1, &tail);
        assert_eq!(published.rows(1), 8..9);
        assert_eq!(published.rows(2), 9..10);
        published.replace_tail(0, &[]);
        assert_eq!(published.len(), 0);
    }
}
