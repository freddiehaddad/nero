#![deny(unsafe_code)]

//! VTerm terminal state machine (`src/nvim/vterm/state.c`).

use crate::api::ui::MAX_SCHAR_SIZE;
use crate::arabic::arabic_combine;
use crate::grid::{Schar, schar_from_ascii, schar_from_bytes, schar_get_adv, schar_get_ascii};
use crate::mbyte::{
    utf_char2len, utf_char2slice, utf_cluster_info_len, utf_iscomposing, utf_printable,
    utf_ptr2_str_char_info_len, utf_ptr2len_len, utf_slice2char,
};
use crate::regexp::GRAPHEME_STATE_INIT;
use crate::terminal::TermId;
use crate::utf8proc::{
    UTF8PROC_BOUNDCLASS_OTHER, UTF8PROC_BOUNDCLASS_PREPEND, UTF8PROC_BOUNDCLASS_T,
    UTF8PROC_BOUNDCLASS_V, UTF8PROC_CATEGORY_CC, UTF8PROC_CATEGORY_CS, UTF8PROC_CATEGORY_ME,
    UTF8PROC_CATEGORY_MN, UTF8PROC_CATEGORY_ZL, UTF8PROC_CATEGORY_ZP, grapheme_break_stateful_to,
    utf8proc_get_property, utf8proc_property_t,
};
use crate::vterm::color::{
    DynamicColor, DynamicRequest, KittyField, KittyKey, KittyValue, MAX_PALETTE_STRING_LEN,
    PaletteRequest, dynamic_query_reply, parse_osc_dynamic, parse_osc_dynamic_reset, parse_osc4,
    parse_osc21, parse_osc104, push_kitty_color, push_kitty_unknown, query_reply,
};
use crate::vterm::encoding::{
    VTermEncoding, VTermEncodingType, printable_ascii_len, vterm_lookup_encoding,
};
use crate::vterm::key_encode;
use crate::vterm::key_encode::ModifyOtherKeys;
use crate::vterm::keyboard::{
    BUFIDX_ALTSCREEN, BUFIDX_PRIMARY, C1_CSI, KittyFlagsSetMode, VTermKeyEncodingStack,
    VTermStateFull, VTermStateSaved, VTermStateSelection,
};
use crate::vterm::mouse::{CSI_ARGS_MAX, VTerm, VTermPos};
use crate::vterm::mouse_encode::{Format as MouseFormat, Tracking as MouseTracking};
use crate::vterm::parser::{
    VTERM_TERMINATOR_BEL, VTermParserCallbacks, VTermStringFragment, VTermTerminator,
    vterm_parser_set_callbacks,
};
use crate::vterm::pen::{
    CSI_ARG_FLAG_MORE_U32, CSI_ARG_MASK_U32, VTERM_ATTR_BACKGROUND, VTERM_ATTR_FOREGROUND,
    VTERM_ATTR_URI, VTERM_VALUETYPE_COLOR, VTERM_VALUETYPE_INT, VTermProp, VTermRect,
    VTermStateCallbacks, VTermValue, vterm_state_getpen, vterm_state_newpen, vterm_state_resetpen,
    vterm_state_restorepen, vterm_state_set_penattr, vterm_state_setpen,
};
use crate::vterm::screen::{
    PromptMark, PromptRedraw, ScreenPen, VTERM_PROP_ALTSCREEN, VTERM_PROP_REVERSE, VTermGlyphInfo,
    VTermLineInfo, VTermSavedPos, VTermStateFields, is_protected, vterm_screen_clear_altscreen,
};
use crate::vterm::vterm::{
    vterm_push_output_bytes_slice, vterm_push_output_ctrl_bytes, vterm_push_output_str_bytes,
    vterm_scroll_rect,
};
use crate::vterm::xtgettcap;

pub type VTermSelectionMask = i32;

const C1_DCS: u8 = 0x90;

/// The largest Kitty keyboard flags value; libghostty-vt ignores a push or set of a larger one.
const KITTY_FLAGS_MAX: u8 = 0x1f;

pub(crate) const VTERM_PROP_CURSORVISIBLE: VTermProp = 1;
pub(crate) const VTERM_PROP_CURSORBLINK: VTermProp = 2;
pub(crate) const VTERM_PROP_TITLE: VTermProp = 4;
pub(crate) const VTERM_PROP_ICONNAME: VTermProp = 5;
pub(crate) const VTERM_PROP_CURSORSHAPE: VTermProp = 7;
pub(crate) const VTERM_PROP_FOCUSREPORT: VTermProp = 9;
pub(crate) const VTERM_PROP_THEMEUPDATES: VTermProp = 10;
pub(crate) const VTERM_PROP_SYNCOUTPUT: VTermProp = 11;
/// Reported when OSC 4, OSC 104, DECSTR or RIS changes a palette color, so that the cells drawn
/// with it are drawn again (#561).
pub(crate) const VTERM_PROP_PALETTE: VTermProp = 12;

pub(crate) const VTERM_PROP_CURSORSHAPE_BLOCK: i32 = 1;
pub(crate) const VTERM_PROP_CURSORSHAPE_UNDERLINE: i32 = 2;
pub(crate) const VTERM_PROP_CURSORSHAPE_BAR_LEFT: i32 = 3;

pub(crate) const VTERM_SELECTION_CLIPBOARD: u16 = 1 << 0;
pub(crate) const VTERM_SELECTION_PRIMARY: u16 = 1 << 1;
const VTERM_SELECTION_SECONDARY: u16 = 1 << 2;
const VTERM_SELECTION_SELECT: u16 = 1 << 3;
const VTERM_SELECTION_CUT0: u16 = 1 << 4;

const SELECTION_INITIAL: u8 = 0;
const SELECTION_SELECTED: u8 = 1;
const SELECTION_QUERY: u8 = 2;
const SELECTION_SET_INITIAL: u8 = 3;
const SELECTION_SET: u8 = 4;
const SELECTION_INVALID: u8 = 5;

const NO_FORCE: i32 = 0;
const FORCE: i32 = 1;

const DWL_OFF: i32 = 0;
const DWL_ON: i32 = 1;

const DHL_OFF: i32 = 0;
const DHL_TOP: i32 = 1;
const DHL_BOTTOM: i32 = 2;

const MODE_KEYPAD: u32 = 1 << 0;
const MODE_CURSOR: u32 = 1 << 1;
const MODE_AUTOWRAP: u32 = 1 << 2;
const MODE_INSERT: u32 = 1 << 3;
const MODE_NEWLINE: u32 = 1 << 4;
const MODE_CURSOR_VISIBLE: u32 = 1 << 5;
const MODE_CURSOR_BLINK: u32 = 1 << 6;
const MODE_CURSOR_SHAPE_SHIFT: u32 = 7;
const MODE_CURSOR_SHAPE_MASK: u32 = 0x03 << 7;
const MODE_ALT_SCREEN: u32 = 1 << 9;
const MODE_ORIGIN: u32 = 1 << 10;
const MODE_SCREEN: u32 = 1 << 11;
const MODE_LEFTRIGHTMARGIN: u32 = 1 << 12;
const MODE_BRACKETPASTE: u32 = 1 << 13;
const MODE_REPORT_FOCUS: u32 = 1 << 14;
const MODE_THEME_UPDATES: u32 = 1 << 15;
const MODE_SYNCHRONIZED_OUTPUT: u32 = 1 << 16;
/// DECBKM (mode 67).
const MODE_BACKARROW: u32 = 1 << 17;
/// Mode 1035, which libghostty-vt sets by default.
const MODE_IGNORE_KEYPAD_WITH_NUMLOCK: u32 = 1 << 18;
/// Mode 1036, which libghostty-vt sets by default.
const MODE_ALT_ESC_PREFIX: u32 = 1 << 19;
/// Mode 1039.
const MODE_ALT_SENDS_ESCAPE: u32 = 1 << 20;
/// Mode 1007 (alternate scroll), off by default as in xterm (#549).
const MODE_ALT_SCROLL: u32 = 1 << 21;
/// Mode 1048 was set last rather than reset, which only DECRQM reports (#643).
const MODE_SAVE_CURSOR: u32 = 1 << 22;
/// Mode 45 (reverse wraparound).
const MODE_REVERSE_WRAP: u32 = 1 << 23;
/// Mode 1045 (extended reverse wraparound).
const MODE_REVERSE_WRAP_EXTENDED: u32 = 1 << 24;
/// Mode 40, which lets DECCOLM (mode 3) change the width, as in xterm (#644).
const MODE_ALLOW_DECCOLM: u32 = 1 << 25;
/// Mode 3 (DECCOLM): the terminal is 132 columns wide, whatever width the embedder gives it.
const MODE_132_COLUMNS: u32 = 1 << 26;
/// Mode 2048: in-band resize reports (#646).
const MODE_INBAND_RESIZE: u32 = 1 << 27;
/// Mode 2033: visibility reports (#645).
const MODE_VISIBILITY_REPORTS: u32 = 1 << 28;
/// Mode 9001: win32-input-mode, which only takes effect where the terminal opts in (#650).
const MODE_WIN32_INPUT: u32 = 1 << 29;

/// The width of the terminal in 132-column mode.
const DECCOLM_COLUMNS: i32 = 132;

pub(crate) const VT_MODE_UTF8: u32 = 1 << 0;

pub(crate) const CSI_ARG_MISSING: i32 = ((1u32 << 31) - 1) as i32;

/// Whether the DA1 reply includes the clipboard feature (52), as Neovim's `terminal_da_clipboard`
/// in `terminal.c`. Functional tests clear it through LuaJIT's FFI so that a program's OSC 52
/// detection falls back to XTGETTCAP. It is defined here because `terminal.rs` forbids unsafe
/// code; `AtomicI32` has the layout of the C `int` that the tests declare.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static terminal_da_clipboard: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(1);

pub struct VTermStateFallbacks {
    pub control: Option<fn(control: u8, user: Option<&mut TermId>) -> i32>,
    pub csi: Option<crate::vterm::parser::VTermCsiFn<TermId>>,
    pub osc: Option<crate::vterm::parser::VTermOscFn<TermId>>,
    pub dcs: Option<crate::vterm::parser::VTermDcsFn<TermId>>,
    pub apc: Option<crate::vterm::parser::VTermFragFn<TermId>>,
    pub pm: Option<crate::vterm::parser::VTermFragFn<TermId>>,
    pub sos: Option<crate::vterm::parser::VTermFragFn<TermId>>,
}

pub type VTermSelectionSetFn =
    fn(mask: VTermSelectionMask, frag: VTermStringFragment<'_>, user: Option<&mut TermId>) -> i32;

pub struct VTermSelectionCallbacks {
    pub set: Option<VTermSelectionSetFn>,
}

#[inline]
pub(crate) const fn csi_arg(a: i64) -> i32 {
    ((a as u32) & CSI_ARG_MASK_U32) as i32
}

#[inline]
pub(crate) const fn csi_arg_has_more(a: i64) -> bool {
    ((a as u32) & CSI_ARG_FLAG_MORE_U32) != 0
}

#[inline]
pub(crate) const fn csi_arg_is_missing(a: i64) -> bool {
    csi_arg(a) == CSI_ARG_MISSING
}

#[inline]
const fn csi_arg_or(a: i64, def: i32) -> i32 {
    if csi_arg_is_missing(a) {
        def
    } else {
        csi_arg(a)
    }
}

#[inline]
const fn csi_arg_count(a: i64) -> i32 {
    let v = csi_arg(a);
    if v == CSI_ARG_MISSING || v == 0 { 1 } else { v }
}

#[inline]
fn scrollregion_bottom(state: &VTermStateFull) -> i32 {
    if state.scrollregion_bottom > -1 {
        state.scrollregion_bottom
    } else {
        state.rows
    }
}

#[inline]
fn scrollregion_left(state: &VTermStateFull) -> i32 {
    if (state.mode & MODE_LEFTRIGHTMARGIN) != 0 {
        state.scrollregion_left
    } else {
        0
    }
}

#[inline]
fn scrollregion_right(state: &VTermStateFull) -> i32 {
    if (state.mode & MODE_LEFTRIGHTMARGIN) != 0 && state.scrollregion_right > -1 {
        state.scrollregion_right
    } else {
        state.cols
    }
}

#[inline]
fn rowwidth(state: &VTermStateFull, row: i32) -> i32 {
    if state.lineinfo_at(row as usize).doublewidth() != 0 {
        state.cols / 2
    } else {
        state.cols
    }
}

#[inline]
fn thisrowwidth(state: &VTermStateFull) -> i32 {
    rowwidth(state, state.pos.row)
}

/// The column after the last one that text, CUF and HT can reach from the cursor: the right margin,
/// or the row's edge once the cursor is right of the right margin, as in xterm's `dotext` and
/// libghostty-vt's `print` (#564). For HT and CHT right of the right margin, libghostty-vt's
/// `horizontalTab` leaves the cursor in place and xterm's `TabToNextStop` moves it back to the
/// right margin; the maintainer kept Nero's next tab stop.
#[inline]
fn cursor_right_limit(state: &VTermStateFull) -> i32 {
    let row_width = thisrowwidth(state);
    let right = scrollregion_right(state);
    if state.pos.col >= right {
        row_width
    } else {
        right.min(row_width)
    }
}

/// The first column that BS and CUB can reach from the cursor: the left margin, or column 0 while
/// the cursor is left of it, as in xterm's `CursorBack` and libghostty-vt's `cursorLeft` (#564).
#[inline]
fn cursor_left_limit(state: &VTermStateFull) -> i32 {
    let left = scrollregion_left(state);
    if state.pos.col >= left { left } else { 0 }
}

/// Whether BS and CUB wrap back to the previous row: mode 45 or 1045 with autowrap set.
#[inline]
fn reverse_wraps(state: &VTermStateFull) -> bool {
    (state.mode & MODE_AUTOWRAP) != 0
        && (state.mode & (MODE_REVERSE_WRAP | MODE_REVERSE_WRAP_EXTENDED)) != 0
}

/// Moves the cursor `count` columns left for BS and CUB with reverse wraparound, as
/// libghostty-vt's `cursorLeft` does, following xterm (#642). A pending wrap takes one of the
/// moves. From the left margin, mode 45 continues at the right margin of the row above if that row
/// wrapped into this one, and stops at the top margin; mode 1045 continues whether or not it
/// wrapped, and from the top margin at the bottom margin.
fn reverse_wrap_left(state: &mut VTermStateFull, mut count: i32) {
    let extended = (state.mode & MODE_REVERSE_WRAP_EXTENDED) != 0;
    if state.at_phantom != 0 {
        state.at_phantom = 0;
        count -= 1;
        if count <= 0 {
            return;
        }
    }

    let top = state.scrollregion_top;
    let bottom = scrollregion_bottom(state) - 1;
    let right = scrollregion_right(state) - 1;
    let left = cursor_left_limit(state);

    if !extended && state.pos.col == left && state.pos.row <= top {
        state.pos = VTermPos {
            row: top,
            col: left,
        };
        return;
    }

    loop {
        let amount = (state.pos.col - left).min(count);
        count -= amount;
        state.pos.col -= amount;
        if count == 0 {
            break;
        }

        if state.pos.row == top {
            if !extended {
                break;
            }
            state.pos = VTermPos {
                row: bottom,
                col: right,
            };
            count -= 1;
            // From here every cycle of the margins takes the same number of moves and ends where
            // it started, so skip whole cycles.
            count %= (bottom - top + 1) * (right - left + 1);
            continue;
        }

        // Above the top margin, row 0 has no row above it to wrap to.
        if state.pos.row == 0 {
            break;
        }

        if !extended && !state.lineinfo_at(state.pos.row as usize).continuation() {
            break;
        }

        state.pos = VTermPos {
            row: state.pos.row - 1,
            col: right,
        };
        count -= 1;
    }

    // A double-width row has half as many columns.
    state.pos.col = state.pos.col.min(thisrowwidth(state) - 1);
}

/// Moves the cursor to the left margin in origin mode or while it is inside the margins, and to
/// column 0 otherwise, as xterm's `CarriageReturn` does with its default `marginOptions`.
/// libghostty-vt also moves a cursor right of the right margin to the left margin; the maintainer
/// kept xterm's column 0 (#564).
fn carriage_return(state: &mut VTermStateFull) {
    let left = scrollregion_left(state);
    let inside = state.pos.col >= left && state.pos.col < scrollregion_right(state);
    state.pos.col = if (state.mode & MODE_ORIGIN) != 0 || inside {
        left
    } else {
        0
    };
}

/// The top row that CUU and CPL can reach from the cursor: the top margin, or row 0 while the
/// cursor is above it, as in xterm's `CursorUp` and libghostty-vt's `cursorUp` (#565).
#[inline]
fn cursor_up_limit(state: &VTermStateFull) -> i32 {
    if state.pos.row >= state.scrollregion_top {
        state.scrollregion_top
    } else {
        0
    }
}

/// The bottom row that CUD and CNL can reach from the cursor: the bottom margin, or the last row
/// while the cursor is below it, as in xterm's `CursorDown` and libghostty-vt's `cursorDown`
/// (#565).
#[inline]
fn cursor_down_limit(state: &VTermStateFull) -> i32 {
    let bottom = scrollregion_bottom(state) - 1;
    if state.pos.row <= bottom {
        bottom
    } else {
        state.rows - 1
    }
}

/// The cursor's position as CUP takes it: 1-based, and in origin mode relative to the top and left
/// margins, with a cursor above or left of them in row or column 1, as libghostty-vt's
/// `cursorPosForSet` gives it. CPR and DECXCPR report it (#801).
#[inline]
fn cursor_pos_for_set(state: &VTermStateFull) -> (i32, i32) {
    if (state.mode & MODE_ORIGIN) != 0 {
        (
            (state.pos.row - state.scrollregion_top).max(0) + 1,
            (state.pos.col - scrollregion_left(state)).max(0) + 1,
        )
    } else {
        (state.pos.row + 1, state.pos.col + 1)
    }
}

/// Moves the cursor to the nearest position within the top, bottom, left and right margins, as DEC
/// STD 070's DECRC does in origin mode, and returns whether its column changed (#802).
fn move_cursor_into_margins(state: &mut VTermStateFull) -> bool {
    let row = state
        .pos
        .row
        .clamp(state.scrollregion_top, scrollregion_bottom(state) - 1);
    let col = state
        .pos
        .col
        .clamp(scrollregion_left(state), scrollregion_right(state) - 1);
    let col_changed = col != state.pos.col;
    state.pos = VTermPos { row, col };
    col_changed
}

/// Moves the cursor to the 1-based `row` and `col`, where 0 is 1, as CUP does, and ends a pending
/// wrap, as libghostty-vt's `setCursorPos` does: in origin mode both are relative to the top and
/// left margins and stop at the bottom and right margins, and otherwise they stop at the screen's
/// edges (#748).
fn set_cursor_pos(state: &mut VTermStateFull, row: i32, col: i32) {
    let (top, left, bottom, right) = if (state.mode & MODE_ORIGIN) != 0 {
        (
            state.scrollregion_top,
            scrollregion_left(state),
            scrollregion_bottom(state),
            scrollregion_right(state),
        )
    } else {
        (0, 0, state.rows, state.cols)
    };
    state.pos.row = row.max(1).saturating_add(top).min(bottom) - 1;
    state.pos.col = col.max(1).saturating_add(left).min(right) - 1;
    state.at_phantom = 0;
}

#[inline]
fn set_mode_bit(mode: &mut u32, bit: u32, val: bool) {
    if val {
        *mode |= bit;
    } else {
        *mode &= !bit;
    }
}

#[inline]
fn get_cursor_shape(mode: u32) -> u32 {
    (mode >> MODE_CURSOR_SHAPE_SHIFT) & 0x03
}

#[inline]
fn set_cursor_shape(mode: &mut u32, shape: u32) {
    *mode = (*mode & !MODE_CURSOR_SHAPE_MASK) | ((shape & 0x03) << MODE_CURSOR_SHAPE_SHIFT);
}

#[inline]
fn tmp_selection_mask(state: &VTermStateFull) -> u16 {
    (state.tmp.words[0] & 0xffff) as u16
}

#[inline]
fn set_tmp_selection_mask(state: &mut VTermStateFull, mask: u16) {
    state.tmp.words[0] = (state.tmp.words[0] & !0xffff) | u32::from(mask);
}

#[inline]
fn tmp_selection_state(state: &VTermStateFull) -> u8 {
    ((state.tmp.words[0] >> 16) & 0xff) as u8
}

#[inline]
fn set_tmp_selection_state(state: &mut VTermStateFull, st: u8) {
    state.tmp.words[0] = (state.tmp.words[0] & !(0xff << 16)) | (u32::from(st) << 16);
}

#[inline]
fn tmp_selection_recvpartial(state: &VTermStateFull) -> u32 {
    state.tmp.words[1]
}

#[inline]
fn set_tmp_selection_recvpartial(state: &mut VTermStateFull, val: u32) {
    state.tmp.words[1] = val;
}

/// A write of the last column of `row` ends the row's wrap into the next row: the text that wrapped
/// there is gone, so the next row continues the row only if the text after the write wraps again
/// (`make_room_slow`), as in a terminal that keeps the wrap with the last cell, such as kitty or
/// Alacritty. A line feed or another cursor move keeps the wrap, as shells move the cursor down
/// a wrapped command line with LF. libghostty-vt keeps the row's wrap, so a program that rewrites
/// wrapped rows, as ConPTY does after a resize, would join them with the next row (#972). A write
/// over the column that a wrapped wide character skipped also makes it part of the line, as
/// libghostty-vt's `writeCell` replaces the spacer head (#592). Kept out of line, so that the
/// copies of `putglyph` in the print loops stay small.
#[cold]
#[inline(never)]
fn end_wrap_at_last_column(state: &VTermStateFull, row: i32) {
    end_wrap_into(state, row + 1);
}

/// Writes `schar`, `width` columns wide, at `pos`. `cut` says that characters of its cluster were
/// dropped because they didn't fit in the cell's text, which the cell keeps (#829).
// Inlined into the print loops, as it was before #592 made it larger.
#[inline(always)]
fn putglyph(state: &mut VTermStateFull, schar: Schar, width: i32, pos: VTermPos, cut: bool) {
    let li = state.lineinfo_at(pos.row as usize);
    let row_width = if li.doublewidth() != 0 {
        state.cols / 2
    } else {
        state.cols
    };
    if pos.col + width >= row_width {
        end_wrap_at_last_column(state, pos.row);
    }
    let flags = (state.protected_cell & 0x01) | (li.line_size() << 1) | (u32::from(cut) << 3);
    let mut info = VTermGlyphInfo {
        schar,
        width,
        flags,
    };

    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.putglyph
    {
        let _ = cb(&mut info, pos, state.screen_opt());
    }
}

fn updatecursor(state: &mut VTermStateFull, oldpos: &VTermPos, cancel_phantom: i32) {
    if state.pos.col == oldpos.col && state.pos.row == oldpos.row {
        return;
    }

    if cancel_phantom != 0 {
        state.at_phantom = 0;
    }

    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.movecursor
    {
        let visible = i32::from((state.mode & MODE_CURSOR_VISIBLE) != 0);
        let _ = cb(state.pos, *oldpos, visible, state.screen_opt());
    }
}

/// Whether a selective erase (`selective` nonzero) keeps the cell at `col` of `row`: a protected
/// one, or the column that a protected wide character skipped when it wrapped, which it writes in
/// its pen.
fn keeps_cell(state: &VTermStateFull, selective: i32, row: i32, col: i32) -> bool {
    selective != 0
        && state
            .screen
            .as_deref()
            .is_some_and(|screen| is_protected(screen, row, col))
}

fn erase(state: &mut VTermStateFull, rect: VTermRect, selective: i32) {
    if rect.end_col == state.cols {
        // Each row erased to its end no longer wraps into the next row, and the column that a
        // wrapped wide character skipped there is erased (#592). A selective erase that keeps the
        // row's last cell keeps the wrap, so protected text that goes on into the next row stays
        // one line, while with nothing protected it ends the wraps that the plain erase ends
        // (#891). A row erased whole no longer holds a row of a line that a resize cleared for a
        // shell that redraws its prompt, so it counts as a line of its own again (#981).
        let rows = state.rows;
        let cols = state.cols;
        state.with_lineinfo_mut(|lineinfo| {
            for row in rect.start_row.max(0)..rect.end_row.min(rows) {
                if rect.start_col <= 0 {
                    lineinfo[row as usize].set_broken_wrap(false);
                }
                let width = if lineinfo[row as usize].doublewidth() != 0 {
                    cols / 2
                } else {
                    cols
                };
                if keeps_cell(state, selective, row, width - 1) {
                    continue;
                }
                lineinfo[row as usize].set_spacer_head(false);
                if row + 1 < rows {
                    lineinfo[(row + 1) as usize].set_continuation(false);
                    lineinfo[(row + 1) as usize].set_broken_wrap(false);
                }
            }
        });
    }

    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.erase
    {
        let _ = cb(rect, selective, state.screen_opt());
    }
}

/// Ends the soft wrap into `row`, so it no longer continues the row above it. libghostty-vt does
/// this wherever an edit changes what follows a row, so that a resize doesn't join lines that were
/// never one line (`rowClearWrap`, #680). The column that a wrapped wide character skipped at the
/// end of the row above becomes an ordinary blank (#592). A wrap that a cleared prompt broke ends
/// too, so the row counts as a line of its own (#981).
fn end_wrap_into(state: &VTermStateFull, row: i32) {
    if (0..=state.rows).contains(&row) {
        state.with_lineinfo_mut(|lineinfo| {
            if let Some(info) = lineinfo.get_mut(row as usize) {
                info.set_continuation(false);
                info.set_broken_wrap(false);
            }
            if row > 0 {
                lineinfo[(row - 1) as usize].set_spacer_head(false);
            }
        });
    }
}

/// Before ECH, DCH or DECDC at `col` of `row`: an edit that starts at either side of a wide
/// character that wrapped from the row above into the row's first column makes the column that the
/// character skipped an ordinary blank, as libghostty-vt's `splitCellBoundary` does. The resize
/// then keeps that column (#592).
fn split_wrapped_wide(state: &VTermStateFull, row: i32, col: i32) {
    if col > 1
        || row < 1
        || row >= state.rows
        || !state.lineinfo_at(row as usize).continuation()
        || !state.lineinfo_at((row - 1) as usize).spacer_head()
    {
        return;
    }
    let wide_first = state
        .screen
        .as_deref()
        .and_then(|screen| screen.cell_ref(row, 1))
        .is_some_and(|cell| cell.schar == u32::MAX);
    if wide_first {
        state.with_lineinfo_mut(|lineinfo| lineinfo[(row - 1) as usize].set_spacer_head(false));
    }
}

/// After IL (`insert`) or DL of `count` rows in `rect`, from the cursor's row to the bottom of the
/// region, ends the wraps where rows that weren't adjacent became adjacent, as libghostty-vt's
/// `insertLines` and `deleteLines` do. It does so only without left and right margins (#680).
fn end_wraps_after_line_edit(state: &VTermStateFull, rect: VTermRect, count: i32, insert: bool) {
    if rect.start_col != 0 || rect.end_col != state.cols {
        return;
    }
    let rem = rect.end_row - rect.start_row;
    let count = count.min(rem);
    end_wrap_into(state, rect.start_row);
    if count < rem {
        end_wrap_into(
            state,
            rect.start_row + if insert { count } else { rem - count },
        );
    }
    end_wrap_into(state, rect.end_row);
}

/// Whether scrolling `rect` up moves whole rows off the top of the screen rather than out of a
/// region below it: into history on the main screen, or off the alternate screen when the region
/// is the whole screen. libghostty-vt's `index` and `scrollUp` then use `cursorScrollAbove`, which
/// keeps the wrap of the row that becomes the top one, since it continues the line that left
/// (#680, #683).
fn scrolls_above(state: &VTermStateFull, rect: VTermRect) -> bool {
    rect.start_row == 0
        && rect.start_col == 0
        && rect.end_col == state.cols
        && (state.bufidx() == BUFIDX_PRIMARY || rect.end_row == state.rows)
}

/// Erases the whole active screen, as modes 1047 and 1049 do when they switch screens, and DECCOLM.
/// As ED 2 does, it first moves the screen into history at a shell prompt, which only DECCOLM can
/// be at, and removes the rows' prompt marks, as libghostty-vt's `eraseDisplay` does (#690).
fn erase_screen(state: &mut VTermStateFull) {
    if at_prompt(state) {
        scroll_clear(state);
    }
    let rect = VTermRect {
        start_row: 0,
        end_row: state.rows,
        start_col: 0,
        end_col: state.cols,
    };
    erase(state, rect, 0);
    clear_prompt_marks(state, 0, state.rows);
}

/// DECCOLM while mode 40 allows it: makes the terminal 132 columns wide, or returns it to the
/// embedder's width, and erases the screen, makes every line single width, resets the margins and
/// moves the cursor home, as xterm's `srm_DECCOLM` and `set_column_mode()` do (#644). The screen
/// is erased before the resize, so that the resize neither pushes the erased rows into history nor
/// brings history rows back onto the screen. At a shell prompt the erase first moves the screen
/// into history, as libghostty-vt's `deccolm` does with the erase after its resize (#690).
fn set_column_mode(state: &mut VTermStateFull, wide: bool) {
    set_mode_bit(&mut state.mode, MODE_132_COLUMNS, wide);
    for row in 0..state.rows {
        set_lineinfo(state, row, FORCE, DWL_OFF, DHL_OFF);
    }
    erase_screen(state);
    state.scrollregion_top = 0;
    state.scrollregion_bottom = -1;
    state.scrollregion_left = 0;
    state.scrollregion_right = -1;
    let oldpos = state.pos;
    state.pos = VTermPos { row: 0, col: 0 };
    state.at_phantom = 0;
    let cols = if wide {
        DECCOLM_COLUMNS
    } else {
        state.requested_cols
    };
    if cols != state.cols {
        resize_grid(state, state.rows, cols);
    }
    updatecursor(state, &oldpos, 1);
}

fn vterm_state_new(vt: &mut VTerm) -> Box<VTermStateFull> {
    let rows = vt.rows;
    let cols = vt.cols;
    let mut state = Box::new(VTermStateFull {
        out: vt.out.clone(),
        screen: None,
        callbacks: None,
        fallbacks: None,
        rows,
        cols,
        requested_cols: cols,
        pos: VTermPos::default(),
        at_phantom: 0,
        scrollregion_top: 0,
        scrollregion_bottom: 0,
        scrollregion_left: 0,
        scrollregion_right: 0,
        tabstops: vec![0u8; (cols as usize).div_ceil(8)],
        lineinfos: std::rc::Rc::new(std::cell::RefCell::new([
            vec![VTermLineInfo::default(); rows as usize],
            vec![VTermLineInfo::default(); rows as usize],
        ])),
        scrolled_lineinfo: Default::default(),
        mouse_tracking: MouseTracking::None,
        mouse_format: MouseFormat::X10,
        saved_modes: SavedModes::default(),
        grapheme_buf: [0; 32],
        text_codepoints: None,
        grapheme_len: 0,
        grapheme_truncated: false,
        grapheme_last: 0,
        grapheme_state: 0,
        combine_width: 0,
        combine_pos: VTermPos { row: -1, col: 0 },
        combine_unwritten: false,
        mode: MODE_IGNORE_KEYPAD_WITH_NUMLOCK | MODE_ALT_ESC_PREFIX,
        encoding: Default::default(),
        encoding_utf8: Default::default(),
        gl_set: 0,
        gr_set: 0,
        gsingle_set: 0,
        pen: Default::default(),
        default_fg: Default::default(),
        default_bg: Default::default(),
        palette: Default::default(),
        palette_string: Vec::new(),
        termcap_request: Vec::new(),
        dynamic_colors: Default::default(),
        bold_is_highbright: 0,
        protected_cell: 0,
        default_cursor_shape: VTERM_PROP_CURSORSHAPE_BLOCK,
        default_cursor_blink: true,
        cursor_is_default: true,
        saved: Default::default(),
        inactive_pos: VTermPos::default(),
        tmp: Default::default(),
        selection: VTermStateSelection {
            callbacks: None,
            buffer: Vec::new(),
            names: Vec::new(),
        },
        semantic_prompt: SemanticPromptString::default(),
        semantic_cursor: SemanticCursor::default(),
        inactive_semantic_cursor: SemanticCursor::default(),
        prompt_redraw: PromptRedraw::Off,
        key_encoding_stacks: Default::default(),
        modify_other_keys: ModifyOtherKeys::Unset,
        modify_other_keys_mask: 0,
        visible: true,
    });

    vterm_state_newpen(&mut state);

    if let Some(utf8_enc) = vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'u') {
        state.encoding_utf8.init(utf8_enc);
    }

    state
}

