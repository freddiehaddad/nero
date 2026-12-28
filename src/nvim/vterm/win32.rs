//! Key records for win32-input-mode (DEC mode 9001), ported from libghostty-vt 1.1.0
//! (`src/input/win32.zig`, and `win32()` in `src/input/key_encode.zig`).
//!
//! Spec: <https://github.com/microsoft/terminal/blob/main/doc/specs/%234999%20-%20Improved%20keyboard%20handling%20in%20Conpty.md>
//!
//! Nero has no key data from Windows, so the port covers libghostty-vt's fallback path, which
//! builds a record from the key and its text with the tables of a US layout. It omits the virtual
//! key code, scan code and character that a caller can pass from Windows, lock and side
//! modifiers, modifier and lock keys, Pause, composing and the macOS Option key, which Nero always
//! treats as Alt.
//!
//! Nero names only the keys that `convert_key()` knows; a character key arrives as its text with
//! `Key::Unidentified`, for which libghostty-vt has no record. `encode()` finds the key that types
//! the character on a US layout with libghostty-vt's own table, which is a Nero extension.
#![forbid(unsafe_code)]

use std::io::Write;

use super::key_encode::{Key, KeyEvent, Mods};

/// A key's position, as libghostty-vt's `key.Key`: a key that Nero names, or a text key of a US
/// layout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Physical {
    Named(Key),
    /// `key_a` to `key_z`, by the lowercase letter.
    Letter(u8),
    /// `digit_0` to `digit_9`, by the digit.
    Digit(u8),
    Backquote,
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    Space,
}

/// A key press or release (`key.KeyEvent`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Event<'a> {
    /// Whether the key is pressed rather than released.
    pub(super) down: bool,
    pub(super) key: Physical,
    pub(super) mods: Mods,
    /// The modifiers that the text already reflects.
    pub(super) consumed_mods: Mods,
    pub(super) utf8: &'a [u8],
    /// The codepoint of the key without Shift, or 0 if unknown.
    pub(super) unshifted_codepoint: u32,
}

impl Event<'_> {
    /// The modifiers that the text does not reflect (`effectiveMods`).
    fn effective_mods(&self) -> Mods {
        if self.utf8.is_empty() {
            self.mods
        } else {
            self.mods.without(self.consumed_mods)
        }
    }
}

/// The `dwControlKeyState` bits of a key record.
const LEFT_ALT: u16 = 1 << 1;
const LEFT_CTRL: u16 = 1 << 3;
const SHIFT: u16 = 1 << 4;
const NUM_LOCK: u16 = 1 << 5;
const ENHANCED: u16 = 1 << 8;

/// A key record, without its repeat count, which is always 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Record {
    /// wVirtualKeyCode
    vk: u8,
    /// wVirtualScanCode, without the 0xE0 prefix of an extended key, which is the enhanced bit in
    /// `state`.
    sc: u8,
    /// The character, as a codepoint. A record carries one UTF-16 code unit, so the encoder splits
    /// a character outside the Basic Multilingual Plane into two records.
    ch: u32,
    down: bool,
    /// dwControlKeyState
    state: u16,
}

impl Record {
    /// The key record for a key event, or `None` for a key that has no virtual key code
    /// (`Record.fromEvent`).
    fn from_event(event: &Event<'_>) -> Option<Self> {
        let mods = event.mods;

        // The keypad's navigation keys are the keypad digit keys with Num Lock off, as Windows
        // reports them.
        let (physical, nav_key) =
            num_lock_off_digit_key(event.key).map_or((event.key, false), |digit| (digit, true));

        // A keypad digit key that typed its digit means Num Lock is on. Nero gets no lock state, so
        // this is the only way it is on.
        let nav_vk = num_lock_off_virtual_key(physical);
        let num_lock = nav_vk.is_some() && !nav_key && typed_num_lock_char(event, physical);

        // Every record carries the side of each held modifier. Nero doesn't know the side, so it
        // reports the left one.
        let mut state = 0;
        if mods.contains(Mods::SHIFT) {
            state |= SHIFT;
        }
        if mods.contains(Mods::CTRL) {
            state |= LEFT_CTRL;
        }
        if num_lock {
            state |= NUM_LOCK;
        }
        if mods.contains(Mods::ALT) {
            state |= LEFT_ALT;
        }

        // A keypad digit is a navigation key when Num Lock is off. libghostty-vt also makes it one,
        // and clears the Shift bit, when Shift is held with Num Lock on, which needs a lock state.
        let is_nav = nav_vk.is_some() && !num_lock;

        let vk = match nav_vk {
            Some(vk) if is_nav => vk,
            _ => virtual_key(physical, event.unshifted_codepoint),
        };
        if vk == 0 {
            return None;
        }

        // The 0xE0 prefix marks an extended key, as in libghostty-vt's table.
        let scan = scan_code(physical);
        if scan >> 8 == 0xE0 {
            state |= ENHANCED;
        }

        Some(Self {
            vk,
            sc: (scan & 0xFF) as u8,
            ch: record_char(event, physical, vk, is_nav),
            down: event.down,
            state,
        })
    }
}

/// Whether the event's text or unshifted codepoint is what this keypad key types with Num Lock
/// on. The decimal key types a comma on some layouts, so a comma counts too.
fn typed_num_lock_char(event: &Event<'_>, physical: Physical) -> bool {
    let Some(want) = num_lock_on_char(physical) else {
        return false;
    };
    [
        event.unshifted_codepoint,
        single_codepoint(event.utf8).unwrap_or(0),
    ]
    .into_iter()
    .any(|cp| cp == want || (want == u32::from(b'.') && cp == u32::from(b',')))
}

/// The character a keypad digit or decimal key types with Num Lock on.
fn num_lock_on_char(k: Physical) -> Option<u32> {
    match k {
        Physical::Named(Key::Numpad(d)) if d <= 9 => Some(u32::from(b'0' + d)),
        Physical::Named(Key::NumpadDecimal) => Some(u32::from(b'.')),
        _ => None,
    }
}

/// The codepoint of text that is exactly one codepoint, or `None`.
fn single_codepoint(utf8: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(utf8).ok()?;
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(u32::from(c)),
        _ => None,
    }
}

