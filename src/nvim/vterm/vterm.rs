//! Core VTerm instance management and output buffering (`src/nvim/vterm/vterm.c`).
#![forbid(unsafe_code)]

use crate::terminal::TermId;
use crate::vterm::mouse::{VTerm, VTermOut};
use crate::vterm::parser::NORMAL;
use crate::vterm::pen::{
    VTERM_ATTR_BACKGROUND, VTERM_ATTR_BASELINE, VTERM_ATTR_BLINK, VTERM_ATTR_BOLD,
    VTERM_ATTR_CONCEAL, VTERM_ATTR_DIM, VTERM_ATTR_FONT, VTERM_ATTR_FOREGROUND, VTERM_ATTR_ITALIC,
    VTERM_ATTR_OVERLINE, VTERM_ATTR_REVERSE, VTERM_ATTR_SMALL, VTERM_ATTR_STRIKE,
    VTERM_ATTR_UNDERLINE, VTERM_ATTR_UNDERLINE_COLOR, VTERM_ATTR_URI, VTERM_VALUETYPE_BOOL,
    VTERM_VALUETYPE_COLOR, VTERM_VALUETYPE_INT, VTermAttr, VTermRect, VTermValueType,
};
use crate::vterm::screen::VTermScreen;
use crate::vterm::state::VT_MODE_UTF8;

pub type VTermOutputCallback = Option<fn(s: &[u8], user: Option<&mut TermId>)>;

/// Create a new `VTerm` instance of size `rows` x `cols` (`vterm_new`).
pub fn vterm_new(rows: i32, cols: i32) -> VTerm {
    let mut vt = VTerm::new();
    vt.rows = rows;
    vt.cols = cols;
    vt.parser.state = NORMAL;
    vt.parser.callbacks = None;
    vt.parser.emit_nul = false;
    vt
}

/// The size of the terminal's grid. In 132-column mode its width differs from the size that
/// `vterm_set_size` last gave it (#644).
pub fn vterm_get_size(vt: &VTerm, rowsp: &mut i32, colsp: &mut i32) {
    if let Some(state) = vt.state.as_deref() {
        *rowsp = state.rows;
        *colsp = state.cols;
    } else {
        *rowsp = vt.rows;
        *colsp = vt.cols;
    }
}

/// The size that `vterm_set_size` last gave the terminal.
pub fn vterm_get_requested_size(vt: &VTerm, rowsp: &mut i32, colsp: &mut i32) {
    *rowsp = vt.rows;
    *colsp = vt.cols;
}

pub fn vterm_set_size(vt: &mut VTerm, rows: i32, cols: i32) {
    if rows < 1 || cols < 1 {
        return;
    }

    vt.rows = rows;
    vt.cols = cols;

    if let Some(callbacks) = vt.parser.callbacks
        && let Some(resize_cb) = callbacks.resize
    {
        let _ = resize_cb(rows, cols, vt.state_mut_opt());
    }
}

pub fn vterm_set_utf8(vt: &mut VTerm, is_utf8: i32) {
    let mut o = vt.out.get();
    if is_utf8 != 0 {
        o.mode |= VT_MODE_UTF8;
    } else {
        o.mode &= !VT_MODE_UTF8;
    }
    vt.out.set(o);
}

pub fn vterm_output_set_callback(vt: &mut VTerm, func: VTermOutputCallback, user: Option<TermId>) {
    let mut o = vt.out.get();
    o.outfunc = func;
    o.outdata = user.unwrap_or(TermId::NULL);
    vt.out.set(o);
}

pub fn vterm_push_output_bytes_slice(vt: &impl VTermOut, payload: &[u8]) {
    let o = vt.vterm_out().get();
    if let Some(func) = o.outfunc {
        let mut tid = o.outdata;
        func(payload, (!tid.is_null()).then_some(&mut tid));
    }
}

/// Appends `ctrl`, a C1 control in its 7-bit form (ESC Fe). The terminal never sends 8-bit C1
/// controls: it talks UTF-8 to the program, where they are malformed text (#544).
fn push_ctrl(buf: &mut Vec<u8>, ctrl: u8) {
    if ctrl >= 0x80 {
        buf.push(0x1b);
        buf.push(ctrl - 0x40);
    } else {
        buf.push(ctrl);
    }
}

pub fn vterm_push_output_ctrl_bytes(vt: &impl VTermOut, ctrl: u8, payload: &[u8]) {
    let mut buf = Vec::with_capacity(2 + payload.len());
    push_ctrl(&mut buf, ctrl);
    buf.extend_from_slice(payload);
    vterm_push_output_bytes_slice(vt, &buf);
}

