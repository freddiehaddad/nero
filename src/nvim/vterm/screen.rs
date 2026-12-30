//! VTerm screen buffer and damage management (`src/nvim/vterm/screen.c`).
#![forbid(unsafe_code)]

use crate::terminal::TermId;
use crate::vterm::history::SbRow;
use crate::vterm::keyboard::{BUFIDX_ALTSCREEN, BUFIDX_PRIMARY, VTermColor, VTermPen};
use crate::vterm::mouse::{VTerm, VTermOutput, VTermPos};
use crate::vterm::pen::{
    VTERM_ATTR_BACKGROUND, VTERM_ATTR_BASELINE, VTERM_ATTR_BLINK, VTERM_ATTR_BOLD,
    VTERM_ATTR_CONCEAL, VTERM_ATTR_DIM, VTERM_ATTR_FONT, VTERM_ATTR_FOREGROUND, VTERM_ATTR_ITALIC,
    VTERM_ATTR_OVERLINE, VTERM_ATTR_REVERSE, VTERM_ATTR_SMALL, VTERM_ATTR_STRIKE,
    VTERM_ATTR_UNDERLINE, VTERM_ATTR_UNDERLINE_COLOR, VTERM_ATTR_URI, VTermAttr, VTermProp,
    VTermRect, VTermStateCallbacks, VTermValue,
};
use crate::vterm::state::{
    VTermStateFallbacks, vterm_obtain_state, vterm_state_reset, vterm_state_set_callbacks,
    vterm_state_set_unrecognised_fallbacks,
};
use crate::vterm::vterm::{vterm_get_size, vterm_scroll_rect};

use crate::grid::{Schar, schar_from_ascii};
pub type VTermDamageSize = i32;

pub(crate) const VTERM_DAMAGE_CELL: VTermDamageSize = 0;
pub(crate) const VTERM_DAMAGE_ROW: VTermDamageSize = 1;
pub(crate) const VTERM_DAMAGE_SCREEN: VTermDamageSize = 2;
pub(crate) const VTERM_DAMAGE_SCROLL: VTermDamageSize = 3;

pub(crate) const VTERM_PROP_ALTSCREEN: VTermProp = 3;
pub(crate) const VTERM_PROP_REVERSE: VTermProp = 6;

/// A cell's attributes, in the bits of `ScreenPen::flags`, so `vterm_screen_get_cell` copies
/// them in one step. Bit 17, the pen's protection, is always clear.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct VTermScreenCellAttrs {
    pub flags: u32,
}

/// The bits of `ScreenPen::flags` that a `VTermScreenCellAttrs` keeps: all but the protection and
/// the first byte of the underline color's value.
const PEN_CELL_ATTRS: u32 = 0x00ff_ffff & !(0x01 << 17);

impl VTermScreenCellAttrs {
    #[inline]
    pub const fn bold(&self) -> u32 {
        self.flags & 0x01
    }
    #[inline]
    pub const fn underline(&self) -> u32 {
        // The style's third bit (dotted and dashed, #615) is bit 21, as in the pen.
        ((self.flags >> 1) & 0x03) | ((self.flags >> 19) & 0x04)
    }
    #[inline]
    pub const fn italic(&self) -> u32 {
        (self.flags >> 3) & 0x01
    }
    #[inline]
    pub const fn blink(&self) -> u32 {
        (self.flags >> 4) & 0x01
    }
    #[inline]
    pub const fn reverse(&self) -> u32 {
        (self.flags >> 5) & 0x01
    }
    #[inline]
    pub const fn conceal(&self) -> u32 {
        (self.flags >> 6) & 0x01
    }
    #[inline]
    pub const fn strike(&self) -> u32 {
        (self.flags >> 7) & 0x01
    }
    #[inline]
    pub const fn font(&self) -> u32 {
        (self.flags >> 8) & 0x0f
    }
    #[inline]
    pub const fn small(&self) -> u32 {
        (self.flags >> 12) & 0x01
    }
    #[inline]
    pub const fn baseline(&self) -> u32 {
        (self.flags >> 13) & 0x03
    }
    #[inline]
    pub const fn dim(&self) -> u32 {
        (self.flags >> 15) & 0x01
    }
    #[inline]
    pub const fn overline(&self) -> u32 {
        (self.flags >> 16) & 0x01
    }
    /// DECDWL of the cell's row.
    #[cfg(test)]
    pub const fn dwl(&self) -> u32 {
        ((self.flags >> LINE_SIZE_SHIFT) & 0x03 != 0) as u32
    }
    /// DECDHL of the cell's row.
    #[cfg(test)]
    pub const fn dhl(&self) -> u32 {
        ((self.flags >> LINE_SIZE_SHIFT) & 0x03).saturating_sub(1)
    }
    /// Whether characters of the cell's cluster were dropped because they didn't fit (#829).
    #[inline]
    pub const fn cut(&self) -> bool {
        self.flags & CUT_BIT != 0
    }
}

const UL_KIND_NONE: u32 = 0;
const UL_KIND_RGB: u32 = 1;
const UL_KIND_INDEXED: u32 = 2;
/// The first of the two bits of `ScreenPen::flags` and `VTermScreenCellAttrs` that keep the kind
/// (`UL_KIND_*`) of the underline color.
const UL_KIND_SHIFT: u32 = 22;

/// The first of the four bits of `ScreenPen::flags` and `VTermScreenCellAttrs` that a glyph's
/// `VTermGlyphInfo::flags` give its cell, in the same order: protection, the two bits of the row's
/// size and `CUT_BIT`. A write copies them at once.
const GLYPH_FLAGS_SHIFT: u32 = 17;
/// The first of the two bits of `ScreenPen::flags` and `VTermScreenCellAttrs` that keep the size
/// of the cell's row, as `VTermLineInfo::line_size()` gives it.
const LINE_SIZE_SHIFT: u32 = GLYPH_FLAGS_SHIFT + 1;
/// The bit of `ScreenPen::flags` and `VTermScreenCellAttrs` that says that characters of the
/// cell's cluster were dropped because they didn't fit in its text. A cell that the program
/// returns to then takes no more characters, so it keeps the start of its cluster; one that wasn't
/// cut takes a character that fits (#829). Only a cell with at least 28 bytes of text can be cut.
/// History keeps the bit in the cell's layout byte, apart from the runs of attributes, so that a
/// cut cell doesn't start a run.
pub(super) const CUT_BIT: u32 = 1 << (GLYPH_FLAGS_SHIFT + 3);

/// The underline color whose kind is in `flags` and whose value is `ul`: red, green and blue, or
/// the index first.
#[inline]
const fn ul_color_from(flags: u32, ul: [u8; 3]) -> Option<VTermColor> {
    let mut color = VTermColor { bytes: [0; 4] };
    match (flags >> UL_KIND_SHIFT) & 0x03 {
        UL_KIND_RGB => color.set_rgb(ul[0], ul[1], ul[2]),
        UL_KIND_INDEXED => color.set_indexed(ul[0]),
        _ => return None,
    }
    Some(color)
}

/// Stores `color` in `flags` and `ul`, as `ul_color_from` reads it.
#[inline]
const fn store_ul_color(flags: &mut u32, ul: &mut [u8; 3], color: Option<VTermColor>) {
    let kind = match color {
        Some(color) if color.is_indexed() => {
            *ul = [color.idx(), 0, 0];
            UL_KIND_INDEXED
        }
        Some(color) => {
            *ul = [color.red(), color.green(), color.blue()];
            UL_KIND_RGB
        }
        None => {
            *ul = [0; 3];
            UL_KIND_NONE
        }
    };
    *flags = (*flags & !(0x03 << UL_KIND_SHIFT)) | (kind << UL_KIND_SHIFT);
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct VTermScreenCell {
    pub schar: Schar,
    pub width: i8,
    pub attrs: VTermScreenCellAttrs,
    pub fg: VTermColor,
    pub bg: VTermColor,
    pub uri: i32,
    /// The underline color's value, read through `ul_color()`. Its kind is in `attrs`, so the
    /// color fits in the padding after the other fields (#614).
    pub(super) ul: [u8; 3],
}

// A cell is read for each column of each line that is drawn or comes back from history, so an
// underline color must not make the cell larger.
const _: () = assert!(std::mem::size_of::<VTermScreenCell>() == 24);

impl VTermScreenCell {
    /// The underline color that SGR 58 set, or `None` for the text's color (#614).
    #[inline]
    pub const fn ul_color(&self) -> Option<VTermColor> {
        ul_color_from(self.attrs.flags, self.ul)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ScreenPen {
    pub fg: VTermColor,
    pub bg: VTermColor,
    /// The highlight attribute of the cell's OSC 8 hyperlink, or 0.
    pub uri: u16,
    /// The second and third bytes of the underline color's value (SGR 58). The first is in bits
    /// 24 to 31 of `flags`, and its kind in bits 22 and 23, so a screen cell stays 20 bytes.
    ul_rest: [u8; 2],
    pub flags: u32,
}

// Highlight attribute ids are below `MAX_TYPENR`, so a hyperlink's fits in `ScreenPen::uri`.
const _: () = assert!(crate::highlight::MAX_TYPENR <= 1 << 16);

impl ScreenPen {
    /// A pen with the colors `fg` and `bg` and no attributes.
    #[inline]
    pub fn plain(fg: VTermColor, bg: VTermColor) -> Self {
        Self {
            fg,
            bg,
            ..Self::default()
        }
    }
    /// The underline color's value, as `VTermScreenCell` keeps it.
    #[inline]
    const fn ul_value(&self) -> [u8; 3] {
        [(self.flags >> 24) as u8, self.ul_rest[0], self.ul_rest[1]]
    }
    /// The underline color that SGR 58 set, or `None` for the text's color (#614).
    #[cfg(test)]
    #[inline]
    pub const fn ul_color(&self) -> Option<VTermColor> {
        ul_color_from(self.flags, self.ul_value())
    }
    #[inline]
    pub const fn set_ul_color(&mut self, color: Option<VTermColor>) {
        let mut ul = [0; 3];
        store_ul_color(&mut self.flags, &mut ul, color);
        self.flags = (self.flags & 0x00ff_ffff) | ((ul[0] as u32) << 24);
        self.ul_rest = [ul[1], ul[2]];
    }
    #[cfg(test)]
    #[inline]
    pub const fn bold(&self) -> u32 {
        self.flags & 0x01
    }
    #[inline]
    pub const fn set_bold(&mut self, val: u32) {
        self.flags = (self.flags & !0x01) | (val & 0x01);
    }
    #[cfg(test)]
    #[inline]
    pub const fn underline(&self) -> u32 {
        // The style's third bit (dotted and dashed, #615) is bit 21, after the other fields.
        ((self.flags >> 1) & 0x03) | ((self.flags >> 19) & 0x04)
    }
    #[inline]
    pub const fn set_underline(&mut self, val: u32) {
        self.flags = (self.flags & !((0x03 << 1) | (0x01 << 21)))
            | ((val & 0x03) << 1)
            | ((val & 0x04) << 19);
    }
    #[cfg(test)]
    #[inline]
    pub const fn italic(&self) -> u32 {
        (self.flags >> 3) & 0x01
    }
    #[inline]
    pub const fn set_italic(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 3)) | ((val & 0x01) << 3);
    }
    #[cfg(test)]
    #[inline]
    pub const fn blink(&self) -> u32 {
        (self.flags >> 4) & 0x01
    }
    #[inline]
    pub const fn set_blink(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 4)) | ((val & 0x01) << 4);
    }
    #[cfg(test)]
    #[inline]
    pub const fn reverse(&self) -> u32 {
        (self.flags >> 5) & 0x01
    }
    #[inline]
    pub const fn set_reverse(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 5)) | ((val & 0x01) << 5);
    }
    #[cfg(test)]
    #[inline]
    pub const fn conceal(&self) -> u32 {
        (self.flags >> 6) & 0x01
    }
    #[inline]
    pub const fn set_conceal(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 6)) | ((val & 0x01) << 6);
    }
    #[cfg(test)]
    #[inline]
    pub const fn strike(&self) -> u32 {
        (self.flags >> 7) & 0x01
    }
    #[inline]
    pub const fn set_strike(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 7)) | ((val & 0x01) << 7);
    }
    #[cfg(test)]
    #[inline]
    pub const fn font(&self) -> u32 {
        (self.flags >> 8) & 0x0f
    }
    #[inline]
    pub const fn set_font(&mut self, val: u32) {
        self.flags = (self.flags & !(0x0f << 8)) | ((val & 0x0f) << 8);
    }
    #[cfg(test)]
    #[inline]
    pub const fn small(&self) -> u32 {
        (self.flags >> 12) & 0x01
    }
    #[inline]
    pub const fn set_small(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 12)) | ((val & 0x01) << 12);
    }
    #[cfg(test)]
    #[inline]
    pub const fn baseline(&self) -> u32 {
        (self.flags >> 13) & 0x03
    }
    #[inline]
    pub const fn set_baseline(&mut self, val: u32) {
        self.flags = (self.flags & !(0x03 << 13)) | ((val & 0x03) << 13);
    }
    #[cfg(test)]
    #[inline]
    pub const fn dim(&self) -> u32 {
        (self.flags >> 15) & 0x01
    }
    #[inline]
    pub const fn set_dim(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 15)) | ((val & 0x01) << 15);
    }
    #[cfg(test)]
    #[inline]
    pub const fn overline(&self) -> u32 {
        (self.flags >> 16) & 0x01
    }
    #[inline]
    pub const fn set_overline(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 16)) | ((val & 0x01) << 16);
    }
    #[inline]
    pub const fn protected_cell(&self) -> u32 {
        (self.flags >> 17) & 0x01
    }
    /// Sets the size of the cell's row, as `VTermLineInfo::line_size()` gives it.
    #[inline]
    pub const fn set_line_size(&mut self, size: u32) {
        self.flags = (self.flags & !(0x03 << LINE_SIZE_SHIFT)) | ((size & 0x03) << LINE_SIZE_SHIFT);
    }
    /// Sets the cell's protection, the size of its row and whether its cluster was cut, from the
    /// `VTermGlyphInfo::flags` of the glyph written to it.
    #[inline]
    pub const fn set_glyph_flags(&mut self, flags: u32) {
        self.flags =
            (self.flags & !(0x0f << GLYPH_FLAGS_SHIFT)) | ((flags & 0x0f) << GLYPH_FLAGS_SHIFT);
    }
    /// Whether characters of the cell's cluster were dropped because they didn't fit in its text.
    #[inline]
    pub const fn cut(&self) -> bool {
        self.flags & CUT_BIT != 0
    }
    #[inline]
    pub const fn set_cut(&mut self, cut: bool) {
        self.flags = (self.flags & !CUT_BIT) | if cut { CUT_BIT } else { 0 };
    }
}

#[derive(Clone, Copy, Default)]
pub struct ScreenCell {
    pub schar: Schar,
    pub pen: ScreenPen,
}

// Scrolls between margins and resizes copy the cells, so the underline color must not make them
// larger.
const _: () = assert!(std::mem::size_of::<ScreenCell>() == 20);

/// A screen's cells, `cols` to a row. Each row is a slot of `cols` cells, and `slots[row]` says
/// which, so a scroll that moves whole rows reorders the slots instead of copying the rows' cells,
/// as libghostty-vt's `insertLines` and `deleteLines` swap rows that refer to their cells (#882). A
/// buffer that the screen doesn't use, the alternate screen's until it is enabled, is empty.
#[derive(Default)]
pub struct ScreenBuffer {
    cells: Vec<ScreenCell>,
    slots: Vec<u32>,
    cols: usize,
}