/// Whether the event's text is what its key typed, and so belongs in the key record
/// (`isKeyText`). Text that no single key typed is written to the host as it is, as Windows
/// Terminal does.
fn is_key_text(event: &Event<'_>) -> bool {
    let Some(cp) = single_codepoint(event.utf8) else {
        return false;
    };

    // Control characters belong to keys such as Enter and Backspace.
    if cp < 0x20 || cp == 0x7F {
        return true;
    }

    // Everything else must come from a key that types text.
    is_text_key(event.key)
}

/// The character in a key record for this event (`recordChar`).
fn record_char(event: &Event<'_>, physical: Physical, vk: u8, is_nav: bool) -> u32 {
    let mods = event.mods;
    let ctrl = mods.contains(Mods::CTRL);
    let alt = mods.contains(Mods::ALT);

    // A key released while Alt is held has no character.
    if !event.down && alt {
        return 0;
    }

    // A navigation key has no character, even if the event has text.
    if is_nav {
        return 0;
    }

    // The event's own text, unless Ctrl changed it.
    if !event.effective_mods().contains(Mods::CTRL)
        && is_key_text(event)
        && let Some(cp) = single_codepoint(event.utf8)
        && cp >= 0x20
        && cp != 0x7F
    {
        return cp;
    }

    // Ctrl with Alt types nothing on a layout without AltGr.
    if ctrl && alt {
        return 0;
    }
    if ctrl {
        return ctrl_char(
            vk,
            us_virtual_key(physical),
            event.unshifted_codepoint,
            mods.contains(Mods::SHIFT),
        );
    }

    match physical {
        Physical::Named(Key::Enter | Key::NumpadEnter) => u32::from(b'\r'),
        Physical::Named(Key::Tab) => u32::from(b'\t'),
        Physical::Named(Key::Backspace) => 0x08,
        Physical::Named(Key::Escape) => 0x1B,
        Physical::Named(Key::NumpadMultiply) => u32::from(b'*'),
        Physical::Named(Key::NumpadAdd) => u32::from(b'+'),
        Physical::Named(Key::NumpadSubtract) => u32::from(b'-'),
        Physical::Named(Key::NumpadDivide) => u32::from(b'/'),
        _ => num_lock_on_char(physical).unwrap_or_else(|| text_key_char(event, physical)),
    }
}

/// The character a text key types without Ctrl (`textKeyChar`). Without the event's text, it
/// comes from the unshifted codepoint, shifted as on a US layout.
fn text_key_char(event: &Event<'_>, physical: Physical) -> u32 {
    let Some(us) = us_layout_chars(physical) else {
        return 0;
    };
    let shift = event.mods.contains(Mods::SHIFT);

    let unshifted = event.unshifted_codepoint;
    if unshifted != 0 && unshifted != u32::from(us[0]) {
        // Another layout. Only ASCII letters can be shifted here.
        if !(0x20..=0xFFFF).contains(&unshifted) {
            return 0;
        }
        if let Ok(c) = u8::try_from(unshifted)
            && c.is_ascii_lowercase()
            && shift
        {
            return u32::from(c.to_ascii_uppercase());
        }
        return unshifted;
    }

    u32::from(if shift { us[1] } else { us[0] })
}

/// The character Ctrl makes with a key, as Windows gives it (`ctrlChar`). `vk` is the record's
/// virtual key code, `us_vk` is the code the same key has on a US layout, and `unshifted` is the
/// character the key types with no modifiers held.
///
/// Most Windows layouts give 0x1B, 0x1C and 0x1D for Ctrl with the keys where a US keyboard has
/// "[", "\" and "]", whatever those keys type, so they are chosen by `us_vk`.
fn ctrl_char(vk: u8, us_vk: u8, unshifted: u32, shift: bool) -> u32 {
    if vk.is_ascii_uppercase() {
        return u32::from(vk - 0x40);
    }
    match us_vk {
        0xDB => return if shift { 0 } else { 0x1B },        // [
        0xDC | 0xE2 => return if shift { 0 } else { 0x1C }, // \
        0xDD => return if shift { 0 } else { 0x1D },        // ]
        _ => {}
    }
    match vk {
        b'6' if shift => 0x1E, // ^
        // On US and German layouts, Ctrl+Shift with the key that types "-" gives 0x1F. A key can
        // have VK_OEM_MINUS only because of its US position while it types something else, and
        // then it gives nothing. An unknown character (zero) is treated as "-".
        0xBD if shift && (unshifted == u32::from(b'-') || unshifted == 0) => 0x1F, // _
        0x20 | 0x1B if !shift => u32::from(vk),                                    // Space, Escape
        0x0D if !shift => 0x0A,                                                    // Enter
        0x08 if !shift => 0x7F,                                                    // Backspace
        _ => 0,
    }
}

/// Whether a key types text of its own, rather than a function (`isTextKey`).
fn is_text_key(k: Physical) -> bool {
    us_layout_chars(k).is_some()
        || matches!(
            k,
            Physical::Named(
                Key::Numpad(_)
                    | Key::NumpadDecimal
                    | Key::NumpadDivide
                    | Key::NumpadMultiply
                    | Key::NumpadSubtract
                    | Key::NumpadAdd
                    | Key::NumpadComma
                    | Key::NumpadEqual
            )
        )
}

/// The text keys of a US layout, in `usLayoutChars` order, with their unshifted and shifted
/// characters.
const US_TEXT_KEYS: [(Physical, [u8; 2]); 22] = [
    (Physical::Digit(0), *b"0)"),
    (Physical::Digit(1), *b"1!"),
    (Physical::Digit(2), *b"2@"),
    (Physical::Digit(3), *b"3#"),
    (Physical::Digit(4), *b"4$"),
    (Physical::Digit(5), *b"5%"),
    (Physical::Digit(6), *b"6^"),
    (Physical::Digit(7), *b"7&"),
    (Physical::Digit(8), *b"8*"),
    (Physical::Digit(9), *b"9("),
    (Physical::Backquote, *b"`~"),
    (Physical::Minus, *b"-_"),
    (Physical::Equal, *b"=+"),
    (Physical::BracketLeft, *b"[{"),
    (Physical::BracketRight, *b"]}"),
    (Physical::Backslash, *b"\\|"),
    (Physical::Semicolon, *b";:"),
    (Physical::Quote, *b"'\""),
    (Physical::Comma, *b",<"),
    (Physical::Period, *b".>"),
    (Physical::Slash, *b"/?"),
    (Physical::Space, *b"  "),
];