fn scroll(state: &mut VTermStateFull, rect: VTermRect, mut downward: i32, mut rightward: i32) {
    if downward == 0 && rightward == 0 {
        return;
    }

    let rows = rect.end_row - rect.start_row;
    if downward > rows {
        downward = rows;
    } else if downward < -rows {
        downward = -rows;
    }

    let cols = rect.end_col - rect.start_col;
    if rightward > cols {
        rightward = cols;
    } else if rightward < -cols {
        rightward = -cols;
    }

    // Update lineinfo if full line
    if rect.start_col == 0 && rect.end_col == state.cols && rightward == 0 {
        let height = (rect.end_row - rect.start_row - downward.abs()) as usize;
        // Rows that a scroll at the top of the main screen moves off it go into history with their
        // prompt marks, as libghostty-vt's history rows keep theirs, and their wraps, as its rows
        // keep them in history. The screen pushes them after the line info below has moved (#756,
        // #765).
        let scrolled_lineinfo =
            (downward > 0 && rect.start_row == 0 && state.bufidx() == BUFIDX_PRIMARY)
                .then_some(&state.scrolled_lineinfo);
        state.with_lineinfo_mut(|lineinfo| {
            if downward > 0 {
                if let Some(scrolled_lineinfo) = scrolled_lineinfo {
                    let mut scrolled = scrolled_lineinfo.borrow_mut();
                    scrolled.clear();
                    scrolled.extend_from_slice(&lineinfo[..downward as usize]);
                }
                let src_start = (rect.start_row + downward) as usize;
                let dst_start = rect.start_row as usize;
                lineinfo.copy_within(src_start..src_start + height, dst_start);
                for row in (rect.end_row - downward)..rect.end_row {
                    lineinfo[row as usize] = VTermLineInfo::default();
                }
            } else {
                let src_start = rect.start_row as usize;
                let dst_start = (rect.start_row - downward) as usize;
                lineinfo.copy_within(src_start..src_start + height, dst_start);
                for row in rect.start_row..(rect.start_row - downward) {
                    lineinfo[row as usize] = VTermLineInfo::default();
                }
            }
        });
    } else {
        if rect.end_col == state.cols || (rightward == 0 && rect.start_col < 2) {
            // A partial move separates a column that a wrapped wide character skipped from the end
            // of its row, or from the character at the start of the next row, so the column
            // becomes an ordinary blank, as libghostty-vt's `rowWillBeShifted` makes it for each
            // row it moves between margins. Its `insertBlanks` and `deleteChars` replace the
            // column too when they shift the row's last column (#592).
            state.with_lineinfo_mut(|lineinfo| {
                for row in rect.start_row..rect.end_row {
                    lineinfo[row as usize].set_spacer_head(false);
                }
            });
        }
        if downward != 0 {
            combine_prompt_marks(state, rect, downward);
        }
    }

    let callbacks = state.callbacks;
    if let Some(cbs) = callbacks
        && let Some(cb) = cbs.scrollrect
        && cb(rect, downward, rightward, state.screen_opt()) != 0
    {
        return;
    }

    if let Some(cbs) = callbacks {
        vterm_scroll_rect(
            rect,
            downward,
            rightward,
            cbs.moverect,
            cbs.erase,
            state.screen_opt(),
        );
    }
}

/// After a scroll of `rect` between left and right margins, by `downward` rows: a row that
/// receives the cells of another keeps a prompt mark that either had, and a row the scroll
/// empties keeps its mark, since each keeps its cells outside the margins, as libghostty-vt's
/// `moveCells` and `clonePartialRowFrom` do (#690). It stays out of `scroll()`, which every
/// scrolling line feed and ICH, DCH, IL and DL run: inlined there on Windows, this rare case
/// doubled that function's code and stack frame and slowed those sequences by up to 13%.
#[cold]
#[inline(never)]
fn combine_prompt_marks(state: &VTermStateFull, rect: VTermRect, downward: i32) {
    let shift = downward.abs();
    if shift >= rect.end_row - rect.start_row {
        return;
    }
    state.with_lineinfo_mut(|lineinfo| {
        let mut combine = |dst: i32, src: i32| {
            let mark = lineinfo[dst as usize].prompt_mark();
            let src_mark = lineinfo[src as usize].prompt_mark();
            lineinfo[dst as usize].set_prompt_mark(mark.combine(src_mark));
        };
        // Each source is read before it receives cells itself.
        if downward > 0 {
            for row in rect.start_row..rect.end_row - shift {
                combine(row, row + shift);
            }
        } else {
            for row in (rect.start_row + shift..rect.end_row).rev() {
                combine(row, row - shift);
            }
        }
    });
}

/// Removes the prompt marks of rows `start..end`, as libghostty-vt's `clearRows` resets the rows
/// it erases unless it keeps protected cells (#690).
fn clear_prompt_marks(state: &VTermStateFull, start: i32, end: i32) {
    let end = end.min(state.rows);
    if start >= end {
        return;
    }
    state.with_lineinfo_mut(|lineinfo| {
        for info in &mut lineinfo[start.max(0) as usize..end as usize] {
            info.set_prompt_mark(PromptMark::None);
        }
    });
}

/// Whether an erase of the whole screen is at a shell prompt, so that it first moves the screen
/// into history, as libghostty-vt's `eraseDisplay` does for Ctrl-L at a prompt: on the primary
/// screen, with the cursor writing a prompt or input (OSC 133;A, N, P, B or I, until C or D),
/// when the last row with text, or a row below it, is marked as a prompt. Without a screen, every
/// row counts as having text, as in `scroll_clear_rows` (#690).
fn at_prompt(state: &VTermStateFull) -> bool {
    if state.semantic_cursor.content == SemanticContent::Output || state.bufidx() != BUFIDX_PRIMARY
    {
        return false;
    }
    let screen = state.screen.as_deref();
    for row in (0..state.rows).rev() {
        if state.lineinfo_at(row as usize).prompt_mark() != PromptMark::None {
            return true;
        }
        let has_text =
            screen.is_none_or(|screen| screen.row_cells(row).iter().any(|cell| cell.schar != 0));
        if has_text {
            return false;
        }
    }
    false
}

/// How many rows `CSI 22 J` moves into history: every row down to the last one that libghostty-vt's
/// `PageList.scrollClear` doesn't count as empty, which has text or a background color other than
/// the default. libghostty-vt also counts the column that a wide character skipped to wrap onto the
/// next row, but the row below then holds the character, which is text, unless an erase removed
/// it. Then the column is an ordinary blank, as after ECH (#975). Without a screen, every row
/// counts.
fn scroll_clear_rows(state: &VTermStateFull) -> i32 {
    let Some(screen) = state.screen.as_deref() else {
        return state.rows;
    };
    (0..state.rows)
        .rev()
        .find(|&row| {
            screen
                .row_cells(row)
                .iter()
                .any(|cell| cell.schar != 0 || !cell.pen.bg.is_default_bg())
        })
        .map_or(0, |row| row + 1)
}

/// `CSI 22 J`, a Kitty extension that libghostty-vt implements in `Screen.scrollClear`: moves the
/// rows down to the last one that isn't empty into history, as line feeds at the bottom of the
/// screen would, whatever the scroll region and margins are, and ends a pending wrap. The rows the
/// scroll adds are blank in the default colors, as the rows libghostty-vt's page list grows by,
/// not erased with the pen as a line feed's are. The cursor moves up with its row, or to the
/// top-left corner when its row went into history (#688), and in origin mode then to the nearest
/// position within the margins, where libghostty-vt can leave it above them (#802).
fn scroll_clear(state: &mut VTermStateFull) {
    let count = scroll_clear_rows(state);
    if count > 0 {
        let rect = VTermRect {
            start_row: 0,
            end_row: state.rows,
            start_col: 0,
            end_col: state.cols,
        };
        let blank = ScreenPen::plain(state.default_fg, state.default_bg);
        let pen = state
            .screen
            .as_deref_mut()
            .map(|screen| std::mem::replace(&mut screen.pen, blank));
        scroll(state, rect, count, 0);
        if let (Some(screen), Some(pen)) = (state.screen.as_deref_mut(), pen) {
            screen.pen = pen;
        }
        if state.pos.row >= count {
            state.pos.row -= count;
        } else {
            state.pos = VTermPos { row: 0, col: 0 };
        }
        if (state.mode & MODE_ORIGIN) != 0 {
            move_cursor_into_margins(state);
        }
    }
    state.at_phantom = 0;
}

/// Moves the cursor down a row, scrolling the region at its bottom margin. Returns whether it moved
/// the cursor or scrolled. It does neither on the screen's last row below the region (#695), or on
/// the bottom margin with the cursor outside the left and right margins, where it doesn't scroll,
/// as in xterm's `xtermIndex` and libghostty-vt's `index` (#687). Then, while the cursor writes a
/// prompt or input, it marks the cursor's row (#690).
fn linefeed(state: &mut VTermStateFull) -> bool {
    let moved = if state.pos.row == scrollregion_bottom(state) - 1 {
        if is_cursor_in_lr_margins(state) {
            let rect = VTermRect {
                start_row: state.scrollregion_top,
                end_row: scrollregion_bottom(state),
                start_col: scrollregion_left(state),
                end_col: scrollregion_right(state),
            };

            scroll(state, rect, 1, 0);
            // The row below the region no longer continues the row above it, and unless the rows
            // go above the region, the region's new top row no longer continues the row above the
            // region. libghostty-vt keeps both wraps, which joins lines when the terminal is
            // resized (#683).
            if scrolls_above(state, rect) {
                end_wrap_into(state, rect.end_row);
            } else {
                end_wraps_after_line_edit(state, rect, 1, false);
            }
            true
        } else {
            false
        }
    } else if state.pos.row < state.rows - 1 {
        state.pos.row += 1;
        true
    } else {
        false
    };
    if state.semantic_cursor.content != SemanticContent::Output {
        semantic_linefeed(state);
    }
    moved
}

/// The end of a line feed while the cursor writes a prompt or input, as in libghostty-vt's
/// `index`: input that OSC 133;I said ends at the end of the line becomes output; otherwise the
/// cursor's row, where the line feed moved it or left it, continues the prompt, for shells that
/// don't mark their continuation prompts (#690).
#[cold]
#[inline(never)]
fn semantic_linefeed(state: &mut VTermStateFull) {
    if state.semantic_cursor.clear_eol {
        state.semantic_cursor = SemanticCursor::default();
    } else {
        let row = state.pos.row as usize;
        state.with_lineinfo_mut(|lineinfo| lineinfo[row].set_prompt_mark(PromptMark::Continuation));
    }
}

#[inline]
fn set_col_tabstop(state: &mut VTermStateFull, col: i32) {
    let mask = 1u8 << (col & 7);
    state.tabstops[(col >> 3) as usize] |= mask;
}

#[inline]
fn clear_col_tabstop(state: &mut VTermStateFull, col: i32) {
    let mask = 1u8 << (col & 7);
    state.tabstops[(col >> 3) as usize] &= !mask;
}

#[inline]
fn is_col_tabstop(state: &VTermStateFull, col: i32) -> bool {
    let mask = 1u8 << (col & 7);
    (state.tabstops[(col >> 3) as usize] & mask) != 0
}

#[inline]
fn is_cursor_in_scrollregion(state: &VTermStateFull) -> bool {
    if state.pos.row < state.scrollregion_top || state.pos.row >= scrollregion_bottom(state) {
        return false;
    }
    is_cursor_in_lr_margins(state)
}

/// Whether the cursor is between the left and right margins, on any row. ICH and DCH need only
/// this, as in xterm's `InsertChar` and `DeleteChar` and libghostty-vt's `insertBlanks` and
/// `deleteChars` (#566).
#[inline]
fn is_cursor_in_lr_margins(state: &VTermStateFull) -> bool {
    state.pos.col >= scrollregion_left(state) && state.pos.col < scrollregion_right(state)
}

/// Inserts `count` blank columns at `col` in each row of the scrolling region, shifting the columns
/// from there to the right margin right, as DECIC does.
fn insert_columns(state: &mut VTermStateFull, col: i32, count: i32) {
    let rect = VTermRect {
        start_row: state.scrollregion_top,
        end_row: scrollregion_bottom(state),
        start_col: col,
        end_col: scrollregion_right(state),
    };
    scroll(state, rect, 0, -count);
}

/// Deletes `count` columns at `col` in each row of the scrolling region, shifting the columns from
/// there to the right margin left, as DECDC does, and ends each of those rows' wraps into the next
/// row (#680).
fn delete_columns(state: &mut VTermStateFull, col: i32, count: i32) {
    let rect = VTermRect {
        start_row: state.scrollregion_top,
        end_row: scrollregion_bottom(state),
        start_col: col,
        end_col: scrollregion_right(state),
    };
    for row in rect.start_row..rect.end_row {
        split_wrapped_wide(state, row, col);
    }
    scroll(state, rect, 0, count);
    for row in rect.start_row..rect.end_row {
        end_wrap_into(state, row + 1);
    }
}

/// DECBI (back index): on the left margin inside the scrolling region, inserts a blank column there,
/// as DECIC does; elsewhere moves the cursor a column left, unless it is in the first column. It
/// ends a pending wrap without wrapping, and doesn't reverse-wrap, as libghostty-vt's `backIndex`
/// does (#686).
fn back_index(state: &mut VTermStateFull) {
    state.at_phantom = 0;
    if state.pos.col == scrollregion_left(state) {
        if is_cursor_in_scrollregion(state) {
            insert_columns(state, state.pos.col, 1);
        }
    } else if state.pos.col > 0 {
        let oldpos = state.pos;
        state.pos.col -= 1;
        updatecursor(state, &oldpos, 1);
    }
}

/// DECFI (forward index): on the right margin inside the scrolling region, deletes the column at
/// the left margin, as DECDC there does; elsewhere moves the cursor a column right, unless it is in
/// the row's last column. It ends a pending wrap without wrapping, as libghostty-vt's
/// `forwardIndex` does (#686). A double-width row ends in its middle, as for CUF and in xterm, so
/// the cursor stops there and never reaches the right margin (#562).
fn forward_index(state: &mut VTermStateFull) {
    state.at_phantom = 0;
    if state.pos.col == scrollregion_right(state) - 1 {
        if is_cursor_in_scrollregion(state) {
            delete_columns(state, scrollregion_left(state), 1);
        }
    } else if state.pos.col < cursor_right_limit(state) - 1 {
        let oldpos = state.pos;
        state.pos.col += 1;
        updatecursor(state, &oldpos, 1);
    }
}

fn tab(state: &mut VTermStateFull, mut count: i32, direction: i32) {
    let right_limit = cursor_right_limit(state);
    // In origin mode, CBT stops at the left margin, as libghostty-vt's `horizontalTabBack` does
    // (#748).
    let left_limit = if (state.mode & MODE_ORIGIN) != 0 {
        scrollregion_left(state)
    } else {
        0
    };
    while count > 0 {
        if direction > 0 {
            if state.pos.col >= right_limit - 1 {
                return;
            }
            state.pos.col += 1;
        } else if direction < 0 {
            if state.pos.col <= left_limit {
                return;
            }
            state.pos.col -= 1;
        }

        if is_col_tabstop(state, state.pos.col) {
            count -= 1;
        }
    }
}

fn set_lineinfo(state: &mut VTermStateFull, row: i32, force: i32, dwl: i32, dhl: i32) {
    let oldinfo = state.lineinfo_at(row as usize);
    let mut info = oldinfo;

    if dwl == DWL_OFF {
        info.set_doublewidth(DWL_OFF as u32);
    } else if dwl == DWL_ON {
        info.set_doublewidth(DWL_ON as u32);
    }

    if dhl == DHL_OFF {
        info.set_doubleheight(DHL_OFF as u32);
    } else if dhl == DHL_TOP {
        info.set_doubleheight(DHL_TOP as u32);
    } else if dhl == DHL_BOTTOM {
        info.set_doubleheight(DHL_BOTTOM as u32);
    }

    if info.doublewidth() != oldinfo.doublewidth() {
        // The row's last column is no longer where its text ends, so it is no longer a column that
        // a wrapped wide character skipped (#592).
        info.set_spacer_head(false);
    }

    let cb_ok = state.callbacks.is_some_and(|cbs| {
        cbs.setlineinfo
            .is_some_and(|cb| cb(row, &info, &oldinfo, state.screen_opt()) != 0)
    });

    if cb_ok || force != 0 {
        state.set_lineinfo_at(row as usize, info);
    }
}

/// Whether `c` is a printable ASCII character, which takes one column and starts a cluster of its
/// own when another follows it.
#[inline(always)]
fn is_printable_ascii(c: u32) -> bool {
    (0x20..0x7f).contains(&c)
}

/// The grapheme-break state after a printable ASCII character, whatever came before it: the
/// character's boundary class is Other and it has no Indic conjunct break property, and
/// `grapheme_break_extended` keeps exactly those in the state.
const PRINTABLE_ASCII_GRAPHEME_STATE: i32 = UTF8PROC_BOUNDCLASS_OTHER as i32;

/// Whether `c`, whose properties `prop` gives, takes no column of its own, as libghostty-vt's
/// widths (uucode's `wcwidth`) measure it: a control, a surrogate, a line or paragraph separator,
/// a default ignorable character other than the soft hyphen, a combining mark (Mn, Me) or a Hangul
/// vowel or final consonant jamo, but not a prepended character. Such a character is kept only in
/// the cluster it continues (#581).
#[inline(always)]
fn takes_no_column(c: u32, prop: impl FnOnce() -> &'static utf8proc_property_t) -> bool {
    if c < 0x300 {
        // Below the combining marks only controls take no column; the soft hyphen takes one.
        return c < 0x20 || (0x7f..0xa0).contains(&c);
    }
    let prop = prop();
    let bc = prop.boundclass();
    bc != UTF8PROC_BOUNDCLASS_PREPEND
        && (prop.ignorable()
            // utf8proc marks only assigned characters ignorable. Unicode makes these unassigned
            // code points default ignorable too (DerivedCoreProperties.txt), as uucode does.
            || matches!(c, 0x2065 | 0xfff0..=0xfff8 | 0xe0000..=0xe0fff)
            || bc == UTF8PROC_BOUNDCLASS_V
            || bc == UTF8PROC_BOUNDCLASS_T
            || matches!(
                prop.category,
                UTF8PROC_CATEGORY_MN
                    | UTF8PROC_CATEGORY_ME
                    | UTF8PROC_CATEGORY_CC
                    | UTF8PROC_CATEGORY_CS
                    | UTF8PROC_CATEGORY_ZL
                    | UTF8PROC_CATEGORY_ZP
            ))
}

/// Whether the terminal gives a column to `c`, a character above U+00FF that the editor can't
/// print and draws as its code (`<ffff>`): U+070F, U+FFF9 to U+FFFB, U+FFFE and U+FFFF. A terminal
/// buffer draws such a character as one mark (#874).
pub(crate) fn unprintable_takes_column(c: i32) -> bool {
    c > 0xff && !takes_no_column(c as u32, || utf8proc_get_property(c))
}

