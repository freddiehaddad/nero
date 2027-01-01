//! VT220/xterm-like terminal emulator (`src/nvim/terminal.c`).
#![forbid(unsafe_code)]

mod lines;

use lines::{LineOp, NewLine, OldLine};

use crate::option::{K_OPT_BUFTYPE, OPT_LOCAL, OptInt, SB_MAX, set_option_value};
use crate::vterm::state::VTERM_SELECTION_PRIMARY;

use crate::api::extmark::nvim_create_namespace;
use crate::api::private::helpers::{
    api_free_object, dict_get_value, dict_set_var, integer_obj, string_obj,
};
use crate::api::private::validate::{Array, Dict, KeyValuePair, NvimString, Object};
use crate::api::tabpage::Buffer;
use crate::api::ui::MAX_SCHAR_SIZE;
use crate::autocmd::{
    AUGROUP_ALL, EVENT_TERMCLOSE, EVENT_TERMENTER, EVENT_TERMLEAVE, EVENT_TERMOPEN,
    EVENT_TERMREQUEST, EVENT_TEXTCHANGEDT, apply_autocmds, apply_autocmds_group, block_autocmds,
    has_event, is_autocmd_blocked, unblock_autocmds,
};
use crate::buffer::{DOBUF_FIRST, DOBUF_WIPE, FileBuf, MAXLNUM, buf_get_changedtick, do_buffer};
use crate::change::{changed_terminal_lines, deleted_lines_buf};
use crate::channel::{
    TerminalOptions, channel_term_close, channel_term_read_pause, channel_term_resize,
    channel_term_resume, channel_term_write,
};
use crate::charset::is_special;
use crate::context::{
    CtxSwitch, ctx_restore, ctx_switch, handle_get_buffer, handle_get_buffer_opt,
    handle_get_window, handle_get_window_opt, is_ctx_win,
};
use crate::cursor::{Colnr, CursorPos, Linenr, check_cursor_col, coladvance};
use crate::cursor_shape::{
    CursorShape, SHAPE_CURSOR, SHAPE_IDX_TERM, cursor_hl_attr, parse_shape_opt, shape_table_entry,
    shape_table_with_mut,
};
use crate::drawscreen::{
    UPD_NOT_VALID, UPD_SOME_VALID, UPD_VALID, redraw_buf_line_later, redraw_buf_range_later,
    redraw_later, redraw_statuslines, setcursor, show_cursor_info_later, showmode,
    status_redraw_buf, unshowmode, update_screen,
};
use crate::eval::typval::{
    TvValue, tv_dict_add_nr, tv_dict_find, tv_dict_set_keys_readonly, tv_list_alloc,
    tv_list_append_bytes, tv_list_append_list,
};
use crate::eval::vars::{
    MAXCOL, VV_LNUM, VV_TERMREQUEST, VV_VIRTNUM, get_globvar_dict, get_vim_var_nr,
    set_vim_var_bytes, set_vim_var_nr,
};
use crate::eval::{K_LIST_LEN_MAY_KNOW_CONST, eval_call_provider, get_v_event, restore_v_event};
use crate::event::r#loop::loop_queues;
use crate::event::multiqueue::{
    Event, MultiQueue, multiqueue_free, multiqueue_move_events, multiqueue_new,
    multiqueue_new_child, multiqueue_process_events, multiqueue_put_event,
};
use crate::event::time::{
    TimeWatcher, TimeWatcherData, time_watcher_close, time_watcher_init, time_watcher_start,
    time_watcher_stop,
};
use crate::ex_docmd::do_cmdline;
use crate::fold::may_have_folds;
use crate::globals::*;
use crate::grid::{schar_get_bytes, schar_len};
use crate::highlight::HlAttrs;
use crate::highlight::{
    HL_BG_INDEXED, HL_FG_INDEXED, RgbValue, WinNormalColors, hl_add_url, hl_combine_attr,
    hl_get_term_attr, syn_attr2entry,
};
use crate::highlight_group::name_to_color;
use crate::input::{
    K_PASTE_START, keypad_main_key, map_execute_lua, merge_modifiers, paste_repeat, requeue_key,
};
use crate::input_cmdatom::{Cmdarg, atom_term_enter};
use crate::keycodes::{
    DEL, ESC, K_BS, K_COMMAND, K_DEL, K_DOWN, K_END, K_F1, K_F2, K_F3, K_F4, K_F5, K_F6, K_F7,
    K_F8, K_F9, K_F10, K_F11, K_F12, K_F13, K_F14, K_F15, K_F16, K_F17, K_F18, K_F19, K_F20, K_F21,
    K_F22, K_F23, K_F24, K_F25, K_HOME, K_IGNORE, K_INS, K_K0, K_K1, K_K2, K_K3, K_K4, K_K5, K_K6,
    K_K7, K_K8, K_K9, K_KCOMMA, K_KDEL, K_KDIVIDE, K_KDOWN, K_KEND, K_KENTER, K_KEQUAL, K_KHOME,
    K_KINS, K_KLEFT, K_KMINUS, K_KMULTIPLY, K_KORIGIN, K_KPAGEDOWN, K_KPAGEUP, K_KPLUS, K_KPOINT,
    K_KRIGHT, K_KUP, K_LEFT, K_LEFTDRAG, K_LEFTMOUSE, K_LEFTRELEASE, K_MIDDLEDRAG, K_MIDDLEMOUSE,
    K_MIDDLERELEASE, K_MOUSEDOWN, K_MOUSELEFT, K_MOUSEMOVE, K_MOUSERIGHT, K_MOUSEUP, K_NOP,
    K_PAGEDOWN, K_PAGEUP, K_RIGHT, K_RIGHTDRAG, K_RIGHTMOUSE, K_RIGHTRELEASE, K_TAB, K_UP,
    K_X1DRAG, K_X1MOUSE, K_X1RELEASE, K_X2DRAG, K_X2MOUSE, K_X2RELEASE, K_ZERO, MOD_MASK_ALT,
    MOD_MASK_CMD, MOD_MASK_CTRL, MOD_MASK_SHIFT, TAB, unsimplify_key,
};
use crate::mark::{K_MARK_ADJUST_TERM, MarkAdjustMode, mark_adjust_buf, mark_col_adjust_buf};
use crate::mbyte::{mb_check_adjust_col, utf_char2slice, utf_slice2char, utf_slice2len};
use crate::memline::{
    ml_append_buf, ml_delete_buf, ml_delete_lines_buf, ml_get_buf_len, ml_replace_buf,
};
use crate::mouse::{
    MSCR_DOWN, MSCR_LEFT, MSCR_RIGHT, MSCR_UP, do_mousescroll, mouse_comp_pos,
    mouse_find_win_inner, vcol2col,
};
use crate::r#move::{
    changed_window_setting, curs_columns, scroll_end_to_bot, show_cursor_under_sms_marker,
    validate_cursor, win_col_off,
};
use crate::msgpack_rpc::packer::ObjHandle;
use crate::option::get_showbreak_value;
use crate::option_vars::*;
use crate::os::env::os_getenv_cstr;
use crate::os::time::os_hrtime;
use crate::plines::{disp_vcol2vcol, getvcol, getvvcol, linetabsize_disp_eol, vcol2disp_vcol};

use crate::state::{
    EditorState, MODE_TERMINAL, SaveVEvent, may_trigger_modechanged, state_enter,
    state_handle_k_event, virtual_active,
};
use crate::strings::format_to_buf;
use crate::ui::{
    ui_busy_start, ui_busy_stop, ui_cursor_shape, ui_flush, ui_mode_info_set, vim_beep,
};
use crate::vterm::history::{HistoryCells, HistoryRow, SbRow, pop_line};
use crate::vterm::key_encode::{self, Key, KeyEvent, Mods};
use crate::vterm::keyboard::{
    VTermColor, VTermStateFull, vterm_keyboard_end_paste, vterm_keyboard_start_paste,
};
use crate::vterm::mouse::{VTerm, VTermPos};
use crate::vterm::mouse_encode::{self, Action as MouseAction, Button as MouseButton};
use crate::vterm::parser::{
    VTERM_TERMINATOR_BEL, VTermStringFragment, VTermTerminator, vterm_input_write,
};
use crate::vterm::pen::{
    VTERM_COLOR_DEFAULT_BG, VTERM_COLOR_DEFAULT_FG, VTERM_COLOR_INDEXED, VTERM_UNDERLINE_CURLY,
    VTERM_UNDERLINE_DASHED, VTERM_UNDERLINE_DOTTED, VTERM_UNDERLINE_DOUBLE, VTERM_UNDERLINE_SINGLE,
    VTermProp, VTermRect, VTermValue, vterm_state_convert_color_to_rgb,
    vterm_state_set_palette_color,
};
use crate::vterm::screen::{
    SbLineRow, VTERM_DAMAGE_SCROLL, VTERM_PROP_ALTSCREEN, VTERM_PROP_REVERSE, VTermLineInfo,
    VTermScreen, VTermScreenCallbacks, VTermScreenCell, VTermScreenCellAttrs, starts_wide,
    vterm_obtain_screen, vterm_screen_enable_altscreen, vterm_screen_enable_reflow,
    vterm_screen_flush_damage, vterm_screen_get_cell, vterm_screen_reset,
    vterm_screen_set_callbacks, vterm_screen_set_damage_merge,
    vterm_screen_set_unrecognised_fallbacks,
};
use crate::vterm::state::{
    VTERM_PROP_CURSORBLINK, VTERM_PROP_CURSORSHAPE, VTERM_PROP_CURSORSHAPE_BAR_LEFT,
    VTERM_PROP_CURSORSHAPE_BLOCK, VTERM_PROP_CURSORSHAPE_UNDERLINE, VTERM_PROP_CURSORVISIBLE,
    VTERM_PROP_PALETTE, VTERM_PROP_SYNCOUTPUT, VTERM_PROP_THEMEUPDATES, VTERM_PROP_TITLE,
    VTermSelectionCallbacks, VTermSelectionMask, VTermStateFallbacks, vterm_obtain_state,
    vterm_state_alternate_scroll_key, vterm_state_focus_in, vterm_state_focus_out,
    vterm_state_key_encode_options, vterm_state_mouse_modes, vterm_state_newline_mode,
    vterm_state_report_size, vterm_state_set_default_cursor,
    vterm_state_set_default_dynamic_colors, vterm_state_set_selection_callbacks,
    vterm_state_set_termprop, vterm_state_set_visible, vterm_state_win32_input_mode,
};
use crate::vterm::vterm::{
    vterm_get_requested_size, vterm_get_size, vterm_new, vterm_output_set_callback, vterm_set_size,
    vterm_set_utf8,
};
use crate::window::{WinInfoInfo, Winopt, may_trigger_win_scrolled_resized, win_valid};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::CStr;

use crate::arglist::ML_EMPTY;
use crate::cmdexpand::CTRL_N;
use crate::drawline::{HL_OVERLINE, HL_STRIKETHROUGH, K_OPT_CULOPT_FLAG_NUMBER};
use crate::eval::funcs::{
    HL_BLINK, HL_BOLD, HL_CONCEALED, HL_DIM, HL_INVERSE, HL_ITALIC, HL_UNDERCURL, HL_UNDERDASHED,
    HL_UNDERDOTTED, HL_UNDERDOUBLE, HL_UNDERLINE,
};
use crate::ex_getln::{CTRL_BSL, CTRL_O, K_EVENT, K_LUA};
use crate::extmark::{K_EXTMARK_NOOP, K_EXTMARK_UNDO, extmark_clear, extmark_splice_quiet};
use crate::search::FORWARD;

const REFRESH_DELAY: u64 = 10;
/// A synchronized update (mode 2026) ends by itself this many milliseconds after the program last
/// started it, as in Ghostty and foot. A program that stops in the middle of a frame would otherwise
/// leave the terminal showing its last frame, and hold the requests and input that wait for the end
/// of the update, until the window is resized (#1034).
const SYNC_LIMIT_MS: u64 = 1000;
/// Under `NVIM_TEST`, an update has no time limit unless this variable gives one in milliseconds, so
/// that tests of the last frame don't depend on the machine's speed (#1034).
const SYNC_LIMIT_TEST_ENV: &CStr = c"__NVIM_TEST_TERM_SYNC_LIMIT";
const TEXTBUF_SIZE: usize = 0x1fff;
/// A row's text stops before a cell once this much is written, so the cell's text and the NUL
/// after it always fit in `textbuf`, as in Neovim's `fetch_row_cells()` (#904).
const TEXTBUF_LIMIT: usize = TEXTBUF_SIZE - MAX_SCHAR_SIZE;
const SELECTIONBUF_SIZE: usize = 0x0400;

const K_OPT_BO_FLAG_TERM: u32 = 0x40000;

const K_OPT_TPF_FLAG_BS: u32 = 0x01;
const K_OPT_TPF_FLAG_HT: u32 = 0x02;
const K_OPT_TPF_FLAG_FF: u32 = 0x04;
const K_OPT_TPF_FLAG_ESC: u32 = 0x08;
const K_OPT_TPF_FLAG_DEL: u32 = 0x10;
const K_OPT_TPF_FLAG_C0: u32 = 0x20;
const K_OPT_TPF_FLAG_C1: u32 = 0x40;

const VTERM_UNDERLINE_OFF: u32 = 0;

const CTRL_AT: i32 = 0;
const CTRL_M: i32 = 13;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermId(u32);

impl TermId {
    pub const NULL: Self = Self(0);

    #[inline(always)]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    #[inline(always)]
    pub const fn borrow(self) -> Self {
        self
    }

    #[inline(always)]
    pub const fn opt(self) -> Option<Self> {
        if self.0 == 0 { None } else { Some(self) }
    }
}

struct TerminalState {
    term: TermId,
    save_rd: i32,
    close: bool,
    got_bsl: bool,
    got_bsl_o: bool,
    cursor_visible: bool,
    save_curwin_handle: ObjHandle,
    save_w_p_cul: bool,
    save_w_p_culopt: Option<std::ffi::CString>,
    save_w_p_culopt_flags: u8,
    save_w_p_cuc: bool,
    save_w_p_so: OptInt,
    save_w_p_siso: OptInt,
    save_w_p_lbr: bool,
    save_w_p_bri: bool,
    /// The window's own 'showbreak', while Terminal mode replaces it with "NONE".
    save_w_p_sbr: Option<OptString>,
}

impl TerminalState {
    const fn new() -> Self {
        Self {
            term: TermId::NULL,
            save_rd: 0,
            close: false,
            got_bsl: false,
            got_bsl_o: false,
            cursor_visible: false,
            save_curwin_handle: 0,
            save_w_p_cul: false,
            save_w_p_culopt: None,
            save_w_p_culopt_flags: 0,
            save_w_p_cuc: false,
            save_w_p_so: 0,
            save_w_p_siso: 0,
            save_w_p_lbr: false,
            save_w_p_bri: false,
            save_w_p_sbr: None,
        }
    }
}

impl EditorState for TerminalState {
    fn check(&mut self) -> i32 {
        terminal_check(self)
    }

    fn execute(&mut self, key: i32) -> i32 {
        terminal_execute(self, key)
    }
}

impl Default for TerminalState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct TermCursor {
    row: i32,
    col: i32,
    shape: i32,
    visible: bool,
    blink: bool,
}

impl TermCursor {
    const fn new() -> Self {
        Self {
            row: 0,
            col: 0,
            shape: 0,
            visible: false,
            blink: false,
        }
    }
}

struct TermPending {
    resize: bool,
    /// The size, rows and columns, that the windows gave the terminal since the last refresh. The
    /// refresh resizes the emulator once, after every window has its new size (#758).
    size: Option<(u16, u16)>,
    cursor: bool,
    /// A palette color, the foreground or background that the program set, or reverse video
    /// (DECSCNM) changed, so every line that the terminal's windows show is drawn again.
    recolor: bool,
    send: Option<std::rc::Rc<std::cell::RefCell<Vec<u8>>>>,
    events: MultiQueue,
}

impl TermPending {
    const fn new() -> Self {
        Self {
            resize: false,
            size: None,
            cursor: false,
            recolor: false,
            send: None,
            events: MultiQueue::NULL,
        }
    }
}

impl Default for TermPending {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Terminal {
    opts: TerminalOptions,
    textbuf: [u8; TEXTBUF_SIZE],
    /// The rows of history, the newest first. Each keeps its OSC 133 prompt mark (#756), whether
    /// it continues the row above it (#765), whether a cleared prompt broke that wrap (#981) and
    /// whether its last column is the padding before a wide character that wrapped (#888), which
    /// it takes back onto the screen.
    sb_buffer: VecDeque<HistoryRow>,
    /// The cells and rows of the newest line of history, which `term_sb_push` keeps; `None` after
    /// another change, until the next push counts them again.
    sb_line: Option<HistoryLine>,
    sb_allocated: bool,
    /// The most printed lines that history keeps, 'scrollback', and the lines that it has: the
    /// rows that don't continue the row before them, the oldest row counting as a start (#971).
    sb_size: usize,
    sb_lines: usize,
    /// The lines that history keeps beyond `sb_size`: as many as resizes moved there from the
    /// screen, less those that they moved back onto it, down to none, up to the most rows that the
    /// screen has had, and none while the screen is as large as it has been (`largest`). They stand
    /// for the lines that the larger screen showed. Output deletes the oldest lines past `sb_size`
    /// plus these, so that narrowing the terminal, printing, and widening it again keeps the lines
    /// that printing alone keeps. Clearing history keeps the count, since the screen still shows
    /// fewer lines (#977).
    sb_extra: usize,
    /// The emulator is resizing, which re-wraps rows into history and back: history drops no line
    /// until `refresh_size()` sets `sb_extra` (#977).
    resizing: bool,
    /// The most rows and columns that the screen has had. `sb_extra` is at most that many rows
    /// (#977).
    largest: (u16, u16),
    /// How many rows left the top of the screen, less those that came back. With the rows of
    /// history, it numbers the rows of history and the screen, counting the oldest row ever
    /// pushed as 0, in a way that output and dropped history don't change (#759).
    sb_rows: u64,
    /// The oldest row of history, by number, that a resize took back onto the screen or cleared
    /// since the last refresh, which writes the lines from the one that had it again (#971).
    sb_touched: Option<u64>,
    /// The emulator was resized since the last refresh, which re-wrapped its rows, so the refresh
    /// matches its lines by their text instead of their rows (#971).
    reflowed: bool,
    /// The lines that the terminal last wrote in its buffer, and the rows that each shows (#971).
    published: lines::Published,
    /// The grid's width at the last refresh. A row of history gives its colors up to the grid's
    /// width (`put_line_attributes()`), so the windows draw every line again when it changes, not
    /// only the lines that the refresh writes (#920).
    drawn_width: i32,
    /// RIS discarded every row since the last refresh, so no line shows the text that its marks
    /// were set on (#556).
    full_reset: bool,
    /// The buffer's changedtick when the terminal last wrote its lines, and whether anything else
    /// changed its text since the terminal opened. While nothing did, each line shows its row or
    /// gets it at the next refresh (#931).
    written_tick: i64,
    edited: bool,
    /// The terminal is writing its rows into its buffer, which can run buffer-update callbacks.
    /// Output sent to it meanwhile waits in `held_output`, and a refresh asked for meanwhile runs
    /// after the one under way (`held_refresh`) (#950).
    writing_buffer: bool,
    held_output: Vec<u8>,
    held_refresh: bool,
    title: Vec<u8>,
    buf_handle: ObjHandle,
    in_altscreen: bool,
    suspended: bool,
    closed: bool,
    destroy: bool,
    /// Whether the terminal may be visible, as its emulator last reported (#645).
    visible: bool,
    /// The held mouse buttons, a bit per `MouseButton` (`ghostty_mouse_buttons`).
    mouse_buttons: u16,
    mouse_encoder: mouse_encode::Encoder,
    invalid_start: i32,
    invalid_end: i32,
    cursor: TermCursor,
    pending: TermPending,
    streamed_paste: bool,
    theme_updates: bool,
    /// The colors of the window whose colors the terminal reports, as the screen last drew it, or
    /// `None` without one (#806).
    win_colors: Option<WinNormalColors>,
    /// The handle of the window that the terminal was last used in: the last window that showed
    /// it as the current window when the screen was drawn, or 0 (#806).
    last_win: ObjHandle,
    /// The default colors that OSC 10, 11, 12 and 21 report, and whether the background is dark,
    /// which `CSI ? 996 n` and mode 2031 report, as the terminal last computed them (#806).
    colors: Option<(DefaultColors, bool)>,
    /// The background changed between dark and light, and `terminal_theme_event()` will tell the
    /// program (#806).
    theme_changed: bool,
    synchronized_output: bool,
    sync_flush_pending: bool,
    /// The program started a synchronized update in the output being written, so
    /// `write_output()` gives the update its time limit (#1034).
    sync_started: bool,
    /// When the synchronized update ends by itself, in milliseconds of `os_hrtime()` (#1034).
    sync_deadline: u64,
    color_set: [bool; 16],
    selection: Vec<u8>,
    termrequest_buffer: Vec<u8>,
    /// The text of the OSC 8 string being received, without the controls `termrequest_buffer`
    /// keeps (#606).
    osc8_buffer: Vec<u8>,
    termrequest_terminator: VTermTerminator,
    pending_uri_attr: Option<i32>,
    refcount: usize,
}

impl Terminal {
    #[inline]
    fn channel_mut(&self) -> std::rc::Rc<crate::channel::Channel> {
        crate::msgpack_rpc::channel::find_channel_opt(self.opts.chan_id).unwrap()
    }