impl ScreenBuffer {
    /// A buffer of `rows` rows of `cols` cells, from `cells` in the order of their rows.
    fn new(cells: Vec<ScreenCell>, rows: usize, cols: usize) -> Self {
        debug_assert_eq!(cells.len(), rows * cols);
        Self {
            cells,
            slots: (0..rows as u32).collect(),
            cols,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The index in `cells` of the first cell of `row`, or none outside the buffer.
    #[inline]
    fn row_start(&self, row: usize) -> Option<usize> {
        self.slots.get(row).map(|&slot| slot as usize * self.cols)
    }

    /// The cells of `row`, or none outside the buffer.
    #[inline]
    pub fn row(&self, row: usize) -> Option<&[ScreenCell]> {
        let start = self.row_start(row)?;
        self.cells.get(start..start + self.cols)
    }

    /// The cells of `row` to change, or none outside the buffer.
    #[inline]
    fn row_mut(&mut self, row: usize) -> Option<&mut [ScreenCell]> {
        let start = self.row_start(row)?;
        self.cells.get_mut(start..start + self.cols)
    }

    /// The rows' cells, from the top row down.
    #[cfg(test)]
    pub fn rows(&self) -> impl Iterator<Item = &[ScreenCell]> {
        (0..self.slots.len()).filter_map(|row| self.row(row))
    }

    /// Moves rows `start..end` up by `by` rows, or down when `by` is negative. The rows that leave
    /// the range at one end come back at the other, with their cells, for the scroll to erase.
    fn rotate_rows(&mut self, start: usize, end: usize, by: i32) {
        let Some(rows) = self.slots.get_mut(start..end) else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        let n = by.unsigned_abs() as usize % rows.len();
        if by > 0 {
            rows.rotate_left(n);
        } else {
            rows.rotate_right(n);
        }
    }

    /// Puts the rows' cells in the order of the rows, so that row `row` starts at `row * cols`.
    fn put_rows_in_order(&mut self) {
        if self
            .slots
            .iter()
            .enumerate()
            .all(|(row, &slot)| slot as usize == row)
        {
            return;
        }
        let mut cells = Vec::with_capacity(self.cells.len());
        for &slot in &self.slots {
            let start = slot as usize * self.cols;
            cells.extend_from_slice(&self.cells[start..start + self.cols]);
        }
        let rows = self.slots.len();
        *self = Self::new(cells, rows, self.cols);
    }
}

#[derive(Clone, Copy, Default)]
pub struct VTermGlyphInfo {
    pub schar: Schar,
    pub width: i32,
    /// Bit 0 protection, bits 1 and 2 the size of the row (`VTermLineInfo::line_size()`), and
    /// bit 3 whether characters of the glyph's cluster were dropped because they didn't fit
    /// (#829): the order of the cell's bits from `GLYPH_FLAGS_SHIFT`.
    pub flags: u32,
}

impl VTermGlyphInfo {
    #[cfg(test)]
    pub const fn protected_cell(&self) -> u32 {
        self.flags & 0x01
    }
    #[cfg(test)]
    pub const fn dwl(&self) -> u32 {
        ((self.flags >> 1) & 0x03 != 0) as u32
    }
    #[cfg(test)]
    pub const fn dhl(&self) -> u32 {
        ((self.flags >> 1) & 0x03).saturating_sub(1)
    }
}

#[derive(Clone, Copy, Default)]
pub struct VTermLineInfo {
    pub flags: u32,
}

impl VTermLineInfo {
    #[inline]
    pub const fn doublewidth(&self) -> u32 {
        self.flags & 0x01
    }
    #[inline]
    pub const fn set_doublewidth(&mut self, val: u32) {
        self.flags = (self.flags & !0x01) | (val & 0x01);
    }
    #[inline]
    pub const fn doubleheight(&self) -> u32 {
        (self.flags >> 1) & 0x03
    }
    #[inline]
    pub const fn set_doubleheight(&mut self, val: u32) {
        self.flags = (self.flags & !(0x03 << 1)) | ((val & 0x03) << 1);
    }
    /// The row's size in two bits, as a cell keeps it: single width, double width, or the top or
    /// bottom half of double height. A double-height row is always double width, as every
    /// `set_lineinfo()` call sets it, so libvterm's three bits take only these four values, and a
    /// cell's third bit is left for `CUT_BIT` (#829).
    #[inline]
    pub const fn line_size(&self) -> u32 {
        debug_assert!(
            self.doubleheight() <= 2 && (self.doubleheight() == 0 || self.doublewidth() != 0)
        );
        self.doublewidth() + self.doubleheight()
    }
    #[inline]
    pub const fn continuation(&self) -> bool {
        ((self.flags >> 3) & 0x01) != 0
    }
    #[inline]
    pub fn set_continuation(&mut self, val: bool) {
        self.flags = (self.flags & !(0x01 << 3)) | (u32::from(val) << 3);
    }
    /// Whether the row's last column is the one that a wide character skipped when it wrapped to
    /// the next row, libghostty-vt's spacer head. It counts only while the next row continues this
    /// one; a resize that joins the rows drops the column (#592).
    #[inline]
    pub const fn spacer_head(&self) -> bool {
        ((self.flags >> 4) & 0x01) != 0
    }
    #[inline]
    pub fn set_spacer_head(&mut self, val: bool) {
        self.flags = (self.flags & !(0x01 << 4)) | (u32::from(val) << 4);
    }
    /// Whether the row continued the row above it until a resize cleared one of them for a shell
    /// that redraws its prompt (OSC 133 `redraw`). Each such row stays a blank line of its own, so
    /// that it comes back from history as a row and the shell, which moves up as many rows as it
    /// drew, redraws the prompt where it was. 'scrollback' counts the row with the line above it,
    /// so the resize doesn't change how many lines history holds. An edit that ends the wrap into
    /// the row or erases the whole row ends this too (#981). A program that writes over the row
    /// without erasing it or wrapping into it leaves this set, so history keeps one line more than
    /// 'scrollback' for each such row, and drops it with the line above it.
    #[inline]
    pub const fn broken_wrap(&self) -> bool {
        ((self.flags >> 7) & 0x01) != 0
    }
    #[inline]
    pub fn set_broken_wrap(&mut self, val: bool) {
        self.flags = (self.flags & !(0x01 << 7)) | (u32::from(val) << 7);
    }
    /// The row's OSC 133 prompt mark (#690).
    #[inline]
    pub const fn prompt_mark(&self) -> PromptMark {
        match (self.flags >> 5) & 0x03 {
            1 => PromptMark::Prompt,
            2 => PromptMark::Continuation,
            _ => PromptMark::None,
        }
    }
    #[inline]
    pub fn set_prompt_mark(&mut self, mark: PromptMark) {
        self.flags = (self.flags & !(0x03 << 5)) | ((mark as u32) << 5);
    }
}

/// Whether a row shows a shell prompt, which OSC 133 marks, as libghostty-vt's
/// `Row.semantic_prompt` (#690).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PromptMark {
    #[default]
    None = 0,
    /// The first row of a prompt.
    Prompt = 1,
    /// A row that continues a prompt or its input.
    Continuation = 2,
}

impl PromptMark {
    /// The mark of a row that keeps its cells and receives cells of another row: a prompt if
    /// either is one, else a continuation if either is one, as libghostty-vt's `combine`.
    #[inline]
    pub const fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Prompt, _) | (_, Self::Prompt) => Self::Prompt,
            (Self::Continuation, _) | (_, Self::Continuation) => Self::Continuation,
            _ => Self::None,
        }
    }

    /// The mark of a row that a line wraps onto from a row with this mark: one that continues a
    /// prompt rather than starting one, as libghostty-vt's reflow gives it (#756).
    #[inline]
    pub const fn wrapped(self) -> Self {
        match self {
            Self::Prompt => Self::Continuation,
            other => other,
        }
    }
}

/// What the `redraw` option of OSC 133;A or N says the shell redraws after a resize, as
/// libghostty-vt's `Redraw`, a Kitty extension that Ghostty extended with `last` (#691).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptRedraw {
    /// `redraw=0`, and the value until a shell sends the option, as libghostty-vt's C API starts:
    /// the shell doesn't redraw its prompt, so a resize keeps it.
    #[default]
    Off,
    /// `redraw=1`: the shell redraws its whole prompt.
    Full,
    /// `redraw=last`: the shell redraws only the line of its prompt that the cursor is on.
    Last,
}

pub struct VTermStateFields {
    pub pos: VTermPos,
    pub lineinfos: [Vec<VTermLineInfo>; 2],
    /// The cursor of the screen that isn't active, which a resize moves with its text (#653).
    pub inactive_pos: VTermPos,
    /// Each screen's saved cursor, which a resize moves with its text (#653).
    pub saved: [Option<VTermSavedPos>; 2],
    /// The default colors, which the blanks a resize creates get instead of the program's pen
    /// (#713).
    pub default_fg: VTermColor,
    pub default_bg: VTermColor,
    /// What the resize clears of the primary screen's prompt: `Off` unless that screen's cursor
    /// writes a prompt or input and the shell said that it redraws its prompt (#691).
    pub prompt_redraw: PromptRedraw,
}

/// Where a saved cursor is, and whether it waits to wrap.
#[derive(Clone, Copy)]
pub struct VTermSavedPos {
    pub pos: VTermPos,
    pub at_phantom: bool,
}

/// Adds a row to history with the line info that history keeps for the row's return to the
/// screen, as libghostty-vt's history rows keep theirs: its OSC 133 prompt mark (#756), whether it
/// continues the row above it, so that a prompt that the shell redraws is followed up through
/// history (#765), whether a cleared prompt broke that wrap, so that 'scrollback' counts the row
/// with the line above it (#981), and whether its last column is the padding before a wide
/// character that wrapped (#888). `sb_lineinfo` gives that line info. The row is lent:
/// `row.cell(col)` gives each cell as `vterm_screen_get_cell` would.
pub type VTermSbPushLineFn =
    fn(row: SbRow<'_>, info: VTermLineInfo, user: Option<&mut TermId>) -> i32;
/// A row of history that cells taken back from it came from: the first of its cells, counted from
/// the start of all the cells taken back, and the line info that history kept for it.
#[derive(Clone, Copy)]
pub struct SbLineRow {
    pub start: usize,
    pub info: VTermLineInfo,
}

/// Takes the newest row of history back onto the screen, whose rows are `cols` columns wide. With
/// `whole`, for a screen that re-wraps what comes back, it takes back the newest line, all its
/// rows, when they aren't all `cols` columns wide: their cells joined, each row's but the last
/// without the padding before a wide character that wrapped, so that the line comes back whole at
/// the new width rather than in the pieces it wrapped into at another (#980). `keep` is given the
/// cells and returns how many of them, from the first, stay in history because the rows they fill
/// don't fit; the callback puts the others in `cells`, and the rows that all of them came from in
/// `rows`, oldest first (#756, #888). The cells that stay keep their rows, with their marks and
/// wraps, and no longer end with padding. Returns 0 when history is empty (#595).
pub type VTermSbPopLineFn = fn(
    cols: i32,
    whole: bool,
    cells: &mut Vec<VTermScreenCell>,
    rows: &mut Vec<SbLineRow>,
    keep: &mut dyn FnMut(&[VTermScreenCell]) -> usize,
    user: Option<&mut TermId>,
) -> i32;
/// Gives `each` the line info of each row of history, newest first, until it returns false
/// (#691, #765).
pub type VTermSbMarksFn =
    fn(each: &mut dyn FnMut(VTermLineInfo) -> bool, user: Option<&mut TermId>);
/// Replaces every cell of the newest `rows` rows of history with `blank`, keeping their prompt
/// marks and no padding, for a prompt that the shell redraws after a resize (#691). With
/// `own_lines`, for a re-wrap, each row also becomes a line of its own, as libghostty-vt's
/// `reflowBlankRow` makes it, and a row that continued the row above it keeps counting with that
/// line for 'scrollback' (#981); otherwise the rows keep their wraps, as `clearPromptForRedraw`
/// keeps them (#765).
pub type VTermSbBlankFn =
    fn(rows: usize, blank: &VTermScreenCell, own_lines: bool, user: Option<&mut TermId>);

/// The line info that history keeps of a row with line info `info`: its prompt mark, its wrap, a
/// wrap that a cleared prompt broke (#981) and its padding before a wide character that wrapped
/// (#888). A row comes back from history as a single-width line.
fn sb_lineinfo(info: VTermLineInfo) -> VTermLineInfo {
    let mut kept = VTermLineInfo::default();
    kept.set_prompt_mark(info.prompt_mark());
    kept.set_continuation(info.continuation());
    kept.set_broken_wrap(info.broken_wrap());
    kept.set_spacer_head(info.spacer_head());
    kept
}

pub struct VTermScreenCallbacks {
    pub damage: Option<fn(rect: VTermRect, user: Option<&mut TermId>) -> i32>,
    pub moverect: Option<crate::vterm::pen::VTermMoveRectFn<TermId>>,
    pub movecursor: Option<crate::vterm::pen::VTermMoveCursorFn<TermId>>,
    pub settermprop: Option<crate::vterm::pen::VTermSetTermPropFn<TermId>>,
    pub bell: Option<fn(user: Option<&mut TermId>) -> i32>,
    pub resize: Option<crate::vterm::parser::VTermResizeFn<TermId>>,
    pub theme: Option<fn(dark: &mut bool, user: Option<&mut TermId>) -> i32>,
    pub sb_pushline: Option<VTermSbPushLineFn>,
    pub sb_popline: Option<VTermSbPopLineFn>,
    pub sb_clear: Option<fn(user: Option<&mut TermId>) -> i32>,
    /// RIS discarded the history and every row of the screen, which it has erased (#556).
    pub full_reset: Option<fn(user: Option<&mut TermId>) -> i32>,
    pub sb_marks: Option<VTermSbMarksFn>,
    pub sb_blank: Option<VTermSbBlankFn>,
}

pub struct VTermScreen {
    pub out: std::rc::Rc<std::cell::Cell<VTermOutput>>,
    pub lineinfos: std::rc::Rc<std::cell::RefCell<[Vec<VTermLineInfo>; 2]>>,
    /// Shared with the state, which sets it (#756).
    pub scrolled_lineinfo: std::rc::Rc<std::cell::RefCell<Vec<VTermLineInfo>>>,
    pub callbacks: Option<&'static VTermScreenCallbacks>,
    pub damage_merge: VTermDamageSize,
    pub damaged: VTermRect,
    pub pending_scrollrect: VTermRect,
    pub pending_scroll_downward: i32,
    pub pending_scroll_rightward: i32,
    pub rows: i32,
    pub cols: i32,
    pub flags: u32,
    pub buffers: [ScreenBuffer; 2],
    pub bufidx: usize,
    pub pen: ScreenPen,
}

/// A cell that a resize moves with its text, as libghostty-vt moves a tracked pin. Unlike a pin,
/// it keeps neither its row nor the blanks before it, so tracking a cell doesn't change the screen
/// (#753, #853).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackedCell {
    /// A cell of the primary screen.
    Screen(VTermPos),
    /// Cell `col` of the row of history `row` rows above the screen, 0 being the newest.
    History { row: usize, col: usize },
    /// Its row left the terminal.
    Gone,
}

impl VTermScreen {
    #[inline]
    pub fn term_opt(&self) -> Option<TermId> {
        self.out.get().outdata.opt()
    }

    #[inline]
    pub fn set_outdata(&self, outdata: TermId) {
        let mut o = self.out.get();
        o.outdata = outdata;
        self.out.set(o);
    }

    #[inline]
    pub fn cell_ref(&self, row: i32, col: i32) -> Option<&ScreenCell> {
        if row < 0 || row >= self.rows || col < 0 || col >= self.cols {
            return None;
        }
        let buf = &self.buffers[self.bufidx];
        buf.cells.get(buf.row_start(row as usize)? + col as usize)
    }

    /// The cells of row `row` of the active buffer, or none outside the screen (#690).
    #[inline]
    pub fn row_cells(&self, row: i32) -> &[ScreenCell] {
        if row < 0 || row >= self.rows {
            return &[];
        }
        self.buffers[self.bufidx].row(row as usize).unwrap_or(&[])
    }

    #[inline]
    pub fn cell_mut(&mut self, row: i32, col: i32) -> Option<&mut ScreenCell> {
        if row < 0 || row >= self.rows || col < 0 || col >= self.cols {
            return None;
        }
        let buf = &mut self.buffers[self.bufidx];
        let idx = buf.row_start(row as usize)? + col as usize;
        buf.cells.get_mut(idx)
    }

    #[inline]
    pub const fn global_reverse(&self) -> u32 {
        self.flags & 0x01
    }
    #[inline]
    pub const fn set_global_reverse(&mut self, val: u32) {
        self.flags = (self.flags & !0x01) | (val & 0x01);
    }
    #[inline]
    pub const fn reflow(&self) -> bool {
        ((self.flags >> 1) & 0x01) != 0
    }
    #[inline]
    pub fn set_reflow(&mut self, val: bool) {
        self.flags = (self.flags & !(0x01 << 1)) | (u32::from(val) << 1);
    }
}

#[inline]
fn clearcell(screen: &VTermScreen, cell: &mut ScreenCell) {
    cell.schar = 0;
    cell.pen = screen.pen;
}

/// Erases every cell of the alternate screen with the current pen.
pub(crate) fn vterm_screen_clear_altscreen(screen: &mut VTermScreen) {
    let mut buf = std::mem::take(&mut screen.buffers[BUFIDX_ALTSCREEN]);
    for cell in &mut buf.cells {
        clearcell(screen, cell);
    }
    screen.buffers[BUFIDX_ALTSCREEN] = buf;
}

#[inline]
fn vterm_rect_move(rect: &mut VTermRect, row_delta: i32, col_delta: i32) {
    rect.start_row += row_delta;
    rect.end_row += row_delta;
    rect.start_col += col_delta;
    rect.end_col += col_delta;
}

fn alloc_buffer(screen: &mut VTermScreen, rows: i32, cols: i32) -> ScreenBuffer {
    let count = (rows as usize) * (cols as usize);
    let mut new_buffer = vec![ScreenCell::default(); count];

    for cell in &mut new_buffer {
        clearcell(&*screen, cell);
    }

    ScreenBuffer::new(new_buffer, rows as usize, cols as usize)
}

