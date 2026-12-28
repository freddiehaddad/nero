//! Key encoding for the child process of a terminal, ported from libghostty-vt 1.1.0
//! (`src/input/key_encode.zig`, `src/input/function_keys.zig` and `src/input/kitty.zig`).
//!
//! The port covers the events that `terminal_send_key()` creates: key presses that are not
//! composing, with the Shift, Ctrl, Alt and Super modifiers, some of which the text can consume.
//! It omits release and repeat events, lock and side modifiers, modifier keys and the keys that
//! Neovim never sends. Neovim always treats the macOS Option key as Alt
//! (`GHOSTTY_OPTION_AS_ALT_TRUE`), so that setting is fixed. Neovim never enables
//! win32-input-mode; Nero sends its key records (`win32.rs`) when a terminal opts in. While a
//! program requests modifyOtherKeys, the keys that xterm calls ordinary send xterm's bytes
//! (`modify_other_keys.rs`).
#![forbid(unsafe_code)]

use super::modify_other_keys;
use super::win32;

/// The keys that `convert_key()` produces, as libghostty-vt's `key.Key`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Key {
    Unidentified,
    Backspace,
    Tab,
    Enter,
    Escape,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    /// A numpad digit, `0..=9`.
    Numpad(u8),
    NumpadDecimal,
    NumpadDivide,
    NumpadMultiply,
    NumpadSubtract,
    NumpadAdd,
    NumpadEnter,
    NumpadComma,
    NumpadEqual,
    /// The keypad keys with Num Lock off: the arrows, PageUp, PageDown, Home, End, Insert, Delete
    /// and Begin, the key that types 5 with Num Lock on (#794).
    NumpadLeft,
    NumpadRight,
    NumpadUp,
    NumpadDown,
    NumpadPageUp,
    NumpadPageDown,
    NumpadHome,
    NumpadEnd,
    NumpadInsert,
    NumpadDelete,
    NumpadBegin,
    /// A function key, `1..=25`.
    F(u8),
}

impl Key {
    /// The codepoint of a printable key (`Key.codepoint`).
    fn codepoint(self) -> Option<u32> {
        let c = match self {
            Self::Tab => b'\t',
            Self::Numpad(d) if d <= 9 => b'0' + d,
            Self::NumpadDecimal => b'.',
            Self::NumpadDivide => b'/',
            Self::NumpadMultiply => b'*',
            Self::NumpadSubtract => b'-',
            Self::NumpadAdd => b'+',
            Self::NumpadEqual => b'=',
            _ => return None,
        };
        Some(u32::from(c))
    }
}

/// The modifiers of a key event. The bits are those of a Kitty modifier value, so a PC-style,
/// modifyOtherKeys or Kitty modifier parameter is one more than the bits.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Mods(u8);

impl Mods {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const SHIFT: Self = Self(1 << 0);
    pub(crate) const ALT: Self = Self(1 << 1);
    pub(crate) const CTRL: Self = Self(1 << 2);
    pub(crate) const SUPER: Self = Self(1 << 3);

    #[inline]
    pub(crate) const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[inline]
    pub(super) const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[inline]
    const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The modifier parameter of an escape sequence (`KittyMods.seqInt`).
    #[inline]
    fn param(self) -> u32 {
        1 + u32::from(self.0)
    }
}

impl std::ops::BitOr for Mods {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for Mods {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Kitty keyboard protocol flags other than "disambiguate" (1), which every nonzero value
/// implies.
const KITTY_REPORT_EVENTS: u8 = 1 << 1;
const KITTY_REPORT_ALTERNATES: u8 = 1 << 2;
const KITTY_REPORT_ALL: u8 = 1 << 3;
const KITTY_REPORT_ASSOCIATED: u8 = 1 << 4;

/// The xterm modifyOtherKeys state that the program selected with XTMODKEYS (`CSI > 4 ; Pv m`).
/// libghostty-vt keeps only whether state 2 is set. While a state is set, the keys that xterm
/// calls ordinary send xterm's bytes for it (`modify_other_keys.rs`, #789).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum ModifyOtherKeys {
    /// No request, or a reset.
    #[default]
    Unset,
    /// State 1.
    One,
    /// State 2.
    Two,
    /// State 3 (xterm patch 398): keys without modifiers also send escape sequences (#787).
    Three,
}

/// The terminal state that affects key encoding (`Options.fromTerminal`).
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Options {
    /// DEC mode 1 (DECCKM).
    pub(crate) cursor_key_application: bool,
    /// DEC mode 66 (DECNKM), also set by DECKPAM.
    pub(crate) keypad_key_application: bool,
    /// DEC mode 67 (DECBKM): Backspace sends BS instead of DEL.
    pub(crate) backarrow_key_mode: bool,
    /// DEC mode 1035.
    pub(crate) ignore_keypad_with_numlock: bool,
    /// DEC mode 1036.
    pub(crate) alt_esc_prefix: bool,
    /// The xterm modifyOtherKeys state.
    pub(crate) modify_other_keys: ModifyOtherKeys,
    /// The modifier mask of modifyOtherKeys (`CSI > 4 ; Pv : Pm m`), in X11 modifier state bits
    /// (#775).
    pub(crate) modify_other_keys_mask: u16,
    /// The Kitty keyboard flags of the active screen.
    pub(crate) kitty_flags: u8,
    /// Whether keys are sent as win32-input-mode key records. The caller decides, as
    /// libghostty-vt's `Options.fromTerminal` leaves it unset.
    pub(crate) win32_input: bool,
}

/// A key press (`key.KeyEvent`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeyEvent<'a> {
    pub(crate) key: Key,
    pub(crate) mods: Mods,
    /// The text that the key produces.
    pub(crate) utf8: &'a [u8],
    /// The codepoint of the key without Shift, or 0 if unknown.
    pub(crate) unshifted_codepoint: u32,
    /// The modifiers that the text already reflects, such as Shift for `A`.
    pub(crate) consumed_mods: Mods,
}

impl KeyEvent<'_> {
    /// The modifiers that the text does not reflect (`effectiveMods`). Without text, all are.
    #[inline]
    fn effective_mods(&self) -> Mods {
        if self.utf8.is_empty() {
            self.mods
        } else {
            self.mods.without(self.consumed_mods)
        }
    }
}

/// Appends the encoding of `event` to `out`; some events produce nothing (`encode`).
pub(crate) fn encode(out: &mut Vec<u8>, event: &KeyEvent<'_>, opts: &Options) {
    // Kitty flags win, as in Windows Terminal, which ignores win32-input-mode while a program uses
    // the Kitty keyboard protocol.
    if opts.kitty_flags != 0 {
        kitty(out, event, opts);
    } else if opts.win32_input {
        win32::encode(out, event);
    } else {
        legacy(out, event, opts);
    }
}

/// Kitty keyboard protocol encoding (`kitty`).
fn kitty(out: &mut Vec<u8>, event: &KeyEvent<'_>, opts: &Options) {
    let flags = opts.kitty_flags;
    let mods = event.mods;
    let binding_mods = event.effective_mods();

    let entry = kitty_entry(event.key).or_else(|| {
        // Otherwise use the unshifted codepoint of the key.
        (event.unshifted_codepoint > 0).then_some((event.unshifted_codepoint, b'u'))
    });

    // IME confirmation sends Enter with the committed text.
    if !event.utf8.is_empty()
        && matches!(event.key, Key::Enter | Key::Backspace)
        && !is_control_utf8(event.utf8)
    {
        if event.key != Key::Backspace {
            out.extend_from_slice(event.utf8);
        }
        return;
    }

    if flags & KITTY_REPORT_ALL == 0 {
        // Enter, Tab and Backspace send their legacy bytes, so that a shell stays usable after a
        // program that enabled the protocol crashes.
        if binding_mods.is_empty() {
            let byte = match event.key {
                Key::Enter => Some(b'\r'),
                Key::Tab => Some(b'\t'),
                Key::Backspace => Some(0x7f),
                _ => None,
            };
            if let Some(byte) = byte {
                out.push(byte);
                return;
            }
        }

        // Printable text without modifiers that it does not reflect is sent as is.
        if !event.utf8.is_empty()
            && binding_mods.is_empty()
            && std::str::from_utf8(event.utf8)
                .is_ok_and(|text| !text.chars().any(|c| is_control(u32::from(c))))
        {
            out.extend_from_slice(event.utf8);
            return;
        }
    }

    let Some((code, final_byte)) = entry else {
        // Text without a key, such as composed text, is sent as is.
        out.extend_from_slice(event.utf8);
        return;
    };

    let mut seq = KittySequence {
        key: code,
        final_byte,
        mods,
        press_event: flags & KITTY_REPORT_EVENTS != 0,
        alternates: [None, None],
        text: b"",
    };

    if flags & KITTY_REPORT_ALTERNATES != 0
        && !is_control(seq.key)
        && let Ok(text) = std::str::from_utf8(event.utf8)
    {
        let mut chars = text.chars();
        if let Some(cp1) = chars.next() {
            let cp1 = u32::from(cp1);
            // The shifted key.
            if cp1 != seq.key && mods.contains(Mods::SHIFT) {
                seq.alternates[0] = Some(cp1);
            }
            // The key of the base layout, if it differs from the key and the text.
            let has_cp2 = chars.next().is_some();
            if let Some(base) = event.key.codepoint()
                && base != seq.key
                && cp1 != base
                && !has_cp2
            {
                seq.alternates[1] = Some(base);
            }
        } else if let Some(base) = event.key.codepoint()
            && base != seq.key
        {
            seq.alternates[1] = Some(base);
        }
    }

    // Ctrl, Super and Alt (as the macOS Option key is Alt) prevent associated text.
    if flags & KITTY_REPORT_ASSOCIATED != 0
        && !mods.contains(Mods::ALT)
        && !mods.contains(Mods::CTRL)
        && !mods.contains(Mods::SUPER)
    {
        seq.text = event.utf8;
    }

    seq.encode(out);
}

