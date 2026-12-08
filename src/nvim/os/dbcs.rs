#![forbid(unsafe_code)]

use super::{chinese::Chinese, korean::Korean, shift_jis::ShiftJis};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dbcs {
    Chinese(Chinese),
    Japanese(ShiftJis),
    Korean(Korean),
}

impl Dbcs {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        match name {
            "chinese" | "gb_2312-80" | "iso-ir-58" | "csiso58gb231280" => {
                Some(Self::Chinese(Chinese::Gb2312))
            }
            "cn-gb" | "euc-cn" | "euccn" | "gb2312" | "csgb2312" => {
                Some(Self::Chinese(Chinese::EucCn))
            }
            "gbk" => Some(Self::Chinese(Chinese::Gbk)),
            "cp936" | "ms936" | "windows-936" => Some(Self::Chinese(Chinese::Cp936)),
            "sjis" | "shift-jis" | "shift_jis" | "ms_kanji" | "csshiftjis" => {
                Some(Self::Japanese(ShiftJis::Standard))
            }
            "cp932" => Some(Self::Japanese(ShiftJis::Cp932)),
            "euc-kr" | "euckr" | "cseuckr" => Some(Self::Korean(Korean::EucKr)),
            "cp949" | "uhc" => Some(Self::Korean(Korean::Cp949)),
            "johab" | "cp1361" => Some(Self::Korean(Korean::Johab)),
            "ksc_5601" | "ks_c_5601-1987" | "ks_c_5601-1989" | "csksc56011987" | "iso-ir-149"
            | "korean" => Some(Self::Korean(Korean::KsX1001)),
            _ => None,
        }
    }

    pub(super) fn decode(self, src: &[u8]) -> Result<(char, usize), DecodeError> {
        match self {
            Self::Chinese(codec) => codec.decode(src),
            Self::Japanese(codec) => codec.decode(src),
            Self::Korean(codec) => codec.decode(src),
        }
    }

    pub(super) fn encode(self, ch: char) -> Option<Encoded> {
        match self {
            Self::Chinese(codec) => codec.encode(ch),
            Self::Japanese(codec) => codec.encode(ch),
            Self::Korean(codec) => codec.encode(ch),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DecodeError {
    Invalid,
    Incomplete,
}

pub(super) enum Encoded {
    Byte(u8),
    Pair([u8; 2]),
    IgnoredTag,
}

impl Encoded {
    pub(super) fn write_to(self, out: &mut [u8; 8]) -> usize {
        match self {
            Self::Byte(b) => {
                out[0] = b;
                1
            }
            Self::Pair(pair) => {
                out[..2].copy_from_slice(&pair);
                2
            }
            Self::IgnoredTag => 0,
        }
    }
}

pub(super) fn reverse(cp: u16, pages: &[u16; 257], codes: &[(u16, u16)]) -> Option<u16> {
    let page = usize::from(cp >> 8);
    let entries = &codes[usize::from(pages[page])..usize::from(pages[page + 1])];
    let i = entries
        .binary_search_by_key(&cp, |&(value, _)| value)
        .ok()?;
    Some(entries[i].1)
}
