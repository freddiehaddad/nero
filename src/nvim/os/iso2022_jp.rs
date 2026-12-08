#![forbid(unsafe_code)]

//! ISO-2022-JP, ISO-2022-JP-1 and ISO-2022-JP-2, as GNU libiconv converts
//! them: escape sequences switch the character set of the 7-bit bytes
//! after them.

use super::chinese::Chinese;
use super::dbcs::{DecodeError, Encoded};
use super::jis::{jis_x0212, jis_x0212_position};
use super::korean::Korean;
use super::shift_jis::{jis_x0208, jis_x0208_position};
use super::single_byte::{self, SingleByte};

const ESC: u8 = 0x1b;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Jp,
    /// Adds JIS X 0212.
    Jp1,
    /// Adds JIS X 0201 katakana, GB 2312, KS C 5601, and the upper halves
    /// of ISO-8859-1 and ISO-8859-7.
    Jp2,
}

/// A character set designated to G0, the set of the bytes that follow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Charset {
    Ascii,
    /// JIS X 0201 Roman: ASCII with a yen sign and an overline.
    Roman,
    /// JIS X 0201 katakana.
    Katakana,
    X0208,
    X0212,
    Gb2312,
    Ksc5601,
}

impl Charset {
    fn escape(self) -> &'static [u8] {
        match self {
            Self::Ascii => b"\x1b(B",
            Self::Roman => b"\x1b(J",
            Self::Katakana => b"\x1b(I",
            Self::X0208 => b"\x1b$B",
            Self::X0212 => b"\x1b$(D",
            Self::Gb2312 => b"\x1b$A",
            Self::Ksc5601 => b"\x1b$(C",
        }
    }

    fn width(self) -> usize {
        match self {
            Self::Ascii | Self::Roman | Self::Katakana => 1,
            Self::X0208 | Self::X0212 | Self::Gb2312 | Self::Ksc5601 => 2,
        }
    }

    fn decode_byte(self, byte: u8) -> Option<char> {
        match (self, byte) {
            (_, 0x80..) => None,
            (Self::Roman, 0x5c) => Some('\u{a5}'),
            (Self::Roman, 0x7e) => Some('\u{203e}'),
            (Self::Ascii | Self::Roman, _) => Some(char::from(byte)),
            (Self::Katakana, 0x21..=0x5f) => char::from_u32(0xff61 + u32::from(byte - 0x21)),
            _ => None,
        }
    }

    fn decode_pair(self, pair: [u8; 2]) -> Option<char> {
        let [row, cell] = pair.map(|b| b.wrapping_sub(0x20));
        match self {
            Self::X0208 => jis_x0208(row, cell),
            Self::X0212 => jis_x0212(row, cell),
            Self::Gb2312 => Some(Chinese::Gb2312.decode(&pair).ok()?.0),
            Self::Ksc5601 => Some(Korean::KsX1001.decode(&pair).ok()?.0),
            Self::Ascii | Self::Roman | Self::Katakana => None,
        }
    }
}

/// An ISO-8859 upper half designated to G2. Each of its characters follows
/// the single shift ESC N.
#[derive(Clone, Copy, PartialEq, Eq)]
enum G2 {
    Latin1,
    Greek,
}

impl G2 {
    fn escape(self) -> &'static [u8] {
        match self {
            Self::Latin1 => b"\x1b.A",
            Self::Greek => b"\x1b.F",
        }
    }

    fn set(self) -> SingleByte {
        const LATIN1: SingleByte = SingleByte::named("iso-8859-1");
        const GREEK: SingleByte = SingleByte::named("iso-8859-7");
        match self {
            Self::Latin1 => LATIN1,
            Self::Greek => GREEK,
        }
    }

    fn decode(self, byte: u8) -> Option<char> {
        if byte >= 0x80 {
            return None;
        }
        self.set().decode(byte | 0x80)
    }

    fn encode(self, ch: char) -> Option<u8> {
        match self.set().encode(ch)? {
            single_byte::Encoded::Byte(byte @ 0x80..) => Some(byte - 0x80),
            _ => None,
        }
    }
}

/// The language that tag characters select in ISO-2022-JP-2, which decides
/// the character sets the writer prefers, or how much of a language tag has
/// been read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Untagged,
    Ja,
    Ko,
    Zh,
    /// After LANGUAGE TAG.
    Start,
    J,
    K,
    Z,
}

impl Tag {
    fn partial(self) -> bool {
        matches!(self, Self::Start | Self::J | Self::K | Self::Z)
    }

