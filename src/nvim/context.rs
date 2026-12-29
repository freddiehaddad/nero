//! Editor state context and temporary window/buffer context switching (`src/nvim/context.c`).
#![forbid(unsafe_code)]

use crate::api::extmark::nvim_create_namespace;

use crate::api::private::converter::object_to_vim;
use crate::api::private::helpers::{
    api_error, api_free_array, array_obj, copy_array, put_c, static_cstr_as_string, string_obj,
    string_to_array,
};
use crate::api::private::validate::{Array, Dict, Error, ErrorType, NvimString, Object};
use crate::api::vimscript::{KeyDictExecOpts, exec_impl};
use crate::autocmd::{block_autocmds, unblock_autocmds};
use crate::buffer::{
    BCO_ENTER, BCO_NOHELP, FileBuf, MAXLNUM, bt_prompt, bufref_valid, do_autochdir, is_autochdir,
    set_bufref,
};
use crate::cursor::{Colnr, CursorPos, check_cursor, check_pos, equalpos};
use crate::eval::encode::encode_vim_list_to_buf;
use crate::eval::typval::{TypVal, VarType, tv_clear};
use crate::eval::userfunc::func_tbl_keys;
use crate::eval::vars::{
    VV_COUNT, VV_COUNT1, VV_PREVCOUNT, get_vim_var_nr, set_vim_var_nr, vars_clear,
};
use crate::ex_docmd::do_cmdline_cmd;
use crate::ex_session::K_CD_CAUSE_OTHER;
use crate::extmark::{extmark_del_id, extmark_get_pos, extmark_set_pos};
use crate::fileio::fnames_dir_gen;
use crate::globals::*;
use crate::mark::{Fmark, Fmarkv};
use crate::msgpack_rpc::packer::ObjHandle;
use crate::normal::Visualinfo;
use crate::option::buf_copy_options;
use crate::option_vars::*;
use crate::os::fs::MAXPATHL;
use crate::path::{PathCmp, path_equal, path_tail_with_sep};
use crate::register::{Yankreg, get_y_register};
use crate::shada::{
    K_SHA_DA_FORCEIT, K_SHA_DA_NANOS, K_SHA_DA_NO_HISTORY, K_SHA_DA_NO_OPT, K_SHA_DA_WANT_INFO,
    shada_encode_buflist, shada_encode_gvars, shada_encode_jumps, shada_encode_regs,
    shada_read_string,
};
use crate::window::{
    TabPageInfo, WinInfoInfo, close_tabpage, entering_window, goto_tabpage_tp, leaving_window,
    refresh_cwd, unuse_tabpage, update_cwd, use_tabpage, valid_tabpage, valid_tabpage_win,
    win_alloc_ctx_win, win_append, win_find_by_handle, win_goto, win_init_empty, win_remove,
    win_valid,
};
use crate::winfloat::win_config_float;

use crate::api::buffer::VIML_INTERNAL_CALL;
use crate::api::win_config::{K_CTX_NO_DISPLAY, K_CTX_NO_EVENTS};
use crate::api::window::{K_CTX_KEEP_CWD, K_CTX_VALIDATE};
use crate::grid::grid_free;
use crate::keycodes::K_SPECIAL;
use crate::msgpack_rpc::packer::Integer;
use crate::ui::ui_call_win_hide;
use crate::ui_compositor::ui_comp_remove_grid;
pub type CtxStateFlags = i32;
pub type CtxLoadFlags = i32;
pub type CtxSwitchFlags = i32;
pub type CdCause = i32;

pub struct CtxSwitch {
    pub cs_flags: i32,
    pub cs_mode: i32,
    pub cs_curwin: ObjHandle,
    pub cs_curwin_xtab: bool,
    pub cs_prevwin: ObjHandle,
    pub cs_curtab: crate::globals::TabpagePtr,
    pub cs_same_win: bool,
    pub cs_visual_active: bool,
    pub cs_prompt_insert: i32,
    pub cs_new_curwin: ObjHandle,
    pub cs_new_curbuf: crate::buffer::Bufref,
    pub cs_ctxwin_idx: i32,
    pub cs_target_win: ObjHandle,
    pub cs_target_old_pos: CursorPos,
    // State kept across the switch (see ctx_dirs_save()):
    /// Saved `cwd_win`.
    pub cs_cwd_win: ObjHandle,
    /// fnames_dir_gen(): ctx_restore() updates CWD if it changed.
    pub cs_fnames_gen: u32,
    /// 'autochdir' decides CWD of the restored context.
    pub cs_acd: bool,
    /// Saved globaldir (K_CTX_KEEP_DIRS or 'autochdir').
    pub cs_globaldir: Option<std::ffi::CString>,
    /// K_CTX_KEEP_DIRS: tabpage that owns cs_tp_localdir.
    pub cs_dirs_tab: ObjHandle,
    /// K_CTX_KEEP_DIRS: saved w_localdir of the target window.
    pub cs_w_localdir: Option<std::ffi::CString>,
    /// K_CTX_KEEP_DIRS: saved b_localdir of the target buffer.
    pub cs_b_localdir: Option<std::ffi::CString>,
    /// K_CTX_KEEP_DIRS: saved tp_localdir.
    pub cs_tp_localdir: Option<std::ffi::CString>,
}