/// Whether the character at `*i` continues the cluster that ends with `last`, given the
/// grapheme-break state `gstate` after `last`. A character that takes no column and doesn't
/// continue the cluster is skipped, so the character after it may still continue the cluster:
/// libghostty-vt drops such a character in grapheme cluster mode, which Neovim turns on, and
/// compares the next one with the cell before the cursor (#581). A character that starts a new
/// cluster leaves `gstate` at that start. As `utf_iscomposing()`, but each character's properties
/// are looked up once, for both questions.
#[inline(always)]
fn continues_cluster(codepoints: &[u32], i: &mut usize, last: u32, gstate: &mut i32) -> bool {
    while let Some(&c) = codepoints.get(*i) {
        let prop = utf8proc_get_property(c as i32);
        let mut next = *gstate;
        if !grapheme_break_stateful_to(last as i32, prop, &mut next)
            || arabic_combine(last as i32, c as i32)
        {
            *gstate = next;
            // A character that the editor can't print takes a cell of its own (#924), so a
            // character after a prepended one, U+070F, that takes a column starts a cluster.
            return utf_printable(last as i32)
                || utf8proc_get_property(last as i32).boundclass() != UTF8PROC_BOUNDCLASS_PREPEND
                || takes_no_column(c, || prop);
        }
        if !takes_no_column(c, || prop) {
            *gstate = next;
            return false;
        }
        *i += 1;
    }
    false
}

/// Calls `cell` with the bytes and the columns of each cell that the terminal gives `text` when a
/// program prints it from the start of a row: the clusters that `decode_and_print()` makes, each
/// as wide as the editor draws it, or one column if that is more than two (#924). A character that
/// takes no column and continues no cluster gets no column, as the terminal drops it. This measures
/// the text of a terminal line that the user changed with 'modifiable'.
pub(crate) fn text_cells(text: &[u8], mut cell: impl FnMut(usize, i32)) {
    let mut starts = Vec::new();
    let mut codepoints = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        starts.push(pos);
        codepoints.push(utf_slice2char(&text[pos..]) as u32);
        pos += utf_ptr2len_len(&text[pos..]).max(1);
    }
    starts.push(text.len());
    let mut gstate = GRAPHEME_STATE_INIT;
    let mut i = 0;
    while i < codepoints.len() {
        let start = i;
        let c = codepoints[i];
        if takes_no_column(c, || utf8proc_get_property(c as i32)) {
            i += 1;
            cell(starts[i] - starts[start], 0);
            continue;
        }
        loop {
            let last = codepoints[i];
            i += 1;
            if !continues_cluster(&codepoints, &mut i, last, &mut gstate) {
                break;
            }
        }
        let bytes = starts[i] - starts[start];
        let mut size = bytes as i32;
        let ci = utf_ptr2_str_char_info_len(&text[starts[start]..], size);
        let width = match utf_cluster_info_len(ci, &mut size).cells {
            cells @ 1..=2 => cells,
            _ => 1,
        };
        cell(bytes, width);
    }
}

/// The last cluster printed, which REP repeats, saved while a character extends the cluster of
/// another cell (#583).
struct PrintedCluster {
    buf: [u8; MAX_SCHAR_SIZE],
    len: usize,
    truncated: bool,
    last: u32,
    gstate: i32,
    width: i32,
    pos: VTermPos,
    unwritten: bool,
}

impl PrintedCluster {
    fn save(state: &VTermStateFull) -> Self {
        let len = state.grapheme_len.min(MAX_SCHAR_SIZE);
        let mut buf = [0u8; MAX_SCHAR_SIZE];
        buf[..len].copy_from_slice(&state.grapheme_buf[..len]);
        Self {
            buf,
            len,
            truncated: state.grapheme_truncated,
            last: state.grapheme_last,
            gstate: state.grapheme_state,
            width: state.combine_width,
            pos: state.combine_pos,
            unwritten: state.combine_unwritten,
        }
    }

    fn restore(&self, state: &mut VTermStateFull) {
        state.grapheme_buf[..self.len].copy_from_slice(&self.buf[..self.len]);
        state.grapheme_len = self.len;
        state.grapheme_truncated = self.truncated;
        state.grapheme_last = self.last;
        state.grapheme_state = self.gstate;
        state.combine_width = self.width;
        state.combine_pos = self.pos;
        state.combine_unwritten = self.unwritten;
    }
}

/// The cluster that `c`, the first character of a text run, continues, if any: its column, its
/// length in `grapheme_buf`, which then holds its text, the grapheme-break state after `c`, and
/// whether characters of it were dropped because they didn't fit (#819).
///
/// It is the cluster in the cell left of the cursor, or in the cell under the cursor while a wrap
/// is pending or, with autowrap off, in the last column when that cell has text, as
/// libghostty-vt's `print` finds it. The cell's text is read from the screen, not taken from the
/// last cluster printed, which the program may have erased or moved away from since (#583).
/// When the cell doesn't hold the last cluster printed, that cluster is saved in `printed` first:
/// REP repeats the last character printed, as libghostty-vt's `printRepeat` does, whichever
/// cell a combining mark joins. Whether the cell's cluster was cut is the cell's own, so it holds
/// for any cell, wherever scrolls, edits, resizes and history have moved it: a cluster that was
/// cut takes no more characters, so the cell keeps its start, and one that wasn't takes a
/// character that fits (#829).
///
/// A cluster that wasn't written, because it didn't fit with autowrap off, is the exception: a
/// character that continues it joins it while the cursor stays there, and isn't written either
/// (#585).
fn cluster_to_extend(
    state: &mut VTermStateFull,
    c: u32,
    printed: &mut Option<PrintedCluster>,
) -> Option<(i32, usize, i32, bool)> {
    let pos = state.pos;
    if state.combine_unwritten
        && pos.row == state.combine_pos.row
        && pos.col == state.combine_pos.col
    {
        let mut gstate = state.grapheme_state;
        return utf_iscomposing(state.grapheme_last as i32, c as i32, &mut gstate).then_some((
            pos.col,
            state.grapheme_len,
            gstate,
            state.grapheme_truncated,
        ));
    }
    if pos.col == 0 {
        return None;
    }
    let Some(screen) = state.screen.as_deref() else {
        return remembered_cluster_to_extend(state, c);
    };
    let has_text = |col: i32| {
        screen
            .cell_ref(pos.row, col)
            .is_some_and(|cell| cell.schar != 0)
    };
    let under_cursor = state.at_phantom != 0
        || ((state.mode & MODE_AUTOWRAP) == 0
            && pos.col == cursor_right_limit(state) - 1
            && has_text(pos.col));
    let mut col = if under_cursor { pos.col } else { pos.col - 1 };
    let mut sc = screen.cell_ref(pos.row, col)?.schar;
    // The second cell of a wide character holds no text; the character is in the first.
    if sc == u32::MAX && col > 0 {
        col -= 1;
        sc = screen.cell_ref(pos.row, col)?.schar;
    }
    if sc == 0 || sc == u32::MAX {
        return None;
    }
    // An ASCII character continues only a cluster that ends in a prepended character, so text
    // after a cell that holds one ASCII character needs no more than this look at the cell.
    if c < 0x80 && schar_get_ascii(sc) != 0 {
        return None;
    }
    let mut text = [0u8; MAX_SCHAR_SIZE];
    let len = schar_get_adv(&mut text, sc);
    let mut gstate = GRAPHEME_STATE_INIT;
    let mut last = utf_slice2char(&text[..len]);
    let mut off = utf_ptr2len_len(&text[..len]);
    while off < len {
        let next = utf_slice2char(&text[off..len]);
        utf_iscomposing(last, next, &mut gstate);
        last = next;
        off += utf_ptr2len_len(&text[off..len]);
    }
    if !utf_iscomposing(last, c as i32, &mut gstate) {
        return None;
    }
    // Only a cell that the character joins needs more than its text, so the flag is read here.
    let cut = screen.cell_ref(pos.row, col)?.pen.cut();
    let is_printed = pos.row == state.combine_pos.row
        && col == state.combine_pos.col
        && state.grapheme_buf[..state.grapheme_len] == text[..len];
    if !is_printed {
        *printed = Some(PrintedCluster::save(state));
    }
    state.grapheme_buf[..len].copy_from_slice(&text[..len]);
    Some((col, len, gstate, cut))
}

/// `cluster_to_extend` for a state without a screen, as in the state's own tests: the last
/// cluster printed stands for the text of the cells it was written to.
fn remembered_cluster_to_extend(state: &VTermStateFull, c: u32) -> Option<(i32, usize, i32, bool)> {
    let pos = state.pos;
    let start = state.combine_pos.col;
    let covers = |col: i32| {
        pos.row == state.combine_pos.row && col >= start && col < start + state.combine_width.max(1)
    };
    let under_cursor = state.at_phantom != 0
        || ((state.mode & MODE_AUTOWRAP) == 0
            && pos.col == cursor_right_limit(state) - 1
            && covers(pos.col));
    if !covers(if under_cursor { pos.col } else { pos.col - 1 }) {
        return None;
    }
    let mut gstate = state.grapheme_state;
    utf_iscomposing(state.grapheme_last as i32, c as i32, &mut gstate).then_some((
        start,
        state.grapheme_len,
        gstate,
        state.grapheme_truncated,
    ))
}

/// Prints U+FFFD for a UTF-8 sequence that a control character cuts short, before the control
/// takes effect. libghostty-vt's decoder replaces the sequence and then handles the byte that
/// ended it, so the U+FFFD is where the sequence was: before a line feed, a tab or an escape
/// sequence, not after it (#820).
pub(crate) fn vterm_state_end_utf8_sequence(state: &mut VTermStateFull) {
    if state.encoding_utf8.end_sequence() {
        on_text("\u{FFFD}".as_bytes(), Some(state));
    }
}

/// The most characters that one `on_text()` call decodes, which is a row of most terminals. A
/// longer run takes more calls, each continuing the cluster that the last one cut (#837).
pub(crate) const TEXT_CODEPOINTS: usize = 256;

fn on_text(bytes: &[u8], state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    // Safe Rust clears a new array, and clearing one for each run of text slowed output with
    // short runs, as between color changes (#837). The state keeps the array between calls
    // instead, as libvterm kept its `tmpbuffer`, and lends it to the decoding; only the
    // characters decoded into it are read (#896).
    let mut codepoints = state
        .text_codepoints
        .take()
        .unwrap_or_else(|| Box::new([0; TEXT_CODEPOINTS]));
    let eaten = decode_and_print(bytes, state, &mut codepoints);
    state.text_codepoints = Some(codepoints);
    eaten
}

#[inline(always)]
fn decode_and_print(
    bytes: &[u8],
    state: &mut VTermStateFull,
    codepoints: &mut [u32; TEXT_CODEPOINTS],
) -> i32 {
    let oldpos = state.pos;

    let maxpoints = codepoints.len();

    let mut npoints: i32 = 0;
    let mut eaten: usize = 0;

    let cp_limit = if state.gsingle_set != 0 { 1 } else { maxpoints };
    if (state.vt_mode() & VT_MODE_UTF8) != 0 {
        // In UTF-8 mode every byte is UTF-8. The set in effect, a single shift's or GL's, then
        // maps the characters it covers, whatever text comes before them, as in libghostty-vt.
        // A decoder chosen for the whole run by its first byte left the ASCII after a non-ASCII
        // character unmapped, and gave a non-ASCII character's bytes to a single shift's set
        // (#831).
        let set = if state.gsingle_set != 0 {
            state.gsingle_set
        } else {
            state.gl_set
        };
        let set = state.encoding[set as usize].enc;
        state
            .encoding_utf8
            .decode(&mut codepoints[..cp_limit], &mut npoints, bytes, &mut eaten);
        if let Some(set) = set
            && !matches!(set, VTermEncoding::Utf8 | VTermEncoding::UsAscii)
        {
            for cp in &mut codepoints[..npoints as usize] {
                *cp = set.translate(*cp);
            }
        }
    } else {
        let enc_idx = if state.gsingle_set != 0 {
            state.gsingle_set
        } else if (bytes.first().copied().unwrap_or(0) & 0x80) == 0 {
            state.gl_set
        } else {
            state.gr_set
        } as usize;
        let encoding = if state.encoding[enc_idx].enc != state.encoding_utf8.enc {
            &mut state.encoding[enc_idx]
        } else {
            &mut state.encoding_utf8
        };
        encoding.decode(&mut codepoints[..cp_limit], &mut npoints, bytes, &mut eaten);
    }

    if npoints == 0 {
        return eaten as i32;
    }

    if state.gsingle_set != 0 && npoints != 0 {
        state.gsingle_set = 0;
    }

    let mut i: usize = 0;
    let mut grapheme_state: i32 = GRAPHEME_STATE_INIT;
    let mut grapheme_len: usize = 0;
    let mut truncated = false;
    let mut recombine = false;
    let mut printed = None;

    let mut extended = None;
    while i < npoints as usize {
        extended = cluster_to_extend(state, codepoints[i], &mut printed);
        // A character that takes no column and continues no cluster is dropped, as libghostty-vt
        // drops one that has no cell to attach to (#583) or that starts a cluster (#581). The
        // character after it may still continue the cluster left of the cursor.
        let c = codepoints[i];
        if extended.is_some() || !takes_no_column(c, || utf8proc_get_property(c as i32)) {
            break;
        }
        i += 1;
    }
    if let Some((col, len, gstate, cut)) = extended {
        grapheme_len = len;
        grapheme_state = gstate;
        truncated = cut;
        state.pos.col = col;
        state.at_phantom = 0;
        recombine = true;
    }

    // The limit changes only when the cursor moves to another row, so it is computed again only
    // after a wrap, as in libghostty-vt's `print`.
    let mut right_limit = cursor_right_limit(state);
    let codepoints = &codepoints[..npoints as usize];
    while i < codepoints.len() {
        // A printable ASCII character before another one is a cluster of its own, one column
        // wide, which the general path below finds by looking up both characters' properties and
        // measuring the cluster: their boundary class, Other, allows a break between them, and
        // `ascii2cells()` gives the character one cell. Writing it directly skips that work. The
        // last character of the run takes the general path, which records the cluster that REP
        // repeats and that the next run's combining characters may join.
        if grapheme_len == 0
            && is_printable_ascii(codepoints[i])
            && codepoints
                .get(i + 1)
                .is_some_and(|&c| is_printable_ascii(c))
        {
            // The general path leaves the state after the next character, where its cluster
            // starts.
            grapheme_state = PRINTABLE_ASCII_GRAPHEME_STATE;
            let written = put_ascii_run(state, codepoints, i, right_limit);
            if written > 0 {
                i += written;
                continue;
            }
            if make_room(state, 1, false, &mut right_limit) {
                putglyph(
                    state,
                    schar_from_ascii(codepoints[i] as u8),
                    1,
                    state.pos,
                    false,
                );
            }
            i += 1;
            advance_cursor(state, 1, right_limit);
            continue;
        }
        let mut last;
        loop {
            // A character joins the cluster if it fits in a cell's text, MAX_SCHAR_SIZE - 1
            // bytes, whatever its length (#819). Once one doesn't fit, the rest of the cluster is
            // dropped, so the cell keeps its start, as Neovim's `cell_text()` describes its cut
            // of libghostty-vt's text. Up to 25 bytes even a 6-byte form fits, and the cluster
            // can't have been cut. The decoder gives at most 4 bytes (#820), but the cell's text
            // stays within its buffer without relying on that (#828).
            if grapheme_len <= MAX_SCHAR_SIZE - 7
                || (!truncated
                    && grapheme_len + (utf_char2len(codepoints[i] as i32) as usize)
                        < MAX_SCHAR_SIZE)
            {
                grapheme_len += utf_char2slice(
                    codepoints[i] as i32,
                    &mut state.grapheme_buf[grapheme_len..],
                );
            } else {
                truncated = true;
            }
            last = codepoints[i];
            i += 1;
            if !continues_cluster(codepoints, &mut i, last, &mut grapheme_state) {
                break;
            }
        }

        let mut scratch = grapheme_len as i32;
        let ci = utf_ptr2_str_char_info_len(&state.grapheme_buf, scratch);
        // The cells are the editor's, with 'ambiwidth' and setcellwidths(), so that the window
        // shows the terminal's grid (#835).
        //
        // A character that the editor can't print is drawn as its code, like `<ffff>`, wider than
        // any character's cells. It takes one cell, as in libghostty-vt, in libvterm's own width
        // table for U+FFFF and in glibc's `wcwidth()` for U+FFF9 and U+070F, so that the program
        // and the terminal agree where the text after it goes (#924).
        let width = match utf_cluster_info_len(ci, &mut scratch).cells {
            cells @ 0..=2 => cells,
            _ => 1,
        };

        let (cells, written) = make_room_for(state, width, recombine, &mut right_limit);
        if written {
            let sc = if cells == width {
                schar_from_bytes(&state.grapheme_buf[..grapheme_len])
            } else {
                0
            };
            putglyph(state, sc, cells, state.pos, truncated && sc != 0);
        }

        if i == codepoints.len()
            && recombine
            && let Some(printed) = &printed
        {
            // The run extended another cell's cluster and printed nothing after it.
            printed.restore(state);
        } else if i == codepoints.len() {
            state.grapheme_len = grapheme_len;
            state.grapheme_truncated = truncated;
            state.grapheme_last = last;
            state.grapheme_state = grapheme_state;
            state.combine_width = width;
            state.combine_pos = state.pos;
            state.combine_unwritten = !written;
        } else {
            grapheme_len = 0;
            truncated = false;
            recombine = false;
        }

        advance_cursor(state, cells, right_limit);
    }

    updatecursor(state, &oldpos, 0);

    eaten as i32
}

/// Writes the printable ASCII characters from `codepoints[i]` on that the loop in `on_text` would
/// write one at a time, each one followed by another, with one call to the screen, and moves the
/// cursor past them (#880). It stops before the last column that the cursor can reach, so no
/// character it writes wraps, sets a pending wrap or reaches the row's last column, where
/// `putglyph` ends the row's wrap. Returns how many characters it wrote: none while a wrap is
/// pending or insert mode is on, or when the screen asks for a `putglyph` call per character.
#[inline]
fn put_ascii_run(
    state: &mut VTermStateFull,
    codepoints: &[u32],
    i: usize,
    right_limit: i32,
) -> usize {
    let Some(put_ascii) = state.callbacks.and_then(|cbs| cbs.put_ascii) else {
        return 0;
    };
    if state.at_phantom != 0 || (state.mode & MODE_INSERT) != 0 {
        return 0;
    }
    let room = (right_limit - 1 - state.pos.col).max(0) as usize;
    let after = &codepoints[i + 1..];
    let n = printable_ascii_len(&after[..room.min(after.len())]);
    if n == 0 {
        return 0;
    }
    let pos = state.pos;
    let li = state.lineinfo_at(pos.row as usize);
    let info = VTermGlyphInfo {
        schar: 0,
        width: 1,
        flags: (state.protected_cell & 0x01) | (li.line_size() << 1),
    };
    if !put_ascii(&codepoints[i..i + n], &info, pos, state.screen_opt()) {
        return 0;
    }
    state.pos.col += n as i32;
    n
}

/// Whether a cluster `width` columns wide fits between the left margin and `right_limit`. Only a
/// row one column wide is too narrow for a wide one: margins are at least two columns apart, a
/// resize resets them, and DECLRMM makes every line single width.
#[inline]
fn fits_between_margins(state: &VTermStateFull, width: i32, right_limit: i32) -> bool {
    width <= 1 || right_limit - scrollregion_left(state) >= width
}

/// Whether a cluster `width` columns wide fits at the cursor, with no wrap pending.
#[inline(always)]
fn fits_at_cursor(state: &VTermStateFull, width: i32, right_limit: i32) -> bool {
    state.at_phantom == 0 && state.pos.col + width <= right_limit
}

/// Makes room for a cluster `width` columns wide, as `make_room` does, and returns the columns it
/// takes, and whether to write it: `width`, unless `make_room_for_wide` makes it one.
#[inline(always)]
fn make_room_for(
    state: &mut VTermStateFull,
    width: i32,
    recombine: bool,
    right_limit: &mut i32,
) -> (i32, bool) {
    if fits_at_cursor(state, width, *right_limit) && (state.mode & MODE_INSERT) == 0 {
        return (width, true);
    }
    make_room_for_slow(state, width, recombine, right_limit)
}

#[cold]
#[inline(never)]
fn make_room_for_slow(
    state: &mut VTermStateFull,
    width: i32,
    recombine: bool,
    right_limit: &mut i32,
) -> (i32, bool) {
    if width > 1 && !fits_at_cursor(state, width, *right_limit) {
        return make_room_for_wide(state, width, recombine, right_limit);
    }
    (width, make_room_slow(state, width, recombine, right_limit))
}

/// Makes room for a cluster `width` columns wide that doesn't fit at the cursor, as `make_room`
/// does, and returns the columns it takes, and whether to write it. A wide cluster that can't fit
/// between the left margin and the right limit, in a terminal one column wide or a double-width
/// line of a terminal two columns wide, takes one column, which is written blank, without first
/// skipping the column; the cursor then moves on as after any character, as libghostty-vt's
/// `print` does. The limit is the one after a pending wrap. Writing the cluster in two columns
/// would put its second column past the row (#910).
#[cold]
#[inline(never)]
fn make_room_for_wide(
    state: &mut VTermStateFull,
    width: i32,
    recombine: bool,
    right_limit: &mut i32,
) -> (i32, bool) {
    let wraps_first = state.at_phantom != 0 && (state.mode & MODE_AUTOWRAP) != 0;
    let cells = if wraps_first || fits_between_margins(state, width, *right_limit) {
        width
    } else {
        1
    };
    let written = make_room(state, cells, recombine, right_limit);
    if written && !fits_between_margins(state, cells, *right_limit) {
        (1, written)
    } else {
        (cells, written)
    }
}

/// Prepares the cursor for a cluster `width` columns wide, as printed text does: wraps it to the
/// next row, and shifts the row in insert mode unless the cluster replaces the one it extends.
/// Returns false when the cluster doesn't fit and autowrap is off, so it is not written.
/// `right_limit` is the cursor's right limit, updated after a wrap.
#[inline(always)]
fn make_room(
    state: &mut VTermStateFull,
    width: i32,
    recombine: bool,
    right_limit: &mut i32,
) -> bool {
    // Most characters fit at the cursor with insert mode off; keep that check inline on the
    // per-character path.
    if state.at_phantom == 0
        && state.pos.col + width <= *right_limit
        && (state.mode & MODE_INSERT) == 0
    {
        return true;
    }
    make_room_slow(state, width, recombine, right_limit)
}

fn make_room_slow(
    state: &mut VTermStateFull,
    width: i32,
    recombine: bool,
    right_limit: &mut i32,
) -> bool {
    if state.at_phantom != 0 || state.pos.col + width > *right_limit {
        if (state.mode & MODE_AUTOWRAP) != 0 {
            // Text wraps to the left margin. Only a wrap at the row's edge continues the row; one
            // at a right margin leaves unrelated text outside the margins on both rows, so it is
            // not a continuation, as in libghostty-vt's `printWrap` (#564). When the line feed
            // can't move the cursor, the text goes on over the same row, which then continues no
            // other row; libghostty-vt marks it as wrapping into the row below (#695).
            let continues_row = *right_limit == thisrowwidth(state);
            let skips_col = state.at_phantom == 0 && width > 1 && state.pos.col == *right_limit - 1;
            if skips_col {
                // A wide cluster that doesn't fit in the last column it can use skips that column.
                // The column is written empty in the current pen, so it doesn't keep an earlier
                // character, as libghostty-vt's `print` does (#570).
                putglyph(state, 0, 1, state.pos, false);
            }
            // At the screen's edge the skipped column is not part of the line, so a resize that
            // joins the rows drops it, as libghostty-vt drops its spacer head. A line feed that
            // scrolls the region only between margins moves the column away from the character,
            // which leaves it an ordinary blank (#592).
            let spacer_head = skips_col
                && *right_limit == state.cols
                && !(state.pos.row == scrollregion_bottom(state) - 1
                    && (scrollregion_left(state) > 0 || scrollregion_right(state) < state.cols));
            // A wrap doesn't end input that ends at the end of the line (OSC 133;I): the line feed
            // marks the new row as a prompt continuation unless the cursor writes output or such
            // input, and the cursor keeps writing what it wrote, as in libghostty-vt's
            // `printWrap` (#690).
            let semantic = state.semantic_cursor;
            // On a screen of one row the line feed moves the row to history, so it is marked
            // before; a line feed that leaves the cursor on the row takes the mark back (#903).
            let wrapped_row = state.pos.row as usize;
            if continues_row && spacer_head {
                state.with_lineinfo_mut(|li| li[wrapped_row].set_spacer_head(true));
            }
            let advanced = linefeed(state);
            state.semantic_cursor = semantic;
            state.pos.col = scrollregion_left(state);
            state.at_phantom = 0;
            if continues_row && advanced {
                let row = state.pos.row as usize;
                state.with_lineinfo_mut(|li| {
                    li[row].set_continuation(true);
                    li[row].set_broken_wrap(false);
                    if row > 0 {
                        li[row - 1].set_spacer_head(spacer_head);
                    }
                });
            } else if continues_row && spacer_head {
                state.with_lineinfo_mut(|li| li[wrapped_row].set_spacer_head(false));
            }
            *right_limit = cursor_right_limit(state);
        } else {
            // Without autowrap nothing wraps, as DECAWM defines and xterm's `dotext` and
            // libghostty-vt's `print` do: a pending wrap set before autowrap was turned off is
            // dropped, and a character that doesn't fit before the right limit is not written and
            // leaves the cursor where it is. It is still the last character received, so REP
            // repeats it and combining marks join it (#585).
            state.at_phantom = 0;
            if state.pos.col + width > *right_limit {
                return false;
            }
        }
    }

    if (state.mode & MODE_INSERT) != 0
        && !recombine
        && state.pos.col >= scrollregion_left(state)
        && state.pos.col < scrollregion_right(state)
    {
        // IRM shifts the text up to the right margin, and does nothing outside the margins, as
        // xterm's `InsertChar` and libghostty-vt's `insertBlanks` do (#564). It shifts by the
        // character's width, as both do (#568).
        let rect = VTermRect {
            start_row: state.pos.row,
            end_row: state.pos.row + 1,
            start_col: state.pos.col,
            end_col: scrollregion_right(state).min(thisrowwidth(state)),
        };
        scroll(state, rect, 0, -width);
    }
    true
}