/// Records damage to `rect`. Merging, the mode `:terminal` uses, runs for every cell the emulator
/// changes and makes no calls, so it is kept apart from the modes that flush or report damage:
/// their stack frame would otherwise be set up on every call, depending on inlining (#608).
#[inline]
fn damagerect(screen: &mut VTermScreen, rect: VTermRect) {
    if matches!(
        screen.damage_merge,
        VTERM_DAMAGE_SCREEN | VTERM_DAMAGE_SCROLL
    ) {
        if screen.damaged.start_row == -1 {
            screen.damaged = rect;
        } else {
            rect_expand(&mut screen.damaged, &rect);
        }
        return;
    }
    damagerect_report(screen, rect);
}

#[inline(never)]
fn damagerect_report(screen: &mut VTermScreen, rect: VTermRect) {
    let emit = match screen.damage_merge {
        VTERM_DAMAGE_CELL => rect,
        VTERM_DAMAGE_ROW => {
            if rect.end_row > rect.start_row + 1 {
                vterm_screen_flush_damage(screen);
                rect
            } else if screen.damaged.start_row == -1 {
                screen.damaged = rect;
                return;
            } else if rect.start_row == screen.damaged.start_row {
                if screen.damaged.start_col > rect.start_col {
                    screen.damaged.start_col = rect.start_col;
                }
                if screen.damaged.end_col < rect.end_col {
                    screen.damaged.end_col = rect.end_col;
                }
                return;
            } else {
                let prev = screen.damaged;
                screen.damaged = rect;
                prev
            }
        }
        _ => return,
    };

    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.damage
    {
        cb(emit, screen.term_opt().as_mut());
    }
}

fn damagescreen(screen: &mut VTermScreen) {
    let rect = VTermRect {
        start_row: 0,
        end_row: screen.rows,
        start_col: 0,
        end_col: screen.cols,
    };
    damagerect(screen, rect);
}

/// Whether `cells`, a row of the screen, start with a wide character. The column at the end of the
/// row above that such a character skipped to wrap onto the row is padding only while it does:
/// once an erase, a write or a shift removes the character from the row's start, the column is an
/// ordinary blank, as libghostty-vt's `writeCell` and `splitCellBoundary` make it. Its
/// `eraseLine`, `eraseDisplay` and `insertBlanks` leave the padding, so its re-wrap after EL, ED,
/// ICH, DECIC or DECBI drops the column, but keeps it after ECH (#975).
#[inline]
pub(crate) fn starts_wide(cells: &[ScreenCell]) -> bool {
    cells.get(1).is_some_and(|cell| cell.schar == u32::MAX)
}

/// Whether the boundary before column `col` of `row` falls inside a wide character, that is,
/// whether `col` holds the second cell of a wide character.
#[inline]
fn splits_wide(screen: &VTermScreen, row: i32, col: i32) -> bool {
    col > 0
        && col < screen.cols
        && screen
            .cell_ref(row, col)
            .is_some_and(|c| c.schar == u32::MAX)
}

/// Erases the wide character that starts at column `col` of `row`.
#[cold]
fn erase_wide(screen: &mut VTermScreen, row: i32, col: i32) {
    let rect = VTermRect {
        start_row: row,
        end_row: row + 1,
        start_col: col,
        end_col: col + 2,
    };
    erase_internal(rect, 0, Some(&mut *screen));
    damagerect(screen, rect);
}

/// Erases the wide character that the boundary before column `col` of `row` falls inside, so
/// that an operation changing the cells on one side of the boundary doesn't leave half of it, as
/// xterm's `DamagedCells` and libghostty-vt's `splitCellBoundary` do (#580). Returns whether it
/// erased one.
#[inline]
fn split_wide_at(screen: &mut VTermScreen, row: i32, col: i32) -> bool {
    if !splits_wide(screen, row, col) {
        return false;
    }
    erase_wide(screen, row, col - 1);
    true
}

/// Removes the wide characters that a scroll of `rect` would split: those across its left and right
/// edges, and with a horizontal shift, the one across the edge of the columns it discards, as
/// xterm's `InsertChar`, `DeleteChar` and `scrollInMargins` and libghostty-vt's `insertBlanks`,
/// `deleteChars` and `rowWillBeShifted` do (#580). Returns whether it removed any.
fn split_wide_for_scroll(screen: &mut VTermScreen, rect: VTermRect, rightward: i32) -> bool {
    let width = rect.end_col - rect.start_col;
    let discard = if rightward > 0 && rightward < width {
        Some(rect.start_col + rightward)
    } else if rightward < 0 && -rightward < width {
        Some(rect.end_col + rightward)
    } else {
        None
    };
    // Whole rows that move vertically keep their wide characters.
    if discard.is_none() && rect.start_col <= 0 && rect.end_col >= screen.cols {
        return false;
    }
    let mut split = false;
    for row in rect.start_row.max(0)..rect.end_row.min(screen.rows) {
        if rightward == 0 {
            // Rows moving within the left and right margins keep the cells' style, as in
            // `scrollInMargins` and `rowWillBeShifted`.
            for col in [rect.start_col, rect.end_col] {
                if splits_wide(screen, row, col) {
                    blank_wide(screen, row, col - 1);
                    split = true;
                }
            }
            continue;
        }
        split |= split_wide_at(screen, row, rect.start_col);
        split |= split_wide_at(screen, row, rect.end_col);
        if let Some(col) = discard {
            split |= split_wide_at(screen, row, col);
        }
    }
    split
}

/// Replaces the wide character that starts at column `col` of `row` with two blanks in its style.
#[cold]
fn blank_wide(screen: &mut VTermScreen, row: i32, col: i32) {
    let Some(mut pen) = screen.cell_ref(row, col).map(|cell| cell.pen) else {
        return;
    };
    // A blank has no cluster to have cut.
    pen.set_cut(false);
    for col in col..col + 2 {
        if let Some(cell) = screen.cell_mut(row, col) {
            cell.schar = 0;
            cell.pen = pen;
        }
    }
    damagerect(
        screen,
        VTermRect {
            start_row: row,
            end_row: row + 1,
            start_col: col,
            end_col: col + 2,
        },
    );
}

/// Whether a selective erase (DECSED, DECSEL) keeps the cell at column `col` of `row`. The second
/// cell of a wide character follows the first, which holds the character's protection (#580).
#[inline]
pub(crate) fn is_protected(screen: &VTermScreen, row: i32, col: i32) -> bool {
    let Some(mut cell) = screen.cell_ref(row, col) else {
        return false;
    };
    if cell.schar == u32::MAX
        && let Some(first) = screen.cell_ref(row, col - 1)
    {
        cell = first;
    }
    cell.pen.protected_cell() != 0
}

fn putglyph(info: &mut VTermGlyphInfo, pos: VTermPos, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if pos.row < 0 || pos.row >= screen.rows || pos.col < 0 || pos.col >= screen.cols {
        return 0;
    }
    let buf = &screen.buffers[screen.bufidx];
    let Some(row_start) = buf.row_start(pos.row as usize) else {
        return 0;
    };
    let idx = row_start + pos.col as usize;
    let end = pos.col + info.width;
    let cells = &buf.cells;
    let Some(cell) = cells.get(idx) else {
        return 0;
    };
    // A wide character that the new glyph covers only partly is erased entirely, as xterm's
    // `WriteText` and libghostty-vt's `printCell` do (#580). This runs for every glyph, so it
    // reuses the write's index and leaves the repair to a separate path.
    if (pos.col > 0 && cell.schar == u32::MAX)
        || (pos.col < end
            && end < screen.cols
            && cells
                .get(row_start + end as usize)
                .is_some_and(|next| next.schar == u32::MAX))
    {
        return putglyph_split(info, pos, screen, idx);
    }
    write_glyph(info, pos, screen, idx)
}

#[cold]
#[inline(never)]
fn putglyph_split(
    info: &VTermGlyphInfo,
    pos: VTermPos,
    screen: &mut VTermScreen,
    idx: usize,
) -> i32 {
    if pos.col <= 1 && pos.row > 0 {
        // Replacing a wide character in the row's first two columns with a character of another
        // width, or replacing the second half of one there, makes the column that a wide character
        // wrapping from the row above skipped an ordinary blank, as libghostty-vt's `writeCell`
        // does. Every such write splits a wide character, so it comes here (#592).
        let row_start = idx - pos.col as usize;
        let cells = &screen.buffers[screen.bufidx].cells;
        let second_half = |col: i32| {
            col < screen.cols
                && cells
                    .get(row_start + col as usize)
                    .is_some_and(|cell| cell.schar == u32::MAX)
        };
        let replaced =
            (pos.col == 1 && second_half(1)) || (second_half(pos.col + 1) && info.width != 2);
        if replaced
            && let Some(above) =
                screen.lineinfos.borrow_mut()[screen.bufidx].get_mut((pos.row - 1) as usize)
        {
            above.set_spacer_head(false);
        }
    }
    split_wide_at(screen, pos.row, pos.col);
    split_wide_at(screen, pos.row, pos.col + info.width);
    write_glyph(info, pos, screen, idx)
}

/// Writes a glyph at `pos`, whose index in the screen buffer is `idx`.
#[inline(always)]
fn write_glyph(info: &VTermGlyphInfo, pos: VTermPos, screen: &mut VTermScreen, idx: usize) -> i32 {
    let pen = screen.pen;
    let cols = screen.cols;
    let cells = &mut screen.buffers[screen.bufidx].cells;
    let Some(cell) = cells.get_mut(idx) else {
        return 0;
    };

    cell.schar = info.schar;
    cell.pen = pen;
    cell.pen.set_glyph_flags(info.flags);

    for col in 1..info.width {
        if pos.col + col >= cols {
            break;
        }
        let Some(onecell) = cells.get_mut(idx + col as usize) else {
            break;
        };
        onecell.schar = u32::MAX;
    }

    let rect = VTermRect {
        start_row: pos.row,
        end_row: pos.row + 1,
        start_col: pos.col,
        end_col: pos.col + info.width,
    };

    damagerect(screen, rect);

    1
}

/// Whether any of `cells` continues a wide character, checked without a branch per cell so that it
/// compiles to vector instructions (#897). Inlined into `put_ascii`, it made the short runs that
/// `put_ascii` checks one cell at a time slower.
#[inline(never)]
fn any_wide_continuation(cells: &[ScreenCell]) -> bool {
    cells
        .iter()
        .fold(false, |wide, cell| wide | (cell.schar == u32::MAX))
}

/// Writes a run of printable ASCII at `pos`, as `putglyph` would write each character, but with
/// the checks and the damage done once for the run (#880). `putglyph` erases a wide character
/// that a write covers in part, which it finds in the cell it writes, unless that is in column
/// 0, and in the cell after it; with none in those cells, it writes each character's cell alone,
/// and merged damage covers the run. Other damage reports, per cell or per row, are left to
/// `putglyph`.
fn put_ascii(
    text: &[u32],
    info: &VTermGlyphInfo,
    pos: VTermPos,
    screen: Option<&mut VTermScreen>,
) -> bool {
    let screen = screen.unwrap();
    let len = text.len() as i32;
    if !matches!(
        screen.damage_merge,
        VTERM_DAMAGE_SCREEN | VTERM_DAMAGE_SCROLL
    ) || pos.row < 0
        || pos.row >= screen.rows
        || pos.col < 0
        || pos.col + len > screen.cols
    {
        return false;
    }
    let Some(row_start) = screen.buffers[screen.bufidx].row_start(pos.row as usize) else {
        return false;
    };
    let start = row_start + pos.col as usize;
    let end = start + text.len();
    let checked =
        start + usize::from(pos.col == 0)..(end + 1).min(row_start + screen.cols as usize);
    let mut pen = screen.pen;
    pen.set_glyph_flags(info.flags);
    let cells = &mut screen.buffers[screen.bufidx].cells;
    if cells.get(checked).is_none_or(|cells| {
        // A short run, as between color changes, is checked one cell at a time; a longer one
        // without a branch per cell (#897).
        if cells.len() < 16 {
            cells.iter().any(|cell| cell.schar == u32::MAX)
        } else {
            any_wide_continuation(cells)
        }
    }) {
        return false;
    }
    for (cell, &c) in cells[start..end].iter_mut().zip(text) {
        cell.schar = schar_from_ascii(c as u8);
        cell.pen = pen;
    }
    damagerect(
        screen,
        VTermRect {
            start_row: pos.row,
            end_row: pos.row + 1,
            start_col: pos.col,
            end_col: pos.col + len,
        },
    );
    true
}

/// Pushes a row of the screen buffer `bufidx` into history with what history keeps of its line
/// info `info`. A resize pushes the primary screen's rows while the alternate screen is active, so
/// this must not read the active buffer (#636). Returns whether the row went into history.
fn sb_pushline_from_row(
    screen: &mut VTermScreen,
    bufidx: usize,
    row: i32,
    info: VTermLineInfo,
) -> bool {
    let Some(callbacks) = screen.callbacks else {
        return false;
    };
    let Some(cb) = callbacks.sb_pushline else {
        return false;
    };
    let line = if (0..screen.rows).contains(&row) {
        screen.buffers[bufidx].row(row as usize).unwrap_or(&[])
    } else {
        &[]
    };
    let line = &line[..line.len().min(screen.cols.max(0) as usize)];
    let sb_row = SbRow::new(line, screen.global_reverse());
    cb(sb_row, sb_lineinfo(info), screen.term_opt().as_mut()) != 0
}

/// Pushes `row`, a row of the screen that `resize_buffer` builds, into history with what history
/// keeps of its line info `info`. Returns whether the row went into history.
fn sb_pushline_from_cells(
    screen: &mut VTermScreen,
    row: &[ScreenCell],
    info: VTermLineInfo,
) -> bool {
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.sb_pushline
    {
        let sb_row = SbRow::new(row, screen.global_reverse());
        cb(sb_row, sb_lineinfo(info), screen.term_opt().as_mut()) != 0
    } else {
        false
    }
}

/// Pushes a row of the screen's width whose cells are all `blank` into history with the prompt
/// mark and wrap of its line info `info` and no padding, for a row that a resize clears and pushes
/// (#691). Returns whether the row went into history.
fn sb_pushline_blank(
    screen: &mut VTermScreen,
    blank: &ScreenCell,
    mut info: VTermLineInfo,
) -> bool {
    info.set_spacer_head(false);

    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.sb_pushline
    {
        // A cleared cell has no character, so no cell is the second half of a wide one.
        debug_assert_ne!(blank.schar, u32::MAX);
        let cells = vec![*blank; screen.cols.max(0) as usize];
        let sb_row = SbRow::new(&cells, screen.global_reverse());
        cb(sb_row, sb_lineinfo(info), screen.term_opt().as_mut()) != 0
    } else {
        false
    }
}

/// The line info of `row`, which a scroll at the top of the main screen moves into history, as
/// `scroll()` in state.rs recorded it before it moved the line info (#756, #765).
fn scrolled_lineinfo(screen: &VTermScreen, row: i32) -> VTermLineInfo {
    screen
        .scrolled_lineinfo
        .borrow()
        .get(row as usize)
        .copied()
        .unwrap_or_default()
}

/// The screen cell for `cell`, a cell of a line in history.
fn screen_cell_from_sb(cell: &VTermScreenCell, global_reverse: u32) -> ScreenCell {
    let mut pen = ScreenPen::default();
    pen.set_bold(cell.attrs.bold());
    pen.set_underline(cell.attrs.underline());
    pen.set_italic(cell.attrs.italic());
    pen.set_blink(cell.attrs.blink());
    pen.set_reverse(cell.attrs.reverse() ^ global_reverse);
    pen.set_conceal(cell.attrs.conceal());
    pen.set_strike(cell.attrs.strike());
    pen.set_font(cell.attrs.font());
    pen.set_small(cell.attrs.small());
    pen.set_baseline(cell.attrs.baseline());
    pen.set_dim(cell.attrs.dim());
    pen.set_overline(cell.attrs.overline());
    pen.set_cut(cell.attrs.cut());
    pen.fg = cell.fg;
    pen.bg = cell.bg;
    pen.set_ul_color(cell.ul_color());
    pen.uri = u16::try_from(cell.uri).unwrap_or(0);
    ScreenCell {
        schar: cell.schar,
        pen,
    }
}

/// Where the text of a line in history ends: after its last cell with a character, which takes
/// two cells if it is wide.
fn sb_text_end(cells: &[VTermScreenCell]) -> usize {
    cells
        .iter()
        .rposition(|cell| cell.schar != 0)
        .map_or(0, |last| {
            (last + usize::from(cells[last].width == 2) + 1).min(cells.len())
        })
}

/// The first cell of each row that a line in history fills at `cols` columns, wrapped as
/// `resize_buffer` re-wraps the screen's lines: a wide character that would start in the last
/// column goes to the next row, and at width 1 it takes one column (#593). The cells after the
/// text add no row (#722).
fn sb_row_starts(cells: &[VTermScreenCell], cols: i32) -> Vec<usize> {
    let cols = cols as usize;
    let text_end = sb_text_end(cells);
    let mut starts = vec![0];
    let (mut i, mut col) = (0, 0);
    while i < text_end {
        let wide = cells[i].width == 2;
        let width = if wide && cols > 1 { 2 } else { 1 };
        if col + width > cols {
            starts.push(i);
            col = 0;
        }
        col += width;
        i += if wide { 2 } else { 1 };
    }
    starts
}

