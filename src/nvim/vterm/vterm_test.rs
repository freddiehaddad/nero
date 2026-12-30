//! VTerm unit-test callback and inspection harness (`test/unit/fixtures/vterm_test.c`).
#![forbid(unsafe_code)]

use crate::terminal::TermId;
use crate::vterm::parser::{CSI_ARG_FLAG_MORE, CSI_ARG_MISSING, VTermStringFragment};
use std::io::Write;
use std::sync::Mutex;

use crate::api::ui::MAX_SCHAR_SIZE;
use crate::grid::{Schar, schar_get_bytes};
use crate::mbyte::utf_slice2_char_info;
use crate::vterm::history::{HistoryRow, SbHistory, SbRow, pop_line};
use crate::vterm::keyboard::{VTermColor, VTermStateFull};
use crate::vterm::mouse::VTermPos;
use crate::vterm::pen::{
    VTERM_ATTR_BACKGROUND, VTERM_ATTR_BASELINE, VTERM_ATTR_BLINK, VTERM_ATTR_BOLD,
    VTERM_ATTR_CONCEAL, VTERM_ATTR_DIM, VTERM_ATTR_FONT, VTERM_ATTR_FOREGROUND, VTERM_ATTR_ITALIC,
    VTERM_ATTR_OVERLINE, VTERM_ATTR_REVERSE, VTERM_ATTR_SMALL, VTERM_ATTR_STRIKE,
    VTERM_ATTR_UNDERLINE, VTERM_ATTR_UNDERLINE_COLOR, VTERM_ATTR_URI, VTERM_NO_UNDERLINE_COLOR,
    VTERM_VALUETYPE_BOOL, VTERM_VALUETYPE_COLOR, VTERM_VALUETYPE_INT, VTermAttr, VTermProp,
    VTermRect, VTermValue, VTermValueType,
};
use crate::vterm::screen::{
    PromptMark, SbLineRow, ScreenCell, VTERM_PROP_ALTSCREEN, VTERM_PROP_REVERSE, VTermGlyphInfo,
    VTermLineInfo, VTermScreen, VTermScreenCell,
};
use crate::vterm::state::{
    TEXT_CODEPOINTS, VTERM_PROP_CURSORBLINK, VTERM_PROP_CURSORSHAPE, VTERM_PROP_CURSORVISIBLE,
    VTERM_PROP_FOCUSREPORT, VTERM_PROP_ICONNAME, VTERM_PROP_PALETTE, VTERM_PROP_SYNCOUTPUT,
    VTERM_PROP_THEMEUPDATES, VTERM_PROP_TITLE, VTermSelectionMask,
};

pub type VTermAttrMask = i32;

const CSI_ARG_MASK: i64 = !((1u64 << 31) as i64);

const VTERM_VALUETYPE_STRING: VTermValueType = 3;

pub(crate) const VTERM_N_ATTRS: VTermAttr = 17;

const VTERM_ATTR_BOLD_MASK: VTermAttrMask = 1 << 0;
const VTERM_ATTR_UNDERLINE_MASK: VTermAttrMask = 1 << 1;
const VTERM_ATTR_ITALIC_MASK: VTermAttrMask = 1 << 2;
const VTERM_ATTR_BLINK_MASK: VTermAttrMask = 1 << 3;
const VTERM_ATTR_REVERSE_MASK: VTermAttrMask = 1 << 4;
const VTERM_ATTR_CONCEAL_MASK: VTermAttrMask = 1 << 5;
const VTERM_ATTR_STRIKE_MASK: VTermAttrMask = 1 << 6;
const VTERM_ATTR_FONT_MASK: VTermAttrMask = 1 << 7;
const VTERM_ATTR_FOREGROUND_MASK: VTermAttrMask = 1 << 8;
const VTERM_ATTR_BACKGROUND_MASK: VTermAttrMask = 1 << 9;
const VTERM_ATTR_SMALL_MASK: VTermAttrMask = 1 << 10;
const VTERM_ATTR_BASELINE_MASK: VTermAttrMask = 1 << 11;
const VTERM_ATTR_URI_MASK: VTermAttrMask = 1 << 12;
const VTERM_ATTR_DIM_MASK: VTermAttrMask = 1 << 13;
const VTERM_ATTR_OVERLINE_MASK: VTermAttrMask = 1 << 14;
const VTERM_ATTR_UNDERLINE_COLOR_MASK: VTermAttrMask = 1 << 15;

struct StatePenRecord {
    bold: i32,
    underline: i32,
    italic: i32,
    blink: i32,
    reverse: i32,
    conceal: i32,
    strike: i32,
    font: i32,
    small: i32,
    baseline: i32,
    dim: i32,
    overline: i32,
    foreground: VTermColor,
    background: VTermColor,
    underline_color: VTermColor,
}

struct VTermTestState {
    state_pos: VTermPos,
    want_state_putglyph: bool,
    want_state_movecursor: bool,
    want_state_erase: bool,
    want_state_scrollrect: bool,
    want_state_moverect: bool,
    want_state_settermprop: bool,
    want_state_scrollback: bool,
    want_screen_scrollback: bool,
    want_screen_damage: bool,
    state_pen: StatePenRecord,
    /// While set, `screen_sb_pushline` keeps each line and the line info that history keeps in
    /// `sb_lines`, and `screen_sb_popline` takes the newest back, as a terminal's history does,
    /// instead of returning `ABCDE`.
    sb_keep: bool,
    sb_lines: Vec<(Vec<VTermScreenCell>, VTermLineInfo)>,
}

impl VTermTestState {
    const fn new() -> Self {
        Self {
            state_pos: VTermPos { row: 0, col: 0 },
            want_state_putglyph: false,
            want_state_movecursor: false,
            want_state_erase: false,
            want_state_scrollrect: false,
            want_state_moverect: false,
            want_state_settermprop: false,
            want_state_scrollback: false,
            want_screen_scrollback: false,
            want_screen_damage: false,
            state_pen: StatePenRecord {
                bold: 0,
                underline: 0,
                italic: 0,
                blink: 0,
                reverse: 0,
                conceal: 0,
                strike: 0,
                font: 0,
                small: 0,
                baseline: 0,
                dim: 0,
                overline: 0,
                foreground: VTermColor { bytes: [0; 4] },
                background: VTermColor { bytes: [0; 4] },
                underline_color: VTermColor { bytes: [0; 4] },
            },
            sb_keep: false,
            sb_lines: Vec::new(),
        }
    }
}

std::thread_local! {
    static VT_TEST_STATE: std::cell::RefCell<VTermTestState> =
        const { std::cell::RefCell::new(VTermTestState::new()) };
    static TEST_VT: std::cell::RefCell<Option<crate::vterm::mouse::VTerm>> =
        const { std::cell::RefCell::new(None) };
}

static TEST_OUTPUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn append_test_output(bytes: &[u8]) {
    TEST_OUTPUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend_from_slice(bytes);
}

fn take_test_output() -> Vec<u8> {
    let mut g = TEST_OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *g)
}

fn clear_test_output() {
    TEST_OUTPUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn push_frag_bytes(out: &mut Vec<u8>, frag: VTermStringFragment) {
    out.extend_from_slice(frag.as_bytes());
}

pub fn parser_text(bytes: &[u8], _user: Option<&mut VTermStateFull>) -> i32 {
    let mut out = b"text ".to_vec();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x20 || b == 0x7f || (0x80..0xa0).contains(&b) {
            break;
        }
        if i > 0 {
            out.push(b',');
        }
        let _ = write!(out, "{b:x}");
        i += 1;
    }
    out.push(b'\n');
    append_test_output(&out);
    i as i32
}

pub fn parser_csi<T>(
    leader: &[u8],
    args: &[i64],
    intermed: &[u8],
    command: u8,
    _user: Option<&mut T>,
) -> i32 {
    let mut out = Vec::new();
    let _ = write!(out, "csi {command:02x}");
    if !leader.is_empty() {
        out.extend_from_slice(b" L=");
        for &b in leader {
            let _ = write!(out, "{b:02x}");
        }
    }
    for (i, &a) in args.iter().enumerate() {
        let sep = if i > 0 { ',' } else { ' ' };
        if a == CSI_ARG_MISSING {
            let _ = write!(out, "{sep}*");
        } else {
            let val = a & CSI_ARG_MASK;
            let more = if (a & CSI_ARG_FLAG_MORE) != 0 {
                "+"
            } else {
                ""
            };
            let _ = write!(out, "{sep}{val}{more}");
        }
    }
    if !intermed.is_empty() {
        out.extend_from_slice(b" I=");
        for &b in intermed {
            let _ = write!(out, "{b:02x}");
        }
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn parser_osc<T>(command: i32, frag: VTermStringFragment, _user: Option<&mut T>) -> i32 {
    let mut out = b"osc ".to_vec();
    if frag.initial() {
        if command == -1 {
            out.push(b'[');
        } else {
            let _ = write!(out, "[{command};");
        }
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn parser_dcs<T>(command: &[u8], frag: VTermStringFragment, _user: Option<&mut T>) -> i32 {
    let mut out = b"dcs ".to_vec();
    if frag.initial() {
        out.push(b'[');
        out.extend_from_slice(command);
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn parser_apc<T>(frag: VTermStringFragment, _user: Option<&mut T>) -> i32 {
    let mut out = b"apc ".to_vec();
    if frag.initial() {
        out.push(b'[');
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn parser_pm<T>(frag: VTermStringFragment, _user: Option<&mut T>) -> i32 {
    let mut out = b"pm ".to_vec();
    if frag.initial() {
        out.push(b'[');
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn parser_sos<T>(frag: VTermStringFragment, _user: Option<&mut T>) -> i32 {
    let mut out = b"sos ".to_vec();
    if frag.initial() {
        out.push(b'[');
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn selection_set(
    mask: VTermSelectionMask,
    frag: VTermStringFragment,
    _user: Option<&mut TermId>,
) -> i32 {
    let mut out = Vec::new();
    let _ = write!(out, "selection-set mask={mask:04X} ");
    if frag.initial() {
        out.push(b'[');
    }
    push_frag_bytes(&mut out, frag);
    if frag.final_() {
        out.push(b']');
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

fn format_schar(out: &mut Vec<u8>, schar: Schar) {
    let mut buf = [0u8; MAX_SCHAR_SIZE];
    let len = schar_get_bytes(&mut buf, schar);
    let mut rest = &buf[..len];
    let mut did = false;
    while !rest.is_empty() && rest[0] != 0 {
        let chr = utf_slice2_char_info(rest);
        if did {
            out.push(b',');
        }
        if chr.len == 1 && chr.value >= 0x80 {
            let _ = write!(out, "??{:x}", chr.value);
        } else {
            let _ = write!(out, "{:x}", chr.value);
        }
        did = true;
        rest = &rest[chr.len as usize..];
    }
}

pub fn state_putglyph(
    info: &mut VTermGlyphInfo,
    pos: VTermPos,
    _user: Option<&mut VTermScreen>,
) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_putglyph) {
        return 1;
    }
    let mut out = b"putglyph ".to_vec();
    format_schar(&mut out, info.schar);
    let _ = write!(out, " {} {},{}", info.width, pos.row, pos.col);
    if info.protected_cell() != 0 {
        out.extend_from_slice(b" prot");
    }
    if info.dwl() != 0 {
        out.extend_from_slice(b" dwl");
    }
    let dhl = info.dhl();
    if dhl != 0 {
        let s = match dhl {
            1 => "top",
            2 => "bottom",
            _ => "?",
        };
        let _ = write!(out, " dhl-{s}");
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn state_movecursor<T>(
    pos: VTermPos,
    _oldpos: VTermPos,
    _visible: i32,
    _user: Option<&mut T>,
) -> i32 {
    let want = VT_TEST_STATE.with_borrow_mut(|st| {
        st.state_pos = pos;
        st.want_state_movecursor
    });
    let mut out = Vec::new();
    if want {
        let _ = writeln!(out, "movecursor {},{}", pos.row, pos.col);
    }
    append_test_output(&out);
    1
}

pub fn state_scrollrect(
    rect: VTermRect,
    downward: i32,
    rightward: i32,
    _user: Option<&mut VTermScreen>,
) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_scrollrect) {
        return 0;
    }
    let mut out = Vec::new();
    let _ = writeln!(
        out,
        "scrollrect {}..{},{}..{} => {:+},{:+}",
        rect.start_row, rect.end_row, rect.start_col, rect.end_col, downward, rightward
    );
    append_test_output(&out);
    1
}

pub fn state_moverect<T>(dest: VTermRect, src: VTermRect, _user: Option<&mut T>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_moverect) {
        return 0;
    }
    let mut out = Vec::new();
    let _ = writeln!(
        out,
        "moverect {}..{},{}..{} -> {}..{},{}..{}",
        src.start_row,
        src.end_row,
        src.start_col,
        src.end_col,
        dest.start_row,
        dest.end_row,
        dest.start_col,
        dest.end_col
    );
    append_test_output(&out);
    1
}

fn format_color_bytes(out: &mut Vec<u8>, col: &VTermColor) {
    if col.is_rgb() {
        let _ = write!(out, "rgb({},{},{}", col.red(), col.green(), col.blue());
    } else if col.is_indexed() {
        let _ = write!(out, "idx({}", col.idx());
    } else {
        let _ = write!(out, "invalid({}", col.type_byte());
    }
    if col.is_default_fg() {
        out.extend_from_slice(b",is_default_fg");
    }
    if col.is_default_bg() {
        out.extend_from_slice(b",is_default_bg");
    }
    out.push(b')');
}

pub fn print_color(col: &VTermColor) {
    let mut out = Vec::new();
    format_color_bytes(&mut out, col);
    append_test_output(&out);
}

const fn vterm_get_prop_type(prop: VTermProp) -> VTermValueType {
    match prop {
        VTERM_PROP_CURSORVISIBLE
        | VTERM_PROP_CURSORBLINK
        | VTERM_PROP_ALTSCREEN
        | VTERM_PROP_REVERSE
        | VTERM_PROP_FOCUSREPORT
        | VTERM_PROP_THEMEUPDATES
        | VTERM_PROP_SYNCOUTPUT
        | VTERM_PROP_PALETTE => VTERM_VALUETYPE_BOOL,
        VTERM_PROP_TITLE | VTERM_PROP_ICONNAME => VTERM_VALUETYPE_STRING,
        VTERM_PROP_CURSORSHAPE => VTERM_VALUETYPE_INT,
        _ => 0,
    }
}

pub fn state_settermprop<T>(prop: VTermProp, val: &mut VTermValue, _user: Option<&mut T>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_settermprop) {
        return 1;
    }
    let mut out = Vec::new();
    let errcode = match vterm_get_prop_type(prop) {
        VTERM_VALUETYPE_BOOL => {
            let s = if (*val).boolean() { "true" } else { "false" };
            let _ = writeln!(out, "settermprop {prop} {s}");
            1
        }
        VTERM_VALUETYPE_INT => {
            let _ = writeln!(out, "settermprop {prop} {}", (*val).number());
            1
        }
        VTERM_VALUETYPE_STRING => {
            let frag = (*val).string();
            let _ = write!(
                out,
                "settermprop {prop} {}\"",
                if frag.initial() { "[" } else { "" }
            );
            push_frag_bytes(&mut out, frag);
            let _ = writeln!(out, "\"{}", if frag.final_() { "]" } else { "" });
            0
        }
        VTERM_VALUETYPE_COLOR => {
            let _ = write!(out, "settermprop {prop} ");
            format_color_bytes(&mut out, &(*val).color());
            out.push(b'\n');
            1
        }
        _ => 0,
    };
    append_test_output(&out);
    errcode
}

pub fn state_erase(rect: VTermRect, selective: i32, _user: Option<&mut VTermScreen>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_erase) {
        return 1;
    }
    let mut out = Vec::new();
    let sel = if selective != 0 { " selective" } else { "" };
    let _ = writeln!(
        out,
        "erase {}..{},{}..{}{sel}",
        rect.start_row, rect.end_row, rect.start_col, rect.end_col
    );
    append_test_output(&out);
    1
}

pub fn state_setpenattr(
    attr: VTermAttr,
    val: &mut VTermValue,
    _user: Option<&mut VTermScreen>,
) -> i32 {
    VT_TEST_STATE.with_borrow_mut(|st| match attr {
        VTERM_ATTR_BOLD => st.state_pen.bold = i32::from(val.boolean()),
        VTERM_ATTR_UNDERLINE => st.state_pen.underline = val.number(),
        VTERM_ATTR_ITALIC => st.state_pen.italic = i32::from(val.boolean()),
        VTERM_ATTR_BLINK => st.state_pen.blink = i32::from(val.boolean()),
        VTERM_ATTR_REVERSE => st.state_pen.reverse = i32::from(val.boolean()),
        VTERM_ATTR_CONCEAL => st.state_pen.conceal = i32::from(val.boolean()),
        VTERM_ATTR_STRIKE => st.state_pen.strike = i32::from(val.boolean()),
        VTERM_ATTR_FONT => st.state_pen.font = val.number(),
        VTERM_ATTR_SMALL => st.state_pen.small = i32::from(val.boolean()),
        VTERM_ATTR_BASELINE => st.state_pen.baseline = val.number(),
        VTERM_ATTR_DIM => st.state_pen.dim = i32::from(val.boolean()),
        VTERM_ATTR_OVERLINE => st.state_pen.overline = i32::from(val.boolean()),
        VTERM_ATTR_FOREGROUND => st.state_pen.foreground = val.color(),
        VTERM_ATTR_BACKGROUND => st.state_pen.background = val.color(),
        VTERM_ATTR_UNDERLINE_COLOR => st.state_pen.underline_color = val.color(),
        _ => {}
    });
    if attr == VTERM_N_ATTRS { 0 } else { 1 }
}

pub fn state_sb_clear(_user: Option<&mut VTermScreen>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_scrollback) {
        return 1;
    }
    append_test_output(b"sb_clear\n");
    0
}

pub fn state_full_reset(_user: Option<&mut VTermScreen>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_state_scrollback) {
        return 1;
    }
    append_test_output(b"full_reset\n");
    0
}

pub fn screen_damage(rect: VTermRect, _user: Option<&mut TermId>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_screen_damage) {
        return 1;
    }
    let mut out = Vec::new();
    let _ = writeln!(
        out,
        "damage {}..{},{}..{}",
        rect.start_row, rect.end_row, rect.start_col, rect.end_col
    );
    append_test_output(&out);
    1
}

/// Checks that a row of history made of `cells`, and of `row` if the screen lent it, gives back
/// `cells` and has the text that the terminal's buffer showed for them before history kept rows
/// compactly (#523).
fn check_history_row(row: Option<SbRow<'_>>, cells: &[VTermScreenCell], info: VTermLineInfo) {
    let mut kept = HistoryRow::default();
    match row {
        Some(row) => kept.encode_row(row, info),
        None => kept.encode_cells(cells, info),
    }
    assert!(
        kept.cells().eq(cells.iter().copied()),
        "a row of history doesn't give back its cells"
    );
    assert_eq!(kept.cols(), cells.len());
    let mut text = Vec::new();
    let mut line_len = 0;
    let mut col = 0;
    let mut glyph = [0u8; MAX_SCHAR_SIZE];
    while col < cells.len() {
        let cell = cells[col];
        if cell.schar != 0 {
            let len = crate::grid::schar_get_adv(&mut glyph, cell.schar);
            text.extend_from_slice(&glyph[..len]);
            line_len = text.len();
        } else {
            text.push(b' ');
        }
        col += cell.width as usize;
    }
    text.truncate(line_len);
    assert_eq!(kept.text(), &text[..]);
}

/// Prints `sb_pushline`, the line's width, its prompt mark if it has one, and its characters.
/// Checks that a row of history gives back the line's cells and the text that the terminal's
/// buffer showed for them.
pub fn screen_sb_pushline(row: SbRow<'_>, info: VTermLineInfo, _user: Option<&mut TermId>) -> i32 {
    let cells: Vec<VTermScreenCell> = (0..row.cols()).map(|col| row.cell(col)).collect();
    check_history_row(Some(row), &cells, info);
    if !VT_TEST_STATE.with_borrow(|st| st.want_screen_scrollback) {
        return 1;
    }
    let cells = &cells[..];
    let cols = cells.len() as i32;
    let mut eol = cells.len();
    while eol > 0 && cells[eol - 1].schar == 0 {
        eol -= 1;
    }
    let mut out = Vec::new();
    let mark_name = match info.prompt_mark() {
        PromptMark::None => "",
        PromptMark::Prompt => " prompt",
        PromptMark::Continuation => " continuation",
    };
    let _ = write!(out, "sb_pushline {cols}{mark_name} =");
    for cell in &cells[..eol] {
        out.push(b' ');
        format_schar(&mut out, cell.schar);
    }
    out.push(b'\n');
    append_test_output(&out);
    VT_TEST_STATE.with_borrow_mut(|st| {
        if st.sb_keep {
            st.sb_lines.push((cells.to_vec(), info));
        }
    });
    1
}

/// The harness's history, oldest row first, as `pop_line` takes rows back from it.
impl SbHistory for Vec<(Vec<VTermScreenCell>, VTermLineInfo)> {
    fn rows(&self) -> usize {
        self.len()
    }
    fn cols(&self, i: usize) -> usize {
        self[self.len() - 1 - i].0.len()
    }
    fn info(&self, i: usize) -> VTermLineInfo {
        self[self.len() - 1 - i].1
    }
    fn append_cells(&self, i: usize, cells: &mut Vec<VTermScreenCell>) {
        cells.extend_from_slice(&self[self.len() - 1 - i].0);
    }
    fn starts_wide(&self, i: usize) -> bool {
        self[self.len() - 1 - i]
            .0
            .first()
            .is_some_and(|cell| cell.width == 2)
    }
    fn remove_newest(&mut self, n: usize) {
        self.truncate(self.len() - n);
    }
    fn replace_newest(&mut self, cells: &[VTermScreenCell], info: VTermLineInfo) {
        check_history_row(None, cells, info);
        *self.last_mut().unwrap() = (cells.to_vec(), info);
    }
}

/// Prints `sb_popline`, the width of the rows the line returns to, the number of rows of history
/// it takes back if more than one, and the number of cells that stay in history if the line
/// doesn't fit.
pub fn screen_sb_popline(
    cols: i32,
    whole: bool,
    cells: &mut Vec<VTermScreenCell>,
    rows: &mut Vec<SbLineRow>,
    keep: &mut dyn FnMut(&[VTermScreenCell]) -> usize,
    _user: Option<&mut TermId>,
) -> i32 {
    let (want, keeping) = VT_TEST_STATE.with_borrow(|st| (st.want_screen_scrollback, st.sb_keep));
    if !want {
        return 0;
    }
    let mut kept = 0;
    let mut taken = 1;
    if keeping {
        let mut history = VT_TEST_STATE.with_borrow_mut(|st| std::mem::take(&mut st.sb_lines));
        let popped = pop_line(
            &mut history,
            cols as usize,
            whole,
            cells,
            rows,
            &mut |line| {
                kept = keep(line);
                kept
            },
        );
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines = history);
        let Some(popped) = popped else {
            return 0;
        };
        taken = popped.rows;
    } else {
        let line: Vec<VTermScreenCell> = (0..5u8)
            .map(|col| VTermScreenCell {
                schar: Schar::from(b'A' + col),
                width: 1,
                ..VTermScreenCell::default()
            })
            .collect();
        kept = keep(&line);
        cells.clear();
        cells.extend_from_slice(&line[kept..]);
        rows.clear();
        rows.push(SbLineRow {
            start: 0,
            info: VTermLineInfo::default(),
        });
    }
    let mut out = Vec::new();
    let _ = write!(out, "sb_popline {cols}");
    if taken > 1 {
        let _ = write!(out, " rows {taken}");
    }
    if kept > 0 {
        let _ = write!(out, " keep {kept}");
    }
    out.push(b'\n');
    append_test_output(&out);
    1
}

pub fn screen_sb_clear(_user: Option<&mut TermId>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_screen_scrollback) {
        return 1;
    }
    append_test_output(b"sb_clear\n");
    0
}

pub fn screen_full_reset(_user: Option<&mut TermId>) -> i32 {
    if !VT_TEST_STATE.with_borrow(|st| st.want_screen_scrollback) {
        return 1;
    }
    append_test_output(b"full_reset\n");
    0
}

/// Gives the line info of the kept history, the newest first.
pub fn screen_sb_marks(each: &mut dyn FnMut(VTermLineInfo) -> bool, _user: Option<&mut TermId>) {
    let rows: Vec<VTermLineInfo> = VT_TEST_STATE.with_borrow(|st| {
        if st.sb_keep {
            st.sb_lines.iter().rev().map(|&(_, info)| info).collect()
        } else {
            Vec::new()
        }
    });
    for info in rows {
        if !each(info) {
            break;
        }
    }
}

/// Prints `sb_blank` and the number of rows, and clears the newest kept rows of history, which
/// lose their padding and with `own_lines` become lines of their own.
pub fn screen_sb_blank(
    rows: usize,
    blank: &VTermScreenCell,
    own_lines: bool,
    _user: Option<&mut TermId>,
) {
    if !VT_TEST_STATE.with_borrow(|st| st.want_screen_scrollback) {
        return;
    }
    append_test_output(format!("sb_blank {rows}\n").as_bytes());
    let blanked: Vec<Vec<VTermScreenCell>> = VT_TEST_STATE.with_borrow_mut(|st| {
        if !st.sb_keep {
            return Vec::new();
        }
        st.sb_lines
            .iter_mut()
            .rev()
            .take(rows)
            .map(|(cells, info)| {
                let before = cells.clone();
                cells.fill(*blank);
                info.set_spacer_head(false);
                if own_lines {
                    info.set_continuation(false);
                }
                before
            })
            .collect()
    });
    for before in blanked {
        let mut kept = HistoryRow::default();
        kept.encode_cells(&before, VTermLineInfo::default());
        kept.fill(blank);
        assert_eq!(kept.cols(), before.len());
        assert!(kept.cells().all(|cell| cell == *blank));
        check_history_row(None, &vec![*blank; before.len()], VTermLineInfo::default());
    }
}

pub fn term_output(s: &[u8], _user: Option<&mut TermId>) {
    let mut out = b"output ".to_vec();
    for (i, &b) in s.iter().enumerate() {
        let sep = if i + 1 < s.len() { "," } else { "\n" };
        let _ = write!(out, "{b:x}{sep}");
    }
    append_test_output(&out);
}

pub fn vterm_state_get_penattr(
    state: &VTermStateFull,
    attr: VTermAttr,
    val: &mut VTermValue,
) -> i32 {
    let pen = &state.pen;
    match attr {
        VTERM_ATTR_BOLD => {
            *val = VTermValue::Boolean(pen.bold() as i32);
            1
        }
        VTERM_ATTR_UNDERLINE => {
            *val = VTermValue::Number(pen.underline() as i32);
            1
        }
        VTERM_ATTR_ITALIC => {
            *val = VTermValue::Boolean(pen.italic() as i32);
            1
        }
        VTERM_ATTR_BLINK => {
            *val = VTermValue::Boolean(pen.blink() as i32);
            1
        }
        VTERM_ATTR_REVERSE => {
            *val = VTermValue::Boolean(pen.reverse() as i32);
            1
        }
        VTERM_ATTR_CONCEAL => {
            *val = VTermValue::Boolean(pen.conceal() as i32);
            1
        }
        VTERM_ATTR_STRIKE => {
            *val = VTermValue::Boolean(pen.strike() as i32);
            1
        }
        VTERM_ATTR_FONT => {
            *val = VTermValue::Number(pen.font() as i32);
            1
        }
        VTERM_ATTR_FOREGROUND => {
            *val = VTermValue::Color(pen.fg);
            1
        }
        VTERM_ATTR_BACKGROUND => {
            *val = VTermValue::Color(pen.bg);
            1
        }
        VTERM_ATTR_SMALL => {
            *val = VTermValue::Boolean(pen.small() as i32);
            1
        }
        VTERM_ATTR_BASELINE => {
            *val = VTermValue::Number(pen.baseline() as i32);
            1
        }
        VTERM_ATTR_URI => {
            *val = VTermValue::Number(pen.uri);
            1
        }
        VTERM_ATTR_DIM => {
            *val = VTermValue::Boolean(pen.dim() as i32);
            1
        }
        VTERM_ATTR_OVERLINE => {
            *val = VTermValue::Boolean(pen.overline() as i32);
            1
        }
        VTERM_ATTR_UNDERLINE_COLOR => {
            *val = VTermValue::Color(pen.ul_color().unwrap_or(VTERM_NO_UNDERLINE_COLOR));
            1
        }
        _ => 0,
    }
}

pub fn vterm_color_is_equal(a: &VTermColor, b: &VTermColor) -> bool {
    let ca = a;
    let cb = b;
    if ca.type_byte() != cb.type_byte() {
        return false;
    }
    if ca.is_indexed() {
        ca.idx() == cb.idx()
    } else if ca.is_rgb() {
        ca.red() == cb.red() && ca.green() == cb.green() && ca.blue() == cb.blue()
    } else {
        false
    }
}

fn attrs_differ(attrs: VTermAttrMask, a: &ScreenCell, b: &ScreenCell) -> bool {
    let pa = &a.pen;
    let pb = &b.pen;
    if (attrs & VTERM_ATTR_BOLD_MASK) != 0 && pa.bold() != pb.bold() {
        return true;
    }
    if (attrs & VTERM_ATTR_UNDERLINE_MASK) != 0 && pa.underline() != pb.underline() {
        return true;
    }
    if (attrs & VTERM_ATTR_ITALIC_MASK) != 0 && pa.italic() != pb.italic() {
        return true;
    }
    if (attrs & VTERM_ATTR_BLINK_MASK) != 0 && pa.blink() != pb.blink() {
        return true;
    }
    if (attrs & VTERM_ATTR_REVERSE_MASK) != 0 && pa.reverse() != pb.reverse() {
        return true;
    }
    if (attrs & VTERM_ATTR_CONCEAL_MASK) != 0 && pa.conceal() != pb.conceal() {
        return true;
    }
    if (attrs & VTERM_ATTR_STRIKE_MASK) != 0 && pa.strike() != pb.strike() {
        return true;
    }
    if (attrs & VTERM_ATTR_FONT_MASK) != 0 && pa.font() != pb.font() {
        return true;
    }
    if (attrs & VTERM_ATTR_FOREGROUND_MASK) != 0 && !vterm_color_is_equal(&pa.fg, &pb.fg) {
        return true;
    }
    if (attrs & VTERM_ATTR_BACKGROUND_MASK) != 0 && !vterm_color_is_equal(&pa.bg, &pb.bg) {
        return true;
    }
    if (attrs & VTERM_ATTR_SMALL_MASK) != 0 && pa.small() != pb.small() {
        return true;
    }
    if (attrs & VTERM_ATTR_BASELINE_MASK) != 0 && pa.baseline() != pb.baseline() {
        return true;
    }
    if (attrs & VTERM_ATTR_URI_MASK) != 0 && pa.uri != pb.uri {
        return true;
    }
    if (attrs & VTERM_ATTR_DIM_MASK) != 0 && pa.dim() != pb.dim() {
        return true;
    }
    if (attrs & VTERM_ATTR_OVERLINE_MASK) != 0 && pa.overline() != pb.overline() {
        return true;
    }
    if (attrs & VTERM_ATTR_UNDERLINE_COLOR_MASK) != 0 {
        match (pa.ul_color(), pb.ul_color()) {
            (None, None) => {}
            (Some(ca), Some(cb)) if vterm_color_is_equal(&ca, &cb) => {}
            _ => return true,
        }
    }
    false
}

pub fn vterm_screen_get_attrs_extent(
    screen: &VTermScreen,
    extent: &mut VTermRect,
    pos: VTermPos,
    attrs: VTermAttrMask,
) -> bool {
    let Some(target) = screen.cell_ref(pos.row, pos.col) else {
        return false;
    };
    extent.start_row = pos.row;
    extent.end_row = pos.row + 1;
    if extent.start_col < 0 {
        extent.start_col = 0;
    }
    if extent.end_col < 0 {
        extent.end_col = screen.cols;
    }

    let mut col = pos.col - 1;
    while col >= extent.start_col {
        let Some(cell) = screen.cell_ref(pos.row, col) else {
            break;
        };
        if attrs_differ(attrs, target, cell) {
            break;
        }
        col -= 1;
    }
    extent.start_col = col + 1;

    col = pos.col + 1;
    while col < extent.end_col {
        let Some(cell) = screen.cell_ref(pos.row, col) else {
            break;
        };
        if attrs_differ(attrs, target, cell) {
            break;
        }
        col += 1;
    }
    extent.end_col = col - 1;
    true
}

pub fn vterm_screen_get_text(
    screen: &VTermScreen,
    mut buffer: Option<&mut [u8]>,
    rect: VTermRect,
) -> usize {
    let mut outpos = 0usize;
    let mut padding = 0usize;

    macro_rules! put_bytes {
        ($src:expr) => {{
            let src: &[u8] = $src;
            let n = src.len();
            if let Some(ref mut dst) = buffer
                && outpos + n <= dst.len()
            {
                dst[outpos..outpos + n].copy_from_slice(src);
            }
            outpos += n;
        }};
    }

    for row in rect.start_row..rect.end_row {
        for col in rect.start_col..rect.end_col {
            let Some(cell) = screen.cell_ref(row, col) else {
                continue;
            };
            if cell.schar == 0 {
                padding += 1;
            } else if cell.schar == u32::MAX {
                // Gap behind a double-width char
            } else {
                while padding > 0 {
                    put_bytes!(b" ");
                    padding -= 1;
                }
                let mut buf = [0u8; MAX_SCHAR_SIZE + 1];
                let thislen = schar_get_bytes(&mut buf, cell.schar);
                put_bytes!(&buf[..thislen]);
            }
        }
        if row < rect.end_row - 1 {
            put_bytes!(b"\n");
            padding = 0;
        }
    }

    outpos
}

pub fn vterm_screen_is_eol(screen: &VTermScreen, mut pos: VTermPos) -> bool {
    while pos.col < screen.cols {
        if screen
            .cell_ref(pos.row, pos.col)
            .is_some_and(|cell| cell.schar != 0)
        {
            return false;
        }
        pos.col += 1;
    }
    true
}

pub fn vterm_state_get_cursorpos(state: &VTermStateFull, cursorpos: &mut VTermPos) {
    *cursorpos = state.pos;
}

pub fn vterm_state_set_bold_highbright(state: &mut VTermStateFull, bold_is_highbright: i32) {
    state.bold_is_highbright = bold_is_highbright;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mbyte::{utf_slice2char, utf_slice2len};
    use crate::vterm::color::MAX_PALETTE_STRING_LEN;
    use crate::vterm::encoding::{VTermEncodingType, vterm_lookup_encoding};
    use crate::vterm::key_encode::ModifyOtherKeys;
    use crate::vterm::keyboard::VTermEncodingInstance;
    use crate::vterm::parser::{
        VTermParserCallbacks, vterm_input_write, vterm_parser_set_callbacks,
    };
    use crate::vterm::pen::{VTermStateCallbacks, vterm_state_set_penattr};
    use crate::vterm::screen::{
        PromptMark, ScreenPen, VTERM_DAMAGE_CELL, VTERM_DAMAGE_ROW, VTERM_DAMAGE_SCREEN,
        VTERM_DAMAGE_SCROLL, VTermDamageSize, VTermScreenCallbacks, vterm_obtain_screen,
        vterm_screen_convert_color_to_rgb, vterm_screen_enable_altscreen,
        vterm_screen_enable_reflow, vterm_screen_flush_damage, vterm_screen_get_cell,
        vterm_screen_reset, vterm_screen_set_callbacks, vterm_screen_set_damage_merge,
    };
    use crate::vterm::state::{
        SemanticContent, SemanticCursor, VTERM_PROP_CURSORSHAPE_BAR_LEFT,
        VTERM_PROP_CURSORSHAPE_BLOCK, VTERM_PROP_CURSORSHAPE_UNDERLINE, VTermSelectionCallbacks,
        VTermStateFallbacks, vterm_obtain_state, vterm_state_get_lineinfo,
        vterm_state_key_encode_options, vterm_state_reset, vterm_state_set_callbacks,
        vterm_state_set_selection_callbacks, vterm_state_set_unrecognised_fallbacks,
        vterm_state_win32_input_mode,
    };
    use crate::vterm::vterm::{
        vterm_get_size, vterm_new, vterm_output_set_callback, vterm_set_size,
    };

    static VTERM_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn parser_control<T>(control: u8, _user: Option<&mut T>) -> i32 {
        let s = format!("control {control:02x}\n");
        append_test_output(s.as_bytes());
        1
    }

    fn parser_escape(bytes: &[u8], _user: Option<&mut VTermStateFull>) -> i32 {
        let mut out = b"escape ".to_vec();
        out.extend_from_slice(bytes);
        out.push(b'\n');
        append_test_output(&out);
        1
    }

    fn state_setlineinfo(
        _row: i32,
        _newinfo: &VTermLineInfo,
        _oldinfo: &VTermLineInfo,
        _user: Option<&mut VTermScreen>,
    ) -> i32 {
        1
    }

    static PARSER_CBS: VTermParserCallbacks = VTermParserCallbacks {
        text: Some(parser_text),
        control: Some(parser_control),
        escape: Some(parser_escape),
        csi: Some(parser_csi),
        osc: Some(parser_osc),
        dcs: Some(parser_dcs),
        apc: Some(parser_apc),
        pm: Some(parser_pm),
        sos: Some(parser_sos),
        resize: None,
    };

    static STATE_CBS: VTermStateCallbacks = VTermStateCallbacks {
        putglyph: Some(state_putglyph),
        put_ascii: None,
        movecursor: Some(state_movecursor),
        scrollrect: Some(state_scrollrect),
        moverect: Some(state_moverect),
        erase: Some(state_erase),
        initpen: None,
        setpenattr: Some(state_setpenattr),
        setpen: None,
        settermprop: Some(state_settermprop),
        bell: None,
        resize: None,
        theme: None,
        setlineinfo: Some(state_setlineinfo),
        sb_clear: Some(state_sb_clear),
        full_reset: Some(state_full_reset),
    };

    static SELECTION_CBS: VTermSelectionCallbacks = VTermSelectionCallbacks {
        set: Some(selection_set),
    };

    static FALLBACK_CBS: VTermStateFallbacks = VTermStateFallbacks {
        control: Some(parser_control),
        csi: Some(parser_csi),
        osc: Some(parser_osc),
        dcs: Some(parser_dcs),
        apc: Some(parser_apc),
        pm: Some(parser_pm),
        sos: Some(parser_sos),
    };

    static SCREEN_CBS: VTermScreenCallbacks = VTermScreenCallbacks {
        damage: Some(screen_damage),
        moverect: Some(state_moverect),
        movecursor: Some(state_movecursor),
        settermprop: Some(state_settermprop),
        bell: None,
        resize: None,
        theme: None,
        sb_pushline: Some(screen_sb_pushline),
        sb_popline: Some(screen_sb_popline),
        sb_clear: Some(screen_sb_clear),
        full_reset: Some(screen_full_reset),
        sb_marks: Some(screen_sb_marks),
        sb_blank: Some(screen_sb_blank),
    };

    #[derive(Default)]
    struct StateOpts {
        b: bool,
        e: bool,
        f: bool,
        g: bool,
        m: bool,
        p: bool,
        s: bool,
    }

    #[derive(Default)]
    struct ScreenOpts {
        a: bool,
        b: bool,
        c: bool,
        m: bool,
        p: bool,
        r: bool,
    }

    #[derive(Clone, Copy)]
    struct TestVt;

    impl TestVt {
        fn cols(self) -> i32 {
            TEST_VT.with_borrow(|vt| vt.as_ref().unwrap().cols)
        }
    }

    fn vterm_set_utf8(_vt: TestVt, is_utf8: i32) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::vterm::vterm_set_utf8(vt.as_mut().unwrap(), is_utf8);
        });
    }

    fn vterm_keyboard_start_paste(_vt: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::keyboard::vterm_keyboard_start_paste(vt.as_mut().unwrap());
        });
    }

    fn vterm_keyboard_end_paste(_vt: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::keyboard::vterm_keyboard_end_paste(vt.as_mut().unwrap());
        });
    }

    fn vterm_state_focus_in(_state: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::state::vterm_state_focus_in(vt.as_mut().unwrap().state_mut());
        });
    }

    fn vterm_state_report_size(_state: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::state::vterm_state_report_size(vt.as_mut().unwrap().state_mut());
        });
    }

    fn vterm_state_set_visible(_state: TestVt, visible: bool) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::state::vterm_state_set_visible(vt.as_mut().unwrap().state_mut(), visible);
        });
    }

    fn vterm_state_focus_out(_state: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::state::vterm_state_focus_out(vt.as_mut().unwrap().state_mut());
        });
    }

    fn vterm_state_set_default_cursor(_state: TestVt, shape: i32, blink: bool) {
        TEST_VT.with_borrow_mut(|vt| {
            crate::vterm::state::vterm_state_set_default_cursor(
                vt.as_mut().unwrap().state_mut(),
                shape,
                blink,
            );
        });
    }

    fn init() -> TestVt {
        crate::option_vars::opt_vars().p_emoji.set(true);
        let mut vt = vterm_new(25, 80);
        vterm_output_set_callback(&mut vt, Some(term_output), None);
        crate::vterm::vterm::vterm_set_utf8(&mut vt, 1);
        VT_TEST_STATE.with_borrow_mut(|st| {
            st.state_pos = VTermPos { row: 0, col: 0 };
            st.want_state_putglyph = false;
            st.want_state_movecursor = false;
            st.want_state_erase = false;
            st.want_state_scrollrect = false;
            st.want_state_moverect = false;
            st.want_state_settermprop = false;
            st.want_state_scrollback = false;
            st.want_screen_scrollback = false;
            st.want_screen_damage = false;
            st.sb_keep = false;
            st.sb_lines.clear();
        });
        TEST_VT.with_borrow_mut(|slot| *slot = Some(vt));
        TestVt
    }

    fn vterm_free(_vt: TestVt) {
        TEST_VT.with_borrow_mut(|slot| *slot = None);
    }

    fn wantparser(_vt: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            vterm_parser_set_callbacks(vt.as_mut().unwrap(), Some(&PARSER_CBS));
        });
    }

    fn wantstate(_vt: TestVt, opts: StateOpts) -> TestVt {
        let fb = opts.f.then_some(&FALLBACK_CBS);
        TEST_VT.with_borrow_mut(|vt| {
            let state = vterm_obtain_state(vt.as_mut().unwrap());
            vterm_state_set_callbacks(state, Some(&STATE_CBS));
            vterm_state_set_selection_callbacks(state, Some(&SELECTION_CBS), None, 16);
            vterm_state_set_bold_highbright(state, 1);
            vterm_state_reset(state, 1);
        });
        VT_TEST_STATE.with_borrow_mut(|st| {
            st.want_state_scrollback = opts.b;
            st.want_state_erase = opts.e;
        });
        TEST_VT.with_borrow_mut(|vt| {
            let state = vterm_obtain_state(vt.as_mut().unwrap());
            vterm_state_set_unrecognised_fallbacks(state, fb, None);
        });
        VT_TEST_STATE.with_borrow_mut(|st| {
            st.want_state_putglyph = opts.g;
            st.want_state_moverect = opts.m;
            st.want_state_settermprop = opts.p;
            st.want_state_scrollrect = opts.s;
        });
        TestVt
    }

    fn wantscreen(_vt: TestVt, opts: ScreenOpts) -> TestVt {
        VT_TEST_STATE.with_borrow_mut(|st| {
            st.want_screen_scrollback = opts.b;
            st.want_state_movecursor = opts.c;
            st.want_state_moverect = opts.m;
            st.want_state_settermprop = opts.p;
        });
        TEST_VT.with_borrow_mut(|vt| {
            let screen = vterm_obtain_screen(vt.as_mut().unwrap());
            vterm_screen_set_callbacks(screen, Some(&SCREEN_CBS), None);
            if opts.a {
                vterm_screen_enable_altscreen(screen, 1);
            }
            if opts.r {
                vterm_screen_enable_reflow(screen, true);
            }
        });
        TestVt
    }

    /// The damage part of libvterm's `WANTSCREEN d`: report damage as `damage` lines.
    fn want_screen_damage(want: bool) {
        VT_TEST_STATE.with_borrow_mut(|st| st.want_screen_damage = want);
    }

    /// libvterm's `DAMAGEMERGE`.
    fn damagemerge(size: VTermDamageSize, _screen: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            vterm_screen_set_damage_merge(vterm_obtain_screen(vt.as_mut().unwrap()), size);
        });
    }

    /// libvterm's `DAMAGEFLUSH`.
    fn damageflush(_screen: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            vterm_screen_flush_damage(vterm_obtain_screen(vt.as_mut().unwrap()));
        });
    }

    fn reset(state: Option<TestVt>, screen: Option<TestVt>) {
        if state.is_some() {
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow_mut(|vt| {
                let state = vt.as_mut().unwrap().state_mut();
                vterm_state_reset(state, 1);
                vterm_state_get_cursorpos(state, &mut pos);
            });
            VT_TEST_STATE.with_borrow_mut(|st| st.state_pos = pos);
        }
        if screen.is_some() {
            TEST_VT.with_borrow_mut(|vt| {
                vterm_screen_reset(vt.as_mut().unwrap(), 1);
            });
        }
    }

    fn push(input: &[u8], _vt: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            vterm_input_write(vt.as_mut().unwrap(), input);
        });
    }

    fn expect(expected: &[u8]) {
        let actual = take_test_output();
        let mut exp = expected.to_vec();
        exp.push(b'\n');
        assert_eq!(
            String::from_utf8_lossy(&actual),
            String::from_utf8_lossy(&exp)
        );
    }

    fn expect_nothing() {
        assert_eq!(String::from_utf8_lossy(&take_test_output()), "");
    }

    fn expect_output(expected_preformat: &[u8]) {
        let actual = take_test_output();
        let mut exp = String::from("output ");
        for (i, &b) in expected_preformat.iter().enumerate() {
            if i > 0 {
                exp.push(',');
            }
            use std::fmt::Write as _;
            let _ = write!(exp, "{b:x}");
        }
        exp.push('\n');
        assert_eq!(String::from_utf8_lossy(&actual), exp);
    }

    fn cursor(row: i32, col: i32, _state: TestVt) {
        let mut pos = VTermPos { row: 0, col: 0 };
        TEST_VT.with_borrow(|vt| {
            vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
        });
        assert_eq!((pos.row, pos.col), (row, col));
    }

    fn lineinfo(row: i32, exp_dwl: bool, exp_dhl: bool, exp_cont: bool, _state: TestVt) {
        let info = TEST_VT
            .with_borrow(|vt| vterm_state_get_lineinfo(vt.as_ref().unwrap().state_ref(), row));
        assert_eq!(info.doublewidth() == 1, exp_dwl);
        assert_eq!(info.doubleheight() == 1, exp_dhl);
        assert_eq!(info.continuation(), exp_cont);
    }

    /// Marks `row` as a row whose wrap a cleared prompt broke, as a resize does (#981).
    fn set_broken_wrap(row: usize, _state: TestVt) {
        TEST_VT.with_borrow(|vt| {
            vt.as_ref()
                .unwrap()
                .state_ref()
                .with_lineinfo_mut(|lineinfo| lineinfo[row].set_broken_wrap(true));
        });
    }

    fn broken_wrap(row: i32, _state: TestVt) -> bool {
        TEST_VT.with_borrow(|vt| {
            vterm_state_get_lineinfo(vt.as_ref().unwrap().state_ref(), row).broken_wrap()
        })
    }

    /// Asserts the OSC 133 prompt marks of the active screen's first rows (#690).
    fn prompt_marks(expected: &[PromptMark], _state: TestVt) {
        let got: Vec<PromptMark> = TEST_VT.with_borrow(|vt| {
            let state = vt.as_ref().unwrap().state_ref();
            (0..expected.len() as i32)
                .map(|row| vterm_state_get_lineinfo(state, row).prompt_mark())
                .collect()
        });
        assert_eq!(got, expected);
    }

    /// Asserts what OSC 133 says the active screen's cursor writes (#690).
    fn semantic(content: SemanticContent, clear_eol: bool, _state: TestVt) {
        let got = TEST_VT.with_borrow(|vt| vt.as_ref().unwrap().state_ref().semantic_cursor);
        assert_eq!(got, SemanticCursor { content, clear_eol });
    }

    fn pen(attribute: &str, expected: i32, _state: TestVt) {
        let attr = match attribute {
            "bold" => VTERM_ATTR_BOLD,
            "underline" => VTERM_ATTR_UNDERLINE,
            "italic" => VTERM_ATTR_ITALIC,
            "blink" => VTERM_ATTR_BLINK,
            "reverse" => VTERM_ATTR_REVERSE,
            "font" => VTERM_ATTR_FONT,
            "small" => VTERM_ATTR_SMALL,
            "baseline" => VTERM_ATTR_BASELINE,
            "dim" => VTERM_ATTR_DIM,
            "overline" => VTERM_ATTR_OVERLINE,
            _ => unreachable!(),
        };
        let mut val = VTermValue::Boolean(0);
        TEST_VT.with_borrow(|vt| {
            vterm_state_get_penattr(vt.as_ref().unwrap().state_ref(), attr, &mut val);
        });
        assert_eq!(val.number(), expected);
    }

    fn resize(rows: i32, cols: i32, _vt: TestVt) {
        TEST_VT.with_borrow_mut(|vt| {
            vterm_set_size(vt.as_mut().unwrap(), rows, cols);
        });
    }

    fn screen_chars(
        start_row: i32,
        start_col: i32,
        end_row: i32,
        end_col: i32,
        expected: &[u8],
        _screen: TestVt,
    ) {
        let rect = VTermRect {
            start_row,
            start_col,
            end_row,
            end_col,
        };
        let buf = TEST_VT.with_borrow(|vt| {
            let screen = vt.as_ref().unwrap().screen_ref();
            let len = vterm_screen_get_text(screen, None, rect);
            let mut buf = vec![0u8; len];
            vterm_screen_get_text(screen, Some(&mut buf), rect);
            buf
        });
        assert_eq!(buf, expected);
    }

    fn screen_text(
        start_row: i32,
        start_col: i32,
        end_row: i32,
        end_col: i32,
        expected: &[u8],
        _screen: TestVt,
    ) {
        let rect = VTermRect {
            start_row,
            start_col,
            end_row,
            end_col,
        };
        let buf = TEST_VT.with_borrow(|vt| {
            let screen = vt.as_ref().unwrap().screen_ref();
            let len = vterm_screen_get_text(screen, None, rect);
            let mut buf = vec![0u8; len];
            vterm_screen_get_text(screen, Some(&mut buf), rect);
            buf
        });
        let mut actual = String::new();
        for (i, &b) in buf.iter().enumerate() {
            if i > 0 {
                actual.push(',');
            }
            use std::fmt::Write as _;
            let _ = write!(actual, "{b:02x}");
        }
        assert_eq!(actual.as_bytes(), expected);
    }

    fn screen_row(row: i32, expected: &[u8], screen: TestVt, end_col: i32) {
        screen_chars(row, 0, row + 1, end_col, expected, screen);
    }

    fn screen_cell(row: i32, col: i32, expected: &[u8], _screen: TestVt) {
        use std::fmt::Write as _;
        {
            let pos = VTermPos { row, col };
            let mut cell = VTermScreenCell::default();
            TEST_VT.with_borrow(|vt| {
                vterm_screen_get_cell(vt.as_ref().unwrap().screen_ref(), pos, &mut cell);
            });

            let mut buf = [0u8; 32];
            schar_get_bytes(&mut buf, cell.schar);

            let mut actual = String::from("{");
            let mut i = 0usize;
            while buf[i] > 0 {
                let p = &buf[i..];
                let ch = utf_slice2char(p);
                let chlen = utf_slice2len(p);
                if i > 0 {
                    actual.push(',');
                }
                let invalid = ch >= 128 && chlen == 1;
                let _ = write!(actual, "{}{:02x}", if invalid { "?" } else { "" }, ch);
                i += chlen;
            }
            let _ = write!(actual, "}} width={} attrs={{", cell.width);
            if cell.attrs.bold() != 0 {
                actual.push('B');
            }
            if cell.attrs.dim() != 0 {
                actual.push('D');
            }
            if cell.attrs.underline() != 0 {
                let _ = write!(actual, "U{}", cell.attrs.underline());
            }
            if cell.attrs.italic() != 0 {
                actual.push('I');
            }
            if cell.attrs.blink() != 0 {
                actual.push('K');
            }
            if cell.attrs.reverse() != 0 {
                actual.push('R');
            }
            if cell.attrs.overline() != 0 {
                actual.push('O');
            }
            if cell.attrs.font() != 0 {
                let _ = write!(actual, "F{}", cell.attrs.font());
            }
            if cell.attrs.small() != 0 {
                actual.push('S');
            }
            if cell.attrs.baseline() != 0 {
                actual.push(if cell.attrs.baseline() == 1 { '^' } else { '_' });
            }
            actual.push_str("} ");
            let dwl = cell.attrs.dwl();
            let dhl = cell.attrs.dhl();
            if dwl != 0 {
                actual.push_str("dwl ");
            }
            if dhl != 0 {
                let _ = write!(actual, "dhl-{} ", if dhl == 2 { "bottom" } else { "top" });
            }
            // Whether the cluster was cut, which decides whether it takes another character (#829).
            if cell.attrs.cut() {
                actual.push_str("cut ");
            }
            actual.push_str("fg=");
            TEST_VT.with_borrow(|vt| {
                vterm_screen_convert_color_to_rgb(vt.as_ref().unwrap(), &mut cell.fg);
            });
            print_color(&cell.fg);
            actual.push_str(&String::from_utf8_lossy(&take_test_output()));
            actual.push_str(" bg=");
            TEST_VT.with_borrow(|vt| {
                vterm_screen_convert_color_to_rgb(vt.as_ref().unwrap(), &mut cell.bg);
            });
            print_color(&cell.bg);
            actual.push_str(&String::from_utf8_lossy(&take_test_output()));
            // The underline color as the cell keeps it, so an index stays an index (#614).
            if let Some(ul) = cell.ul_color() {
                actual.push_str(" ul=");
                print_color(&ul);
                actual.push_str(&String::from_utf8_lossy(&take_test_output()));
            }

            assert_eq!(actual, String::from_utf8_lossy(expected));
        }
    }

    fn screen_eol(row: i32, col: i32, expected: i32, _screen: TestVt) {
        let actual = TEST_VT.with_borrow(|vt| {
            vterm_screen_is_eol(vt.as_ref().unwrap().screen_ref(), VTermPos { row, col })
        });
        assert_eq!(i32::from(actual), expected);
    }

    fn screen_attrs_extent(row: i32, col: i32, expected: &[u8], _screen: TestVt) {
        let mut rect = VTermRect {
            start_row: 0,
            end_row: 0,
            start_col: 0,
            end_col: -1,
        };
        TEST_VT.with_borrow(|vt| {
            vterm_screen_get_attrs_extent(
                vt.as_ref().unwrap().screen_ref(),
                &mut rect,
                VTermPos { row, col },
                1,
            );
        });
        let actual = format!(
            "{},{}-{},{}",
            rect.start_row, rect.start_col, rect.end_row, rect.end_col
        );
        assert_eq!(actual.as_bytes(), expected);
    }

    fn wantencoding() -> VTermEncodingInstance {
        let enc = vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'u').unwrap();
        let mut inst = VTermEncodingInstance::default();
        inst.init(enc);
        inst
    }

    fn encin(input: &[u8], encoding: &mut VTermEncodingInstance) {
        let len = input.len();
        let mut cp = vec![0u32; len.max(1)];
        let mut cpi: i32 = 0;
        let mut pos: usize = 0;
        encoding.decode(&mut cp, &mut cpi, input, &mut pos);
        clear_test_output();
        if cpi > 0 {
            let mut out = String::from("encout ");
            for (i, &val) in cp[..(cpi as usize)].iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                use std::fmt::Write as _;
                let _ = write!(out, "{val:x}");
            }
            out.push('\n');
            append_test_output(out.as_bytes());
        }
    }

    #[test]
    fn vterm_color_is_equal_compares_rgb_and_indexed_colors() {
        let mut c1 = VTermColor { bytes: [0; 4] };
        let mut c2 = VTermColor { bytes: [0; 4] };
        c1.set_rgb(10, 20, 30);
        c2.set_rgb(10, 20, 30);
        assert!(vterm_color_is_equal(&c1, &c2));
        c2.set_rgb(10, 20, 31);
        assert!(!vterm_color_is_equal(&c1, &c2));
    }

    #[test]
    fn spec_02parser() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        vterm_set_utf8(vt, 0);
        wantparser(vt);
        push(b"hello", vt);
        expect(b"text 68,65,6c,6c,6f");
        push(b"\x03", vt);
        expect(b"control 03");
        push(b"\x1f", vt);
        expect(b"control 1f");
        push(b"\x83", vt);
        expect(b"control 83");
        push(b"\x99", vt);
        expect(b"control 99");
        push(b"\x1bC", vt);
        expect(b"control 83");
        push(b"\x1bY", vt);
        expect(b"control 99");
        push(b"\xa0\xcc\xfe", vt);
        expect(b"text a0,cc,fe");
        push(b"1\n2", vt);
        expect(b"text 31\ncontrol 0a\ntext 32");
        push(b"\x1b=", vt);
        expect(b"escape =");
        push(b"\x1b(X", vt);
        expect(b"escape (X");
        push(b"\x1b(", vt);
        push(b"Y", vt);
        expect(b"escape (Y");
        push(b"\x1b(\x1b)Z", vt);
        expect(b"escape )Z");
        push(b"\x1b(\x18AB", vt);
        expect(b"text 41,42");
        push(b"\x1b(\nX", vt);
        expect(b"control 0a\nescape (X");
        push(b"\x1b[a", vt);
        expect(b"csi 61 *");
        push(b"\x1b[9b", vt);
        expect(b"csi 62 9");
        push(b"\x1b[3;4c", vt);
        expect(b"csi 63 3,4");
        push(b"\x1b[1:2c", vt);
        expect(b"csi 63 1+,2");
        push(b"\x1b[678d", vt);
        expect(b"csi 64 678");
        push(b"\x1b[007e", vt);
        expect(b"csi 65 7");
        push(b"\x1b[?2;7f", vt);
        expect(b"csi 66 L=3f 2,7");
        push(b"\x1b[>c", vt);
        expect(b"csi 63 L=3e *");
        push(b"\x1b[12 q", vt);
        expect(b"csi 71 12 I=20");
        // A sequence whose bytes don't fit ECMA-48's format is ignored up to its final byte. C0
        // controls inside it are still executed, and ESC and CAN still cancel it (#778).
        push(b"\x1b[1?2Jx", vt);
        expect(b"text 78");
        push(b"\x1b[1<2Hx", vt);
        expect(b"text 78");
        push(b"\x1b[1$2px", vt);
        expect(b"text 78");
        push(b"\x1b[$?px", vt);
        expect(b"text 78");
        push(b"\x1b[2$3xx", vt);
        expect(b"text 78");
        push(b"\x1b[1 ;2 qx", vt);
        expect(b"text 78");
        push(b"\x1b[1?2\x08Jx", vt);
        expect(b"control 08\ntext 78");
        push(b"\x1b[1?2\x1b[3Cx", vt);
        expect(b"csi 43 3\ntext 78");
        push(b"\x1b[1?2\x18x", vt);
        expect(b"text 78");
        push(b"\x1b[1?2", vt);
        expect_nothing();
        push(b";3Jx", vt);
        expect(b"text 78");
        push(b"A\x1b[8mB", vt);
        expect(b"text 41\ncsi 6d 8\ntext 42");
        push(b"\x1b", vt);
        push(b"[a", vt);
        expect(b"csi 61 *");
        push(b"foo\x1b[", vt);
        expect(b"text 66,6f,6f");
        push(b"4b", vt);
        expect(b"csi 62 4");
        push(b"\x1b[12;", vt);
        push(b"3c", vt);
        expect(b"csi 63 12,3");
        push(b"\x1b[123\x1b9", vt);
        expect(b"escape 9");
        push(b"\x1b[12\x18AB", vt);
        expect(b"text 41,42");
        push(b"\x1b(\nX", vt);
        expect(b"control 0a\nescape (X");
        push(b"\x1b]1;Hello\x07", vt);
        expect(b"osc [1;Hello]");
        push(b"\x1b]1;Hello\x1b\\", vt);
        expect(b"osc [1;Hello]");
        push(b"\x9d1;Hello\x9c", vt);
        expect(b"osc [1;Hello]");
        push(b"\x1b]52;abc", vt);
        expect(b"osc [52;abc");
        push(b"def", vt);
        expect(b"osc def");
        push(b"ghi\x1b\\", vt);
        expect(b"osc ghi]");
        push(b"\x1b]1234\x07", vt);
        expect(b"osc [1234;]");
        push(b"\x1b]1234\x1b\\", vt);
        expect(b"osc [1234;]");
        // A number followed by anything but `;` or the terminator isn't a command (#627).
        push(b"\x1b]2x;Hello\x07", vt);
        expect(b"osc [x;Hello]");
        push(b"\x1b]2 ;Hello\x07", vt);
        expect(b"osc [ ;Hello]");
        push(b"\x1b]2Hello\x1b\\", vt);
        expect(b"osc [Hello]");
        push(b"\x1b]2", vt);
        push(b"x;Hello\x07", vt);
        expect(b"osc [x;Hello]");
        push(b"\x1b]02;Hello\x07", vt);
        expect(b"osc [2;Hello]");
        push(b"\x1b]Something\x1b9", vt);
        expect(b"escape 9");
        // After the ESC that ends a string, the next byte starts an escape sequence as it
        // does outside a string (#603).
        push(b"\x1b]Something\x1b[2C", vt);
        expect(b"csi 43 2");
        push(b"\x1b]1;Hello\x1b]2;Bye\x07", vt);
        expect(b"osc [2;Bye]");
        push(b"\x1b]13\x1b]1337;s\x07", vt);
        expect(b"osc [1337;s]");
        push(b"\x1b]1;Hello\x1bD", vt);
        expect(b"control 84");
        push(b"\x1b]1;Hello\x1b", vt);
        expect(b"osc [1;Hello");
        push(b"[2C", vt);
        expect(b"csi 43 2");
        push(b"\x1b]12\x18AB", vt);
        expect(b"text 41,42");
        // A C0 control inside a string, or an OSC or DCS string's command, isn't executed (#606).
        push(b"\x1b]2;\nBye\x07", vt);
        expect(b"osc [2;\nosc Bye]");
        push(b"\x1b]1\r3;x\x07", vt);
        expect(b"osc [13;x]");
        // BEL ends only an OSC string, as in xterm and libghostty-vt (#621). In a DCS string's
        // data, it is text (#620).
        push(b"\x1bPHello\x07World\x1b\\", vt);
        expect(b"dcs [Hello\x07World]");
        push(b"\x1bPHello\x1b\\", vt);
        expect(b"dcs [Hello]");
        push(b"\x90Hello\x9c", vt);
        expect(b"dcs [Hello]");
        push(b"\x1bPABC\x1b", vt);
        expect(b"dcs [ABC");
        push(b"\\", vt);
        expect(b"dcs ]");
        push(b"\x1bPSomething\x1b9", vt);
        expect(b"escape 9");
        push(b"\x1bPSomething\x1bP+q\x1b\\", vt);
        expect(b"dcs [+q]");
        push(b"\x1b_Hello\x1b_World\x1b\\", vt);
        expect(b"apc [World]");
        push(b"\x1bXHello\x1b[2C", vt);
        expect(b"csi 43 2");
        push(b"\x1bP12\x18AB", vt);
        expect(b"text 41,42");
        push(b"\x1bPBy\ne\x1b\\", vt);
        expect(b"dcs [By\ne]");
        push(b"\x1bP$\rqm\x1b\\", vt);
        expect(b"dcs [$qm]");
        // DEL is text in an OSC string, and NUL and C0 controls are text in a DCS string's
        // data; NUL in an OSC string and DEL in a DCS string aren't, as in DEC's parser and
        // libghostty-vt (#620).
        push(b"\x1b]2;ab\x7fcd\x07", vt);
        expect(b"osc [2;ab\x7fcd]");
        push(b"\x1b]\x7f2;title\x07", vt);
        expect(b"osc [\x7f2;title]");
        push(b"\x1b]2\x7f;title\x07", vt);
        expect(b"osc [\x7f;title]");
        push(b"\x1b]2;ab", vt);
        push(b"\x7fcd\x07", vt);
        expect(b"osc [2;ab\nosc \x7fcd]");
        push(b"\x1b]2;ab\x00cd\x07", vt);
        expect(b"osc [2;ab\nosc cd]");
        push(b"\x1bP$qm\x00\x01\t\x1b\\", vt);
        expect(b"dcs [$qm\x00\x01\t]");
        push(b"\x1bP$qab\x7fcd\x1b\\", vt);
        expect(b"dcs [$qab\ndcs cd]");
        push(b"\x1b_ab\rcd\x1b\\", vt);
        expect(b"apc [ab\napc cd]");
        push(b"\x1b^ab\x08cd\x1b\\", vt);
        expect(b"pm [ab\npm cd]");
        push(b"\x1b_Hello\x07World\x1b\\", vt);
        expect(b"apc [Hello\napc World]");
        push(b"\x1b_Hello\x1b\\", vt);
        expect(b"apc [Hello]");
        push(b"\x9fHello\x9c", vt);
        expect(b"apc [Hello]");
        push(b"\x1b^Hello\x07World\x1b\\", vt);
        expect(b"pm [Hello\npm World]");
        push(b"\x1b^Hello\x1b\\", vt);
        expect(b"pm [Hello]");
        push(b"\x9eHello\x9c", vt);
        expect(b"pm [Hello]");
        push(b"\x1bXHello\x07World\x1b\\", vt);
        expect(b"sos [Hello\x07World]");
        push(b"\x1bXHello\x1b\\", vt);
        expect(b"sos [Hello]");
        push(b"\x98Hello\x9c", vt);
        expect(b"sos [Hello]");
        push(b"\x1bXABC\x01DEF\x1b\\", vt);
        expect(b"sos [ABC\x01DEF]");
        push(b"\x1bXABC\x99DEF\x1b\\", vt);
        expect(b"sos [ABC\x99DEF]");
        // After ESC, a control is executed and the string ends before the ESC (#623).
        push(b"\x1b]2;ab\x1b\r\x1b\\", vt);
        expect(b"osc [2;ab\ncontrol 0d\nosc ]");
        push(b"\x1bPzm\x1b\n\x1b\\", vt);
        expect(b"dcs [zm\ncontrol 0a\ndcs ]");
        push(b"\x1b_ab\x1b\x7f\x1b\\", vt);
        expect(b"apc [ab\napc ]");
        push(b"\x1b]2;ab\x1b\x7f\x1b\\", vt);
        expect(b"osc [2;ab\nosc ]");
        push(b"\x1bXab\x1b\r\x1b\\", vt);
        expect(b"sos [ab\ncontrol 0d\nsos ]");
        push(b"\x1b]2;cd\x1b", vt);
        push(b"\r\x1b\\", vt);
        expect(b"osc [2;cd\nosc \ncontrol 0d\nosc ]");
        // So is BEL outside an OSC string (#621).
        push(b"\x1bPzm\x1b\x07\x1b\\", vt);
        expect(b"dcs [zm\ncontrol 07\ndcs ]");
        push(b"\x1bXab\x1b\x07\x1b\\", vt);
        expect(b"sos [ab\ncontrol 07\nsos ]");
        // In an OSC string, ESC BEL ends the string as BEL does, as in xterm (#626).
        push(b"\x1b]2;ab\x1b\x07Y", vt);
        expect(b"osc [2;ab]\ntext 59");
        push(b"\x1b]2;cd\x1b", vt);
        push(b"\x07Y", vt);
        expect(b"osc [2;cd\nosc ]\ntext 59");
        push(b"\x1b]2\x1b\x07Y", vt);
        expect(b"osc [2;]\ntext 59");
        push(b"\x00", vt);
        push(b"\x1b[12\x003m", vt);
        expect(b"csi 6d 123");
        push(b"\x7f", vt);
        push(b"\x1b[12\x7f3m", vt);
        expect(b"csi 6d 123");
        push(b"AB\x7fC", vt);
        expect(b"text 41,42\ntext 43");
        vterm_free(vt);
    }

    /// Bounds of CSI parameter lists and of numbers, as in Neovim's parser (#539).
    #[test]
    fn spec_02parser_bounds() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        vterm_set_utf8(vt, 0);
        wantparser(vt);
        let csi = |params: &str| format!("\x1b[{params}c\x1b[3c").into_bytes();
        let ones = |n: usize| vec!["1"; n].join(";");

        push(&csi(&ones(24)), vt);
        expect(format!("csi 63 {}\ncsi 63 3", vec!["1"; 24].join(",")).as_bytes());
        push(&csi(&format!("{};", ones(23))), vt);
        expect(format!("csi 63 {},*\ncsi 63 3", vec!["1"; 23].join(",")).as_bytes());
        for n in [25, 32, 33, 40] {
            push(&csi(&ones(n)), vt);
            expect(b"csi 63 3");
        }
        push(&csi(&";".repeat(40)), vt);
        expect(b"csi 63 3");
        push(&csi(&format!("{};", ones(24))), vt);
        expect(b"csi 63 3");
        push(&csi(&vec!["1"; 25].join(":")), vt);
        expect(b"csi 63 3");

        push(
            b"\x1b[65535;65536;99999999999999999999;18446744073709551621c",
            vt,
        );
        expect(b"csi 63 65535,65535,65535,65535");
        push(format!("\x1b[{}c", "9".repeat(300)).as_bytes(), vt);
        expect(b"csi 63 65535");

        push(b"\x1b]2147483647;a\x07", vt);
        expect(b"osc [2147483647;a]");
        push(b"\x1b]4294967298;b\x07", vt);
        expect(b"osc [2147483647;b]");
        push(b"\x1b]99999999999999999999999;c\x07", vt);
        expect(b"osc [2147483647;c]");
        vterm_free(vt);
    }

    /// A control sequence that `ESC [` starts within one write takes `csi_whole()`, which parses
    /// it in one go (#886). With it switched off, every sequence takes the byte-by-byte states.
    /// Both give the same callbacks and leave the parser the same, for complete, malformed, cut-off
    /// and nested sequences, in and after strings, written whole and with a break after each ESC,
    /// with UTF-8 off and on.
    #[test]
    fn csi_whole_parses_as_the_states_do() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut inputs: Vec<Vec<u8>> = [
            &b"\x1b[m\x1b[0mx\x1b[1m\x1b[2m\x1b[3mabc"[..],
            b"\x1b[38;5;123m\x1b[48;2;1;2;3mx\x1b[38:2::10:20:30mx",
            b"\x1b[;;;Hx\x1b[15~\x1b[@\x1b[H",
            b"\x1b[?25l\x1b[?1049h\x1b[>4;2m\x1b[=1c\x1b[<0;10;5M\x1b[??>?h",
            b"\x1b[ q\x1b[2 q\x1b[!p\x1b[4$p\x1b[?1;2;3$p\x1b[1;2$rx",
            b"\x1b[99999999999999999999H\x1b[65535;65536Hx",
            b"\x1b[1 2q\x1b[1?h\x1b[ ?qx",
            b"\x1b[1;2\n3H\x1b[1\x7f2H\x1b[1\x002H\x1b[1\x182Hx\x1b[1\x1a2Hx",
            b"\x1b[1\x1b[2Jx\x1b\x1b[1mx\x1b(\x1b[1mx\x1b(0\x1b[1mq",
            b"\x1b[1\xc3\xa92Cx\x1b[1\x85Jx\x1b[4$\xc3\x9cpx",
            b"\x1b]0;title\x1b[1mx\x1bP1$q\x1b[mx\x1bP\x1b[mx\x1b_a\x1b[2mx",
            b"\xe2\x82\x1b[mx\x9b1mx\x1b[",
            b"abc\x1b[12",
            b"\x1b[12;",
            b"\x1b",
        ]
        .iter()
        .map(|input| input.to_vec())
        .collect();
        let many = |part: &str, n: usize, end: &str| {
            let mut seq = b"\x1b[".to_vec();
            seq.extend(part.repeat(n).bytes());
            seq.extend(end.bytes());
            seq
        };
        inputs.extend([
            many("?", 17, "hx"),
            many("1", 1, &(" ".repeat(17) + "qx")),
            many("1;", 25, "mx"),
            many("1;", 23, "1mx"),
            many("1:", 30, "mx"),
            many(";", 30, "Hx"),
        ]);
        let parse = |input: &[u8], utf8: i32, split: bool, whole_off: bool| {
            crate::vterm::parser::CSI_WHOLE_OFF.set(whole_off);
            clear_test_output();
            let vt = init();
            vterm_set_utf8(vt, utf8);
            wantparser(vt);
            if split {
                for part in input.split_inclusive(|&b| b == 0x1b) {
                    push(part, vt);
                }
            } else {
                push(input, vt);
            }
            let parser = TEST_VT.with_borrow(|vt| {
                let p = &vt.as_ref().unwrap().parser;
                format!(
                    "{} {} {} {:?} {} {:?} {} {:?}",
                    p.state,
                    p.in_esc,
                    p.intermedlen,
                    p.intermed,
                    p.csi.leaderlen,
                    p.csi.leader,
                    p.csi.argi,
                    p.csi.args
                )
            });
            vterm_free(vt);
            crate::vterm::parser::CSI_WHOLE_OFF.set(false);
            (
                String::from_utf8_lossy(&take_test_output()).into_owned(),
                parser,
            )
        };
        for input in &inputs {
            for utf8 in [0, 1] {
                for split in [false, true] {
                    let fast = parse(input, utf8, split, false);
                    let states = parse(input, utf8, split, true);
                    let input = input.escape_ascii().to_string();
                    assert_eq!(fast, states, "utf8 {utf8}, split {split}, input {input}");
                }
            }
        }
    }

    /// With UTF-8 on, a byte from 0x80 to 0xFF inside a control sequence is part of a character,
    /// not a C1 control, and is ignored (#783).
    #[test]
    fn spec_02parser_utf8_csi() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        vterm_set_utf8(vt, 1);
        wantparser(vt);
        // The last bytes of U+00E9, U+00DC and U+0100 are A9, 9C (ST) and 80.
        for ch in ["\u{e9}", "\u{dc}", "\u{100}"] {
            push(format!("\x1b[1{ch}Jx").as_bytes(), vt);
            expect(b"csi 4a 1\ntext 78");
        }
        // Inside the parameters, before and after the leader, after an intermediate byte and in
        // an ignored sequence.
        push("\x1b[1\u{e9}2Cx".as_bytes(), vt);
        expect(b"csi 43 12\ntext 78");
        push("\x1b[;\u{e9}2Hx".as_bytes(), vt);
        expect(b"csi 48 *,2\ntext 78");
        push("\x1b[\u{e9}?2Jx".as_bytes(), vt);
        expect(b"csi 4a L=3f 2\ntext 78");
        push("\x1b[?\u{e9}2Jx".as_bytes(), vt);
        expect(b"csi 4a L=3f 2\ntext 78");
        push("\x1b[4$\u{dc}px".as_bytes(), vt);
        expect(b"csi 70 4 I=24\ntext 78");
        for ch in ["\u{dc}", "\u{100}"] {
            push(format!("\x1b[1?2{ch}Jx").as_bytes(), vt);
            expect(b"text 78");
        }
        push(b"\x1b[1?2\x85Jx", vt);
        expect(b"text 78");
        // U+00DB, U+00D0 and U+1F61F end in 9B (CSI), 90 (DCS) and 9F (APC); none of them starts
        // a sequence or a string.
        push("\x1b[3\u{db}2Cx".as_bytes(), vt);
        expect(b"csi 43 32\ntext 78");
        push("\x1b[3\u{d0}Cxy".as_bytes(), vt);
        expect(b"csi 43 3\ntext 78,79");
        push("\x1b[3\u{1f61f}Cxy".as_bytes(), vt);
        expect(b"csi 43 3\ntext 78,79");
        // A lone byte, and a character split between writes.
        push(b"\x1b[3\xc3Cx", vt);
        expect(b"csi 43 3\ntext 78");
        push(b"\x1b[1\xc3", vt);
        expect_nothing();
        push(b"\xa9Jx", vt);
        expect(b"csi 4a 1\ntext 78");
        // The byte doesn't count toward the parameter limit (#539).
        let ones = |n: usize| vec!["1"; n].join(";");
        push(format!("\x1b[{}\u{e9}c", ones(24)).as_bytes(), vt);
        expect(format!("csi 63 {}", vec!["1"; 24].join(",")).as_bytes());
        push(format!("\x1b[{}\u{e9}c\x1b[3c", ones(25)).as_bytes(), vt);
        expect(b"csi 63 3");
        // With UTF-8 off, which `:terminal` doesn't use, the byte ends the sequence and is
        // dropped, as before.
        vterm_set_utf8(vt, 0);
        push(b"\x1b[1\x85Jx", vt);
        expect(b"text 4a,78");
        push(b"\x1b[1?2\x85Jx", vt);
        expect(b"text 4a,78");
        vterm_free(vt);
    }

    #[test]
    fn spec_03encoding_utf8() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let mut encoding = wantencoding();
        encin(b"123", &mut encoding);
        expect(b"encout 31,32,33");
        encin(b"\xc2\x80\xdf\xbf", &mut encoding);
        expect(b"encout 80,7ff");
        encin(b"\xe0\xa0\x80\xef\xbf\xbd", &mut encoding);
        expect(b"encout 800,fffd");
        encin(b"\xf0\x90\x80\x80\xf7\xbf\xbf\xbf", &mut encoding);
        // Above U+10FFFF, each byte is ill-formed (#820).
        expect(b"encout 10000,fffd,fffd,fffd,fffd");
        encin(b"\xf4\x90\x80\x80\xf8\x88\x80\x80\x80", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd");
        encin(b"\xfc\x84\x80\x80\x80\x80\xfe\xff", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd");
        encin(b"\xc2!", &mut encoding);
        expect(b"encout fffd,21");
        encin(b"\xe0!\xe0\xa0!", &mut encoding);
        expect(b"encout fffd,21,fffd,21");
        encin(b"\xf0!\xf0\x90!\xf0\x90\x80!", &mut encoding);
        expect(b"encout fffd,21,fffd,21,fffd,21");
        encin(b"\xc2\xc2\x90", &mut encoding);
        expect(b"encout fffd,90");
        encin(b"\xe0\xc2\x90\xe0\xa0\xc2\x90", &mut encoding);
        expect(b"encout fffd,90,fffd,90");
        encin(
            b"\xf0\xc2\x90\xf0\x90\xc2\x90\xf0\x90\x80\xc2\x90",
            &mut encoding,
        );
        expect(b"encout fffd,90,fffd,90,fffd,90");
        // Overlong forms and surrogates: one U+FFFD for each maximal subpart, here each byte,
        // as the Unicode Standard's section 3.9 describes and libghostty-vt does (#820).
        encin(b"\xc0\x80\xc1\xbf", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd");
        encin(b"\xe0\x80\x80\xe0\x9f\xbf", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd,fffd,fffd");
        encin(b"\xf0\x80\x80\x80\xf0\x8f\xbf\xbf", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd,fffd,fffd,fffd,fffd");
        encin(b"\xed\xa0\x80\xed\xbf\xbf", &mut encoding);
        expect(b"encout fffd,fffd,fffd,fffd,fffd,fffd");
        // A sequence whose second byte is right but whose third isn't is one maximal subpart.
        encin(b"\xe0\xa0A\xf4\x8fA\xed\x9fA", &mut encoding);
        expect(b"encout fffd,41,fffd,41,fffd,41");
        // Noncharacters are well-formed, so they're kept (#818).
        encin(
            b"\xef\xbf\xbe\xef\xbf\xbf\xef\xb7\x90\xf0\x9f\xbf\xbf\xf4\x8f\xbf\xbf",
            &mut encoding,
        );
        expect(b"encout fffe,ffff,fdd0,1ffff,10ffff");
        encin(b"\xc2", &mut encoding);
        encin(b"\xa0", &mut encoding);
        expect(b"encout a0");
        encin(b"\xe0", &mut encoding);
        encin(b"\xa0\x80", &mut encoding);
        expect(b"encout 800");
        encin(b"\xe0\xa0", &mut encoding);
        encin(b"\x80", &mut encoding);
        expect(b"encout 800");
        encin(b"\xf0", &mut encoding);
        encin(b"\x90\x80\x80", &mut encoding);
        expect(b"encout 10000");
        encin(b"\xf0\x90", &mut encoding);
        encin(b"\x80\x80", &mut encoding);
        expect(b"encout 10000");
        encin(b"\xf0\x90\x80", &mut encoding);
        encin(b"\x80", &mut encoding);
        expect(b"encout 10000");
    }

    #[test]
    fn spec_10state_putglyph() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"ABC", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1\nputglyph 43 1 0,2");
        reset(Some(state), None);
        push(b"\xc3\x81\xc3\xa9", vt);
        expect(b"putglyph c1 1 0,0\nputglyph e9 1 0,1");
        reset(Some(state), None);
        push(b"\xc3", vt);
        push(b"\x81", vt);
        expect(b"putglyph c1 1 0,0");
        // A control ends a sequence it cuts short: U+FFFD is printed before the control acts,
        // also when the control comes in a later write (#820).
        reset(Some(state), None);
        push(b"x\xe2\x82\r\ny", vt);
        expect(b"putglyph 78 1 0,0\nputglyph fffd 1 0,1\nputglyph 79 1 1,0");
        reset(Some(state), None);
        push(b"x\xe2\x82", vt);
        expect(b"putglyph 78 1 0,0");
        push(b"\x1b[Dy", vt);
        expect(b"putglyph fffd 1 0,1\nputglyph 79 1 0,1");
        // After a single shift, a byte that ends the previous write's sequence is printed after
        // the U+FFFD, not skipped (#820).
        reset(Some(state), None);
        push(b"\x1bN\xc2", vt);
        push(b"Ay", vt);
        expect(b"putglyph fffd 1 0,0\nputglyph 41 1 0,1\nputglyph 79 1 0,2");
        reset(Some(state), None);
        push(b"\xef\xbc\x90 ", vt);
        expect(b"putglyph ff10 2 0,0\nputglyph 20 1 0,2");
        reset(Some(state), None);
        push(b"\xf0\x9f\x98\x80 ", vt);
        expect(b"putglyph 1f600 2 0,0\nputglyph 20 1 0,2");
        reset(Some(state), None);
        push(b"e\xcc\x81Z", vt);
        expect(b"putglyph 65,301 1 0,0\nputglyph 5a 1 0,1");
        reset(Some(state), None);
        push(b"e", vt);
        expect(b"putglyph 65 1 0,0");
        push(b"\xcc\x81Z", vt);
        expect(b"putglyph 65,301 1 0,0\nputglyph 5a 1 0,1");
        reset(Some(state), None);
        push(b"e\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81", vt);
        expect(b"putglyph 65,301,301,301,301,301,301,301,301,301,301,301,301,301,301,301 1 0,0");
        reset(Some(state), None);
        push(b"e", vt);
        expect(b"putglyph 65 1 0,0");
        push(b"\xcc\x81", vt);
        expect(b"putglyph 65,301 1 0,0");
        push(b"\xcc\x82", vt);
        expect(b"putglyph 65,301,302 1 0,0");
        reset(Some(state), None);
        push(b"\x1b[5;80H", vt);
        push(b"e", vt);
        expect(b"putglyph 65 1 4,79");
        push(b"\xcc\x81", vt);
        expect(b"putglyph 65,301 1 4,79");
        push(b"\xcc\x82Z", vt);
        expect(b"putglyph 65,301,302 1 4,79\nputglyph 5a 1 5,0");
        reset(Some(state), None);
        push(b"\x1b[5;77H", vt);
        push(b"\xf0\x9f\x87\xa6", vt);
        expect(b"putglyph 1f1e6 2 4,76");
        push(b"\xf0\x9f\x87\xa9", vt);
        expect(b"putglyph 1f1e6,1f1e9 2 4,76");
        push(b"\xf0\x9f\x87\xb1", vt);
        expect(b"putglyph 1f1f1 2 4,78");
        push(b"\xf0\x9f\x87\xae", vt);
        expect(b"putglyph 1f1f1,1f1ee 2 4,78");
        push(b"\xf0\x9f\x87\xb2", vt);
        expect(b"putglyph 1f1f2 2 5,0");
        push(b"\xf0\x9f\x87\xa8", vt);
        expect(b"putglyph 1f1f2,1f1e8 2 5,0");
        reset(Some(state), None);
        push(b"\xf0\x9f\x8f\xb3\xef\xb8\x8f\xe2\x80\x8d\xf0\x9f\x8c\x88\xf0\x9f\x8f\xb3\xef\xb8\x8f\xe2\x80\x8d\xe2\x9a\xa7\xef\xb8\x8f\xf0\x9f\x8f\xb4\xe2\x80\x8d\xe2\x98\xa0\xef\xb8\x8f", vt);
        expect(b"putglyph 1f3f3,fe0f,200d,1f308 2 0,0\nputglyph 1f3f3,fe0f,200d,26a7,fe0f 2 0,2\nputglyph 1f3f4,200d,2620,fe0f 2 0,4");
        reset(Some(state), None);
        push(b"\xf0\x9f\x8f\xb3", vt);
        expect(b"putglyph 1f3f3 2 0,0");
        push(b"\xef\xb8\x8f", vt);
        expect(b"putglyph 1f3f3,fe0f 2 0,0");
        push(b"\xe2\x80\x8d", vt);
        expect(b"putglyph 1f3f3,fe0f,200d 2 0,0");
        push(b"\xf0\x9f\x8c\x88", vt);
        expect(b"putglyph 1f3f3,fe0f,200d,1f308 2 0,0");
        push(b"\xe2\x9d\xa4", vt);
        expect(b"putglyph 2764 1 0,2");
        push(b"\xef\xb8\x8f", vt);
        expect(b"putglyph 2764,fe0f 2 0,2");
        push(b"\xe2\x9d\xa4\xef\xb8\x8f", vt);
        expect(b"putglyph 2764,fe0f 2 0,4");
        reset(Some(state), None);
        push(b"A\x1b[1\"qB\x1b[2\"qC", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1 prot\nputglyph 43 1 0,2");
        vterm_free(vt);
    }

    #[test]
    fn spec_11state_movecursor() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"ABC", vt);
        cursor(0, 3, state);
        push(b"\x08", vt);
        cursor(0, 2, state);
        push(b"\t", vt);
        cursor(0, 8, state);
        push(b"\r", vt);
        cursor(0, 0, state);
        push(b"\n", vt);
        cursor(1, 0, state);
        push(b"\x1b[4;2H", vt);
        cursor(3, 1, state);
        push(b"\x08", vt);
        cursor(3, 0, state);
        push(b"\x08", vt);
        cursor(3, 0, state);
        push(b"\x1b[4;80H", vt);
        cursor(3, 79, state);
        push(b"X", vt);
        cursor(3, 79, state);
        push(b"\x08", vt);
        cursor(3, 78, state);
        push(b"\x1b[1;78H", vt);
        cursor(0, 77, state);
        push(b"\t", vt);
        cursor(0, 79, state);
        push(b"\t", vt);
        cursor(0, 79, state);
        reset(Some(state), None);
        push(b"ABC\x1bD", vt);
        cursor(1, 3, state);
        push(b"\x1bM", vt);
        cursor(0, 3, state);
        push(b"\x1bE", vt);
        cursor(1, 0, state);
        reset(Some(state), None);
        push(b"\x1b[B", vt);
        cursor(1, 0, state);
        push(b"\x1b[3B", vt);
        cursor(4, 0, state);
        push(b"\x1b[0B", vt);
        cursor(5, 0, state);
        push(b"\x1b[C", vt);
        cursor(5, 1, state);
        push(b"\x1b[3C", vt);
        cursor(5, 4, state);
        push(b"\x1b[0C", vt);
        cursor(5, 5, state);
        push(b"\x1b[A", vt);
        cursor(4, 5, state);
        push(b"\x1b[3A", vt);
        cursor(1, 5, state);
        push(b"\x1b[0A", vt);
        cursor(0, 5, state);
        push(b"\x1b[D", vt);
        cursor(0, 4, state);
        push(b"\x1b[3D", vt);
        cursor(0, 1, state);
        push(b"\x1b[0D", vt);
        cursor(0, 0, state);
        push(b"   ", vt);
        cursor(0, 3, state);
        push(b"\x1b[E", vt);
        cursor(1, 0, state);
        push(b"   ", vt);
        cursor(1, 3, state);
        push(b"\x1b[2E", vt);
        cursor(3, 0, state);
        push(b"\x1b[0E", vt);
        cursor(4, 0, state);
        push(b"   ", vt);
        cursor(4, 3, state);
        push(b"\x1b[F", vt);
        cursor(3, 0, state);
        push(b"   ", vt);
        cursor(3, 3, state);
        push(b"\x1b[2F", vt);
        cursor(1, 0, state);
        push(b"\x1b[0F", vt);
        cursor(0, 0, state);
        push(b"\n", vt);
        cursor(1, 0, state);
        push(b"\x1b[20G", vt);
        cursor(1, 19, state);
        push(b"\x1b[G", vt);
        cursor(1, 0, state);
        push(b"\x1b[10;5H", vt);
        cursor(9, 4, state);
        push(b"\x1b[8H", vt);
        cursor(7, 0, state);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[10;78H", vt);
        cursor(9, 77, state);
        push(b"ABC", vt);
        cursor(9, 79, state);
        push(b"\x1b[10;80H", vt);
        push(b"C", vt);
        cursor(9, 79, state);
        push(b"X", vt);
        cursor(10, 1, state);
        reset(Some(state), None);
        push(b"\x1b[A", vt);
        cursor(0, 0, state);
        push(b"\x1b[D", vt);
        cursor(0, 0, state);
        push(b"\x1b[25;80H", vt);
        cursor(24, 79, state);
        push(b"\x1b[B", vt);
        cursor(24, 79, state);
        push(b"\x1b[C", vt);
        cursor(24, 79, state);
        push(b"\x1b[E", vt);
        cursor(24, 0, state);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[F", vt);
        cursor(0, 0, state);
        push(b"\x1b[999G", vt);
        cursor(0, 79, state);
        push(b"\x1b[99;99H", vt);
        cursor(24, 79, state);
        reset(Some(state), None);
        push(b"\x1b[5`", vt);
        cursor(0, 4, state);
        push(b"\x1b[3a", vt);
        cursor(0, 7, state);
        push(b"\x1b[3j", vt);
        cursor(0, 4, state);
        push(b"\x1b[3;3f", vt);
        cursor(2, 2, state);
        push(b"\x1b[5d", vt);
        cursor(4, 2, state);
        push(b"\x1b[2e", vt);
        cursor(6, 2, state);
        push(b"\x1b[2k", vt);
        cursor(4, 2, state);
        reset(Some(state), None);
        push(b"\t", vt);
        cursor(0, 8, state);
        push(b"   ", vt);
        cursor(0, 11, state);
        push(b"\t", vt);
        cursor(0, 16, state);
        push(b"       ", vt);
        cursor(0, 23, state);
        push(b"\t", vt);
        cursor(0, 24, state);
        push(b"        ", vt);
        cursor(0, 32, state);
        push(b"\t", vt);
        cursor(0, 40, state);
        push(b"\x1b[I", vt);
        cursor(0, 48, state);
        push(b"\x1b[2I", vt);
        cursor(0, 64, state);
        push(b"\x1b[Z", vt);
        cursor(0, 56, state);
        push(b"\x1b[2Z", vt);
        cursor(0, 40, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_11state_movecursor_tbmargins() {
        // CUU, CUD, CNL and CPL stop at the top and bottom margins unless the cursor starts
        // outside them, as in xterm and libghostty-vt (#565).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        // Margins at rows 4-9.
        push(b"\x1b[5;10r", vt);
        push(b"\x1b[8;1H\x1b[10A", vt);
        cursor(4, 0, state);
        push(b"\x1b[A", vt);
        cursor(4, 0, state);
        push(b"\x1b[15;1H\x1b[20A", vt);
        cursor(4, 0, state);
        push(b"\x1b[3;1H\x1b[5A", vt);
        cursor(0, 0, state);
        push(b"\x1b[6;1H\x1b[10B", vt);
        cursor(9, 0, state);
        push(b"\x1b[B", vt);
        cursor(9, 0, state);
        push(b"\x1b[1;1H\x1b[20B", vt);
        cursor(9, 0, state);
        push(b"\x1b[12;1H\x1b[50B", vt);
        cursor(24, 0, state);
        push(b"\x1b[6;5H\x1b[10E", vt);
        cursor(9, 0, state);
        push(b"\x1b[8;5H\x1b[10F", vt);
        cursor(4, 0, state);
        push(b"\x1b[2;5H\x1b[10E", vt);
        cursor(9, 0, state);
        push(b"\x1b[20;5H\x1b[30F", vt);
        cursor(4, 0, state);
        push(b"\x1b[r", vt);
        push(b"\x1b[8;1H\x1b[10A", vt);
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_11state_movecursor_origin_column() {
        // In origin mode, CHA and HPA count the column from the left margin, as CUP does, and stop
        // at the right margin, as in xterm and libghostty-vt (#800).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        // Margins at rows 1-4 and columns 3-7.
        push(b"\x1b[?69h\x1b[4;8s\x1b[2;5r\x1b[?6h", vt);
        push(b"\x1b[2;2H", vt);
        cursor(2, 4, state);
        push(b"\x1b[3G", vt);
        cursor(2, 5, state);
        push(b"\x1b[2;2H\x1b[3`", vt);
        cursor(2, 5, state);
        push(b"\x1b[G", vt);
        cursor(2, 3, state);
        push(b"\x1b[99G", vt);
        cursor(2, 7, state);
        push(b"\x1b[`", vt);
        cursor(2, 3, state);
        push(b"\x1b[99`", vt);
        cursor(2, 7, state);
        // Outside origin mode, they count from the screen's left edge.
        push(b"\x1b[?6l\x1b[3;6H\x1b[2G", vt);
        cursor(2, 1, state);
        push(b"\x1b[3;6H\x1b[2`", vt);
        cursor(2, 1, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_11state_movecursor_origin() {
        // In origin mode, CBT stops at the left margin, as libghostty-vt's `horizontalTabBack`
        // does, and goes on to the tab stop otherwise (#748). A double-width row holds half the
        // columns in origin mode too.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let run = |seq: &[u8]| {
            clear_test_output();
            let vt = init();
            let _ = wantstate(vt, StateOpts::default());
            push(seq, vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            vterm_free(vt);
            (pos.row, pos.col)
        };
        // Margins at columns 3-7, and the cursor in column 5.
        assert_eq!(run(b"\x1b[?69h\x1b[4;8s\x1b[?6h\x1b[1;3H\x1b[Z"), (0, 3));
        assert_eq!(run(b"\x1b[?69h\x1b[4;8s\x1b[1;6H\x1b[Z"), (0, 0));
        assert_eq!(run(b"\x1b#6\x1b[?6h\x1b[1;80H"), (0, 39));
        assert_eq!(run(b"\x1b#6\x1b[?6h\x1b[2;80H\x1b[d"), (0, 39));
    }
    #[test]
    fn spec_11state_movecursor_reverse_wrap() {
        // With autowrap set, BS and CUB continue at the end of the row above with reverse
        // wraparound (45) if that row wrapped, and with extended reverse wraparound (1045) whether
        // or not it did, as libghostty-vt's `cursorLeft` does (#642).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"\x1b[?45h", vt);
        push(&[b'a'; 85], vt);
        push(b"\x1b[2;1H\x08", vt);
        cursor(0, 79, state);
        push(b"\x1b[2;1H\x1b[3D", vt);
        cursor(0, 77, state);
        // 45 stops at the top margin.
        push(b"\x1b[2;1H\x1b[99D", vt);
        cursor(0, 0, state);
        // The row above row 2 didn't wrap.
        push(b"\x1b[3;1H\x08", vt);
        cursor(2, 0, state);
        // A pending wrap takes one move.
        push(b"\x1b[4;1H", vt);
        push(&[b'b'; 80], vt);
        push(b"\x08", vt);
        cursor(3, 79, state);
        // 1045 continues whether or not the row above wrapped, and from the top margin at the
        // bottom margin.
        push(b"\x1b[?45l\x1b[?1045h\x1b[3;1H\x08", vt);
        cursor(1, 79, state);
        push(b"\x1b[1;1H\x08", vt);
        cursor(24, 79, state);
        push(b"\x1b[5;10r\x1b[5;1H\x1b[2D", vt);
        cursor(9, 78, state);
        // Each cycle of the margins takes 480 moves.
        push(b"\x1b[5;1H\x1b[65535D", vt);
        cursor(6, 65, state);
        // Above the top margin, it stops at row 0.
        push(b"\x1b[1;1H\x1b[3D", vt);
        cursor(0, 0, state);
        // Without autowrap, or after DECSTR, it stops at the left margin.
        push(b"\x1b[r\x1b[?7l\x1b[3;1H\x08", vt);
        cursor(2, 0, state);
        push(b"\x1b[?7h\x1b[!p\x1b[3;1H\x08", vt);
        cursor(2, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_12state_scroll() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: false,
                s: true,
            },
        );
        push(b"\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n", vt);
        cursor(24, 0, state);
        push(b"\n", vt);
        expect(b"scrollrect 0..25,0..80 => +1,+0");
        cursor(24, 0, state);
        reset(Some(state), None);
        push(b"\x1b[25H", vt);
        push(b"\x1bD", vt);
        expect(b"scrollrect 0..25,0..80 => +1,+0");
        reset(Some(state), None);
        push(b"\x1bM", vt);
        expect(b"scrollrect 0..25,0..80 => -1,+0");
        reset(Some(state), None);
        push(b"\x1b[1;10r", vt);
        cursor(0, 0, state);
        push(b"\n\n\n\n\n\n\n\n\n", vt);
        cursor(9, 0, state);
        push(b"\n", vt);
        expect(b"scrollrect 0..10,0..80 => +1,+0");
        cursor(9, 0, state);
        push(b"\x1b[20H", vt);
        cursor(19, 0, state);
        push(b"\n", vt);
        cursor(20, 0, state);
        push(b"\x1b[9;10r", vt);
        push(b"\x1b[10H", vt);
        push(b"\x1bM", vt);
        cursor(8, 0, state);
        push(b"\x1bM", vt);
        expect(b"scrollrect 8..10,0..80 => -1,+0");
        push(b"\x1b[25H", vt);
        cursor(24, 0, state);
        push(b"\n", vt);
        cursor(24, 0, state);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[3;10r\x1b[10;40s", vt);
        push(b"\x1b[10;10H\n", vt);
        expect(b"scrollrect 2..10,9..40 => +1,+0");
        push(b"\x1bD", vt);
        expect(b"scrollrect 2..10,9..40 => +1,+0");
        push(b"\x1b[3;10H\x1bM", vt);
        expect(b"scrollrect 2..10,9..40 => -1,+0");
        push(b"\x1bP$qr\x1b\\", vt);
        expect_output(b"\x1bP1$r3;10r\x1b\\");
        push(b"\x1bP$qs\x1b\\", vt);
        expect_output(b"\x1bP1$r10;40s\x1b\\");
        push(b"\x1b[?69l\x1b[;0s\x1b[?69h", vt);
        reset(Some(state), None);
        push(b"\x1b[S", vt);
        expect(b"scrollrect 0..25,0..80 => +1,+0");
        cursor(0, 0, state);
        push(b"\x1b[2S", vt);
        expect(b"scrollrect 0..25,0..80 => +2,+0");
        cursor(0, 0, state);
        push(b"\x1b[100S", vt);
        expect(b"scrollrect 0..25,0..80 => +25,+0");
        push(b"\x1b[T", vt);
        expect(b"scrollrect 0..25,0..80 => -1,+0");
        cursor(0, 0, state);
        push(b"\x1b[2T", vt);
        expect(b"scrollrect 0..25,0..80 => -2,+0");
        cursor(0, 0, state);
        push(b"\x1b[100T", vt);
        expect(b"scrollrect 0..25,0..80 => -25,+0");
        push(b"\x1b[5;20r", vt);
        push(b"\x1b[S", vt);
        expect(b"scrollrect 4..20,0..80 => +1,+0");
        push(b"\x1b[T", vt);
        expect(b"scrollrect 4..20,0..80 => -1,+0");
        reset(Some(state), None);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[3;10r\x1b[10;40s", vt);
        cursor(0, 0, state);
        push(b"\x1b[3;10H", vt);
        cursor(2, 9, state);
        push(b"\x1b[S", vt);
        expect(b"scrollrect 2..10,9..40 => +1,+0");
        push(b"\x1b[?69l", vt);
        push(b"\x1b[S", vt);
        expect(b"scrollrect 2..10,0..80 => +1,+0");
        reset(Some(state), None);
        push(b"\x1b[100;105r\x1bD", vt);
        push(b"\x1b[5;2r\x1bD", vt);
        reset(Some(state), None);
        let _ = state;
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: true,
                f: false,
                g: false,
                m: true,
                p: false,
                s: false,
            },
        );
        push(b"\x1b[S", vt);
        expect(b"moverect 1..25,0..80 -> 0..24,0..80\nerase 24..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[2S", vt);
        expect(b"moverect 2..25,0..80 -> 0..23,0..80\nerase 23..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[T", vt);
        expect(b"moverect 0..24,0..80 -> 1..25,0..80\nerase 0..1,0..80");
        cursor(0, 0, state);
        push(b"\x1b[2T", vt);
        expect(b"moverect 0..23,0..80 -> 2..25,0..80\nerase 0..2,0..80");
        cursor(0, 0, state);
        push(b"\x1b[5;5H", vt);
        cursor(4, 4, state);
        push(b"\x1b[r", vt);
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_12state_scroll_region_limits() {
        // DECSTBM takes a top margin of 0 as the first row and a bottom margin of 0 or below the
        // screen as the last row. It ignores margins that don't leave at least two rows, without
        // moving the cursor or ending a pending wrap, as libghostty-vt and xterm do (#746).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Margins at rows 4-9 stay, and so does the cursor.
        push(b"\x1b[5;10r\x1b[3;4H", vt);
        for ignored in [
            &b"\x1b[7;7r"[..],
            b"\x1b[8;6r",
            b"\x1b[30;40r",
            b"\x1b[25;0r",
            b"\x1b[30r",
        ] {
            push(ignored, vt);
            cursor(2, 3, state);
        }
        push(b"\x1b[10;1H\n", vt);
        expect(b"scrollrect 4..10,0..80 => +1,+0");
        push(b"\x1b[?6h\x1b[2;3H\x1b[9;5r", vt);
        cursor(5, 2, state);
        push(b"\x1b[?6l\x1b[20;0r", vt);
        cursor(0, 0, state);
        push(b"\x1b[25;1H\n", vt);
        expect(b"scrollrect 19..25,0..80 => +1,+0");
        push(b"\x1b[3;4H\x1b[20;100r", vt);
        cursor(0, 0, state);
        push(b"\x1b[25;1H\n", vt);
        expect(b"scrollrect 19..25,0..80 => +1,+0");
        push(b"\x1b[0;3r\x1b[3;1H\n", vt);
        expect(b"scrollrect 0..3,0..80 => +1,+0");
        // The pending wrap stays, so the next character wraps.
        push(b"\x1b[r\x1b[1;80Hx", vt);
        cursor(0, 79, state);
        push(b"\x1b[3;3rx", vt);
        cursor(1, 1, state);
        // Margins at the screen's edges are the whole screen, which follows a resize.
        push(b"\x1b[1;25r", vt);
        resize(30, 80, vt);
        push(b"\x1b[30;1H\n", vt);
        expect(b"scrollrect 0..30,0..80 => +1,+0");
        // On a screen one row high, even the whole screen is fewer than two rows.
        resize(1, 80, vt);
        push(b"\x1b[1;4H\x1b[r", vt);
        cursor(0, 3, state);
        push(b"\x1b[1;1r", vt);
        cursor(0, 3, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_12state_scroll_outside_lrmargins() {
        // With left and right margins, LF, VT, FF, IND and NEL at the bottom margin, and RI at the
        // top margin, scroll only with the cursor between the margins. Outside them nothing
        // scrolls and the cursor stays on the margin, as in xterm and libghostty-vt; on other rows
        // it moves a row as before (#687).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Rows 3-10, columns 10-40.
        push(b"\x1b[?69h\x1b[3;10r\x1b[10;40s", vt);
        for col in [9, 41, 80] {
            for control in [&b"\n"[..], b"\x0b", b"\x0c", b"\x1bD"] {
                push(format!("\x1b[10;{col}H").as_bytes(), vt);
                push(control, vt);
                expect_nothing();
                cursor(9, col - 1, state);
            }
            // NEL's carriage return goes to the first column from either side (#564).
            push(format!("\x1b[10;{col}H\x1bE").as_bytes(), vt);
            expect_nothing();
            cursor(9, 0, state);
            push(format!("\x1b[3;{col}H\x1bM").as_bytes(), vt);
            expect_nothing();
            cursor(2, col - 1, state);
        }
        for col in [10, 40] {
            push(format!("\x1b[10;{col}H\x1bD").as_bytes(), vt);
            expect(b"scrollrect 2..10,9..40 => +1,+0");
            cursor(9, col - 1, state);
            push(format!("\x1b[3;{col}H\x1bM").as_bytes(), vt);
            expect(b"scrollrect 2..10,9..40 => -1,+0");
            cursor(2, col - 1, state);
        }
        // Away from the margin rows, outside the margins, the cursor moves a row.
        push(b"\x1b[5;1H\x1bD", vt);
        cursor(5, 0, state);
        push(b"\x1b[5;1H\x1bM", vt);
        cursor(3, 0, state);
        push(b"\x1b[2;1H\x1bM", vt);
        cursor(0, 0, state);
        push(b"\x1b[20;1H\x1bD", vt);
        cursor(20, 0, state);
        expect_nothing();
        // A pending wrap right of the margins ends without a scroll, so `Z` goes to the last column.
        push(b"\x1b[10;75Hxxxxxx\x1bDZ", vt);
        expect_nothing();
        cursor(9, 79, state);
        // Text that wraps there goes on at the left margin of the same row, which continues no
        // other row (#695).
        push(b"\x1b[10;75Hxxxxxxy", vt);
        expect_nothing();
        cursor(9, 10, state);
        lineinfo(9, false, false, false, state);
        // Without DECLRMM the margins are the whole row.
        push(b"\x1b[?69l\x1b[10;1H\x1bD", vt);
        expect(b"scrollrect 2..10,0..80 => +1,+0");
        push(b"\x1b[3;1H\x1bM", vt);
        expect(b"scrollrect 2..10,0..80 => -1,+0");
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: true,
                e: true,
                f: false,
                g: false,
                m: false,
                p: false,
                s: true,
            },
        );
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ACD", vt);
        push(b"\x1b[2D", vt);
        cursor(0, 1, state);
        push(b"\x1b[@", vt);
        expect(b"scrollrect 0..1,1..80 => +0,-1");
        cursor(0, 1, state);
        push(b"B", vt);
        cursor(0, 2, state);
        push(b"\x1b[3@", vt);
        expect(b"scrollrect 0..1,2..80 => +0,-3");
        push(b"\x1b[?69h", vt);
        push(b"\x1b[;50s", vt);
        push(b"\x1b[20G\x1b[@", vt);
        expect(b"scrollrect 0..1,19..50 => +0,-1");
        push(b"\x1b[70G\x1b[@", vt);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABBC", vt);
        push(b"\x1b[3D", vt);
        cursor(0, 1, state);
        push(b"\x1b[P", vt);
        expect(b"scrollrect 0..1,1..80 => +0,+1");
        cursor(0, 1, state);
        push(b"\x1b[3P", vt);
        expect(b"scrollrect 0..1,1..80 => +0,+3");
        cursor(0, 1, state);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[;50s", vt);
        push(b"\x1b[20G\x1b[P", vt);
        expect(b"scrollrect 0..1,19..50 => +0,+1");
        push(b"\x1b[70G\x1b[P", vt);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABC", vt);
        push(b"\x1b[2D", vt);
        cursor(0, 1, state);
        push(b"\x1b[X", vt);
        expect(b"erase 0..1,1..2");
        cursor(0, 1, state);
        push(b"\x1b[3X", vt);
        expect(b"erase 0..1,1..4");
        cursor(0, 1, state);
        push(b"\x1b[100X", vt);
        expect(b"erase 0..1,1..80");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"A\r\nC", vt);
        cursor(1, 1, state);
        push(b"\x1b[L", vt);
        expect(b"scrollrect 1..25,0..80 => -1,+0");
        // libvterm leaves the cursor in its column; xterm, libghostty-vt and ECMA-48 move it to
        // the left margin (#573).
        cursor(1, 0, state);
        push(b"\rB", vt);
        cursor(1, 1, state);
        push(b"\x1b[3L", vt);
        expect(b"scrollrect 1..25,0..80 => -3,+0");
        push(b"\x1b[5;15r", vt);
        push(b"\x1b[5H\x1b[L", vt);
        expect(b"scrollrect 4..15,0..80 => -1,+0");
        push(b"\x1b[20H\x1b[L", vt);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[10;50s", vt);
        push(b"\x1b[5;10H\x1b[L", vt);
        expect(b"scrollrect 4..15,9..50 => -1,+0");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"A\r\nB\r\nB\r\nC", vt);
        cursor(3, 1, state);
        push(b"\x1b[2H", vt);
        cursor(1, 0, state);
        push(b"\x1b[M", vt);
        expect(b"scrollrect 1..25,0..80 => +1,+0");
        cursor(1, 0, state);
        push(b"\x1b[3M", vt);
        expect(b"scrollrect 1..25,0..80 => +3,+0");
        cursor(1, 0, state);
        push(b"\x1b[5;15r", vt);
        push(b"\x1b[5H\x1b[M", vt);
        expect(b"scrollrect 4..15,0..80 => +1,+0");
        push(b"\x1b[20H\x1b[M", vt);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[10;50s", vt);
        push(b"\x1b[5;10H\x1b[M", vt);
        expect(b"scrollrect 4..15,9..50 => +1,+0");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        push(b"\x1b[20G\x1b[5'}", vt);
        expect(b"scrollrect 0..25,19..80 => +0,-5");
        push(b"\x1b[?69h", vt);
        push(b"\x1b[4;20r\x1b[20;60s", vt);
        push(b"\x1b[4;20H\x1b[3'}", vt);
        expect(b"scrollrect 3..20,19..60 => +0,-3");
        push(b"\x1b[70G\x1b['}", vt);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        push(b"\x1b[20G\x1b[5'~", vt);
        expect(b"scrollrect 0..25,19..80 => +0,+5");
        push(b"\x1b[?69h", vt);
        push(b"\x1b[4;20r\x1b[20;60s", vt);
        push(b"\x1b[4;20H\x1b[3'~", vt);
        expect(b"scrollrect 3..20,19..60 => +0,+3");
        push(b"\x1b[70G\x1b['~", vt);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABCDE", vt);
        push(b"\x1b[3D", vt);
        cursor(0, 2, state);
        push(b"\x1b[0K", vt);
        expect(b"erase 0..1,2..80");
        cursor(0, 2, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABCDE", vt);
        push(b"\x1b[3D", vt);
        cursor(0, 2, state);
        push(b"\x1b[1K", vt);
        expect(b"erase 0..1,0..3");
        cursor(0, 2, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABCDE", vt);
        push(b"\x1b[3D", vt);
        cursor(0, 2, state);
        push(b"\x1b[2K", vt);
        expect(b"erase 0..1,0..80");
        cursor(0, 2, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[11G", vt);
        cursor(0, 10, state);
        push(b"\x1b[?0K", vt);
        expect(b"erase 0..1,10..80 selective");
        cursor(0, 10, state);
        push(b"\x1b[?1K", vt);
        expect(b"erase 0..1,0..11 selective");
        cursor(0, 10, state);
        push(b"\x1b[?2K", vt);
        expect(b"erase 0..1,0..80 selective");
        cursor(0, 10, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[2;2H", vt);
        cursor(1, 1, state);
        push(b"\x1b[0J", vt);
        expect(b"erase 1..2,1..80\nerase 2..25,0..80");
        cursor(1, 1, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[2;2H", vt);
        cursor(1, 1, state);
        push(b"\x1b[1J", vt);
        expect(b"erase 0..1,0..80\nerase 1..2,0..2");
        cursor(1, 1, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[2;2H", vt);
        cursor(1, 1, state);
        push(b"\x1b[2J", vt);
        expect(b"erase 0..25,0..80");
        cursor(1, 1, state);
        push(b"\x1b[3J", vt);
        expect(b"sb_clear");
        // Without a screen to find the last row that isn't empty, CSI 22 J moves every row into
        // history. As for every function, parameters after the ones it takes are ignored, and a
        // colon makes the sequence ignored (#688, #749).
        push(b"\x1b[22:J\x1b[22:1J\x1b[2:2J", vt);
        expect_nothing();
        cursor(1, 1, state);
        for seq in [b"\x1b[22;J".as_slice(), b"\x1b[22;1J", b"\x1b[22;;J"] {
            push(seq, vt);
            expect(b"scrollrect 0..25,0..80 => +25,+0");
            cursor(0, 0, state);
        }
        // RIS discards the history and every row, after erasing the screen, and DECSTR keeps
        // them (#556).
        push(b"\x1bc", vt);
        expect(b"erase 0..25,0..80\nfull_reset");
        push(b"\x1b[!p", vt);
        expect_nothing();
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        push(b"\x1b[5;5H", vt);
        cursor(4, 4, state);
        push(b"\x1b[?0J", vt);
        expect(b"erase 4..5,4..80 selective\nerase 5..25,0..80 selective");
        cursor(4, 4, state);
        push(b"\x1b[?1J", vt);
        expect(b"erase 0..4,0..80 selective\nerase 4..5,0..5 selective");
        cursor(4, 4, state);
        push(b"\x1b[?2J", vt);
        expect(b"erase 0..25,0..80 selective");
        cursor(4, 4, state);
        push(b"\x1b[2\"q", vt);
        push(b"\x1bP$q\"q\x1b\\", vt);
        expect_output(b"\x1bP1$r0\"q\x1b\\");
        push(b"\x1b[1\"q", vt);
        push(b"\x1bP$q\"q\x1b\\", vt);
        expect_output(b"\x1bP1$r1\"q\x1b\\");
        push(b"\x1b[\"q", vt);
        push(b"\x1bP$q\"q\x1b\\", vt);
        expect_output(b"\x1bP1$r0\"q\x1b\\");
        let _ = state;
        let state = wantstate(
            vt,
            StateOpts {
                b: true,
                e: true,
                f: false,
                g: false,
                m: true,
                p: false,
                s: false,
            },
        );
        expect(b"erase 0..25,0..80");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ACD", vt);
        push(b"\x1b[2D", vt);
        cursor(0, 1, state);
        push(b"\x1b[@", vt);
        expect(b"moverect 0..1,1..79 -> 0..1,2..80\nerase 0..1,1..2");
        cursor(0, 1, state);
        push(b"B", vt);
        cursor(0, 2, state);
        push(b"\x1b[3@", vt);
        expect(b"moverect 0..1,2..77 -> 0..1,5..80\nerase 0..1,2..5");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"ABBC", vt);
        push(b"\x1b[3D", vt);
        cursor(0, 1, state);
        push(b"\x1b[P", vt);
        expect(b"moverect 0..1,2..80 -> 0..1,1..79\nerase 0..1,79..80");
        cursor(0, 1, state);
        push(b"\x1b[3P", vt);
        expect(b"moverect 0..1,4..80 -> 0..1,1..77\nerase 0..1,77..80");
        cursor(0, 1, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_lrmargins() {
        // Text, IRM, CR, LF with LNM, NEL, CNL, CPL, BS, CUB, CUF, HT and CHT respect the left and
        // right margins, as in xterm and libghostty-vt (#564). Right of the right margin, CR goes to
        // column 0, as in xterm, and HT and CHT go to the next tab stop. libghostty-vt moves CR to
        // the left margin and leaves HT and CHT in place there, and xterm moves HT and CHT back to
        // the right margin; the maintainer kept Nero's behavior.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Margins at columns 4-9.
        push(b"\x1b[?69h\x1b[5;10s", vt);
        // Text wraps at the right margin to the left margin, without continuing the row.
        push(b"\x1b[2;5Habcdef", vt);
        cursor(1, 9, state);
        push(b"g", vt);
        cursor(2, 5, state);
        lineinfo(2, false, false, false, state);
        // Text left of the margins also stops at the right margin.
        push(b"\x1b[4;1H0123456789", vt);
        cursor(3, 9, state);
        push(b"x", vt);
        cursor(4, 5, state);
        lineinfo(4, false, false, false, state);
        // A wrap at the screen edge, from right of the margins, continues the row.
        push(b"\x1b[6;80Hxy", vt);
        cursor(6, 5, state);
        lineinfo(6, false, false, true, state);
        // A wide character that doesn't fit before the right margin wraps.
        push(b"\x1b[8;10H\xef\xbc\x90", vt);
        cursor(8, 6, state);
        lineinfo(8, false, false, false, state);
        // Without autowrap, text stops at the right margin.
        push(b"\x1b[?7l\x1b[10;5Habcdefgh", vt);
        cursor(9, 9, state);
        push(b"\x1b[?7h", vt);
        // IRM shifts up to the right margin, and not at all outside the margins.
        push(b"\x1b[4h\x1b[12;6HX", vt);
        expect(b"scrollrect 11..12,5..10 => +0,-1");
        push(b"\x1b[12;2HX\x1b[12;12HX", vt);
        expect_nothing();
        push(b"\x1b[4l", vt);
        // CR goes to the left margin inside the margins and in origin mode, and to column 0
        // outside them.
        push(b"\x1b[3;8H\r", vt);
        cursor(2, 4, state);
        push(b"\x1b[3;2H\r", vt);
        cursor(2, 0, state);
        push(b"\x1b[3;14H\r", vt);
        cursor(2, 0, state);
        push(b"\x1b[?6h\x1b[1;3H\r", vt);
        cursor(0, 4, state);
        push(b"\x1b[?6l", vt);
        // LF with LNM, NEL, CNL and CPL include a CR.
        push(b"\x1b[20h\x1b[3;8H\n", vt);
        cursor(3, 4, state);
        push(b"\x1b[20l\x1b[3;8H\x1bE", vt);
        cursor(3, 4, state);
        push(b"\x1b[3;8H\x1b[E", vt);
        cursor(3, 4, state);
        push(b"\x1b[3;8H\x1b[F", vt);
        cursor(1, 4, state);
        // BS and CUB stop at the left margin unless the cursor is left of it.
        push(b"\x1b[3;5H\x08", vt);
        cursor(2, 4, state);
        push(b"\x1b[3;3H\x08", vt);
        cursor(2, 1, state);
        push(b"\x1b[3;6H\x1b[5D", vt);
        cursor(2, 4, state);
        push(b"\x1b[3;3H\x1b[5D", vt);
        cursor(2, 0, state);
        // CUF, HT and CHT stop at the right margin unless the cursor is right of it.
        push(b"\x1b[3;6H\x1b[10C", vt);
        cursor(2, 9, state);
        push(b"\x1b[3;12H\x1b[10C", vt);
        cursor(2, 21, state);
        push(b"\x1b[3;6H\t\t", vt);
        cursor(2, 9, state);
        push(b"\x1b[3;6H\x1b[2I", vt);
        cursor(2, 9, state);
        push(b"\x1b[3;12H\t", vt);
        cursor(2, 16, state);
        push(b"\x1b[3;12H\x1b[I", vt);
        cursor(2, 16, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_vpb_hpb() {
        // VPB and HPB are the inverses of VPR and HPR: outside origin mode they move past the top
        // and left margins, and HPB doesn't wrap back to the row above with reverse wraparound.
        // libghostty-vt treats them as CUU and CUB; the maintainer kept Nero's behavior (#572).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Top and bottom margins at rows 1-2.
        push(b"\x1b[2;3r\x1b[3;1H\x1b[5k", vt);
        cursor(0, 0, state);
        push(b"\x1b[4;1H\x1b[5k", vt);
        cursor(0, 0, state);
        // In origin mode, they stop at the margins.
        push(b"\x1b[?6h\x1b[2;1H\x1b[5k", vt);
        cursor(1, 0, state);
        push(b"\x1b[?6l\x1b[r", vt);
        // Left and right margins at columns 4-9.
        push(b"\x1b[?69h\x1b[5;10s\x1b[2;8H\x1b[5j", vt);
        cursor(1, 2, state);
        push(b"\x1b[?69l", vt);
        // With reverse wraparound, CUB continues on the row that wrapped into this one, and HPB
        // stops at column 0.
        push(b"\x1b[?45h\x1b[H", vt);
        push(&[b'a'; 85], vt);
        push(b"\x1b[2;1H\x1b[D", vt);
        cursor(0, 79, state);
        push(b"\x1b[2;1H\x1b[j", vt);
        cursor(1, 0, state);
        push(b"\x1b[?1045h\x1b[2;1H\x1b[j", vt);
        cursor(1, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_tbmargins() {
        // ICH and DCH apply on rows outside the top and bottom margins, where IL and DL do
        // nothing, as in xterm and libghostty-vt (#566).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Margins at rows 4-14.
        push(b"\x1b[5;15r", vt);
        push(b"\x1b[2;10H\x1b[2@", vt);
        expect(b"scrollrect 1..2,9..80 => +0,-2");
        push(b"\x1b[20;10H\x1b[3P", vt);
        expect(b"scrollrect 19..20,9..80 => +0,+3");
        push(b"\x1b[2;10H\x1b[L\x1b[20;10H\x1b[M", vt);
        expect_nothing();
        // With left and right margins at columns 4-49, only the columns limit them.
        push(b"\x1b[?69h\x1b[5;50s", vt);
        push(b"\x1b[2;10H\x1b[@", vt);
        expect(b"scrollrect 1..2,9..50 => +0,-1");
        push(b"\x1b[20;10H\x1b[P", vt);
        expect(b"scrollrect 19..20,9..50 => +0,+1");
        push(b"\x1b[2;60H\x1b[@\x1b[2;2H\x1b[P", vt);
        expect_nothing();
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_ildl_cursor() {
        // IL and DL move the cursor to the left margin, as in xterm, libghostty-vt and ECMA-48,
        // which also clears a pending wrap. Outside the region they do nothing (#573).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"\x1b[2;3H\x1b[L", vt);
        cursor(1, 0, state);
        push(b"\x1b[2;3H\x1b[M", vt);
        cursor(1, 0, state);
        // Margins at columns 1-9.
        push(b"\x1b[?69h\x1b[2;10s\x1b[2;4H\x1b[L", vt);
        cursor(1, 1, state);
        push(b"\x1b[2;4H\x1b[M", vt);
        cursor(1, 1, state);
        // Above the region at rows 4-9.
        push(b"\x1b[?69l\x1b[5;10r\x1b[2;3H\x1b[L", vt);
        cursor(1, 2, state);
        push(b"\x1b[M", vt);
        cursor(1, 2, state);
        push(b"\x1b[r\x1b[3;80HX\x1b[L", vt);
        cursor(2, 0, state);
        push(b"Y", vt);
        cursor(2, 1, state);
        // In one column the cursor stays put, but the pending wrap is still cleared, so the next
        // character overwrites the row instead of wrapping.
        resize(25, 1, vt);
        push(b"\x1b[2;1HA\x1b[LB", vt);
        cursor(1, 0, state);
        push(b"\x1b[2;1HA\x1b[MB", vt);
        cursor(1, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_pendwrap() {
        // ICH, DCH, ECH, EL, ED, DECSEL and DECSED clear the pending wrap, as DEC STD 070 lists, so
        // the next character overwrites the last column instead of wrapping. ED 3 and unknown
        // modes keep it, as in xterm and libghostty-vt. DECIC and DECDC, which apply ICH and DCH to
        // each row of the region, clear it too, as in libghostty-vt (#574).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        let after = |seq: &[u8]| {
            push(b"\x1b[2;80HA", vt);
            push(seq, vt);
            push(b"Z", vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            (pos.row, pos.col)
        };
        let clearing: [&[u8]; 17] = [
            b"\x1b[@",
            b"\x1b[P",
            b"\x1b[X",
            b"\x1b[K",
            b"\x1b[1K",
            b"\x1b[2K",
            b"\x1b[J",
            b"\x1b[1J",
            b"\x1b[2J",
            b"\x1b[?K",
            b"\x1b[?1K",
            b"\x1b[?2K",
            b"\x1b[?J",
            b"\x1b[?1J",
            b"\x1b[?2J",
            b"\x1b['}",
            b"\x1b['~",
        ];
        for seq in clearing {
            assert_eq!(after(seq), (1, 79), "{}", String::from_utf8_lossy(seq));
        }
        for seq in [&b"\x1b[3J"[..], b"\x1b[5K", b"\x1b[5J"] {
            assert_eq!(after(seq), (2, 1), "{}", String::from_utf8_lossy(seq));
        }
        // DECIC and DECDC are ignored outside the scroll region, and keep it.
        push(b"\x1b[3;10r", vt);
        assert_eq!(after(b"\x1b['}"), (2, 1));
        assert_eq!(after(b"\x1b['~"), (2, 1));
        push(b"\x1b[r", vt);
        // Inside left and right margins at columns 70-80.
        push(b"\x1b[?69h\x1b[70;80s", vt);
        assert_eq!(after(b"\x1b[@"), (1, 79));
        assert_eq!(after(b"\x1b[P"), (1, 79));
        assert_eq!(after(b"\x1b['}"), (1, 79));
        assert_eq!(after(b"\x1b['~"), (1, 79));
        // Outside left and right margins at columns 10-20, ICH and DCH are ignored and keep it, as
        // in xterm. Neovim clears it for ICH (see MAINTAIN.md).
        push(b"\x1b[10;20s", vt);
        assert_eq!(after(b"\x1b[@"), (2, 10));
        assert_eq!(after(b"\x1b[P"), (2, 10));
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_linefeed_ends_pendwrap() {
        // LF, VT, FF, IND, NEL and RI end a pending wrap also when the cursor stays on its row, as
        // DEC STD 070, xterm and libghostty-vt do, so the next character overwrites the last
        // column. That includes RI that scrolls the region at its top margin, as in DEC STD 070
        // and xterm, where Neovim keeps it (see MAINTAIN.md, #698).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        for (setup, control, at) in [
            // At the bottom of the screen, which scrolls.
            (&b"\x1b[5;1H"[..], &b"\n"[..], (4, 9)),
            (b"\x1b[5;1H", b"\x0b", (4, 9)),
            (b"\x1b[5;1H", b"\x0c", (4, 9)),
            (b"\x1b[5;1H", b"\x1bD", (4, 9)),
            // At the bottom of a region, which scrolls.
            (b"\x1b[1;3r\x1b[3;1H", b"\n", (2, 9)),
            // On the screen's last row below a region, where nothing moves.
            (b"\x1b[1;3r\x1b[5;1H", b"\n", (4, 9)),
            (b"\x1b[1;3r\x1b[5;1H", b"\x1bD", (4, 9)),
            // On the screen's first row above a region, where nothing moves.
            (b"\x1b[3;5r\x1b[1;1H", b"\x1bM", (0, 9)),
            // At the top of a region, which scrolls.
            (b"\x1b[1;3r\x1b[1;1H", b"\x1bM", (0, 9)),
            // A line feed and RI that move the cursor.
            (b"\x1b[1;1H", b"\n", (1, 9)),
            (b"\x1b[2;1H", b"\x1bM", (0, 9)),
        ] {
            push(b"\x1b[r\x1b[2J", vt);
            push(setup, vt);
            push(b"xxxxxxxxxx", vt);
            push(control, vt);
            push(b"Z", vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            assert_eq!(
                (pos.row, pos.col),
                at,
                "{} {}",
                setup.escape_ascii(),
                control.escape_ascii()
            );
        }
        // NEL's carriage return also ends it when it moves the cursor. On a terminal one column
        // wide it doesn't, and `Z` would wrap and mark its row as continuing the row above.
        resize(5, 1, vt);
        push(b"\x1b[r\x1b[2J\x1b[5;1Hx\x1bEZ", vt);
        cursor(4, 0, state);
        lineinfo(4, false, false, false, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_bs_cr_end_pendwrap() {
        // BS and CR end a pending wrap also when the cursor can't move, as DEC STD 070 lists and
        // xterm and libghostty-vt do, so the next character overwrites the column. With a pending
        // wrap the cursor is on the row's last column, so it can't move only on a row one column
        // wide: on a screen one column wide, or a double-width row of a screen two or three columns
        // wide (#739). CUB and BS with reverse wraparound already ended it; HT keeps it, as in
        // xterm and libghostty-vt (#574).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 1, vt);
        for (setup, control, wraps) in [
            (&b""[..], &b""[..], true),
            (b"", b"\x08", false),
            (b"", b"\r", false),
            (b"\x1b[?6h", b"\r", false),
            (b"", b"\x1b[D", false),
            (b"\x1b[?45h", b"\x08", false),
            (b"", b"\t", true),
        ] {
            push(b"\x1b[?6l\x1b[?45l\x1b[2J\x1b[H", vt);
            push(setup, vt);
            push(b"x", vt);
            push(control, vt);
            push(b"Z", vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            let row = i32::from(wraps);
            assert_eq!(
                (pos.row, pos.col),
                (row, 0),
                "{} {}",
                setup.escape_ascii(),
                control.escape_ascii()
            );
            lineinfo(1, false, false, wraps, state);
        }
        // A double-width row of a screen two columns wide is one column wide too (#562).
        resize(5, 2, vt);
        for control in [&b"\x08"[..], b"\r"] {
            push(b"\x1b[?6l\x1b[?45l\x1b[2J\x1b[H\x1b#6x", vt);
            push(control, vt);
            push(b"Z", vt);
            cursor(0, 0, state);
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_wrap_reset() {
        // ECH, DCH and DECDC end the cursor's row's wrap into the next row. IL, DL, SD, RI at the
        // top of the region, and SU unless the rows go into history, end the wraps where rows
        // that weren't adjacent become adjacent, without left and right margins. Rows that move
        // together keep their wraps. As in libghostty-vt (#680).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        // A line of 25 characters from the first column of `row`, wrapping onto the next two rows.
        let wrapped = |row: i32| {
            push(b"\x1b[r\x1b[?69l\x1b[2J", vt);
            push(
                format!("\x1b[{};1H{}", row + 1, "A".repeat(25)).as_bytes(),
                vt,
            );
            lineinfo(row + 1, false, false, true, state);
            lineinfo(row + 2, false, false, true, state);
        };
        wrapped(0);
        push(b"\x1b[1;3H\x1b[X", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        wrapped(0);
        push(b"\x1b[1;3H\x1b[0X", vt);
        lineinfo(1, false, false, false, state);
        wrapped(0);
        push(b"\x1b[2;3H\x1b[P", vt);
        lineinfo(1, false, false, true, state);
        lineinfo(2, false, false, false, state);
        // DCH outside the left and right margins at columns 3-8 is ignored; inside, it ends it.
        wrapped(0);
        push(b"\x1b[?69h\x1b[3;8s\x1b[1;1H\x1b[P", vt);
        lineinfo(1, false, false, true, state);
        push(b"\x1b[1;4H\x1b[P", vt);
        lineinfo(1, false, false, false, state);
        // DECDC ends the wraps of every row of the region, rows 1-2 here.
        wrapped(0);
        push(b"\x1b[2;3r\x1b[2;3H\x1b['~", vt);
        lineinfo(1, false, false, true, state);
        lineinfo(2, false, false, false, state);
        // Outside the region it is ignored.
        wrapped(0);
        push(b"\x1b[2;3r\x1b[1;3H\x1b['~", vt);
        lineinfo(1, false, false, true, state);
        // IL at row 2 moves rows 2-3 to rows 3-4: row 3 no longer continues the new blank row,
        // and row 4 still continues row 3.
        wrapped(1);
        push(b"\x1b[3;1H\x1b[L", vt);
        lineinfo(2, false, false, false, state);
        lineinfo(3, false, false, false, state);
        lineinfo(4, false, false, true, state);
        // IL in rows 0-1 pushes row 1 out of the region, so row 2 no longer continues it.
        wrapped(0);
        push(b"\x1b[1;2r\x1b[1;1H\x1b[L", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, false, state);
        // DL at row 1 moves rows 2-3 up to rows 1-2.
        wrapped(1);
        push(b"\x1b[2;1H\x1b[M", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        // DL in rows 0-1: row 2 now follows a blank row.
        wrapped(1);
        push(b"\x1b[1;2r\x1b[1;1H\x1b[M", vt);
        lineinfo(2, false, false, false, state);
        // SD in rows 1-4.
        wrapped(0);
        push(b"\x1b[2;5r\x1b[T", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, false, state);
        lineinfo(3, false, false, true, state);
        // SD on the whole screen moves the line as a whole.
        wrapped(0);
        push(b"\x1b[T", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        lineinfo(3, false, false, true, state);
        // RI at the top of rows 1-4.
        wrapped(0);
        push(b"\x1b[2;5r\x1b[2;1H\x1bM", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, false, state);
        lineinfo(3, false, false, true, state);
        // SU in rows 1-4 drops row 1, so row 2, now row 1, no longer continues row 0.
        wrapped(0);
        push(b"\x1b[2;5r\x1b[S", vt);
        lineinfo(1, false, false, false, state);
        // SU at the top of the main screen moves row 0 into history, which row 1, now row 0,
        // still continues.
        wrapped(0);
        push(b"\x1b[S", vt);
        lineinfo(0, false, false, true, state);
        lineinfo(1, false, false, true, state);
        // On the alternate screen the rows don't go into history, so SU in rows 0-1 is DL there.
        push(b"\x1b[?1049h", vt);
        wrapped(0);
        push(b"\x1b[1;2r\x1b[S", vt);
        lineinfo(0, false, false, false, state);
        lineinfo(2, false, false, false, state);
        push(b"\x1b[?1049l", vt);
        // With left and right margins, rows don't move as a whole and keep their wraps, unless
        // the margins span every column.
        wrapped(1);
        push(b"\x1b[?69h\x1b[1;9s\x1b[3;1H\x1b[L", vt);
        lineinfo(2, false, false, true, state);
        wrapped(1);
        push(b"\x1b[?69h\x1b[1;10s\x1b[3;1H\x1b[L", vt);
        lineinfo(3, false, false, false, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_last_column_ends_wrap() {
        // A write of a row's last column ends the row's wrap into the next row, and text that goes
        // on past the column wraps again. Writes before the last column or at a right margin before
        // it, line feeds and cursor moves keep the wrap (#972).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        // A line of 25 characters from the first row, wrapping onto the next two rows.
        let wrapped = || {
            push(b"\x1b[r\x1b[?69l\x1b[2J\x1b[H", vt);
            push("A".repeat(25).as_bytes(), vt);
            lineinfo(1, false, false, true, state);
            lineinfo(2, false, false, true, state);
        };
        // The program rewrites the first row to its last column, then goes to the next row with
        // CR LF, as ConPTY repaints rows. The next row still continues the row below it.
        wrapped();
        push(format!("\x1b[H{}\r\nYYY", "B".repeat(10)).as_bytes(), vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        // A write of the last column alone.
        wrapped();
        push(b"\x1b[1;10HZ\x1b[2;1H", vt);
        lineinfo(1, false, false, false, state);
        // Text that goes on past the last column wraps again.
        wrapped();
        push(format!("\x1b[H{}", "B".repeat(11)).as_bytes(), vt);
        lineinfo(1, false, false, true, state);
        // Writes before the last column, LF and cursor moves keep the wrap, as shells move the
        // cursor down a wrapped command line with LF.
        wrapped();
        push(b"\x1b[1;3HX\nY\x1b[1;9HZ\x1b[2;1H", vt);
        lineinfo(1, false, false, true, state);
        // A write at a right margin before the last column keeps it.
        wrapped();
        push(b"\x1b[?69h\x1b[3;8s\x1b[1;8HQ", vt);
        lineinfo(1, false, false, true, state);
        // A double-width row ends at half the columns.
        push(b"\x1b[?69l\x1b[2J\x1b[H\x1b#6", vt);
        push("D".repeat(7).as_bytes(), vt);
        lineinfo(0, true, false, false, state);
        lineinfo(1, false, false, true, state);
        push(b"\x1b[1;5HE\r\n", vt);
        lineinfo(1, false, false, false, state);
        // The screen's last row has no row below it.
        push(b"\x1b[5;10HZ", vt);
        cursor(4, 9, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_erase_ends_top_wrap() {
        // ED 2, ED 1 from a row below the top and RIS end the top row's wrap into the line in
        // history, as libghostty-vt's `clearRows` and `fullReset` reset the rows they clear. ED 0
        // and ED 1 treat the cursor's row as EL does, which keeps it (#890). DECSED does what ED
        // does here, where no cell is protected (#891).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        // A line of 55 characters from the top-left corner: its first row goes into history, and
        // the top row continues it.
        let wrapped = || {
            push(b"\x1b[H\x1b[2J", vt);
            push("A".repeat(55).as_bytes(), vt);
            lineinfo(0, false, false, true, state);
        };
        for erase in [
            &b"\x1b[2J"[..],
            b"\x1b[3;1H\x1b[1J",
            b"\x1bc",
            b"\x1b[?2J",
            b"\x1b[3;1H\x1b[?1J",
        ] {
            wrapped();
            push(erase, vt);
            lineinfo(0, false, false, false, state);
        }
        for keep in [
            &b"\x1b[1;5H\x1b[1J"[..],
            b"\x1b[H\x1b[J",
            b"\x1b[H\x1b[2K",
            b"\x1b[1;5H\x1b[?1J",
            b"\x1b[H\x1b[?J",
            b"\x1b[H\x1b[?2K",
        ] {
            wrapped();
            push(keep, vt);
            lineinfo(0, false, false, true, state);
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_selective_erase_keeps_protected_wraps() {
        // DECSED and DECSEL end the wraps that ED and EL end, except that a row whose last cell
        // they keep, a protected one, still wraps into the next row, and the top row still
        // continues the line in history while they keep its first cell (#891).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        resize(5, 10, vt);
        let wraps = || {
            TEST_VT.with_borrow(|vt| {
                let state = vt.as_ref().unwrap().state_ref();
                (0..5)
                    .map(|row| vterm_state_get_lineinfo(state, row).continuation())
                    .collect::<Vec<_>>()
            })
        };
        let after = |text: &[u8], erase: &[u8]| {
            reset(None, Some(screen));
            push(text, vt);
            push(erase, vt);
            wraps()
        };
        let pairs: [(&[u8], &[u8]); 7] = [
            (b"\x1b[2J", b"\x1b[?2J"),
            (b"\x1b[H\x1b[J", b"\x1b[H\x1b[?J"),
            (b"\x1b[2;5H\x1b[J", b"\x1b[2;5H\x1b[?J"),
            (b"\x1b[4;1H\x1b[1J", b"\x1b[4;1H\x1b[?1J"),
            (b"\x1b[2;1H\x1b[K", b"\x1b[2;1H\x1b[?K"),
            (b"\x1b[2;1H\x1b[2K", b"\x1b[2;1H\x1b[?2K"),
            (b"\x1b[2;3H\x1b[1K", b"\x1b[2;3H\x1b[?1K"),
        ];
        // With nothing protected, each ends the same wraps as the plain erase. The top row
        // continues the line whose first row went into history.
        let unprotected = "A".repeat(55);
        for (plain, selective) in pairs {
            let want = after(unprotected.as_bytes(), plain);
            assert_eq!(
                after(unprotected.as_bytes(), selective),
                want,
                "{}",
                String::from_utf8_lossy(selective)
            );
        }
        // Protected text that goes on from the second row into the third keeps that wrap.
        let across = format!("{}\x1b[1\"qPPQQ\x1b[0\"q{}", "x".repeat(18), "y".repeat(10));
        assert_eq!(
            after(across.as_bytes(), b"\x1b[2J"),
            [false, false, false, false, false]
        );
        for (_, selective) in pairs {
            // A line erase keeps the wraps of the other rows, and one that doesn't reach the
            // row's end keeps them all.
            let want = if selective.ends_with(b"K") {
                [false, true, true, true, false]
            } else if selective.starts_with(b"\x1b[2;5H") {
                [false, true, true, false, false]
            } else {
                [false, false, true, false, false]
            };
            assert_eq!(
                after(across.as_bytes(), selective),
                want,
                "{}",
                String::from_utf8_lossy(selective)
            );
        }
        // So does a protected wide character that wraps, with the column it skipped.
        let wide = format!("{}\x1b[1\"q\u{ff10}\x1b[0\"qy", "x".repeat(9));
        assert_eq!(
            after(wide.as_bytes(), b"\x1b[2J"),
            [false, false, false, false, false]
        );
        assert_eq!(
            after(wide.as_bytes(), b"\x1b[?2J"),
            [false, true, false, false, false]
        );
        // A double-width row's last cell is the one in the middle of the screen.
        let double = "\x1b[2;1H\x1b#6xxxx\x1b[1\"qPQ\x1b[0\"q";
        assert_eq!(
            after(double.as_bytes(), b""),
            [false, false, true, false, false]
        );
        assert_eq!(
            after(double.as_bytes(), b"\x1b[2;1H\x1b[J"),
            [false, false, false, false, false]
        );
        assert_eq!(
            after(double.as_bytes(), b"\x1b[2;1H\x1b[?J"),
            [false, false, true, false, false]
        );
        // A protected first cell keeps the top row's wrap into the line in history; another
        // protected cell of the top row doesn't.
        let first = format!("{}\x1b[1\"qP\x1b[0\"q{}", "A".repeat(10), "A".repeat(44));
        let second = format!("{}\x1b[1\"qP\x1b[0\"q{}", "A".repeat(11), "A".repeat(43));
        for (plain, selective) in [
            (&b"\x1b[2J"[..], &b"\x1b[?2J"[..]),
            (b"\x1b[3;1H\x1b[1J", b"\x1b[3;1H\x1b[?1J"),
        ] {
            assert!(after(first.as_bytes(), selective)[0]);
            assert!(!after(second.as_bytes(), selective)[0]);
            assert!(!after(first.as_bytes(), plain)[0]);
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edits_end_broken_wraps() {
        // A row whose wrap a cleared prompt broke counts with the line above it for 'scrollback'
        // until an edit ends what is left of the wrap: text that wraps into it, an erase of the
        // row above to its end, a write of the row above's last column, a deleted character in the
        // row above (DCH), an erase of the whole row, and DECALN, also on the top row, which has
        // no row above. Writes in the row and erases of part of it keep it (#981).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        for (row, edit, keeps) in [
            (2, "\x1b[2;1HAAAAAAAAAAB", false),
            (2, "\x1b[2;5H\x1b[K", false),
            (2, "\x1b[2;10HZ", false),
            (2, "\x1b[2;5H\x1b[P", false),
            (2, "\x1b[3;1H\x1b[2K", false),
            (2, "\x1b[3;1H\x1b[K", false),
            (2, "\x1b#8", false),
            (0, "\x1b#8", false),
            (2, "\x1b[3;1HXYZ", true),
            (2, "\x1b[3;5H\x1b[K", true),
            (2, "\x1b[3;5H\x1b[1K", true),
            (2, "\x1b[2;5H\x1b[1K", true),
        ] {
            push(b"\x1b[2J\x1b[H", vt);
            set_broken_wrap(row, state);
            push(edit.as_bytes(), vt);
            assert_eq!(
                broken_wrap(row as i32, state),
                keeps,
                "{edit:?} on row {row}"
            );
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_linefeed_wrap_reset() {
        // A line feed at the bottom of a region without left and right margins ends the wrap of
        // the row below the region, and the wrap of the region's new top row unless the rows go
        // above the region (#683).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        // A line of 25 characters from the first column of `row`, wrapping onto the next two rows.
        let wrapped = |row: i32| {
            push(b"\x1b[r\x1b[?69l\x1b[2J", vt);
            push(
                format!("\x1b[{};1H{}", row + 1, "A".repeat(25)).as_bytes(),
                vt,
            );
            lineinfo(row + 1, false, false, true, state);
            lineinfo(row + 2, false, false, true, state);
        };
        // LF, IND, NEL and text wrapping at the bottom of rows 1-3 drop row 1, so row 2, now row 1,
        // no longer continues it.
        for (scroll, wraps) in [
            (&b"\n"[..], false),
            (&b"\x1bD"[..], false),
            (&b"\x1bE"[..], false),
            (&b"BBBBBBBBBBBB"[..], true),
        ] {
            wrapped(0);
            push(b"\x1b[2;4r\x1b[4;1H", vt);
            push(scroll, vt);
            lineinfo(1, false, false, false, state);
            lineinfo(2, false, false, false, state);
            lineinfo(3, false, false, wraps, state);
        }
        // At the bottom of rows 0-2 on the main screen, row 0 goes into history. Row 1, now row 0,
        // still continues it, and row 2 moves with row 1, but row 3 doesn't continue the new blank
        // row 2.
        wrapped(0);
        push(b"\x1b[1;3r\x1b[3;1H\n", vt);
        lineinfo(0, false, false, true, state);
        lineinfo(1, false, false, true, state);
        wrapped(1);
        push(b"\x1b[1;3r\x1b[3;1H\n", vt);
        lineinfo(1, false, false, true, state);
        lineinfo(2, false, false, false, state);
        lineinfo(3, false, false, false, state);
        // SU does the same there.
        wrapped(1);
        push(b"\x1b[1;3r\x1b[S", vt);
        lineinfo(1, false, false, true, state);
        lineinfo(3, false, false, false, state);
        // On the whole screen the line moves as a whole.
        wrapped(2);
        push(b"\x1b[5;1H\n", vt);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        lineinfo(3, false, false, true, state);
        // On the alternate screen the rows of rows 0-1 don't go anywhere, so row 1, now row 0,
        // no longer continues row 0, nor row 2 the new blank row.
        push(b"\x1b[?1049h", vt);
        wrapped(0);
        push(b"\x1b[1;2r\x1b[2;1H\n", vt);
        lineinfo(0, false, false, false, state);
        lineinfo(2, false, false, false, state);
        push(b"\x1b[?1049l", vt);
        // With left and right margins, rows don't move as a whole and keep their wraps.
        wrapped(1);
        push(b"\x1b[?69h\x1b[1;9s\x1b[2;4r\x1b[4;1H\n", vt);
        lineinfo(2, false, false, true, state);
        lineinfo(3, false, false, true, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_wrap_in_place() {
        // Text that wraps where the line feed can't move the cursor, on the screen's last row
        // below the region, goes on over the same row, which then continues no other row (#695).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        push(b"\x1b[1;3r\x1b[4;1Habove\x1b[5;1HAAAAAAAAAABB", vt);
        cursor(4, 2, state);
        lineinfo(4, false, false, false, state);
        // A wrap on the row above the last one still moves down and continues the row.
        push(b"\x1b[2J\x1b[4;1HAAAAAAAAAABB", vt);
        cursor(4, 2, state);
        lineinfo(4, false, false, true, state);
        // A row that a wrap reached keeps its mark when the text then wraps in place on it.
        push(b"AAAAAAAAB", vt);
        cursor(4, 1, state);
        lineinfo(4, false, false, true, state);
        // A wide character that wraps in place doesn't mark its skipped column as padding, as the
        // row continues no other row (#903). U+FF10 is 2 columns wide.
        push(b"\x1b[2J\x1b[5;1HAAAAAAAAA\xef\xbc\x90", vt);
        cursor(4, 2, state);
        let spacer_head = TEST_VT.with_borrow(|v| {
            vterm_state_get_lineinfo(v.as_ref().unwrap().state_ref(), 4).spacer_head()
        });
        assert!(!spacer_head);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_fresh_line() {
        // OSC 133;A and N, alone or followed by `;` and options, and L alone start a fresh line:
        // unless the cursor is in the initial column, a carriage return and a line feed, which
        // scrolls as LF does. Other commands don't move the cursor, and neither do strings that
        // libghostty-vt's parser rejects, such as one over 2048 bytes after `133;` (#689).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        // Sends `input` with the cursor on row 0, column `col`.
        let from = |col: i32, input: &[u8]| {
            push(format!("\x1b[1;{}H", col + 1).as_bytes(), vt);
            push(input, vt);
        };
        let long = |command: &str, len: usize| osc(&format!("{command};{}", "x".repeat(len - 2)));
        for text in ["A", "N", "L", "A;", "A;aid=1", "N;aid=1", "A;redraw=1"] {
            from(3, osc(text).as_bytes());
            cursor(1, 0, state);
        }
        from(3, b"\x1b]133;A\x07");
        cursor(1, 0, state);
        from(3, long("A", 2048).as_bytes());
        cursor(1, 0, state);
        for text in [
            "P", "B", "I", "C", "D", "D;0", "P;k=s", "Z", "", "Ax", "a", "L;", "L;x",
        ] {
            from(3, osc(text).as_bytes());
            cursor(0, 3, state);
        }
        for input in [
            &b"\x1b]133\x1b\\"[..],
            b"\x1b]0133;A\x1b\\",
            long("A", 2049).as_bytes(),
            long("N", 2049).as_bytes(),
        ] {
            from(3, input);
            cursor(0, 3, state);
        }
        // A string can arrive in parts, even the command's digits.
        from(3, b"\x1b]13");
        push(b"3;A", vt);
        push(b";aid=1\x1b\\", vt);
        cursor(1, 0, state);
        from(3, b"\x1b]133;L");
        push(b"x\x1b\\", vt);
        cursor(0, 3, state);
        from(3, format!("\x1b]133;A;{}", "x".repeat(2000)).as_bytes());
        push(format!("{}\x1b\\", "x".repeat(47)).as_bytes(), vt);
        cursor(0, 3, state);
        from(3, format!("\x1b]133;A;{}", "x".repeat(2000)).as_bytes());
        push(format!("{}\x1b\\", "x".repeat(46)).as_bytes(), vt);
        cursor(1, 0, state);
        // In the first column nothing happens, and a pending wrap ends without wrapping.
        from(0, osc("A").as_bytes());
        cursor(0, 0, state);
        push(format!("\x1b[1;1H{}", "x".repeat(80)).as_bytes(), vt);
        push(osc("A").as_bytes(), vt);
        cursor(1, 0, state);
        push(b"X", vt);
        cursor(1, 1, state);
        lineinfo(1, false, false, false, state);
        // With left and right margins, the initial column is the left margin, or the first column
        // left of it.
        push(b"\x1b[?69h\x1b[5;20s", vt);
        for (col, row_after, col_after) in [(12, 1, 4), (5, 1, 4), (2, 1, 0), (4, 0, 4), (0, 0, 0)]
        {
            from(col, osc("A").as_bytes());
            cursor(row_after, col_after, state);
        }
        // Right of the right margin, the carriage return goes to the first column, as xterm's does,
        // where libghostty-vt's goes to the left margin (#564).
        from(30, osc("A").as_bytes());
        cursor(1, 0, state);
        push(b"\x1b[?69l", vt);
        expect_nothing();
        // At the bottom of the screen or of a region the line feed scrolls. Below the region on the
        // last row it can't move the cursor.
        push(b"\x1b[25;5H", vt);
        push(osc("A").as_bytes(), vt);
        expect(b"scrollrect 0..25,0..80 => +1,+0");
        cursor(24, 0, state);
        push(b"\x1b[2;4r\x1b[4;3H", vt);
        push(osc("A").as_bytes(), vt);
        expect(b"scrollrect 1..4,0..80 => +1,+0");
        cursor(3, 0, state);
        push(b"\x1b[25;3H", vt);
        push(osc("A").as_bytes(), vt);
        expect_nothing();
        cursor(24, 0, state);
        // In origin mode the cursor goes to the next row in the region.
        push(b"\x1b[?6h\x1b[1;3H", vt);
        push(osc("A").as_bytes(), vt);
        expect_nothing();
        cursor(2, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_wrap_end() {
        // After its fresh line, OSC 133;A or N with the cursor in the first column ends the wrap
        // into the cursor's row, since a new prompt starts its own line, as libghostty-vt does. L, P
        // and B keep it, and so does A in another column (#689).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        // A line of 25 characters from the first column of row 0, wrapping onto rows 1 and 2.
        let wrapped = || {
            push(b"\x1b[r\x1b[?69l\x1b[2J\x1b[1;1H", vt);
            push("A".repeat(25).as_bytes(), vt);
            lineinfo(1, false, false, true, state);
            lineinfo(2, false, false, true, state);
        };
        for (text, ends) in [
            ("A", true),
            ("N", true),
            ("A;aid=1", true),
            ("N;aid=1", true),
            ("L", false),
            ("P", false),
            ("B", false),
            ("Ax", false),
        ] {
            wrapped();
            push(b"\x1b[2;1H", vt);
            push(osc(text).as_bytes(), vt);
            cursor(1, 0, state);
            lineinfo(1, false, false, !ends, state);
            lineinfo(2, false, false, true, state);
        }
        // From another column, the fresh line first goes to the first column of the next row.
        wrapped();
        push(b"\x1b[1;5H", vt);
        push(osc("A").as_bytes(), vt);
        cursor(1, 0, state);
        lineinfo(1, false, false, false, state);
        lineinfo(2, false, false, true, state);
        wrapped();
        push(b"\x1b[2;5H", vt);
        push(osc("A").as_bytes(), vt);
        cursor(2, 0, state);
        lineinfo(1, false, false, true, state);
        lineinfo(2, false, false, false, state);
        wrapped();
        push(b"\x1b[1;5H", vt);
        push(osc("L").as_bytes(), vt);
        cursor(1, 0, state);
        lineinfo(1, false, false, true, state);
        // At a left margin, the cursor is in the initial column but not the first one. Left of the
        // margin, the first column is the initial column.
        wrapped();
        push(b"\x1b[?69h\x1b[3;9s\x1b[2;3H", vt);
        push(osc("A").as_bytes(), vt);
        cursor(1, 2, state);
        lineinfo(1, false, false, true, state);
        wrapped();
        push(b"\x1b[?69h\x1b[3;9s\x1b[2;1H", vt);
        push(osc("A").as_bytes(), vt);
        cursor(1, 0, state);
        lineinfo(1, false, false, false, state);
        // On the top row, the wrap from the line that went into history ends too.
        push(b"\x1b[r\x1b[?69l\x1b[2J\x1b[1;1H", vt);
        push("A".repeat(60).as_bytes(), vt);
        lineinfo(0, false, false, true, state);
        push(b"\x1b[1;1H", vt);
        push(osc("A").as_bytes(), vt);
        cursor(0, 0, state);
        lineinfo(0, false, false, false, state);
        lineinfo(1, false, false, true, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_semantic_content() {
        // OSC 133;A, N and P make the cursor write a prompt and mark its row: a continuation when
        // the first option whose key is `k` has the value `c` or `s`, else a prompt, as
        // libghostty-vt reads the option. B and I make the cursor write input, which with I ends at
        // the end of the line, and C and D make it write output; C in the first column also removes
        // the row's mark. Strings that libghostty-vt's parser rejects change nothing (#690).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        use SemanticContent::{Input, Output, Prompt};
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        // Sends `text` in the first column of row 1, after a reset.
        let send = |text: &str| {
            push(b"\x1bc\x1b[2;1H", vt);
            push(osc(text).as_bytes(), vt);
        };
        for (text, mark) in [
            ("A", pr),
            ("N", pr),
            ("P", pr),
            ("A;k=i", pr),
            ("N;k=r", pr),
            ("A;k=c", co),
            ("N;k=s", co),
            ("P;k=c", co),
            ("P;k=s", co),
            ("P;k=x", pr),
            ("P;k=C", pr),
            ("P;K=c", pr),
            ("P;k=cc", pr),
            ("P;k=", pr),
            ("P;k=c=d", pr),
            ("P;k", pr),
            ("P;kk=c", pr),
            ("P;=k=c", pr),
            ("P; k=c", pr),
            ("P;aid=1;k=c", co),
            ("P;k;k=c", co),
            ("P;;;k=c", co),
            ("P;k=c;", co),
            ("P;k=c;k=i", co),
            ("P;k=cc;k=c", pr),
            ("P;k=x;k=c", pr),
        ] {
            send(text);
            cursor(1, 0, state);
            prompt_marks(&[no, mark, no], state);
            semantic(Prompt, false, state);
        }
        send(&format!("P;{};k=c", "x".repeat(2040)));
        prompt_marks(&[no, co, no], state);
        // A string can arrive in parts, even the command's digits or an option.
        let fragmented: [&[&[u8]]; 4] = [
            &[b"\x1b]13", b"3;P;k", b"=c\x1b\\"],
            &[b"\x1b]133;", b"P", b";k=", b"c", b"\x1b\\"],
            &[b"\x1b]133;P", b";k=c\x1b\\"],
            &[b"\x1b]133;P;", b"aid=1;", b"k=c\x1b\\"],
        ];
        for parts in fragmented {
            push(b"\x1bc\x1b[2;1H", vt);
            for part in parts {
                push(part, vt);
            }
            prompt_marks(&[no, co, no], state);
            semantic(Prompt, false, state);
        }
        for (text, content, clear_eol, mark) in [
            ("B", Input, false, pr),
            ("B;x=1", Input, false, pr),
            ("I", Input, true, pr),
            ("C", Output, false, no),
            ("C;x=1", Output, false, no),
            ("D", Output, false, pr),
            ("D;0", Output, false, pr),
            ("P;k=c", Prompt, false, co),
        ] {
            send("P");
            push(osc(text).as_bytes(), vt);
            semantic(content, clear_eol, state);
            prompt_marks(&[no, mark, no], state);
        }
        send("I");
        push(osc("B").as_bytes(), vt);
        semantic(Input, false, state);
        send("B");
        push(osc("I").as_bytes(), vt);
        semantic(Input, true, state);
        // C in another column keeps the mark.
        send("P");
        push(b"ab", vt);
        push(osc("C").as_bytes(), vt);
        semantic(Output, false, state);
        prompt_marks(&[no, pr, no], state);
        // Invalid strings, and L in the first column.
        for input in [
            osc("Ax"),
            osc("Bx"),
            osc("Ix"),
            osc("Cx"),
            osc("Dx"),
            osc("Px"),
            osc("L;"),
            osc("L"),
            osc("Z"),
            osc("b"),
            osc(""),
            "\x1b]133\x1b\\".to_string(),
            "\x1b]0133;C\x1b\\".to_string(),
            osc(&format!("C;{}", "x".repeat(2047))),
            osc(&format!("P;k=c;{}", "x".repeat(2043))),
        ] {
            send("I");
            push(input.as_bytes(), vt);
            semantic(Input, true, state);
            prompt_marks(&[no, no, no], state);
            cursor(1, 0, state);
        }
        send("B");
        push(osc("Ix").as_bytes(), vt);
        semantic(Input, false, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_linefeed() {
        // While the cursor writes a prompt or input, a line feed marks the row it reaches, or the
        // row it stays on, as a continuation, replacing its mark: LF, VT, FF, IND, NEL and the line
        // feeds of a wrap and of a fresh line do; RI doesn't. The line feed ends input that OSC
        // 133;I said ends at the end of the line, and then doesn't mark the row, but a wrap keeps
        // that input, as libghostty-vt's `printWrap` does. Output marks nothing (#690).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        use SemanticContent::{Input, Output, Prompt};
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        for input in [&b"\n"[..], b"\x0b", b"\x0c", b"\x1bD", b"\x1bE", b"\r\n"] {
            for (text, first) in [("B", no), ("P", pr), ("P;k=c", co)] {
                push(b"\x1bc", vt);
                push(osc(text).as_bytes(), vt);
                push(input, vt);
                cursor(1, 0, state);
                prompt_marks(&[first, co, no], state);
            }
        }
        push(b"\x1bc\x1b[2;1H", vt);
        push(osc("B").as_bytes(), vt);
        push(b"\x1bM", vt);
        cursor(0, 0, state);
        prompt_marks(&[no, no, no], state);
        semantic(Input, false, state);
        push(b"\x1bc", vt);
        push(osc("I").as_bytes(), vt);
        push(b"\n", vt);
        prompt_marks(&[no, no, no], state);
        semantic(Output, false, state);
        push(b"\n", vt);
        prompt_marks(&[no, no, no], state);
        // After C or D nothing is marked.
        for text in ["C", "D"] {
            push(b"\x1bc", vt);
            push(osc("B").as_bytes(), vt);
            push(osc(text).as_bytes(), vt);
            push(b"\n\n", vt);
            prompt_marks(&[no, no, no], state);
        }
        // On the last row, below the region, the line feed can't move the cursor, so it marks the
        // cursor's row.
        push(b"\x1bc\x1b[1;3r\x1b[5;1H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\n", vt);
        cursor(4, 0, state);
        prompt_marks(&[no, no, no, no, co], state);
        // At the bottom of the screen the scroll moves the marks up with their rows.
        push(b"\x1bc\x1b[4;1H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\n\n", vt);
        prompt_marks(&[no, no, pr, co, co], state);
        // A wrap.
        for (text, content, clear_eol, first, second) in [
            ("B", Input, false, no, co),
            ("I", Input, true, no, no),
            ("P", Prompt, false, pr, co),
            ("C", Output, false, no, no),
        ] {
            push(b"\x1bc\x1b[1;3H", vt);
            push(osc(text).as_bytes(), vt);
            push(b"xxxxxxxxxx", vt);
            cursor(1, 2, state);
            semantic(content, clear_eol, state);
            prompt_marks(&[first, second, no], state);
        }
        push(b"\x1bc\x1b[5;3H", vt);
        push(osc("I").as_bytes(), vt);
        push(b"xxxxxxxxxx", vt);
        semantic(Input, true, state);
        // The line feed of a fresh line, which A and N then mark as a prompt.
        for (text, content, clear_eol, second) in [
            ("L", Input, false, co),
            ("A", Prompt, false, pr),
            ("N;k=c", Prompt, false, co),
        ] {
            push(b"\x1bc\x1b[1;4H", vt);
            push(osc("B").as_bytes(), vt);
            push(osc(text).as_bytes(), vt);
            cursor(1, 0, state);
            semantic(content, clear_eol, state);
            prompt_marks(&[no, second, no], state);
        }
        push(b"\x1bc\x1b[1;4H", vt);
        push(osc("I").as_bytes(), vt);
        push(osc("L").as_bytes(), vt);
        semantic(Output, false, state);
        prompt_marks(&[no, no, no], state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_marks_edit() {
        // Edits move a prompt mark with its row's cells, as in libghostty-vt. ED 0 and ED 1 remove
        // the marks of the rows they erase, except the cursor's, and ED 2, DECALN and RIS remove
        // all; DECSED, EL, ECH, DECSTR and column edits keep them. Rows that scroll across the
        // whole width move their marks, and rows they empty have none. Between left and right
        // margins, a row that receives another's cells keeps either one's mark, a prompt rather
        // than a continuation, and a row the scroll empties keeps its own. DECSTR and DECRC keep
        // what the cursor writes; RIS makes it output (#690).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        use SemanticContent::{Input, Output, Prompt};
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        // After a reset, marks rows with OSC 133;P from the second column, then makes the cursor
        // write output without moving it.
        let marked = |rows: &[(i32, &str)]| {
            push(b"\x1bc", vt);
            for &(row, text) in rows {
                push(format!("\x1b[{};2H", row + 1).as_bytes(), vt);
                push(osc(text).as_bytes(), vt);
            }
            push(osc("C").as_bytes(), vt);
        };
        let all = [(0, "P"), (1, "P;k=c"), (2, "P"), (3, "P;k=c"), (4, "P")];
        let all_marks = [pr, co, pr, co, pr];
        for (input, expected) in [
            (&b"\x1b[3;2H\x1b[J"[..], [pr, co, pr, no, no]),
            (b"\x1b[3;2H\x1b[0J", [pr, co, pr, no, no]),
            (b"\x1b[3;2H\x1b[1J", [no, no, pr, co, pr]),
            (b"\x1b[2J", [no; 5]),
            (b"\x1b#8", [no; 5]),
            (b"\x1bc", [no; 5]),
            (b"\x1b[3;2H\x1b[?J", all_marks),
            (b"\x1b[3;2H\x1b[?1J", all_marks),
            (b"\x1b[?2J", all_marks),
            (b"\x1b[3J", all_marks),
            (b"\x1b[K\x1b[1K\x1b[2K\x1b[5X", all_marks),
            (b"\x1b[!p", all_marks),
            (b"\x1b[@\x1b[P\x1b['}\x1b['~", all_marks),
        ] {
            marked(&all);
            push(input, vt);
            prompt_marks(&expected, state);
        }
        let some: &[(i32, &str)] = &[(0, "P"), (2, "P;k=c")];
        let one: &[(i32, &str)] = &[(2, "P")];
        for (base, margins, input, expected) in [
            (some, false, &b"\x1b[1;1H\x1b[L"[..], [no, pr, no, co, no]),
            (some, false, b"\x1b[1;1H\x1b[M", [no, co, no, no, no]),
            (some, false, b"\x1b[S", [no, co, no, no, no]),
            (some, false, b"\x1b[T", [no, pr, no, co, no]),
            (
                some,
                false,
                b"\x1b[2;4r\x1b[2;1H\x1b[L",
                [pr, no, no, co, no],
            ),
            (
                some,
                false,
                b"\x1b[2;4r\x1b[2;1H\x1b[M",
                [pr, co, no, no, no],
            ),
            (some, true, b"\x1b[1;2H\x1b[L", [pr, pr, co, co, no]),
            (some, true, b"\x1b[1;2H\x1b[M", [pr, co, co, no, no]),
            (some, true, b"\x1b[S", [pr, co, co, no, no]),
            (some, true, b"\x1b[T", [pr, pr, co, co, no]),
            (some, true, b"\x1b[1;2H\x1b[2L", [pr, no, pr, no, co]),
            (one, true, b"\x1b[1;2H\x1b[2M", [pr, no, pr, no, no]),
            (some, true, b"\x1b[1;2H\x1b[5L", [pr, no, co, no, no]),
            (some, true, b"\x1b[1;2H\x1b[5M", [pr, no, co, no, no]),
            (
                some,
                true,
                b"\x1b[1;2H\x1b[@\x1b[P\x1b['}\x1b['~",
                [pr, no, co, no, no],
            ),
        ] {
            marked(base);
            if margins {
                push(b"\x1b[?69h\x1b[2;9s", vt);
            }
            push(input, vt);
            prompt_marks(&expected, state);
        }
        // A line feed at the bottom of a region scrolls it, then marks the cursor's row.
        marked(some);
        push(b"\x1b[2;4r\x1b[4;1H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\n", vt);
        prompt_marks(&[pr, co, pr, co, no], state);
        marked(some);
        push(b"\x1b[?69h\x1b[2;9s\x1b[5;2H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\n", vt);
        prompt_marks(&[pr, co, co, pr, co], state);
        // DECSTR and DECRC keep what the cursor writes; RIS makes it output.
        marked(some);
        push(osc("B").as_bytes(), vt);
        push(b"\x1b[!p", vt);
        semantic(Input, false, state);
        push(b"\x1b7", vt);
        push(osc("C").as_bytes(), vt);
        push(b"\x1b8", vt);
        semantic(Output, false, state);
        push(osc("I").as_bytes(), vt);
        push(b"\x1b8", vt);
        semantic(Input, true, state);
        push(b"\x1bc", vt);
        semantic(Output, false, state);
        push(b"\n", vt);
        prompt_marks(&[no, no, no], state);
        // Without a screen, every row counts as having text, so ED 2 is at a prompt only when the
        // last row is marked, and then moves every row into history.
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        push(b"\x1b[4;3H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\x1b[2J", vt);
        expect_nothing();
        cursor(3, 2, state);
        push(b"\x1b[5;3H", vt);
        push(osc("P").as_bytes(), vt);
        push(b"\x1b[2J", vt);
        expect(b"scrollrect 0..5,0..10 => +5,+0");
        cursor(0, 0, state);
        semantic(Prompt, false, state);
        prompt_marks(&[no; 5], state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_osc133_screens() {
        // Each screen has its own OSC 133 state and prompt marks, as in libghostty-vt. Modes 47 and
        // 1047 copy what the cursor writes to the screen they switch to, and 1049 copies it when it
        // enters the alternate screen; when 1049 leaves it, the primary screen gets back its own.
        // A mode that doesn't switch screens copies nothing. 1047 and 1049 erase the alternate
        // screen's marks with its text. RIS returns to the primary screen, where the cursor then
        // writes output (#690).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        resize(5, 10, vt);
        use SemanticContent::{Input, Output};
        let (no, pr) = (PromptMark::None, PromptMark::Prompt);
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        let send = |text: &str, mode: &[u8]| {
            push(osc(text).as_bytes(), vt);
            push(mode, vt);
        };
        send("B", b"\x1b[?47h");
        semantic(Input, false, state);
        send("C", b"\x1b[?47l");
        semantic(Output, false, state);
        send("I", b"\x1b[?1047h");
        semantic(Input, true, state);
        send("B", b"\x1b[?1047l");
        semantic(Input, false, state);
        send("I", b"\x1b[?1049h");
        semantic(Input, true, state);
        send("C", b"\x1b[?1049l");
        semantic(Input, true, state);
        send("B", b"\x1b[?47h");
        for mode in [&b"\x1b[?47h"[..], b"\x1b[?1047h", b"\x1b[?1049h"] {
            send("C", mode);
            semantic(Output, false, state);
        }
        send("I", b"\x1b[?1049l");
        semantic(Input, false, state);
        send("I", b"\x1b[?47l\x1b[?1047l");
        semantic(Input, true, state);
        // Prompt marks.
        push(b"\x1bc", vt);
        send("P", b"\x1b[?47h");
        prompt_marks(&[no, no], state);
        push(b"\x1b[2;1H", vt);
        send("P", b"\x1b[?47l");
        prompt_marks(&[pr, no], state);
        push(b"\x1b[?47h", vt);
        prompt_marks(&[no, pr], state);
        push(b"\x1b[?1047l\x1b[?47h", vt);
        prompt_marks(&[no, no], state);
        send("P", b"\x1b[?47l");
        prompt_marks(&[pr, no], state);
        push(b"\x1b[?1049h", vt);
        prompt_marks(&[no, no], state);
        // RIS on the alternate screen.
        send("B", b"\x1bc");
        semantic(Output, false, state);
        prompt_marks(&[no, no], state);
        push(b"\x1b[?47h", vt);
        semantic(Output, false, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_edit_rep_none() {
        // After RIS there is no preceding character, so REP repeats nothing, as in xterm and
        // libghostty-vt (#579). REP before any printed character looped forever, so that case is in
        // buffer_spec.lua, which runs it in a child process with a deadline.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                g: true,
                ..StateOpts::default()
            },
        );
        push(b"ab\x1b[2b", vt);
        expect(b"putglyph 61 1 0,0\nputglyph 62 1 0,1\nputglyph 62 1 0,2\nputglyph 62 1 0,3");
        push(b"\x1bc\x1b[3b", vt);
        expect_nothing();
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_13state_back_forward_index() {
        // DECBI and DECFI move the cursor a column. On the left or right margin inside the region,
        // they shift the region's columns instead, as DECIC and DECDC at the left margin do. Both
        // end a pending wrap without wrapping, as libghostty-vt's `backIndex` and `forwardIndex` do
        // (#686).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                s: true,
                ..StateOpts::default()
            },
        );
        // Without left and right margins, the first and last columns are the margins.
        push(b"\x1b[1;10H\x1b9", vt);
        expect_nothing();
        cursor(0, 10, state);
        push(b"\x1b6\x1b6", vt);
        expect_nothing();
        cursor(0, 8, state);
        push(b"\x1b[1;80H\x1b9", vt);
        expect(b"scrollrect 0..25,0..80 => +0,+1");
        cursor(0, 79, state);
        push(b"\x1b[1;1H\x1b6", vt);
        expect(b"scrollrect 0..25,0..80 => +0,-1");
        cursor(0, 0, state);
        // With rows 3-10 as the region, nothing happens on the margin columns outside it.
        push(b"\x1b[3;10r\x1b[5;80H\x1b9", vt);
        expect(b"scrollrect 2..10,0..80 => +0,+1");
        cursor(4, 79, state);
        push(b"\x1b[5;1H\x1b6", vt);
        expect(b"scrollrect 2..10,0..80 => +0,-1");
        cursor(4, 0, state);
        push(b"\x1b[1;80H\x1b9", vt);
        expect_nothing();
        cursor(0, 79, state);
        push(b"\x1b[20;1H\x1b6", vt);
        expect_nothing();
        cursor(19, 0, state);
        // With left and right margins at columns 10-40.
        push(b"\x1b[?69h\x1b[10;40s\x1b[5;40H\x1b9", vt);
        expect(b"scrollrect 2..10,9..40 => +0,+1");
        cursor(4, 39, state);
        push(b"\x1b[5;10H\x1b6", vt);
        expect(b"scrollrect 2..10,9..40 => +0,-1");
        cursor(4, 9, state);
        // Elsewhere the cursor moves, between the margins or outside them, and stops only at the
        // screen's edges.
        for (col, control, to) in [
            (20, b'9', 20),
            (20, b'6', 18),
            (5, b'6', 3),
            (1, b'6', 0),
            (41, b'9', 41),
            (80, b'9', 79),
        ] {
            push(
                format!("\x1b[5;{col}H\x1b{}", control as char).as_bytes(),
                vt,
            );
            expect_nothing();
            cursor(4, to, state);
        }
        push(b"\x1b[1;40H\x1b9", vt);
        expect_nothing();
        cursor(0, 39, state);
        push(b"\x1b[1;10H\x1b6", vt);
        expect_nothing();
        cursor(0, 9, state);
        // DECBI doesn't wrap back with reverse wraparound, unlike BS and xterm's DECBI.
        push(b"\x1b[?1045h\x1b[2;1H\x1b6", vt);
        expect_nothing();
        cursor(1, 0, state);
        push(b"\x1b[?69l\x1b[r\x1b[?45h\x1b[2;79Hxx\x1b6", vt);
        expect_nothing();
        cursor(1, 78, state);
        // It ends the pending wrap, so `Y` doesn't wrap.
        push(b"Y", vt);
        expect_nothing();
        cursor(1, 79, state);
        push(b"\x1b[?45l\x1b[?1045l", vt);
        // A pending wrap ends, also where nothing else happens, so `Z` doesn't wrap.
        for (setup, scrolls) in [(&b"\x1b[r"[..], true), (b"\x1b[r\x1b[5;10r", false)] {
            push(setup, vt);
            push(b"\x1b[2;79Hxx\x1b9Z", vt);
            if scrolls {
                expect(b"scrollrect 0..25,0..80 => +0,+1");
            } else {
                expect_nothing();
            }
            cursor(1, 79, state);
        }
        push(b"\x1b[r", vt);
        // DECFI ends the wrap of each row of the region into the next row, as DECDC does; DECBI
        // keeps them, as DECIC does (#680).
        push(format!("\x1b[1;1H{}", "A".repeat(85)).as_bytes(), vt);
        lineinfo(1, false, false, true, state);
        push(b"\x1b[1;1H\x1b6", vt);
        expect(b"scrollrect 0..25,0..80 => +0,-1");
        lineinfo(1, false, false, true, state);
        push(b"\x1b[1;80H\x1b9", vt);
        expect(b"scrollrect 0..25,0..80 => +0,+1");
        lineinfo(1, false, false, false, state);
        // A double-width row ends in its middle, so DECFI stops there, as CUF does (#562).
        push(b"\x1b[3;1H\x1b#6\x1b[3;39H", vt);
        clear_test_output();
        push(b"\x1b9", vt);
        cursor(2, 39, state);
        push(b"\x1b9", vt);
        expect_nothing();
        cursor(2, 39, state);
        // On a screen one column wide, the cursor is on both margins, so each shifts the column
        // without moving the cursor, and still ends the pending wrap, so `Y` doesn't wrap.
        for (control, dir) in [(b'6', '-'), (b'9', '+')] {
            resize(25, 1, vt);
            push(b"\x1b[r\x1b[Hx", vt);
            clear_test_output();
            push(&[0x1b, control], vt);
            expect(format!("scrollrect 0..25,0..1 => +0,{dir}1").as_bytes());
            push(b"Y", vt);
            expect_nothing();
            cursor(0, 0, state);
        }
        resize(25, 80, vt);
        // The moves reach the screen's cursor.
        let _screen = wantscreen(
            vt,
            ScreenOpts {
                c: true,
                ..ScreenOpts::default()
            },
        );
        push(b"\x1b[1;10H", vt);
        clear_test_output();
        push(b"\x1b9", vt);
        expect(b"movecursor 0,10");
        push(b"\x1b6", vt);
        expect(b"movecursor 0,9");
        vterm_free(vt);
    }

    #[test]
    fn spec_14state_encoding() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        vterm_set_utf8(vt, 0);
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"#", vt);
        expect(b"putglyph 23 1 0,0");
        reset(Some(state), None);
        push(b"\x1b(0", vt);
        push(b"a", vt);
        expect(b"putglyph 2592 1 0,0");
        reset(Some(state), None);
        push(b"\x1b)0", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,0");
        push(b"\x0e", vt);
        push(b"a", vt);
        expect(b"putglyph 2592 1 0,1");
        push(b"\x0f", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,2");
        push(b"\x1b*0", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,3");
        push(b"\x1bn", vt);
        push(b"a", vt);
        expect(b"putglyph 2592 1 0,4");
        push(b"\x0f", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,5");
        push(b"\x1b+0", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,6");
        push(b"\x1bo", vt);
        push(b"a", vt);
        expect(b"putglyph 2592 1 0,7");
        push(b"\x0f", vt);
        push(b"a", vt);
        expect(b"putglyph 61 1 0,8");
        push(b"a\x8eaa", vt);
        expect(b"putglyph 61 1 0,9\nputglyph 2592 1 0,10\nputglyph 61 1 0,11");
        push(b"a\x8faa", vt);
        expect(b"putglyph 61 1 0,12\nputglyph 2592 1 0,13\nputglyph 61 1 0,14");
        reset(Some(state), None);
        push(b"\x1b~", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 61 1 0,0");
        push(b"\x1b)0", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 2592 1 0,1");
        reset(Some(state), None);
        push(b"\x1b}", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 61 1 0,0");
        push(b"\x1b*0", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 2592 1 0,1");
        reset(Some(state), None);
        push(b"\x1b|", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 61 1 0,0");
        push(b"\x1b+0", vt);
        push(b"\xe1", vt);
        expect(b"putglyph 2592 1 0,1");
        // The United Kingdom set shows # as £, also through GR (#834).
        reset(Some(state), None);
        push(b"\x1b(A#a", vt);
        expect(b"putglyph a3 1 0,0\nputglyph 61 1 0,1");
        reset(Some(state), None);
        push(b"\x1b)A\x1b~\xa3", vt);
        expect(b"putglyph a3 1 0,0");
        vterm_set_utf8(vt, 1);
        reset(Some(state), None);
        push(b"\x1b(B", vt);
        push(b"AB\xc4\x88D", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1\nputglyph 108 1 0,2\nputglyph 44 1 0,3");
        reset(Some(state), None);
        push(b"AB\xc4", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1");
        push(b"\x88D", vt);
        expect(b"putglyph 108 1 0,2\nputglyph 44 1 0,3");
        // In UTF-8 mode, the set in effect maps each character it covers, also after a non-ASCII
        // one, and a single shift applies to one character, whatever its bytes (#831).
        reset(Some(state), None);
        push(b"\x1b(0\xc3\xa9q\xe6\x97\xa5q", vt);
        expect(b"putglyph e9 1 0,0\nputglyph 2500 1 0,1\nputglyph 65e5 2 0,2\nputglyph 2500 1 0,4");
        reset(Some(state), None);
        push(b"\x1b)0\x0e\xc3\xa9q\x0fq", vt);
        expect(b"putglyph e9 1 0,0\nputglyph 2500 1 0,1\nputglyph 71 1 0,2");
        reset(Some(state), None);
        push(b"\x1b*0\x1bN\xc3\xa9q\x1bNq", vt);
        expect(b"putglyph e9 1 0,0\nputglyph 71 1 0,1\nputglyph 2500 1 0,2");
        reset(Some(state), None);
        push(b"\x1b(0x\xe2\x82", vt);
        push(b"qq", vt);
        expect(
            b"putglyph 2502 1 0,0\nputglyph fffd 1 0,1\nputglyph 2500 1 0,2\nputglyph 2500 1 0,3",
        );
        // y and z are less than or equal to and greater than or equal to (#833).
        reset(Some(state), None);
        push(b"\x1b(0xyz\x1b(B", vt);
        expect(b"putglyph 2502 1 0,0\nputglyph 2264 1 0,1\nputglyph 2265 1 0,2");
        // The United Kingdom set shows # as £ and every other character as it is, also after a
        // non-ASCII one and by a single shift (#834).
        reset(Some(state), None);
        push(b"\x1b(A#a\xc3\xa9#\x1b(B#", vt);
        expect(
            b"putglyph a3 1 0,0\nputglyph 61 1 0,1\nputglyph e9 1 0,2\nputglyph a3 1 0,3\nputglyph 23 1 0,4",
        );
        reset(Some(state), None);
        push(b"\x1b*A\x1bN##", vt);
        expect(b"putglyph a3 1 0,0\nputglyph 23 1 0,1");
        vterm_free(vt);
    }

    #[test]
    fn spec_15state_mode() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: true,
                f: false,
                g: true,
                m: true,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"AC\x1b[DB", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 43 1 0,1\nputglyph 42 1 0,1");
        push(b"\x1b[4h", vt);
        push(b"\x1b[G", vt);
        push(b"AC\x1b[DB", vt);
        expect(b"moverect 0..1,0..79 -> 0..1,1..80\nerase 0..1,0..1\nputglyph 41 1 0,0\nmoverect 0..1,1..79 -> 0..1,2..80\nerase 0..1,1..2\nputglyph 43 1 0,1\nmoverect 0..1,1..79 -> 0..1,2..80\nerase 0..1,1..2\nputglyph 42 1 0,1");
        push(b"e", vt);
        expect(b"moverect 0..1,2..79 -> 0..1,3..80\nerase 0..1,2..3\nputglyph 65 1 0,2");
        push(b"\xcc\x81", vt);
        expect(b"putglyph 65,301 1 0,2");
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[5G\n", vt);
        cursor(1, 4, state);
        push(b"\x1b[20h", vt);
        push(b"\x1b[5G\n", vt);
        cursor(2, 0, state);
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        cursor(0, 0, state);
        push(b"\x1b[5;15r", vt);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[3;3H", vt);
        cursor(2, 2, state);
        push(b"\x1b[?6h", vt);
        push(b"\x1b[H", vt);
        cursor(4, 0, state);
        push(b"\x1b[3;3H", vt);
        cursor(6, 2, state);
        push(b"\x1b[?6h", vt);
        push(b"\x1b[?6$p", vt);
        expect_output(b"\x1b[?6;1$y");
        push(b"\x1b[?6l", vt);
        push(b"\x1b[?6$p", vt);
        expect_output(b"\x1b[?6;2$y");
        push(b"\x1b[?6h", vt);
        push(b"\x1b[?69h", vt);
        push(b"\x1b[20;60s", vt);
        push(b"\x1b[H", vt);
        cursor(4, 19, state);
        push(b"\x1b[?69l", vt);
        push(b"\x1b[H", vt);
        push(b"\x1b[10A", vt);
        cursor(4, 0, state);
        push(b"\x1b[20B", vt);
        cursor(14, 0, state);
        push(b"\x1b[?6l", vt);
        push(b"\x1b[r\x1b[?6h", vt);
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_15state_mode_irm_wide() {
        // IRM shifts the row by the character's width, as xterm and libghostty-vt do (#568).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: true,
                f: false,
                g: true,
                m: true,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"erase 0..25,0..80");
        push(b"\x1b[4h\x1b[3G\xef\xbc\x90", vt);
        expect(b"moverect 0..1,2..78 -> 0..1,4..80\nerase 0..1,2..4\nputglyph ff10 2 0,2");
        cursor(0, 4, state);
        // At the end of the row, the shift erases the remaining columns.
        push(b"\x1b[79G\xef\xbc\x90", vt);
        expect(b"erase 0..1,78..80\nputglyph ff10 2 0,78");
        vterm_free(vt);
    }

    #[test]
    fn spec_16state_resize() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"AB\x1b[79GCDE", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1\nputglyph 43 1 0,78\nputglyph 44 1 0,79\nputglyph 45 1 1,0");
        reset(Some(state), None);
        resize(27, 85, vt);
        push(b"AB\x1b[79GCDE", vt);
        expect(b"putglyph 41 1 0,0\nputglyph 42 1 0,1\nputglyph 43 1 0,78\nputglyph 44 1 0,79\nputglyph 45 1 0,80");
        cursor(0, 81, state);
        resize(28, 90, vt);
        cursor(0, 81, state);
        push(b"FGHI", vt);
        expect(b"putglyph 46 1 0,81\nputglyph 47 1 0,82\nputglyph 48 1 0,83\nputglyph 49 1 0,84");
        cursor(0, 85, state);
        resize(25, 80, vt);
        cursor(0, 79, state);
        reset(Some(state), None);
        push(b"\x1b[79GAB", vt);
        expect(b"putglyph 41 1 0,78\nputglyph 42 1 0,79");
        cursor(0, 79, state);
        resize(30, 100, vt);
        cursor(0, 80, state);
        push(b"C", vt);
        expect(b"putglyph 43 1 0,80");
        cursor(0, 81, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_16state_resize_deccolm() {
        // While mode 40 allows it, DECCOLM makes the terminal 132 columns wide or returns it to the
        // width that `vterm_set_size` gave it, as in xterm, and erases the screen, makes every line
        // single width, resets the margins and moves the cursor home (#644).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                g: true,
                ..StateOpts::default()
            },
        );
        let size = || {
            let (mut rows, mut cols) = (0, 0);
            TEST_VT.with_borrow(|vt| vterm_get_size(vt.as_ref().unwrap(), &mut rows, &mut cols));
            (rows, cols)
        };
        let modes = |reply_3: u8, reply_40: u8| {
            push(b"\x1b[?3$p", vt);
            expect_output(format!("\x1b[?3;{reply_3}$y").as_bytes());
            push(b"\x1b[?40$p", vt);
            expect_output(format!("\x1b[?40;{reply_40}$y").as_bytes());
        };
        push(b"\x1b[?3h\x1b[1;200H", vt);
        assert_eq!(size(), (25, 80));
        cursor(0, 79, state);
        modes(2, 2);

        push(b"\x1b#6\x1b[5;10r\x1b[3;4H\x1b[?40h\x1b[?3h", vt);
        assert_eq!(size(), (25, 132));
        cursor(0, 0, state);
        lineinfo(0, false, false, false, state);
        modes(1, 1);
        push(b"\x1b[1;200HX", vt);
        expect(b"putglyph 58 1 0,131");
        push(b"\x1b[10;1H\n", vt);
        cursor(10, 0, state);

        // The embedder's height applies at once, and its width after `CSI ? 3 l`.
        resize(30, 100, vt);
        assert_eq!(size(), (30, 132));
        push(b"\x1b[?3l", vt);
        assert_eq!(size(), (30, 100));
        cursor(0, 0, state);
        modes(2, 1);

        // DECSTR keeps both modes. RIS resets them and returns to the embedder's width.
        push(b"\x1b[?3h\x1b[!p", vt);
        assert_eq!(size(), (30, 132));
        modes(1, 1);
        push(b"\x1bc", vt);
        assert_eq!(size(), (30, 100));
        modes(2, 2);

        // Without mode 40, `CSI ? 3 l` doesn't leave 132-column mode either.
        push(b"\x1b[?40h\x1b[?3h\x1b[?40l\x1b[?3l", vt);
        assert_eq!(size(), (30, 132));
        modes(1, 2);
        vterm_free(vt);
    }

    #[test]
    fn spec_16state_resize_resets_margins() {
        // A change of size resets the scroll region and the left and right margins to the whole
        // screen, for both screens, and keeps origin mode, DECLRMM and the cursor, as
        // libghostty-vt's `resize` does (#751).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let mode = |num: u16, reply: u8| {
            push(format!("\x1b[?{num}$p").as_bytes(), vt);
            expect_output(format!("\x1b[?{num};{reply}$y").as_bytes());
        };
        // Margins at rows 5-10 and columns 5-40 in origin mode, where CUP is relative to them and
        // stays within them.
        const MARGINS: &[u8] = b"\x1b[?69h\x1b[5;10r\x1b[5;40s\x1b[?6h";
        push(MARGINS, vt);
        push(b"\x1b[H", vt);
        cursor(4, 4, state);

        // A resize to the same size keeps them.
        resize(25, 80, vt);
        push(b"\x1b[999;999H", vt);
        cursor(9, 39, state);

        // A change of height resets them.
        push(b"\x1b[3;3H", vt);
        resize(30, 80, vt);
        cursor(6, 6, state);
        mode(6, 1);
        mode(69, 1);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[999;999H", vt);
        cursor(29, 79, state);

        // So does a change of width.
        push(MARGINS, vt);
        resize(30, 100, vt);
        push(b"\x1b[999;999H", vt);
        cursor(29, 99, state);

        // And on the alternate screen, for both screens.
        push(b"\x1b[?1049h", vt);
        push(MARGINS, vt);
        resize(25, 100, vt);
        push(b"\x1b[999;999H", vt);
        cursor(24, 99, state);
        push(b"\x1b[?1049l\x1b[999;999H", vt);
        cursor(24, 99, state);

        // In 132-column mode, a change of the embedder's width leaves the terminal's size, and so
        // the margins; a change of height resets them.
        push(b"\x1b[?40h\x1b[?3h", vt);
        push(MARGINS, vt);
        resize(25, 90, vt);
        push(b"\x1b[999;999H", vt);
        cursor(9, 39, state);
        resize(26, 90, vt);
        push(b"\x1b[999;999H", vt);
        cursor(25, 131, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_16state_resize_inband_report() {
        // Setting mode 2048 reports the size at once, also when it is already set. The embedder
        // reports each resize with `vterm_state_report_size`, which sends nothing while the mode is
        // reset. DECSTR keeps the mode and RIS resets it (#646).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let mode = |reply: u8| {
            push(b"\x1b[?2048$p", vt);
            expect_output(format!("\x1b[?2048;{reply}$y").as_bytes());
        };
        mode(2);
        vterm_state_report_size(state);
        assert!(take_test_output().is_empty());
        push(b"\x1b[?2048h", vt);
        expect_output(b"\x1b[48;25;80;0;0t");
        mode(1);
        push(b"\x1b[?2048h", vt);
        expect_output(b"\x1b[48;25;80;0;0t");

        resize(30, 100, vt);
        assert!(take_test_output().is_empty());
        vterm_state_report_size(state);
        expect_output(b"\x1b[48;30;100;0;0t");

        push(b"\x1b[!p", vt);
        mode(1);
        push(b"\x1bc", vt);
        mode(2);
        push(b"\x1b[?2048h\x1b[?2048l", vt);
        expect_output(b"\x1b[48;30;100;0;0t");
        vterm_state_report_size(state);
        assert!(take_test_output().is_empty());
        vterm_free(vt);
    }

    #[test]
    fn spec_16state_visibility_report() {
        // `CSI ? 998 n` reports the visibility whether or not mode 2033 is set. Setting the mode
        // reports it at once, also when it is already set, and while the mode is set, a change
        // that the embedder makes is reported, once. DECSTR keeps the mode; RIS resets it and keeps
        // the visibility, which belongs to the views (#645).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let mode = |reply: u8| {
            push(b"\x1b[?2033$p", vt);
            expect_output(format!("\x1b[?2033;{reply}$y").as_bytes());
        };
        mode(2);
        push(b"\x1b[?998n", vt);
        expect_output(b"\x1b[?999;1n");
        push(b"\x1b[998n", vt);
        assert!(take_test_output().is_empty());
        vterm_state_set_visible(state, false);
        assert!(take_test_output().is_empty());
        push(b"\x1b[?998n", vt);
        expect_output(b"\x1b[?999;2n");
        mode(2);

        push(b"\x1b[?2033h", vt);
        expect_output(b"\x1b[?999;2n");
        mode(1);
        push(b"\x1b[?2033h", vt);
        expect_output(b"\x1b[?999;2n");
        vterm_state_set_visible(state, true);
        expect_output(b"\x1b[?999;1n");
        vterm_state_set_visible(state, true);
        assert!(take_test_output().is_empty());

        push(b"\x1b[!p", vt);
        mode(1);
        push(b"\x1b[?2033l", vt);
        assert!(take_test_output().is_empty());
        vterm_state_set_visible(state, false);
        assert!(take_test_output().is_empty());

        push(b"\x1b[?2033h\x1bc", vt);
        expect_output(b"\x1b[?999;2n");
        mode(2);
        push(b"\x1b[?998n", vt);
        expect_output(b"\x1b[?999;2n");
        vterm_free(vt);
    }

    /// Asserts the DECRQM replies for the mouse modes: those in `set` are set, the other tracking
    /// modes, formats and alternate scroll (1007, #549) are reset, and 1016 is not recognized
    /// (#551).
    fn expect_mouse_modes(vt: TestVt, set: &[i32]) {
        for mode in [9, 1000, 1002, 1003, 1005, 1006, 1015, 1007, 1016] {
            push(format!("\x1b[?{mode}$p").as_bytes(), vt);
            let reply = match mode {
                1016 => 0,
                _ if set.contains(&mode) => 1,
                _ => 2,
            };
            expect_output(format!("\x1b[?{mode};{reply}$y").as_bytes());
        }
    }

    /// The mouse modes: one selected tracking mode and one selected format, as in xterm (#548).
    /// The reports are tested in `mouse_encode.rs` and `buffer_spec.lua`.
    #[test]
    fn spec_17state_mouse() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: false,
                s: false,
            },
        );
        expect_mouse_modes(vt, &[]);

        // Setting a tracking mode selects it.
        for mode in [9, 1000, 1002, 1003] {
            push(format!("\x1b[?{mode}h").as_bytes(), vt);
            expect_mouse_modes(vt, &[mode]);
        }
        push(b"\x1b[?1002h\x1b[?1000h", vt);
        expect_mouse_modes(vt, &[1000]);

        // Resetting any tracking mode turns tracking off.
        push(b"\x1b[?1003h\x1b[?1000h\x1b[?1003l", vt);
        expect_mouse_modes(vt, &[]);
        push(b"\x1b[?9h\x1b[?1002l", vt);
        expect_mouse_modes(vt, &[]);

        // Setting a format selects it; resetting another one does nothing.
        push(b"\x1b[?1000h\x1b[?1006h\x1b[?1015h", vt);
        expect_mouse_modes(vt, &[1000, 1015]);
        push(b"\x1b[?1006l\x1b[?1005l", vt);
        expect_mouse_modes(vt, &[1000, 1015]);
        push(b"\x1b[?1015l", vt);
        expect_mouse_modes(vt, &[1000]);
        push(b"\x1b[?1005h", vt);
        expect_mouse_modes(vt, &[1000, 1005]);
        push(b"\x1b[?1006h\x1b[?1005l", vt);
        expect_mouse_modes(vt, &[1000, 1006]);

        // 1016 is not recognized, so setting it changes nothing. Alternate scroll (1007) is set
        // and reset by itself, without changing the tracking mode or format.
        push(b"\x1b[?1007h\x1b[?1016h", vt);
        expect_mouse_modes(vt, &[1000, 1006, 1007]);
        push(b"\x1b[?1007l", vt);
        expect_mouse_modes(vt, &[1000, 1006]);
        push(b"\x1b[?1007h\x1b[?1000l", vt);
        expect_mouse_modes(vt, &[1006, 1007]);
        push(b"\x1b[?1000h", vt);

        // A full reset turns tracking and alternate scroll off.
        reset(Some(state), None);
        push(b"\x1b[?1000$p", vt);
        expect_output(b"\x1b[?1000;2$y");
        push(b"\x1b[?1007$p", vt);
        expect_output(b"\x1b[?1007;2$y");

        // Modes in one sequence take effect in order.
        push(b"\x1b[?1002;1006h", vt);
        expect_mouse_modes(vt, &[1002, 1006]);
        vterm_free(vt);
    }
    #[test]
    fn spec_18state_termprops() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[?25h", vt);
        expect(b"settermprop 1 true");
        push(b"\x1b[?25$p", vt);
        expect_output(b"\x1b[?25;1$y");
        push(b"\x1b[?25l", vt);
        expect(b"settermprop 1 false");
        push(b"\x1b[?25$p", vt);
        expect_output(b"\x1b[?25;2$y");
        push(b"\x1b[?12h", vt);
        expect(b"settermprop 2 true");
        push(b"\x1b[?12$p", vt);
        expect_output(b"\x1b[?12;1$y");
        push(b"\x1b[?12l", vt);
        expect(b"settermprop 2 false");
        push(b"\x1b[?12$p", vt);
        expect_output(b"\x1b[?12;2$y");
        push(b"\x1b[3 q", vt);
        expect(b"settermprop 2 true\nsettermprop 7 2");
        push(b"\x1b]2;Here is my title\x07", vt);
        expect(b"settermprop 4 [\"Here is my title\"]");
        push(b"\x1b]2;Here is", vt);
        expect(b"settermprop 4 [\"Here is\"");
        push(b" another title\x07", vt);
        expect(b"settermprop 4 \" another title\"]");
        vterm_free(vt);
    }

    /// A palette change is reported as `VTERM_PROP_PALETTE`, only when a color changes, so that
    /// the terminal draws the cells again (#561).
    #[test]
    fn spec_18state_termprops_palette() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b]4;1;red\x07", vt);
        expect(b"settermprop 12 true");
        // A color set to the color it has, a query, and a reset of a color at its default
        // change nothing.
        push(b"\x1b]4;1;red;2;?\x07\x1b]104;3\x07", vt);
        expect_output(b"\x1b]4;2;rgb:b5b5/bdbd/6868\x07");
        push(b"\x1b]104\x07", vt);
        expect(b"settermprop 12 true");
        push(b"\x1b]104\x07", vt);
        expect_nothing();
        // DECSTR and RIS report it when they restore a color.
        push(b"\x1b]4;1;red\x07\x1b[!p", vt);
        expect(b"settermprop 12 true\nsettermprop 12 true\nsettermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[!p", vt);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b]4;1;red\x07\x1bc", vt);
        expect(b"settermprop 12 true\nsettermprop 12 true\nsettermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        vterm_free(vt);
    }

    #[test]
    fn spec_18state_default_palette() {
        // The default palette is Neovim's: libghostty-vt's colors 0 to 15, and xterm's color
        // cube and grays, as OSC 4 reports them in Neovim master (#774).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        for (index, rgb) in [
            (0, "1d1f21"),
            (1, "cc6666"),
            (2, "b5bd68"),
            (3, "f0c674"),
            (4, "81a2be"),
            (5, "b294bb"),
            (6, "8abeb7"),
            (7, "c5c8c6"),
            (8, "666666"),
            (9, "d54e53"),
            (10, "b9ca4a"),
            (11, "e7c547"),
            (12, "7aa6da"),
            (13, "c397d8"),
            (14, "70c0b1"),
            (15, "eaeaea"),
            (16, "000000"),
            (17, "00005f"),
            (21, "0000ff"),
            (52, "5f0000"),
            (100, "878700"),
            (196, "ff0000"),
            (231, "ffffff"),
            (232, "080808"),
            (233, "121212"),
            (244, "808080"),
            (254, "e4e4e4"),
            (255, "eeeeee"),
        ] {
            let (r, g, b) = (&rgb[0..2], &rgb[2..4], &rgb[4..6]);
            push(format!("\x1b]4;{index};?\x07").as_bytes(), vt);
            expect_output(format!("\x1b]4;{index};rgb:{r}{r}/{g}{g}/{b}{b}\x07").as_bytes());
        }
        vterm_free(vt);
    }

    /// OSC 10, 11 and 12 report, set and, with OSC 110, 111 and 112, restore the default
    /// foreground, background and cursor colors that the editor gives, as libghostty-vt does in
    /// Neovim master (#770).
    #[test]
    fn spec_18state_dynamic_colors() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        let set_defaults = |fg: [u8; 3], bg: [u8; 3], cursor: Option<[u8; 3]>| {
            TEST_VT.with_borrow_mut(|vt| {
                let state = vt.as_mut().unwrap().state_mut();
                crate::vterm::state::vterm_state_set_default_dynamic_colors(state, fg, bg, cursor);
            });
        };

        // Without colors from the editor, nothing is reported.
        push(b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07", vt);
        expect_nothing();

        // Without a cursor color, the cursor is reported in the foreground color. Each reply is
        // ended as its query was.
        set_defaults([0x10, 0x20, 0x30], [0x40, 0x50, 0x60], None);
        push(b"\x1b]10;?\x1b\\", vt);
        expect_output(b"\x1b]10;rgb:1010/2020/3030\x1b\\");
        push(b"\x1b]11;?\x1b\\", vt);
        expect_output(b"\x1b]11;rgb:4040/5050/6060\x1b\\");
        push(b"\x1b]12;?\x07", vt);
        expect_output(b"\x1b]12;rgb:1010/2020/3030\x07");
        set_defaults(
            [0x10, 0x20, 0x30],
            [0x40, 0x50, 0x60],
            Some([0xab, 0xcd, 0xef]),
        );
        push(b"\x1b]12;?\x07", vt);
        expect_output(b"\x1b]12;rgb:abab/cdcd/efef\x07");

        // Each value applies to the next color; the replies of a string go out together. OSC 13
        // to 19 have no effect, and the list ends after OSC 19 and at an invalid value.
        push(b"\x1b]10;?;?;?;?\x1b\\", vt);
        expect_output(
            b"\x1b]10;rgb:1010/2020/3030\x1b\\\x1b]11;rgb:4040/5050/6060\x1b\\\x1b]12;rgb:abab/cdcd/efef\x1b\\",
        );
        push(b"\x1b]11;;?\x07", vt);
        expect_output(b"\x1b]11;rgb:4040/5050/6060\x07");
        push(b"\x1b]10;bogus;?\x07\x1b]19;?;?\x07\x1b]13;?;red\x07", vt);
        expect_nothing();

        // The program's colors are reported until OSC 110, 111 or 112 restores the defaults,
        // which can change in the meantime. RIS and DECSTR keep them.
        push(b"\x1b]10;#112233;rgb:44/55/66;red\x07\x1bc\x1b[!p", vt);
        expect_nothing();
        set_defaults([1, 2, 3], [4, 5, 6], None);
        push(b"\x1b]10;?;?;?\x07", vt);
        expect_output(
            b"\x1b]10;rgb:1111/2222/3333\x07\x1b]11;rgb:4444/5555/6666\x07\x1b]12;rgb:ffff/0000/0000\x07",
        );
        push(b"\x1b]112\x07", vt);
        expect_nothing();
        push(b"\x1b]12;?\x07", vt);
        expect_output(b"\x1b]12;rgb:1111/2222/3333\x07");
        // Text after the number restores nothing.
        push(b"\x1b]110;x\x07\x1b]110;?\x07", vt);
        expect_nothing();
        push(b"\x1b]10;?\x07", vt);
        expect_output(b"\x1b]10;rgb:1111/2222/3333\x07");
        push(b"\x1b]110;\x07\x1b]111\x07", vt);
        expect_nothing();
        push(b"\x1b]10;?;?;?\x07", vt);
        expect_output(
            b"\x1b]10;rgb:0101/0202/0303\x07\x1b]11;rgb:0404/0505/0606\x07\x1b]12;rgb:0101/0202/0303\x07",
        );

        // A string can arrive in pieces, and one longer than `MAX_PALETTE_STRING_LEN` is
        // ignored.
        push(b"\x1b]11;#0a", vt);
        push(b"0b0c\x07", vt);
        expect_nothing();
        push(b"\x1b]11;?\x07", vt);
        expect_output(b"\x1b]11;rgb:0a0a/0b0b/0c0c\x07");
        let mut osc = b"\x1b]11;".to_vec();
        osc.resize(osc.len() + MAX_PALETTE_STRING_LEN - 1, b';');
        osc.extend_from_slice(b"?\x07");
        push(&osc, vt);
        expect_output(b"\x1b]11;rgb:0a0a/0b0b/0c0c\x07");
        osc.insert(5, b';');
        push(&osc, vt);
        expect_nothing();
        vterm_free(vt);
    }

    /// OSC 21, kitty's color protocol, sets, queries and restores the palette colors of OSC 4 and
    /// the colors of OSC 10, 11 and 12, as kitty's specification defines it (#808).
    #[test]
    fn spec_18state_kitty_colors() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        let set_defaults = |fg: [u8; 3], bg: [u8; 3], cursor: Option<[u8; 3]>| {
            TEST_VT.with_borrow_mut(|vt| {
                let state = vt.as_mut().unwrap().state_mut();
                crate::vterm::state::vterm_state_set_default_dynamic_colors(state, fg, bg, cursor);
            });
        };

        // Without colors from the editor, the foreground, background and cursor have no value.
        // The answers go out in one reply, ended as the string was.
        push(b"\x1b]21;foreground=?;background=?;cursor=?;1=?\x1b\\", vt);
        expect_output(b"\x1b]21;foreground=;background=;cursor=;1=rgb:cc/66/66\x1b\\");
        // A cursor without a color has no value, where OSC 12 reports the foreground color.
        set_defaults([0x10, 0x20, 0x30], [0x40, 0x50, 0x60], None);
        push(b"\x1b]21;foreground=?;background=?;cursor=?\x07", vt);
        expect_output(b"\x1b]21;foreground=rgb:10/20/30;background=rgb:40/50/60;cursor=\x07");
        push(b"\x1b]12;?\x07", vt);
        expect_output(b"\x1b]12;rgb:1010/2020/3030\x07");
        set_defaults(
            [0x10, 0x20, 0x30],
            [0x40, 0x50, 0x60],
            Some([0xab, 0xcd, 0xef]),
        );
        push(b"\x1b]21;cursor=?\x07", vt);
        expect_output(b"\x1b]21;cursor=rgb:ab/cd/ef\x07");

        // OSC 21 sets the colors that OSC 4, 10, 11 and 12 report, and reports those that they
        // set. A palette change, or a change of the foreground or background that draw the cells
        // in the default colors, is reported as `VTERM_PROP_PALETTE`, once for each string that
        // makes one (#809).
        push(
            b"\x1b]21;foreground=#112233;background=rgb:44/55/66;cursor=red;1=blue\x1b\\",
            vt,
        );
        expect(b"settermprop 12 true");
        push(b"\x1b]10;?;?;?\x07", vt);
        expect_output(
            b"\x1b]10;rgb:1111/2222/3333\x07\x1b]11;rgb:4444/5555/6666\x07\x1b]12;rgb:ffff/0000/0000\x07",
        );
        push(b"\x1b]4;1;?\x07", vt);
        expect_output(b"\x1b]4;1;rgb:0000/0000/ffff\x07");
        push(b"\x1b]10;#010203\x07\x1b]4;2;#040506\x07", vt);
        expect(b"settermprop 12 true\nsettermprop 12 true");
        push(b"\x1b]21;foreground=?;2=?\x07", vt);
        expect_output(b"\x1b]21;foreground=rgb:01/02/03;2=rgb:04/05/06\x07");

        // A key alone restores the default.
        push(b"\x1b]21;foreground;1;2\x07", vt);
        expect(b"settermprop 12 true");
        push(b"\x1b]21;foreground=?;1=?;2=?\x07", vt);
        expect_output(b"\x1b]21;foreground=rgb:10/20/30;1=rgb:cc/66/66;2=rgb:b5/bd/68\x07");

        // An empty value leaves the cursor without a fixed color, until it is set or restored,
        // and OSC 12 reports the foreground color then. RIS and DECSTR keep it. The specification
        // doesn't let other colors be unfixed, so it changes nothing for them, and nothing for the
        // cursor either.
        push(b"\x1b]21;foreground=;background=\x07", vt);
        expect_nothing();
        push(b"\x1b]21;cursor=?\x07", vt);
        expect_output(b"\x1b]21;cursor=rgb:ff/00/00\x07");
        push(b"\x1b]21;3=#0a0b0c\x07", vt);
        expect(b"settermprop 12 true");
        push(b"\x1b]21;cursor=;background=;3=\x07", vt);
        expect_nothing();
        push(b"\x1b]21;cursor=?;background=?;3=?\x07", vt);
        expect_output(b"\x1b]21;cursor=;background=rgb:44/55/66;3=rgb:0a/0b/0c\x07");
        push(b"\x1b]12;?\x07", vt);
        expect_output(b"\x1b]12;rgb:1010/2020/3030\x07");
        push(b"\x1b]21;3\x07", vt);
        expect(b"settermprop 12 true");
        set_defaults([0x10, 0x20, 0x30], [0x40, 0x50, 0x60], Some([1, 2, 3]));
        push(b"\x1bc\x1b[!p", vt);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1\nsettermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b]21;cursor=?\x07", vt);
        expect_output(b"\x1b]21;cursor=\x07");
        push(b"\x1b]112\x07\x1b]21;cursor=?\x07", vt);
        expect_output(b"\x1b]21;cursor=rgb:01/02/03\x07");
        push(
            b"\x1b]21;cursor=\x07\x1b]21;cursor\x07\x1b]21;cursor=?\x07",
            vt,
        );
        expect_output(b"\x1b]21;cursor=rgb:01/02/03\x07");

        // A color that the terminal doesn't have is reported without a value, and an unknown key
        // in Base64 without padding, in the order of the fields. Keys are reported as sent.
        push(
            b"\x1b]21;selection_background=?;nonsense=?;01=?;cursor_text=red;visual_bell\x1b\\",
            vt,
        );
        expect_output(b"\x1b]21;selection_background=;unknown=bm9uc2Vuc2U;01=rgb:cc/66/66\x1b\\");
        push(b"\x1b]21;256=red\x07", vt);
        expect_output(b"\x1b]21;unknown=MjU2\x07");
        // Without a query or an unknown key, there's no reply.
        push(
            b"\x1b]21\x07\x1b]21;\x07\x1b]21;foreground=bogus;cursor_text\x07",
            vt,
        );
        expect_nothing();

        // A string can arrive in pieces, and one longer than `MAX_PALETTE_STRING_LEN` is
        // ignored.
        push(b"\x1b]21;fore", vt);
        push(b"ground=?\x07", vt);
        expect_output(b"\x1b]21;foreground=rgb:10/20/30\x07");
        let mut osc = b"\x1b]21;".to_vec();
        osc.resize(osc.len() + MAX_PALETTE_STRING_LEN - b"1=?".len(), b';');
        osc.extend_from_slice(b"1=?\x07");
        push(&osc, vt);
        expect_output(b"\x1b]21;1=rgb:cc/66/66\x07");
        osc.insert(5, b';');
        push(&osc, vt);
        expect_nothing();
        vterm_free(vt);
    }

    #[test]
    fn state_default_cursor() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");

        // A new default applies at once while the cursor follows the default.
        vterm_state_set_default_cursor(state, VTERM_PROP_CURSORSHAPE_UNDERLINE, false);
        expect(b"settermprop 2 false\nsettermprop 7 2");

        // An explicit cursor stays when the default changes.
        push(b"\x1b[5 q", vt);
        expect(b"settermprop 2 true\nsettermprop 7 3");
        vterm_state_set_default_cursor(state, VTERM_PROP_CURSORSHAPE_BAR_LEFT, false);
        assert!(take_test_output().is_empty());

        // DECSCUSR 0, and DECSCUSR without a parameter, select the default.
        push(b"\x1b[0 q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 3");
        push(b"\x1b[2 q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 1");
        push(b"\x1b[ q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 3");

        // RIS and DECSTR select the default.
        vterm_state_set_default_cursor(state, VTERM_PROP_CURSORSHAPE_BLOCK, true);
        expect(b"settermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[4 q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 2");
        push(b"\x1bc", vt);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[4 q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 2");
        push(b"\x1b[!p", vt);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        vterm_free(vt);
    }

    #[test]
    fn spec_20state_wrapping() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: true,
                p: false,
                s: false,
            },
        );
        push(b"\x1b[75G", vt);
        push(b"AAAAA", vt);
        expect(b"putglyph 41 1 0,74\nputglyph 41 1 0,75\nputglyph 41 1 0,76\nputglyph 41 1 0,77\nputglyph 41 1 0,78");
        cursor(0, 79, state);
        push(b"A", vt);
        expect(b"putglyph 41 1 0,79");
        cursor(0, 79, state);
        push(b"B", vt);
        expect(b"putglyph 42 1 1,0");
        cursor(1, 1, state);
        push(b"\x1b[78G", vt);
        push(b"BBBCC", vt);
        expect(b"putglyph 42 1 1,77\nputglyph 42 1 1,78\nputglyph 42 1 1,79\nputglyph 43 1 2,0\nputglyph 43 1 2,1");
        cursor(2, 2, state);
        reset(Some(state), None);
        push(b"\x1b[?7l", vt);
        push(b"\x1b[75G", vt);
        push(b"DDDDDD", vt);
        expect(b"putglyph 44 1 0,74\nputglyph 44 1 0,75\nputglyph 44 1 0,76\nputglyph 44 1 0,77\nputglyph 44 1 0,78\nputglyph 44 1 0,79");
        cursor(0, 79, state);
        push(b"D", vt);
        expect(b"putglyph 44 1 0,79");
        cursor(0, 79, state);
        push(b"\x1b[?7h", vt);
        push(b"\x1b[25;78HABC", vt);
        expect(b"putglyph 41 1 24,77\nputglyph 42 1 24,78\nputglyph 43 1 24,79");
        cursor(24, 79, state);
        push(b"D", vt);
        expect(b"moverect 1..25,0..80 -> 0..24,0..80\nputglyph 44 1 24,0");
        push(b"\x1b[25;78HABC", vt);
        expect(b"putglyph 41 1 24,77\nputglyph 42 1 24,78\nputglyph 43 1 24,79");
        cursor(24, 79, state);
        push(b"\x1b[25;1HD", vt);
        expect(b"putglyph 44 1 24,0");
        vterm_free(vt);
    }

    #[test]
    fn spec_20state_wrapping_off() {
        // Without autowrap nothing wraps, as DECAWM defines and xterm and libghostty-vt do (#585).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                e: true,
                g: true,
                m: true,
                ..StateOpts::default()
            },
        );
        push(b"\x1b[?7l", vt);
        // A wide character that doesn't fit is not written, and the cursor stays.
        push(b"\x1b[80G\xef\xbc\x90", vt);
        expect_nothing();
        cursor(0, 79, state);
        // Insert mode doesn't shift the row for it.
        push(b"\x1b[4h\xef\xbc\x90\x1b[4l", vt);
        expect_nothing();
        cursor(0, 79, state);
        // A pending wrap set before autowrap was turned off is dropped.
        push(b"\x1b[?7h\x1b[2;80HA\x1b[?7lB", vt);
        expect(b"putglyph 41 1 1,79\nputglyph 42 1 1,79");
        cursor(1, 79, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_20state_wrapping_wide_edge() {
        // A wide character that ends at the right limit leaves the cursor on its second column,
        // as in xterm and libghostty-vt (#586).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                g: true,
                m: true,
                ..StateOpts::default()
            },
        );
        // With autowrap, the next character still wraps.
        push(b"\x1b[1;79H\xef\xbc\x90", vt);
        expect(b"putglyph ff10 2 0,78");
        cursor(0, 79, state);
        push(b"A", vt);
        expect(b"putglyph 41 1 1,0");
        cursor(1, 1, state);
        // BS and CUB go back from the second column.
        push(b"\x1b[3;79H\xef\xbc\x90\x08", vt);
        expect(b"putglyph ff10 2 2,78");
        cursor(2, 78, state);
        push(b"\x1b[4;79H\xef\xbc\x90\x1b[D", vt);
        expect(b"putglyph ff10 2 3,78");
        cursor(3, 78, state);
        // Without autowrap, the next character is written in the last column.
        push(b"\x1b[?7l\x1b[5;79H\xef\xbc\x90", vt);
        expect(b"putglyph ff10 2 4,78");
        cursor(4, 79, state);
        push(b"Z\x1b[?7h", vt);
        expect(b"putglyph 5a 1 4,79");
        cursor(4, 79, state);
        // At the right margin.
        push(b"\x1b[?69h\x1b[1;10s\x1b[6;9H\xef\xbc\x90", vt);
        expect(b"putglyph ff10 2 5,8");
        cursor(5, 9, state);
        push(b"\x1b[?69l", vt);
        // A combining mark that arrives afterwards still joins the character.
        push(b"\x1b[7;79H\xef\xbc\x90", vt);
        expect(b"putglyph ff10 2 6,78");
        push(b"\xcc\x81", vt);
        expect(b"putglyph ff10,301 2 6,78");
        cursor(6, 79, state);
        // A narrow character in the last column leaves the cursor there, as before.
        push(b"\x1b[8;80Ha", vt);
        expect(b"putglyph 61 1 7,79");
        cursor(7, 79, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_21state_tabstops() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,8");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,16");
        cursor(0, 17, state);
        push(b"\x1b[5G\x1bH", vt);
        push(b"\x1b[G\tX", vt);
        expect(b"putglyph 58 1 0,4");
        cursor(0, 5, state);
        push(b"\x1b[9G\x1b[g", vt);
        push(b"\x1b[G\tX\tX", vt);
        expect(b"putglyph 58 1 0,4\nputglyph 58 1 0,16");
        cursor(0, 17, state);
        push(b"\x1b[3g\x1b[50G\x1bH\x1b[G", vt);
        cursor(0, 0, state);
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,49");
        cursor(0, 50, state);
        reset(Some(state), None);
        resize(30, 100, vt);
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,8");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,16");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,24");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,32");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,40");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,48");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,56");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,64");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,72");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,80");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,88");
        push(b"\tX", vt);
        expect(b"putglyph 58 1 0,96");
        cursor(0, 97, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_22state_save() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        reset(Some(state), None);
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[2;2H", vt);
        cursor(1, 1, state);
        push(b"\x1b[1m", vt);
        pen("bold", 1, state);
        push(b"\x1b[?1048h", vt);
        push(b"\x1b[5;5H", vt);
        cursor(4, 4, state);
        push(b"\x1b[4 q", vt);
        expect(b"settermprop 2 false\nsettermprop 7 2");
        push(b"\x1b[22;4m", vt);
        pen("bold", 0, state);
        pen("underline", 1, state);
        // DECRC keeps the cursor's visibility, blink and shape, which DECSC doesn't save (#558).
        push(b"\x1b[?1048l", vt);
        expect_nothing();
        cursor(1, 1, state);
        pen("bold", 1, state);
        pen("underline", 0, state);
        push(b"\x1b[2;2H\x1b7", vt);
        cursor(1, 1, state);
        push(b"\x1b[5;5H", vt);
        cursor(4, 4, state);
        push(b"\x1b8", vt);
        expect_nothing();
        cursor(1, 1, state);
        push(b"\x1b[2;10H\x1b[?1048h\x1b[6;10H\x1b[?1048h", vt);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[?1048l", vt);
        expect_nothing();
        cursor(5, 9, state);
        push(b"\x1b[H", vt);
        cursor(0, 0, state);
        push(b"\x1b[?1048l", vt);
        expect_nothing();
        cursor(5, 9, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_22state_save_per_screen() {
        // Each screen has its own saved cursor, as in xterm and libghostty-vt (#557).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        // Nothing saved: DECRC goes home with the default pen.
        push(b"\x1b[?1047h\x1b[3;3H\x1b[1m\x1b8", vt);
        cursor(0, 0, state);
        pen("bold", 0, state);
        push(b"\x1b[?1047l", vt);
        // A DECSC on the alternate screen keeps the position that 1049 saved.
        push(b"\x1b[3;3H\x1b[?1049h\x1b[5;5H\x1b7\x1b[?1049l", vt);
        cursor(2, 2, state);
        push(b"\x1b[H\x1b8", vt);
        cursor(2, 2, state);
        // DECRC restores the active screen's DECSC.
        push(b"\x1b[3;3H\x1b7\x1b[?1047h\x1b[5;5H\x1b7\x1b[H\x1b8", vt);
        cursor(4, 4, state);
        push(b"\x1b[?1047l\x1b[H\x1b8", vt);
        cursor(2, 2, state);
        // 1049 saves on the alternate screen if that is active.
        push(b"\x1b[?1047h\x1b[4;4H\x1b[?1049h\x1b[H\x1b8", vt);
        cursor(3, 3, state);
        push(b"\x1b[?1049l", vt);
        cursor(2, 2, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_22state_save_contents() {
        // DECSC saves what VT510 lists: the position, SGR, the character sets and single shift,
        // the wrap flag, origin mode and DECSCA (#558).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                g: true,
                p: true,
                ..StateOpts::default()
            },
        );
        let _ = take_test_output();
        push(b"\x1b[5;10r\x1b[?6h\x1b7\x1b[?6l\x1b8\x1b[H", vt);
        cursor(4, 0, state);
        push(b"\x1b[?6l\x1b[r", vt);
        push(b"\x1b[H\x1b(0\x1b7\x1b(B\x1b8q\x1b(B", vt);
        expect(b"putglyph 2500 1 0,0");
        push(b"\x1b[H\x1b*0\x1bN\x1b7q\x1b8q", vt);
        expect(b"putglyph 2500 1 0,0\nputglyph 2500 1 0,0");
        push(b"\x1b[1;80HA\x1b7\x1b[H\x1b8B", vt);
        expect(b"putglyph 41 1 0,79\nputglyph 42 1 1,0");
        push(b"\x1b[H\x1b[1\"q\x1b7\x1b[0\"q\x1b8Z\x1b[0\"q", vt);
        expect(b"putglyph 5a 1 0,0 prot");
        // The cursor's visibility, blink and shape are not saved.
        push(b"\x1b[?25l\x1b[4 q\x1b7\x1b[?25h\x1b[2 q", vt);
        let _ = take_test_output();
        push(b"\x1b8", vt);
        expect_nothing();
        vterm_free(vt);
    }

    #[test]
    fn spec_22state_save_scosc() {
        // While DECLRMM is reset, CSI s is SCOSC; CSI u is SCORC. They share DECSC's saved cursor,
        // and DECSLRM obeys DECLRMM, as in xterm and libghostty-vt (#559).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"\x1b[3;5H\x1b[s", vt);
        cursor(2, 4, state);
        push(b"\x1b[H\x1b[u", vt);
        cursor(2, 4, state);
        push(b"\x1b[H\x1b8", vt);
        cursor(2, 4, state);
        push(b"\x1b[4;6H\x1b7\x1b[H\x1b[u", vt);
        cursor(3, 5, state);
        // CSI s and CSI u with parameters do nothing. For CSI u, this follows xterm; libghostty-vt
        // restores the cursor whatever the parameters.
        push(b"\x1b[3;5H\x1b[2;10s\x1b[1s", vt);
        cursor(2, 4, state);
        push(b"\x1b[1u\x1b[0u", vt);
        cursor(2, 4, state);
        // The saved wrap flag survives SCORC.
        push(b"\x1b[1;80HA\x1b[s\x1b[H\x1b[u", vt);
        cursor(0, 79, state);
        push(b"B", vt);
        cursor(1, 1, state);
        // DECSLRM needs DECLRMM; invalid margins are ignored without moving the cursor.
        push(b"\x1b[?69h\x1b[3;5H\x1b[10;2s", vt);
        cursor(2, 4, state);
        push(b"\x1bP$qs\x1b\\", vt);
        expect_output(b"\x1bP1$r1;80s\x1b\\");
        push(b"\x1b[3;5H\x1b[s", vt);
        cursor(0, 0, state);
        push(b"\x1b[5;10s\x1bP$qs\x1b\\", vt);
        expect_output(b"\x1bP1$r5;10s\x1b\\");
        // Resetting DECLRMM restores full-width margins.
        push(b"\x1b[?69l\x1b[?69h\x1bP$qs\x1b\\", vt);
        expect_output(b"\x1bP1$r1;80s\x1b\\");
        // DECRQSS reports the margins while DECLRMM is reset too, as xterm does (#769).
        push(b"\x1b[5;10s\x1b[?69l\x1bP$qs\x1b\\", vt);
        expect_output(b"\x1bP1$r1;80s\x1b\\");
        vterm_free(vt);
        clear_test_output();
        // SCORC with nothing saved goes home.
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"\x1b[3;5H\x1b[u", vt);
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_25state_input() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        vterm_keyboard_start_paste(vt);
        vterm_keyboard_end_paste(vt);
        push(b"\x1b[?2004h", vt);
        vterm_keyboard_start_paste(vt);
        expect_output(b"\x1b[200~");
        vterm_keyboard_end_paste(vt);
        expect_output(b"\x1b[201~");
        vterm_state_focus_in(state);
        vterm_state_focus_out(state);
        let _ = state;
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: true,
                s: false,
            },
        );
        push(b"\x1b[?1004h", vt);
        expect(b"settermprop 9 true");
        vterm_state_focus_in(state);
        expect_output(b"\x1b[I");
        vterm_state_focus_out(state);
        expect_output(b"\x1b[O");
        push(b"\x1b[?2026h", vt);
        expect(b"settermprop 11 true");
        push(b"\x1b[?2026l", vt);
        expect(b"settermprop 11 false");
        push(b"\x1b[?2026h", vt);
        expect(b"settermprop 11 true");
        push(b"\x1b[?2026$p", vt);
        expect_output(b"\x1b[?2026;1$y");
        push(b"\x1b[?2026l", vt);
        expect(b"settermprop 11 false");
        push(b"\x1b[?2026$p", vt);
        expect_output(b"\x1b[?2026;2$y");
        vterm_free(vt);
    }

    /// Formats the bytes of `push` replies as `expect_output()` compares them.
    fn output_line(bytes: &[u8]) -> String {
        let hex: Vec<String> = bytes.iter().map(|b| format!("{b:x}")).collect();
        format!("output {}\n", hex.join(","))
    }

    /// The keyboard state of libghostty-vt 1.1.0, as Neovim nightly
    /// v0.14.0-dev-26+gf6ee388dae reported it through `nvim_open_term()`: after each setup,
    /// DECRQM of modes 1, 66, 67, 1035, 1036 and 1039, the modifyOtherKeys state from
    /// XTQMODKEYS (`CSI ? 4 m`) and DECRQSS (`> 4 m`), and the Kitty keyboard flags (`CSI ? u`).
    /// Each case also checks the key encoder options that the same state selects. Without a
    /// modifyOtherKeys request, Nero reports 0, as xterm does; libghostty-vt reports 1 (#788).
    #[test]
    fn spec_25state_keyboard_modes() {
        const MODES: [u16; 6] = [1, 66, 67, 1035, 1036, 1039];
        /// (name, setup, DECRQM values of MODES, modifyOtherKeys, Kitty flags)
        type ModesCase = (&'static str, &'static [u8], [u8; 6], u8, u8);
        /// (name, setup, query pushed in parts, reply)
        type QueryCase = (
            &'static str,
            &'static [u8],
            &'static [&'static [u8]],
            &'static [u8],
        );

        #[rustfmt::skip]
        const CASES: &[ModesCase] = &[
                ("default", b"", [2, 2, 2, 1, 1, 2], 0, 0),
                ("DECKPAM", b"\x1b=", [2, 1, 2, 1, 1, 2], 0, 0),
                ("DECKPAM then DECKPNM", b"\x1b=\x1b>", [2, 2, 2, 1, 1, 2], 0, 0),
                ("66h", b"\x1b[?66h", [2, 1, 2, 1, 1, 2], 0, 0),
                ("66h 66l", b"\x1b[?66h\x1b[?66l", [2, 2, 2, 1, 1, 2], 0, 0),
                ("67h 1035l 1036l 1039h", b"\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h", [2, 2, 1, 2, 2, 1], 0, 0),
                ("mok >4;2m", b"\x1b[>4;2m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;1m", b"\x1b[>4;1m", [2, 2, 2, 1, 1, 2], 1, 0),
                ("mok >4;2m >4m", b"\x1b[>4;2m\x1b[>4m", [2, 2, 2, 1, 1, 2], 0, 0),
                ("mok >4;2m >m", b"\x1b[>4;2m\x1b[>m", [2, 2, 2, 1, 1, 2], 0, 0),
                ("mok >4;2m >4;2;3m", b"\x1b[>4;2m\x1b[>4;2;3m", [2, 2, 2, 1, 1, 2], 2, 0),
                // Differences from libghostty-vt (#749): it ignores a sequence with more
                // parameters than the function takes, where Nero acts on the ones it takes, and it
                // acts on `CSI > 4:2 m`, which Nero ignores for its colon.
                ("mok >4;1m >4;2;3m", b"\x1b[>4;1m\x1b[>4;2;3m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >5m", b"\x1b[>4;2m\x1b[>5m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >3m", b"\x1b[>4;2m\x1b[>3m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >4n", b"\x1b[>4;2m\x1b[>4n", [2, 2, 2, 1, 1, 2], 0, 0),
                // Differences from libghostty-vt (#787): it resets modifyOtherKeys for any value
                // but 2, where Nero sets state 3 and, as xterm 414, ignores a value above 3.
                ("mok >4;3m", b"\x1b[>4;3m", [2, 2, 2, 1, 1, 2], 3, 0),
                ("mok >4;2m >4;4m", b"\x1b[>4;2m\x1b[>4;4m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;3m >4;65535m", b"\x1b[>4;3m\x1b[>4;65535m", [2, 2, 2, 1, 1, 2], 3, 0),
                ("mok >4;3m >4;0m", b"\x1b[>4;3m\x1b[>4;0m", [2, 2, 2, 1, 1, 2], 0, 0),
                ("mok >4:2m", b"\x1b[>4:2m", [2, 2, 2, 1, 1, 2], 0, 0),
                // A colon elsewhere than one sub-parameter of the value, the mask, is ignored
                // (#775).
                ("mok >4;2m >4;1:2:3m", b"\x1b[>4;2m\x1b[>4;1:2:3m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >4;1;3:1m", b"\x1b[>4;2m\x1b[>4;1;3:1m", [2, 2, 2, 1, 1, 2], 2, 0),
                // Differences from libghostty-vt (#786): a request to set or disable another
                // resource leaves modifyOtherKeys unchanged, as in xterm, where libghostty-vt
                // turns it off.
                ("mok >4;2m >1m", b"\x1b[>4;2m\x1b[>1m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >0;2m", b"\x1b[>4;2m\x1b[>0;2m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >2;1m", b"\x1b[>4;2m\x1b[>2;1m", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >n", b"\x1b[>4;2m\x1b[>n", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >0n", b"\x1b[>4;2m\x1b[>0n", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >1n", b"\x1b[>4;2m\x1b[>1n", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;2m >2n", b"\x1b[>4;2m\x1b[>2n", [2, 2, 2, 1, 1, 2], 2, 0),
                ("mok >4;1m >1;2m", b"\x1b[>4;1m\x1b[>1;2m", [2, 2, 2, 1, 1, 2], 1, 0),
                ("kitty >1u", b"\x1b[>1u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u >2u <u", b"\x1b[>1u\x1b[>2u\x1b[<u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u =2;2u", b"\x1b[>1u\x1b[=2;2u", [2, 2, 2, 1, 1, 2], 0, 3),
                ("kitty >3u =2;3u", b"\x1b[>3u\x1b[=2;3u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty =5u", b"\x1b[=5u", [2, 2, 2, 1, 1, 2], 0, 5),
                ("kitty =5;1u", b"\x1b[=5;1u", [2, 2, 2, 1, 1, 2], 0, 5),
                ("kitty =5;4u", b"\x1b[=5;4u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty =5u =;2u", b"\x1b[=5u\x1b[=;2u", [2, 2, 2, 1, 1, 2], 0, 5),
                ("kitty >32u", b"\x1b[>32u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >31u", b"\x1b[>31u", [2, 2, 2, 1, 1, 2], 0, 31),
                ("kitty >1u >u", b"\x1b[>1u\x1b[>u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >1u >1;2u", b"\x1b[>1u\x1b[>1;2u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >2;1u", b"\x1b[>2;1u", [2, 2, 2, 1, 1, 2], 0, 2),
                ("kitty >1:2u", b"\x1b[>1:2u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty <u =1u >2u", b"\x1b[<u\x1b[=1u\x1b[>2u", [2, 2, 2, 1, 1, 2], 0, 2),
                ("kitty <u =1u >2u <u", b"\x1b[<u\x1b[=1u\x1b[>2u\x1b[<u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty push 1..9", b"\x1b[>1u\x1b[>2u\x1b[>3u\x1b[>4u\x1b[>5u\x1b[>6u\x1b[>7u\x1b[>8u\x1b[>9u", [2, 2, 2, 1, 1, 2], 0, 9),
                ("kitty push 1..9 <u <u", b"\x1b[>1u\x1b[>2u\x1b[>3u\x1b[>4u\x1b[>5u\x1b[>6u\x1b[>7u\x1b[>8u\x1b[>9u\x1b[<u\x1b[<u", [2, 2, 2, 1, 1, 2], 0, 7),
                ("kitty push 1..9 <8u", b"\x1b[>1u\x1b[>2u\x1b[>3u\x1b[>4u\x1b[>5u\x1b[>6u\x1b[>7u\x1b[>8u\x1b[>9u\x1b[<8u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >1u >2u <7u", b"\x1b[>1u\x1b[>2u\x1b[<7u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >1u >2u <2u", b"\x1b[>1u\x1b[>2u\x1b[<2u", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >1u <0u", b"\x1b[>1u\x1b[<0u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u <1;2u", b"\x1b[>1u\x1b[>2u\x1b[<1;2u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u >2u >3u <2;1u", b"\x1b[>1u\x1b[>2u\x1b[>3u\x1b[<2;1u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u ?1049h", b"\x1b[>1u\x1b[?1049h", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty >1u ?1049h >2u", b"\x1b[>1u\x1b[?1049h\x1b[>2u", [2, 2, 2, 1, 1, 2], 0, 2),
                ("kitty >1u ?1049h >2u ?1049l", b"\x1b[>1u\x1b[?1049h\x1b[>2u\x1b[?1049l", [2, 2, 2, 1, 1, 2], 0, 1),
                ("kitty >1u ?1049h >2u ?1049l ?1049h", b"\x1b[>1u\x1b[?1049h\x1b[>2u\x1b[?1049l\x1b[?1049h", [2, 2, 2, 1, 1, 2], 0, 2),
                ("kitty >1u ?1047h", b"\x1b[>1u\x1b[?1047h", [2, 2, 2, 1, 1, 2], 0, 0),
                ("kitty ?1u query", b"\x1b[>1u", [2, 2, 2, 1, 1, 2], 0, 1),
                ("RIS", b"\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h\x1b[>4;2m\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[>5u\x1bc", [2, 2, 2, 1, 1, 2], 0, 0),
                ("RIS then alt", b"\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h\x1b[>4;2m\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[>5u\x1bc\x1b[?1049h", [2, 2, 2, 1, 1, 2], 0, 0),
                ("DECSTR", b"\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h\x1b[>4;2m\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[>5u\x1b[!p", [2, 2, 1, 2, 2, 1], 0, 5),
                ("DECSTR then alt", b"\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h\x1b[>4;2m\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[>5u\x1b[!p\x1b[?1049h", [2, 2, 1, 2, 2, 1], 0, 3),
                ("no reset (alt)", b"\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[?1039h\x1b[>4;2m\x1b[?1049h\x1b[>3u\x1b[?1049l\x1b[>5u\x1b[?1049h", [1, 1, 1, 2, 2, 1], 2, 3),
        ];
        #[rustfmt::skip]
        const QUERIES: &[QueryCase] = &[
            ("kitty query with parameters", b"\x1b[>1u", &[b"\x1b[?1u"], b"\x1b[?1u"),
            ("kitty query with a colon", b"\x1b[>1u", &[b"\x1b[?1:2u"], b""),
            // Only XTMODKEYS takes a sub-parameter after the second parameter (#775).
            ("XTQMODKEYS with a sub-parameter", b"\x1b[>4;2m", &[b"\x1b[?4;1:2m"], b""),
            ("DA2 with a sub-parameter", b"", &[b"\x1b[>0;1:2c"], b""),
            ("kitty query after a colon", b"\x1b[>1u\x1b[?1:2u", &[b"\x1b[?u"], b"\x1b[?1u"),
            ("kitty push with a colon", b"\x1b[>1u\x1b[>2:3u", &[b"\x1b[?u"], b"\x1b[?1u"),
            ("kitty pop of an empty parameter", b"\x1b[>1u\x1b[<;u", &[b"\x1b[?u"], b"\x1b[?1u"),
            ("kitty set with a trailing separator", b"\x1b[=5u\x1b[=1;u", &[b"\x1b[?u"], b"\x1b[?1u"),
            ("kitty set with three parameters", b"\x1b[=5u\x1b[=1;2;7u", &[b"\x1b[?u"], b"\x1b[?5u"),
            ("kitty set without parameters", b"\x1b[=5u\x1b[=u", &[b"\x1b[?u"], b"\x1b[?0u"),
            ("kitty pop 65535", b"\x1b[>1u\x1b[<65535u", &[b"\x1b[?u"], b"\x1b[?0u"),
            ("kitty alt screen after RIS", b"\x1b[?1049h\x1b[>3u\x1bc\x1b[?1049h", &[b"\x1b[?u"], b"\x1b[?0u"),
            ("kitty primary screen after RIS", b"\x1b[>1u\x1b[?1049h\x1b[>3u\x1bc", &[b"\x1b[?u"], b"\x1b[?0u"),
            ("mok with a trailing separator", b"\x1b[>4;2;m", &[b"\x1b[?4m"], b"\x1b[>4;2m"),
            ("mok with an empty resource", b"\x1b[>4;2m\x1b[>;2m", &[b"\x1b[?4m"], b"\x1b[>4;2m"),
            ("mok after DECSTR", b"\x1b[>4;2m\x1b[!p", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            // The modifier mask, which libghostty-vt doesn't take: XTQMODKEYS and DECRQSS report
            // it as xterm 414 does, and each XTMODKEYS for modifyOtherKeys replaces it (#775).
            ("mok mask", b"\x1b[>4;2:1m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok mask DECRQSS", b"\x1b[>4;1:5m", &[b"\x1bP$q>4m\x1b\\"], b"\x1bP1$r>4;1:5m\x1b\\"),
            ("mok mask of state 0", b"\x1b[>4;0:4m", &[b"\x1b[?4m"], b"\x1b[>4;0:4m"),
            ("mok mask of state 3", b"\x1b[>4;3:8m", &[b"\x1b[?4m"], b"\x1b[>4;3:8m"),
            ("mok mask and a parameter", b"\x1b[>4;2:1;3m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok empty mask", b"\x1b[>4;2:1m\x1b[>4;2:m", &[b"\x1b[?4m"], b"\x1b[>4;2m"),
            // xterm caps a parameter at 65535.
            ("mok mask over 65535", b"\x1b[>4;2:70000m", &[b"\x1b[?4m"], b"\x1b[>4;2:65535m"),
            ("mok mask replaced", b"\x1b[>4;2:1m\x1b[>4;1m", &[b"\x1b[?4m"], b"\x1b[>4;1m"),
            ("mok mask after >4m", b"\x1b[>4;2:1m\x1b[>4m", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            ("mok mask after >m", b"\x1b[>4;2:1m\x1b[>m", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            ("mok mask after >4n", b"\x1b[>4;2:1m\x1b[>4n", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            ("mok mask after DECSTR", b"\x1b[>4;2:1m\x1b[!p", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            ("mok mask after RIS", b"\x1b[>4;2:1m\x1bc", &[b"\x1b[?4m"], b"\x1b[>4;0m"),
            ("mok mask with state 4", b"\x1b[>4;2:1m\x1b[>4;4:2m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok mask of another resource", b"\x1b[>4;2:1m\x1b[>1;2:4m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok mask on the resource", b"\x1b[>4;2:1m\x1b[>4:1;3m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            // Only XTMODKEYS takes the mask: with another leader, intermediate or final byte, the
            // sequence is ignored.
            ("mok mask with another leader", b"\x1b[>4;2:1m\x1b[?4;1:4m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok mask with an intermediate", b"\x1b[>4;2:1m\x1b[>4;1:4$m", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("mok mask with another final byte", b"\x1b[>4;2:1m\x1b[>4;1:4n", &[b"\x1b[?4m"], b"\x1b[>4;2:1m"),
            ("XTQMODKEYS with a trailing separator", b"\x1b[>4;2m", &[b"\x1b[?4;m"], b"\x1b[>4;2m"),
            ("XTQMODKEYS with a colon", b"\x1b[>4;2m", &[b"\x1b[?4:m"], b""),
            ("XTQMODKEYS with two parameters", b"\x1b[>4;2m", &[b"\x1b[?4;1m"], b"\x1b[>4;2m"),
            ("XTQMODKEYS of 1;4", b"\x1b[>4;2m", &[b"\x1b[?1;4m"], b""),
            ("DECRQM of 4;1", b"\x1b[4h", &[b"\x1b[4;1$p"], b"\x1b[4;1$y"),
            ("DECRQM of 4:1", b"\x1b[4h", &[b"\x1b[4:1$p"], b""),
            ("XTQMODKEYS of 04", b"\x1b[>4;2m", &[b"\x1b[?04m"], b"\x1b[>4;2m"),
            ("XTQMODKEYS without parameters", b"\x1b[>4;2m", &[b"\x1b[?m"], b""),
            ("XTQMODKEYS of 5", b"\x1b[>4;2m", &[b"\x1b[?5m"], b""),
            ("DECRQSS in two parts", b"\x1b[>4;2m", &[b"\x1bP$q>4", b"m\x1b\\"], b"\x1bP1$r>4;2m\x1b\\"),
            ("DECRQSS of >4", b"\x1b[>4;2m", &[b"\x1bP$q>4\x1b\\"], b"\x1bP0$r\x1b\\"),
            ("DECRQSS of >5m", b"\x1b[>4;2m", &[b"\x1bP$q>5m\x1b\\"], b"\x1bP0$r\x1b\\"),
            ("DECRQM 66 after DECKPAM and DECSTR", b"\x1b=\x1b[!p", &[b"\x1b[?66$p"], b"\x1b[?66;2$y"),
            ("DECRQM 1036 after RIS", b"\x1b[?1036l\x1bc", &[b"\x1b[?1036$p"], b"\x1b[?1036;1$y"),
        ];

        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let start = |setup: &[u8]| {
            clear_test_output();
            let vt = init();
            let _ = wantstate(vt, StateOpts::default());
            push(setup, vt);
            vt
        };
        let check = |name: &str, vt: TestVt, query: &[&[u8]], reply: &[u8]| {
            for part in query {
                push(part, vt);
            }
            let expected = if reply.is_empty() {
                String::new()
            } else {
                output_line(reply)
            };
            let actual = take_test_output();
            assert_eq!(
                String::from_utf8_lossy(&actual),
                expected,
                "{name}: {query:?}"
            );
        };

        for &(name, setup, modes, mok, kitty) in CASES {
            let vt = start(setup);
            check(name, vt, &[], b"");
            for (mode, value) in MODES.into_iter().zip(modes) {
                let query = format!("\x1b[?{mode}$p");
                let reply = format!("\x1b[?{mode};{value}$y");
                check(name, vt, &[query.as_bytes()], reply.as_bytes());
            }
            let reply = format!("\x1b[>4;{mok}m");
            check(name, vt, &[b"\x1b[?4m"], reply.as_bytes());
            let reply = format!("\x1bP1$r>4;{mok}m\x1b\\");
            check(name, vt, &[b"\x1bP$q>4m\x1b\\"], reply.as_bytes());
            let reply = format!("\x1b[?{kitty}u");
            check(name, vt, &[b"\x1b[?u"], reply.as_bytes());
            let opts = TEST_VT
                .with_borrow(|vt| vterm_state_key_encode_options(vt.as_ref().unwrap().state_ref()));
            let actual = [
                opts.cursor_key_application,
                opts.keypad_key_application,
                opts.backarrow_key_mode,
                opts.ignore_keypad_with_numlock,
                opts.alt_esc_prefix,
            ];
            assert_eq!(
                actual,
                [0, 1, 2, 3, 4].map(|i| modes[i] == 1),
                "{name}: options"
            );
            assert_eq!(
                opts.modify_other_keys,
                match mok {
                    0 => ModifyOtherKeys::Unset,
                    1 => ModifyOtherKeys::One,
                    2 => ModifyOtherKeys::Two,
                    _ => ModifyOtherKeys::Three,
                },
                "{name}: options"
            );
            assert_eq!(opts.kitty_flags, kitty, "{name}: options");
            vterm_free(vt);
        }

        for &(name, setup, query, reply) in QUERIES {
            let vt = start(setup);
            check(name, vt, &[], b"");
            check(name, vt, query, reply);
            vterm_free(vt);
        }
    }

    /// The modifyOtherKeys state that the key encoder gets, which keeps states 1 (#657) and 3
    /// (#787) apart from no request. Not a libghostty-vt test.
    #[test]
    fn modify_other_keys_request_state() {
        use ModifyOtherKeys::{One, Three, Two, Unset};
        #[rustfmt::skip]
        const CASES: &[(&[u8], ModifyOtherKeys)] = &[
            (b"", Unset),
            (b"\x1b[>4;1m", One),
            (b"\x1b[>4:1m", Unset),
            (b"\x1b[>4;1:4m", One),
            (b"\x1b[>4;2m", Two),
            (b"\x1b[>4;2m\x1b[>4;1m", One),
            (b"\x1b[>4;1m\x1b[>4;2m", Two),
            (b"\x1b[>4;1m\x1b[>4m", Unset),
            (b"\x1b[>4;1m\x1b[>m", Unset),
            (b"\x1b[>4;1m\x1b[>1m", One),
            (b"\x1b[>4;1m\x1b[>0;2m", One),
            (b"\x1b[>4;1m\x1b[>2;1m", One),
            (b"\x1b[>4;1m\x1b[>4;3m", Three),
            (b"\x1b[>4;3m\x1b[>4;2m", Two),
            (b"\x1b[>4;3m\x1b[>4m", Unset),
            (b"\x1b[>4;3m\x1b[>4n", Unset),
            (b"\x1b[>4;1m\x1b[>4;4m", One),
            (b"\x1b[>4;4m", Unset),
            (b"\x1b[>4;1m\x1b[>4;0m", Unset),
            (b"\x1b[>4;1m\x1b[>4n", Unset),
            (b"\x1b[>4;1m\x1b[>4;1n", Unset),
            (b"\x1b[>4;1m\x1b[>n", One),
            (b"\x1b[>4;1m\x1b[>2n", One),
            (b"\x1b[>4;1m\x1b[>5m", One),
            (b"\x1b[>4;1m\x1b[>4;2;3m", Two),
            (b"\x1b[>4;2m\x1b[>4;1;3m", One),
            (b"\x1b[>4;1m\x1b[?1049h", One),
            (b"\x1b[>4;1m\x1bc", Unset),
            (b"\x1b[>4;1m\x1b[!p", Unset),
        ];

        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for &(setup, expected) in CASES {
            clear_test_output();
            let vt = init();
            let _ = wantstate(vt, StateOpts::default());
            push(setup, vt);
            let opts = TEST_VT
                .with_borrow(|vt| vterm_state_key_encode_options(vt.as_ref().unwrap().state_ref()));
            assert_eq!(
                opts.modify_other_keys,
                expected,
                "{}",
                String::from_utf8_lossy(setup).escape_debug()
            );
            vterm_free(vt);
        }
    }

    /// XTMODKEYS with a modifier mask ends as other CSI sequences do (#775): like `CSI > 4 ; 2 m`,
    /// it leaves the cursor where it is in origin mode, as no CSI sequence moves the cursor beyond
    /// what it defines (#748), and logs no move. Not a libghostty-vt test.
    #[test]
    fn modify_other_keys_mask_ends_sequence() {
        // The cursor is on row 7, the third row of the region in origin mode.
        const SETUP: &[u8] = b"\x1b[5;10r\x1b[?6h\x1b[3;1H";

        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let run = |seq: &[u8]| {
            clear_test_output();
            let vt = init();
            let opts = StateOpts {
                m: true,
                ..StateOpts::default()
            };
            let _ = wantstate(vt, opts);
            push(SETUP, vt);
            let _ = take_test_output();
            push(seq, vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            let log = String::from_utf8_lossy(&take_test_output()).into_owned();
            vterm_free(vt);
            (log, pos.row, pos.col)
        };
        let plain = run(b"\x1b[>4;2m");
        assert_eq!(plain, (String::new(), 6, 0));
        assert_eq!(run(b""), plain);
        assert_eq!(run(b"\x1b[>4;2:1m"), plain);
    }

    /// A CSI function acts on the parameters it takes and ignores the rest, as DEC STD 070
    /// §3.5.1.3 ignores unimplemented parameters and xterm does (#749, #541): from the same start,
    /// each sequence with an extra parameter logs, replies and moves the cursor as it does without
    /// it, and differently from sending nothing. SM and RM take any number of modes (#777), SGR
    /// any number of attributes, and SCOSC and SCORC with parameters are ignored (#559).
    #[test]
    fn csi_extra_parameters() {
        // The cursor is on row 10, column 25, a tab stop.
        const AT: &[u8] = b"\x1b[10;25H";
        /// (setup, the sequence with an extra parameter, without it, what shows its effect after)
        type ExtraCase = (&'static [u8], &'static [u8], &'static [u8], &'static [u8]);
        #[rustfmt::skip]
        const CASES: &[ExtraCase] = &[
            (AT, b"\x1b[2;1@", b"\x1b[2@", b""),
            (AT, b"\x1b[3;1A", b"\x1b[3A", b""),
            (AT, b"\x1b[3;1B", b"\x1b[3B", b""),
            (AT, b"\x1b[3;1C", b"\x1b[3C", b""),
            (AT, b"\x1b[3;1D", b"\x1b[3D", b""),
            (AT, b"\x1b[3;1E", b"\x1b[3E", b""),
            (AT, b"\x1b[3;1F", b"\x1b[3F", b""),
            (AT, b"\x1b[3;1G", b"\x1b[3G", b""),
            (AT, b"\x1b[3;4;1H", b"\x1b[3;4H", b""),
            (AT, b"\x1b[2;1I", b"\x1b[2I", b""),
            (AT, b"\x1b[1;2J", b"\x1b[1J", b""),
            (AT, b"\x1b[22;1J", b"\x1b[22J", b""),
            (AT, b"\x1b[?1;2J", b"\x1b[?1J", b""),
            (AT, b"\x1b[1;2K", b"\x1b[1K", b""),
            (AT, b"\x1b[?1;2K", b"\x1b[?1K", b""),
            (AT, b"\x1b[2;1L", b"\x1b[2L", b""),
            (AT, b"\x1b[2;1M", b"\x1b[2M", b""),
            (AT, b"\x1b[2;1P", b"\x1b[2P", b""),
            (AT, b"\x1b[2;1S", b"\x1b[2S", b""),
            (AT, b"\x1b[2;1T", b"\x1b[2T", b""),
            (AT, b"\x1b[2;1X", b"\x1b[2X", b""),
            (AT, b"\x1b[2;1Z", b"\x1b[2Z", b""),
            (AT, b"\x1b[5;1`", b"\x1b[5`", b""),
            (AT, b"\x1b[5;1a", b"\x1b[5a", b""),
            (b"\x1b[10;25Hx", b"\x1b[3;1b", b"\x1b[3b", b""),
            (AT, b"\x1b[0;1c", b"\x1b[c", b""),
            (AT, b"\x1b[>0;1c", b"\x1b[>c", b""),
            (AT, b"\x1b[5;1d", b"\x1b[5d", b""),
            (AT, b"\x1b[5;1e", b"\x1b[5e", b""),
            (AT, b"\x1b[3;4;1f", b"\x1b[3;4f", b""),
            (AT, b"\x1b[0;3g", b"\x1b[0g", b"\x1b[10;17H\t"),
            (AT, b"\x1b[3;1g", b"\x1b[3g", b"\x1b[10;1H\t"),
            (AT, b"\x1b[2;1j", b"\x1b[2j", b""),
            (AT, b"\x1b[2;1k", b"\x1b[2k", b""),
            (b"\x1b[>4;2m", b"\x1b[?4;1m", b"\x1b[?4m", b""),
            (AT, b"\x1b[>4;2;1m", b"\x1b[>4;2m", b"\x1b[?4m"),
            (b"\x1b[>4;2m", b"\x1b[>4;1n", b"\x1b[>4n", b"\x1b[?4m"),
            (AT, b"\x1b[5;1n", b"\x1b[5n", b""),
            (AT, b"\x1b[6;1n", b"\x1b[6n", b""),
            (AT, b"\x1b[?6;1n", b"\x1b[?6n", b""),
            (b"\x1b[4h", b"\x1b[1!p", b"\x1b[!p", b"\x1b[4$p"),
            (AT, b"\x1b[4;1$p", b"\x1b[4$p", b""),
            (AT, b"\x1b[?7;1$p", b"\x1b[?7$p", b""),
            (AT, b"\x1b[>0;1q", b"\x1b[>0q", b""),
            (AT, b"\x1b[4;1 q", b"\x1b[4 q", b""),
            (AT, b"\x1b[1;0\"q", b"\x1b[1\"q", b"x\x1b[10;25H\x1b[?2K"),
            (AT, b"\x1b[2;10;1r", b"\x1b[2;10r", b"\x1b[10;1H\n"),
            (b"\x1b[?69h", b"\x1b[5;40;1s", b"\x1b[5;40s", b"\x1b[?6h\x1b[H"),
            (AT, b"\x1b[?1u", b"\x1b[?u", b""),
            (AT, b"\x1b[>1;2u", b"\x1b[>1u", b"\x1b[?u"),
            (b"\x1b[>1u\x1b[>2u\x1b[>3u", b"\x1b[<2;1u", b"\x1b[<2u", b"\x1b[?u"),
            (AT, b"\x1b[=5;1;9u", b"\x1b[=5;1u", b"\x1b[?u"),
            (AT, b"\x1b[2;1'}", b"\x1b[2'}", b""),
            (AT, b"\x1b[2;1'~", b"\x1b[2'~", b""),
        ];

        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let run = |setup: &[u8], seq: &[u8], after: &[u8]| {
            clear_test_output();
            let vt = init();
            let opts = StateOpts {
                b: true,
                e: true,
                g: true,
                m: true,
                p: true,
                s: true,
                ..StateOpts::default()
            };
            let _ = wantstate(vt, opts);
            push(setup, vt);
            let _ = take_test_output();
            push(seq, vt);
            push(after, vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            let log = String::from_utf8_lossy(&take_test_output()).into_owned();
            vterm_free(vt);
            (log, pos.row, pos.col)
        };
        for &(setup, extra, plain, after) in CASES {
            let name = String::from_utf8_lossy(extra);
            let name = name.escape_debug();
            let acted = run(setup, plain, after);
            assert_ne!(
                acted,
                run(setup, b"", after),
                "{name} without its extra parameter"
            );
            assert_eq!(run(setup, extra, after), acted, "{name}");
        }
    }

    // RIS resets win32-input-mode and DECSTR keeps it, as in libghostty-vt (#650).
    #[test]
    fn win32_input_mode_state() {
        const CASES: &[(&[u8], bool)] = &[
            (b"", false),
            (b"\x1b[?9001h", true),
            (b"\x1b[?9001h\x1b[?9001l", false),
            (b"\x1b[?9001h\x1b[!p", true),
            (b"\x1b[?9001h\x1bc", false),
            (b"\x1b[?9001h\x1b[?1049h", true),
            (b"\x1b[?9001h\x1b[>1u", true),
        ];

        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for &(setup, expected) in CASES {
            clear_test_output();
            let vt = init();
            let _ = wantstate(vt, StateOpts::default());
            push(setup, vt);
            let set = TEST_VT
                .with_borrow(|vt| vterm_state_win32_input_mode(vt.as_ref().unwrap().state_ref()));
            assert_eq!(
                set,
                expected,
                "{}",
                String::from_utf8_lossy(setup).escape_debug()
            );
            vterm_free(vt);
        }
    }
    #[test]
    fn spec_26state_query() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        reset(Some(state), None);
        push(b"\x1b[c", vt);
        expect_output(b"\x1b[?62;22;52c");
        reset(Some(state), None);
        push(b"\x1b[>q", vt);
        let name = crate::branding::DISPLAY_NAME;
        let version = crate::version::long_version().to_str().unwrap();
        let version = version
            .strip_prefix(name)
            .unwrap()
            .strip_prefix(" v")
            .unwrap();
        expect_output(format!("\x1bP>|{name}({version})\x1b\\").as_bytes());
        // ctlseqs defines XTVERSION only with the parameter 0 (#805).
        push(b"\x1b[>0q", vt);
        expect_output(format!("\x1bP>|{name}({version})\x1b\\").as_bytes());
        for seq in [b"\x1b[>1q".as_slice(), b"\x1b[>2q", b"\x1b[>65535q"] {
            push(seq, vt);
            expect_nothing();
        }
        reset(Some(state), None);
        push(b"\x1b[5n", vt);
        expect_output(b"\x1b[0n");
        push(b"\x1b[6n", vt);
        expect_output(b"\x1b[1;1R");
        push(b"\x1b[10;10H\x1b[6n", vt);
        expect_output(b"\x1b[10;10R");
        push(b"\x1b[?6n", vt);
        expect_output(b"\x1b[?10;10;1R");
        push(b"\x1b[3 q", vt);
        push(b"\x1bP$q q\x1b\\", vt);
        expect_output(b"\x1bP1$r3 q\x1b\\");
        // SGR replies are in xterm's format: they start with 0, and direct
        // colors have an empty color-space ID (#605).
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0m\x1b\\");
        push(b"\x1b[1;5;7m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;1;5;7m\x1b\\");
        // Rapid blink is reported as blink (#616).
        push(b"\x1b[0;6m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;5m\x1b\\");
        push(b"\x1b[0;31;42m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;31;42m\x1b\\");
        push(b"\x1b[0;93;104m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;93;104m\x1b\\");
        push(b"\x1b[0;38:5:56;48:5:78m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;38:5:56;48:5:78m\x1b\\");
        push(b"\x1b[0;38:2:24:68:112;48:2:13:57:101m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;38:2::24:68:112;48:2::13:57:101m\x1b\\");
        // A pen with more than 20 parameters (#613). SGR 11 and 73 are ignored (#773).
        push(
            b"\x1b[0;1;2;3;4:3;5;7;8;9;11;38;2;1;2;3;48;2;4;5;6;53;73m",
            vt,
        );
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;1;2;3;4:3;53;5;7;8;9;38:2::1:2:3;48:2::4:5:6m\x1b\\");
        // Overline follows the underline, and a double underline is `4:2`, as in libghostty-vt;
        // the alternate fonts and superscript and subscript are ignored (#773).
        for (sgr, reply) in [
            (
                b"\x1b[0;53;31;44m".as_slice(),
                b"\x1bP1$r0;53;31;44m\x1b\\".as_slice(),
            ),
            (b"\x1b[0;5;53;4m", b"\x1bP1$r0;4;53;5m\x1b\\"),
            (b"\x1b[0;21m", b"\x1bP1$r0;4:2m\x1b\\"),
            (b"\x1b[0;4:2;53m", b"\x1bP1$r0;4:2;53m\x1b\\"),
            (b"\x1b[0;1;11m", b"\x1bP1$r0;1m\x1b\\"),
            (b"\x1b[0;19;73m", b"\x1bP1$r0m\x1b\\"),
            (b"\x1b[0;74m", b"\x1bP1$r0m\x1b\\"),
            (b"\x1b[0m\x1b[?5m", b"\x1bP1$r0m\x1b\\"),
        ] {
            push(sgr, vt);
            push(b"\x1bP$qm\x1b\\", vt);
            expect_output(reply);
        }
        // Dotted and dashed underlines (#615).
        push(b"\x1b[0;4:4m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;4:4m\x1b\\");
        push(b"\x1b[0;4:5m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;4:5m\x1b\\");
        // The underline color, after the background color (#632).
        push(b"\x1b[0;58;5;100m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;58:5:100m\x1b\\");
        push(b"\x1b[0;58;5;3m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;58:5:3m\x1b\\");
        push(b"\x1b[0;4;31;58:2::1:2:3m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;4;31;58:2::1:2:3m\x1b\\");
        push(b"\x1b[59m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;4;31m\x1b\\");
        // A parameter with sub-parameters that no specification defines is ignored, with them
        // (#779): each case sets a starting pen, then the SGR.
        for (start, sgr, reply) in [
            ("1;4", "1:2", "0;1;4"),
            ("0", "1:2", "0"),
            ("0", "1:2;3", "0;3"),
            ("0", "3;1:2:5;9", "0;3;9"),
            ("0", "7:1;9", "0;9"),
            ("0", "21:1", "0"),
            ("1;4", "22:1", "0;1;4"),
            ("1;4", "24:1", "0;1;4"),
            ("1;4", "0:1", "0;1;4"),
            ("1;4", ":1", "0;1;4"),
            ("1;4", ":", "0;1;4"),
            // Underline styles: only `4:0` to `4:5`, and a style kitty doesn't define is a single
            // underline.
            ("0", "4:", "0"),
            ("1;4", "4:;3", "0;1;3;4"),
            ("0", "4::3", "0"),
            ("0", "4:3:1", "0"),
            ("0", "4:9", "0;4"),
            ("4", "4:0", "0"),
            // Colors: ISO 8613-6's forms, and `2:Pr:Pg:Pb` without the color-space ID.
            ("1;4", "38:5:1:2", "0;1;4"),
            ("0", "38:5", "0"),
            ("0", "38:5:", "0"),
            ("0", "38:2:1:2", "0"),
            ("0", "38:3:1:2:3", "0"),
            ("0", "38:2::1:2:3:4", "0;38:2::1:2:3"),
            ("0", "38:2::1:2:3:4:5:6", "0;38:2::1:2:3"),
            ("0", "38:2::1:2:3:4:5:6:7", "0"),
            ("0", "38:2:1:2:3", "0;38:2::1:2:3"),
            ("0", "48:5:9:1", "0"),
            ("0", "48:2::4:5:6:1", "0;48:2::4:5:6"),
            ("0", "58:5:9:1", "0"),
            ("0", "58:2::7:8:9:1", "0;58:2::7:8:9"),
        ] {
            push(format!("\x1b[0;{start}m\x1b[{sgr}m").as_bytes(), vt);
            push(b"\x1bP$qm\x1b\\", vt);
            expect_output(format!("\x1bP1$r{reply}m\x1b\\").as_bytes());
        }
        // The longest pen: 28 parameters, set with two SGR sequences because the parser ignores a
        // sequence with more than 24 parameters, counting each colon-separated part.
        push(b"\x1b[0;1;2;3;4:3;5;7;8;9;38;2;1;2;3m", vt);
        push(b"\x1b[48;2;4;5;6;58;2;7;8;9;53m", vt);
        push(b"\x1bP$qm\x1b\\", vt);
        expect_output(b"\x1bP1$r0;1;2;3;4:3;53;5;7;8;9;38:2::1:2:3;48:2::4:5:6;58:2::7:8:9m\x1b\\");
        // S8C1T is ignored, so replies stay 7-bit (#544).
        push(b"\x1b G", vt);
        push(b"\x1b[5n", vt);
        expect_output(b"\x1b[0n");
        push(b"\x1bP$q q\x1b\\", vt);
        expect_output(b"\x1bP1$r3 q\x1b\\");
        push(b"\x1b F", vt);
        push(b"\x1b[5n", vt);
        expect_output(b"\x1b[0n");
        vterm_free(vt);
    }

    #[test]
    fn spec_26state_query_device_attributes() {
        // DA1, DA2 and DA3 answer a request (no parameter or 0) as Neovim does, and not an
        // identification (any other parameter), as ECMA-48 8.3.24 defines it. DECID, as `ESC Z`
        // or the C1 control, answers as DA1 (#766).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        for (seq, reply) in [
            (b"\x1b[c".as_slice(), b"\x1b[?62;22;52c".as_slice()),
            (b"\x1b[0c", b"\x1b[?62;22;52c"),
            (b"\x1b[>c", b"\x1b[>1;10;0c"),
            (b"\x1b[>0c", b"\x1b[>1;10;0c"),
            (b"\x1b[=c", b"\x1bP!|00000000\x1b\\"),
            (b"\x1b[=0c", b"\x1bP!|00000000\x1b\\"),
            (b"\x1bZ", b"\x1b[?62;22;52c"),
        ] {
            push(seq, vt);
            expect_output(reply);
        }
        for seq in [b"\x1b[1c".as_slice(), b"\x1b[>1c", b"\x1b[=1c"] {
            push(seq, vt);
            expect_nothing();
        }
        vterm_set_utf8(vt, 0);
        push(b"\x9a", vt);
        expect_output(b"\x1b[?62;22;52c");
        vterm_set_utf8(vt, 1);
        // The tests clear `terminal_da_clipboard` to leave the clipboard (52) out of DA1.
        struct RestoreDaClipboard;
        impl Drop for RestoreDaClipboard {
            fn drop(&mut self) {
                crate::vterm::state::terminal_da_clipboard
                    .store(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let _restore = RestoreDaClipboard;
        crate::vterm::state::terminal_da_clipboard.store(0, std::sync::atomic::Ordering::Relaxed);
        for seq in [b"\x1b[c".as_slice(), b"\x1bZ"] {
            push(seq, vt);
            expect_output(b"\x1b[?62;22c");
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_26state_query_device_status() {
        // DEC's reports about hardware and features that Nero doesn't have, as DEC STD 070 and the
        // VT510 manual define them, answered only with the `?` leader (#767).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        for (seq, reply) in [
            (b"\x1b[?15n".as_slice(), b"\x1b[?13n".as_slice()),
            (b"\x1b[?25n", b"\x1b[?23n"),
            (b"\x1b[?26n", b"\x1b[?27;0n"),
            (b"\x1b[?55n", b"\x1b[?53n"),
            (b"\x1b[?56n", b"\x1b[?57;0n"),
            (b"\x1b[?62n", b"\x1b[0*{"),
            (b"\x1b[?63n", b"\x1bP0!~0000\x1b\\"),
            (b"\x1b[?63;123n", b"\x1bP123!~0000\x1b\\"),
            (b"\x1b[?75n", b"\x1b[?70n"),
            (b"\x1b[?85n", b"\x1b[?83n"),
        ] {
            push(seq, vt);
            expect_output(reply);
        }
        for seq in [
            b"\x1b[15n".as_slice(),
            b"\x1b[25n",
            b"\x1b[26n",
            b"\x1b[55n",
            b"\x1b[63n",
            b"\x1b[85n",
            b"\x1b[?53n",
        ] {
            push(seq, vt);
            expect_nothing();
        }
        vterm_free(vt);
    }

    /// Hex-encodes `bytes` in uppercase, as XTGETTCAP replies do.
    fn tcap_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02X}")).collect()
    }

    /// An XTGETTCAP request for `names`.
    fn tcap_request(names: &[&[u8]]) -> String {
        let hex: Vec<String> = names.iter().map(|name| tcap_hex(name)).collect();
        format!("\x1bP+q{}\x1b\\", hex.join(";"))
    }

    /// The reply for a capability that the terminal has, with its value unless it is a boolean.
    fn tcap_found(name: &[u8], value: Option<&[u8]>) -> String {
        let value = value.map_or(String::new(), |v| format!("={}", tcap_hex(v)));
        format!("\x1bP1+r{}{value}\x1b\\", tcap_hex(name))
    }

    /// The reply for a capability that the terminal lacks.
    fn tcap_missing(name: &[u8]) -> String {
        format!("\x1bP0+r{}\x1b\\", tcap_hex(name))
    }

    #[test]
    fn spec_26state_query_termcap() {
        // XTGETTCAP (`DCS + q`) answers each name, in order, in one write: `1+r` and the value for
        // a capability that the terminal has, `0+r` and the name for one it lacks, and `0+r` alone
        // for an empty name or one that isn't hex (#771).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        for (name, reply) in [
            (b"Tc".as_slice(), tcap_found(b"Tc", None)),
            (b"colors", tcap_found(b"colors", Some(b"256"))),
            // xterm's meanings: the number of colors, and 8 bits for each RGB channel.
            (b"Co", tcap_found(b"Co", Some(b"256"))),
            (b"RGB", tcap_found(b"RGB", Some(b"8"))),
            (b"kcuu1", tcap_found(b"kcuu1", Some(b"\x1bOA"))),
            (b"cr", tcap_found(b"cr", Some(b"\r"))),
            // A string with parameters stays terminfo text, for the program to expand.
            (
                b"setrgbf",
                tcap_found(b"setrgbf", Some(b"\\E[38:2:%p1%d:%p2%d:%p3%dm")),
            ),
            // Shift+F3 sends `CSI 13;2~`; libghostty-vt's entry gives `CSI 1;2R`, which is also
            // a cursor position report.
            (b"kf15", tcap_found(b"kf15", Some(b"\x1b[13;2~"))),
            (
                b"acsc",
                tcap_found(
                    b"acsc",
                    Some(b"``aaffggiijjkkllmmnnooppqqrrssttuuvvwwxxyyzz{{||}}~~"),
                ),
            ),
            // libghostty-vt's entry has these, but the terminal lacks them: keypad Enter sends
            // `\r` (mode 1035), Alt sends an ESC prefix rather than the 8th bit, mouse reports put
            // the column first, the DA2 and XTVERSION replies don't match the patterns, and the
            // size follows the window.
            (b"kent", tcap_missing(b"kent")),
            (b"km", tcap_missing(b"km")),
            (b"xm", tcap_missing(b"xm")),
            (b"rv", tcap_missing(b"rv")),
            (b"xr", tcap_missing(b"xr")),
            (b"cols", tcap_missing(b"cols")),
            (b"lines", tcap_missing(b"lines")),
            // No terminfo entry describes the terminal.
            (b"TN", tcap_missing(b"TN")),
            (b"xyzzy", tcap_missing(b"xyzzy")),
        ] {
            push(tcap_request(&[name]).as_bytes(), vt);
            expect_output(reply.as_bytes());
        }
        // Several names get their replies in order, in one write.
        push(tcap_request(&[b"Tc", b"xyzzy", b"colors"]).as_bytes(), vt);
        let replies = tcap_found(b"Tc", None) + &tcap_missing(b"xyzzy");
        expect_output((replies + &tcap_found(b"colors", Some(b"256"))).as_bytes());
        // Lowercase hex works, and the reply is uppercase.
        push(b"\x1bP+q6b63757531\x1b\\", vt);
        expect_output(tcap_found(b"kcuu1", Some(b"\x1bOA")).as_bytes());
        // An empty name, an odd number of digits or a character that isn't hex gets `0+r` alone,
        // as in xterm; an empty request is one empty name.
        push(b"\x1bP+q5463;;544E;546;zz;\x1b\\", vt);
        let bad = "\x1bP0+r\x1b\\";
        let replies = tcap_found(b"Tc", None) + bad + &tcap_missing(b"TN") + bad + bad + bad;
        expect_output(replies.as_bytes());
        push(b"\x1bP+q\x1b\\", vt);
        expect_output(bad.as_bytes());
        // A request can arrive in pieces.
        push(b"\x1bP+q54", vt);
        expect_nothing();
        push(b"63;5", vt);
        expect_nothing();
        push(b"44E\x1b\\", vt);
        expect_output((tcap_found(b"Tc", None) + &tcap_missing(b"TN")).as_bytes());
        // A request that CAN cuts off leaves nothing for the next one.
        push(b"\x1bP+q54", vt);
        push(b"\x18\x1bP+q54", vt);
        push(b"63\x1b\\", vt);
        expect_output(tcap_found(b"Tc", None).as_bytes());
        // A request longer than `MAX_REQUEST_LEN` gets no reply, as in libghostty-vt, whole or in
        // pieces.
        let max = crate::vterm::xtgettcap::MAX_REQUEST_LEN;
        for len in [max, max + 1] {
            let name = vec![b'Z'; len];
            push(&[b"\x1bP+q".as_slice(), &name, b"\x1b\\"].concat(), vt);
            let pieces = [&name[..len / 2], &name[len / 2..]];
            push(&[b"\x1bP+q".as_slice(), pieces[0]].concat(), vt);
            push(&[pieces[1], b"\x1b\\"].concat(), vt);
            if len == max {
                expect(format!("output {0}\noutput {0}", "1b,50,30,2b,72,1b,5c").as_bytes());
            } else {
                expect_nothing();
            }
        }
        vterm_free(vt);

        // The request still triggers TermRequest, after the reply.
        clear_test_output();
        let vt = init();
        let _state = wantstate(
            vt,
            StateOpts {
                f: true,
                ..StateOpts::default()
            },
        );
        push(b"\x1bP+q5463\x1b\\", vt);
        let reply = output_line(tcap_found(b"Tc", None).as_bytes());
        assert_eq!(
            String::from_utf8_lossy(&take_test_output()),
            reply + "dcs [+q5463]\n"
        );
        vterm_free(vt);
    }

    /// A parameter of a terminfo string, for `tparm()`.
    #[derive(Clone, Copy)]
    enum TParam<'a> {
        Num(i32),
        Str(&'a [u8]),
    }

    /// Expands the terminfo string `src` with `params`, as curses' `tparm()` and `tputs()` do, for
    /// the escapes and `%` operations that XTGETTCAP's values use. Delays (`$<…>`) are dropped.
    fn tparm(src: &[u8], params: &[TParam]) -> Vec<u8> {
        fn num(p: TParam) -> i32 {
            match p {
                TParam::Num(n) => n,
                TParam::Str(_) => panic!("expected a number"),
            }
        }
        // The position after the `%e` or `%;` that ends the branch starting at `i`, skipping
        // nested conditionals; `%e` ends it only for `stop_at_else`.
        fn skip_branch(src: &[u8], mut i: usize, stop_at_else: bool) -> usize {
            let mut depth = 0;
            while i + 1 < src.len() {
                if src[i] != b'%' {
                    i += 1;
                    continue;
                }
                let op = src[i + 1];
                i += 2;
                match op {
                    b'?' => depth += 1,
                    b';' if depth == 0 => return i,
                    b';' => depth -= 1,
                    b'e' if depth == 0 && stop_at_else => return i,
                    _ => {}
                }
            }
            src.len()
        }

        let mut p = params.to_vec();
        p.resize(9, TParam::Num(0));
        let mut stack: Vec<TParam> = Vec::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < src.len() {
            let c = src[i];
            i += 1;
            match c {
                b'\\' => {
                    let e = src[i];
                    i += 1;
                    match e {
                        b'E' | b'e' => out.push(0x1b),
                        b'n' | b'l' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b's' => out.push(b' '),
                        b'0'..=b'7' => {
                            let digits = std::str::from_utf8(&src[i - 1..i + 2]).unwrap();
                            out.push(u8::from_str_radix(digits, 8).unwrap());
                            i += 2;
                        }
                        _ => out.push(e),
                    }
                }
                b'^' => {
                    out.push(src[i] & 0x1f);
                    i += 1;
                }
                b'$' if src.get(i) == Some(&b'<') => {
                    i += src[i..].iter().position(|&b| b == b'>').unwrap() + 1;
                }
                b'%' => {
                    let op = src[i];
                    i += 1;
                    match op {
                        b'%' => out.push(b'%'),
                        b'i' => {
                            p[0] = TParam::Num(num(p[0]) + 1);
                            p[1] = TParam::Num(num(p[1]) + 1);
                        }
                        b'p' => {
                            stack.push(p[usize::from(src[i] - b'1')]);
                            i += 1;
                        }
                        b'{' => {
                            let end = i + src[i..].iter().position(|&b| b == b'}').unwrap();
                            let n = std::str::from_utf8(&src[i..end]).unwrap().parse().unwrap();
                            stack.push(TParam::Num(n));
                            i = end + 1;
                        }
                        b'c' => out.push(num(stack.pop().unwrap()) as u8),
                        b's' => match stack.pop().unwrap() {
                            TParam::Str(s) => out.extend_from_slice(s),
                            TParam::Num(_) => panic!("expected a string"),
                        },
                        b'd' => {
                            out.extend_from_slice(num(stack.pop().unwrap()).to_string().as_bytes())
                        }
                        b'0'..=b'9' => {
                            // `%2.2X`: a width and precision, then the conversion.
                            let end = i + src[i..]
                                .iter()
                                .position(|b| b.is_ascii_alphabetic())
                                .unwrap();
                            let spec = std::str::from_utf8(&src[i - 1..end]).unwrap();
                            let digits: usize = spec.rsplit('.').next().unwrap().parse().unwrap();
                            let n = num(stack.pop().unwrap());
                            let text = match src[end] {
                                b'X' => format!("{n:0digits$X}"),
                                b'x' => format!("{n:0digits$x}"),
                                b'd' => format!("{n:0digits$}"),
                                conv => panic!("unsupported conversion {}", conv as char),
                            };
                            out.extend_from_slice(text.as_bytes());
                            i = end + 1;
                        }
                        b'+' | b'-' | b'*' | b'/' | b'm' | b'&' | b'|' | b'^' | b'=' | b'<'
                        | b'>' => {
                            let b = num(stack.pop().unwrap());
                            let a = num(stack.pop().unwrap());
                            stack.push(TParam::Num(match op {
                                b'+' => a + b,
                                b'-' => a - b,
                                b'*' => a * b,
                                b'/' => a / b,
                                b'm' => a % b,
                                b'&' => a & b,
                                b'|' => a | b,
                                b'^' => a ^ b,
                                b'=' => i32::from(a == b),
                                b'<' => i32::from(a < b),
                                _ => i32::from(a > b),
                            }));
                        }
                        b'?' | b';' => {}
                        b't' => {
                            if num(stack.pop().unwrap()) == 0 {
                                i = skip_branch(src, i, true);
                            }
                        }
                        b'e' => i = skip_branch(src, i, false),
                        _ => panic!("unsupported %{}", op as char),
                    }
                }
                _ => out.push(c),
            }
        }
        out
    }

    #[test]
    fn tparm_expands_terminfo_strings() {
        let num = TParam::Num;
        for (src, params, expanded) in [
            (
                b"\\E[%i%p1%d;%p2%dH".as_slice(),
                vec![num(2), num(3)],
                b"\x1b[3;4H".as_slice(),
            ),
            (b"%p1%c\\E[%p2%{1}%-%db", vec![num(65), num(3)], b"A\x1b[2b"),
            (b"\\E[?5h$<100/>\\E[?5l", vec![], b"\x1b[?5h\x1b[?5l"),
            (
                b"\\E]52;%p1%s;%p2%s\\007",
                vec![TParam::Str(b"c"), TParam::Str(b"aGk=")],
                b"\x1b]52;c;aGk=\x07",
            ),
            (b"%p1%{255}%*%{1000}%/%2.2X\\:^J", vec![num(500)], b"7F:\n"),
        ] {
            assert_eq!(
                tparm(src, &params),
                expanded,
                "{}",
                String::from_utf8_lossy(src)
            );
        }
        let setaf = b"\\E[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m";
        for (color, expanded) in [
            (1, b"\x1b[31m".as_slice()),
            (12, b"\x1b[94m"),
            (200, b"\x1b[38;5;200m"),
        ] {
            assert_eq!(tparm(setaf, &[num(color)]), expanded);
        }
    }

    /// The parameters that `spec_26state_termcap_claims` expands the capability `name` with: each
    /// run is one list.
    fn tcap_test_params(name: &[u8]) -> Vec<Vec<TParam<'static>>> {
        use TParam::{Num, Str};
        match name {
            b"rep" => vec![vec![Num(i32::from(b'A')), Num(3)]],
            b"Ms" => vec![vec![Str(b"c"), Str(b"aGk=")]],
            b"initc" => vec![vec![Num(1), Num(1000), Num(500), Num(0)]],
            b"setal" | b"Setulc" => vec![vec![Num(0x123456)]],
            b"sgr" => vec![vec![Num(1); 9], vec![Num(0); 9]],
            b"setaf" | b"setab" => vec![vec![Num(2)], vec![Num(12)], vec![Num(200)]],
            b"Sync" | b"XM" => vec![vec![Num(1)], vec![Num(0)]],
            _ => vec![(2..=10).map(Num).collect()],
        }
    }

    /// A capability's string as a program sends it: terminfo text, which has parameters (`%`) or
    /// delays (`$<`), expanded with `params`, or the bytes themselves.
    fn tcap_expand(value: &[u8], params: &[TParam]) -> Vec<u8> {
        if value.contains(&b'%') || value.windows(2).any(|w| w == b"$<") {
            tparm(value, params)
        } else {
            value.to_vec()
        }
    }

    /// Each capability `name` in `names`, from the XTGETTCAP table and expanded with the first of
    /// `tcap_test_params()`, concatenated.
    fn tcap_sequence(names: &[&[u8]]) -> Vec<u8> {
        names
            .iter()
            .flat_map(|&name| {
                let Some(crate::vterm::xtgettcap::Value::Str(value)) =
                    crate::vterm::xtgettcap::lookup(name)
                else {
                    panic!(
                        "{} is not a string capability",
                        String::from_utf8_lossy(name)
                    );
                };
                tcap_expand(value, &tcap_test_params(name)[0])
            })
            .collect()
    }

    #[test]
    fn spec_26state_termcap_claims() {
        // Each string capability that XTGETTCAP reports for a program to send does what it names
        // (#771). The terminal handles each sequence: none reaches the fallbacks, which see only
        // sequences it doesn't handle, apart from OSC and DCS strings, which they always see. The
        // modes each sets or resets report so through DECRQM; DECSCLM (4) is permanently reset.
        // Keys, and the reports and pastes that the terminal sends (`PS`, `PE`, `u6` and `u8`),
        // go the other way, and `acsc` maps characters.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut checked = 0;
        for &(name, value) in &crate::vterm::xtgettcap::CAPS {
            let crate::vterm::xtgettcap::Value::Str(value) = value else {
                continue;
            };
            if name.starts_with(b"k") || [&b"PS"[..], b"PE", b"u6", b"u8", b"acsc"].contains(&name)
            {
                continue;
            }
            for params in tcap_test_params(name) {
                let mut seq = tcap_expand(value, &params);
                // A title starts with `tsl` or `TS` and ends with `fsl`.
                if name == b"tsl" || name == b"TS" {
                    seq.extend_from_slice(b"title\x07");
                }
                let what = format!(
                    "{} = {:?}",
                    String::from_utf8_lossy(name),
                    String::from_utf8_lossy(&seq)
                );
                clear_test_output();
                let vt = init();
                let _state = wantstate(
                    vt,
                    StateOpts {
                        f: true,
                        ..StateOpts::default()
                    },
                );
                push(&seq, vt);
                let log = String::from_utf8_lossy(&take_test_output()).into_owned();
                assert!(
                    !log.lines()
                        .any(|l| l.starts_with("csi ") || l.starts_with("control ")),
                    "{what}: {log}"
                );
                // The modes that `CSI ? Pm h` or `l` and `CSI Pm h` or `l` leave set or reset.
                let mut modes: Vec<(bool, i32, bool)> = Vec::new();
                for (start, _) in seq.windows(2).enumerate().filter(|(_, w)| w == b"\x1b[") {
                    let rest = &seq[start + 2..];
                    let private = rest.first() == Some(&b'?');
                    let params_at = usize::from(private);
                    let len = rest[params_at..]
                        .iter()
                        .position(|b| !b.is_ascii_digit() && *b != b';')
                        .unwrap_or(rest.len() - params_at);
                    let set = match rest.get(params_at + len) {
                        Some(b'h') => true,
                        Some(b'l') => false,
                        _ => continue,
                    };
                    for mode in std::str::from_utf8(&rest[params_at..params_at + len])
                        .unwrap()
                        .split(';')
                        .filter_map(|m| m.parse().ok())
                    {
                        modes.retain(|&(p, m, _)| (p, m) != (private, mode));
                        modes.push((private, mode, set));
                    }
                }
                for (private, mode, set) in modes {
                    let leader = if private { "?" } else { "" };
                    push(format!("\x1b[{leader}{mode}$p").as_bytes(), vt);
                    let allowed = if set { ["1", "3"] } else { ["2", "4"] };
                    let replies = allowed
                        .map(|v| output_line(format!("\x1b[{leader}{mode};{v}$y").as_bytes()));
                    let reply = String::from_utf8_lossy(&take_test_output()).into_owned();
                    assert!(
                        replies.contains(&reply),
                        "{what}: mode {leader}{mode}: {reply}"
                    );
                }
                vterm_free(vt);
                checked += 1;
            }
        }
        assert!(checked > 100, "{checked}");

        // The attributes and colors that the SGR capabilities set, the others reset, as DECRQSS
        // reports the pen.
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        let reset_pen = output_line(b"\x1bP1$r0m\x1b\\");
        for (set, reset) in [
            (&b"bold"[..], &b"norm"[..]),
            (b"dim", b"norm"),
            (b"sitm", b"ritm"),
            (b"smul", b"rmul"),
            (b"smul2", b"rmul"),
            (b"Smulx", b"rmul"),
            (b"smso", b"rmso"),
            (b"rev", b"rmso"),
            (b"blink", b"sgr0"),
            (b"invis", b"opaq"),
            (b"smxx", b"rmxx"),
            (b"Smol", b"Rmol"),
            (b"setaf", b"op"),
            (b"setab", b"op"),
            (b"setrgbf", b"op"),
            (b"setrgbb", b"op"),
            (b"setal", b"sgr0"),
            (b"Setulc", b"sgr0"),
            (b"sgr", b"sgr0"),
        ] {
            let what = String::from_utf8_lossy(set);
            push(&tcap_sequence(&[b"sgr0", set]), vt);
            push(b"\x1bP$qm\x1b\\", vt);
            assert_ne!(
                String::from_utf8_lossy(&take_test_output()),
                reset_pen,
                "{what}"
            );
            push(&tcap_sequence(&[reset]), vt);
            push(b"\x1bP$qm\x1b\\", vt);
            assert_eq!(
                String::from_utf8_lossy(&take_test_output()),
                reset_pen,
                "{what}"
            );
        }
        // The margins that the margin capabilities set, as DECRQSS reports them, from column 3 to
        // 4 for the parameters 2 and 3.
        for (names, margins) in [
            (&[&b"smglp"[..]][..], "3;80"),
            (&[b"smgrp"], "1;3"),
            (&[b"smglr"], "3;4"),
            (&[b"Enmg", b"Cmg"], "3;4"),
            (&[b"smglr", b"Clmg"], "1;80"),
            (&[b"smglr", b"mgc"], "1;80"),
            (&[b"Enmg", b"Cmg", b"Dsmg"], "1;80"),
        ] {
            push(b"\x1b[?69l", vt);
            push(&tcap_sequence(names), vt);
            push(b"\x1bP$qs\x1b\\", vt);
            expect_output(format!("\x1bP1$r{margins}s\x1b\\").as_bytes());
        }
        vterm_free(vt);
    }

    /// The bytes of the one `output` line that the terminal logged since the last check.
    fn take_output_bytes() -> Vec<u8> {
        let log = String::from_utf8_lossy(&take_test_output()).into_owned();
        log.strip_prefix("output ")
            .and_then(|l| l.strip_suffix('\n'))
            .unwrap_or_else(|| panic!("{log}"))
            .split(',')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    /// Reads `reply` with the terminfo format `format`, as ncurses' `terminfo.src` describes `u6`
    /// and `u8` for tack(1m), which reads them as scanf(3) does: `%d` reads a number, `%i` makes the
    /// numbers count from 1, `%[…]` reads any number of the characters in the brackets, and `\E` is
    /// ESC. The numbers, counting from 0, or `None` if the reply doesn't match.
    fn tcap_scan(format: &[u8], reply: &[u8]) -> Option<Vec<i32>> {
        let mut numbers = Vec::new();
        let mut from_one = false;
        let (mut f, mut r) = (0, 0);
        while f < format.len() {
            match format[f..] {
                [b'%', b'i', ..] => {
                    from_one = true;
                    f += 2;
                }
                [b'%', b'd', ..] => {
                    let len = reply[r..].iter().take_while(|b| b.is_ascii_digit()).count();
                    let n: i32 = std::str::from_utf8(&reply[r..r + len]).ok()?.parse().ok()?;
                    numbers.push(n);
                    r += len;
                    f += 2;
                }
                [b'%', b'[', ..] => {
                    let close = f + format[f..].iter().position(|&b| b == b']')?;
                    let set = &format[f + 2..close];
                    r += reply[r..].iter().take_while(|b| set.contains(b)).count();
                    f = close + 1;
                }
                [b'\\', b'E', ..] => {
                    (reply.get(r) == Some(&0x1b)).then_some(())?;
                    r += 1;
                    f += 2;
                }
                [c, ..] => {
                    (reply.get(r) == Some(&c)).then_some(())?;
                    r += 1;
                    f += 1;
                }
                [] => unreachable!(),
            }
        }
        if from_one {
            numbers.iter_mut().for_each(|n| *n -= 1);
        }
        (r == reply.len()).then_some(numbers)
    }

    #[test]
    fn spec_26state_termcap_reports() {
        // The strings that XTGETTCAP reports for what the terminal sends a program are what it
        // sends (#771): the pastes and focus changes that `BE` and `fe` turn on, the cursor
        // position that `u7` asks for, read with `u6`, the device attributes that `u9` asks for,
        // read with `u8`, and the start of a mouse report in the format that `XM` turns on.
        // `spec_26state_termcap_claims` covers the strings that a program sends, and
        // `buffer_spec.lua` the keys.
        use crate::vterm::mouse_encode::{Action, Button, Encoder, Event};
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let value = |name: &[u8]| -> &'static [u8] {
            match crate::vterm::xtgettcap::lookup(name) {
                Some(crate::vterm::xtgettcap::Value::Str(value)) => value,
                _ => panic!(
                    "{} is not a string capability",
                    String::from_utf8_lossy(name)
                ),
            }
        };
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());

        push(&tcap_sequence(&[b"BE", b"fe"]), vt);
        vterm_keyboard_start_paste(vt);
        expect_output(value(b"PS"));
        vterm_keyboard_end_paste(vt);
        expect_output(value(b"PE"));
        vterm_state_focus_in(state);
        expect_output(value(b"kxIN"));
        vterm_state_focus_out(state);
        expect_output(value(b"kxOUT"));

        // Row 3, column 5, which a program reading the reply with `u6` gets as 2 and 4.
        push(b"\x1b[3;5H", vt);
        push(&tcap_sequence(&[b"u7"]), vt);
        let reply = take_output_bytes();
        assert_eq!(
            tcap_scan(value(b"u6"), &reply),
            Some(vec![2, 4]),
            "{reply:?}"
        );

        push(&tcap_sequence(&[b"u9"]), vt);
        let reply = take_output_bytes();
        assert_eq!(tcap_scan(value(b"u8"), &reply), Some(vec![]), "{reply:?}");

        push(&tcap_sequence(&[b"XM"]), vt);
        let (tracking, format) = TEST_VT.with_borrow(|vt| {
            crate::vterm::state::vterm_state_mouse_modes(vt.as_ref().unwrap().state_ref())
        });
        let mut encoder = Encoder::new(80, 25);
        encoder.set_modes(tracking, format);
        let mut report = Vec::new();
        let press = Event {
            action: Action::Press,
            button: Some(Button::Left),
            mods: crate::vterm::key_encode::Mods::NONE,
            col: 4,
            row: 2,
        };
        encoder.encode(&mut report, &press, true);
        assert!(
            report.starts_with(value(b"kmous")),
            "{:?}",
            String::from_utf8_lossy(&report)
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_26state_query_cpr_origin() {
        // In origin mode, CPR and DECXCPR report the position relative to the top and left
        // margins, as CUP takes it, and a cursor above or left of them in row or column 1, as
        // libghostty-vt's `cursorReportPos` does; xterm also counts from the margins (#801).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        // Margins at rows 1-2 and columns 1-2, where the cursor is saved, then at rows 4-9 and
        // columns 9-39.
        push(b"\x1b[?69h\x1b[2;3r\x1b[2;3s\x1b[?6h\x1b7", vt);
        push(b"\x1b[5;10r\x1b[10;40s\x1b[2;3H\x1b[6n", vt);
        expect_output(b"\x1b[2;3R");
        push(b"\x1b[?6n", vt);
        expect_output(b"\x1b[?2;3;1R");
        push(b"\x1b[99;99H\x1b[6n", vt);
        expect_output(b"\x1b[6;31R");
        // DECRC restores the cursor into the margins, at their top-left corner (#802).
        push(b"\x1b8\x1b[6n", vt);
        expect_output(b"\x1b[1;1R");
        // Outside origin mode, the position is on the screen, whatever the margins.
        push(b"\x1b[?6l\x1b[6;12H\x1b[6n", vt);
        expect_output(b"\x1b[6;12R");
        // While DECLRMM is reset, the left margin is the screen's edge.
        push(b"\x1b[?6h\x1b[?69l\x1b[2;3H\x1b[6n", vt);
        expect_output(b"\x1b[2;3R");
        vterm_free(vt);
    }

    #[test]
    fn spec_27state_restore_cursor_origin_margins() {
        // In origin mode, DECRC and SCORC move a position outside the margins to the nearest one
        // inside them, as DEC STD 070 specifies, so that the cursor never leaves the margins. A
        // position inside them stays, whatever the margins were when it was saved, and a cursor
        // saved outside origin mode is restored as saved. A pending wrap ends if the column
        // changes. libghostty-vt restores the position outside the margins, and xterm does above
        // or left of them (#802).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let run = |seq: &[u8]| {
            clear_test_output();
            let vt = init();
            let _ = wantstate(vt, StateOpts::default());
            push(seq, vt);
            let mut pos = VTermPos { row: 0, col: 0 };
            TEST_VT.with_borrow(|vt| {
                vterm_state_get_cursorpos(vt.as_ref().unwrap().state_ref(), &mut pos);
            });
            vterm_free(vt);
            (pos.row, pos.col)
        };
        for (seq, pos) in [
            // Saved on row 1, restored with the region at rows 4-5.
            (b"\x1b[2;3r\x1b[?6h\x1b7\x1b[5;6r\x1b8".as_slice(), (4, 0)),
            // Saved on row 4, restored with the region at rows 0-1.
            (b"\x1b[4;5r\x1b[?6h\x1b[2;1H\x1b7\x1b[1;2r\x1b8", (1, 0)),
            // Saved in column 1, restored with the margins at columns 3-7.
            (
                b"\x1b[?69h\x1b[1;9s\x1b[?6h\x1b[3;2H\x1b7\x1b[4;8s\x1b8",
                (2, 3),
            ),
            // Saved in column 7, restored with the margins at columns 1-3.
            (
                b"\x1b[?69h\x1b[1;9s\x1b[?6h\x1b[3;8H\x1b7\x1b[2;4s\x1b8",
                (2, 3),
            ),
            // Saved on row 1 in column 1, restored with the margins at rows 4-9 and columns 9-39.
            (
                b"\x1b[?69h\x1b[2;3r\x1b[2;3s\x1b[?6h\x1b7\x1b[5;10r\x1b[10;40s\x1b8",
                (4, 9),
            ),
            // Saved on row 10, the third row of the region at rows 8-15, and restored there with
            // the whole screen as the region, not on its third row as on the VT420 and later.
            (b"\x1b[?6h\x1b[9;16r\x1b[3;40H\x1b7\x1b[r\x1b8", (10, 39)),
            (b"\x1b[2;3r\x1b[?6h\x1b[s\x1b[5;6r\x1b[u", (4, 0)),
            (b"\x1b[2;3r\x1b[?6h\x1b[?1049h\x1b[5;6r\x1b[?1049l", (4, 0)),
            (b"\x1b[2;1H\x1b7\x1b[5;6r\x1b[?6h\x1b8", (1, 0)),
            // The pending wrap in column 8 ends when the column becomes 3, so `Z` is written there
            // and waits to wrap.
            (
                b"\x1b[?69h\x1b[1;9s\x1b[?6h\x1b[3;9Hx\x1b7\x1b[2;4s\x1b8Z",
                (2, 3),
            ),
            // It stays when only the row changes, so `Z` wraps to row 4.
            (
                b"\x1b[?69h\x1b[1;9s\x1b[?6h\x1b[2;9Hx\x1b7\x1b[4;5r\x1b8Z",
                (4, 1),
            ),
        ] {
            let name = String::from_utf8_lossy(seq);
            assert_eq!(run(seq), pos, "{}", name.escape_debug());
        }

        // CPR reports the restored position within the margins.
        clear_test_output();
        let vt = init();
        let _state = wantstate(vt, StateOpts::default());
        push(b"\x1b[4;5r\x1b[?6h\x1b[2;1H\x1b7\x1b[1;2r\x1b8\x1b[6n", vt);
        expect_output(b"\x1b[2;1R");
        vterm_free(vt);
    }
    #[test]
    fn spec_27state_reset() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        reset(Some(state), None);
        push(b"\x1b[5;5H", vt);
        cursor(4, 4, state);
        let _ = state;
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: true,
                p: false,
                s: false,
            },
        );
        push(b"\x1bc", vt);
        cursor(0, 0, state);
        let _ = wantstate(vt, StateOpts::default());
        push(b"\x1b[5;10r", vt);
        let _ = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: false,
                m: false,
                p: false,
                s: true,
            },
        );
        push(b"\x1bc\x1b[25H\n", vt);
        expect(b"scrollrect 0..25,0..80 => +1,+0");
        let _ = wantstate(vt, StateOpts::default());
        push(b"ABCDE", vt);
        let _ = state;
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: true,
                f: false,
                g: false,
                m: false,
                p: false,
                s: false,
            },
        );
        push(b"\x1bc", vt);
        expect(b"erase 0..25,0..80");
        let _ = wantstate(vt, StateOpts::default());
        push(b"\x1b[5G\x1bH\x1b[G\t", vt);
        cursor(0, 4, state);
        // DECSTR keeps the tab stops and LNM, and after either reset DECRC moves to the home
        // position, as in xterm and libghostty-vt (#552).
        push(b"\x1b[!p\x1b[G\t", vt);
        cursor(0, 4, state);
        push(b"\x1bc\t", vt);
        cursor(0, 8, state);
        push(b"\x1b[20h\x1b[!p\x1b[1;5H\n", vt);
        cursor(1, 0, state);
        push(b"\x1bc\x1b[1;5H\n", vt);
        cursor(1, 4, state);
        push(b"\x1b[3;5H\x1b7\x1b[!p\x1b8", vt);
        cursor(0, 0, state);
        push(b"\x1b[3;5H\x1b7\x1bc\x1b[2;2H\x1b8", vt);
        cursor(0, 0, state);
        // DECSTR on the alternate screen keeps the primary screen's saved cursor.
        push(b"\x1b[3;3H\x1b[?1049h\x1b[!p\x1b[?1049l", vt);
        cursor(2, 2, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_27state_reset_modes() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // DECSTR keeps these modes; RIS restores their defaults (#552).
        #[rustfmt::skip]
        const MODES: &[(&[u8], i32)] = &[
            (b"\x1b[?9h", 9),
            (b"\x1b[?1000h", 1000),
            (b"\x1b[?1002h", 1002),
            (b"\x1b[?1003h", 1003),
            (b"\x1b[?1004h", 1004),
            (b"\x1b[?1000h\x1b[?1005h", 1005),
            (b"\x1b[?1000h\x1b[?1006h", 1006),
            (b"\x1b[?1000h\x1b[?1015h", 1015),
            (b"\x1b[?1047h", 1047),
            (b"\x1b[?1049h", 1049),
            (b"\x1b[?2004h", 2004),
            (b"\x1b[?2026h", 2026),
            (b"\x1b[?2031h", 2031),
        ];
        for (reset, value) in [(&b"\x1b[!p"[..], 1), (&b"\x1bc"[..], 2)] {
            for &(set, mode) in MODES {
                clear_test_output();
                let vt = init();
                let _ = wantstate(vt, StateOpts::default());
                push(set, vt);
                push(reset, vt);
                let _ = take_test_output();
                push(format!("\x1b[?{mode}$p").as_bytes(), vt);
                let expected = output_line(format!("\x1b[?{mode};{value}$y").as_bytes());
                assert_eq!(
                    String::from_utf8_lossy(&take_test_output()),
                    expected,
                    "{mode} after {reset:?}"
                );
                vterm_free(vt);
            }
        }
    }

    /// DECRQM of the ANSI modes (`CSI Ps $ p`) and of 1049, as Neovim nightly
    /// v0.14.0-dev-26+gf6ee388dae answers them, except that KAM (2) and SRM (12) can't be changed
    /// and 1049 reports the alternate screen that 1047 switched to (#553).
    #[test]
    fn spec_27state_request_mode() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _ = wantstate(vt, StateOpts::default());
        // Each check discards what `setup` logs, then compares the reply to `query`.
        let check = |setup: &[u8], query: &[u8], reply: &str| {
            push(setup, vt);
            let _ = take_test_output();
            push(query, vt);
            let expected = if reply.is_empty() {
                String::new()
            } else {
                output_line(reply.as_bytes())
            };
            assert_eq!(
                String::from_utf8_lossy(&take_test_output()),
                expected,
                "{} {}",
                String::from_utf8_lossy(setup),
                String::from_utf8_lossy(query)
            );
        };

        for num in (0..=25).chain([9999]) {
            let reply = match num {
                4 | 20 => 2,
                12 => 3,
                1 | 2 | 5 | 7 | 10 | 11 | 13..=19 => 4,
                _ => 0,
            };
            let query = format!("\x1b[{num}$p");
            check(b"", query.as_bytes(), &format!("\x1b[{num};{reply}$y"));
        }
        check(b"\x1b[4h", b"\x1b[4$p", "\x1b[4;1$y");
        check(b"\x1b[4l", b"\x1b[4$p", "\x1b[4;2$y");
        check(b"\x1b[20h", b"\x1b[20$p", "\x1b[20;1$y");
        check(b"\x1b[20l", b"\x1b[20$p", "\x1b[20;2$y");
        check(b"\x1b[4h\x1b[?4l", b"\x1b[4$p", "\x1b[4;1$y");
        // DECSTR resets IRM and keeps LNM; RIS resets both.
        check(b"\x1b[20h\x1b[!p", b"\x1b[4$p", "\x1b[4;2$y");
        check(b"", b"\x1b[20$p", "\x1b[20;1$y");
        check(b"\x1b[4h\x1bc", b"\x1b[4$p", "\x1b[4;2$y");
        check(b"", b"\x1b[20$p", "\x1b[20;2$y");
        // SM and RM set or reset each mode in their list, skipping empty and unknown ones (#777).
        check(b"\x1b[20;4h", b"\x1b[4$p", "\x1b[4;1$y");
        check(b"", b"\x1b[20$p", "\x1b[20;1$y");
        check(b"\x1b[20;4l", b"\x1b[4$p", "\x1b[4;2$y");
        check(b"", b"\x1b[20$p", "\x1b[20;2$y");
        check(b"\x1b[4;20h", b"\x1b[20$p", "\x1b[20;1$y");
        check(b"", b"\x1b[4$p", "\x1b[4;1$y");
        check(b"\x1b[4;20l", b"\x1b[20$p", "\x1b[20;2$y");
        check(b"", b"\x1b[4$p", "\x1b[4;2$y");
        check(b"\x1b[;99;4h", b"\x1b[4$p", "\x1b[4;1$y");
        check(b"\x1b[;99;4l", b"\x1b[4$p", "\x1b[4;2$y");
        // Neovim reports `2;1` and `12;2`.
        check(b"\x1b[2h", b"\x1b[2$p", "\x1b[2;4$y");
        check(b"\x1b[12l", b"\x1b[12$p", "\x1b[12;3$y");
        // DECRQM asks about the first parameter's mode and ignores the rest (#749); libghostty-vt
        // answers only a query with one parameter. A colon makes the query ignored.
        check(b"", b"\x1b[$p", "");
        check(b"", b"\x1b[4;20$p", "\x1b[4;2$y");
        check(b"", b"\x1b[4:20$p", "");

        check(b"", b"\x1b[?1049$p", "\x1b[?1049;2$y");
        check(b"\x1b[?1049h", b"\x1b[?1049$p", "\x1b[?1049;1$y");
        check(b"", b"\x1b[?1047$p", "\x1b[?1047;1$y");
        check(b"\x1b[?1049l", b"\x1b[?1049$p", "\x1b[?1049;2$y");
        // Neovim reports `?1049;2`.
        check(b"\x1b[?1047h", b"\x1b[?1049$p", "\x1b[?1049;1$y");
        check(b"\x1b[?1047l", b"\x1b[?1049$p", "\x1b[?1049;2$y");
        check(b"", b"\x1b[?47$p", "\x1b[?47;2$y");
        check(b"\x1b[?47h", b"\x1b[?47$p", "\x1b[?47;1$y");
        // Neovim reports `?1047;2` (#641).
        check(b"", b"\x1b[?1047$p", "\x1b[?1047;1$y");
        check(b"\x1b[?47l", b"\x1b[?47$p", "\x1b[?47;2$y");
        check(b"", b"\x1b[?1048$p", "\x1b[?1048;2$y");
        check(b"\x1b[?1048h", b"\x1b[?1048$p", "\x1b[?1048;1$y");
        check(b"\x1b[?1048l\x1b7", b"\x1b[?1048$p", "\x1b[?1048;2$y");
        // Neovim reports `?4;1`, `?8;1`, `?5522;1` and `?9001;1` after `h`, and `?8;2` after `l`
        // (#647). Mode 9001 is kept for key encoding but reported as before (#650).
        for num in [4, 117, 5522, 9001] {
            let query = format!("\x1b[?{num}$p");
            let want = format!("\x1b[?{num};4$y");
            check(format!("\x1b[?{num}h").as_bytes(), query.as_bytes(), &want);
            check(format!("\x1b[?{num}l").as_bytes(), query.as_bytes(), &want);
        }
        check(b"\x1b[?8h", b"\x1b[?8$p", "\x1b[?8;3$y");
        check(b"\x1b[?8l", b"\x1b[?8$p", "\x1b[?8;3$y");
        // DECSCLM is not IRM.
        check(b"\x1b[?4h", b"\x1b[4$p", "\x1b[4;2$y");
        // Neovim reports `?2027;1` until `l`, and `?2027;2` after it (#648).
        check(b"", b"\x1b[?2027$p", "\x1b[?2027;3$y");
        check(b"\x1b[?2027l", b"\x1b[?2027$p", "\x1b[?2027;3$y");
        check(b"\x1b[?2027h", b"\x1b[?2027$p", "\x1b[?2027;3$y");
        vterm_free(vt);
    }

    /// XTSAVE (`CSI ? Pm s`) and XTRESTORE (`CSI ? Pm r`) (#550).
    #[test]
    fn spec_27state_save_restore_modes() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _ = wantstate(vt, StateOpts::default());
        let check = |setup: &[u8], query: &[u8], reply: &str| {
            push(setup, vt);
            let _ = take_test_output();
            push(query, vt);
            let expected = if reply.is_empty() {
                String::new()
            } else {
                output_line(reply.as_bytes())
            };
            assert_eq!(
                String::from_utf8_lossy(&take_test_output()),
                expected,
                "{} {}",
                String::from_utf8_lossy(setup),
                String::from_utf8_lossy(query)
            );
        };

        // The issue's rows: each mode gets back the value it had when it was saved.
        check(
            b"\x1b[?2004h\x1b[?2004s\x1b[?2004l\x1b[?2004r",
            b"\x1b[?2004$p",
            "\x1b[?2004;1$y",
        );
        check(
            b"\x1b[?7l\x1b[?7s\x1b[?7h\x1b[?7r",
            b"\x1b[?7$p",
            "\x1b[?7;2$y",
        );
        check(
            b"\x1b[?25l\x1b[?25s\x1b[?25h\x1b[?25r",
            b"\x1b[?25$p",
            "\x1b[?25;2$y",
        );
        check(
            b"\x1b[?1000h\x1b[?1000s\x1b[?1000l\x1b[?1000r",
            b"\x1b[?1000$p",
            "\x1b[?1000;1$y",
        );
        check(b"\x1b[?1000l\x1b[?7h\x1b[?25h", b"", "");

        // Each mode in the list, skipping empty and unknown ones; the last save wins.
        check(b"\x1b[?1h\x1b[?;99;1;2004s\x1b[?1l\x1b[?2004l", b"", "");
        check(b"\x1b[?2004;;1r", b"\x1b[?1$p", "\x1b[?1;1$y");
        check(b"", b"\x1b[?2004$p", "\x1b[?2004;1$y");
        check(
            b"\x1b[?2004l\x1b[?2004s\x1b[?2004h\x1b[?2004r",
            b"\x1b[?2004$p",
            "\x1b[?2004;2$y",
        );

        // The mouse modes save the selected tracking mode and format, in xterm's slots (#548).
        check(
            b"\x1b[?1002h\x1b[?1000s\x1b[?1000h\x1b[?1000r",
            b"\x1b[?1002$p",
            "\x1b[?1002;1$y",
        );
        check(
            b"\x1b[?1003h\x1b[?1002s\x1b[?1002l\x1b[?1000r",
            b"\x1b[?1003$p",
            "\x1b[?1003;1$y",
        );
        check(
            b"\x1b[?9h\x1b[?9s\x1b[?1000h\x1b[?1000s\x1b[?9r",
            b"\x1b[?9$p",
            "\x1b[?9;1$y",
        );
        check(b"\x1b[?1000r", b"\x1b[?1000$p", "\x1b[?1000;1$y");
        check(
            b"\x1b[?1006h\x1b[?1005s\x1b[?1015h\x1b[?1006r",
            b"\x1b[?1006$p",
            "\x1b[?1006;1$y",
        );
        check(b"\x1b[?1000l\x1b[?1006l", b"", "");

        // Restoring does what DECSET or DECRST does: 1049 leaves the alternate screen and restores
        // the cursor it saved, and 2026 ends a synchronized update.
        check(
            b"\x1b[?1049s\x1b[3;4H\x1b[?1049h\x1b[H\x1b[?1049r",
            b"\x1b[6n",
            "\x1b[3;4R",
        );
        check(b"", b"\x1b[?1049$p", "\x1b[?1049;2$y");
        check(
            b"\x1b[?2026s\x1b[?2026h\x1b[?2026r",
            b"\x1b[?2026$p",
            "\x1b[?2026;2$y",
        );
        // Restoring 1048 as set saves the cursor, as DECSET 1048 does.
        check(
            b"\x1b[2;2H\x1b[?1048h\x1b[?1048s\x1b[?1048l\x1b[6;6H\x1b[?1048r",
            b"",
            "",
        );
        check(b"\x1b[H\x1b[?1048l", b"\x1b[6n", "\x1b[6;6R");

        // A mode not saved since RIS gets the value RIS gives it, including 1007, which is off
        // (#549), and RIS forgets what was saved. DECSTR keeps it.
        check(
            b"\x1b[?2004h\x1b[?2004s\x1bc\x1b[?2004h\x1b[?2004r",
            b"\x1b[?2004$p",
            "\x1b[?2004;2$y",
        );
        check(b"\x1b[?7l\x1b[?7r", b"\x1b[?7$p", "\x1b[?7;1$y");
        check(b"\x1b[?1007h\x1b[?1007r", b"\x1b[?1007$p", "\x1b[?1007;2$y");
        check(b"\x1b[?1003h\x1b[?1003r", b"\x1b[?1003$p", "\x1b[?1003;2$y");
        check(
            b"\x1b[?2004h\x1b[?2004s\x1b[!p\x1b[?2004l\x1b[?2004r",
            b"\x1b[?2004$p",
            "\x1b[?2004;1$y",
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_28state_dbl_wh() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"\x1b#5", vt);
        push(b"Hello", vt);
        expect(b"putglyph 48 1 0,0\nputglyph 65 1 0,1\nputglyph 6c 1 0,2\nputglyph 6c 1 0,3\nputglyph 6f 1 0,4");
        reset(Some(state), None);
        push(b"\x1b#6", vt);
        push(b"Hello", vt);
        expect(b"putglyph 48 1 0,0 dwl\nputglyph 65 1 0,1 dwl\nputglyph 6c 1 0,2 dwl\nputglyph 6c 1 0,3 dwl\nputglyph 6f 1 0,4 dwl");
        cursor(0, 5, state);
        push(b"\x1b[40GAB", vt);
        expect(b"putglyph 41 1 0,39 dwl\nputglyph 42 1 1,0");
        cursor(1, 1, state);
        reset(Some(state), None);
        push(b"\x1b#3", vt);
        push(b"Hello", vt);
        expect(b"putglyph 48 1 0,0 dwl dhl-top\nputglyph 65 1 0,1 dwl dhl-top\nputglyph 6c 1 0,2 dwl dhl-top\nputglyph 6c 1 0,3 dwl dhl-top\nputglyph 6f 1 0,4 dwl dhl-top");
        cursor(0, 5, state);
        push(b"\r\n\x1b#4", vt);
        push(b"Hello", vt);
        expect(b"putglyph 48 1 1,0 dwl dhl-bottom\nputglyph 65 1 1,1 dwl dhl-bottom\nputglyph 6c 1 1,2 dwl dhl-bottom\nputglyph 6c 1 1,3 dwl dhl-bottom\nputglyph 6f 1 1,4 dwl dhl-bottom");
        cursor(1, 5, state);
        reset(Some(state), None);
        push(b"\x1b[20H\x1b#6ABC", vt);
        expect(b"putglyph 41 1 19,0 dwl\nputglyph 42 1 19,1 dwl\nputglyph 43 1 19,2 dwl");
        push(b"\x1b[25H\n", vt);
        push(b"\x1b[19;4HDE", vt);
        expect(b"putglyph 44 1 18,3 dwl\nputglyph 45 1 18,4 dwl");
        push(b"\x1b[H\x1bM", vt);
        push(b"\x1b[20;6HFG", vt);
        expect(b"putglyph 46 1 19,5 dwl\nputglyph 47 1 19,6 dwl");
        // DECSTR keeps a double-width line, as xterm does, and RIS clears it (#562).
        reset(Some(state), None);
        push(b"\x1b#6\x1b[!p\x1b[1;40HAB", vt);
        expect(b"putglyph 41 1 0,39 dwl\nputglyph 42 1 1,0");
        push(b"\x1b[1;1H\x1bc\x1b[1;40HAB", vt);
        expect(b"putglyph 41 1 0,39\nputglyph 42 1 0,40");
        vterm_free(vt);
    }

    #[test]
    fn spec_29state_fallback() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: true,
                g: false,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"\x03", vt);
        expect(b"control 03");
        push(b"\x1b[?15;2z", vt);
        expect(b"csi 7a L=3f 15,2");
        // A sequence other than SGR with a colon in its parameters is ignored whole, not passed
        // on, also with an intermediate and final `m` (#749).
        push(b"\x1b[?15:2z", vt);
        expect_nothing();
        push(b"\x1b[1$m", vt);
        expect(b"csi 6d 1 I=24");
        push(b"\x1b[1:2$m", vt);
        expect_nothing();
        push(b"\x1b]27;Something\x1b\\", vt);
        expect(b"osc [27;Something]");
        push(b"\x1bPz123\x1b\\", vt);
        expect(b"dcs [z123]");
        push(b"\x1b_z123\x1b\\", vt);
        expect(b"apc [z123]");
        push(b"\x1b^z123\x1b\\", vt);
        expect(b"pm [z123]");
        push(b"\x1bXz123\x1b\\", vt);
        expect(b"sos [z123]");
        vterm_free(vt);
    }

    #[test]
    fn spec_30state_pen() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        push(b"\x1b[m", vt);
        pen("bold", 0, state);
        pen("underline", 0, state);
        pen("italic", 0, state);
        pen("blink", 0, state);
        pen("reverse", 0, state);
        pen("font", 0, state);
        push(b"\x1b[1m", vt);
        pen("bold", 1, state);
        push(b"\x1b[22m", vt);
        pen("bold", 0, state);
        push(b"\x1b[1m\x1b[m", vt);
        pen("bold", 0, state);
        push(b"\x1b[4m", vt);
        pen("underline", 1, state);
        push(b"\x1b[21m", vt);
        pen("underline", 2, state);
        push(b"\x1b[24m", vt);
        pen("underline", 0, state);
        push(b"\x1b[4m\x1b[4:0m", vt);
        pen("underline", 0, state);
        push(b"\x1b[4:1m", vt);
        pen("underline", 1, state);
        push(b"\x1b[4:2m", vt);
        pen("underline", 2, state);
        push(b"\x1b[4:3m", vt);
        pen("underline", 3, state);
        // Dotted and dashed need a third bit, which other styles must clear (#615).
        push(b"\x1b[4:4m", vt);
        pen("underline", 4, state);
        push(b"\x1b[4:5m", vt);
        pen("underline", 5, state);
        push(b"\x1b[4:1m", vt);
        pen("underline", 1, state);
        push(b"\x1b[4:4m\x1b[21m", vt);
        pen("underline", 2, state);
        push(b"\x1b[4:5m\x1b[24m", vt);
        pen("underline", 0, state);
        push(b"\x1b[4:5m\x1b[4m", vt);
        pen("underline", 1, state);
        push(b"\x1b[4:4m\x1b[4:0m", vt);
        pen("underline", 0, state);
        push(b"\x1b[4m\x1b[m", vt);
        pen("underline", 0, state);
        push(b"\x1b[3m", vt);
        pen("italic", 1, state);
        push(b"\x1b[23m", vt);
        pen("italic", 0, state);
        push(b"\x1b[3m\x1b[m", vt);
        pen("italic", 0, state);
        push(b"\x1b[5m", vt);
        pen("blink", 1, state);
        push(b"\x1b[25m", vt);
        pen("blink", 0, state);
        push(b"\x1b[5m\x1b[m", vt);
        pen("blink", 0, state);
        // Rapid blink is the same attribute (#616).
        push(b"\x1b[6m", vt);
        pen("blink", 1, state);
        push(b"\x1b[25m", vt);
        pen("blink", 0, state);
        push(b"\x1b[6m\x1b[m", vt);
        pen("blink", 0, state);
        push(b"\x1b[7m", vt);
        pen("reverse", 1, state);
        push(b"\x1b[27m", vt);
        pen("reverse", 0, state);
        push(b"\x1b[7m\x1b[m", vt);
        pen("reverse", 0, state);
        // Nero draws no alternate font, so SGR 11 to 19 are ignored; SGR 10 is the primary font
        // (#773).
        push(b"\x1b[11m", vt);
        pen("font", 0, state);
        push(b"\x1b[19m", vt);
        pen("font", 0, state);
        push(b"\x1b[10m", vt);
        pen("font", 0, state);
        TEST_VT.with_borrow_mut(|vt| {
            let state = vt.as_mut().unwrap().state_mut();
            let mut font = VTermValue::Number(3);
            vterm_state_set_penattr(state, VTERM_ATTR_FONT, VTERM_VALUETYPE_INT, &mut font);
        });
        pen("font", 3, state);
        push(b"\x1b[10m", vt);
        pen("font", 0, state);
        // Nor superscript or subscript: SGR 73 to 75 and libvterm's DECSGR (`CSI ? 4 m`,
        // `CSI ? 5 m` and `CSI ? 24 m`) are ignored too.
        for sgr in [
            b"\x1b[73m".as_slice(),
            b"\x1b[74m",
            b"\x1b[?5m",
            b"\x1b[?4;5m",
        ] {
            push(sgr, vt);
            pen("small", 0, state);
            pen("baseline", 0, state);
        }
        push(b"\x1b[2m", vt);
        pen("dim", 1, state);
        push(b"\x1b[22m", vt);
        pen("dim", 0, state);
        push(b"\x1b[2m\x1b[m", vt);
        pen("dim", 0, state);
        push(b"\x1b[1;2m", vt);
        pen("bold", 1, state);
        pen("dim", 1, state);
        push(b"\x1b[22m", vt);
        pen("bold", 0, state);
        pen("dim", 0, state);
        push(b"\x1b[53m", vt);
        pen("overline", 1, state);
        push(b"\x1b[55m", vt);
        pen("overline", 0, state);
        push(b"\x1b[53m\x1b[m", vt);
        pen("overline", 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_31state_rep() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                b: false,
                e: false,
                f: false,
                g: true,
                m: false,
                p: false,
                s: false,
            },
        );
        reset(Some(state), None);
        push(b"a\x1b[b", vt);
        expect(b"putglyph 61 1 0,0\nputglyph 61 1 0,1");
        reset(Some(state), None);
        push(b"a\x1b[0b", vt);
        expect(b"putglyph 61 1 0,0\nputglyph 61 1 0,1");
        reset(Some(state), None);
        push(b"a\x1b[2b", vt);
        expect(b"putglyph 61 1 0,0\nputglyph 61 1 0,1\nputglyph 61 1 0,2");
        reset(Some(state), None);
        push(b"\xc3\xa9\x1b[b", vt);
        expect(b"putglyph e9 1 0,0\nputglyph e9 1 0,1");
        reset(Some(state), None);
        push(b"\xef\xbc\x90\x1b[b", vt);
        expect(b"putglyph ff10 2 0,0\nputglyph ff10 2 0,2");
        reset(Some(state), None);
        push(b"e\xcc\x81\x1b[b", vt);
        expect(b"putglyph 65,301 1 0,0\nputglyph 65,301 1 0,1");
        // It repeats the character as it is displayed, in the character set it was printed with,
        // also after a single shift (#582).
        reset(Some(state), None);
        push(b"\x1b(0q\x1b(B\x1b[b", vt);
        expect(b"putglyph 2500 1 0,0\nputglyph 2500 1 0,1");
        reset(Some(state), None);
        push(b"\x1b*0\x1bNq\x1b[b", vt);
        expect(b"putglyph 2500 1 0,0\nputglyph 2500 1 0,1");
        reset(Some(state), None);
        // REP prints as text, so a count past the end of the row wraps (#567).
        push(b"a\x1b[1000bb", vt);
        let mut want = String::new();
        for n in 0..1001 {
            want.push_str(&format!("putglyph 61 1 {},{}\n", n / 80, n % 80));
        }
        want.push_str("putglyph 62 1 12,41");
        expect(want.as_bytes());
        vterm_free(vt);
    }

    #[test]
    fn spec_31state_rep_text() {
        // REP prints the preceding character `Pn` times as text, as xterm and libghostty-vt do
        // (#567).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(
            vt,
            StateOpts {
                e: true,
                g: true,
                m: true,
                ..StateOpts::default()
            },
        );
        let erase_all = "erase 0..25,0..80\n";
        // It counts characters, not columns.
        reset(Some(state), None);
        push(b"\xef\xbc\x90\x1b[2b", vt);
        expect(
            format!("{erase_all}putglyph ff10 2 0,0\nputglyph ff10 2 0,2\nputglyph ff10 2 0,4")
                .as_bytes(),
        );
        cursor(0, 6, state);
        // It wraps at the end of the row, and from a pending wrap.
        reset(Some(state), None);
        push(b"\x1b[1;79Ha\x1b[3b", vt);
        expect(
            format!(
                "{erase_all}putglyph 61 1 0,78\nputglyph 61 1 0,79\nputglyph 61 1 1,0\nputglyph 61 1 1,1"
            )
            .as_bytes(),
        );
        cursor(1, 2, state);
        reset(Some(state), None);
        push(b"\x1b[1;80Ha\x1b[2b", vt);
        expect(
            format!("{erase_all}putglyph 61 1 0,79\nputglyph 61 1 1,0\nputglyph 61 1 1,1")
                .as_bytes(),
        );
        cursor(1, 2, state);
        // It shifts the row in insert mode.
        reset(Some(state), None);
        push(b"\x1b[1;3H\x1b[4ha\x1b[b\x1b[4l", vt);
        expect(
            format!(
                "{erase_all}moverect 0..1,2..79 -> 0..1,3..80\nerase 0..1,2..3\nputglyph 61 1 0,2\nmoverect 0..1,3..79 -> 0..1,4..80\nerase 0..1,3..4\nputglyph 61 1 0,3"
            )
            .as_bytes(),
        );
        // It wraps at the right margin to the left margin.
        reset(Some(state), None);
        push(b"\x1b[?69h\x1b[5;10s\x1b[1;9Hab\x1b[3b", vt);
        expect(
            format!(
                "{erase_all}putglyph 61 1 0,8\nputglyph 62 1 0,9\nputglyph 62 1 1,4\nputglyph 62 1 1,5\nputglyph 62 1 1,6"
            )
            .as_bytes(),
        );
        cursor(1, 7, state);
        // Without autowrap it replaces the last column.
        reset(Some(state), None);
        push(b"\x1b[?7l\x1b[1;79Ha\x1b[3b", vt);
        expect(
            format!(
                "{erase_all}putglyph 61 1 0,78\nputglyph 61 1 0,79\nputglyph 61 1 0,79\nputglyph 61 1 0,79"
            )
            .as_bytes(),
        );
        cursor(0, 79, state);
        // A combining mark after it joins the last repeated character.
        reset(Some(state), None);
        push(b"e\x1b[2b\xcc\x81", vt);
        expect(
            format!(
                "{erase_all}putglyph 65 1 0,0\nputglyph 65 1 0,1\nputglyph 65 1 0,2\nputglyph 65,301 1 0,2"
            )
            .as_bytes(),
        );
        cursor(0, 3, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_32state_flow() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        reset(Some(state), None);
        push(b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", vt);
        push(b"\r\n", vt);
        lineinfo(0, false, false, false, state);
        lineinfo(1, false, false, true, state);
        reset(Some(state), None);
        push(
            b"BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            vt,
        );
        push(b"\r\n", vt);
        push(b"BBBBBBBBBBBBBBBBBBBB", vt);
        push(b"\r\n", vt);
        lineinfo(0, false, false, false, state);
        lineinfo(1, false, false, false, state);
        reset(Some(state), None);
        push(b"DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD", vt);
        lineinfo(1, false, false, true, state);
        push(b"\x1bM\x1b[79G\x1b[K", vt);
        lineinfo(1, false, false, false, state);
        vterm_free(vt);
    }

    /// An OSC 52 query, the data `?`, gets an empty clipboard. The reply names the selections that
    /// the query names, as xterm does, in its order and each once, or `s0` when it names none, as
    /// a write does then (#631); and it is ended as the query was (#807).
    #[test]
    fn spec_40state_selection_query() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _ = wantstate(vt, StateOpts::default());
        for (names, reply_names) in [
            (&b"c"[..], &b"c"[..]),
            (b"p", b"p"),
            (b"q", b"q"),
            (b"s", b"s"),
            (b"7", b"7"),
            (b"pc", b"pc"),
            (b"cp", b"cp"),
            (b"cpc", b"cp"),
            (b"s0", b"s0"),
            (b"", b"s0"),
            (b"x", b"s0"),
            (b"xq", b"q"),
            (b"0123456789", b"01234567"),
            (b"76543210sqpc", b"76543210sqpc"),
        ] {
            let mut query = b"\x1b]52;".to_vec();
            query.extend_from_slice(names);
            query.extend_from_slice(b";?\x07");
            push(&query, vt);
            let mut reply = b"\x1b]52;".to_vec();
            reply.extend_from_slice(reply_names);
            reply.extend_from_slice(b";\x07");
            expect_output(&reply);
        }

        // The names, `;` and `?` can come in separate writes.
        push(b"\x1b]52;c", vt);
        push(b"pc", vt);
        push(b";", vt);
        push(b"?", vt);
        expect_nothing();
        push(b"\x1b\\", vt);
        expect_output(b"\x1b]52;cp;\x1b\\");

        // Data that goes on after `?`, also in a later write, is neither a query nor a write; nor
        // is a `?` without `;` after the names.
        for data in [&b"?x"[..], b"??", b"?;", b"?=", b"?aA=="] {
            push(b"\x1b]52;c;", vt);
            push(data, vt);
            push(b"\x07", vt);
            expect_nothing();
        }
        push(b"\x1b]52;c;?", vt);
        push(b"aA==\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;?\x07", vt);
        expect_nothing();

        // A query that an escape sequence cuts off never ends, so it gets no reply (#623).
        push(b"\x1b]52;c;?\x1b=", vt);
        expect_nothing();
        push(b"\x1b]52;p;?\x07", vt);
        expect_output(b"\x1b]52;p;\x07");
        vterm_free(vt);
    }

    #[test]
    fn spec_40state_selection() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let _ = wantstate(vt, StateOpts::default());
        push(b"\x1b]52;c;SGVsbG8s\x1b\\", vt);
        expect(b"selection-set mask=0001 [Hello,]");
        push(b"\x1b]52;c;SGVsbG8sIHc=\x1b\\", vt);
        expect(b"selection-set mask=0001 [Hello, w]");
        push(b"\x1b]52;c;SGVsbG8sIHdvcmxkCg==\x1b\\", vt);
        expect(b"selection-set mask=0001 [Hello, world\n]");
        push(b"\x1b]52;c;SGVs", vt);
        expect(b"selection-set mask=0001 [Hel");
        push(b"bG8s\x1b\\", vt);
        expect(b"selection-set mask=0001 lo,]");
        push(b"\x1b]52;c;SGVsbG", vt);
        expect(b"selection-set mask=0001 [Hel");
        push(b"8s\x1b\\", vt);
        expect(b"selection-set mask=0001 lo,]");
        push(b"\x1b]52;c;", vt);
        push(b"SGVsbG8s\x1b\\", vt);
        expect(b"selection-set mask=0001 [Hello,]");
        push(b"\x1b]52;c;SGVsbG8s", vt);
        expect(b"selection-set mask=0001 [Hello,");
        push(b"\x1b\\", vt);
        expect(b"selection-set mask=0001 ]");
        push(
            b"\x1b]52;c;LS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0t\x1b\\",
            vt,
        );
        expect(
            b"selection-set mask=0001 [---------------\nselection-set mask=0001 ---------------]",
        );
        push(b"\x1b]52;c;\x1b\\", vt);
        expect(b"selection-set mask=0001 []");
        push(b"\x1b]52;c;SGVs*SGVsbG8s\x1b\\", vt);
        expect_nothing();
        // A query gets an empty clipboard, ended as it was, and writes nothing, also when the
        // terminator comes in a later write (#628, #807). A missing data field and invalid data
        // write nothing either (#628, #629).
        push(b"\x1b]52;c;?\x1b\\", vt);
        expect_output(b"\x1b]52;c;\x1b\\");
        push(b"\x1b]52;c;?", vt);
        expect_nothing();
        push(b"\x1b\\", vt);
        expect_output(b"\x1b]52;c;\x1b\\");
        push(b"\x1b]52;c;?", vt);
        expect_nothing();
        push(b"\x07", vt);
        expect_output(b"\x1b]52;c;\x07");
        push(b"\x1b]52;c", vt);
        push(b"\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c\x07", vt);
        expect_nothing();
        push(b"\x1b]52\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c;SGVs*", vt);
        expect_nothing();
        push(b"\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c;", vt);
        push(b"\x07", vt);
        expect(b"selection-set mask=0001 []");
        // Data without padding keeps its last group, also when the string ends in a later write
        // or the group completes no bytes there (#630).
        push(b"\x1b]52;c;aGVsbG8\x1b\\", vt);
        expect(b"selection-set mask=0001 [hello]");
        push(b"\x1b]52;c;aGVsbA\x07", vt);
        expect(b"selection-set mask=0001 [hell]");
        push(b"\x1b]52;c;aA\x1b\\", vt);
        expect(b"selection-set mask=0001 [h]");
        push(b"\x1b]52;c;aGVsbG", vt);
        expect(b"selection-set mask=0001 [hel");
        push(b"8\x1b\\", vt);
        expect(b"selection-set mask=0001 lo]");
        push(b"\x1b]52;c;aGVsbG8", vt);
        expect(b"selection-set mask=0001 [hel");
        push(b"\x1b\\", vt);
        expect(b"selection-set mask=0001 lo]");
        push(b"\x1b]52;c;aA", vt);
        expect_nothing();
        push(b"\x1b\\", vt);
        expect(b"selection-set mask=0001 [h]");
        push(
            b"\x1b]52;c;LS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0tLS0\x1b\\",
            vt,
        );
        expect(
            b"selection-set mask=0001 [---------------\nselection-set mask=0001 ---------------\nselection-set mask=0001 --]",
        );
        // A final group of one character holds no whole byte, so the data is invalid (#629).
        push(b"\x1b]52;c;aGVsb\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c;a\x1b\\", vt);
        expect_nothing();
        // Padding must complete the last group, and nothing may follow it (#629).
        for data in [
            &b"="[..],
            b"==",
            b"aA=",
            b"aA===",
            b"aGVsbG8==",
            b"aGVs=",
            b"aGVsb==",
            b"aA==b",
            b"aGk=aGk=",
            b"aA=A",
            b"aGVs bG8=",
            b"aA==;",
        ] {
            push(b"\x1b]52;c;", vt);
            push(data, vt);
            push(b"\x07", vt);
            expect_nothing();
        }
        push(b"\x1b]52;c;aA=", vt);
        push(b"=\x1b\\", vt);
        expect(b"selection-set mask=0001 [h]");
        push(b"\x1b]52;c;aA==", vt);
        push(b"\x1b\\", vt);
        expect(b"selection-set mask=0001 [h]");
        push(b"\x1b]52;c;aA=", vt);
        push(b"\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c;aA==", vt);
        push(b"b\x1b\\", vt);
        expect_nothing();
        // Invalid data after a fragment that was sent ends the write without its final fragment.
        push(b"\x1b]52;c;aGVs", vt);
        expect(b"selection-set mask=0001 [hel");
        push(b"!bG8=\x1b\\", vt);
        expect_nothing();
        push(b"\x1b]52;c;aGVs", vt);
        expect(b"selection-set mask=0001 [hel");
        push(b"b\x1b\\", vt);
        expect_nothing();
        // The bits of the last group that make no whole byte are ignored, as in libghostty-vt.
        push(b"\x1b]52;c;aB==\x07", vt);
        expect(b"selection-set mask=0001 [h]");
        push(b"\x1b]52;c;aGm\x07", vt);
        expect(b"selection-set mask=0001 [hi]");
        // A group left by a string that ESC cut off isn't part of the next string.
        push(b"\x1b]52;c;aA\x1b7", vt);
        let _ = take_test_output();
        push(b"\x1b]52;c;", vt);
        push(b"\x1b\\", vt);
        expect(b"selection-set mask=0001 []");
        vterm_free(vt);
    }

    #[test]
    fn spec_60screen_ascii() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: false,
                c: true,
                m: false,
                p: false,
                r: false,
            },
        );
        reset(None, Some(screen));
        push(b"ABC", vt);
        expect(b"movecursor 0,3");
        screen_chars(0, 0, 1, 3, b"ABC", screen);
        screen_chars(0, 0, 1, 80, b"ABC", screen);
        screen_text(0, 0, 1, 3, b"41,42,43", screen);
        screen_text(0, 0, 1, 80, b"41,42,43", screen);
        screen_cell(
            0,
            0,
            b"{41} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            1,
            b"{42} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            2,
            b"{43} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_row(0, b"ABC", screen, 80);
        screen_eol(0, 0, 0, screen);
        screen_eol(0, 2, 0, screen);
        screen_eol(0, 3, 1, screen);
        push(b"\x1b[H", vt);
        expect(b"movecursor 0,0");
        screen_row(0, b"ABC", screen, 80);
        screen_text(0, 0, 1, 80, b"41,42,43", screen);
        push(b"E", vt);
        expect(b"movecursor 0,1");
        screen_row(0, b"EBC", screen, 80);
        screen_text(0, 0, 1, 80, b"45,42,43", screen);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: false,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        reset(None, Some(screen));
        push(b"ABCDE\x1b[H\x1b[K", vt);
        screen_text(0, 0, 1, 80, b"", screen);
        reset(None, Some(screen));
        push(b"ABC\x1b[H\x1b[@", vt);
        push(b"1", vt);
        screen_row(0, b"1ABC", screen, 80);
        reset(None, Some(screen));
        push(b"ABC\x1b[H\x1b[P", vt);
        screen_chars(0, 0, 1, 1, b"B", screen);
        screen_chars(0, 1, 1, 2, b"C", screen);
        screen_chars(0, 0, 1, 80, b"BC", screen);
        reset(None, Some(screen));
        push(b"Hello\x1b[CWorld", vt);
        screen_row(0, b"Hello World", screen, 80);
        screen_text(0, 0, 1, 80, b"48,65,6c,6c,6f,20,57,6f,72,6c,64", screen);
        reset(None, Some(screen));
        push(b"Hello\r\nWorld", vt);
        screen_chars(0, 0, 2, 80, b"Hello\nWorld", screen);
        screen_text(0, 0, 2, 80, b"48,65,6c,6c,6f,0a,57,6f,72,6c,64", screen);
        reset(None, Some(screen));
        push(b"P", vt);
        screen_row(0, b"P", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_unicode() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"\xc3\x81\xc3\xa9", vt);
        screen_row(0, b"\xc3\x81\xc3\xa9", screen, 80);
        screen_text(0, 0, 1, 80, b"c3,81,c3,a9", screen);
        screen_cell(
            0,
            0,
            b"{c1} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"0123\x1b[H", vt);
        push(b"\xef\xbc\x90", vt);
        screen_row(0, b"\xef\xbc\x9023", screen, 80);
        screen_text(0, 0, 1, 80, b"ef,bc,90,32,33", screen);
        screen_cell(
            0,
            0,
            b"{ff10} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"0123\x1b[H", vt);
        push(b"e\xcc\x81", vt);
        screen_row(0, b"e\xcc\x81123", screen, 80);
        screen_text(0, 0, 1, 80, b"65,cc,81,31,32,33", screen);
        screen_cell(
            0,
            0,
            b"{65,301} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(
            b"e\xcc\x81\xcc\x82\xcc\x83\xcc\x84\xcc\x85\xcc\x86\xcc\x87\xcc\x88\xcc\x89\xcc\x8a",
            vt,
        );
        screen_cell(0, 0, b"{65,301,302,303,304,305,306,307,308,309,30a} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)", screen);
        reset(None, Some(screen));
        push(b"e\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81", vt);
        push(b"\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81\xcc\x81", vt);
        // The cell keeps whether characters were dropped, which a mark sent to it later needs (#829).
        screen_cell(0, 0, b"{65,301,301,301,301,301,301,301,301,301,301,301,301,301,301,301} width=1 attrs={} cut fg=rgb(240,240,240) bg=rgb(0,0,0)", screen);
        reset(None, Some(screen));
        push(b"\x1b[80G\xef\xbc\x90", vt);
        screen_cell(
            0,
            79,
            b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            1,
            0,
            b"{ff10} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"\xf0\x9f\x8f\xb3\xef\xb8\x8f\xe2\x80\x8d\xf0\x9f\x8c\x88\xf0\x9f\x8f\xb3\xef\xb8\x8f\xe2\x80\x8d\xe2\x9a\xa7\xef\xb8\x8f\xf0\x9f\x8f\xb4\xe2\x80\x8d\xe2\x98\xa0\xef\xb8\x8f", vt);
        screen_cell(
            0,
            0,
            b"{1f3f3,fe0f,200d,1f308} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            2,
            b"{1f3f3,fe0f,200d,26a7,fe0f} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            4,
            b"{1f3f4,200d,2620,fe0f} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_combining_cell() {
        // A combining mark extends the character in the cell left of the cursor, or in the cell
        // under it while a wrap is pending, as the screen shows it, and is dropped when that cell
        // is empty, as libghostty-vt does (#583).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"e\x1b[m\xcc\x81Z", vt);
        screen_row(0, b"e\xcc\x81Z", screen, 80);
        reset(None, Some(screen));
        push(b"\x1b[1;79H\xef\xbc\x90\x1b[m\xcc\x81Z", vt);
        screen_cell(
            0,
            78,
            b"{ff10,301} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_row(1, b"Z", screen, 80);
        // An erased character doesn't come back.
        reset(None, Some(screen));
        push(b"e\x1b[1G\x1b[K\xcc\x81Z", vt);
        screen_row(0, b"Z", screen, 80);
        reset(None, Some(screen));
        push(b"ab\x1b[D\x1b[X\x1b[C\xcc\x81Z", vt);
        screen_row(0, b"a Z", screen, 80);
        // After a cursor move, the character left of the cursor.
        reset(None, Some(screen));
        push(b"ab\x1b[D\xcc\x81Z", vt);
        screen_row(0, b"a\xcc\x81Z", screen, 80);
        reset(None, Some(screen));
        push(b"ab\r\xcc\x81Z", vt);
        screen_row(0, b"Zb", screen, 80);
        // After the character moved, the one now left of the cursor.
        reset(None, Some(screen));
        push(b"ab\x1b[G\x1b[@\x1b[3G\xcc\x81Z", vt);
        screen_row(0, b" a\xcc\x81Z", screen, 80);
        // REP repeats the last character printed, not the one the mark joined, in the same read
        // and in a later one.
        reset(None, Some(screen));
        push(b"ab\x1b[D\xcc\x81\x1b[bZ", vt);
        screen_row(0, b"a\xcc\x81bZ", screen, 80);
        reset(None, Some(screen));
        push(b"ab\x1b[G\x1b[@\x1b[3G\xcc\x81", vt);
        push(b"\x1b[bZ", vt);
        screen_row(0, b" a\xcc\x81bZ", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_zero_width() {
        // A character that takes no column and continues no cluster is dropped: it doesn't move
        // the cursor and isn't kept, and the character after it may still continue the cluster
        // left of the cursor, as in libghostty-vt in grapheme cluster mode (#581).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        let dropped = [
            '\u{200b}',
            '\u{200e}',
            '\u{202a}',
            '\u{2060}',
            '\u{2065}',
            '\u{2066}',
            '\u{feff}',
            '\u{180e}',
            '\u{61c}',
            '\u{e0000}',
            '\u{e0001}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{115f}',
            '\u{1160}',
            '\u{1d173}',
            '\u{85}',
            '\u{9b}',
        ];
        for c in dropped {
            reset(None, Some(screen));
            push(format!("a{c}").as_bytes(), vt);
            cursor(0, 1, screen);
            push(b"Z", vt);
            screen_row(0, b"aZ", screen, 80);
            reset(None, Some(screen));
            push(format!("{c}Z").as_bytes(), vt);
            screen_row(0, b"Z", screen, 80);
        }
        // One that continues the cluster joins it, and is dropped only with nothing to join.
        for c in [
            '\u{200c}',
            '\u{200d}',
            '\u{34f}',
            '\u{17b4}',
            '\u{e0041}',
            '\u{fe0f}',
        ] {
            reset(None, Some(screen));
            push(format!("a{c}Z").as_bytes(), vt);
            screen_row(0, format!("a{c}Z").as_bytes(), screen, 80);
            reset(None, Some(screen));
            push(format!("{c}Z").as_bytes(), vt);
            screen_row(0, b"Z", screen, 80);
        }
        // The soft hyphen and a prepended character take a column.
        for c in ['\u{ad}', '\u{600}'] {
            reset(None, Some(screen));
            push(format!("a{c}").as_bytes(), vt);
            cursor(0, 2, screen);
        }
        // The character after a dropped one continues the cluster before it, in the same read and
        // in a later one, and one that doesn't is dropped too.
        reset(None, Some(screen));
        push("a\u{200b}\u{301}Z".as_bytes(), vt);
        screen_row(0, "a\u{301}Z".as_bytes(), screen, 80);
        reset(None, Some(screen));
        push("a\u{200b}".as_bytes(), vt);
        push("\u{301}Z".as_bytes(), vt);
        screen_row(0, "a\u{301}Z".as_bytes(), screen, 80);
        reset(None, Some(screen));
        push("\u{200b}\u{301}Z".as_bytes(), vt);
        screen_row(0, b"Z", screen, 80);
        // REP repeats the last character printed.
        reset(None, Some(screen));
        push("a\u{200b}\x1b[3bZ".as_bytes(), vt);
        screen_row(0, b"aaaaZ", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_long_run() {
        // A run of text longer than one `on_text()` call decodes prints as it would in shorter
        // writes: a cluster that the end of a call cuts stays in one cell (#837).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        // The first call ends between an e and its accent, the second within an emoji's ZWJ
        // sequence.
        let n = TEXT_CODEPOINTS;
        let text = format!(
            "{}e\u{301}{}\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}Z",
            "a".repeat(n - 1),
            "b".repeat(n - 3),
        );
        push(text.as_bytes(), vt);
        let at = |col: usize| ((col / 80) as i32, (col % 80) as i32);
        let (row, col) = at(n - 1);
        screen_cell(
            row,
            col,
            b"{65,301} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        let (row, col) = at(2 * n - 3);
        screen_cell(
            row,
            col,
            b"{1f3f3,fe0f,200d,1f308} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        let (row, col) = at(2 * n - 1);
        screen_cell(
            row,
            col,
            b"{5a} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_wide_split() {
        // An operation that changes only one cell of a wide character erases both, as xterm and
        // libghostty-vt do (#580). U+FF10 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        let blank = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        // Text over either half.
        reset(None, Some(screen));
        push(b"\xef\xbc\x90abc\x1b[1;2Hx", vt);
        screen_row(0, b" xabc", screen, 80);
        screen_cell(0, 0, blank, screen);
        reset(None, Some(screen));
        push(b"\xef\xbc\x90abc\x1b[Hx", vt);
        screen_row(0, b"x abc", screen, 80);
        screen_cell(
            0,
            0,
            b"{78} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // ICH on the second half, and ECH ending on the first half.
        reset(None, Some(screen));
        push(b"\xef\xbc\x90abc\x1b[1;2H\x1b[@", vt);
        screen_row(0, b"   abc", screen, 80);
        reset(None, Some(screen));
        push(b"ab\xef\xbc\x90cd\x1b[H\x1b[3X", vt);
        screen_row(0, b"    cd", screen, 80);
        // A selective erase from the second half erases an unprotected wide character and keeps a
        // protected one whole.
        reset(None, Some(screen));
        push(b"\xef\xbc\x90abc\x1b[1;2H\x1b[?K", vt);
        screen_row(0, b"", screen, 80);
        reset(None, Some(screen));
        push(b"\x1b[1\"q\xef\xbc\x90\x1b[\"qabc\x1b[1;2H\x1b[?K", vt);
        screen_row(0, b"\xef\xbc\x90", screen, 80);
        screen_cell(
            0,
            0,
            b"{ff10} width=2 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // IL with left and right margins that cross a wide character. The two blanks keep its
        // style, as in xterm's `scrollInMargins` and libghostty-vt's `rowWillBeShifted`.
        reset(None, Some(screen));
        push(
            b"aaaaaaaaa\x1b[41m\xef\xbc\x90\x1b[mb\x1b[?69h\x1b[1;10s\x1b[H\x1b[L",
            vt,
        );
        screen_row(0, b"           b", screen, 80);
        screen_row(1, b"aaaaaaaaa", screen, 80);
        let red_blank = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(204,102,102)";
        screen_cell(0, 10, red_blank, screen);
        screen_cell(1, 9, red_blank, screen);
        // DECDWL erasing the second half of the row.
        reset(None, Some(screen));
        push(b"\x1b[1;40H\xef\xbc\x90\x1b#6", vt);
        screen_cell(
            0,
            39,
            b"{} width=1 attrs={} dwl fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_cut_cluster_blanks() {
        // A blank holds no cluster, so it isn't cut, also where a cut cluster was: a wide one split
        // by a scroll between margins, or too wide for a column and repeated by REP (#829).
        // U+FF10 is 2 columns wide; 14 × U+0333 fill the cell's 31 bytes, so a 15th is cut.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        let wide = [&b"\xef\xbc\x90"[..], &b"\xcc\xb3".repeat(15)].concat();
        let blank = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        reset(None, Some(screen));
        push(&wide, vt);
        let cut = format!(
            "{{ff10{}}} width=2 attrs={{}} cut fg=rgb(240,240,240) bg=rgb(0,0,0)",
            ",333".repeat(14)
        );
        screen_cell(0, 0, cut.as_bytes(), screen);
        reset(None, Some(screen));
        push(b"aaaaaaaaa", vt);
        push(&wide, vt);
        push(b"b\x1b[?69h\x1b[1;10s\x1b[H\x1b[L", vt);
        screen_cell(0, 10, blank, screen);
        screen_cell(1, 9, blank, screen);
        reset(None, Some(screen));
        resize(5, 1, vt);
        push(&wide, vt);
        push(b"\x1b[1b", vt);
        screen_cell(0, 0, blank, screen);
        screen_cell(1, 0, blank, screen);
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_wide_wrap_skipped_cell() {
        // A wide character that doesn't fit in the last column it can use wraps and leaves that
        // column empty in the current pen and protection, as libghostty-vt's `print` does (#570).
        // U+FF10 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        let underlined = b"{} width=1 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let wide = b"{ff10} width=2 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        // At the screen's edge, over an earlier character.
        reset(None, Some(screen));
        push(b"\x1b[1;80Hx\x1b[1;80H\x1b[4m\xef\xbc\x90\x1b[m", vt);
        screen_row(0, b"", screen, 80);
        screen_cell(0, 79, underlined, screen);
        screen_cell(1, 0, wide, screen);
        // At a right margin, between other text.
        reset(None, Some(screen));
        push(b"0123456789AB\x1b[?69h\x1b[1;10s\x1b[1;10H\xef\xbc\x90", vt);
        screen_row(0, b"012345678 AB", screen, 80);
        screen_row(1, b"\xef\xbc\x90", screen, 80);
        // A variation selector widens the character in the last column.
        reset(None, Some(screen));
        push(b"\x1b[1;80H\xe2\x9d\xa4\x1b[m\xef\xb8\x8fZ", vt);
        screen_row(0, b"", screen, 80);
        screen_row(1, b"\xe2\x9d\xa4\xef\xb8\x8fZ", screen, 80);
        // A selective erase keeps the column written while DECSCA protects text.
        reset(None, Some(screen));
        push(
            b"\x1b[1;80Hx\x1b[1;80H\x1b[4m\x1b[1\"q\xef\xbc\x90\x1b[0\"q\x1b[m\x1b[?2J",
            vt,
        );
        screen_cell(0, 79, underlined, screen);
        screen_cell(1, 0, wide, screen);
        vterm_free(vt);
    }

    #[test]
    fn spec_61screen_wide_in_one_column() {
        // A wide character that can't fit between the left margin and the right limit, in a
        // terminal one column wide or a double-width line of a terminal two columns wide, takes
        // one blank column in the current pen, without skipping a column first, and the cursor
        // moves on as after any character, as in libghostty-vt's `print`. A resize then re-wraps
        // the line (#910). U+5B57 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                r: true,
                ..ScreenOpts::default()
            },
        );
        let red_blank = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(204,102,102)";
        reset(Some(state), Some(screen));
        resize(5, 1, vt);
        push(b"\x1b[41m\xe5\xad\x97\x1b[my", vt);
        screen_cell(0, 0, red_blank, screen);
        screen_row(1, b"y", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 0, state);
        resize(5, 23, vt);
        screen_row(0, b" y", screen, vt.cols());
        cursor(0, 2, state);
        // After a pending wrap, and repeated by REP; a combining mark has no character to join.
        reset(Some(state), Some(screen));
        resize(5, 1, vt);
        push(b"x\xe5\xad\x97\x1b[1b\xcc\x81z", vt);
        screen_row(0, b"x", screen, vt.cols());
        screen_row(1, b"", screen, vt.cols());
        screen_row(2, b"", screen, vt.cols());
        screen_row(3, b"z", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        lineinfo(3, false, false, true, state);
        // Without autowrap it takes the last column, also when a wrap was pending before autowrap
        // was turned off.
        for text in [&b"\x1b[?7lx\xe5\xad\x97"[..], b"x\x1b[?7l\xe5\xad\x97"] {
            reset(Some(state), Some(screen));
            resize(5, 1, vt);
            push(text, vt);
            screen_row(0, b"", screen, vt.cols());
            screen_row(1, b"", screen, vt.cols());
            cursor(0, 0, state);
        }
        // In a double-width line one column wide.
        reset(Some(state), Some(screen));
        resize(5, 2, vt);
        push(b"\x1b#6\xe5\xad\x97y", vt);
        screen_row(0, b"", screen, vt.cols());
        screen_row(1, b"y", screen, vt.cols());
        lineinfo(0, true, false, false, state);
        // A wrap that DECRC restores away from the right limit is still pending, and the row it
        // wraps to decides whether the character fits.
        reset(Some(state), Some(screen));
        resize(5, 2, vt);
        push(
            b"\x1b[2;1H\x1b#6\x1b[1;1H\x1b#6x\x1b7\x1b#5\x1b8\xe5\xad\x97",
            vt,
        );
        screen_row(0, b"x", screen, vt.cols());
        screen_row(1, b"", screen, vt.cols());
        cursor(1, 0, state);
        vterm_free(vt);
    }

    /// `t/62screen_damage.test` from libvterm 0.3.3, the version Neovim vendored; Neovim's
    /// `vterm_spec.lua` leaves it pending. libvterm's harness also prints the damaged cells from
    /// inside the damage callback, which can't read the screen here while a write holds it, so the
    /// text is checked after each step where it is still what the callback would have seen.
    #[test]
    fn spec_62screen_damage() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        want_screen_damage(true);
        // Putglyph
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        push(b"123", vt);
        expect(b"damage 0..1,0..1\ndamage 0..1,1..2\ndamage 0..1,2..3");
        screen_row(0, b"123", screen, 80);
        // Erase
        push(b"\x1b[H", vt);
        push(b"\x1b[3X", vt);
        expect(b"damage 0..1,0..3");
        // Scroll damages entire line in two chunks
        push(b"\x1b[H\x1b[5@", vt);
        expect(b"damage 0..1,5..80\ndamage 0..1,0..5");
        // Scroll down damages entire screen in two chunks
        push(b"\x1b[T", vt);
        expect(b"damage 1..25,0..80\ndamage 0..1,0..80");
        // Altscreen damages entire area. Switching screens damages the screen, and so does erasing
        // the alternate screen, which 1049 does after entering it and 1047 before leaving it (#652).
        push(b"\x1b[?1049h", vt);
        expect(b"damage 0..25,0..80\ndamage 0..25,0..80");
        push(b"\x1b[?1049l", vt);
        expect(b"damage 0..25,0..80");
        push(b"\x1b[?1047h", vt);
        expect(b"damage 0..25,0..80");
        push(b"\x1b[?1047h", vt);
        expect_nothing();
        push(b"\x1b[?1047l", vt);
        expect(b"damage 0..25,0..80\ndamage 0..25,0..80");
        // 47 switches without erasing either screen (#641).
        push(b"\x1b[?47h", vt);
        expect(b"damage 0..25,0..80");
        push(b"\x1b[?47l", vt);
        expect(b"damage 0..25,0..80");
        wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                c: false,
                m: true,
                p: false,
                r: false,
            },
        );
        // Scroll invokes moverect but not damage
        push(b"\x1b[5@", vt);
        expect(b"moverect 0..1,0..75 -> 0..1,5..80\ndamage 0..1,0..5");
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        // Merge to cells
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_CELL, screen);
        push(b"A", vt);
        expect(b"damage 0..1,0..1");
        push(b"B", vt);
        expect(b"damage 0..1,1..2");
        push(b"C", vt);
        expect(b"damage 0..1,2..3");
        screen_row(0, b"ABC", screen, 80);
        // Merge entire rows
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_ROW, screen);
        push(b"ABCDE\r\nEFGH", vt);
        expect(b"damage 0..1,0..5");
        damageflush(screen);
        expect(b"damage 1..2,0..4");
        screen_row(0, b"ABCDE", screen, 80);
        screen_row(1, b"EFGH", screen, 80);
        push(b"\x1b[3;6r\x1b[6H\x1bD", vt);
        expect(b"damage 2..5,0..80");
        damageflush(screen);
        expect(b"damage 5..6,0..80");
        // Merge entire screen
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_SCREEN, screen);
        push(b"ABCDE\r\nEFGH", vt);
        expect_nothing();
        damageflush(screen);
        expect(b"damage 0..2,0..5");
        screen_row(0, b"ABCDE", screen, 80);
        screen_row(1, b"EFGH", screen, 80);
        push(b"\x1b[3;6r\x1b[6H\x1bD", vt);
        expect_nothing();
        damageflush(screen);
        expect(b"damage 2..6,0..80");
        // Merge entire screen with moverect
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                c: false,
                m: true,
                p: false,
                r: false,
            },
        );
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_SCREEN, screen);
        push(b"ABCDE\r\nEFGH", vt);
        screen_row(0, b"ABCDE", screen, 80);
        screen_row(1, b"EFGH", screen, 80);
        push(b"\x1b[3;6r\x1b[6H\x1bD", vt);
        expect(b"damage 0..2,0..5\nmoverect 3..6,0..80 -> 2..5,0..80");
        damageflush(screen);
        expect(b"damage 5..6,0..80");
        // Merge scroll
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_SCROLL, screen);
        push(b"\x1b[H1\r\n2\r\n3", vt);
        push(b"\x1b[25H\n\n\n", vt);
        expect(b"sb_pushline 80 = 31\nsb_pushline 80 = 32\nsb_pushline 80 = 33");
        damageflush(screen);
        expect(b"moverect 3..25,0..80 -> 0..22,0..80\ndamage 0..25,0..80");
        // Merge scroll with damage
        push(b"\x1b[25H", vt);
        push(b"ABCDE\r\nEFGH\r\n", vt);
        expect(b"sb_pushline 80 =\nsb_pushline 80 =");
        damageflush(screen);
        expect(b"moverect 2..25,0..80 -> 0..23,0..80\ndamage 22..25,0..80");
        screen_row(22, b"ABCDE", screen, 80);
        screen_row(23, b"EFGH", screen, 80);
        // Merge scroll with damage past region
        push(b"\x1b[3;6r\x1b[6H1\r\n2\r\n3\r\n4\r\n5", vt);
        expect_nothing();
        damageflush(screen);
        expect(b"damage 2..6,0..80");
        screen_row(2, b"2", screen, 80);
        screen_row(3, b"3", screen, 80);
        screen_row(4, b"4", screen, 80);
        screen_row(5, b"5", screen, 80);
        // Damage entirely outside scroll region
        push(b"\x1b[HABC\x1b[3;6r\x1b[6H\r\n6", vt);
        expect(b"damage 0..1,0..3");
        screen_row(0, b"ABC", screen, 80);
        damageflush(screen);
        expect(b"moverect 3..6,0..80 -> 2..5,0..80\ndamage 5..6,0..80");
        screen_row(5, b"6", screen, 80);
        // Damage overlapping scroll region
        push(b"\x1b[H\x1b[2J", vt);
        damageflush(screen);
        expect(b"damage 0..25,0..80");
        push(b"\x1b[HABCD\r\nEFGH\r\nIJKL\x1b[2;5r\x1b[5H\r\nMNOP", vt);
        expect_nothing();
        damageflush(screen);
        // libvterm's test asks whether the damage should cover the rows the scroll moved.
        expect(b"moverect 2..5,0..80 -> 1..4,0..80\ndamage 0..5,0..80");
        screen_row(0, b"ABCD", screen, 80);
        screen_row(1, b"IJKL", screen, 80);
        // Merge scroll*2 with damage
        reset(None, Some(screen));
        expect(b"damage 0..25,0..80");
        damagemerge(VTERM_DAMAGE_SCROLL, screen);
        push(b"\x1b[25H\r\nABCDE\x08\x08\x08\x1b[2P\r\n", vt);
        expect(
            b"sb_pushline 80 =\n\
              moverect 1..25,0..80 -> 0..24,0..80\n\
              damage 24..25,0..80\n\
              moverect 24..25,4..80 -> 24..25,2..78\n\
              damage 24..25,78..80\n\
              sb_pushline 80 =",
        );
        damageflush(screen);
        expect(b"moverect 1..25,0..80 -> 0..24,0..80\ndamage 24..25,0..80");
        screen_row(23, b"ABE", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_63screen_resize() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(Some(state), Some(screen));
        resize(25, 80, vt);
        push(b"AB\r\nCD", vt);
        screen_chars(0, 0, 1, 80, b"AB", screen);
        screen_chars(1, 0, 2, 80, b"CD", screen);
        resize(25, 100, vt);
        screen_chars(0, 0, 1, 100, b"AB", screen);
        screen_chars(1, 0, 2, 100, b"CD", screen);
        reset(Some(state), Some(screen));
        resize(25, 80, vt);
        push(b"AB\x1b[79GCD", vt);
        screen_chars(0, 0, 1, 2, b"AB", screen);
        screen_chars(0, 78, 1, 80, b"CD", screen);
        resize(25, 100, vt);
        screen_chars(0, 0, 1, 2, b"AB", screen);
        screen_chars(0, 78, 1, 80, b"CD", screen);
        push(b"E", vt);
        screen_chars(0, 78, 1, 81, b"CDE", screen);
        reset(Some(state), Some(screen));
        resize(25, 80, vt);
        push(b"Top\x1b[10HLine 10", vt);
        screen_row(0, b"Top", screen, 80);
        screen_row(9, b"Line 10", screen, 80);
        cursor(9, 7, state);
        resize(20, 80, vt);
        screen_row(0, b"Top", screen, 80);
        screen_row(9, b"Line 10", screen, 80);
        cursor(9, 7, state);
        reset(Some(state), Some(screen));
        resize(25, 80, vt);
        push(b"Top\x1b[25HLine 25\x1b[15H", vt);
        screen_row(0, b"Top", screen, 80);
        screen_row(24, b"Line 25", screen, 80);
        cursor(14, 0, state);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        resize(20, 80, vt);
        expect(b"sb_pushline 80 = 54 6f 70\nsb_pushline 80 =\nsb_pushline 80 =\nsb_pushline 80 =\nsb_pushline 80 =");
        screen_row(19, b"Line 25", screen, 80);
        cursor(9, 0, state);
        reset(Some(state), Some(screen));
        let _ = wantscreen(vt, ScreenOpts::default());
        resize(25, 80, vt);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        push(b"\x1b[24HLine 24\r\nLine 25\r\n", vt);
        expect(b"sb_pushline 80 =");
        screen_row(23, b"Line 25", screen, 80);
        cursor(24, 0, state);
        resize(24, 80, vt);
        expect(b"sb_pushline 80 =");
        screen_row(22, b"Line 25", screen, 80);
        cursor(23, 0, state);
        reset(Some(state), Some(screen));
        let _ = wantscreen(vt, ScreenOpts::default());
        resize(25, 80, vt);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        push(b"\x1b[24HLine 24\r\nLine 25\x1b[H", vt);
        cursor(0, 0, state);
        resize(20, 80, vt);
        expect(b"sb_pushline 80 =\nsb_pushline 80 =\nsb_pushline 80 =\nsb_pushline 80 =\nsb_pushline 80 =");
        cursor(0, 0, state);
        reset(Some(state), Some(screen));
        // A taller screen takes lines back from history only with the cursor on the bottom row;
        // otherwise it adds blank rows at the bottom, as libghostty-vt's `resizeWithoutReflow`
        // does (#760).
        let _ = screen;
        let screen = wantscreen(vt, ScreenOpts::default());
        resize(25, 80, vt);
        push(b"Line 1\x1b[25HBottom\x1b[15H", vt);
        screen_row(0, b"Line 1", screen, 80);
        screen_row(24, b"Bottom", screen, 80);
        cursor(14, 0, state);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        resize(30, 80, vt);
        expect_nothing();
        screen_row(0, b"Line 1", screen, 80);
        screen_row(24, b"Bottom", screen, 80);
        screen_row(29, b"", screen, 80);
        cursor(14, 0, state);
        reset(Some(state), Some(screen));
        let _ = screen;
        let screen = wantscreen(vt, ScreenOpts::default());
        resize(25, 80, vt);
        push(b"Line 1\x1b[25HBottom", vt);
        cursor(24, 6, state);
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: true,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        resize(30, 80, vt);
        expect(b"sb_popline 80\nsb_popline 80\nsb_popline 80\nsb_popline 80\nsb_popline 80");
        screen_row(0, b"ABCDE", screen, 80);
        screen_row(5, b"Line 1", screen, 80);
        screen_row(29, b"Bottom", screen, 80);
        cursor(29, 6, state);
        let _ = screen;
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(Some(state), Some(screen));
        let _ = screen;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: false,
                c: false,
                m: false,
                p: false,
                r: false,
            },
        );
        resize(25, 80, vt);
        push(b"Main screen\x1b[?1049h\x1b[HAlt screen", vt);
        resize(30, 80, vt);
        screen_row(0, b"Alt screen", screen, 80);
        push(b"\x1b[?1049l", vt);
        screen_row(0, b"Main screen", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_64screen_pen() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"A", vt);
        screen_cell(
            0,
            0,
            b"{41} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[1mB", vt);
        screen_cell(
            0,
            1,
            b"{42} width=1 attrs={B} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[3mC", vt);
        screen_cell(
            0,
            2,
            b"{43} width=1 attrs={BI} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[4mD", vt);
        screen_cell(
            0,
            3,
            b"{44} width=1 attrs={BU1I} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[mE", vt);
        screen_cell(
            0,
            4,
            b"{45} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // Nero draws no alternate font, so SGR 11 is ignored (#773).
        push(b"\x1b[11mF\x1b[m", vt);
        screen_cell(
            0,
            5,
            b"{46} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[31mG\x1b[m", vt);
        screen_cell(
            0,
            6,
            b"{47} width=1 attrs={} fg=rgb(204,102,102) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[42mH\x1b[m", vt);
        screen_cell(
            0,
            7,
            b"{48} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(181,189,104)",
            screen,
        );
        // Nero draws neither superscript nor subscript, so SGR 73 and 74 are ignored (#773).
        push(b"x\x1b[74m0\x1b[73m2\x1b[m", vt);
        screen_cell(
            0,
            8,
            b"{78} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            9,
            b"{30} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            10,
            b"{32} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[2mI\x1b[m", vt);
        screen_cell(
            0,
            11,
            b"{49} width=1 attrs={D} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[53mJ\x1b[m", vt);
        screen_cell(
            0,
            12,
            b"{4a} width=1 attrs={O} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // Dotted and dashed underlines reach the screen cell (#615).
        push(b"\x1b[4:4mK\x1b[4:5mL\x1b[m", vt);
        screen_cell(
            0,
            13,
            b"{4b} width=1 attrs={U4} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            14,
            b"{4c} width=1 attrs={U5} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // The underline color, in both forms; with semicolons its parameters aren't attributes
        // (#614).
        push(b"\x1b[4;58;5;196mM\x1b[m\x1b[4;58:2::255:0:1mN\x1b[m", vt);
        screen_cell(
            0,
            15,
            b"{4d} width=1 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0) ul=idx(196)",
            screen,
        );
        screen_cell(
            0,
            16,
            b"{4e} width=1 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0) ul=rgb(255,0,1)",
            screen,
        );
        push(b"\x1b[1;58;2;255;0;0mO\x1b[m\x1b[58;5;100mP\x1b[m", vt);
        screen_cell(
            0,
            17,
            b"{4f} width=1 attrs={B} fg=rgb(240,240,240) bg=rgb(0,0,0) ul=rgb(255,0,0)",
            screen,
        );
        screen_cell(
            0,
            18,
            b"{50} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0) ul=idx(100)",
            screen,
        );
        // SGR 59 and SGR 0 remove it, and DECSC saves it.
        push(b"\x1b[4;58;5;1;59mQ\x1b[58;5;1m\x1b[0;4mR\x1b[m", vt);
        screen_cell(
            0,
            19,
            b"{51} width=1 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            20,
            b"{52} width=1 attrs={U1} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[58;5;2m\x1b7\x1b[59m\x1b8S\x1b[m", vt);
        screen_cell(
            0,
            21,
            b"{53} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0) ul=idx(2)",
            screen,
        );
        push(b"\x1b[H\x1b[7;33;44m\x1b[K", vt);
        screen_cell(
            0,
            0,
            b"{} width=1 attrs={} fg=rgb(240,198,116) bg=rgb(129,162,190)",
            screen,
        );
        screen_cell(
            0,
            79,
            b"{} width=1 attrs={} fg=rgb(240,198,116) bg=rgb(129,162,190)",
            screen,
        );
        push(b"R\x1b[?5h", vt);
        screen_cell(
            0,
            0,
            b"{52} width=1 attrs={} fg=rgb(240,198,116) bg=rgb(129,162,190)",
            screen,
        );
        screen_cell(
            1,
            0,
            b"{} width=1 attrs={R} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b[?5$p", vt);
        expect_output(b"\x1b[?5;1$y");
        push(b"\x1b[?5l", vt);
        screen_cell(
            0,
            0,
            b"{52} width=1 attrs={R} fg=rgb(240,198,116) bg=rgb(129,162,190)",
            screen,
        );
        screen_cell(
            1,
            0,
            b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        // RIS turns reverse video off (#554).
        push(b"\x1b[?5h\x1bc\x1b[?5$p", vt);
        expect_output(b"\x1b[?5;2$y");
        screen_cell(
            1,
            0,
            b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"ABC\x1b[31mDEF\x1b[m", vt);
        screen_cell(
            0,
            0,
            b"{41} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            0,
            3,
            b"{44} width=1 attrs={} fg=rgb(204,102,102) bg=rgb(0,0,0)",
            screen,
        );
        vterm_free(vt);
    }

    /// OSC 4 and OSC 104 set, query and reset the 256-color palette, as libghostty-vt does. A
    /// cell's palette color is looked up when the cell is read (#561).
    #[test]
    fn spec_64screen_pen_palette() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        let fg = |col: i32, expected: &[u8]| {
            let mut cell = format!("{{{:x}}} width=1 attrs={{}} fg=", 0x41 + col).into_bytes();
            cell.extend_from_slice(expected);
            cell.extend_from_slice(b" bg=rgb(0,0,0)");
            screen_cell(0, col, &cell, screen);
        };
        let set_default = |index: i32, [r, g, b]: [u8; 3]| {
            TEST_VT.with_borrow_mut(|vt| {
                let state = vt.as_mut().unwrap().state_mut();
                let color = VTermColor {
                    bytes: [0, r, g, b],
                };
                crate::vterm::pen::vterm_state_set_palette_color(state, index, &color);
            });
        };

        push(b"\x1b[31mA\x1b[38;5;196mB\x1b[38;5;244mC\x1b[m", vt);
        fg(0, b"rgb(204,102,102)");
        fg(1, b"rgb(255,0,0)");
        fg(2, b"rgb(128,128,128)");
        push(b"\x1b]4;1;rgb:12/34/56;196;#010203;244;yellow\x1b\\", vt);
        expect_nothing();
        fg(0, b"rgb(18,52,86)");
        fg(1, b"rgb(1,2,3)");
        fg(2, b"rgb(255,255,0)");

        // The replies to the queries of a string go out together, ended as the string was.
        push(b"\x1b]4;1;?;2;?\x07", vt);
        expect_output(b"\x1b]4;1;rgb:1212/3434/5656\x07\x1b]4;2;rgb:b5b5/bdbd/6868\x07");
        push(b"\x1b]4;2;red;2;?\x1b\\", vt);
        expect_output(b"\x1b]4;2;rgb:ffff/0000/0000\x1b\\");
        // Special colors (256 to 260) do nothing, and the list goes on after them.
        push(b"\x1b]4;256;red;3;blue;256;?;3;?\x07", vt);
        expect_output(b"\x1b]4;3;rgb:0000/0000/ffff\x07");
        // The list stops at an invalid color.
        push(b"\x1b]4;3;red;3;bogus;3;green\x07\x1b]4;3;?\x07", vt);
        expect_output(b"\x1b]4;3;rgb:ffff/0000/0000\x07");

        // OSC 104 restores a color, or every color without a valid index.
        push(b"\x1b]104;1\x07", vt);
        fg(0, b"rgb(204,102,102)");
        fg(1, b"rgb(1,2,3)");
        push(b"\x1b]104\x07", vt);
        fg(1, b"rgb(255,0,0)");
        fg(2, b"rgb(128,128,128)");
        push(b"\x1b]4;2;?;3;?\x07", vt);
        expect_output(b"\x1b]4;2;rgb:b5b5/bdbd/6868\x07\x1b]4;3;rgb:f0f0/c6c6/7474\x07");

        // A string can arrive in pieces.
        push(b"\x1b]4;1;rgb:ab/", vt);
        push(b"cd/ef\x1b\\", vt);
        fg(0, b"rgb(171,205,239)");
        // A string longer than `MAX_PALETTE_STRING_LEN` is ignored.
        let long_osc = |len: usize, spec: &[u8]| {
            let mut osc = b"\x1b]4;1;".to_vec();
            osc.resize(osc.len() + len - b"1;".len() - spec.len(), b' ');
            osc.extend_from_slice(spec);
            osc.extend_from_slice(b"\x1b\\");
            osc
        };
        push(&long_osc(MAX_PALETTE_STRING_LEN, b"red"), vt);
        fg(0, b"rgb(255,0,0)");
        push(&long_osc(MAX_PALETTE_STRING_LEN + 1, b"blue"), vt);
        fg(0, b"rgb(255,0,0)");
        let osc = long_osc(MAX_PALETTE_STRING_LEN + 1, b"blue");
        push(&osc[..1000], vt);
        push(&osc[1000..], vt);
        fg(0, b"rgb(255,0,0)");
        let osc = long_osc(MAX_PALETTE_STRING_LEN, b"blue");
        push(&osc[..1000], vt);
        push(&osc[1000..], vt);
        fg(0, b"rgb(0,0,255)");
        // A string that sets and queries the whole palette, which xterm and kitty accept, is
        // applied (#815): this one has 4,251 bytes after `4;`.
        let mut osc = b"\x1b]4;".to_vec();
        for i in 0..=255 {
            osc.extend_from_slice(format!("{i};rgb:{i:02x}/00/00;").as_bytes());
        }
        osc.extend_from_slice(b"1;?;255;?\x07");
        push(&osc, vt);
        expect_output(b"\x1b]4;1;rgb:0101/0000/0000\x07\x1b]4;255;rgb:ffff/0000/0000\x07");
        push(b"\x1b]104\x07\x1b]4;1;blue\x07", vt);
        // A string that CAN or ESC cancels changes nothing, and the next string doesn't keep its
        // text.
        push(b"\x1b]4;1;re\x1b[m", vt);
        push(b"\x1b]4;1;bl", vt);
        push(b"\x18", vt);
        push(b"\x1b]4;1;?\x07", vt);
        expect_output(b"\x1b]4;1;rgb:0000/0000/ffff\x07");
        push(b"\x1b]4;1;r", vt);
        push(b"ed\x07", vt);
        fg(0, b"rgb(255,0,0)");

        // DECSTR and RIS undo OSC 4.
        push(b"\x1b]4;1;red\x07\x1b[!p", vt);
        fg(0, b"rgb(204,102,102)");

        // `g:terminal_color_N` sets the default, which OSC 104, DECSTR and RIS restore. It
        // doesn't replace a color that OSC 4 set.
        set_default(1, [1, 2, 3]);
        fg(0, b"rgb(1,2,3)");
        push(b"\x1b]4;2;red\x07", vt);
        set_default(2, [4, 5, 6]);
        push(b"\x1b]4;2;?\x07", vt);
        expect_output(b"\x1b]4;2;rgb:ffff/0000/0000\x07");
        push(b"\x1b]104;2\x07\x1b]4;2;?\x07", vt);
        expect_output(b"\x1b]4;2;rgb:0404/0505/0606\x07");
        push(b"\x1b]4;1;red\x07\x1bc\x1b]4;1;?\x07", vt);
        expect_output(b"\x1b]4;1;rgb:0101/0202/0303\x07");
        vterm_free(vt);
    }

    #[test]
    fn spec_65screen_protect() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"A\x1b[1\"qB\x1b[\"qC", vt);
        screen_row(0, b"ABC", screen, 80);
        push(b"\x1b[G\x1b[?J", vt);
        screen_row(0, b" B", screen, 80);
        reset(None, Some(screen));
        push(b"A\x1b[1\"qB\x1b[\"qC", vt);
        screen_row(0, b"ABC", screen, 80);
        vterm_free(vt);
    }

    /// Everything that writing text can change: both screens' cells, every row's line info, the
    /// cursor and its pending wrap.
    type ScreenSnapshot = (Vec<(u32, ScreenPen)>, Vec<u32>, (i32, i32), i32);

    fn snapshot_after(merge: VTermDamageSize, input: &[u8]) -> ScreenSnapshot {
        clear_test_output();
        let vt = init();
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                ..ScreenOpts::default()
            },
        );
        damagemerge(merge, screen);
        reset(None, Some(screen));
        push(input, vt);
        let snapshot = TEST_VT.with_borrow(|vt| {
            let vt = vt.as_ref().unwrap();
            let state = vt.state_ref();
            let cells = vt
                .screen_ref()
                .buffers
                .iter()
                .flat_map(|buf| buf.rows())
                .flatten()
                .map(|cell| (cell.schar, cell.pen))
                .collect();
            let lineinfos = state
                .lineinfos
                .borrow()
                .iter()
                .flatten()
                .map(|info| info.flags)
                .collect();
            (
                cells,
                lineinfos,
                (state.pos.row, state.pos.col),
                state.at_phantom,
            )
        });
        vterm_free(vt);
        snapshot
    }

    /// With damage merged into rectangles, as `:terminal` merges it, the screen writes a run of
    /// printable ASCII at once; with damage per cell, one `putglyph` call per character writes it.
    /// Both leave the same screen, including where the run meets a wide character, a spacer head,
    /// a margin or the right edge (#880).
    #[test]
    fn ascii_run_writes_what_putglyph_writes() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let long = "abcdefghij".repeat(25);
        let cases = [
            "line one\r\nline two, a little longer\r\n".to_string(),
            long.clone(),
            format!("{long}\r\n").repeat(12),
            // Runs that start on, end before or cover the second half of a wide character.
            "\u{3042}\u{3044}\u{3046}\x1b[1;2Hxyz".to_string(),
            "\u{3042}bcd\x1b[1;2Hxyz".to_string(),
            "a\u{3042}\x1b[1;1Hxyz".to_string(),
            "\u{3042}\u{3044}\u{3046}\x1b[1;1Hxyzw".to_string(),
            "abc\u{3042}\x1b[1;1Hxyz".to_string(),
            "\x1b[1;6H\u{3042}\x1b[1;1H0123456789".to_string(),
            "\x1b[1;79H\u{3042}\x1b[1;76Hxyzw".to_string(),
            // A wide character that doesn't fit leaves a spacer head, which text at the edge
            // clears.
            "\x1b[1;80H\u{3042}\x1b[1;76Hxyzw".to_string(),
            "\x1b[1;80Hab".to_string(),
            "\x1b[1\"qabc\x1b[0\"qdef\x1b[1;2H\x1b[?Jxy".to_string(),
            format!("\x1b#6{long}"),
            "\x1b#3top half\r\n\x1b#4bottom half".to_string(),
            "\x1b[?69h\x1b[5;10s\x1b[1;5Habcdefghijkl".to_string(),
            "\x1b[?69h\x1b[5;10s\x1b[1;20Habcdefghijkl".to_string(),
            "\x1b[4habcdef\x1b[1;1Hxyz".to_string(),
            format!("\x1b[?7l{long}"),
            "\x1b[?1049halternate screen\x1b[?1049lprimary".to_string(),
            "ab\x1b[31mcd\x1b[1;4;7mef\x1b[0mgh".to_string(),
            "abc\x1b[3bxyz".to_string(),
            "abc\u{301}def".to_string(),
            "\x1b[2;4r\x1b[4;1Habc\r\ndef\r\nghi\r\njkl".to_string(),
            "\x1b]8;;http://example.com\x1b\\link text\x1b]8;;\x1b\\ after".to_string(),
            "\x1b(0lqqk\x1b(Bqq".to_string(),
            "\t\tabc\tdef".to_string(),
        ];
        // A wide character at each column of a long run and the cell after it, which the run's
        // check finds without a branch per cell (#897).
        let wide_under_long_runs = [1, 4].into_iter().flat_map(|start| {
            let run = &long[..40];
            (1..=46).map(move |col| format!("\x1b[1;{col}H\u{3042}\x1b[1;{start}H{run}"))
        });
        for input in cases.into_iter().chain(wide_under_long_runs) {
            let per_char = snapshot_after(VTERM_DAMAGE_CELL, input.as_bytes());
            for merge in [VTERM_DAMAGE_SCREEN, VTERM_DAMAGE_SCROLL] {
                assert!(
                    snapshot_after(merge, input.as_bytes()) == per_char,
                    "damage merge {merge} differs for {input:?}"
                );
            }
        }
    }

    /// Line feeds, IL, DL, RI and SD in a scroll region move whole rows, which the screen reorders
    /// instead of copying their cells; SU between left and right margins then copies the cells of
    /// the reordered rows, history gets the rows that leave the top, and a resize reads the rows in
    /// their order (#882).
    #[test]
    fn scrolls_that_reorder_rows_keep_each_row() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(
            vt,
            ScreenOpts {
                b: true,
                ..ScreenOpts::default()
            },
        );
        resize(5, 10, vt);
        reset(None, Some(screen));
        expect_nothing();
        let rows = |expected: [&[u8]; 5], cols: i32| {
            for (row, text) in expected.into_iter().enumerate() {
                screen_row(row as i32, text, screen, cols);
            }
        };

        push(
            b"AAAAAAAAAA\r\nBBBBBBBBBB\r\nCCCCCCCCCC\r\nDDDDDDDDDD\r\nEEEEEEEEEE",
            vt,
        );
        push(b"\r\nFFFFFFFFFF\r\nGGGGGGGGGG", vt);
        expect(
            b"sb_pushline 10 = 41 41 41 41 41 41 41 41 41 41\n\
              sb_pushline 10 = 42 42 42 42 42 42 42 42 42 42",
        );
        rows(
            [
                b"CCCCCCCCCC",
                b"DDDDDDDDDD",
                b"EEEEEEEEEE",
                b"FFFFFFFFFF",
                b"GGGGGGGGGG",
            ],
            10,
        );
        push(b"\x1b[?69h\x1b[3;6s\x1b[S\x1b[?69l", vt);
        expect_nothing();
        rows(
            [
                b"CCDDDDCCCC",
                b"DDEEEEDDDD",
                b"EEFFFFEEEE",
                b"FFGGGGFFFF",
                b"GG    GGGG",
            ],
            10,
        );
        push(b"\x1b[2;1H\x1b[L", vt);
        expect_nothing();
        rows(
            [
                b"CCDDDDCCCC",
                b"",
                b"DDEEEEDDDD",
                b"EEFFFFEEEE",
                b"FFGGGGFFFF",
            ],
            10,
        );
        push(b"HHHHHHHHHH\x1b[1;1H\x1b[M", vt);
        expect(b"sb_pushline 10 = 43 43 44 44 44 44 43 43 43 43");
        rows(
            [
                b"HHHHHHHHHH",
                b"DDEEEEDDDD",
                b"EEFFFFEEEE",
                b"FFGGGGFFFF",
                b"",
            ],
            10,
        );
        push(b"\x1b[1;1H\x1bM", vt);
        expect_nothing();
        rows(
            [
                b"",
                b"HHHHHHHHHH",
                b"DDEEEEDDDD",
                b"EEFFFFEEEE",
                b"FFGGGGFFFF",
            ],
            10,
        );
        push(b"\x1b[2;4r\x1b[T\x1b[r", vt);
        expect_nothing();
        rows([b"", b"", b"HHHHHHHHHH", b"DDEEEEDDDD", b"FFGGGGFFFF"], 10);
        resize(5, 12, vt);
        expect_nothing();
        rows([b"", b"", b"HHHHHHHHHH", b"DDEEEEDDDD", b"FFGGGGFFFF"], 12);
        push(b"\x1b[5;1H\r\nI", vt);
        expect(b"sb_pushline 12 =");
        rows([b"", b"HHHHHHHHHH", b"DDEEEEDDDD", b"FFGGGGFFFF", b"I"], 12);
        vterm_free(vt);
    }

    /// DECALN resets the cursor, the margins, origin mode, soft wraps, prompt marks, line widths, the
    /// attributes other than the colors and the protection of the `E`s, as libghostty-vt's `decaln`
    /// and DEC STD 070 do (#755).
    #[test]
    fn spec_65screen_decaln() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, ScreenOpts::default());
        let row_with = |col: usize, text: &[u8]| {
            let mut row = vec![b'E'; 80];
            row[col..col + text.len()].copy_from_slice(text);
            row
        };
        let cell = |row: i32, col: i32| {
            let mut cell = VTermScreenCell::default();
            TEST_VT.with_borrow(|vt| {
                let screen = vt.as_ref().unwrap().screen_ref();
                vterm_screen_get_cell(screen, VTermPos { row, col }, &mut cell);
            });
            cell
        };

        // The cursor goes home, and a pending wrap ends.
        reset(Some(state), Some(screen));
        push(&[b'x'; 80], vt);
        push(b"\x1b#8", vt);
        cursor(0, 0, state);
        push(b"Z", vt);
        screen_row(0, &row_with(0, b"Z"), screen, 80);
        screen_row(1, &row_with(0, b""), screen, 80);
        cursor(0, 1, state);

        // The scroll region becomes the whole screen: a line feed on row 4 moves the cursor down,
        // and a reverse index on row 2 moves it up.
        reset(Some(state), Some(screen));
        push(b"\x1b[2;4r\x1b#8\x1b[4;1H\nZ", vt);
        screen_row(3, &row_with(0, b""), screen, 80);
        screen_row(4, &row_with(0, b"Z"), screen, 80);
        reset(Some(state), Some(screen));
        push(b"\x1b[2;4r\x1b#8\x1b[2;1H\x1bMZ", vt);
        screen_row(0, &row_with(0, b"Z"), screen, 80);
        screen_row(1, &row_with(0, b""), screen, 80);

        // Origin mode is off, also for a scroll region set after DECALN.
        reset(Some(state), Some(screen));
        push(b"\x1b[2;4r\x1b[?6h\x1b#8\x1b[1;1HZ", vt);
        screen_row(0, &row_with(0, b"Z"), screen, 80);
        reset(Some(state), Some(screen));
        push(b"\x1b[?6h\x1b#8\x1b[2;4r\x1b[1;1HZ", vt);
        screen_row(0, &row_with(0, b"Z"), screen, 80);

        // The left and right margins become the whole width; DECLRMM stays set.
        reset(Some(state), Some(screen));
        push(b"\x1b[?69h\x1b[5;10s\x1b#8\x1b[1;9Habcd", vt);
        screen_row(0, &row_with(8, b"abcd"), screen, 80);
        push(b"\rZ", vt);
        screen_row(0, &row_with(0, b"ZEEEEEEEabcd"), screen, 80);
        push(b"\x1b[3;6s\x1b[2;5H123", vt);
        screen_row(1, &row_with(4, b"12"), screen, 80);
        screen_row(2, &row_with(2, b"3"), screen, 80);

        // The `E`s are unprotected, so DECSED erases them; DECSCA stays for the text after them.
        reset(Some(state), Some(screen));
        push(b"\x1b[1\"q\x1b#8\x1b[HZ\x1b[?2J", vt);
        screen_row(0, b"Z", screen, 80);
        screen_row(1, b"", screen, 80);

        // Only the colors stay, for the `E`s and the text after them. The foreground is a direct
        // color, which `wantstate`'s bold-is-bright option doesn't change.
        reset(Some(state), Some(screen));
        push(
            b"\x1b[1;2;3;4;5;7;8;9;53;58:5:2;38;2;10;20;30;42m\x1b#8",
            vt,
        );
        let plain = b"width=1 attrs={} fg=rgb(10,20,30) bg=rgb(181,189,104)";
        screen_cell(0, 0, &[b"{45} ".as_slice(), plain].concat(), screen);
        push(b"Z", vt);
        screen_cell(0, 0, &[b"{5a} ".as_slice(), plain].concat(), screen);
        for col in 0..2 {
            let attrs = cell(0, col).attrs;
            assert_eq!((attrs.conceal(), attrs.strike()), (0, 0));
        }

        // The `E`s have no hyperlink; the text after them has it.
        reset(Some(state), Some(screen));
        TEST_VT.with_borrow_mut(|vt| {
            let state = vt.as_mut().unwrap().state_mut();
            let mut uri = VTermValue::Number(7);
            vterm_state_set_penattr(state, VTERM_ATTR_URI, VTERM_VALUETYPE_INT, &mut uri);
        });
        push(b"\x1b#8\x1b[2;1HZ", vt);
        assert_eq!((cell(0, 0).uri, cell(1, 1).uri, cell(1, 0).uri), (0, 0, 7));

        // Double-width and double-height rows become single width.
        let info = |row| {
            TEST_VT
                .with_borrow(|vt| vterm_state_get_lineinfo(vt.as_ref().unwrap().state_ref(), row))
        };
        reset(Some(state), Some(screen));
        push(b"\x1b#6\x1b[2;1H\x1b#3\x1b[3;1H\x1b#4", vt);
        let sizes = |row| (info(row).doublewidth(), info(row).doubleheight());
        assert_eq!((sizes(0), sizes(1), sizes(2)), ((1, 0), (1, 1), (1, 2)));
        push(b"\x1b#8", vt);
        for row in 0..3 {
            assert_eq!(sizes(row), (0, 0));
            screen_row(row, &row_with(0, b""), screen, 80);
        }

        // Soft wraps end, including a wide character's skipped column.
        reset(Some(state), Some(screen));
        push(&[b'x'; 100], vt);
        push(&[[b'y'; 59].as_slice(), "\u{3042}".as_bytes()].concat(), vt);
        let wraps = |row| (info(row).continuation(), info(row).spacer_head());
        assert_eq!(
            (wraps(0), wraps(1), wraps(2)),
            ((false, false), (true, true), (true, false))
        );
        push(b"\x1b#8", vt);
        for row in 0..3 {
            assert_eq!(wraps(row), (false, false));
        }

        // Prompt marks end (#690).
        reset(Some(state), Some(screen));
        push(b"\x1b[2;1H\x1b]133;A\x1b\\", vt);
        prompt_marks(
            &[PromptMark::None, PromptMark::Prompt, PromptMark::None],
            state,
        );
        push(b"\x1b#8", vt);
        prompt_marks(&[PromptMark::None; 3], state);

        // The screen learns the cursor's new position.
        let _screen = wantscreen(
            vt,
            ScreenOpts {
                c: true,
                ..ScreenOpts::default()
            },
        );
        push(b"\x1b[3;5H", vt);
        clear_test_output();
        push(b"\x1b#8", vt);
        expect(b"movecursor 0,0");

        // On a 1-column screen, the cursor is already home: its pending wrap ends too.
        resize(3, 1, vt);
        reset(Some(state), Some(screen));
        push(b"x\x1b#8Z", vt);
        screen_row(0, b"Z", screen, 1);
        screen_row(1, b"E", screen, 1);
        cursor(0, 0, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_66screen_extent() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"AB\x1b[1mCD\x1b[mE", vt);
        screen_attrs_extent(0, 0, b"0,0-1,1", screen);
        screen_attrs_extent(0, 1, b"0,0-1,1", screen);
        screen_attrs_extent(0, 2, b"0,2-1,3", screen);
        screen_attrs_extent(0, 3, b"0,2-1,3", screen);
        screen_attrs_extent(0, 4, b"0,4-1,79", screen);
        vterm_free(vt);
    }

    #[test]
    fn spec_67screen_dbl_wh() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        reset(None, Some(screen));
        push(b"\x1b#5", vt);
        push(b"abcde", vt);
        screen_cell(
            0,
            0,
            b"{61} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"\x1b#6", vt);
        push(b"abcde", vt);
        screen_cell(
            0,
            0,
            b"{61} width=1 attrs={} dwl fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"\x1b#3", vt);
        push(b"abcde", vt);
        push(b"\r\n\x1b#4", vt);
        push(b"abcde", vt);
        screen_cell(
            0,
            0,
            b"{61} width=1 attrs={} dwl dhl-top fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            1,
            0,
            b"{61} width=1 attrs={} dwl dhl-bottom fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"abcde", vt);
        screen_cell(
            0,
            0,
            b"{61} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        push(b"\x1b#6", vt);
        screen_cell(
            0,
            0,
            b"{61} width=1 attrs={} dwl fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        reset(None, Some(screen));
        push(b"\x1b[25H\x1b#6Final\r\n", vt);
        screen_cell(
            23,
            0,
            b"{46} width=1 attrs={} dwl fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_cell(
            24,
            0,
            b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        vterm_free(vt);
    }

    /// A cell that EL or ECH erases on a double-width or double-height line keeps the line's
    /// width and height, which the erase writes into each blank cell (#884).
    #[test]
    fn erase_keeps_line_size() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"\x1b#3abcde\r\n\x1b#4abcde\r\n\x1b#6abcde", vt);
        push(b"\x1b[1;3H\x1b[K\x1b[2;2H\x1b[2X\x1b[3;4H\x1b[1K", vt);
        let fg_bg = "fg=rgb(240,240,240) bg=rgb(0,0,0)";
        for (row, col, size) in [
            (0, 2, "dwl dhl-top"),
            (0, 30, "dwl dhl-top"),
            (1, 1, "dwl dhl-bottom"),
            (1, 2, "dwl dhl-bottom"),
            (2, 0, "dwl"),
            (2, 3, "dwl"),
        ] {
            let expected = format!("{{}} width=1 attrs={{}} {size} {fg_bg}");
            screen_cell(row, col, expected.as_bytes(), screen);
        }
        screen_cell(
            1,
            3,
            format!("{{64}} width=1 attrs={{}} dwl dhl-bottom {fg_bg}").as_bytes(),
            screen,
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_68screen_termprops() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: false,
                c: false,
                m: false,
                p: true,
                r: false,
            },
        );
        reset(None, Some(screen));
        expect(b"settermprop 1 true\nsettermprop 2 true\nsettermprop 7 1");
        push(b"\x1b[?25h", vt);
        expect(b"settermprop 1 true");
        push(b"\x1b[?25l", vt);
        expect(b"settermprop 1 false");
        push(b"\x1b]2;Here is my title\x07", vt);
        expect(b"settermprop 4 [\"Here is my title\"]");
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_pushline() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: false,
                c: false,
                m: false,
                p: false,
                r: true,
            },
        );
        reset(Some(state), Some(screen));
        reset(Some(state), Some(screen));
        push(b"AAAAAAAAAAAA", vt);
        screen_row(0, b"AAAAAAAAAA", screen, vt.cols());
        screen_row(1, b"AA", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 2, state);
        resize(5, 15, vt);
        screen_row(0, b"AAAAAAAAAAAA", screen, vt.cols());
        lineinfo(1, false, false, false, state);
        cursor(0, 12, state);
        resize(5, 20, vt);
        screen_row(0, b"AAAAAAAAAAAA", screen, vt.cols());
        lineinfo(1, false, false, false, state);
        cursor(0, 12, state);
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"ABCDEFGHI", vt);
        screen_row(0, b"ABCDEFGHI", screen, vt.cols());
        lineinfo(1, false, false, false, state);
        cursor(0, 9, state);
        resize(5, 8, vt);
        screen_row(1, b"I", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 1, state);
        resize(5, 6, vt);
        screen_row(0, b"ABCDEF", screen, vt.cols());
        screen_row(1, b"GHI", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 3, state);
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"PROMPT GOES HERE\r\n> \r\n\r\nPROMPT GOES HERE\r\n> ", vt);
        screen_row(0, b"> ", screen, vt.cols());
        screen_row(2, b"PROMPT GOE", screen, vt.cols());
        screen_row(3, b"S HERE", screen, vt.cols());
        lineinfo(3, false, false, true, state);
        screen_row(4, b"> ", screen, vt.cols());
        cursor(4, 2, state);
        resize(5, 11, vt);
        screen_row(0, b"> ", screen, vt.cols());
        screen_row(2, b"PROMPT GOES", screen, vt.cols());
        screen_row(3, b" HERE", screen, vt.cols());
        lineinfo(3, false, false, true, state);
        screen_row(4, b"> ", screen, vt.cols());
        cursor(4, 2, state);
        resize(5, 12, vt);
        expect_nothing();
        screen_row(0, b"> ", screen, vt.cols());
        screen_row(2, b"PROMPT GOES ", screen, vt.cols());
        screen_row(3, b"HERE", screen, vt.cols());
        lineinfo(3, false, false, true, state);
        screen_row(4, b"> ", screen, vt.cols());
        cursor(4, 2, state);
        resize(5, 16, vt);
        screen_row(0, b"> ", screen, vt.cols());
        lineinfo(3, false, false, false, state);
        screen_row(3, b"> ", screen, vt.cols());
        cursor(3, 2, state);
        reset(Some(state), Some(screen));
        resize(5, 5, vt);
        resize(3, 1, vt);
        push(b"\x1b[2;1Habc\r\n\x1b[H", vt);
        resize(1, 1, vt);
        cursor(0, 0, state);
        reset(Some(state), Some(screen));
        resize(4, 4, vt);
        push(b"ABCD\r\nX", vt);
        screen_row(0, b"ABCD", screen, vt.cols());
        screen_row(1, b"X", screen, vt.cols());
        cursor(1, 1, state);
        resize(4, 5, vt);
        screen_row(0, b"ABCD", screen, vt.cols());
        screen_row(1, b"X", screen, vt.cols());
        cursor(1, 1, state);
        reset(Some(state), Some(screen));
        resize(4, 4, vt);
        push(b"ABCD\r\nX", vt);
        cursor(1, 1, state);
        resize(3, 4, vt);
        screen_row(0, b"ABCD", screen, vt.cols());
        screen_row(1, b"X", screen, vt.cols());
        cursor(1, 1, state);
        resize(5, 10, vt);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_reflow_skipped_column() {
        // A resize drops the column that a wide character skipped when it wrapped, as
        // libghostty-vt drops a spacer head when it reflows, and a cursor on that column goes where
        // the wide character goes (#592). U+FF10 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: false,
                c: false,
                m: false,
                p: false,
                r: true,
            },
        );
        reset(Some(state), Some(screen));
        push(b"AAAAAAAAA\xef\xbc\x90B", vt);
        screen_row(0, b"AAAAAAAAA", screen, vt.cols());
        screen_row(1, b"\xef\xbc\x90B", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 3, state);
        resize(5, 15, vt);
        screen_row(0, b"AAAAAAAAA\xef\xbc\x90B", screen, vt.cols());
        cursor(0, 12, state);
        // A narrow character over the wide one keeps the column.
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"AAAAAAAAA\xef\xbc\x90B\x1b[2;1HY", vt);
        resize(5, 15, vt);
        screen_row(0, b"AAAAAAAAA Y B", screen, vt.cols());
        // So does an erase of the wide character, with ECH or EL. libghostty-vt drops the column
        // after EL, which leaves its spacer head (#975).
        for erase in [&b"\x1b[2X"[..], b"\x1b[K", b"\x1b[2K"] {
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(b"AAAAAAAAA\xef\xbc\x90B\x1b[2;1H", vt);
            push(erase, vt);
            push(b"\x1b[2;3HY", vt);
            resize(5, 15, vt);
            screen_row(0, b"AAAAAAAAA   Y", screen, vt.cols());
        }
        // The cursor on the skipped column, when the row before the wide character is full.
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"AAAAAAAAA\xef\xbc\x90B\x1b[1;10H", vt);
        resize(5, 9, vt);
        screen_row(0, b"AAAAAAAAA", screen, vt.cols());
        screen_row(1, b"\xef\xbc\x90B", screen, vt.cols());
        cursor(1, 0, state);
        resize(5, 10, vt);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_reflow_wide_at_edge() {
        // Re-wrapping keeps a wide character whole: one that would start in the new last column
        // goes to the next row and leaves that column as padding, which a later resize drops, as
        // in libghostty-vt's `writeCell`; at width 1 it becomes a blank (#593). U+FF10 is 2
        // columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        resize(5, 25, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: false,
                c: false,
                m: false,
                p: false,
                r: true,
            },
        );
        reset(Some(state), Some(screen));
        // The padding takes a row more than the line's width needs, which the next line moves
        // down to leave.
        push(b"AAAAAAAAA\xef\xbc\x90BBBBBBBBB\r\nC", vt);
        resize(5, 10, vt);
        screen_row(0, b"AAAAAAAAA", screen, vt.cols());
        screen_row(1, b"\xef\xbc\x90BBBBBBBB", screen, vt.cols());
        screen_row(2, b"B", screen, vt.cols());
        screen_row(3, b"C", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        lineinfo(2, false, false, true, state);
        lineinfo(3, false, false, false, state);
        cursor(3, 1, state);
        resize(5, 25, vt);
        screen_row(0, b"AAAAAAAAA\xef\xbc\x90BBBBBBBBB", screen, vt.cols());
        screen_row(1, b"C", screen, vt.cols());
        // A cursor or saved cursor on either half of the wide character moves with it. On the
        // left half, libghostty-vt leaves it on the padding instead (see MAINTAIN.md).
        for (col, want) in [(10, 0), (11, 1)] {
            reset(Some(state), Some(screen));
            resize(5, 25, vt);
            push(b"AAAAAAAAA\xef\xbc\x90B", vt);
            push(format!("\x1b[1;{col}H\x1b7").as_bytes(), vt);
            resize(5, 10, vt);
            screen_row(1, b"\xef\xbc\x90B", screen, vt.cols());
            cursor(1, want, state);
            push(b"\x1b[5;5H\x1b8", vt);
            cursor(1, want, state);
        }
        // At width 1, the wide character becomes one blank cell, which takes a cursor on either
        // half. The blank is filled like the other blanks a resize leaves, not with the
        // character's colors.
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"\x1b[41m\xef\xbc\x90\x1b[mB\x1b[1;2H", vt);
        resize(5, 1, vt);
        screen_row(0, b"", screen, vt.cols());
        screen_cell(
            0,
            0,
            b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)",
            screen,
        );
        screen_row(1, b"B", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(0, 0, state);
        resize(5, 10, vt);
        screen_row(0, b" B", screen, vt.cols());
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_reflow_wide_as_printed() {
        // Re-wrapping a line, also one that already wrapped, gives the rows that printing it at
        // the new width gives, wherever its wide characters fall (#593). U+FF10 and U+FF11 are 2
        // columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: false,
                b: false,
                c: false,
                m: false,
                p: false,
                r: true,
            },
        );
        let rows = || {
            (0..30)
                .map(|row| {
                    let rect = VTermRect {
                        start_row: row,
                        start_col: 0,
                        end_row: row + 1,
                        end_col: vt.cols(),
                    };
                    TEST_VT.with_borrow(|vt| {
                        let screen = vt.as_ref().unwrap().screen_ref();
                        let mut buf = vec![0u8; vterm_screen_get_text(screen, None, rect)];
                        vterm_screen_get_text(screen, Some(&mut buf), rect);
                        buf
                    })
                })
                .collect::<Vec<_>>()
        };
        let (w0, w1) = ("\u{ff10}", "\u{ff11}");
        let lines = [
            format!("A{w0}BB{w1}CCC{w0}DDDD{w1}E"),
            w0.repeat(12),
            format!("A{}", w1.repeat(12)),
            format!("AB{w0}{w1}CDE{w0}F{w1}{w0}G"),
        ];
        for line in &lines {
            for from in [26, 13, 7] {
                for to in 2..=26 {
                    reset(Some(state), Some(screen));
                    resize(30, to, vt);
                    push(line.as_bytes(), vt);
                    let printed = rows();
                    reset(Some(state), Some(screen));
                    resize(30, from, vt);
                    push(line.as_bytes(), vt);
                    resize(30, to, vt);
                    assert_eq!(rows(), printed, "{line} from {from} to {to} columns");
                }
            }
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_cut_wide() {
        // A screen that isn't re-wrapped cuts its rows when it narrows. A cut through a wide
        // character clears the character, as libghostty-vt's `resizeWithoutReflow` does, so no
        // row is wider than the screen, and widening doesn't bring it back (#711). U+FF10 is 2
        // columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        for (alt, reflow) in [(true, true), (false, false)] {
            let vt = init();
            resize(5, 12, vt);
            expect_nothing();
            let state = wantstate(vt, StateOpts::default());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    r: reflow,
                    ..ScreenOpts::default()
                },
            );
            let setup: &[u8] = if alt { b"\x1b[?1049h\x1b[H" } else { b"" };
            for (width, want) in [(10, &b"AAAAAAAAA"[..]), (11, b"AAAAAAAAA\xef\xbc\x90")] {
                reset(Some(state), Some(screen));
                resize(5, 12, vt);
                expect_nothing();
                push(setup, vt);
                push(b"AAAAAAAAA\xef\xbc\x90B", vt);
                resize(5, width, vt);
                screen_row(0, want, screen, vt.cols());
                resize(5, 12, vt);
                expect_nothing();
                screen_row(0, want, screen, vt.cols());
            }
            vterm_free(vt);
        }
    }

    #[test]
    fn spec_69screen_resize_keeps_erased_colors() {
        // The cells after a line's text keep their place after it on its last row, up to the new
        // right edge, and add no row, on both screens. A row whose cells after its text were all
        // erased with one background color, up to the right edge, keeps that color in the
        // columns it gains (#722). Neovim master wraps those cells with the line and gives new
        // columns the default colors (see MAINTAIN.md).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let blue: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(129,162,190)";
        let cells = |row: i32, cols: std::ops::Range<i32>, want: &[u8], screen: TestVt| {
            for col in cols {
                screen_cell(row, col, want, screen);
            }
        };
        for alt in [false, true] {
            let vt = init();
            resize(5, 10, vt);
            let state = wantstate(vt, StateOpts::default());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            let setup: &[u8] = if alt { b"\x1b[?1049h\x1b[H" } else { b"" };

            // A row erased with EL after its text.
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(setup, vt);
            push(b"abc\r\n\x1b[44mB\x1b[K\x1b[m\r\nEND", vt);
            resize(5, 5, vt);
            screen_row(1, b"B", screen, vt.cols());
            cells(1, 1..5, blue, screen);
            screen_row(2, b"END", screen, vt.cols());
            resize(5, 10, vt);
            cells(1, 1..10, blue, screen);
            resize(5, 15, vt);
            cells(0, 3..15, blank, screen);
            cells(1, 1..15, blue, screen);
            screen_row(2, b"END", screen, vt.cols());
            cursor(2, 3, state);

            // Cells after the text that weren't erased to the edge keep their place, and the new
            // columns have the default colors.
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(setup, vt);
            push(b"abc\x1b[44m\x1b[3X\x1b[m\r\n", vt);
            resize(5, 15, vt);
            cells(0, 3..6, blue, screen);
            cells(0, 6..15, blank, screen);
            // Nor when only the cells after the cursor were: the blanks between the text and the
            // cursor have the default colors.
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(setup, vt);
            push(b"abc\x1b[7G\x1b[44m\x1b[K\x1b[m\x1b[1;6H", vt);
            resize(5, 15, vt);
            cells(0, 3..6, blank, screen);
            cells(0, 6..10, blue, screen);
            cells(0, 10..15, blank, screen);
            cursor(0, 5, state);

            if !alt {
                // A line that re-wraps over two rows keeps its cells after its text on its last
                // row. The padding that a wide character leaves at the end of the row above stays
                // a blank (#593). U+FF10 is 2 columns wide.
                reset(Some(state), Some(screen));
                resize(5, 10, vt);
                push(b"abcd\xef\xbc\x90\x1b[44m\x1b[K\x1b[m", vt);
                resize(5, 5, vt);
                screen_row(0, b"abcd", screen, vt.cols());
                cells(0, 4..5, blank, screen);
                screen_row(1, b"\xef\xbc\x90", screen, vt.cols());
                cells(1, 2..5, blue, screen);
                cursor(1, 2, state);
                resize(5, 10, vt);
                screen_row(0, b"abcd\xef\xbc\x90", screen, vt.cols());
                cells(0, 6..10, blue, screen);
                cursor(0, 6, state);
            }

            // A screen erased with a background, with text on its top row: narrowing cuts the
            // rows, so the text and the cursor stay where they were and nothing goes into
            // history; widening gives the color back to the edge, and a shorter screen drops the
            // rows at the bottom, which have no text.
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(setup, vt);
            push(b"\x1b[44m\x1b[2J\x1b[H\x1b[mhi", vt);
            resize(5, 5, vt);
            screen_row(0, b"hi", screen, vt.cols());
            cells(0, 2..5, blue, screen);
            for row in 1..5 {
                cells(row, 0..5, blue, screen);
            }
            cursor(0, 2, state);
            resize(5, 10, vt);
            cells(0, 2..10, blue, screen);
            for row in 1..5 {
                cells(row, 0..10, blue, screen);
            }
            cursor(0, 2, state);
            resize(3, 10, vt);
            screen_row(0, b"hi", screen, vt.cols());
            for row in 1..3 {
                cells(row, 0..10, blue, screen);
            }
            cursor(0, 2, state);
            vterm_free(vt);
        }
    }

    #[test]
    fn spec_69screen_resize_blanks_default_pen() {
        // The blanks a resize creates have the default colors and no attributes, as libghostty-vt's
        // new cells do, not the pen the program last selected (#713): the new columns of a row
        // that gets wider, the rows a taller screen adds, the padding a wide character leaves at
        // the new right edge (#593), the blank that replaces one at width 1, the column where
        // narrowing a screen that isn't re-wrapped cuts one (#711), and the columns past the width
        // of a line taken back from history. U+FF10 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let pen: &[u8] = b"\x1b[4;7;31;44m";
        let cells = |rows: std::ops::Range<i32>, cols: std::ops::Range<i32>, screen: TestVt| {
            for row in rows {
                for col in cols.clone() {
                    screen_cell(row, col, blank, screen);
                }
            }
        };
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                r: true,
                ..ScreenOpts::default()
            },
        );

        // Wider, then taller, on both screens.
        for setup in [&b""[..], b"\x1b[?1049h\x1b[H"] {
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(setup, vt);
            push(b"abc\r\nEND", vt);
            push(pen, vt);
            resize(5, 15, vt);
            cells(0..1, 3..15, screen);
            cells(1..2, 3..15, screen);
            cells(2..5, 0..15, screen);
            resize(8, 15, vt);
            cells(5..8, 0..15, screen);
        }

        // The padding at the new right edge, and the blank at width 1.
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"abcd\xef\xbc\x90\r\n", vt);
        push(pen, vt);
        resize(5, 5, vt);
        screen_row(0, b"abcd", screen, vt.cols());
        cells(0..1, 4..5, screen);
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"\xef\xbc\x90\r\n", vt);
        push(pen, vt);
        resize(5, 1, vt);
        screen_row(0, b"", screen, vt.cols());
        cells(0..1, 0..1, screen);

        // The column where narrowing the alternate screen cuts a wide character.
        reset(Some(state), Some(screen));
        resize(5, 12, vt);
        expect_nothing();
        push(b"\x1b[?1049h\x1b[HAAAAAAAAA\xef\xbc\x90B\r\n", vt);
        push(pen, vt);
        resize(5, 10, vt);
        screen_row(0, b"AAAAAAAAA", screen, vt.cols());
        cells(0..1, 9..10, screen);
        vterm_free(vt);

        // The columns past the old width of the lines that a taller and wider screen takes back
        // from history, which the test's callback returns as `ABCDE`. The cursor is on the bottom
        // row, so the screen takes them back (#760).
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                r: true,
                ..ScreenOpts::default()
            },
        );
        reset(Some(state), Some(screen));
        push(b"\x1b[5Habc", vt);
        push(pen, vt);
        let screen = wantscreen(
            vt,
            ScreenOpts {
                b: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        clear_test_output();
        resize(8, 15, vt);
        expect(b"sb_popline 15\nsb_popline 15\nsb_popline 15");
        for row in 0..3 {
            screen_row(row, b"ABCDE", screen, vt.cols());
        }
        cells(0..3, 10..15, screen);
        screen_row(7, b"abc", screen, vt.cols());
        cells(3..8, 10..15, screen);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_pushes_every_row_of_a_line() {
        // A line that has no row on the new screen goes into history with every row it wrapped
        // onto, at the old width, whether the screen gets shorter or narrower (#732).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                r: true,
                ..ScreenOpts::default()
            },
        );
        let pushes = || ScreenOpts {
            b: true,
            r: true,
            ..ScreenOpts::default()
        };

        // Shorter: 25 characters on three rows, above the two rows left.
        reset(Some(state), Some(screen));
        push(b"abcdefghijklmnopqrstuvwxy\r\nr2\r\nr3", vt);
        let screen = wantscreen(vt, pushes());
        resize(2, 10, vt);
        expect(
            b"sb_pushline 10 = 61 62 63 64 65 66 67 68 69 6a\n\
              sb_pushline 10 = 6b 6c 6d 6e 6f 70 71 72 73 74\n\
              sb_pushline 10 = 75 76 77 78 79",
        );
        screen_row(0, b"r2", screen, vt.cols());
        screen_row(1, b"r3", screen, vt.cols());
        cursor(1, 2, state);

        // Narrower: the lines below the first need all five rows at 5 columns.
        let screen = wantscreen(
            vt,
            ScreenOpts {
                r: true,
                ..ScreenOpts::default()
            },
        );
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"abcdefghijklmno\r\nABCDEFGHIJ\r\nKLMNOPQR\r\nz", vt);
        let screen = wantscreen(vt, pushes());
        resize(5, 5, vt);
        expect(
            b"sb_pushline 10 = 61 62 63 64 65 66 67 68 69 6a\n\
              sb_pushline 10 = 6b 6c 6d 6e 6f",
        );
        screen_row(0, b"ABCDE", screen, vt.cols());
        screen_row(3, b"PQR", screen, vt.cols());
        screen_row(4, b"z", screen, vt.cols());
        cursor(4, 1, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_scroll_of_every_row_at_top_pushes_rows() {
        // A scroll that moves every row of a region at the top of the screen, at full width,
        // pushes the rows into history, as a scroll of fewer rows does and as libghostty-vt's
        // `index` and `scrollUp` do (#745).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let quiet = || ScreenOpts {
            a: true,
            ..ScreenOpts::default()
        };
        let pushes = || ScreenOpts {
            a: true,
            b: true,
            ..ScreenOpts::default()
        };
        for merge in [VTERM_DAMAGE_CELL, VTERM_DAMAGE_SCROLL] {
            let run = |rows: i32, input: &[u8], pushed: &[u8]| {
                let screen = wantscreen(vt, quiet());
                resize(rows, 10, vt);
                reset(Some(state), Some(screen));
                damagemerge(merge, screen);
                let screen = wantscreen(vt, pushes());
                push(input, vt);
                if pushed.is_empty() {
                    expect_nothing();
                } else {
                    expect(pushed);
                }
                screen
            };
            // A line feed on a screen one row high.
            let screen = run(
                1,
                b"a\r\nb\r\nc",
                b"sb_pushline 10 = 61\nsb_pushline 10 = 62",
            );
            screen_row(0, b"c", screen, 10);
            // SU by the region's height or more pushes as many rows as the region has.
            let pushed3 = b"sb_pushline 10 = 61\nsb_pushline 10 = 62\nsb_pushline 10 = 63";
            let screen = run(3, b"a\r\nb\r\nc\x1b[3S", pushed3);
            screen_row(0, b"", screen, 10);
            run(3, b"a\r\nb\r\nc\x1b[9S", pushed3);
            let screen = run(
                3,
                b"a\r\nb\r\nc\x1b[1;2r\x1b[2S",
                b"sb_pushline 10 = 61\nsb_pushline 10 = 62",
            );
            screen_row(0, b"", screen, 10);
            screen_row(2, b"c", screen, 10);
            // No rows go into history from a region below the top, between left and right
            // margins, or on the alternate screen, or for SD.
            let screen = run(3, b"a\r\nb\r\nc\x1b[2;3r\x1b[2S", b"");
            screen_row(0, b"a", screen, 10);
            screen_row(1, b"", screen, 10);
            run(2, b"a\r\nb\x1b[?69h\x1b[1;5s\x1b[2S", b"");
            let screen = run(2, b"a\r\nb\x1b[?69h\x1b[3;10s\x1b[2S", b"");
            screen_row(0, b"a", screen, 10);
            run(3, b"a\r\nb\r\nc\x1b[3T", b"");
            run(1, b"\x1b[?1049ha\r\nb", b"");
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_scroll_clear() {
        // CSI 22 J moves the rows down to the last one that isn't empty into history, as
        // libghostty-vt's `Screen.scrollClear` does, whatever the scroll region and margins are,
        // and ends a pending wrap, even when the cursor stays. A row with text, even a space, or
        // with a background color isn't empty; a row erased with only an underline or a text color
        // is. The cursor goes up with its row, or to the top-left corner when its row went into
        // history (#688), and in origin mode then to the nearest position within the margins
        // (#802). The rows the scroll adds have the default colors, and the pen stays. The
        // alternate screen discards the rows (#688). U+FF10 is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let quiet = || ScreenOpts {
            a: true,
            ..ScreenOpts::default()
        };
        let pushes = || ScreenOpts {
            a: true,
            b: true,
            ..ScreenOpts::default()
        };
        for merge in [VTERM_DAMAGE_CELL, VTERM_DAMAGE_SCROLL] {
            let run = |input: &[u8], pushed: &[u8], pos: (i32, i32)| {
                let screen = wantscreen(vt, quiet());
                resize(5, 10, vt);
                reset(Some(state), Some(screen));
                damagemerge(merge, screen);
                let screen = wantscreen(vt, pushes());
                push(input, vt);
                if pushed.is_empty() {
                    expect_nothing();
                } else {
                    expect(pushed);
                }
                cursor(pos.0, pos.1, state);
                screen
            };
            let abc = b"sb_pushline 10 = 61\nsb_pushline 10 = 62\nsb_pushline 10 = 63";
            let screen = run(b"a\r\nb\r\nc\x1b[22J", abc, (0, 0));
            screen_row(0, b"", screen, 10);
            run(b"a\r\nb\r\nc\x1b[?22J", abc, (0, 0));
            run(b"a\r\nb\r\nc\x1b[2;4r\x1b[?6h\x1b[22J", abc, (1, 0));
            run(
                b"a\r\nb\r\nc\x1b[2;4r\x1b[?6h\x1b[3;2H\x1b[22J",
                abc,
                (1, 1),
            );
            run(
                b"a\r\nb\r\nc\x1b[2;4r\x1b[?69h\x1b[3;8s\x1b[?6h\x1b[22J",
                abc,
                (1, 2),
            );
            run(
                b"a\r\nb\r\nc\x1b[2;4r\x1b[?69h\x1b[2;5s\x1b[5;4H\x1b[22J",
                abc,
                (1, 3),
            );
            let screen = run(
                b"a\r\nb\x1b[5;4H\x1b[22JZ",
                b"sb_pushline 10 = 61\nsb_pushline 10 = 62",
                (2, 4),
            );
            screen_row(2, b"   Z", screen, 10);
            let screen = run(
                b"0123456789\x1b[22JZ",
                b"sb_pushline 10 = 30 31 32 33 34 35 36 37 38 39",
                (0, 1),
            );
            screen_row(0, b"Z", screen, 10);
            screen_row(1, b"", screen, 10);
            run(
                b"a\r\nb\r\nc\r\nd\r\ne\x1b[22J",
                b"sb_pushline 10 = 61\nsb_pushline 10 = 62\nsb_pushline 10 = 63\n\
                  sb_pushline 10 = 64\nsb_pushline 10 = 65",
                (0, 0),
            );
            // Which rows are empty.
            run(
                b"a\r\n   \r\n\x1b[22J",
                b"sb_pushline 10 = 61\nsb_pushline 10 = 20 20 20",
                (0, 0),
            );
            let a_blank = b"sb_pushline 10 = 61\nsb_pushline 10 =";
            run(b"a\r\n\x1b[44m\x1b[K\x1b[m\r\n\x1b[22J", a_blank, (0, 0));
            run(b"a\r\n\x1b[44m\x1b[3X\x1b[m\r\n\x1b[22J", a_blank, (0, 0));
            run(
                b"a\r\n\x1b[4;31m\x1b[K\x1b[m\r\n\x1b[22J",
                b"sb_pushline 10 = 61",
                (1, 0),
            );
            // The column that a wide character skipped when it wrapped is an ordinary blank once
            // EL erases the character, as after ECH, so neither row is moved. libghostty-vt moves
            // both after EL, as its spacer head stays (#975).
            run(b"\x1b[2;10H\xef\xbc\x90\x1b[2K\x1b[22J", b"", (2, 2));
            run(
                b"\x1b[2;10H\xef\xbc\x90\x1b[3;1H\x1b[2X\x1b[22J",
                b"",
                (2, 0),
            );
            // A line feed in a region below ends the wrap, so the column is an ordinary blank.
            // libghostty-vt keeps the wrap and counts its spacer head (#683).
            run(
                b"\x1b[2;10H\xef\xbc\x90\x1b[3;5r\x1b[5H\n\x1b[r\x1b[22J",
                b"",
                (0, 0),
            );
            // So does a line feed that moves the row up from the bottom of a region, away from the
            // row it wrapped into.
            run(
                b"\x1b[3;10H\xef\xbc\x90\x1b[2K\x1b[2;3r\x1b[3H\n\x1b[r\x1b[22J",
                b"",
                (0, 0),
            );
            run(b"\x1b[4;5H\x1b[22J", b"", (3, 4));
            // Parameters after the first are ignored (#749), a colon makes the sequence ignored,
            // and the alternate screen's rows are discarded.
            run(b"a\x1b[22;1J", b"sb_pushline 10 = 61", (0, 0));
            run(b"a\x1b[22:1J", b"", (0, 1));
            let screen = run(b"\x1b[?1049ha\r\nb\x1b[4;3H\x1b[22J", b"", (1, 2));
            screen_row(0, b"", screen, 10);
        }

        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let blue: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(129,162,190)";
        let screen = wantscreen(vt, quiet());
        resize(5, 10, vt);
        reset(Some(state), Some(screen));
        push(b"\x1b[44mab\r\ncd\x1b[22J", vt);
        for row in 3..5 {
            screen_cell(row, 0, blank, screen);
            screen_cell(row, 9, blank, screen);
        }
        push(b"Z\x1b[K", vt);
        screen_cell(
            0,
            0,
            b"{5a} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(129,162,190)",
            screen,
        );
        screen_cell(0, 9, blue, screen);

        // The pending wrap ends even when the cursor stays, on a screen one column wide.
        let screen = wantscreen(vt, quiet());
        resize(5, 1, vt);
        reset(Some(state), Some(screen));
        let screen = wantscreen(vt, pushes());
        push(b"a\x1b[22JZ", vt);
        expect(b"sb_pushline 1 = 61");
        screen_row(0, b"Z", screen, 1);
        screen_row(1, b"", screen, 1);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_osc133_clear() {
        // ED 2 and DECSED 2 on the primary screen first move the screen into history at a shell
        // prompt, as libghostty-vt's `eraseDisplay` does: while the cursor writes a prompt or input,
        // when the last row with text, or a row below it, is marked as a prompt. A row without
        // text, even with a background color, doesn't count, and a space is text. The scroll is
        // `CSI 22 J`'s: the cursor goes up with its row, or to the top-left corner, and in origin
        // mode then to the nearest position within the margins (#802). DECCOLM, which erases the
        // screen, does the same. The alternate screen only erases (#690).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let quiet = || ScreenOpts {
            a: true,
            ..ScreenOpts::default()
        };
        let pushes = || ScreenOpts {
            a: true,
            b: true,
            ..ScreenOpts::default()
        };
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        let (a, b, c) = (osc("A"), osc("B"), osc("C"));
        let run = |input: &str, pushed: &[u8], pos: (i32, i32)| {
            let screen = wantscreen(vt, quiet());
            resize(5, 10, vt);
            reset(Some(state), Some(screen));
            let screen = wantscreen(vt, pushes());
            push(input.as_bytes(), vt);
            if pushed.is_empty() {
                expect_nothing();
            } else {
                expect(pushed);
            }
            cursor(pos.0, pos.1, state);
            screen
        };
        let ab_prompt = b"sb_pushline 10 = 61\nsb_pushline 10 = 62\nsb_pushline 10 prompt = 70 24";
        let screen = run(&format!("a\r\nb\r\n{a}p${b}\x1b[2J"), ab_prompt, (0, 0));
        screen_row(0, b"", screen, 10);
        prompt_marks(&[PromptMark::None; 5], state);
        run(
            &format!("a\r\nb\r\n{a}p${b}\x1b[5;3H\x1b[2J"),
            ab_prompt,
            (1, 2),
        );
        run(&format!("a\r\nb\r\n{a}p${b}\x1b[?2J"), ab_prompt, (0, 0));
        run(
            &format!("a\r\nb\r\np${b}\r\n\x1b[2J"),
            b"sb_pushline 10 = 61\nsb_pushline 10 = 62\nsb_pushline 10 = 70 24",
            (0, 0),
        );
        run(
            &format!("{a}p${b}\x1b[3;1H\x1b[44m\x1b[K\x1b[m\x1b[2J"),
            b"sb_pushline 10 prompt = 70 24\nsb_pushline 10 =\nsb_pushline 10 =",
            (0, 0),
        );
        run(&format!("{b}\n\x1b[2J"), b"", (1, 0));
        run(
            &format!("\x1b[3;5r\x1b[?6ha{a}p${b}\x1b[2J"),
            b"sb_pushline 10 =\nsb_pushline 10 =\nsb_pushline 10 = 61\nsb_pushline 10 prompt = 70 24",
            (2, 0),
        );
        // Not at a prompt.
        run(&format!("a\r\n{a}p${c}\x1b[2J"), b"", (1, 2));
        run(&format!("a\r\n{a}p${b}cmd{c}\r\nres\x1b[2J"), b"", (2, 3));
        run(&format!("{a}p${b}\x1b[3;1Hx\x1b[2J"), b"", (2, 1));
        run(&format!("{a}p${b}\x1b[3;5Hx\x1b[2J"), b"", (2, 5));
        run(&format!("{a}p${b}\x1b[3;1H \x1b[2J"), b"", (2, 1));
        run(&format!("p${b}\x1b[2J"), b"", (0, 2));
        run(&format!("\x1b[?1049h{a}p${b}\x1b[2J"), b"", (0, 2));
        // DECCOLM.
        run(
            &format!("\x1b[?40ha\r\n{a}p${b}\x1b[?3h"),
            b"sb_pushline 10 = 61\nsb_pushline 10 prompt = 70 24",
            (0, 0),
        );
        run(&format!("\x1b[?40ha\r\n{a}p${c}\x1b[?3h"), b"", (0, 0));
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_keeps_prompt_marks() {
        // A resize keeps the rows' OSC 133 prompt marks, as libghostty-vt's `PageList.resize` does
        // (#756). When only the height changes, each row keeps its mark. When lines re-wrap, a row
        // takes the mark of the row whose cells start it, a row that a line wraps onto continues a
        // prompt rather than starting one, and a row of the line that joins it partway through
        // gives it its mark only if it has none. A blank row with a mark counts as one column, so
        // a narrower screen keeps it, but a smaller height first removes it from the bottom like
        // other blank rows. The alternate screen doesn't re-wrap, so its rows keep their marks.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        let (a, b, c, p, pc) = (osc("A"), osc("B"), osc("C"), osc("P"), osc("P;k=c"));
        // Writes the input on a reset screen 10 columns wide with empty history and checks the
        // marks it gives, then reports the rows that go into history.
        let run = |rows: i32, input: &str, marks: &[PromptMark]| {
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            resize(rows, 10, vt);
            reset(Some(state), Some(screen));
            VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines.clear());
            push(input.as_bytes(), vt);
            prompt_marks(marks, state);
            clear_test_output();
            wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    b: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            )
        };
        let prompt = format!("o1\r\n{a}p$ {b}abcdefghijkl{c}\r\nout");

        // Only the height: rows keep their marks into history and back.
        run(5, &prompt, &[no, pr, co, no, no]);
        resize(7, 10, vt);
        expect_nothing();
        prompt_marks(&[no, pr, co, no, no, no, no], state);
        resize(3, 10, vt);
        expect(b"sb_pushline 10 = 6f 31");
        prompt_marks(&[pr, co, no], state);
        resize(2, 10, vt);
        expect(b"sb_pushline 10 prompt = 70 24 20 61 62 63 64 65 66 67");
        prompt_marks(&[co, no], state);
        resize(4, 10, vt);
        expect(b"sb_popline 10\nsb_popline 10");
        prompt_marks(&[no, pr, co, no], state);
        // A prompt line that no row of the screen keeps goes into history with its mark.
        run(3, &format!("{a}p${c}\r\na\r\nb"), &[pr, no, no]);
        resize(2, 10, vt);
        expect(b"sb_pushline 10 prompt = 70 24");
        prompt_marks(&[no, no], state);
        run(3, &format!("{a}p${c}\r\n0123456789ab"), &[pr, no, no]);
        resize(3, 5, vt);
        expect(b"sb_pushline 10 prompt = 70 24");
        prompt_marks(&[no, no, no], state);
        // A prompt that starts partway through a row that continues a line stays a prompt.
        let joined = format!("abcdefghijklm{p}p$");
        run(5, &joined, &[no, pr]);
        resize(7, 10, vt);
        prompt_marks(&[no, pr], state);

        // Narrower: the rows that a line wraps onto continue it, even where a row started a prompt.
        let screen = run(
            5,
            &format!("o1\r\n{a}p$ {b}abcdefghijkl{c}\x1b[3;3H{p}{c}\x1b[4;1Hout"),
            &[no, pr, pr, no],
        );
        resize(5, 5, vt);
        expect_nothing();
        for (row, text) in [&b"o1"[..], b"p$ ab", b"cdefg", b"hijkl", b"out"]
            .into_iter()
            .enumerate()
        {
            screen_row(row as i32, text, screen, vt.cols());
        }
        prompt_marks(&[no, pr, co, co, no], state);
        // Wider again: the line's rows join its prompt row.
        resize(5, 20, vt);
        screen_row(1, b"p$ abcdefghijkl", screen, vt.cols());
        prompt_marks(&[no, pr, no], state);
        // A row that a line wraps onto from a row without a mark has none.
        run(5, &format!("{a}p$ {c}abcdefghijkl"), &[pr, no]);
        resize(5, 5, vt);
        prompt_marks(&[pr, co, no], state);
        resize(5, 20, vt);
        prompt_marks(&[pr, no], state);
        // A row that joins partway through marks the row only if it has no mark.
        run(5, &joined, &[no, pr]);
        resize(5, 20, vt);
        prompt_marks(&[pr, no], state);
        run(5, &joined, &[no, pr]);
        resize(5, 8, vt);
        prompt_marks(&[no, pr, no], state);
        let continued = format!("{pc}abcdefghijklm{p}p$");
        run(5, &continued, &[co, pr]);
        resize(5, 20, vt);
        prompt_marks(&[co, no], state);
        run(5, &continued, &[co, pr]);
        resize(5, 8, vt);
        prompt_marks(&[co, co, no], state);
        // The rows of a line that go into history keep their marks there.
        run(
            5,
            &format!("top\r\n{a}p$ {b}abcdefghijklmnopqrstuv{c}\r\nr2"),
            &[no, pr, co, co, no],
        );
        resize(5, 5, vt);
        expect(
            b"sb_pushline 10 = 74 6f 70\n\
              sb_pushline 5 prompt = 70 24 20 61 62",
        );
        prompt_marks(&[co, co, co, co, no], state);

        // A blank prompt row stays when it is narrower, so the line above it needs a row from the
        // top.
        let screen = run(
            3,
            &format!("o1\r\n0123456\r\n{a}{b}\x1b[2;1H"),
            &[no, no, pr],
        );
        resize(3, 5, vt);
        expect(b"sb_pushline 10 = 6f 31");
        for (row, text) in [&b"01234"[..], b"56", b""].into_iter().enumerate() {
            screen_row(row as i32, text, screen, vt.cols());
        }
        prompt_marks(&[no, no, pr], state);
        cursor(0, 0, state);
        // A smaller height removes it from the bottom first.
        let screen = run(3, &format!("o1\x1b[3;1H{a}{b}\x1b[1;3H"), &[no, no, pr]);
        resize(2, 5, vt);
        expect_nothing();
        screen_row(0, b"o1", screen, vt.cols());
        prompt_marks(&[no, no], state);
        cursor(0, 2, state);
        // So does a marked row that ends a line with text, which then needs a row fewer. One above
        // the new height, or with text below it, stays, since removing rows stops at the text.
        let screen = run(
            5,
            &format!("\x1b[4;1H{}\r\x1b[K{pc}\x1b[4;1H", "x".repeat(12)),
            &[no, no, no, no, co],
        );
        resize(3, 5, vt);
        expect(b"sb_pushline 10 =\nsb_pushline 10 =");
        for (row, text) in [&b""[..], b"xxxxx", b"xxxxx"].into_iter().enumerate() {
            screen_row(row as i32, text, screen, vt.cols());
        }
        prompt_marks(&[no, no, no], state);
        cursor(1, 0, state);
        let screen = run(
            5,
            &format!("o1\r\no2\r\n{}\r\x1b[K{pc}\x1b[H", "x".repeat(12)),
            &[no, no, no, co, no],
        );
        resize(4, 5, vt);
        expect(b"sb_pushline 10 = 6f 31");
        for (row, text) in [&b"o2"[..], b"xxxxx", b"xxxxx", b""]
            .into_iter()
            .enumerate()
        {
            screen_row(row as i32, text, screen, vt.cols());
        }
        prompt_marks(&[no, no, no, co], state);
        let screen = run(
            5,
            &format!("o1\r\no2\r\n{}\r\x1b[K{pc}\x1b[5;1Hz", "x".repeat(12)),
            &[no, no, no, co, no],
        );
        resize(3, 5, vt);
        expect(
            b"sb_pushline 10 = 6f 31\n\
              sb_pushline 10 = 6f 32\n\
              sb_pushline 5 = 78 78 78 78 78",
        );
        for (row, text) in [&b"xxxxx"[..], b"", b"z"].into_iter().enumerate() {
            screen_row(row as i32, text, screen, vt.cols());
        }
        prompt_marks(&[no, co, no], state);

        // The alternate screen cuts its rows and keeps their marks.
        run(5, &format!("\x1b[?1049h{joined}"), &[no, pr]);
        resize(5, 5, vt);
        expect_nothing();
        prompt_marks(&[no, pr], state);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_history_keeps_prompt_marks() {
        // Rows that scroll into history keep their OSC 133 prompt marks, and a resize that takes a
        // line back gives it its mark. The rows it wraps onto, and the rest of a line whose first
        // cells stay in history, continue it, as in libghostty-vt, whose history is rows of the
        // same page list (#756).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x1b\\");
        let (a, b, c) = (osc("A"), osc("B"), osc("C"));
        let quiet = || ScreenOpts {
            a: true,
            r: true,
            ..ScreenOpts::default()
        };
        let pushes = || ScreenOpts {
            a: true,
            b: true,
            r: true,
            ..ScreenOpts::default()
        };
        for merge in [VTERM_DAMAGE_CELL, VTERM_DAMAGE_SCROLL] {
            let run = |rows: i32, input: &str, pushed: &[u8]| {
                let screen = wantscreen(vt, quiet());
                resize(rows, 10, vt);
                reset(Some(state), Some(screen));
                VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines.clear());
                damagemerge(merge, screen);
                let screen = wantscreen(vt, pushes());
                push(input.as_bytes(), vt);
                if pushed.is_empty() {
                    expect_nothing();
                } else {
                    expect(pushed);
                }
                screen
            };
            // A line feed at the bottom, and SU by the screen's height or more.
            run(
                2,
                &format!("{a}p${c}\r\na\r\nb"),
                b"sb_pushline 10 prompt = 70 24",
            );
            run(
                3,
                &format!("{a}p${c}\r\na\r\nb\x1b[3S"),
                b"sb_pushline 10 prompt = 70 24\nsb_pushline 10 = 61\nsb_pushline 10 = 62",
            );
            // SU in a region at the top; the rows left keep their marks.
            run(
                3,
                &format!("{a}p$ {b}abcdefghijkl{c}\r\nz\x1b[1;2r\x1b[S"),
                b"sb_pushline 10 prompt = 70 24 20 61 62 63 64 65 66 67",
            );
            prompt_marks(&[co, no, no], state);

            // Each row also keeps whether it continues the row above it, as libghostty-vt's
            // history rows keep their wraps (#765): with line feeds at the bottom, with SU by the
            // screen's height, and with a resize that pushes rows at the old width or the rows
            // of a line above the new screen at the new width.
            let long = format!("{a}p$ {b}abcdefghijklmnopqrstuvwxyz0123");
            let r0 = "sb_pushline 10 prompt = 70 24 20 61 62 63 64 65 66 67";
            let r1 = "sb_pushline 10 continuation = 68 69 6a 6b 6c 6d 6e 6f 70 71";
            let r2 = "sb_pushline 10 continuation = 72 73 74 75 76 77 78 79 7a 30";
            let r3 = "sb_pushline 10 continuation = 31 32 33";
            run(2, &long, format!("{r0}\n{r1}").as_bytes());
            history_continuations(&[false, true]);
            run(
                4,
                &format!("{long}\x1b[4S"),
                format!("{r0}\n{r1}\n{r2}\n{r3}").as_bytes(),
            );
            history_continuations(&[false, true, true, true]);
            run(4, &long, b"");
            resize(2, 10, vt);
            expect(format!("{r0}\n{r1}").as_bytes());
            history_continuations(&[false, true]);
            run(4, &long, b"");
            resize(4, 5, vt);
            expect(
                b"sb_pushline 5 prompt = 70 24 20 61 62\n\
                  sb_pushline 5 continuation = 63 64 65 66 67\n\
                  sb_pushline 5 continuation = 68 69 6a 6b 6c",
            );
            history_continuations(&[false, true, true]);

            // Taller: the line comes back with its mark. Narrower: its rows after the first
            // continue it.
            let wrapped = format!("{a}p$ {b}abcdefghijkl{c}\r\nz");
            let pushed = b"sb_pushline 10 prompt = 70 24 20 61 62 63 64 65 66 67";
            run(2, &wrapped, pushed);
            prompt_marks(&[co, no], state);
            resize(3, 10, vt);
            expect(b"sb_popline 10");
            prompt_marks(&[pr, co, no], state);
            let screen = run(2, &wrapped, pushed);
            resize(5, 5, vt);
            expect(b"sb_popline 5");
            for (row, text) in [&b"p$ ab"[..], b"cdefg", b"hijkl", b"z"]
                .into_iter()
                .enumerate()
            {
                screen_row(row as i32, text, screen, vt.cols());
            }
            prompt_marks(&[pr, co, co, no, no], state);

            // `0123456789` needs two rows at 5 columns and one is free, so `01234` stays in
            // history with the prompt mark, and `56789` comes back continuing it.
            run(
                2,
                &format!("{a}0123456789{c}\r\nAB\r\nCD"),
                b"sb_pushline 10 prompt = 30 31 32 33 34 35 36 37 38 39",
            );
            resize(3, 5, vt);
            expect(b"sb_popline 5 keep 5");
            prompt_marks(&[co, no, no], state);
            resize(5, 5, vt);
            expect(b"sb_popline 5");
            prompt_marks(&[pr, co, no, no, no], state);
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_history_keeps_wraps() {
        // A row that a greater height takes back from history keeps its wrap, as libghostty-vt's
        // history rows keep theirs, so a re-wrap joins its line again and reverse wraparound
        // reaches the row above it. A row that ends in the padding before a wide character keeps
        // it, so the join drops it. A line that comes back from rows of another width is
        // re-wrapped at the new one (#980); when its last row doesn't reach the right edge, the
        // row below it starts a line (#888).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let run = |(rows, cols): (i32, i32), reflow: bool, input: &str| {
            TEST_VT.with_borrow_mut(|v| {
                vterm_screen_enable_reflow(vterm_obtain_screen(v.as_mut().unwrap()), reflow);
            });
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    ..ScreenOpts::default()
                },
            );
            resize(rows, cols, vt);
            reset(Some(state), Some(screen));
            VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines.clear());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    b: true,
                    ..ScreenOpts::default()
                },
            );
            push(input.as_bytes(), vt);
            clear_test_output();
            screen
        };
        let rows = |expected: &[&str], screen: TestVt| {
            for (row, text) in expected.iter().enumerate() {
                screen_row(row as i32, text.as_bytes(), screen, vt.cols());
            }
        };
        let wraps = |expected: &[bool]| {
            for (row, &wrap) in expected.iter().enumerate() {
                lineinfo(row as i32, false, false, wrap, state);
            }
        };
        let x = |n: usize| "x".repeat(n);
        let long = format!("o1\r\n{}", x(35));

        // `o1` and the first two rows of the line are in history.
        let screen = run((2, 10), true, &long);
        resize(5, 10, vt);
        expect(b"sb_popline 10\nsb_popline 10\nsb_popline 10");
        wraps(&[false, false, true, true, true]);
        resize(5, 20, vt);
        rows(&["o1", &x(20), &x(15)], screen);

        // Reverse wraparound from the first column of a row that came back.
        let screen = run((2, 10), true, &long);
        resize(5, 10, vt);
        clear_test_output();
        push(b"\x1b[?45h\x1b[3;1H\x08Z", vt);
        rows(&["o1", &format!("{}Z", x(9)), &x(10)], screen);

        // The padding before a wide character that wrapped.
        let wide = format!("o1\r\n{}\u{5b57}{}", x(9), "y".repeat(30));
        let screen = run((2, 10), true, &wide);
        resize(6, 10, vt);
        expect(b"sb_popline 10\nsb_popline 10\nsb_popline 10\nsb_popline 10");
        resize(6, 20, vt);
        let y = |n: usize| "y".repeat(n);
        rows(
            &["o1", &format!("{}\u{5b57}{}", x(9), y(9)), &y(20), &y(1)],
            screen,
        );
        // On a screen of one row the row with the padding goes to history as the wide character
        // wraps, and it keeps the padding too (#903).
        let screen = run((1, 10), true, &wide);
        resize(6, 10, vt);
        expect(b"sb_popline 10\nsb_popline 10\nsb_popline 10\nsb_popline 10\nsb_popline 10");
        resize(6, 20, vt);
        rows(
            &["o1", &format!("{}\u{5b57}{}", x(9), y(9)), &y(20), &y(1)],
            screen,
        );

        // A re-wrap takes back the rows of history that the screen's first row continues and
        // re-wraps them with it, as libghostty-vt re-wraps a whole line, so the line keeps its
        // wraps at the new width and loses the padding before the wide character (#909). The row
        // that doesn't fit goes back into history at the new width.
        let spacer = |row| {
            TEST_VT.with_borrow(|v| {
                vterm_state_get_lineinfo(v.as_ref().unwrap().state_ref(), row).spacer_head()
            })
        };
        let screen = run((2, 10), true, &wide);
        resize(2, 20, vt);
        resize(6, 20, vt);
        rows(
            &["o1", &format!("{}\u{5b57}{}", x(9), y(9)), &y(20), &y(1)],
            screen,
        );
        wraps(&[false, false, true, true, false]);
        assert!(!spacer(1));
        // After EL erases the wide character on the screen's first row, the padding before it in
        // history is an ordinary blank, which the re-wrap keeps (#975).
        let erased = format!("o1\r\n{}\u{5b57}y\r\nz\x1b[1;1H\x1b[K\x1b[1;3HY", x(9));
        let screen = run((2, 10), true, &erased);
        resize(2, 20, vt);
        rows(&[&format!("{}   Y", x(9)), "z"], screen);
        // So is the padding before a row of history from whose start ICH shifted the character.
        let shifted = format!("o1\r\n{}\u{5b57}abcdefghij\x1b[1;1H\x1b[@\x1b[2;1H\n", x(9));
        let screen = run((2, 10), true, &shifted);
        resize(2, 20, vt);
        resize(6, 20, vt);
        rows(&["o1", &format!("{}  \u{5b57}abcdefg", x(9)), "ij"], screen);
        let screen = run((2, 10), true, &long);
        resize(2, 20, vt);
        resize(5, 20, vt);
        wraps(&[false, false, true, false]);
        resize(5, 30, vt);
        rows(&["o1", &x(30), &x(5)], screen);

        // Without reflow a narrower screen cuts its rows and keeps their wraps, as
        // libghostty-vt's `resizeWithoutReflow` does, and so do the rows that come back.
        run((2, 10), false, &long);
        resize(5, 5, vt);
        expect(b"sb_popline 5\nsb_popline 5\nsb_popline 5");
        wraps(&[false, false, true, true, true]);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_rewraps_a_line_taken_back() {
        // A line of history whose rows are another width than the screen comes back whole,
        // re-wrapped at the screen's width as the screen re-wraps its own lines, not in the
        // pieces it wrapped into at the width it went into history at (#980).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let start = |rows: i32, cols: i32, output: &str| {
            let vt = init();
            VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
            resize(rows, cols, vt);
            let state = wantstate(vt, StateOpts::default());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    b: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            reset(Some(state), Some(screen));
            push(output.as_bytes(), vt);
            clear_test_output();
            (vt, state, screen)
        };
        let rows = |expected: &[&str], vt: TestVt, screen: TestVt| {
            for (row, text) in expected.iter().enumerate() {
                screen_row(row as i32, text.as_bytes(), screen, vt.cols());
            }
        };
        let wraps = |expected: &[bool], state: TestVt| {
            for (row, &wrap) in expected.iter().enumerate() {
                lineinfo(row as i32, false, false, wrap, state);
            }
        };
        let rep = |text: &str, n: usize| text.repeat(n);
        let none = PromptMark::None;

        // Lines printed 8 columns wide come back to 10 columns.
        let (vt, state, screen) = start(
            3,
            8,
            &format!("o1\r\n{}\r\n{}\r\ncc", rep("a", 10), rep("b", 10)),
        );
        history(&[("o1", none), (&rep("a", 8), none), ("aa", none)]);
        resize(3, 10, vt);
        expect(b"sb_popline 10 rows 2");
        rows(&[&rep("a", 10), &rep("b", 10), "cc"], vt, screen);
        wraps(&[false, false, false], state);
        history(&[("o1", none)]);
        vterm_free(vt);

        // Lines printed one column wide: a row of history for each character.
        let (vt, state, screen) = start(3, 1, "o1\r\nabcd\r\nwx\r\n");
        history(&[
            ("o", none),
            ("1", none),
            ("a", none),
            ("b", none),
            ("c", none),
            ("d", none),
        ]);
        resize(3, 4, vt);
        expect(b"sb_popline 4 rows 4");
        rows(&["abcd", "wx", ""], vt, screen);
        wraps(&[false, false, false], state);
        cursor(2, 0, state);
        history(&[("o", none), ("1", none)]);
        vterm_free(vt);

        // A greater height alone also re-wraps a line whose rows are another width, without the
        // padding before a wide character that wrapped.
        let (vt, state, screen) = start(3, 10, &format!("o1\r\n{}\u{5b57}\r\nP\r\nQ", rep("x", 8)));
        resize(3, 9, vt);
        push(b"\r\nR", vt);
        clear_test_output();
        resize(3, 10, vt);
        expect_nothing();
        resize(5, 10, vt);
        expect(b"sb_popline 10 rows 2\nsb_popline 10");
        rows(
            &["o1", &format!("{}\u{5b57}", rep("x", 8)), "P", "Q", "R"],
            vt,
            screen,
        );
        wraps(&[false, false, false, false, false], state);
        vterm_free(vt);

        // A line that needs more rows than are free leaves its first cells in history, in the rows
        // they were in (#595), and comes back whole when there is room.
        let (vt, state, screen) = start(2, 4, "o1\r\nabcdefghijkl\r\ny\r\nz");
        resize(3, 6, vt);
        expect(b"sb_popline 6 rows 3 keep 6");
        rows(&["ghijkl", "y", "z"], vt, screen);
        wraps(&[true, false, false], state);
        history(&[("o1", none), ("abcd", none), ("ef", none)]);
        history_continuations(&[false, false, true]);
        resize(4, 6, vt);
        expect(b"sb_popline 6 rows 2");
        rows(&["abcdef", "ghijkl", "y", "z"], vt, screen);
        wraps(&[false, true, false, false], state);
        history(&[("o1", none)]);
        vterm_free(vt);

        // A line whose last row comes back one column short of the edge, above a row that
        // continues it with a wide character, ends in the padding before that character, and the
        // row below keeps its wrap (#593).
        let (vt, state, screen) = start(2, 10, &format!("o1\r\n{}\u{5b57}\r\nA\r\nB", rep("x", 9)));
        resize(2, 5, vt);
        resize(3, 5, vt);
        clear_test_output();
        rows(&["\u{5b57}", "A", "B"], vt, screen);
        history(&[("o1", none), (&rep("x", 9), none)]);
        resize(4, 5, vt);
        expect(b"sb_popline 5 keep 5");
        rows(&[&rep("x", 4), "\u{5b57}", "A", "B"], vt, screen);
        wraps(&[true, true, false, false], state);
        let spacer = TEST_VT.with_borrow(|v| {
            vterm_state_get_lineinfo(v.as_ref().unwrap().state_ref(), 0).spacer_head()
        });
        assert!(spacer);
        resize(6, 5, vt);
        expect(b"sb_popline 5\nsb_popline 5");
        rows(
            &["o1", &rep("x", 5), &rep("x", 4), "\u{5b57}", "A", "B"],
            vt,
            screen,
        );
        wraps(&[false, false, true, true, false, false], state);
        vterm_free(vt);

        let spacers = |expected: &[bool]| {
            for (row, &spacer) in expected.iter().enumerate() {
                let actual = TEST_VT.with_borrow(|v| {
                    vterm_state_get_lineinfo(v.as_ref().unwrap().state_ref(), row as i32)
                        .spacer_head()
                });
                assert_eq!(actual, spacer, "spacer head of row {row}");
            }
        };

        // The padding before a wide character that wrapped in history goes with the re-wrap: the
        // last row of the line, which fills the new width, doesn't end in padding.
        let (vt, state, screen) = start(2, 5, "o1\r\nabcd\u{5b57}ef\r\nA\r\nB");
        resize(2, 3, vt);
        clear_test_output();
        resize(5, 3, vt);
        expect(b"sb_popline 3 rows 2");
        rows(&["abc", "d\u{5b57}", "ef", "A", "B"], vt, screen);
        wraps(&[false, true, true, false, false], state);
        spacers(&[false, false, false, false, false]);
        vterm_free(vt);

        // The padding at the end of a line's last row is blank, as a re-wrap leaves the padding
        // before a wide character, also after cells that were erased in a color: they keep their
        // color, but don't give it to the padding as to the columns that a row gains (#722).
        let red_blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(204,102,102)";
        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let (vt, state, screen) = start(
            2,
            10,
            &format!(
                "o1\r\n{}\x1b[41m\x1b[2X\x1b[m\x1b[10G\u{5b57}\r\nA\r\nB",
                rep("x", 7)
            ),
        );
        resize(2, 5, vt);
        resize(3, 5, vt);
        clear_test_output();
        rows(&["\u{5b57}", "A", "B"], vt, screen);
        resize(4, 5, vt);
        expect(b"sb_popline 5 keep 5");
        rows(&["xx", "\u{5b57}", "A", "B"], vt, screen);
        wraps(&[true, true, false, false], state);
        spacers(&[true, false, false, false]);
        for col in 2..4 {
            screen_cell(0, col, red_blank, screen);
        }
        screen_cell(0, 4, blank, screen);
        vterm_free(vt);

        // Each row takes the prompt mark of the row of history that its first cell comes from,
        // and a row that the line wraps onto continues a prompt rather than starting one (#756).
        let (pr, co) = (PromptMark::Prompt, PromptMark::Continuation);
        let mark = |continuation: bool, mark: PromptMark| {
            let mut info = VTermLineInfo::default();
            info.set_continuation(continuation);
            info.set_prompt_mark(mark);
            info
        };
        let cells = |text: &str| -> Vec<VTermScreenCell> {
            text.bytes()
                .map(|byte| VTermScreenCell {
                    schar: Schar::from(byte),
                    width: 1,
                    ..VTermScreenCell::default()
                })
                .collect()
        };
        for (marks, free, expected) in [
            ([pr, none], 2, [pr, none]),
            ([pr, co], 2, [pr, co]),
            ([none, pr], 2, [none, co]),
            ([pr, none], 1, [none, none]),
            ([pr, pr], 1, [co, none]),
        ] {
            let (vt, state, _) = start(2, 10, "y\r\nz");
            VT_TEST_STATE.with_borrow_mut(|st| {
                st.sb_lines = vec![
                    (cells(&rep("p", 8)), mark(false, marks[0])),
                    (cells(&rep("q", 8)), mark(true, marks[1])),
                ];
            });
            resize(2 + free, 10, vt);
            clear_test_output();
            prompt_marks(&expected, state);
            vterm_free(vt);
        }
    }

    #[test]
    fn spec_69screen_resize_rewraps_the_straddling_line() {
        // A re-wrap takes back the rows of history that the screen's first row continues, up to
        // the row that starts its line, re-wraps them with the line's rows on the screen and puts
        // the rows that don't fit back into history, as libghostty-vt re-wraps a whole line. The
        // rows of other lines in history stay as they are (#909).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let start = |rows: i32, cols: i32, output: &[u8]| {
            let vt = init();
            VT_TEST_STATE.with_borrow_mut(|st| {
                st.sb_keep = true;
                st.sb_lines.clear();
            });
            resize(rows, cols, vt);
            let state = wantstate(vt, StateOpts::default());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    b: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            reset(Some(state), Some(screen));
            push(output, vt);
            clear_test_output();
            (vt, state, screen)
        };
        // The text of a row's cells, each character once, and whether the row continues a line.
        let text = |cells: &[VTermScreenCell]| {
            let mut out = Vec::new();
            let mut col = 0;
            while col < cells.len() {
                let cell = &cells[col];
                if cell.schar != 0 && cell.schar != u32::MAX {
                    format_schar(&mut out, cell.schar);
                    out.push(b' ');
                }
                col += cell.width.max(1) as usize;
            }
            String::from_utf8(out).unwrap()
        };
        // History, the oldest row first, then the screen's rows, without blank rows at the end.
        let all_rows = |vt: TestVt, screen_rows: i32| {
            let mut rows: Vec<(String, bool)> = VT_TEST_STATE.with_borrow(|st| {
                st.sb_lines
                    .iter()
                    .map(|(cells, info)| (text(cells), info.continuation()))
                    .collect()
            });
            for row in 0..screen_rows {
                let cells: Vec<VTermScreenCell> = (0..vt.cols())
                    .map(|col| {
                        let mut cell = VTermScreenCell::default();
                        TEST_VT.with_borrow(|v| {
                            vterm_screen_get_cell(
                                v.as_ref().unwrap().screen_ref(),
                                VTermPos { row, col },
                                &mut cell,
                            );
                        });
                        cell
                    })
                    .collect();
                let info = TEST_VT.with_borrow(|v| {
                    vterm_state_get_lineinfo(v.as_ref().unwrap().state_ref(), row)
                });
                rows.push((text(&cells), info.continuation()));
            }
            while rows
                .last()
                .is_some_and(|(text, wrap)| text.is_empty() && !wrap)
            {
                rows.pop();
            }
            rows
        };
        let x = |n: usize| "x".repeat(n);
        let xs = |n: usize| format!("sb_pushline 10 ={}", " 78".repeat(n));

        // Wider: `o1` stays in history, and the line's first row comes back to join its other
        // rows. The saved cursor moves with its text.
        let (vt, state, screen) = start(3, 10, format!("o1\r\n{}\r\nab", x(25)).as_bytes());
        push(b"\x1b7\x1b[H", vt);
        resize(3, 20, vt);
        expect(b"sb_popline 20");
        for (row, text) in [x(20), x(5), "ab".to_string()].iter().enumerate() {
            screen_row(row as i32, text.as_bytes(), screen, vt.cols());
        }
        for (row, wrap) in [false, true, false].into_iter().enumerate() {
            lineinfo(row as i32, false, false, wrap, state);
        }
        assert_eq!(VT_TEST_STATE.with_borrow(|st| st.sb_lines.len()), 1);
        push(b"\x1b8", vt);
        cursor(2, 2, state);
        vterm_free(vt);

        // Narrower: the rows of the line that don't fit go back into history at the new width.
        let (vt, state, screen) = start(3, 20, format!("o1\r\n{}\r\nab", x(45)).as_bytes());
        resize(3, 10, vt);
        expect(format!("sb_popline 10\n{}\n{}\n{}", xs(10), xs(10), xs(10)).as_bytes());
        for (row, text) in [x(10), x(5), "ab".to_string()].iter().enumerate() {
            screen_row(row as i32, text.as_bytes(), screen, vt.cols());
        }
        let wraps: Vec<bool> = VT_TEST_STATE
            .with_borrow(|st| st.sb_lines.iter().map(|(_, i)| i.continuation()).collect());
        assert_eq!(wraps, [false, false, true, true]);
        for (row, wrap) in [true, true, false].into_iter().enumerate() {
            lineinfo(row as i32, false, false, wrap, state);
        }
        cursor(2, 2, state);
        vterm_free(vt);

        // Every row of a tall line comes back.
        let (vt, state, screen) = start(2, 10, format!("o1\r\n{}", x(95)).as_bytes());
        resize(2, 50, vt);
        expect(&b"sb_popline 50\n".repeat(8)[..8 * 14 - 1]);
        screen_row(0, x(50).as_bytes(), screen, vt.cols());
        screen_row(1, x(45).as_bytes(), screen, vt.cols());
        lineinfo(1, false, false, true, state);
        cursor(1, 45, state);
        vterm_free(vt);

        // A line that starts on the screen's first row takes nothing back, and neither does a
        // resize without reflow.
        let (vt, _, _) = start(2, 10, format!("o1\r\n{}\r\nab", x(10)).as_bytes());
        resize(2, 20, vt);
        expect_nothing();
        vterm_free(vt);
        let (vt, _, _) = start(2, 10, format!("o1\r\n{}", x(25)).as_bytes());
        TEST_VT.with_borrow_mut(|v| {
            vterm_screen_enable_reflow(vterm_obtain_screen(v.as_mut().unwrap()), false);
        });
        resize(2, 20, vt);
        expect_nothing();
        vterm_free(vt);

        // A taller screen whose cursor wasn't on its bottom row adds its new rows below the cursor:
        // the straddling line comes back from history, and the empty line above it stays there.
        let (vt, state, screen) = start(2, 22, format!("\r\n{}\x1b[1;8H", x(72)).as_bytes());
        resize(9, 28, vt);
        clear_test_output();
        screen_row(0, x(28).as_bytes(), screen, vt.cols());
        screen_row(1, x(28).as_bytes(), screen, vt.cols());
        screen_row(2, x(16).as_bytes(), screen, vt.cols());
        for (row, wrap) in [false, true, true, false].into_iter().enumerate() {
            lineinfo(row as i32, false, false, wrap, state);
        }
        cursor(1, 23, state);
        assert_eq!(VT_TEST_STATE.with_borrow(|st| st.sb_lines.len()), 1);
        vterm_free(vt);

        // The primary screen re-wraps while the alternate screen is shown, as libghostty-vt's
        // `Terminal.resize` reflows the primary screen whichever is active, and the cursor that
        // the primary screen saved moves with its text.
        let (vt, state, screen) = start(2, 10, format!("o1\r\n{}\x1b[?1049h", x(25)).as_bytes());
        resize(2, 20, vt);
        expect(b"sb_popline 20");
        push(b"\x1b[?1049l", vt);
        screen_row(0, x(20).as_bytes(), screen, vt.cols());
        screen_row(1, x(5).as_bytes(), screen, vt.cols());
        cursor(1, 5, state);
        vterm_free(vt);

        // A line re-wrapped from history and a short screen has the rows and wraps it has when a
        // tall screen holds all of it, with wide characters at the edge and at one column.
        let wide = "\u{5b57}";
        for line in [
            x(23),
            format!("ab{wide}cdefg{wide}{wide}hi{wide}jklmnopq{wide}r"),
            format!("{}{wide}{}", x(9), x(12)),
        ] {
            for new_cols in [1, 2, 3, 7, 13, 30] {
                for short in [1, 2] {
                    let (vt, _, _) = start(20, 10, line.as_bytes());
                    resize(20, new_cols, vt);
                    let want = all_rows(vt, 20);
                    vterm_free(vt);
                    let (vt, _, _) = start(short, 10, line.as_bytes());
                    resize(short, new_cols, vt);
                    clear_test_output();
                    assert_eq!(
                        all_rows(vt, short),
                        want,
                        "{line} from 10 to {new_cols} columns with {short} rows"
                    );
                    vterm_free(vt);
                }
            }
        }
    }

    #[test]
    fn spec_69screen_resize_splits_the_top_line() {
        // A line that has rows on the new screen keeps them there, and its rows above the top go
        // into history at the new width, after the rows above the line at the old width. A line
        // taken back from history is wrapped onto rows of the new width; if it needs more rows
        // than are free, the cells of its first rows stay in history and the rest come back,
        // as in libghostty-vt (#595). U+6F22 (漢) is 2 columns wide.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let blue: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(129,162,190)";
        let cells = |row: i32, cols: std::ops::Range<i32>, want: &[u8], screen: TestVt| {
            for col in cols {
                screen_cell(row, col, want, screen);
            }
        };
        let vt = init();
        resize(5, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        let history = || ScreenOpts {
            b: true,
            r: true,
            ..ScreenOpts::default()
        };

        // Narrower: `top` goes into history at 10 columns, the line's first row at 5, and its
        // other rows stay, continuing it, on the primary screen whether or not it is active.
        for alt in [false, true] {
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(b"top\r\nabcdefghijklmnopqrstuvwxy\r\nr2", vt);
            if alt {
                push(b"\x1b[?1049h", vt);
            }
            let screen = wantscreen(vt, history());
            resize(5, 5, vt);
            expect(
                b"sb_pushline 10 = 74 6f 70\n\
                  sb_pushline 5 = 61 62 63 64 65",
            );
            if alt {
                // The alternate screen is showing.
                screen_row(0, b"", screen, vt.cols());
                push(b"\x1b[?1049l", vt);
            }
            for (row, text) in [&b"fghij"[..], b"klmno", b"pqrst", b"uvwxy", b"r2"]
                .into_iter()
                .enumerate()
            {
                screen_row(row as i32, text, screen, vt.cols());
                lineinfo(row as i32, false, false, row < 4, state);
            }
            cursor(4, 2, state);
            let _ = wantscreen(
                vt,
                ScreenOpts {
                    r: true,
                    ..ScreenOpts::default()
                },
            );
        }

        // A cursor on a row that goes into history goes to the top-left (#733), and so does a
        // saved cursor there.
        reset(Some(state), Some(screen));
        resize(5, 10, vt);
        push(b"top\r\nabcdefghijklmnopqrstuvwxy\r\nr2", vt);
        push(b"\x1b[2;2H\x1b7\x1b[2;3H", vt);
        resize(5, 5, vt);
        cursor(0, 0, state);
        push(b"\x1b[3;3H\x1b8", vt);
        cursor(0, 0, state);
        vterm_free(vt);

        // Taller: `0123456789` needs two rows at 5 columns and one is free, so `01234` stays in
        // history and `56789` comes back, continuing it; then `01234` comes back.
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        resize(2, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, history());
        reset(Some(state), Some(screen));
        push(b"0123456789\r\nAB\r\nCD", vt);
        expect(b"sb_pushline 10 = 30 31 32 33 34 35 36 37 38 39");
        resize(3, 5, vt);
        expect(b"sb_popline 5 keep 5");
        for (row, text) in [&b"56789"[..], b"AB", b"CD"].into_iter().enumerate() {
            screen_row(row as i32, text, screen, vt.cols());
        }
        lineinfo(0, false, false, true, state);
        cursor(2, 2, state);
        resize(5, 5, vt);
        expect(b"sb_popline 5");
        for (row, text) in [&b"01234"[..], b"56789", b"AB", b"CD", b""]
            .into_iter()
            .enumerate()
        {
            screen_row(row as i32, text, screen, vt.cols());
        }
        lineinfo(0, false, false, false, state);
        cursor(3, 2, state);
        vterm_free(vt);

        // A wide character that would start in the last column goes to the next row and leaves
        // that column as padding (#593), so the rows join without it when they are re-wrapped.
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        resize(2, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, history());
        reset(Some(state), Some(screen));
        push(b"abcd\xe6\xbc\xa2e\r\nX\r\nY", vt);
        clear_test_output();
        resize(4, 5, vt);
        expect(b"sb_popline 5");
        screen_row(0, b"abcd", screen, vt.cols());
        screen_row(1, b"\xe6\xbc\xa2e", screen, vt.cols());
        lineinfo(1, false, false, true, state);
        resize(4, 10, vt);
        screen_row(0, b"abcd\xe6\xbc\xa2e", screen, vt.cols());
        screen_row(1, b"X", screen, vt.cols());
        vterm_free(vt);

        // At width 1 a wide character becomes a blank (#593). The cursor is at the start of `Y`'s
        // row, the bottom row, so the screen takes lines back from history (#760), `Y`'s line has
        // no blank after it to wrap (#654), and three rows are free.
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        resize(2, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, history());
        reset(Some(state), Some(screen));
        push(b"a\xe6\xbc\xa2b\r\nX\r\nY\r", vt);
        clear_test_output();
        resize(5, 1, vt);
        expect(b"sb_popline 1");
        for (row, text) in [&b"a"[..], b"", b"b", b"X", b"Y"].into_iter().enumerate() {
            screen_row(row as i32, text, screen, vt.cols());
        }
        cells(1, 0..1, blank, screen);
        lineinfo(2, false, false, true, state);
        vterm_free(vt);

        // The cells after the text keep their place up to the new right edge, and a row erased to
        // the edge in one color gives that color to the columns it gains (#722); otherwise they
        // are default blanks (#713).
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        resize(2, 10, vt);
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        reset(Some(state), Some(screen));
        push(b"\x1b[44mB\x1b[K\x1b[m\r\nab\r\nX\r\nY", vt);
        clear_test_output();
        resize(4, 15, vt);
        expect(b"sb_popline 15\nsb_popline 15");
        screen_row(0, b"B", screen, vt.cols());
        cells(0, 1..15, blue, screen);
        screen_row(1, b"ab", screen, vt.cols());
        cells(1, 2..15, blank, screen);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_moves_a_cursor_in_history_to_the_top_left() {
        // A cursor whose row goes into history, or off the top of the alternate screen, goes to
        // the top-left, as in libghostty-vt. A pending wrap there becomes a move one column right
        // (#733).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        for (output, rows, cols, pushes, top, at) in [
            // `abc` has no row left at 5 columns.
            (
                &b"abc\r\nABCDEFGHIJ\r\nKLMNOPQR\r\nz\x1b[1;3H"[..],
                5,
                5,
                &b"sb_pushline 10 = 61 62 63"[..],
                &b"ZBCDE"[..],
                (0, 0),
            ),
            // `top` is above a line whose first row goes into history.
            (
                b"top\r\nabcdefghijklmnopqrstuvwxy\r\nr2\x1b[1;3H",
                5,
                5,
                b"sb_pushline 10 = 74 6f 70\nsb_pushline 5 = 61 62 63 64 65",
                b"Zghij",
                (0, 0),
            ),
            // The pending wrap after `xyz` becomes a move to the second column.
            (
                b"top\r\nabcdefghijklmnopqrstuvwxy\r\nr2\x1b[1;8Hxyz",
                5,
                5,
                b"sb_pushline 10 = 74 6f 70     78 79 7a\n\
                  sb_pushline 5 = 61 62 63 64 65",
                b"fZhij",
                (0, 1),
            ),
            // Shorter.
            (
                b"a1\r\nb2\r\nc3\r\nd4\r\ne5\x1b[1;3H",
                3,
                10,
                b"sb_pushline 10 = 61 31\nsb_pushline 10 = 62 32",
                b"Z3",
                (0, 0),
            ),
            // The alternate screen has no history.
            (
                b"\x1b[?1049h\x1b[Ha1\r\nb2\r\nc3\r\nd4\r\ne5\x1b[1;3H",
                3,
                10,
                b"",
                b"Z3",
                (0, 0),
            ),
        ] {
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            reset(Some(state), Some(screen));
            resize(5, 10, vt);
            push(output, vt);
            clear_test_output();
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    b: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            resize(rows, cols, vt);
            if pushes.is_empty() {
                expect_nothing();
            } else {
                expect(pushes);
            }
            cursor(at.0, at.1, state);
            push(b"Z", vt);
            screen_row(0, top, screen, vt.cols());
        }
        vterm_free(vt);
    }

    /// Writes `input` on a reset screen `rows` by `cols` with empty history, resizes it to `new`
    /// rows and columns, and checks what the resize reports, `reports`, then the screen's rows and
    /// the cursor. `text` is the screen's rows joined by line feeds, as libghostty-vt's
    /// `dumpString` writes them, without the blank rows at the bottom (#691).
    #[allow(clippy::too_many_arguments)]
    fn redraw_case(
        state: TestVt,
        (rows, cols): (i32, i32),
        input: &str,
        new: (i32, i32),
        reports: &[u8],
        text: &str,
        at: (i32, i32),
    ) -> TestVt {
        let vt = state;
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        resize(rows, cols, vt);
        reset(Some(state), Some(screen));
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines.clear());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                b: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        push(input.as_bytes(), vt);
        clear_test_output();
        resize(new.0, new.1, vt);
        if reports.is_empty() {
            expect_nothing();
        } else {
            expect(reports);
        }
        let lines: Vec<&str> = text.split('\n').collect();
        for row in 0..new.0 {
            let line = lines.get(row as usize).copied().unwrap_or("");
            screen_row(row, line.as_bytes(), screen, new.1);
        }
        cursor(at.0, at.1, state);
        screen
    }

    /// Asserts the text and prompt marks of the kept history, the oldest row first.
    fn history(expected: &[(&str, PromptMark)]) {
        let got: Vec<(Vec<Schar>, PromptMark)> = VT_TEST_STATE.with_borrow(|st| {
            st.sb_lines
                .iter()
                .map(|(cells, info)| {
                    let mut text: Vec<Schar> = cells.iter().map(|cell| cell.schar).collect();
                    while text.last() == Some(&0) {
                        text.pop();
                    }
                    (text, info.prompt_mark())
                })
                .collect()
        });
        let want: Vec<(Vec<Schar>, PromptMark)> = expected
            .iter()
            .map(|(text, mark)| (text.bytes().map(Schar::from).collect(), *mark))
            .collect();
        assert_eq!(got, want);
    }

    /// Asserts whether each row of the kept history continues the row above it, the oldest row
    /// first.
    fn history_continuations(expected: &[bool]) {
        let got: Vec<bool> = VT_TEST_STATE.with_borrow(|st| {
            st.sb_lines
                .iter()
                .map(|line| line.1.continuation())
                .collect()
        });
        assert_eq!(got, expected);
    }

    #[test]
    fn spec_69screen_resize_clears_redrawn_prompt() {
        // A resize clears the prompt of a shell that said with OSC 133;A's `redraw` option that it
        // redraws it, as libghostty-vt's `Screen.resize` does (#691). These are libghostty-vt's
        // tests. Its terminal starts as if a prompt had said `redraw=1`, and Nero's as if one had
        // said `redraw=0`, so their prompts say `redraw=1`. With `redraw=1` the prompt is cleared
        // from its first row to the bottom; with `redraw=last`, only the line the cursor is on,
        // which a re-wrap takes from the first marked row that the cursor's row continues. The
        // shell moves up as many rows as its prompt took at the old width to redraw it, so the
        // cleared rows keep their places: a re-wrap makes each of them a blank row of its own,
        // kept if it has a mark or the cursor, and the cursor keeps its column up to the new right
        // edge.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x07");
        let (a1, al) = (osc("A;redraw=1;cl=line"), osc("A;redraw=last;cl=line"));
        let (b, d, i, ps, pc) = (osc("B"), osc("D;0"), osc("I"), osc("P;k=s"), osc("P;k=c"));

        // "Terminal: resize prompt redraw clears prompts that reflow splits or joins". A two-line
        // prompt whose first line is as wide as the screen, as zsh writes powerlevel10k's.
        let two_line = format!("out\r\n{a1}{}R\r\n{ps}> {b}ls", "L".repeat(19));
        let one_line = format!("out\r\n{a1}user@host ~/d $ {b}echo");
        // Bash redraws only the last line of its prompt, from that line's first row.
        let bash = format!("out\r\n{al}first\r\n{ps}abcdefghij");
        let bash_wrapped = format!("out\r\n{al}first\r\n{ps}abcdefghijklmno");
        // Output that wrapped and ended in a carriage return, so the prompt starts on the row
        // that continued the output's.
        let bash_after_cr = format!("0123456789abcdef\r\x1b[K{al}$ ls");
        // A prompt printed over the first row of an old line that wrapped.
        let bash_over_output = format!("0123456789abcdef\x1b[H{al}$ ls");
        // A command that filled its row, after which readline wrote " \r" to wrap.
        let bash_after_full_row = format!("{al}$ {b}: xxxxxxxx \r\x1b[A\x1b[C\x1b[C\r\n\r{al}$ ");
        for (input, cols, new_cols, text, col, row) in [
            (&two_line, 20, 15, "out", 4, 2),
            (&two_line, 20, 25, "out", 4, 2),
            (&one_line, 30, 8, "out", 7, 1),
            (&one_line, 30, 40, "out", 20, 1),
            (&bash, 12, 6, "out\nfirst", 5, 2),
            // One column narrower is enough to split the row above the cursor.
            (&bash_wrapped, 12, 11, "out\nfirst", 3, 3),
            (&bash_wrapped, 12, 20, "out\nfirst", 3, 3),
            (&bash_wrapped, 12, 6, "out\nfirst", 3, 3),
            // The line takes three rows, which a wider screen would join.
            (&bash_wrapped, 6, 20, "out\nfirst", 3, 4),
            // The output above the prompt, the output below it and the previous command aren't
            // part of the line that bash redraws.
            (&bash_after_cr, 12, 20, "0123456789ab", 4, 1),
            (&bash_over_output, 12, 20, "\ncdef", 4, 0),
            (&bash_after_full_row, 12, 20, "$ : xxxxxxxx", 2, 1),
        ] {
            redraw_case(
                state,
                (6, cols),
                input,
                (6, new_cols),
                b"",
                text,
                (row, col),
            );
        }

        // "Terminal: resize prompt redraw keeps the previous prompt when reflow joins rows". Each
        // prompt wrapped onto a second row; joined, both rows still start prompts, so only the
        // second prompt is cleared.
        let two_prompts = format!("out\r\n{a1}P1-abcdefghijk$ {b}\r\n{d}{a1}P2-abcdefghijk$ {b}ls");
        redraw_case(
            state,
            (8, 10),
            &two_prompts,
            (8, 30),
            b"",
            "out\nP1-abcdefghijk$ ",
            (3, 8),
        );
        prompt_marks(&[no, pr, pr, co], state);

        // "Terminal: resize prompt redraw doesn't pile up prompts when zsh redraws". After each
        // resize, zsh writes two carriage returns, CUU by the rows that its prompt took above the
        // cursor at the old width, ED 0, then its prompt. The prompt's first line is padded to the
        // screen's width, so it always took one row.
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        resize(10, 80, vt);
        reset(Some(state), Some(screen));
        for (k, cols) in [80, 60, 80, 60, 80, 100, 80, 40, 80]
            .into_iter()
            .enumerate()
        {
            if k > 0 {
                resize(10, cols, vt);
            }
            let start = if k == 0 {
                "out\r\n"
            } else {
                "\r\r\x1b[A\x1b[J"
            };
            let first = format!("LEFT{}RIGHT", " ".repeat(cols as usize - 9));
            push(format!("{start}{a1}{first}\r\n{ps}> {b}ls").as_bytes(), vt);
            for (row, text) in [&b"out"[..], first.as_bytes(), b"> ls"]
                .into_iter()
                .enumerate()
            {
                screen_row(row as i32, text, screen, cols);
            }
            for row in 3..10 {
                screen_row(row, b"", screen, cols);
            }
            cursor(2, 4, state);
        }

        // libghostty-vt's Screen tests: "resize more cols with cursor at prompt", "... not at
        // prompt" (OSC 133;I's input ends at the line feed), "resize with prompt_redraw last
        // clears only one line" and "... multiline prompt clears only last line".
        let a1 = osc("A;redraw=1");
        let al = osc("A;redraw=last");
        redraw_case(
            state,
            (3, 10),
            &format!("ABCDE\r\n{a1}> {i}echo"),
            (3, 20),
            b"",
            "ABCDE",
            (1, 6),
        );
        redraw_case(
            state,
            (3, 10),
            &format!("ABCDE\r\n{a1}> {i}echo\r\noutput"),
            (3, 20),
            b"",
            "ABCDE\n> echo\noutput",
            (2, 6),
        );
        redraw_case(
            state,
            (4, 10),
            &format!("ABCDE\r\n{al}> {b}hello\r\nworld"),
            (4, 20),
            b"",
            "ABCDE\n> hello",
            (2, 5),
        );
        redraw_case(
            state,
            (5, 20),
            &format!("{al}line1\r\n{pc}line2\r\n{pc}line3"),
            (5, 30),
            b"",
            "line1\nline2",
            (2, 5),
        );
        // A secondary prompt after a command's output starts where the output ends: going up from
        // a row that continues a prompt, `nextLeftUp` stops at the first row without a mark.
        let c = osc("C");
        redraw_case(
            state,
            (6, 10),
            &format!("o1\r\n{a1}p$ {b}cmd{c}\r\nres\r\n{ps}q$ {b}c2"),
            (6, 20),
            b"",
            "o1\np$ cmd\nres",
            (3, 5),
        );
        // With `redraw=last`, output that wrapped onto the row where a prompt starts isn't part of
        // the line that the shell redraws.
        let wrapped_output = format!(
            "{al}$ {b}run{c}\r\n{}\r{}p$ {b}cmd",
            "w".repeat(15),
            osc("P")
        );
        redraw_case(
            state,
            (6, 10),
            &wrapped_output,
            (6, 20),
            b"",
            "$ run\nwwwwwwwwww",
            (2, 6),
        );
        // A cleared row with a mark below the cursor stays, as a blank row, so the rows above it
        // that no longer fit go into history; libghostty-vt's `reflowBlankRow` doesn't defer a
        // row with a mark.
        let marked_below = format!("{}\r\n{a1}p$ {b}\r\n\r\n\x1b[2A\x1b[4G", "a".repeat(25));
        redraw_case(
            state,
            (6, 10),
            &marked_below,
            (6, 5),
            b"sb_pushline 5 = 61 61 61 61 61\nsb_pushline 5 = 61 61 61 61 61",
            "aaaaa\naaaaa\naaaaa",
            (3, 3),
        );
        prompt_marks(&[no, no, no, pr, co, co], state);
        // A smaller height first removes the blank rows at the bottom, whatever their marks, as
        // libghostty-vt's `trimTrailingBlankRows` does, so a cleared row that it removes isn't
        // kept and the rows above it stay on the screen (#756).
        let trimmed = format!("o1\r\n{a1}p$ {b}\r\n\r\n\r\n\r\n\x1b[4A\x1b[4G");
        redraw_case(state, (6, 10), &trimmed, (4, 20), b"", "o1", (1, 3));
        prompt_marks(&[no, pr, co, co], state);
        // The cleared rows hold blanks with the default colors and no attributes, as the blanks a
        // resize creates do (#713), not the prompt's colors.
        let blank: &[u8] = b"{} width=1 attrs={} fg=rgb(240,240,240) bg=rgb(0,0,0)";
        let colored = format!("o1\r\n{a1}\x1b[4;31;44mp$ {b}cmd");
        for new in [(6, 20), (5, 10)] {
            let screen = redraw_case(state, (6, 10), &colored, new, b"", "o1", (1, 6));
            for col in 0..new.1 {
                screen_cell(1, col, blank, screen);
            }
        }
        // Without a re-wrap, a cleared row loses the padding that a wide character that wrapped
        // left at its end, as libghostty-vt's `clearCells` clears that cell, so a later re-wrap
        // keeps the row's last column (#592). U+FF10 is 2 columns wide.
        let screen = redraw_case(
            state,
            (4, 10),
            &format!("{a1}p$ {b}abcdef\u{ff10}"),
            (3, 10),
            b"",
            "",
            (1, 2),
        );
        push(format!("\x1b[1;1Hp$ \x1b[2;3Hzz{c}").as_bytes(), vt);
        resize(3, 20, vt);
        screen_row(0, format!("p${}zz", " ".repeat(10)).as_bytes(), screen, 20);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_wrap_ends_wrap_that_resize_broke() {
        // A cursor saved with DECSC while it waits to wrap at the end of a prompt's row keeps
        // waiting at the new right edge when a narrower screen clears the prompt, and the row
        // below, which continued that row, counts with the line above it for 'scrollback'. Text
        // written after DECRC wraps into that row, which makes it a row of the line above it again
        // (#981).
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(
            vt,
            ScreenOpts {
                a: true,
                r: true,
                ..ScreenOpts::default()
            },
        );
        resize(6, 10, vt);
        reset(Some(state), Some(screen));
        push(b"out\r\n\x1b]133;A;redraw=1\x07AAAAAAAAAA\x1b7B", vt);
        resize(6, 8, vt);
        cursor(2, 1, state);
        assert!(broken_wrap(2, state));
        push(b"\x1b8C", vt);
        cursor(2, 1, state);
        assert!(!broken_wrap(2, state));
        lineinfo(2, false, false, true, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_prompt_redraw_conditions() {
        // When a resize clears the prompt, as in libghostty-vt (#691). OSC 133;A and N set the
        // `redraw` option, which lasts until an A or N with a valid one. The first `redraw` option
        // decides, and a value other than 0, 1 or last changes nothing. P doesn't set it. The
        // prompt is cleared only while the primary screen's cursor writes a prompt or input, and
        // only when the size changes. Only the primary screen's prompt is cleared, also while the
        // alternate screen shows. When only the height changes, the cleared rows keep their places
        // and lose only their text.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let osc = |text: &str| format!("\x1b]133;{text}\x07");
        let (b, c, ps) = (osc("B"), osc("C"), osc("P;k=s"));
        let a = |options: &str| osc(&format!("A;{options}"));
        let wider = |input: &str, text: &str, at: (i32, i32)| {
            redraw_case(state, (6, 10), input, (6, 20), b"", text, at)
        };
        let prompt = |options: &str| format!("o1\r\n{}p$ {b}cmd", a(options));
        let next = |first: &str, options: &str| {
            format!(
                "o1\r\n{}p$ {b}cmd{c}\r\nres\r\n{}q$ {b}c2",
                a(first),
                a(options)
            )
        };

        wider(&prompt("redraw=1"), "o1", (1, 6));
        wider(&prompt("redraw=last"), "o1", (1, 6));
        wider(&prompt("redraw=0"), "o1\np$ cmd", (1, 6));
        wider(&prompt("aid=1"), "o1\np$ cmd", (1, 6));
        wider(
            &format!("o1\r\n{}p$ {b}cmd", osc("N;redraw=1")),
            "o1",
            (1, 6),
        );
        // The option lasts.
        wider(&next("redraw=1", "aid=1"), "o1\np$ cmd\nres", (3, 5));
        wider(
            &next("redraw=1", "redraw=0"),
            "o1\np$ cmd\nres\nq$ c2",
            (3, 5),
        );
        wider(&next("redraw=0", "redraw=1"), "o1\np$ cmd\nres", (3, 5));
        // The first `redraw` option decides; an invalid value changes nothing.
        wider(&prompt("redraw=1;redraw=0"), "o1", (1, 6));
        wider(&prompt("redraw=0;redraw=1"), "o1\np$ cmd", (1, 6));
        wider(&next("redraw=1", "redraw=x"), "o1\np$ cmd\nres", (3, 5));
        wider(
            &next("redraw=1", "redraw=x;redraw=0"),
            "o1\np$ cmd\nres",
            (3, 5),
        );
        wider(&next("redraw=1", "redraw="), "o1\np$ cmd\nres", (3, 5));
        wider(&next("redraw=1", "xredraw=0"), "o1\np$ cmd\nres", (3, 5));
        wider(&next("redraw=1", "redrawn=0"), "o1\np$ cmd\nres", (3, 5));
        // P doesn't set it.
        wider(
            &format!(
                "o1\r\n{}p$ {b}cmd{c}\r\n{}q$ {b}c2",
                a("redraw=0"),
                osc("P;redraw=1")
            ),
            "o1\np$ cmd\nq$ c2",
            (2, 5),
        );
        // Not while the cursor writes output.
        wider(
            &format!("{}{c}\r\nres", prompt("redraw=1")),
            "o1\np$ cmd\nres",
            (2, 3),
        );
        // Not without a change of size.
        redraw_case(
            state,
            (6, 10),
            &prompt("redraw=1"),
            (6, 10),
            b"",
            "o1\np$ cmd",
            (1, 6),
        );
        // A smaller height: the rows keep their places. With `redraw=last`, only the cursor's
        // row is cleared.
        let two_rows = |options: &str| format!("o1\r\n{}dir\r\n{ps}> {b}cmd", a(options));
        redraw_case(
            state,
            (6, 10),
            &two_rows("redraw=1"),
            (5, 10),
            b"",
            "o1",
            (2, 5),
        );
        redraw_case(
            state,
            (6, 10),
            &two_rows("redraw=last"),
            (5, 10),
            b"",
            "o1\ndir",
            (2, 5),
        );
        redraw_case(
            state,
            (6, 10),
            &two_rows("redraw=last"),
            (5, 20),
            b"",
            "o1\ndir",
            (2, 5),
        );
        // A greater height.
        redraw_case(
            state,
            (6, 10),
            &two_rows("redraw=1"),
            (8, 10),
            b"",
            "o1",
            (2, 5),
        );

        // The alternate screen's prompt stays.
        let alt = format!("\x1b[?1049h{}p$ {b}cmd", a("redraw=1"));
        wider(&alt, "p$ cmd", (0, 6));
        // The primary screen's is cleared while the alternate screen shows. Its saved cursor
        // keeps its column up to the new right edge, as the cursor does.
        let screen = redraw_case(
            state,
            (6, 10),
            &format!("{}\x1b[?1049h", prompt("redraw=1")),
            (6, 4),
            b"",
            "",
            (1, 3),
        );
        push(b"\x1b[?1049lZ", vt);
        for (row, text) in [&b"o1"[..], b"   Z", b""].into_iter().enumerate() {
            screen_row(row as i32, text, screen, 4);
        }
        // A prompt on the alternate screen doesn't clear the output of the primary screen.
        let screen = redraw_case(
            state,
            (6, 10),
            &format!(
                "{}{c}\r\nres\x1b[?1049h\x1b[H{}q$ ",
                prompt("redraw=1"),
                a("redraw=1")
            ),
            (6, 4),
            b"",
            "q$ ",
            (0, 3),
        );
        push(b"\x1b[?1049lZ", vt);
        for (row, text) in [&b"o1"[..], b"p$ c", b"md", b"resZ"]
            .into_iter()
            .enumerate()
        {
            screen_row(row as i32, text, screen, 4);
        }
        // The saved cursor of the screen that shows. Rows above the cursor are searched for the
        // prompt, so the cursor is below it.
        let screen = redraw_case(
            state,
            (6, 10),
            &format!("{}\x1b7\x1b[4;2H", prompt("redraw=1")),
            (6, 20),
            b"",
            "o1",
            (3, 1),
        );
        push(b"\x1b8Z", vt);
        screen_row(1, b"      Z", screen, 20);
        // It keeps its column up to the new right edge, also through a later resize that clears
        // nothing.
        let screen = redraw_case(
            state,
            (6, 10),
            &format!("{}\x1b7\x1b[2;3H", prompt("redraw=1")),
            (6, 4),
            b"",
            "o1",
            (1, 2),
        );
        push(c.as_bytes(), vt);
        resize(6, 10, vt);
        push(b"\x1b8Z", vt);
        screen_row(1, b"   Z", screen, 10);

        // RIS returns the option to `redraw=0`, as the terminal starts; libghostty-vt sets
        // `redraw=1`. DECSTR keeps it, as in libghostty-vt.
        wider(
            &format!("{}\x1bc{}", a("redraw=1"), prompt("aid=1")),
            "o1\np$ cmd",
            (1, 6),
        );
        wider(
            &format!("{}\x1b[!p{}", a("redraw=1"), prompt("aid=1")),
            "o1",
            (1, 6),
        );
        vterm_free(vt);
    }

    #[test]
    fn spec_69screen_resize_clears_prompt_in_history() {
        // A prompt that starts in history is cleared there too, as in libghostty-vt, whose
        // history is rows of the same page list (#691). Nero's history doesn't re-wrap, so before
        // the resize `sb_blank` clears its newest rows that belong to the prompt, and the rows
        // that a greater height takes back come back blank. A row that the resize moves into
        // history goes there blank.
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        VT_TEST_STATE.with_borrow_mut(|st| st.sb_keep = true);
        let state = wantstate(vt, StateOpts::default());
        let (no, pr, co) = (
            PromptMark::None,
            PromptMark::Prompt,
            PromptMark::Continuation,
        );
        let osc = |text: &str| format!("\x1b]133;{text}\x07");
        let (a1, al, b) = (osc("A;redraw=1"), osc("A;redraw=last"), osc("B"));

        // A prompt taller than the screen.
        let tall = format!("out1\r\nout2\r\n{a1}p1\r\np2\r\np3\r\np4\r\np5\r\np6\r\np7$ {b}cmd");
        redraw_case(state, (6, 10), &tall, (6, 8), b"sb_blank 1", "", (5, 7));
        history(&[("out1", no), ("out2", no), ("", pr)]);
        prompt_marks(&[co, co, co, co, co, co], state);
        redraw_case(
            state,
            (6, 10),
            &tall,
            (5, 10),
            b"sb_blank 1\nsb_pushline 10 continuation =",
            "",
            (4, 7),
        );
        history(&[("out1", no), ("out2", no), ("", pr), ("", co)]);

        // A smaller height moves cleared rows into history blank, and a greater one takes them
        // back blank.
        let below = format!("o1\r\n{a1}p$ {b}cmd\r\nmore");
        redraw_case(
            state,
            (4, 10),
            &below,
            (1, 10),
            b"sb_pushline 10 = 6f 31\nsb_pushline 10 prompt =",
            "",
            (0, 4),
        );
        prompt_marks(&[co], state);
        let three = format!("o1\r\n{a1}p1\r\np2\r\np3$ {b}c");
        redraw_case(
            state,
            (2, 10),
            &three,
            (4, 10),
            b"sb_blank 1\nsb_popline 10\nsb_popline 10",
            "o1",
            (3, 5),
        );
        history(&[]);
        prompt_marks(&[no, pr, co, co], state);

        // With `redraw=last`, the line goes back into history through the rows the cursor's row
        // continues, while each is marked and continues the one above it, as libghostty-vt's
        // history rows keep their wraps (#765). A re-wrap makes each of them a line of its own.
        let input = format!("o1\r\n{al}p$ {b}abcdefghijklmnopqrs");
        redraw_case(state, (2, 10), &input, (2, 20), b"sb_blank 1", "", (1, 2));
        history(&[("o1", no), ("", pr)]);
        history_continuations(&[false, false]);
        let input = format!("o1\r\n{al}p$ {b}abcdefghijklmnopqrstuvwxyz0AB");
        redraw_case(state, (2, 10), &input, (2, 20), b"sb_blank 2", "", (1, 2));
        history(&[("o1", no), ("", pr), ("", co)]);
        history_continuations(&[false, false, false]);
        // When the newest row of history holds output that wrapped onto the prompt's row, the line
        // doesn't go into history.
        let wrapped = format!(
            "{al}$ {b}run{}\r\n{}\r{}p$ {b}cmd",
            osc("C"),
            "w".repeat(15),
            osc("P")
        );
        redraw_case(state, (1, 10), &wrapped, (1, 20), b"", "", (0, 6));
        history(&[("$ run", pr), ("wwwwwwwwww", no)]);
        // Nor does it go past such a row deeper in history, as libghostty-vt's
        // `promptRedrawStart` stops at a row without a mark (#765).
        let deep = format!(
            "{al}$ {b}run{}\r\n{}\r{}p$ {b}{}",
            osc("C"),
            "w".repeat(15),
            osc("P"),
            "x".repeat(20)
        );
        redraw_case(state, (1, 10), &deep, (1, 20), b"sb_blank 2", "", (0, 3));
        history(&[("$ run", pr), ("wwwwwwwwww", no), ("", pr), ("", co)]);
        history_continuations(&[false, false, false, false]);
        // The rows of the line that have no mark stay, here a command's output that wrapped onto
        // the cursor's row; only the prompt's row in history is cleared.
        let output = format!("{al}$ {b}cmd{}{}{b}", osc("C"), "x".repeat(12));
        redraw_case(
            state,
            (1, 10),
            &output,
            (1, 20),
            b"sb_blank 1",
            "xxxxxxx",
            (0, 7),
        );
        history(&[("", pr)]);
        // A row that continues a cleared row starts a line of its own, as the re-wrap makes it on
        // the screen, also when the resize moves it into history, as libghostty-vt's
        // `reflowBlankRow` ends the line at a blanked row. Here it is output that wrapped onto the
        // prompt's row, below the cursor that the shell moved back up.
        let after = format!("{al}p$ {b}aaaaaaa{}o\r\nx\r\ny{b}\x1b[H", osc("C"));
        redraw_case(
            state,
            (4, 10),
            &after,
            (2, 5),
            b"sb_pushline 10 prompt =\nsb_pushline 10 = 6f",
            "x\ny",
            (0, 0),
        );
        history(&[("", pr), ("o", no)]);
        history_continuations(&[false, false]);
        // So does the screen's first row when the newest rows of history are cleared.
        let first = format!(
            "{al}$ {b}cmd{}{}\r\nyy\r\nzz{b}\x1b[1;8H",
            osc("C"),
            "x".repeat(12)
        );
        redraw_case(
            state,
            (3, 10),
            &first,
            (2, 20),
            b"sb_blank 1\nsb_pushline 10 = 78 78 78 78 78 78 78",
            "yy\nzz",
            (0, 0),
        );
        history(&[("", pr), ("xxxxxxx", no)]);
        history_continuations(&[false, false]);
        // Without a re-wrap, only the cursor's row; a greater height takes back the newest row of
        // history, which the prompt continues but the cleared row doesn't include.
        redraw_case(
            state,
            (2, 10),
            &input,
            (3, 10),
            b"sb_popline 10",
            "hijklmnopq\nrstuvwxyz0",
            (2, 2),
        );

        // When the rows that continue a prompt reach the oldest row, history dropped the prompt's
        // first row, and the prompt is cleared from the oldest of them, on the screen or in
        // history. libghostty-vt clears it only from the first of them that it finds, the
        // cursor's row here, which leaves the others above the prompt that the shell redraws
        // (#691).
        for (input, reports, kept) in [
            ("c1\r\nc2", &b""[..], vec![]),
            ("c1\r\nc2\r\nc3", &b"sb_blank 1"[..], vec![("", co)]),
        ] {
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            resize(2, 10, vt);
            reset(Some(state), Some(screen));
            VT_TEST_STATE.with_borrow_mut(|st| st.sb_lines.clear());
            let screen = wantscreen(
                vt,
                ScreenOpts {
                    a: true,
                    b: true,
                    r: true,
                    ..ScreenOpts::default()
                },
            );
            push(format!("{a1}p0\r\n{input}").as_bytes(), vt);
            VT_TEST_STATE
                .with_borrow_mut(|st| assert_eq!(st.sb_lines.remove(0).1.prompt_mark(), pr));
            clear_test_output();
            resize(2, 20, vt);
            if reports.is_empty() {
                expect_nothing();
            } else {
                expect(reports);
            }
            history(&kept);
            screen_row(0, b"", screen, 20);
            screen_row(1, b"", screen, 20);
            cursor(1, 2, state);
        }
        vterm_free(vt);
    }

    #[test]
    fn spec_90vttest_01_movement_3() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let state = wantstate(vt, StateOpts::default());
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(Some(state), Some(screen));
        push(b"A B C D E F G H I", vt);
        push(b"\r\n", vt);
        push(b"A\x1b[2\x08CB\x1b[2\x08CC\x1b[2\x08CD\x1b[2\x08CE\x1b[2\x08CF\x1b[2\x08CG\x1b[2\x08CH\x1b[2\x08CI", vt);
        push(b"\r\n", vt);
        push(b"A \x1b[\r2CB\x1b[\r4CC\x1b[\r6CD\x1b[\r8CE\x1b[\r10CF\x1b[\r12CG\x1b[\r14CH\x1b[\r16CI", vt);
        push(b"\r\n", vt);
        push(b"A \x1b[1\x0bAB \x1b[1\x0bAC \x1b[1\x0bAD \x1b[1\x0bAE \x1b[1\x0bAF \x1b[1\x0bAG \x1b[1\x0bAH \x1b[1\x0bAI \x1b[1\x0bA", vt);
        for i in 0..=2 {
            screen_row(i, b"A B C D E F G H I", screen, 80);
        }
        screen_row(3, b"A B C D E F G H I ", screen, 80);
        cursor(3, 18, state);
        vterm_free(vt);
    }

    #[test]
    fn spec_90vttest_01_movement_4() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"\x1b[00000000004;000000001HT", vt);
        push(b"\x1b[00000000004;000000002Hh", vt);
        push(b"\x1b[00000000004;000000003Hi", vt);
        push(b"\x1b[00000000004;000000004Hs", vt);
        push(b"\x1b[00000000004;000000005H ", vt);
        push(b"\x1b[00000000004;000000006Hi", vt);
        push(b"\x1b[00000000004;000000007Hs", vt);
        push(b"\x1b[00000000004;000000008H ", vt);
        push(b"\x1b[00000000004;000000009Ha", vt);
        push(b"\x1b[00000000004;0000000010H ", vt);
        push(b"\x1b[00000000004;0000000011Hc", vt);
        push(b"\x1b[00000000004;0000000012Ho", vt);
        push(b"\x1b[00000000004;0000000013Hr", vt);
        push(b"\x1b[00000000004;0000000014Hr", vt);
        push(b"\x1b[00000000004;0000000015He", vt);
        push(b"\x1b[00000000004;0000000016Hc", vt);
        push(b"\x1b[00000000004;0000000017Ht", vt);
        push(b"\x1b[00000000004;0000000018H ", vt);
        push(b"\x1b[00000000004;0000000019Hs", vt);
        push(b"\x1b[00000000004;0000000020He", vt);
        push(b"\x1b[00000000004;0000000021Hn", vt);
        push(b"\x1b[00000000004;0000000022Ht", vt);
        push(b"\x1b[00000000004;0000000023He", vt);
        push(b"\x1b[00000000004;0000000024Hn", vt);
        push(b"\x1b[00000000004;0000000025Hc", vt);
        push(b"\x1b[00000000004;0000000026He", vt);
        screen_row(3, b"This is a correct sentence", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_90vttest_02_screen_3() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"\x1b[?6h", vt);
        push(b"\x1b[23;24r", vt);
        push(b"\n", vt);
        push(b"Bottom", vt);
        push(b"\x1b[1;1H", vt);
        push(b"Above", vt);
        screen_row(22, b"Above", screen, 80);
        screen_row(23, b"Bottom", screen, 80);
        vterm_free(vt);
    }

    #[test]
    fn spec_90vttest_02_screen_4() {
        let _guard = VTERM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_test_output();
        let vt = init();
        let screen = wantscreen(vt, ScreenOpts::default());
        reset(None, Some(screen));
        push(b"\x1b[?6l", vt);
        push(b"\x1b[23;24r", vt);
        push(b"\x1b[24;1H", vt);
        push(b"Bottom", vt);
        push(b"\x1b[1;1H", vt);
        push(b"Top", vt);
        screen_row(23, b"Bottom", screen, 80);
        screen_row(0, b"Top", screen, 80);
        vterm_free(vt);
    }
}