/// Moves the cursor past a cluster `width` columns wide at the cursor, or sets the pending wrap
/// when the cluster reaches `right_limit` and autowrap is on.
#[inline]
fn advance_cursor(state: &mut VTermStateFull, width: i32, right_limit: i32) {
    if state.pos.col + width >= right_limit {
        reach_right_limit(state, width, right_limit);
    } else {
        state.pos.col += width;
    }
}

/// The part of `advance_cursor` for a cluster that reaches the right limit: once per row with
/// autowrap on, and for every character written in the last column with it off.
#[cold]
#[inline(never)]
fn reach_right_limit(state: &mut VTermStateFull, width: i32, right_limit: i32) {
    // A cluster that ends at the limit leaves the cursor on its last column, the second column of
    // a wide character, as xterm's `CursorForward` and libghostty-vt's `print` do (#586).
    if state.pos.col + width == right_limit {
        state.pos.col += (width - 1).max(0);
    }
    if (state.mode & MODE_AUTOWRAP) != 0 {
        state.at_phantom = 1;
    }
}

/// Sends the DA1 reply: a VT220 (62) with ANSI color (22) and, unless the tests clear
/// [`terminal_da_clipboard`], the clipboard (52), as in Neovim (#766).
fn send_primary_device_attributes(state: &mut VTermStateFull) {
    let reply: &[u8] = if terminal_da_clipboard.load(std::sync::atomic::Ordering::Relaxed) != 0 {
        b"?62;22;52c"
    } else {
        b"?62;22c"
    };
    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, reply);
}

fn on_control(control: u8, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    let oldpos = state.pos;

    match control {
        0x07 => {
            // BEL - ECMA-48 8.3.3
            if let Some(callbacks) = state.callbacks
                && let Some(cb) = callbacks.bell
            {
                let _ = cb(state.screen_opt());
            }
        }
        0x08 => {
            // BS - ECMA-48 8.3.5. It ends a pending wrap also when the cursor can't move, as
            // DEC STD 070, xterm's `CursorBack` and libghostty-vt's `cursorLeft` do (#739).
            if reverse_wraps(state) {
                reverse_wrap_left(state, 1);
            } else {
                if state.pos.col > cursor_left_limit(state) {
                    state.pos.col -= 1;
                }
                state.at_phantom = 0;
            }
        }
        0x09 => {
            // HT - ECMA-48 8.3.60
            tab(state, 1, 1);
        }
        0x0a..=0x0c => {
            // LF, VT, FF - ECMA-48 8.3.74. Each ends a pending wrap, also when the cursor stays on
            // its row, as DEC STD 070, xterm and libghostty-vt's `index` do (#698).
            state.at_phantom = 0;
            linefeed(state);
            if (state.mode & MODE_NEWLINE) != 0 {
                carriage_return(state);
            }
        }
        0x0d => {
            // CR - ECMA-48 8.3.15. It ends a pending wrap also when the cursor can't move, as
            // DEC STD 070, xterm's `CarriageReturn` and libghostty-vt's `carriageReturn` do (#739).
            state.at_phantom = 0;
            carriage_return(state);
        }
        0x0e => {
            // LS1 - ECMA-48 8.3.76
            state.gl_set = 1;
        }
        0x0f => {
            // LS0 - ECMA-48 8.3.75
            state.gl_set = 0;
        }
        0x84 => {
            // IND, which ends a pending wrap as LF does (#698).
            state.at_phantom = 0;
            linefeed(state);
        }
        0x85 => {
            // NEL - ECMA-48 8.3.86, which ends a pending wrap as LF does (#698).
            state.at_phantom = 0;
            linefeed(state);
            carriage_return(state);
        }
        0x88 => {
            // HTS - ECMA-48 8.3.62
            set_col_tabstop(state, state.pos.col);
        }
        0x8d => {
            // RI - ECMA-48 8.3.104. It ends a pending wrap whether or not the cursor moves, as
            // DEC STD 070 and xterm do; libghostty-vt keeps it when RI scrolls the region, which
            // is an intentional difference (#698). At the top of the region libghostty-vt scrolls
            // it as SD does, which ends the wraps around the moved rows (#680). Outside the left and
            // right margins it doesn't scroll, and the cursor stays on the top margin, as in
            // xterm's `RevIndex` and libghostty-vt's `reverseIndex` (#687).
            state.at_phantom = 0;
            if state.pos.row == state.scrollregion_top {
                if is_cursor_in_lr_margins(state) {
                    let rect = VTermRect {
                        start_row: state.scrollregion_top,
                        end_row: scrollregion_bottom(state),
                        start_col: scrollregion_left(state),
                        end_col: scrollregion_right(state),
                    };

                    scroll(state, rect, -1, 0);
                    end_wraps_after_line_edit(state, rect, 1, true);
                }
            } else if state.pos.row > 0 {
                state.pos.row -= 1;
            }
        }
        0x8e => {
            // SS2 - ECMA-48 8.3.141
            state.gsingle_set = 2;
        }
        0x8f => {
            // SS3 - ECMA-48 8.3.142
            state.gsingle_set = 3;
        }
        0x9a => {
            // DECID (`ESC Z`), the obsolete form of DA1, which xterm answers as DA1 also for the
            // C1 control and libghostty-vt for `ESC Z` (#766).
            send_primary_device_attributes(state);
        }
        _ => {
            if let Some(fallbacks) = state.fallbacks
                && let Some(cb) = fallbacks.control
                && cb(control, state.term_opt().as_mut()) != 0
            {
                return 1;
            }
            return 0;
        }
    }

    updatecursor(state, &oldpos, 1);

    1
}

#[inline]
fn settermprop_bool(state: &mut VTermStateFull, prop: VTermProp, v: i32) -> i32 {
    let mut val = VTermValue::Boolean(v);
    vterm_state_set_termprop(state, prop, &mut val)
}

#[inline]
fn settermprop_int(state: &mut VTermStateFull, prop: VTermProp, v: i32) -> i32 {
    let mut val = VTermValue::Number(v);
    vterm_state_set_termprop(state, prop, &mut val)
}

#[inline]
fn settermprop_string(
    state: &mut VTermStateFull,
    prop: VTermProp,
    frag: VTermStringFragment,
) -> i32 {
    let mut val = VTermValue::String(frag);
    vterm_state_set_termprop(state, prop, &mut val)
}

/// Selects the default cursor shape and blink, as DECSCUSR 0 does.
fn select_default_cursor(state: &mut VTermStateFull) {
    state.cursor_is_default = true;
    let blink = i32::from(state.default_cursor_blink);
    let _ = settermprop_bool(state, VTERM_PROP_CURSORBLINK, blink);
    let shape = state.default_cursor_shape;
    let _ = settermprop_int(state, VTERM_PROP_CURSORSHAPE, shape);
}

/// Selects an explicit cursor shape and blink, as DECSCUSR 1 to 6 do.
fn select_cursor(state: &mut VTermStateFull, shape: i32, blink: bool) {
    state.cursor_is_default = false;
    let _ = settermprop_bool(state, VTERM_PROP_CURSORBLINK, i32::from(blink));
    let _ = settermprop_int(state, VTERM_PROP_CURSORSHAPE, shape);
}

/// Sets the cursor shape and blink that DECSCUSR 0, RIS and DECSTR select. The cursor changes at
/// once only if it follows the defaults.
pub fn vterm_state_set_default_cursor(state: &mut VTermStateFull, shape: i32, blink: bool) {
    state.default_cursor_shape = shape;
    state.default_cursor_blink = blink;
    if state.cursor_is_default {
        select_default_cursor(state);
    }
}

/// DECSC (`save != 0`) and DECRC on the active screen. Like xterm and libghostty-vt, each screen
/// has its own saved cursor (#557), which holds the items that VT510 lists (#558).
fn savecursor(state: &mut VTermStateFull, save: i32) {
    let idx = state.bufidx();
    if save != 0 {
        state.saved[idx] = Some(VTermStateSaved {
            pos: state.pos,
            pen: state.pen,
            protected_cell: state.protected_cell,
            at_phantom: state.at_phantom,
            origin: (state.mode & MODE_ORIGIN) != 0,
            encoding: state.encoding,
            gl_set: state.gl_set,
            gr_set: state.gr_set,
            gsingle_set: state.gsingle_set,
        });
    } else {
        let oldpos = state.pos;

        if let Some(saved) = state.saved[idx] {
            vterm_state_restorepen(state, saved.pen);
            state.protected_cell = saved.protected_cell;
            set_mode_bit(&mut state.mode, MODE_ORIGIN, saved.origin);
            state.encoding = saved.encoding;
            state.gl_set = saved.gl_set;
            state.gr_set = saved.gr_set;
            state.gsingle_set = saved.gsingle_set;
            state.pos = saved.pos;
            state.at_phantom = saved.at_phantom;
        } else {
            vterm_state_resetpen(state);
            state.protected_cell = 0;
            set_mode_bit(&mut state.mode, MODE_ORIGIN, false);
            reset_charsets(state);
            state.pos = VTermPos { row: 0, col: 0 };
            state.at_phantom = 0;
        }

        if state.pos.row > state.rows - 1 {
            state.pos.row = state.rows - 1;
        }
        if state.pos.col > state.cols - 1 {
            state.pos.col = state.cols - 1;
        }
        // In origin mode, a position outside the margins becomes the nearest one inside them, as
        // DEC STD 070 specifies, so that the cursor never leaves them. A pending wrap ends if the
        // column changes, as after any other move. libghostty-vt restores the position outside the
        // margins, and xterm does above or left of them (#802).
        if (state.mode & MODE_ORIGIN) != 0 && move_cursor_into_margins(state) {
            state.at_phantom = 0;
        }

        // The restored wrap flag stands, so the cursor move doesn't cancel it.
        updatecursor(state, &oldpos, 0);
    }
}

/// DECALN (`ESC # 8`), as libghostty-vt's `decaln` does: turns off the attributes other than the
/// colors, resets the scroll region and the left and right margins, turns origin mode off, ends each
/// row's soft wrap and prompt mark (#690), fills the screen with `E`s and moves the cursor home,
/// which ends a pending wrap. The `E`s are unprotected and have no hyperlink; DECSCA protection and
/// the hyperlink stay for the text after them. As DEC STD 070 specifies, every row also becomes
/// single width; libghostty-vt has no double-width rows (#755).
fn decaln(state: &mut VTermStateFull) {
    let oldpos = state.pos;
    let (fg, bg, uri) = (state.pen.fg, state.pen.bg, state.pen.uri);
    vterm_state_resetpen(state);
    let mut fg = VTermValue::Color(fg);
    vterm_state_set_penattr(state, VTERM_ATTR_FOREGROUND, VTERM_VALUETYPE_COLOR, &mut fg);
    let mut bg = VTermValue::Color(bg);
    vterm_state_set_penattr(state, VTERM_ATTR_BACKGROUND, VTERM_VALUETYPE_COLOR, &mut bg);

    state.scrollregion_top = 0;
    state.scrollregion_bottom = -1;
    state.scrollregion_left = 0;
    state.scrollregion_right = -1;
    set_mode_bit(&mut state.mode, MODE_ORIGIN, false);

    for row in 0..state.rows {
        set_lineinfo(state, row, FORCE, DWL_OFF, DHL_OFF);
    }
    let rows = state.rows as usize;
    state.with_lineinfo_mut(|lineinfo| {
        for info in lineinfo.iter_mut().take(rows) {
            info.set_continuation(false);
            info.set_broken_wrap(false);
            info.set_prompt_mark(PromptMark::None);
        }
    });

    // Writing each row's last column also ends its wide-character padding (`putglyph`).
    let protected = std::mem::take(&mut state.protected_cell);
    let e = schar_from_ascii(b'E');
    for row in 0..state.rows {
        for col in 0..state.cols {
            putglyph(state, e, 1, VTermPos { row, col }, false);
        }
    }
    state.protected_cell = protected;
    if uri != 0 {
        let mut uri = VTermValue::Number(uri);
        vterm_state_set_penattr(state, VTERM_ATTR_URI, VTERM_VALUETYPE_INT, &mut uri);
    }

    state.pos = VTermPos { row: 0, col: 0 };
    // `updatecursor` keeps a pending wrap when the cursor was already home, on a 1-column screen.
    state.at_phantom = 0;
    updatecursor(state, &oldpos, 1);
}

/// Designates the default character set into G0 to G3, with G0 in GL and G1 in GR.
fn reset_charsets(state: &mut VTermStateFull) {
    let default_enc = if (state.vt_mode() & VT_MODE_UTF8) != 0 {
        vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'u')
    } else {
        vterm_lookup_encoding(VTermEncodingType::EncSingle94, b'B')
    }
    .unwrap();

    for enc_inst in &mut state.encoding {
        enc_inst.init(default_enc);
    }

    state.gl_set = 0;
    state.gr_set = 1;
    state.gsingle_set = 0;
}

fn on_escape(bytes: &[u8], state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    let len = bytes.len();
    match bytes.first().copied().unwrap_or(0) {
        b' ' => {
            if len != 2 {
                return 0;
            }
            match bytes[1] {
                // S7C1T and S8C1T. Output stays 7-bit, as in libghostty-vt: the terminal talks
                // UTF-8 to the program, where 8-bit C1 controls are malformed text (#544).
                b'F' | b'G' => {}
                _ => return 0,
            }
            2
        }
        b'#' => {
            if len != 2 {
                return 0;
            }
            match bytes[1] {
                b'3' => {
                    // DECDHL top
                    if (state.mode & MODE_LEFTRIGHTMARGIN) == 0 {
                        set_lineinfo(state, state.pos.row, NO_FORCE, DWL_ON, DHL_TOP);
                    }
                }
                b'4' => {
                    // DECDHL bottom
                    if (state.mode & MODE_LEFTRIGHTMARGIN) == 0 {
                        set_lineinfo(state, state.pos.row, NO_FORCE, DWL_ON, DHL_BOTTOM);
                    }
                }
                b'5' => {
                    // DECSWL
                    if (state.mode & MODE_LEFTRIGHTMARGIN) == 0 {
                        set_lineinfo(state, state.pos.row, NO_FORCE, DWL_OFF, DHL_OFF);
                    }
                }
                b'6' => {
                    // DECDWL
                    if (state.mode & MODE_LEFTRIGHTMARGIN) == 0 {
                        set_lineinfo(state, state.pos.row, NO_FORCE, DWL_ON, DHL_OFF);
                    }
                }
                b'8' => decaln(state),
                _ => return 0,
            }
            2
        }
        b'(' | b')' | b'*' | b'+' => {
            // SCS
            if len != 2 {
                return 0;
            }
            let setnum = (bytes[0] - 0x28) as usize;
            if let Some(newenc) = vterm_lookup_encoding(VTermEncodingType::EncSingle94, bytes[1]) {
                state.encoding[setnum].init(newenc);
            }
            2
        }
        b'6' => {
            back_index(state);
            1
        }
        b'7' => {
            // DECSC
            savecursor(state, 1);
            1
        }
        b'8' => {
            // DECRC
            savecursor(state, 0);
            1
        }
        b'9' => {
            forward_index(state);
            1
        }
        b'<' => 1,
        b'=' => {
            // DECKPAM
            state.mode |= MODE_KEYPAD;
            1
        }
        b'>' => {
            // DECKPNM
            state.mode &= !MODE_KEYPAD;
            1
        }
        b'c' => {
            // RIS - ECMA-48 8.3.105
            let oldpos = state.pos;
            vterm_state_reset(state, 1);
            // RIS returns the terminal to its power-up state, which has no history: like xterm and
            // libghostty-vt's `fullReset`, it discards the history and every row, after leaving
            // the alternate screen and erasing the screen. Creating a terminal resets it without
            // this (#556).
            if let Some(callbacks) = state.callbacks
                && let Some(cb) = callbacks.full_reset
            {
                let _ = cb(state.screen_opt());
            }
            if let Some(callbacks) = state.callbacks
                && let Some(cb) = callbacks.movecursor
            {
                let visible = i32::from((state.mode & MODE_CURSOR_VISIBLE) != 0);
                let _ = cb(state.pos, oldpos, visible, state.screen_opt());
            }
            1
        }
        b'n' => {
            // LS2 - ECMA-48 8.3.78
            state.gl_set = 2;
            1
        }
        b'o' => {
            // LS3 - ECMA-48 8.3.80
            state.gl_set = 3;
            1
        }
        b'~' => {
            // LS1R - ECMA-48 8.3.77
            state.gr_set = 1;
            1
        }
        b'}' => {
            // LS2R - ECMA-48 8.3.79
            state.gr_set = 2;
            1
        }
        b'|' => {
            // LS3R - ECMA-48 8.3.81
            state.gr_set = 3;
            1
        }
        _ => 0,
    }
}

fn set_mode(state: &mut VTermStateFull, num: i32, val: i32) {
    match num {
        4 => {
            // IRM - ECMA-48 7.2.10
            set_mode_bit(&mut state.mode, MODE_INSERT, val != 0);
        }
        20 => {
            // LNM - ANSI X3.4-1977
            set_mode_bit(&mut state.mode, MODE_NEWLINE, val != 0);
        }
        _ => {}
    }
}

fn set_dec_mode(state: &mut VTermStateFull, num: i32, val: i32) {
    match num {
        1 => {
            set_mode_bit(&mut state.mode, MODE_CURSOR, val != 0);
        }
        // DECCOLM takes effect only while mode 40 allows it, as in xterm and libghostty-vt (#644).
        3 => {
            if (state.mode & MODE_ALLOW_DECCOLM) != 0 {
                set_column_mode(state, val != 0);
            }
        }
        40 => {
            set_mode_bit(&mut state.mode, MODE_ALLOW_DECCOLM, val != 0);
        }
        5 => {
            let _ = settermprop_bool(state, VTERM_PROP_REVERSE, val);
        }
        6 => {
            let oldpos = state.pos;
            set_mode_bit(&mut state.mode, MODE_ORIGIN, val != 0);
            state.pos.row = if (state.mode & MODE_ORIGIN) != 0 {
                state.scrollregion_top
            } else {
                0
            };
            state.pos.col = if (state.mode & MODE_ORIGIN) != 0 {
                scrollregion_left(state)
            } else {
                0
            };
            updatecursor(state, &oldpos, 1);
        }
        7 => {
            set_mode_bit(&mut state.mode, MODE_AUTOWRAP, val != 0);
        }
        12 => {
            let _ = settermprop_bool(state, VTERM_PROP_CURSORBLINK, val);
        }
        25 => {
            let _ = settermprop_bool(state, VTERM_PROP_CURSORVISIBLE, val);
        }
        66 => {
            // DECNKM, the mode DECKPAM and DECKPNM set and reset
            set_mode_bit(&mut state.mode, MODE_KEYPAD, val != 0);
        }
        67 => {
            set_mode_bit(&mut state.mode, MODE_BACKARROW, val != 0);
        }
        69 => {
            set_mode_bit(&mut state.mode, MODE_LEFTRIGHTMARGIN, val != 0);
            if val != 0 {
                for row in 0..state.rows {
                    set_lineinfo(state, row, FORCE, DWL_OFF, DHL_OFF);
                }
            } else {
                // Resetting DECLRMM restores full-width margins, as in xterm and libghostty-vt
                // (#559).
                state.scrollregion_left = 0;
                state.scrollregion_right = -1;
            }
        }
        9 | 1000 | 1002 | 1003 => {
            // One tracking mode is selected; resetting any of them turns tracking off (#548).
            state.mouse_tracking = match (val != 0, num) {
                (false, _) => MouseTracking::None,
                (true, 9) => MouseTracking::X10,
                (true, 1000) => MouseTracking::Normal,
                (true, 1002) => MouseTracking::Button,
                (true, _) => MouseTracking::Any,
            };
        }
        1004 => {
            let _ = settermprop_bool(state, VTERM_PROP_FOCUSREPORT, val);
            set_mode_bit(&mut state.mode, MODE_REPORT_FOCUS, val != 0);
        }
        1005 | 1006 | 1015 => {
            // One format is selected; resetting another does nothing (#548).
            let format = match num {
                1005 => MouseFormat::Utf8,
                1006 => MouseFormat::Sgr,
                _ => MouseFormat::Urxvt,
            };
            if val != 0 {
                state.mouse_format = format;
            } else if state.mouse_format == format {
                state.mouse_format = MouseFormat::X10;
            }
        }
        1007 => {
            set_mode_bit(&mut state.mode, MODE_ALT_SCROLL, val != 0);
        }
        1035 => {
            set_mode_bit(&mut state.mode, MODE_IGNORE_KEYPAD_WITH_NUMLOCK, val != 0);
        }
        1036 => {
            set_mode_bit(&mut state.mode, MODE_ALT_ESC_PREFIX, val != 0);
        }
        1039 => {
            set_mode_bit(&mut state.mode, MODE_ALT_SENDS_ESCAPE, val != 0);
        }
        45 => {
            set_mode_bit(&mut state.mode, MODE_REVERSE_WRAP, val != 0);
        }
        1045 => {
            set_mode_bit(&mut state.mode, MODE_REVERSE_WRAP_EXTENDED, val != 0);
        }
        // Switch screens without saving the cursor or clearing either screen, as xterm and
        // libghostty-vt do (#641). The screen switched to takes what the cursor writes, as
        // libghostty-vt copies the cursor (#690).
        47 => {
            let from = state.bufidx();
            let _ = settermprop_bool(state, VTERM_PROP_ALTSCREEN, val);
            copy_semantic_cursor(state, from);
        }
        1047 => {
            // Clear the alternate screen when leaving it, not when entering it, as xterm and
            // libghostty-vt do (#652).
            if val == 0 && (state.mode & MODE_ALT_SCREEN) != 0 {
                erase_screen(state);
            }
            let from = state.bufidx();
            let _ = settermprop_bool(state, VTERM_PROP_ALTSCREEN, val);
            copy_semantic_cursor(state, from);
        }
        1048 => {
            set_mode_bit(&mut state.mode, MODE_SAVE_CURSOR, val != 0);
            savecursor(state, val);
        }
        1049 => {
            // Save on the screen that is active before switching, and restore after switching back
            // to the primary screen (#557). Only entering the alternate screen copies what the
            // cursor writes; the primary screen gets back its own (#690).
            if val != 0 {
                savecursor(state, 1);
                let from = state.bufidx();
                let _ = settermprop_bool(state, VTERM_PROP_ALTSCREEN, 1);
                if (state.mode & MODE_ALT_SCREEN) != 0 {
                    erase_screen(state);
                }
                copy_semantic_cursor(state, from);
            } else {
                let _ = settermprop_bool(state, VTERM_PROP_ALTSCREEN, 0);
                savecursor(state, 0);
            }
        }
        2004 => {
            set_mode_bit(&mut state.mode, MODE_BRACKETPASTE, val != 0);
        }
        2026 => {
            let _ = settermprop_bool(state, VTERM_PROP_SYNCOUTPUT, val);
        }
        2031 => {
            let _ = settermprop_bool(state, VTERM_PROP_THEMEUPDATES, val);
        }
        // Setting mode 2048 reports the size at once, also when it is already set, as the
        // in-band resize specification requires. Neovim reports only after a resize (#646).
        2048 => {
            set_mode_bit(&mut state.mode, MODE_INBAND_RESIZE, val != 0);
            vterm_state_report_size(state);
        }
        // Setting mode 2033 reports the visibility at once, also when it is already set, as the
        // visibility reports specification requires (#645).
        2033 => {
            set_mode_bit(&mut state.mode, MODE_VISIBILITY_REPORTS, val != 0);
            if val != 0 {
                push_visibility_report(state);
            }
        }
        9001 => set_mode_bit(&mut state.mode, MODE_WIN32_INPUT, val != 0),
        _ => {}
    }
}

/// Whether a DEC private mode that a program can set is set, as DECRQM reports it, or `None` for
/// any other mode. Win32-input-mode (9001) gives its own state, which DECRQM doesn't report.
fn dec_mode_is_set(state: &VTermStateFull, num: i32) -> Option<bool> {
    Some(match num {
        1 => (state.mode & MODE_CURSOR) != 0,
        3 => (state.mode & MODE_132_COLUMNS) != 0,
        40 => (state.mode & MODE_ALLOW_DECCOLM) != 0,
        5 => (state.mode & MODE_SCREEN) != 0,
        6 => (state.mode & MODE_ORIGIN) != 0,
        7 => (state.mode & MODE_AUTOWRAP) != 0,
        12 => (state.mode & MODE_CURSOR_BLINK) != 0,
        25 => (state.mode & MODE_CURSOR_VISIBLE) != 0,
        66 => (state.mode & MODE_KEYPAD) != 0,
        67 => (state.mode & MODE_BACKARROW) != 0,
        69 => (state.mode & MODE_LEFTRIGHTMARGIN) != 0,
        9 => state.mouse_tracking == MouseTracking::X10,
        1000 => state.mouse_tracking == MouseTracking::Normal,
        1002 => state.mouse_tracking == MouseTracking::Button,
        1003 => state.mouse_tracking == MouseTracking::Any,
        1004 => (state.mode & MODE_REPORT_FOCUS) != 0,
        1005 => state.mouse_format == MouseFormat::Utf8,
        1006 => state.mouse_format == MouseFormat::Sgr,
        1007 => (state.mode & MODE_ALT_SCROLL) != 0,
        1015 => state.mouse_format == MouseFormat::Urxvt,
        1035 => (state.mode & MODE_IGNORE_KEYPAD_WITH_NUMLOCK) != 0,
        1036 => (state.mode & MODE_ALT_ESC_PREFIX) != 0,
        1039 => (state.mode & MODE_ALT_SENDS_ESCAPE) != 0,
        45 => (state.mode & MODE_REVERSE_WRAP) != 0,
        1045 => (state.mode & MODE_REVERSE_WRAP_EXTENDED) != 0,
        1047 => (state.mode & MODE_ALT_SCREEN) != 0,
        // Whether 1048 was set last, as in libghostty-vt; DECSC doesn't set it (#643).
        1048 => (state.mode & MODE_SAVE_CURSOR) != 0,
        // Like 1047, whether the alternate screen is active, whichever mode switched to it, as in
        // xterm. Neovim reports each of 47, 1047 and 1049 as set from when that mode is set until
        // it is reset, whichever screen is active (#553, #641).
        47 | 1049 => (state.mode & MODE_ALT_SCREEN) != 0,
        2004 => (state.mode & MODE_BRACKETPASTE) != 0,
        2026 => (state.mode & MODE_SYNCHRONIZED_OUTPUT) != 0,
        2031 => (state.mode & MODE_THEME_UPDATES) != 0,
        2048 => (state.mode & MODE_INBAND_RESIZE) != 0,
        2033 => (state.mode & MODE_VISIBILITY_REPORTS) != 0,
        9001 => (state.mode & MODE_WIN32_INPUT) != 0,
        _ => return None,
    })
}