impl CtxSwitch {
    pub const fn new() -> Self {
        Self {
            cs_flags: 0,
            cs_mode: 0,
            cs_curwin: 0,
            cs_curwin_xtab: false,
            cs_prevwin: 0,
            cs_curtab: crate::globals::TabpagePtr::NULL,
            cs_same_win: false,
            cs_visual_active: false,
            cs_prompt_insert: 0,
            cs_new_curwin: 0,
            cs_new_curbuf: crate::buffer::Bufref::new(),
            cs_ctxwin_idx: 0,
            cs_target_win: 0,
            cs_target_old_pos: CursorPos::new(),
            cs_cwd_win: 0,
            cs_fnames_gen: 0,
            cs_acd: false,
            cs_globaldir: None,
            cs_dirs_tab: 0,
            cs_w_localdir: None,
            cs_b_localdir: None,
            cs_tp_localdir: None,
        }
    }
}

impl Default for CtxSwitch {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

const NUM_SAVED_REGISTERS: i32 = 37;

pub(crate) const K_CD_CAUSE_WINDOW: CdCause = 1;

pub(crate) const K_CTX_REGS: CtxStateFlags = 1;
pub(crate) const K_CTX_JUMPS: CtxStateFlags = 2;
pub(crate) const K_CTX_BUFS: CtxStateFlags = 4;
pub(crate) const K_CTX_GVARS: CtxStateFlags = 8;
pub(crate) const K_CTX_SFUNCS: CtxStateFlags = 16;
pub(crate) const K_CTX_FUNCS: CtxStateFlags = 32;
pub(crate) const K_CTX_CURSOR: CtxStateFlags = 64;
pub(crate) const K_CTX_MARKS: CtxStateFlags = 128;
pub(crate) const K_CTX_VISUAL: CtxStateFlags = 256;
pub(crate) const K_CTX_COUNT: CtxStateFlags = 512;

pub(crate) const K_CTX_MERGE_REG: CtxLoadFlags = 1;

pub(crate) const K_CTX_KEEP_DIRS: CtxSwitchFlags = 2;

const K_CTX_SWITCH_NONE: i32 = 0;
const K_CTX_SWITCH_WIN: i32 = 1;
const K_CTX_SWITCH_BUF: i32 = 2;
const K_CTX_SWITCH_DIRS: i32 = 3;

#[derive(Clone)]
pub struct Context {
    pub pos: CursorPos,
    pub mark: u32,
    pub curswant: Colnr,
    pub visual_mode_eval: i32,
    pub visual: Visualinfo,
    pub op_start: CursorPos,
    pub op_end: CursorPos,
    pub last_change: Fmark,
    pub last_insert: Fmark,
    pub pos_marks: [u32; 6],
    pub count: i64,
    pub count1: i64,
    pub prevcount: i64,
    pub buf: ObjHandle,
    pub regs: Vec<u8>,
    pub jumps: Vec<u8>,
    pub bufs: Vec<u8>,
    pub gvars: Vec<u8>,
    pub funcs: Array,
}

#[derive(Clone)]
pub struct CtxWin {
    pub cw_win: crate::globals::WinPtr,
    pub cw_used: bool,
}

pub const INIT_POS: CursorPos = CursorPos {
    lnum: 0,
    col: 0,
    coladd: 0,
};

pub const INIT_FMARKV: Fmarkv = Fmarkv {
    topline_offset: MAXLNUM,
    skipcol: 0,
};

pub const INIT_FMARK: Fmark = Fmark {
    mark: INIT_POS,
    fnum: 0,
    timestamp: 0,
    view: INIT_FMARKV,
    additional_data: None,
};

pub const CONTEXT_INIT: Context = Context {
    pos: INIT_POS,
    mark: 0,
    curswant: -1,
    visual_mode_eval: 0,
    visual: Visualinfo {
        vi_start: INIT_POS,
        vi_end: INIT_POS,
        vi_mode: 0,
        vi_curswant: 0,
    },
    op_start: INIT_POS,
    op_end: INIT_POS,
    last_change: INIT_FMARK,
    last_insert: INIT_FMARK,
    pos_marks: [0; 6],
    count: 0,
    count1: 0,
    prevcount: 0,
    buf: 0,
    regs: Vec::new(),
    jumps: Vec::new(),
    bufs: Vec::new(),
    gvars: Vec::new(),
    funcs: Array::new(),
};

struct ContextModuleState {
    ctx_switch_depth: std::cell::Cell<i32>,
    ctx_saved_curwin: std::cell::Cell<ObjHandle>,
    ctx_marks_ns_id: std::cell::Cell<u32>,
}

impl ContextModuleState {
    const fn new() -> Self {
        Self {
            ctx_switch_depth: std::cell::Cell::new(0),
            ctx_saved_curwin: std::cell::Cell::new(0),
            ctx_marks_ns_id: std::cell::Cell::new(0),
        }
    }
}

std::thread_local! {
    static CTX_STATE: ContextModuleState = const { ContextModuleState::new() };
}

#[inline]
pub fn handle_get_buffer(h: ObjHandle) -> Option<crate::globals::BufPtr> {
    workspace_state().find_buffer(h)
}

#[inline]
pub fn handle_get_buffer_opt(h: ObjHandle) -> Option<crate::globals::BufPtr> {
    handle_get_buffer(h)
}

#[inline]
pub fn handle_get_window(h: ObjHandle) -> Option<crate::globals::WinPtr> {
    workspace_state().find_window(h)
}

#[inline]
pub fn handle_get_window_opt(h: ObjHandle) -> Option<crate::globals::WinPtr> {
    handle_get_window(h)
}

fn ctx_marks_ns() -> u32 {
    let mut id = CTX_STATE.with(|st| st.ctx_marks_ns_id.get());
    if id == 0 {
        id = nvim_create_namespace(static_cstr_as_string(c"nvim.context")) as u32;
        CTX_STATE.with(|st| st.ctx_marks_ns_id.set(id));
    }
    id
}

fn ctx_positions(ctx: &mut Context, flags: CtxStateFlags) -> [Option<&mut CursorPos>; 6] {
    let visual = (flags & K_CTX_VISUAL) != 0;
    let marks = (flags & K_CTX_MARKS) != 0;
    let Context {
        visual: Visualinfo {
            vi_start, vi_end, ..
        },
        op_start,
        op_end,
        last_change: Fmark { mark: lc_mark, .. },
        last_insert: Fmark { mark: li_mark, .. },
        ..
    } = ctx;
    [
        visual.then_some(vi_start),
        visual.then_some(vi_end),
        marks.then_some(op_start),
        marks.then_some(op_end),
        marks.then_some(lc_mark),
        marks.then_some(li_mark),
    ]
}

pub fn ctx_free(ctx: &mut Context) {
    if let Some(buf) = handle_get_buffer_opt(ctx.buf) {
        for &mark in &ctx.pos_marks {
            if mark != 0 {
                extmark_del_id(&buf, ctx_marks_ns(), mark);
            }
        }
    }
    api_free_array(std::mem::take(&mut ctx.funcs));
    *ctx = CONTEXT_INIT;
}

pub fn ctx_save(ctx: &mut Context, flags: CtxStateFlags) {
    if (flags & (K_CTX_CURSOR | K_CTX_VISUAL | K_CTX_MARKS)) != 0 {
        assert!(ctx.buf == 0 || ctx.buf == curbuf().b_fnum.get());
        ctx.buf = curbuf().b_fnum.get();
        ctx.pos = curwin().w_cursor.get();
    }

    if (flags & K_CTX_CURSOR) != 0 {
        ctx.curswant = if curwin().w_set_curswant.get() {
            -1
        } else {
            curwin().w_curswant.get()
        };
    }

    if (flags & K_CTX_COUNT) != 0 {
        ctx.count = get_vim_var_nr(VV_COUNT);
        ctx.count1 = get_vim_var_nr(VV_COUNT1);
        ctx.prevcount = get_vim_var_nr(VV_PREVCOUNT);
    }

    if (flags & K_CTX_VISUAL) != 0 {
        ctx.visual = curbuf().b_visual.get();
        ctx.visual_mode_eval = curbuf().b_visual_mode_eval.get();
    }
    if (flags & K_CTX_MARKS) != 0 {
        ctx.op_start = curbuf().b_op_start.get();
        ctx.op_end = curbuf().b_op_end.get();
        ctx.last_change = curbuf().b_last_change.get();
        ctx.last_insert = curbuf().b_last_insert.get();
    }
    if (flags & (K_CTX_VISUAL | K_CTX_MARKS)) != 0 {
        let mut pos_marks = ctx.pos_marks;
        let pos = ctx_positions(&mut *ctx, flags);
        for (i, pos_opt) in pos.into_iter().enumerate() {
            let Some(pos_ref) = pos_opt else {
                continue;
            };
            if pos_ref.lnum == 0 {
                if pos_marks[i] != 0 {
                    extmark_del_id(&curbuf(), ctx_marks_ns(), pos_marks[i]);
                    pos_marks[i] = 0;
                }
                continue;
            }
            let mut p = *pos_ref;
            check_pos(&curbuf(), &mut p);
            extmark_set_pos(
                &curbuf(),
                ctx_marks_ns(),
                &mut pos_marks[i],
                p,
                true,
                true,
                false,
            );
        }
        ctx.pos_marks = pos_marks;
    }

    if (flags & K_CTX_REGS) != 0 {
        ctx.regs = shada_encode_regs(false, 0);
    }
    if (flags & K_CTX_JUMPS) != 0 {
        ctx.jumps = shada_encode_jumps();
    }
    if (flags & K_CTX_BUFS) != 0 {
        ctx.bufs = shada_encode_buflist();
    }
    if (flags & K_CTX_GVARS) != 0 {
        ctx.gvars = shada_encode_gvars();
    }

    if (flags & (K_CTX_FUNCS | K_CTX_SFUNCS)) != 0 {
        let scriptonly = (flags & K_CTX_FUNCS) == 0;
        ctx.funcs = Array::new();

        for name_bytes in &func_tbl_keys() {
            let islambda = name_bytes.starts_with(b"<lambda>");
            let isscript = !name_bytes.is_empty() && name_bytes[0] == K_SPECIAL;

            if !islambda && (!scriptonly || isscript) {
                let mut cmd_vec = Vec::with_capacity(6 + name_bytes.len() + 1);
                cmd_vec.extend_from_slice(b"func! ");
                cmd_vec.extend_from_slice(name_bytes);
                let cmd_len = cmd_vec.len();
                cmd_vec.push(0);
                let mut opts = KeyDictExecOpts { output: true };
                if let Ok(func_body) = exec_impl(
                    VIML_INTERNAL_CALL,
                    NvimString::from_bytes(&cmd_vec[..cmd_len]),
                    &mut opts,
                ) {
                    ctx.funcs.push(string_obj(func_body));
                }
            }
        }
    }
}

pub fn ctx_load(ctx: &mut Context, flags: CtxStateFlags, loadflags: CtxLoadFlags) {
    if (flags & K_CTX_CURSOR) != 0 {
        assert!(handle_get_buffer(ctx.buf).is_some_and(|b| workspace_state().curbuf.get() == b));
        curwin().w_cursor.set(ctx.pos);
        if ctx.curswant >= 0 {
            curwin().w_curswant.set(ctx.curswant);
            curwin().w_set_curswant.set(false);
        } else {
            curwin().w_set_curswant.set(true);
        }
    }

    if (flags & K_CTX_COUNT) != 0 {
        set_vim_var_nr(VV_COUNT, ctx.count);
        set_vim_var_nr(VV_COUNT1, ctx.count1);
        set_vim_var_nr(VV_PREVCOUNT, ctx.prevcount);
    }

    if (flags & (K_CTX_VISUAL | K_CTX_MARKS)) != 0
        && let Some(buf) = handle_get_buffer_opt(ctx.buf)
    {
        let pos_marks = ctx.pos_marks;
        let pos = ctx_positions(&mut *ctx, flags);
        for (i, pos_opt) in pos.into_iter().enumerate() {
            let Some(pos_ref) = pos_opt else {
                continue;
            };
            if pos_marks[i] == 0 {
                continue;
            }
            extmark_get_pos(&buf, ctx_marks_ns(), pos_marks[i], pos_ref);
        }
        if (flags & K_CTX_VISUAL) != 0 {
            buf.b_visual.set(ctx.visual);
            buf.b_visual_mode_eval.set(ctx.visual_mode_eval);
        }
        if (flags & K_CTX_MARKS) != 0 {
            buf.b_op_start.set(ctx.op_start);
            buf.b_op_end.set(ctx.op_end);
            buf.b_last_change.set(ctx.last_change.clone());
            buf.b_last_insert.set(ctx.last_insert.clone());
        }
    }

    if (flags & K_CTX_REGS) != 0 {
        if (loadflags & K_CTX_MERGE_REG) == 0 {
            for i in 0..NUM_SAVED_REGISTERS {
                get_y_register(i).with_mut(|r| *r = Yankreg::empty());
            }
        }
        shada_read_string(
            &ctx.regs,
            K_SHA_DA_WANT_INFO | K_SHA_DA_FORCEIT | K_SHA_DA_NANOS | K_SHA_DA_NO_HISTORY,
        );
    }

    if (flags & K_CTX_JUMPS) != 0 {
        shada_read_string(
            &ctx.jumps,
            K_SHA_DA_WANT_INFO | K_SHA_DA_FORCEIT | K_SHA_DA_NO_HISTORY,
        );
    }

    if (flags & K_CTX_BUFS) != 0 {
        shada_read_string(
            &ctx.bufs,
            K_SHA_DA_WANT_INFO | K_SHA_DA_FORCEIT | K_SHA_DA_NO_HISTORY | K_SHA_DA_NO_OPT,
        );
    }

    if (flags & K_CTX_GVARS) != 0 {
        shada_read_string(
            &ctx.gvars,
            K_SHA_DA_WANT_INFO | K_SHA_DA_FORCEIT | K_SHA_DA_NO_HISTORY | K_SHA_DA_NO_OPT,
        );
    }

    if (flags & K_CTX_FUNCS) != 0 {
        for i in 0..ctx.funcs.size {
            // Non-string context entries historically execute an empty command.
            let command = ctx.funcs[i].as_string().cloned().unwrap_or_default();
            do_cmdline_cmd(command.as_bytes());
        }
    }
}

fn array_to_string(array: Array) -> Result<Vec<u8>, Error> {
    let mut list_tv: TypVal = TypVal::new();
    object_to_vim(array_obj(array), &mut list_tv);

    assert_eq!(list_tv.var_type(), VarType::VarList);
    let res = encode_vim_list_to_buf(list_tv.value.list_opt()).ok_or_else(|| {
        api_error!(
            ErrorType::ErrorTypeException,
            c"%s",
            c"E474: Failed to convert list to msgpack string buffer",
        )
    });

    tv_clear(&mut list_tv);
    res
}

pub fn ctx_to_dict(ctx: &mut Context) -> Dict {
    let as_str = NvimString::from_bytes;
    let mut rv = Dict::with_capacity(5);
    put_c(
        &mut rv,
        c"regs",
        array_obj(string_to_array(as_str(&ctx.regs), false)),
    );
    put_c(
        &mut rv,
        c"jumps",
        array_obj(string_to_array(as_str(&ctx.jumps), false)),
    );
    put_c(
        &mut rv,
        c"bufs",
        array_obj(string_to_array(as_str(&ctx.bufs), false)),
    );
    put_c(
        &mut rv,
        c"gvars",
        array_obj(string_to_array(as_str(&ctx.gvars), false)),
    );
    put_c(&mut rv, c"funcs", array_obj(copy_array(ctx.funcs.clone())));
    rv
}

pub fn ctx_from_dict(dict: Dict, ctx: &mut Context) -> Result<CtxStateFlags, Error> {
    let mut types: CtxStateFlags = 0;
    for i in 0..dict.size {
        let item = &dict[i];
        let Object::Array(value) = &item.value else {
            continue;
        };
        if item.key.opt_bytes() == Some(b"regs") {
            types |= K_CTX_REGS;
            ctx.regs = array_to_string(value.clone())?;
        } else if item.key.opt_bytes() == Some(b"jumps") {
            types |= K_CTX_JUMPS;
            ctx.jumps = array_to_string(value.clone())?;
        } else if item.key.opt_bytes() == Some(b"bufs") {
            types |= K_CTX_BUFS;
            ctx.bufs = array_to_string(value.clone())?;
        } else if item.key.opt_bytes() == Some(b"gvars") {
            types |= K_CTX_GVARS;
            ctx.gvars = array_to_string(value.clone())?;
        } else if item.key.opt_bytes() == Some(b"funcs") {
            types |= K_CTX_FUNCS;
            ctx.funcs = crate::api::private::helpers::copy_array(value.clone());
        }
    }
    Ok(types)
}

/// Saves what ctx_dirs_restore() needs:
/// - `cwd_win`
/// - `cs_acd` ('autochdir')
/// - `globaldir`, if 'autochdir' may change it in another window (see do_autochdir()).
/// - K_CTX_KEEP_DIRS: copies of the dir scopes of the target context.
///
/// `wp`: Target window, or None for a hidden buffer (temp window, which has no :lcd).
fn ctx_dirs_save(
    cs: &mut CtxSwitch,
    wp: Option<&WinInfoInfo>,
    tp: &TabPageInfo,
    buf: Option<&FileBuf>,
) {
    let keep_dirs = (cs.cs_flags & K_CTX_KEEP_DIRS) != 0;
    let acd = opt_vars().p_acd.get();
    cs.cs_cwd_win = workspace_state().cwd_win.get();
    // Restored `globaldir` undoes a raw chdir while switched, but not one before.
    let mut cwd = [0u8; MAXPATHL];
    let known = (acd || keep_dirs) && refresh_cwd(&mut cwd);
    if known && ((acd && wp.is_none_or(|wp| curwin() != wp)) || keep_dirs) {
        cs.cs_globaldir = workspace_state().globaldir.get();
    }
    if known && is_autochdir() {
        let ffname = curbuf().ffname_cstr();
        let ffname = ffname.to_bytes();
        let dir = &ffname[..ffname.len() - path_tail_with_sep(ffname).len()];
        cs.cs_acd = path_equal(dir, crate::memory::bytes_until_nul(&cwd), PathCmp::Literal);
    }
    cs.cs_fnames_gen = fnames_dir_gen();
    if keep_dirs {
        let target_buf = buf.map_or_else(
            || wp.expect("buffer or window target").buf(),
            crate::globals::BufPtr::from,
        );
        cs.cs_dirs_tab = tp.handle;
        cs.cs_w_localdir = wp.and_then(|wp| wp.w_localdir.get());
        cs.cs_b_localdir = target_buf.b_localdir.get();
        cs.cs_tp_localdir = tp.tp_localdir.get();
    }
}

/// Restores the dir state saved by ctx_dirs_save(), then updates CWD for the restored context if it
/// changed while switched. An explicit :cd/:tcd/:lcd/:bcd thus persists in its scope, except with
/// K_CTX_KEEP_DIRS (and `globaldir` set by `:cd` with 'autochdir').
fn ctx_dirs_restore(cs: &mut CtxSwitch) {
    workspace_state().cwd_win.set(cs.cs_cwd_win);
    if let Some(globaldir) = cs.cs_globaldir.take() {
        let mut cwd = [0u8; MAXPATHL];
        // A raw chdir sets `globaldir`: undo that too.
        refresh_cwd(&mut cwd);
        workspace_state().globaldir.set(Some(globaldir));
    }
    if (cs.cs_flags & K_CTX_KEEP_DIRS) != 0 {
        // Restore the saved scope-local dirs, unless their owner is gone.
        let w_localdir = cs.cs_w_localdir.take();
        if let Some(wp) = handle_get_window(cs.cs_new_curwin) {
            wp.w_localdir.set(w_localdir);
        }
        let b_localdir = cs.cs_b_localdir.take();
        if bufref_valid(Some(&cs.cs_new_curbuf))
            && let Some(buf) = cs.cs_new_curbuf.buf_opt()
        {
            buf.b_localdir.set(b_localdir);
        }
        let tp_localdir = cs.cs_tp_localdir.take();
        if let Some(tp) = for_all_tabpages_ptr().find(|tp| tp.handle == cs.cs_dirs_tab) {
            tp.tp_localdir.set(tp_localdir);
        }
    }
    if (cs.cs_flags & (K_CTX_KEEP_CWD | K_CTX_KEEP_DIRS)) == 0
        && cs.cs_fnames_gen == fnames_dir_gen()
    {
        // Nvim did not change CWD.
        return;
    }
    if !(cs.cs_acd && do_autochdir()) {
        update_cwd(K_CD_CAUSE_OTHER);
    }
}

/// true if Nvim changed CWD since ctx_switch(), e.g. it entered a :bcd dir. Then any relative
/// filenames are "stale".
pub fn ctx_cwd_changed(cs: &CtxSwitch) -> bool {
    cs.cs_fnames_gen != fnames_dir_gen()
}

pub fn is_ctx_win(win: &WinInfoInfo) -> bool {
    workspace_state().is_ctx_win(win)
}

fn ctx_win_prep(cs: &mut CtxSwitch, buf: &FileBuf) -> crate::globals::WinPtr {
    let mut need_append = true;
    let (idx, is_null) = workspace_state().acquire_ctx_win_slot();
    if is_null {
        win_alloc_ctx_win(idx as i32);
        need_append = false;
    }
    let cw_win = workspace_state().activate_ctx_win(idx);
    cs.cs_ctxwin_idx = idx as i32;

    cw_win.w_buffer.set(crate::globals::BufPtr::from(buf));
    buf.b_nwindows.set(buf.b_nwindows.get() + (1));
    win_init_empty(&cw_win);

    // A pooled temp window must not carry a stale :lcd.
    cw_win.w_localdir.set(None);

    if need_append {
        win_append(workspace_state().lastwin.get().opt(), &cw_win, None);
        workspace_state().register_window(cw_win.handle, cw_win.clone());
        let cfg = cw_win.clone_config();
        win_config_float(&cw_win, cfg);
    }

    cw_win
}

fn ctx_win_rest(cs: &mut CtxSwitch) -> crate::globals::WinPtr {
    let cwp = workspace_state().ctx_win_at(cs.cs_ctxwin_idx as usize);

    block_autocmds();
    if curwin() != cwp {
        'win_found: {
            for tp in for_all_tabpages_ptr() {
                for wp in for_all_windows_in_tab_ptr(&tp) {
                    if wp == cwp {
                        if workspace_state().curtab.get() != tp {
                            goto_tabpage_tp(Some(&tp), true, true);
                        }
                        win_goto(cwp.borrow());
                        break 'win_found;
                    }
                }
            }
        }
    }