/// The Kitty code and final byte of a key (`kitty.entries`).
fn kitty_entry(key: Key) -> Option<(u32, u8)> {
    Some(match key {
        Key::Escape => (27, b'u'),
        Key::Enter => (13, b'u'),
        Key::Tab => (9, b'u'),
        Key::Backspace => (127, b'u'),
        Key::Insert => (2, b'~'),
        Key::Delete => (3, b'~'),
        Key::ArrowLeft => (1, b'D'),
        Key::ArrowRight => (1, b'C'),
        Key::ArrowUp => (1, b'A'),
        Key::ArrowDown => (1, b'B'),
        Key::PageUp => (5, b'~'),
        Key::PageDown => (6, b'~'),
        Key::Home => (1, b'H'),
        Key::End => (1, b'F'),
        Key::F(1) => (1, b'P'),
        Key::F(2) => (1, b'Q'),
        Key::F(3) => (13, b'~'),
        Key::F(4) => (1, b'S'),
        Key::F(5) => (15, b'~'),
        Key::F(6) => (17, b'~'),
        Key::F(7) => (18, b'~'),
        Key::F(8) => (19, b'~'),
        Key::F(9) => (20, b'~'),
        Key::F(10) => (21, b'~'),
        Key::F(11) => (23, b'~'),
        Key::F(12) => (24, b'~'),
        Key::F(n @ 13..=25) => (57376 + u32::from(n - 13), b'u'),
        Key::Numpad(d @ 0..=9) => (57399 + u32::from(d), b'u'),
        Key::NumpadDecimal => (57409, b'u'),
        Key::NumpadDivide => (57410, b'u'),
        Key::NumpadMultiply => (57411, b'u'),
        Key::NumpadSubtract => (57412, b'u'),
        Key::NumpadAdd => (57413, b'u'),
        Key::NumpadEnter => (57414, b'u'),
        Key::NumpadEqual => (57415, b'u'),
        Key::NumpadLeft => (57417, b'u'),
        Key::NumpadRight => (57418, b'u'),
        Key::NumpadUp => (57419, b'u'),
        Key::NumpadDown => (57420, b'u'),
        Key::NumpadPageUp => (57421, b'u'),
        Key::NumpadPageDown => (57422, b'u'),
        Key::NumpadHome => (57423, b'u'),
        Key::NumpadEnd => (57424, b'u'),
        Key::NumpadInsert => (57425, b'u'),
        Key::NumpadDelete => (57426, b'u'),
        // The protocol gives Begin `CSI 1 E` or `CSI 57427 ~`, and kitty sends `CSI E`.
        // libghostty-vt's `CSI 57427 u` is neither, and fish reads it as a private-use character
        // (#794).
        Key::NumpadBegin => (1, b'E'),
        Key::Unidentified | Key::NumpadComma | Key::Numpad(_) | Key::F(_) => return None,
    })
}

/// `CSI key:shifted:base ; mods:event ; text final` (`KittySequence`).
struct KittySequence<'a> {
    key: u32,
    final_byte: u8,
    mods: Mods,
    /// Whether to report the event type, which is always a press.
    press_event: bool,
    /// The shifted key and the key of the base layout.
    alternates: [Option<u32>; 2],
    text: &'a [u8],
}

impl KittySequence<'_> {
    fn encode(&self, out: &mut Vec<u8>) {
        if self.final_byte == b'u' || self.final_byte == b'~' {
            self.encode_full(out);
        } else {
            self.encode_special(out);
        }
    }

    fn encode_full(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\x1b[");
        push_decimal(out, self.key);
        if let Some(shifted) = self.alternates[0] {
            out.push(b':');
            push_decimal(out, shifted);
        }
        if let Some(base) = self.alternates[1] {
            out.extend_from_slice(if self.alternates[0].is_none() {
                b"::"
            } else {
                b":"
            });
            push_decimal(out, base);
        }

        // The press event type is implied.
        let mods = self.mods.param();
        let emit_prior = mods > 1;
        if emit_prior {
            out.push(b';');
            push_decimal(out, mods);
        }

        if let Ok(text) = std::str::from_utf8(self.text) {
            let mut count = 0;
            for cp in text.chars().map(u32::from) {
                if is_control(cp) {
                    continue;
                }
                if count == 0 {
                    if !emit_prior {
                        out.push(b';');
                    }
                    out.push(b';');
                } else {
                    out.push(b':');
                }
                push_decimal(out, cp);
                count += 1;
            }
        }

        out.push(self.final_byte);
    }

    fn encode_special(&self, out: &mut Vec<u8>) {
        let mods = self.mods.param();
        if self.press_event {
            out.extend_from_slice(b"\x1b[1;");
            push_decimal(out, mods);
            out.extend_from_slice(b":1");
        } else if mods > 1 {
            out.extend_from_slice(b"\x1b[1;");
            push_decimal(out, mods);
        } else {
            out.extend_from_slice(b"\x1b[");
        }
        out.push(self.final_byte);
    }
}

/// Legacy encoding: traditional terminals, xterm's modifyOtherKeys and the "fixterms" CSI u
/// encoding (`legacy`). While the program requests modifyOtherKeys, ordinary keys send xterm's
/// bytes instead (#789).
fn legacy(out: &mut Vec<u8>, event: &KeyEvent<'_>, opts: &Options) {
    if modify_other_keys::encode(out, event, opts) {
        return;
    }

    let mods = event.mods;
    let binding_mods = event.effective_mods();

    if let Some(seq) = pc_style_function_key(event.key, mods, opts) {
        // With dead keys, Backspace, Enter and Escape act on the input method: Backspace sends
        // nothing, and Enter and Escape send the committed text.
        let ime_text = !event.utf8.is_empty()
            && matches!(event.key, Key::Backspace | Key::Enter | Key::Escape)
            && !is_control_utf8(event.utf8);
        if !ime_text {
            match unrequested_modified_key(event.key, mods) {
                Some(plain) => out.extend_from_slice(plain),
                // The parameter reports Super with the bit that xterm documents as Meta
                // (Super+Up is `CSI 1;9A`), as Neovim, kitty and Alacritty do; xterm itself
                // doesn't report Super. Without it, a program cannot tell Super+Up from Up (#796).
                None => seq.write(out, mods),
            }
            return;
        }
        if event.key == Key::Backspace {
            return;
        }
    }

    if let Some(byte) = ctrl_seq(event.key, event.utf8, event.unshifted_codepoint, mods) {
        // C0 bytes take an ESC prefix for Alt.
        if binding_mods.contains(Mods::ALT) {
            out.push(0x1b);
        }
        out.push(byte);
        return;
    }

    // Without text, only the ESC prefix of an unshifted codepoint remains.
    if event.utf8.is_empty() {
        legacy_alt_prefix(out, event, binding_mods);
        return;
    }

    // Ctrl with a character that is not a C0 byte uses fixterms' `CSI char ; mods u`.
    if mods.contains(Mods::CTRL)
        && let Some(mut c) = single_codepoint(event.utf8)
    {
        // CSI u carries only Shift, Alt and Ctrl.
        let mut csi_u_mods = mods.without(Mods::SUPER);
        // Kitty, unlike fixterms, sends a shifted letter in lowercase with Shift.
        if (u32::from(b'A')..=u32::from(b'Z')).contains(&c) && csi_u_mods.contains(Mods::SHIFT) {
            c += u32::from(b'a' - b'A');
        }
        // Shift that produced the character is not reported.
        if event.unshifted_codepoint != c {
            csi_u_mods = csi_u_mods.without(Mods::SHIFT);
        }
        out.extend_from_slice(b"\x1b[");
        push_decimal(out, c);
        out.push(b';');
        push_decimal(out, csi_u_mods.param());
        out.push(b'u');
        return;
    }

    if legacy_alt_prefix(out, event, binding_mods) {
        return;
    }

    // On macOS, Command (Super) with a key produces no text.
    if cfg!(target_os = "macos") && mods.contains(Mods::SUPER) {
        return;
    }

    out.extend_from_slice(event.utf8);
}

/// Writes the text of an Alt-modified key with an ESC prefix, and returns whether it did
/// (`legacyAltPrefix`). Alt counts only if the text does not reflect it. libghostty-vt sends the
/// text without Alt while mode 1036 is off; xterm then sends an ESC prefix unless `eightBitInput`
/// sets the eighth bit, which Nero doesn't implement, so Alt is never lost (#795).
fn legacy_alt_prefix(out: &mut Vec<u8>, event: &KeyEvent<'_>, binding_mods: Mods) -> bool {
    if !binding_mods.contains(Mods::ALT) {
        return false;
    }

    // A single byte is exactly the text to prefix, including shifted ASCII punctuation.
    if event.utf8.len() == 1 {
        out.push(0x1b);
        out.extend_from_slice(event.utf8);
        return true;
    }

    let mut buf = [0u8; 4];
    let encode = |cp: u32, buf: &mut [u8; 4]| -> Option<usize> {
        char::from_u32(cp).map(|c| c.encode_utf8(buf).len())
    };
    let value: &[u8] = if cfg!(target_os = "macos") && event.unshifted_codepoint > 0 {
        // Option may translate the text, so macOS uses the unshifted codepoint of the key.
        let Some(len) = encode(event.unshifted_codepoint, &mut buf) else {
            return false;
        };
        &buf[..len]
    } else if !event.utf8.is_empty() {
        event.utf8
    } else if event.unshifted_codepoint > 0 {
        let Some(len) = encode(event.unshifted_codepoint, &mut buf) else {
            return false;
        };
        &buf[..len]
    } else {
        return false;
    };

    out.push(0x1b);
    out.extend_from_slice(value);
    true
}