    fn next(self, tag: char) -> Self {
        match ((tag as u32 & 0x7f) as u8).to_ascii_lowercase() {
            0x01 => Self::Start,
            0x7f => Self::Untagged,
            b'j' if self == Self::Start => Self::J,
            b'a' if self == Self::J => Self::Ja,
            b'k' if self == Self::Start => Self::K,
            b'o' if self == Self::K => Self::Ko,
            b'z' if self == Self::Start => Self::Z,
            b'h' if self == Self::Z => Self::Zh,
            _ if self.partial() => Self::Untagged,
            _ => self,
        }
    }
}

enum Escape {
    G0(Charset, usize),
    G2(G2),
    /// ESC N and the byte of a G2 character.
    SingleShift(u8),
}

/// Where to write a character: in a set designated to G0, or after a single
/// shift into G2.
enum Target {
    G0(Charset, [u8; 2]),
    G2(G2, u8),
}

fn european(ch: char) -> Option<Target> {
    [G2::Latin1, G2::Greek]
        .into_iter()
        .find_map(|set| Some(Target::G2(set, set.encode(ch)?)))
}

fn pair(charset: Charset, encoded: Encoded) -> Option<Target> {
    match encoded {
        Encoded::Pair(pair) => Some(Target::G0(charset, pair)),
        _ => None,
    }
}

fn chinese(ch: char) -> Option<Target> {
    pair(Charset::Gb2312, Chinese::Gb2312.encode(ch)?)
}

fn korean(ch: char) -> Option<Target> {
    pair(Charset::Ksc5601, Korean::KsX1001.encode(ch)?)
}

fn katakana(ch: char) -> Option<Target> {
    let offset = u32::from(ch).checked_sub(0xff61).filter(|&i| i < 0x3f)?;
    Some(Target::G0(Charset::Katakana, [0x21 + offset as u8, 0]))
}

/// A converter and its shift state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Iso2022Jp {
    variant: Variant,
    charset: Charset,
    g2: Option<G2>,
    tag: Tag,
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

fn put(out: &mut [u8; 8], len: &mut usize, bytes: &[u8]) {
    out[*len..*len + bytes.len()].copy_from_slice(bytes);
    *len += bytes.len();
}

