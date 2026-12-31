//! The rows of a terminal's history, kept compactly: a row's text as the buffer shows it, and its
//! cells' attributes as runs, instead of a 24-byte cell for each column (#523).

use std::cell::RefCell;
use std::collections::VecDeque;

use super::screen::{
    CUT_BIT, SbLineRow, ScreenCell, VTermLineInfo, VTermScreenCell, VTermScreenCellAttrs, fill_cell,
};
use crate::api::ui::MAX_SCHAR_SIZE;
use crate::grid::{Schar, schar_from_bytes, schar_get_adv, schar_high};

/// A layout byte's length bits for a cell without a character that the row's text shows as a
/// space before its last character.
const ERASED: u8 = 0x7f;
/// A layout byte's length bits for the cell after a wide cell, which the text skips.
const NO_TEXT: u8 = 0x7e;
/// A layout byte's bit for a cell two columns wide.
const WIDE: u8 = 0x80;
/// A layout byte's bit, beside the length of the cell's character, for a cell whose cluster was
/// cut (`CUT_BIT`, #829). A character's text, at most `MAX_SCHAR_SIZE - 1` bytes, is shorter.
const CUT: u8 = 0x20;
const _: () = assert!(MAX_SCHAR_SIZE <= CUT as usize);
/// `HistoryRow::layout_len` for a row whose cells are kept as they are.
const RAW: u32 = u32::MAX;
/// The bytes of a run: its first column, then the attributes of `Attrs`.
const RUN_SIZE: usize = 23;
/// The bytes of a cell of a row kept as it is.
const RAW_CELL_SIZE: usize = 24;

/// A row of the screen that goes into history: its cells as the screen keeps them, which history
/// reads as `vterm_screen_get_cell` gives them without reverse video (DECSCNM). That is a setting
/// of the display, which applies to history when it is drawn (#933).
#[derive(Clone, Copy)]
pub struct SbRow<'a> {
    cells: &'a [ScreenCell],
}

impl<'a> SbRow<'a> {
    #[inline]
    pub fn new(cells: &'a [ScreenCell]) -> Self {
        Self { cells }
    }

    #[cfg(test)]
    #[inline]
    pub fn cols(&self) -> usize {
        self.cells.len()
    }

    /// Cell `col`, as `vterm_screen_get_cell` gives it without reverse video.
    #[inline]
    pub fn cell(&self, col: usize) -> VTermScreenCell {
        let mut cell = VTermScreenCell::default();
        fill_cell(&mut cell, &self.cells[col], self.wide(col), 0);
        cell
    }

    #[inline]
    fn wide(&self, col: usize) -> bool {
        self.cells
            .get(col + 1)
            .is_some_and(|next| next.schar == u32::MAX)
    }
}

/// The attributes of a cell that its runs keep: all but `CUT_BIT`, which the layout keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Attrs {
    flags: u32,
    fg: [u8; 4],
    bg: [u8; 4],
    ul: [u8; 3],
    uri: i32,
}

impl Attrs {
    #[inline]
    fn of(cell: &VTermScreenCell) -> Self {
        Self {
            flags: cell.attrs.flags & !CUT_BIT,
            fg: cell.fg.bytes,
            bg: cell.bg.bytes,
            ul: cell.ul,
            uri: cell.uri,
        }
    }

    fn write(&self, start: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.fg);
        out.extend_from_slice(&self.bg);
        out.extend_from_slice(&self.ul);
        out.extend_from_slice(&self.uri.to_le_bytes());
    }

    /// The first column and attributes of the run in `bytes`.
    fn read(bytes: &[u8]) -> (u32, Self) {
        let b = |i: usize| bytes[i];
        let u32_at = |i: usize| u32::from_le_bytes([b(i), b(i + 1), b(i + 2), b(i + 3)]);
        let attrs = Self {
            flags: u32_at(4),
            fg: [b(8), b(9), b(10), b(11)],
            bg: [b(12), b(13), b(14), b(15)],
            ul: [b(16), b(17), b(18)],
            uri: u32_at(19) as i32,
        };
        (u32_at(0), attrs)
    }

    #[inline]
    fn apply(&self, cell: &mut VTermScreenCell) {
        cell.attrs = VTermScreenCellAttrs { flags: self.flags };
        cell.fg.bytes = self.fg;
        cell.bg.bytes = self.bg;
        cell.ul = self.ul;
        cell.uri = self.uri;
    }
}

/// The cells of a row that history encodes.
trait Cells {
    fn len(&self) -> usize;
    fn cell(&self, col: usize) -> VTermScreenCell;
    /// The character and width of cell `col`.
    #[inline]
    fn glyph(&self, col: usize) -> (Schar, i8) {
        let cell = self.cell(col);
        (cell.schar, cell.width)
    }
    /// Whether characters of the cluster of cell `col` were dropped (`CUT_BIT`).
    #[inline]
    fn cut(&self, col: usize) -> bool {
        self.cell(col).attrs.cut()
    }
    /// Whether cell `col` certainly has the attributes of the cell before it.
    #[inline]
    fn same_attrs_as_prev(&self, _col: usize) -> bool {
        false
    }
    #[inline]
    fn attrs(&self, col: usize) -> Attrs {
        Attrs::of(&self.cell(col))
    }
    /// The screen's cells, when these are a row of them, which the encoders read directly.
    #[inline]
    fn screen_cells(&self) -> Option<&[ScreenCell]> {
        None
    }
}

