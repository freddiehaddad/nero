//! xterm's modifyOtherKeys encoding of ordinary keys, ported from xterm 414's `input.c`: `Input()`,
//! `ModifyOtherKeys()`, `allowedCharModifiers()`, `filterAltMeta()` and `xtermStateToParam()`.
//! modifyOtherKeys is xterm's feature, so while a program requests it, the keys that xterm calls
//! ordinary (character keys, BackSpace, Tab, Return and Escape) send what xterm sends (#789).
//!
//! Nero gets keys from Vim's input, not X11 events: the text of a key stands for its keysym,
//! Vim's modifiers for the X11 modifier state (Alt is Mod1 and Super Mod4, as in X's default
//! map), and the bytes of X11's `XLookupString()` are derived from the text. xterm doesn't report
//! Super. Where xterm's state 1 loses a modifier that its manual says it treats normally, Nero
//! keeps it: Alt, which state 1 leaves to `metaSendsEscape` (mode 1036), stays an ESC prefix on a
//! `CSI 27` sequence, and Ctrl stays in the parameter of Tab and Return with Alt, and of Tab with
//! Shift.
#![forbid(unsafe_code)]

use super::key_encode::{
    Key, KeyEvent, ModifyOtherKeys, Mods, Options, is_control_utf8, push_decimal, single_codepoint,
};

/// X11 modifier state bits (`X.h`).
const SHIFT_MASK: u16 = 1 << 0;
const CONTROL_MASK: u16 = 1 << 2;
/// Alt and Meta.
const MOD1_MASK: u16 = 1 << 3;
/// Super.
const MOD4_MASK: u16 = 1 << 6;

/// The X11 modifier state of a key event.
fn x_state(mods: Mods) -> u16 {
    let mut state = 0;
    for (mod_, mask) in [
        (Mods::SHIFT, SHIFT_MASK),
        (Mods::CTRL, CONTROL_MASK),
        (Mods::ALT, MOD1_MASK),
        (Mods::SUPER, MOD4_MASK),
    ] {
        if mods.contains(mod_) {
            state |= mask;
        }
    }
    state
}

/// The keysym of an ordinary key, as far as xterm's rules distinguish it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Keysym {
    /// A character key, by its codepoint: X11's Latin-1 keysyms equal it, and `keysym2ucs()` maps
    /// the others to it.
    Char(u32),
    BackSpace,
    Tab,
    Return,
    Escape,
    /// BackSpace after `ModifyOtherKeys()` applies the backarrow toggle.
    Delete,
}

impl Keysym {
    /// `IsPredefinedKey()`: the keysyms from `XK_ISO_Lock` to `XK_Delete`.
    fn is_predefined(self) -> bool {
        !matches!(self, Self::Char(_))
    }

    /// `IsControlInput()`: a character that Ctrl turns into a control character.
    fn is_control_input(self) -> bool {
        matches!(self, Self::Char(0x40..=0x7f))
    }

    /// `IsOrdinaryKey()`: every keysym here but Delete, an editing key, which sends `CSI 3 ~` as
    /// xterm's `deleteIsDEL` is false by default.
    fn is_ordinary(self) -> bool {
        self != Self::Delete
    }
}

/// `IS_CTRL()`: a C0 or C1 control character, or DEL.
fn is_ctrl(c: u32) -> bool {
    c < 0x20 || (0x7f..=0x9f).contains(&c)
}

/// X11's translation of an ASCII character with Ctrl (`_XTranslateKeySym()`).
fn x11_ctrl(c: u8) -> u8 {
    match c {
        b'@'..=b'~' | b' ' => c & 0x1f,
        b'2' => 0,
        b'3'..=b'7' => c - (b'3' - 0x1b),
        b'8' => 0x7f,
        b'/' => b'_' & 0x1f,
        _ => c,
    }
}

/// A key and the bytes that X11 produces for it (`KEY_DATA`).
#[derive(Clone, Copy)]
struct KeyData {
    keysym: Keysym,
    bytes: [u8; 4],
    len: usize,
}

impl KeyData {
    fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// `IsControlAlias()`: the key produces one control character.
    fn is_control_alias(&self) -> bool {
        self.len == 1 && is_ctrl(u32::from(self.bytes[0]))
    }
}

/// The modifyOtherKeys settings of a key event.
struct Xterm<'a> {
    opts: &'a Options,
    /// The modifyOtherKeys state, 1, 2 or 3.
    mok: u8,
    /// The least modifier parameter that sends an escape sequence (`work.min_mod`): 0 in state 3,
    /// where keys without modifiers send one too, else 1.
    min_mod: u16,
    /// The modifiers that the program asks to ignore (`ignore_now.other_keys`), in X11 state bits.
    mask: u16,
}