fn moverect_internal(dest: VTermRect, src: VTermRect, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if screen
        .callbacks
        .is_some_and(|cbs| cbs.sb_pushline.is_some())
        && dest.start_row == 0
        && dest.start_col == 0
        && dest.end_col == screen.cols
        && screen.bufidx == BUFIDX_PRIMARY
    {
        for row in 0..src.start_row {
            let info = scrolled_lineinfo(screen, row);
            sb_pushline_from_row(screen, BUFIDX_PRIMARY, row, info);
        }
    }

    let cols = (src.end_col - src.start_col) as usize;
    let downward = src.start_row - dest.start_row;
    let screen_cols = screen.cols;
    let buf = &mut screen.buffers[screen.bufidx];

    // Whole rows that move up or down change slots instead of copying their cells (#882).
    // The rows that leave the region come back at its other end, which `vterm_scroll_rect` erases
    // next, as it erased what copying left there.
    if src.start_col == 0
        && dest.start_col == 0
        && src.end_col == screen_cols
        && dest.end_col == screen_cols
    {
        let start = src.start_row.min(dest.start_row);
        let end = src.end_row.max(dest.end_row);
        buf.rotate_rows(start as usize, end as usize, downward);
        return 1;
    }

    let (init_row, test_row, inc_row) = if downward < 0 {
        (dest.end_row - 1, dest.start_row - 1, -1)
    } else {
        (dest.start_row, dest.end_row, 1)
    };

    let mut row = init_row;
    while row != test_row {
        let (Some(src_row), Some(dst_row)) = (
            buf.row_start((row + downward) as usize),
            buf.row_start(row as usize),
        ) else {
            break;
        };
        let src_idx = src_row + src.start_col as usize;
        let dst_idx = dst_row + dest.start_col as usize;
        buf.cells.copy_within(src_idx..src_idx + cols, dst_idx);
        row += inc_row;
    }

    1
}

fn moverect_user(dest: VTermRect, src: VTermRect, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.moverect
    {
        if screen.damage_merge != VTERM_DAMAGE_SCROLL {
            vterm_screen_flush_damage(screen);
        }

        if cb(dest, src, screen.term_opt().as_mut()) != 0 {
            return 1;
        }
    }

    damagerect(screen, dest);

    1
}

fn erase_internal(rect: VTermRect, selective: i32, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    let mut row = rect.start_row;
    let pen_fg = screen.pen.fg;
    let pen_bg = screen.pen.bg;
    let blank_pen = |info: VTermLineInfo| {
        let mut pen = ScreenPen {
            fg: pen_fg,
            bg: pen_bg,
            uri: 0,
            ul_rest: [0; 2],
            flags: 0,
        };
        pen.set_line_size(info.line_size());
        pen
    };
    if selective == 0 {
        // Every cell of a row's part gets the same blank, so it is made once per row, not once
        // per cell (#884).
        let cols = rect.start_col.max(0) as usize..rect.end_col.min(screen.cols).max(0) as usize;
        while row < screen.rows && row < rect.end_row {
            let info = screen.lineinfos.borrow()[screen.bufidx][row as usize];
            let blank = ScreenCell {
                schar: 0,
                pen: blank_pen(info),
            };
            if let Some(cells) = screen.buffers[screen.bufidx]
                .row_mut(row as usize)
                .and_then(|cells| cells.get_mut(cols.clone()))
            {
                cells.fill(blank);
            }
            row += 1;
        }
        return 1;
    }
    while row < screen.rows && row < rect.end_row {
        let info = screen.lineinfos.borrow()[screen.bufidx][row as usize];

        for col in rect.start_col..rect.end_col {
            let Some(mut cell) = screen.cell_mut(row, col) else {
                continue;
            };

            if cell.schar != u32::MAX {
                if cell.pen.protected_cell() != 0 {
                    continue;
                }
            } else {
                if is_protected(screen, row, col) {
                    continue;
                }
                let Some(tail) = screen.cell_mut(row, col) else {
                    continue;
                };
                cell = tail;
            }

            cell.schar = 0;
            cell.pen = blank_pen(info);
        }
        row += 1;
    }

    1
}

fn erase_user(rect: VTermRect, _selective: i32, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    damagerect(screen, rect);
    1
}

fn erase(rect: VTermRect, selective: i32, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    // An erase that starts or ends inside a wide character erases all of it, as xterm's
    // `ClearCells` and libghostty-vt's `eraseChars` and `eraseLine` do. A selective erase keeps a
    // protected one whole (#580).
    for row in rect.start_row.max(0)..rect.end_row.min(screen.rows) {
        for col in [rect.start_col, rect.end_col] {
            if splits_wide(screen, row, col) && (selective == 0 || !is_protected(screen, row, col))
            {
                erase_wide(screen, row, col - 1);
            }
        }
    }
    erase_internal(rect, selective, Some(screen));
    erase_user(rect, 0, Some(screen))
}

/// Scrolls the screen's cells. A scroll that moves every row of `rect` only erases it, so
/// `moverect_internal`, which pushes the rows that a scroll at the top of the screen moves off it
/// into history, isn't called; the rows are pushed here instead, as libghostty-vt's `index` and
/// `scrollUp` push them for a region of any height (#745).
fn scroll_internal(rect: VTermRect, downward: i32, rightward: i32, screen: &mut VTermScreen) {
    if downward >= rect.end_row - rect.start_row
        && rect.start_row == 0
        && rect.start_col == 0
        && rect.end_col == screen.cols
        && screen.bufidx == BUFIDX_PRIMARY
        && screen
            .callbacks
            .is_some_and(|cbs| cbs.sb_pushline.is_some())
    {
        for row in 0..rect.end_row {
            let info = scrolled_lineinfo(screen, row);
            sb_pushline_from_row(screen, BUFIDX_PRIMARY, row, info);
        }
    }

    vterm_scroll_rect(
        rect,
        downward,
        rightward,
        Some(moverect_internal),
        Some(erase_internal),
        Some(screen),
    );
}

fn scrollrect(
    mut rect: VTermRect,
    downward: i32,
    rightward: i32,
    screen: Option<&mut VTermScreen>,
) -> i32 {
    let screen = screen.unwrap();
    // Damage from erasing split wide characters is flushed before the scroll moves the cells.
    if split_wide_for_scroll(screen, rect, rightward) {
        vterm_screen_flush_damage(screen);
    }
    if screen.damage_merge != VTERM_DAMAGE_SCROLL {
        scroll_internal(rect, downward, rightward, screen);

        vterm_screen_flush_damage(screen);

        vterm_scroll_rect(
            rect,
            downward,
            rightward,
            Some(moverect_user),
            Some(erase_user),
            Some(&mut *screen),
        );

        return 1;
    }

    if screen.damaged.start_row != -1 && !rect_intersects(&rect, &screen.damaged) {
        vterm_screen_flush_damage(screen);
    }

    if screen.pending_scrollrect.start_row == -1 {
        screen.pending_scrollrect = rect;
        screen.pending_scroll_downward = downward;
        screen.pending_scroll_rightward = rightward;
    } else if rect_equal(&screen.pending_scrollrect, &rect)
        && ((screen.pending_scroll_downward == 0 && downward == 0)
            || (screen.pending_scroll_rightward == 0 && rightward == 0))
    {
        screen.pending_scroll_downward += downward;
        screen.pending_scroll_rightward += rightward;
    } else {
        vterm_screen_flush_damage(screen);

        screen.pending_scrollrect = rect;
        screen.pending_scroll_downward = downward;
        screen.pending_scroll_rightward = rightward;
    }

    scroll_internal(rect, downward, rightward, screen);

    if screen.damaged.start_row == -1 {
        return 1;
    }

    if rect_contains(&rect, &screen.damaged) {
        vterm_rect_move(&mut screen.damaged, -downward, -rightward);
        rect_clip(&mut screen.damaged, &mut rect);
    } else if rect.start_col <= screen.damaged.start_col
        && rect.end_col >= screen.damaged.end_col
        && rightward == 0
    {
        if screen.damaged.start_row >= rect.start_row && screen.damaged.start_row < rect.end_row {
            screen.damaged.start_row -= downward;
            if screen.damaged.start_row < rect.start_row {
                screen.damaged.start_row = rect.start_row;
            }
            if screen.damaged.start_row > rect.end_row {
                screen.damaged.start_row = rect.end_row;
            }
        }
        if screen.damaged.end_row >= rect.start_row && screen.damaged.end_row < rect.end_row {
            screen.damaged.end_row -= downward;
            if screen.damaged.end_row < rect.start_row {
                screen.damaged.end_row = rect.start_row;
            }
            if screen.damaged.end_row > rect.end_row {
                screen.damaged.end_row = rect.end_row;
            }
        }
    }

    1
}

fn movecursor(
    pos: VTermPos,
    oldpos: VTermPos,
    visible: i32,
    screen: Option<&mut VTermScreen>,
) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.movecursor
    {
        return cb(pos, oldpos, visible, screen.term_opt().as_mut());
    }
    0
}

fn setpenattr(attr: VTermAttr, val: &mut VTermValue, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    match attr {
        VTERM_ATTR_BOLD => {
            screen.pen.set_bold(val.boolean() as u32);
            1
        }
        VTERM_ATTR_UNDERLINE => {
            screen.pen.set_underline(val.number() as u32);
            1
        }
        VTERM_ATTR_ITALIC => {
            screen.pen.set_italic(val.boolean() as u32);
            1
        }
        VTERM_ATTR_BLINK => {
            screen.pen.set_blink(val.boolean() as u32);
            1
        }
        VTERM_ATTR_REVERSE => {
            screen.pen.set_reverse(val.boolean() as u32);
            1
        }
        VTERM_ATTR_CONCEAL => {
            screen.pen.set_conceal(val.boolean() as u32);
            1
        }
        VTERM_ATTR_STRIKE => {
            screen.pen.set_strike(val.boolean() as u32);
            1
        }
        VTERM_ATTR_FONT => {
            screen.pen.set_font(val.number() as u32);
            1
        }
        VTERM_ATTR_FOREGROUND => {
            screen.pen.fg = val.color();
            1
        }
        VTERM_ATTR_BACKGROUND => {
            screen.pen.bg = val.color();
            1
        }
        VTERM_ATTR_SMALL => {
            screen.pen.set_small(val.boolean() as u32);
            1
        }
        VTERM_ATTR_BASELINE => {
            screen.pen.set_baseline(val.number() as u32);
            1
        }
        VTERM_ATTR_URI => {
            screen.pen.uri = u16::try_from(val.number()).unwrap_or(0);
            1
        }
        VTERM_ATTR_DIM => {
            screen.pen.set_dim(val.boolean() as u32);
            1
        }
        VTERM_ATTR_OVERLINE => {
            screen.pen.set_overline(val.boolean() as u32);
            1
        }
        VTERM_ATTR_UNDERLINE_COLOR => {
            let col = val.color();
            screen
                .pen
                .set_ul_color((!col.is_default_fg()).then_some(col));
            1
        }
        _ => 0,
    }
}

/// Takes every attribute of the state's pen `pen` at once, as `setpenattr` does one (#894).
fn setpen(pen: &VTermPen, screen: Option<&mut VTermScreen>) {
    let p = &mut screen.unwrap().pen;
    p.set_bold(pen.bold());
    p.set_underline(pen.underline());
    p.set_italic(pen.italic());
    p.set_blink(pen.blink());
    p.set_reverse(pen.reverse());
    p.set_conceal(pen.conceal());
    p.set_strike(pen.strike());
    p.set_font(pen.font());
    p.set_small(pen.small());
    p.set_baseline(pen.baseline());
    p.set_dim(pen.dim());
    p.set_overline(pen.overline());
    p.fg = pen.fg;
    p.bg = pen.bg;
    p.set_ul_color(pen.ul_color());
    p.uri = u16::try_from(pen.uri).unwrap_or(0);
}

fn settermprop(prop: VTermProp, val: &mut VTermValue, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    match prop {
        VTERM_PROP_ALTSCREEN => {
            if val.boolean() && screen.buffers[BUFIDX_ALTSCREEN].is_empty() {
                return 0;
            }
            let previous = screen.bufidx;
            screen.bufidx = if val.boolean() {
                BUFIDX_ALTSCREEN
            } else {
                BUFIDX_PRIMARY
            };
            // Entering the alternate screen shows what it last held, since 1047 clears it only when
            // leaving it (#652).
            if !val.boolean() || screen.bufidx != previous {
                damagescreen(screen);
            }
        }
        VTERM_PROP_REVERSE => {
            screen.set_global_reverse(val.boolean() as u32);
            damagescreen(screen);
        }
        _ => {}
    }

    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.settermprop
    {
        return cb(prop, val, screen.term_opt().as_mut());
    }

    1
}

fn bell(screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.bell
    {
        return cb(screen.term_opt().as_mut());
    }
    0
}

fn line_popcount(buffer: &[ScreenCell], row: i32, _rows: i32, cols: i32) -> i32 {
    let mut col = cols - 1;
    while col >= 0 && buffer[(row * cols + col) as usize].schar == 0 {
        col -= 1;
    }
    col + 1
}

/// The cell that fills the columns a row gains in a resize, when the cells after its text,
/// `cells`, are all blanks erased with the same pen and a background other than the default, as
/// an erase to the right edge leaves them (#722).
fn erased_fill(cells: &[ScreenCell]) -> Option<ScreenCell> {
    let last = *cells.last()?;
    (!last.pen.bg.is_default_bg()
        && cells
            .iter()
            .all(|cell| cell.schar == 0 && cell.pen == last.pen))
    .then_some(last)
}

/// Places `n` cells of one column each in a line being re-wrapped to rows of `cols` columns,
/// from column `col` of its `rows`th row. As in the copy, a row is added only when a cell needs
/// it, so `col` can end at `cols`.
fn advance_cols(n: i32, cols: i32, rows: &mut i32, col: &mut i32) {
    let room = cols - *col;
    if n <= room {
        *col += n;
    } else {
        let rest = n - room;
        *rows += (rest + cols - 1) / cols;
        *col = (rest - 1) % cols + 1;
    }
}

/// The rows that a resize clears so that the shell can redraw its prompt, as libghostty-vt's
/// `Screen.resize` finds them with `promptRedrawStart` and clears them through
/// `PageList.Resize.blank` and `clearPromptForRedraw` (#691).
struct PromptClear {
    /// The old rows of the primary screen to clear, from `first` to `last`; none when `first` is
    /// greater.
    first: i32,
    last: i32,
    /// The row of the screen where the prompt starts, or -1 when it starts in history. A re-wrap
    /// keeps that row even without a mark, as libghostty-vt keeps the row of a tracked pin.
    start: i32,
    /// How many of the newest rows of history to clear.
    history: usize,
}

impl PromptClear {
    #[inline]
    fn contains(&self, row: i32) -> bool {
        self.first <= row && row <= self.last
    }
}

/// A row where a prompt starts: a row of the screen, or the `n`th newest row of history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptRow {
    Screen(i32),
    History(usize),
}

/// Finds where the prompt above a row starts, as libghostty-vt's `PromptIterator.nextLeftUp`,
/// given the rows from that row up, one at a time. Rows without a mark are skipped up to the first
/// row of a prompt, which is the start, or up to a row that continues a prompt. The start is then
/// the next row up that is a prompt's first row, or the topmost row of the continuation when a row
/// without a mark comes first (#691).
#[derive(Default)]
struct PromptStartFinder {
    found: Option<PromptRow>,
    /// The topmost row so far of the rows that continue a prompt.
    continued: Option<PromptRow>,
}

impl PromptStartFinder {
    /// Takes the next row up and its mark, and returns whether the row above is needed.
    fn up(&mut self, row: PromptRow, mark: PromptMark) -> bool {
        match (mark, self.continued) {
            (PromptMark::Prompt, _) => self.found = Some(row),
            (PromptMark::Continuation, _) => self.continued = Some(row),
            (PromptMark::None, Some(top)) => self.found = Some(top),
            (PromptMark::None, None) => {}
        }
        self.found.is_none()
    }

    /// The start, once there is no row above. When the rows that continue a prompt reach the
    /// oldest row, the prompt's first row is gone, as history dropped it, and the start is the
    /// topmost of them, so that the whole prompt that is left is cleared. libghostty-vt returns
    /// the first of them that it found ("trimmed scrollback probably"), usually the cursor's row,
    /// which leaves the prompt's other rows above the redrawn prompt (#691).
    fn start(self) -> Option<PromptRow> {
        self.found.or(self.continued)
    }
}