fn request_dec_mode(state: &mut VTermStateFull, num: i32) {
    // 1 set, 2 reset, 3 permanently set, 4 permanently reset, 0 not recognized.
    let reply = match num {
        // A program can't change these modes, and DECRQM says so: smooth scrolling (DECSCLM, 4),
        // erasing with the default background (DECECM, 117) and kitty paste events (5522) are
        // permanently reset, and key auto-repeat (DECARM, 8), which the host controls, is
        // permanently set. Neovim reports 4, 8, 5522 and 9001 set after `h`, while pastes and
        // keys still arrive as before (#647). Nero keeps win32-input-mode (9001), but it takes
        // effect only where `b:terminal_win32_input` opts in, which the terminal state can't see,
        // so it is still reported as permanently reset; ConPTY never asks (#650).
        4 | 117 | 5522 | 9001 => 4,
        8 => 3,
        // A grapheme cluster always takes one cell, as wide as Nvim draws it, so grapheme cluster
        // mode is permanently set. Neovim sets it by default and lets a program reset it, after
        // which libghostty-vt counts each character of a cluster separately while Nvim still draws
        // the whole cluster (#648).
        2027 => 3,
        _ => dec_mode_is_set(state, num).map_or(0, |set| 2 - u8::from(set)),
    };

    push_dec_mode_report(state, num, reply);
}

/// The DEC private modes that XTSAVE saves a value for, in the order of their bits in
/// `SavedModes::values`: those `dec_mode_is_set()` knows, except the mouse modes.
const SAVED_DEC_MODES: [i32; 28] = [
    1, 3, 5, 6, 7, 12, 25, 40, 45, 47, 66, 67, 69, 1004, 1007, 1035, 1036, 1039, 1045, 1047, 1048,
    1049, 2004, 2026, 2031, 2033, 2048, 9001,
];

fn saved_dec_mode_bit(num: i32) -> Option<u32> {
    SAVED_DEC_MODES
        .iter()
        .position(|&mode| mode == num)
        .map(|i| 1 << i)
}

/// What XTSAVE (`CSI ? Pm s`) saved, which XTRESTORE (`CSI ? Pm r`) restores: one value for each
/// mode, as xterm and libghostty-vt keep (#550). A mode that hasn't been saved since the last RIS
/// restores the value RIS gives it.
///
/// A program selects one mouse tracking mode and one format (#548), so the mouse modes save the
/// selection, in xterm's slots: 1000, 1002 and 1003 share one, as do 1005, 1006 and 1015, and 9
/// has its own. Restoring 1000 after `?1002h ?1000s ?1000h` selects 1002 again. libghostty-vt
/// saves each mode's own flag.
#[derive(Clone, Copy, Default)]
pub(crate) struct SavedModes {
    values: u32,
    x10_tracking: MouseTracking,
    tracking: MouseTracking,
    format: MouseFormat,
}

impl SavedModes {
    /// The modes as they are now, which RIS saves.
    fn current(state: &VTermStateFull) -> Self {
        let mut values = 0;
        for (i, &num) in SAVED_DEC_MODES.iter().enumerate() {
            if dec_mode_is_set(state, num) == Some(true) {
                values |= 1 << i;
            }
        }
        SavedModes {
            values,
            x10_tracking: state.mouse_tracking,
            tracking: state.mouse_tracking,
            format: state.mouse_format,
        }
    }
}

/// XTSAVE: saves each listed mode that a program can set and ignores the others. A sequence with a
/// colon in its parameters never gets here.
fn save_dec_modes(state: &mut VTermStateFull, args: &[i64]) {
    for &arg in args {
        if csi_arg_is_missing(arg) {
            continue;
        }
        let num = csi_arg(arg);
        match num {
            9 => state.saved_modes.x10_tracking = state.mouse_tracking,
            1000 | 1002 | 1003 => state.saved_modes.tracking = state.mouse_tracking,
            1005 | 1006 | 1015 => state.saved_modes.format = state.mouse_format,
            _ => {
                if let (Some(bit), Some(set)) =
                    (saved_dec_mode_bit(num), dec_mode_is_set(state, num))
                {
                    state.saved_modes.values = if set {
                        state.saved_modes.values | bit
                    } else {
                        state.saved_modes.values & !bit
                    };
                }
            }
        }
    }
}

/// XTRESTORE: sets or resets each listed mode to its saved value, with what DECSET or DECRST
/// does, as libghostty-vt's `setMode()` does for both. Restoring 1049 as set saves the cursor and
/// clears the alternate screen, and restoring 1048 saves or restores the cursor.
fn restore_dec_modes(state: &mut VTermStateFull, args: &[i64]) {
    for &arg in args {
        if csi_arg_is_missing(arg) {
            continue;
        }
        let num = csi_arg(arg);
        match num {
            9 => state.mouse_tracking = state.saved_modes.x10_tracking,
            1000 | 1002 | 1003 => state.mouse_tracking = state.saved_modes.tracking,
            1005 | 1006 | 1015 => state.mouse_format = state.saved_modes.format,
            _ => {
                if let Some(bit) = saved_dec_mode_bit(num) {
                    let set = (state.saved_modes.values & bit) != 0;
                    set_dec_mode(state, num, i32::from(set));
                }
            }
        }
    }
}

fn push_dec_mode_report(state: &mut VTermStateFull, num: i32, reply: u8) {
    let s = format!("?{num};{reply}$y");
    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
}

/// DECRQM for an ANSI mode (`CSI Ps $ p`), as libghostty-vt's `ModeState.getReport()` answers it
/// (#553).
fn request_ansi_mode(state: &mut VTermStateFull, num: u16) {
    // 1 set, 2 reset, 3 permanently set, 4 permanently reset, 0 not recognized.
    let reply = match num {
        4 => 2 - u8::from((state.mode & MODE_INSERT) != 0),
        20 => 2 - u8::from((state.mode & MODE_NEWLINE) != 0),
        // A program can neither lock the keyboard (KAM) nor turn on local echo (SRM): a lock looks
        // like a frozen terminal that typing can't recover, and echo would show typed text twice.
        // Neovim stores both settings without acting on them and reports them (#553).
        2 => 4,
        12 => 3,
        // Modes that xterm and libghostty-vt also report as permanently reset.
        1 | 5 | 7 | 10 | 11 | 13..=19 => 4,
        _ => 0,
    };
    let s = format!("{num};{reply}$y");
    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
}

fn request_version_string(state: &mut VTermStateFull) {
    let long_version = crate::version::long_version().to_string_lossy();
    vterm_push_output_str_bytes(
        state.vt(),
        C1_DCS,
        true,
        version_string(&long_version).as_bytes(),
    );
}

/// The XTVERSION reply: the product's name and the version that `--version` prints after it,
/// without its `v`, in the `name(version)` form of xterm and libvterm (#768).
fn version_string(long_version: &str) -> String {
    let version = long_version
        .split_once(' ')
        .map_or(long_version, |(_, v)| v);
    let version = version.strip_prefix('v').unwrap_or(version);
    format!(">|{}({version})", crate::branding::DISPLAY_NAME)
}

/// CSI parameters as libghostty-vt's parser (`src/terminal/Parser.zig`) passes them to the
/// handlers ported from it: a final parameter without digits is dropped, and other empty
/// parameters are 0. `on_csi()` has already ignored a sequence with a colon unless it is SGR, or
/// XTMODKEYS with a mask, whose sub-parameter follows the value here.
struct GhosttyCsiParams {
    values: [u16; CSI_ARGS_MAX],
    len: usize,
}

impl GhosttyCsiParams {
    fn new(args: &[i64]) -> Self {
        let args = match args.split_last() {
            Some((&last, rest)) if csi_arg_is_missing(last) => rest,
            _ => args,
        };
        let mut values = [0; CSI_ARGS_MAX];
        for (value, &arg) in values.iter_mut().zip(args) {
            if !csi_arg_is_missing(arg) {
                *value = u16::try_from(csi_arg(arg)).unwrap_or(u16::MAX);
            }
        }
        Self {
            values,
            len: args.len().min(CSI_ARGS_MAX),
        }
    }

    fn as_slice(&self) -> &[u16] {
        &self.values[..self.len]
    }
}

/// The Kitty keyboard flags of the active screen.
fn key_encoding_stack(state: &mut VTermStateFull) -> &mut VTermKeyEncodingStack {
    let idx = state.bufidx();
    &mut state.key_encoding_stacks[idx]
}

fn request_key_encoding_flags(state: &mut VTermStateFull) {
    let flags = key_encoding_stack(state).current();
    let s = format!("?{flags}u");
    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
}

// The Kitty keyboard commands follow libghostty-vt's `csiDispatch()` (`src/terminal/stream.zig`).

/// `CSI > flags u`. Parameters after the first are ignored, as DEC STD 070 §3.5.1.3 ignores
/// unimplemented parameters; libghostty-vt pushes 0 instead (#749).
fn push_key_encoding_flags(state: &mut VTermStateFull, params: &[u16]) {
    let flags = params.first().copied().unwrap_or(0);
    if let Ok(flags) = u8::try_from(flags)
        && flags <= KITTY_FLAGS_MAX
    {
        key_encoding_stack(state).push(flags);
    }
}

/// `CSI < n u`. Parameters after the first are ignored; libghostty-vt pops 1 instead (#749).
fn pop_key_encoding_flags(state: &mut VTermStateFull, params: &[u16]) {
    let n = params.first().copied().unwrap_or(1);
    key_encoding_stack(state).pop(usize::from(n));
}

/// `CSI = flags ; mode u`.
fn set_key_encoding_flags(state: &mut VTermStateFull, params: &[u16]) {
    let flags = params.first().copied().unwrap_or(0);
    let mode = match params.get(1).copied().unwrap_or(1) {
        1 => KittyFlagsSetMode::Set,
        2 => KittyFlagsSetMode::Or,
        3 => KittyFlagsSetMode::Not,
        _ => return,
    };
    if let Ok(flags) = u8::try_from(flags)
        && flags <= KITTY_FLAGS_MAX
    {
        key_encoding_stack(state).set(mode, flags);
    }
}

/// XTMODKEYS (`CSI > Pp ; Pv m`) for modifyOtherKeys (`Pp` 4), the only key modifier option that
/// Nero implements. A request for another resource leaves modifyOtherKeys unchanged, as in xterm;
/// libghostty-vt resets it for resources 0 to 2 (#786). `CSI > m` resets every resource, as
/// xterm's documentation specifies. Parameters after the second are ignored, as in xterm;
/// libghostty-vt ignores the sequence (#749). libghostty-vt encodes state 1 as the default; Nero
/// keeps it apart from the default (#657). xterm's manual defines states 0 to 3, and xterm 414
/// leaves the state unchanged for a larger value; libghostty-vt resets it for any value but 2
/// (#787). `mask` is the sub-parameter of the value (`CSI > 4 ; Pv : Pm m`), 0 without one, which
/// replaces the mask with the state, as in xterm; libghostty-vt has no mask (#775).
fn set_modify_key_format(state: &mut VTermStateFull, params: &[u16], mask: u16) {
    state.modify_other_keys = match &params[..params.len().min(2)] {
        [4, 1] => ModifyOtherKeys::One,
        [4, 2] => ModifyOtherKeys::Two,
        [4, 3] => ModifyOtherKeys::Three,
        [] | [4] | [4, 0] => ModifyOtherKeys::Unset,
        _ => return,
    };
    state.modify_other_keys_mask = mask;
}

/// The modifyOtherKeys report of XTQMODKEYS (`CSI ? 4 m`) and DECRQSS (`> 4 m`): the state that
/// the keys use, 0 without a request, as xterm reports it, with the mask as a sub-parameter where
/// one is set, as xterm 414 reports it (#775). libghostty-vt's `modifyOtherKeysReport()` reports 1
/// without a request, where Nero's keys differ from state 1 (#657, #788).
fn modify_other_keys_report(state: &VTermStateFull) -> Vec<u8> {
    let value = match state.modify_other_keys {
        ModifyOtherKeys::Unset => 0,
        ModifyOtherKeys::One => 1,
        ModifyOtherKeys::Two => 2,
        ModifyOtherKeys::Three => 3,
    };
    match state.modify_other_keys_mask {
        0 => format!(">4;{value}m"),
        mask => format!(">4;{value}:{mask}m"),
    }
    .into_bytes()
}

#[inline]
const fn leader(l: i32, b: i32) -> i32 {
    (l << 8) | b
}

#[inline]
const fn intermed(i: i32, b: i32) -> i32 {
    (i << 16) | b
}

/// A CSI sequence other than SGR with a colon in its parameters, which `on_csi()` ignores unless it
/// is XTMODKEYS with the modifier mask after its value, `CSI > Pp ; Pv : Pm m` (xterm's ctlseqs),
/// the only place where xterm accepts a sub-parameter (#775). Such a sequence is rare; handled here,
/// out of line, it leaves as it was the code that `on_csi()` runs for every sequence, where a test
/// within `on_csi()` made callgrind count 3 more instructions per sequence.
#[cold]
#[inline(never)]
fn on_csi_with_colon(
    leader_slice: &[u8],
    args: &[i64],
    intermed_slice: &[u8],
    command: u8,
    state: &mut VTermStateFull,
) -> i32 {
    if leader_slice == b">"
        && intermed_slice.is_empty()
        && command == b'm'
        && matches!(args, [resource, _, rest @ ..]
            if !csi_arg_has_more(*resource) && !rest.iter().any(|&arg| csi_arg_has_more(arg)))
    {
        let oldpos = state.pos;
        let params = GhosttyCsiParams::new(args);
        let mask = params.as_slice().get(2).copied().unwrap_or(0);
        set_modify_key_format(state, params.as_slice(), mask);
        end_csi(state, &oldpos, 1);
    }
    1
}

/// What `on_csi()` does after each sequence that it handles: it keeps the cursor within the screen
/// and reports a move. Unlike libvterm, it doesn't move the cursor into the margins in origin mode;
/// each sequence keeps to them as it defines, as in libghostty-vt and xterm (#748).
#[inline(always)]
fn end_csi(state: &mut VTermStateFull, oldpos: &VTermPos, cancel_phantom: i32) {
    let max_row = state.rows - 1;
    if state.pos.row < 0 {
        state.pos.row = 0;
    }
    if state.pos.row > max_row {
        state.pos.row = max_row;
    }
    let max_col = thisrowwidth(state) - 1;
    if state.pos.col < 0 {
        state.pos.col = 0;
    }
    if state.pos.col > max_col {
        state.pos.col = max_col;
    }

    updatecursor(state, oldpos, cancel_phantom);
}

