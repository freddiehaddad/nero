//! VTerm character encodings (`src/nvim/vterm/encoding.c`).
#![forbid(unsafe_code)]

const UNICODE_INVALID: u32 = 0xFFFD;

/// The number of printable ASCII characters, U+0020 to U+007E, at the start of `text`. Blocks of
/// 16 are checked without branches, which compiles to vector instructions: a mask of the block's
/// other characters, whose lowest bit is where the run ends. Only the last 15 characters or fewer
/// are searched one at a time (#895).
#[inline]
pub(crate) fn printable_ascii_len<T: Copy + Into<u32>>(text: &[T]) -> usize {
    let printable = |c: T| (0x20..0x7f).contains(&c.into());
    let mut n = 0;
    for block in text.as_chunks::<16>().0 {
        let stops = block
            .iter()
            .enumerate()
            .fold(0u32, |m, (i, &c)| m | (u32::from(!printable(c)) << i));
        if stops != 0 {
            return n + stops.trailing_zeros() as usize;
        }
        n += 16;
    }
    while n < text.len() && printable(text[n]) {
        n += 1;
    }
    n
}

/// For a lead byte from `C2` to `F4`: the continuation bytes that its sequence takes, the bits of
/// the code point that it holds, and the range of the next byte (the Unicode Standard's Table
/// 3-7, #820).
#[inline(always)]
fn sequence_start(c: u8) -> (u8, u8, u8, u8) {
    match c {
        0xc2..=0xdf => (1, c & 0x1f, 0x80, 0xbf),
        0xe0..=0xef => (
            2,
            c & 0x0f,
            if c == 0xe0 { 0xa0 } else { 0x80 },
            if c == 0xed { 0x9f } else { 0xbf },
        ),
        _ => (
            3,
            c & 0x07,
            if c == 0xf0 { 0x90 } else { 0x80 },
            if c == 0xf4 { 0x8f } else { 0xbf },
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VTermEncodingType {
    EncUtf8 = 0,
    EncSingle94 = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VTermEncoding {
    Utf8,
    UsAscii,
    DecDrawing,
    /// The United Kingdom set, `ESC ( A`: ASCII with `#` as `£` (#834).
    British,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct VTermEncodingInstance {
    pub enc: Option<VTermEncoding>,
    /// The continuation bytes that a UTF-8 sequence still needs when a write ends within it. The
    /// decoder reads a sequence within a write at once, without this state.
    bytes_remaining: u8,
    /// The range of the sequence's next byte. Table 3-7 of the Unicode Standard narrows it after
    /// `E0`, `ED`, `F0` and `F4`, so an overlong form, a surrogate or a code point above U+10FFFF
    /// is ill-formed from its first byte that doesn't fit (#820).
    next_min: u8,
    next_max: u8,
    this_cp: u32,
}

const DEC_DRAWING_CHARS: [u32; 128] = {
    let mut chars = [0u32; 128];
    chars[0x60] = 0x25C6;
    chars[0x61] = 0x2592;
    chars[0x62] = 0x2409;
    chars[0x63] = 0x240C;
    chars[0x64] = 0x240D;
    chars[0x65] = 0x240A;
    chars[0x66] = 0x00B0;
    chars[0x67] = 0x00B1;
    chars[0x68] = 0x2424;
    chars[0x69] = 0x240B;
    chars[0x6a] = 0x2518;
    chars[0x6b] = 0x2510;
    chars[0x6c] = 0x250C;
    chars[0x6d] = 0x2514;
    chars[0x6e] = 0x253C;
    chars[0x6f] = 0x23BA;
    chars[0x70] = 0x23BB;
    chars[0x71] = 0x2500;
    chars[0x72] = 0x23BC;
    chars[0x73] = 0x23BD;
    chars[0x74] = 0x251C;
    chars[0x75] = 0x2524;
    chars[0x76] = 0x2534;
    chars[0x77] = 0x252C;
    chars[0x78] = 0x2502;
    // The VT100's chart names these "less than or equal to" and "greater than or equal to", which
    // xterm and libghostty-vt show as U+2264 and U+2265; libvterm had U+2A7D and U+2A7E (#833).
    chars[0x79] = 0x2264;
    chars[0x7a] = 0x2265;
    chars[0x7b] = 0x03C0;
    chars[0x7c] = 0x2260;
    chars[0x7d] = 0x00A3;
    chars[0x7e] = 0x00B7;
    chars
};

impl VTermEncoding {
    /// The character that this set shows for the code point `cp`. The line-drawing set changes
    /// the ones from `` ` `` to `~`, and the United Kingdom set `#`; other code points, non-ASCII
    /// ones among them, show as they are, as in libghostty-vt (#831, #834).
    #[inline]
    pub fn translate(self, cp: u32) -> u32 {
        match self {
            VTermEncoding::DecDrawing if (0x20..0x7f).contains(&cp) => {
                match DEC_DRAWING_CHARS[cp as usize] {
                    0 => cp,
                    mapped => mapped,
                }
            }
            VTermEncoding::British if cp == 0x23 => 0xA3,
            _ => cp,
        }
    }
}

impl VTermEncodingInstance {
    #[inline]
    pub fn init(&mut self, enc: VTermEncoding) {
        self.enc = Some(enc);
        self.bytes_remaining = 0;
        self.next_min = 0;
        self.next_max = 0;
        self.this_cp = 0;
    }

    /// Whether a UTF-8 sequence has started and not ended.
    #[inline]
    pub fn in_sequence(&self) -> bool {
        self.bytes_remaining != 0
    }

    /// Ends a UTF-8 sequence that a control character cuts short, and returns whether there was
    /// one: it is ill-formed, one U+FFFD (#820).
    #[inline]
    pub fn end_sequence(&mut self) -> bool {
        let ended = self.bytes_remaining != 0;
        self.bytes_remaining = 0;
        ended
    }

    pub fn decode(&mut self, cp: &mut [u32], cpi: &mut i32, bytes: &[u8], pos: &mut usize) {
        let Some(enc) = self.enc else {
            return;
        };
        let cplen = cp.len() as i32;
        let bytelen = bytes.len();

        match enc {
            VTermEncoding::Utf8 => {
                // Only the sequences of the Unicode Standard's Table 3-7 are well-formed. Each
                // maximal subpart of ill-formed input becomes one U+FFFD (section 3.9), as in
                // libghostty-vt: a byte that can't continue a sequence ends it, and is then
                // decoded itself (#820). Noncharacters, U+FFFE and U+FFFF among them, are
                // well-formed, so they're kept (Unicode Corrigendum #9, #818).
                //
                // A sequence that an earlier write left unfinished takes this write's first bytes.
                while self.bytes_remaining != 0 && *cpi < cplen {
                    let Some(&c) = bytes.get(*pos) else {
                        return;
                    };
                    if !(self.next_min..=self.next_max).contains(&c) {
                        self.bytes_remaining = 0;
                        cp[*cpi as usize] = UNICODE_INVALID;
                        *cpi += 1;
                        break;
                    }
                    self.this_cp = (self.this_cp << 6) | u32::from(c & 0x3f);
                    self.bytes_remaining -= 1;
                    self.next_min = 0x80;
                    self.next_max = 0xbf;
                    *pos += 1;
                    if self.bytes_remaining == 0 {
                        cp[*cpi as usize] = self.this_cp;
                        *cpi += 1;
                    }
                }

                while *pos < bytelen && *cpi < cplen {
                    let c = bytes[*pos];
                    if c < 0x80 {
                        if c < 0x20 || c == 0x7f {
                            return;
                        }
                        // A run of printable ASCII, as long as there is room for it, is copied
                        // as it is, without the checks that each byte would get here (#885).
                        let room = (cplen - *cpi) as usize;
                        let text = &bytes[*pos..bytelen.min(*pos + room)];
                        let run = printable_ascii_len(text);
                        let out = *cpi as usize;
                        for (cp, &b) in cp[out..out + run].iter_mut().zip(&text[..run]) {
                            *cp = u32::from(b);
                        }
                        *cpi += run as i32;
                        *pos += run;
                        continue;
                    }
                    if !(0xc2..=0xf4).contains(&c) {
                        // A continuation byte, C0 and C1 (overlong), F5 to FF.
                        cp[*cpi as usize] = UNICODE_INVALID;
                        *cpi += 1;
                        *pos += 1;
                        continue;
                    }
                    let (remaining, bits, mut next_min, mut next_max) = sequence_start(c);
                    let mut this_cp = u32::from(bits);
                    let mut i = *pos + 1;
                    let end = i + usize::from(remaining);
                    while i < end {
                        let Some(&b) = bytes.get(i) else {
                            // The write ends within the sequence; the next one continues it.
                            self.this_cp = this_cp;
                            self.bytes_remaining = (end - i) as u8;
                            self.next_min = next_min;
                            self.next_max = next_max;
                            *pos = i;
                            return;
                        };
                        if !(next_min..=next_max).contains(&b) {
                            break;
                        }
                        this_cp = (this_cp << 6) | u32::from(b & 0x3f);
                        next_min = 0x80;
                        next_max = 0xbf;
                        i += 1;
                    }
                    // The bytes before `i` are a whole sequence, or the maximal subpart that the
                    // byte at `i` ends.
                    cp[*cpi as usize] = if i == end { this_cp } else { UNICODE_INVALID };
                    *cpi += 1;
                    *pos = i;
                }
            }
            set @ (VTermEncoding::UsAscii | VTermEncoding::DecDrawing | VTermEncoding::British) => {
                decode_94(set, cp, cpi, bytes, pos);
            }
        }
    }
}

/// Decodes the bytes of a 94-character set, US ASCII, DEC's line drawing or the United Kingdom
/// set, from GL or GR as the first byte is, up to the first byte that the set doesn't have. Only
/// non-UTF-8 mode, which the libvterm unit tests use, decodes these sets: in UTF-8 mode
/// `on_text()` decodes UTF-8 and maps the characters through the set (#831). Out of line, so that
/// this code takes none of the UTF-8 decoder's registers (#834).
#[cold]
#[inline(never)]
fn decode_94(set: VTermEncoding, cp: &mut [u32], cpi: &mut i32, bytes: &[u8], pos: &mut usize) {
    let cplen = cp.len() as i32;
    let bytelen = bytes.len();
    if *pos >= bytelen {
        return;
    }
    let is_gr = bytes[*pos] & 0x80;
    while *pos < bytelen && *cpi < cplen {
        let c = bytes[*pos] ^ is_gr;
        if !(0x20..0x7f).contains(&c) {
            return;
        }
        cp[*cpi as usize] = set.translate(u32::from(c));
        *cpi += 1;
        *pos += 1;
    }
}

/// Look up a `VTermEncoding` by `(type, designation)` (`vterm_lookup_encoding`).
pub fn vterm_lookup_encoding(
    enc_type: VTermEncodingType,
    designation: u8,
) -> Option<VTermEncoding> {
    match (enc_type, designation) {
        (VTermEncodingType::EncUtf8, b'u') => Some(VTermEncoding::Utf8),
        (VTermEncodingType::EncSingle94, b'0') => Some(VTermEncoding::DecDrawing),
        (VTermEncodingType::EncSingle94, b'A') => Some(VTermEncoding::British),
        (VTermEncodingType::EncSingle94, b'B') => Some(VTermEncoding::UsAscii),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_ascii_len_matches_a_scan() {
        fn scan(text: &[u32]) -> usize {
            text.iter()
                .take_while(|&&c| (0x20..0x7f).contains(&c))
                .count()
        }
        // A character that isn't printable ASCII at each position of runs of up to 40, across
        // the blocks of 16, alone or followed by others.
        for stop in [0x00, 0x1f, 0x7f, 0x80, 0xff, 0x120, 0x1_0041] {
            for len in 0..=40 {
                for (at, more) in (0..=len).flat_map(|at| [(at, false), (at, true)]) {
                    let mut text: Vec<u32> = (0..len).map(|k| [0x20, 0x41, 0x7e][k % 3]).collect();
                    if at < len {
                        text[at] = stop;
                    }
                    if more {
                        text.iter_mut().skip(at).step_by(3).for_each(|c| *c = stop);
                    }
                    assert_eq!(printable_ascii_len(&text), scan(&text), "{text:x?}");
                    if let Ok(bytes) = text
                        .iter()
                        .map(|&c| u8::try_from(c))
                        .collect::<Result<Vec<u8>, _>>()
                    {
                        assert_eq!(printable_ascii_len(&bytes), scan(&text), "{bytes:x?}");
                    }
                }
            }
        }
    }

    #[test]
    fn lookup_and_decode_utf8_and_dec_drawing() {
        let utf8 = vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'u').unwrap();
        let dec = vterm_lookup_encoding(VTermEncodingType::EncSingle94, b'0').unwrap();
        let ascii = vterm_lookup_encoding(VTermEncodingType::EncSingle94, b'B').unwrap();
        assert_eq!(utf8, VTermEncoding::Utf8);
        assert_eq!(dec, VTermEncoding::DecDrawing);
        assert_eq!(ascii, VTermEncoding::UsAscii);
        assert!(vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'X').is_none());

        let mut inst = VTermEncodingInstance::default();
        inst.init(utf8);
        let input = "Aé€𐍈";
        let mut cp = [0u32; 8];
        let mut cpi: i32 = 0;
        let mut pos: usize = 0;
        inst.decode(&mut cp, &mut cpi, input.as_bytes(), &mut pos);
        assert_eq!(pos, input.len());
        assert_eq!(cpi, 4);
        assert_eq!(&cp[..4], &[0x41, 0x00E9, 0x20AC, 0x10348]);

        // DEC Special Graphics 'q' (0x71) -> 0x2500 BOX DRAWINGS LIGHT HORIZONTAL
        let mut dec_inst = VTermEncodingInstance::default();
        dec_inst.init(dec);
        let dec_in = b"Aq";
        let mut dec_cp = [0u32; 4];
        let mut dec_cpi: i32 = 0;
        let mut dec_pos: usize = 0;
        dec_inst.decode(&mut dec_cp, &mut dec_cpi, dec_in, &mut dec_pos);
        assert_eq!(dec_cpi, 2);
        assert_eq!(&dec_cp[..2], &[0x41, 0x2500]);
    }

    /// The decoder replaces each maximal subpart of ill-formed input with one U+FFFD, as the
    /// standard library's lossy conversion does, whether a write holds the input whole or one
    /// byte of it (#820).
    #[test]
    fn utf8_decodes_as_lossy_conversion_whole_and_split() {
        let utf8 = vterm_lookup_encoding(VTermEncodingType::EncUtf8, b'u').unwrap();
        let decode = |bytes: &[u8], write_len: usize| {
            let mut inst = VTermEncodingInstance::default();
            inst.init(utf8);
            let mut out = Vec::new();
            for write in bytes.chunks(write_len) {
                let mut cp = [0u32; 16];
                let mut cpi: i32 = 0;
                let mut pos: usize = 0;
                inst.decode(&mut cp, &mut cpi, write, &mut pos);
                assert_eq!(pos, write.len());
                out.extend_from_slice(&cp[..cpi as usize]);
            }
            out
        };
        let check = |input: &[u8]| {
            // A final ASCII byte ends a sequence left unfinished.
            let bytes = [input, b"Z"].concat();
            let want: Vec<u32> = String::from_utf8_lossy(&bytes)
                .chars()
                .map(u32::from)
                .collect();
            assert_eq!(decode(&bytes, bytes.len()), want, "{input:02x?} whole");
            assert_eq!(decode(&bytes, 1), want, "{input:02x?} split");
        };
        let text: Vec<u8> = (0x20..=0xff).filter(|&b| b != 0x7f).collect();
        let edges = [
            0x41, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc2, 0xe0, 0xed, 0xf0, 0xf4, 0xff,
        ];
        for &a in &text {
            for &b in &text {
                check(&[a, b]);
            }
        }
        for a in 0xc0..=0xff {
            for &b in &text {
                for &c in &edges {
                    check(&[a, b, c]);
                }
            }
        }
        for a in 0xe0..=0xf7 {
            for &b in &edges {
                for &c in &edges {
                    for &d in &edges {
                        check(&[a, b, c, d]);
                    }
                }
            }
        }
    }
}