/// The rows of the primary screen and of history that a resize clears for a shell that said, with
/// OSC 133;A's `redraw` option, that it redraws its prompt, while the screen's cursor, `cursor`,
/// writes a prompt or input. With `redraw=1` they are the prompt's rows from its first one, which
/// can be in history, to the bottom of the screen. With `redraw=last` they are the row of the
/// cursor, or with a re-wrap the cursor's line: from the first marked row that the cursor's row
/// continues, through the marked rows that it wraps onto (#691).
fn prompt_clear(
    screen: &VTermScreen,
    fields: &VTermStateFields,
    cursor: VTermPos,
    reflowing: bool,
) -> Option<PromptClear> {
    let lineinfo = &fields.lineinfos[BUFIDX_PRIMARY];
    let old_rows = screen.rows;
    let mark = |row: i32| {
        lineinfo
            .get(row as usize)
            .map_or(PromptMark::None, VTermLineInfo::prompt_mark)
    };
    let continues = |row: i32| {
        lineinfo
            .get(row as usize)
            .is_some_and(VTermLineInfo::continuation)
    };
    let history_rows = |each: &mut dyn FnMut(VTermLineInfo) -> bool| {
        if let Some(cb) = screen.callbacks.and_then(|cbs| cbs.sb_marks) {
            cb(each, screen.term_opt().as_mut());
        }
    };

    let start = match fields.prompt_redraw {
        PromptRedraw::Off => return None,
        PromptRedraw::Last => {
            let mut row = cursor.row;
            let mut start = PromptRow::Screen(row);
            while reflowing && continues(row) {
                if row == 0 {
                    // The rows above are in history, newest first: the line goes up through those
                    // with a mark, while each continues the one above it (#765).
                    let mut depth = 0;
                    history_rows(&mut |info| {
                        if info.prompt_mark() == PromptMark::None {
                            return false;
                        }
                        depth += 1;
                        info.continuation()
                    });
                    if depth > 0 {
                        start = PromptRow::History(depth);
                    }
                    break;
                }
                // Output that wrapped onto the prompt's row isn't part of the line the shell
                // redraws.
                if mark(row - 1) == PromptMark::None {
                    break;
                }
                row -= 1;
                start = PromptRow::Screen(row);
            }
            start
        }
        PromptRedraw::Full => {
            let mut finder = PromptStartFinder::default();
            let mut row = cursor.row;
            while row >= 0 && finder.up(PromptRow::Screen(row), mark(row)) {
                row -= 1;
            }
            if row < 0 {
                let mut depth = 0;
                history_rows(&mut |info| {
                    depth += 1;
                    finder.up(PromptRow::History(depth), info.prompt_mark())
                });
            }
            finder.start()?
        }
    };

    // The rows after `first` that a re-wrap blanks with it: those that it wraps onto, while they
    // are marked, as `PageList.Resize.blank` with extent `.line` does.
    let line_end = |first: i32| {
        let mut last = first;
        while last + 1 < old_rows && continues(last + 1) && mark(last + 1) != PromptMark::None {
            last += 1;
        }
        last
    };
    let full = fields.prompt_redraw == PromptRedraw::Full;
    let (first, last, start_row, history) = match start {
        PromptRow::Screen(row) if full => (row, old_rows - 1, row, 0),
        PromptRow::Screen(row) if reflowing => (row, line_end(row), row, 0),
        PromptRow::Screen(row) => (row, row, row, 0),
        PromptRow::History(n) if full => (0, old_rows - 1, -1, n),
        // Only a re-wrap starts the line in history, and the newest row there wraps onto the first
        // row of the screen.
        PromptRow::History(n) if mark(0) != PromptMark::None => (0, line_end(0), -1, n),
        PromptRow::History(n) => (0, -1, -1, n),
    };
    Some(PromptClear {
        first,
        last,
        start: start_row,
        history,
    })
}

/// The cell that fills the cells a resize adds or clears: blank, with the default colors and no
/// attributes, as libghostty-vt's new cells are, not the program's pen (#713).
fn resize_blank(fields: &VTermStateFields) -> ScreenCell {
    ScreenCell {
        schar: 0,
        pen: ScreenPen {
            fg: fields.default_fg,
            bg: fields.default_bg,
            ..ScreenPen::default()
        },
    }
}

/// Where `resize_buffer` has a tracked cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MovingCell {
    /// On the rows that the resize builds, at row -1 until it places the cell's row.
    New(VTermPos),
    /// On a blank row that the resize drops from the bottom.
    Bottom,
    /// Row `k`, column `col` of the rows of a line that go into history at the new width.
    Over(i32, i32),
    Done(TrackedCell),
}

/// The tracked cells while `resize_buffer` moves them, with their places on the old screen.
/// They follow the cursor's rules, except that they keep neither the rows nor the blanks they are
/// on, and a row that goes into history takes them along.
struct MovingCells {
    old: Vec<Option<VTermPos>>,
    cells: Vec<MovingCell>,
}

impl MovingCells {
    fn new(tracked: Vec<TrackedCell>) -> Self {
        let old = tracked
            .iter()
            .map(|cell| match cell {
                TrackedCell::Screen(pos) => Some(*pos),
                _ => None,
            })
            .collect();
        let cells = tracked
            .into_iter()
            .map(|cell| match cell {
                TrackedCell::Screen(_) => MovingCell::New(VTermPos { row: -1, col: -1 }),
                cell => MovingCell::Done(cell),
            })
            .collect();
        Self { old, cells }
    }

    /// The old column and the place of each cell that was on `row` of the old screen.
    fn on_row(&mut self, row: i32) -> impl Iterator<Item = (i32, &mut MovingCell)> {
        self.old
            .iter()
            .zip(&mut self.cells)
            .filter_map(move |(old, cell)| {
                old.filter(|old| old.row == row).map(|old| (old.col, cell))
            })
    }

    /// Moves each cell whose row the resize has placed.
    fn move_placed(&mut self, mut f: impl FnMut(VTermPos) -> MovingCell) {
        for cell in &mut self.cells {
            if let MovingCell::New(pos) = *cell
                && pos.row >= 0
            {
                *cell = f(pos);
            }
        }
    }

    /// A row went into history as its newest row if `pushed`, else it left the terminal.
    /// `column` gives the column on that row of each cell that was on it.
    fn push(
        &mut self,
        pushed: bool,
        mut column: impl FnMut(Option<VTermPos>, MovingCell) -> Option<i32>,
    ) {
        if pushed {
            for cell in &mut self.cells {
                if let MovingCell::Done(TrackedCell::History { row, .. }) = cell {
                    *row += 1;
                }
            }
        }
        for (old, cell) in self.old.iter().zip(&mut self.cells) {
            if let Some(col) = column(*old, *cell) {
                *cell = MovingCell::Done(if pushed {
                    TrackedCell::History {
                        row: 0,
                        col: col.max(0) as usize,
                    }
                } else {
                    TrackedCell::Gone
                });
            }
        }
    }

    /// The newest rows of history came back onto the screen from cell `kept` on, their cells before
    /// it staying in history in the rows they start in. `rows` are the rows they came from, oldest
    /// first, and `place` gives where a cell of the part that came back goes.
    fn pop(&mut self, rows: &[SbLineRow], kept: usize, place: impl Fn(usize) -> VTermPos) {
        let taken = rows.len();
        let stay = rows.partition_point(|row| row.start < kept);
        for cell in &mut self.cells {
            if let MovingCell::Done(TrackedCell::History { row, col }) = *cell {
                *cell = if row < taken {
                    let oldest_first = taken - 1 - row;
                    let at = rows[oldest_first].start + col;
                    if at >= kept {
                        MovingCell::New(place(at - kept))
                    } else {
                        MovingCell::Done(TrackedCell::History {
                            row: stay - 1 - oldest_first,
                            col,
                        })
                    }
                } else {
                    MovingCell::Done(TrackedCell::History {
                        row: row - taken + stay,
                        col,
                    })
                };
            }
        }
    }

    /// The row on the new screen of the last cell, once the resize has placed it.
    fn last_placed_row(&self) -> Option<i32> {
        match self.cells.last() {
            Some(MovingCell::New(pos)) if pos.row >= 0 => Some(pos.row),
            _ => None,
        }
    }
}

/// The rows of history that the line on the screen's first row continues, taken back so that a
/// re-wrap joins them with the line's rows on the screen, as libghostty-vt re-wraps a whole line
/// (#900, layer B). They are laid out as rows of the screen's width above its first row, each
/// filled up to `widths`, the cells of it that belong to the line.
struct TakenBack {
    /// The rows, `cols` cells each.
    cells: Vec<ScreenCell>,
    infos: Vec<VTermLineInfo>,
    widths: Vec<i32>,
    /// For each row taken back, the newest first, the cell where each of its laid-out rows starts
    /// and that row's index.
    starts: Vec<Vec<(usize, i32)>>,
}

impl TakenBack {
    fn rows(&self) -> i32 {
        self.infos.len() as i32
    }
}

/// Takes back from history, newest first, the rows of the line that the screen's first row
/// continues, up to the row that starts it, and lays them out at `cols` columns; `new_cols` is the
/// width they return to. History holds at most a capped length of each line (#908), which bounds
/// the rows taken back.
fn take_back_line(
    screen: &mut VTermScreen,
    cols: i32,
    new_cols: i32,
    blank: ScreenCell,
) -> Option<TakenBack> {
    let sb_popline = screen.callbacks.and_then(|cbs| cbs.sb_popline)?;
    let global_reverse = screen.global_reverse();
    let mut popped = Vec::new();
    let mut rows = Vec::new();
    loop {
        let mut cells = Vec::new();
        let mut keep = |_: &[VTermScreenCell]| 0;
        let mut term_opt = screen.term_opt();
        if sb_popline(
            new_cols,
            false,
            &mut cells,
            &mut rows,
            &mut keep,
            term_opt.as_mut(),
        ) == 0
        {
            break;
        }
        let info = rows[0].info;
        let starts_line = !info.continuation();
        popped.push((cells, info));
        if starts_line {
            break;
        }
    }
    if popped.is_empty() {
        return None;
    }

    let mut taken = TakenBack {
        cells: Vec::new(),
        infos: Vec::new(),
        widths: Vec::new(),
        starts: vec![Vec::new(); popped.len()],
    };
    let cols_n = cols as usize;
    // The next row of the newest row taken back is the screen's first.
    let screen_starts_wide = screen.buffers[BUFIDX_PRIMARY]
        .row(0)
        .is_some_and(starts_wide);
    // The oldest row first. Every row taken back continues onto the next one, so its cells are all
    // of its columns but the padding before a wide character that wrapped, while that character
    // starts the next row (#975).
    for (k, (cells, info)) in popped.iter().enumerate().rev() {
        let next_starts_wide = match k.checked_sub(1) {
            Some(newer) => popped[newer].0.first().is_some_and(|cell| cell.width == 2),
            None => screen_starts_wide,
        };
        let padded = info.spacer_head() && next_starts_wide && !cells.is_empty();
        let n = cells.len() - usize::from(padded);
        let mut i = 0;
        loop {
            let row = taken.rows();
            taken.starts[k].push((i, row));
            let mut out = vec![blank; cols_n];
            let mut col = 0;
            while i < n && col < cols_n {
                let wide = cells[i].width == 2;
                if wide && cols_n > 1 {
                    if col + 2 > cols_n {
                        break;
                    }
                    out[col] = screen_cell_from_sb(&cells[i], global_reverse);
                    let second = cells.get(i + 1).unwrap_or(&cells[i]);
                    out[col + 1] = ScreenCell {
                        schar: u32::MAX,
                        ..screen_cell_from_sb(second, global_reverse)
                    };
                    col += 2;
                    i += 2;
                } else if wide {
                    // At width 1 a wide character becomes a blank, as a re-wrap leaves it.
                    out[col] = blank;
                    col += 1;
                    i += 2;
                } else {
                    out[col] = screen_cell_from_sb(&cells[i], global_reverse);
                    col += 1;
                    i += 1;
                }
            }
            let mut row_info = VTermLineInfo::default();
            let first = taken.starts[k].len() == 1;
            row_info.set_continuation(!first || info.continuation());
            row_info.set_broken_wrap(first && info.broken_wrap());
            row_info.set_prompt_mark(if first {
                info.prompt_mark()
            } else {
                info.prompt_mark().wrapped()
            });
            taken.cells.extend_from_slice(&out);
            taken.infos.push(row_info);
            taken.widths.push(col as i32);
            if i >= n {
                break;
            }
        }
    }
    Some(taken)
}