/// The unshifted and shifted characters of a text key on a US layout (`usLayoutChars`).
fn us_layout_chars(k: Physical) -> Option<[u8; 2]> {
    match k {
        Physical::Letter(c) => Some([c, c.to_ascii_uppercase()]),
        Physical::Named(_) => None,
        _ => US_TEXT_KEYS
            .iter()
            .find(|&&(key, _)| key == k)
            .map(|&(_, chars)| chars),
    }
}

/// The keypad digit key that is a keypad navigation key with Num Lock off, or `None` for another
/// key (the keys of `Record.fromEvent`'s `nav_key`).
fn num_lock_off_digit_key(k: Physical) -> Option<Physical> {
    let Physical::Named(key) = k else {
        return None;
    };
    let digit = match key {
        Key::NumpadInsert => Key::Numpad(0),
        Key::NumpadEnd => Key::Numpad(1),
        Key::NumpadDown => Key::Numpad(2),
        Key::NumpadPageDown => Key::Numpad(3),
        Key::NumpadLeft => Key::Numpad(4),
        Key::NumpadBegin => Key::Numpad(5),
        Key::NumpadRight => Key::Numpad(6),
        Key::NumpadHome => Key::Numpad(7),
        Key::NumpadUp => Key::Numpad(8),
        Key::NumpadPageUp => Key::Numpad(9),
        Key::NumpadDelete => Key::NumpadDecimal,
        _ => return None,
    };
    Some(Physical::Named(digit))
}

/// The virtual key code a keypad key types with Num Lock off, or `None` if Num Lock doesn't change
/// it (`numLockOffVirtualKey`).
fn num_lock_off_virtual_key(k: Physical) -> Option<u8> {
    const DIGITS: [u8; 10] = [
        0x2D, // VK_INSERT
        0x23, // VK_END
        0x28, // VK_DOWN
        0x22, // VK_NEXT
        0x25, // VK_LEFT
        0x0C, // VK_CLEAR
        0x27, // VK_RIGHT
        0x24, // VK_HOME
        0x26, // VK_UP
        0x21, // VK_PRIOR
    ];
    match k {
        Physical::Named(Key::Numpad(d)) => DIGITS.get(usize::from(d)).copied(),
        Physical::Named(Key::NumpadDecimal) => Some(0x2E), // VK_DELETE
        _ => None,
    }
}

/// The virtual key code of a key, or zero if Windows has none (`virtualKey`). The layout isn't
/// known, so the code comes from the first of these that applies:
///
///   1. A key that types a letter or digit gets that letter's or digit's code.
///   2. A key on the digit row gets its digit's code.
///   3. A key that types a character `char_virtual_key` knows gets the code that character has on
///      almost every layout.
///   4. Any other key gets the code its position has on a US layout.
fn virtual_key(k: Physical, unshifted: u32) -> u8 {
    if us_layout_chars(k).is_some() {
        if let Ok(c) = u8::try_from(unshifted)
            && c.is_ascii()
        {
            if c.is_ascii_lowercase() {
                return c.to_ascii_uppercase();
            }
            if c.is_ascii_digit() {
                return c;
            }
        }

        // Windows keeps the digit codes on the digit row even where those keys type something else.
        if !matches!(k, Physical::Digit(_))
            && let Some(vk) = char_virtual_key(k, unshifted)
        {
            return vk;
        }
    }

    us_virtual_key(k)
}

/// The virtual key code Windows gives the punctuation key that types `unshifted`, or `None` if the
/// character alone can't decide it (`charVirtualKey`). `k` is the key's position.
fn char_virtual_key(k: Physical, unshifted: u32) -> Option<u8> {
    match char::from_u32(unshifted)? {
        '+' => Some(0xBB), // VK_OEM_PLUS
        ',' => Some(0xBC), // VK_OEM_COMMA
        '-' => Some(0xBD), // VK_OEM_MINUS
        // Russian, Ukrainian and similar layouts type "." on the US slash key and keep that key's
        // US code, VK_OEM_2.
        '.' => (k != Physical::Slash).then_some(0xBE), // VK_OEM_PERIOD
        'ß' => Some(0xDB),                             // VK_OEM_4, German
        'å' => Some(0xDD),                             // VK_OEM_6, Nordic
        'ñ' => Some(0xC0),                             // VK_OEM_3, Spanish
        _ => None,
    }
}

/// The virtual key code a key's position has on a US layout, or zero if Windows has none
/// (`usVirtualKey`).
fn us_virtual_key(k: Physical) -> u8 {
    match k {
        Physical::Letter(c) => c.to_ascii_uppercase(),
        Physical::Digit(d) => b'0' + d,
        Physical::Backquote => 0xC0,
        Physical::Minus => 0xBD,
        Physical::Equal => 0xBB,
        Physical::BracketLeft => 0xDB,
        Physical::BracketRight => 0xDD,
        Physical::Backslash => 0xDC,
        Physical::Semicolon => 0xBA,
        Physical::Quote => 0xDE,
        Physical::Comma => 0xBC,
        Physical::Period => 0xBE,
        Physical::Slash => 0xBF,
        Physical::Space => 0x20,
        Physical::Named(key) => match key {
            Key::Numpad(d) if d <= 9 => 0x60 + d,
            Key::F(n) if (1..=24).contains(&n) => 0x70 + n - 1,
            Key::Backspace => 0x08,
            Key::Tab => 0x09,
            Key::Enter | Key::NumpadEnter => 0x0D,
            Key::Escape => 0x1B,
            Key::PageUp => 0x21,
            Key::PageDown => 0x22,
            Key::End => 0x23,
            Key::Home => 0x24,
            Key::ArrowLeft => 0x25,
            Key::ArrowUp => 0x26,
            Key::ArrowRight => 0x27,
            Key::ArrowDown => 0x28,
            Key::Insert => 0x2D,
            Key::Delete => 0x2E,
            Key::NumpadMultiply => 0x6A,
            Key::NumpadAdd => 0x6B,
            Key::NumpadSubtract => 0x6D,
            Key::NumpadDecimal => 0x6E,
            Key::NumpadDivide => 0x6F,
            // VK_CLEAR, as Windows maps its scan code.
            Key::NumpadEqual => 0x0C,
            Key::NumpadComma => 0xC2,
            _ => 0,
        },
    }
}