    #[inline]
    fn pending_events(&self) -> MultiQueue {
        self.pending.events
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(events) = self.pending.events.opt() {
            multiqueue_free(events);
        }
        self.pending.events = MultiQueue::NULL;
    }
}

thread_local! {
    static REFRESH_TIMER: TimeWatcher = TimeWatcher::new();
    static REFRESH_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Ends the synchronized updates that reach their time limit (#1034).
    static SYNC_LIMIT_TIMER: TimeWatcher = TimeWatcher::new();
    static SYNC_LIMIT_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How long a synchronized update can last, in milliseconds, or `None` for no limit.
    static SYNC_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// `terminal_visibility_event()` is queued (#645).
    static VISIBILITY_EVENT_PENDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The window of Terminal mode, or 0.
    static TERMINAL_MODE_WIN: std::cell::Cell<ObjHandle> = const { std::cell::Cell::new(0) };
    /// The terminal requests handled while autocommands were blocked, oldest first, which run
    /// their handlers once autocommands are unblocked (#967).
    static BLOCKED_TERMREQUESTS: std::cell::RefCell<VecDeque<Box<TermRequestEvent>>> = const {
        std::cell::RefCell::new(VecDeque::new())
    };
    static INVALIDATED_TERMINALS: std::cell::RefCell<Vec<TermId>> = const {
        std::cell::RefCell::new(Vec::new())
    };
    static TERMINALS: std::cell::RefCell<Vec<Option<Terminal>>> = const {
        std::cell::RefCell::new(Vec::new())
    };
    static VTERMS: std::cell::RefCell<Vec<Option<VTerm>>> = const {
        std::cell::RefCell::new(Vec::new())
    };
    static FREE_TERM_IDS: std::cell::RefCell<Vec<usize>> = const {
        std::cell::RefCell::new(Vec::new())
    };
    static PENDING_TERM_EFFECTS: std::cell::RefCell<Vec<TermEffect>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// Work of an emulator callback that runs editor code, which can reach the terminals again.
///
/// The emulator calls back while `with_vterm_mut()` borrows it, and `term_settermprop()` also
/// borrows the terminal, so callbacks queue such work for `with_vterm_mut()` to run in order once it
/// has released the borrow. Neovim runs it at once, in the middle of processing the output; the
/// queue runs it after that output (#531). Pausing the parser after each title would keep Neovim's
/// timing, at the cost of a parser change on the path that all output takes; reconsider that if code
/// must run before the rest of the output.
enum TermEffect {
    /// Bytes for the program, sent to the channel with ID `chan_id`. Channel IDs are not reused,
    /// unlike terminal IDs, so this cannot reach a terminal that an earlier effect opened.
    Output { chan_id: u64, bytes: Vec<u8> },
    /// A new title for `b:term_title` of the buffer with handle `buf_handle`, whose dict watchers can
    /// run any code. A title in a job's output goes through the job's queue instead (#533).
    Title {
        buf_handle: ObjHandle,
        title: Vec<u8>,
    },
}

/// Queues work for `with_vterm_mut()`, which is borrowing the emulator.
fn queue_term_effect(effect: TermEffect) {
    debug_assert!(VTERMS.with(|cell| cell.try_borrow_mut().is_err()));
    PENDING_TERM_EFFECTS.with(|effects| effects.borrow_mut().push(effect));
}

fn run_term_effect(effect: TermEffect) {
    match effect {
        TermEffect::Output { chan_id, bytes } => {
            let Some(chan) = crate::msgpack_rpc::channel::find_channel_opt(chan_id) else {
                return;
            };
            if with_term_opt(chan.term.get(), |term| !term.closed) == Some(true) {
                channel_term_write(&bytes, &chan);
            }
        }
        TermEffect::Title { buf_handle, title } => term_title_event(buf_handle, &title),
    }
}

#[inline]
fn with_term<R>(id: TermId, f: impl FnOnce(&Terminal) -> R) -> R {
    TERMINALS.with(|cell| f(cell.borrow()[(id.0 - 1) as usize].as_ref().unwrap()))
}

/// Like `with_term()`, for a terminal that may have been closed and freed.
#[inline]
fn with_term_opt<R>(id: TermId, f: impl FnOnce(&Terminal) -> R) -> Option<R> {
    let idx = (id.0 as usize).checked_sub(1)?;
    TERMINALS.with(|cell| cell.borrow().get(idx)?.as_ref().map(f))
}

#[inline]
fn with_term_mut<R>(id: TermId, f: impl FnOnce(&mut Terminal) -> R) -> R {
    TERMINALS.with(|cell| f(cell.borrow_mut()[(id.0 - 1) as usize].as_mut().unwrap()))
}

#[inline]
fn with_vterm<R>(id: TermId, f: impl FnOnce(&VTerm) -> R) -> R {
    VTERMS.with(|cell| f(cell.borrow()[(id.0 - 1) as usize].as_ref().unwrap()))
}

/// Runs `f` on the emulator of terminal `id`, then the work that its callbacks queued.
///
/// Each call runs only the work queued while it borrowed the emulator. A call from that work (for
/// example `chansend()` from a `b:term_title` watcher) runs its own work before it returns, as
/// Neovim does, and does not run the rest of the outer call's work.
#[inline]
fn with_vterm_mut<R>(id: TermId, f: impl FnOnce(&mut VTerm) -> R) -> R {
    debug_assert!(PENDING_TERM_EFFECTS.with(|effects| effects.borrow().is_empty()));
    let rv = VTERMS.with(|cell| f(cell.borrow_mut()[(id.0 - 1) as usize].as_mut().unwrap()));
    let effects = PENDING_TERM_EFFECTS.with(|effects| std::mem::take(&mut *effects.borrow_mut()));
    for effect in effects {
        run_term_effect(effect);
    }
    rv
}

#[inline]
pub(crate) fn take_pending_uri_attr(id: TermId) -> Option<i32> {
    with_term_mut(id, |t| t.pending_uri_attr.take())
}

static VTERM_SCREEN_CALLBACKS: VTermScreenCallbacks = VTermScreenCallbacks {
    damage: Some(term_damage),
    moverect: Some(term_moverect),
    movecursor: Some(term_movecursor),
    settermprop: Some(term_settermprop),
    bell: Some(term_bell),
    resize: Some(term_resize),
    theme: Some(term_theme),
    sb_pushline: Some(term_sb_push),
    sb_popline: Some(term_sb_pop),
    sb_clear: Some(term_sb_clear),
    full_reset: Some(term_full_reset),
    sb_marks: Some(term_sb_marks),
    sb_blank: Some(term_sb_blank),
};

static VTERM_SELECTION_CALLBACKS: VTermSelectionCallbacks = VTermSelectionCallbacks {
    set: Some(term_selection_set),
};

static VTERM_FALLBACKS: VTermStateFallbacks = VTermStateFallbacks {
    control: None,
    csi: None,
    osc: Some(on_osc),
    dcs: Some(on_dcs),
    apc: Some(on_apc),
    pm: None,
    sos: None,
};

#[inline]
fn invalidate_terminal_add(term_id: TermId) {
    INVALIDATED_TERMINALS.with(|cell| {
        let mut list = cell.borrow_mut();
        if !list.contains(&term_id) {
            list.push(term_id);
        }
    });
}

#[inline]
fn refresh_timer_events() -> MultiQueue {
    REFRESH_TIMER.with(TimeWatcher::events)
}

#[inline]
fn main_loop_events() -> MultiQueue {
    loop_queues(crate::event::r#loop::main_loop()).events.get()
}

#[inline]
const fn cstr_slice_as_string(bytes: &'static [u8]) -> NvimString {
    NvimString::from_static_bytes_len(bytes, bytes.len() - 1)
}

pub struct TermRequestEvent {
    pub buf_handle: ObjHandle,
    pub sequence: Vec<u8>,
    pub pending_send: std::rc::Rc<std::cell::RefCell<Vec<u8>>>,
    /// The cursor's row, numbered as `sb_rows` numbers rows (#759), and its column.
    pub row: u64,
    pub col: i32,
    pub terminator: VTermTerminator,
}

pub fn emit_termrequest(req: Box<TermRequestEvent>) {
    // A callback that runs while autocommands are blocked, such as a buffer-update callback of a
    // terminal's refresh, can handle a request (`vim.wait()`). Its handlers run once autocommands
    // are unblocked, as `TermResponse`'s do, and the requests handled after it wait behind it, so
    // that every request runs its handlers, in order. Neovim runs none for it (#967).
    if is_autocmd_blocked() || BLOCKED_TERMREQUESTS.with(|q| !q.borrow().is_empty()) {
        BLOCKED_TERMREQUESTS.with(|q| q.borrow_mut().push_back(req));
        return;
    }
    run_termrequest(req);
}

/// Queues `resume_termrequests()` when autocommands are unblocked and requests wait: the requests
/// wait only while autocommands are blocked or a resume is queued or running.
pub fn termrequests_unblocked() {
    if !is_autocmd_blocked() && BLOCKED_TERMREQUESTS.with(|q| !q.borrow().is_empty()) {
        multiqueue_put_event(main_loop_events(), Event::TermRequestsResume);
    }
}

/// Runs the requests that waited while autocommands were blocked, oldest first, until none is
/// left or autocommands are blocked again (#967).
pub fn resume_termrequests() {
    while !is_autocmd_blocked() {
        let Some(req) = BLOCKED_TERMREQUESTS.with(|q| q.borrow_mut().pop_front()) else {
            return;
        };
        run_termrequest(req);
    }
}

fn run_termrequest(req: Box<TermRequestEvent>) {
    let buf_handle = req.buf_handle;

    let Some(buf) = handle_get_buffer_opt(buf_handle) else {
        return;
    };
    let term_id = buf.terminal.get();
    if term_id.is_null() {
        return;
    }

    // The handlers see the buffer with the output written so far, as Neovim refreshes it first.
    // A terminal that isn't refreshed now keeps the rule from before: during a synchronized update
    // (mode 2026), which shows the last frame until it ends (#965), or while it writes its buffer
    // (#950), a request waits for the refresh while it would change the line of a row (#964, #971).
    let (refresh, pending, chan_id) = with_term(term_id, |t| {
        (
            !t.writing_buffer && (!t.synchronized_output || t.pending.size.is_some()),
            t.lines_pending(),
            t.opts.chan_id,
        )
    });
    if refresh {
        refresh_now(term_id);
        // The refresh can run callbacks that close the terminal, and a new one can take its ID.
        if with_term_opt(term_id, |t| {
            t.buf_handle == buf_handle && t.opts.chan_id == chan_id
        }) != Some(true)
        {
            return;
        }
    } else if pending {
        let events = with_term(term_id, |t| t.pending_events());
        multiqueue_put_event(events, Event::TermRequest(req));
        return;
    }

    let terminator = req.terminator;

    set_vim_var_bytes(VV_TERMREQUEST, &req.sequence);

    // The line that shows the cursor's row, and the column as a byte of its text, as for any
    // buffer position (`:help TermRequest`): through the cell of the line, or, on a line that the
    // user changed with 'modifiable', counting the cells of its own text as the cursor does. A row
    // that history dropped counts back from the oldest line, a line for each row, as Neovim
    // numbers it: history no longer knows which of those rows continued the row before (#971).
    let lines = buffer_lines(&buf);
    let (line, cell) = with_term(term_id, |term| {
        with_vterm(term_id, |vt| {
            let published = &term.published;
            match published.line_of(req.row) {
                Some(line) => {
                    let rows = TermRows::new(&term.sb_buffer, vt);
                    let cell = line_cell(
                        rows,
                        published_rows(term, line),
                        signed_row(term, req.row),
                        req.col,
                    );
                    (published_lnum(term, lines, line), cell)
                }
                None if published.is_empty() => (0, req.col),
                None if req.row >= published.end() => (lines, req.col),
                None => {
                    let above = published.first().saturating_sub(req.row);
                    let above = i64::try_from(above).unwrap_or(i64::MAX);
                    let line = i64::from(published_lnum(term, lines, 0)).saturating_sub(above);
                    (line.max(i64::from(Linenr::MIN)) as Linenr, req.col)
                }
            }
        })
    });
    let col = if line >= 1 {
        if edited_line(term_id, &buf, line) {
            crate::memline::with_ml_buf_line(&buf, line, |text| {
                cell_byte_col(text_cells(text), cell)
            })
        } else {
            line_byte_col(term_id, &buf, line, cell)
        }
    } else {
        cell
    };
    let mut cursor_items = [integer_obj(i64::from(line)), integer_obj(i64::from(col))];
    let cursor = Array::from_slice(&mut cursor_items[..2]);

    let termrequest = NvimString::from_bytes(&req.sequence);
    let term_obj = if terminator == VTERM_TERMINATOR_BEL {
        string_obj(cstr_slice_as_string(b"\x07\0"))
    } else {
        string_obj(cstr_slice_as_string(b"\x1b\\\0"))
    };
    let mut data_items = [
        KeyValuePair {
            key: cstr_slice_as_string(b"sequence\0"),
            value: string_obj(termrequest),
        },
        KeyValuePair {
            key: cstr_slice_as_string(b"cursor\0"),
            value: Object::Array(cursor),
        },
        KeyValuePair {
            key: cstr_slice_as_string(b"terminator\0"),
            value: term_obj,
        },
    ];
    let data_obj = Object::Dict(Dict::from_slice(&mut data_items[..3]));

    with_term_mut(term_id, |t| t.refcount += 1);
    apply_autocmds_group(
        EVENT_TERMREQUEST,
        None,
        None,
        true,
        AUGROUP_ALL,
        handle_get_buffer_opt(buf_handle).as_deref(),
        Some(&crate::globals::curwin()),
        None,
        Some(&data_obj),
        false,
    );
    with_term_mut(term_id, |t| t.refcount -= 1);
    let pending_send = req.pending_send.clone();
    drop(req);

    let term_pending_send = with_term_mut(term_id, |t| t.pending.send.take());
    {
        let pending_buf = pending_send.borrow();
        if !pending_buf.is_empty() {
            terminal_send(term_id, &pending_buf);
        }
    }
    if let Some(ref cur_send) = term_pending_send
        && !std::rc::Rc::ptr_eq(cur_send, &pending_send)
    {
        with_term_mut(term_id, |t| t.pending.send = term_pending_send);
    }

    let should_close = with_term_mut(term_id, |t| {
        if t.buf_handle == 0 && t.refcount == 0 {
            t.destroy = true;
            Some(t.channel_mut())
        } else {
            None
        }
    });
    if let Some(chan) = should_close {
        channel_term_close(&chan);
    }
}

fn schedule_termrequest(term: &mut Terminal) {
    let pending_send = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    term.pending.send = Some(pending_send.clone());

    let req = Box::new(TermRequestEvent {
        buf_handle: term.buf_handle,
        sequence: term.termrequest_buffer.clone(),
        pending_send,
        row: row_number(term, term.cursor.row),
        col: term.cursor.col,
        terminator: term.termrequest_terminator,
    });

    multiqueue_put_event(main_loop_events(), Event::TermRequest(req));
}

fn parse_osc8(str_: &[u8]) -> Option<i32> {
    let str_len = str_.iter().position(|&b| b == 0).unwrap_or(str_.len());
    let slice = &str_[..str_len];
    let semi_idx = slice.iter().position(|&b| b == b';')?;

    let url_start = semi_idx + 1;
    if url_start >= slice.len() {
        return Some(0);
    }

    let url_cstr = CStr::from_bytes_until_nul(&str_[url_start..]).ok()?;
    Some(hl_add_url(0, url_cstr))
}

/// Collects an OSC string for `TermRequest`, and an OSC 8 string's hyperlink. Every string is
/// collected from its start, as Neovim does, and reported if a handler exists when it ends: a
/// handler created while a request arrives gets all of it, not part of it or an earlier request
/// joined to it (#817).
fn on_osc(command: i32, frag: VTermStringFragment, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();

    with_term_mut(term_id, |term| {
        if frag.initial() {
            term.termrequest_buffer.clear();
            term.termrequest_buffer.extend_from_slice(b"\x1b]");
            term.termrequest_buffer.extend_from_slice(frag.prefix());
            if command == 8 {
                term.osc8_buffer.clear();
            }
        }
        term.termrequest_buffer.extend_from_slice(frag.received());
        if command == 8 {
            term.osc8_buffer.extend_from_slice(frag.as_bytes());
        }
        if frag.final_() {
            term.termrequest_terminator = frag.terminator;
            if has_event(EVENT_TERMREQUEST) {
                schedule_termrequest(term);
            }
            if command == 8 {
                term.osc8_buffer.push(0);
                if let Some(attr) = parse_osc8(&term.osc8_buffer) {
                    term.pending_uri_attr = Some(attr);
                }
            }
        }
    });
    1
}

/// Collects a DCS string for `TermRequest`, from its start, like `on_osc()` (#817).
fn on_dcs(_command: &[u8], frag: VTermStringFragment, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();

    with_term_mut(term_id, |term| {
        if frag.initial() {
            term.termrequest_buffer.clear();
            term.termrequest_buffer.extend_from_slice(b"\x1bP");
            // The command as received: `_command` holds only its first 16 bytes (#619).
            term.termrequest_buffer.extend_from_slice(frag.prefix());
        }
        term.termrequest_buffer.extend_from_slice(frag.received());
        if frag.final_() {
            term.termrequest_terminator = frag.terminator;
            if has_event(EVENT_TERMREQUEST) {
                schedule_termrequest(term);
            }
        }
    });
    1
}

/// Collects an APC string for `TermRequest`, from its start, like `on_osc()` (#817).
fn on_apc(frag: VTermStringFragment, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();

    with_term_mut(term_id, |term| {
        if frag.initial() {
            term.termrequest_buffer.clear();
            term.termrequest_buffer.extend_from_slice(b"\x1b_");
        }
        term.termrequest_buffer.extend_from_slice(frag.received());
        if frag.final_() {
            term.termrequest_terminator = frag.terminator;
            if has_event(EVENT_TERMREQUEST) {
                schedule_termrequest(term);
            }
        }
    });
    1
}

pub fn terminal_init() {
    let events = multiqueue_new_child(loop_queues(crate::event::r#loop::main_loop()).events.get());
    REFRESH_TIMER.with(|timer| {
        time_watcher_init(
            crate::event::r#loop::main_loop(),
            timer,
            TimeWatcherData::TerminalRefresh,
        );
        timer.set_events(events);
    });
    SYNC_LIMIT_TIMER.with(|timer| {
        time_watcher_init(
            crate::event::r#loop::main_loop(),
            timer,
            TimeWatcherData::TerminalSyncLimit,
        );
        timer.set_events(events);
    });
    SYNC_LIMIT.set(if exc_state().nvim_testing.get() {
        os_getenv_cstr(SYNC_LIMIT_TEST_ENV).and_then(|ms| ms.to_str().ok()?.parse::<u64>().ok())
    } else {
        Some(SYNC_LIMIT_MS)
    });
}

pub fn terminal_teardown() {
    SYNC_LIMIT_TIMER.with(|timer| {
        time_watcher_stop(timer);
        timer.set_events(MultiQueue::NULL);
        time_watcher_close(timer);
    });
    SYNC_LIMIT_PENDING.set(false);
    REFRESH_TIMER.with(|timer| {
        time_watcher_stop(timer);
        if let Some(events) = timer.events().opt() {
            multiqueue_free(events);
        }
        timer.set_events(MultiQueue::NULL);
        time_watcher_close(timer);
    });
    INVALIDATED_TERMINALS.with(|cell| cell.borrow_mut().clear());
    BLOCKED_TERMREQUESTS.with(|q| q.borrow_mut().clear());
}

fn term_output_callback(s: &[u8], term_id: Option<&mut TermId>) {
    let tid = *term_id.unwrap();
    let chan_id = with_term(tid, |term| {
        if term.closed {
            return None;
        }
        if let Some(ref send_buf) = term.pending.send {
            if !s.is_empty() {
                send_buf.borrow_mut().extend_from_slice(s);
            }
            return None;
        }
        Some(term.opts.chan_id)
    });
    let Some(chan_id) = chan_id else {
        return;
    };
    let is_vterm_borrowed = VTERMS.with(|cell| cell.try_borrow_mut().is_err());
    if is_vterm_borrowed {
        queue_term_effect(TermEffect::Output {
            chan_id,
            bytes: s.to_vec(),
        });
    } else {
        terminal_send(tid, s);
    }
}

fn term_may_alloc_scrollback(term: &mut Terminal, buf: Option<&FileBuf>) -> bool {
    if term.sb_allocated {
        return true;
    }
    let found_buf;
    let Some(buf) = (match buf {
        Some(b) => Some(b),
        None => {
            found_buf = handle_get_buffer_opt(term.buf_handle);
            found_buf.as_deref()
        }
    }) else {
        return false;
    };

    if buf.b_p_scbk.get() < 1 {
        buf.b_p_scbk.set(SB_MAX);
    }
    term.sb_size = buf.b_p_scbk.get() as usize;
    term.sb_buffer.reserve(term.sb_size);
    term.sb_allocated = true;
    true
}

pub fn terminal_alloc(buf: &FileBuf, mut opts: TerminalOptions) -> TermId {
    if opts.width == 0 {
        opts.width = 80;
    }
    if opts.height == 0 {
        opts.height = 24;
    }

    let mut vt = vterm_new(i32::from(opts.height), i32::from(opts.width));
    let mut term = Terminal {
        opts,
        textbuf: [0; TEXTBUF_SIZE],
        sb_buffer: VecDeque::new(),
        sb_line: None,
        sb_allocated: false,
        sb_size: 0,
        sb_lines: 0,
        sb_extra: 0,
        resizing: false,
        largest: (opts.height, opts.width),
        sb_rows: 0,
        sb_touched: None,
        reflowed: false,
        published: lines::Published::default(),
        drawn_width: i32::from(opts.width),
        full_reset: false,
        written_tick: 0,
        edited: false,
        writing_buffer: false,
        held_output: Vec::new(),
        held_refresh: false,
        title: Vec::new(),
        buf_handle: buf.b_fnum.get(),
        in_altscreen: false,
        suspended: false,
        closed: false,
        destroy: false,
        visible: false,
        mouse_buttons: 0,
        mouse_encoder: mouse_encode::Encoder::new(opts.width, opts.height),
        invalid_start: 0,
        invalid_end: i32::from(opts.height),
        cursor: TermCursor::new(),
        pending: TermPending::new(),
        streamed_paste: false,
        theme_updates: false,
        win_colors: None,
        last_win: 0,
        colors: None,
        theme_changed: false,
        synchronized_output: false,
        sync_flush_pending: false,
        sync_started: false,
        sync_deadline: 0,
        color_set: [false; 16],
        selection: Vec::new(),
        termrequest_buffer: Vec::new(),
        osc8_buffer: Vec::new(),
        termrequest_terminator: 0,
        pending_uri_attr: None,
        refcount: 0,
    };
    term.pending.events = multiqueue_new(None);

    let idx = FREE_TERM_IDS
        .with(|free| free.borrow_mut().pop())
        .unwrap_or_else(|| {
            TERMINALS.with(|terms| {
                let mut terms = terms.borrow_mut();
                let idx = terms.len();
                terms.push(None);
                VTERMS.with(|vts| vts.borrow_mut().push(None));
                idx
            })
        });
    let term_id = TermId((idx + 1) as u32);
    TERMINALS.with(|terms| terms.borrow_mut()[idx] = Some(term));

    buf.terminal.set(term_id);
    // Later changes reach the program through terminal_visibility_event().
    let visible = shown_terminals().contains(&term_id);
    with_term_mut(term_id, |t| t.visible = visible);
    vterm_set_utf8(&mut vt, 1);

    let _ = vterm_obtain_state(&mut vt);
    {
        let vts = vterm_obtain_screen(&mut vt);
        vterm_screen_enable_altscreen(vts, 1);
        vterm_screen_enable_reflow(vts, true);
        vterm_screen_set_callbacks(vts, Some(&VTERM_SCREEN_CALLBACKS), Some(term_id));
        vterm_screen_set_damage_merge(vts, VTERM_DAMAGE_SCROLL);
    }
    vterm_screen_set_unrecognised_fallbacks(&mut vt, Some(&VTERM_FALLBACKS), Some(term_id));
    vterm_screen_reset(&mut vt, 1);
    vterm_output_set_callback(&mut vt, Some(term_output_callback), Some(term_id));

    {
        let state = vterm_obtain_state(&mut vt);
        vterm_state_set_selection_callbacks(
            state,
            Some(&VTERM_SELECTION_CALLBACKS),
            Some(term_id),
            SELECTIONBUF_SIZE,
        );

        let (shape, blink) = default_cursor_from_guicursor();
        vterm_state_set_default_cursor(state, shape, blink);
        state.visible = visible;
    }
    VTERMS.with(|vts| vts.borrow_mut()[idx] = Some(vt));
    // The colors of the window that shows the terminal, as the screen last drew it (#806).
    let cursor = terminal_cursor_color();
    let win = colors_window(term_id).map(|wp| wp.w_hl_normal_colors.get());
    apply_terminal_colors(term_id, win, cursor);

    if (buf.b_ml.ml_flags.get() & ML_EMPTY) == 0 {
        let line_count = buf.b_ml.ml_line_count.get();
        loop {
            if (buf.b_ml.ml_flags.get() & ML_EMPTY) != 0 {
                break;
            }
            ml_delete_buf(buf, 1, false);
        }
        deleted_lines_buf(buf, 1, line_count);
    }

    // If the buffer is reused, clear the previous "[Process exited]" message. TermOpen would be too
    // late: the new process may exit before that.
    let ns = nvim_create_namespace(cstr_slice_as_string(b"nvim.terminal.exitmsg\0")) as u32;
    extmark_clear(buf, ns, 0, 0, MAXLNUM, MAXCOL as Colnr);

    let tick = buf_get_changedtick(buf);
    with_term_mut(term_id, |t| t.written_tick = tick);

    term_id
}

pub fn terminal_open(term_id: TermId, buf: &FileBuf) {
    let buf_handle = with_term(term_id, |t| t.buf_handle);

    let mut aco: CtxSwitch = CtxSwitch::new();
    ctx_switch(&mut aco, None, None, Some(buf), 0);

    writing_buffer(term_id, || refresh_lines(term_id, buf));
    let tick = buf_get_changedtick(buf);
    with_term_mut(term_id, |t| t.written_tick = tick);
    release_held_work(term_id);
    buf.b_locked.set(buf.b_locked.get() + (1));
    set_option_value(
        K_OPT_BUFTYPE,
        string_obj(cstr_slice_as_string(b"terminal\0")),
        OPT_LOCAL,
        true,
        None,
    );
    buf.b_locked.set(buf.b_locked.get() - (1));

    if buf.b_ffname.get().is_some() {
        let ffname_bytes = buf.ffname_bytes().to_vec();
        buf_set_term_title(Some(buf), &ffname_bytes);
    }
    curwin().w_onebuf_opt.wo_scb.set(false);
    curwin().w_onebuf_opt.wo_crb.set(false);
    curwin().w_cursor.set(CursorPos {
        lnum: 1,
        col: 0,
        coladd: 0,
    });

    apply_autocmds(EVENT_TERMOPEN, None, None, false, Some(buf));

    ctx_restore(&mut aco);

    let Some(buf) = handle_get_buffer(buf_handle) else {
        return;
    };
    let Some(term_id) = buf.terminal.get().opt() else {
        return;
    };
    if with_term(term_id, |t| t.buf_handle == 0) {
        return;
    }

    if !with_term_mut(term_id, |t| term_may_alloc_scrollback(t, Some(&buf))) {
        std::process::abort();
    }

    for i in 0..16 {
        let mut var = [0u8; 64];
        let n = format_to_buf!(&mut var[..], c"terminal_color_%d", i as i32) as usize;
        if let Some(name) = get_config_string(&buf, &var[..n]) {
            let mut dummy: i32 = 0;
            let color_val = name_to_color(&name, &mut dummy);
            if color_val != -1 {
                let color = VTermColor {
                    bytes: [
                        0,
                        ((color_val >> 16) & 0xFF) as u8,
                        ((color_val >> 8) & 0xFF) as u8,
                        (color_val & 0xFF) as u8,
                    ],
                };
                with_vterm_mut(term_id, |vt| {
                    let state = vterm_obtain_state(vt);
                    vterm_state_set_palette_color(state, i as i32, &color);
                });
                with_term_mut(term_id, |t| t.color_set[i] = true);
            }
        }
    }
    // TermOpen may have changed the default colors.
    terminal_update_colors_all();
}

pub fn terminal_close(term_id: TermId, status: i32) {
    if with_term(term_id, |t| t.destroy) {
        return;
    }

    let mut only_destroy = false;
    let buf_handle = with_term(term_id, |t| t.buf_handle);

    if with_term(term_id, |t| t.closed) {
        only_destroy = true;
    } else {
        if !exc_state().exiting.get() {
            let mut height: i32 = 0;
            let mut width: i32 = 0;
            with_vterm(term_id, |vt| vterm_get_size(vt, &mut height, &mut width));
            let cursor_row = with_term(term_id, |t| t.cursor.row);
            if status != -1 && cursor_row == height - 1 {
                let has_text = with_term_mut(term_id, |term| {
                    fetch_row(term_id, term, cursor_row, width);
                    term.textbuf[0] != 0
                });
                if has_text {
                    terminal_receive(term_id, b"\r\n");
                }
            }
            block_autocmds();
            refresh_terminal(term_id);
            unblock_autocmds();
        }
        with_term_mut(term_id, |t| t.closed = true);
    }

    let mut pos =
        handle_get_buffer_opt(buf_handle).map_or(0, |buf| buf.b_ml.ml_line_count.get() - 1);
    if status == -1 || exc_state().exiting.get() {
        with_term_mut(term_id, |t| t.buf_handle = 0);
        if let Some(buf) = handle_get_buffer_opt(buf_handle) {
            buf.terminal.set(TermId::NULL);
        }
        let should_close = with_term_mut(term_id, |t| {
            if t.refcount == 0 {
                t.destroy = true;
                Some(t.channel_mut())
            } else {
                None
            }
        });
        if let Some(chan) = should_close {
            channel_term_close(&chan);
        }
    } else if !only_destroy {
        for wp in for_all_windows_ptr() {
            if !wp.w_buffer.get().is_null() && wp.buf().b_fnum.get() == buf_handle {
                wp.w_redr_status.set(true);
            }
        }
        let lines = handle_get_buffer_opt(buf_handle).map_or(0, |buf| buffer_lines(&buf));
        pos = with_term(term_id, |term| {
            number_line(term, lines, row_number(term, term.cursor.row)).0
        })
        .min(pos);
    }

    if only_destroy {
        return;
    }

    if status >= 0 {
        workspace_state().did_check_timestamps.set(false);
        workspace_state().need_check_timestamps.set(true);
    }

    if handle_get_buffer_opt(buf_handle).is_some() && !is_autocmd_blocked() {
        let mut save_v_event: SaveVEvent = SaveVEvent::new();
        let dict = get_v_event(&mut save_v_event);
        tv_dict_add_nr(&dict, c"status", i64::from(status));
        tv_dict_set_keys_readonly(&dict);

        let mut data_items = [KeyValuePair {
            key: cstr_slice_as_string(b"pos\0"),
            value: integer_obj(i64::from(pos)),
        }];
        let data_obj = Object::Dict(Dict::from_slice(&mut data_items[..1]));

        apply_autocmds_group(
            EVENT_TERMCLOSE,
            None,
            None,
            status >= 0,
            AUGROUP_ALL,
            handle_get_buffer_opt(buf_handle).as_deref(),
            Some(&crate::globals::curwin()),
            None,
            Some(&data_obj),
            false,
        );

        restore_v_event(&dict, &mut save_v_event);
    }
}

pub fn terminal_state_change_event(buf_handle: ObjHandle) {
    if let Some(buf) = handle_get_buffer_opt(buf_handle)
        && !buf.terminal.get().is_null()
    {
        redraw_buf_line_later(&buf, buf.b_ml.ml_line_count.get(), false);
    }
}

pub fn terminal_set_state(term_id: TermId, suspended: bool) {
    with_term_mut(term_id, |term| {
        if term.suspended != suspended {
            multiqueue_put_event(
                refresh_timer_events(),
                Event::TermStateChange(term.buf_handle),
            );
        }
        term.suspended = suspended;
    });
}

pub fn terminal_check_size(term_id: TermId) {
    if with_term(term_id, |t| t.closed) {
        return;
    }

    let mut width: u16 = 0;
    let mut height: u16 = 0;

    for tp in for_all_tabpages_ptr() {
        for wp in for_all_windows_in_tab_ptr(&tp) {
            if !is_ctx_win(&wp)
                && !wp.w_buffer.get().is_null()
                && (*wp).buf().terminal.get() == term_id
            {
                let win_width = (wp.w_view_width.get() - win_col_off(&wp)).max(0) as u16;
                width = width.max(win_width);
                height = height.max(wp.w_view_height.get() as u16);
            }
        }
    }

    // Compare with the size that the next refresh gives the terminal, or else with the size the
    // windows gave it last time, which in 132-column mode differs from the grid's width (#644).
    let requested_size = || {
        let (mut rows, mut cols) = (0, 0);
        with_vterm(term_id, |vt| {
            vterm_get_requested_size(vt, &mut rows, &mut cols)
        });
        (rows, cols)
    };
    let pending = with_term(term_id, |t| t.pending.size);
    let (curheight, curwidth) = match pending {
        Some((rows, cols)) => (i32::from(rows), i32::from(cols)),
        None => requested_size(),
    };
    if (curheight == i32::from(height) && curwidth == i32::from(width)) || height == 0 || width == 0
    {
        return;
    }

    // Changes that end at the size the terminal has don't resize it, so no size stays pending, and
    // a synchronized update goes on without a refresh. Neovim keeps such a size pending, which
    // refreshes the terminal during the update and shows the program's unfinished frame (#852).
    if pending.is_some() && requested_size() == (i32::from(height), i32::from(width)) {
        with_term_mut(term_id, |term| term.pending.size = None);
        return;
    }

    // The emulator is resized when the buffer is refreshed, after every window has its new size,
    // as in Neovim (#758).
    with_term_mut(term_id, |term| {
        term.pending.size = Some((height, width));
        invalidate_terminal(term_id, term, -1, -1);
    });
}

/// The terminals that a UI may show: those whose buffer a window in the current tab page shows,
/// unless it is a hidden floating window or has no rows or columns. None while no UI is attached,
/// such as while the only UI, Nvim's TUI, is suspended, which detaches it (#645).
fn shown_terminals() -> Vec<TermId> {
    let mut shown = Vec::new();
    if crate::ui::ui_active() == 0 {
        return shown;
    }
    for wp in for_all_windows_in_tab_ptr(&curtab()) {
        let Some(term_id) = wp
            .w_buffer
            .with(|buf| buf.opt().and_then(|buf| buf.terminal.get().opt()))
        else {
            continue;
        };
        if is_ctx_win(&wp)
            || wp.config_hide()
            || wp.w_view_height.get() <= 0
            || wp.w_view_width.get() <= 0
        {
            continue;
        }
        if !shown.contains(&term_id) {
            shown.push(term_id);
        }
    }
    shown
}

/// The terminals whose visibility differs from `shown`, with their new visibility.
fn visibility_changes(shown: &[TermId]) -> Vec<(TermId, bool)> {
    TERMINALS.with(|terms| {
        terms
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(idx, term)| {
                let term = term.as_ref().filter(|term| !term.closed)?;
                let term_id = TermId((idx + 1) as u32);
                let visible = shown.contains(&term_id);
                (term.visible != visible).then_some((term_id, visible))
            })
            .collect()
    })
}

/// Called after a redraw, which shows any change of the windows or UIs, and when a UI detaches,
/// after which no redraw may follow. If the visibility of a terminal changed, queues
/// `terminal_visibility_event()` to tell its program: a report can call an `nvim_open_term()`
/// callback, which must not run during a redraw (#645).
pub fn terminal_check_visibility() {
    if VISIBILITY_EVENT_PENDING.get()
        || TERMINALS.with(|terms| terms.borrow().iter().all(Option::is_none))
    {
        return;
    }
    if !visibility_changes(&shown_terminals()).is_empty() {
        VISIBILITY_EVENT_PENDING.set(true);
        multiqueue_put_event(main_loop_events(), Event::TermVisibility);
    }
}

/// Sets the visibility of each terminal whose visibility changed. A program that has set mode 2033
/// gets a visibility report (#645).
pub fn terminal_visibility_event() {
    VISIBILITY_EVENT_PENDING.set(false);
    for (term_id, visible) in visibility_changes(&shown_terminals()) {
        // The callback of an earlier report may have closed the terminal.
        if with_term_opt(term_id, |term| term.closed) != Some(false) {
            continue;
        }
        with_term_mut(term_id, |term| term.visible = visible);
        with_vterm_mut(term_id, |vt| {
            vterm_state_set_visible(vterm_obtain_state(vt), visible);
        });
    }
}

/// Called when the grid changes size: when the windows resize the terminal, and when the program
/// switches between 80 and 132 columns (DECCOLM) in the middle of its output (#644).
fn term_resize(rows: i32, cols: i32, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    let rows = u16::try_from(rows).unwrap_or(u16::MAX);
    let cols = u16::try_from(cols).unwrap_or(u16::MAX);
    with_term_mut(term_id, |term| {
        term.mouse_encoder.set_size(cols, rows);
        term.pending.resize = true;
        term.reflowed = true;
        invalidate_terminal(term_id, term, -1, -1);
    });
    1
}

fn set_terminal_winopts(s: &mut TerminalState) {
    debug_assert!(s.save_curwin_handle == 0);

    s.save_curwin_handle = curwin().handle;
    TERMINAL_MODE_WIN.with(|win| win.set(s.save_curwin_handle));
    s.save_w_p_cul = curwin().w_onebuf_opt.wo_cul.get();
    s.save_w_p_culopt = None;
    s.save_w_p_culopt_flags = curwin().w_p_culopt_flags.get();
    s.save_w_p_cuc = curwin().w_onebuf_opt.wo_cuc.get();
    s.save_w_p_so = curwin().w_onebuf_opt.wo_so.get();
    s.save_w_p_siso = curwin().w_onebuf_opt.wo_siso.get();

    if curwin().w_onebuf_opt.wo_cul.get()
        && (curwin().w_p_culopt_flags.get() & K_OPT_CULOPT_FLAG_NUMBER) != 0
    {
        if curwin().w_onebuf_opt.wo_culopt.as_bytes() != b"number" {
            s.save_w_p_culopt = Some(curwin().w_onebuf_opt.wo_culopt.to_owned());
            curwin().w_onebuf_opt.wo_culopt.set_option_cstr(c"number");
        }
        curwin().w_p_culopt_flags.set(K_OPT_CULOPT_FLAG_NUMBER);
    } else {
        curwin().w_onebuf_opt.wo_cul.set(false);
    }
    curwin().w_onebuf_opt.wo_cuc.set(false);
    curwin().w_onebuf_opt.wo_so.set(0);
    curwin().w_onebuf_opt.wo_siso.set(0);

    // Terminal mode shows the program's screen as it is: a wrapped row breaks at the window's edge,
    // without moving words, indenting or marking the rows after it (#943).
    let wp = curwin();
    s.save_w_p_lbr = wp.w_onebuf_opt.wo_lbr.get();
    s.save_w_p_bri = wp.w_onebuf_opt.wo_bri.get();
    wp.w_onebuf_opt.wo_lbr.set(false);
    wp.w_onebuf_opt.wo_bri.set(false);
    if !get_showbreak_value(&wp).is_empty() {
        s.save_w_p_sbr = Some(
            wp.w_onebuf_opt
                .wo_sbr
                .replace(OptString::from_cstr(c"NONE")),
        );
    }
    // It also shows the window's lines unfolded (#934).
    if s.save_w_p_lbr || s.save_w_p_bri || s.save_w_p_sbr.is_some() || may_have_folds(&wp) {
        changed_window_setting(&wp);
    } else {
        // The top line loses its 'smoothscroll' marker, and where a wide character didn't fit at
        // the end of a row, the window shows the terminal's blank instead of `>` (#971).
        redraw_later(Some(&wp), UPD_NOT_VALID);
    }

    if curwin().w_onebuf_opt.wo_cuc.get() != s.save_w_p_cuc {
        redraw_later(Some(&crate::globals::curwin()), UPD_SOME_VALID);
    } else if (curwin().w_onebuf_opt.wo_cul.get()) != s.save_w_p_cul
        || (curwin().w_onebuf_opt.wo_cul.get()
            && curwin().w_p_culopt_flags.get() != s.save_w_p_culopt_flags)
    {
        redraw_later(Some(&crate::globals::curwin()), UPD_VALID);
    }
}

fn unset_terminal_winopts(s: &mut TerminalState) {
    debug_assert!(s.save_curwin_handle != 0);

    TERMINAL_MODE_WIN.with(|win| win.set(0));
    let term_buf_handle = with_term(s.term, |t| t.buf_handle);
    if let Some(wp) = handle_get_window_opt(s.save_curwin_handle) {
        let text_moves = s.save_w_p_lbr != wp.w_onebuf_opt.wo_lbr.get()
            || s.save_w_p_bri != wp.w_onebuf_opt.wo_bri.get()
            || s.save_w_p_sbr.is_some()
            || may_have_folds(&wp);
        let mut restore_winopts = |winopts: &Winopt| {
            if let Some(saved) = s.save_w_p_culopt.take() {
                winopts.wo_culopt.set_option_cstr(saved.as_c_str());
            }
            winopts.wo_cul.set(s.save_w_p_cul);
            winopts.wo_cuc.set(s.save_w_p_cuc);
            winopts.wo_so.set(s.save_w_p_so);
            winopts.wo_siso.set(s.save_w_p_siso);
            winopts.wo_lbr.set(s.save_w_p_lbr);
            winopts.wo_bri.set(s.save_w_p_bri);
            if let Some(saved) = s.save_w_p_sbr.take() {
                winopts.wo_sbr.set(saved);
            }
        };
        if wp.buf().b_fnum.get() != term_buf_handle {
            if let Some(buf) = handle_get_buffer_opt(term_buf_handle) {
                buf.with_wininfo(|wininfo| {
                    for wip in wininfo {
                        if !wip.wi_win.is_null()
                            && wip.wi_win.handle == s.save_curwin_handle
                            && wip.wi_optset
                        {
                            restore_winopts(&wip.wi_opt);
                            break;
                        }
                    }
                });
            }
        } else {
            if win_valid(Some(&wp)) {
                if s.save_w_p_cuc != wp.w_onebuf_opt.wo_cuc.get() {
                    redraw_later(Some(&wp), UPD_SOME_VALID);
                } else if s.save_w_p_cul != (wp.w_onebuf_opt.wo_cul.get())
                    || (s.save_w_p_cul && s.save_w_p_culopt_flags != wp.w_p_culopt_flags.get())
                {
                    redraw_later(Some(&wp), UPD_VALID);
                }
            }
            wp.w_p_culopt_flags.set(s.save_w_p_culopt_flags);
            restore_winopts(&wp.w_onebuf_opt);
            if text_moves {
                changed_window_setting(&wp);
            } else {
                // The top line gets its 'smoothscroll' marker back, and `>` where a wide character
                // didn't fit at the end of a row (#971).
                redraw_later(Some(&wp), UPD_NOT_VALID);
            }
            // Leaving Terminal mode is a jump: a cursor on the cells that the marker now covers
            // gets its character shown, as after any jump there (#952).
            show_cursor_under_sms_marker(&wp);
        }
    }

    s.save_w_p_culopt = None;
    s.save_w_p_sbr = None;
    s.save_curwin_handle = 0;
}

pub fn terminal_enter() -> bool {
    let buf = workspace_state().curbuf.get();

    debug_assert!(!buf.terminal.get().is_null());

    let mut s = TerminalState::new();

    s.term = buf.terminal.get();

    s.cursor_visible = true;
    edit_state().ins_global.stop_insert_mode.set(false);

    terminal_check_size(s.term);

    atom_term_enter();
    let save_state = edit_state().state_global.get();
    s.save_rd = screen_state().redrawing_disabled.get();
    edit_state().state_global.set(MODE_TERMINAL);
    screen_state().redrawing_disabled.set(0);

    set_terminal_winopts(&mut s);

    with_term_mut(s.term, |t| t.pending.cursor = true);

    adjust_topline_cursor(s.term, buf.borrow(), &followers(buf.borrow()));

    showmode();
    ui_cursor_shape();

    terminal_focus(s.term, true);
    curbuf()
        .b_last_changedtick_i
        .set(buf_get_changedtick(&curbuf()));

    with_term_mut(s.term, |t| t.refcount += 1);
    apply_autocmds(EVENT_TERMENTER, None, None, false, curbuf_opt().as_deref());
    may_trigger_modechanged();
    let buf_handle = with_term_mut(s.term, |t| {
        t.refcount -= 1;
        t.buf_handle
    });
    if buf_handle == 0 {
        s.close = true;
    }

    state_enter(&mut s);

    if !s.got_bsl_o {
        edit_state().restart_edit.set(0);
    }
    edit_state().state_global.set(save_state);
    screen_state().redrawing_disabled.set(s.save_rd);
    if !s.cursor_visible {
        ui_busy_stop();
    }

    let _ = parse_shape_opt(SHAPE_CURSOR);

    unset_terminal_winopts(&mut s);

    terminal_focus(s.term, false);
    curbuf()
        .b_last_changedtick
        .set(buf_get_changedtick(&curbuf()));

    if s.term == curbuf().terminal.get() && !s.close {
        // Place the cursor after output that is still waiting for the refresh timer, e.g. the
        // response to the focus report above.
        flush_refresh(s.term);
        terminal_check_cursor();
    }
    if edit_state().restart_edit.get() != 0 {
        showmode();
    } else {
        unshowmode(true);
    }
    ui_cursor_shape();

    if s.close {
        with_term_mut(s.term, |t| t.refcount += 1);
    }

    let term_buf = with_term_opt(s.term, |t| t.buf_handle)
        .filter(|&handle| handle != 0)
        .and_then(handle_get_buffer_opt);
    let mut cs = CtxSwitch::new();
    if let Some(term_buf) = term_buf
        && term_buf != curbuf()
    {
        // Ensure TermLeave happens in the correct buffer.
        ctx_switch(&mut cs, None, None, Some(&term_buf), 0);
    }
    apply_autocmds(EVENT_TERMLEAVE, None, None, false, curbuf_opt().as_deref());
    ctx_restore(&mut cs);

    if s.close {
        let (buf_handle, chan) = with_term_mut(s.term, |t| {
            t.refcount -= 1;
            t.destroy = true;
            (t.buf_handle, t.channel_mut())
        });

        channel_term_close(&chan);

        if buf_handle != 0 {
            do_buffer(DOBUF_WIPE, DOBUF_FIRST, FORWARD, buf_handle, 1);
        }
    }

    s.got_bsl_o
}

fn terminal_check_cursor() {
    let term_id = curbuf().terminal.get();
    let lines = buffer_lines(&curbuf());
    let (lnum_target, line, suspended) = with_term(term_id, |term| {
        let (lnum, line) = number_line(term, lines, row_number(term, term.cursor.row));
        (lnum, line, term.suspended)
    });
    let lnum = curbuf().b_ml.ml_line_count.get().min(lnum_target);
    curwin().w_cursor.set_lnum(lnum);
    // The program's screen ends at the window's bottom, also when lines wrap (#943).
    scroll_end_to_bot(&curwin());
    if suspended && (edit_state().state_global.get() & MODE_TERMINAL) != 0 {
        curwin().w_cursor.set(CursorPos {
            lnum: curbuf().b_ml.ml_line_count.get(),
            col: 0,
            coladd: 0,
        });
    } else {
        let off = if (edit_state().state_global.get() & MODE_TERMINAL) != 0 {
            0
        } else if curwin().w_onebuf_opt.wo_rl.get() {
            1
        } else {
            -1
        };
        // Put the cursor on the cell's character, not at the cell's column on the screen, which
        // inline virtual text (#922) or a character drawn wider than its cell (#924) moves. A line
        // that the user changed with 'modifiable' doesn't show the cursor's rows: count the cells
        // of its own text as the terminal does. A cursor on a row that no line shows yet keeps its
        // column on the nearest line (#971).
        let cell = with_term(term_id, |term| match line {
            Some(line) => with_vterm(term_id, |vt| {
                line_cell(
                    TermRows::new(&term.sb_buffer, vt),
                    line,
                    term.cursor.row,
                    term.cursor.col,
                )
            }),
            None => term.cursor.col,
        });
        let cell = (cell + off).max(0);
        let byte = match line {
            Some(line)
                if lnum == lnum_target && line_shows_rows(term_id, &curbuf(), lnum, line) =>
            {
                line_byte_col(term_id, &curbuf(), lnum, cell)
            }
            _ => crate::memline::with_ml_buf_line(&curbuf(), lnum, |line| {
                cell_byte_col(text_cells(line), cell)
            }),
        };
        // Cells past the text become columns past the end of the line in Terminal mode or with
        // 'virtualedit'.
        let len = ml_get_buf_len(&curbuf(), lnum);
        let virtual_cell = virtual_active(&curwin());
        curwin().w_cursor.set(CursorPos {
            lnum,
            col: byte.min(len),
            coladd: if virtual_cell { (byte - len).max(0) } else { 0 },
        });
        if virtual_cell && byte >= len {
            keep_cursor_on_line_rows(&curwin());
        }
        check_cursor_col(&curwin());
    }
}

/// Keeps the cursor of `wp`, which is at or past the end of its line, on the rows of the line with
/// 'wrap', as `coladvance()` keeps it: no further than the right edge of the line's last row,
/// where a terminal as wide as the window shows a cursor that waits to wrap (#944). In Terminal
/// mode the cursor is drawn after virtual text at the end of the line (#922), so it is the drawn
/// cursor that stays on the rows.
fn keep_cursor_on_line_rows(wp: &WinInfoInfo) {
    let width = wp.w_view_width.get() - win_col_off(wp);
    if !wp.w_onebuf_opt.wo_wrap.get() || width <= 0 {
        return;
    }
    let mut pos = wp.w_cursor.get();
    let mut vcol: Colnr = 0;
    let mut drawn: Colnr = 0;
    getvvcol(wp, &mut pos, Some(&mut vcol), Some(&mut drawn), None, 0);
    let csize = (linetabsize_disp_eol(wp, pos.lnum) - 1).max(0);
    if vcol2disp_vcol(wp, pos.lnum, drawn) / width > csize / width {
        let edge = disp_vcol2vcol(wp, pos.lnum, (csize / width + 1) * width - 1);
        coladvance(wp, (edge - (drawn - vcol)).max(0));
    }
}

fn terminal_check_focus(s: &mut TerminalState) -> bool {
    if curbuf().terminal.get().is_null() {
        return false;
    }

    if s.save_curwin_handle != curwin().handle {
        unset_terminal_winopts(s);
        set_terminal_winopts(s);
    }
    let cur_term = curbuf().terminal.get();
    if s.term != cur_term {
        terminal_focus(s.term, false);
        if s.close {
            let chan = with_term_mut(s.term, |t| {
                t.destroy = true;
                t.channel_mut()
            });
            channel_term_close(&chan);
            s.close = false;
        }

        s.term = cur_term;
        with_term_mut(s.term, |term| {
            term.pending.cursor = true;
            invalidate_terminal(s.term, term, -1, -1);
        });
        terminal_focus(s.term, true);
    }
    true
}

fn terminal_check(s: &mut TerminalState) -> i32 {
    debug_assert!(
        !s.close || (with_term(s.term, |t| t.buf_handle == 0) && s.term != curbuf().terminal.get())
    );

    if edit_state().ins_global.stop_insert_mode.get() || !terminal_check_focus(&mut *s) {
        return 0;
    }

    terminal_check_refresh();

    terminal_check_cursor();
    validate_cursor(&curwin());

    with_term_mut(s.term, |t| t.refcount += 1);
    if has_event(EVENT_TEXTCHANGEDT)
        && curbuf().b_last_changedtick_i.get() != buf_get_changedtick(&curbuf())
    {
        apply_autocmds(
            EVENT_TEXTCHANGEDT,
            None,
            None,
            false,
            curbuf_opt().as_deref(),
        );
        curbuf()
            .b_last_changedtick_i
            .set(buf_get_changedtick(&curbuf()));
    }
    may_trigger_win_scrolled_resized();
    let buf_handle = with_term_mut(s.term, |t| {
        t.refcount -= 1;
        t.buf_handle
    });
    if buf_handle == 0 {
        s.close = true;
    }

    if !terminal_check_focus(&mut *s) {
        return 0;
    }
    terminal_check_cursor();
    validate_cursor(&curwin());

    show_cursor_info_later(false);
    if screen_state().must_redraw.get() != 0 {
        update_screen();
    } else {
        redraw_statuslines();
        if cmdline_state().clear_cmdline.get()
            || cmdline_state().redraw_cmdline.get()
            || cmdline_state().redraw_mode.get()
        {
            showmode();
        }
    }

    setcursor();
    refresh_cursor(s.term, &mut s.cursor_visible);
    ui_flush();
    1
}

fn terminal_execute(s: &mut TerminalState, key: i32) -> i32 {
    // Check for certain control keys like Ctrl-C and Ctrl-\. We still send the unmerged key and
    // modifiers to the terminal.
    let key_modifiers = input_state().mod_mask.get();
    let mut tmp_mod_mask = key_modifiers;
    let mod_key = merge_modifiers(key, &mut tmp_mod_mask);

    match mod_key {
        K_LEFTMOUSE | K_LEFTDRAG | K_LEFTRELEASE | K_MIDDLEMOUSE | K_MIDDLEDRAG
        | K_MIDDLERELEASE | K_RIGHTMOUSE | K_RIGHTDRAG | K_RIGHTRELEASE | K_X1MOUSE | K_X1DRAG
        | K_X1RELEASE | K_X2MOUSE | K_X2DRAG | K_X2RELEASE | K_MOUSEDOWN | K_MOUSEUP
        | K_MOUSELEFT | K_MOUSERIGHT | K_MOUSEMOVE => {
            if send_mouse_event(s.term, key) {
                return 0;
            }
        }
        K_PASTE_START => {
            paste_repeat(1);
        }
        K_EVENT => {
            with_term_mut(s.term, |t| t.refcount += 1);
            state_handle_k_event(false);
            let buf_handle = with_term_mut(s.term, |t| {
                t.refcount -= 1;
                t.buf_handle
            });
            if buf_handle == 0 {
                s.close = true;
            }
        }
        K_COMMAND => {
            do_cmdline(None, crate::cmdexpand::LineGetter::CmdKeyCmd, 0);
        }
        K_LUA => {
            map_execute_lua(false, false);
        }
        K_IGNORE | K_NOP => {}
        _ => {
            if mod_key == CTRL_N && s.got_bsl {
                return 0;
            }
            if mod_key == CTRL_O && s.got_bsl {
                s.got_bsl_o = true;
                edit_state().restart_edit.set(b'I' as i32);
                return 0;
            }
            if mod_key == CTRL_BSL && !s.got_bsl {
                s.got_bsl = true;
                return 1;
            }
            if with_term(s.term, |t| t.suspended) {
                let chan = with_term(s.term, |t| t.channel_mut());
                channel_term_resume(&chan);
                terminal_set_state(s.term, false);
                return 1;
            }
            if with_term(s.term, |t| t.closed) {
                s.close = true;
                return 0;
            }

            s.got_bsl = false;
            terminal_send_key(s.term, key, key_modifiers);
        }
    }

    1
}

pub fn terminal_destroy(chan: &crate::channel::Channel) {
    let term_id = chan.term.get();
    if term_id.is_null() {
        return;
    }
    let buf_handle = with_term_mut(term_id, |t| {
        let bh = t.buf_handle;
        t.buf_handle = 0;
        bh
    });
    if let Some(buf) = handle_get_buffer_opt(buf_handle) {
        buf.terminal.set(TermId::NULL);
    }

    if with_term(term_id, |t| t.refcount == 0) {
        flush_refresh(term_id);

        chan.term.set(TermId::NULL);

        let idx = (term_id.0 - 1) as usize;
        let removed_term = TERMINALS.with(|terms| terms.borrow_mut()[idx].take());
        let removed_vt = VTERMS.with(|vts| vts.borrow_mut()[idx].take());
        FREE_TERM_IDS.with(|free| free.borrow_mut().push(idx));
        drop(removed_vt);
        drop(removed_term);
    }
}

fn terminal_send(term_id: TermId, data: &[u8]) {
    let chan = with_term(term_id, |term| {
        if term.closed {
            return None;
        }
        if let Some(ref send_buf) = term.pending.send {
            if !data.is_empty() {
                send_buf.borrow_mut().extend_from_slice(data);
            }
            return None;
        }
        Some(term.channel_mut())
    });
    if let Some(chan) = chan {
        channel_term_write(data, &chan);
    }
}

fn is_filter_char(c: i32) -> bool {
    let flag = match c {
        0x08 => K_OPT_TPF_FLAG_BS,
        0x09 => K_OPT_TPF_FLAG_HT,
        0x0A | 0x0D => 0,
        0x0C => K_OPT_TPF_FLAG_FF,
        0x1b => K_OPT_TPF_FLAG_ESC,
        0x7F => K_OPT_TPF_FLAG_DEL,
        _ => {
            if c < b' ' as i32 {
                K_OPT_TPF_FLAG_C0
            } else if (0x80..=0x9F).contains(&c) {
                K_OPT_TPF_FLAG_C1
            } else {
                0
            }
        }
    };
    (opt_vars().tpf_flags.get() & flag) != 0
}

pub fn terminal_set_streamed_paste(term_id: TermId, streamed: bool) {
    let changed = with_term_mut(term_id, |term| {
        let changed = term.streamed_paste != streamed;
        term.streamed_paste = streamed;
        changed
    });
    if changed {
        let cur_term = curbuf().terminal.get();
        with_vterm_mut(cur_term, |vt| {
            if streamed {
                vterm_keyboard_start_paste(vt);
            } else {
                vterm_keyboard_end_paste(vt);
            }
        });
    }
}

pub fn terminal_paste(count: i32, y_slice: &[NvimString]) {
    if y_slice.is_empty() {
        return;
    }
    let cur_term = curbuf().terminal.get();
    if !with_term(cur_term, |t| t.streamed_paste) {
        with_vterm_mut(cur_term, vterm_keyboard_start_paste);
    }
    let mut buff: Vec<u8> = Vec::with_capacity(y_slice[0].size);
    for _ in 0..count {
        for (j, item) in y_slice.iter().enumerate() {
            if j > 0 {
                let term_now = curbuf().terminal.get();
                #[cfg(windows)]
                terminal_send(term_now, b"\r\n");
                #[cfg(not(windows))]
                terminal_send(term_now, b"\n");
            }
            let item_bytes = item.cstr_bytes();
            buff.clear();
            buff.reserve(item.size);
            let mut pos = 0;
            while pos < item_bytes.len() {
                let rem = &item_bytes[pos..];
                let len = utf_slice2len(rem).max(1);
                let c = utf_slice2char(rem);
                if !is_filter_char(c) {
                    buff.extend_from_slice(&rem[..len]);
                }
                pos += len;
            }
            let term_now = curbuf().terminal.get();
            terminal_send(term_now, &buff);
        }
    }
    let term_end = curbuf().terminal.get();
    if !with_term(term_end, |t| t.streamed_paste) {
        with_vterm_mut(term_end, vterm_keyboard_end_paste);
    }
}

/// The unshifted codepoint of the text of a key event: the codepoint of one-codepoint text, with
/// `A`-`Z` in lowercase, or 0. Neovim knows only `a`-`z`, `A`-`Z`, `0`-`9`, `[`, `]`, `\` and `/`,
/// so in Kitty mode other keys lose their modifiers (#536).
fn get_unshifted_codepoint(utf8: &[u8]) -> u32 {
    let Ok(text) = std::str::from_utf8(utf8) else {
        return 0;
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => u32::from(c.to_ascii_lowercase()),
        _ => 0,
    }
}

/// The one-character text that a numpad key produces, or none.
fn numpad_text(key: Key) -> &'static [u8] {
    const DIGITS: &[u8; 10] = b"0123456789";
    match key {
        Key::NumpadDecimal => b".",
        Key::NumpadAdd => b"+",
        Key::NumpadSubtract => b"-",
        Key::NumpadMultiply => b"*",
        Key::NumpadDivide => b"/",
        Key::NumpadComma => b",",
        Key::NumpadEqual => b"=",
        Key::Numpad(d) if d <= 9 => {
            let d = usize::from(d);
            &DIGITS[d..=d]
        }
        _ => b"",
    }
}

/// The key encoder options of the terminal, and whether LNM (mode 20) is set.
fn key_encode_state(term_id: TermId) -> (key_encode::Options, bool) {
    let (mut opts, newline_mode, win32_input_mode) = with_vterm(term_id, |vt| {
        let state = vt.state_ref();
        (
            vterm_state_key_encode_options(state),
            vterm_state_newline_mode(state),
            vterm_state_win32_input_mode(state),
        )
    });
    // Keys are sent as win32-input-mode records only where the terminal opts in, as ConPTY sets the
    // mode for every program (#650).
    opts.win32_input = win32_input_mode && win32_input_enabled(term_id);
    (opts, newline_mode)
}

/// Whether `b:terminal_win32_input` is v:true or a nonzero Number.
fn win32_input_enabled(term_id: TermId) -> bool {
    let buf_handle = with_term(term_id, |t| t.buf_handle);
    let Some(buf) = handle_get_buffer_opt(buf_handle) else {
        return false;
    };
    let Some(di) = tv_dict_find(Some(&*buf.b_vars()), c"terminal_win32_input", -1) else {
        return false;
    };
    match di.tv().value {
        TvValue::Bool(value) => value,
        TvValue::Number(value) => value != 0,
        _ => false,
    }
}

fn send_key_event(
    term_id: TermId,
    (opts, newline_mode): (key_encode::Options, bool),
    key: Key,
    mut mods: Mods,
    utf8: &[u8],
) {
    // Vim folds Shift into an uppercase letter. While Kitty flags are set, report Shift, as the
    // protocol requires, as consumed by the text, so that the letter is still sent as text unless
    // "report all keys" is set; Neovim reports no Shift (#545). Other modes stay unchanged:
    // modifyOtherKeys 2 would send a letter with Shift as `CSI 27;2;65~`.
    let mut consumed_mods = Mods::NONE;
    if opts.kitty_flags != 0 && matches!(utf8, [b'A'..=b'Z']) {
        mods |= Mods::SHIFT;
        consumed_mods = Mods::SHIFT;
    }
    let event = KeyEvent {
        key,
        mods,
        utf8,
        unshifted_codepoint: get_unshifted_codepoint(utf8),
        consumed_mods,
    };
    let mut buf = Vec::new();
    key_encode::encode(&mut buf, &event, &opts);
    // While LNM (mode 20) is set, every CR becomes CR LF, as in xterm and the Ghostty app; Neovim
    // sends CR alone (#543).
    if newline_mode && buf.contains(&b'\r') {
        let mut crlf = Vec::with_capacity(buf.len() + 1);
        for &b in &buf {
            crlf.push(b);
            if b == b'\r' {
                crlf.push(b'\n');
            }
        }
        buf = crlf;
    }
    if !buf.is_empty() {
        terminal_send(term_id, &buf);
    }
}

/// Whether the program can tell a keypad key that types a character, or a keypad arrow, from the
/// main key: it uses the Kitty keyboard protocol, win32-input-mode key records, or the application
/// keypad while mode 1035 is off. Otherwise Terminal mode sends the main key that `vgetc()` turns
/// it into, as Neovim does, so that Alt, Ctrl and Shift with it send what they send with the main
/// key (#794).
fn keypad_keys_distinct(opts: &key_encode::Options) -> bool {
    opts.kitty_flags != 0
        || opts.win32_input
        || (opts.keypad_key_application && !opts.ignore_keypad_with_numlock)
}

/// The keypad key that `vgetc()` read and turned into `c`, or `c`. A key that `vungetc()` puts
/// back keeps `vgetc_char` of the last key read, so the keypad key counts only if it turns into
/// `c` with the same modifiers.
fn pressed_keypad_key(c: i32, modifiers: i32) -> i32 {
    let typed = input_state().vgetc_char.get();
    if keypad_main_key(typed) == Some(c) && input_state().vgetc_mod_mask.get() == modifiers {
        typed
    } else {
        c
    }
}

fn terminal_send_key(term_id: TermId, mut c: i32, mut modifiers: i32) {
    // Convert K_ZERO back to ASCII
    if c == K_ZERO {
        c = CTRL_AT;
    }

    let encode_state = key_encode_state(term_id);
    if keypad_keys_distinct(&encode_state.0) {
        c = pressed_keypad_key(c, modifiers);
    }

    c = unsimplify_key(c, &mut modifiers);
    let mut mods = convert_modifiers(modifiers);
    if mods.contains(Mods::CTRL)
        && !mods.contains(Mods::SHIFT)
        && (i32::from(b'A')..=i32::from(b'Z')).contains(&c)
    {
        c += i32::from(b'a' - b'A');
    }
    // Vim folds Shift into an uppercase letter with Alt; report it, as Neovim does not (#536).
    // With Ctrl, an uppercase letter above already has Shift.
    if mods.contains(Mods::ALT) && (i32::from(b'A')..=i32::from(b'Z')).contains(&c) {
        mods |= Mods::SHIFT;
    }

    if let Some(key) = convert_key(c) {
        send_key_event(term_id, encode_state, key, mods, numpad_text(key));
        return;
    }

    if is_special(c) {
        return;
    }

    if c < 0x20 || c == DEL {
        // With win32-input-mode, a control character is sent as the key record of Ctrl with the
        // key that Vim names it by (#650).
        if encode_state.0.win32_input && encode_state.0.kitty_flags == 0 {
            send_key_event(term_id, encode_state, Key::Unidentified, mods, &[c as u8]);
            return;
        }
        // Simplified control key: Alt is an ESC prefix, e.g. <M-C-a> (from a mapping) => "\x1b\x01".
        let seq = [ESC as u8, c as u8];
        let alt = mods.contains(Mods::ALT);
        terminal_send(term_id, if alt { &seq } else { &seq[1..] });
        return;
    }

    let mut utf8 = [0u8; 6];
    let len = utf_char2slice(c, &mut utf8);
    send_key_event(term_id, encode_state, Key::Unidentified, mods, &utf8[..len]);
}

pub fn on_sync_flush(buf_handle: ObjHandle) {
    if exc_state().exiting.get() {
        return;
    }
    let Some(buf) = handle_get_buffer_opt(buf_handle) else {
        return;
    };
    let term_id = buf.terminal.get();
    if term_id.is_null() {
        return;
    }
    block_autocmds();
    refresh_terminal(term_id);
    unblock_autocmds();
}

/// `data` with a CR before each LF that is its first byte or doesn't follow a CR, for
/// `nvim_open_term()`'s `force_crlf`. Most output has no such LF and comes back borrowed (#893).
fn crlf_output(data: &[u8]) -> Cow<'_, [u8]> {
    // A fold without branches, which compiles to vector instructions.
    let bare = data.first() == Some(&b'\n')
        || data
            .get(1..)
            .unwrap_or_default()
            .iter()
            .zip(data)
            .fold(0u8, |acc, (&b, &prev)| {
                acc | (u8::from(b == b'\n') & u8::from(prev != b'\r'))
            })
            != 0;
    if !bare {
        return Cow::Borrowed(data);
    }
    let mut out = Vec::with_capacity(data.len() + 1);
    // Every piece but the last ends with an LF. The byte before it is the piece's own, or the LF
    // that ends the piece before.
    for piece in data.split_inclusive(|&b| b == b'\n') {
        if let [text @ .., b'\n'] = piece
            && text.last() != Some(&b'\r')
        {
            out.extend_from_slice(text);
            out.extend_from_slice(b"\r\n");
        } else {
            out.extend_from_slice(piece);
        }
    }
    Cow::Owned(out)
}

pub fn terminal_receive(term_id: TermId, data_bytes: &[u8]) {
    let (force_crlf, chan_id, held) = with_term(term_id, |t| {
        (t.opts.force_crlf, t.opts.chan_id, t.writing_buffer)
    });
    let data = if force_crlf {
        crlf_output(data_bytes)
    } else {
        Cow::Borrowed(data_bytes)
    };
    if held {
        with_term_mut(term_id, |t| t.held_output.extend_from_slice(&data));
    } else {
        write_output(term_id, chan_id, &data);
    }
}

/// Writes `data`, output for terminal `term_id` of channel `chan_id` that `terminal_receive()`
/// prepared, into its emulator.
fn write_output(term_id: TermId, chan_id: u64, data: &[u8]) {
    with_vterm_mut(term_id, |vt| {
        vterm_input_write(vt, data);
        vterm_screen_flush_damage(vt.screen_mut());
        // Reading the clock once per write rather than at each start keeps small frames cheap, and
        // a deadline read later is never earlier.
        with_term_mut(term_id, |term| {
            if std::mem::take(&mut term.sync_started) && term.synchronized_output {
                start_sync_limit(term);
            }
        });
    });

    // The `b:term_title` watchers that ran after the write can free this terminal, and a new one can
    // take its ID.
    queue_sync_flush(term_id, chan_id);
}

/// Queues the refresh of terminal `term_id` of channel `chan_id` that a synchronized update that
/// ended asks for, unless the terminal is gone or its update didn't end.
fn queue_sync_flush(term_id: TermId, chan_id: u64) {
    let sync_flush_pending = with_term_opt(term_id, |t| {
        t.opts.chan_id == chan_id && t.sync_flush_pending
    });
    if sync_flush_pending == Some(true) {
        let mut height: i32 = 0;
        let mut width: i32 = 0;
        with_vterm(term_id, |vt| vterm_get_size(vt, &mut height, &mut width));
        let buf_handle = with_term_mut(term_id, |term| {
            term.sync_flush_pending = false;
            term.invalid_start = 0;
            term.invalid_end = height;
            term.buf_handle
        });
        multiqueue_put_event(main_loop_events(), Event::TermSyncFlush(buf_handle));
    }
}

fn get_rgb(state: &VTermStateFull, mut color: VTermColor) -> i32 {
    vterm_state_convert_color_to_rgb(state, &mut color);
    let r = i32::from(color.bytes[1]);
    let g = i32::from(color.bytes[2]);
    let b = i32::from(color.bytes[3]);
    (r << 16) | (g << 8) | b
}

const fn get_underline_hl_flag(attrs: VTermScreenCellAttrs) -> i32 {
    match attrs.underline() {
        VTERM_UNDERLINE_OFF => 0,
        VTERM_UNDERLINE_SINGLE => HL_UNDERLINE,
        VTERM_UNDERLINE_DOUBLE => HL_UNDERDOUBLE,
        VTERM_UNDERLINE_CURLY => HL_UNDERCURL,
        VTERM_UNDERLINE_DOTTED => HL_UNDERDOTTED,
        VTERM_UNDERLINE_DASHED => HL_UNDERDASHED,
        _ => HL_UNDERLINE,
    }
}

/// Whether `buf` draws `c`, a character above U+00FF that the editor can't print, as one mark in one
/// column instead of its code (`<ffff>`, six columns): in a terminal, which gives it one cell,
/// the text after it stays in the program's columns (#874).
pub(crate) fn draws_unprintable_as_mark(buf: &FileBuf, c: i32) -> bool {
    !buf.terminal.get().is_null() && crate::vterm::state::unprintable_takes_column(c)
}

/// Puts the attributes of the rows of line `linenr` of `buf` in `term_attrs`, keyed as the line's
/// text is (`line_text()`): one for each byte of the text that each row gives, then one for each
/// cell after the last row's text, as `cell_byte_col()` counts them. A line whose rows left the
/// terminal has none (#971).
pub fn terminal_get_line_attributes(buf: &FileBuf, linenr: i32, term_attrs: &mut Vec<i32>) {
    term_attrs.clear();
    let term_id = buf.terminal.get();
    let lines = buffer_lines(buf);
    let mut height: i32 = 0;
    let mut width: i32 = 0;
    // With 'termguicolors', the colors that the program set draw the cells in the default colors,
    // as in xterm; otherwise the window's colors do (#809).
    let tgc = opt_vars().p_tgc.get();
    let mut drawn = [None; 2];
    // History keeps no reverse video (DECSCNM), so its rows are drawn in the current setting, as
    // the screen's are (#933).
    let mut reverse = 0;
    with_vterm_mut(term_id, |vt| {
        vterm_get_size(vt, &mut height, &mut width);
        reverse = vt.screen_ref().global_reverse();
        let state = vterm_obtain_state(vt);
        if tgc {
            drawn = state.dynamic_colors.drawn();
        }
    });
    let [default_fg, default_bg] = drawn.map(|color| {
        color.map_or(-1, |[r, g, b]| {
            (i32::from(r) << 16) | (i32::from(g) << 8) | i32::from(b)
        })
    });
    debug_assert!(linenr != 0);
    with_term(term_id, |term| {
        let Some(line) = line_rows(term, lines, linenr) else {
            return;
        };
        // The columns that each row but the last gives the line.
        let joined: Vec<i32> = with_vterm(term_id, |vt| {
            let rows = TermRows::new(&term.sb_buffer, vt);
            if !line.rows().all(|row| rows.has_row(row)) {
                return None;
            }
            Some(
                (line.first..line.last)
                    .map(|row| rows.joined_cols(row))
                    .collect(),
            )
        })
        .unwrap_or_default();
        if joined.len() != (line.last - line.first) as usize || line.last >= height {
            return;
        }
        for (row, end) in line
            .rows()
            .zip(joined.iter().map(|&end| Some(end)).chain([None]))
        {
            let flip = if row < 0 { reverse } else { 0 };
            // Most terminals have no colors from the program, so they keep the loop without them.
            if default_fg == -1 && default_bg == -1 {
                put_line_attributes::<false>(
                    term_id,
                    term,
                    row,
                    end,
                    width,
                    [-1, -1],
                    flip,
                    term_attrs,
                );
            } else {
                let program = [default_fg, default_bg];
                put_program_line_attributes(
                    term_id, term, row, end, width, program, flip, term_attrs,
                );
            }
        }
    });
}

/// `put_line_attributes` with the colors that the program set, kept out of the loop without them.
#[inline(never)]
#[expect(clippy::too_many_arguments)]
fn put_program_line_attributes(
    term_id: TermId,
    term: &Terminal,
    row: i32,
    joined: Option<i32>,
    width: i32,
    program: [i32; 2],
    flip: u32,
    term_attrs: &mut Vec<i32>,
) {
    put_line_attributes::<true>(term_id, term, row, joined, width, program, flip, term_attrs);
}

/// Puts the attributes of the cells of `row` in `term_attrs`, as `terminal_get_line_attributes()`
/// keys them. A row that ends its line gives them as `fetch_row()` and `history_line()` give its
/// text: a row of history gives all its cells, and blank ones up to `width`; a row of the screen
/// gives its first `width` columns. A row that the line continues after, with `joined` its columns
/// that the line has, gives them as `line_text()` does, up to `TEXTBUF_LIMIT` bytes (#971). With
/// `PROGRAM`, the cells in the default colors are drawn in `program`, the foreground and background
/// that the program set, or -1 for one that it didn't set (#809). `flip` (1 or 0) reverses every
/// cell: reverse video for a row of history, which doesn't keep it (#933).
#[inline(always)]
#[expect(clippy::too_many_arguments)]
fn put_line_attributes<const PROGRAM: bool>(
    term_id: TermId,
    term: &Terminal,
    row: i32,
    joined: Option<i32>,
    width: i32,
    program: [i32; 2],
    flip: u32,
    term_attrs: &mut Vec<i32>,
) {
    let [default_fg, default_bg] = if PROGRAM { program } else { [-1, -1] };
    // The attribute of a cell in the default colors without attributes, which most cells are,
    // looked up once per line (#809).
    let mut plain_attr = None;
    // A row of history gives its cells in order.
    let mut history = if row < 0 {
        match usize::try_from(-1 - i64::from(row))
            .ok()
            .and_then(|index| term.sb_buffer.get(index))
        {
            Some(history) => Some(history.cells()),
            None => return,
        }
    } else {
        None
    };
    // The column of the next cell, and the length of the text before it, which stops growing at
    // `TEXTBUF_LIMIT` as the text does.
    let mut col = 0;
    let mut pos = 0;
    let end = joined.unwrap_or(width);
    term_attrs.reserve(usize::try_from(end).unwrap_or(0));
    loop {
        if joined.is_some() && (col >= end || pos >= TEXTBUF_LIMIT) {
            break;
        }
        let mut cell = VTermScreenCell::default();
        let color_valid = match &mut history {
            Some(cells) => match cells.next() {
                Some(next) => {
                    cell = next;
                    true
                }
                None if joined.is_none() && col < width => {
                    cell.width = 1;
                    false
                }
                None => break,
            },
            None if col < end => fetch_cell(term_id, row, col, &mut cell),
            None => break,
        };
        let cell_width = i32::from(cell.width).max(1);
        if let Some(cells) = &mut history {
            // The cells that a wide character covers have no text.
            for _ in 1..cell_width {
                cells.next();
            }
        }
        col += cell_width;
        // As in Neovim, a cell without text has only a background: the emulator also keeps
        // the foreground of the pen that erased it.
        let blank = cell.schar == 0;
        let fg_type = cell.fg.bytes[0];
        let bg_type = cell.bg.bytes[0];
        let fg_default = !color_valid || blank || (fg_type & VTERM_COLOR_DEFAULT_FG) != 0;
        let bg_default = !color_valid || (bg_type & VTERM_COLOR_DEFAULT_BG) != 0;

        let fg_indexed = !blank && (fg_type & VTERM_COLOR_INDEXED) != 0;
        let bg_indexed = (bg_type & VTERM_COLOR_INDEXED) != 0;

        let (vt_fg, fg_changed) = if fg_default {
            (default_fg, false)
        } else {
            with_vterm(term_id, |vt| {
                let state = vt.state_ref();
                let changed = fg_indexed && state.palette.differs_from_default(cell.fg.idx());
                (get_rgb(state, cell.fg), changed)
            })
        };
        let (vt_bg, bg_changed) = if bg_default {
            (default_bg, false)
        } else {
            with_vterm(term_id, |vt| {
                let state = vt.state_ref();
                let changed = bg_indexed && state.palette.differs_from_default(cell.bg.idx());
                (get_rgb(state, cell.bg), changed)
            })
        };

        let vt_fg_idx: i16 = if !fg_default && fg_indexed {
            i16::from(cell.fg.bytes[1]) + 1
        } else {
            0
        };
        let vt_bg_idx: i16 = if !bg_default && bg_indexed {
            i16::from(cell.bg.bytes[1]) + 1
        } else {
            0
        };

        // The UI may draw a palette color from its own palette, unless the user
        // (g:terminal_color_N) or the program (OSC 4) changed it.
        let fg_set = vt_fg_idx != 0
            && ((vt_fg_idx <= 16 && term.color_set[(vt_fg_idx - 1) as usize]) || fg_changed);
        let bg_set = vt_bg_idx != 0
            && ((vt_bg_idx <= 16 && term.color_set[(vt_bg_idx - 1) as usize]) || bg_changed);

        let underline = get_underline_hl_flag(cell.attrs);
        // The underline color (SGR 58) belongs to the underline, so it's drawn only while the
        // cell is underlined. An indexed one is looked up in the terminal's palette when it's
        // drawn, as the text's colors are, so it follows g:terminal_color_N (#614).
        let vt_sp = match cell.ul_color() {
            Some(ul) if underline != 0 => with_vterm(term_id, |vt| get_rgb(vt.state_ref(), ul)),
            _ => -1,
        };

        let hl_attrs = (if cell.attrs.bold() != 0 { HL_BOLD } else { 0 })
            | (if cell.attrs.dim() != 0 { HL_DIM } else { 0 })
            | (if cell.attrs.blink() != 0 { HL_BLINK } else { 0 })
            | (if cell.attrs.conceal() != 0 {
                HL_CONCEALED
            } else {
                0
            })
            | (if cell.attrs.overline() != 0 {
                HL_OVERLINE
            } else {
                0
            })
            | (if cell.attrs.italic() != 0 {
                HL_ITALIC
            } else {
                0
            })
            | (if (cell.attrs.reverse() ^ flip) != 0 {
                HL_INVERSE
            } else {
                0
            })
            | underline
            | (if cell.attrs.strike() != 0 {
                HL_STRIKETHROUGH
            } else {
                0
            })
            | (if fg_indexed && !fg_set {
                HL_FG_INDEXED
            } else {
                0
            })
            | (if bg_indexed && !bg_set {
                HL_BG_INDEXED
            } else {
                0
            });

        let mut attr_id: i32 = 0;
        if PROGRAM || hl_attrs != 0 || !fg_default || !bg_default {
            let mut attrs = HlAttrs {
                cterm_ae_attr: hl_attrs,
                cterm_fg_color: vt_fg_idx,
                cterm_bg_color: vt_bg_idx,
                rgb_ae_attr: hl_attrs,
                rgb_fg_color: vt_fg,
                rgb_bg_color: vt_bg,
                rgb_sp_color: vt_sp,
                hl_blend: -1,
                font: 0,
                url: -1,
            };
            attr_id = if PROGRAM && hl_attrs == 0 && fg_default && bg_default {
                *plain_attr.get_or_insert_with(|| hl_get_term_attr(&mut attrs))
            } else {
                hl_get_term_attr(&mut attrs)
            };
        }

        if cell.uri > 0 {
            attr_id = hl_combine_attr(attr_id, cell.uri);
        }

        let bytes = if pos < TEXTBUF_LIMIT && cell.schar != 0 {
            schar_len(cell.schar)
        } else {
            1
        };
        pos += bytes;
        if bytes == 1 {
            term_attrs.push(attr_id);
        } else {
            term_attrs.extend(std::iter::repeat_n(attr_id, bytes));
        }
    }
}

pub fn terminal_buf(term_id: TermId) -> Buffer {
    with_term(term_id, |t| t.buf_handle)
}

pub fn terminal_running(term_id: TermId) -> bool {
    with_term(term_id, |t| !t.closed)
}

pub fn terminal_suspended(term_id: TermId) -> bool {
    with_term(term_id, |t| t.suspended)
}

fn terminal_notify_theme(term_id: TermId, dark: bool) {
    if !with_term(term_id, |t| t.theme_updates) {
        return;
    }
    let seq: &[u8; 9] = if dark {
        b"\x1b[?997;1n"
    } else {
        b"\x1b[?997;2n"
    };
    terminal_send(term_id, seq);
}

fn terminal_focus(term_id: TermId, focus: bool) {
    with_vterm_mut(term_id, |vt| {
        let state = vterm_obtain_state(vt);
        if focus {
            vterm_state_focus_in(state);
        } else {
            vterm_state_focus_out(state);
        }
    });
}

fn term_damage(rect: VTermRect, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        invalidate_terminal(term_id, term, rect.start_row, rect.end_row);
    });
    1
}

fn term_moverect(dest: VTermRect, src: VTermRect, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        invalidate_terminal(
            term_id,
            term,
            dest.start_row.min(src.start_row),
            dest.end_row.max(src.end_row),
        );
    });
    1
}