impl Xterm<'_> {
    /// `xtermStateToParam()`: the modifier parameter of `state`. Super is not counted, and Meta is
    /// Alt's Mod1, which xterm counts once. Without modifiers it is 0, or 1 where `min_mod` is 0.
    fn param(&self, state: u16) -> u32 {
        let mut param = 1;
        if state & SHIFT_MASK != 0 {
            param += 1;
        }
        if state & MOD1_MASK != 0 {
            param += 2;
        }
        if state & CONTROL_MASK != 0 {
            param += 4;
        }
        if param == 1 {
            u32::from(self.min_mod == 0)
        } else {
            param
        }
    }

    /// `computeMaskedModifier()`.
    fn masked_param(&self, state: u16, mask: u16) -> u32 {
        self.param(state & !mask)
    }

    /// `IsBackarrowToggle()`: BackSpace sends DEL unless DECBKM is set, and Ctrl inverts that.
    fn is_backarrow_toggle(&self, keysym: Keysym, state: u16) -> bool {
        keysym == Keysym::BackSpace && (!self.opts.backarrow_key_mode ^ (state & CONTROL_MASK != 0))
    }

    /// `filterAltMeta()`: state 1 leaves Alt to `metaSendsEscape` (mode 1036), and to the plain
    /// key alone or with Ctrl for control characters, Tab and Return.
    fn filter_alt_meta(&self, mut result: u16, kd: &KeyData) -> u16 {
        if result & MOD1_MASK != 0 {
            if self.opts.alt_esc_prefix {
                result &= !MOD1_MASK;
            }
            if result & !MOD1_MASK == 0 {
                result &= !MOD1_MASK;
            }
            if kd.keysym.is_control_input() && result & CONTROL_MASK != 0 {
                result &= !(MOD1_MASK | CONTROL_MASK);
            }
            // xterm also clears Ctrl, which sends Ctrl+Alt+Tab as ESC TAB, like Alt+Tab; Nero keeps
            // it.
            if matches!(kd.keysym, Keysym::Return | Keysym::Tab) {
                result &= !MOD1_MASK;
            }
        }
        result
    }

    /// `allowedCharModifiers()`: the modifiers that a key reports. State 1 leaves out those that
    /// the plain key already conveys, and none are reported for an ordinary key whose one modifier
    /// the mask has.
    fn allowed_char_modifiers(&self, state: u16, kd: &KeyData) -> u16 {
        let mut result = state & (CONTROL_MASK | SHIFT_MASK | MOD1_MASK);
        if self.mok == 1 {
            if kd.keysym.is_control_input() && result & !CONTROL_MASK == 0 {
                // A control character already conveys Ctrl.
            } else if matches!(kd.keysym, Keysym::Tab | Keysym::Return) {
            } else if kd.is_control_alias() {
                if result & !(CONTROL_MASK | SHIFT_MASK) == 0 {
                    result = 0;
                }
            } else if !kd.keysym.is_predefined() && result & CONTROL_MASK == 0 {
                // A printable character already conveys Shift.
                result &= !SHIFT_MASK;
            }
            result = self.filter_alt_meta(result, kd);
        }
        if result != 0
            && state & self.mask != 0
            && state.is_power_of_two()
            && kd.keysym.is_ordinary()
        {
            result = 0;
        }
        result
    }

    /// `ModifyOtherKeys()`: whether an ordinary key sends a `CSI 27` sequence. It applies the
    /// backarrow toggle to the keysym, as xterm does.
    fn modify_other_keys(&self, mut state: u16, kd: &mut KeyData, modify_parm: u32) -> bool {
        if modify_parm < u32::from(self.min_mod) {
            return false;
        }
        if self.is_backarrow_toggle(kd.keysym, state) {
            kd.keysym = Keysym::Delete;
            state &= !CONTROL_MASK;
        }
        if !kd.keysym.is_predefined() {
            state = self.allowed_char_modifiers(state, kd);
        }
        if state < self.min_mod {
            return false;
        }
        match self.mok {
            1 => match kd.keysym {
                Keysym::BackSpace | Keysym::Delete => false,
                Keysym::Return | Keysym::Tab => modify_parm != 0,
                _ if kd.keysym.is_control_input() => {
                    state != CONTROL_MASK && state != SHIFT_MASK && modify_parm != 0
                }
                _ if kd.is_control_alias() => {
                    state != SHIFT_MASK && self.masked_param(state, CONTROL_MASK) != 0
                }
                _ => true,
            },
            2 => match kd.keysym {
                Keysym::BackSpace => self.masked_param(state, CONTROL_MASK) != 0,
                Keysym::Delete => self.param(state) != 0,
                Keysym::Escape | Keysym::Return | Keysym::Tab => modify_parm != 0,
                _ => {
                    kd.keysym.is_control_input()
                        || (state == SHIFT_MASK && kd.keysym == Keysym::Char(u32::from(b' ')))
                        || self.masked_param(state, SHIFT_MASK) != 0
                }
            },
            _ => true,
        }
    }
}

/// The key data of an ordinary key (`lookupKeyData()` and the conversions of `Input()`), or none
/// for a key that xterm doesn't encode with modifyOtherKeys, for text from an input method, or for
/// a control character, which X11 doesn't give as a key's text (`IsControlOutput()`) and which
/// `terminal_send_key()` sends itself.
fn key_data(event: &KeyEvent<'_>, x: &Xterm<'_>, state: u16) -> Option<KeyData> {
    let has_text = !event.utf8.is_empty() && !is_control_utf8(event.utf8);
    let (keysym, byte) = match event.key {
        Key::Unidentified => {
            let c = single_codepoint(event.utf8).filter(|&c| !is_ctrl(c))?;
            let mut kd = KeyData {
                keysym: Keysym::Char(c),
                bytes: [0; 4],
                len: 1,
            };
            match u8::try_from(c) {
                Ok(b) if b.is_ascii() => {
                    // In states 2 and 3, xterm's input method lookup restores the character of a
                    // key outside `@`..DEL, so Ctrl+Space is a space there.
                    let restored = x.mok >= 2 && !kd.keysym.is_control_input();
                    kd.bytes[0] = if state & CONTROL_MASK != 0 && !restored {
                        x11_ctrl(b)
                    } else {
                        b
                    };
                }
                _ => kd.len = char::from_u32(c)?.encode_utf8(&mut kd.bytes).len(),
            }
            return Some(kd);
        }
        Key::Backspace | Key::Tab | Key::Enter | Key::Escape if has_text => return None,
        // `Input()` applies the backarrow toggle to the byte.
        Key::Backspace if x.is_backarrow_toggle(Keysym::BackSpace, state) => {
            (Keysym::BackSpace, 0x7f)
        }
        Key::Backspace => (Keysym::BackSpace, 0x08),
        Key::Tab => (Keysym::Tab, b'\t'),
        Key::Enter => (Keysym::Return, b'\r'),
        Key::Escape => (Keysym::Escape, 0x1b),
        _ => return None,
    };
    Some(KeyData {
        keysym,
        bytes: [byte, 0, 0, 0],
        len: 1,
    })
}

/// Writes `CSI 27 ; parm ; char ~` (`modifyOtherKey()` with `formatOtherKeys` 0).
fn write_csi_27(out: &mut Vec<u8>, parm: u32, c: u32) {
    out.extend_from_slice(b"\x1b[27;");
    push_decimal(out, parm);
    out.push(b';');
    push_decimal(out, c);
    out.push(b'~');
}

/// Tab with Shift is xterm's `XK_ISO_Left_Tab`, an editing key that sends backtab, `CSI Z`, or
/// `CSI 27 ; parm ; 9 ~` with other modifiers in states 2 and 3. xterm's state 1 sends backtab
/// for every modifier; Nero reports Ctrl, as it does for Tab, and Alt as other keys do in state 1.
fn left_tab(out: &mut Vec<u8>, x: &Xterm<'_>, evt_state: u16) {
    let mut state = evt_state;
    if x.mok == 1 {
        state &= SHIFT_MASK | CONTROL_MASK | MOD1_MASK;
        if x.opts.alt_esc_prefix {
            state &= !MOD1_MASK;
        }
    }
    if evt_state & MOD1_MASK != 0 && state & MOD1_MASK == 0 {
        out.push(0x1b);
    }
    if x.masked_param(state, SHIFT_MASK) != 0 {
        write_csi_27(out, x.param(state), u32::from(b'\t'));
    } else {
        out.extend_from_slice(b"\x1b[Z");
    }
}

