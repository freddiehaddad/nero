//! VTerm input byte stream parser (`src/nvim/vterm/parser.c`).
#![forbid(unsafe_code)]

use crate::vterm::keyboard::VTermStateFull;
use crate::vterm::mouse::{CSI_ARGS_MAX, CSI_LEADER_MAX, INTERMED_MAX, VTerm};
use crate::vterm::state::vterm_state_end_utf8_sequence;

pub type VTermTerminator = i32;

pub(crate) const VTERM_TERMINATOR_BEL: VTermTerminator = 0;
const VTERM_TERMINATOR_ST: VTermTerminator = 1;

pub(crate) const CSI_ARG_FLAG_MORE: i64 = (1u32 << 31) as i64;
pub(crate) const CSI_ARG_MISSING: i64 = ((1u32 << 31) - 1) as i64;
/// CSI parameter values saturate here, as in upstream's parser (a `u16` in libghostty-vt).
const CSI_ARG_VALUE_MAX: i64 = u16::MAX as i64;

pub(crate) const NORMAL: i32 = 0;
const CSI_LEADER: i32 = 1;
const CSI_ARGS: i32 = 2;
const CSI_INTERMED: i32 = 3;
/// A control sequence that doesn't fit ECMA-48's format, ignored up to its final byte (#778).
const CSI_IGNORE: i32 = 4;
const DCS_COMMAND: i32 = 5;
const OSC_COMMAND: i32 = 6;
const OSC: i32 = 7;
const DCS_VTERM: i32 = 8;
const APC: i32 = 9;
const PM: i32 = 10;
const SOS: i32 = 11;

#[derive(Clone, Copy)]
pub struct VTermStringFragment<'a> {
    bytes: &'a [u8],
    received: &'a [u8],
    prefix: &'a [u8],
    initial: bool,
    final_: bool,
    pub terminator: VTermTerminator,
}

impl<'a> VTermStringFragment<'a> {
    #[inline]
    pub const fn new(
        bytes: &'a [u8],
        initial: bool,
        final_: bool,
        terminator: VTermTerminator,
    ) -> Self {
        Self {
            bytes,
            received: bytes,
            prefix: &[],
            initial,
            final_,
            terminator,
        }
    }

    /// The fragment with `received`, the bytes read for it: its text, then the control, NUL or
    /// DEL after the text, which isn't part of it (#606).
    #[inline]
    pub const fn with_received(self, received: &'a [u8]) -> Self {
        Self { received, ..self }
    }

    /// The bytes of the string as received: the fragment's text, and the control, NUL or DEL
    /// after it, if any. `TermRequest` reports these (#606).
    #[inline]
    pub const fn received(&self) -> &'a [u8] {
        self.received
    }

    /// The fragment with `prefix`, the bytes between the introducer and the string as the
    /// program sent them, such as an OSC command's digits and `;` or a DCS command.
    #[inline]
    pub const fn with_prefix(self, prefix: &'a [u8]) -> Self {
        Self { prefix, ..self }
    }

    /// The bytes between the introducer and the string as received, in the initial fragment of
    /// an OSC or DCS string; empty otherwise.
    #[inline]
    pub const fn prefix(&self) -> &'a [u8] {
        self.prefix
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.bytes.len()
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    #[inline]
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }

    #[inline]
    pub const fn initial(&self) -> bool {
        self.initial
    }

    #[inline]
    pub const fn final_(&self) -> bool {
        self.final_
    }
}

pub type VTermBytesFn<T> = fn(bytes: &[u8], user: Option<&mut T>) -> i32;
pub type VTermCsiFn<T> =
    fn(leader: &[u8], args: &[i64], intermed: &[u8], command: u8, user: Option<&mut T>) -> i32;