fn term_movecursor(
    new_pos: VTermPos,
    _old_pos: VTermPos,
    _visible: i32,
    term_id: Option<&mut TermId>,
) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        term.cursor.row = new_pos.row;
        term.cursor.col = new_pos.col;
        invalidate_terminal(term_id, term, -1, -1);
    });
    1
}

fn buf_set_term_title(buf: Option<&FileBuf>, title: &[u8]) {
    let Some(buf_ref) = buf else {
        return;
    };

    buf_ref.b_locked.set(buf_ref.b_locked.get() + (1));
    let _ = dict_set_var(
        &buf_ref.b_vars(),
        cstr_slice_as_string(b"term_title\0"),
        string_obj(NvimString::from_bytes(title)),
        false,
        false,
    );
    buf_ref.b_locked.set(buf_ref.b_locked.get() - (1));
    status_redraw_buf(buf_ref);
}

/// Gives the buffer of `term` the title `title`, which ended in the output being written.
///
/// Its `b:term_title` dict watchers can run any code. While the editor reads the program's output
/// it is waiting for events, so code that waits for a key, an event or a job there (the hit-enter
/// prompt after an error, `input()`, `jobwait()`) would wait inside the wait: the editor would
/// stop with an error or a crash (#533). The title then waits in the queue of the terminal's
/// channel, as the job's callbacks do: the main loop and `jobwait()` set it ahead of the
/// `TermRequest` of the same string, so its handlers still see the new title. Output written by
/// `chansend()` or `nvim_chan_send()` still sets it before the call returns.
///
/// The terminal closes through the same queue once the job's output ends, after its titles, and a
/// terminal buffer can only be wiped, so the title reaches the terminal it was written for unless
/// the buffer is gone.
fn set_title_after_write(term: &Terminal, title: Vec<u8>) {
    let buf_handle = term.buf_handle;
    if crate::event::r#loop::loop_is_polling(crate::event::r#loop::main_loop()) {
        let events = crate::msgpack_rpc::channel::find_channel_opt(term.opts.chan_id)
            .map_or_else(main_loop_events, |chan| chan.events);
        multiqueue_put_event(events, Event::TermTitle { buf_handle, title });
    } else {
        queue_term_effect(TermEffect::Title { buf_handle, title });
    }
}