/// Appends xterm's encoding of an ordinary key while the program requests modifyOtherKeys, and
/// returns whether the key is one (`Input()`).
pub(super) fn encode(out: &mut Vec<u8>, event: &KeyEvent<'_>, opts: &Options) -> bool {
    let mok = match opts.modify_other_keys {
        ModifyOtherKeys::Unset => return false,
        ModifyOtherKeys::One => 1,
        ModifyOtherKeys::Two => 2,
        ModifyOtherKeys::Three => 3,
    };
    let x = Xterm {
        opts,
        mok,
        min_mod: u16::from(mok < 3),
        mask: opts.modify_other_keys_mask,
    };
    let evt_state = x_state(event.mods);

    if event.key == Key::Tab && event.mods.contains(Mods::SHIFT) && event.utf8.is_empty() {
        left_tab(out, &x, evt_state);
        return true;
    }
    let Some(kd) = key_data(event, &x, evt_state) else {
        return false;
    };

    let modify_parm = if evt_state != 0 {
        x.param(evt_state)
    } else {
        0
    };
    let mut modified = kd;
    if x.modify_other_keys(evt_state, &mut modified, modify_parm) {
        let mod_state = x.allowed_char_modifiers(evt_state, &modified);
        if mod_state >= x.min_mod {
            // The character of the keysym; for BackSpace, Tab, Return and Escape the byte.
            // xterm looks the keysym up without the modifiers in the mask (`use_unmodified`), of
            // which only Shift changes it. The terminal knows the unshifted character only for a
            // letter (`get_unshifted_codepoint()`).
            let input_char = match kd.keysym {
                Keysym::Char(_)
                    if evt_state & x.mask & SHIFT_MASK != 0 && event.unshifted_codepoint != 0 =>
                {
                    event.unshifted_codepoint
                }
                Keysym::Char(c) => c,
                _ => u32::from(kd.bytes[0]),
            };
            // Alt that state 1 leaves to mode 1036 is an ESC prefix, as for the plain key;
            // xterm drops it.
            if x.mok == 1 && evt_state & MOD1_MASK != 0 && mod_state & MOD1_MASK == 0 {
                out.push(0x1b);
            }
            write_csi_27(out, x.param(mod_state), input_char);
            return true;
        }
    }

    // The plain key. xterm sends Alt as an ESC prefix with `metaSendsEscape` (mode 1036), and
    // without it unless `eightBitInput` sets the eighth bit, which Nero doesn't implement (#795).
    let mut bytes = kd.bytes();
    // `?` with Ctrl, which X11 leaves as it is, is DEL. Only the mask sends it as the plain key.
    if bytes == b"?" && evt_state & CONTROL_MASK != 0 {
        bytes = b"\x7f";
    }
    if evt_state & MOD1_MASK != 0 {
        out.push(0x1b);
    }
    out.extend_from_slice(bytes);
    true
}

#[cfg(test)]
mod tests {
    use super::super::key_encode::encode as encode_key;
    use super::*;