/// The Windows scan code of a key, with the 0xE0 prefix of an extended key, or zero for a key
/// without one: column 3 of libghostty-vt's `keycodes.raw_entries`.
fn scan_code(k: Physical) -> u16 {
    const LETTERS: [u8; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    const NUMPAD: [u16; 10] = [0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49];
    const FUNCTION: [u16; 24] = [
        0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0x64, 0x65, 0x66,
        0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x76,
    ];
    match k {
        Physical::Letter(c) => LETTERS
            .get(usize::from(c.wrapping_sub(b'a')))
            .map_or(0, |&sc| u16::from(sc)),
        // Digit1 to Digit9 are 0x02 to 0x0a, and Digit0 is 0x0b.
        Physical::Digit(0) => 0x0b,
        Physical::Digit(d) => 0x01 + u16::from(d),
        Physical::Backquote => 0x29,
        Physical::Minus => 0x0c,
        Physical::Equal => 0x0d,
        Physical::BracketLeft => 0x1a,
        Physical::BracketRight => 0x1b,
        Physical::Backslash => 0x2b,
        Physical::Semicolon => 0x27,
        Physical::Quote => 0x28,
        Physical::Comma => 0x33,
        Physical::Period => 0x34,
        Physical::Slash => 0x35,
        Physical::Space => 0x39,
        Physical::Named(key) => match key {
            Key::Unidentified => 0,
            Key::Enter => 0x1c,
            Key::Escape => 0x01,
            Key::Backspace => 0x0e,
            Key::Tab => 0x0f,
            Key::Insert => 0xe052,
            Key::Home => 0xe047,
            Key::PageUp => 0xe049,
            Key::Delete => 0xe053,
            Key::End => 0xe04f,
            Key::PageDown => 0xe051,
            Key::ArrowRight => 0xe04d,
            Key::ArrowLeft => 0xe04b,
            Key::ArrowDown => 0xe050,
            Key::ArrowUp => 0xe048,
            Key::NumpadDivide => 0xe035,
            Key::NumpadMultiply => 0x37,
            Key::NumpadSubtract => 0x4a,
            Key::NumpadAdd => 0x4e,
            Key::NumpadEnter => 0xe01c,
            Key::Numpad(d) => NUMPAD.get(usize::from(d)).copied().unwrap_or(0),
            Key::NumpadDecimal => 0x53,
            Key::NumpadEqual => 0x59,
            Key::NumpadComma => 0x7e,
            Key::NumpadLeft
            | Key::NumpadRight
            | Key::NumpadUp
            | Key::NumpadDown
            | Key::NumpadPageUp
            | Key::NumpadPageDown
            | Key::NumpadHome
            | Key::NumpadEnd
            | Key::NumpadInsert
            | Key::NumpadDelete
            | Key::NumpadBegin => num_lock_off_digit_key(k).map_or(0, scan_code),
            Key::F(n) => FUNCTION
                .get(usize::from(n.wrapping_sub(1)))
                .copied()
                .unwrap_or(0),
        },
    }
}

/// Appends the key records of one press or release (`win32` in `key_encode.zig`), as
/// `CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _`.
pub(super) fn encode_event(out: &mut Vec<u8>, event: &Event<'_>) {
    // Composed text and function keys send text directly, no key event.
    if event.down && !event.utf8.is_empty() && !is_key_text(event) {
        out.extend_from_slice(event.utf8);
        return;
    }

    // A key with no virtual key code, such as an unidentified key, has no record. Any text it
    // typed is written as plain text.
    let Some(rec) = Record::from_event(event) else {
        if event.down {
            out.extend_from_slice(event.utf8);
        }
        return;
    };

    // A record carries one UTF-16 code unit, so a character outside the Basic Multilingual Plane
    // is written as two press records, one per surrogate, as Windows delivers it. Its release has
    // no character.
    let mut units = [rec.ch, 0];
    let count = if rec.ch <= 0xFFFF {
        1
    } else if rec.down {
        let v = rec.ch - 0x10000;
        units = [0xD800 + (v >> 10), 0xDC00 + (v & 0x3FF)];
        2
    } else {
        units[0] = 0;
        1
    };
    for unit in &units[..count] {
        let _ = write!(
            out,
            "\x1b[{};{};{};{};{};1_",
            rec.vk,
            rec.sc,
            unit,
            u8::from(rec.down),
            rec.state
        );
    }
}

/// The key that types `c` on a US layout, and whether it takes Shift.
fn us_key_for_char(c: u8) -> Option<(Physical, bool)> {
    if c.is_ascii_lowercase() {
        return Some((Physical::Letter(c), false));
    }
    if c.is_ascii_uppercase() {
        return Some((Physical::Letter(c.to_ascii_lowercase()), true));
    }
    US_TEXT_KEYS
        .iter()
        .find_map(|&(key, [unshifted, shifted])| {
            if c == unshifted {
                Some((key, false))
            } else if c == shifted {
                Some((key, true))
            } else {
                None
            }
        })
}

/// Appends the records of a key press and its release. Nero gets no key releases, so each key is
/// released at once, as typing it does.
///
/// For a character key (`Key::Unidentified` with one character), the record is that of the key
/// that types the character on a US layout, with Shift if it takes Shift, as a Nero extension. A
/// control character is Ctrl with the key of the character that Vim writes it with (`<C-A>` for
/// 0x01, `<C-?>` for DEL), so 0x1E is Ctrl+Shift+6. A character that no US key types keeps
/// libghostty-vt's behavior: it is sent as plain text, without a record.
pub(super) fn encode(out: &mut Vec<u8>, event: &KeyEvent<'_>) {
    let mut press = Event {
        down: true,
        key: Physical::Named(event.key),
        mods: event.mods,
        consumed_mods: event.consumed_mods,
        utf8: event.utf8,
        unshifted_codepoint: event.unshifted_codepoint,
    };
    if event.key == Key::Unidentified
        && let Some(cp) = single_codepoint(event.utf8)
        && let Ok(c) = u8::try_from(cp)
        && c.is_ascii()
    {
        let control = c < 0x20 || c == 0x7F;
        let base = match c {
            0x7F => b'?',
            _ if control => c ^ 0x40,
            _ => c,
        };
        if let Some((key, shifted)) = us_key_for_char(base) {
            let (key, shifted) = match key {
                // The letter of a control character is Ctrl with the letter key, without Shift.
                Physical::Letter(_) if control => (key, false),
                _ => (key, shifted),
            };
            press.key = key;
            press.unshifted_codepoint = u32::from(us_layout_chars(key).map_or(0, |us| us[0]));
            if shifted {
                press.mods |= Mods::SHIFT;
            }
            if control {
                press.mods |= Mods::CTRL;
                press.utf8 = b"";
            } else if shifted {
                press.consumed_mods |= Mods::SHIFT;
            }
        }
    }
    encode_event(out, &press);
    let release = Event {
        down: false,
        consumed_mods: Mods::NONE,
        utf8: b"",
        ..press
    };
    encode_event(out, &release);
}

#[cfg(test)]
mod tests {
    //! The "win32: ..." tests of libghostty-vt 1.1.0 `src/input/key_encode.zig`, for the events
    //! that Nero can express. They leave out the tests and cases with key data from Windows, a
    //! macOS Option key, modifier and lock keys, repeats, composing, Caps Lock and Num Lock
    //! modifiers, right-side modifiers, and keys that Nero has no name for (Pause, ContextMenu,
    //! IntlBackslash, `fn` and Ghostty's keypad navigation keys). Unless a comment says otherwise,
    //! each expected record is one that a real keyboard produced in a Windows 11 console window on
    //! a US layout, with Num Lock off.
    use super::*;
    use Physical::{
        Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit, Equal, Letter, Minus, Named,
        Period, Quote, Semicolon, Slash, Space,
    };

    const NONE: Mods = Mods::NONE;
    const SHIFT: Mods = Mods::SHIFT;
    const ALT: Mods = Mods::ALT;
    const CTRL: Mods = Mods::CTRL;
    const P: bool = true;
    const R: bool = false;

    /// Whether the key is down, the key, its modifiers, the consumed modifiers, the text, the
    /// unshifted codepoint and the expected bytes.
    type Case = (bool, Physical, Mods, Mods, &'static str, char, &'static str);

    fn check(cases: &[Case]) {
        for &(down, key, mods, consumed_mods, utf8, unshifted, want) in cases {
            let mut out = Vec::new();
            let event = Event {
                down,
                key,
                mods,
                consumed_mods,
                utf8: utf8.as_bytes(),
                unshifted_codepoint: u32::from(unshifted),
            };
            encode_event(&mut out, &event);
            assert_eq!(
                String::from_utf8(out).unwrap(),
                want,
                "{down} {key:?} {mods:?} {utf8:?}"
            );
        }
    }

    #[test]
    fn letters_with_modifiers() {
        let a = Letter(b'a');
        #[rustfmt::skip]
        let cases: &[Case] = &[
            (P, a, NONE, NONE, "a", 'a', "\x1b[65;30;97;1;0;1_"),
            (R, a, NONE, NONE, "", 'a', "\x1b[65;30;97;0;0;1_"),
            (P, Letter(b'z'), NONE, NONE, "z", 'z', "\x1b[90;44;122;1;0;1_"),
            (P, a, SHIFT, SHIFT, "A", 'a', "\x1b[65;30;65;1;16;1_"),
            (R, a, SHIFT, NONE, "", 'a', "\x1b[65;30;65;0;16;1_"),
            (P, a, CTRL, NONE, "", 'a', "\x1b[65;30;1;1;8;1_"),
            (P, a, CTRL, NONE, "\x01", 'a', "\x1b[65;30;1;1;8;1_"),
            (R, a, CTRL, NONE, "", 'a', "\x1b[65;30;1;0;8;1_"),
            (P, a, CTRL | SHIFT, NONE, "", 'a', "\x1b[65;30;1;1;24;1_"),
            (P, a, ALT, NONE, "a", 'a', "\x1b[65;30;97;1;2;1_"),
            // A key released with Alt held carries no character.
            (R, a, ALT, NONE, "", 'a', "\x1b[65;30;0;0;2;1_"),
            (P, a, ALT | SHIFT, SHIFT, "A", 'a', "\x1b[65;30;65;1;18;1_"),
            (R, a, ALT | SHIFT, NONE, "", 'a', "\x1b[65;30;0;0;18;1_"),
            (P, a, CTRL | ALT, NONE, "", 'a', "\x1b[65;30;0;1;10;1_"),
            (R, a, CTRL | ALT, NONE, "", 'a', "\x1b[65;30;0;0;10;1_"),
        ];
        check(cases);
    }

    #[test]
    fn digits_and_punctuation() {
        let d1 = Digit(1);
        #[rustfmt::skip]
        let cases: &[Case] = &[
            (P, d1, NONE, NONE, "1", '1', "\x1b[49;2;49;1;0;1_"),
            (P, d1, SHIFT, SHIFT, "!", '1', "\x1b[49;2;33;1;16;1_"),
            (R, d1, SHIFT, NONE, "", '1', "\x1b[49;2;33;0;16;1_"),
            (P, d1, CTRL, NONE, "", '1', "\x1b[49;2;0;1;8;1_"),
            (P, d1, ALT, NONE, "1", '1', "\x1b[49;2;49;1;2;1_"),
            (R, d1, ALT, NONE, "", '1', "\x1b[49;2;0;0;2;1_"),
            (P, Digit(2), CTRL, NONE, "", '2', "\x1b[50;3;0;1;8;1_"),
            (P, Digit(2), CTRL | SHIFT, NONE, "", '2', "\x1b[50;3;0;1;24;1_"),
            (P, Digit(6), CTRL | SHIFT, NONE, "", '6', "\x1b[54;7;30;1;24;1_"),
            (P, Minus, NONE, NONE, "-", '-', "\x1b[189;12;45;1;0;1_"),
            (P, Minus, CTRL, NONE, "", '-', "\x1b[189;12;0;1;8;1_"),
            (P, Minus, CTRL | SHIFT, NONE, "", '-', "\x1b[189;12;31;1;24;1_"),
            (P, BracketLeft, NONE, NONE, "[", '[', "\x1b[219;26;91;1;0;1_"),
            (P, BracketLeft, CTRL, NONE, "", '[', "\x1b[219;26;27;1;8;1_"),
            (P, BracketLeft, ALT, NONE, "[", '[', "\x1b[219;26;91;1;2;1_"),
            (P, Backslash, CTRL, NONE, "", '\\', "\x1b[220;43;28;1;8;1_"),
            (P, BracketRight, CTRL, NONE, "", ']', "\x1b[221;27;29;1;8;1_"),
            (P, Quote, NONE, NONE, "'", '\'', "\x1b[222;40;39;1;0;1_"),
            (P, Quote, SHIFT, SHIFT, "\"", '\'', "\x1b[222;40;34;1;16;1_"),
            (P, Backquote, NONE, NONE, "`", '`', "\x1b[192;41;96;1;0;1_"),
            (P, Semicolon, NONE, NONE, ";", ';', "\x1b[186;39;59;1;0;1_"),
            (P, Slash, NONE, NONE, "/", '/', "\x1b[191;53;47;1;0;1_"),
            (P, Comma, NONE, NONE, ",", ',', "\x1b[188;51;44;1;0;1_"),
            (P, Period, NONE, NONE, ".", '.', "\x1b[190;52;46;1;0;1_"),
            (P, Equal, NONE, NONE, "=", '=', "\x1b[187;13;61;1;0;1_"),
        ];
        check(cases);
    }

    #[test]
    fn enter_tab_escape_backspace_and_space() {
        let enter = Named(Key::Enter);
        let kenter = Named(Key::NumpadEnter);
        let tab = Named(Key::Tab);
        let esc = Named(Key::Escape);
        let bs = Named(Key::Backspace);
        let n = '\0';
        #[rustfmt::skip]
        let cases: &[Case] = &[
            (P, enter, NONE, NONE, "\r", n, "\x1b[13;28;13;1;0;1_"),
            (R, enter, NONE, NONE, "", n, "\x1b[13;28;13;0;0;1_"),
            (P, enter, CTRL, NONE, "", n, "\x1b[13;28;10;1;8;1_"),
            (P, enter, SHIFT, NONE, "", n, "\x1b[13;28;13;1;16;1_"),
            (P, enter, CTRL | SHIFT, NONE, "", n, "\x1b[13;28;0;1;24;1_"),
            (P, enter, CTRL | ALT, NONE, "", n, "\x1b[13;28;0;1;10;1_"),
            (P, enter, CTRL | ALT | SHIFT, NONE, "", n, "\x1b[13;28;0;1;26;1_"),
            (P, kenter, NONE, NONE, "", n, "\x1b[13;28;13;1;256;1_"),
            (P, kenter, CTRL, NONE, "", n, "\x1b[13;28;10;1;264;1_"),
            (P, kenter, SHIFT, NONE, "", n, "\x1b[13;28;13;1;272;1_"),
            (P, kenter, CTRL | SHIFT, NONE, "", n, "\x1b[13;28;0;1;280;1_"),
            (P, kenter, CTRL | ALT, NONE, "", n, "\x1b[13;28;0;1;266;1_"),
            (P, tab, NONE, NONE, "\t", n, "\x1b[9;15;9;1;0;1_"),
            (P, tab, SHIFT, NONE, "", n, "\x1b[9;15;9;1;16;1_"),
            (P, tab, CTRL, NONE, "", n, "\x1b[9;15;0;1;8;1_"),
            (P, tab, CTRL | SHIFT, NONE, "", n, "\x1b[9;15;0;1;24;1_"),
            (P, esc, NONE, NONE, "\x1b", n, "\x1b[27;1;27;1;0;1_"),
            (R, esc, NONE, NONE, "", n, "\x1b[27;1;27;0;0;1_"),
            (P, esc, SHIFT, NONE, "", n, "\x1b[27;1;27;1;16;1_"),
            (P, bs, NONE, NONE, "\x7f", n, "\x1b[8;14;8;1;0;1_"),
            (P, bs, SHIFT, NONE, "", n, "\x1b[8;14;8;1;16;1_"),
            (P, bs, CTRL, NONE, "", n, "\x1b[8;14;127;1;8;1_"),
            (P, bs, CTRL | SHIFT, NONE, "", n, "\x1b[8;14;0;1;24;1_"),
            (P, bs, ALT, NONE, "", n, "\x1b[8;14;8;1;2;1_"),
            (R, bs, ALT, NONE, "", n, "\x1b[8;14;0;0;2;1_"),
            (P, bs, ALT | SHIFT, NONE, "", n, "\x1b[8;14;8;1;18;1_"),
            (P, bs, CTRL | ALT, NONE, "", n, "\x1b[8;14;0;1;10;1_"),
            (P, Space, NONE, NONE, " ", ' ', "\x1b[32;57;32;1;0;1_"),
            (P, Space, SHIFT, NONE, " ", ' ', "\x1b[32;57;32;1;16;1_"),
            (P, Space, CTRL, NONE, "", ' ', "\x1b[32;57;32;1;8;1_"),
            (P, Space, CTRL | SHIFT, NONE, "", ' ', "\x1b[32;57;0;1;24;1_"),
        ];
        check(cases);
    }

    #[test]
    fn arrow_editing_and_function_keys() {
        let n = '\0';
        let k = Named;
        #[rustfmt::skip]
        let cases: &[Case] = &[
            (P, k(Key::ArrowUp), NONE, NONE, "", n, "\x1b[38;72;0;1;256;1_"),
            (R, k(Key::ArrowUp), NONE, NONE, "", n, "\x1b[38;72;0;0;256;1_"),
            (P, k(Key::ArrowDown), NONE, NONE, "", n, "\x1b[40;80;0;1;256;1_"),
            (P, k(Key::ArrowLeft), NONE, NONE, "", n, "\x1b[37;75;0;1;256;1_"),
            (P, k(Key::ArrowRight), NONE, NONE, "", n, "\x1b[39;77;0;1;256;1_"),
            (P, k(Key::ArrowUp), CTRL, NONE, "", n, "\x1b[38;72;0;1;264;1_"),
            (P, k(Key::ArrowLeft), SHIFT, NONE, "", n, "\x1b[37;75;0;1;272;1_"),
            (P, k(Key::ArrowRight), ALT, NONE, "", n, "\x1b[39;77;0;1;258;1_"),
            (R, k(Key::ArrowRight), ALT, NONE, "", n, "\x1b[39;77;0;0;258;1_"),
            (P, k(Key::Insert), NONE, NONE, "", n, "\x1b[45;82;0;1;256;1_"),
            (P, k(Key::Delete), NONE, NONE, "", n, "\x1b[46;83;0;1;256;1_"),
            (P, k(Key::Home), NONE, NONE, "", n, "\x1b[36;71;0;1;256;1_"),
            (P, k(Key::End), NONE, NONE, "", n, "\x1b[35;79;0;1;256;1_"),
            (P, k(Key::PageUp), NONE, NONE, "", n, "\x1b[33;73;0;1;256;1_"),
            (P, k(Key::PageDown), NONE, NONE, "", n, "\x1b[34;81;0;1;256;1_"),
            (P, k(Key::Delete), CTRL, NONE, "", n, "\x1b[46;83;0;1;264;1_"),
            (P, k(Key::Delete), SHIFT, NONE, "", n, "\x1b[46;83;0;1;272;1_"),
            (P, k(Key::F(1)), NONE, NONE, "", n, "\x1b[112;59;0;1;0;1_"),
            (P, k(Key::F(2)), NONE, NONE, "", n, "\x1b[113;60;0;1;0;1_"),
            (P, k(Key::F(5)), NONE, NONE, "", n, "\x1b[116;63;0;1;0;1_"),
            (P, k(Key::F(10)), NONE, NONE, "", n, "\x1b[121;68;0;1;0;1_"),
            (P, k(Key::F(12)), NONE, NONE, "", n, "\x1b[123;88;0;1;0;1_"),
            (P, k(Key::F(13)), NONE, NONE, "", n, "\x1b[124;100;0;1;0;1_"),
            (P, k(Key::F(1)), SHIFT, NONE, "", n, "\x1b[112;59;0;1;16;1_"),
            (P, k(Key::F(5)), CTRL, NONE, "", n, "\x1b[116;63;0;1;8;1_"),
        ];
        check(cases);
    }

    #[test]
    fn keypad() {
        let n = '\0';
        let k = Named;
        #[rustfmt::skip]
        let cases: &[Case] = &[
            // With Num Lock off, the digits are navigation keys.
            (P, k(Key::Numpad(0)), NONE, NONE, "", n, "\x1b[45;82;0;1;0;1_"),
            (P, k(Key::Numpad(1)), NONE, NONE, "", n, "\x1b[35;79;0;1;0;1_"),
            (P, k(Key::Numpad(5)), NONE, NONE, "", n, "\x1b[12;76;0;1;0;1_"),
            (P, k(Key::Numpad(8)), NONE, NONE, "", n, "\x1b[38;72;0;1;0;1_"),
            (P, k(Key::NumpadDecimal), NONE, NONE, "", n, "\x1b[46;83;0;1;0;1_"),
            (P, k(Key::NumpadAdd), NONE, NONE, "+", n, "\x1b[107;78;43;1;0;1_"),
            (P, k(Key::NumpadSubtract), NONE, NONE, "-", n, "\x1b[109;74;45;1;0;1_"),
            (P, k(Key::NumpadMultiply), NONE, NONE, "*", n, "\x1b[106;55;42;1;0;1_"),
            (P, k(Key::NumpadDivide), NONE, NONE, "/", n, "\x1b[111;53;47;1;256;1_"),
            (P, k(Key::NumpadEqual), NONE, NONE, "", n, "\x1b[12;89;0;1;0;1_"),
            // Ghostty's own keypad navigation keys, which Windows reports as the digit keys with
            // Num Lock off. Not captured. Nero has no lock state, so its keypad Insert has no Num
            // Lock case.
            (P, k(Key::NumpadUp), NONE, NONE, "", n, "\x1b[38;72;0;1;0;1_"),
            // The other keys, from the virtual key codes above (#794). Not captured.
            (P, k(Key::NumpadInsert), NONE, NONE, "", n, "\x1b[45;82;0;1;0;1_"),
            (P, k(Key::NumpadEnd), NONE, NONE, "", n, "\x1b[35;79;0;1;0;1_"),
            (P, k(Key::NumpadDown), NONE, NONE, "", n, "\x1b[40;80;0;1;0;1_"),
            (P, k(Key::NumpadPageDown), NONE, NONE, "", n, "\x1b[34;81;0;1;0;1_"),
            (P, k(Key::NumpadLeft), NONE, NONE, "", n, "\x1b[37;75;0;1;0;1_"),
            (P, k(Key::NumpadBegin), NONE, NONE, "", n, "\x1b[12;76;0;1;0;1_"),
            (P, k(Key::NumpadRight), NONE, NONE, "", n, "\x1b[39;77;0;1;0;1_"),
            (P, k(Key::NumpadHome), NONE, NONE, "", n, "\x1b[36;71;0;1;0;1_"),
            (P, k(Key::NumpadPageUp), NONE, NONE, "", n, "\x1b[33;73;0;1;0;1_"),
            (P, k(Key::NumpadDelete), NONE, NONE, "", n, "\x1b[46;83;0;1;0;1_"),
            (R, k(Key::NumpadHome), CTRL, NONE, "", n, "\x1b[36;71;0;0;8;1_"),
            (P, k(Key::NumpadHome), SHIFT, NONE, "", n, "\x1b[36;71;0;1;16;1_"),
            // A navigation key is never Num Lock's digit, whatever its codepoint.
            (R, k(Key::NumpadHome), NONE, NONE, "", '7', "\x1b[36;71;0;0;0;1_"),
            // A keypad digit key whose text or unshifted codepoint is its digit means Num Lock is
            // on, even if the mods don't say so. Not captured.
            (P, k(Key::Numpad(8)), NONE, NONE, "8", '8', "\x1b[104;72;56;1;32;1_"),
            (R, k(Key::Numpad(8)), NONE, NONE, "", '8', "\x1b[104;72;56;0;32;1_"),
            (P, k(Key::Numpad(8)), SHIFT, NONE, "8", '8', "\x1b[104;72;56;1;48;1_"),
            (P, k(Key::NumpadDecimal), NONE, NONE, ",", ',', "\x1b[110;83;44;1;32;1_"),
        ];
        check(cases);
        // A keypad navigation key is at its digit key.
        assert_eq!(scan_code(k(Key::NumpadHome)), 0x47);
        assert_eq!(scan_code(k(Key::NumpadDelete)), 0x53);
    }

    #[test]
    fn other_layouts() {
        // Not captured. These follow Windows' rule that a letter or digit takes its virtual key
        // from the layout, and every other key from its position, with the character from the
        // event.
        #[rustfmt::skip]
        let cases: &[Case] = &[
            // German: Z is where Y is on a US keyboard.
            (P, Letter(b'y'), NONE, NONE, "z", 'z', "\x1b[90;21;122;1;0;1_"),
            // French: the 1 key types &.
            (P, Digit(1), NONE, NONE, "&", '&', "\x1b[49;2;38;1;0;1_"),
            (R, Digit(1), NONE, NONE, "", '&', "\x1b[49;2;38;0;0;1_"),
            // French: A is where Q is on a US keyboard, shifted on release.
            (R, Letter(b'q'), SHIFT, NONE, "", 'a', "\x1b[65;16;65;0;16;1_"),
            // Russian: the F key types а. Ctrl uses the virtual key.
            (P, Letter(b'f'), NONE, NONE, "\u{430}", '\u{430}', "\x1b[70;33;1072;1;0;1_"),
            (P, Letter(b'f'), CTRL, NONE, "", '\u{430}', "\x1b[70;33;6;1;8;1_"),
            // German Y is where US has Z. From "win32: Windows key data", without the key data.
            (P, Letter(b'z'), NONE, NONE, "y", 'y', "\x1b[89;44;121;1;0;1_"),
        ];
        check(cases);
    }

    #[test]
    fn punctuation_on_other_layouts() {
        // These records weren't captured in a console. They come from Windows 11's own layout
        // tables (MapVirtualKeyEx and ToUnicodeEx). A comment marks each record that is known to
        // be wrong.
        let cs = CTRL | SHIFT;
        #[rustfmt::skip]
        let cases: &[Case] = &[
            // German: the "+" key is where "]" is on a US keyboard. Its code comes from the
            // character it types, and its Ctrl character from its position.
            (P, BracketRight, NONE, NONE, "+", '+', "\x1b[187;27;43;1;0;1_"),
            (P, BracketRight, CTRL, NONE, "", '+', "\x1b[187;27;29;1;8;1_"),
            // German: "-" is on the US slash key, and Ctrl+Shift with it is 0x1F.
            (P, Slash, NONE, NONE, "-", '-', "\x1b[189;53;45;1;0;1_"),
            (P, Slash, CTRL, NONE, "", '-', "\x1b[189;53;0;1;8;1_"),
            (P, Slash, cs, NONE, "", '-', "\x1b[189;53;31;1;24;1_"),
            // German: "ß" is on the US minus key.
            (P, Minus, NONE, NONE, "ß", 'ß', "\x1b[219;12;223;1;0;1_"),
            (P, Minus, cs, NONE, "", 'ß', "\x1b[219;12;0;1;24;1_"),
            // German: wrong codes, right control characters. A German keyboard gives "ü"
            // VK_OEM_1 (186) and "#" VK_OEM_2 (191). A UK keyboard gives "#" VK_OEM_7 (222), so
            // the character can't decide.
            (P, BracketLeft, CTRL, NONE, "", 'ü', "\x1b[219;26;27;1;8;1_"),
            (P, Backslash, CTRL, NONE, "", '#', "\x1b[220;43;28;1;8;1_"),
            // German: "z" is where "y" is on a US keyboard. Letters follow the character, for the
            // code and for Ctrl.
            (P, Letter(b'y'), CTRL, NONE, "", 'z', "\x1b[90;21;26;1;8;1_"),
            // Swedish: "+" is on the US minus key and "å" on the US "[" key.
            (P, Minus, NONE, NONE, "+", '+', "\x1b[187;12;43;1;0;1_"),
            (P, Minus, cs, NONE, "", '+', "\x1b[187;12;0;1;24;1_"),
            (P, BracketLeft, NONE, NONE, "å", 'å', "\x1b[221;26;229;1;0;1_"),
            (P, BracketLeft, CTRL, NONE, "", 'å', "\x1b[221;26;27;1;8;1_"),
            // Swedish: wrong character. Swedish gives 0x1F for Ctrl with "-" and nothing with
            // Ctrl+Shift, the reverse of US and German.
            (P, Slash, CTRL, NONE, "", '-', "\x1b[189;53;0;1;8;1_"),
            // Spanish: "'" is on the US minus key. Its code is wrong, as Spanish gives it VK_OEM_4
            // (219), but Ctrl+Shift with it is rightly nothing.
            (P, Minus, cs, NONE, "", '\'', "\x1b[189;12;0;1;24;1_"),
            // Spanish: "ñ" is on the US semicolon key.
            (P, Semicolon, NONE, NONE, "ñ", 'ñ', "\x1b[192;39;241;1;0;1_"),
            // French (Standard, AZERTY): "." is on the US M key.
            (P, Letter(b'm'), NONE, NONE, ".", '.', "\x1b[190;50;46;1;0;1_"),
            // Russian: "." is on the US slash key, which keeps VK_OEM_2.
            (P, Slash, NONE, NONE, ".", '.', "\x1b[191;53;46;1;0;1_"),
            // Dvorak: "-" is on the US quote key.
            (P, Quote, NONE, NONE, "-", '-', "\x1b[189;40;45;1;0;1_"),
            (P, Quote, cs, NONE, "", '-', "\x1b[189;40;31;1;24;1_"),
            // Czech: the 1 key types "+" and keeps its digit's code.
            (P, Digit(1), NONE, NONE, "+", '+', "\x1b[49;2;43;1;0;1_"),
        ];
        check(cases);
    }

    #[test]
    fn text_that_no_single_key_typed() {
        let n = '\0';
        let unidentified = Named(Key::Unidentified);
        #[rustfmt::skip]
        let cases: &[Case] = &[
            // Input method text arrives without a key and is written as plain text.
            (P, unidentified, NONE, NONE, "日本語", n, "日本語"),
            (P, Named(Key::Enter), NONE, NONE, "あ", n, "あ"),
            (P, Letter(b'e'), NONE, NONE, "e\u{301}", 'e', "e\u{301}"),
            // Nothing for a key with no code.
            (P, unidentified, NONE, NONE, "", n, ""),
            (R, unidentified, NONE, NONE, "日", n, ""),
            // A key with no virtual key code writes its text, even a control character.
            (P, unidentified, NONE, NONE, "\r", n, "\r"),
            // One key that types a character outside the Basic Multilingual Plane writes two press
            // records, one per surrogate, as Windows Terminal does. The release carries no
            // character.
            (
                P,
                Letter(b'a'),
                NONE,
                NONE,
                "😀",
                '😀',
                "\x1b[65;30;55357;1;0;1_\x1b[65;30;56832;1;0;1_",
            ),
            (R, Letter(b'a'), NONE, NONE, "", '😀', "\x1b[65;30;0;0;0;1_"),
        ];
        check(cases);
    }
}