fn resize_buffer(
    screen: &mut VTermScreen,
    bufidx: usize,
    new_rows: i32,
    new_cols: i32,
    active: bool,
    statefields: &mut VTermStateFields,
    clear: Option<&PromptClear>,
) {
    let screen_rows = screen.rows;
    let old_cols = screen.cols;

    // The line on the screen's first row re-wraps with its rows in history, as libghostty-vt
    // re-wraps a whole line: they come back above the screen as `ext` rows of the old width, and
    // the rows that the line doesn't keep on the new screen go back into history (#909). The rows
    // below are numbered from the first of them. A prompt that the resize clears in history, or
    // from the first row, already ends the line there (#691).
    let taken = if screen.reflow()
        && bufidx == BUFIDX_PRIMARY
        && new_cols != old_cols
        && statefields.lineinfos[bufidx]
            .first()
            .is_some_and(VTermLineInfo::continuation)
        && !clear.is_some_and(|clear| clear.history > 0 || clear.contains(0))
        && screen
            .callbacks
            .is_some_and(|cbs| cbs.sb_pushline.is_some())
    {
        take_back_line(screen, old_cols, new_cols, resize_blank(statefields))
    } else {
        None
    };
    let ext = taken.as_ref().map_or(0, TakenBack::rows);
    let shifted_clear;
    let mut clear = clear;
    let mut ext_widths = Vec::new();
    if let Some(mut taken) = taken {
        screen.buffers[bufidx].put_rows_in_order();
        let mut cells = std::mem::take(&mut taken.cells);
        cells.extend_from_slice(&screen.buffers[bufidx].cells);
        screen.buffers[bufidx] =
            ScreenBuffer::new(cells, (screen_rows + ext) as usize, old_cols as usize);
        let lineinfo = &mut statefields.lineinfos[bufidx];
        lineinfo.splice(0..0, std::mem::take(&mut taken.infos));
        if active {
            statefields.pos.row += ext;
        } else {
            statefields.inactive_pos.row += ext;
        }
        if let Some(saved) = statefields.saved[bufidx].as_mut() {
            saved.pos.row += ext;
        }
        shifted_clear = clear.map(|clear| PromptClear {
            first: clear.first + ext,
            last: clear.last + ext,
            start: if clear.start >= 0 {
                clear.start + ext
            } else {
                clear.start
            },
            history: clear.history,
        });
        clear = shifted_clear.as_ref();
        ext_widths = taken.widths;
    }
    let old_rows = screen_rows + ext;

    let mut new_buffer_vec = vec![ScreenCell::default(); (new_rows as usize) * (new_cols as usize)];
    let mut new_lineinfo_vec = vec![VTermLineInfo::default(); new_rows as usize];

    let mut old_row = old_rows - 1;
    let mut new_row = new_rows - 1;

    // The screen's cursor, where it was when the screens switched if this screen isn't active,
    // and its saved cursor. The resize keeps the rows they are on and moves them with their text,
    // as libghostty-vt's `Screen.resize` tracks them (#653).
    let old_cursor = if active {
        statefields.pos
    } else {
        statefields.inactive_pos
    };
    let mut new_cursor = VTermPos { row: -1, col: -1 };
    let old_saved = statefields.saved[bufidx].map(|saved| saved.pos);
    let mut new_saved = VTermPos { row: -1, col: -1 };
    // Where the first cell of the screen's own rows goes when rows come back from history, for the
    // count of wraps below (#753).
    let mut moving = MovingCells::new(if ext > 0 {
        vec![TrackedCell::Screen(VTermPos { row: ext, col: 0 })]
    } else {
        Vec::new()
    });

    let mut final_blank_row = new_rows;
    let do_reflow = screen.reflow() && (bufidx == BUFIDX_PRIMARY);
    // Whether lines re-wrap at a new width. libghostty-vt reflows only then; when only the height
    // changes, each row keeps its prompt mark, as the screen's lines keep their rows (#756).
    let reflowing = do_reflow && new_cols != old_cols;
    // Whether the resize clears `row` for a shell that redraws its prompt. A re-wrap makes each
    // such row a line of its own, `blank_line` (#691).
    let cleared = |row: i32| clear.is_some_and(|clear| clear.contains(row));
    let blank_line = |row: i32| reflowing && cleared(row);
    // A re-wrap makes each row that it clears, here or in history, a line of its own, as
    // libghostty-vt's `reflowBlankRow` does, so the row after one starts a line too (#765).
    let after_blank = |row: i32| {
        if row == 0 {
            reflowing && clear.is_some_and(|clear| clear.history > 0)
        } else {
            blank_line(row - 1)
        }
    };

    // The blanks a resize creates have the default colors and no attributes, as libghostty-vt's
    // new cells do, not the program's pen (#713).
    let blank = resize_blank(statefields);
    // The rows of a line that the screen keeps only part of, which go into history (#595), and
    // their line info.
    let mut over_rows: Vec<ScreenCell> = Vec::new();
    let mut over_infos: Vec<VTermLineInfo> = Vec::new();

    // The code below reads row `row` of the old buffer at `row * old_cols`.
    screen.buffers[bufidx].put_rows_in_order();
    {
        let old_buffer = &screen.buffers[bufidx].cells;
        let old_lineinfo = &statefields.lineinfos[bufidx];
        let has_old_lineinfo = !old_lineinfo.is_empty();
        let mark_of = |row: i32| {
            old_lineinfo
                .get(row as usize)
                .map_or(PromptMark::None, VTermLineInfo::prompt_mark)
        };
        // Whether `row`, the first row of a line on the new screen, counts with the line above it
        // for 'scrollback': a clear ended its wrap, in this resize or an earlier one (#981).
        let broken_wrap = |row: i32| {
            old_lineinfo.get(row as usize).is_some_and(|info| {
                info.broken_wrap() || (info.continuation() && (blank_line(row) || after_blank(row)))
            })
        };
        // The cells of `row` that belong to its line when the next row continues it: all but the
        // last one when a wide character skipped it to wrap, as libghostty-vt drops a spacer head
        // when it reflows (#592), while that character starts the next row (#975).
        let continued_cols = |row: i32| {
            if row < ext {
                return ext_widths[row as usize];
            }
            let next = (row + 1) as usize * old_cols as usize;
            let padded = old_lineinfo
                .get(row as usize)
                .is_some_and(|info| info.spacer_head())
                && old_buffer
                    .get(next..next + old_cols as usize)
                    .is_some_and(starts_wide);
            old_cols - i32::from(padded)
        };
        // Whether the cell is the first half of a wide character. Re-wrapping keeps a wide
        // character whole, as libghostty-vt's `writeCell` does (#593): one that would start in
        // the new last column goes to the next row and leaves that column as padding, the
        // spacer head, and at width 1 it becomes a single blank cell.
        let wide_at = |row: i32, col: i32| {
            col + 1 < old_cols && old_buffer[(row * old_cols + col + 1) as usize].schar == u32::MAX
        };

        while old_row >= 0 {
            let old_row_end = old_row;
            // Only a re-wrap joins a line's rows. When the width doesn't change, each row stays as
            // it is, as in libghostty-vt's `resizeWithoutReflow`, also an empty row that continues
            // a line and the padding before a wide character that wrapped (#761).
            while reflowing
                && has_old_lineinfo
                && old_row > 0
                && old_lineinfo[old_row as usize].continuation()
                && !blank_line(old_row)
                && !blank_line(old_row - 1)
            {
                old_row -= 1;
            }
            let old_row_start = old_row;

            let mut width: i32 = 0;
            // Where the text of the line's last row ends, and where the cells after the line
            // start on that row.
            let (mut text_end, mut tail_start) = (old_cols, old_cols);
            for row in old_row_start..=old_row_end {
                if do_reflow && row < old_row_end {
                    width += continued_cols(row);
                } else {
                    let mut row_width = line_popcount(old_buffer, row, old_rows, old_cols);
                    if row == old_row_end {
                        text_end = row_width;
                    }
                    // The blanks up to the cursor or the saved cursor after the text belong to
                    // the line, so both stay as far after the text as they were and the next
                    // character doesn't replace the line's last one, as in libghostty-vt's
                    // `reflowRow` (#653, #654).
                    if old_cursor.row == row {
                        row_width = row_width.max(old_cursor.col + 1);
                    }
                    if let Some(saved) = old_saved
                        && saved.row == row
                    {
                        row_width = row_width.max(saved.col + 1);
                    }
                    // A blank row with a prompt mark counts as one column, so a reflow keeps it,
                    // as libghostty-vt's `reflowRow` counts it. A smaller height first removes
                    // blank rows from the bottom whatever their marks (`trimTrailingBlankRows`),
                    // so a marked row that it removes, at or below the new height with only blank
                    // rows below it, counts as none (#756).
                    if reflowing
                        && row_width == 0
                        && mark_of(row) != PromptMark::None
                        && (row - ext < new_rows || final_blank_row != new_row + 1)
                    {
                        row_width = 1;
                    }
                    // A row that the re-wrap clears is one blank row, kept only if it has a mark
                    // or the cursor, the saved cursor or the prompt's start is on it, as
                    // libghostty-vt's `reflowBlankRow` keeps a row with a mark or a tracked pin
                    // and defers others like any blank row (#691).
                    if blank_line(row) {
                        let pinned = old_cursor.row == row
                            || old_saved.is_some_and(|saved| saved.row == row)
                            || clear.is_some_and(|clear| clear.start == row);
                        row_width = i32::from(
                            row_width > 0 && (mark_of(row) != PromptMark::None || pinned),
                        );
                    }
                    if row == old_row_end {
                        tail_start = row_width;
                    }
                    width += row_width;
                }
            }

            if final_blank_row == (new_row + 1) && width == 0 {
                final_blank_row = new_row;
            }

            // The cells of `row` that the line continues with on the next row.
            let row_end = |row: i32| {
                if do_reflow && row < old_row_end {
                    continued_cols(row)
                } else {
                    old_cols
                }
            };

            let new_height = if do_reflow && width > new_cols {
                // Count the rows as the copy below fills them, since a wide character that moves
                // to the next row leaves a column of padding (#593). The other cells fill the rows
                // in turn, so only wide characters are visited one at a time.
                let (mut row, mut rows, mut new_col, mut left) = (old_row_start, 1, 0, width);
                while left > 0 {
                    let end = row_end(row).min(left);
                    let cells =
                        &old_buffer[(row * old_cols) as usize..((row + 1) * old_cols) as usize];
                    let mut col = 0;
                    // A cell whose schar is u32::MAX is the second half of a wide character.
                    while let Some(head) = (col + 1..(end + 1).min(old_cols))
                        .find(|&next| cells[next as usize].schar == u32::MAX)
                        .map(|next| next - 1)
                    {
                        advance_cols(head - col, new_cols, &mut rows, &mut new_col);
                        if new_col == new_cols || (new_cols > 1 && new_col == new_cols - 1) {
                            rows += 1;
                            new_col = 0;
                        }
                        new_col += 1;
                        col = if new_cols == 1 {
                            (head + 2).min(end)
                        } else {
                            head + 1
                        };
                    }
                    advance_cols(end - col, new_cols, &mut rows, &mut new_col);
                    left -= end;
                    row += 1;
                }
                rows
            } else {
                1
            };

            let mut new_row_end = new_row;
            let mut new_row_start = new_row - new_height + 1;

            let mut old_col: i32 = 0;

            let spare_rows = new_rows - final_blank_row;

            if new_row_start < 0
                && spare_rows >= 0
                && stays_on_screen(new_cursor, new_row_start, new_rows)
                && (old_saved.is_none() || stays_on_screen(new_saved, new_row_start, new_rows))
            {
                let mut downwards = -new_row_start;
                if downwards > spare_rows {
                    downwards = spare_rows;
                }
                let rowcount = new_rows - downwards;

                new_buffer_vec.copy_within(
                    0..(rowcount as usize) * (new_cols as usize),
                    (downwards * new_cols) as usize,
                );
                new_lineinfo_vec.copy_within(0..rowcount as usize, downwards as usize);
                // The blank rows that this drops from the bottom leave their cells to the new
                // bottom row.
                moving.move_placed(|pos| {
                    if pos.row < rowcount {
                        MovingCell::New(VTermPos {
                            row: pos.row + downwards,
                            ..pos
                        })
                    } else {
                        MovingCell::Bottom
                    }
                });

                new_row += downwards;
                new_row_start += downwards;
                new_row_end += downwards;

                if new_cursor.row >= 0 {
                    new_cursor.row += downwards;
                }
                if new_saved.row >= 0 {
                    new_saved.row += downwards;
                }

                final_blank_row += downwards;
            }

            if new_row_end < 0 {
                // A line with no row on the new screen goes into history whole, with the rows it
                // wrapped onto: the push below covers the rows up to `old_row` (#732), and a
                // cursor on them goes to the top-left there (#733).
                old_row = old_row_end;
                break;
            }

            // A line that has rows on the new screen keeps them there, and its rows above the top
            // go into history at the new width, as when output scrolls a wrapped line off the
            // top (#595). Rows added above the screen hold them while the line is copied.
            let over = (-new_row_start).max(0);
            if over > 0 {
                new_buffer_vec.splice(0..0, std::iter::repeat_n(blank, (over * new_cols) as usize));
                new_lineinfo_vec.splice(
                    0..0,
                    std::iter::repeat_n(VTermLineInfo::default(), over as usize),
                );
                new_row_start += over;
                new_row_end += over;
                if new_cursor.row >= 0 {
                    new_cursor.row += over;
                }
                if new_saved.row >= 0 {
                    new_saved.row += over;
                }
                moving.move_placed(|pos| {
                    MovingCell::New(VTermPos {
                        row: pos.row + over,
                        ..pos
                    })
                });
            }

            new_row = new_row_start;
            old_row = old_row_start;
            let mut left = width;
            while new_row <= new_row_end {
                // A cleared row that the re-wrap keeps becomes one blank row that ends its line
                // and keeps its mark. A cursor on it keeps its column up to the new right edge,
                // without the blanks before it that could wrap the row, as in libghostty-vt's
                // `reflowBlankRow` (#691).
                if blank_line(old_row_start) {
                    new_buffer_vec
                        [(new_row * new_cols) as usize..((new_row + 1) * new_cols) as usize]
                        .fill(blank);
                    let kept = |pos: VTermPos| VTermPos {
                        row: new_row,
                        col: pos.col.min(new_cols - 1),
                    };
                    if old_cursor.row == old_row_start {
                        new_cursor = kept(old_cursor);
                    }
                    if let Some(saved) = old_saved
                        && saved.row == old_row_start
                    {
                        new_saved = kept(saved);
                    }
                    for (col, cell) in moving.on_row(old_row_start) {
                        *cell = MovingCell::New(kept(VTermPos { row: 0, col }));
                    }
                    let mut info = VTermLineInfo::default();
                    info.set_prompt_mark(mark_of(old_row_start));
                    info.set_broken_wrap(broken_wrap(old_row_start));
                    new_lineinfo_vec[new_row as usize] = info;
                    new_row += 1;
                    continue;
                }
                // The row whose cells start this one, which is the only one they come from when
                // the width doesn't change.
                let src_row = old_row;
                let mut new_col: i32 = 0;
                // The row takes the prompt mark of the row whose cells start it. In a reflow, a row
                // that the line wraps onto continues a prompt rather than starting one, the marks
                // that printing the line at the new width gives, as in libghostty-vt's
                // `ReflowCursor` (#756).
                let mut mark = mark_of(old_row.min(old_row_end));
                if reflowing && new_row > new_row_start {
                    mark = mark.wrapped();
                }

                'copy: while left > 0 && new_col < new_cols {
                    // Copy the cells before the old row's last one in runs. That cell, a wide
                    // character that would start in the new last column and every cell re-wrapped
                    // to one column take the steps below one at a time.
                    let mut run = left
                        .min(new_cols - new_col)
                        .min(row_end(old_row) - old_col - 1);
                    if do_reflow && new_cols == 1 {
                        run = 0;
                    } else if run > 0
                        && new_col + run == new_cols
                        && wide_at(old_row, old_col + run - 1)
                    {
                        run -= 1;
                    }
                    if run > 0 {
                        let src = (old_row * old_cols + old_col) as usize;
                        let dst = (new_row * new_cols + new_col) as usize;
                        new_buffer_vec[dst..dst + run as usize]
                            .copy_from_slice(&old_buffer[src..src + run as usize]);
                        let cols = old_col..old_col + run;
                        if old_cursor.row == old_row && cols.contains(&old_cursor.col) {
                            new_cursor = VTermPos {
                                row: new_row,
                                col: new_col + old_cursor.col - old_col,
                            };
                        }
                        if let Some(saved) = old_saved
                            && saved.row == old_row
                            && cols.contains(&saved.col)
                        {
                            new_saved = VTermPos {
                                row: new_row,
                                col: new_col + saved.col - old_col,
                            };
                        }
                        for (col, cell) in moving.on_row(old_row) {
                            if cols.contains(&col) {
                                *cell = MovingCell::New(VTermPos {
                                    row: new_row,
                                    col: new_col + col - old_col,
                                });
                            }
                        }
                        old_col += run;
                        new_col += run;
                        left -= run;
                        continue;
                    }

                    let wide = do_reflow && wide_at(old_row, old_col);
                    if wide && new_cols > 1 && new_col == new_cols - 1 {
                        new_lineinfo_vec[new_row as usize].set_spacer_head(true);
                        break;
                    }
                    let dst = &mut new_buffer_vec[(new_row * new_cols + new_col) as usize];
                    let cells = if wide && new_cols == 1 {
                        // A blank like the others a resize leaves, not with the character's
                        // colors.
                        *dst = blank;
                        left.min(2)
                    } else if !do_reflow && new_col == new_cols - 1 && wide_at(old_row, old_col) {
                        // Cutting a row through a wide character clears the character, as
                        // libghostty-vt's `resizeWithoutReflow` does (#711).
                        *dst = blank;
                        1
                    } else {
                        *dst = old_buffer[(old_row * old_cols + old_col) as usize];
                        1
                    };

                    let row_before = old_row;
                    for _ in 0..cells {
                        if old_cursor.row == old_row && old_cursor.col == old_col {
                            new_cursor.row = new_row;
                            new_cursor.col = new_col;
                        }
                        if old_saved
                            .is_some_and(|saved| saved.row == old_row && saved.col == old_col)
                        {
                            new_saved = VTermPos {
                                row: new_row,
                                col: new_col,
                            };
                        }
                        for (col, cell) in moving.on_row(old_row) {
                            if col == old_col {
                                *cell = MovingCell::New(VTermPos {
                                    row: new_row,
                                    col: new_col,
                                });
                            }
                        }

                        old_col += 1;
                        left -= 1;
                        if old_col == row_end(old_row) {
                            if old_col < old_cols {
                                // A cursor on the skipped column, which isn't copied, goes where
                                // the line's next cell does (#592).
                                let next = if new_col + 1 < new_cols {
                                    VTermPos {
                                        row: new_row,
                                        col: new_col + 1,
                                    }
                                } else {
                                    VTermPos {
                                        row: new_row + 1,
                                        col: 0,
                                    }
                                };
                                if old_cursor.row == old_row && old_cursor.col == old_col {
                                    new_cursor = next;
                                }
                                if old_saved.is_some_and(|saved| {
                                    saved.row == old_row && saved.col == old_col
                                }) {
                                    new_saved = next;
                                }
                                for (col, cell) in moving.on_row(old_row) {
                                    if col == old_col {
                                        *cell = MovingCell::New(next);
                                    }
                                }
                            }
                            old_row += 1;

                            if !do_reflow {
                                new_col += 1;
                                break 'copy;
                            }
                            old_col = 0;
                        }
                    }

                    new_col += 1;
                    // A row of the line that joins this one partway through gives it its mark
                    // only if it has none, so that a prompt that starts partway through a row
                    // stays found; one that starts the next row marks that row (#756).
                    if reflowing
                        && old_row != row_before
                        && left > 0
                        && new_col < new_cols
                        && mark == PromptMark::None
                    {
                        mark = mark_of(old_row);
                    }
                }

                if old_row <= old_row_end && old_cursor.row == old_row && old_cursor.col >= old_col
                {
                    new_cursor.row = new_row;
                    new_cursor.col = old_cursor.col - old_col + new_col;
                    if new_cursor.col >= new_cols {
                        new_cursor.col = new_cols - 1;
                    }
                }
                if old_row <= old_row_end
                    && let Some(saved) = old_saved
                    && saved.row == old_row
                    && saved.col >= old_col
                {
                    new_saved = VTermPos {
                        row: new_row,
                        col: (saved.col - old_col + new_col).min(new_cols - 1),
                    };
                }
                // A cell after the text keeps its distance from it, up to the right edge. The
                // copy above moves a cell that it reaches on a later row again.
                if old_row <= old_row_end {
                    for (col, cell) in moving.on_row(old_row) {
                        if col >= old_col {
                            *cell = MovingCell::New(VTermPos {
                                row: new_row,
                                col: (col - old_col + new_col).min(new_cols - 1),
                            });
                        }
                    }
                }

                if new_row == new_row_end {
                    // The cells after the line keep their place after its text, up to the new
                    // right edge, and add no row. A row whose cells after its text were all
                    // erased with one background color, up to the right edge, keeps that color in
                    // the columns it gains (#722).
                    let row_start = (old_row_end * old_cols) as usize;
                    let next_row = row_start + old_cols as usize;
                    let tail = &old_buffer[row_start + tail_start.min(old_cols) as usize..next_row];
                    let n = tail.len().min((new_cols - new_col).max(0) as usize);
                    let dst = (new_row * new_cols + new_col) as usize;
                    new_buffer_vec[dst..dst + n].copy_from_slice(&tail[..n]);
                    new_col += n as i32;
                    if new_col < new_cols
                        && let Some(fill) =
                            erased_fill(&old_buffer[row_start + text_end as usize..next_row])
                    {
                        new_buffer_vec[(new_row * new_cols + new_col) as usize
                            ..((new_row + 1) * new_cols) as usize]
                            .fill(fill);
                        new_col = new_cols;
                    }
                }

                while new_col < new_cols {
                    new_buffer_vec[(new_row * new_cols + new_col) as usize] = blank;
                    new_col += 1;
                }

                // Without a re-wrap, the rows keep their places, and the cleared ones only lose
                // their text, as `clearPromptForRedraw` clears them after the resize (#691).
                if !reflowing && cleared(src_row) {
                    new_buffer_vec
                        [(new_row * new_cols) as usize..((new_row + 1) * new_cols) as usize]
                        .fill(blank);
                }

                let info = &mut new_lineinfo_vec[new_row as usize];
                if !reflowing {
                    // Without a re-wrap, the row keeps its wraps, also on the alternate screen, as
                    // libghostty-vt's `resizeWithoutReflow` keeps them when the width shrinks or
                    // stays (#761, #848). A wider row no longer reaches the right edge, so its
                    // wraps end, as `cloneRowFrom` ends them when it copies the row to a wider
                    // page. The padding before a wide character that wrapped is in the old last
                    // column, so it stays only at the same width, and a cleared row loses it with
                    // its text.
                    let old = old_lineinfo.get(src_row as usize);
                    info.set_continuation(
                        new_cols <= old_cols && old.is_some_and(|old| old.continuation()),
                    );
                    info.set_broken_wrap(old.is_some_and(|old| old.broken_wrap()));
                    info.set_spacer_head(
                        new_cols == old_cols
                            && !cleared(src_row)
                            && old.is_some_and(|old| old.spacer_head()),
                    );
                } else {
                    info.set_continuation(new_row > new_row_start);
                    info.set_broken_wrap(new_row == new_row_start && broken_wrap(old_row_start));
                }
                info.set_prompt_mark(mark);
                new_row += 1;
            }

            old_row = old_row_start - 1;
            new_row = new_row_start - 1;

            if over > 0 {
                over_rows = new_buffer_vec.drain(..(over * new_cols) as usize).collect();
                over_infos = new_lineinfo_vec.drain(..over as usize).collect();
                // A cursor on a row that went into history goes to the top-left, as one in the
                // rows above does (#733). A saved cursor there goes to the top-left below.
                if new_cursor.row >= over {
                    new_cursor.row -= over;
                } else if new_cursor.row >= 0 {
                    new_cursor = VTermPos::default();
                }
                if new_saved.row >= 0 {
                    new_saved.row -= over;
                }
                moving.move_placed(|pos| {
                    if pos.row < over {
                        MovingCell::Over(pos.row, pos.col)
                    } else {
                        MovingCell::New(VTermPos {
                            row: pos.row - over,
                            ..pos
                        })
                    }
                });
                // The screen is full, and the rows above go into history at the old width.
                break;
            }
        }
    }

    // A cursor whose row went into history, or off the top of the alternate screen, goes to the
    // top-left, as libghostty-vt's `Screen.cursorReload` puts one that is no longer on the screen.
    // `Screen.resize` then turns a pending wrap away from the right edge into a move one column
    // right, as `resize_grid` in state.rs does (#733).
    if old_cursor.row <= old_row {
        new_cursor = VTermPos::default();
    }

    if active && (new_cursor.row == -1 || new_cursor.col == -1) {
        std::process::abort();
    }

    if old_row >= 0 && bufidx == BUFIDX_PRIMARY {
        if screen
            .callbacks
            .is_some_and(|cbs| cbs.sb_pushline.is_some())
        {
            for row in 0..=old_row {
                let mut info = statefields.lineinfos[bufidx]
                    .get(row as usize)
                    .copied()
                    .unwrap_or_default();
                // A row that a cleared row ends the wrap into still counts with the line above it
                // (#981).
                if info.continuation() && (blank_line(row) || after_blank(row)) {
                    info.set_continuation(false);
                    info.set_broken_wrap(true);
                }
                // A cleared row goes into history blank (#691).
                let pushed = if cleared(row) {
                    sb_pushline_blank(screen, &blank, info)
                } else if ext > 0 {
                    // The screen's buffer has the rows taken back too, past the screen's height.
                    let cells = screen.buffers[bufidx]
                        .row(row as usize)
                        .unwrap_or(&[])
                        .to_vec();
                    sb_pushline_from_cells(screen, &cells, info)
                } else {
                    sb_pushline_from_row(screen, bufidx, row, info)
                };
                moving.push(pushed, |old, cell| {
                    old.filter(|old| {
                        old.row == row && matches!(cell, MovingCell::New(new) if new.row < 0)
                    })
                    .map(|old| old.col)
                });
            }
        }
        if active {
            statefields.pos.row -= old_row + 1;
        }
    }
    // The rows of a line that are above the new screen follow the rows above that line into
    // history (#595).
    if bufidx == BUFIDX_PRIMARY
        && screen
            .callbacks
            .is_some_and(|cbs| cbs.sb_pushline.is_some())
    {
        for (k, (row, info)) in over_rows
            .chunks(new_cols as usize)
            .zip(&over_infos)
            .enumerate()
        {
            let pushed = sb_pushline_from_cells(screen, row, *info);
            moving.push(pushed, |_, cell| match cell {
                MovingCell::Over(over_row, col) if over_row == k as i32 => Some(col),
                _ => None,
            });
        }
    }
    // When the width changes, the cursor keeps as many rows below it as it had, less the rows that
    // the re-wrap added above it, as libghostty-vt's `resizeCols` keeps them: the screen's rows
    // move up into the rows left free at the top and blank rows fill the bottom, so lines from
    // history come back only into the free rows that remain (#753). The wraps counted are those of
    // the screen's own rows, as `resizeCols` describes them; it also counts the history rows that
    // its re-wrap brings onto the screen, which can leave part of a history line above the cursor
    // (#845).
    // When the screen gets taller and the cursor wasn't on its bottom row, the new rows also go
    // below the cursor, as `resizeWithoutReflow` adds them with `grow()` rather than take lines
    // back from history. It decides by the cursor's row before the resize, whether the width
    // changes before the height or after it (#760).
    // Rows taken back from history count as neither rows nor wraps of the screen, so the rows of
    // its line that hold only them count as the history rows that come back do (#909).
    let grown = if new_rows > screen_rows && old_cursor.row < old_rows - 1 {
        new_rows - screen_rows
    } else {
        0
    };
    if bufidx == BUFIDX_PRIMARY
        && (reflowing || grown > 0)
        && new_row >= 0
        && new_cursor.row > new_row
        && (ext..old_rows).contains(&old_cursor.row)
    {
        let wraps = |infos: &[VTermLineInfo]| {
            infos.iter().filter(|info| info.continuation()).count() as i32
        };
        let added_wraps = if reflowing {
            let wraps_before = statefields.lineinfos[bufidx]
                .get(ext as usize..=old_cursor.row as usize)
                .map_or(0, wraps);
            let own_start = if ext > 0 {
                moving
                    .last_placed_row()
                    .map_or(new_row + 1, |row| row.max(new_row + 1))
            } else {
                new_row + 1
            };
            let wraps_after = new_lineinfo_vec
                .get(own_start as usize..=new_cursor.row as usize)
                .map_or(0, wraps);
            (wraps_after - wraps_before).max(0)
        } else {
            0
        };
        let keep_below = old_rows - 1 - old_cursor.row + grown - added_wraps;
        let lift = (keep_below - (new_rows - 1 - new_cursor.row)).clamp(0, new_row + 1);
        if lift > 0 {
            let cols = new_cols as usize;
            let first = (new_row + 1) as usize;
            let to = first - lift as usize;
            new_buffer_vec.copy_within(first * cols.., to * cols);
            new_lineinfo_vec.copy_within(first.., to);
            for row in (new_rows - lift) as usize..new_rows as usize {
                new_buffer_vec[row * cols..(row + 1) * cols].fill(blank);
                new_lineinfo_vec[row] = VTermLineInfo::default();
            }
            new_row -= lift;
            new_cursor.row -= lift;
            if new_saved.row >= 0 {
                new_saved.row -= lift;
            }
            moving.move_placed(|pos| {
                MovingCell::New(VTermPos {
                    row: pos.row - lift,
                    ..pos
                })
            });
        }
    }
    if new_row >= 0
        && bufidx == BUFIDX_PRIMARY
        && let Some(callbacks) = screen.callbacks
        && let Some(sb_popline) = callbacks.sb_popline
    {
        let global_reverse = screen.global_reverse();
        // Without reflow, a line comes back as one row, cut at the new width.
        let row_starts = |cells: &[VTermScreenCell]| {
            if do_reflow {
                sb_row_starts(cells, new_cols)
            } else {
                vec![0]
            }
        };
        let mut line = Vec::new();
        let mut line_rows = Vec::new();
        while new_row >= 0 {
            // A line that needs more rows than are free leaves the cells of its rows above them in
            // history and comes back as its last rows, as output scrolled it (#595).
            let free = (new_row + 1) as usize;
            let mut kept_cells = 0;
            let mut keep = |cells: &[VTermScreenCell]| {
                let starts = row_starts(cells);
                let kept = starts
                    .len()
                    .checked_sub(free)
                    .map_or(0, |above| starts[above]);
                kept_cells = kept;
                kept
            };
            let mut term_opt = screen.term_opt();
            // A screen that re-wraps lines takes a line of history back whole when its rows are
            // another width, so that it comes back as one line (#980).
            if sb_popline(
                new_cols,
                do_reflow,
                &mut line,
                &mut line_rows,
                &mut keep,
                term_opt.as_mut(),
            ) == 0
            {
                break;
            }
            let first_info = line_rows[0].info;
            let last_info = line_rows[line_rows.len() - 1].info;
            // The prompt mark of the row of history that cell `cell` of the part that comes back
            // came from.
            let mark_at = |cell: usize| {
                let k = line_rows
                    .partition_point(|row| row.start <= kept_cells + cell)
                    .saturating_sub(1);
                line_rows[k].info.prompt_mark()
            };
            let split = kept_cells > 0;

            // Wrap the line onto rows of the new width that end at `new_row`, as the screen's own
            // lines are, and mark each row after its first as continuing the row above. Each row
            // takes the prompt mark of the row of history that its first cell came from, and a
            // row that the line wraps onto continues a prompt rather than starting one, as a
            // reflow marks it (#756, #980). The first row continues the row above it if the line
            // did in history, as libghostty-vt's rows keep their wraps (#888).
            let text_end = sb_text_end(&line);
            let starts = row_starts(&line);
            let first = new_row + 1 - starts.len() as i32;
            // The cells of the line's last row. When they fill the row exactly, it keeps the
            // padding before a wide character that wrapped, as the screen keeps it at the same
            // width; when they reach the right edge, the row below can continue it. The row below
            // continues the line when history's newest row did (#888); when it starts with a wide
            // character that doesn't fit after the line's last cells, the character wrapped there,
            // and the line's last row ends in the padding before it, as a re-wrap leaves it (#593,
            // #980). A line that comes back from rows of another width can end before the edge
            // otherwise; the row below then starts a line, as the screen's own rows end their
            // wraps when the width grows without a re-wrap (#888).
            let last_cells = line.len() - starts[starts.len() - 1];
            let below = (new_row + 1) as usize;
            let padded = do_reflow
                && new_cols > 1
                && last_cells + 1 == new_cols as usize
                && new_lineinfo_vec
                    .get(below)
                    .is_some_and(VTermLineInfo::continuation)
                && new_buffer_vec
                    .get(below * new_cols as usize..)
                    .is_some_and(starts_wide);
            let reaches_edge = if do_reflow {
                last_cells == new_cols as usize || padded
            } else {
                last_cells >= new_cols as usize
            };
            // A tracked cell of the part that comes back goes to its row, at its distance from the
            // row's start, up to the right edge.
            moving.pop(&line_rows, kept_cells, |cell| {
                let k = starts
                    .partition_point(|&start| start <= cell)
                    .saturating_sub(1);
                VTermPos {
                    row: first + k as i32,
                    col: ((cell - starts[k]) as i32).min(new_cols - 1),
                }
            });
            for (k, &start) in starts.iter().enumerate() {
                let row = first + k as i32;
                let end = starts.get(k + 1).copied().unwrap_or(text_end);
                let cells =
                    &mut new_buffer_vec[(row * new_cols) as usize..((row + 1) * new_cols) as usize];
                let mut info = VTermLineInfo::default();
                let (mut i, mut col) = (start, 0);
                while i < end {
                    let wide = line[i].width == 2;
                    if col + usize::from(wide && new_cols > 1) >= cells.len() {
                        break;
                    }
                    if wide && new_cols == 1 {
                        cells[col] = blank;
                    } else {
                        cells[col] = screen_cell_from_sb(&line[i], global_reverse);
                        if wide {
                            col += 1;
                            let second = line.get(i + 1).unwrap_or(&line[i]);
                            cells[col] = ScreenCell {
                                schar: u32::MAX,
                                ..screen_cell_from_sb(second, global_reverse)
                            };
                        }
                    }
                    col += 1;
                    i += if wide { 2 } else { 1 };
                }
                if k + 1 < starts.len() {
                    // A wide character that would start in the last column goes to the next row
                    // and leaves that column as padding (#593).
                    info.set_spacer_head(col + 1 == cells.len() && line[end].width == 2);
                } else {
                    // The cells after the text keep their place after it, up to the new right
                    // edge, and a row erased to the edge in one color gives that color to the
                    // columns it gains (#722).
                    let tail: Vec<ScreenCell> = line[text_end..]
                        .iter()
                        .map(|cell| screen_cell_from_sb(cell, global_reverse))
                        .collect();
                    let n = tail.len().min(cells.len() - col);
                    cells[col..col + n].copy_from_slice(&tail[..n]);
                    col += n;
                    if col < cells.len()
                        && !padded
                        && let Some(fill) = erased_fill(&tail)
                    {
                        cells[col..].fill(fill);
                        col = cells.len();
                    }
                    info.set_spacer_head(
                        (last_info.spacer_head() && last_cells == new_cols as usize) || padded,
                    );
                }
                cells[col..].fill(blank);
                info.set_continuation(split || k > 0 || first_info.continuation());
                info.set_broken_wrap(!split && k == 0 && first_info.broken_wrap());
                info.set_prompt_mark(if split || k > 0 {
                    mark_at(start).wrapped()
                } else {
                    first_info.prompt_mark()
                });
                new_lineinfo_vec[row as usize] = info;
            }
            if !reaches_edge && new_row + 1 < new_rows {
                new_lineinfo_vec[(new_row + 1) as usize].set_continuation(false);
            }
            new_row = first - 1;

            if active {
                statefields.pos.row += starts.len() as i32;
            }
        }
    }
    if new_row >= 0 {
        let moverows = new_rows - new_row - 1;
        let src_start = ((new_row + 1) * new_cols) as usize;
        let count = (moverows as usize) * (new_cols as usize);
        new_buffer_vec.copy_within(src_start..src_start + count, 0);
        let li_start = (new_row + 1) as usize;
        new_lineinfo_vec.copy_within(li_start..li_start + (moverows as usize), 0);

        new_cursor.row -= new_row + 1;
        if new_saved.row >= 0 {
            new_saved.row -= new_row + 1;
        }
        moving.move_placed(|pos| {
            MovingCell::New(VTermPos {
                row: pos.row - (new_row + 1),
                ..pos
            })
        });

        for r in moverows..new_rows {
            new_buffer_vec[(r * new_cols) as usize..((r + 1) * new_cols) as usize].fill(blank);
            new_lineinfo_vec[r as usize] = VTermLineInfo { flags: 0 };
        }
    }

    screen.buffers[bufidx] =
        ScreenBuffer::new(new_buffer_vec, new_rows as usize, new_cols as usize);
    statefields.lineinfos[bufidx] = new_lineinfo_vec;

    if active {
        statefields.pos = new_cursor;
    } else {
        statefields.inactive_pos = VTermPos {
            row: new_cursor.row.max(0),
            col: new_cursor.col.max(0),
        };
    }
    // A saved cursor whose row went into history moves to the top-left, as in libghostty-vt.
    if let Some(saved) = statefields.saved[bufidx].as_mut() {
        if new_saved.row < 0 {
            *saved = VTermSavedPos {
                pos: VTermPos::default(),
                at_phantom: false,
            };
        } else {
            saved.pos = new_saved;
        }
    }
}

