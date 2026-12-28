//! VTerm keyboard event encoding (`src/nvim/vterm/keyboard.c`).
#![forbid(unsafe_code)]

use crate::terminal::TermId;
pub use crate::vterm::encoding::VTermEncodingInstance;
use crate::vterm::key_encode::ModifyOtherKeys;
use crate::vterm::mouse::{VTerm, VTermOut, VTermOutput, VTermPos};
use crate::vterm::mouse_encode;
use crate::vterm::screen::VTermScreen;
use crate::vterm::vterm::vterm_push_output_ctrl_bytes;

pub(crate) const C1_CSI: u8 = 0x9b;

pub(crate) const BUFIDX_PRIMARY: usize = 0;
pub(crate) const BUFIDX_ALTSCREEN: usize = 1;

const MODE_ALT_SCREEN_BIT: u32 = 1 << 9;
const MODE_BRACKETPASTE_BIT: u32 = 1 << 13;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct VTermColor {
    pub bytes: [u8; 4],
}

#[derive(Clone, Copy, Default)]
pub struct VTermPen {
    pub fg: VTermColor,
    pub bg: VTermColor,
    /// The underline color (SGR 58), read through `ul_color()`.
    pub ul: VTermColor,
    pub uri: i32,
    pub flags: u32,
}

/// What DECSC saves for one screen: the items that VT510 and xterm list, as libghostty-vt's
/// `SavedCursor`. The cursor's visibility, blink and shape are not saved (#558).
#[derive(Clone, Copy)]
pub struct VTermStateSaved {
    pub pos: VTermPos,
    pub pen: VTermPen,
    pub protected_cell: u32,
    pub at_phantom: i32,
    pub origin: bool,
    pub encoding: [VTermEncodingInstance; 4],
    pub gl_set: i32,
    pub gr_set: i32,
    pub gsingle_set: i32,
}

#[derive(Clone, Copy, Default)]
pub struct VTermStateTmp {
    pub words: [u32; 3],
}

pub struct VTermStateSelection {
    pub callbacks: Option<&'static crate::vterm::state::VTermSelectionCallbacks>,
    pub buffer: Vec<u8>,
    /// The selections that the current OSC 52 string names, in the order given and each once, as
    /// a query's reply names them (#807).
    pub names: Vec<u8>,
}

/// How `CSI = flags ; mode u` combines its flags with the current Kitty keyboard flags.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum KittyFlagsSetMode {
    Set,
    Or,
    Not,
}

/// The Kitty keyboard flags of one screen, as libghostty-vt's `FlagStack`
/// (`src/terminal/kitty/key.zig`): a ring of eight entries. A push past the eighth entry evicts
/// the oldest, and a pop past the bottom wraps around to the top.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct VTermKeyEncodingStack {
    flags: [u8; Self::LEN],
    idx: u8,
}

impl VTermKeyEncodingStack {
    const LEN: usize = 8;

    /// The flags in effect.
    #[inline]
    pub(crate) fn current(&self) -> u8 {
        self.flags[usize::from(self.idx)]
    }

    pub(crate) fn set(&mut self, mode: KittyFlagsSetMode, flags: u8) {
        let cur = &mut self.flags[usize::from(self.idx)];
        *cur = match mode {
            KittyFlagsSetMode::Set => flags,
            KittyFlagsSetMode::Or => *cur | flags,
            KittyFlagsSetMode::Not => *cur & !flags,
        };
    }

    pub(crate) fn push(&mut self, flags: u8) {
        self.idx = (self.idx + 1) % Self::LEN as u8;
        self.flags[usize::from(self.idx)] = flags;
    }

    /// Pops `n` entries; popping all eight or more clears the stack.
    pub(crate) fn pop(&mut self, n: usize) {
        if n >= Self::LEN {
            *self = Self::default();
            return;
        }
        for _ in 0..n {
            self.flags[usize::from(self.idx)] = 0;
            self.idx = (self.idx + Self::LEN as u8 - 1) % Self::LEN as u8;
        }
    }
}