impl Cells for SbRow<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.cells.len()
    }
    #[inline]
    fn screen_cells(&self) -> Option<&[ScreenCell]> {
        Some(self.cells)
    }
    #[inline]
    fn cell(&self, col: usize) -> VTermScreenCell {
        SbRow::cell(self, col)
    }
    #[inline]
    fn glyph(&self, col: usize) -> (Schar, i8) {
        let schar = self.cells[col].schar;
        let schar = if schar == u32::MAX { 0 } else { schar };
        (schar, if self.wide(col) { 2 } else { 1 })
    }
    #[inline]
    fn cut(&self, col: usize) -> bool {
        self.cells[col].pen.cut()
    }
}

impl Cells for [VTermScreenCell] {
    #[inline]
    fn len(&self) -> usize {
        <[VTermScreenCell]>::len(self)
    }
    #[inline]
    fn cell(&self, col: usize) -> VTermScreenCell {
        self[col]
    }
}

/// `cols` copies of a cell.
struct Repeat<'a>(&'a VTermScreenCell, usize);

impl Cells for Repeat<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.1
    }
    #[inline]
    fn cell(&self, _col: usize) -> VTermScreenCell {
        *self.0
    }
    #[inline]
    fn same_attrs_as_prev(&self, col: usize) -> bool {
        col > 0
    }
}

/// The character of a cell whose text is one byte, which most cells' are. A character in the glyph
/// cache isn't, though its number can look like one byte.
#[inline]
fn single_byte(schar: Schar) -> Option<u8> {
    let bytes = schar.to_ne_bytes();
    (bytes[0] != 0 && bytes[1..] == [0, 0, 0] && !schar_high(schar)).then_some(bytes[0])
}

std::thread_local! {
    /// Where a row is encoded before it is copied to an allocation of its size.
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// A row of history. It keeps the text that the buffer shows for the row, the layout of the
/// characters of that text in the row's cells, and the runs of cells with the same attributes, so
/// that it gives back each cell that it was pushed with.
///
/// `data` is the layout, one byte for each cell up to the last that isn't an erased cell one
/// column wide, then the text, then the runs. A layout byte's low bits are the length of the
/// cell's character in the text, with `CUT` if its cluster was cut, `ERASED`, or `NO_TEXT`; its
/// `WIDE` bit says the cell is two columns wide. A row whose cells up to its last character each
/// hold a one-byte character and are one column wide, as most rows' are, has no layout: its text is
/// a byte for each of those cells. A row that this can't describe keeps its cells as they are, in
/// place of the layout. A layout keeps no `CUT` for a cell without a character: only the second
/// half of a wide character can have the flag, left from an earlier cell, and nothing reads it.
#[derive(Default)]
pub struct HistoryRow {
    data: Vec<u8>,
    text_len: u32,
    layout_len: u32,
    runs: u32,
    cols: u32,
    info: VTermLineInfo,
}

impl HistoryRow {
    /// Makes this the row `row`, with line info `info`. Keeps its allocation if it fits.
    pub fn encode_row(&mut self, row: SbRow<'_>, info: VTermLineInfo) {
        self.encode(&row, info);
    }

    /// Makes this the row of `cells`, with line info `info`.
    pub fn encode_cells(&mut self, cells: &[VTermScreenCell], info: VTermLineInfo) {
        self.encode(cells, info);
    }

    /// Replaces every cell with `blank`, keeping the number of cells and the line info.
    pub fn fill(&mut self, blank: &VTermScreenCell) {
        self.encode(&Repeat(blank, self.cols()), self.info);
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols as usize
    }

    #[inline]
    pub fn info(&self) -> VTermLineInfo {
        self.info
    }

    #[inline]
    pub fn info_mut(&mut self) -> &mut VTermLineInfo {
        &mut self.info
    }

    /// The row's text, as the buffer shows it: each character, a space for each cell without one
    /// before the last character, and nothing for the cell after a wide character.
    #[inline]
    pub fn text(&self) -> &[u8] {
        let start = self.text_start();
        &self.data[start..start + self.text_len as usize]
    }

    /// Whether each cell is one column wide and the text has a byte for each cell up to the last
    /// that has a character, the cells after it being blank, as most rows' are.
    #[inline]
    pub fn one_byte_cells(&self) -> bool {
        self.layout_len == 0
    }

    /// The row's cells, as it was given them.
    pub fn cells(&self) -> HistoryCells<'_> {
        HistoryCells {
            row: self,
            col: 0,
            text_pos: 0,
            next_run: 0,
            next_run_start: if self.runs > 0 { 0 } else { u32::MAX },
            attrs: None,
        }
    }

    #[inline]
    fn text_start(&self) -> usize {
        if self.layout_len == RAW {
            self.cols() * RAW_CELL_SIZE
        } else {
            self.layout_len as usize
        }
    }

    fn runs_start(&self) -> usize {
        self.text_start() + self.text_len as usize
    }

    fn encode<C: Cells + ?Sized>(&mut self, src: &C, info: VTermLineInfo) {
        let cols = src.len();
        self.cols = u32::try_from(cols).expect("row width fits in u32");
        self.info = info;
        SCRATCH.with_borrow_mut(|scratch| {
            scratch.clear();
            let (layout_len, text_len) = match encode_text(src, scratch) {
                Some(lens) => lens,
                None => {
                    scratch.clear();
                    (RAW, encode_raw(src, scratch))
                }
            };
            self.layout_len = layout_len;
            self.text_len = text_len;
            self.runs = if layout_len == RAW {
                0
            } else {
                encode_runs(src, scratch)
            };
            let len = scratch.len();
            if self.data.capacity() < len || self.data.capacity() > 2 * len + 16 {
                self.data = Vec::with_capacity(len);
            }
            self.data.clear();
            self.data.extend_from_slice(scratch);
        });
    }
}