impl Iso2022Jp {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        let variant = match name {
            "iso-2022-jp" | "csiso2022jp" => Variant::Jp,
            "iso-2022-jp-1" => Variant::Jp1,
            "iso-2022-jp-2" | "csiso2022jp2" => Variant::Jp2,
            _ => return None,
        };
        Some(Self {
            variant,
            charset: Charset::Ascii,
            g2: None,
            tag: Tag::Untagged,
        })
    }

    pub(super) fn reset(&mut self) {
        self.charset = Charset::Ascii;
        self.g2 = None;
        self.tag = Tag::Untagged;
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
    fn escape(self, src: &[u8]) -> Result<Escape, DecodeError> {
        let x0212 = self.variant != Variant::Jp;
        let jp2 = self.variant == Variant::Jp2;
        Ok(match src {
            [_, b'(', b'B', ..] => Escape::G0(Charset::Ascii, 3),
            [_, b'(', b'J', ..] => Escape::G0(Charset::Roman, 3),
            [_, b'(', b'I', ..] if jp2 => Escape::G0(Charset::Katakana, 3),
            [_, b'$', b'@' | b'B', ..] => Escape::G0(Charset::X0208, 3),
            [_, b'$', b'A', ..] if jp2 => Escape::G0(Charset::Gb2312, 3),
            [_, b'$', b'(', b'D', ..] if x0212 => Escape::G0(Charset::X0212, 4),
            [_, b'$', b'(', b'C', ..] if jp2 => Escape::G0(Charset::Ksc5601, 4),
            [_, b'$', b'('] if x0212 => return Err(DecodeError::Incomplete),
            [_, b'.', b'A', ..] if jp2 => Escape::G2(G2::Latin1),
            [_, b'.', b'F', ..] if jp2 => Escape::G2(G2::Greek),
            [_, b'N', byte, ..] if jp2 => Escape::SingleShift(*byte),
            [_] | [_, _] => return Err(DecodeError::Incomplete),
            _ => return Err(DecodeError::Invalid),
        })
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
                Ok(Escape::G0(charset, len)) => {
                    self.charset = charset;
                    start += len;
                }
                Ok(Escape::G2(set)) => {
                    self.g2 = Some(set);
                    start += 3;
                }
                Ok(Escape::SingleShift(byte)) => {
                    return match self.g2.and_then(|set| set.decode(byte)) {
                        Some(ch) => Decoded::Char(ch, start + 3),
                        None => Decoded::Invalid(start),
                    };
                }
                Err(DecodeError::Incomplete) => return wait(start),
                Err(DecodeError::Invalid) => return Decoded::Invalid(start),
            }
        }
        let Some(&byte) = src.get(start) else {
            return wait(start);
        };
        if self.charset.width() == 1 {
            let Some(ch) = self.charset.decode_byte(byte) else {
                return Decoded::Invalid(start);
            };
            // A new line ends the G2 designation.
            if matches!(ch, '\n' | '\r') {
                self.g2 = None;
            }
            return Decoded::Char(ch, start + 1);
        }
        let Some(&second) = src.get(start + 1) else {
            return wait(start);
        };
        match self.charset.decode_pair([byte, second]) {
            Some(ch) => Decoded::Char(ch, start + 2),
            None => Decoded::Invalid(start),
        }
    }

    /// Finds the Japanese set to write `ch` in.
    fn japanese(self, ch: char) -> Option<Target> {
        let (charset, (row, cell)) = match ch {
            '\u{a5}' => return Some(Target::G0(Charset::Roman, [0x5c, 0])),
            '\u{203e}' => return Some(Target::G0(Charset::Roman, [0x7e, 0])),
            _ => match jis_x0208_position(ch) {
                Some(at) => (Charset::X0208, at),
                None if self.variant != Variant::Jp => (Charset::X0212, jis_x0212_position(ch)?),
                None => return None,
            },
        };
        Some(Target::G0(charset, [row + 0x20, cell + 0x20]))
    }

    /// Finds where to write `ch`, which is neither ASCII nor a tag, trying
    /// character sets in libiconv's order.
    fn target(self, ch: char) -> Option<Target> {
        if self.variant != Variant::Jp2 {
            return self.japanese(ch);
        }
        let japanese = || self.japanese(ch);
        match self.tag {
            Tag::Ko => korean(ch)
                .or_else(|| european(ch))
                .or_else(japanese)
                .or_else(|| chinese(ch)),
            Tag::Zh => chinese(ch)
                .or_else(|| european(ch))
                .or_else(japanese)
                .or_else(|| korean(ch)),
            _ => japanese()
                .or_else(|| european(ch))
                .or_else(|| chinese(ch))
                .or_else(|| korean(ch)),
        }
        // RFC 1554 lacks JIS X 0201 katakana, so it comes last.
        .or_else(|| katakana(ch))
    }

    /// Writes a character of `charset`, after the escape sequence that
    /// designates the set if it is not designated already.
    fn write_g0(&mut self, charset: Charset, bytes: [u8; 2], out: &mut [u8; 8]) -> usize {
        let mut len = 0;
        if charset != self.charset {
            put(out, &mut len, charset.escape());
        }
        // Only the width of the set counts; the scratch buffer has room for
        // both bytes after any escape sequence.
        out[len..len + 2].copy_from_slice(&bytes);
        self.charset = charset;
        len + charset.width()
    }

    /// Writes a G2 character after the single shift ESC N, and before that
    /// the escape sequence that designates the set if needed.
    fn write_g2(&mut self, set: G2, byte: u8, out: &mut [u8; 8]) -> usize {
        let mut len = 0;
        if self.g2 != Some(set) {
            put(out, &mut len, set.escape());
        }
        put(out, &mut len, &[ESC, b'N', byte]);
        self.g2 = Some(set);
        len
    }

    /// Encodes `ch` after the escape sequence of its character set, when
    /// that differs from the current one.
    pub(super) fn encode(&mut self, ch: char, out: &mut [u8; 8]) -> Option<usize> {
        let len = match ch {
            '\0'..='\u{7f}' => {
                // A new line ends the G2 designation.
                if matches!(ch, '\n' | '\r') {
                    self.g2 = None;
                }
                self.write_g0(Charset::Ascii, [ch as u8, 0], out)
            }
            '\u{e0000}'..='\u{e007f}' => {
                // libiconv drops tag characters, but ISO-2022-JP-2 follows
                // the language they select.
                if self.variant == Variant::Jp2 {
                    self.tag = self.tag.next(ch);
                }
                return Some(0);
            }
            _ => match self.target(ch)? {
                Target::G0(charset, bytes) => self.write_g0(charset, bytes, out),
                Target::G2(set, byte) => self.write_g2(set, byte, out),
            },
        };
        // A character ends a partial language tag.
        if self.tag.partial() {
            self.tag = Tag::Untagged;
        }
        Some(len)
    }
}