pub fn vterm_push_output_str_bytes(vt: &impl VTermOut, ctrl: u8, term: bool, payload: &[u8]) {
    let mut buf = Vec::with_capacity(4 + payload.len());
    if ctrl != 0 {
        push_ctrl(&mut buf, ctrl);
    }
    buf.extend_from_slice(payload);
    if term {
        buf.extend_from_slice(b"\x1b\\");
    }
    vterm_push_output_bytes_slice(vt, &buf);
}

pub fn vterm_get_attr_type(attr: VTermAttr) -> VTermValueType {
    match attr {
        VTERM_ATTR_BOLD => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_UNDERLINE => VTERM_VALUETYPE_INT,
        VTERM_ATTR_ITALIC => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_BLINK => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_REVERSE => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_CONCEAL => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_STRIKE => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_FONT => VTERM_VALUETYPE_INT,
        VTERM_ATTR_FOREGROUND => VTERM_VALUETYPE_COLOR,
        VTERM_ATTR_BACKGROUND => VTERM_VALUETYPE_COLOR,
        VTERM_ATTR_SMALL => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_BASELINE => VTERM_VALUETYPE_INT,
        VTERM_ATTR_URI => VTERM_VALUETYPE_INT,
        VTERM_ATTR_DIM => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_OVERLINE => VTERM_VALUETYPE_BOOL,
        VTERM_ATTR_UNDERLINE_COLOR => VTERM_VALUETYPE_COLOR,
        _ => 0,
    }
}

pub fn vterm_scroll_rect(
    mut rect: VTermRect,
    downward: i32,
    rightward: i32,
    moverect: Option<crate::vterm::pen::VTermMoveRectFn<VTermScreen>>,
    eraserect: Option<crate::vterm::pen::VTermEraseFn>,
    mut user: Option<&mut VTermScreen>,
) {
    if downward.abs() >= rect.end_row - rect.start_row
        || rightward.abs() >= rect.end_col - rect.start_col
    {
        if let Some(erase_cb) = eraserect {
            let _ = erase_cb(rect, 0, user);
        }
        return;
    }

    let (src_start_col, src_end_col, dest_start_col, dest_end_col) = if rightward >= 0 {
        (
            rect.start_col + rightward,
            rect.end_col,
            rect.start_col,
            rect.end_col - rightward,
        )
    } else {
        let leftward = -rightward;
        (
            rect.start_col,
            rect.end_col - leftward,
            rect.start_col + leftward,
            rect.end_col,
        )
    };

    let (src_start_row, src_end_row, dest_start_row, dest_end_row) = if downward >= 0 {
        (
            rect.start_row + downward,
            rect.end_row,
            rect.start_row,
            rect.end_row - downward,
        )
    } else {
        let upward = -downward;
        (
            rect.start_row,
            rect.end_row - upward,
            rect.start_row + upward,
            rect.end_row,
        )
    };

    let src = VTermRect {
        start_row: src_start_row,
        end_row: src_end_row,
        start_col: src_start_col,
        end_col: src_end_col,
    };
    let dest = VTermRect {
        start_row: dest_start_row,
        end_row: dest_end_row,
        start_col: dest_start_col,
        end_col: dest_end_col,
    };

    if let Some(move_cb) = moverect {
        let _ = move_cb(dest, src, user.as_deref_mut());
    }

    if downward > 0 {
        rect.start_row = rect.end_row - downward;
    } else if downward < 0 {
        rect.end_row = rect.start_row - downward;
    }

    if rightward > 0 {
        rect.start_col = rect.end_col - rightward;
    } else if rightward < 0 {
        rect.end_col = rect.start_col - rightward;
    }

    if let Some(erase_cb) = eraserect {
        let _ = erase_cb(rect, 0, user);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vterm_get_attr_type_maps_attributes() {
        use crate::vterm::vterm_test::VTERM_N_ATTRS;
        assert_eq!(vterm_get_attr_type(VTERM_ATTR_BOLD), VTERM_VALUETYPE_BOOL);
        assert_eq!(
            vterm_get_attr_type(VTERM_ATTR_UNDERLINE),
            VTERM_VALUETYPE_INT
        );
        assert_eq!(
            vterm_get_attr_type(VTERM_ATTR_FOREGROUND),
            VTERM_VALUETYPE_COLOR
        );
        assert_eq!(
            vterm_get_attr_type(VTERM_ATTR_UNDERLINE_COLOR),
            VTERM_VALUETYPE_COLOR
        );
        assert_eq!(vterm_get_attr_type(VTERM_N_ATTRS), 0);
    }
}