    /// The bytes that xterm 407 sends for each key that xdotool types under Xvfb, with
    /// `metaSendsEscape` on, as Nero's mode 1036 is by default: the key, then modifyOtherKeys states
    /// 1, 2 and 3 (#789 has the probe). xterm sends nothing for Alt with Return, its full-screen
    /// shortcut.
    #[rustfmt::skip]
    const XTERM: &[(&str, &str, &str, &str)] = &[
        ("a", "a", "a", "\x1b[27;1;97~"),
        ("shift+a", "A", "\x1b[27;2;65~", "\x1b[27;2;65~"),
        ("ctrl+a", "\x01", "\x1b[27;5;97~", "\x1b[27;5;97~"),
        ("ctrl+shift+a", "\x01", "\x1b[27;6;65~", "\x1b[27;6;65~"),
        ("alt+a", "\x1ba", "\x1b[27;3;97~", "\x1b[27;3;97~"),
        ("alt+shift+a", "\x1bA", "\x1b[27;4;65~", "\x1b[27;4;65~"),
        ("ctrl+alt+a", "\x1b\x01", "\x1b[27;7;97~", "\x1b[27;7;97~"),
        ("super+a", "a", "a", "\x1b[27;1;97~"),
        ("ctrl+super+a", "\x01", "\x1b[27;5;97~", "\x1b[27;5;97~"),
        ("shift+super+a", "A", "\x1b[27;2;65~", "\x1b[27;2;65~"),
        ("z", "z", "z", "\x1b[27;1;122~"),
        ("shift+z", "Z", "\x1b[27;2;90~", "\x1b[27;2;90~"),
        ("ctrl+z", "\x1a", "\x1b[27;5;122~", "\x1b[27;5;122~"),
        ("ctrl+shift+z", "\x1a", "\x1b[27;6;90~", "\x1b[27;6;90~"),
        ("alt+z", "\x1bz", "\x1b[27;3;122~", "\x1b[27;3;122~"),
        ("alt+shift+z", "\x1bZ", "\x1b[27;4;90~", "\x1b[27;4;90~"),
        ("ctrl+alt+z", "\x1b\x1a", "\x1b[27;7;122~", "\x1b[27;7;122~"),
        ("super+z", "z", "z", "\x1b[27;1;122~"),
        ("ctrl+super+z", "\x1a", "\x1b[27;5;122~", "\x1b[27;5;122~"),
        ("shift+super+z", "Z", "\x1b[27;2;90~", "\x1b[27;2;90~"),
        ("1", "1", "1", "\x1b[27;1;49~"),
        ("shift+1", "!", "!", "\x1b[27;2;33~"),
        ("ctrl+1", "\x1b[27;5;49~", "\x1b[27;5;49~", "\x1b[27;5;49~"),
        ("ctrl+shift+1", "\x1b[27;6;33~", "\x1b[27;6;33~", "\x1b[27;6;33~"),
        ("alt+1", "\x1b1", "\x1b[27;3;49~", "\x1b[27;3;49~"),
        ("alt+shift+1", "\x1b!", "\x1b[27;4;33~", "\x1b[27;4;33~"),
        ("ctrl+alt+1", "\x1b[27;5;49~", "\x1b[27;7;49~", "\x1b[27;7;49~"),
        ("super+1", "1", "1", "\x1b[27;1;49~"),
        ("ctrl+super+1", "\x1b[27;5;49~", "\x1b[27;5;49~", "\x1b[27;5;49~"),
        ("shift+super+1", "!", "!", "\x1b[27;2;33~"),
        ("ctrl+2", "\x00", "\x1b[27;5;50~", "\x1b[27;5;50~"),
        ("ctrl+3", "\x1b", "\x1b[27;5;51~", "\x1b[27;5;51~"),
        ("ctrl+4", "\x1c", "\x1b[27;5;52~", "\x1b[27;5;52~"),
        ("ctrl+5", "\x1d", "\x1b[27;5;53~", "\x1b[27;5;53~"),
        ("ctrl+6", "\x1e", "\x1b[27;5;54~", "\x1b[27;5;54~"),
        ("ctrl+7", "\x1f", "\x1b[27;5;55~", "\x1b[27;5;55~"),
        ("ctrl+8", "\x7f", "\x1b[27;5;56~", "\x1b[27;5;56~"),
        ("shift+3", "#", "#", "\x1b[27;2;35~"),
        ("ctrl+shift+3", "\x1b[27;6;35~", "\x1b[27;6;35~", "\x1b[27;6;35~"),
        ("ctrl+alt+3", "\x1b\x1b", "\x1b[27;7;51~", "\x1b[27;7;51~"),
        ("minus", "-", "-", "\x1b[27;1;45~"),
        ("shift+minus", "_", "\x1b[27;2;95~", "\x1b[27;2;95~"),
        ("ctrl+minus", "\x1b[27;5;45~", "\x1b[27;5;45~", "\x1b[27;5;45~"),
        ("ctrl+shift+minus", "\x1f", "\x1b[27;6;95~", "\x1b[27;6;95~"),
        ("alt+minus", "\x1b-", "\x1b[27;3;45~", "\x1b[27;3;45~"),
        ("alt+shift+minus", "\x1b_", "\x1b[27;4;95~", "\x1b[27;4;95~"),
        ("ctrl+alt+minus", "\x1b[27;5;45~", "\x1b[27;7;45~", "\x1b[27;7;45~"),
        ("super+minus", "-", "-", "\x1b[27;1;45~"),
        ("ctrl+super+minus", "\x1b[27;5;45~", "\x1b[27;5;45~", "\x1b[27;5;45~"),
        ("shift+super+minus", "_", "\x1b[27;2;95~", "\x1b[27;2;95~"),
        ("equal", "=", "=", "\x1b[27;1;61~"),
        ("shift+equal", "+", "+", "\x1b[27;2;43~"),
        ("ctrl+equal", "\x1b[27;5;61~", "\x1b[27;5;61~", "\x1b[27;5;61~"),
        ("ctrl+shift+equal", "\x1b[27;6;43~", "\x1b[27;6;43~", "\x1b[27;6;43~"),
        ("alt+equal", "\x1b=", "\x1b[27;3;61~", "\x1b[27;3;61~"),
        ("alt+shift+equal", "\x1b+", "\x1b[27;4;43~", "\x1b[27;4;43~"),
        ("ctrl+alt+equal", "\x1b[27;5;61~", "\x1b[27;7;61~", "\x1b[27;7;61~"),
        ("super+equal", "=", "=", "\x1b[27;1;61~"),
        ("ctrl+super+equal", "\x1b[27;5;61~", "\x1b[27;5;61~", "\x1b[27;5;61~"),
        ("shift+super+equal", "+", "+", "\x1b[27;2;43~"),
        ("bracketleft", "[", "[", "\x1b[27;1;91~"),
        ("shift+bracketleft", "{", "\x1b[27;2;123~", "\x1b[27;2;123~"),
        ("ctrl+bracketleft", "\x1b", "\x1b[27;5;91~", "\x1b[27;5;91~"),
        ("ctrl+shift+bracketleft", "\x1b", "\x1b[27;6;123~", "\x1b[27;6;123~"),
        ("alt+bracketleft", "\x1b[", "\x1b[27;3;91~", "\x1b[27;3;91~"),
        ("alt+shift+bracketleft", "\x1b{", "\x1b[27;4;123~", "\x1b[27;4;123~"),
        ("ctrl+alt+bracketleft", "\x1b\x1b", "\x1b[27;7;91~", "\x1b[27;7;91~"),
        ("super+bracketleft", "[", "[", "\x1b[27;1;91~"),
        ("ctrl+super+bracketleft", "\x1b", "\x1b[27;5;91~", "\x1b[27;5;91~"),
        ("shift+super+bracketleft", "{", "\x1b[27;2;123~", "\x1b[27;2;123~"),
        ("semicolon", ";", ";", "\x1b[27;1;59~"),
        ("shift+semicolon", ":", ":", "\x1b[27;2;58~"),
        ("ctrl+semicolon", "\x1b[27;5;59~", "\x1b[27;5;59~", "\x1b[27;5;59~"),
        ("ctrl+shift+semicolon", "\x1b[27;6;58~", "\x1b[27;6;58~", "\x1b[27;6;58~"),
        ("alt+semicolon", "\x1b;", "\x1b[27;3;59~", "\x1b[27;3;59~"),
        ("alt+shift+semicolon", "\x1b:", "\x1b[27;4;58~", "\x1b[27;4;58~"),
        ("ctrl+alt+semicolon", "\x1b[27;5;59~", "\x1b[27;7;59~", "\x1b[27;7;59~"),
        ("super+semicolon", ";", ";", "\x1b[27;1;59~"),
        ("ctrl+super+semicolon", "\x1b[27;5;59~", "\x1b[27;5;59~", "\x1b[27;5;59~"),
        ("shift+super+semicolon", ":", ":", "\x1b[27;2;58~"),
        ("apostrophe", "'", "'", "\x1b[27;1;39~"),
        ("shift+apostrophe", "\"", "\"", "\x1b[27;2;34~"),
        ("ctrl+apostrophe", "\x1b[27;5;39~", "\x1b[27;5;39~", "\x1b[27;5;39~"),
        ("ctrl+shift+apostrophe", "\x1b[27;6;34~", "\x1b[27;6;34~", "\x1b[27;6;34~"),
        ("alt+apostrophe", "\x1b'", "\x1b[27;3;39~", "\x1b[27;3;39~"),
        ("alt+shift+apostrophe", "\x1b\"", "\x1b[27;4;34~", "\x1b[27;4;34~"),
        ("ctrl+alt+apostrophe", "\x1b[27;5;39~", "\x1b[27;7;39~", "\x1b[27;7;39~"),
        ("super+apostrophe", "'", "'", "\x1b[27;1;39~"),
        ("ctrl+super+apostrophe", "\x1b[27;5;39~", "\x1b[27;5;39~", "\x1b[27;5;39~"),
        ("shift+super+apostrophe", "\"", "\"", "\x1b[27;2;34~"),
        ("comma", ",", ",", "\x1b[27;1;44~"),
        ("shift+comma", "<", "<", "\x1b[27;2;60~"),
        ("ctrl+comma", "\x1b[27;5;44~", "\x1b[27;5;44~", "\x1b[27;5;44~"),
        ("ctrl+shift+comma", "\x1b[27;6;60~", "\x1b[27;6;60~", "\x1b[27;6;60~"),
        ("alt+comma", "\x1b,", "\x1b[27;3;44~", "\x1b[27;3;44~"),
        ("alt+shift+comma", "\x1b<", "\x1b[27;4;60~", "\x1b[27;4;60~"),
        ("ctrl+alt+comma", "\x1b[27;5;44~", "\x1b[27;7;44~", "\x1b[27;7;44~"),
        ("super+comma", ",", ",", "\x1b[27;1;44~"),
        ("ctrl+super+comma", "\x1b[27;5;44~", "\x1b[27;5;44~", "\x1b[27;5;44~"),
        ("shift+super+comma", "<", "<", "\x1b[27;2;60~"),
        ("period", ".", ".", "\x1b[27;1;46~"),
        ("shift+period", ">", ">", "\x1b[27;2;62~"),
        ("ctrl+period", "\x1b[27;5;46~", "\x1b[27;5;46~", "\x1b[27;5;46~"),
        ("ctrl+shift+period", "\x1b[27;6;62~", "\x1b[27;6;62~", "\x1b[27;6;62~"),
        ("alt+period", "\x1b.", "\x1b[27;3;46~", "\x1b[27;3;46~"),
        ("alt+shift+period", "\x1b>", "\x1b[27;4;62~", "\x1b[27;4;62~"),
        ("ctrl+alt+period", "\x1b[27;5;46~", "\x1b[27;7;46~", "\x1b[27;7;46~"),
        ("super+period", ".", ".", "\x1b[27;1;46~"),
        ("ctrl+super+period", "\x1b[27;5;46~", "\x1b[27;5;46~", "\x1b[27;5;46~"),
        ("shift+super+period", ">", ">", "\x1b[27;2;62~"),
        ("slash", "/", "/", "\x1b[27;1;47~"),
        ("shift+slash", "?", "?", "\x1b[27;2;63~"),
        ("ctrl+slash", "\x1f", "\x1b[27;5;47~", "\x1b[27;5;47~"),
        ("ctrl+shift+slash", "\x1b[27;6;63~", "\x1b[27;6;63~", "\x1b[27;6;63~"),
        ("alt+slash", "\x1b/", "\x1b[27;3;47~", "\x1b[27;3;47~"),
        ("alt+shift+slash", "\x1b?", "\x1b[27;4;63~", "\x1b[27;4;63~"),
        ("ctrl+alt+slash", "\x1b\x1f", "\x1b[27;7;47~", "\x1b[27;7;47~"),
        ("super+slash", "/", "/", "\x1b[27;1;47~"),
        ("ctrl+super+slash", "\x1f", "\x1b[27;5;47~", "\x1b[27;5;47~"),
        ("shift+super+slash", "?", "?", "\x1b[27;2;63~"),
        ("grave", "`", "`", "\x1b[27;1;96~"),
        ("shift+grave", "~", "\x1b[27;2;126~", "\x1b[27;2;126~"),
        ("ctrl+grave", "\x00", "\x1b[27;5;96~", "\x1b[27;5;96~"),
        ("ctrl+shift+grave", "\x1e", "\x1b[27;6;126~", "\x1b[27;6;126~"),
        ("alt+grave", "\x1b`", "\x1b[27;3;96~", "\x1b[27;3;96~"),
        ("alt+shift+grave", "\x1b~", "\x1b[27;4;126~", "\x1b[27;4;126~"),
        ("ctrl+alt+grave", "\x1b\x00", "\x1b[27;7;96~", "\x1b[27;7;96~"),
        ("super+grave", "`", "`", "\x1b[27;1;96~"),
        ("ctrl+super+grave", "\x00", "\x1b[27;5;96~", "\x1b[27;5;96~"),
        ("shift+super+grave", "~", "\x1b[27;2;126~", "\x1b[27;2;126~"),
        ("backslash", "\\", "\\", "\x1b[27;1;92~"),
        ("shift+backslash", "|", "\x1b[27;2;124~", "\x1b[27;2;124~"),
        ("ctrl+backslash", "\x1c", "\x1b[27;5;92~", "\x1b[27;5;92~"),
        ("ctrl+shift+backslash", "\x1c", "\x1b[27;6;124~", "\x1b[27;6;124~"),
        ("alt+backslash", "\x1b\\", "\x1b[27;3;92~", "\x1b[27;3;92~"),
        ("alt+shift+backslash", "\x1b|", "\x1b[27;4;124~", "\x1b[27;4;124~"),
        ("ctrl+alt+backslash", "\x1b\x1c", "\x1b[27;7;92~", "\x1b[27;7;92~"),
        ("super+backslash", "\\", "\\", "\x1b[27;1;92~"),
        ("ctrl+super+backslash", "\x1c", "\x1b[27;5;92~", "\x1b[27;5;92~"),
        ("shift+super+backslash", "|", "\x1b[27;2;124~", "\x1b[27;2;124~"),
        ("space", " ", " ", "\x1b[27;1;32~"),
        ("shift+space", " ", "\x1b[27;2;32~", "\x1b[27;2;32~"),
        ("ctrl+space", "\x00", "\x1b[27;5;32~", "\x1b[27;5;32~"),
        ("ctrl+shift+space", "\x00", "\x1b[27;6;32~", "\x1b[27;6;32~"),
        ("alt+space", "\x1b ", "\x1b[27;3;32~", "\x1b[27;3;32~"),
        ("alt+shift+space", "\x1b ", "\x1b[27;4;32~", "\x1b[27;4;32~"),
        ("ctrl+alt+space", "\x1b\x00", "\x1b[27;7;32~", "\x1b[27;7;32~"),
        ("super+space", " ", " ", "\x1b[27;1;32~"),
        ("ctrl+super+space", "\x00", "\x1b[27;5;32~", "\x1b[27;5;32~"),
        ("shift+super+space", " ", "\x1b[27;2;32~", "\x1b[27;2;32~"),
        ("Return", "\x0d", "\x0d", "\x1b[27;1;13~"),
        ("shift+Return", "\x1b[27;2;13~", "\x1b[27;2;13~", "\x1b[27;2;13~"),
        ("ctrl+Return", "\x1b[27;5;13~", "\x1b[27;5;13~", "\x1b[27;5;13~"),
        ("ctrl+shift+Return", "\x1b[27;6;13~", "\x1b[27;6;13~", "\x1b[27;6;13~"),
        ("alt+Return", "", "", ""),
        ("alt+shift+Return", "", "", ""),
        ("ctrl+alt+Return", "", "", ""),
        ("super+Return", "\x0d", "\x0d", "\x1b[27;1;13~"),
        ("ctrl+super+Return", "\x1b[27;5;13~", "\x1b[27;5;13~", "\x1b[27;5;13~"),
        ("shift+super+Return", "\x1b[27;2;13~", "\x1b[27;2;13~", "\x1b[27;2;13~"),
        ("Tab", "\x09", "\x09", "\x1b[27;1;9~"),
        ("shift+Tab", "\x1b[Z", "\x1b[Z", "\x1b[27;2;9~"),
        ("ctrl+Tab", "\x1b[27;5;9~", "\x1b[27;5;9~", "\x1b[27;5;9~"),
        ("ctrl+shift+Tab", "\x1b[Z", "\x1b[27;6;9~", "\x1b[27;6;9~"),
        ("alt+Tab", "\x1b\x09", "\x1b[27;3;9~", "\x1b[27;3;9~"),
        ("alt+shift+Tab", "\x1b[Z", "\x1b[27;4;9~", "\x1b[27;4;9~"),
        ("ctrl+alt+Tab", "\x1b\x09", "\x1b[27;7;9~", "\x1b[27;7;9~"),
        ("super+Tab", "\x09", "\x09", "\x1b[27;1;9~"),
        ("ctrl+super+Tab", "\x1b[27;5;9~", "\x1b[27;5;9~", "\x1b[27;5;9~"),
        ("shift+super+Tab", "\x1b[Z", "\x1b[Z", "\x1b[27;2;9~"),
        ("BackSpace", "\x7f", "\x7f", "\x1b[27;1;127~"),
        ("shift+BackSpace", "\x7f", "\x1b[27;2;127~", "\x1b[27;2;127~"),
        ("ctrl+BackSpace", "\x08", "\x08", "\x1b[27;5;8~"),
        ("ctrl+shift+BackSpace", "\x08", "\x1b[27;6;8~", "\x1b[27;6;8~"),
        ("alt+BackSpace", "\x1b\x7f", "\x1b[27;3;127~", "\x1b[27;3;127~"),
        ("alt+shift+BackSpace", "\x1b\x7f", "\x1b[27;4;127~", "\x1b[27;4;127~"),
        ("ctrl+alt+BackSpace", "\x1b\x08", "\x1b[27;7;8~", "\x1b[27;7;8~"),
        ("super+BackSpace", "\x7f", "\x7f", "\x1b[27;1;127~"),
        ("ctrl+super+BackSpace", "\x08", "\x08", "\x1b[27;5;8~"),
        ("shift+super+BackSpace", "\x7f", "\x1b[27;2;127~", "\x1b[27;2;127~"),
        ("Escape", "\x1b", "\x1b", "\x1b[27;1;27~"),
        ("shift+Escape", "\x1b", "\x1b[27;2;27~", "\x1b[27;2;27~"),
        ("ctrl+Escape", "\x1b", "\x1b[27;5;27~", "\x1b[27;5;27~"),
        ("ctrl+shift+Escape", "\x1b", "\x1b[27;6;27~", "\x1b[27;6;27~"),
        ("alt+Escape", "\x1b\x1b", "\x1b[27;3;27~", "\x1b[27;3;27~"),
        ("alt+shift+Escape", "\x1b[27;2;27~", "\x1b[27;4;27~", "\x1b[27;4;27~"),
        ("ctrl+alt+Escape", "\x1b[27;5;27~", "\x1b[27;7;27~", "\x1b[27;7;27~"),
        ("super+Escape", "\x1b", "\x1b", "\x1b[27;1;27~"),
        ("ctrl+super+Escape", "\x1b", "\x1b[27;5;27~", "\x1b[27;5;27~"),
        ("shift+super+Escape", "\x1b", "\x1b[27;2;27~", "\x1b[27;2;27~"),
        ("Up", "\x1b[A", "\x1b[A", "\x1b[A"),
        ("shift+Up", "\x1b[1;2A", "\x1b[1;2A", "\x1b[1;2A"),
        ("ctrl+Up", "\x1b[1;5A", "\x1b[1;5A", "\x1b[1;5A"),
        ("Delete", "\x1b[3~", "\x1b[3~", "\x1b[3~"),
        ("shift+Delete", "\x1b[3;2~", "\x1b[3;2~", "\x1b[3;2~"),
        ("ctrl+Delete", "\x1b[3;5~", "\x1b[3;5~", "\x1b[3;5~"),
        ("KP_Enter", "\x0d", "\x0d", "\x0d"),
        ("shift+KP_Enter", "\x0d", "\x0d", "\x0d"),
        ("ctrl+KP_Enter", "\x0d", "\x0d", "\x0d"),
    ];