/// Puts the layout and text of the cells of `src` in `out`, as `HistoryRow` keeps them, and
/// returns the lengths of the layout and text, or `None` if the layout can't describe the cells.
fn encode_text<C: Cells + ?Sized>(src: &C, out: &mut Vec<u8>) -> Option<(u32, u32)> {
    let cols = src.len();
    let one_byte = match src.screen_cells() {
        Some(cells) => one_byte_screen_text(cells, out),
        None => one_byte_text(src, out),
    };
    if let Some(text_len) = one_byte {
        return Some((0, text_len));
    }
    out.clear();

    // The layout comes first, but its length is known only at the end, so the text goes after a
    // byte for each cell and moves back once the layout is trimmed.
    out.resize(cols, ERASED);
    let mut line_end = cols;
    let mut col = 0;
    let mut glyph = [0u8; MAX_SCHAR_SIZE];
    while col < cols {
        let (schar, width) = src.glyph(col);
        if width != 1 && width != 2 {
            return None;
        }
        let mut layout = if schar == 0 {
            out.push(b' ');
            ERASED
        } else {
            let len = schar_get_adv(&mut glyph, schar);
            if len == 0 || len >= usize::from(CUT) {
                return None;
            }
            // The layout gives back the character from its text, so the text must name it.
            if len <= 4 && single_or_inline(schar, &glyph[..len]).is_none() {
                return None;
            }
            out.extend_from_slice(&glyph[..len]);
            line_end = out.len();
            // A cluster is cut only once more than 25 bytes of it fit, so a cell whose text fits in
            // its number, as most cells' does, skips the flag.
            debug_assert!(len > 4 || !src.cut(col));
            len as u8 | if len > 4 && src.cut(col) { CUT } else { 0 }
        };
        if width == 2 {
            layout |= WIDE;
            if col + 1 < cols {
                let (next, next_width) = src.glyph(col + 1);
                if next != 0 || (next_width != 1 && next_width != 2) {
                    return None;
                }
                out[col + 1] = NO_TEXT | if next_width == 2 { WIDE } else { 0 };
            }
        }
        out[col] = layout;
        col += width as usize;
    }
    out.truncate(line_end);
    let text_len = line_end - cols;
    let mut layout_len = cols;
    while layout_len > 0 && out[layout_len - 1] == ERASED {
        layout_len -= 1;
    }
    out.copy_within(cols..line_end, layout_len);
    out.truncate(layout_len + text_len);
    Some((layout_len as u32, text_len as u32))
}

/// Puts the text of the cells of `src` in `out` and returns its length, if each cell holds a
/// one-byte character one column wide up to the last that holds a character, so that the row
/// needs no layout. Otherwise returns `None`, leaving some of the text in `out`.
fn one_byte_text<C: Cells + ?Sized>(src: &C, out: &mut Vec<u8>) -> Option<u32> {
    let cols = src.len();
    let mut last = None;
    for col in 0..cols {
        let (schar, width) = src.glyph(col);
        if width != 1 {
            return None;
        }
        if schar != 0 {
            last = Some(col);
        }
    }
    let text_end = last.map_or(0, |last| last + 1);
    for col in 0..text_end {
        let byte = single_byte(src.glyph(col).0)?;
        // A cut cluster has at least 28 bytes, so a row without a layout has none.
        debug_assert!(!src.cut(col));
        out.push(byte);
    }
    Some(text_end as u32)
}

/// `one_byte_text` for a row of the screen's cells. The second half of a wide character isn't a
/// one-byte character, so it gives `None`, and `encode_text` makes a layout. `one_byte_text` takes
/// it in the first cell as a cell without a character instead; then the row can be without a layout
/// only if it has no character, and its layout is empty, so both encode the row the same way.
fn one_byte_screen_text(cells: &[ScreenCell], out: &mut Vec<u8>) -> Option<u32> {
    let text_end = cells
        .iter()
        .rposition(|cell| cell.schar != 0)
        .map_or(0, |last| last + 1);
    let start = out.len();
    out.resize(start + text_end, 0);
    for (byte, cell) in out[start..].iter_mut().zip(&cells[..text_end]) {
        *byte = single_byte(cell.schar)?;
        debug_assert!(!cell.pen.cut());
    }
    Some(text_end as u32)
}