/// Whether an entry applies in normal mode, application mode or both.
#[derive(Clone, Copy)]
enum ModeReq {
    Any,
    Normal,
    Application,
}

#[derive(Clone, Copy)]
enum Seq {
    Fixed(&'static [u8]),
    /// The modifier parameter between a prefix and a suffix.
    Modified(&'static [u8], &'static [u8]),
}

impl Seq {
    fn write(self, out: &mut Vec<u8>, mods: Mods) {
        match self {
            Self::Fixed(seq) => out.extend_from_slice(seq),
            Self::Modified(prefix, suffix) => {
                out.extend_from_slice(prefix);
                push_decimal(out, mods.param());
                out.extend_from_slice(suffix);
            }
        }
    }
}

/// A PC-style function key entry (`function_keys.Entry`).
#[derive(Clone, Copy)]
struct Entry {
    /// The exact modifiers that the entry requires. No modifiers mean any modifiers if
    /// `mods_empty_is_any` is set, and none otherwise.
    mods: Mods,
    mods_empty_is_any: bool,
    /// Whether the entry is the 15 entries that `pcStyle()` creates, one per nonempty set of
    /// modifiers. As every nonempty value of `Mods` is one of them, it applies to any modifiers.
    pc_style: bool,
    cursor: ModeReq,
    keypad: ModeReq,
    seq: Seq,
    /// The sequence if DECBKM is set.
    seq_decbkm: Option<&'static [u8]>,
}

const fn fixed(seq: &'static [u8]) -> Entry {
    Entry {
        mods: Mods::NONE,
        mods_empty_is_any: true,
        pc_style: false,
        cursor: ModeReq::Any,
        keypad: ModeReq::Any,
        seq: Seq::Fixed(seq),
        seq_decbkm: None,
    }
}

const fn modified(mods: Mods, seq: &'static [u8]) -> Entry {
    Entry { mods, ..fixed(seq) }
}

const fn pc_style(prefix: &'static [u8], suffix: &'static [u8]) -> Entry {
    Entry {
        pc_style: true,
        seq: Seq::Modified(prefix, suffix),
        ..fixed(b"")
    }
}

const fn cursor_key(cursor: ModeReq, seq: &'static [u8]) -> Entry {
    Entry {
        cursor,
        ..fixed(seq)
    }
}

macro_rules! entries {
    ($($entry:expr),* $(,)?) => {{
        const ENTRIES: &[Entry] = &[$($entry),*];
        ENTRIES
    }};
}

/// The entries of a key whose cursor mode selects the unmodified sequence (`cursorKey`).
macro_rules! cursor_entries {
    ($final:literal, $normal:literal, $application:literal) => {
        entries![
            pc_style(b"\x1b[1;", $final),
            cursor_key(ModeReq::Normal, $normal),
            cursor_key(ModeReq::Application, $application),
        ]
    };
}

/// The entries of a key with one unmodified sequence.
macro_rules! tilde_entries {
    ($prefix:literal, $unmodified:literal) => {
        entries![pc_style($prefix, b"~"), fixed($unmodified)]
    };
}

/// The entries of a keypad key (`kpKeys`).
macro_rules! keypad_entries {
    ($application:literal, $suffix:literal, $normal:literal) => {
        entries![
            Entry {
                mods_empty_is_any: false,
                keypad: ModeReq::Application,
                ..fixed($application)
            },
            Entry {
                keypad: ModeReq::Application,
                ..pc_style(b"\x1bO", $suffix)
            },
            Entry {
                keypad: ModeReq::Normal,
                ..fixed($normal)
            },
        ]
    };
}

/// The PC-style function key entries of a key, in match order (`function_keys.keys`).
fn function_key_entries(key: Key) -> &'static [Entry] {
    const SHIFT: Mods = Mods::SHIFT;
    const ALT: Mods = Mods::ALT;
    const CTRL: Mods = Mods::CTRL;
    const SUPER: Mods = Mods::SUPER;
    const fn m(a: Mods, b: Mods) -> Mods {
        Mods(a.0 | b.0)
    }
    const fn m3(a: Mods, b: Mods, c: Mods) -> Mods {
        Mods(a.0 | b.0 | c.0)
    }
    const ALL: Mods = Mods(SHIFT.0 | ALT.0 | CTRL.0 | SUPER.0);