    /// Where Nero differs from `XTERM`: the key, the state and Nero's bytes. In state 1, xterm
    /// loses Alt on a `CSI 27` sequence and on backtab, and Ctrl on backtab and on Tab and Return
    /// with Alt; Nero keeps them, with an ESC prefix for Alt as mode 1036 sends it. For Alt with
    /// Return, Nero sends what xterm's rules give, with these changes.
    #[rustfmt::skip]
    const NERO: &[(&str, ModifyOtherKeys, &str)] = &[
        ("ctrl+alt+1", ModifyOtherKeys::One, "\x1b\x1b[27;5;49~"),
        ("ctrl+alt+minus", ModifyOtherKeys::One, "\x1b\x1b[27;5;45~"),
        ("ctrl+alt+equal", ModifyOtherKeys::One, "\x1b\x1b[27;5;61~"),
        ("ctrl+alt+semicolon", ModifyOtherKeys::One, "\x1b\x1b[27;5;59~"),
        ("ctrl+alt+apostrophe", ModifyOtherKeys::One, "\x1b\x1b[27;5;39~"),
        ("ctrl+alt+comma", ModifyOtherKeys::One, "\x1b\x1b[27;5;44~"),
        ("ctrl+alt+period", ModifyOtherKeys::One, "\x1b\x1b[27;5;46~"),
        ("alt+shift+Escape", ModifyOtherKeys::One, "\x1b\x1b[27;2;27~"),
        ("ctrl+alt+Escape", ModifyOtherKeys::One, "\x1b\x1b[27;5;27~"),
        ("ctrl+shift+Tab", ModifyOtherKeys::One, "\x1b[27;6;9~"),
        ("alt+shift+Tab", ModifyOtherKeys::One, "\x1b\x1b[Z"),
        ("ctrl+alt+Tab", ModifyOtherKeys::One, "\x1b\x1b[27;5;9~"),
        ("alt+Return", ModifyOtherKeys::One, "\x1b\r"),
        ("alt+Return", ModifyOtherKeys::Two, "\x1b[27;3;13~"),
        ("alt+Return", ModifyOtherKeys::Three, "\x1b[27;3;13~"),
        ("alt+shift+Return", ModifyOtherKeys::One, "\x1b\x1b[27;2;13~"),
        ("alt+shift+Return", ModifyOtherKeys::Two, "\x1b[27;4;13~"),
        ("alt+shift+Return", ModifyOtherKeys::Three, "\x1b[27;4;13~"),
        ("ctrl+alt+Return", ModifyOtherKeys::One, "\x1b\x1b[27;5;13~"),
        ("ctrl+alt+Return", ModifyOtherKeys::Two, "\x1b[27;7;13~"),
        ("ctrl+alt+Return", ModifyOtherKeys::Three, "\x1b[27;7;13~"),
    ];