/// `schar` if `bytes`, its text of at most four bytes, gives it back.
#[inline]
fn single_or_inline(schar: Schar, bytes: &[u8]) -> Option<Schar> {
    let mut buf = [0u8; 4];
    buf[..bytes.len()].copy_from_slice(bytes);
    (u32::from_ne_bytes(buf) == schar).then_some(schar)
}

/// Puts the cells of `src` in `out` as they are, then their text, and returns the text's length.
fn encode_raw<C: Cells + ?Sized>(src: &C, out: &mut Vec<u8>) -> u32 {
    let cols = src.len();
    for col in 0..cols {
        let cell = src.cell(col);
        out.extend_from_slice(&cell.schar.to_le_bytes());
        out.push(cell.width as u8);
        out.extend_from_slice(&cell.attrs.flags.to_le_bytes());
        out.extend_from_slice(&cell.fg.bytes);
        out.extend_from_slice(&cell.bg.bytes);
        out.extend_from_slice(&cell.uri.to_le_bytes());
        out.extend_from_slice(&cell.ul);
    }
    let start = out.len();
    let mut line_end = start;
    let mut col = 0;
    let mut glyph = [0u8; MAX_SCHAR_SIZE];
    while col < cols {
        let (schar, width) = src.glyph(col);
        if schar == 0 {
            out.push(b' ');
        } else {
            let len = schar_get_adv(&mut glyph, schar);
            out.extend_from_slice(&glyph[..len]);
            line_end = out.len();
        }
        col += width.max(1) as usize;
    }
    out.truncate(line_end);
    (line_end - start) as u32
}

/// Puts the runs of the cells of `src` in `out` and returns how many there are.
fn encode_runs<C: Cells + ?Sized>(src: &C, out: &mut Vec<u8>) -> u32 {
    let mut runs = 0;
    let mut current = None;
    if let Some(cells) = src.screen_cells() {
        // Cells with the pen of the cell before them have its attributes.
        let mut col = 0;
        while let Some(cell) = cells.get(col) {
            let attrs = src.attrs(col);
            if current != Some(attrs) {
                attrs.write(col as u32, out);
                current = Some(attrs);
                runs += 1;
            }
            let pen = cell.pen;
            col += 1 + cells[col + 1..]
                .iter()
                .take_while(|next| next.pen == pen)
                .count();
        }
        return runs;
    }
    for col in 0..src.len() {
        if src.same_attrs_as_prev(col) {
            continue;
        }
        let attrs = src.attrs(col);
        if current != Some(attrs) {
            attrs.write(col as u32, out);
            current = Some(attrs);
            runs += 1;
        }
    }
    runs
}

/// The cells of a `HistoryRow`, from its first.
pub struct HistoryCells<'a> {
    row: &'a HistoryRow,
    col: u32,
    text_pos: usize,
    next_run: u32,
    next_run_start: u32,
    attrs: Option<Attrs>,
}

impl HistoryCells<'_> {
    fn raw_cell(&self) -> VTermScreenCell {
        let at = self.col as usize * RAW_CELL_SIZE;
        let b = &self.row.data[at..at + RAW_CELL_SIZE];
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut cell = VTermScreenCell {
            schar: u32_at(0),
            width: b[4] as i8,
            ..VTermScreenCell::default()
        };
        Attrs {
            flags: u32_at(5),
            fg: [b[9], b[10], b[11], b[12]],
            bg: [b[13], b[14], b[15], b[16]],
            uri: u32_at(17) as i32,
            ul: [b[21], b[22], b[23]],
        }
        .apply(&mut cell);
        cell
    }
}

impl Iterator for HistoryCells<'_> {
    type Item = VTermScreenCell;

    fn next(&mut self) -> Option<VTermScreenCell> {
        let row = self.row;
        if self.col >= row.cols {
            return None;
        }
        if row.layout_len == RAW {
            let cell = self.raw_cell();
            self.col += 1;
            return Some(cell);
        }
        while self.next_run_start <= self.col {
            let at = row.runs_start() + self.next_run as usize * RUN_SIZE;
            self.attrs = Some(Attrs::read(&row.data[at..at + RUN_SIZE]).1);
            self.next_run += 1;
            self.next_run_start = if self.next_run < row.runs {
                let at = at + RUN_SIZE;
                Attrs::read(&row.data[at..at + RUN_SIZE]).0
            } else {
                u32::MAX
            };
        }
        let mut cell = VTermScreenCell {
            width: 1,
            ..VTermScreenCell::default()
        };
        if let Some(attrs) = &self.attrs {
            attrs.apply(&mut cell);
        }
        let col = self.col as usize;
        let text = row.text();
        if row.layout_len == 0 {
            if let Some(&byte) = text.get(col) {
                cell.schar = u32::from_ne_bytes([byte, 0, 0, 0]);
            }
        } else {
            let layout = if col < row.layout_len as usize {
                row.data[col]
            } else {
                ERASED
            };
            match layout & !WIDE {
                ERASED => {
                    if self.text_pos < text.len() {
                        self.text_pos += 1;
                    }
                }
                NO_TEXT => {}
                bits => {
                    let end = self.text_pos + usize::from(bits & !CUT);
                    cell.schar = schar_from_bytes(&text[self.text_pos..end]);
                    self.text_pos = end;
                    if bits & CUT != 0 {
                        cell.attrs.flags |= CUT_BIT;
                    }
                }
            }
            if layout & WIDE != 0 {
                cell.width = 2;
            }
        }
        self.col += 1;
        Some(cell)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = (self.row.cols - self.col) as usize;
        (left, Some(left))
    }
}