    curbuf().b_nwindows.set(curbuf().b_nwindows.get() - (1));
    // Code that showed the window and drew it leaves its grid on the screen. Take it off, as
    // Neovim did before 6b799ee40a: the compositor finds a window's grid by its handle, which is
    // released below (#1016).
    let cw = curwin();
    if !cw.w_grid_alloc.chars.borrow().is_empty() {
        ui_comp_remove_grid(&cw.w_grid_alloc);
        ui_call_win_hide(Integer::from(cw.w_grid_alloc.handle.get()));
        grid_free(&cw.w_grid_alloc);
    }
    win_remove(&curwin(), None);
    workspace_state().unregister_window(curwin().handle);

    workspace_state().deactivate_ctx_win(cs.cs_ctxwin_idx as usize);

    if !valid_tabpage_win(&curtab()) {
        close_tabpage(&curtab());
    }

    unblock_autocmds();
    cwp
}

pub fn ctx_saved_curwin() -> Option<crate::globals::WinPtr> {
    let saved = CTX_STATE.with(|st| st.ctx_saved_curwin.get());
    if saved == 0 {
        None
    } else {
        win_find_by_handle(saved)
    }
}

/// Run a callback with `buf` current, restoring the caller's context on exit.
pub(crate) fn with_buffer_context<T>(buf: &FileBuf, callback: impl FnOnce() -> T) -> T {
    if curbuf() == buf {
        return callback();
    }

    struct Restore(CtxSwitch);

    impl Drop for Restore {
        fn drop(&mut self) {
            ctx_restore(&mut self.0);
        }
    }

    let mut saved = CtxSwitch::new();
    ctx_switch(&mut saved, None, None, Some(buf), 0);
    let _restore = Restore(saved);
    callback()
}