    /// The key event of an xdotool key name as X11 reports it: Shift selects the shifted
    /// character, and the unshifted codepoint is the character without Shift.
    fn event_of(name: &str) -> (Key, &'static str, u32, Mods) {
        let mut mods = Mods::NONE;
        let mut parts: Vec<&str> = name.split('+').collect();
        let base = parts.pop().unwrap();
        for part in parts {
            mods |= match part {
                "shift" => Mods::SHIFT,
                "ctrl" => Mods::CTRL,
                "alt" => Mods::ALT,
                "super" => Mods::SUPER,
                _ => panic!("{name}"),
            };
        }
        let shift = mods.contains(Mods::SHIFT);
        let (lower, upper) = match base {
            "Return" => return (Key::Enter, "", 0, mods),
            "Tab" => return (Key::Tab, "", 0, mods),
            "BackSpace" => return (Key::Backspace, "", 0, mods),
            "Escape" => return (Key::Escape, "", 0, mods),
            "Up" => return (Key::ArrowUp, "", 0, mods),
            "Delete" => return (Key::Delete, "", 0, mods),
            "KP_Enter" => return (Key::NumpadEnter, "", 0, mods),
            "a" => ("a", "A"),
            "z" => ("z", "Z"),
            "1" => ("1", "!"),
            "2" => ("2", "@"),
            "3" => ("3", "#"),
            "4" => ("4", "$"),
            "5" => ("5", "%"),
            "6" => ("6", "^"),
            "7" => ("7", "&"),
            "8" => ("8", "*"),
            "minus" => ("-", "_"),
            "equal" => ("=", "+"),
            "bracketleft" => ("[", "{"),
            "semicolon" => (";", ":"),
            "apostrophe" => ("'", "\""),
            "comma" => (",", "<"),
            "period" => (".", ">"),
            "slash" => ("/", "?"),
            "grave" => ("`", "~"),
            "backslash" => ("\\", "|"),
            "space" => (" ", " "),
            _ => panic!("{name}"),
        };
        let text = if shift { upper } else { lower };
        let unshifted = lower.chars().next().map_or(0, u32::from);
        (Key::Unidentified, text, unshifted, mods)
    }

