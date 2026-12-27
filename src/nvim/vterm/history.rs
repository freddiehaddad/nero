//! The rows of a terminal's history, kept compactly: a row's text as the buffer shows it, and its
//! cells' attributes as runs, instead of a 24-byte cell for each column (#523).

use std::cell::RefCell;

use super::screen::{ScreenCell, VTermLineInfo, VTermScreenCell, VTermScreenCellAttrs, fill_cell};
use crate::api::ui::MAX_SCHAR_SIZE;
use crate::grid::{Schar, schar_from_bytes, schar_get_adv, schar_high};

/// A layout byte's length bits for a cell without a character that the row's text shows as a
/// space before its last character.
const ERASED: u8 = 0x7f;
/// A layout byte's length bits for the cell after a wide cell, which the text skips.
const NO_TEXT: u8 = 0x7e;
/// A layout byte's bit for a cell two columns wide.
const WIDE: u8 = 0x80;
/// `HistoryRow::layout_len` for a row whose cells are kept as they are.
const RAW: u32 = u32::MAX;
/// The bytes of a run: its first column, then the attributes of `Attrs`.
const RUN_SIZE: usize = 23;
/// The bytes of a cell of a row kept as it is.
const RAW_CELL_SIZE: usize = 24;

/// A row of the screen that goes into history: its cells as the screen keeps them, which history
/// reads as `vterm_screen_get_cell` gives them.
#[derive(Clone, Copy)]
pub struct SbRow<'a> {
    cells: &'a [ScreenCell],
    global_reverse: u32,
}

impl<'a> SbRow<'a> {
    #[inline]
    pub fn new(cells: &'a [ScreenCell], global_reverse: u32) -> Self {
        Self {
            cells,
            global_reverse,
        }
    }

    #[cfg(test)]
    #[inline]
    pub fn cols(&self) -> usize {
        self.cells.len()
    }

    /// Cell `col`, as `vterm_screen_get_cell` gives it.
    #[inline]
    pub fn cell(&self, col: usize) -> VTermScreenCell {
        let mut cell = VTermScreenCell::default();
        fill_cell(
            &mut cell,
            &self.cells[col],
            self.wide(col),
            self.global_reverse,
        );
        cell
    }

    #[inline]
    fn wide(&self, col: usize) -> bool {
        self.cells
            .get(col + 1)
            .is_some_and(|next| next.schar == u32::MAX)
    }
}

/// The attributes of a cell that its runs keep.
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
            flags: cell.attrs.flags,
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
    /// Whether cell `col` certainly has the attributes of the cell before it.
    #[inline]
    fn same_attrs_as_prev(&self, _col: usize) -> bool {
        false
    }
    #[inline]
    fn attrs(&self, col: usize) -> Attrs {
        Attrs::of(&self.cell(col))
    }
}

impl Cells for SbRow<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.cells.len()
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
    fn same_attrs_as_prev(&self, col: usize) -> bool {
        col > 0 && self.cells[col].pen == self.cells[col - 1].pen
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
/// cell's character in the text, `ERASED`, or `NO_TEXT`; its `WIDE` bit says the cell is two
/// columns wide. A row whose cells up to its last character each hold a one-byte character and are
/// one column wide, as most rows' are, has no layout: its text is a byte for each of those cells.
/// A row that this can't describe keeps its cells as they are, in place of the layout.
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

    /// Replaces the contents of `cells` with the row's cells.
    pub fn decode_into(&self, cells: &mut Vec<VTermScreenCell>) {
        cells.clear();
        cells.reserve(self.cols());
        cells.extend(self.cells());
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
    let mut last = None;
    let mut simple = true;
    for col in 0..cols {
        let (schar, width) = src.glyph(col);
        if width != 1 {
            simple = false;
            break;
        }
        if schar != 0 {
            last = Some(col);
        }
    }
    let text_end = last.map_or(0, |last| last + 1);
    if simple {
        for col in 0..text_end {
            match single_byte(src.glyph(col).0) {
                Some(byte) => out.push(byte),
                None => {
                    simple = false;
                    break;
                }
            }
        }
        if simple {
            return Some((0, text_end as u32));
        }
        out.clear();
    }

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
            if len == 0 || len >= usize::from(NO_TEXT) {
                return None;
            }
            // The layout gives back the character from its text, so the text must name it.
            if len <= 4 && single_or_inline(schar, &glyph[..len]).is_none() {
                return None;
            }
            out.extend_from_slice(&glyph[..len]);
            line_end = out.len();
            len as u8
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
                len => {
                    let end = self.text_pos + usize::from(len);
                    cell.schar = schar_from_bytes(&text[self.text_pos..end]);
                    self.text_pos = end;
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
                pen.flags = rng.next() as u32 & 0x00ff_ffff;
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
    /// their second halves, some of them orphaned, with pens from a small palette.
    fn random_row(rng: &mut Rng, cols: usize, glyphs: &[&str], ascii: bool) -> Vec<ScreenCell> {
        let palette = palette(rng);
        let fill = rng.below(cols as u64 + 1) as usize;
        let mut cells = Vec::with_capacity(cols);
        while cells.len() < cols {
            let pen = random_pen(rng, &palette);
            if cells.len() >= fill {
                cells.push(ScreenCell { schar: 0, pen });
                continue;
            }
            let kind = rng.below(if ascii { 1 } else { 10 });
            let schar = match kind {
                0..=6 => {
                    schar_from_bytes(glyphs[rng.below(glyphs.len() as u64) as usize].as_bytes())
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

    fn check_row(cells: &[ScreenCell], global_reverse: u32) -> HistoryRow {
        let row = SbRow::new(cells, global_reverse);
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
            let row = check_row(&cells, (i % 2) as u32);
            reused.encode_row(SbRow::new(&cells, (i % 2) as u32), row.info());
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
        let row = check_row(&cells, 0);
        assert_eq!(row.text(), b"ls -l");
        assert_eq!((row.layout_len, row.runs), (0, 1));
        assert_eq!(row.data.len(), 5 + RUN_SIZE);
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
        let erased = check_row(&at(b"a_b"), 0);
        let space = check_row(&at(b"a b"), 0);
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
        let mut row = check_row(&cells, 0);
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
}