/// Sets `b:term_title` of the buffer with handle `buf_handle`, unless the buffer was wiped.
pub fn term_title_event(buf_handle: ObjHandle, title: &[u8]) {
    buf_set_term_title(handle_get_buffer_opt(buf_handle).as_deref(), title);
}

fn term_settermprop(prop: VTermProp, val: &mut VTermValue, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| match prop {
        VTERM_PROP_ALTSCREEN => {
            term.in_altscreen = val.boolean();
            1
        }
        VTERM_PROP_CURSORVISIBLE => {
            term.cursor.visible = val.boolean();
            invalidate_terminal(term_id, term, -1, -1);
            1
        }
        VTERM_PROP_TITLE => {
            let frag = val.string();
            let flen = frag.len();

            if frag.initial() && frag.final_() {
                set_title_after_write(term, frag.as_bytes().to_vec());
                return 1;
            }

            if frag.initial() {
                term.title.clear();
                term.title.reserve(flen.max(1024));
            }

            term.title.extend_from_slice(frag.as_bytes());

            if frag.final_() {
                let title = std::mem::take(&mut term.title);
                set_title_after_write(term, title);
            }
            1
        }
        VTERM_PROP_CURSORBLINK => {
            term.cursor.blink = val.boolean();
            term.pending.cursor = true;
            invalidate_terminal(term_id, term, -1, -1);
            1
        }
        VTERM_PROP_CURSORSHAPE => {
            term.cursor.shape = val.number();
            term.pending.cursor = true;
            invalidate_terminal(term_id, term, -1, -1);
            1
        }
        VTERM_PROP_THEMEUPDATES => {
            term.theme_updates = val.boolean();
            1
        }
        VTERM_PROP_SYNCOUTPUT => {
            term.synchronized_output = val.boolean();
            if val.boolean() {
                term.sync_started = true;
            } else {
                term.sync_flush_pending = true;
            }
            1
        }
        // Cells keep a color's index, and the palette is read when a cell is drawn, so drawing
        // the lines again recolors them, in history too, as xterm does (#561). The same holds
        // for the foreground and background that the program set (#809).
        VTERM_PROP_PALETTE => {
            term.pending.recolor = true;
            invalidate_terminal(term_id, term, -1, -1);
            1
        }
        // The screen layer draws reverse video on the screen and damages it, which schedules the
        // refresh, and accepting the property lets the state record the mode, so DECRQM reports it
        // (#554). History doesn't keep the setting: drawing its lines again applies it to them too
        // (#933).
        VTERM_PROP_REVERSE => {
            term.pending.recolor = true;
            1
        }
        _ => 0,
    })
}

fn term_bell(_data: Option<&mut TermId>) -> i32 {
    vim_beep(K_OPT_BO_FLAG_TERM);
    1
}

/// Whether the background of terminal `term_id`'s window is dark, for `CSI ? 996 n` (#806).
/// Neovim answers with 'background'.
fn term_theme(dark: &mut bool, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    *dark = with_term(term_id, |term| term.colors.map(|(_, dark)| dark))
        .unwrap_or_else(|| opt_vars().p_bg.first_byte() == b'd');
    1
}

fn term_sb_push(row: SbRow<'_>, info: VTermLineInfo, term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        // The row leaves the screen, into history or, without it, out of the terminal.
        term.sb_rows += 1;
        if !term_may_alloc_scrollback(term, None) {
            return 0;
        }
        debug_assert!(term.sb_size > 0);

        // A resize deletes no line (#977).
        let limit = if term.resizing {
            usize::MAX
        } else {
            term.sb_size.saturating_add(term.sb_extra)
        };
        push_history_row(
            &mut term.sb_buffer,
            &mut term.sb_line,
            &mut term.sb_lines,
            limit,
            info,
            |sbrow, info| sbrow.encode_row(row, info),
        );

        if !term.synchronized_output {
            invalidate_terminal_add(term_id);
        }

        1
    })
}

/// A printed line in history ends once it has this many cells: the row that reaches the count is
/// its last, and the next row pushed starts another line. Taking the line back onto the screen and
/// re-wrapping it then cost at most that much (#900, decision 4).
const HISTORY_LINE_CELLS: usize = 10_000;

/// The cells and rows of the newest line of history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HistoryLine {
    cells: usize,
    rows: usize,
}

impl HistoryLine {
    /// Counts the newest line of `history`, whose newest row is first.
    fn newest(history: &VecDeque<HistoryRow>) -> Self {
        let mut line = Self::default();
        for row in history {
            line.cells += row.cols();
            line.rows += 1;
            if !row.info().continuation() {
                break;
            }
        }
        line
    }
}