    fn enc(name: &str, opts: Options) -> String {
        let (key, text, unshifted_codepoint, mods) = event_of(name);
        let event = KeyEvent {
            key,
            mods,
            utf8: text.as_bytes(),
            unshifted_codepoint,
            consumed_mods: Mods::NONE,
        };
        let mut out = Vec::new();
        encode_key(&mut out, &event, &opts);
        String::from_utf8(out).unwrap()
    }

    fn mok(modify_other_keys: ModifyOtherKeys) -> Options {
        Options {
            modify_other_keys,
            alt_esc_prefix: true,
            ..Options::default()
        }
    }

    #[test]
    fn keys_like_xterm() {
        use ModifyOtherKeys::{One, Three, Two};
        for &(name, one, two, three) in XTERM {
            for (state, xterm) in [(One, one), (Two, two), (Three, three)] {
                let want = NERO
                    .iter()
                    .find(|&&(key, s, _)| key == name && s == state)
                    .map_or(xterm, |&(_, _, nero)| nero);
                assert_eq!(enc(name, mok(state)), want, "{name} {state:?}");
            }
        }
        for &(name, state, nero) in NERO {
            let &(_, one, two, three) = XTERM.iter().find(|row| row.0 == name).unwrap();
            let xterm = match state {
                One => one,
                Two => two,
                _ => three,
            };
            assert_ne!(nero, xterm, "{name} {state:?}");
        }
    }

    fn enc_text(text: &str, mods: Mods, opts: Options) -> String {
        let event = KeyEvent {
            key: Key::Unidentified,
            mods,
            utf8: text.as_bytes(),
            unshifted_codepoint: 0,
            consumed_mods: Mods::NONE,
        };
        let mut out = Vec::new();
        encode_key(&mut out, &event, &opts);
        String::from_utf8(out).unwrap()
    }

    // Without mode 1036, Alt is in the parameter where xterm reports it, and an ESC prefix on a key
    // or a `CSI 27` sequence that leaves it out, as xterm sends it without `eightBitInput` (#795).
    #[test]
    fn alt_without_mode_1036() {
        let one = Options {
            alt_esc_prefix: false,
            ..mok(ModifyOtherKeys::One)
        };
        assert_eq!(enc("alt+a", one), "\x1ba");
        assert_eq!(enc("alt+shift+a", one), "\x1bA");
        assert_eq!(enc("alt+space", one), "\x1b ");
        assert_eq!(enc("ctrl+alt+a", one), "\x1b\x01");
        assert_eq!(enc("ctrl+alt+1", one), "\x1b[27;7;49~");
        assert_eq!(enc("alt+Escape", one), "\x1b\x1b");
        assert_eq!(enc("alt+shift+Escape", one), "\x1b[27;4;27~");
        assert_eq!(enc("ctrl+alt+Tab", one), "\x1b\x1b[27;5;9~");
        assert_eq!(enc("alt+shift+Tab", one), "\x1b[27;4;9~");
        let two = Options {
            alt_esc_prefix: false,
            ..mok(ModifyOtherKeys::Two)
        };
        assert_eq!(enc("alt+a", two), "\x1b[27;3;97~");
    }