    match key {
        Key::ArrowUp => cursor_entries!(b"A", b"\x1b[A", b"\x1bOA"),
        Key::ArrowDown => cursor_entries!(b"B", b"\x1b[B", b"\x1bOB"),
        Key::ArrowRight => cursor_entries!(b"C", b"\x1b[C", b"\x1bOC"),
        Key::ArrowLeft => cursor_entries!(b"D", b"\x1b[D", b"\x1bOD"),
        Key::Home => cursor_entries!(b"H", b"\x1b[H", b"\x1bOH"),
        Key::End => cursor_entries!(b"F", b"\x1b[F", b"\x1bOF"),
        Key::Insert => tilde_entries!(b"\x1b[2;", b"\x1b[2~"),
        Key::Delete => tilde_entries!(b"\x1b[3;", b"\x1b[3~"),
        Key::PageUp => tilde_entries!(b"\x1b[5;", b"\x1b[5~"),
        Key::PageDown => tilde_entries!(b"\x1b[6;", b"\x1b[6~"),

        Key::F(1) => entries![pc_style(b"\x1b[1;", b"P"), fixed(b"\x1bOP")],
        Key::F(2) => entries![pc_style(b"\x1b[1;", b"Q"), fixed(b"\x1bOQ")],
        Key::F(3) => entries![pc_style(b"\x1b[13;", b"~"), fixed(b"\x1bOR")],
        Key::F(4) => entries![pc_style(b"\x1b[1;", b"S"), fixed(b"\x1bOS")],
        Key::F(5) => tilde_entries!(b"\x1b[15;", b"\x1b[15~"),
        Key::F(6) => tilde_entries!(b"\x1b[17;", b"\x1b[17~"),
        Key::F(7) => tilde_entries!(b"\x1b[18;", b"\x1b[18~"),
        Key::F(8) => tilde_entries!(b"\x1b[19;", b"\x1b[19~"),
        Key::F(9) => tilde_entries!(b"\x1b[20;", b"\x1b[20~"),
        Key::F(10) => tilde_entries!(b"\x1b[21;", b"\x1b[21~"),
        Key::F(11) => tilde_entries!(b"\x1b[23;", b"\x1b[23~"),
        Key::F(12) => tilde_entries!(b"\x1b[24;", b"\x1b[24~"),
        Key::F(13) => tilde_entries!(b"\x1b[25;", b"\x1b[25~"),
        Key::F(14) => tilde_entries!(b"\x1b[26;", b"\x1b[26~"),
        Key::F(15) => tilde_entries!(b"\x1b[28;", b"\x1b[28~"),
        Key::F(16) => tilde_entries!(b"\x1b[29;", b"\x1b[29~"),
        Key::F(17) => tilde_entries!(b"\x1b[31;", b"\x1b[31~"),
        Key::F(18) => tilde_entries!(b"\x1b[32;", b"\x1b[32~"),
        Key::F(19) => tilde_entries!(b"\x1b[33;", b"\x1b[33~"),
        Key::F(20) => tilde_entries!(b"\x1b[34;", b"\x1b[34~"),
        Key::F(21) => tilde_entries!(b"\x1b[42;", b"\x1b[42~"),
        Key::F(22) => tilde_entries!(b"\x1b[43;", b"\x1b[43~"),
        Key::F(23) => tilde_entries!(b"\x1b[44;", b"\x1b[44~"),
        Key::F(24) => tilde_entries!(b"\x1b[45;", b"\x1b[45~"),
        Key::F(25) => tilde_entries!(b"\x1b[46;", b"\x1b[46~"),

        Key::Numpad(0) => keypad_entries!(b"\x1bOp", b"p", b"0"),
        Key::Numpad(1) => keypad_entries!(b"\x1bOq", b"q", b"1"),
        Key::Numpad(2) => keypad_entries!(b"\x1bOr", b"r", b"2"),
        Key::Numpad(3) => keypad_entries!(b"\x1bOs", b"s", b"3"),
        Key::Numpad(4) => keypad_entries!(b"\x1bOt", b"t", b"4"),
        Key::Numpad(5) => keypad_entries!(b"\x1bOu", b"u", b"5"),
        Key::Numpad(6) => keypad_entries!(b"\x1bOv", b"v", b"6"),
        Key::Numpad(7) => keypad_entries!(b"\x1bOw", b"w", b"7"),
        Key::Numpad(8) => keypad_entries!(b"\x1bOx", b"x", b"8"),
        Key::Numpad(9) => keypad_entries!(b"\x1bOy", b"y", b"9"),
        Key::NumpadDecimal => keypad_entries!(b"\x1bOn", b"n", b"."),
        Key::NumpadDivide => keypad_entries!(b"\x1bOo", b"o", b"/"),
        Key::NumpadMultiply => keypad_entries!(b"\x1bOj", b"j", b"*"),
        Key::NumpadSubtract => keypad_entries!(b"\x1bOm", b"m", b"-"),
        Key::NumpadAdd => keypad_entries!(b"\x1bOk", b"k", b"+"),
        Key::NumpadEnter => keypad_entries!(b"\x1bOM", b"M", b"\r"),
        Key::NumpadUp => cursor_entries!(b"A", b"\x1b[A", b"\x1bOA"),
        Key::NumpadDown => cursor_entries!(b"B", b"\x1b[B", b"\x1bOB"),
        Key::NumpadRight => cursor_entries!(b"C", b"\x1b[C", b"\x1bOC"),
        Key::NumpadLeft => cursor_entries!(b"D", b"\x1b[D", b"\x1bOD"),
        Key::NumpadBegin => cursor_entries!(b"E", b"\x1b[E", b"\x1bOE"),
        Key::NumpadHome => cursor_entries!(b"H", b"\x1b[H", b"\x1bOH"),
        Key::NumpadEnd => cursor_entries!(b"F", b"\x1b[F", b"\x1bOF"),
        Key::NumpadInsert => tilde_entries!(b"\x1b[2;", b"\x1b[2~"),
        Key::NumpadDelete => tilde_entries!(b"\x1b[3;", b"\x1b[3~"),
        Key::NumpadPageUp => tilde_entries!(b"\x1b[5;", b"\x1b[5~"),
        Key::NumpadPageDown => tilde_entries!(b"\x1b[6;", b"\x1b[6~"),

        Key::Backspace => entries![
            modified(SHIFT, b"\x7f"),
            modified(ALT, b"\x1b\x7f"),
            modified(m(ALT, SHIFT), b"\x1b\x7f"),
            modified(m(CTRL, SHIFT), b"\x08"),
            modified(m(ALT, CTRL), b"\x1b\x08"),
            modified(m3(ALT, SHIFT, CTRL), b"\x1b\x08"),
            modified(SUPER, b"\x7f"),
            modified(m(SUPER, SHIFT), b"\x7f"),
            modified(m(ALT, SUPER), b"\x1b\x7f"),
            modified(m3(ALT, SUPER, SHIFT), b"\x1b\x7f"),
            modified(m(SUPER, CTRL), b"\x08"),
            modified(m3(SUPER, CTRL, SHIFT), b"\x08"),
            modified(m3(ALT, SUPER, CTRL), b"\x1b\x08"),
            modified(ALL, b"\x1b\x08"),
            Entry {
                seq_decbkm: Some(b"\x7f"),
                ..modified(CTRL, b"\x08")
            },
            Entry {
                seq_decbkm: Some(b"\x08"),
                ..fixed(b"\x7f")
            },
        ],

        Key::Tab => entries![
            modified(SHIFT, b"\x1b[Z"),
            modified(ALT, b"\x1b\t"),
            modified(m(ALT, SHIFT), b"\x1b[27;4;9~"),
            modified(CTRL, b"\x1b[27;5;9~"),
            modified(m(CTRL, SHIFT), b"\x1b[27;6;9~"),
            modified(m(ALT, CTRL), b"\x1b[27;7;9~"),
            modified(m3(ALT, CTRL, SHIFT), b"\x1b[27;8;9~"),
            modified(SUPER, b"\x1b[27;9;9~"),
            modified(m(SUPER, SHIFT), b"\x1b[27;10;9~"),
            modified(m(ALT, SUPER), b"\x1b[27;11;9~"),
            modified(m3(ALT, SUPER, SHIFT), b"\x1b[27;12;9~"),
            modified(m(SUPER, CTRL), b"\x1b[27;13;9~"),
            modified(m3(SUPER, CTRL, SHIFT), b"\x1b[27;14;9~"),
            modified(m3(ALT, SUPER, CTRL), b"\x1b[27;15;9~"),
            modified(ALL, b"\x1b[27;16;9~"),
            fixed(b"\t"),
        ],

        Key::Enter => entries![
            modified(SHIFT, b"\x1b[27;2;13~"),
            modified(ALT, b"\x1b\r"),
            modified(m(ALT, SHIFT), b"\x1b[27;4;13~"),
            modified(CTRL, b"\x1b[27;5;13~"),
            modified(m(CTRL, SHIFT), b"\x1b[27;6;13~"),
            modified(m(ALT, CTRL), b"\x1b[27;7;13~"),
            modified(m3(ALT, CTRL, SHIFT), b"\x1b[27;8;13~"),
            modified(SUPER, b"\x1b[27;9;13~"),
            modified(m(SUPER, SHIFT), b"\x1b[27;10;13~"),
            modified(m(ALT, SUPER), b"\x1b[27;11;13~"),
            modified(m3(ALT, SUPER, SHIFT), b"\x1b[27;12;13~"),
            modified(m(SUPER, CTRL), b"\x1b[27;13;13~"),
            modified(m3(SUPER, CTRL, SHIFT), b"\x1b[27;14;13~"),
            modified(m3(ALT, SUPER, CTRL), b"\x1b[27;15;13~"),
            modified(ALL, b"\x1b[27;16;13~"),
            fixed(b"\r"),
        ],

        Key::Escape => entries![
            modified(SHIFT, b"\x1b[27;2;27~"),
            modified(ALT, b"\x1b\x1b"),
            modified(m(ALT, SHIFT), b"\x1b[27;4;27~"),
            modified(CTRL, b"\x1b[27;5;27~"),
            modified(m(CTRL, SHIFT), b"\x1b[27;6;27~"),
            modified(m(ALT, CTRL), b"\x1b[27;7;27~"),
            modified(m3(ALT, CTRL, SHIFT), b"\x1b[27;8;27~"),
            modified(SUPER, b"\x1b[27;9;27~"),
            modified(m(SUPER, SHIFT), b"\x1b[27;10;27~"),
            modified(m(ALT, SUPER), b"\x1b[27;11;27~"),
            modified(m3(ALT, SUPER, SHIFT), b"\x1b[27;12;27~"),
            modified(m(SUPER, CTRL), b"\x1b[27;13;27~"),
            modified(m3(SUPER, CTRL, SHIFT), b"\x1b[27;14;27~"),
            modified(m3(ALT, SUPER, CTRL), b"\x1b[27;15;27~"),
            modified(ALL, b"\x1b[27;16;27~"),
            fixed(b"\x1b"),
        ],

        Key::Unidentified | Key::NumpadComma | Key::NumpadEqual | Key::Numpad(_) | Key::F(_) => &[],
    }
}

/// The bytes of Enter, Tab or Escape with Shift, Ctrl or Super while the program has requested
/// neither modifyOtherKeys nor Kitty flags, as `legacy()` encodes these keys with the function key
/// table only then. libghostty-vt sends modifyOtherKeys sequences for these keys without a
/// request, which shells type as text and Windows consoles drop; Nero sends what Neovim 0.13.0
/// sent (#657). Super is dropped and Alt is an ESC prefix, except that Tab with Shift is a backtab
/// with Alt and Ctrl as its parameter. Without Shift, Ctrl and Super, the function key table
/// already gives these bytes.
fn unrequested_modified_key(key: Key, mods: Mods) -> Option<&'static [u8]> {
    if mods.without(Mods::ALT).is_empty() {
        return None;
    }
    let alt = mods.contains(Mods::ALT);
    let seq: &'static [u8] = match key {
        Key::Enter if alt => b"\x1b\r",
        Key::Enter => b"\r",
        Key::Escape if alt => b"\x1b\x1b",
        Key::Escape => b"\x1b",
        Key::Tab if !mods.contains(Mods::SHIFT) => {
            if alt {
                b"\x1b\t"
            } else {
                b"\t"
            }
        }
        Key::Tab => match (alt, mods.contains(Mods::CTRL)) {
            (false, false) => b"\x1b[Z",
            (true, false) => b"\x1b[1;4Z",
            (false, true) => b"\x1b[1;6Z",
            (true, true) => b"\x1b[1;8Z",
        },
        _ => return None,
    };
    Some(seq)
}

/// The xterm PC-style function key sequence of a key, if any (`pcStyleFunctionKey`).
fn pc_style_function_key(key: Key, mods: Mods, opts: &Options) -> Option<Seq> {
    // With mode 1035, the keypad is always numeric.
    let keypad_key_application = !opts.ignore_keypad_with_numlock && opts.keypad_key_application;
    let mode_matches = |req: ModeReq, application: bool| match req {
        ModeReq::Any => true,
        ModeReq::Normal => !application,
        ModeReq::Application => application,
    };

    for entry in function_key_entries(key) {
        if !mode_matches(entry.cursor, opts.cursor_key_application)
            || !mode_matches(entry.keypad, keypad_key_application)
        {
            continue;
        }
        if entry.pc_style {
            if mods.is_empty() {
                continue;
            }
        } else if entry.mods.is_empty() {
            if !mods.is_empty() && !entry.mods_empty_is_any {
                continue;
            }
        } else if entry.mods != mods {
            continue;
        }

        if opts.backarrow_key_mode
            && let Some(seq) = entry.seq_decbkm
        {
            return Some(Seq::Fixed(seq));
        }
        return Some(entry.seq);
    }

    None
}