pub struct VTermStateFull {
    pub out: std::rc::Rc<std::cell::Cell<VTermOutput>>,
    pub screen: Option<Box<VTermScreen>>,
    pub callbacks: Option<&'static crate::vterm::pen::VTermStateCallbacks>,
    pub fallbacks: Option<&'static crate::vterm::state::VTermStateFallbacks>,
    pub rows: i32,
    pub cols: i32,
    /// The width that the embedder last gave the terminal (`vterm_set_size`), which `cols` returns
    /// to when DECCOLM leaves 132-column mode (#644).
    pub requested_cols: i32,
    pub pos: VTermPos,
    pub at_phantom: i32,
    pub scrollregion_top: i32,
    pub scrollregion_bottom: i32,
    pub scrollregion_left: i32,
    pub scrollregion_right: i32,
    pub tabstops: Vec<u8>,
    pub lineinfos: std::rc::Rc<std::cell::RefCell<[Vec<crate::vterm::screen::VTermLineInfo>; 2]>>,
    /// The line info of the rows that the latest scroll at the top of the main screen moved off it.
    /// `scroll()` moves the line info before the screen pushes those rows into history, so it
    /// records their prompt marks (#756) and wraps (#765) here for the pushes.
    pub scrolled_lineinfo:
        std::rc::Rc<std::cell::RefCell<Vec<crate::vterm::screen::VTermLineInfo>>>,
    /// The mouse tracking mode and report format that the program selected.
    pub(crate) mouse_tracking: mouse_encode::Tracking,
    pub(crate) mouse_format: mouse_encode::Format,
    /// The DEC private modes that XTSAVE saved, which XTRESTORE restores (#550).
    pub(crate) saved_modes: crate::vterm::state::SavedModes,
    pub grapheme_buf: [u8; 32],
    /// The array that `on_text()` decodes into, kept between calls so that it isn't cleared for
    /// each run of text (#896); a call made while another has it uses a new one.
    pub(crate) text_codepoints: Option<Box<[u32; crate::vterm::state::TEXT_CODEPOINTS]>>,
    pub grapheme_len: usize,
    /// Whether a character of the last cluster printed was dropped because it didn't fit in a
    /// cell's text. Every later character of the cluster is dropped too, so the cell keeps the
    /// start of the cluster (#819).
    pub grapheme_truncated: bool,
    pub grapheme_last: u32,
    pub grapheme_state: i32,
    pub combine_width: i32,
    pub combine_pos: VTermPos,
    /// Whether the last cluster printed was not written, because it didn't fit before the right
    /// limit with autowrap off (#585).
    pub combine_unwritten: bool,
    pub mode: u32,
    pub encoding: [VTermEncodingInstance; 4],
    pub encoding_utf8: VTermEncodingInstance,
    pub gl_set: i32,
    pub gr_set: i32,
    pub gsingle_set: i32,
    pub pen: VTermPen,
    pub default_fg: VTermColor,
    pub default_bg: VTermColor,
    pub palette: crate::vterm::pen::VTermPalette,
    /// The text of an OSC 4, 10 to 19, 104 or 110 to 119 string that arrives in more than one
    /// fragment, up to one byte more than `MAX_PALETTE_STRING_LEN`.
    pub palette_string: Vec<u8>,
    /// The text of an XTGETTCAP request that arrives in more than one fragment, up to one byte
    /// more than `xtgettcap::MAX_REQUEST_LEN`.
    pub termcap_request: Vec<u8>,
    /// The colors that OSC 10, 11 and 12 report (#770).
    pub dynamic_colors: crate::vterm::pen::DynamicColors,
    pub bold_is_highbright: i32,
    pub protected_cell: u32,
    /// Cursor shape that DECSCUSR 0, RIS and DECSTR select.
    pub default_cursor_shape: i32,
    /// Cursor blink that DECSCUSR 0, RIS and DECSTR select.
    pub default_cursor_blink: bool,
    /// Whether the cursor follows the defaults, i.e. the program has not selected another shape
    /// since the last reset or DECSCUSR 0.
    pub cursor_is_default: bool,
    /// The saved cursor of each screen, indexed by `bufidx()`: `None` until the program saves
    /// one, when DECRC restores the defaults (#557).
    pub saved: [Option<VTermStateSaved>; 2],
    /// The cursor of the screen that isn't active, where it was when the screens last switched:
    /// libghostty-vt keeps a cursor per screen, and a resize keeps that cursor's row (#653).
    pub inactive_pos: VTermPos,
    pub tmp: VTermStateTmp,
    pub selection: VTermStateSelection,
    /// The OSC 133 string being received (#689).
    pub semantic_prompt: crate::vterm::state::SemanticPromptString,
    /// What OSC 133 says the active screen's cursor writes: output, a prompt or input (#690).
    pub semantic_cursor: crate::vterm::state::SemanticCursor,
    /// The same for the screen that isn't active. Each screen keeps its own, as each
    /// libghostty-vt screen has a cursor; modes 47, 1047 and 1049 copy it when they switch (#690).
    pub inactive_semantic_cursor: crate::vterm::state::SemanticCursor,
    /// What the `redraw` option of the last OSC 133;A or N with a valid one said, which a resize
    /// uses to clear the prompt that the shell redraws, as libghostty-vt's
    /// `flags.shell_redraws_prompt` (#691).
    pub prompt_redraw: crate::vterm::screen::PromptRedraw,
    pub key_encoding_stacks: [VTermKeyEncodingStack; 2],
    /// The modifyOtherKeys state (`CSI > 4 ; Pv m`). libghostty-vt keeps only its
    /// `modify_other_keys_2` flag; Nero also keeps states 1 (#657) and 3 (#787).
    pub modify_other_keys: ModifyOtherKeys,
    /// The modifier mask of modifyOtherKeys (`CSI > 4 ; Pv : Pm m`), in X11 modifier state bits:
    /// a key with one modifier, which the mask has, sends no `CSI 27` sequence. libghostty-vt has
    /// none (#775).
    pub modify_other_keys_mask: u16,
    /// Whether the terminal may be visible, which the embedder sets. It belongs to the views of
    /// the terminal, so resets keep it, as libghostty-vt's `flags.visible` (#645).
    pub visible: bool,
}