fn on_csi(
    leader_slice: &[u8],
    args: &[i64],
    intermed_slice: &[u8],
    command: u8,
    state: Option<&mut VTermStateFull>,
) -> i32 {
    let state = state.unwrap();
    let argcount = args.len() as i32;
    let first_arg = args.first().copied().unwrap_or(CSI_ARG_MISSING as i64);
    let mut leader_byte: i32 = 0;
    let mut intermed_byte: i32 = 0;
    let mut cancel_phantom: i32 = 1;

    if !leader_slice.is_empty() {
        if leader_slice.len() > 1 {
            return 0;
        }
        match leader_slice[0] {
            b'?' | b'>' | b'<' | b'=' => {
                leader_byte = i32::from(leader_slice[0]);
            }
            _ => return 0,
        }
    }

    if !intermed_slice.is_empty() {
        if intermed_slice.len() > 1 {
            return 0;
        }
        match intermed_slice[0] {
            b' ' | b'!' | b'"' | b'$' | b'\'' => {
                intermed_byte = i32::from(intermed_slice[0]);
            }
            _ => return 0,
        }
    }

    // DEC STD 070 §3.5.3.1 reserves the colon: a sequence with one in its parameters is ignored
    // whole. Only SGR takes colon sub-parameters, from ITU T.416 and its extensions (#749), and
    // XTMODKEYS one (#775), which `on_csi_with_colon()` handles. The parser flags a parameter only
    // when another follows it, so the last one needs no check.
    let sgr = leader_slice.is_empty() && intermed_slice.is_empty() && command == b'm';
    if !sgr
        && args
            .split_last()
            .is_some_and(|(_, rest)| rest.iter().any(|&arg| csi_arg_has_more(arg)))
    {
        return on_csi_with_colon(leader_slice, args, intermed_slice, command, state);
    }

    let oldpos = state.pos;
    let cmd_val = (intermed_byte << 16) | (leader_byte << 8) | i32::from(command);

    const CMD_DECSED: i32 = leader(b'?' as i32, 0x4a);
    const CMD_DECSEL: i32 = leader(b'?' as i32, 0x4b);
    const CMD_DA2: i32 = leader(b'>' as i32, 0x63);
    const CMD_DA3: i32 = leader(b'=' as i32, 0x63);
    const CMD_DECSET: i32 = leader(b'?' as i32, 0x68);
    const CMD_DECRST: i32 = leader(b'?' as i32, 0x6c);
    const CMD_XTRESTORE: i32 = leader(b'?' as i32, 0x72);
    const CMD_XTSAVE: i32 = leader(b'?' as i32, 0x73);
    const CMD_XTQMODKEYS: i32 = leader(b'?' as i32, 0x6d);
    const CMD_XTMODKEYS: i32 = leader(b'>' as i32, 0x6d);
    const CMD_DECDSR: i32 = leader(b'?' as i32, 0x6e);
    const CMD_XTMODKEYS_DISABLE: i32 = leader(b'>' as i32, 0x6e);
    const CMD_DECSTR: i32 = intermed(b'!' as i32, 0x70);
    const CMD_DECRQM: i32 = leader(b'?' as i32, intermed(b'$' as i32, 0x70));
    const CMD_DECRQM_ANSI: i32 = intermed(b'$' as i32, 0x70);
    const CMD_XTVERSION: i32 = leader(b'>' as i32, 0x71);
    const CMD_DECSCUSR: i32 = intermed(b' ' as i32, 0x71);
    const CMD_DECSCA: i32 = intermed(b'"' as i32, 0x71);
    const CMD_KITTY_QUERY: i32 = leader(b'?' as i32, 0x75);
    const CMD_KITTY_PUSH: i32 = leader(b'>' as i32, 0x75);
    const CMD_KITTY_POP: i32 = leader(b'<' as i32, 0x75);
    const CMD_KITTY_SET: i32 = leader(b'=' as i32, 0x75);
    const CMD_DECIC: i32 = intermed(b'\'' as i32, 0x7d);
    const CMD_DECDC: i32 = intermed(b'\'' as i32, 0x7e);

    match cmd_val {
        0x40 => {
            // ICH - ECMA-48 8.3.64. Applies on any row; only the left and right margins limit it
            // (#566). When it takes effect it clears the pending wrap, as in DEC STD 070 and xterm
            // (#574).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_lr_margins(state) {
                let end_col = if (state.mode & MODE_LEFTRIGHTMARGIN) != 0 {
                    scrollregion_right(state)
                } else {
                    thisrowwidth(state)
                };
                let rect = VTermRect {
                    start_row: state.pos.row,
                    end_row: state.pos.row + 1,
                    start_col: state.pos.col,
                    end_col,
                };
                scroll(state, rect, 0, -count);
                state.at_phantom = 0;
            }
        }
        0x41 => {
            // CUU - ECMA-48 8.3.22. CUU stops at the top margin unless the cursor is above it
            // (#565).
            let count = csi_arg_count(first_arg);
            let min_row = cursor_up_limit(state);
            state.pos.row = (state.pos.row - count).max(min_row);
            state.at_phantom = 0;
        }
        0x42 => {
            // CUD - ECMA-48 8.3.19. CUD stops at the bottom margin unless the cursor is below it
            // (#565).
            let count = csi_arg_count(first_arg);
            let max_row = cursor_down_limit(state);
            state.pos.row = (state.pos.row + count).min(max_row);
            state.at_phantom = 0;
        }
        0x43 => {
            // CUF - ECMA-48 8.3.20. CUF stops at the right margin unless the cursor is right of it
            // (#564).
            let count = csi_arg_count(first_arg);
            let max_col = cursor_right_limit(state) - 1;
            state.pos.col = state.pos.col.saturating_add(count).min(max_col);
            state.at_phantom = 0;
        }
        0x44 => {
            // CUB - ECMA-48 8.3.18. CUB stops at the left margin unless the cursor is left of it
            // (#564).
            let count = csi_arg_count(first_arg);
            if reverse_wraps(state) {
                reverse_wrap_left(state, count);
            } else {
                let min_col = cursor_left_limit(state);
                state.pos.col = state.pos.col.saturating_sub(count).max(min_col);
            }
            state.at_phantom = 0;
        }
        0x45 => {
            // CNL - ECMA-48 8.3.12. CUD followed by CR, as in xterm and libghostty-vt (#565).
            let count = csi_arg_count(first_arg);
            let max_row = cursor_down_limit(state);
            state.pos.row = (state.pos.row + count).min(max_row);
            carriage_return(state);
            state.at_phantom = 0;
        }
        0x46 => {
            // CPL - ECMA-48 8.3.13. CUU followed by CR, as in xterm and libghostty-vt (#565).
            let count = csi_arg_count(first_arg);
            let min_row = cursor_up_limit(state);
            state.pos.row = (state.pos.row - count).max(min_row);
            carriage_return(state);
            state.at_phantom = 0;
        }
        0x47 => {
            // CHA - ECMA-48 8.3.9. In origin mode the column is relative to the left margin, as
            // for CUP, as in xterm and libghostty-vt (#800), and the row stays within the top and
            // bottom margins, as in libghostty-vt's `setCursorCol` (#748).
            let (row, _) = cursor_pos_for_set(state);
            set_cursor_pos(state, row, csi_arg_or(first_arg, 1));
        }
        0x48 => {
            // CUP - ECMA-48 8.3.21
            let row = csi_arg_or(first_arg, 1);
            let col = if argcount < 2 || csi_arg_is_missing(args[1]) {
                1
            } else {
                csi_arg(args[1])
            };
            set_cursor_pos(state, row, col);
        }
        0x49 => {
            // CHT - ECMA-48 8.3.10
            let count = csi_arg_count(first_arg);
            tab(state, count, 1);
        }
        0x4a | CMD_DECSED => {
            // ED / DECSED. Modes 0-2 clear the pending wrap, as DEC STD 070 specifies, even when
            // every cell is protected from DECSED; mode 3 (history) keeps it, as in xterm and
            // libghostty-vt (#574). Mode 22 moves the screen into history (#688). As in every
            // function, parameters after the ones it takes are ignored (#749); libghostty-vt's ED
            // ignores a sequence with more than one.
            let selective = i32::from(leader_byte == b'?' as i32);
            match csi_arg(first_arg) {
                CSI_ARG_MISSING | 0 => {
                    let mut rect = VTermRect {
                        start_row: state.pos.row,
                        end_row: state.pos.row + 1,
                        start_col: state.pos.col,
                        end_col: state.cols,
                    };
                    if rect.end_col > rect.start_col {
                        erase(state, rect, selective);
                    }

                    rect.start_row = state.pos.row + 1;
                    rect.end_row = state.rows;
                    rect.start_col = 0;
                    for row_ in rect.start_row..rect.end_row {
                        set_lineinfo(state, row_, FORCE, DWL_OFF, DHL_OFF);
                    }
                    if rect.end_row > rect.start_row {
                        erase(state, rect, selective);
                    }
                    // The rows below the cursor's lose their prompt marks; DECSED keeps them, and
                    // so does the cursor's row, as in libghostty-vt (#690).
                    if selective == 0 {
                        clear_prompt_marks(state, state.pos.row + 1, state.rows);
                    }
                    state.at_phantom = 0;
                }
                1 => {
                    let mut rect = VTermRect {
                        start_row: 0,
                        end_row: state.pos.row,
                        start_col: 0,
                        end_col: state.cols,
                    };
                    for row_ in rect.start_row..rect.end_row {
                        set_lineinfo(state, row_, FORCE, DWL_OFF, DHL_OFF);
                    }
                    if rect.end_col > rect.start_col {
                        erase(state, rect, selective);
                    }
                    if selective == 0 {
                        clear_prompt_marks(state, 0, state.pos.row);
                    }
                    // The top row, when it is erased, no longer continues the line in history,
                    // as in ED 2 (#890), unless DECSED keeps its first cell (#891).
                    if state.pos.row > 0 && !keeps_cell(state, selective, 0, 0) {
                        end_wrap_into(state, 0);
                    }

                    rect.start_row = state.pos.row;
                    rect.end_row = state.pos.row + 1;
                    rect.end_col = state.pos.col + 1;
                    if rect.end_row > rect.start_row {
                        erase(state, rect, selective);
                    }
                    state.at_phantom = 0;
                }
                2 => {
                    // At a shell prompt, the screen first goes into history, as libghostty-vt
                    // does so that Ctrl-L keeps the output above the prompt (#690).
                    if at_prompt(state) {
                        scroll_clear(state);
                    }
                    let rect = VTermRect {
                        start_row: 0,
                        end_row: state.rows,
                        start_col: 0,
                        end_col: state.cols,
                    };
                    for row_ in rect.start_row..rect.end_row {
                        set_lineinfo(state, row_, FORCE, DWL_OFF, DHL_OFF);
                    }
                    erase(state, rect, selective);
                    if selective == 0 {
                        clear_prompt_marks(state, 0, state.rows);
                    }
                    // `erase` ends the wrap into each row below a row it erases, and the top row
                    // no longer continues the line in history either, as libghostty-vt's
                    // `clearRows` resets each row's wrap. Its reflow still joins the top row to the
                    // line, by the wrap flag that the row of history keeps; Nero keeps them apart
                    // (#890). DECSED does the same unless it keeps the top row's first cell, as
                    // `erase` keeps the wrap of a row whose last cell it keeps. libghostty-vt's
                    // protected clear keeps the metadata of every row, wraps included (#891).
                    if !keeps_cell(state, selective, 0, 0) {
                        end_wrap_into(state, 0);
                    }
                    state.at_phantom = 0;
                }
                3 => {
                    if let Some(callbacks) = state.callbacks
                        && let Some(cb) = callbacks.sb_clear
                        && cb(state.screen_opt()) != 0
                    {
                        return 1;
                    }
                }
                // In origin mode the cursor ends within the margins, as after ED 2 at a prompt
                // (#802).
                22 => scroll_clear(state),
                _ => {}
            }
        }
        0x4b | CMD_DECSEL => {
            // EL / DECSEL
            let selective = i32::from(leader_byte == b'?' as i32);
            let mut rect = VTermRect {
                start_row: state.pos.row,
                end_row: state.pos.row + 1,
                start_col: 0,
                end_col: 0,
            };

            match csi_arg(first_arg) {
                CSI_ARG_MISSING | 0 => {
                    rect.start_col = state.pos.col;
                    rect.end_col = thisrowwidth(state);
                }
                1 => {
                    rect.start_col = 0;
                    rect.end_col = state.pos.col + 1;
                }
                2 => {
                    rect.start_col = 0;
                    rect.end_col = thisrowwidth(state);
                }
                _ => return 0,
            }

            if rect.end_col > rect.start_col {
                erase(state, rect, selective);
            }
            // EL and DECSEL clear the pending wrap, as DEC STD 070 specifies, even when every
            // cell is protected from DECSEL (#574).
            state.at_phantom = 0;
        }
        0x4c => {
            // IL - ECMA-48 8.3.67. Moves the cursor to the left margin, as in xterm and
            // libghostty-vt (#573).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_scrollregion(state) {
                let rect = VTermRect {
                    start_row: state.pos.row,
                    end_row: scrollregion_bottom(state),
                    start_col: scrollregion_left(state),
                    end_col: scrollregion_right(state),
                };
                scroll(state, rect, -count, 0);
                end_wraps_after_line_edit(state, rect, count, true);
                state.pos.col = scrollregion_left(state);
                state.at_phantom = 0;
            }
        }
        0x4d => {
            // DL - ECMA-48 8.3.32. Moves the cursor to the left margin, as in xterm and
            // libghostty-vt (#573).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_scrollregion(state) {
                let rect = VTermRect {
                    start_row: state.pos.row,
                    end_row: scrollregion_bottom(state),
                    start_col: scrollregion_left(state),
                    end_col: scrollregion_right(state),
                };
                scroll(state, rect, count, 0);
                end_wraps_after_line_edit(state, rect, count, false);
                state.pos.col = scrollregion_left(state);
                state.at_phantom = 0;
            }
        }
        0x50 => {
            // DCH - ECMA-48 8.3.26. Applies on any row; only the left and right margins limit it
            // (#566). When it takes effect it clears the pending wrap, as in DEC STD 070 and xterm
            // (#574), and ends the row's wrap into the next one, as in libghostty-vt (#680).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_lr_margins(state) {
                let end_col = if (state.mode & MODE_LEFTRIGHTMARGIN) != 0 {
                    scrollregion_right(state)
                } else {
                    thisrowwidth(state)
                };
                let rect = VTermRect {
                    start_row: state.pos.row,
                    end_row: state.pos.row + 1,
                    start_col: state.pos.col,
                    end_col,
                };
                split_wrapped_wide(state, state.pos.row, state.pos.col);
                scroll(state, rect, 0, count);
                end_wrap_into(state, state.pos.row + 1);
                state.at_phantom = 0;
            }
        }
        0x53 => {
            // SU - ECMA-48 8.3.147. Unless the rows go above the region, libghostty-vt scrolls it
            // as DL at its top row, which ends the wraps around the moved rows (#680). When they
            // go above it, the row below the region no longer continues the row above it, which
            // libghostty-vt keeps (#683).
            let count = csi_arg_count(first_arg);
            let rect = VTermRect {
                start_row: state.scrollregion_top,
                end_row: scrollregion_bottom(state),
                start_col: scrollregion_left(state),
                end_col: scrollregion_right(state),
            };
            scroll(state, rect, count, 0);
            if scrolls_above(state, rect) {
                end_wrap_into(state, rect.end_row);
            } else {
                end_wraps_after_line_edit(state, rect, count, false);
            }
        }
        0x54 => {
            // SD - ECMA-48 8.3.113. libghostty-vt scrolls the region as IL at its top row, which
            // ends the wraps around the moved rows (#680).
            let count = csi_arg_count(first_arg);
            let rect = VTermRect {
                start_row: state.scrollregion_top,
                end_row: scrollregion_bottom(state),
                start_col: scrollregion_left(state),
                end_col: scrollregion_right(state),
            };
            scroll(state, rect, -count, 0);
            end_wraps_after_line_edit(state, rect, count, true);
        }
        0x58 => {
            // ECH - ECMA-48 8.3.38. Clears the pending wrap, as DEC STD 070 specifies (#574), and
            // ends the row's wrap into the next one, as in libghostty-vt (#680).
            let count = csi_arg_count(first_arg);
            let rw = thisrowwidth(state);
            let rect = VTermRect {
                start_row: state.pos.row,
                end_row: state.pos.row + 1,
                start_col: state.pos.col,
                end_col: (state.pos.col + count).min(rw),
            };
            split_wrapped_wide(state, state.pos.row, state.pos.col);
            erase(state, rect, 0);
            end_wrap_into(state, state.pos.row + 1);
            state.at_phantom = 0;
        }
        0x5a => {
            // CBT - ECMA-48 8.3.7. In origin mode it stops at the left margin (#748).
            let count = csi_arg_count(first_arg);
            tab(state, count, -1);
        }
        0x60 => {
            // HPA - ECMA-48 8.3.57. In origin mode the column is relative to the left margin, as
            // for CHA (#800), and the row stays within the top and bottom margins (#748).
            let (row, _) = cursor_pos_for_set(state);
            set_cursor_pos(state, row, csi_arg_or(first_arg, 1));
        }
        0x61 => {
            // HPR - ECMA-48 8.3.59. It stops at the screen's right edge, and in origin mode at the
            // right margin, with the row within the top and bottom margins, as libghostty-vt's
            // `cursorColRelative` does (#748).
            let (row, col) = cursor_pos_for_set(state);
            set_cursor_pos(state, row, col.saturating_add(csi_arg_count(first_arg)));
        }
        0x62 => {
            // REP - ECMA-48 8.3.103
            // REP prints the preceding character `Pn` times as text, so it wraps, shifts in
            // insert mode and keeps to the margins as printed text does, as xterm's `CASE_REP`
            // and libghostty-vt's `printRepeat` do (#567). With no preceding graphic character
            // there is nothing to repeat; a width of 0 would never move the cursor (#579).
            // It repeats the cluster as it is displayed, with its combining marks and in the
            // character set it was printed with; libghostty-vt repeats the code point alone
            // through the character set in use now. The maintainer kept Nero's behavior (#582).
            if state.grapheme_len > 0 && state.combine_width > 0 {
                let count = csi_arg_count(first_arg);
                let width = state.combine_width;
                let sc = schar_from_bytes(&state.grapheme_buf[..state.grapheme_len]);
                let mut right_limit = cursor_right_limit(state);
                for _ in 0..count {
                    let (cells, written) = make_room_for(state, width, false, &mut right_limit);
                    if written {
                        let sc = if cells == width { sc } else { 0 };
                        putglyph(
                            state,
                            sc,
                            cells,
                            state.pos,
                            state.grapheme_truncated && sc != 0,
                        );
                    }
                    state.combine_pos = state.pos;
                    state.combine_unwritten = !written;
                    advance_cursor(state, cells, right_limit);
                }
                cancel_phantom = 0;
            }
        }
        // DA1, DA2 and DA3 answer only a request: ECMA-48 (8.3.24) makes DA with a parameter other
        // than 0 an identification of its sender, and xterm answers all three only for 0. Neovim
        // answers any parameter (#766).
        0x63 => {
            // DA - ECMA-48 8.3.24
            if csi_arg_or(first_arg, 0) == 0 {
                send_primary_device_attributes(state);
            }
        }
        CMD_DA2 => {
            // Secondary DA: a VT220 (1), firmware version 10 and no ROM cartridge, as in Neovim. Vim
            // keeps the underline color (`t_8u`) for this version, which it drops for libvterm's
            // `>0;100;0c` (#766).
            if csi_arg_or(first_arg, 0) == 0 {
                vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, b">1;10;0c");
            }
        }
        CMD_DA3 => {
            // Tertiary DA: DECRPTUI with unit ID 0, as in Neovim; an emulator has no factory ID
            // (#766).
            if csi_arg_or(first_arg, 0) == 0 {
                vterm_push_output_str_bytes(state.vt(), C1_DCS, true, b"!|00000000");
            }
        }
        0x64 => {
            // VPA - ECMA-48 8.3.158. In origin mode the row is relative to the top margin and the
            // column stays within the left and right margins, as in libghostty-vt's
            // `setCursorRow` (#748).
            let (_, col) = cursor_pos_for_set(state);
            set_cursor_pos(state, csi_arg_or(first_arg, 1), col);
        }
        0x65 => {
            // VPR - ECMA-48 8.3.160. It stops at the screen's bottom edge, and in origin mode at the
            // bottom margin, with the column within the left and right margins, as libghostty-vt's
            // `cursorRowRelative` does (#748).
            let (row, col) = cursor_pos_for_set(state);
            set_cursor_pos(state, row.saturating_add(csi_arg_count(first_arg)), col);
        }
        0x66 => {
            // HVP - ECMA-48 8.3.63
            let row = csi_arg_or(first_arg, 1);
            let col = if argcount < 2 || csi_arg_is_missing(args[1]) {
                1
            } else {
                csi_arg(args[1])
            };
            set_cursor_pos(state, row, col);
        }
        0x67 => {
            // TBC - ECMA-48 8.3.154
            let val = csi_arg_or(first_arg, 0);
            match val {
                0 => clear_col_tabstop(state, state.pos.col),
                3 | 5 => {
                    for col in 0..state.cols {
                        clear_col_tabstop(state, col);
                    }
                }
                1 | 2 | 4 => {}
                _ => return 0,
            }
        }
        0x68 => {
            // SM - ECMA-48 8.3.125, which sets each mode in its list (#777)
            for &arg in args {
                if !csi_arg_is_missing(arg) {
                    set_mode(state, csi_arg(arg), 1);
                }
            }
        }
        CMD_DECSET => {
            // DEC private mode set
            for &arg in args {
                if !csi_arg_is_missing(arg) {
                    set_dec_mode(state, csi_arg(arg), 1);
                }
            }
        }
        // XTSAVE and XTRESTORE, which libvterm doesn't have (#550).
        CMD_XTSAVE => save_dec_modes(state, args),
        CMD_XTRESTORE => restore_dec_modes(state, args),
        0x6a => {
            // HPB - ECMA-48 8.3.58
            // VPB and HPB are the inverses of VPR and HPR, as ECMA-48 pairs them: outside origin
            // mode they move past the top and left margins, and HPB doesn't wrap back to the row
            // above with reverse wraparound; in origin mode they stop at the margins, with the
            // other coordinate within them, as VPR and HPR do (#748). libghostty-vt treats them as
            // CUU and CUB; the maintainer kept Nero's behavior (#572).
            let (row, col) = cursor_pos_for_set(state);
            set_cursor_pos(state, row, col.saturating_sub(csi_arg_count(first_arg)));
        }
        0x6b => {
            // VPB - ECMA-48 8.3.159, the inverse of VPR (#572)
            let (row, col) = cursor_pos_for_set(state);
            set_cursor_pos(state, row.saturating_sub(csi_arg_count(first_arg)), col);
        }
        0x6c => {
            // RM - ECMA-48 8.3.106, which resets each mode in its list (#777)
            for &arg in args {
                if !csi_arg_is_missing(arg) {
                    set_mode(state, csi_arg(arg), 0);
                }
            }
        }
        CMD_DECRST => {
            // DEC private mode reset
            for &arg in args {
                if !csi_arg_is_missing(arg) {
                    set_dec_mode(state, csi_arg(arg), 0);
                }
            }
        }
        0x6d => {
            // SGR - ECMA-48 8.3.117
            vterm_state_setpen(state, args);
        }
        CMD_XTQMODKEYS => {
            // XTQMODKEYS, as libghostty-vt. libvterm also read `CSI ? Ps m` as DECSGR,
            // superscript and subscript, which Nero doesn't draw (#773). Parameters after the
            // first are ignored; libghostty-vt ignores the sequence (#749).
            if GhosttyCsiParams::new(args).as_slice().first() == Some(&4) {
                let report = modify_other_keys_report(state);
                vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, &report);
            }
        }
        CMD_XTMODKEYS => {
            set_modify_key_format(state, GhosttyCsiParams::new(args).as_slice(), 0);
        }
        CMD_XTMODKEYS_DISABLE => {
            // `CSI > Ps n` disables resource Ps, and without a parameter modifyFunctionKeys, as
            // in xterm, so only `CSI > 4 n` turns modifyOtherKeys off. libghostty-vt turns it off
            // whatever the parameters (#786).
            if GhosttyCsiParams::new(args).as_slice().first() == Some(&4) {
                state.modify_other_keys = ModifyOtherKeys::Unset;
                state.modify_other_keys_mask = 0;
            }
        }
        0x6e | CMD_DECDSR => {
            // DSR / DECDSR
            let val = csi_arg_or(first_arg, 0);
            let qmark = if leader_byte == b'?' as i32 { "?" } else { "" };
            let mut dark = false;

            match val {
                0..=4 => {}
                5 => {
                    let s = format!("{qmark}0n");
                    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
                }
                6 => {
                    // CPR and DECXCPR. In origin mode the position is relative to the top and left
                    // margins, as CUP takes it, and a cursor above or left of them is in row or
                    // column 1, as in libghostty-vt's `cursorReportPos`; xterm also counts from the
                    // margins (#801). DECXCPR adds the page, which is always 1, as DEC STD 070's
                    // format has it (#767).
                    let (row, col) = cursor_pos_for_set(state);
                    let page = if qmark.is_empty() { "" } else { ";1" };
                    let s = format!("{qmark}{row};{col}{page}R");
                    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
                }
                // DEC's reports about hardware and features that Nero doesn't have, which are
                // therefore fixed, as DEC STD 070 and the VT510 manual define them (#767).
                15 | 25 | 26 | 55 | 56 | 62 | 75 | 85 if leader_byte == b'?' as i32 => {
                    let reply: &[u8] = match val {
                        // No printer.
                        15 => b"?13n",
                        // No user-defined keys: Nero doesn't implement DECUDK. Neovim answers
                        // `?21n` (locked).
                        25 => b"?23n",
                        // The keyboard's language can't be determined. The VT510 adds the status
                        // and type only at level 4, and DA1 reports level 2.
                        26 => b"?27;0n",
                        // No locator. Neovim answers `?50n`, locator ready.
                        55 => b"?53n",
                        // The locator type is unknown.
                        56 => b"?57;0n",
                        // DECMSR: no space for macros.
                        62 => b"0*{",
                        // No communication errors.
                        75 => b"?70n",
                        // Not configured for multiple sessions.
                        _ => b"?83n",
                    };
                    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, reply);
                }
                63 if leader_byte == b'?' as i32 => {
                    // DECCKSR of the macro memory, which is empty, labeled with the request's ID
                    // (#767).
                    let id = if argcount >= 2 {
                        csi_arg_or(args[1], 0)
                    } else {
                        0
                    };
                    let s = format!("{id}!~0000");
                    vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
                }
                996 => {
                    if let Some(callbacks) = state.callbacks
                        && let Some(cb) = callbacks.theme
                        && cb(&mut dark, state.screen_opt()) != 0
                    {
                        let s: &[u8] = if dark { b"?997;1n" } else { b"?997;2n" };
                        vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s);
                    }
                }
                // Answered whether or not mode 2033 is set, as the specification requires (#645).
                998 if leader_byte == b'?' as i32 => push_visibility_report(state),
                _ => {}
            }
        }
        CMD_DECSTR => {
            // DECSTR - DEC soft terminal reset
            vterm_state_reset(state, 0);
        }
        CMD_DECRQM => {
            request_dec_mode(state, csi_arg(first_arg));
        }
        CMD_DECRQM_ANSI => {
            // DECRQM asks about one mode, the first parameter, as in xterm; libghostty-vt answers
            // only a query with one parameter (#749).
            if let Some(&num) = GhosttyCsiParams::new(args).as_slice().first() {
                request_ansi_mode(state, num);
            }
        }
        CMD_XTVERSION => {
            // XTVERSION - xterm query version string. The reply names Nero's own emulator, which is
            // neither libvterm nor libghostty-vt; Neovim answers `DCS > | libghostty ST` (#768).
            // ctlseqs defines only the parameter 0, and xterm answers only that; Neovim answers
            // any parameter (#805).
            if csi_arg_or(first_arg, 0) == 0 {
                request_version_string(state);
            }
        }
        CMD_DECSCUSR => {
            // DECSCUSR - DEC set cursor shape
            match csi_arg_or(first_arg, 0) {
                0 => select_default_cursor(state),
                1 => select_cursor(state, VTERM_PROP_CURSORSHAPE_BLOCK, true),
                2 => select_cursor(state, VTERM_PROP_CURSORSHAPE_BLOCK, false),
                3 => select_cursor(state, VTERM_PROP_CURSORSHAPE_UNDERLINE, true),
                4 => select_cursor(state, VTERM_PROP_CURSORSHAPE_UNDERLINE, false),
                5 => select_cursor(state, VTERM_PROP_CURSORSHAPE_BAR_LEFT, true),
                6 => select_cursor(state, VTERM_PROP_CURSORSHAPE_BAR_LEFT, false),
                _ => {}
            }
        }
        CMD_DECSCA => {
            // DECSCA - DEC select character protection attribute
            let val = csi_arg_or(first_arg, 0);
            match val {
                0 | 2 => state.protected_cell = 0,
                1 => state.protected_cell = 1,
                _ => {}
            }
        }
        0x72 => {
            // DECSTBM - DEC custom. A bottom margin of 0 or below the screen is the last row.
            // Margins that don't leave at least two rows are ignored, and the cursor stays, as in
            // libghostty-vt and xterm (#746).
            let top = csi_arg_or(first_arg, 1).max(1);
            let mut bottom = if argcount < 2 || csi_arg_is_missing(args[1]) {
                0
            } else {
                csi_arg(args[1])
            };
            if bottom == 0 || bottom > state.rows {
                bottom = state.rows;
            }
            if top >= bottom {
                return 1;
            }
            state.scrollregion_top = top - 1;
            state.scrollregion_bottom = if top == 1 && bottom == state.rows {
                -1
            } else {
                bottom
            };

            state.pos.row = 0;
            state.pos.col = 0;
            if (state.mode & MODE_ORIGIN) != 0 {
                state.pos.row += state.scrollregion_top;
                state.pos.col += scrollregion_left(state);
            }
        }
        0x73 => {
            // While DECLRMM (mode 69) is reset, CSI s is SCOSC and DECSLRM is ignored, and CSI s
            // with parameters does nothing, as in xterm and libghostty-vt (#559).
            if (state.mode & MODE_LEFTRIGHTMARGIN) == 0 {
                if argcount <= 1 && csi_arg_is_missing(first_arg) {
                    savecursor(state, 1);
                }
                return 1;
            }

            // DECSLRM - DEC custom. Margins that don't leave at least two columns are ignored.
            let left = csi_arg_or(first_arg, 1).max(1);
            let mut right = if argcount < 2 || csi_arg_is_missing(args[1]) {
                0
            } else {
                csi_arg(args[1])
            };
            if right == 0 || right > state.cols {
                right = state.cols;
            }
            if left >= right {
                return 1;
            }
            state.scrollregion_left = left - 1;
            state.scrollregion_right = if left == 1 && right == state.cols {
                -1
            } else {
                right
            };

            state.pos.row = 0;
            state.pos.col = 0;
            if (state.mode & MODE_ORIGIN) != 0 {
                state.pos.row += state.scrollregion_top;
                state.pos.col += scrollregion_left(state);
            }
        }
        0x75 => {
            // SCORC, the counterpart of SCOSC. As in xterm, CSI u with parameters does
            // nothing (#559). libghostty-vt restores the cursor whatever the parameters; the
            // maintainer kept Nero's behavior.
            if argcount <= 1 && csi_arg_is_missing(first_arg) {
                savecursor(state, 0);
            }
            return 1;
        }
        CMD_KITTY_QUERY => request_key_encoding_flags(state),
        CMD_KITTY_PUSH => push_key_encoding_flags(state, GhosttyCsiParams::new(args).as_slice()),
        CMD_KITTY_POP => pop_key_encoding_flags(state, GhosttyCsiParams::new(args).as_slice()),
        CMD_KITTY_SET => set_key_encoding_flags(state, GhosttyCsiParams::new(args).as_slice()),
        CMD_DECIC => {
            // DECIC. It applies ICH to each row of the region, so it clears the pending wrap when
            // it takes effect, as ICH does and as libghostty-vt does (#574).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_scrollregion(state) {
                insert_columns(state, state.pos.col, count);
                state.at_phantom = 0;
            }
        }
        CMD_DECDC => {
            // DECDC. It applies DCH to each row of the region, so it clears the pending wrap when
            // it takes effect, as DCH does and as libghostty-vt does (#574).
            let count = csi_arg_count(first_arg);
            if is_cursor_in_scrollregion(state) {
                delete_columns(state, state.pos.col, count);
                state.at_phantom = 0;
            }
        }
        _ => {
            if let Some(fallbacks) = state.fallbacks
                && let Some(cb) = fallbacks.csi
                && cb(
                    leader_slice,
                    args,
                    intermed_slice,
                    command,
                    state.term_opt().as_mut(),
                ) != 0
            {
                return 1;
            }
            return 0;
        }
    }

    end_csi(state, &oldpos, cancel_phantom);

    1
}

#[inline]
const fn unbase64one(c: u8) -> u8 {
    match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => 0xff,
    }
}

/// Decodes the bytes of an incomplete base64 group: `n` characters whose bits are the low bits of
/// `x`. Two characters hold 1 byte and three hold 2; one holds no whole byte.
fn unbase64partial(buf: &mut [u8], x: u32, n: i32) -> usize {
    match n {
        2 => {
            buf[0] = ((x >> 4) & 0xff) as u8;
            1
        }
        3 => {
            buf[0] = ((x >> 10) & 0xff) as u8;
            buf[1] = ((x >> 2) & 0xff) as u8;
            2
        }
        _ => 0,
    }
}

/// Decodes the last group of OSC 52 data when the string ends: `n` characters whose bits are the
/// low bits of `x`, then `pads` `=`. As in libghostty-vt's strict decoder, padding is optional, but
/// padding that is present must complete the group, and a last group of one character is invalid
/// (#629). Returns `None` for invalid data.
fn unbase64end(buf: &mut [u8], x: u32, n: i32, pads: i32) -> Option<usize> {
    if n == 1 || (pads != 0 && n + pads != 4) {
        return None;
    }
    Some(unbase64partial(buf, x, n))
}

/// Packs the incomplete last group of OSC 52 data, for the next fragment of the string.
const fn base64_tail(x: u32, n: i32, pads: i32) -> u32 {
    ((pads as u32) << 28) | ((n as u32) << 24) | x
}

/// Unpacks what `base64_tail` packed: the bits, characters and padding of the last group.
const fn unbase64_tail(tail: u32) -> (u32, i32, i32) {
    (
        tail & 0x03ffff,
        ((tail >> 24) & 0x3) as i32,
        ((tail >> 28) & 0x3) as i32,
    )
}

/// Adds the selection `name`, whose bit in the mask is `bit`, to those that the OSC 52 string
/// names, unless it named it before.
fn add_selection(state: &mut VTermStateFull, name: u8, bit: u16) {
    let mask = tmp_selection_mask(state);
    if mask & bit == 0 {
        set_tmp_selection_mask(state, mask | bit);
        state.selection.names.push(name);
    }
}

/// Answers an OSC 52 query, as Neovim master does, with an empty clipboard: the clipboard's
/// contents are never sent, as any program in the terminal could read them. The reply names the
/// selections as xterm does, in the order the query gave them and each once, and is ended as the
/// query was (#807).
fn answer_selection_query(state: &mut VTermStateFull, terminator: VTermTerminator) {
    let mut reply = b"\x1b]52;".to_vec();
    reply.extend_from_slice(&state.selection.names);
    reply.push(b';');
    reply.extend_from_slice(if terminator == VTERM_TERMINATOR_BEL {
        b"\x07"
    } else {
        b"\x1b\\"
    });
    vterm_push_output_bytes_slice(state.vt(), &reply);
}