/// Puts a row with `info`, written by `encode`, at the front of `history`, which has `lines`
/// printed lines and keeps at most `size`, and keeps `line` the count of the newest line, or counts
/// it first when it is `None`. The row starts a line of its own if the line it continues already
/// has `HISTORY_LINE_CELLS` cells, or if history is empty. A row that starts a line when history
/// has `size` lines drops the oldest line first, all its rows, and reuses its first row (#971). A
/// row whose wrap a cleared prompt broke starts a buffer line but counts with the line above it
/// (#981).
fn push_history_row(
    history: &mut VecDeque<HistoryRow>,
    line: &mut Option<HistoryLine>,
    lines: &mut usize,
    size: usize,
    mut info: VTermLineInfo,
    encode: impl FnOnce(&mut HistoryRow, VTermLineInfo),
) {
    let mut newest = line.unwrap_or_else(|| HistoryLine::newest(history));
    debug_assert_eq!(newest, HistoryLine::newest(history));
    let continues = !history.is_empty() && info.continuation() && newest.cells < HISTORY_LINE_CELLS;
    let broken = !continues && !history.is_empty() && info.broken_wrap();
    let mut reused = None;
    if !continues && !broken {
        if *lines >= size {
            reused = drop_oldest_line(history, lines);
        }
        *lines += 1;
    }
    if !continues {
        newest = HistoryLine::default();
    }
    let mut row = reused.unwrap_or_default();
    info.set_continuation(continues);
    info.set_broken_wrap(broken);
    encode(&mut row, info);
    newest.cells += row.cols();
    newest.rows += 1;
    history.push_front(row);
    *line = Some(newest);
}

/// Whether the row belongs to the printed line of the row before it: it continues that line, or
/// continued it until a cleared prompt broke the wrap (#971, #981).
fn counts_with_line_above(row: &HistoryRow) -> bool {
    row.info().continuation() || row.info().broken_wrap()
}

/// Drops the oldest printed line of `history`, which has `lines` lines, with all its rows: the
/// oldest row starts a line whether or not it continues another, and the rows after it that
/// belong to it go with it (#971, #981). Returns the oldest row.
fn drop_oldest_line(history: &mut VecDeque<HistoryRow>, lines: &mut usize) -> Option<HistoryRow> {
    let oldest = history.pop_back()?;
    while history.back().is_some_and(counts_with_line_above) {
        history.pop_back();
    }
    *lines -= 1;
    Some(oldest)
}

/// The printed lines of `history`, as `drop_oldest_line()` counts them.
#[cfg(test)]
fn count_history_lines(history: &VecDeque<HistoryRow>) -> usize {
    let starts = history
        .iter()
        .filter(|row| !counts_with_line_above(row))
        .count();
    starts + usize::from(history.back().is_some_and(counts_with_line_above))
}

fn term_sb_pop(
    cols: i32,
    whole: bool,
    cells: &mut Vec<VTermScreenCell>,
    rows: &mut Vec<SbLineRow>,
    keep: &mut dyn FnMut(&[VTermScreenCell]) -> usize,
    term_id: Option<&mut TermId>,
) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        let cols = usize::try_from(cols).unwrap_or(0);
        let Some(popped) = pop_line(&mut term.sb_buffer, cols, whole, cells, rows, keep) else {
            return 0;
        };
        term.sb_line = None;
        // The next refresh writes the line that has the rows again (#595, #971).
        let number = term.sb_rows - popped.rows as u64;
        term.sb_touched = Some(term.sb_touched.map_or(number, |t| t.min(number)));
        term.sb_rows -= popped.removed as u64;
        if popped.line_left {
            term.sb_lines -= 1;
        }

        if !term.synchronized_output {
            invalidate_terminal_add(term_id);
        }

        1
    })
}

fn term_sb_clear(term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        if term.in_altscreen || term.sb_size == 0 || term.sb_buffer.is_empty() {
            return 1;
        }

        term.sb_buffer.clear();
        term.sb_line = None;
        term.sb_lines = 0;
        invalidate_terminal(term_id, term, -1, -1);

        1
    })
}

/// Deletes the history as `term_sb_clear` does, and has the next refresh delete the marks of the
/// screen's lines too: RIS replaced every row, as a new terminal would have (#556).
fn term_full_reset(term_id: Option<&mut TermId>) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        term.sb_buffer.clear();
        term.sb_line = None;
        term.sb_lines = 0;
        term.full_reset = true;
        invalidate_terminal(term_id, term, -1, -1);

        1
    })
}

fn term_sb_marks(each: &mut dyn FnMut(VTermLineInfo) -> bool, term_id: Option<&mut TermId>) {
    let term_id = *term_id.unwrap();
    with_term(term_id, |term| {
        for row in &term.sb_buffer {
            if !each(row.info()) {
                break;
            }
        }
    });
}

/// Clears the newest `rows` rows of history, which leaves no padding before a wide character that
/// wrapped (#888), and with `own_lines` makes each a line of its own; the next refresh writes
/// their lines again (#691, #765, #971). A row that continued the row above it keeps counting with
/// that line for 'scrollback' (`broken_wrap`), so the clear deletes no old line (#981).
fn term_sb_blank(
    rows: usize,
    blank: &VTermScreenCell,
    own_lines: bool,
    term_id: Option<&mut TermId>,
) {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        let rows = rows.min(term.sb_buffer.len());
        if rows == 0 {
            return;
        }
        if own_lines {
            term.sb_line = None;
        }
        for row in term.sb_buffer.iter_mut().take(rows) {
            row.fill(blank);
            row.info_mut().set_spacer_head(false);
            if own_lines && row.info().continuation() {
                row.info_mut().set_continuation(false);
                row.info_mut().set_broken_wrap(true);
            }
        }
        let number = term.sb_rows - rows as u64;
        term.sb_touched = Some(term.sb_touched.map_or(number, |t| t.min(number)));
        if !term.synchronized_output {
            invalidate_terminal_add(term_id);
        }
    });
}

pub fn term_clipboard_set(mask: VTermSelectionMask, data: std::ffi::CString) {
    // The write sets the register of each selection it names: `*` for `p`, and `+` for `c` and for
    // the selections that have no register (#631). For both, `"` makes the provider set `+`, and
    // `*` too when `*` uses another tool, as for a yank with 'clipboard' "unnamed,unnamedplus".
    let mask = mask as u16;
    let primary = (mask & VTERM_SELECTION_PRIMARY) != 0;
    let others = (mask & !VTERM_SELECTION_PRIMARY) != 0;
    let regname: &[u8] = match (primary, others) {
        (true, true) => b"\"",
        (true, false) => b"*",
        (false, _) => b"+",
    };

    let lines = tv_list_alloc(K_LIST_LEN_MAY_KNOW_CONST);
    for line in data.as_bytes().split(|&b| b == b'\n') {
        tv_list_append_bytes(&lines, line);
    }
    drop(data);

    let args = tv_list_alloc(3);
    tv_list_append_list(&args, Some(&lines));

    tv_list_append_bytes(&args, b"v");
    tv_list_append_bytes(&args, regname);
    eval_call_provider(c"clipboard", c"set", &args, true);
}

fn term_selection_set(
    mask: VTermSelectionMask,
    frag: VTermStringFragment,
    term_id: Option<&mut TermId>,
) -> i32 {
    let term_id = *term_id.unwrap();
    with_term_mut(term_id, |term| {
        if frag.initial() {
            term.selection.clear();
        }

        if !frag.is_empty() {
            term.selection.extend_from_slice(frag.as_bytes());
        }

        if frag.final_() {
            let bytes = &term.selection;
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            let data = std::ffi::CString::new(&bytes[..end]).unwrap();
            multiqueue_put_event(main_loop_events(), Event::TermClipboardSet { mask, data });
        }
    });

    1
}

fn convert_modifiers(modifiers: i32) -> Mods {
    let mut mods = Mods::NONE;
    if (modifiers & i32::from(MOD_MASK_SHIFT)) != 0 {
        mods |= Mods::SHIFT;
    }
    if (modifiers & i32::from(MOD_MASK_CTRL)) != 0 {
        mods |= Mods::CTRL;
    }
    if (modifiers & i32::from(MOD_MASK_ALT)) != 0 {
        mods |= Mods::ALT;
    }
    if (modifiers & i32::from(MOD_MASK_CMD)) != 0 {
        mods |= Mods::SUPER;
    }
    mods
}

fn convert_key(key: i32) -> Option<Key> {
    Some(match key {
        K_BS => Key::Backspace,
        K_TAB | TAB => Key::Tab,
        CTRL_M => Key::Enter,
        ESC => Key::Escape,

        K_UP => Key::ArrowUp,
        K_DOWN => Key::ArrowDown,
        K_LEFT => Key::ArrowLeft,
        K_RIGHT => Key::ArrowRight,

        K_INS => Key::Insert,
        K_DEL => Key::Delete,
        K_HOME => Key::Home,
        K_END => Key::End,
        K_PAGEUP => Key::PageUp,
        K_PAGEDOWN => Key::PageDown,

        K_K0 => Key::Numpad(0),
        K_K1 => Key::Numpad(1),
        K_K2 => Key::Numpad(2),
        K_K3 => Key::Numpad(3),
        K_K4 => Key::Numpad(4),
        K_K5 => Key::Numpad(5),
        K_K6 => Key::Numpad(6),
        K_K7 => Key::Numpad(7),
        K_K8 => Key::Numpad(8),
        K_K9 => Key::Numpad(9),
        K_KPOINT => Key::NumpadDecimal,
        K_KENTER => Key::NumpadEnter,
        K_KPLUS => Key::NumpadAdd,
        K_KMINUS => Key::NumpadSubtract,
        K_KMULTIPLY => Key::NumpadMultiply,
        K_KDIVIDE => Key::NumpadDivide,
        K_KCOMMA => Key::NumpadComma,
        K_KEQUAL => Key::NumpadEqual,
        // The keypad keys with Num Lock off. Neovim sends the digit keys for them, which type the
        // digits (#794).
        K_KUP => Key::NumpadUp,
        K_KDOWN => Key::NumpadDown,
        K_KLEFT => Key::NumpadLeft,
        K_KRIGHT => Key::NumpadRight,
        K_KPAGEUP => Key::NumpadPageUp,
        K_KPAGEDOWN => Key::NumpadPageDown,
        K_KHOME => Key::NumpadHome,
        K_KEND => Key::NumpadEnd,
        K_KINS => Key::NumpadInsert,
        K_KDEL => Key::NumpadDelete,
        K_KORIGIN => Key::NumpadBegin,

        K_F1 => Key::F(1),
        K_F2 => Key::F(2),
        K_F3 => Key::F(3),
        K_F4 => Key::F(4),
        K_F5 => Key::F(5),
        K_F6 => Key::F(6),
        K_F7 => Key::F(7),
        K_F8 => Key::F(8),
        K_F9 => Key::F(9),
        K_F10 => Key::F(10),
        K_F11 => Key::F(11),
        K_F12 => Key::F(12),
        K_F13 => Key::F(13),
        K_F14 => Key::F(14),
        K_F15 => Key::F(15),
        K_F16 => Key::F(16),
        K_F17 => Key::F(17),
        K_F18 => Key::F(18),
        K_F19 => Key::F(19),
        K_F20 => Key::F(20),
        K_F21 => Key::F(21),
        K_F22 => Key::F(22),
        K_F23 => Key::F(23),
        K_F24 => Key::F(24),
        K_F25 => Key::F(25),

        _ => return None,
    })
}

/// The held button to report in motion events: like xterm, the one with the lowest X11 button
/// number.
fn held_mouse_button(buttons: u16) -> Option<MouseButton> {
    [
        MouseButton::Left,
        MouseButton::Middle,
        MouseButton::Right,
        MouseButton::Eight,
        MouseButton::Nine,
    ]
    .into_iter()
    .find(|button| buttons & button.bit() != 0)
}

/// Encodes a mouse event and sends it to the terminal.
///
/// `button` is `None` for motion without a held button.
fn send_mouse_report(
    term_id: TermId,
    action: MouseAction,
    button: Option<MouseButton>,
    row: i32,
    col: i32,
    mods: Mods,
) {
    let event = mouse_encode::Event {
        action,
        button,
        mods,
        col,
        row,
    };
    let mut buf = Vec::new();
    with_term_mut(term_id, |term| {
        // Wheel buttons are never held, so a wheel press is only in `action`.
        let any_button_pressed = term.mouse_buttons != 0 || action == MouseAction::Press;
        term.mouse_encoder
            .encode(&mut buf, &event, any_button_pressed);
    });
    if !buf.is_empty() {
        terminal_send(term_id, &buf);
    }
}

/// `button` is `None` for motion only.
fn mouse_action(
    term_id: TermId,
    button: Option<MouseButton>,
    row: i32,
    col: i32,
    pressed: bool,
    mods: Mods,
) {
    // Encode with the modes that the program has selected now (#548).
    let (tracking, format) = with_vterm(term_id, |vt| vterm_state_mouse_modes(vt.state_ref()));
    let held = with_term_mut(term_id, |term| {
        term.mouse_encoder.set_modes(tracking, format);
        held_mouse_button(term.mouse_buttons)
    });

    send_mouse_report(term_id, MouseAction::Motion, held, row, col, mods);

    let Some(button) = button else {
        return;
    };

    // Wheel buttons (4-7) are only pressed, the others are held until released.
    if !matches!(
        button,
        MouseButton::Four | MouseButton::Five | MouseButton::Six | MouseButton::Seven
    ) {
        let changed = with_term_mut(term_id, |term| {
            let old_buttons = term.mouse_buttons;
            term.mouse_buttons = if pressed {
                old_buttons | button.bit()
            } else {
                old_buttons & !button.bit()
            };
            term.mouse_buttons != old_buttons
        });
        if !changed {
            return; // A drag, or a release of a button that wasn't pressed.
        }
    }

    let action = if pressed {
        MouseAction::Press
    } else {
        MouseAction::Release
    };
    send_mouse_report(term_id, action, Some(button), row, col, mods);
}

fn send_mouse_event(term_id: TermId, c: i32) -> bool {
    let mut row = input_state().mouse_row.get();
    let mut col = input_state().mouse_col.get();
    let mut grid = input_state().mouse_grid.get();
    let mut is_term_mouse_win = false;
    if let Some(mouse_win) = mouse_find_win_inner(&mut grid, &mut row, &mut col) {
        is_term_mouse_win = (*mouse_win).buf().terminal.get() == term_id;
        let (suspended, closed) = with_term(term_id, |t| (t.suspended, t.closed));
        let tracking = with_vterm(term_id, |vt| vterm_state_mouse_modes(vt.state_ref()).0)
            != mouse_encode::Tracking::None;
        let offset = win_col_off(&mouse_win);
        let in_window = !suspended
            && !closed
            && is_term_mouse_win
            && row >= 0
            && (grid > 1 || row + mouse_win.w_winbar_height.get() < mouse_win.w_height.get())
            && col >= offset
            && (grid > 1 || col < mouse_win.w_width.get());
        // A window smaller than the terminal shows only part of it, and one larger than a
        // 132-column terminal shows more: a history line or a column past the terminal is outside
        // it, as the number column is (#655).
        let cell = if in_window {
            terminal_cell_at(term_id, &mouse_win, row, col)
        } else {
            None
        };
        let in_terminal = cell.is_some();
        if let Some((cell_row, cell_col)) = cell
            && tracking
        {
            // Event in the terminal window and the program enabled mouse events: translate and
            // forward the event.
            let (button, pressed) = match c {
                K_LEFTDRAG | K_LEFTMOUSE => (Some(MouseButton::Left), true),
                K_LEFTRELEASE => (Some(MouseButton::Left), false),
                K_MIDDLEDRAG | K_MIDDLEMOUSE => (Some(MouseButton::Middle), true),
                K_MIDDLERELEASE => (Some(MouseButton::Middle), false),
                K_RIGHTDRAG | K_RIGHTMOUSE => (Some(MouseButton::Right), true),
                K_RIGHTRELEASE => (Some(MouseButton::Right), false),
                K_X1DRAG | K_X1MOUSE => (Some(MouseButton::Eight), true),
                K_X1RELEASE => (Some(MouseButton::Eight), false),
                K_X2DRAG | K_X2MOUSE => (Some(MouseButton::Nine), true),
                K_X2RELEASE => (Some(MouseButton::Nine), false),
                K_MOUSEDOWN => (Some(MouseButton::Four), true),
                K_MOUSEUP => (Some(MouseButton::Five), true),
                K_MOUSERIGHT => (Some(MouseButton::Six), true),
                K_MOUSELEFT => (Some(MouseButton::Seven), true),
                K_MOUSEMOVE => (None, false),
                _ => return false,
            };

            let mods = convert_modifiers(input_state().mod_mask.get());
            mouse_action(term_id, button, cell_row, cell_col, pressed, mods);
            return false;
        }

        // In alternate scroll mode (1007) on the alternate screen, the vertical wheel sends the
        // program a cursor key for each line that the window would scroll, and Terminal mode
        // continues, as in xterm and the Ghostty application (#549).
        if in_terminal
            && (c == K_MOUSEDOWN || c == K_MOUSEUP)
            && let Some(key) = with_vterm(term_id, |vt| {
                vterm_state_alternate_scroll_key(vt.state_ref(), c == K_MOUSEDOWN)
            })
        {
            let mod_mask = input_state().mod_mask.get();
            let lines = if (mod_mask & i32::from(MOD_MASK_SHIFT | MOD_MASK_CTRL)) != 0 {
                mouse_win.w_botline.get() - mouse_win.w_topline.get()
            } else {
                opt_vars().p_mousescroll_vert.get() as i32
            };
            if lines > 0 {
                terminal_send(term_id, &key.repeat(lines as usize));
            }
            return false;
        }

        if c == K_MOUSEUP || c == K_MOUSEDOWN || c == K_MOUSELEFT || c == K_MOUSERIGHT {
            let save_curwin = curwin();
            set_curwin(&mouse_win);
            workspace_state().curbuf.set(curwin().w_buffer.get());

            let mut cap = Cmdarg::new();
            cap.cmdchar = c;
            cap.arg = match c {
                K_MOUSEUP => MSCR_UP,
                K_MOUSEDOWN => MSCR_DOWN,
                K_MOUSELEFT => MSCR_LEFT,
                K_MOUSERIGHT => MSCR_RIGHT,
                _ => std::process::abort(),
            };

            do_mousescroll(&mut cap);

            curwin().w_redr_status.set(true);
            set_curwin(save_curwin);
            workspace_state().curbuf.set(curwin().w_buffer.get());
            redraw_later(Some(&mouse_win), UPD_NOT_VALID);
            with_term_mut(term_id, |term| invalidate_terminal(term_id, term, -1, -1));
            return mouse_win == curwin();
        }
    }

    if (c == K_LEFTRELEASE && is_term_mouse_win) || c == K_MOUSEMOVE {
        return false;
    }

    requeue_key(
        input_state().vgetc_char.get(),
        input_state().vgetc_mod_mask.get(),
        0,
        true,
    );
    true
}

/// The terminal cell that window `wp` draws at `row` and `col` of its text area, found through
/// the window's scroll, wrapping and number column as a click in a buffer finds its line and
/// column, or `None` when the position shows no cell of the terminal's screen (#655).
fn terminal_cell_at(term_id: TermId, wp: &WinInfoInfo, row: i32, col: i32) -> Option<(i32, i32)> {
    let (mut row, mut col, mut lnum) = (row, col, 0);
    // mouse_comp_pos() sets v:lnum and v:virtnum for 'statuscolumn' click handlers. An event in
    // the terminal doesn't click the buffer, so keep their values.
    let saved = (get_vim_var_nr(VV_LNUM), get_vim_var_nr(VV_VIRTNUM));
    let below_last_line = mouse_comp_pos(wp, &mut row, &mut col, &mut lnum);
    set_vim_var_nr(VV_LNUM, saved.0);
    set_vim_var_nr(VV_VIRTNUM, saved.1);
    let (mut rows, mut cols) = (0, 0);
    with_vterm(term_id, |vt| vterm_get_size(vt, &mut rows, &mut cols));
    // The window draws the lines as the last refresh left them, so a line's rows are those that the
    // screen had then (#940); a line whose last row was history then shows no cell of the screen.
    let lines = buffer_lines(&wp.buf());
    let (line, shift) = with_term(term_id, |term| {
        let shift = i128::from(term.sb_rows) - i128::from(term.published.screen);
        let shift = shift.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32;
        line_rows(term, lines, lnum).map(|line| (line, shift))
    })?;
    if below_last_line || !(0..rows).contains(&line.last.saturating_add(shift)) {
        return None;
    }
    // `col` is a screen column of the line. Find the character there as a click in a buffer does,
    // so a click on inline virtual text gives the character after it, then the character's cell
    // (#923): in the line's rows, or, on a line that the user changed with 'modifiable', counting
    // the cells of its own text as the terminal does.
    let byte = vcol2col(wp, lnum, col, None);
    let mut pos = CursorPos {
        lnum,
        col: byte,
        coladd: 0,
    };
    let mut end = 0;
    getvcol(wp, &mut pos, None, None, Some(&mut end), 0);
    let (first, width) = if line_shows_rows(term_id, &wp.buf(), lnum, line) {
        with_term(term_id, |term| {
            with_vterm(term_id, |vt| {
                byte_cell_pos(line_cells(TermRows::new(&term.sb_buffer, vt), line), byte)
            })
        })
    } else {
        crate::memline::with_ml_buf_line(&wp.buf(), lnum, |line| {
            byte_cell_pos(text_cells(line), byte)
        })
    };
    // The character's own columns end its screen columns; a column past the text counts from the
    // end of the text.
    let cell = first + (col - (end + 1 - width)).max(0);
    let (row, col) = with_term(term_id, |term| {
        with_vterm(term_id, |vt| {
            line_cell_pos(TermRows::new(&term.sb_buffer, vt), line, cell)
        })
    });
    let row = row.saturating_add(shift);
    ((0..rows).contains(&row) && col < cols).then_some((row, col))
}

/// Puts the text of the first `end_col` columns of `row`, a row of the screen, in `textbuf`,
/// up to `TEXTBUF_LIMIT`.
fn fetch_row(term_id: TermId, term: &mut Terminal, row: i32, end_col: i32) {
    debug_assert!(row >= 0);
    let mut text = Vec::new();
    with_vterm(term_id, |vt| {
        screen_row_text(vt.screen_ref(), row, end_col, false, &mut text);
    });
    term.textbuf[..text.len()].copy_from_slice(&text);
    term.textbuf[text.len()] = 0;
}

/// Appends the text of the first `end_col` columns of `row`, a row of `screen`, to `out`: each
/// character, and a space for each cell without one before the last character, or before `end_col`
/// if `joined`. The text stops once it has `TEXTBUF_LIMIT` bytes.
fn screen_row_text(screen: &VTermScreen, row: i32, end_col: i32, joined: bool, out: &mut Vec<u8>) {
    let start = out.len();
    let mut col: i32 = 0;
    let mut line_len: usize = 0;
    let mut schar = [0u8; MAX_SCHAR_SIZE];

    while col < end_col && out.len() - start < TEXTBUF_LIMIT {
        let mut cell = VTermScreenCell::default();
        vterm_screen_get_cell(screen, VTermPos { row, col }, &mut cell);
        if cell.schar != 0 {
            let len = schar_get_bytes(&mut schar, cell.schar);
            out.extend_from_slice(&schar[..len]);
            line_len = out.len() - start;
        } else {
            out.push(b' ');
            if joined {
                line_len = out.len() - start;
            }
        }
        col += i32::from(cell.width);
    }

    out.truncate(start + line_len);
}

/// The buffer line of a history row: its text, cut where `fetch_row()` would stop, so a row reads
/// the same on the screen and in history (#904).
fn history_line(row: &HistoryRow) -> &[u8] {
    let text = row.text();
    // Every cell's text starts before the end of the row's text.
    if text.len() <= TEXTBUF_LIMIT {
        return text;
    }
    let mut pos = 0;
    let mut line_len = 0;
    let mut covered = 0;
    for cell in row.cells() {
        if covered > 0 {
            covered -= 1;
            continue;
        }
        if pos >= TEXTBUF_LIMIT {
            break;
        }
        if cell.schar != 0 {
            pos += schar_len(cell.schar);
            line_len = pos;
        } else {
            pos += 1;
        }
        covered = usize::try_from(cell.width).unwrap_or(1).saturating_sub(1);
    }
    &text[..line_len]
}

/// A cell as the position mapping reads it: the bytes of its text, 0 for a blank cell, which a line
/// shows as a space, and the columns it takes.
#[derive(Clone, Copy)]
struct CellSpan {
    bytes: usize,
    width: i32,
}

impl From<VTermScreenCell> for CellSpan {
    fn from(cell: VTermScreenCell) -> Self {
        CellSpan {
            bytes: if cell.schar != 0 {
                schar_len(cell.schar)
            } else {
                0
            },
            width: i32::from(cell.width).max(1),
        }
    }
}

/// The cells that the terminal gives `text`, the text of a line that the user changed, as
/// `vterm::state::text_cells()` measures them.
fn text_cells(text: &[u8]) -> impl Iterator<Item = CellSpan> {
    let mut cells = Vec::new();
    crate::vterm::state::text_cells(text, |bytes, width| cells.push(CellSpan { bytes, width }));
    cells.into_iter()
}

/// The byte that cell `col` has in a text whose cells `cells` gives, skipping the cells that a wide
/// character covers: a cell of a wide character gives the character's first byte, and a cell past
/// the text gives the text's length plus the cells between them.
fn cell_byte_col(cells: impl Iterator<Item = CellSpan>, col: i32) -> i32 {
    let mut at = 0;
    let mut pos = 0;
    let mut line_len = 0;
    let mut text_end = 0;
    for cell in cells {
        if col < at + cell.width {
            return pos as i32;
        }
        if cell.bytes != 0 {
            pos += cell.bytes;
            line_len = pos;
            text_end = at + cell.width;
        } else {
            pos += 1;
        }
        at += cell.width;
    }
    line_len as i32 + (col - text_end)
}

/// The first cell, and the number of cells, of the character at `byte` in a text whose cells
/// `cells` gives as `cell_byte_col()` reads them, the inverse of `cell_byte_col()`. The end of the
/// cells gives the cell after them, one cell wide; a shorter row ends in blank cells.
fn byte_cell_pos(cells: impl Iterator<Item = CellSpan>, byte: i32) -> (i32, i32) {
    let mut at = 0;
    let mut pos = 0;
    for cell in cells {
        // A blank cell is a space in the text.
        let bytes = cell.bytes.max(1);
        if byte < (pos + bytes) as i32 {
            return (at, cell.width);
        }
        pos += bytes;
        at += cell.width;
    }
    (at, 1)
}

/// A terminal's rows as the row map reads them: its history, the newest row first, and its
/// emulator's screen. Rows are numbered as `LineRows` numbers them.
#[derive(Clone, Copy)]
struct TermRows<'a> {
    history: &'a VecDeque<HistoryRow>,
    vt: &'a VTerm,
    height: i32,
    width: i32,
}

impl<'a> TermRows<'a> {
    fn new(history: &'a VecDeque<HistoryRow>, vt: &'a VTerm) -> Self {
        let (mut height, mut width) = (0, 0);
        vterm_get_size(vt, &mut height, &mut width);
        Self {
            history,
            vt,
            height,
            width,
        }
    }