impl VTermOut for VTermStateFull {
    #[inline]
    fn vterm_out(&self) -> &std::cell::Cell<VTermOutput> {
        &self.out
    }
}

impl VTermStateFull {
    #[inline]
    pub fn vt(&self) -> &std::cell::Cell<VTermOutput> {
        &self.out
    }

    #[inline]
    pub fn vt_mode(&self) -> u32 {
        self.out.get().mode
    }

    #[inline]
    pub fn set_outdata(&self, outdata: TermId) {
        let mut o = self.out.get();
        o.outdata = outdata;
        self.out.set(o);
    }

    #[inline]
    pub fn screen_opt(&mut self) -> Option<&mut VTermScreen> {
        self.screen.as_deref_mut()
    }

    #[inline]
    pub fn term_opt(&self) -> Option<TermId> {
        self.out.get().outdata.opt()
    }

    #[inline]
    pub fn bufidx(&self) -> usize {
        if (self.mode & MODE_ALT_SCREEN_BIT) != 0 {
            BUFIDX_ALTSCREEN
        } else {
            BUFIDX_PRIMARY
        }
    }

    #[inline]
    pub fn lineinfo_at(&self, row: usize) -> crate::vterm::screen::VTermLineInfo {
        self.lineinfos.borrow()[self.bufidx()][row]
    }

    #[inline]
    pub fn set_lineinfo_at(&self, row: usize, info: crate::vterm::screen::VTermLineInfo) {
        self.lineinfos.borrow_mut()[self.bufidx()][row] = info;
    }

    #[inline]
    pub fn with_lineinfo_mut<R>(
        &self,
        f: impl FnOnce(&mut [crate::vterm::screen::VTermLineInfo]) -> R,
    ) -> R {
        let idx = self.bufidx();
        let mut li = self.lineinfos.borrow_mut();
        f(&mut li[idx])
    }
}

pub fn vterm_keyboard_start_paste(vt: &mut VTerm) {
    if (vt.state_ref().mode & MODE_BRACKETPASTE_BIT) != 0 {
        vterm_push_output_ctrl_bytes(vt, C1_CSI, b"200~");
    }
}

pub fn vterm_keyboard_end_paste(vt: &mut VTerm) {
    if (vt.state_ref().mode & MODE_BRACKETPASTE_BIT) != 0 {
        vterm_push_output_ctrl_bytes(vt, C1_CSI, b"201~");
    }
}
