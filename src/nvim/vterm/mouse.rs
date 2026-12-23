//! VTerm core and parser types (`src/nvim/vterm/mouse.c`, whose mouse encoding is replaced by
//! `mouse_encode.rs`).
#![forbid(unsafe_code)]

use crate::terminal::TermId;
use crate::vterm::keyboard::VTermStateFull;
use crate::vterm::vterm::VTermOutputCallback;

/// The most CSI parameters a sequence may have; the parser ignores a sequence with more. This
/// is the limit of upstream's parser (libghostty-vt's `MAX_PARAMS`).
pub(crate) const CSI_ARGS_MAX: usize = 24;
pub(crate) const CSI_LEADER_MAX: usize = 16;
pub(crate) const INTERMED_MAX: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VTermPos {
    pub row: i32,
    pub col: i32,
}

#[derive(Clone, Copy)]
pub struct VTermParserCsi {
    pub leaderlen: i32,
    pub leader: [u8; CSI_LEADER_MAX],
    pub argi: i32,
    pub args: [i64; CSI_ARGS_MAX],
}

impl VTermParserCsi {
    pub const fn new() -> Self {
        Self {
            leaderlen: 0,
            leader: [0; CSI_LEADER_MAX],
            argi: 0,
            args: [0; CSI_ARGS_MAX],
        }
    }
}

impl Default for VTermParserCsi {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Default)]
pub struct VTermParserOsc {
    pub command: i32,
    /// The bytes of the command as the program sent them: its digits and the `;` after them, if
    /// any. `TermRequest` reports them as received (#540).
    pub prefix: Vec<u8>,
}

impl VTermParserOsc {
    pub const fn new() -> Self {
        Self {
            command: 0,
            prefix: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct VTermParserDcs {
    pub commandlen: i32,
    pub command: [u8; CSI_LEADER_MAX],
    /// The bytes of the command as the program sent them: its parameters, intermediates and
    /// final byte, however many there are. `TermRequest` reports them as received (#619).
    pub prefix: Vec<u8>,
}

impl VTermParserDcs {
    pub const fn new() -> Self {
        Self {
            commandlen: 0,
            command: [0; CSI_LEADER_MAX],
            prefix: Vec::new(),
        }
    }
}

impl Default for VTermParserDcs {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct VTermParser {
    pub state: i32,
    pub in_esc: u8,
    pub intermedlen: i32,
    pub intermed: [u8; INTERMED_MAX],
    pub csi: VTermParserCsi,
    pub osc: VTermParserOsc,
    pub dcs: VTermParserDcs,
    pub callbacks: Option<&'static crate::vterm::parser::VTermParserCallbacks>,
    pub string_initial: bool,
    pub emit_nul: bool,
}

impl VTermParser {
    pub const fn new() -> Self {
        Self {
            state: 0,
            in_esc: 0,
            intermedlen: 0,
            intermed: [0; INTERMED_MAX],
            csi: VTermParserCsi::new(),
            osc: VTermParserOsc::new(),
            dcs: VTermParserDcs::new(),
            callbacks: None,
            string_initial: false,
            emit_nul: false,
        }
    }
}

impl Default for VTermParser {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
pub struct VTermOutput {
    pub mode: u32,
    pub outfunc: VTermOutputCallback,
    pub outdata: TermId,
}

impl VTermOutput {
    pub const fn new() -> Self {
        Self {
            mode: 0,
            outfunc: None,
            outdata: TermId::NULL,
        }
    }
}

pub trait VTermOut {
    fn vterm_out(&self) -> &std::cell::Cell<VTermOutput>;
}

impl VTermOut for std::cell::Cell<VTermOutput> {
    #[inline]
    fn vterm_out(&self) -> &std::cell::Cell<VTermOutput> {
        self
    }
}

pub struct VTerm {
    pub rows: i32,
    pub cols: i32,
    pub out: std::rc::Rc<std::cell::Cell<VTermOutput>>,
    pub parser: VTermParser,
    pub state: Option<Box<VTermStateFull>>,
}

impl VTermOut for VTerm {
    #[inline]
    fn vterm_out(&self) -> &std::cell::Cell<VTermOutput> {
        &self.out
    }
}

impl VTerm {
    pub fn new() -> Self {
        Self {
            rows: 0,
            cols: 0,
            out: std::rc::Rc::new(std::cell::Cell::new(VTermOutput::new())),
            parser: VTermParser::new(),
            state: None,
        }
    }

    #[inline]
    pub fn mode(&self) -> u32 {
        self.out.get().mode
    }

    #[inline]
    pub fn state_mut_opt(&mut self) -> Option<&mut VTermStateFull> {
        self.state.as_deref_mut()
    }

    #[inline]
    pub fn state_ref(&self) -> &VTermStateFull {
        self.state.as_deref().unwrap()
    }

    #[inline]
    pub fn state_mut(&mut self) -> &mut VTermStateFull {
        self.state.as_deref_mut().unwrap()
    }

    #[inline]
    pub fn screen_mut_opt(&mut self) -> Option<&mut crate::vterm::screen::VTermScreen> {
        self.state
            .as_deref_mut()
            .and_then(|s| s.screen.as_deref_mut())
    }

    #[inline]
    pub fn screen_ref(&self) -> &crate::vterm::screen::VTermScreen {
        self.state.as_deref().unwrap().screen.as_deref().unwrap()
    }

    #[inline]
    pub fn screen_mut(&mut self) -> &mut crate::vterm::screen::VTermScreen {
        self.state
            .as_deref_mut()
            .unwrap()
            .screen
            .as_deref_mut()
            .unwrap()
    }
}

impl Default for VTerm {
    fn default() -> Self {
        Self::new()
    }
}