    /// The row of history that `row` is, if it is one.
    fn history_row(self, row: i32) -> Option<&'a HistoryRow> {
        let index = usize::try_from(-1 - i64::from(row)).ok()?;
        self.history.get(index)
    }

    /// Whether `row` is a row of history or of the screen.
    fn has_row(self, row: i32) -> bool {
        if row < 0 {
            self.history_row(row).is_some()
        } else {
            row < self.height
        }
    }

    /// The columns of `row`: a row of history has the width that the screen had when it left. A
    /// double-width row (DECDWL) has half of them, each two columns wide (#562).
    fn cols(self, row: i32) -> i32 {
        let (cols, info) = if row < 0 {
            match self.history_row(row) {
                Some(history) => (
                    i32::try_from(history.cols()).unwrap_or(i32::MAX),
                    history.info(),
                ),
                None => return 0,
            }
        } else if row < self.height {
            (self.width, self.vt.state_ref().lineinfo_at(row as usize))
        } else {
            return 0;
        };
        if info.doublewidth() != 0 {
            cols / 2
        } else {
            cols
        }
    }

    /// Whether `row` continues the line of the row above it.
    fn continues(self, row: i32) -> bool {
        if row < 0 {
            self.history_row(row)
                .is_some_and(|history| history.info().continuation())
        } else {
            row < self.height && self.vt.state_ref().lineinfo_at(row as usize).continuation()
        }
    }

    /// Whether the last column of `row` is the one that a wide character skipped when it wrapped
    /// to the next row (#888).
    fn spacer_head(self, row: i32) -> bool {
        if row < 0 {
            self.history_row(row)
                .is_some_and(|history| history.info().spacer_head())
        } else {
            row < self.height && self.vt.state_ref().lineinfo_at(row as usize).spacer_head()
        }
    }

    /// Whether `row` starts with a wide character.
    fn starts_wide(self, row: i32) -> bool {
        if row < 0 {
            self.history_row(row)
                .and_then(|history| history.cells().next())
                .is_some_and(|cell| cell.width == 2)
        } else {
            row < self.height && starts_wide(self.vt.screen_ref().row_cells(row))
        }
    }

    /// The columns that `row` gives a line that it doesn't end: all of them but the one that a
    /// wide character skipped when it wrapped, while that character starts the next row. Once it
    /// doesn't, the column is an ordinary blank, as the emulator's re-wrap keeps it (#975).
    fn joined_cols(self, row: i32) -> i32 {
        let padded = self.spacer_head(row) && self.starts_wide(row + 1);
        self.cols(row) - i32::from(padded)
    }

    /// The cells of `row` as `cell_byte_col()` reads them; none for a row that doesn't exist.
    fn row_cells(self, row: i32) -> RowCells<'a> {
        if row < 0 {
            match self.history_row(row) {
                Some(history) => RowCells::History {
                    cells: history.cells(),
                    covered: 0,
                },
                None => RowCells::None,
            }
        } else if row < self.height {
            RowCells::Screen {
                screen: self.vt.screen_ref(),
                row,
                at: 0,
                cols: self.width,
            }
        } else {
            RowCells::None
        }
    }
}

/// The cells of a row, as `TermRows::row_cells()` gives them.
enum RowCells<'a> {
    History {
        cells: HistoryCells<'a>,
        /// The cells left that the last wide character covers.
        covered: usize,
    },
    Screen {
        screen: &'a VTermScreen,
        row: i32,
        at: i32,
        cols: i32,
    },
    None,
}

impl Iterator for RowCells<'_> {
    type Item = CellSpan;

    fn next(&mut self) -> Option<CellSpan> {
        match self {
            RowCells::History { cells, covered } => loop {
                let cell = cells.next()?;
                if *covered > 0 {
                    *covered -= 1;
                    continue;
                }
                *covered = usize::try_from(cell.width).unwrap_or(1).saturating_sub(1);
                return Some(CellSpan::from(cell));
            },
            RowCells::Screen {
                screen,
                row,
                at,
                cols,
            } => (*at < *cols).then(|| {
                let mut cell = VTermScreenCell::default();
                vterm_screen_get_cell(
                    screen,
                    VTermPos {
                        row: *row,
                        col: *at,
                    },
                    &mut cell,
                );
                *at += i32::from(cell.width).max(1);
                CellSpan::from(cell)
            }),
            RowCells::None => None,
        }
    }
}

/// The cells of a line, as `line_cells()` gives them.
struct LineCells<'a> {
    rows: TermRows<'a>,
    last: i32,
    row: i32,
    cells: RowCells<'a>,
    /// Whether the row isn't the line's last, so its blank cells are spaces.
    joined: bool,
    /// The columns of the row that give cells, and the column of its next cell.
    end: i32,
    at: i32,
    /// The bytes of the row's text before its next cell.
    pos: usize,
}

impl LineCells<'_> {
    fn start_row(&mut self, row: i32) {
        self.row = row;
        self.cells = self.rows.row_cells(row);
        self.joined = row != self.last;
        self.end = if self.joined {
            self.rows.joined_cols(row)
        } else {
            i32::MAX
        };
        self.at = 0;
        self.pos = 0;
    }
}

impl Iterator for LineCells<'_> {
    type Item = CellSpan;

    fn next(&mut self) -> Option<CellSpan> {
        loop {
            if self.at < self.end
                && self.pos < TEXTBUF_LIMIT
                && let Some(mut cell) = self.cells.next()
            {
                if self.joined && cell.bytes == 0 {
                    cell.bytes = 1;
                }
                self.at += cell.width;
                self.pos += cell.bytes.max(1);
                return Some(cell);
            }
            if self.row >= self.last {
                return None;
            }
            self.start_row(self.row + 1);
        }
    }
}