pub fn ctx_switch(
    cs: &mut CtxSwitch,
    wp_opt: Option<&WinInfoInfo>,
    tp_opt: Option<&TabPageInfo>,
    buf_opt: Option<&FileBuf>,
    flags: CtxSwitchFlags,
) -> bool {
    let mut wp = crate::globals::WinPtr::from(wp_opt);
    let tp = crate::globals::TabpagePtr::from(tp_opt);
    let buf = crate::globals::BufPtr::from(buf_opt);
    assert!((wp.is_null() != buf.is_null()) || (wp.is_null() && (flags & K_CTX_KEEP_DIRS) != 0));
    assert!(buf.is_null() || tp.is_null());
    *cs = CtxSwitch::new();
    cs.cs_flags = flags;
    cs.cs_mode = if !buf.is_null() {
        K_CTX_SWITCH_BUF
    } else if !wp.is_null() {
        K_CTX_SWITCH_WIN
    } else {
        K_CTX_SWITCH_DIRS
    };
    cs.cs_ctxwin_idx = -1;
    if cs.cs_mode == K_CTX_SWITCH_DIRS {
        wp = curwin();
    }

    if !buf.is_null() {
        if buf == workspace_state().curbuf.get().as_ptr() {
            wp = curwin();
        } else {
            for wp2 in for_all_windows_ptr() {
                if wp2.w_buffer.get() == buf {
                    wp = wp2;
                    break;
                }
            }
        }
    }

    if let Some(wp_ref) = wp.opt()
        && (flags & K_CTX_VALIDATE) != 0
    {
        cs.cs_target_win = wp_ref.handle;
        cs.cs_target_old_pos = wp_ref.w_cursor.get();
    }
    let ct = curtab();
    ctx_dirs_save(cs, wp.opt(), tp.opt().unwrap_or(&ct), buf.opt());

    cs.cs_curwin = curwin().handle;
    cs.cs_curwin_xtab = !win_valid(curwin().opt());
    cs.cs_prevwin = prevwin_opt().map_or(0, |w| w.handle);
    cs.cs_same_win = wp == curwin();
    if bt_prompt(Some(&crate::globals::curbuf())) {
        cs.cs_prompt_insert = curbuf().b_prompt_insert.get();
    }
    if !cs.cs_same_win {
        cs.cs_visual_active = edit_state().visual_global.active.get();
        edit_state().visual_global.active.set(false);
    }

    if (flags & K_CTX_NO_EVENTS) != 0 {
        block_autocmds();
    }
    if !tp.is_null() {
        cs.cs_curtab = workspace_state().curtab.get().clone();
        if (flags & K_CTX_NO_DISPLAY) != 0 {
            unuse_tabpage(&curtab());
            use_tabpage(tp.borrow());
        } else {
            goto_tabpage_tp(tp.opt(), false, false);
        }
    }

    if let Some(buf_ref) = buf.opt() {
        if wp.is_null() {
            wp = ctx_win_prep(cs, buf_ref);
            leaving_window(&curwin());
            buf_copy_options(buf_ref, BCO_ENTER | BCO_NOHELP);
            workspace_state().prevwin.set(curwin());
        }
        assert!(wp == curwin() || win_valid(wp.opt()));
    } else if !win_valid(wp.opt()) {
        return false;
    }
    set_curwin(wp);
    workspace_state().curbuf.set(curwin().w_buffer.get());
    cs.cs_new_curwin = curwin().handle;
    set_bufref(&mut cs.cs_new_curbuf, workspace_state().curbuf.get().opt());
    // Vim compat (see `cwd_win`): the caller's CWD is used, except when targeting a :bcd `buf`.
    // 'autochdir' overrides :bcd.
    if !buf.is_null() && curbuf().b_localdir.get().is_some() && !is_autochdir() {
        workspace_state().cwd_win.set(0);
        update_cwd(K_CD_CAUSE_OTHER);
    } else if workspace_state().cwd_win.get() == 0 {
        workspace_state().cwd_win.set(cs.cs_curwin);
    }

    if cs.cs_mode == K_CTX_SWITCH_BUF && cs.cs_new_curwin != cs.cs_curwin {
        CTX_STATE.with(|st| {
            let depth = st.ctx_switch_depth.get();
            if depth == 0 {
                st.ctx_saved_curwin.set(cs.cs_curwin);
            }
            st.ctx_switch_depth.set(depth + 1);
        });
    }
    if (flags & K_CTX_VALIDATE) != 0 {
        check_cursor(&curwin());
    }
    true
}