/// The C0 byte of a Ctrl-modified key, such as 0x03 for Ctrl+C, if it has one (`ctrlSeq`).
fn ctrl_seq(key: Key, utf8: &[u8], unshifted_codepoint: u32, mods: Mods) -> Option<u8> {
    if !mods.contains(Mods::CTRL) {
        return None;
    }

    // Alt does not affect the byte; the caller adds its ESC prefix.
    let mut unset_mods = mods.without(Mods::ALT);

    let mut c = if utf8.len() == 1 {
        utf8[0]
    } else {
        // A key that maps to a byte, such as a numpad digit, without its text. Only Ctrl alone
        // maps it, as the layout that Shift would apply is unknown.
        let byte = key.codepoint().and_then(|cp| u8::try_from(cp).ok())?;
        if unset_mods != Mods::CTRL {
            return None;
        }
        byte
    };

    // Shift does not prevent a C0 byte outside the letters, such as Ctrl+Shift+- for Ctrl+_.
    // fixterms keeps it for `@`.
    if unset_mods.contains(Mods::SHIFT) && !c.is_ascii_uppercase() && c != b'@' {
        unset_mods = unset_mods.without(Mods::SHIFT);
    }

    // An uppercase letter (from Caps Lock) uses the unshifted codepoint.
    if c.is_ascii_uppercase()
        && unshifted_codepoint > 0
        && let Ok(byte) = u8::try_from(unshifted_codepoint)
    {
        c = byte;
    }

    if unset_mods != Mods::CTRL {
        return None;
    }

    // Kitty's table. fixterms encodes Ctrl+i, Ctrl+m and Ctrl+[ as CSI u.
    Some(match c {
        b' ' | b'2' | b'@' => 0,
        b'/' | b'7' | b'_' => 31,
        b'0' => 48,
        b'1' => 49,
        b'3' => 27,
        b'4' | b'\\' => 28,
        b'5' | b']' => 29,
        b'6' | b'^' | b'~' => 30,
        b'8' | b'?' => 127,
        b'9' => 57,
        b'a'..=b'z' if c != b'i' && c != b'm' => c - b'a' + 1,
        _ => return None,
    })
}

/// Whether a codepoint is an ASCII control character (`isControl`).
#[inline]
fn is_control(cp: u32) -> bool {
    cp < 0x20 || cp == 0x7f
}

/// Whether text is one ASCII control character (`isControlUtf8`).
#[inline]
pub(super) fn is_control_utf8(text: &[u8]) -> bool {
    text.len() == 1 && is_control(u32::from(text[0]))
}

/// The codepoint of text that is exactly one valid UTF-8 codepoint.
pub(super) fn single_codepoint(text: &[u8]) -> Option<u32> {
    let mut chars = std::str::from_utf8(text).ok()?.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(u32::from(c))
}

pub(super) fn push_decimal(out: &mut Vec<u8>, mut n: u32) {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[i..]);
}

#[cfg(test)]
mod tests {
    //! The applicable tests of libghostty-vt 1.1.0 `src/input/key_encode.zig`: key presses
    //! without composing, lock or side modifiers, or a macOS Option key that is not Alt. The
    //! "win32: ..." tests are in `win32.rs`, except for the Kitty precedence test. Keys that Nero
    //! never sends, such as `key_a`, are `Unidentified`, where the physical key does not change
    //! the legacy or Kitty result.
    use super::*;

    const NONE: Mods = Mods::NONE;
    const SHIFT: Mods = Mods::SHIFT;
    const ALT: Mods = Mods::ALT;
    const CTRL: Mods = Mods::CTRL;
    #[cfg(target_os = "macos")]
    const SUPER: Mods = Mods::SUPER;

    const DISAMBIGUATE: u8 = 1;
    const ALL_FLAGS: u8 = DISAMBIGUATE
        | KITTY_REPORT_EVENTS
        | KITTY_REPORT_ALTERNATES
        | KITTY_REPORT_ALL
        | KITTY_REPORT_ASSOCIATED;

    fn enc(key: Key, mods: Mods, utf8: &str, unshifted_codepoint: u32, opts: Options) -> String {
        enc_consumed(key, mods, NONE, utf8, unshifted_codepoint, opts)
    }

    fn enc_consumed(
        key: Key,
        mods: Mods,
        consumed_mods: Mods,
        utf8: &str,
        unshifted_codepoint: u32,
        opts: Options,
    ) -> String {
        let mut out = Vec::new();
        let event = KeyEvent {
            key,
            mods,
            utf8: utf8.as_bytes(),
            unshifted_codepoint,
            consumed_mods,
        };
        encode(&mut out, &event, &opts);
        String::from_utf8(out).unwrap()
    }

    fn legacy_opts() -> Options {
        Options::default()
    }

    fn kitty_opts(kitty_flags: u8) -> Options {
        Options {
            kitty_flags,
            ..Options::default()
        }
    }