    // With DECBKM, BackSpace sends BS and Ctrl+BackSpace DEL (xterm's backarrow toggle).
    #[test]
    fn backspace_decbkm() {
        for state in [ModifyOtherKeys::One, ModifyOtherKeys::Two] {
            let opts = Options {
                backarrow_key_mode: true,
                ..mok(state)
            };
            assert_eq!(enc("BackSpace", opts), "\x08", "{state:?}");
            assert_eq!(enc("ctrl+BackSpace", opts), "\x7f", "{state:?}");
        }
        let one = Options {
            backarrow_key_mode: true,
            ..mok(ModifyOtherKeys::One)
        };
        assert_eq!(enc("shift+BackSpace", one), "\x08");
        let two = Options {
            backarrow_key_mode: true,
            ..mok(ModifyOtherKeys::Two)
        };
        assert_eq!(enc("shift+BackSpace", two), "\x1b[27;2;8~");
        assert_eq!(enc("ctrl+shift+BackSpace", two), "\x1b[27;6;127~");
        let three = Options {
            backarrow_key_mode: true,
            ..mok(ModifyOtherKeys::Three)
        };
        assert_eq!(enc("BackSpace", three), "\x1b[27;1;8~");
        assert_eq!(enc("ctrl+BackSpace", three), "\x1b[27;5;127~");
    }

    /// The modifier mask (`CSI > 4 ; Pv : Pm m`): the mask, the state, the key and the bytes that
    /// xterm 407 sends, typed as for `XTERM` (#775 has the probe). A key whose one modifier the mask
    /// has sends no `CSI 27` sequence, and a masked Shift doesn't select the character. BackSpace
    /// that the backarrow toggle turns into the editing key Delete isn't affected. xterm 407 sent
    /// Alt+a as an 8-bit character, as its `metaSendsEscape` was off; with it, as with Nero's mode
    /// 1036 here, Alt is an ESC prefix. `event_of` gives the unshifted character of every key, as
    /// X11 does, where the terminal gives it only for a letter.
    #[test]
    fn modifier_mask() {
        use ModifyOtherKeys::{One, Three, Two};
        #[rustfmt::skip]
        const CASES: &[(u16, ModifyOtherKeys, &str, &str)] = &[
            (1, Two, "shift+a", "A"),
            (1, Two, "ctrl+shift+a", "\x1b[27;6;97~"),
            (1, Two, "ctrl+shift+1", "\x1b[27;6;49~"),
            (1, Two, "shift+Return", "\r"),
            (1, Two, "shift+Escape", "\x1b"),
            (1, Two, "shift+space", " "),
            (1, Two, "shift+BackSpace", "\x1b[27;2;127~"),
            (8, Two, "alt+BackSpace", "\x1b[27;3;127~"),
            (4, Two, "ctrl+a", "\x01"),
            (4, Two, "ctrl+Tab", "\t"),
            (4, Two, "ctrl+space", " "),
            (8, Two, "alt+a", "\x1ba"),
            (8, Two, "ctrl+alt+a", "\x1b[27;7;97~"),
            (5, Two, "ctrl+shift+a", "\x1b[27;6;97~"),
            (1, One, "shift+Return", "\r"),
            (1, One, "ctrl+shift+1", "\x1b[27;6;49~"),
            // Lock (2) isn't a modifier of Nero's keys, and Super (64) isn't reported.
            (2, Two, "alt+a", "\x1b[27;3;97~"),
            (64, Two, "super+a", "a"),
            (64, Two, "ctrl+super+a", "\x1b[27;5;97~"),
            // In state 3, from xterm 414's source: a masked modifier is left out of the
            // parameter, so Alt doesn't become an ESC prefix either.
            (1, Three, "shift+a", "\x1b[27;1;97~"),
            (8, Three, "alt+a", "\x1b[27;1;97~"),
        ];
        for &(mask, state, name, want) in CASES {
            let opts = Options {
                modify_other_keys_mask: mask,
                ..mok(state)
            };
            assert_eq!(enc(name, opts), want, "{mask} {state:?} {name}");
        }
        // `?` with Ctrl alone is DEL as the plain key.
        let opts = Options {
            modify_other_keys_mask: 4,
            ..mok(Two)
        };
        assert_eq!(enc_text("?", Mods::CTRL, opts), "\x7f");
        assert_eq!(enc_text("?", Mods::CTRL, mok(Two)), "\x1b[27;5;63~");
        // Without an unshifted codepoint, a masked Shift leaves the character.
        let shift = Options {
            modify_other_keys_mask: 1,
            ..mok(Two)
        };
        assert_eq!(
            enc_text("A", Mods::CTRL | Mods::SHIFT, shift),
            "\x1b[27;6;65~"
        );
        // With DECBKM set, Backspace without Ctrl stays BackSpace, an ordinary key.
        let bkm = Options {
            backarrow_key_mode: true,
            modify_other_keys_mask: 1,
            ..mok(Two)
        };
        assert_eq!(enc("shift+BackSpace", bkm), "\x08");
        assert_eq!(enc("ctrl+shift+BackSpace", bkm), "\x1b[27;6;127~");
    }

    // A character outside ASCII is its codepoint, which X11 doesn't translate with Ctrl.
    #[test]
    fn non_ascii_keys() {
        for state in [ModifyOtherKeys::One, ModifyOtherKeys::Two] {
            assert_eq!(enc_text("\u{e9}", Mods::CTRL, mok(state)), "\x1b[27;5;233~");
            assert_eq!(
                enc_text("\u{436}", Mods::CTRL, mok(state)),
                "\x1b[27;5;1078~"
            );
        }
        assert_eq!(
            enc_text("\u{e9}", Mods::ALT, mok(ModifyOtherKeys::One)),
            "\x1b\u{e9}"
        );
        assert_eq!(
            enc_text("\u{e9}", Mods::ALT, mok(ModifyOtherKeys::Two)),
            "\x1b[27;3;233~"
        );
        assert_eq!(
            enc_text("\u{e9}", Mods::NONE, mok(ModifyOtherKeys::Two)),
            "\u{e9}"
        );
    }

    // Text that isn't one key, such as composed or committed text, and a control character keep
    // the encoding without a request.
    #[test]
    fn other_text_unchanged() {
        let unset = mok(ModifyOtherKeys::Unset);
        for state in [
            ModifyOtherKeys::One,
            ModifyOtherKeys::Two,
            ModifyOtherKeys::Three,
        ] {
            for (text, mods) in [("e\u{301}", Mods::CTRL), ("\x01", Mods::CTRL)] {
                assert_eq!(
                    enc_text(text, mods, mok(state)),
                    enc_text(text, mods, unset),
                    "{text:?} {state:?}"
                );
            }
            let event = KeyEvent {
                key: Key::Enter,
                mods: Mods::NONE,
                utf8: b"A",
                unshifted_codepoint: 0,
                consumed_mods: Mods::NONE,
            };
            let mut out = Vec::new();
            encode_key(&mut out, &event, &mok(state));
            assert_eq!(out, b"A", "{state:?}");
        }
    }
}