/// The cells of `line`, as `cell_byte_col()` reads them and as `line_text()` gives their text:
/// every row but the last gives all its columns, a cell without a character as a space, except the
/// column that a wide character skipped when it wrapped (#888); the last row gives its cells. Each
/// row's cells stop where its text reaches `TEXTBUF_LIMIT` bytes, as `fetch_row()` stops.
fn line_cells(rows: TermRows<'_>, line: LineRows) -> LineCells<'_> {
    let mut cells = LineCells {
        rows,
        last: line.last,
        row: line.first,
        cells: RowCells::None,
        joined: false,
        end: 0,
        at: 0,
        pos: 0,
    };
    cells.start_row(line.first);
    cells
}

/// The cell at column `col` of `row`, one of the rows of `line`, counting the line's cells from 0
/// as `line_cells()` gives them.
fn line_cell(rows: TermRows<'_>, line: LineRows, row: i32, col: i32) -> i32 {
    (line.first..row)
        .map(|row| rows.joined_cols(row))
        .sum::<i32>()
        + col
}

/// The row and column of cell `cell` of `line`, the inverse of `line_cell()`. A cell past the
/// line's last row is in that row, past its columns.
fn line_cell_pos(rows: TermRows<'_>, line: LineRows, mut cell: i32) -> (i32, i32) {
    for row in line.first..line.last {
        let cols = rows.joined_cols(row);
        if cell < cols {
            return (row, cell);
        }
        cell -= cols;
    }
    (line.last, cell)
}

/// Puts the text of `line` in `out`, as the buffer shows the line: the text of the cells that
/// `line_cells()` gives, which the last row gives up to its last character, as `fetch_row()` and
/// `history_line()` give a row's text.
fn line_text(rows: TermRows<'_>, line: LineRows, out: &mut Vec<u8>) {
    line_text_pieces(rows, line, out, None);
}

/// `line_text()`, also putting in `pieces` the byte where the text of each row starts.
fn line_text_pieces(
    rows: TermRows<'_>,
    line: LineRows,
    out: &mut Vec<u8>,
    mut pieces: Option<&mut Vec<u32>>,
) {
    out.clear();
    for row in line.rows() {
        if let Some(pieces) = pieces.as_deref_mut() {
            pieces.push(out.len() as u32);
        }
        let joined = row != line.last;
        if let Some(history) = rows.history_row(row) {
            if joined {
                push_joined_history_text(history, rows.joined_cols(row), out);
            } else {
                out.extend_from_slice(history_line(history));
            }
        } else if rows.has_row(row) {
            let end = if joined {
                rows.joined_cols(row)
            } else {
                rows.width
            };
            screen_row_text(rows.vt.screen_ref(), row, end, joined, out);
        }
    }
}

/// Appends the text of the first `end` columns of `row`, a row of history that the line doesn't
/// end, to `out`: its text, and a space for each cell after it, up to `TEXTBUF_LIMIT` bytes.
fn push_joined_history_text(row: &HistoryRow, end: i32, out: &mut Vec<u8>) {
    let text = row.text();
    if row.one_byte_cells() {
        // Each cell is a byte of the text, or a space after it.
        let count = row
            .cols()
            .min(usize::try_from(end).unwrap_or(0))
            .min(TEXTBUF_LIMIT);
        let taken = count.min(text.len());
        out.extend_from_slice(&text[..taken]);
        out.resize(out.len() + count - taken, b' ');
        return;
    }
    let mut taken = 0;
    let mut pos = 0;
    let mut at = 0;
    let mut covered = 0;
    for cell in row.cells() {
        if covered > 0 {
            covered -= 1;
            continue;
        }
        if at >= end || pos >= TEXTBUF_LIMIT {
            break;
        }
        let bytes = CellSpan::from(cell).bytes.max(1);
        match text.get(taken..taken + bytes) {
            Some(cell_text) => {
                out.extend_from_slice(cell_text);
                taken += bytes;
            }
            _ => {
                // Every cell's text starts before the end of the row's text.
                debug_assert!(taken >= text.len(), "cell {at} has no text in its row");
                out.push(b' ');
            }
        }
        pos += bytes;
        let width = i32::from(cell.width).max(1);
        covered = (width - 1) as usize;
        at += width;
    }
}

/// The byte column, in line `lnum` of `buf`, of cell `cell` of the line, counting its cells from 0
/// as `line_cells()` gives them, or `cell` if the line shows no row.
fn line_byte_col(term_id: TermId, buf: &FileBuf, lnum: Linenr, cell: i32) -> i32 {
    let lines = buffer_lines(buf);
    with_term(term_id, |term| {
        with_vterm(term_id, |vt| {
            let rows = TermRows::new(&term.sb_buffer, vt);
            match line_rows(term, lines, lnum) {
                Some(line) if rows.has_row(line.first) => {
                    cell_byte_col(line_cells(rows, line), cell)
                }
                // A row that left the terminal gives cells without text, so the column stays the
                // same.
                _ => cell,
            }
        })
    })
}

/// Whether buffer line `lnum` of `buf` shows the text of `line` as the terminal wrote it: with
/// 'modifiable' the user can change the line.
fn line_shows_rows(term_id: TermId, buf: &FileBuf, lnum: Linenr, line: LineRows) -> bool {
    let mut text = Vec::new();
    with_term(term_id, |term| {
        with_vterm(term_id, |vt| {
            line_text(TermRows::new(&term.sb_buffer, vt), line, &mut text);
        });
    });
    crate::memline::with_ml_buf_line(buf, lnum, |buffer_line| buffer_line == text)
}

/// Whether line `lnum` of `buf`, a line that the terminal wrote, is one that the user changed with
/// 'modifiable' since, which the next refresh doesn't write again: it no longer has the text of its
/// rows. The refresh writes a line whose rows the program changed, and after a resize, a full
/// reset or a synchronized update (mode 2026), every line of the screen (#931, #971).
fn edited_line(term_id: TermId, buf: &FileBuf, lnum: Linenr) -> bool {
    let tick = buf_get_changedtick(buf);
    if with_term(term_id, |term| !term.edited && tick == term.written_tick) {
        return false;
    }
    let lines = buffer_lines(buf);
    let line = with_term(term_id, |term| {
        let line = line_rows(term, lines, lnum)?;
        let rewritten = line.last >= 0
            && (term.pending.size.is_some()
                || term.pending.resize
                || term.reflowed
                || term.full_reset
                || term.synchronized_output
                || (line.first.max(0) < term.invalid_end && term.invalid_start <= line.last));
        (!rewritten).then_some(line)
    });
    line.is_some_and(|line| !line_shows_rows(term_id, buf, lnum, line))
}

/// Puts cell `col` of `row`, a row of the screen, in `cell`.
fn fetch_cell(term_id: TermId, row: i32, col: i32, cell: &mut VTermScreenCell) -> bool {
    with_vterm(term_id, |vt| {
        vterm_screen_get_cell(vt.screen_ref(), VTermPos { row, col }, cell);
    });
    true
}

fn invalidate_terminal(term_id: TermId, term: &mut Terminal, start_row: i32, end_row: i32) {
    if start_row != -1 && end_row != -1 {
        term.invalid_start = term.invalid_start.min(start_row);
        term.invalid_end = term.invalid_end.max(end_row);
    }

    // During a synchronized update (mode 2026), keep the damage but refresh only when the update
    // ends. A resize of the window ends it, at the refresh (#758, #850), and so does its time limit
    // (`sync_limit_timer_cb()`, #1034).
    if term.synchronized_output && term.pending.size.is_none() {
        return;
    }

    invalidate_terminal_add(term_id);
    if !REFRESH_PENDING.get() {
        REFRESH_TIMER.with(|timer| {
            time_watcher_start(timer, REFRESH_DELAY, 0);
        });
        REFRESH_PENDING.set(true);
    }
}

pub fn terminal_check_refresh() {
    multiqueue_process_events(refresh_timer_events());
}

/// Refreshes the terminal now if it is waiting for the refresh timer.
fn flush_refresh(term_id: TermId) {
    if take_invalidated(term_id) {
        block_autocmds();
        refresh_terminal(term_id);
        unblock_autocmds();
    }
}

/// Refreshes the terminal now, whether or not it is waiting for the refresh timer, which takes its
/// list before it refreshes each terminal on it: a request handled during the refresh of another
/// terminal finds this one off the list but not yet refreshed. As in Neovim's
/// `emit_termrequest()`, autocommands aren't blocked: a buffer-update callback of this refresh can
/// handle another request, which runs its handlers at once (#964).
fn refresh_now(term_id: TermId) {
    take_invalidated(term_id);
    refresh_terminal(term_id);
}

/// Takes the terminal off the list of those waiting for the refresh timer before a refresh, so
/// that a refresh that its callbacks ask for stays on it. Returns whether it was on the list.
fn take_invalidated(term_id: TermId) -> bool {
    INVALIDATED_TERMINALS.with(|cell| {
        let mut list = cell.borrow_mut();
        if let Some(pos) = list.iter().position(|&t| t == term_id) {
            list.swap_remove(pos);
            true
        } else {
            false
        }
    })
}

fn refresh_terminal(term_id: TermId) {
    // A refresh that the buffer-update callbacks of this terminal's refresh ask for runs after it
    // (#950).
    if with_term_mut(term_id, |t| {
        t.held_refresh |= t.writing_buffer;
        t.writing_buffer
    }) {
        return;
    }
    let buf_handle = with_term(term_id, |t| t.buf_handle);
    let Some(buf) = handle_get_buffer_opt(buf_handle) else {
        return;
    };
    let resized = refresh_size(term_id);
    // Anything else that changed the buffer's text since the terminal last wrote it, including
    // the editor code that the resize above can run, before the terminal writes it again.
    let tick = buf_get_changedtick(&buf);
    with_term_mut(term_id, |t| t.edited |= tick != t.written_tick);
    let followers = followers(&buf);
    writing_buffer(term_id, || refresh_lines(term_id, &buf));
    let tick = buf_get_changedtick(&buf);
    with_term_mut(term_id, |t| t.written_tick = tick);

    adjust_topline_cursor(term_id, &buf, &followers);

    let (mut height, mut width) = (0, 0);
    with_vterm(term_id, |vt| vterm_get_size(vt, &mut height, &mut width));
    if with_term_mut(term_id, |t| {
        std::mem::take(&mut t.pending.recolor)
            | (std::mem::replace(&mut t.drawn_width, width) != width)
    }) {
        redraw_buf_range_later(&buf, 1, buf.b_ml.ml_line_count.get());
    }

    if resized {
        for tp in for_all_tabpages_ptr() {
            for wp in for_all_windows_in_tab_ptr(&tp) {
                if !wp.w_buffer.get().is_null()
                    && (*wp).buf().b_fnum.get() == buf_handle
                    && wp.w_leftcol.get() != 0
                {
                    wp.w_leftcol.set(0);
                    curs_columns(&wp, true);
                }
            }
        }
    }

    let pending_events = with_term(term_id, |t| t.pending_events());
    multiqueue_move_events(main_loop_events(), pending_events);
    release_held_work(term_id);
}

/// Runs `f`, which writes the rows of terminal `term_id` into its buffer. Reporting the changed
/// lines can run buffer-update callbacks, and through them any editor code. `f` counts the rows
/// that history gained and dropped when it starts, which output from the callbacks would change,
/// so output that they send to the terminal waits until `f` returns, and a refresh that they ask
/// for runs after the one under way (`release_held_work()`). Neovim writes such output at once
/// (#950).
fn writing_buffer<R>(term_id: TermId, f: impl FnOnce() -> R) -> R {
    with_term_mut(term_id, |t| t.writing_buffer = true);
    let rv = f();
    with_term_mut(term_id, |t| t.writing_buffer = false);
    rv
}

/// Writes the output that terminal `term_id` held while it wrote its buffer, then runs the refresh
/// asked for meanwhile (#950).
fn release_held_work(term_id: TermId) {
    let (chan_id, output, refresh) = with_term_mut(term_id, |t| {
        (
            t.opts.chan_id,
            std::mem::take(&mut t.held_output),
            std::mem::take(&mut t.held_refresh),
        )
    });
    if !output.is_empty() {
        write_output(term_id, chan_id, &output);
    }
    // The `b:term_title` watchers that ran after the write can free this terminal, and a new one
    // can take its ID.
    if refresh && with_term_opt(term_id, |t| t.opts.chan_id == chan_id) == Some(true) {
        refresh_terminal(term_id);
    }
}

/// Returns the cursor shape and blink of the terminal mode of 'guicursor', which the emulator
/// selects when the program resets the cursor (DECSCUSR 0, RIS, DECSTR).
fn default_cursor_from_guicursor() -> (i32, bool) {
    let term_shape = shape_table_entry(SHAPE_IDX_TERM);
    let shape = match term_shape.shape {
        CursorShape::ShapeBlock => VTERM_PROP_CURSORSHAPE_BLOCK,
        CursorShape::ShapeHor => VTERM_PROP_CURSORSHAPE_UNDERLINE,
        CursorShape::ShapeVer => VTERM_PROP_CURSORSHAPE_BAR_LEFT,
    };
    (shape, term_shape.blinkon != 0 && term_shape.blinkoff != 0)
}

/// Applies a 'guicursor' change to all terminals.
pub fn terminal_update_default_cursor_all() {
    let (shape, blink) = default_cursor_from_guicursor();
    for buf in for_all_buffers_ptr() {
        let Some(term_id) = buf.terminal.get().opt() else {
            continue;
        };
        with_vterm_mut(term_id, |vt| {
            vterm_state_set_default_cursor(vterm_obtain_state(vt), shape, blink);
        });
        with_term_mut(term_id, |term| invalidate_terminal(term_id, term, -1, -1));
    }
}

/// The default foreground, background and cursor colors of a terminal.
type DefaultColors = ([u8; 3], [u8; 3], Option<[u8; 3]>);

thread_local! {
    /// `terminal_theme_event()` is queued (#806).
    static THEME_EVENT_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Whether `wp` shows terminal `term_id`: a window of the user's, not one that the editor runs
/// code in a buffer with, nor a hidden float (#806).
fn window_shows(wp: &WinInfoInfo, term_id: TermId) -> bool {
    wp.w_buffer
        .with(|buf| !buf.is_null() && buf.terminal.get() == term_id)
        && !wp.config_hide()
        && !is_ctx_win(wp)
}

/// The window whose colors terminal `term_id` reports (#806): the current window if it shows the
/// terminal, which becomes the window that the terminal was last used in; otherwise that window,
/// if it still shows the terminal; otherwise the first window that shows it, those of the current
/// tab page first.
fn colors_window(term_id: TermId) -> Option<WinPtr> {
    let cur = curwin();
    if window_shows(&cur, term_id) {
        with_term_mut(term_id, |term| term.last_win = cur.handle);
        return Some(cur);
    }
    let last = with_term(term_id, |term| term.last_win);
    if let Some(wp) = handle_get_window(last).filter(|wp| window_shows(wp, term_id)) {
        return Some(wp);
    }
    let tab = curtab();
    std::iter::once(tab.clone())
        .chain(for_all_tabpages_ptr().filter(|tp| *tp != tab))
        .find_map(|tp| for_all_windows_in_tab_ptr(&tp).find(|wp| window_shows(wp, term_id)))
}

/// Whether `color` is dark: its brightness, 0.299 R + 0.587 G + 0.114 B with each component from
/// 0 to 1, is below one half, as Neovim's detection of the background of its own terminal decides.
fn is_dark(color: RgbValue) -> bool {
    let [r, g, b] = [(color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff];
    299 * r + 587 * g + 114 * b < 500 * 255
}

/// The bytes of `color`, in `0xRRGGBB` form.
fn rgb_bytes(color: RgbValue) -> [u8; 3] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8]
}

/// The default cursor color of the terminals: the background of the group of the 'guicursor' `t:`
/// entry, unless it is reversed, fully blended or has none (#770), in the namespace that
/// `nvim_set_hl_ns()` selects, as the UIs draw it (#1008). Reading the group can call the
/// namespace's `on_hl_def` Lua callback.
fn terminal_cursor_color() -> Option<[u8; 3]> {
    let id = shape_table_entry(SHAPE_IDX_TERM).id;
    (!opt_vars().p_guicursor.is_empty() && id != 0)
        .then(|| syn_attr2entry(cursor_hl_attr(id)))
        .filter(|attrs| {
            attrs.hl_blend != 100
                && (attrs.rgb_ae_attr & HL_INVERSE) == 0
                && attrs.rgb_bg_color >= 0
        })
        .map(|attrs| rgb_bytes(attrs.rgb_bg_color))
}

/// The default colors that OSC 10, 11 and 12 report for a terminal whose window has the colors
/// `win`, as the screen last drew it, or `None` without a window, with the cursor color `cursor`
/// (`terminal_cursor_color()`), and whether the background is dark, which `CSI ? 996 n` reports
/// (#806).
///
/// With 'termguicolors', the foreground and background are the window's: `Normal`, or `NormalFloat`
/// in a float, with its 'winhighlight' and highlight namespace, and `Normal`'s where it sets none,
/// swapped in reverse video. Neovim's `terminal_update_colors` gives every terminal `Normal`'s.
/// Without 'termguicolors', or a color, they are white on black, or black on white when
/// 'background' is "light". The background is dark as 'background' says when it is `Normal`'s, or
/// without 'termguicolors', otherwise when the color is dark (`is_dark()`).
fn terminal_colors(win: Option<WinNormalColors>, cursor: Option<[u8; 3]>) -> (DefaultColors, bool) {
    let dark = opt_vars().p_bg.first_byte() == b'd';
    let tgc = opt_vars().p_tgc.get();
    let normal_fg = crate::drawscreen::screen_state().normal_fg.get();
    let normal_bg = crate::drawscreen::screen_state().normal_bg.get();
    let global_fg = match (tgc && normal_fg >= 0, dark) {
        (true, _) => normal_fg,
        (false, true) => 0xffffff,
        (false, false) => 0x000000,
    };
    let global_bg = match (tgc && normal_bg >= 0, dark) {
        (true, _) => normal_bg,
        (false, true) => 0x000000,
        (false, false) => 0xffffff,
    };
    let win = win.filter(|_| tgc).unwrap_or(WinNormalColors::NONE);
    let mut fg = if win.fg >= 0 { win.fg } else { global_fg };
    let mut bg = if win.bg >= 0 { win.bg } else { global_bg };
    if win.reverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    let dark = if win.bg < 0 && !win.reverse {
        dark
    } else {
        is_dark(bg)
    };
    ((rgb_bytes(fg), rgb_bytes(bg), cursor), dark)
}

/// Calls `f` with each terminal that has a buffer, which can open and close terminals.
fn for_each_buffer_terminal(f: impl FnMut(TermId)) {
    for_each_buffer_terminal_where(|_| true, f);
}

/// Calls `f` with each terminal that has a buffer and for which `pred` is true, which can open and
/// close terminals.
fn for_each_buffer_terminal_where(pred: impl Fn(&Terminal) -> bool, mut f: impl FnMut(TermId)) {
    let mut idx = 0;
    while let Some(next) = TERMINALS.with(|terms| {
        let terms = terms.borrow();
        let pos = terms.get(idx..)?.iter().position(|term| {
            term.as_ref()
                .is_some_and(|term| term.buf_handle != 0 && pred(term))
        })?;
        Some(idx + pos)
    }) {
        f(TermId((next + 1) as u32));
        idx = next + 1;
    }
}

/// Gives terminal `term_id` the default colors for the colors `win` of its window and the cursor
/// color `cursor`, if they changed, and queues `terminal_theme_event()` if its background changed
/// between dark and light (#806).
fn apply_terminal_colors(term_id: TermId, win: Option<WinNormalColors>, cursor: Option<[u8; 3]>) {
    let (colors, dark) = terminal_colors(win, cursor);
    let before = with_term_mut(term_id, |term| {
        term.win_colors = win;
        term.colors.replace((colors, dark))
    });
    if before.map(|(colors, _)| colors) != Some(colors) {
        let (fg, bg, cursor) = colors;
        with_vterm_mut(term_id, |vt| {
            vterm_state_set_default_dynamic_colors(vterm_obtain_state(vt), fg, bg, cursor);
        });
    }
    if before.is_some_and(|(_, was_dark)| was_dark != dark) {
        with_term_mut(term_id, |term| term.theme_changed = true);
        if !THEME_EVENT_PENDING.replace(true) {
            multiqueue_put_event(main_loop_events(), Event::TermTheme);
        }
    }
}

/// Gives every terminal the default colors that OSC 10, 11 and 12 report, if they changed, when a
/// terminal opens or 'background', 'guicursor', 'termguicolors', `Normal` or the group of the
/// 'guicursor' `t:` entry changes, as in Neovim (#770), and when a group or link that the `t:`
/// entry's group leads to changes, or the highlight namespace, which Neovim doesn't (#804, #1008).
/// Each terminal keeps the colors of its window from the last redraw (#806).
pub fn terminal_update_colors_all() {
    let cursor = terminal_cursor_color();
    for_each_buffer_terminal(|term_id| {
        let win = with_term(term_id, |term| term.win_colors);
        apply_terminal_colors(term_id, win, cursor);
    });
}

/// Called when the screen shows the current state of the windows: after a redraw, and after
/// redrawing the status lines, which show a change of the current window without a redraw. Gives
/// each terminal the colors of its window, if they changed (#806). Neovim reports the global
/// `Normal`'s for every terminal. Runs no Lua: the cursor color doesn't depend on the window, and
/// `terminal_update_colors_all()` follows its changes.
///
/// Only a terminal that a window showed at the last check, which has window colors, or that a
/// window shows now can have new colors. The first are checked one by one; for the second, the
/// windows are walked once, and only while a terminal has no window colors, so a terminal in no
/// window adds no search of the windows.
pub fn terminal_check_colors() {
    // Only a terminal without window colors can be shown now and not at the last check.
    let (unshown, shown) = TERMINALS.with(|terms| {
        terms
            .borrow()
            .iter()
            .flatten()
            .filter(|term| term.buf_handle != 0)
            .fold((false, false), |(unshown, shown), term| {
                (
                    unshown || term.win_colors.is_none(),
                    shown || term.win_colors.is_some(),
                )
            })
    });
    if shown {
        for_each_buffer_terminal_where(|term| term.win_colors.is_some(), check_terminal_colors);
    }
    if !unshown {
        return;
    }
    // The terminals that a window shows now and didn't at the last check. Checking one gives it
    // window colors, so another window that shows it doesn't check it again. A check runs no code
    // that can change the windows.
    for tp in for_all_tabpages_ptr() {
        for wp in for_all_windows_in_tab_ptr(&tp) {
            let buf = wp.buf();
            let term_id = if buf.is_null() {
                TermId::NULL
            } else {
                buf.terminal.get()
            };
            if !term_id.is_null()
                && window_shows(&wp, term_id)
                && with_term_opt(term_id, |term| {
                    term.buf_handle != 0 && term.win_colors.is_none()
                }) == Some(true)
            {
                check_terminal_colors(term_id);
            }
        }
    }
}

/// Gives terminal `term_id` the colors of its window, if they changed (#806).
fn check_terminal_colors(term_id: TermId) {
    let win = colors_window(term_id).map(|wp| wp.w_hl_normal_colors.get());
    // `terminal_alloc()` gave the terminal its colors.
    let (before, cursor) = with_term(term_id, |term| {
        let cursor = term.colors.and_then(|((_, _, cursor), _)| cursor);
        (term.win_colors, cursor)
    });
    if before != win {
        apply_terminal_colors(term_id, win, cursor);
    }
}

/// Tells the program of each terminal whose background changed between dark and light that it
/// did, if it set mode 2031: from an event, since the change can come from a redraw, and the
/// report can call an `nvim_open_term()` callback (#806). Neovim tells every terminal when
/// 'background' changes.
pub fn terminal_theme_event() {
    THEME_EVENT_PENDING.set(false);
    for_each_buffer_terminal(|term_id| {
        // The report to an earlier terminal can close this one, and a new one can take its ID.
        let dark = TERMINALS.with(|terms| {
            let mut terms = terms.borrow_mut();
            let term = terms.get_mut((term_id.0 - 1) as usize)?.as_mut()?;
            if !std::mem::take(&mut term.theme_changed) || term.closed {
                return None;
            }
            term.colors.map(|(_, dark)| dark)
        });
        if let Some(dark) = dark {
            terminal_notify_theme(term_id, dark);
        }
    });
}

/// Draws again the terminals whose program set a foreground or background color, when
/// 'termguicolors' changes: it decides whether those colors draw the cells in the default colors
/// (#809).
pub fn terminal_redraw_program_colors() {
    for buf in for_all_buffers_ptr() {
        let Some(term_id) = buf.terminal.get().opt() else {
            continue;
        };
        let drawn = with_vterm_mut(term_id, |vt| vterm_obtain_state(vt).dynamic_colors.drawn());
        if drawn != [None, None] {
            redraw_buf_range_later(&buf, 1, buf.b_ml.ml_line_count.get());
        }
    }
}

fn refresh_cursor(term_id: TermId, cursor_visible: &mut bool) {
    if !is_focused(term_id) {
        return;
    }
    let (vis, pending_cursor, blink, shape) = with_term_mut(term_id, |term| {
        let p = term.pending.cursor;
        term.pending.cursor = false;
        (term.cursor.visible, p, term.cursor.blink, term.cursor.shape)
    });
    if vis != *cursor_visible {
        *cursor_visible = vis;
        if *cursor_visible {
            ui_busy_stop();
        } else {
            ui_busy_start();
        }
    }

    if !pending_cursor {
        return;
    }

    shape_table_with_mut(|tbl| {
        if blink {
            tbl[SHAPE_IDX_TERM].blinkon = 500;
            tbl[SHAPE_IDX_TERM].blinkoff = 500;
        } else {
            tbl[SHAPE_IDX_TERM].blinkon = 0;
            tbl[SHAPE_IDX_TERM].blinkoff = 0;
        }

        match shape {
            VTERM_PROP_CURSORSHAPE_BLOCK => {
                tbl[SHAPE_IDX_TERM].shape = CursorShape::ShapeBlock;
            }
            VTERM_PROP_CURSORSHAPE_UNDERLINE => {
                tbl[SHAPE_IDX_TERM].shape = CursorShape::ShapeHor;
                tbl[SHAPE_IDX_TERM].percentage = 20;
            }
            VTERM_PROP_CURSORSHAPE_BAR_LEFT => {
                tbl[SHAPE_IDX_TERM].shape = CursorShape::ShapeVer;
                tbl[SHAPE_IDX_TERM].percentage = 25;
            }
            _ => {}
        }
    });

    ui_mode_info_set();
}

pub(crate) fn refresh_timer_cb() {
    REFRESH_PENDING.set(false);
    if exc_state().exiting.get() {
        return;
    }

    block_autocmds();
    let to_refresh = INVALIDATED_TERMINALS.with(|cell| std::mem::take(&mut *cell.borrow_mut()));

    for term_id in to_refresh {
        if with_term(term_id, |t| {
            !t.synchronized_output || t.pending.size.is_some()
        }) {
            refresh_terminal(term_id);
        }
    }

    unblock_autocmds();
}

#[inline]
fn now_ms() -> u64 {
    os_hrtime() / 1_000_000
}

/// Gives the synchronized update of `term`, which the program started in the output just written,
/// its full time limit, as each start does in Ghostty (#1034).
fn start_sync_limit(term: &mut Terminal) {
    let Some(limit) = SYNC_LIMIT.get() else {
        return;
    };
    term.sync_deadline = now_ms() + limit;
    // A started timer is due no later than this deadline, the latest of all, and starts again for
    // the next deadline when it fires.
    if !SYNC_LIMIT_PENDING.replace(true) {
        SYNC_LIMIT_TIMER.with(|timer| time_watcher_start(timer, limit, 0));
    }
}

/// Ends each synchronized update that has reached its time limit as if the program had ended it,
/// then starts the timer again for the next deadline (#1034).
pub(crate) fn sync_limit_timer_cb() {
    SYNC_LIMIT_PENDING.set(false);
    if exc_state().exiting.get() {
        return;
    }
    let now = now_ms();
    let mut due = Vec::new();
    let mut next: Option<u64> = None;
    TERMINALS.with(|cell| {
        for (idx, term) in cell.borrow().iter().enumerate() {
            let Some(term) = term.as_ref().filter(|t| t.synchronized_output) else {
                continue;
            };
            if term.sync_deadline <= now {
                due.push((TermId((idx + 1) as u32), term.opts.chan_id));
            } else {
                next = Some(next.map_or(term.sync_deadline, |d| d.min(term.sync_deadline)));
            }
        }
    });
    for (term_id, chan_id) in due {
        // Ending an update runs no editor code.
        with_vterm_mut(term_id, |vt| {
            let mut val = VTermValue::Boolean(0);
            vterm_state_set_termprop(vterm_obtain_state(vt), VTERM_PROP_SYNCOUTPUT, &mut val);
        });
        queue_sync_flush(term_id, chan_id);
    }
    if let Some(deadline) = next {
        SYNC_LIMIT_PENDING.set(true);
        SYNC_LIMIT_TIMER.with(|timer| time_watcher_start(timer, deadline - now, 0));
    }
}

/// Resizes the emulator to the size that the windows gave the terminal since the last refresh,
/// adding the views of the windows that show it to `anchors` beforehand. Returns whether the
/// emulator reported a new size.
fn refresh_size(term_id: TermId) -> bool {
    if with_term(term_id, |t| t.closed) {
        return false;
    }

    // Give the emulator the size that the windows gave the terminal since the last refresh. Its
    // resize callback, `term_resize()`, then sets `pending.resize` (#758).
    if let Some((rows, cols)) = with_term_mut(term_id, |t| t.pending.size.take()) {
        let (mut currows, mut curcols) = (0, 0);
        with_vterm(term_id, |vt| {
            vterm_get_requested_size(vt, &mut currows, &mut curcols);
        });
        // `terminal_check_size()` keeps a size pending only while it differs from the terminal's
        // (#852). A buffer line is a line that the program printed, so a resize changes no line
        // number and the windows keep their views as for any buffer. Neovim moves each window to
        // the lines that show the text of its top line and cursor, which its re-wrap renumbers
        // (`anchor_window_views()`, #759, #971).
        if (currows, curcols) != (i32::from(rows), i32::from(cols)) {
            let lines_before = with_term_mut(term_id, |t| {
                debug_assert!(!t.resizing);
                t.resizing = true;
                t.sb_lines
            });
            let (mut new_rows, mut new_cols) = (0, 0);
            with_vterm_mut(term_id, |vt| {
                vterm_set_size(vt, i32::from(rows), i32::from(cols));
                vterm_screen_flush_damage(vt.screen_mut());
                vterm_get_size(vt, &mut new_rows, &mut new_cols);
            });
            // History dropped no line during the resize, so its lines changed by those that the
            // resize moved into it, less those that it moved back onto the screen. A screen as
            // large as it has been shows every line that a larger screen did (#977).
            let size = (
                u16::try_from(new_rows).unwrap_or(0),
                u16::try_from(new_cols).unwrap_or(0),
            );
            with_term_mut(term_id, |t| {
                t.resizing = false;
                let (tallest, widest) = t.largest;
                t.largest = (tallest.max(size.0), widest.max(size.1));
                if size.0 >= tallest && size.1 >= widest {
                    t.sb_extra = 0;
                } else {
                    t.sb_extra = (t.sb_extra + t.sb_lines)
                        .saturating_sub(lines_before)
                        .min(usize::from(t.largest.0));
                }
            });
        }
    }

    if with_term(term_id, |t| !t.pending.resize || t.closed) {
        return false;
    }

    let mut width: i32 = 0;
    let mut height: i32 = 0;
    with_vterm(term_id, |vt| vterm_get_size(vt, &mut height, &mut width));
    let chan = with_term_mut(term_id, |term| {
        term.pending.resize = false;
        term.invalid_start = 0;
        term.invalid_end = height;
        term.channel_mut()
    });
    channel_term_resize(width as u16, height as u16, &chan);
    // In-band resize reports (mode 2048) must not reach the program before the pty has the new
    // size. Neovim reports from the emulator's resize, before it resizes the pty (#646).
    if !with_term(term_id, |t| t.closed) {
        with_vterm_mut(term_id, |vt| {
            vterm_state_report_size(vterm_obtain_state(vt))
        });
    }
    true
}

/// Applies a changed 'scrollback' limit. A raised limit applies to the next
/// line pushed to the scrollback; a lowered one deletes the excess lines now.
pub fn on_scrollback_option_changed(term_id: TermId, limit: usize, decreased: bool) {
    // Scrollback may not be allocated yet, e.g. if 'scrollback' is set in a TermOpen autocmd.
    let allocated = with_term_mut(term_id, |term| {
        if term.sb_allocated && !decreased {
            term.sb_size = limit;
        }
        term.sb_allocated
    });
    if allocated && decreased {
        refresh_terminal(term_id);
    }
}

/// Applies 'scrollback' to history, which keeps that many printed lines, and the lines that resizes
/// moved into it from the screen (`sb_extra`): drops the oldest lines past them, after 'scrollback'
/// was lowered or a resize lowered `sb_extra`. It doesn't change the buffer, whose lines go when
/// the refresh finds their rows gone (#971, #977).
fn trim_scrollback(term_id: TermId, buf: &FileBuf) {
    // Until history holds a row, 'scrollback' may still be unset for TermOpen to give it the
    // default.
    if !with_term(term_id, |t| t.sb_allocated) {
        return;
    }
    if buf.b_p_scbk.get() < 1 {
        buf.b_p_scbk.set(SB_MAX);
    }
    let size = buf.b_p_scbk.get() as usize;
    with_term_mut(term_id, |term| {
        term.sb_size = size;
        let limit = size.saturating_add(term.sb_extra);
        if term.sb_lines > limit {
            term.sb_line = None;
        }
        while term.sb_lines > limit
            && drop_oldest_line(&mut term.sb_buffer, &mut term.sb_lines).is_some()
        {}
    });
}

/// Shows the whole top line of each window of `buf` whose top line is among the first `deleted`
/// lines, which the terminal is deleting, as Neovim does for a change above the top line. The
/// terminal keeps the start of the other top lines scrolled off (`changed_terminal_lines()`), which
/// move with their text (`K_MARK_ADJUST_TERM`) (#943, #953).
fn reset_dropped_skipcols(buf: &FileBuf, deleted: Linenr) {
    if deleted <= 0 {
        return;
    }
    for tp in for_all_tabpages_ptr() {
        for wp in for_all_windows_in_tab_ptr(&tp) {
            if wp.w_buffer.get() == buf && wp.w_topline.get() <= deleted {
                wp.w_skipcol.set(0);
            }
        }
    }
}

/// Writes the terminal's lines into its buffer, one for each line that its program printed: deletes
/// the lines whose rows history dropped, then turns the lines that the terminal last wrote into the
/// lines that its rows make now, moving their marks with their text, and reports the change once.
/// Neovim writes a buffer line for each row (`refresh_scrollback()`, `refresh_screen()`) (#971).
fn refresh_lines(term_id: TermId, buf: &FileBuf) {
    let chan = with_term(term_id, |t| t.channel_mut());
    channel_term_read_pause(true, &chan);

    trim_scrollback(term_id, buf);

    // Lines that the user deleted with 'modifiable' take the terminal's oldest lines with them: the
    // buffer ends with the terminal's newest lines.
    let lines = buffer_lines(buf);
    with_term_mut(term_id, |term| {
        while term.published.len() > lines as usize {
            term.published.pop_front();
        }
    });

    // After a full reset, the lines stay for the refresh to rewrite, but they no longer show what
    // their marks were set on, so every mark goes, as with `:%d`. Neovim deletes every line but
    // one and moves that line's marks to line 1 (#556).
    if with_term(term_id, |t| t.full_reset) {
        let line_count = buf.b_ml.ml_line_count.get();
        reset_dropped_skipcols(buf, line_count);
        mark_adjust_buf(
            buf,
            1,
            line_count,
            MAXLNUM,
            -line_count,
            true,
            K_MARK_ADJUST_TERM,
            K_EXTMARK_UNDO,
        );
    }

    drop_lines(term_id, buf);

    let lines = buffer_lines(buf);
    let region = with_term(term_id, |term| {
        with_vterm(term_id, |vt| {
            find_region(term, TermRows::new(&term.sb_buffer, vt), lines)
        })
    });
    if let Some(region) = region {
        write_region(term_id, buf, region);
    } else {
        publish_lines(term_id, 0, 0, &[]);
    }

    channel_term_read_pause(false, &chan);
}

/// Deletes the lines whose rows history dropped since the terminal last wrote them, the oldest
/// first, with their marks, and reports them once, as Neovim does (`delete_scrollback_lines()`), so
/// that buffer-update callbacks find the marks on their text (#1040).
fn drop_lines(term_id: TermId, buf: &FileBuf) {
    let lines = buffer_lines(buf);
    let (dropped, off) = with_term(term_id, |term| {
        let base = first_shown_row(term);
        let published = &term.published;
        let dropped = (0..published.len())
            .take_while(|&k| published.rows(k).end <= base)
            .count();
        (dropped, lines - published.len() as Linenr)
    });
    if dropped == 0 {
        return;
    }
    let count = dropped as Linenr;
    reset_dropped_skipcols(buf, off + count);
    mark_adjust_buf(
        buf,
        off + 1,
        off + count,
        MAXLNUM,
        -count,
        true,
        K_MARK_ADJUST_TERM,
        K_EXTMARK_UNDO,
    );
    ml_delete_lines_buf(buf, off + 1, count);
    // Reporting the deleted lines can run buffer-update callbacks, and through them any editor
    // code, which can read this terminal: the lines go from the published lines first. Output that
    // they send to the terminal waits for the refresh to end (`writing_buffer()`) (#950).
    with_term_mut(term_id, |term| {
        for _ in 0..dropped {
            term.published.pop_front();
        }
    });
    changed_terminal_lines(buf, off + 1, 0, off + 1 + count, -count);
}

/// The lines that a refresh writes: the published lines `from..to`, the first of which is buffer
/// line `lnum`, become `new`. Without a resize since the last refresh, `old` has the rows of each
/// of those lines and where each row's text starts, as the terminal wrote them; after one, the
/// lines are matched by their text, and with the alternate screen on either side, `split` has how
/// many of the old lines and of the new ones are history, the rest being matched by position.
struct Region {
    from: usize,
    to: usize,
    lnum: Linenr,
    new: Vec<NewLine>,
    old: Vec<(std::ops::Range<u64>, Vec<u32>)>,
    reflow: bool,
    split: Option<(usize, usize)>,
}

/// The rows that the refresh numbers before the first that the buffer shows: the oldest row of
/// history, unless the user deleted the lines up to a later row with 'modifiable', and at most the
/// screen's first row.
fn first_shown_row(term: &Terminal) -> u64 {
    term.published
        .first()
        .max(oldest_row(term))
        .min(term.sb_rows)
}

/// The number of the oldest row of history.
#[inline]
fn oldest_row(term: &Terminal) -> u64 {
    term.sb_rows - term.sb_buffer.len() as u64
}

/// Whether row `number` starts a line: the first row that the buffer shows does, as does each row
/// of the alternate screen, whose program draws rows, not lines; any other row starts a line unless
/// it continues the row before it. The screen's first row continues history's newest row as the
/// emulator's flag says, even when history ended the line there at `HISTORY_LINE_CELLS`: a resize
/// that takes that row back joins them, as the buffer does (#971).
fn starts_line(term: &Terminal, rows: TermRows<'_>, number: u64, base: u64) -> bool {
    if number <= base {
        return true;
    }
    let row = signed_row(term, number);
    (row >= 0 && term.in_altscreen) || !rows.continues(row)
}

/// Finds the lines that the refresh writes, or `None` if no line changed. Without a resize since
/// the last refresh, a row keeps its number, so the rows that changed are those that left the
/// screen, those that the program wrote, those whose line starts or ends elsewhere, and the first
/// rows of a line that history dropped, and the lines that change are those from a row where the
/// old and the new lines both start to one where they both end. After a resize, the rows from the
/// first that the resize took back, cleared or re-wrapped are numbered anew, so every line from
/// there on is written.
fn find_region(term: &Terminal, rows: TermRows<'_>, lines: Linenr) -> Option<Region> {
    let published = &term.published;
    let base = first_shown_row(term);
    let screen = term.sb_rows;
    let end = screen + rows.height.max(0) as u64;
    let alt = term.in_altscreen;
    let reflow = term.reflowed;
    let force_all = term.full_reset || published.alt != alt;
    let starts = |number: u64| starts_line(term, rows, number, base);
    let partly_dropped = !published.is_empty() && published.first() < base;

    let mut changed: Vec<std::ops::Range<u64>> = Vec::new();
    let mut to_eof = force_all || reflow;
    if reflow {
        let mut lo = published.screen.min(screen);
        if let Some(touched) = term.sb_touched {
            lo = lo.min(touched);
        }
        if partly_dropped {
            lo = lo.min(base);
        }
        changed.push(lo..end.max(lo + 1));
    } else {
        let mut add = |range: std::ops::Range<u64>| {
            if range.start < range.end {
                changed.push(range);
            }
        };
        // The rows that left the screen for history, which may end a line that the screen's rows
        // continued, as history does at `HISTORY_LINE_CELLS`.
        add(published.screen.min(screen)..published.screen.max(screen));
        if let Some(touched) = term.sb_touched {
            add(touched..end);
            to_eof = true;
        }
        let damaged = term.invalid_start.max(0)..term.invalid_end.min(rows.height);
        if damaged.start < damaged.end {
            add(screen + damaged.start as u64..screen + damaged.end as u64);
        }
        if partly_dropped {
            add(base..base + 1);
        }
        if force_all {
            add(published.screen.min(screen)..end);
        }
        to_eof |= published.end() != end || screen != published.screen;
        // A row of the screen can start or stop continuing the row above it without a change of
        // its cells (OSC 133 A, resize clears), which the screen reports as damage, but check.
        let rows_from = screen.max(published.first());
        let mut old_starts = published.starts_from(rows_from).peekable();
        for number in rows_from..end.min(published.end()) {
            let starts_old = old_starts.next_if_eq(&number).is_some();
            if starts(number) != starts_old {
                add(number..number + 1);
            }
        }
    }
    let lo = match changed.iter().map(|range| range.start).min() {
        Some(lo) => lo,
        None if to_eof => published.end().min(end),
        None => return None,
    };
    let hi = changed.iter().map(|range| range.end).max().unwrap_or(lo);

    // From a row where both the old lines and the new ones start a line.
    let old_start = |number: u64| match published.line_of(number) {
        Some(line) if number > published.first() => published.rows(line).start,
        _ => number,
    };
    let new_start = |number: u64| {
        let mut start = number;
        while start > base && !starts(start) {
            start -= 1;
        }
        start
    };
    let mut first = lo.max(base);
    loop {
        let start = old_start(first).min(new_start(first)).max(base);
        if start == first {
            break;
        }
        first = start;
    }
    // To a row where both end a line, or to the end of both.
    let last = if to_eof {
        end
    } else {
        let mut last = hi.max(first);
        while !((last <= published.first()
            || last >= published.end()
            || published.starts_line(last))
            && (last >= end || starts(last)))
        {
            last += 1;
        }
        last
    };
    let from = match published.line_of(first) {
        Some(line) => line,
        None if first < published.first() => 0,
        None => published.len(),
    };
    let to = if to_eof || last >= published.end() {
        published.len()
    } else {
        published.line_of(last).unwrap_or(published.len())
    };

    let mut new = Vec::new();
    let mut start = first;
    while start < last {
        let mut stop = start + 1;
        while stop < last && !starts(stop) {
            stop += 1;
        }
        let numbers = start..stop;
        // After a resize, `write_region()` writes the lines whose text the buffer doesn't have.
        let force = force_all
            || (!reflow
                && (!published.has_line(&numbers)
                    || changed
                        .iter()
                        .any(|range| range.start < numbers.end && numbers.start < range.end)));
        new.push(new_line(term, rows, numbers, force));
        start = stop;
    }
    let old = if reflow {
        Vec::new()
    } else {
        (from..to)
            .map(|line| (published.rows(line), published.line_pieces(line)))
            .collect()
    };
    let split = (reflow && (published.alt || alt)).then(|| {
        let old_history = (from..to)
            .take_while(|&line| published.rows(line).start < published.screen)
            .count();
        let new_history = new
            .iter()
            .take_while(|line| line.rows.start < screen)
            .count();
        (old_history, new_history)
    });
    Some(Region {
        from,
        to,
        lnum: published_lnum(term, lines, from),
        new,
        old,
        reflow,
        split,
    })
}

/// The line of rows `numbers`, with its text and where each row's text starts in it.
fn new_line(
    term: &Terminal,
    rows: TermRows<'_>,
    numbers: std::ops::Range<u64>,
    force: bool,
) -> NewLine {
    let line = LineRows {
        first: signed_row(term, numbers.start),
        last: signed_row(term, numbers.end - 1),
    };
    let mut text = Vec::new();
    let mut pieces = Vec::with_capacity((numbers.end - numbers.start) as usize);
    line_text_pieces(rows, line, &mut text, Some(&mut pieces));
    NewLine {
        rows: numbers,
        pieces,
        text,
        force,
    }
}

/// Plans and makes the edits that turn the lines of `region` into its new lines, writes the text of
/// the lines that changed, publishes the new lines, then reports the lines that changed.
fn write_region(term_id: TermId, buf: &FileBuf, region: Region) {
    let Region {
        from,
        to,
        lnum,
        new,
        old,
        reflow,
        split,
    } = region;
    let old_len = (to - from) as Linenr;
    let mut ops = Vec::new();
    if reflow {
        let old_texts: Vec<Vec<u8>> = (0..old_len)
            .map(|k| crate::memline::with_ml_buf_line(buf, lnum + k, <[u8]>::to_vec))
            .collect();
        let old_texts: Vec<&[u8]> = old_texts.iter().map(Vec::as_slice).collect();
        let new_texts: Vec<&[u8]> = new.iter().map(|line| line.text.as_slice()).collect();
        match split {
            Some((old_history, new_history)) => {
                lines::plan_text(
                    &old_texts[..old_history],
                    &new_texts[..new_history],
                    lnum,
                    &mut ops,
                );
                // The rows of the alternate screen are matched by position.
                let at = lnum + new_history as Linenr;
                let old_rows = (old_texts.len() - old_history) as Linenr;
                let new_rows = (new_texts.len() - new_history) as Linenr;
                let paired = old_rows.min(new_rows);
                if old_rows > new_rows {
                    ops.push(LineOp::Delete {
                        lnum: at + paired,
                        count: old_rows - new_rows,
                    });
                } else if new_rows > old_rows {
                    ops.push(LineOp::Insert {
                        after: at + paired - 1,
                        count: new_rows - old_rows,
                    });
                }
            }
            None => lines::plan_text(&old_texts, &new_texts, lnum, &mut ops),
        }
    } else {
        let old: Vec<OldLine> = old
            .into_iter()
            .enumerate()
            .map(|(k, (rows, pieces))| OldLine {
                rows,
                pieces,
                len: ml_get_buf_len(buf, lnum + k as Linenr) as u32,
            })
            .collect();
        lines::plan_rows(&old, &new, lnum, &mut ops);
    }

    // An empty buffer has one empty line, which the first line written replaces. It is reported
    // as replaced, as Neovim's `refresh_screen()` reports it, so that a client that follows the
    // buffer's changes has its lines.
    let placeholder =
        Linenr::from(old_len == 0 && lnum == 1 && (buf.b_ml.ml_flags.get() & ML_EMPTY) != 0);
    let mut written = vec![false; new.len()];
    let (lead, trail) = apply_line_ops(buf, &ops, lnum, old_len, &new, &mut written);
    for (k, line) in new.iter().enumerate() {
        if written[k] {
            continue;
        }
        let at = lnum + k as Linenr;
        // After a resize, a line whose text the program didn't change is written only if the
        // buffer doesn't have its text, as when it moved.
        if line.force
            || (reflow && !crate::memline::with_ml_buf_line(buf, at, |text| text == line.text))
        {
            ml_replace_buf(buf, at, &line.text, true, false);
            written[k] = true;
        }
    }
    let new_len = new.len() as Linenr;
    let lead = lead.min(
        written
            .iter()
            .position(|&w| w)
            .map_or(Linenr::MAX, |k| k as Linenr),
    );
    let trail = trail.min(
        written
            .iter()
            .rposition(|&w| w)
            .map_or(Linenr::MAX, |k| new_len - 1 - k as Linenr),
    );

    publish_lines(term_id, from, to, &new);
    if lead != Linenr::MAX {
        let lead = lead.max(0);
        let lnume = (lnum + old_len + placeholder - trail.max(0)).max(lnum + lead);
        changed_terminal_lines(buf, lnum + lead, 0, lnume, new_len - old_len - placeholder);
    }
}

/// Makes the edits `ops` of the lines from `lnum`, `old_len` of them, which become `new`: moves the
/// marks and the extmarks with the text, as `:join!` and a line break do, the cursor and the top
/// line of every window too (`K_MARK_ADJUST_TERM`), without reporting them, and adds and deletes
/// lines; an added line gets its text, which `written` records. Returns how many of the first lines
/// and of the last lines no edit changed.
fn apply_line_ops(
    buf: &FileBuf,
    ops: &[LineOp],
    lnum: Linenr,
    old_len: Linenr,
    new: &[NewLine],
    written: &mut [bool],
) -> (Linenr, Linenr) {
    const TERM: MarkAdjustMode = K_MARK_ADJUST_TERM;
    let mut len = old_len;
    let (mut lead, mut trail) = (Linenr::MAX, Linenr::MAX);
    let edited = |first: Linenr, after: Linenr, lead: &mut Linenr, trail: &mut Linenr| {
        *lead = (*lead).min(first - lnum);
        *trail = (*trail).min(after);
    };
    for &op in ops {
        match op {
            LineOp::Join { lnum: at, col } => {
                edited(at, len - (at + 1 - lnum) - 1, &mut lead, &mut trail);
                mark_col_adjust_buf(buf, at + 1, 0, -1, col, 0, TERM);
                mark_adjust_buf(buf, at + 1, at + 1, MAXLNUM, -1, true, TERM, K_EXTMARK_NOOP);
                extmark_splice_quiet(buf, at - 1, col, 1, 0, 0, 0);
                ml_delete_buf(buf, at + 1, false);
                len -= 1;
            }
            LineOp::Split { lnum: at, col } => {
                edited(at, len - (at - lnum) - 1, &mut lead, &mut trail);
                mark_adjust_buf(buf, at + 1, MAXLNUM, 1, 0, true, TERM, K_EXTMARK_NOOP);
                mark_col_adjust_buf(buf, at, col, 1, -col, 0, TERM);
                extmark_splice_quiet(buf, at - 1, col, 0, 0, 1, 0);
                ml_append_buf(buf, at, b"", 0, false);
                len += 1;
            }
            LineOp::Resize {
                lnum: at,
                col,
                old_len,
                new_len,
            } => {
                edited(at, len - (at - lnum) - 1, &mut lead, &mut trail);
                let delta = new_len - old_len;
                let col = col + old_len;
                mark_col_adjust_buf(buf, at, col, 0, delta, 0, TERM);
                if delta > 0 {
                    extmark_splice_quiet(buf, at - 1, col, 0, 0, 0, delta);
                } else if delta < 0 {
                    extmark_splice_quiet(buf, at - 1, col + delta, 0, -delta, 0, 0);
                }
            }
            LineOp::Insert { after, count } => {
                edited(after + 1, len - (after - lnum + 1), &mut lead, &mut trail);
                let empty = (buf.b_ml.ml_flags.get() & ML_EMPTY) != 0;
                if !empty && after < buf.b_ml.ml_line_count.get() {
                    mark_adjust_buf(
                        buf,
                        after + 1,
                        MAXLNUM,
                        count,
                        0,
                        true,
                        TERM,
                        K_EXTMARK_NOOP,
                    );
                    extmark_splice_quiet(buf, after, 0, 0, 0, count, 0);
                }
                for k in 0..count {
                    let at = after + 1 + k;
                    let index = (at - lnum) as usize;
                    let text = &new[index].text;
                    if empty && at == 1 {
                        ml_replace_buf(buf, 1, text, true, false);
                    } else {
                        ml_append_buf(buf, at - 1, text, 0, false);
                    }
                    written[index] = true;
                }
                len += count;
            }
            LineOp::Delete { lnum: at, count } => {
                edited(at, len - (at - lnum + count), &mut lead, &mut trail);
                mark_adjust_buf(
                    buf,
                    at,
                    at + count - 1,
                    MAXLNUM,
                    -count,
                    true,
                    TERM,
                    K_EXTMARK_NOOP,
                );
                extmark_splice_quiet(buf, at - 1, 0, count, 0, 0, 0);
                ml_delete_lines_buf(buf, at, count);
                len -= count;
            }
        }
    }
    (lead, trail)
}

/// Records that the published lines `from..to` are now `new`, and that the terminal's buffer shows
/// its rows as they are now.
fn publish_lines(term_id: TermId, from: usize, to: usize, new: &[NewLine]) {
    with_term_mut(term_id, |term| {
        term.published.replace(from, to, new);
        term.published.screen = term.sb_rows;
        term.published.alt = term.in_altscreen;
        term.sb_touched = None;
        term.reflowed = false;
        term.full_reset = false;
        term.invalid_start = i32::MAX;
        term.invalid_end = -1;
    });
}

/// The windows of a terminal's buffer that follow its output, their cursors on its last line, and
/// whether the buffer's last cursor position and each remembered position of a window were on it,
/// as they were before the terminal wrote its buffer (#971).
struct Followers {
    wins: Vec<ObjHandle>,
    last_cursor: bool,
    wininfo: Vec<bool>,
}

fn followers(buf: &FileBuf) -> Followers {
    let line_count = buf.b_ml.ml_line_count.get();
    let mut wins = Vec::new();
    for tp in for_all_tabpages_ptr() {
        for wp in for_all_windows_in_tab_ptr(&tp) {
            if wp.w_buffer.get() == buf && wp.w_cursor.get().lnum == line_count {
                wins.push(wp.handle);
            }
        }
    }
    Followers {
        wins,
        last_cursor: buf.b_last_cursor.mark.get().lnum == line_count,
        wininfo: buf.with_wininfo_mut(|wininfo| {
            wininfo
                .iter()
                .map(|wip| wip.wi_mark.mark.lnum == line_count)
                .collect()
        }),
    }
}

/// Moves the windows of `buf` that `followers` has to the end of the output, and the cursor of the
/// window of Terminal mode to the program's cursor. While the terminal wrote its lines, every
/// cursor moved with its text (`K_MARK_ADJUST_TERM`); the other windows' cursors stay there, in
/// the buffer.
fn adjust_topline_cursor(term_id: TermId, buf: &FileBuf, followers: &Followers) {
    let ml_end = buf.b_ml.ml_line_count.get();

    for tp in for_all_tabpages_ptr() {
        for wp in for_all_windows_in_tab_ptr(&tp) {
            if wp.w_buffer.get() == buf {
                if wp == curwin() && is_focused(term_id) {
                    terminal_check_cursor();
                    continue;
                }

                if followers.wins.contains(&wp.handle) {
                    wp.w_cursor.set_lnum(ml_end);
                    scroll_end_to_bot(&wp);
                } else {
                    wp.w_cursor.set_lnum(wp.w_cursor.get().lnum.min(ml_end));
                }
                mb_check_adjust_col(&wp);
            }
        }
    }

    if followers.last_cursor {
        buf.b_last_cursor.mark.set_lnum(ml_end);
    }

    buf.with_wininfo_mut(|wininfo| {
        if wininfo.len() == followers.wininfo.len() {
            for (wip, &following) in wininfo.iter_mut().zip(&followers.wininfo) {
                if following {
                    wip.wi_mark.mark.lnum = ml_end;
                }
            }
        }
    });
}

/// The rows that a buffer line shows, `first..=last`, the oldest first. A row of the screen is
/// numbered from 0 at the top, and the rows of history before it from -1 for the newest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LineRows {
    first: i32,
    last: i32,
}

