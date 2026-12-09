#![forbid(unsafe_code)]

use super::dbcs::Encoded;
use super::iso2022_jp::Decoded;
use super::korean::Korean;

const DESIGNATE: &[u8; 4] = b"\x1b$)C";

#[derive(Clone, Copy, Default)]
pub(super) struct Iso2022Kr {
    designated: bool,
    shifted: bool,
}

impl Iso2022Kr {
    pub(super) fn reset_sequence(self) -> &'static [u8] {
        if self.shifted { b"\x0f" } else { b"" }
    }

    pub(super) fn decode(&mut self, src: &[u8]) -> Decoded {
        let mut i = 0;
        loop {
            let rest = &src[i..];
            let incomplete = if i == 0 {
                Decoded::Incomplete
            } else {
                Decoded::Shift(i)
            };
            match rest {
                [] => return incomplete,
                [0x1b, ..] if rest.len() < DESIGNATE.len() => return incomplete,
                [0x1b, ..] if rest.starts_with(DESIGNATE) => {
                    self.designated = true;
                    i += DESIGNATE.len();
                    continue;
                }
                [0x1b, ..] => return Decoded::Invalid(i),
                [0x0e, ..] if !self.designated => return Decoded::Invalid(i),
                [0x0e, ..] => self.shifted = true,
                [0x0f, ..] => self.shifted = false,
                [b, ..] if !self.shifted => {
                    return if b.is_ascii() {
                        Decoded::Char(char::from(*b), i + 1)
                    } else {
                        Decoded::Invalid(i)
                    };
                }
                [_] => return incomplete,
                _ => {
                    return match Korean::KsX1001.decode(rest) {
                        Ok((ch, n)) => Decoded::Char(ch, i + n),
                        Err(_) => Decoded::Invalid(i),
                    };
                }
            }
            i += 1;
        }
    }

    pub(super) fn encode(&mut self, ch: char, out: &mut [u8; 8]) -> Option<usize> {
        if ch.is_ascii() {
            let end = self.reset_sequence();
            out[..end.len()].copy_from_slice(end);
            out[end.len()] = ch as u8;
            self.shifted = false;
            if matches!(ch, '\r' | '\n') {
                self.designated = false;
            }
            return Some(end.len() + 1);
        }
        let Encoded::Pair(pair) = Korean::KsX1001.encode(ch)? else {
            return None;
        };
        let mut i = 0;
        if !self.designated {
            out[..4].copy_from_slice(DESIGNATE);
            self.designated = true;
            i += 4;
        }
        if !self.shifted {
            out[i] = 0x0e;
            self.shifted = true;
            i += 1;
        }
        out[i..i + 2].copy_from_slice(&pair);
        Some(i + 2)
    }
}