pub type VTermOscFn<T> =
    fn(command: i32, frag: VTermStringFragment<'_>, user: Option<&mut T>) -> i32;
pub type VTermDcsFn<T> =
    fn(command: &[u8], frag: VTermStringFragment<'_>, user: Option<&mut T>) -> i32;
pub type VTermFragFn<T> = fn(frag: VTermStringFragment<'_>, user: Option<&mut T>) -> i32;
pub type VTermResizeFn<T> = fn(rows: i32, cols: i32, user: Option<&mut T>) -> i32;

pub struct VTermParserCallbacks {
    pub text: Option<VTermBytesFn<VTermStateFull>>,
    pub control: Option<fn(control: u8, user: Option<&mut VTermStateFull>) -> i32>,
    pub escape: Option<VTermBytesFn<VTermStateFull>>,
    pub csi: Option<VTermCsiFn<VTermStateFull>>,
    pub osc: Option<VTermOscFn<VTermStateFull>>,
    pub dcs: Option<VTermDcsFn<VTermStateFull>>,
    pub apc: Option<VTermFragFn<VTermStateFull>>,
    pub pm: Option<VTermFragFn<VTermStateFull>>,
    pub sos: Option<VTermFragFn<VTermStateFull>>,
    pub resize: Option<VTermResizeFn<VTermStateFull>>,
}

#[inline]
fn is_intermed(c: u8) -> bool {
    (0x20..=0x2f).contains(&c)
}

/// Whether `state` is in a string: the string states are numbered after all the others.
#[inline]
fn is_string_state(state: i32) -> bool {
    state >= OSC_COMMAND
}

/// Whether control `c` is part of the string being parsed: DEL is part of an OSC string, and NUL
/// and the C0 controls other than CAN, SUB and ESC are part of a DCS string's data, as in DEC's
/// parser and libghostty-vt (#620). After ESC, they aren't (#623).
#[inline]
fn is_string_control(vt: &VTerm, c: u8) -> bool {
    vt.parser.in_esc == 0
        && match vt.parser.state {
            OSC_COMMAND | OSC => c == 0x7f,
            DCS_VTERM => c < 0x20 && !matches!(c, 0x18 | 0x1a | 0x1b),
            _ => false,
        }
}

fn do_control(vt: &mut VTerm, control: u8) {
    end_utf8_sequence(vt);
    if let Some(callbacks) = vt.parser.callbacks
        && let Some(cb) = callbacks.control
    {
        cb(control, vt.state_mut_opt());
    }
}

/// Prints U+FFFD for a UTF-8 sequence that an earlier write left unfinished, before a control
/// character, an escape sequence or a string takes effect (#820); the decoder ends one that a
/// control cuts short within a write itself. The bytes the parser handles without passing them on
/// (ESC, CAN, SUB, and NUL and DEL unless they are passed on) don't move the cursor or change the
/// pen, so the U+FFFD is where libghostty-vt prints it: where the sequence was.
#[inline]
fn end_utf8_sequence(vt: &mut VTerm) {
    if let Some(state) = vt.state_mut_opt()
        && state.encoding_utf8.in_sequence()
    {
        vterm_state_end_utf8_sequence(state);
    }
}

fn do_csi(vt: &mut VTerm, command: u8) {
    end_utf8_sequence(vt);
    if let Some(callbacks) = vt.parser.callbacks
        && let Some(cb) = callbacks.csi
    {
        let leader = &vt.parser.csi.leader[..vt.parser.csi.leaderlen as usize];
        // A sequence with more than CSI_ARGS_MAX parameters is ignored.
        let Some(args) = vt.parser.csi.args.get(..vt.parser.csi.argi as usize) else {
            return;
        };
        let intermed = &vt.parser.intermed[..vt.parser.intermedlen as usize];
        cb(leader, args, intermed, command, vt.state.as_deref_mut());
    }
}

fn do_escape(vt: &mut VTerm, command: u8) {
    end_utf8_sequence(vt);
    let mut seq = [0u8; INTERMED_MAX + 1];
    let len = vt.parser.intermedlen as usize;
    seq[..len].copy_from_slice(&vt.parser.intermed[..len]);
    seq[len] = command;

    if let Some(callbacks) = vt.parser.callbacks
        && let Some(cb) = callbacks.escape
    {
        cb(&seq[..=len], vt.state_mut_opt());
    }
}

/// Delivers the string bytes `received`, of which the first `text_len` are text.
fn string_fragment(
    vt: &mut VTerm,
    received: &[u8],
    text_len: usize,
    final_: bool,
    terminator: VTermTerminator,
) {
    end_utf8_sequence(vt);
    let frag = VTermStringFragment::new(
        &received[..text_len],
        vt.parser.string_initial,
        final_,
        terminator,
    )
    .with_received(received);
    let callbacks = vt.parser.callbacks;
    let state = vt.state.as_deref_mut();

    match vt.parser.state {
        OSC => {
            if let Some(cbs) = callbacks
                && let Some(cb) = cbs.osc
            {
                let prefix: &[u8] = if frag.initial() {
                    &vt.parser.osc.prefix
                } else {
                    &[]
                };
                cb(vt.parser.osc.command, frag.with_prefix(prefix), state);
            }
        }
        DCS_VTERM => {
            if let Some(cbs) = callbacks
                && let Some(cb) = cbs.dcs
            {
                let cmdlen = vt.parser.dcs.commandlen as usize;
                let prefix: &[u8] = if frag.initial() {
                    &vt.parser.dcs.prefix
                } else {
                    &[]
                };
                cb(
                    &vt.parser.dcs.command[..cmdlen],
                    frag.with_prefix(prefix),
                    state,
                );
            }
        }
        APC => {
            if let Some(cbs) = callbacks
                && let Some(cb) = cbs.apc
            {
                cb(frag, state);
            }
        }
        PM => {
            if let Some(cbs) = callbacks
                && let Some(cb) = cbs.pm
            {
                cb(frag, state);
            }
        }
        SOS => {
            if let Some(cbs) = callbacks
                && let Some(cb) = cbs.sos
            {
                cb(frag, state);
            }
        }
        _ => return,
    }

    vt.parser.string_initial = false;
}

/// The end of a string's text when the byte at `pos` follows an ESC inside the string: the
/// string ends before the ESC, as in xterm and libghostty-vt (#623). The ESC is the byte before
/// `pos` unless it came in an earlier write, which already left it out.
fn text_end_before_esc(bytes: &[u8], start: usize, pos: usize) -> usize {
    if pos > start && bytes[pos - 1] == 0x1b {
        pos - 1
    } else {
        pos
    }
}

#[cfg(test)]
thread_local! {
    /// Makes `csi_whole()` leave every sequence to the byte-by-byte states, which a test compares
    /// it with.
    pub(crate) static CSI_WHOLE_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Parses and dispatches the control sequence that starts with the ESC at `pos`, followed by `[`,
/// when the whole sequence is in `bytes` and has only leader, parameter, intermediate and final
/// bytes, in that order. It leaves the parser as the byte-by-byte states in `vterm_input_write`
/// would, without their checks for each byte, and returns the position after the final byte.
/// Inside a string too: there, the states drop the string at the `[` and then parse the sequence
/// as they would outside one. Any other sequence returns none and changes nothing, for those
/// states to parse (#886).
#[inline]
fn csi_whole(vt: &mut VTerm, bytes: &[u8], pos: usize) -> Option<usize> {
    #[cfg(test)]
    if CSI_WHOLE_OFF.get() {
        return None;
    }
    let seq = bytes.get(pos + 2..)?;
    let leaders = seq
        .iter()
        .take_while(|c| (0x3c..=0x3f).contains(*c))
        .count();
    let params = leaders
        + seq[leaders..]
            .iter()
            .take_while(|c| (0x30..=0x3b).contains(*c))
            .count();
    let intermeds = params
        + seq[params..]
            .iter()
            .take_while(|&&c| is_intermed(c))
            .count();
    let command = *seq.get(intermeds)?;
    if !(0x40..=0x7e).contains(&command) {
        return None;
    }

    // ESC, then `[` as C1 CSI.
    let parser = &mut vt.parser;
    parser.in_esc = 0;
    parser.csi.leaderlen = 0;
    for &c in &seq[..leaders] {
        if (parser.csi.leaderlen as usize) < CSI_LEADER_MAX - 1 {
            parser.csi.leader[parser.csi.leaderlen as usize] = c;
            parser.csi.leaderlen += 1;
        }
    }
    parser.csi.leader[parser.csi.leaderlen as usize] = 0;
    parser.csi.argi = 0;
    parser.csi.args[0] = CSI_ARG_MISSING;
    for &c in &seq[leaders..params] {
        let argi = parser.csi.argi as usize;
        if c.is_ascii_digit() {
            if let Some(arg) = parser.csi.args.get_mut(argi) {
                let value = if *arg == CSI_ARG_MISSING { 0 } else { *arg };
                *arg = (value * 10 + i64::from(c - b'0')).min(CSI_ARG_VALUE_MAX);
            }
        } else if argi < CSI_ARGS_MAX {
            if c == b':' {
                parser.csi.args[argi] |= CSI_ARG_FLAG_MORE;
            }
            parser.csi.argi += 1;
            if let Some(next) = parser.csi.args.get_mut(argi + 1) {
                *next = CSI_ARG_MISSING;
            }
        }
    }
    parser.csi.argi += 1;
    parser.intermedlen = 0;
    parser.state = CSI_INTERMED;
    for &c in &seq[params..intermeds] {
        if (parser.intermedlen as usize) < INTERMED_MAX - 1 {
            parser.intermed[parser.intermedlen as usize] = c;
            parser.intermedlen += 1;
        }
    }
    parser.intermed[parser.intermedlen as usize] = 0;
    do_csi(vt, command);
    vt.parser.state = NORMAL;
    Some(pos + 2 + intermeds + 1)
}

pub fn vterm_input_write(vt: &mut VTerm, bytes: &[u8]) -> usize {
    let len = bytes.len();
    let mut pos: usize = 0;
    let mut string_start: Option<usize> = match vt.parser.state {
        OSC | DCS_VTERM | APC | PM | SOS => Some(0),
        _ => None,
    };

    while pos < len {
        let mut c = bytes[pos];
        let mut c1_allowed = (vt.mode() & 0x01) == 0;

        if (c == 0x00 || c == 0x7f) && !is_string_control(vt, c) {
            // NUL, DEL: not part of a string's text, but `TermRequest` reports them (#606). After
            // ESC, they aren't part of the string, which ends before the ESC (#623).
            let in_esc = vt.parser.in_esc != 0;
            match vt.parser.state {
                OSC_COMMAND if !in_esc => vt.parser.osc.prefix.push(c),
                DCS_COMMAND => vt.parser.dcs.prefix.push(c),
                state if is_string_state(state) => {
                    let start = string_start.unwrap_or(pos);
                    let (end, text_end) = if in_esc {
                        let end = text_end_before_esc(bytes, start, pos);
                        (end, end)
                    } else {
                        (pos + 1, pos)
                    };
                    string_fragment(
                        vt,
                        &bytes[start..end],
                        text_end - start,
                        false,
                        VTERM_TERMINATOR_ST,
                    );
                    string_start = Some(pos + 1);
                }
                _ => {}
            }
            if vt.parser.emit_nul {
                do_control(vt, c);
            }
            pos += 1;
            continue;
        }
        if c == 0x18 || c == 0x1a {
            // CAN, SUB
            vt.parser.in_esc = 0;
            vt.parser.state = NORMAL;
            string_start = None;
            if vt.parser.emit_nul {
                do_control(vt, c);
            }
            pos += 1;
            continue;
        } else if c == 0x1b {
            // ESC
            if bytes.get(pos + 1) == Some(&b'[')
                && let Some(next) = csi_whole(vt, bytes, pos)
            {
                string_start = None;
                pos = next;
                continue;
            }
            vt.parser.intermedlen = 0;
            if !is_string_state(vt.parser.state) {
                vt.parser.state = NORMAL;
            }
            vt.parser.in_esc = 1;
            pos += 1;
            continue;
        } else if c == 0x07 && matches!(vt.parser.state, OSC_COMMAND | OSC) {
            // BEL ends an OSC string, but no other string, as in xterm and libghostty-vt
            // (#621). In DCS, APC, PM and SOS it is a C0 control like the others.
            if vt.parser.in_esc != 0 {
                // So does ESC BEL, as in xterm: the string ends before the ESC, with the
                // terminator BEL, and the bell doesn't ring. Upstream ends the string at the
                // ESC, as it does any string that ESC cuts off, then rings the bell; Nero
                // discards those strings (#617, #626).
                vt.parser.in_esc = 0;
                if vt.parser.state == OSC {
                    let start = string_start.unwrap_or(pos);
                    let end = text_end_before_esc(bytes, start, pos);
                    string_fragment(
                        vt,
                        &bytes[start..end],
                        end - start,
                        true,
                        VTERM_TERMINATOR_BEL,
                    );
                    vt.parser.state = NORMAL;
                    string_start = None;
                    pos += 1;
                    continue;
                }
                // In the command, it is BEL.
            }
        } else if c < 0x20 && !is_string_control(vt, c) {
            // Other C0. Inside a string, or the command of an OSC or DCS string, a control isn't
            // executed, as in xterm, DEC's terminals and libghostty-vt (#606). It isn't part of
            // the text except in SOS and a DCS string's data (#620), but `TermRequest` reports
            // it. After ESC, it is executed as in an escape sequence, in SOS too (#623).
            let in_esc = vt.parser.in_esc != 0;
            match vt.parser.state {
                SOS if !in_esc => {}
                OSC_COMMAND if !in_esc => vt.parser.osc.prefix.push(c),
                DCS_COMMAND => vt.parser.dcs.prefix.push(c),
                state if is_string_state(state) => {
                    let start = string_start.unwrap_or(pos);
                    if in_esc {
                        let end = text_end_before_esc(bytes, start, pos);
                        string_fragment(
                            vt,
                            &bytes[start..end],
                            end - start,
                            false,
                            VTERM_TERMINATOR_ST,
                        );
                        do_control(vt, c);
                    } else {
                        string_fragment(
                            vt,
                            &bytes[start..=pos],
                            pos - start,
                            false,
                            VTERM_TERMINATOR_ST,
                        );
                    }
                    string_start = Some(pos + 1);
                }
                _ => do_control(vt, c),
            }
            pos += 1;
            continue;
        }

        let mut string_len = string_start.map_or(0, |start| pos.saturating_sub(start));

        if vt.parser.in_esc != 0 {
            if is_string_state(vt.parser.state) && (vt.parser.intermedlen != 0 || c != 0x5c) {
                // ESC ends a string unless it starts ST. The string is dropped, and the
                // byte after ESC starts an escape sequence as it does outside a string,
                // as in xterm's sos_table.
                string_start = None;
                vt.parser.state = NORMAL;
            }
            if vt.parser.intermedlen == 0 && (0x40..0x60).contains(&c) {
                c += 0x40;
                c1_allowed = true;
                string_len = string_len.saturating_sub(1);
                vt.parser.in_esc = 0;
            } else {
                string_start = None;
                vt.parser.state = NORMAL;
            }
        }

        'state_machine: {
            if vt.parser.state == CSI_LEADER {
                if (0x3c..=0x3f).contains(&c) {
                    if (vt.parser.csi.leaderlen as usize) < CSI_LEADER_MAX - 1 {
                        let idx = vt.parser.csi.leaderlen as usize;
                        vt.parser.csi.leader[idx] = c;
                        vt.parser.csi.leaderlen += 1;
                    }
                    break 'state_machine;
                }

                vt.parser.csi.leader[vt.parser.csi.leaderlen as usize] = 0;
                vt.parser.csi.argi = 0;
                vt.parser.csi.args[0] = CSI_ARG_MISSING;
                vt.parser.state = CSI_ARGS;
            }

            if vt.parser.state == CSI_ARGS {
                if c.is_ascii_digit() {
                    let argi = vt.parser.csi.argi as usize;
                    if let Some(arg) = vt.parser.csi.args.get_mut(argi) {
                        let value = if *arg == CSI_ARG_MISSING { 0 } else { *arg };
                        *arg = (value * 10 + i64::from(c - b'0')).min(CSI_ARG_VALUE_MAX);
                    }
                    break 'state_machine;
                }
                if c == b':' || c == b';' {
                    // After CSI_ARGS_MAX separators the index stops at CSI_ARGS_MAX, so the
                    // sequence ends up with more parameters than do_csi() accepts.
                    let argi = vt.parser.csi.argi as usize;
                    if argi < CSI_ARGS_MAX {
                        if c == b':' {
                            vt.parser.csi.args[argi] |= CSI_ARG_FLAG_MORE;
                        }
                        vt.parser.csi.argi += 1;
                        if let Some(next) = vt.parser.csi.args.get_mut(argi + 1) {
                            *next = CSI_ARG_MISSING;
                        }
                    }
                    break 'state_machine;
                }

                vt.parser.csi.argi += 1;
                vt.parser.intermedlen = 0;
                vt.parser.state = CSI_INTERMED;
            }

            if vt.parser.state == CSI_INTERMED {
                if is_intermed(c) {
                    if (vt.parser.intermedlen as usize) < INTERMED_MAX - 1 {
                        let idx = vt.parser.intermedlen as usize;
                        vt.parser.intermed[idx] = c;
                        vt.parser.intermedlen += 1;
                    }
                    break 'state_machine;
                } else if c == 0x1b {
                    // ESC in CSI cancels
                } else if (0x40..=0x7e).contains(&c) {
                    vt.parser.intermed[vt.parser.intermedlen as usize] = 0;
                    do_csi(vt, c);
                } else if (0x30..=0x3f).contains(&c) {
                    // A parameter byte here is `<`, `=`, `>` or `?` after the first byte of the
                    // parameters, which ECMA-48 5.4.2 d) reserves, or any parameter byte after an
                    // intermediate byte. The sequence is ignored up to its final byte, as in DEC's
                    // parser, xterm and libghostty-vt (#778). Tested after the final byte, which
                    // ends almost every sequence.
                    vt.parser.state = CSI_IGNORE;
                    break 'state_machine;
                } else if !c1_allowed {
                    // Only a byte from 0x80 to 0xFF gets here. With UTF-8 on it is part of a
                    // character, not a C1 control, and is ignored, as libghostty-vt ignores 0xA0
                    // to 0xFF (#783). Without an intermediate byte, this byte has just left
                    // CSI_ARGS, or CSI_LEADER through it; undo that, so the sequence reads as if
                    // the byte weren't there.
                    if vt.parser.intermedlen == 0 {
                        vt.parser.csi.argi -= 1;
                        vt.parser.state = if vt.parser.csi.argi == 0
                            && vt.parser.csi.args[0] == CSI_ARG_MISSING
                        {
                            CSI_LEADER
                        } else {
                            CSI_ARGS
                        };
                    }
                    break 'state_machine;
                }

                vt.parser.state = NORMAL;
                string_start = None;
                break 'state_machine;
            }

            if vt.parser.state == CSI_IGNORE {
                // Parameter and intermediate bytes, and with UTF-8 on bytes from 0x80 to 0xFF
                // (#783), are dropped; the final byte ends the sequence without dispatching it.
                // C0 controls were executed above.
                if !(0x20..=0x3f).contains(&c) && (c < 0x80 || c1_allowed) {
                    vt.parser.state = NORMAL;
                    string_start = None;
                }
                break 'state_machine;
            }

            if vt.parser.state == OSC_COMMAND {
                if c.is_ascii_digit() {
                    // Saturate so that an oversized number matches no command.
                    let command = vt.parser.osc.command.max(0);
                    vt.parser.osc.command = command
                        .saturating_mul(10)
                        .saturating_add(i32::from(c - b'0'));
                    vt.parser.osc.prefix.push(c);
                    break 'state_machine;
                }
                if c == b';' {
                    vt.parser.osc.prefix.push(c);
                    vt.parser.state = OSC;
                    string_start = Some(pos + 1);
                    break 'state_machine;
                }
                // A number followed by anything but `;` or the terminator isn't a command,
                // as in xterm and libghostty-vt (#627).
                if c != 0x07 && !(c1_allowed && c == 0x9c) {
                    vt.parser.osc.command = -1;
                }

                string_start = Some(pos);
                string_len = 0;
                vt.parser.state = OSC;
                // Fall through to string_state
            }

            if vt.parser.state == DCS_COMMAND {
                vt.parser.dcs.prefix.push(c);
                if (vt.parser.dcs.commandlen as usize) < CSI_LEADER_MAX {
                    let idx = vt.parser.dcs.commandlen as usize;
                    vt.parser.dcs.command[idx] = c;
                    vt.parser.dcs.commandlen += 1;
                }

                if (0x40..=0x7e).contains(&c) {
                    string_start = Some(pos + 1);
                    vt.parser.state = DCS_VTERM;
                }
                break 'state_machine;
            }

            match vt.parser.state {
                OSC | DCS_VTERM | APC | PM | SOS => {
                    // BEL ends only an OSC string (#621); in a DCS string's data it is text (#620).
                    if (c == 0x07 && vt.parser.state == OSC) || (c1_allowed && c == 0x9c) {
                        let start = string_start.unwrap_or(pos);
                        string_fragment(
                            vt,
                            &bytes[start..start + string_len],
                            string_len,
                            true,
                            if c == 0x07 {
                                VTERM_TERMINATOR_BEL
                            } else {
                                VTERM_TERMINATOR_ST
                            },
                        );
                        vt.parser.state = NORMAL;
                        string_start = None;
                    }
                }
                NORMAL => {
                    if vt.parser.in_esc != 0 {
                        if is_intermed(c) {
                            if (vt.parser.intermedlen as usize) < INTERMED_MAX - 1 {
                                let idx = vt.parser.intermedlen as usize;
                                vt.parser.intermed[idx] = c;
                                vt.parser.intermedlen += 1;
                            }
                        } else if (0x30..0x7f).contains(&c) {
                            do_escape(vt, c);
                            vt.parser.in_esc = 0;
                            vt.parser.state = NORMAL;
                            string_start = None;
                        }
                        break 'state_machine;
                    }
                    if c1_allowed && (0x80..0xa0).contains(&c) {
                        match c {
                            0x90 => {
                                // DCS
                                vt.parser.string_initial = true;
                                vt.parser.dcs.commandlen = 0;
                                vt.parser.dcs.prefix.clear();
                                vt.parser.state = DCS_COMMAND;
                                string_start = None;
                            }
                            0x98 => {
                                // SOS
                                vt.parser.string_initial = true;
                                vt.parser.state = SOS;
                                string_start = Some(pos + 1);
                            }
                            0x9b => {
                                // CSI
                                vt.parser.csi.leaderlen = 0;
                                vt.parser.state = CSI_LEADER;
                                string_start = None;
                            }
                            0x9d => {
                                // OSC
                                vt.parser.osc.command = -1;
                                vt.parser.osc.prefix.clear();
                                vt.parser.string_initial = true;
                                vt.parser.state = OSC_COMMAND;
                                string_start = None;
                            }
                            0x9e => {
                                // PM
                                vt.parser.string_initial = true;
                                vt.parser.state = PM;
                                string_start = Some(pos + 1);
                            }
                            0x9f => {
                                // APC
                                vt.parser.string_initial = true;
                                vt.parser.state = APC;
                                string_start = Some(pos + 1);
                            }
                            _ => {
                                do_control(vt, c);
                            }
                        }
                    } else {
                        let mut eaten: usize = 0;
                        if let Some(callbacks) = vt.parser.callbacks
                            && let Some(cb) = callbacks.text
                        {
                            eaten = cb(&bytes[pos..], vt.state_mut_opt()) as usize;
                            // After a single shift there is room for one character, which can be
                            // the U+FFFD of a sequence that the run's first byte ended. That byte
                            // is then decoded on its own, as libghostty-vt does after a U+FFFD,
                            // rather than skipped (#820). The single shift is used, and no
                            // sequence is pending, so this decodes at least one byte.
                            if eaten == 0 {
                                eaten = cb(&bytes[pos..], vt.state_mut_opt()) as usize;
                            }
                        }

                        if eaten == 0 {
                            eaten = 1;
                        }

                        pos += eaten - 1;
                    }
                }
                _ => {}
            }
        }

        pos += 1;
    }

    if let Some(start) = string_start {
        let mut string_len = pos.saturating_sub(start);
        if string_len > 0 {
            if vt.parser.in_esc != 0 {
                string_len -= 1;
            }
            string_fragment(
                vt,
                &bytes[start..start + string_len],
                string_len,
                false,
                VTERM_TERMINATOR_ST,
            );
        }
    }

    len
}

pub fn vterm_parser_set_callbacks(
    vt: &mut VTerm,
    callbacks: Option<&'static VTermParserCallbacks>,
) {
    vt.parser.callbacks = callbacks;
}