/// Whether a position placed by `resize_buffer` stays on the screen when the rows placed so far
/// move down by `-new_row_start`. A position not placed yet is above them.
fn stays_on_screen(new: VTermPos, new_row_start: i32, new_rows: i32) -> bool {
    new.row == -1 || (new.row - new_row_start) < new_rows
}

fn resize(
    new_rows: i32,
    new_cols: i32,
    fields: &mut VTermStateFields,
    screen: Option<&mut VTermScreen>,
) -> i32 {
    let screen = screen.unwrap();
    let altscreen_active =
        !screen.buffers[BUFIDX_ALTSCREEN].is_empty() && screen.bufidx == BUFIDX_ALTSCREEN;

    let old_rows = screen.rows;
    let old_cols = screen.cols;

    // A change of size clears the primary screen's prompt for a shell that redraws it, as
    // libghostty-vt resizes the primary screen with `prompt_redraw`. History doesn't re-wrap, so
    // its rows are cleared first, and a re-wrap brings them back blank (#691).
    let reflowing = screen.reflow() && new_cols != old_cols;
    let clear = if new_rows != old_rows || new_cols != old_cols {
        let cursor = if altscreen_active {
            fields.inactive_pos
        } else {
            fields.pos
        };
        prompt_clear(screen, fields, cursor, reflowing)
    } else {
        None
    };
    if let Some(clear) = &clear
        && clear.history > 0
        && let Some(cb) = screen.callbacks.and_then(|cbs| cbs.sb_blank)
    {
        let mut blank = VTermScreenCell::default();
        fill_cell(
            &mut blank,
            &resize_blank(fields),
            false,
            screen.global_reverse(),
        );
        cb(clear.history, &blank, reflowing, screen.term_opt().as_mut());
    }

    resize_buffer(
        screen,
        0,
        new_rows,
        new_cols,
        !altscreen_active,
        fields,
        clear.as_ref(),
    );
    if !screen.buffers[BUFIDX_ALTSCREEN].is_empty() {
        resize_buffer(
            screen,
            1,
            new_rows,
            new_cols,
            altscreen_active,
            fields,
            None,
        );
    } else if new_rows != old_rows {
        fields.lineinfos[BUFIDX_ALTSCREEN] = vec![VTermLineInfo { flags: 0 }; new_rows as usize];
    }

    screen.bufidx = if altscreen_active {
        BUFIDX_ALTSCREEN
    } else {
        BUFIDX_PRIMARY
    };

    screen.rows = new_rows;
    screen.cols = new_cols;

    damagescreen(screen);

    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.resize
    {
        return cb(new_rows, new_cols, screen.term_opt().as_mut());
    }

    1
}