fn ctx_restore_curwin(cs: &mut CtxSwitch, fallback: Option<&WinInfoInfo>) {
    let mut save_curwin: Option<crate::globals::WinPtr> = if cs.cs_curwin_xtab {
        handle_get_window(cs.cs_curwin)
    } else {
        win_find_by_handle(cs.cs_curwin)
    };
    if save_curwin.is_none() {
        save_curwin = fallback.map(crate::globals::WinPtr::from);
    }
    if let Some(save_curwin) = save_curwin {
        set_curwin(save_curwin);
        workspace_state().curbuf.set(curwin().w_buffer.get());
    }
    workspace_state()
        .prevwin
        .set(crate::globals::WinPtr::from(win_find_by_handle(
            cs.cs_prevwin,
        )));
}

pub fn ctx_restore(cs: &mut CtxSwitch) {
    if cs.cs_mode == K_CTX_SWITCH_NONE {
        return;
    }

    if cs.cs_mode == K_CTX_SWITCH_WIN {
        if !cs.cs_curtab.is_null() && valid_tabpage(cs.cs_curtab.opt()) {
            if (cs.cs_flags & K_CTX_NO_DISPLAY) != 0 {
                let old_tp_curwin = curtab().tp_curwin.get();
                unuse_tabpage(&curtab());
                curtab().tp_curwin.set(old_tp_curwin);
                use_tabpage(cs.cs_curtab.borrow());
            } else {
                goto_tabpage_tp(cs.cs_curtab.opt(), false, false);
            }
        }
        ctx_restore_curwin(cs, None);
    } else if cs.cs_ctxwin_idx >= 0 {
        let cwp = ctx_win_rest(cs);
        let fw = workspace_state().firstwin.get();
        ctx_restore_curwin(cs, fw.opt());
        entering_window(&curwin());
        if bt_prompt(Some(&crate::globals::curbuf())) {
            curbuf().b_prompt_insert.set(cs.cs_prompt_insert);
        }

        vars_clear(&cwp.w_vars().dv_hashtab);

        if curwin().w_topline.get() > curbuf().b_ml.ml_line_count.get() {
            curwin().w_topline.set(curbuf().b_ml.ml_line_count.get());
            curwin().w_topfill.set(0);
        }
    } else if cs.cs_mode == K_CTX_SWITCH_BUF {
        let saved_buf = &cs.cs_new_curbuf.br_buf;
        if curwin().handle == cs.cs_new_curwin
            && workspace_state().curbuf.get() != saved_buf
            && bufref_valid(Some(&cs.cs_new_curbuf))
            && saved_buf.b_ml.ml_mfp.borrow().is_some()
        {
            curbuf().b_nwindows.set(curbuf().b_nwindows.get() - (1));
            workspace_state().curbuf.set(saved_buf.clone());
            curwin().w_buffer.set(workspace_state().curbuf.get());
            curbuf().b_nwindows.set(curbuf().b_nwindows.get() + (1));
        }

        ctx_restore_curwin(cs, None);
    }

    if !cs.cs_same_win {
        edit_state().visual_global.active.set(cs.cs_visual_active);
    }
    if cs.cs_mode == K_CTX_SWITCH_BUF {
        check_cursor(&curwin());
        if edit_state().visual_global.active.get() {
            let mut vstart = edit_state().visual_global.start.get();
            check_pos(&curbuf(), &mut vstart);
            edit_state().visual_global.start.set(vstart);
        }
    }

    if (cs.cs_flags & K_CTX_NO_EVENTS) != 0 {
        unblock_autocmds();
    }
    ctx_dirs_restore(cs);
    if (cs.cs_flags & K_CTX_VALIDATE) != 0 {
        if let Some(wp) = win_find_by_handle(cs.cs_target_win)
            && !equalpos(cs.cs_target_old_pos, wp.w_cursor.get())
        {
            wp.w_redr_status.set(true);
        }
        check_cursor(&curwin());
        if edit_state().visual_global.active.get() {
            let mut vstart = edit_state().visual_global.start.get();
            check_pos(&curbuf(), &mut vstart);
            edit_state().visual_global.start.set(vstart);
        }
    }
    if cs.cs_mode == K_CTX_SWITCH_BUF && cs.cs_new_curwin != cs.cs_curwin {
        CTX_STATE.with(|st| {
            let depth = st.ctx_switch_depth.get();
            assert!(depth > 0);
            st.ctx_switch_depth.set(depth - 1);
            if depth - 1 == 0 {
                st.ctx_saved_curwin.set(0);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equalpos_compares_all_three_fields() {
        let a = CursorPos {
            lnum: 10,
            col: 5,
            coladd: 0,
        };
        let b = CursorPos {
            lnum: 10,
            col: 5,
            coladd: 0,
        };
        let c = CursorPos {
            lnum: 10,
            col: 5,
            coladd: 1,
        };
        assert!(equalpos(a, b));
        assert!(!equalpos(a, c));
    }
}