impl LineRows {
    #[cfg(test)]
    const fn one(row: i32) -> Self {
        Self {
            first: row,
            last: row,
        }
    }

    #[inline]
    fn rows(self) -> std::ops::RangeInclusive<i32> {
        self.first..=self.last
    }
}

/// The lines of `buf` that its terminal counts: none while the buffer is empty.
#[inline]
fn buffer_lines(buf: &FileBuf) -> Linenr {
    if (buf.b_ml.ml_flags.get() & ML_EMPTY) != 0 {
        0
    } else {
        buf.b_ml.ml_line_count.get()
    }
}

/// The row, as `LineRows` numbers rows, of the row numbered `number` as `sb_rows` numbers them
/// (#759): far before history if history dropped it.
#[inline]
fn signed_row(term: &Terminal, number: u64) -> i32 {
    let row = i128::from(number) - i128::from(term.sb_rows);
    row.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

/// The number, as `sb_rows` numbers rows, of `row`, a row of the screen or of history.
#[inline]
fn row_number(term: &Terminal, row: i32) -> u64 {
    term.sb_rows.saturating_add_signed(i64::from(row))
}

/// The buffer line of published line `line` in a buffer with `lines` lines (`buffer_lines()`): the
/// terminal's lines end the buffer, after any that the user added with 'modifiable'.
#[inline]
fn published_lnum(term: &Terminal, lines: Linenr, line: usize) -> Linenr {
    lines - term.published.len() as Linenr + 1 + line as Linenr
}

/// The rows of published line `line`.
fn published_rows(term: &Terminal, line: usize) -> LineRows {
    let numbers = term.published.rows(line);
    LineRows {
        first: signed_row(term, numbers.start),
        last: signed_row(term, numbers.end - 1),
    }
}

/// The rows of line `lnum` of a buffer with `lines` lines as the terminal last wrote them, if the
/// terminal wrote it (#971).
fn line_rows(term: &Terminal, lines: Linenr, lnum: Linenr) -> Option<LineRows> {
    let line = usize::try_from(lnum - published_lnum(term, lines, 0)).ok()?;
    (line < term.published.len()).then(|| published_rows(term, line))
}

/// The line of a buffer with `lines` lines that shows the row numbered `number`, and its rows: the
/// last line for a row after the lines that the terminal last wrote, and the first for one before
/// them (#971).
fn number_line(term: &Terminal, lines: Linenr, number: u64) -> (Linenr, Option<LineRows>) {
    let published = &term.published;
    match published.line_of(number) {
        Some(line) => (
            published_lnum(term, lines, line),
            Some(published_rows(term, line)),
        ),
        None if published.is_empty() || number >= published.end() => (lines.max(1), None),
        None => (published_lnum(term, lines, 0).max(1), None),
    }
}

impl Terminal {
    /// Whether the next refresh changes which buffer line shows a row: rows left the screen or
    /// history since the terminal last wrote its buffer, or a resize or a full reset changed them
    /// (#971).
    fn lines_pending(&self) -> bool {
        let published = &self.published;
        self.sb_rows != published.screen
            || self.reflowed
            || self.full_reset
            || (!published.is_empty() && published.first() < oldest_row(self))
    }
}

#[inline]
fn is_focused(term_id: TermId) -> bool {
    (edit_state().state_global.get() & MODE_TERMINAL) != 0 && curbuf().terminal.get() == term_id
}

/// Whether `wp` is the window of Terminal mode, also while `nvim_win_call()`, `nvim_buf_call()` or
/// `win_execute()` runs code in another window. It shows the program's screen as it is: unfolded
/// (#934) and without the `<<<` marker that 'smoothscroll' draws over the start of a partly shown
/// top line (#943).
pub fn terminal_mode_window(wp: &WinInfoInfo) -> bool {
    (edit_state().state_global.get() & MODE_TERMINAL) != 0
        && wp.handle == TERMINAL_MODE_WIN.with(std::cell::Cell::get)
        && !wp.buf().terminal.get().is_null()
}

fn get_config_string(buf: &FileBuf, key: &[u8]) -> Option<std::ffi::CString> {
    let key_str = NvimString::from_bytes(key);
    let mut obj =
        dict_get_value(Some(&*buf.b_vars()), key_str.clone()).unwrap_or_else(|_| Object::new());
    if matches!(obj, Object::Nil) {
        obj = dict_get_value(Some(&*get_globvar_dict()), key_str).unwrap_or_else(|_| Object::new());
    }
    if let Object::String(value) = &obj {
        return Some(crate::memory::bytes_to_cstring(value.cstr_bytes()));
    }
    api_free_object(obj);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Neovim's loop in `terminal_receive()`.
    fn crlf_reference(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, &b) in data.iter().enumerate() {
            if b == b'\n' && (i == 0 || data[i - 1] != b'\r') {
                out.push(b'\r');
            }
            out.push(b);
        }
        out
    }

    #[test]
    fn crlf_output_matches_neovim() {
        // Every output of up to 8 bytes made of `a`, CR and LF.
        let alphabet = *b"a\r\n";
        for len in 0..=8u32 {
            for mut n in 0..3usize.pow(len) {
                let data: Vec<u8> = (0..len)
                    .map(|_| {
                        let b = alphabet[n % 3];
                        n /= 3;
                        b
                    })
                    .collect();
                let got = crlf_output(&data);
                let want = crlf_reference(&data);
                assert_eq!(&*got, &want[..], "{data:?}");
                // Output that needs no CR is not copied.
                assert_eq!(matches!(got, Cow::Borrowed(_)), want == data, "{data:?}");
            }
        }
    }

    /// Pushes a row of `cols` blank cells, continuing the row before it if `continues`, into a
    /// history that keeps `size` lines, and returns whether history kept it as a continuation.
    fn push(
        history: &mut VecDeque<HistoryRow>,
        line: &mut Option<HistoryLine>,
        size: usize,
        cols: usize,
        continues: bool,
    ) -> bool {
        let mut info = VTermLineInfo::default();
        info.set_continuation(continues);
        push_info(history, line, size, cols, info).continuation()
    }

    /// Pushes a row of `cols` blank cells with `info` into a history that keeps `size` lines, and
    /// returns the line info that history kept.
    fn push_info(
        history: &mut VecDeque<HistoryRow>,
        line: &mut Option<HistoryLine>,
        size: usize,
        cols: usize,
        info: VTermLineInfo,
    ) -> VTermLineInfo {
        let mut lines = count_history_lines(history);
        let cells = vec![VTermScreenCell::default(); cols];
        push_history_row(history, line, &mut lines, size, info, |row, info| {
            row.encode_cells(&cells, info);
        });
        assert_eq!(lines, count_history_lines(history));
        assert!(lines <= size);
        history[0].info()
    }

    #[test]
    fn history_ends_a_line_at_the_cap() {
        let mut history = VecDeque::new();
        let mut line = None;
        // 125 rows of 80 cells reach 10,000; the 126th starts another line, which the 127th
        // continues.
        assert!(!push(&mut history, &mut line, 1000, 80, false));
        for _ in 1..125 {
            assert!(push(&mut history, &mut line, 1000, 80, true));
        }
        assert!(!push(&mut history, &mut line, 1000, 80, true));
        assert!(push(&mut history, &mut line, 1000, 80, true));
        assert_eq!(
            line,
            Some(HistoryLine {
                cells: 160,
                rows: 2
            })
        );
        // 102 rows of 99 cells pass 10,000 by 98; the 103rd starts another line.
        let mut history = VecDeque::new();
        let mut line = None;
        for k in 0..102 {
            assert_eq!(push(&mut history, &mut line, 1000, 99, k > 0), k > 0);
        }
        assert!(!push(&mut history, &mut line, 1000, 99, true));
    }

    #[test]
    fn history_keeps_whole_lines() {
        // Lines of 1, 2 and 3 rows in a history that keeps 2 lines: a new line drops the oldest
        // with all its rows, and a row that continues a line drops nothing.
        let mut history = VecDeque::new();
        let mut line = None;
        let rows = |history: &VecDeque<HistoryRow>| history.len();
        push(&mut history, &mut line, 2, 80, false);
        push(&mut history, &mut line, 2, 80, false);
        push(&mut history, &mut line, 2, 80, true);
        assert_eq!(rows(&history), 3);
        push(&mut history, &mut line, 2, 80, false);
        assert_eq!(rows(&history), 3);
        push(&mut history, &mut line, 2, 80, true);
        push(&mut history, &mut line, 2, 80, true);
        assert_eq!(rows(&history), 5);
        push(&mut history, &mut line, 2, 80, false);
        assert_eq!(rows(&history), 4);
        assert!(
            history
                .iter()
                .rev()
                .take(3)
                .skip(1)
                .all(|row| row.info().continuation())
        );
        // A row that would continue a line in an empty history starts one.
        let mut history = VecDeque::new();
        let mut line = None;
        assert!(!push(&mut history, &mut line, 2, 80, true));
    }

    #[test]
    fn history_counts_a_broken_wrap_with_the_line_above() {
        // A row whose wrap a cleared prompt broke starts a buffer line of its own, but counts with
        // the line above it: a history that keeps 2 lines takes it without dropping one, and
        // drops it with that line (#981).
        let mut broken = VTermLineInfo::default();
        broken.set_broken_wrap(true);
        let mut history = VecDeque::new();
        let mut line = None;
        push(&mut history, &mut line, 2, 80, false);
        push(&mut history, &mut line, 2, 80, false);
        let kept = push_info(&mut history, &mut line, 2, 80, broken);
        assert!(kept.broken_wrap() && !kept.continuation());
        assert_eq!(line, Some(HistoryLine { cells: 80, rows: 1 }));
        assert_eq!(history.len(), 3);
        push(&mut history, &mut line, 2, 80, false);
        assert_eq!(history.len(), 3);
        push(&mut history, &mut line, 2, 80, false);
        assert_eq!(history.len(), 2);
        // In an empty history the row starts a line that counts.
        let mut history = VecDeque::new();
        let mut line = None;
        assert!(!push_info(&mut history, &mut line, 2, 80, broken).broken_wrap());
    }

    #[test]
    fn history_line_count_matches_a_recount() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for size in [1, 3, 50, 200] {
            let mut history = VecDeque::new();
            let mut line = None;
            for _ in 0..3000 {
                let cols = 1 + next(300) as usize;
                let continues = next(10) > 0;
                let mut info = VTermLineInfo::default();
                info.set_continuation(continues);
                info.set_broken_wrap(!continues && next(3) == 0);
                push_info(&mut history, &mut line, size, cols, info);
                assert_eq!(line, Some(HistoryLine::newest(&history)));
                assert!(line.unwrap().cells < HISTORY_LINE_CELLS + 300);
                // Another change makes the next push count again.
                if next(50) == 0 {
                    line = None;
                }
            }
        }
    }

    /// An emulator of `rows` by `cols` that was given `input`.
    fn emulator(rows: i32, cols: i32, input: &[u8]) -> VTerm {
        let mut vt = vterm_new(rows, cols);
        vterm_set_utf8(&mut vt, 1);
        vterm_obtain_screen(&mut vt);
        vterm_screen_reset(&mut vt, 1);
        vterm_input_write(&mut vt, input);
        vt
    }

    /// A row of history with the cells of `row`, a row of `vt`'s screen, and `info`.
    fn history_row(vt: &VTerm, row: i32, info: VTermLineInfo) -> HistoryRow {
        let (mut rows, mut cols) = (0, 0);
        vterm_get_size(vt, &mut rows, &mut cols);
        let cells: Vec<_> = (0..cols)
            .map(|col| {
                let mut cell = VTermScreenCell::default();
                vterm_screen_get_cell(vt.screen_ref(), VTermPos { row, col }, &mut cell);
                cell
            })
            .collect();
        let mut history = HistoryRow::default();
        history.encode_cells(&cells, info);
        history
    }

    fn text(rows: TermRows<'_>, line: LineRows) -> String {
        let mut out = Vec::new();
        line_text(rows, line, &mut out);
        String::from_utf8(out).unwrap()
    }

    /// The bytes and columns of the cells that `line_cells()` gives.
    fn cells(rows: TermRows<'_>, line: LineRows) -> Vec<(usize, i32)> {
        line_cells(rows, line)
            .map(|cell| (cell.bytes, cell.width))
            .collect()
    }

    #[test]
    fn wrapped_rows_read_as_one_line() {
        let vt = emulator(3, 5, b"abcdefgh");
        let history = VecDeque::new();
        let rows = TermRows::new(&history, &vt);
        let line = LineRows { first: 0, last: 1 };
        assert!(vt.state_ref().lineinfo_at(1).continuation());
        assert_eq!(text(rows, line), "abcdefgh");
        // The last row's blank cells after its text have no bytes.
        assert_eq!(
            cells(rows, line),
            [[(1, 1); 8].as_slice(), &[(0, 1); 2]].concat()
        );
        // Each cell has the byte of its character; past the text, a cell is the text's length
        // plus the cells between them.
        for cell in 0..12 {
            assert_eq!(cell_byte_col(line_cells(rows, line), cell), cell);
        }
        assert_eq!(byte_cell_pos(line_cells(rows, line), 6), (6, 1));
        assert_eq!(byte_cell_pos(line_cells(rows, line), 9), (9, 1));
        assert_eq!(byte_cell_pos(line_cells(rows, line), 12), (10, 1));
        // The second row's cells follow the first row's five.
        assert_eq!(line_cell(rows, line, 0, 4), 4);
        assert_eq!(line_cell(rows, line, 1, 0), 5);
        assert_eq!(line_cell(rows, line, 1, 2), 7);
        for cell in 0..12 {
            let (row, col) = line_cell_pos(rows, line, cell);
            assert_eq!(line_cell(rows, line, row, col), cell);
        }
        assert_eq!(line_cell_pos(rows, line, 4), (0, 4));
        assert_eq!(line_cell_pos(rows, line, 5), (1, 0));
        // A cell past the last row's columns stays in that row.
        assert_eq!(line_cell_pos(rows, line, 11), (1, 6));
        // Each row alone is a line of its own.
        assert_eq!(text(rows, LineRows::one(0)), "abcde");
        assert_eq!(text(rows, LineRows::one(1)), "fgh");
    }

    #[test]
    fn wrapped_wide_character_skips_the_padding() {
        // The wide character doesn't fit in the first row's last column, which stays blank.
        let vt = emulator(3, 5, "abcd字e".as_bytes());
        let history = VecDeque::new();
        let rows = TermRows::new(&history, &vt);
        let line = LineRows { first: 0, last: 1 };
        assert!(rows.spacer_head(0));
        assert_eq!(text(rows, line), "abcd字e");
        assert_eq!(
            cells(rows, line),
            [
                (1, 1),
                (1, 1),
                (1, 1),
                (1, 1),
                (3, 2),
                (1, 1),
                (0, 1),
                (0, 1)
            ]
        );
        assert_eq!(line_cell(rows, line, 1, 0), 4);
        assert_eq!(line_cell(rows, line, 1, 2), 6);
        assert_eq!(line_cell_pos(rows, line, 3), (0, 3));
        assert_eq!(line_cell_pos(rows, line, 4), (1, 0));
        assert_eq!(line_cell_pos(rows, line, 6), (1, 2));
        // Both cells of the wide character give its first byte.
        assert_eq!(cell_byte_col(line_cells(rows, line), 4), 4);
        assert_eq!(cell_byte_col(line_cells(rows, line), 5), 4);
        assert_eq!(cell_byte_col(line_cells(rows, line), 6), 7);
        assert_eq!(byte_cell_pos(line_cells(rows, line), 5), (4, 2));
        // Alone, the first row ends with its blank padding.
        assert_eq!(text(rows, LineRows::one(0)), "abcd");
        assert_eq!(cells(rows, LineRows::one(0)).len(), 5);
    }

    #[test]
    fn history_rows_read_as_one_line() {
        // Rows of two cells of text and three blank cells, the second continuing the first.
        let vt = emulator(3, 5, b"ab\r\ncd\r\nxyz");
        let mut continues = VTermLineInfo::default();
        continues.set_continuation(true);
        let mut history: VecDeque<_> = [
            history_row(&vt, 1, continues),
            history_row(&vt, 0, VTermLineInfo::default()),
        ]
        .into();
        let rows = TermRows::new(&history, &vt);
        // A row that the line doesn't end gives its blank cells as spaces.
        let line = LineRows {
            first: -2,
            last: -1,
        };
        assert_eq!(text(rows, line), "ab   cd");
        assert_eq!(
            cells(rows, line),
            [[(1, 1); 7].as_slice(), &[(0, 1); 3]].concat()
        );
        assert_eq!(line_cell(rows, line, -1, 1), 6);
        assert_eq!(line_cell_pos(rows, line, 6), (-1, 1));
        assert_eq!(cell_byte_col(line_cells(rows, line), 9), 9);
        // A line goes on from history onto the screen.
        let straddling = LineRows { first: -1, last: 2 };
        assert_eq!(text(rows, straddling), "cd   ab   cd   xyz");
        assert_eq!(line_cell_pos(rows, straddling, 16), (2, 1));
        assert_eq!(line_cell(rows, straddling, 2, 1), 16);
        // The mark of the padding before a wide character that wrapped, without the character at
        // the start of the next row, leaves the column an ordinary blank (#975).
        history[1].info_mut().set_spacer_head(true);
        let rows = TermRows::new(&history, &vt);
        assert_eq!(text(rows, line), "ab   cd");
        // Without the column of the padding while the wide character starts the next row.
        let wide = emulator(3, 5, "ab\r\n字d".as_bytes());
        let mut history: VecDeque<_> = [
            history_row(&wide, 1, continues),
            history_row(&wide, 0, VTermLineInfo::default()),
        ]
        .into();
        history[1].info_mut().set_spacer_head(true);
        let rows = TermRows::new(&history, &wide);
        assert_eq!(text(rows, line), "ab  字d");
        assert_eq!(line_cell(rows, line, -1, 1), 5);
        assert_eq!(line_cell_pos(rows, line, 4), (-1, 0));
        // Each row alone, and a row that history doesn't have.
        assert_eq!(text(rows, LineRows::one(-2)), "ab");
        assert_eq!(text(rows, LineRows::one(-3)), "");
        assert!(!rows.has_row(-3));
        assert_eq!(cell_byte_col(line_cells(rows, LineRows::one(-3)), 4), 4);
    }

    #[test]
    fn history_wide_character_takes_two_cells() {
        let vt = emulator(3, 5, "a字bé\r\ncd".as_bytes());
        let mut continues = VTermLineInfo::default();
        continues.set_continuation(true);
        let history: VecDeque<_> = [
            history_row(&vt, 1, continues),
            history_row(&vt, 0, VTermLineInfo::default()),
        ]
        .into();
        let rows = TermRows::new(&history, &vt);
        let last = LineRows::one(-2);
        assert_eq!(text(rows, last), "a字bé");
        assert_eq!(cells(rows, last), [(1, 1), (3, 2), (1, 1), (2, 1)]);
        // Both cells of the wide character give its first byte.
        assert_eq!(cell_byte_col(line_cells(rows, last), 2), 1);
        assert_eq!(cell_byte_col(line_cells(rows, last), 4), 5);
        // The same in a row that the line doesn't end.
        let line = LineRows {
            first: -2,
            last: -1,
        };
        assert_eq!(text(rows, line), "a字bécd");
        assert_eq!(
            cells(rows, line),
            [
                (1, 1),
                (3, 2),
                (1, 1),
                (2, 1),
                (1, 1),
                (1, 1),
                (0, 1),
                (0, 1),
                (0, 1)
            ]
        );
        assert_eq!(cell_byte_col(line_cells(rows, line), 2), 1);
        assert_eq!(cell_byte_col(line_cells(rows, line), 5), 7);
    }

    #[test]
    fn rows_stop_at_the_text_limit() {
        // Two bytes a cell: a row's text stops once it reaches the limit, as fetch_row() stops.
        let vt = emulator(1, 5000, "é".repeat(5000).as_bytes());
        let chars = TEXTBUF_LIMIT.div_ceil(2) as i32;
        let mut history: VecDeque<_> = [history_row(&vt, 0, VTermLineInfo::default())].into();
        for row in [0, -1] {
            let rows = TermRows::new(&history, &vt);
            let line = LineRows::one(row);
            assert_eq!(text(rows, line), "é".repeat(chars as usize), "row {row}");
            assert_eq!(line_cells(rows, line).count(), chars as usize, "row {row}");
            assert_eq!(
                cell_byte_col(line_cells(rows, line), chars - 1),
                2 * chars - 2
            );
            assert_eq!(
                cell_byte_col(line_cells(rows, line), chars + 5),
                2 * chars + 5
            );
            assert_eq!(byte_cell_pos(line_cells(rows, line), 2 * chars), (chars, 1));
        }
        // A row that the line doesn't end stops at the limit too.
        let mut continues = VTermLineInfo::default();
        continues.set_continuation(true);
        history.push_front(history_row(&vt, 0, continues));
        let rows = TermRows::new(&history, &vt);
        let line = LineRows {
            first: -2,
            last: -1,
        };
        assert_eq!(text(rows, line), "é".repeat(2 * chars as usize));
        assert_eq!(line_cells(rows, line).count(), 2 * chars as usize);
        // The same with one byte a cell, which a row that the line doesn't end gives without
        // reading its cells.
        let vt = emulator(1, 9000, "x".repeat(9000).as_bytes());
        let history: VecDeque<_> = [
            history_row(&vt, 0, continues),
            history_row(&vt, 0, VTermLineInfo::default()),
        ]
        .into();
        let rows = TermRows::new(&history, &vt);
        assert!(history[0].one_byte_cells());
        assert_eq!(text(rows, line), "x".repeat(2 * TEXTBUF_LIMIT));
    }

    /// The keypad key that `vgetc()` turned into a main key comes back only if `vgetc_char` turns
    /// into that key with the same modifiers, as a key that `vungetc()` puts back leaves
    /// `vgetc_char` of the last key read (#794).
    #[test]
    fn pressed_keypad_key_is_the_key_vgetc_read() {
        let _editor = crate::main_init::test_editor();
        let read = |c, modifiers| {
            input_state().vgetc_char.set(c);
            input_state().vgetc_mod_mask.set(modifiers);
        };
        let ctrl = i32::from(MOD_MASK_CTRL);
        let one = i32::from(b'1');

        read(K_KENTER, 0);
        assert_eq!(pressed_keypad_key(CTRL_M, 0), K_KENTER);
        assert_eq!(pressed_keypad_key(one, 0), one);
        assert_eq!(pressed_keypad_key(CTRL_M, ctrl), CTRL_M);
        read(K_K1, ctrl);
        assert_eq!(pressed_keypad_key(one, ctrl), K_K1);
        assert_eq!(pressed_keypad_key(one, 0), one);
        read(K_KUP, 0);
        assert_eq!(pressed_keypad_key(K_UP, 0), K_KUP);
        // A main key, or a keypad key that vgetc() leaves as it is.
        read(CTRL_M, 0);
        assert_eq!(pressed_keypad_key(CTRL_M, 0), CTRL_M);
        read(K_KHOME, 0);
        assert_eq!(pressed_keypad_key(K_KHOME, 0), K_KHOME);
    }
}