/// History as `pop_line` takes rows back from it. Rows are numbered from the newest, 0.
pub trait SbHistory {
    fn rows(&self) -> usize;
    /// The number of cells of row `i`.
    fn cols(&self, i: usize) -> usize;
    fn info(&self, i: usize) -> VTermLineInfo;
    /// Adds the cells of row `i` to `cells`.
    fn append_cells(&self, i: usize, cells: &mut Vec<VTermScreenCell>);
    /// Whether the first cell of row `i` is a wide character.
    fn starts_wide(&self, i: usize) -> bool;
    /// Removes the newest `n` rows.
    fn remove_newest(&mut self, n: usize);
    /// Makes the newest row the row of `cells`, with line info `info`.
    fn replace_newest(&mut self, cells: &[VTermScreenCell], info: VTermLineInfo);
}

impl SbHistory for VecDeque<HistoryRow> {
    #[inline]
    fn rows(&self) -> usize {
        self.len()
    }
    #[inline]
    fn cols(&self, i: usize) -> usize {
        self[i].cols()
    }
    #[inline]
    fn info(&self, i: usize) -> VTermLineInfo {
        self[i].info()
    }
    fn append_cells(&self, i: usize, cells: &mut Vec<VTermScreenCell>) {
        cells.extend(self[i].cells());
    }
    fn starts_wide(&self, i: usize) -> bool {
        self[i].cells().next().is_some_and(|cell| cell.width == 2)
    }
    fn remove_newest(&mut self, n: usize) {
        self.drain(..n);
    }
    fn replace_newest(&mut self, cells: &[VTermScreenCell], info: VTermLineInfo) {
        self[0].encode_cells(cells, info);
    }
}

/// What `pop_line` took back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoppedLine {
    /// The rows of history that the cells came from.
    pub rows: usize,
    /// How many of them left history.
    pub removed: usize,
    /// Whether a row that starts a line left history: a row that doesn't continue another or
    /// count with the line above it (#981), or the oldest row.
    pub line_left: bool,
}