    fn seq(key: u32, final_byte: u8) -> KittySequence<'static> {
        KittySequence {
            key,
            final_byte,
            mods: NONE,
            press_event: false,
            alternates: [None, None],
            text: b"",
        }
    }

    fn seq_str(seq: &KittySequence<'_>) -> String {
        let mut out = Vec::new();
        seq.encode(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn kitty_sequence_backspace() {
        assert_eq!(seq_str(&seq(127, b'u')), "\x1b[127u");
        assert_eq!(
            seq_str(&KittySequence {
                mods: SHIFT,
                ..seq(127, b'u')
            }),
            "\x1b[127;2u"
        );
    }

    #[test]
    fn kitty_sequence_text() {
        assert_eq!(
            seq_str(&KittySequence {
                text: b"A",
                ..seq(127, b'u')
            }),
            "\x1b[127;;65u"
        );
        assert_eq!(
            seq_str(&KittySequence {
                mods: SHIFT,
                text: b"A",
                ..seq(127, b'u')
            }),
            "\x1b[127;2;65u"
        );
    }

    #[test]
    fn kitty_sequence_text_with_control_characters() {
        assert_eq!(
            seq_str(&KittySequence {
                text: b"\n",
                ..seq(127, b'u')
            }),
            "\x1b[127u"
        );
        assert_eq!(
            seq_str(&KittySequence {
                text: b"A\n",
                ..seq(127, b'u')
            }),
            "\x1b[127;;65u"
        );
    }

    #[test]
    fn kitty_sequence_special() {
        assert_eq!(seq_str(&seq(1, b'A')), "\x1b[A");
        assert_eq!(
            seq_str(&KittySequence {
                mods: SHIFT,
                ..seq(1, b'A')
            }),
            "\x1b[1;2A"
        );
        // "special mods and event" reports a release; a press reports event type 1.
        assert_eq!(
            seq_str(&KittySequence {
                mods: SHIFT,
                press_event: true,
                ..seq(1, b'A')
            }),
            "\x1b[1;2:1A"
        );
    }

    #[test]
    fn kitty_plain_text() {
        assert_eq!(
            enc(Key::Unidentified, NONE, "abcd", 0, kitty_opts(DISAMBIGUATE)),
            "abcd"
        );
    }

    #[test]
    fn kitty_enter_backspace_tab() {
        let opts = kitty_opts(DISAMBIGUATE);
        assert_eq!(enc(Key::Enter, NONE, "", 0, opts), "\r");
        assert_eq!(enc(Key::Backspace, NONE, "", 0, opts), "\x7f");
        // Kitty does not support DECBKM.
        let decbkm = Options {
            backarrow_key_mode: true,
            ..opts
        };
        assert_eq!(enc(Key::Backspace, NONE, "", 0, decbkm), "\x7f");
        assert_eq!(enc(Key::Tab, NONE, "", 0, opts), "\t");
    }

    #[test]
    fn kitty_modified_enter_backspace_tab_emit_csi_u() {
        let opts = kitty_opts(DISAMBIGUATE);
        assert_eq!(enc(Key::Backspace, SHIFT, "", 0, opts), "\x1b[127;2u");
        // Without text, a consumed modifier still counts.
        assert_eq!(
            enc_consumed(Key::Backspace, ALT, ALT, "", 0, opts),
            "\x1b[127;3u"
        );
        assert_eq!(enc(Key::Enter, SHIFT, "", 0, opts), "\x1b[13;2u");
        assert_eq!(enc(Key::Tab, SHIFT, "", 0, opts), "\x1b[9;2u");
        let alternates = kitty_opts(DISAMBIGUATE | KITTY_REPORT_ALTERNATES);
        assert_eq!(enc(Key::Tab, SHIFT, "", 0, alternates), "\x1b[9;2u");
    }

    #[test]
    fn kitty_enter_with_all_flags() {
        assert_eq!(
            enc(Key::Enter, NONE, "", 0, kitty_opts(ALL_FLAGS)),
            "\x1b[13u"
        );
    }

    #[test]
    fn kitty_delete() {
        assert_eq!(
            enc(Key::Delete, NONE, "\x7f", 0, kitty_opts(DISAMBIGUATE)),
            "\x1b[3~"
        );
    }

    #[test]
    fn kitty_composed_text_with_report_all() {
        assert_eq!(
            enc(Key::Unidentified, NONE, "\u{fb}", 0, kitty_opts(ALL_FLAGS)),
            "\u{fb}"
        );
    }

    #[test]
    fn kitty_shift_a_on_us_keyboard() {
        let opts = kitty_opts(DISAMBIGUATE | KITTY_REPORT_ALTERNATES);
        assert_eq!(
            enc(Key::Unidentified, SHIFT, "A", 97, opts),
            "\x1b[97:65;2u"
        );
    }

    // `terminal_send_key()` passes Shift as consumed for an uppercase letter in Kitty mode
    // (#545); not a libghostty-vt test.
    #[test]
    fn kitty_consumed_shift() {
        let shift_a =
            |flags| enc_consumed(Key::Unidentified, SHIFT, SHIFT, "A", 97, kitty_opts(flags));
        assert_eq!(shift_a(DISAMBIGUATE), "A");
        assert_eq!(shift_a(DISAMBIGUATE | KITTY_REPORT_EVENTS), "A");
        assert_eq!(shift_a(KITTY_REPORT_ALL), "\x1b[97;2u");
        assert_eq!(
            shift_a(KITTY_REPORT_ALL | KITTY_REPORT_ALTERNATES),
            "\x1b[97:65;2u"
        );
        assert_eq!(shift_a(ALL_FLAGS), "\x1b[97:65;2;65u");
        // A modifier that the text does not reflect still prevents plain text.
        assert_eq!(
            enc_consumed(
                Key::Unidentified,
                ALT | SHIFT,
                SHIFT,
                "A",
                97,
                kitty_opts(DISAMBIGUATE)
            ),
            "\x1b[97;4u"
        );
    }

    #[test]
    fn kitty_report_alternates_colon() {
        let opts = kitty_opts(
            DISAMBIGUATE | KITTY_REPORT_ALL | KITTY_REPORT_ALTERNATES | KITTY_REPORT_ASSOCIATED,
        );
        assert_eq!(
            enc(Key::Unidentified, SHIFT, ":", 0x3b, opts),
            "\x1b[59:58;2;58u"
        );
    }

    #[test]
    fn kitty_up_arrow_with_utf8() {
        assert_eq!(
            enc(Key::ArrowUp, NONE, "\x1e", 0, kitty_opts(DISAMBIGUATE)),
            "\x1b[A"
        );
    }

    #[test]
    fn kitty_report_associated_with_alt() {
        let opts = kitty_opts(
            DISAMBIGUATE | KITTY_REPORT_ALL | KITTY_REPORT_ALTERNATES | KITTY_REPORT_ASSOCIATED,
        );
        assert_eq!(
            enc(Key::Unidentified, ALT, "\u{2211}", 119, opts),
            "\x1b[119;3u"
        );
        assert_eq!(
            enc(Key::Unidentified, NONE, "\u{2211}", 119, opts),
            "\x1b[119;;8721u"
        );
    }

    #[test]
    fn kitty_report_associated() {
        let opts = kitty_opts(
            DISAMBIGUATE | KITTY_REPORT_ALL | KITTY_REPORT_ALTERNATES | KITTY_REPORT_ASSOCIATED,
        );
        assert_eq!(enc(Key::Unidentified, CTRL, "j", 106, opts), "\x1b[106;5u");
        assert_eq!(
            enc(Key::Unidentified, SHIFT, "J", 106, opts),
            "\x1b[106:74;2;74u"
        );
    }

    #[test]
    fn kitty_alternates_omit_control_characters() {
        let opts = kitty_opts(DISAMBIGUATE | KITTY_REPORT_ALTERNATES | KITTY_REPORT_ALL);
        assert_eq!(enc(Key::Delete, NONE, "\x7f", 0, opts), "\x1b[3~");
    }

    #[test]
    fn kitty_enter_and_backspace_with_utf8() {
        let opts = kitty_opts(DISAMBIGUATE | KITTY_REPORT_ALTERNATES | KITTY_REPORT_ALL);
        assert_eq!(enc(Key::Enter, NONE, "A", 0x0d, opts), "A");
        assert_eq!(
            enc(Key::Backspace, NONE, "A", 0x0d, kitty_opts(ALL_FLAGS)),
            ""
        );
    }

    #[test]
    fn kitty_keypad_number() {
        assert_eq!(
            enc(Key::Numpad(1), NONE, "1", 0, kitty_opts(ALL_FLAGS)),
            "\x1b[57400;;49u"
        );
    }

    #[test]
    fn kitty_backspace_decbkm_with_report_all() {
        let opts = kitty_opts(ALL_FLAGS);
        assert_eq!(enc(Key::Backspace, NONE, "", 0, opts), "\x1b[127u");
        let decbkm = Options {
            backarrow_key_mode: true,
            ..opts
        };
        assert_eq!(enc(Key::Backspace, NONE, "", 0, decbkm), "\x1b[127u");
    }

    #[test]
    fn legacy_function_keys_with_utf8() {
        assert_eq!(enc(Key::Backspace, NONE, "A", 0x0d, legacy_opts()), "");
        assert_eq!(enc(Key::Enter, NONE, "A", 0x0d, legacy_opts()), "A");
        assert_eq!(enc(Key::Escape, NONE, "A", 0x0d, legacy_opts()), "A");
    }

    #[test]
    fn legacy_alt_escape_with_modify_other_keys_2() {
        assert_eq!(enc(Key::Escape, ALT, "", 0, legacy_opts()), "\x1b\x1b");
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::Escape, ALT, "", 0, mok2), "\x1b[27;3;27~");
    }

    #[test]
    fn legacy_ctrl_shift_minus() {
        assert_eq!(
            enc(Key::Unidentified, CTRL | SHIFT, "_", 0, legacy_opts()),
            "\x1f"
        );
    }

    #[test]
    fn legacy_ctrl_alt_c() {
        assert_eq!(
            enc(Key::Unidentified, CTRL | ALT, "c", 0, legacy_opts()),
            "\x1b\x03"
        );
    }

    // Alt is an ESC prefix also while mode 1036 is off, as in xterm without `eightBitInput`
    // (#795).
    #[test]
    fn legacy_alt_prefix() {
        for alt_esc_prefix in [true, false] {
            let opts = Options {
                alt_esc_prefix,
                ..legacy_opts()
            };
            assert_eq!(enc(Key::Unidentified, ALT, "c", 0, opts), "\x1bc");
            // Only the unshifted codepoint.
            assert_eq!(
                enc(Key::Unidentified, ALT, "", u32::from('e'), opts),
                "\x1be"
            );
            for text in ["\u{e9}", "\u{151}", "\u{754c}", "\u{1f600}"] {
                let cp = u32::from(text.chars().next().unwrap());
                assert_eq!(
                    enc(Key::Unidentified, ALT, text, cp, opts),
                    format!("\x1b{text}")
                );
            }
            assert_eq!(
                enc(Key::Unidentified, ALT, "", 0x754c, opts),
                "\x1b\u{754c}"
            );
            assert_eq!(
                enc(Key::Unidentified, ALT, "\u{1f600}", 0, opts),
                "\x1b\u{1f600}"
            );
            assert_eq!(
                enc(Key::Unidentified, ALT, "\u{444}", 0, opts),
                "\x1b\u{444}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_alt_prefix_macos() {
        let opts = Options {
            alt_esc_prefix: true,
            ..legacy_opts()
        };
        assert_eq!(
            enc(Key::Unidentified, ALT, "\u{2248}", u32::from('c'), opts),
            "\x1bc"
        );
        assert_eq!(
            enc(Key::Unidentified, ALT | SHIFT, ">", u32::from('.'), opts),
            "\x1b>"
        );
    }

    #[test]
    fn legacy_ctrl_c_and_ctrl_space() {
        assert_eq!(enc(Key::Unidentified, CTRL, "c", 0, legacy_opts()), "\x03");
        assert_eq!(enc(Key::Unidentified, CTRL, " ", 0, legacy_opts()), "\x00");
    }

    #[test]
    fn legacy_ctrl_shift_backspace() {
        assert_eq!(
            enc(Key::Backspace, CTRL | SHIFT, "", 0, legacy_opts()),
            "\x08"
        );
        assert_eq!(
            enc(Key::Backspace, CTRL | ALT | SHIFT, "", 0, legacy_opts()),
            "\x1b\x08"
        );
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        // xterm's byte, BS for Ctrl (#789); libghostty-vt sends `CSI 27;8;127~`.
        assert_eq!(
            enc(Key::Backspace, CTRL | ALT | SHIFT, "", 0, mok2),
            "\x1b[27;8;8~"
        );
    }

    #[test]
    fn legacy_backspace_decbkm() {
        let decbkm = Options {
            backarrow_key_mode: true,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::Backspace, NONE, "", 0, legacy_opts()), "\x7f");
        assert_eq!(enc(Key::Backspace, CTRL, "", 0, legacy_opts()), "\x08");
        assert_eq!(enc(Key::Backspace, NONE, "", 0, decbkm), "\x08");
        assert_eq!(enc(Key::Backspace, CTRL, "", 0, decbkm), "\x7f");
        // With DEL as text.
        assert_eq!(
            enc(Key::Backspace, NONE, "\x7f", 0x08, legacy_opts()),
            "\x7f"
        );
        assert_eq!(enc(Key::Backspace, NONE, "\x7f", 0x08, decbkm), "\x08");
    }

    #[test]
    fn legacy_modify_other_keys_2() {
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        assert_eq!(
            enc_consumed(Key::Unidentified, CTRL | SHIFT, SHIFT, "H", 0, mok2),
            "\x1b[27;6;72~"
        );
        assert_eq!(enc(Key::Unidentified, CTRL, "p", 0, mok2), "\x1b[27;5;112~");
        assert_eq!(enc(Key::Unidentified, CTRL, "p", 0, legacy_opts()), "\x10");
        assert_eq!(enc(Key::Unidentified, ALT, "8", 0, mok2), "\x1b[27;3;56~");
    }

    #[test]
    fn legacy_fixterm_awkward_letters() {
        let opts = legacy_opts();
        assert_eq!(enc(Key::Unidentified, CTRL, "i", 0, opts), "\x1b[105;5u");
        assert_eq!(enc(Key::Unidentified, CTRL, "m", 0, opts), "\x1b[109;5u");
        assert_eq!(enc(Key::Unidentified, CTRL, "[", 0, opts), "\x1b[91;5u");
        assert_eq!(
            enc(Key::Unidentified, CTRL | SHIFT, "@", u32::from('2'), opts),
            "\x1b[64;5u"
        );
    }

    #[test]
    fn legacy_ctrl_shift_letter() {
        let opts = legacy_opts();
        assert_eq!(
            enc(Key::Unidentified, CTRL | SHIFT, "M", u32::from('m'), opts),
            "\x1b[109;6u"
        );
    }

    #[test]
    fn legacy_shift_function_key() {
        assert_eq!(
            enc_consumed(Key::ArrowUp, SHIFT, SHIFT, "", 0, legacy_opts()),
            "\x1b[1;2A"
        );
    }

    // Nero never passes a consumed Alt; not a libghostty-vt test.
    #[test]
    fn legacy_consumed_alt() {
        let opts = Options {
            alt_esc_prefix: true,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::Unidentified, ALT, "\u{e5}", 0, opts), "\x1b\u{e5}");
        assert_eq!(
            enc_consumed(Key::Unidentified, ALT, ALT, "\u{e5}", 0, opts),
            "\u{e5}"
        );
        assert_eq!(enc(Key::Unidentified, CTRL | ALT, "a", 0, opts), "\x1b\x01");
        assert_eq!(
            enc_consumed(Key::Unidentified, CTRL | ALT, ALT, "a", 0, opts),
            "\x01"
        );
    }

    #[test]
    fn legacy_keypad() {
        let app = Options {
            keypad_key_application: true,
            ..legacy_opts()
        };
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::NumpadEnter, NONE, "", 0, legacy_opts()), "\r");
        assert_eq!(enc(Key::Numpad(1), NONE, "1", 0, legacy_opts()), "1");
        assert_eq!(enc(Key::Numpad(1), CTRL, "1", 0, mok2), "1");
        let app_mok2 = Options {
            keypad_key_application: true,
            ..mok2
        };
        assert_eq!(enc(Key::Numpad(1), CTRL, "1", 0, app_mok2), "\x1bO5q");
        assert_eq!(enc(Key::Numpad(1), NONE, "1", 0, app), "\x1bOq");
        let numlock = Options {
            ignore_keypad_with_numlock: true,
            ..app
        };
        assert_eq!(enc(Key::Numpad(1), NONE, "1", 0, numlock), "1");
    }

    /// The keypad keys with Num Lock off send what the keys they stand for send, in either keypad
    /// mode (#794).
    #[test]
    fn legacy_keypad_navigation_keys() {
        let cursor = Options {
            cursor_key_application: true,
            ..legacy_opts()
        };
        let app = Options {
            keypad_key_application: true,
            ..legacy_opts()
        };
        #[rustfmt::skip]
        let cases = [
            (Key::NumpadUp, "\x1b[A", "\x1bOA", "\x1b[1;5A"),
            (Key::NumpadDown, "\x1b[B", "\x1bOB", "\x1b[1;5B"),
            (Key::NumpadRight, "\x1b[C", "\x1bOC", "\x1b[1;5C"),
            (Key::NumpadLeft, "\x1b[D", "\x1bOD", "\x1b[1;5D"),
            (Key::NumpadBegin, "\x1b[E", "\x1bOE", "\x1b[1;5E"),
            (Key::NumpadHome, "\x1b[H", "\x1bOH", "\x1b[1;5H"),
            (Key::NumpadEnd, "\x1b[F", "\x1bOF", "\x1b[1;5F"),
            (Key::NumpadInsert, "\x1b[2~", "\x1b[2~", "\x1b[2;5~"),
            (Key::NumpadDelete, "\x1b[3~", "\x1b[3~", "\x1b[3;5~"),
            (Key::NumpadPageUp, "\x1b[5~", "\x1b[5~", "\x1b[5;5~"),
            (Key::NumpadPageDown, "\x1b[6~", "\x1b[6~", "\x1b[6;5~"),
        ];
        for (key, normal, application, ctrl) in cases {
            assert_eq!(enc(key, NONE, "", 0, legacy_opts()), normal, "{key:?}");
            assert_eq!(enc(key, NONE, "", 0, app), normal, "{key:?}");
            assert_eq!(enc(key, NONE, "", 0, cursor), application, "{key:?}");
            assert_eq!(enc(key, CTRL, "", 0, legacy_opts()), ctrl, "{key:?}");
        }
    }

    /// Kitty codes of the keypad keys with Num Lock off. Begin is `CSI E`, as the protocol and
    /// kitty give it (#794).
    #[test]
    fn kitty_keypad_navigation_keys() {
        let opts = kitty_opts(DISAMBIGUATE);
        #[rustfmt::skip]
        let cases = [
            (Key::NumpadLeft, "\x1b[57417u", "\x1b[57417;5u"),
            (Key::NumpadRight, "\x1b[57418u", "\x1b[57418;5u"),
            (Key::NumpadUp, "\x1b[57419u", "\x1b[57419;5u"),
            (Key::NumpadDown, "\x1b[57420u", "\x1b[57420;5u"),
            (Key::NumpadPageUp, "\x1b[57421u", "\x1b[57421;5u"),
            (Key::NumpadPageDown, "\x1b[57422u", "\x1b[57422;5u"),
            (Key::NumpadHome, "\x1b[57423u", "\x1b[57423;5u"),
            (Key::NumpadEnd, "\x1b[57424u", "\x1b[57424;5u"),
            (Key::NumpadInsert, "\x1b[57425u", "\x1b[57425;5u"),
            (Key::NumpadDelete, "\x1b[57426u", "\x1b[57426;5u"),
            (Key::NumpadBegin, "\x1b[E", "\x1b[1;5E"),
        ];
        for (key, plain, ctrl) in cases {
            assert_eq!(enc(key, NONE, "", 0, opts), plain, "{key:?}");
            assert_eq!(enc(key, CTRL, "", 0, opts), ctrl, "{key:?}");
        }
        // Keypad Enter is a key of its own, unlike Enter.
        assert_eq!(enc(Key::NumpadEnter, NONE, "", 0, opts), "\x1b[57414u");
        assert_eq!(enc(Key::Enter, NONE, "", 0, opts), "\r");
    }

    #[test]
    fn legacy_f1_through_f5() {
        let opts = legacy_opts();
        assert_eq!(enc(Key::F(1), CTRL, "", 0, opts), "\x1b[1;5P");
        assert_eq!(enc(Key::F(2), CTRL, "", 0, opts), "\x1b[1;5Q");
        assert_eq!(enc(Key::F(3), CTRL, "", 0, opts), "\x1b[13;5~");
        assert_eq!(enc(Key::F(4), CTRL, "", 0, opts), "\x1b[1;5S");
        assert_eq!(enc(Key::F(5), CTRL, "", 0, opts), "\x1b[15;5~");
    }

    #[test]
    fn legacy_f13_through_f25() {
        let codes = [25, 26, 28, 29, 31, 32, 33, 34, 42, 43, 44, 45, 46];
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        for (n, code) in (13..=25).zip(codes) {
            assert_eq!(
                enc(Key::F(n), NONE, "", 0, legacy_opts()),
                format!("\x1b[{code}~")
            );
            assert_eq!(enc(Key::F(n), CTRL, "", 0, mok2), format!("\x1b[{code};5~"));
        }
    }

    #[test]
    fn legacy_shift_tab() {
        assert_eq!(enc(Key::Tab, SHIFT, "", 0, legacy_opts()), "\x1b[Z");
    }

    // Not a libghostty-vt test: until the program requests modifyOtherKeys or Kitty flags, Nero
    // sends Neovim 0.13.0's bytes for these keys instead of `CSI 27` sequences (#657).
    #[test]
    fn legacy_unrequested_modified_enter_tab_escape() {
        let sup = Mods::SUPER;
        #[rustfmt::skip]
        let cases: [(Mods, [&str; 3]); 10] = [
            (NONE, ["\r", "\t", "\x1b"]),
            (ALT, ["\x1b\r", "\x1b\t", "\x1b\x1b"]),
            (SHIFT, ["\r", "\x1b[Z", "\x1b"]),
            (CTRL, ["\r", "\t", "\x1b"]),
            (CTRL | SHIFT, ["\r", "\x1b[1;6Z", "\x1b"]),
            (ALT | SHIFT, ["\x1b\r", "\x1b[1;4Z", "\x1b\x1b"]),
            (ALT | CTRL, ["\x1b\r", "\x1b\t", "\x1b\x1b"]),
            (ALT | CTRL | SHIFT, ["\x1b\r", "\x1b[1;8Z", "\x1b\x1b"]),
            (sup, ["\r", "\t", "\x1b"]),
            (sup | SHIFT, ["\r", "\x1b[Z", "\x1b"]),
        ];
        let deckpam = Options {
            keypad_key_application: true,
            cursor_key_application: true,
            ..legacy_opts()
        };
        for (mods, expected) in cases {
            for opts in [legacy_opts(), deckpam] {
                for (key, want) in [Key::Enter, Key::Tab, Key::Escape]
                    .into_iter()
                    .zip(expected)
                {
                    assert_eq!(enc(key, mods, "", 0, opts), want, "{key:?} {mods:?}");
                }
            }
        }

        // A request selects xterm's sequences (#789).
        let mok1 = Options {
            modify_other_keys: ModifyOtherKeys::One,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::Enter, SHIFT, "", 0, mok1), "\x1b[27;2;13~");
        assert_eq!(enc(Key::Tab, CTRL, "", 0, mok1), "\x1b[27;5;9~");
        assert_eq!(enc(Key::Tab, CTRL | SHIFT, "", 0, mok1), "\x1b[27;6;9~");
        assert_eq!(enc(Key::Escape, CTRL, "", 0, mok1), "\x1b");
        assert_eq!(enc(Key::Tab, SHIFT, "", 0, mok1), "\x1b[Z");
        let mok2 = Options {
            modify_other_keys: ModifyOtherKeys::Two,
            ..legacy_opts()
        };
        assert_eq!(enc(Key::Enter, ALT, "", 0, mok2), "\x1b[27;3;13~");
        assert_eq!(enc(Key::Tab, SHIFT, "", 0, mok2), "\x1b[Z");
        assert_eq!(
            enc(Key::Enter, SHIFT, "", 0, kitty_opts(DISAMBIGUATE)),
            "\x1b[13;2u"
        );
        assert_eq!(
            enc(Key::Escape, NONE, "", 0, kitty_opts(DISAMBIGUATE)),
            "\x1b[27u"
        );
    }

    #[test]
    fn legacy_ctrl_non_ascii_letter() {
        assert_eq!(
            enc(Key::Unidentified, CTRL, "\u{151}", 337, legacy_opts()),
            "\x1b[337;5u"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_super_on_macos_with_text() {
        assert_eq!(enc(Key::Unidentified, SUPER, "b", 0, legacy_opts()), "");
        assert_eq!(
            enc(Key::Unidentified, SUPER | SHIFT, "B", 0, legacy_opts()),
            ""
        );
    }

    fn win32_opts() -> Options {
        Options {
            win32_input: true,
            ..Options::default()
        }
    }

    /// Every key that Nero sends, with text for a character key.
    fn all_keys() -> Vec<(Key, &'static str, u32)> {
        let mut keys: Vec<(Key, &'static str, u32)> = [
            Key::Backspace,
            Key::Tab,
            Key::Enter,
            Key::Escape,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Insert,
            Key::Delete,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
            Key::NumpadDecimal,
            Key::NumpadDivide,
            Key::NumpadMultiply,
            Key::NumpadSubtract,
            Key::NumpadAdd,
            Key::NumpadEnter,
            Key::NumpadComma,
            Key::NumpadEqual,
            Key::NumpadLeft,
            Key::NumpadRight,
            Key::NumpadUp,
            Key::NumpadDown,
            Key::NumpadPageUp,
            Key::NumpadPageDown,
            Key::NumpadHome,
            Key::NumpadEnd,
            Key::NumpadInsert,
            Key::NumpadDelete,
            Key::NumpadBegin,
        ]
        .into_iter()
        .map(|key| (key, "", key.codepoint().unwrap_or(0)))
        .collect();
        keys.extend((0..=9).map(|d| (Key::Numpad(d), "", u32::from(b'0' + d))));
        keys.extend((1..=25).map(|n| (Key::F(n), "", 0)));
        keys.extend(
            [
                "a", "A", "1", "!", "?", " ", "\x01", "\x1f", "\x7f", "\u{e4}",
            ]
            .map(|text| (Key::Unidentified, text, 0)),
        );
        keys
    }

    // win32: kitty flags take precedence
    #[test]
    fn win32_kitty_flags_take_precedence() {
        for flags in [DISAMBIGUATE, DISAMBIGUATE | KITTY_REPORT_EVENTS, ALL_FLAGS] {
            let kitty = kitty_opts(flags);
            let both = Options {
                win32_input: true,
                ..kitty
            };
            for (key, text, unshifted) in all_keys() {
                for mods in [NONE, CTRL, SHIFT | ALT] {
                    assert_eq!(
                        enc(key, mods, text, unshifted, both),
                        enc(key, mods, text, unshifted, kitty),
                        "{key:?} {text:?} {mods:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn win32_press_and_release() {
        // Each key is pressed and released at once.
        assert_eq!(
            enc(Key::Unidentified, NONE, "a", 0, win32_opts()),
            "\x1b[65;30;97;1;0;1_\x1b[65;30;97;0;0;1_"
        );
        assert_eq!(
            enc(Key::Enter, SHIFT, "", 0, win32_opts()),
            "\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_"
        );
        assert_eq!(
            enc(Key::Enter, CTRL, "", 0, win32_opts()),
            "\x1b[13;28;10;1;8;1_\x1b[13;28;10;0;8;1_"
        );
        assert_eq!(
            enc(Key::Tab, SHIFT, "", 0, win32_opts()),
            "\x1b[9;15;9;1;16;1_\x1b[9;15;9;0;16;1_"
        );
        assert_eq!(
            enc(Key::Escape, NONE, "", 0, win32_opts()),
            "\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_"
        );
        assert_eq!(
            enc(Key::F(5), NONE, "", 0, win32_opts()),
            "\x1b[116;63;0;1;0;1_\x1b[116;63;0;0;0;1_"
        );
        assert_eq!(
            enc(Key::ArrowLeft, CTRL, "", 0, win32_opts()),
            "\x1b[37;75;0;1;264;1_\x1b[37;75;0;0;264;1_"
        );
        // Alt drops the character from the release, as in Windows.
        assert_eq!(
            enc(Key::Unidentified, ALT, "a", 0, win32_opts()),
            "\x1b[65;30;97;1;2;1_\x1b[65;30;0;0;2;1_"
        );
    }

    #[test]
    fn win32_characters_take_their_us_key() {
        let cases = [
            ("A", NONE, "\x1b[65;30;65;1;16;1_\x1b[65;30;65;0;16;1_"),
            ("!", NONE, "\x1b[49;2;33;1;16;1_\x1b[49;2;33;0;16;1_"),
            ("?", NONE, "\x1b[191;53;63;1;16;1_\x1b[191;53;63;0;16;1_"),
            ("|", NONE, "\x1b[220;43;124;1;16;1_\x1b[220;43;124;0;16;1_"),
            (" ", NONE, "\x1b[32;57;32;1;0;1_\x1b[32;57;32;0;0;1_"),
            ("1", ALT, "\x1b[49;2;49;1;2;1_\x1b[49;2;0;0;2;1_"),
            // Ctrl with a character that Vim keeps as a key with Ctrl.
            (" ", CTRL, "\x1b[32;57;32;1;8;1_\x1b[32;57;32;0;8;1_"),
            ("a", CTRL, "\x1b[65;30;1;1;8;1_\x1b[65;30;1;0;8;1_"),
            (
                "A",
                CTRL | SHIFT,
                "\x1b[65;30;1;1;24;1_\x1b[65;30;1;0;24;1_",
            ),
            ("1", CTRL, "\x1b[49;2;0;1;8;1_\x1b[49;2;0;0;8;1_"),
            (
                "A",
                ALT | SHIFT,
                "\x1b[65;30;65;1;18;1_\x1b[65;30;0;0;18;1_",
            ),
        ];
        for (text, mods, want) in cases {
            assert_eq!(
                enc(Key::Unidentified, mods, text, 0, win32_opts()),
                want,
                "{text:?} {mods:?}"
            );
        }
    }

    #[test]
    fn win32_control_characters() {
        // A control character is Ctrl with the key that Vim names it by.
        let cases = [
            ("\x01", NONE, "\x1b[65;30;1;1;8;1_\x1b[65;30;1;0;8;1_"),
            ("\x1a", NONE, "\x1b[90;44;26;1;8;1_\x1b[90;44;26;0;8;1_"),
            ("\x00", NONE, "\x1b[50;3;0;1;24;1_\x1b[50;3;0;0;24;1_"),
            ("\x1b", NONE, "\x1b[219;26;27;1;8;1_\x1b[219;26;27;0;8;1_"),
            ("\x1c", NONE, "\x1b[220;43;28;1;8;1_\x1b[220;43;28;0;8;1_"),
            ("\x1d", NONE, "\x1b[221;27;29;1;8;1_\x1b[221;27;29;0;8;1_"),
            ("\x1e", NONE, "\x1b[54;7;30;1;24;1_\x1b[54;7;30;0;24;1_"),
            ("\x1f", NONE, "\x1b[189;12;31;1;24;1_\x1b[189;12;31;0;24;1_"),
            ("\x7f", NONE, "\x1b[191;53;0;1;24;1_\x1b[191;53;0;0;24;1_"),
            ("\x01", ALT, "\x1b[65;30;0;1;10;1_\x1b[65;30;0;0;10;1_"),
            ("\x7f", ALT, "\x1b[191;53;0;1;26;1_\x1b[191;53;0;0;26;1_"),
        ];
        for (text, mods, want) in cases {
            assert_eq!(
                enc(Key::Unidentified, mods, text, 0, win32_opts()),
                want,
                "{text:?} {mods:?}"
            );
        }
    }

    #[test]
    fn win32_text_without_a_us_key() {
        // As in libghostty-vt, text with no key code is written as plain text.
        for text in ["\u{e4}", "\u{1f600}", "e\u{301}"] {
            assert_eq!(enc(Key::Unidentified, NONE, text, 0, win32_opts()), text);
            assert_eq!(enc(Key::Unidentified, ALT, text, 0, win32_opts()), text);
        }
        // A key that has no virtual key code sends nothing.
        assert_eq!(enc(Key::F(25), NONE, "", 0, win32_opts()), "");
    }

    #[test]
    fn ctrl_seq_conversions() {
        let c = u32::from('c');
        assert_eq!(ctrl_seq(Key::Unidentified, b"c", c, CTRL), Some(0x03));
        assert_eq!(ctrl_seq(Key::Unidentified, b"c", c, CTRL | ALT), Some(0x03));
        assert_eq!(ctrl_seq(Key::Unidentified, b"c", c, NONE), None);
        let minus = u32::from('-');
        assert_eq!(
            ctrl_seq(Key::Unidentified, b"_", minus, CTRL | SHIFT),
            Some(0x1f)
        );
        // Caps Lock.
        assert_eq!(ctrl_seq(Key::Unidentified, b"C", c, CTRL), Some(0x03));
        assert_eq!(ctrl_seq(Key::Unidentified, b"C", c, SHIFT), None);
        assert_eq!(ctrl_seq(Key::Unidentified, b"C", c, SHIFT | CTRL), None);
    }
}