fn osc_selection(state: &mut VTermStateFull, frag: VTermStringFragment) {
    let mut frag_bytes = frag.as_bytes();
    let frag_initial = frag.initial();
    let frag_final = frag.final_();

    if frag_initial {
        set_tmp_selection_mask(state, 0);
        set_tmp_selection_state(state, SELECTION_INITIAL);
        // A string cut off by ESC never ended, so it may have left a group behind.
        set_tmp_selection_recvpartial(state, 0);
        state.selection.names.clear();
    }

    while tmp_selection_state(state) == 0 && !frag_bytes.is_empty() {
        let name = frag_bytes[0];
        match name {
            b'c' => add_selection(state, name, VTERM_SELECTION_CLIPBOARD),
            b'p' => add_selection(state, name, VTERM_SELECTION_PRIMARY),
            b'q' => add_selection(state, name, VTERM_SELECTION_SECONDARY),
            b's' => add_selection(state, name, VTERM_SELECTION_SELECT),
            b'0'..=b'7' => add_selection(state, name, VTERM_SELECTION_CUT0 << (name - b'0')),
            b';' => {
                set_tmp_selection_state(state, SELECTION_SELECTED);
                if tmp_selection_mask(state) == 0 {
                    set_tmp_selection_mask(state, VTERM_SELECTION_SELECT | VTERM_SELECTION_CUT0);
                    state.selection.names.extend_from_slice(b"s0");
                }
            }
            _ => {}
        }

        frag_bytes = &frag_bytes[1..];
    }

    let sel_callbacks = state.selection.callbacks;

    if frag_bytes.is_empty() {
        if frag_final && tmp_selection_state(state) == SELECTION_QUERY {
            answer_selection_query(state, frag.terminator);
            return;
        }
        // Only data that has begun can end here. A query or a missing data field writes nothing
        // (#628), and neither does invalid data (#629).
        if frag_final
            && matches!(
                tmp_selection_state(state),
                SELECTION_SELECTED | SELECTION_SET_INITIAL | SELECTION_SET
            )
            && let Some(sel_cbs) = sel_callbacks
            && let Some(set_cb) = sel_cbs.set
        {
            // Data without padding can end with an incomplete group (#630).
            let (x, n, pads) = unbase64_tail(tmp_selection_recvpartial(state));
            set_tmp_selection_recvpartial(state, 0);
            let Some(len) = unbase64end(&mut state.selection.buffer, x, n, pads) else {
                set_tmp_selection_state(state, SELECTION_INVALID);
                return;
            };
            let end_frag = VTermStringFragment::new(
                &state.selection.buffer[..len],
                tmp_selection_state(state) != SELECTION_SET,
                true,
                0 as VTermTerminator,
            );
            let _ = set_cb(
                i32::from(tmp_selection_mask(state)),
                end_frag,
                state.term_opt().as_mut(),
            );
        }
        return;
    }

    if tmp_selection_state(state) == SELECTION_SELECTED {
        if frag_bytes[0] == b'?' {
            set_tmp_selection_state(state, SELECTION_QUERY);
            frag_bytes = &frag_bytes[1..];
        } else {
            set_tmp_selection_state(state, SELECTION_SET_INITIAL);
            set_tmp_selection_recvpartial(state, 0);
        }
    }

    if tmp_selection_state(state) == SELECTION_QUERY {
        // Only the data `?` is a query, as in xterm (#807). Data that goes on after it is not valid
        // base64, so it writes nothing either (#629).
        if !frag_bytes.is_empty() {
            set_tmp_selection_state(state, SELECTION_INVALID);
        } else if frag_final {
            answer_selection_query(state, frag.terminator);
        }
        return;
    }

    if tmp_selection_state(state) == SELECTION_INVALID {
        return;
    }

    if let Some(sel_cbs) = sel_callbacks
        && let Some(set_cb) = sel_cbs.set
    {
        let mut bufcur: usize = 0;
        let buflen = state.selection.buffer.len();

        let (mut x, mut n, mut pads) = unbase64_tail(tmp_selection_recvpartial(state));
        set_tmp_selection_recvpartial(state, 0);

        while (buflen - bufcur) >= 3 && !frag_bytes.is_empty() {
            let c = frag_bytes[0];
            frag_bytes = &frag_bytes[1..];

            // As libghostty-vt's strict decoder does, reject a byte outside the alphabet, data
            // after padding, and padding that doesn't complete the group: two `=` after two
            // characters, one after three. Invalid data writes nothing, although earlier fragments
            // may have been sent: the write never gets its final fragment (#629).
            let valid = if c == b'=' {
                pads += 1;
                n >= 2 && n + pads <= 4
            } else {
                let b = unbase64one(c);
                let valid = b != 0xff && pads == 0;
                if valid {
                    x = (x << 6) | u32::from(b);
                    n += 1;
                }
                valid
            };
            if !valid {
                set_tmp_selection_state(state, SELECTION_INVALID);
                return;
            }

            if n == 4 {
                state.selection.buffer[bufcur] = ((x >> 16) & 0xff) as u8;
                state.selection.buffer[bufcur + 1] = ((x >> 8) & 0xff) as u8;
                state.selection.buffer[bufcur + 2] = (x & 0xff) as u8;

                bufcur += 3;
                x = 0;
                n = 0;
            }

            if frag_bytes.is_empty() || (buflen - bufcur) < 3 {
                let end = frag_final && frag_bytes.is_empty();
                if end {
                    // Data without padding can end with an incomplete group (#630). The last
                    // character didn't complete a group, so the buffer still has room for it.
                    let Some(len) = unbase64end(&mut state.selection.buffer[bufcur..], x, n, pads)
                    else {
                        set_tmp_selection_state(state, SELECTION_INVALID);
                        return;
                    };
                    bufcur += len;
                    n = 0;
                }
                if bufcur != 0 || end {
                    let chunk_frag = VTermStringFragment::new(
                        &state.selection.buffer[..bufcur],
                        tmp_selection_state(state) == SELECTION_SET_INITIAL,
                        end,
                        0 as VTermTerminator,
                    );
                    let _ = set_cb(
                        i32::from(tmp_selection_mask(state)),
                        chunk_frag,
                        state.term_opt().as_mut(),
                    );
                    set_tmp_selection_state(state, SELECTION_SET);
                }

                bufcur = 0;
            }
        }

        if n != 0 {
            set_tmp_selection_recvpartial(state, base64_tail(x, n, pads));
        }
    }
}

/// Collects an OSC 4, 10 to 19, 21, 104 or 110 to 119 string, which libghostty-vt applies once it
/// has all of it. Returns the text after the final fragment, or `None` before it, and for a string
/// longer than `MAX_PALETTE_STRING_LEN`, which is ignored.
fn color_string<'a>(
    state: &mut VTermStateFull,
    frag: &VTermStringFragment<'a>,
) -> Option<std::borrow::Cow<'a, [u8]>> {
    whole_string(&mut state.palette_string, frag, MAX_PALETTE_STRING_LEN)
}

/// Collects a string that can arrive in fragments in `buf`. Returns the text after the final
/// fragment, or `None` before it, and for a string longer than `limit`.
fn whole_string<'a>(
    buf: &mut Vec<u8>,
    frag: &VTermStringFragment<'a>,
    limit: usize,
) -> Option<std::borrow::Cow<'a, [u8]>> {
    if frag.initial() && frag.final_() {
        let text = frag.as_bytes();
        return (text.len() <= limit).then_some(std::borrow::Cow::Borrowed(text));
    }
    if frag.initial() {
        buf.clear();
    }
    let room = (limit + 1).saturating_sub(buf.len());
    let bytes = frag.as_bytes();
    buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
    if !frag.final_() {
        return None;
    }
    let text = std::mem::take(buf);
    (text.len() <= limit).then_some(std::borrow::Cow::Owned(text))
}

/// Applies OSC 4 (set or query palette colors) or OSC 104 (reset them) once the whole string has
/// arrived, as libghostty-vt does (#561). A string longer than `MAX_PALETTE_STRING_LEN` is
/// ignored. The replies to the queries go out together, in order, ended as the string was.
fn osc_palette(state: &mut VTermStateFull, command: i32, frag: VTermStringFragment) {
    let Some(text) = color_string(state, &frag) else {
        return;
    };
    let requests = if command == 4 {
        parse_osc4(&text)
    } else {
        parse_osc104(&text)
    };

    let bel = frag.terminator == VTERM_TERMINATOR_BEL;
    let mut replies = Vec::new();
    let mut changed = false;
    for request in requests {
        match request {
            PaletteRequest::Set(index, rgb) => changed |= state.palette.set(index, rgb),
            PaletteRequest::Query(index) => {
                replies.extend(query_reply(index, state.palette.get(index), bel));
            }
            PaletteRequest::Reset(index) => changed |= state.palette.reset(index),
            PaletteRequest::ResetAll => changed |= state.palette.reset_all(),
        }
    }
    if changed {
        let _ = settermprop_bool(state, VTERM_PROP_PALETTE, 1);
    }
    if !replies.is_empty() {
        vterm_push_output_bytes_slice(state.vt(), &replies);
    }
}

/// Applies OSC 10 to 19 (set or query dynamic colors) or OSC 110 to 119 (restore their defaults)
/// once the whole string has arrived, as libghostty-vt does (#770). Only the foreground (10),
/// background (11) and cursor (12) colors have an effect. A string longer than
/// `MAX_PALETTE_STRING_LEN` is ignored. The replies to the queries go out together, in order,
/// ended as the string was.
fn osc_dynamic_color(state: &mut VTermStateFull, command: i32, frag: VTermStringFragment) {
    let Some(text) = color_string(state, &frag) else {
        return;
    };
    let drawn = state.dynamic_colors.drawn();
    if command >= 110 {
        if let Some(color) = parse_osc_dynamic_reset(command, &text) {
            state.dynamic_colors.reset(color);
        }
        redraw_if_drawn_colors_changed(state, drawn);
        return;
    }

    let bel = frag.terminator == VTERM_TERMINATOR_BEL;
    let mut replies = Vec::new();
    for request in parse_osc_dynamic(command, &text) {
        match request {
            DynamicRequest::Set(color, rgb) => state.dynamic_colors.set(color, rgb),
            DynamicRequest::Query(color) => {
                if let Some(rgb) = state.dynamic_colors.get(color) {
                    replies.extend(dynamic_query_reply(color, rgb, bel));
                }
            }
        }
    }
    redraw_if_drawn_colors_changed(state, drawn);
    if !replies.is_empty() {
        vterm_push_output_bytes_slice(state.vt(), &replies);
    }
}

/// Draws the terminal again if the program's foreground or background, which draw the cells in
/// the default colors, changed from `before` (#809). The terminal treats it as a palette change.
fn redraw_if_drawn_colors_changed(state: &mut VTermStateFull, before: [Option<[u8; 3]>; 2]) {
    if state.dynamic_colors.drawn() != before {
        let _ = settermprop_bool(state, VTERM_PROP_PALETTE, 1);
    }
}

/// Applies OSC 21, kitty's color protocol, once the whole string has arrived (#808): its keys
/// set, query and restore the palette colors of OSC 4 and 104 and the colors of OSC 10 to 12, as
/// kitty's specification defines them. A query of a color that the terminal doesn't have reports
/// no value, and an unknown key is reported as `unknown`. The answers go out in one reply, in
/// order, ended as the string was; there is none without them. A string longer than
/// `MAX_PALETTE_STRING_LEN` is ignored.
fn osc_kitty_color(state: &mut VTermStateFull, frag: VTermStringFragment) {
    let Some(text) = color_string(state, &frag) else {
        return;
    };

    let mut fields = Vec::new();
    let mut changed = false;
    let drawn = state.dynamic_colors.drawn();
    for field in parse_osc21(&text) {
        let (key, color, value) = match field {
            KittyField::Color { key, color, value } => (key, color, value),
            KittyField::Unknown(key) => {
                push_kitty_unknown(&mut fields, key);
                continue;
            }
        };
        match (color, value) {
            (KittyKey::Palette(index), KittyValue::Query) => {
                push_kitty_color(&mut fields, key, Some(state.palette.get(index)));
            }
            (KittyKey::Palette(index), KittyValue::Set(rgb)) => {
                changed |= state.palette.set(index, rgb);
            }
            (KittyKey::Palette(index), KittyValue::Reset) => changed |= state.palette.reset(index),
            (KittyKey::Dynamic(color), KittyValue::Query) => {
                push_kitty_color(&mut fields, key, state.dynamic_colors.fixed(color));
            }
            (KittyKey::Dynamic(color), KittyValue::Set(rgb)) => {
                state.dynamic_colors.set(color, rgb);
            }
            (KittyKey::Dynamic(color), KittyValue::Reset) => state.dynamic_colors.reset(color),
            (KittyKey::Dynamic(DynamicColor::Cursor), KittyValue::Unfixed) => {
                state.dynamic_colors.unfix_cursor();
            }
            (KittyKey::NoColor, KittyValue::Query) => push_kitty_color(&mut fields, key, None),
            // The specification doesn't let the palette, foreground and background colors be
            // unfixed, and the terminal can't set colors that it doesn't have.
            (KittyKey::Palette(_) | KittyKey::Dynamic(_), KittyValue::Unfixed)
            | (KittyKey::NoColor, _) => {}
        }
    }
    if changed {
        let _ = settermprop_bool(state, VTERM_PROP_PALETTE, 1);
    } else {
        redraw_if_drawn_colors_changed(state, drawn);
    }
    if !fields.is_empty() {
        let mut reply = b"\x1b]21".to_vec();
        reply.extend_from_slice(&fields);
        reply.extend_from_slice(if frag.terminator == VTERM_TERMINATOR_BEL {
            b"\x07"
        } else {
            b"\x1b\\"
        });
        vterm_push_output_bytes_slice(state.vt(), &reply);
    }
}

/// Sets the default foreground, background and cursor colors that OSC 10, 11 and 12 report until
/// the program sets its own, as Neovim's `terminal_update_colors` sets them in libghostty-vt.
/// Without a cursor color, the cursor is reported in the foreground color (#770).
pub fn vterm_state_set_default_dynamic_colors(
    state: &mut VTermStateFull,
    fg: [u8; 3],
    bg: [u8; 3],
    cursor: Option<[u8; 3]>,
) {
    state
        .dynamic_colors
        .set_defaults([Some(fg), Some(bg), cursor]);
}

/// The most bytes of an OSC 133 string after `133;` that libghostty-vt's OSC parser keeps
/// (`Parser.MAX_BUF`). It ignores a longer string (#689).
const SEMANTIC_PROMPT_MAX_LEN: usize = 2048;

/// What an OSC 133 string has delivered so far: whether its command was exactly `133;`, its
/// first two bytes and its length. libghostty-vt's parser decides the command from these
/// (`osc/parsers/semantic_prompt.zig`, #689). For A, N and P, the commands that read the `k`
/// option, it also keeps the options after the command and `;` (#690).
#[derive(Default)]
pub struct SemanticPromptString {
    command_ok: bool,
    head: [u8; 2],
    len: usize,
    options: Vec<u8>,
}

/// What OSC 133 says the cursor writes, libghostty-vt's `Cell.SemanticContent` (#690).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SemanticContent {
    #[default]
    Output,
    Input,
    Prompt,
}

/// The OSC 133 state of a screen's cursor, libghostty-vt's `semantic_content` and
/// `semantic_content_clear_eol` (#690).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SemanticCursor {
    pub content: SemanticContent,
    /// Whether the input ends at the end of the line (OSC 133;I), at the next line feed.
    pub clear_eol: bool,
}

/// The mark that the `k` option of OSC 133;A, N or P gives the cursor's row, as libghostty-vt's
/// `Option.read(.prompt_kind)` reads it: the first option whose key is `k` decides. `c`
/// (continuation) and `s` (secondary) mark a continuation; `i` (initial), `r` (right), another
/// value or no such option mark a prompt (#690).
fn prompt_kind_mark(options: &[u8]) -> PromptMark {
    let kind = options.split(|&b| b == b';').find_map(|option| {
        let eq = option.iter().position(|&b| b == b'=')?;
        (&option[..eq] == b"k").then(|| &option[eq + 1..])
    });
    match kind {
        Some([b'c' | b's']) => PromptMark::Continuation,
        _ => PromptMark::Prompt,
    }
}

/// The `redraw` option of OSC 133;A or N, as libghostty-vt's `Option.read(.redraw)` reads it: the
/// first option whose key is `redraw` decides, its values are `0`, `1` and `last`, and another
/// value changes nothing (#691).
fn prompt_redraw_option(options: &[u8]) -> Option<PromptRedraw> {
    let value = options.split(|&b| b == b';').find_map(|option| {
        let eq = option.iter().position(|&b| b == b'=')?;
        (&option[..eq] == b"redraw").then(|| &option[eq + 1..])
    })?;
    match value {
        b"0" => Some(PromptRedraw::Off),
        b"1" => Some(PromptRedraw::Full),
        b"last" => Some(PromptRedraw::Last),
        _ => None,
    }
}

/// OSC 133 (semantic prompts), as libghostty-vt's `semanticPrompt`. `A` (prompt start) and `N`
/// (new command), alone or followed by `;` and options, and `L` alone start a fresh line; `A` and
/// `N` then end the wrap into the cursor's row when the cursor is in the first column (#689).
/// `A`, `N` and `P` make the cursor write a prompt and mark its row, `B` and `I` make it write
/// input, which with `I` ends at the end of the line, and `C` and `D` make it write output; `C` in
/// the first column also removes the row's mark. Nothing happens for a string that is invalid for
/// libghostty-vt (#690).
fn osc_semantic_prompt(state: &mut VTermStateFull, frag: VTermStringFragment) {
    let string = &mut state.semantic_prompt;
    if frag.initial() {
        string.command_ok = frag.prefix() == b"133;";
        string.head = [0; 2];
        string.len = 0;
        string.options.clear();
    }
    let bytes = frag.as_bytes();
    for (slot, &b) in string.head.iter_mut().skip(string.len).zip(bytes) {
        *slot = b;
    }
    let options_start = 2usize.saturating_sub(string.len).min(bytes.len());
    string.len = string.len.saturating_add(bytes.len());
    if matches!(string.head[0], b'A' | b'N' | b'P') && string.len <= SEMANTIC_PROMPT_MAX_LEN {
        string.options.extend_from_slice(&bytes[options_start..]);
    }
    if !frag.final_() {
        return;
    }

    let (command_ok, head, len) = (string.command_ok, string.head, string.len);
    if !command_ok || len > SEMANTIC_PROMPT_MAX_LEN {
        return;
    }
    // An empty string leaves `head` zeroed, which no command matches.
    let command = match head[0] {
        b'A' | b'N' | b'P' | b'B' | b'I' | b'C' | b'D' if len == 1 || head[1] == b';' => head[0],
        b'L' if len == 1 => b'L',
        _ => return,
    };

    let oldpos = state.pos;
    match command {
        b'L' => fresh_line(state),
        b'A' | b'N' => {
            fresh_line(state);
            // A new prompt starts its own line, so it ends the wrap into its row, as
            // libghostty-vt does only in the first column. The screen learns of it, as of any
            // change of a row's line info, since no cell changes (#971).
            let row = state.pos.row;
            let oldinfo = state.lineinfo_at(row as usize);
            if state.pos.col == 0 && oldinfo.continuation() {
                end_wrap_into(state, row);
                let info = state.lineinfo_at(row as usize);
                if let Some(cb) = state.callbacks.and_then(|cbs| cbs.setlineinfo) {
                    cb(row, &info, &oldinfo, state.screen_opt());
                }
            }
            start_prompt(state);
            // The shell says whether it redraws its prompt after a resize, which holds until an
            // A or N with another valid value (#691).
            if let Some(redraw) = prompt_redraw_option(&state.semantic_prompt.options) {
                state.prompt_redraw = redraw;
            }
        }
        b'P' => start_prompt(state),
        b'B' | b'I' => {
            state.semantic_cursor = SemanticCursor {
                content: SemanticContent::Input,
                clear_eol: command == b'I',
            };
        }
        b'C' => {
            state.semantic_cursor = SemanticCursor::default();
            // Output in the first column replaces the prompt that a line feed assumed the row
            // continues, for shells such as fish, which don't mark their continuation prompts.
            if state.pos.col == 0 {
                let row = state.pos.row as usize;
                state.with_lineinfo_mut(|lineinfo| lineinfo[row].set_prompt_mark(PromptMark::None));
            }
        }
        _ => state.semantic_cursor = SemanticCursor::default(),
    }
    updatecursor(state, &oldpos, 1);
}

/// OSC 133;A, N or P: the cursor writes a prompt, and its row is marked as the `k` option says.
fn start_prompt(state: &mut VTermStateFull) {
    let mark = prompt_kind_mark(&state.semantic_prompt.options);
    state.semantic_cursor = SemanticCursor {
        content: SemanticContent::Prompt,
        clear_eol: false,
    };
    let row = state.pos.row as usize;
    state.with_lineinfo_mut(|lineinfo| lineinfo[row].set_prompt_mark(mark));
}

/// After modes 47, 1047 or 1049 switched from screen `from`, the screen switched to takes what the
/// cursor writes there, as libghostty-vt's `cursorCopy` copies the cursor (#690).
fn copy_semantic_cursor(state: &mut VTermStateFull, from: usize) {
    if state.bufidx() != from {
        state.semantic_cursor = state.inactive_semantic_cursor;
    }
}

/// Moves the cursor to the start of a new line unless it is in the initial column: the left
/// margin, or the first column when the cursor is left of the left margin. Like libghostty-vt's
/// `semanticPromptFreshLine`, it does a carriage return, then a line feed that scrolls as LF does
/// (#689).
fn fresh_line(state: &mut VTermStateFull) {
    let left = scrollregion_left(state);
    let initial = if state.pos.col < left { 0 } else { left };
    if state.pos.col == initial {
        return;
    }
    carriage_return(state);
    linefeed(state);
}

fn on_osc(command: i32, frag: VTermStringFragment, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    match command {
        0 => {
            let _ = settermprop_string(state, VTERM_PROP_ICONNAME, frag);
            let _ = settermprop_string(state, VTERM_PROP_TITLE, frag);
        }
        1 => {
            let _ = settermprop_string(state, VTERM_PROP_ICONNAME, frag);
        }
        2 => {
            let _ = settermprop_string(state, VTERM_PROP_TITLE, frag);
        }
        52 if state.selection.callbacks.is_some() => {
            osc_selection(state, frag);
        }
        4 | 104 => osc_palette(state, command, frag),
        10..=19 | 110..=119 => osc_dynamic_color(state, command, frag),
        21 => osc_kitty_color(state, frag),
        133 => osc_semantic_prompt(state, frag),
        _ => {}
    }

    let mut term = state.term_opt();
    if let Some(fallbacks) = state.fallbacks
        && let Some(cb) = fallbacks.osc
        && cb(command, frag, term.as_mut()) != 0
    {
        if command == 8
            && let Some(term_id) = term
            && let Some(attr) = crate::terminal::take_pending_uri_attr(term_id)
        {
            let mut value = VTermValue::Number(attr);
            vterm_state_set_penattr(state, VTERM_ATTR_URI, VTERM_VALUETYPE_INT, &mut value);
        }
        return 1;
    }

    0
}

fn request_status_string(state: &mut VTermStateFull, frag: VTermStringFragment) {
    // The first three bytes of the request, then whether more followed.
    let mut tmp = if frag.initial() {
        [0u8; 4]
    } else {
        state.tmp.words[0].to_le_bytes()
    };

    let mut i = tmp.iter().take(3).position(|&b| b == 0).unwrap_or(3);
    let mut overflow = tmp[3] != 0;
    for &b in frag.as_bytes() {
        if i >= 3 {
            overflow = true;
            break;
        }
        tmp[i] = b;
        i += 1;
    }
    if i < 3 {
        tmp[i] = 0;
    }
    tmp[3] = u8::from(overflow);
    state.tmp.words[0] = u32::from_le_bytes(tmp);

    if !frag.final_() {
        return;
    }

    let key = u32::from(tmp[0]) | (u32::from(tmp[1]) << 8) | (u32::from(tmp[2]) << 16);
    const KEY_M: u32 = b'm' as u32;
    const KEY_R: u32 = b'r' as u32;
    const KEY_S: u32 = b's' as u32;
    const KEY_SP_Q: u32 = (b' ' as u32) | ((b'q' as u32) << 8);
    const KEY_QT_Q: u32 = (b'"' as u32) | ((b'q' as u32) << 8);
    const KEY_GT_4_M: u32 = (b'>' as u32) | ((b'4' as u32) << 8) | ((b'm' as u32) << 16);

    match key {
        KEY_M => {
            // Query SGR, with room for the longest pen and reply so that each
            // is allocated once. As in xterm, the reply starts with 0 so that
            // it restores the pen rather than adding to it.
            let mut args = Vec::with_capacity(28);
            vterm_state_getpen(state, &mut args);
            let mut s = String::with_capacity(128);
            s.push_str("1$r0");
            let mut sep = ';';
            for &arg in &args {
                s.push(sep);
                if !csi_arg_is_missing(arg) {
                    use std::fmt::Write as _;
                    let _ = write!(s, "{}", csi_arg(arg));
                }
                sep = if csi_arg_has_more(arg) { ':' } else { ';' };
            }
            s.push('m');
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
        }
        KEY_R => {
            // Query DECSTBM
            let s = format!(
                "1$r{};{}r",
                state.scrollregion_top + 1,
                scrollregion_bottom(state)
            );
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
        }
        KEY_S => {
            // Query DECSLRM
            let s = format!(
                "1$r{};{}s",
                scrollregion_left(state) + 1,
                scrollregion_right(state)
            );
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
        }
        KEY_SP_Q => {
            // Query DECSCUSR
            let mut reply: i32 = match get_cursor_shape(state.mode) as i32 {
                VTERM_PROP_CURSORSHAPE_BLOCK => 2,
                VTERM_PROP_CURSORSHAPE_UNDERLINE => 4,
                VTERM_PROP_CURSORSHAPE_BAR_LEFT => 6,
                _ => 0,
            };
            if (state.mode & MODE_CURSOR_BLINK) != 0 {
                reply -= 1;
            }
            let s = format!("1$r{reply} q");
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
        }
        KEY_QT_Q => {
            // Query DECSCA. An unprotected pen is 0, the default that the VT510 manual lists
            // first and xterm reports; libvterm reported 2, which the manual makes the same
            // (#769).
            let reply: i32 = if state.protected_cell != 0 { 1 } else { 0 };
            let s = format!("1$r{reply}\"q");
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, s.as_bytes());
        }
        KEY_GT_4_M if !overflow => {
            // Query modifyOtherKeys, as libghostty-vt
            let mut s = b"1$r".to_vec();
            s.extend_from_slice(&modify_other_keys_report(state));
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, &s);
        }
        _ => {
            vterm_push_output_str_bytes(state.vt(), C1_DCS, true, b"0$r");
        }
    }
}

/// Answers an XTGETTCAP request once the whole string has arrived, with one reply for each name,
/// in order, in one write (#771). A request longer than `xtgettcap::MAX_REQUEST_LEN` gets none.
fn request_termcap(state: &mut VTermStateFull, frag: VTermStringFragment) {
    let Some(request) = whole_string(
        &mut state.termcap_request,
        &frag,
        xtgettcap::MAX_REQUEST_LEN,
    ) else {
        return;
    };
    let mut replies = Vec::new();
    xtgettcap::push_replies(&mut replies, &request);
    vterm_push_output_bytes_slice(state.vt(), &replies);
}