/// Takes the newest row of `history`, or with `whole` its newest line, back onto rows `cols` cells
/// wide, as `VTermSbPopLineFn` describes. Returns `None` when history is empty.
pub fn pop_line<H: SbHistory + ?Sized>(
    history: &mut H,
    cols: usize,
    whole: bool,
    cells: &mut Vec<VTermScreenCell>,
    rows: &mut Vec<SbLineRow>,
    keep: &mut dyn FnMut(&[VTermScreenCell]) -> usize,
) -> Option<PoppedLine> {
    let len = history.rows();
    if len == 0 {
        return None;
    }
    // The rows of the newest line, up to the one that starts it or the oldest. They come back one
    // at a time when each is as wide as the rows it returns to, which wrap it at the same places.
    let mut taken = 1;
    if whole {
        let mut line = 1;
        while line < len && history.info(line - 1).continuation() {
            line += 1;
        }
        if (0..line).any(|i| history.cols(i) != cols) {
            taken = line;
        }
    }
    cells.clear();
    rows.clear();
    for i in (0..taken).rev() {
        let start = cells.len();
        history.append_cells(i, cells);
        // A row's last cell, when it is the padding before a wide character that wrapped to the
        // next row, isn't part of the line (#592).
        if i > 0
            && cells.len() > start
            && history.info(i).spacer_head()
            && history.starts_wide(i - 1)
        {
            cells.pop();
        }
        rows.push(SbLineRow {
            start,
            info: history.info(i),
        });
    }
    let line_left = !(history.info(taken - 1).continuation()
        || history.info(taken - 1).broken_wrap())
        || taken == len;
    let kept = keep(cells).min(cells.len());
    if kept == 0 {
        history.remove_newest(taken);
        return Some(PoppedLine {
            rows: taken,
            removed: taken,
            line_left,
        });
    }
    // The rows that the kept cells start in stay, the last of them with only those cells.
    let stay = rows.partition_point(|row| row.start < kept);
    history.remove_newest(taken - stay);
    let last = rows[stay - 1];
    let mut info = last.info;
    info.set_spacer_head(false);
    history.replace_newest(&cells[last.start..kept], info);
    cells.drain(..kept);
    Some(PoppedLine {
        rows: taken,
        removed: taken - stay,
        line_left: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vterm::keyboard::VTermColor;
    use crate::vterm::screen::ScreenPen;

    /// The text that `fetch_row` in terminal.rs makes of `cells`.
    fn reference_text(cells: &[VTermScreenCell]) -> Vec<u8> {
        let mut text = Vec::new();
        let mut line_len = 0;
        let mut col = 0;
        let mut glyph = [0u8; MAX_SCHAR_SIZE];
        while col < cells.len() {
            let cell = cells[col];
            if cell.schar != 0 {
                let len = schar_get_adv(&mut glyph, cell.schar);
                text.extend_from_slice(&glyph[..len]);
                line_len = text.len();
            } else {
                text.push(b' ');
            }
            col += cell.width as usize;
        }
        text.truncate(line_len);
        text
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    const GLYPHS: &[&str] = &[
        "a",
        " ",
        "~",
        "é",
        "€",
        "😀",
        "日",
        "e\u{301}",
        "👩\u{200d}💻",
        "a\u{301}\u{302}\u{303}",
    ];

    fn random_pen(rng: &mut Rng, palette: &[ScreenPen]) -> ScreenPen {
        palette[rng.below(palette.len() as u64) as usize]
    }

    fn palette(rng: &mut Rng) -> Vec<ScreenPen> {
        (0..4)
            .map(|_| {
                let mut pen = ScreenPen::plain(
                    VTermColor {
                        bytes: (rng.next() as u32).to_ne_bytes(),
                    },
                    VTermColor {
                        bytes: (rng.next() as u32).to_ne_bytes(),
                    },
                );
                pen.flags = rng.next() as u32 & 0x00ff_ffff & !CUT_BIT;
                pen.uri = rng.below(3) as u16;
                if rng.below(2) == 0 {
                    pen.set_ul_color(Some(VTermColor {
                        bytes: (rng.next() as u32).to_ne_bytes(),
                    }));
                }
                pen
            })
            .collect()
    }

    /// A row of `cols` screen cells: characters from `glyphs`, erased cells, wide characters and
    /// their second halves, some of them orphaned, with pens from a small palette. Some cells with
    /// a character of more than four bytes are cut, as only a cell with a long one can be.
    fn random_row(rng: &mut Rng, cols: usize, glyphs: &[&str], ascii: bool) -> Vec<ScreenCell> {
        let palette = palette(rng);
        let fill = rng.below(cols as u64 + 1) as usize;
        let mut cells = Vec::with_capacity(cols);
        while cells.len() < cols {
            let mut pen = random_pen(rng, &palette);
            if cells.len() >= fill {
                cells.push(ScreenCell { schar: 0, pen });
                continue;
            }
            let kind = rng.below(if ascii { 1 } else { 10 });
            let schar = match kind {
                0..=6 => {
                    let glyph = glyphs[rng.below(glyphs.len() as u64) as usize];
                    if glyph.len() > 4 && rng.below(3) == 0 {
                        pen.set_cut(true);
                    }
                    schar_from_bytes(glyph.as_bytes())
                }
                7 => 0,
                _ => u32::MAX,
            };
            cells.push(ScreenCell { schar, pen });
            if kind == 0 && !ascii && rng.below(4) == 0 && cells.len() < cols {
                cells.push(ScreenCell {
                    schar: u32::MAX,
                    pen: random_pen(rng, &palette),
                });
            }
        }
        cells
    }

    fn check_row(cells: &[ScreenCell]) -> HistoryRow {
        let row = SbRow::new(cells);
        let view: Vec<VTermScreenCell> = (0..row.cols()).map(|col| row.cell(col)).collect();
        let mut info = VTermLineInfo::default();
        info.set_continuation(true);
        let mut from_row = HistoryRow::default();
        from_row.encode_row(row, info);
        let mut from_cells = HistoryRow::default();
        from_cells.encode_cells(&view, info);
        assert_eq!(from_row.data, from_cells.data);
        assert_eq!(from_row.text(), &reference_text(&view)[..]);
        let decoded: Vec<VTermScreenCell> = from_row.cells().collect();
        assert!(decoded == view);
        assert_eq!(from_row.cols(), cells.len());
        assert!(from_row.info().continuation());
        from_row
    }

    #[test]
    fn rows_come_back_as_they_went_in() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut kinds = [0usize; 3];
        // History reuses an evicted row's allocation, so encode every row
        // into one long-lived row as well.
        let mut reused = HistoryRow::default();
        for i in 0..4000 {
            let cols = 1 + rng.below(40) as usize;
            let ascii = i % 3 == 0;
            let cells = random_row(
                &mut rng,
                cols,
                if ascii { &GLYPHS[..3] } else { GLYPHS },
                ascii,
            );
            let row = check_row(&cells);
            reused.encode_row(SbRow::new(&cells), row.info());
            assert_eq!(reused.data, row.data);
            assert_eq!((reused.cols(), reused.text()), (row.cols(), row.text()));
            kinds[match row.layout_len {
                0 => 0,
                RAW => 2,
                _ => 1,
            }] += 1;
        }
        assert!(kinds[0] > 0 && kinds[1] > 0, "{kinds:?}");
    }

    #[test]
    fn plain_row_keeps_text_and_a_run() {
        let pen = ScreenPen::default();
        let mut cells: Vec<ScreenCell> = b"ls -l"
            .iter()
            .map(|&b| ScreenCell {
                schar: schar_from_bytes(&[b]),
                pen,
            })
            .collect();
        cells.resize(80, ScreenCell { schar: 0, pen });
        let row = check_row(&cells);
        assert_eq!(row.text(), b"ls -l");
        assert_eq!((row.layout_len, row.runs), (0, 1));
        assert_eq!(row.data.len(), 5 + RUN_SIZE);
    }

    #[test]
    fn cut_cells_share_their_neighbors_run() {
        // The layout keeps a cut cluster's flag, so the cut cell doesn't start a run (#829).
        let pen = ScreenPen::default();
        let mut cut = pen;
        cut.set_cut(true);
        let long = schar_from_bytes(format!("a{}", "\u{333}".repeat(14)).as_bytes());
        let cells = [
            ScreenCell {
                schar: schar_from_bytes(b"x"),
                pen,
            },
            ScreenCell {
                schar: long,
                pen: cut,
            },
            ScreenCell { schar: long, pen },
            ScreenCell {
                schar: schar_from_bytes(b"y"),
                pen,
            },
        ];
        let row = check_row(&cells);
        assert_eq!(row.runs, 1);
        let cuts: Vec<bool> = row.cells().map(|cell| cell.attrs.cut()).collect();
        assert_eq!(cuts, [false, true, false, false]);
    }

    #[test]
    fn erased_cells_before_text_differ_from_spaces() {
        let pen = ScreenPen::default();
        let at = |s: &[u8]| -> Vec<ScreenCell> {
            s.iter()
                .map(|&b| ScreenCell {
                    schar: if b == b'_' { 0 } else { schar_from_bytes(&[b]) },
                    pen,
                })
                .collect()
        };
        let erased = check_row(&at(b"a_b"));
        let space = check_row(&at(b"a b"));
        assert_eq!(erased.text(), space.text());
        assert_eq!(erased.cells().nth(1).unwrap().schar, 0);
        assert_eq!(space.cells().nth(1).unwrap().schar, schar_from_bytes(b" "));
    }

    #[test]
    fn fill_keeps_width_and_info() {
        let pen = ScreenPen::default();
        let cells = vec![
            ScreenCell {
                schar: schar_from_bytes("日".as_bytes()),
                pen,
            },
            ScreenCell {
                schar: u32::MAX,
                pen,
            },
            ScreenCell { schar: 0, pen },
        ];
        let mut row = check_row(&cells);
        let mut blank = VTermScreenCell {
            width: 1,
            ..VTermScreenCell::default()
        };
        blank.bg.bytes = [1, 2, 3, 4];
        row.fill(&blank);
        assert_eq!(row.cols(), 3);
        assert!(row.info().continuation());
        assert!(row.cells().all(|cell| cell == blank));
        assert_eq!(row.text(), b"");
    }

    #[test]
    fn unusual_cells_are_kept_as_they_are() {
        let mut cell = VTermScreenCell {
            schar: schar_from_bytes(b"x"),
            width: 3,
            ..VTermScreenCell::default()
        };
        cell.attrs.flags = 7;
        let cells = [cell, VTermScreenCell::default()];
        let mut row = HistoryRow::default();
        row.encode_cells(&cells, VTermLineInfo::default());
        assert_eq!(row.layout_len, RAW);
        assert!(row.cells().eq(cells.iter().copied()));
        assert_eq!(row.text(), b"x");
    }

    /// The cells that history keeps of a row of `text`: `_` is an erased cell, `字` a wide
    /// character and `|` the padding before it.
    fn sb_cells(text: &str) -> Vec<VTermScreenCell> {
        let mut screen = Vec::new();
        for ch in text.chars() {
            let schar = match ch {
                '_' | '|' => 0,
                ch => schar_from_bytes(ch.encode_utf8(&mut [0; 4]).as_bytes()),
            };
            screen.push(ScreenCell {
                schar,
                ..ScreenCell::default()
            });
            if ch == '字' {
                screen.push(ScreenCell {
                    schar: u32::MAX,
                    ..ScreenCell::default()
                });
            }
        }
        let row = SbRow::new(&screen);
        (0..screen.len()).map(|col| row.cell(col)).collect()
    }

    fn line_info(continuation: bool, spacer_head: bool) -> VTermLineInfo {
        let mut info = VTermLineInfo::default();
        info.set_continuation(continuation);
        info.set_spacer_head(spacer_head);
        info
    }

    /// History of `rows`, given the oldest first with their line info.
    fn history_of(rows: &[(&str, VTermLineInfo)]) -> VecDeque<HistoryRow> {
        let mut history = VecDeque::new();
        for &(text, info) in rows {
            let mut row = HistoryRow::default();
            row.encode_cells(&sb_cells(text), info);
            history.push_front(row);
        }
        history
    }

    /// The text of each row of `history`, the oldest first, with its line info's continuation and
    /// padding flags.
    fn rows_of(history: &VecDeque<HistoryRow>) -> Vec<(String, bool, bool)> {
        history
            .iter()
            .rev()
            .map(|row| {
                let info = row.info();
                (
                    String::from_utf8(row.text().to_vec()).unwrap(),
                    info.continuation(),
                    info.spacer_head(),
                )
            })
            .collect()
    }

    fn pop(
        history: &mut VecDeque<HistoryRow>,
        cols: usize,
        whole: bool,
        kept: usize,
    ) -> (Option<PoppedLine>, Vec<VTermScreenCell>, Vec<usize>) {
        let mut cells = Vec::new();
        let mut rows = Vec::new();
        let popped = pop_line(
            history,
            cols,
            whole,
            &mut cells,
            &mut rows,
            &mut |_: &[VTermScreenCell]| kept,
        );
        (popped, cells, rows.iter().map(|row| row.start).collect())
    }

    #[test]
    fn pop_line_takes_back_a_line_of_another_width_whole() {
        // The rows of a line that went into history 4 columns wide come back to 6 columns as one
        // line: all their cells, oldest row first (#980).
        let rows = [
            ("o1__", line_info(false, false)),
            ("abcd", line_info(false, false)),
            ("efgh", line_info(true, false)),
            ("ij__", line_info(true, false)),
        ];
        let mut history = history_of(&rows);
        let (popped, cells, starts) = pop(&mut history, 6, true, 0);
        assert_eq!(
            popped,
            Some(PoppedLine {
                rows: 3,
                removed: 3,
                line_left: true,
            })
        );
        assert!(cells == sb_cells("abcdefghij__"));
        assert_eq!(starts, [0, 4, 8]);
        assert_eq!(rows_of(&history), [("o1".into(), false, false)]);

        // Rows as wide as the screen come back one at a time, as the screen keeps them, and so do
        // rows of another width without `whole`.
        for (cols, whole) in [(4, true), (6, false)] {
            let mut history = history_of(&rows);
            let (popped, cells, starts) = pop(&mut history, cols, whole, 0);
            assert_eq!(
                popped,
                Some(PoppedLine {
                    rows: 1,
                    removed: 1,
                    line_left: false,
                })
            );
            assert!(cells == sb_cells("ij__"));
            assert_eq!(starts, [0]);
            assert_eq!(history.len(), 3);
        }

        // A line that continues past the oldest row of history ends there.
        let mut history = history_of(&rows[2..]);
        let (popped, cells, _) = pop(&mut history, 6, true, 0);
        assert_eq!(popped.map(|popped| popped.line_left), Some(true));
        assert!(cells == sb_cells("efghij__"));
        assert!(history.is_empty());
        assert_eq!(pop(&mut history, 6, true, 0).0, None);
    }

    #[test]
    fn pop_line_takes_back_a_broken_wrap_without_a_line() {
        // Rows that a cleared prompt made lines of their own come back one at a time, of any
        // width, and history loses a line only with the row that starts their printed line
        // (#981).
        let mut broken = VTermLineInfo::default();
        broken.set_broken_wrap(true);
        let mut history = history_of(&[
            ("o1__", line_info(false, false)),
            ("    ", line_info(false, false)),
            ("    ", broken),
            ("    ", broken),
        ]);
        for line_left in [false, false, true] {
            let (popped, _, _) = pop(&mut history, 6, true, 0);
            assert_eq!(
                popped,
                Some(PoppedLine {
                    rows: 1,
                    removed: 1,
                    line_left,
                })
            );
        }
        assert_eq!(rows_of(&history), [("o1".into(), false, false)]);
    }

    #[test]
    fn pop_line_keeps_the_first_cells_in_their_rows() {
        // The cells that stay in history stay in the rows they were in; the last of them loses
        // the cells that came back.
        let mut history = history_of(&[
            ("o1__", line_info(false, false)),
            ("abcd", line_info(false, false)),
            ("efgh", line_info(true, false)),
            ("ij__", line_info(true, false)),
        ]);
        let (popped, cells, starts) = pop(&mut history, 6, true, 6);
        assert_eq!(
            popped,
            Some(PoppedLine {
                rows: 3,
                removed: 1,
                line_left: false,
            })
        );
        assert!(cells == sb_cells("ghij__"));
        assert_eq!(starts, [0, 4, 8]);
        assert_eq!(
            rows_of(&history),
            [
                ("o1".into(), false, false),
                ("abcd".into(), false, false),
                ("ef".into(), true, false),
            ]
        );
    }

    #[test]
    fn pop_line_drops_the_padding_before_a_wide_character() {
        // A row that ends in the padding before a wide character that wrapped to the next row
        // joins it without the padding, and keeps no padding when it stays in history (#592).
        let rows = [
            ("xxx|", line_info(false, true)),
            ("字ab", line_info(true, false)),
        ];
        let mut history = history_of(&rows);
        let (popped, cells, starts) = pop(&mut history, 10, true, 0);
        assert_eq!(popped.map(|popped| popped.rows), Some(2));
        assert!(cells == sb_cells("xxx字ab"));
        assert_eq!(starts, [0, 3]);

        let mut history = history_of(&rows);
        let (_, cells, _) = pop(&mut history, 10, true, 3);
        assert!(cells == sb_cells("字ab"));
        assert_eq!(rows_of(&history), [("xxx".into(), false, false)]);
        assert_eq!(history[0].cols(), 3);

        // Padding before a character that is no longer wide is an ordinary blank (#975).
        let mut history = history_of(&[
            ("xxx|", line_info(false, true)),
            ("yab_", line_info(true, false)),
        ]);
        let (_, cells, _) = pop(&mut history, 10, true, 0);
        assert!(cells == sb_cells("xxx_yab_"));
    }
}
