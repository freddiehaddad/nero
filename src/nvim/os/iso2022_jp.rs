#![forbid(unsafe_code)]

//! ISO-2022-JP and ISO-2022-JP-1, as GNU libiconv converts them: escape
//! sequences switch the character set of the 7-bit bytes after them.

use super::dbcs::DecodeError;
use super::jis::{jis_x0212, jis_x0212_position};
use super::shift_jis::{jis_x0208, jis_x0208_position};

const ESC: u8 = 0x1b;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Jp,
    /// Adds JIS X 0212.
    Jp1,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Charset {
    Ascii,
    /// JIS X 0201 Roman: ASCII with a yen sign and an overline.
    Roman,
    X0208,
    X0212,
}

impl Charset {
    fn escape(self) -> &'static [u8] {
        match self {
            Self::Ascii => b"\x1b(B",
            Self::Roman => b"\x1b(J",
            Self::X0208 => b"\x1b$B",
            Self::X0212 => b"\x1b$(D",
        }
    }

    fn width(self) -> usize {
        match self {
            Self::Ascii | Self::Roman => 1,
            Self::X0208 | Self::X0212 => 2,
        }
    }
}

/// A converter and the character set that its next bytes are in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Iso2022Jp {
    variant: Variant,
    charset: Charset,
}

pub(super) enum Decoded {
    /// A character and the bytes up to its end, escape sequences included.
    Char(char, usize),
    /// Escape sequences with nothing after them yet.
    Shift(usize),
    Incomplete,
    /// Invalid bytes after this many bytes of escape sequences.
    Invalid(usize),
}

impl Iso2022Jp {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        let variant = match name {
            "iso-2022-jp" | "csiso2022jp" => Variant::Jp,
            "iso-2022-jp-1" => Variant::Jp1,
            _ => return None,
        };
        Some(Self {
            variant,
            charset: Charset::Ascii,
        })
    }

    pub(super) fn reset(&mut self) {
        self.charset = Charset::Ascii;
    }

    /// The escape sequence that returns written text to ASCII.
    pub(super) fn reset_sequence(self) -> &'static [u8] {
        if self.charset == Charset::Ascii {
            &[]
        } else {
            Charset::Ascii.escape()
        }
    }

    /// Reads the escape sequence at the start of `src`.
    fn escape(self, src: &[u8]) -> Result<(Charset, usize), DecodeError> {
        let jp1 = self.variant == Variant::Jp1;
        match src {
            [_, b'(', b'B', ..] => Ok((Charset::Ascii, 3)),
            [_, b'(', b'J', ..] => Ok((Charset::Roman, 3)),
            [_, b'$', b'@' | b'B', ..] => Ok((Charset::X0208, 3)),
            [_, b'$', b'(', b'D', ..] if jp1 => Ok((Charset::X0212, 4)),
            [_, b'$', b'('] if jp1 => Err(DecodeError::Incomplete),
            [_] | [_, _] => Err(DecodeError::Incomplete),
            _ => Err(DecodeError::Invalid),
        }
    }

    /// Decodes the next character, switching character sets at the escape
    /// sequences before it.
    pub(super) fn decode(&mut self, src: &[u8]) -> Decoded {
        let wait = |start| {
            if start == 0 {
                Decoded::Incomplete
            } else {
                Decoded::Shift(start)
            }
        };
        let mut start = 0;
        while src.get(start) == Some(&ESC) {
            match self.escape(&src[start..]) {
                Ok((charset, len)) => {
                    self.charset = charset;
                    start += len;
                }
                Err(DecodeError::Incomplete) => return wait(start),
                Err(DecodeError::Invalid) => return Decoded::Invalid(start),
            }
        }
        let Some(&byte) = src.get(start) else {
            return wait(start);
        };
        let lookup = match self.charset {
            _ if self.charset.width() == 1 && byte >= 0x80 => return Decoded::Invalid(start),
            Charset::Ascii => return Decoded::Char(char::from(byte), start + 1),
            Charset::Roman => {
                let ch = match byte {
                    0x5c => '\u{a5}',
                    0x7e => '\u{203e}',
                    _ => char::from(byte),
                };
                return Decoded::Char(ch, start + 1);
            }
            Charset::X0208 => jis_x0208,
            Charset::X0212 => jis_x0212,
        };
        let Some(&second) = src.get(start + 1) else {
            return wait(start);
        };
        match lookup(byte.wrapping_sub(0x20), second.wrapping_sub(0x20)) {
            Some(ch) => Decoded::Char(ch, start + 2),
            None => Decoded::Invalid(start),
        }
    }

    /// Encodes `ch` after the escape sequence of its character set, when
    /// that differs from the current one.
    pub(super) fn encode(&mut self, ch: char, out: &mut [u8; 8]) -> Option<usize> {
        let position = |(row, cell): (u8, u8)| [row + 0x20, cell + 0x20];
        let (charset, bytes) = match ch {
            '\0'..='\u{7f}' => (Charset::Ascii, [ch as u8, 0]),
            '\u{a5}' => (Charset::Roman, [0x5c, 0]),
            '\u{203e}' => (Charset::Roman, [0x7e, 0]),
            // libiconv drops tag characters.
            '\u{e0000}'..='\u{e007f}' => return Some(0),
            _ => match jis_x0208_position(ch) {
                Some(at) => (Charset::X0208, position(at)),
                None if self.variant == Variant::Jp1 => {
                    (Charset::X0212, position(jis_x0212_position(ch)?))
                }
                None => return None,
            },
        };
        let mut len = 0;
        if charset != self.charset {
            let escape = charset.escape();
            out[..escape.len()].copy_from_slice(escape);
            len = escape.len();
        }
        let width = charset.width();
        out[len..len + width].copy_from_slice(&bytes[..width]);
        self.charset = charset;
        Some(len + width)
    }
}