fn theme(dark: &mut bool, screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.theme
    {
        return cb(dark, screen.term_opt().as_mut());
    }
    1
}

fn setlineinfo(
    row: i32,
    newinfo: &VTermLineInfo,
    oldinfo: &VTermLineInfo,
    screen: Option<&mut VTermScreen>,
) -> i32 {
    let screen = screen.unwrap();

    if newinfo.doublewidth() != oldinfo.doublewidth()
        || newinfo.doubleheight() != oldinfo.doubleheight()
    {
        if newinfo.doublewidth() != 0 {
            // A wide character across the middle would lose its second half when the right half
            // is erased below (#580).
            split_wide_at(screen, row, screen.cols / 2);
        }

        for col in 0..screen.cols {
            if let Some(cell) = screen.cell_mut(row, col) {
                cell.pen.set_line_size(newinfo.line_size());
            }
        }

        let mut rect = VTermRect {
            start_row: row,
            end_row: row + 1,
            start_col: 0,
            end_col: if newinfo.doublewidth() != 0 {
                screen.cols / 2
            } else {
                screen.cols
            },
        };
        damagerect(screen, rect);

        if newinfo.doublewidth() != 0 {
            rect.start_col = screen.cols / 2;
            rect.end_col = screen.cols;
            erase_internal(rect, 0, Some(screen));
        }
    } else if newinfo.continuation() != oldinfo.continuation() {
        // The row no longer continues the line above it, or now does, which changes the lines that
        // the embedder makes of the rows, not their cells (#971).
        damagerect(
            screen,
            VTermRect {
                start_row: row,
                end_row: row + 1,
                start_col: 0,
                end_col: screen.cols,
            },
        );
    }

    1
}

fn sb_clear(screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.sb_clear
        && cb(screen.term_opt().as_mut()) != 0
    {
        return 1;
    }
    0
}

fn full_reset(screen: Option<&mut VTermScreen>) -> i32 {
    let screen = screen.unwrap();
    if let Some(callbacks) = screen.callbacks
        && let Some(cb) = callbacks.full_reset
        && cb(screen.term_opt().as_mut()) != 0
    {
        return 1;
    }
    0
}

static STATE_CBS: VTermStateCallbacks = VTermStateCallbacks {
    putglyph: Some(putglyph),
    put_ascii: Some(put_ascii),
    movecursor: Some(movecursor),
    scrollrect: Some(scrollrect),
    moverect: None,
    erase: Some(erase),
    initpen: None,
    setpenattr: Some(setpenattr),
    setpen: Some(setpen),
    settermprop: Some(settermprop),
    bell: Some(bell),
    resize: Some(resize),
    theme: Some(theme),
    setlineinfo: Some(setlineinfo),
    sb_clear: Some(sb_clear),
    full_reset: Some(full_reset),
};

fn screen_new(vt: &mut VTerm) -> Option<Box<VTermScreen>> {
    let _state = vterm_obtain_state(vt);
    if false {
        return None;
    }

    let mut rows: i32 = 0;
    let mut cols: i32 = 0;
    vterm_get_size(vt, &mut rows, &mut cols);

    let mut screen = Box::new(VTermScreen {
        out: vt.out.clone(),
        lineinfos: vt.state.as_ref().unwrap().lineinfos.clone(),
        scrolled_lineinfo: vt.state.as_ref().unwrap().scrolled_lineinfo.clone(),
        callbacks: None,
        damage_merge: VTERM_DAMAGE_CELL,
        damaged: VTermRect {
            start_row: -1,
            end_row: 0,
            start_col: 0,
            end_col: 0,
        },
        pending_scrollrect: VTermRect {
            start_row: -1,
            end_row: 0,
            start_col: 0,
            end_col: 0,
        },
        pending_scroll_downward: 0,
        pending_scroll_rightward: 0,
        rows,
        cols,
        flags: 0,
        buffers: [ScreenBuffer::default(), ScreenBuffer::default()],
        bufidx: BUFIDX_PRIMARY,
        pen: ScreenPen::default(),
    });

    screen.set_global_reverse(0);
    screen.set_reflow(false);

    let screen_ptr = &mut *screen;
    screen.buffers[BUFIDX_PRIMARY] = alloc_buffer(screen_ptr, rows, cols);

    Some(screen)
}

pub fn vterm_screen_reset(vt: &mut VTerm, hard: i32) {
    {
        let screen = vt.screen_mut();
        screen.damaged.start_row = -1;
        screen.pending_scrollrect.start_row = -1;
    }
    vterm_state_reset(vt.state_mut(), hard);
    vterm_screen_flush_damage(vt.screen_mut());
}

/// Fills `cell` from the screen cell `intcell`, which the next cell continues if `wide`.
#[inline(always)]
pub(super) fn fill_cell(
    cell: &mut VTermScreenCell,
    intcell: &ScreenCell,
    wide: bool,
    global_reverse: u32,
) {
    cell.schar = if intcell.schar == u32::MAX {
        0
    } else {
        intcell.schar
    };

    cell.attrs.flags = (intcell.pen.flags & PEN_CELL_ATTRS) ^ (global_reverse << 5);

    cell.fg = intcell.pen.fg;
    cell.bg = intcell.pen.bg;
    cell.ul = intcell.pen.ul_value();
    cell.uri = i32::from(intcell.pen.uri);

    cell.width = if wide { 2 } else { 1 };
}

pub fn vterm_screen_get_cell(
    screen: &VTermScreen,
    pos: VTermPos,
    cell: &mut VTermScreenCell,
) -> bool {
    let Some(intcell) = screen.cell_ref(pos.row, pos.col) else {
        return false;
    };

    let wide = pos.col < (screen.cols - 1)
        && screen
            .cell_ref(pos.row, pos.col + 1)
            .is_some_and(|c| c.schar == u32::MAX);
    fill_cell(cell, intcell, wide, screen.global_reverse());

    true
}

pub fn vterm_obtain_screen(vt: &mut VTerm) -> &mut VTermScreen {
    if vt.screen_mut_opt().is_none() {
        let screen = screen_new(vt);
        let state = vt.state.as_deref_mut().unwrap();
        state.screen = screen;
        if state.screen.is_some() {
            vterm_state_set_callbacks(state, Some(&STATE_CBS));
        }
    }
    vt.screen_mut_opt().unwrap()
}

pub fn vterm_screen_enable_reflow(screen: &mut VTermScreen, reflow: bool) {
    screen.set_reflow(reflow);
}

pub fn vterm_screen_enable_altscreen(screen: &mut VTermScreen, altscreen: i32) {
    if screen.buffers[BUFIDX_ALTSCREEN].is_empty() && altscreen != 0 {
        let rows = screen.rows;
        let cols = screen.cols;

        screen.buffers[BUFIDX_ALTSCREEN] = alloc_buffer(screen, rows, cols);
    }
}

pub fn vterm_screen_set_callbacks(
    screen: &mut VTermScreen,
    callbacks: Option<&'static VTermScreenCallbacks>,
    user: Option<TermId>,
) {
    screen.callbacks = callbacks;
    if let Some(user) = user {
        screen.set_outdata(user);
    }
}

pub fn vterm_screen_set_unrecognised_fallbacks(
    vt: &mut VTerm,
    fallbacks: Option<&'static VTermStateFallbacks>,
    user: Option<TermId>,
) {
    vterm_state_set_unrecognised_fallbacks(vt.state_mut(), fallbacks, user);
}

pub fn vterm_screen_flush_damage(screen: &mut VTermScreen) {
    if screen.pending_scrollrect.start_row != -1 {
        vterm_scroll_rect(
            screen.pending_scrollrect,
            screen.pending_scroll_downward,
            screen.pending_scroll_rightward,
            Some(moverect_user),
            Some(erase_user),
            Some(&mut *screen),
        );

        screen.pending_scrollrect.start_row = -1;
    }

    if screen.damaged.start_row != -1 {
        if let Some(callbacks) = screen.callbacks
            && let Some(cb) = callbacks.damage
        {
            cb(screen.damaged, screen.term_opt().as_mut());
        }

        screen.damaged.start_row = -1;
    }
}

pub fn vterm_screen_set_damage_merge(screen: &mut VTermScreen, size: VTermDamageSize) {
    vterm_screen_flush_damage(screen);
    screen.damage_merge = size;
}

#[cfg(test)]
pub fn vterm_screen_convert_color_to_rgb(vt: &VTerm, col: &mut VTermColor) {
    crate::vterm::pen::vterm_state_convert_color_to_rgb(vt.state_ref(), col);
}

#[inline]
pub fn rect_expand(dst: &mut VTermRect, src: &VTermRect) {
    if dst.start_row > src.start_row {
        dst.start_row = src.start_row;
    }
    if dst.start_col > src.start_col {
        dst.start_col = src.start_col;
    }
    if dst.end_row < src.end_row {
        dst.end_row = src.end_row;
    }
    if dst.end_col < src.end_col {
        dst.end_col = src.end_col;
    }
}

pub fn rect_clip(dst: &mut VTermRect, bounds: &mut VTermRect) {
    if dst.start_row < bounds.start_row {
        dst.start_row = bounds.start_row;
    }
    if dst.start_col < bounds.start_col {
        dst.start_col = bounds.start_col;
    }
    if dst.end_row > bounds.end_row {
        dst.end_row = bounds.end_row;
    }
    if dst.end_col > bounds.end_col {
        dst.end_col = bounds.end_col;
    }
    if dst.end_row < dst.start_row {
        dst.end_row = dst.start_row;
    }
    if dst.end_col < dst.start_col {
        dst.end_col = dst.start_col;
    }
}

pub fn rect_equal(a: &VTermRect, b: &VTermRect) -> bool {
    a.start_row == b.start_row
        && a.start_col == b.start_col
        && a.end_row == b.end_row
        && a.end_col == b.end_col
}

pub fn rect_contains(big: &VTermRect, small: &VTermRect) -> bool {
    !(small.start_row < big.start_row
        || small.start_col < big.start_col
        || small.end_row > big.end_row
        || small.end_col > big.end_col)
}

pub fn rect_intersects(a: &VTermRect, b: &VTermRect) -> bool {
    !(a.start_row > b.end_row
        || b.start_row > a.end_row
        || a.start_col > b.end_col
        || b.start_col > a.end_col)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screen's state callbacks without `setpen`, so that a reset or restore of the pen
    /// reports each attribute with `setpenattr`.
    static PER_ATTRIBUTE_CBS: VTermStateCallbacks = VTermStateCallbacks {
        putglyph: Some(putglyph),
        put_ascii: Some(put_ascii),
        movecursor: Some(movecursor),
        scrollrect: Some(scrollrect),
        moverect: None,
        erase: Some(erase),
        initpen: None,
        setpenattr: Some(setpenattr),
        setpen: None,
        settermprop: Some(settermprop),
        bell: Some(bell),
        resize: Some(resize),
        theme: Some(theme),
        setlineinfo: Some(setlineinfo),
        sb_clear: Some(sb_clear),
        full_reset: Some(full_reset),
    };

    #[test]
    fn setpen_matches_setpenattr() {
        let mut fast = crate::vterm::vterm::vterm_new(4, 20);
        let mut slow = crate::vterm::vterm::vterm_new(4, 20);
        vterm_obtain_screen(&mut fast);
        vterm_obtain_screen(&mut slow);
        slow.state.as_deref_mut().unwrap().callbacks = Some(&PER_ATTRIBUTE_CBS);
        // Each line sets attributes, then resets (SGR 0, DECSTR, RIS) or restores (DECRC) the pen.
        let input: [&[u8]; 9] = [
            b"\x1b[1;2;3;4;5;7;8;9;53mA\x1b[mB",
            b"\x1b[4:3;38;5;123;48;2;10;20;30;58;5;200mC\x1b[0mD",
            b"\x1b[21;31;42;58;2;1;2;3m\x1b7\x1b[m\x1b[1;35mE\x1b8F",
            b"\x1b[4:5;2;97;104m\x1b7\x1b[59;24;22m\x1b8G",
            b"\x1b[38;2;0;0;0;48;5;0m\x1b[mH",
            b"\x1b[9;53;58;5;1m\x1b[!pI",
            b"\x1b[m\x1b7\x1b[1;3;4:4;58;2;9;8;7m\x1b8J",
            b"\x1b[7;8;38;5;9mK\x1bcL",
            b"\x1b[3;4;58;5;3m\x1b7\x1b[m\x1b8\x1b[24mM",
        ];
        for bytes in input {
            crate::vterm::parser::vterm_input_write(&mut fast, bytes);
            crate::vterm::parser::vterm_input_write(&mut slow, bytes);
            assert!(fast.screen_mut().pen == slow.screen_mut().pen, "{bytes:?}");
        }
        let (fast, slow) = (fast.screen_mut(), slow.screen_mut());
        for (a, b) in fast.buffers.iter().zip(&slow.buffers) {
            assert_eq!(a.cells.len(), b.cells.len());
            for (i, (x, y)) in a.cells.iter().zip(&b.cells).enumerate() {
                assert!(x.schar == y.schar && x.pen == y.pen, "cell {i}");
            }
        }
    }

    #[test]
    fn rect_operations_expand_clip_and_check_overlap() {
        let mut r1 = VTermRect {
            start_row: 2,
            end_row: 5,
            start_col: 3,
            end_col: 8,
        };
        let r2 = VTermRect {
            start_row: 1,
            end_row: 4,
            start_col: 6,
            end_col: 10,
        };
        assert!(rect_intersects(&r1, &r2));
        assert!(!rect_equal(&r1, &r2));
        rect_expand(&mut r1, &r2);
        assert_eq!(
            (r1.start_row, r1.end_row, r1.start_col, r1.end_col),
            (1, 5, 3, 10)
        );
        assert!(rect_contains(&r1, &r2));
    }

    #[test]
    fn moving_cells_follow_a_line_taken_back() {
        // A line of three rows of history, 4 cells each, comes back from cell 6 on (#980).
        let rows: Vec<SbLineRow> = [0, 4, 8]
            .into_iter()
            .map(|start| SbLineRow {
                start,
                info: VTermLineInfo::default(),
            })
            .collect();
        let history = |row, col| MovingCell::Done(TrackedCell::History { row, col });
        let tracked = [
            history(0, 1),
            history(1, 3),
            history(1, 1),
            history(2, 0),
            history(3, 2),
        ];
        let place = |cell: usize| VTermPos {
            row: 7,
            col: cell as i32,
        };
        let moved = |kept| {
            let mut moving = MovingCells {
                old: vec![None; tracked.len()],
                cells: tracked.to_vec(),
            };
            moving.pop(&rows, kept, place);
            moving.cells
        };
        let placed = |col| MovingCell::New(VTermPos { row: 7, col });
        // The cells from cell 6 on come back; the others stay in the first two rows, the second of
        // which is now the newest, and the rows of older lines follow them.
        assert_eq!(
            moved(6),
            [
                placed(3),
                placed(1),
                history(0, 1),
                history(1, 0),
                history(2, 2)
            ]
        );
        // The whole line comes back.
        assert_eq!(
            moved(0),
            [placed(9), placed(7), placed(5), placed(0), history(0, 2)]
        );
    }
}