fn on_dcs(command: &[u8], frag: VTermStringFragment, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    // The fallback sees DECRQSS and XTGETTCAP too: every DCS triggers TermRequest
    // (`:help TermRequest`).
    let handled = match command {
        b"$q" => {
            request_status_string(state, frag);
            true
        }
        b"+q" => {
            request_termcap(state, frag);
            true
        }
        _ => false,
    };
    if let Some(fallbacks) = state.fallbacks
        && let Some(cb) = fallbacks.dcs
        && cb(command, frag, state.term_opt().as_mut()) != 0
    {
        return 1;
    }

    i32::from(handled)
}

fn on_apc(frag: VTermStringFragment, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    if let Some(fallbacks) = state.fallbacks
        && let Some(cb) = fallbacks.apc
        && cb(frag, state.term_opt().as_mut()) != 0
    {
        return 1;
    }
    0
}

fn on_pm(frag: VTermStringFragment, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    if let Some(fallbacks) = state.fallbacks
        && let Some(cb) = fallbacks.pm
        && cb(frag, state.term_opt().as_mut()) != 0
    {
        return 1;
    }
    0
}

fn on_sos(frag: VTermStringFragment, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    if let Some(fallbacks) = state.fallbacks
        && let Some(cb) = fallbacks.sos
        && cb(frag, state.term_opt().as_mut()) != 0
    {
        return 1;
    }
    0
}

fn on_resize(rows: i32, cols: i32, state: Option<&mut VTermStateFull>) -> i32 {
    let state = state.unwrap();
    // The editor's resize ends a synchronized update (mode 2026), as libghostty-vt's
    // `Handler.resize` does: the program draws its picture again at the new size, and the editor
    // tells it the size only when it shows the screen. A program's own switch to 132 columns
    // (DECCOLM) doesn't come through here, and keeps the update (#850).
    if (state.mode & MODE_SYNCHRONIZED_OUTPUT) != 0 {
        let _ = settermprop_bool(state, VTERM_PROP_SYNCOUTPUT, 0);
    }
    state.requested_cols = cols;
    // In 132-column mode the terminal keeps its width and follows only the embedder's height (#644).
    if (state.mode & MODE_132_COLUMNS) != 0 {
        if rows != state.rows {
            resize_grid(state, rows, DECCOLM_COLUMNS);
        }
    } else {
        resize_grid(state, rows, cols);
    }
    1
}

/// Resizes the terminal: the screen layer reflows the primary screen and moves its rows between the
/// screen and history.
fn resize_grid(state: &mut VTermStateFull, rows: i32, cols: i32) {
    let state_ref = &mut *state;
    let oldpos = state_ref.pos;

    if cols != state_ref.cols {
        let mut newtabstops = vec![0u8; (cols as usize).div_ceil(8)];

        let mut col: i32 = 0;
        while col < state_ref.cols && col < cols {
            let mask = 1u8 << (col & 7);
            if (state_ref.tabstops[(col >> 3) as usize] & mask) != 0 {
                newtabstops[(col >> 3) as usize] |= mask;
            } else {
                newtabstops[(col >> 3) as usize] &= !mask;
            }
            col += 1;
        }

        while col < cols {
            let mask = 1u8 << (col & 7);
            if col % 8 == 0 {
                newtabstops[(col >> 3) as usize] |= mask;
            } else {
                newtabstops[(col >> 3) as usize] &= !mask;
            }
            col += 1;
        }

        state_ref.tabstops = newtabstops;
    }

    let old_rows = state_ref.rows;
    let old_cols = state_ref.cols;
    state_ref.rows = rows;
    state_ref.cols = cols;

    // A change of size resets the scroll region and the left and right margins to the whole screen,
    // for both screens, as libghostty-vt's `resize` and xterm's `ScreenResize` do (#751). Origin
    // mode and DECLRMM stay, as in libghostty-vt.
    if rows != old_rows || cols != old_cols {
        state_ref.scrollregion_top = 0;
        state_ref.scrollregion_bottom = -1;
        state_ref.scrollregion_left = 0;
        state_ref.scrollregion_right = -1;
    }

    if let Some(callbacks) = state_ref.callbacks
        && let Some(resize_cb) = callbacks.resize
    {
        let lineinfos = std::mem::take(&mut *state_ref.lineinfos.borrow_mut());
        // The primary screen's prompt is cleared only while its cursor writes a prompt or input,
        // as libghostty-vt's `promptRedrawStart` checks (#691).
        let primary_cursor = if state_ref.bufidx() == BUFIDX_PRIMARY {
            state_ref.semantic_cursor
        } else {
            state_ref.inactive_semantic_cursor
        };
        let mut fields = VTermStateFields {
            pos: state_ref.pos,
            lineinfos,
            inactive_pos: state_ref.inactive_pos,
            saved: state_ref.saved.map(|saved| {
                saved.map(|saved| VTermSavedPos {
                    pos: saved.pos,
                    at_phantom: saved.at_phantom != 0,
                })
            }),
            default_fg: state_ref.default_fg,
            default_bg: state_ref.default_bg,
            prompt_redraw: if primary_cursor.content == SemanticContent::Output {
                PromptRedraw::Off
            } else {
                state_ref.prompt_redraw
            },
        };
        let _ = resize_cb(rows, cols, &mut fields, state_ref.screen_opt());
        state_ref.pos = fields.pos;
        state_ref.inactive_pos = fields.inactive_pos;
        *state_ref.lineinfos.borrow_mut() = fields.lineinfos;
        // The screen moved each saved cursor with its text. As libghostty-vt does, a pending wrap
        // that is no longer at the right edge becomes a move one column right (#653).
        for (saved, moved) in state_ref.saved.iter_mut().zip(fields.saved) {
            if let (Some(saved), Some(moved)) = (saved.as_mut(), moved) {
                saved.pos = moved.pos;
                saved.at_phantom = i32::from(moved.at_phantom);
                if saved.at_phantom != 0 && saved.pos.col < cols - 1 {
                    saved.at_phantom = 0;
                    saved.pos.col += 1;
                }
            }
        }
    } else if rows != old_rows {
        let mut lineinfos = state_ref.lineinfos.borrow_mut();
        for bufidx in BUFIDX_PRIMARY..=BUFIDX_ALTSCREEN {
            if lineinfos[bufidx].is_empty() {
                continue;
            }
            lineinfos[bufidx].resize(rows as usize, VTermLineInfo::default());
        }
    }

    if state.at_phantom != 0 && state.pos.col < cols - 1 {
        state.at_phantom = 0;
        state.pos.col += 1;
    }

    if state.pos.row < 0 {
        state.pos.row = 0;
    }
    if state.pos.row >= rows {
        state.pos.row = rows - 1;
    }
    if state.pos.col < 0 {
        state.pos.col = 0;
    }
    if state.pos.col >= cols {
        state.pos.col = cols - 1;
    }

    updatecursor(state, &oldpos, 1);
}

static PARSER_CALLBACKS: VTermParserCallbacks = VTermParserCallbacks {
    text: Some(on_text),
    control: Some(on_control),
    escape: Some(on_escape),
    csi: Some(on_csi),
    osc: Some(on_osc),
    dcs: Some(on_dcs),
    apc: Some(on_apc),
    pm: Some(on_pm),
    sos: Some(on_sos),
    resize: Some(on_resize),
};

pub fn vterm_obtain_state(vt: &mut VTerm) -> &mut VTermStateFull {
    if vt.state.is_none() {
        vt.state = Some(vterm_state_new(vt));
        vterm_parser_set_callbacks(vt, Some(&PARSER_CALLBACKS));
    }
    vt.state_mut_opt().unwrap()
}

pub fn vterm_state_reset(state: &mut VTermStateFull, hard: i32) {
    // A full reset (RIS) leaves the alternate screen through the property that the screen layer
    // and the terminal follow, so that the primary screen is shown and erased below (#552).
    if hard != 0 && (state.mode & MODE_ALT_SCREEN) != 0 {
        let _ = settermprop_bool(state, VTERM_PROP_ALTSCREEN, 0);
    }

    state.scrollregion_top = 0;
    state.scrollregion_bottom = -1;
    state.scrollregion_left = 0;
    state.scrollregion_right = -1;

    set_mode_bit(&mut state.mode, MODE_KEYPAD, false);
    set_mode_bit(&mut state.mode, MODE_CURSOR, false);
    set_mode_bit(&mut state.mode, MODE_AUTOWRAP, true);
    set_mode_bit(&mut state.mode, MODE_INSERT, false);
    set_mode_bit(&mut state.mode, MODE_ORIGIN, false);
    set_mode_bit(&mut state.mode, MODE_LEFTRIGHTMARGIN, false);
    // Both resets turn reverse wraparound off, as in libghostty-vt's `softReset` (#642).
    set_mode_bit(&mut state.mode, MODE_REVERSE_WRAP, false);
    set_mode_bit(&mut state.mode, MODE_REVERSE_WRAP_EXTENDED, false);
    state.modify_other_keys = ModifyOtherKeys::Unset;
    state.modify_other_keys_mask = 0;

    // A soft reset (DECSTR) keeps the other modes, the tab stops and these keyboard settings, as in
    // xterm and libghostty-vt; a full reset restores their defaults (#552).
    if hard != 0 {
        set_mode_bit(&mut state.mode, MODE_NEWLINE, false);
        set_mode_bit(&mut state.mode, MODE_BRACKETPASTE, false);
        set_mode_bit(&mut state.mode, MODE_REPORT_FOCUS, false);
        state.mouse_tracking = MouseTracking::None;
        state.mouse_format = MouseFormat::X10;
        set_mode_bit(&mut state.mode, MODE_ALT_SCROLL, false);
        if (state.mode & MODE_SYNCHRONIZED_OUTPUT) != 0 {
            let _ = settermprop_bool(state, VTERM_PROP_SYNCOUTPUT, 0);
        }
        if (state.mode & MODE_THEME_UPDATES) != 0 {
            let _ = settermprop_bool(state, VTERM_PROP_THEMEUPDATES, 0);
        }
        // RIS turns reverse video off, as in xterm and libghostty-vt; DECSTR keeps it (#554).
        if (state.mode & MODE_SCREEN) != 0 {
            let _ = settermprop_bool(state, VTERM_PROP_REVERSE, 0);
        }

        set_mode_bit(&mut state.mode, MODE_BACKARROW, false);
        set_mode_bit(&mut state.mode, MODE_IGNORE_KEYPAD_WITH_NUMLOCK, true);
        set_mode_bit(&mut state.mode, MODE_ALT_ESC_PREFIX, true);
        set_mode_bit(&mut state.mode, MODE_ALT_SENDS_ESCAPE, false);
        set_mode_bit(&mut state.mode, MODE_SAVE_CURSOR, false);
        set_mode_bit(&mut state.mode, MODE_INBAND_RESIZE, false);
        set_mode_bit(&mut state.mode, MODE_VISIBILITY_REPORTS, false);
        // RIS resets win32-input-mode and DECSTR keeps it, as in libghostty-vt.
        set_mode_bit(&mut state.mode, MODE_WIN32_INPUT, false);
        state.key_encoding_stacks = Default::default();

        for col in 0..state.cols {
            if col % 8 == 0 {
                set_col_tabstop(state, col);
            } else {
                clear_col_tabstop(state, col);
            }
        }
    }

    // DECSTR keeps double-width and double-height lines, as xterm does; RIS makes every line
    // single width (#562).
    if hard != 0 {
        for row in 0..state.rows {
            set_lineinfo(state, row, FORCE, DWL_OFF, DHL_OFF);
        }
    }

    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.initpen
    {
        let _ = cb(state.screen_opt());
    }

    vterm_state_resetpen(state);

    // Both resets undo OSC 4, as in xterm and libghostty-vt (#561).
    if state.palette.reset_all() {
        let _ = settermprop_bool(state, VTERM_PROP_PALETTE, 1);
    }

    reset_charsets(state);

    state.protected_cell = 0;

    let _ = settermprop_bool(state, VTERM_PROP_CURSORVISIBLE, 1);
    select_default_cursor(state);

    if hard != 0 {
        state.pos.row = 0;
        state.pos.col = 0;
        state.at_phantom = 0;

        // RIS forgets the last printed character, so REP has nothing to repeat and a combining
        // character doesn't extend the erased cluster, as libghostty-vt's `fullReset` clears
        // `previous_char` (#579).
        state.grapheme_len = 0;
        state.grapheme_truncated = false;
        state.grapheme_last = 0;
        state.grapheme_state = 0;
        state.combine_width = 0;
        state.combine_pos = VTermPos { row: -1, col: 0 };
        state.combine_unwritten = false;

        let rect = VTermRect {
            start_row: 0,
            end_row: state.rows,
            start_col: 0,
            end_col: state.cols,
        };
        erase(state, rect, 0);
        // The erased top row no longer continues a line in history, as libghostty-vt's
        // `fullReset` replaces every row (#890).
        end_wrap_into(state, 0);
        // RIS forgets what OSC 133 said the cursor writes and the rows' prompt marks, as
        // libghostty-vt's `fullReset` resets the primary screen and removes the alternate one. The
        // alternate screen's state needs no reset: every switch to it copies this one (#690).
        state.semantic_cursor = SemanticCursor::default();
        clear_prompt_marks(state, 0, state.rows);
        // RIS returns OSC 133's `redraw` option to `redraw=0`, as the terminal starts with it.
        // libghostty-vt's `fullReset` sets `redraw=1`, the default of `Terminal.init`, although
        // its C API starts the terminal with `redraw=0`; a resize after `reset` in a shell that
        // never sends the option then clears prompt lines that the shell doesn't redraw (#691).
        state.prompt_redraw = PromptRedraw::Off;

        // RIS empties the alternate screen and makes its lines single width, as libghostty-vt's
        // `fullReset` removes that screen, so 1047 and 47 don't show it again (#652).
        state.lineinfos.borrow_mut()[BUFIDX_ALTSCREEN].fill(VTermLineInfo::default());
        if let Some(screen) = state.screen_opt() {
            vterm_screen_clear_altscreen(screen);
        }
        state.inactive_pos = VTermPos::default();
        // RIS leaves 132-column mode for the embedder's width, as xterm returns to 80 columns, and
        // turns mode 40 off, as libghostty-vt does. The screen is already erased, so the resize
        // leaves history unchanged (#644).
        set_mode_bit(&mut state.mode, MODE_ALLOW_DECCOLM, false);
        if (state.mode & MODE_132_COLUMNS) != 0 {
            set_mode_bit(&mut state.mode, MODE_132_COLUMNS, false);
            if state.cols != state.requested_cols {
                resize_grid(state, state.rows, state.requested_cols);
            }
        }
    }

    // After either reset, DECRC restores the home position with the defaults, as in xterm and
    // libghostty-vt: DECSTR forgets the active screen's saved cursor and RIS both (#552).
    if hard != 0 {
        state.saved = [None, None];
    } else {
        state.saved[state.bufidx()] = None;
    }

    // RIS forgets the modes XTSAVE saved, so XTRESTORE restores the values RIS just gave them, as
    // libghostty-vt's `fullReset` clears its saved modes. DECSTR keeps them, as there (#550).
    if hard != 0 {
        state.saved_modes = SavedModes::current(state);
    }
}

pub fn vterm_state_set_callbacks(
    state: &mut VTermStateFull,
    callbacks: Option<&'static VTermStateCallbacks>,
) {
    if let Some(cbs) = callbacks {
        state.callbacks = Some(cbs);

        if let Some(cb) = cbs.initpen {
            let _ = cb(state.screen_opt());
        }
    } else {
        state.callbacks = None;
    }
}

pub fn vterm_state_set_unrecognised_fallbacks(
    state: &mut VTermStateFull,
    fallbacks: Option<&'static VTermStateFallbacks>,
    user: Option<TermId>,
) {
    if let Some(fbs) = fallbacks {
        state.fallbacks = Some(fbs);
        if let Some(user) = user {
            state.set_outdata(user);
        }
    } else {
        state.fallbacks = None;
    }
}

pub fn vterm_state_set_termprop(
    state: &mut VTermStateFull,
    prop: VTermProp,
    val: &mut VTermValue,
) -> i32 {
    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.settermprop
        && cb(prop, val, state.screen_opt()) == 0
    {
        return 0;
    }

    match prop {
        VTERM_PROP_TITLE | VTERM_PROP_ICONNAME => 1,
        VTERM_PROP_CURSORVISIBLE => {
            set_mode_bit(&mut state.mode, MODE_CURSOR_VISIBLE, val.boolean());
            1
        }
        VTERM_PROP_CURSORBLINK => {
            set_mode_bit(&mut state.mode, MODE_CURSOR_BLINK, val.boolean());
            1
        }
        VTERM_PROP_CURSORSHAPE => {
            set_cursor_shape(&mut state.mode, val.number() as u32);
            1
        }
        VTERM_PROP_REVERSE => {
            set_mode_bit(&mut state.mode, MODE_SCREEN, val.boolean());
            1
        }
        VTERM_PROP_ALTSCREEN => {
            if val.boolean() != ((state.mode & MODE_ALT_SCREEN) != 0) {
                state.inactive_pos = state.pos;
                std::mem::swap(
                    &mut state.semantic_cursor,
                    &mut state.inactive_semantic_cursor,
                );
            }
            set_mode_bit(&mut state.mode, MODE_ALT_SCREEN, val.boolean());
            1
        }
        VTERM_PROP_FOCUSREPORT => {
            set_mode_bit(&mut state.mode, MODE_REPORT_FOCUS, val.boolean());
            1
        }
        VTERM_PROP_THEMEUPDATES => {
            set_mode_bit(&mut state.mode, MODE_THEME_UPDATES, val.boolean());
            1
        }
        VTERM_PROP_SYNCOUTPUT => {
            set_mode_bit(&mut state.mode, MODE_SYNCHRONIZED_OUTPUT, val.boolean());
            1
        }
        VTERM_PROP_PALETTE => 1,
        _ => 0,
    }
}

/// Sends the in-band resize report (`CSI 48 ; rows ; columns ; 0 ; 0 t`) if the program has set
/// mode 2048. Nvim doesn't know the size of a cell in pixels, so the pixel sizes are 0, as the
/// specification allows (#646).
pub fn vterm_state_report_size(state: &mut VTermStateFull) {
    if (state.mode & MODE_INBAND_RESIZE) != 0 {
        let s = format!("48;{};{};0;0t", state.rows, state.cols);
        vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s.as_bytes());
    }
}

/// Sends the visibility report: `CSI ? 999 ; 1 n` if the terminal may be visible, `CSI ? 999 ; 2 n`
/// if it isn't (#645).
fn push_visibility_report(state: &mut VTermStateFull) {
    let s: &[u8] = if state.visible {
        b"?999;1n"
    } else {
        b"?999;2n"
    };
    vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, s);
}

/// Sets whether the terminal may be visible. If that changes while the program has set mode 2033,
/// the program gets a visibility report (#645).
pub fn vterm_state_set_visible(state: &mut VTermStateFull, visible: bool) {
    if state.visible == visible {
        return;
    }
    state.visible = visible;
    if (state.mode & MODE_VISIBILITY_REPORTS) != 0 {
        push_visibility_report(state);
    }
}

pub fn vterm_state_focus_in(state: &mut VTermStateFull) {
    if (state.mode & MODE_REPORT_FOCUS) != 0 {
        vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, b"I");
    }
}

pub fn vterm_state_focus_out(state: &mut VTermStateFull) {
    if (state.mode & MODE_REPORT_FOCUS) != 0 {
        vterm_push_output_ctrl_bytes(state.vt(), C1_CSI, b"O");
    }
}

/// The key encoder options of the active screen (libghostty-vt's `Options.fromTerminal`).
pub(crate) fn vterm_state_key_encode_options(state: &VTermStateFull) -> key_encode::Options {
    key_encode::Options {
        cursor_key_application: (state.mode & MODE_CURSOR) != 0,
        keypad_key_application: (state.mode & MODE_KEYPAD) != 0,
        backarrow_key_mode: (state.mode & MODE_BACKARROW) != 0,
        ignore_keypad_with_numlock: (state.mode & MODE_IGNORE_KEYPAD_WITH_NUMLOCK) != 0,
        alt_esc_prefix: (state.mode & MODE_ALT_ESC_PREFIX) != 0,
        modify_other_keys: state.modify_other_keys,
        modify_other_keys_mask: state.modify_other_keys_mask,
        kitty_flags: state.key_encoding_stacks[state.bufidx()].current(),
        win32_input: false,
    }
}

/// Whether LNM (mode 20) is set.
pub(crate) fn vterm_state_newline_mode(state: &VTermStateFull) -> bool {
    (state.mode & MODE_NEWLINE) != 0
}

/// Whether the program set win32-input-mode (mode 9001). The terminal decides whether to send key
/// records, as libghostty-vt's `Options.fromTerminal` leaves `win32_input` to its caller.
pub(crate) fn vterm_state_win32_input_mode(state: &VTermStateFull) -> bool {
    (state.mode & MODE_WIN32_INPUT) != 0
}

/// The mouse tracking mode and report format that the program selected.
pub(crate) fn vterm_state_mouse_modes(state: &VTermStateFull) -> (MouseTracking, MouseFormat) {
    (state.mouse_tracking, state.mouse_format)
}

/// The cursor key that each line of vertical wheel scrolling sends while alternate scroll mode
/// (1007) is set and the alternate screen is shown, as xterm and the Ghostty application send it:
/// CUU or CUD, in SS3 form while DECCKM is set (#549). `None` otherwise.
pub(crate) fn vterm_state_alternate_scroll_key(
    state: &VTermStateFull,
    up: bool,
) -> Option<&'static [u8]> {
    if (state.mode & (MODE_ALT_SCROLL | MODE_ALT_SCREEN)) != (MODE_ALT_SCROLL | MODE_ALT_SCREEN) {
        return None;
    }
    Some(match ((state.mode & MODE_CURSOR) != 0, up) {
        (false, true) => b"\x1b[A",
        (false, false) => b"\x1b[B",
        (true, true) => b"\x1bOA",
        (true, false) => b"\x1bOB",
    })
}

#[cfg(test)]
pub fn vterm_state_get_lineinfo(state: &VTermStateFull, row: i32) -> VTermLineInfo {
    state.lineinfo_at(row as usize)
}

pub fn vterm_state_set_selection_callbacks(
    state: &mut VTermStateFull,
    callbacks: Option<&'static VTermSelectionCallbacks>,
    user: Option<TermId>,
    buflen: usize,
) {
    state.selection.callbacks = callbacks;
    if let Some(user) = user {
        state.set_outdata(user);
    }
    state.selection.buffer = vec![0u8; buflen];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_ascii_before_printable_ascii_is_a_one_column_cluster() {
        // on_text() writes a printable ASCII character that another one follows without the
        // general path. These are the general path's own answers for it: whatever came before,
        // the next character starts a new cluster and leaves PRINTABLE_ASCII_GRAPHEME_STATE, and
        // the character takes one column and is stored as itself.
        let before = [
            None,
            Some('x'),
            Some('\u{0301}'),
            Some('\u{200D}'),
            Some('\u{1F600}'),
            Some('\u{1F1E6}'),
            Some('\u{0915}'),
            Some('\u{094D}'),
            Some('\u{1100}'),
            Some('\u{0600}'),
            Some('\u{0644}'),
        ];
        for a in 0x20u32..0x7f {
            let text = [a as u8];
            let mut size = 1;
            let cells =
                utf_cluster_info_len(utf_ptr2_str_char_info_len(&text, size), &mut size).cells;
            assert_eq!(cells, 1, "width of {a:#x}");
            assert_eq!(schar_from_bytes(&text), schar_from_ascii(a as u8));
            for prev in before {
                let mut gstate = GRAPHEME_STATE_INIT;
                if let Some(prev) = prev {
                    grapheme_break_stateful_to(
                        prev as i32,
                        utf8proc_get_property(a as i32),
                        &mut gstate,
                    );
                    assert_eq!(
                        gstate, PRINTABLE_ASCII_GRAPHEME_STATE,
                        "{prev:?} then {a:#x}"
                    );
                }
                for b in 0x20u32..0x7f {
                    let mut next = gstate;
                    let mut i = 0;
                    assert!(
                        !continues_cluster(&[b], &mut i, a, &mut next),
                        "{a:#x} {b:#x}"
                    );
                    assert_eq!(i, 0);
                    assert_eq!(
                        next, PRINTABLE_ASCII_GRAPHEME_STATE,
                        "{prev:?} {a:#x} {b:#x}"
                    );
                }
            }
        }
    }

    #[test]
    fn unbase64one_and_csi_arg_helpers_work() {
        assert_eq!(unbase64one(b'A'), 0);
        assert_eq!(unbase64one(b'Z'), 25);
        assert_eq!(unbase64one(b'a'), 26);
        assert_eq!(unbase64one(b'z'), 51);
        assert_eq!(unbase64one(b'0'), 52);
        assert_eq!(unbase64one(b'9'), 61);
        assert_eq!(unbase64one(b'+'), 62);
        assert_eq!(unbase64one(b'/'), 63);
        assert_eq!(unbase64one(b'='), 0xff);

        let missing = i64::from(CSI_ARG_MISSING);
        assert!(csi_arg_is_missing(missing));
        assert_eq!(csi_arg_or(missing, 5), 5);
        assert_eq!(csi_arg_count(missing), 1);
        assert_eq!(csi_arg_count(0), 1);
        assert_eq!(csi_arg_count(4), 4);
    }

    #[test]
    fn version_string_names_the_product_and_its_version() {
        // XTVERSION's reply is `name(version)`, with the version that `--version` prints after the
        // name, without its `v` (#768).
        let name = crate::branding::DISPLAY_NAME;
        for (long_version, version) in [
            ("v0.14.0-dev-198+g80f311620d", "0.14.0-dev-198+g80f311620d"),
            ("v0.14.0", "0.14.0"),
        ] {
            assert_eq!(
                version_string(&format!("{name} {long_version}")),
                format!(">|{name}({version})")
            );
        }
    }
}
