//! OSC 4 and OSC 104, which set, query and reset palette colors (#561), OSC 10 to 19 and 110
//! to 119, which do the same for xterm's dynamic colors (#770), and OSC 21, kitty's color protocol,
//! which does both (#808). The lists of the others are parsed as libghostty-vt 1.1.0 parses them
//! (`osc/parsers/color.zig`), and a color specification as XParseColor reads it. OSC 21 is parsed
//! as kitty's specification defines it.
#![forbid(unsafe_code)]

use std::cmp::Ordering;

use super::x11_colors::X11_COLORS;

/// The most bytes after the command number and `;` of an OSC 4, 10 to 19, 21, 104 or 110 to 119
/// string that is applied; a longer one is ignored, so that a program can't make the terminal
/// collect unbounded text. 256 KiB is kitty's limit for an escape code (`MAX_ESCAPE_CODE_LENGTH`),
/// twelve times the longest string measured that sets every color: OSC 21 with `rgbi:`
/// components of 17 significant digits, 21,338 bytes (#815). libghostty-vt ignores a string over
/// 2048 bytes (`MAX_BUF`), and xterm a control string over 20,000, or 600,000 when built with
/// sixel or ReGIS graphics.
pub(crate) const MAX_PALETTE_STRING_LEN: usize = 256 * 1024;

/// A request in an OSC 4 or OSC 104 string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaletteRequest {
    /// OSC 4 `index;spec`.
    Set(u8, [u8; 3]),
    /// OSC 4 `index;?`, answered with the color.
    Query(u8),
    /// An OSC 104 index.
    Reset(u8),
    /// OSC 104 without a valid index.
    ResetAll,
}

/// What an OSC 4 or OSC 104 index names.
enum Target {
    Palette(u8),
    /// 256 to 260, xterm's special colors (bold, underline, blink, reverse, italic), which have
    /// no effect.
    Special,
}

/// Reads an index: decimal digits only, as libghostty-vt's `parseInt(u9, ..)`. `None` for any
/// other text and for an index above 260.
fn parse_target(field: &[u8]) -> Option<Target> {
    if field.is_empty() {
        return None;
    }
    let mut index: u16 = 0;
    for &b in field {
        if !b.is_ascii_digit() {
            return None;
        }
        index = index * 10 + u16::from(b - b'0');
        if index > 511 {
            return None;
        }
    }
    match index {
        0..=255 => Some(Target::Palette(index as u8)),
        256..=260 => Some(Target::Special),
        _ => None,
    }
}

/// The fields of a color string: separated by `;`, with empty ones left out.
fn fields(body: &[u8]) -> impl Iterator<Item = &[u8]> {
    body.split(|&b| b == b';').filter(|field| !field.is_empty())
}

/// Parses the text of OSC 4 after `4;`: `index;spec` pairs, where a spec of `?` queries the color.
/// As in xterm and libghostty-vt, the list stops at the first pair whose index or spec is invalid.
pub(crate) fn parse_osc4(body: &[u8]) -> Vec<PaletteRequest> {
    let mut requests = Vec::new();
    let mut fields = fields(body);
    while let (Some(index), Some(spec)) = (fields.next(), fields.next()) {
        let Some(target) = parse_target(index) else {
            break;
        };
        if spec == b"?" {
            if let Target::Palette(i) = target {
                requests.push(PaletteRequest::Query(i));
            }
            continue;
        }
        let Some(rgb) = parse_color_spec(spec) else {
            break;
        };
        if let Target::Palette(i) = target {
            requests.push(PaletteRequest::Set(i, rgb));
        }
    }
    requests
}

/// Parses the text of OSC 104 after `104;`: indexes to reset. As in libghostty-vt and kitty, an
/// invalid index is skipped; without a valid one, every color is reset.
pub(crate) fn parse_osc104(body: &[u8]) -> Vec<PaletteRequest> {
    let mut requests = Vec::new();
    let mut any = false;
    for field in fields(body) {
        match parse_target(field) {
            Some(Target::Palette(i)) => {
                requests.push(PaletteRequest::Reset(i));
                any = true;
            }
            Some(Target::Special) => any = true,
            None => {}
        }
    }
    if !any {
        requests.push(PaletteRequest::ResetAll);
    }
    requests
}

/// The reply to an OSC 4 query, in xterm's form, ended as the query was.
pub(crate) fn query_reply(index: u8, rgb: [u8; 3], bel: bool) -> Vec<u8> {
    color_reply(&format!("4;{index}"), rgb, bel)
}

/// `OSC prefix;rgb:rrrr/gggg/bbbb`, xterm's form of a color report, ended with BEL or ST.
fn color_reply(prefix: &str, [r, g, b]: [u8; 3], bel: bool) -> Vec<u8> {
    let wide = |c: u8| u16::from(c) * 257;
    let mut reply = format!(
        "\x1b]{prefix};rgb:{:04x}/{:04x}/{:04x}",
        wide(r),
        wide(g),
        wide(b)
    )
    .into_bytes();
    reply.extend_from_slice(if bel { b"\x07" } else { b"\x1b\\" });
    reply
}

/// The dynamic colors that the terminal has: the default foreground (OSC 10) and background
/// (OSC 11), and the cursor color (OSC 12). xterm's other dynamic colors, OSC 13 to 19, have no
/// effect, as in libghostty-vt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DynamicColor {
    Foreground = 0,
    Background = 1,
    Cursor = 2,
}

impl DynamicColor {
    /// The dynamic color that OSC `number` names, for 10 to 19.
    const fn from_number(number: i32) -> Option<Self> {
        match number {
            10 => Some(Self::Foreground),
            11 => Some(Self::Background),
            12 => Some(Self::Cursor),
            _ => None,
        }
    }
}

/// A request in an OSC 10 to 19 string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DynamicRequest {
    /// A color specification.
    Set(DynamicColor, [u8; 3]),
    /// `?`, answered with the color.
    Query(DynamicColor),
}

/// Parses the text of OSC `command`, from 10 to 19, after `command;`. As in xterm and
/// libghostty-vt, each value applies to the next color, starting at `command`: OSC 10 `?;?`
/// queries the foreground, then the background. The list stops after OSC 19's value and at the
/// first value that is neither `?` nor a valid specification.
pub(crate) fn parse_osc_dynamic(command: i32, body: &[u8]) -> Vec<DynamicRequest> {
    let mut requests = Vec::new();
    for (number, field) in (command..=19).zip(fields(body)) {
        let color = DynamicColor::from_number(number);
        if field == b"?" {
            requests.extend(color.map(DynamicRequest::Query));
            continue;
        }
        let Some(rgb) = parse_color_spec(field) else {
            break;
        };
        requests.extend(color.map(|color| DynamicRequest::Set(color, rgb)));
    }
    requests
}

/// The color that OSC `command`, from 110 to 119, restores to its default. As in xterm and
/// libghostty-vt, nothing is restored if any text follows the number.
pub(crate) fn parse_osc_dynamic_reset(command: i32, body: &[u8]) -> Option<DynamicColor> {
    if fields(body).next().is_some() {
        return None;
    }
    DynamicColor::from_number(command - 100)
}

/// The reply to an OSC 10, 11 or 12 query, in xterm's form, ended as the query was.
pub(crate) fn dynamic_query_reply(color: DynamicColor, rgb: [u8; 3], bel: bool) -> Vec<u8> {
    color_reply(&(10 + color as i32).to_string(), rgb, bel)
}

/// What a key of kitty's color protocol, OSC 21, names (#808).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittyKey {
    /// `0` to `255`: a palette color, as OSC 4 names it.
    Palette(u8),
    /// `foreground`, `background` or `cursor`: a color of OSC 10, 11 or 12.
    Dynamic(DynamicColor),
    /// A color that the specification defines and the terminal doesn't have: the selection,
    /// cursor text, visual bell and transparent background colors.
    NoColor,
}

/// What a field of an OSC 21 string asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittyValue {
    /// `key=?`: report the color.
    Query,
    /// `key=spec`: set the color.
    Set([u8; 3]),
    /// `key=`: give the color no fixed value, which the specification calls dynamic.
    Unfixed,
    /// `key` alone: restore the default.
    Reset,
}

/// A field of an OSC 21 string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittyField<'a> {
    /// A key that the specification defines, as written, with what it names and asks for.
    Color {
        key: &'a [u8],
        color: KittyKey,
        value: KittyValue,
    },
    /// A key that the specification doesn't define, as written.
    Unknown(&'a [u8]),
}

/// What `key` names in OSC 21: the keys of kitty's specification, in lowercase, and palette
/// indexes in decimal digits, as kitty reads them (`01` is `1`). `None` for another key.
fn kitty_key(key: &[u8]) -> Option<KittyKey> {
    Some(match key {
        b"foreground" => KittyKey::Dynamic(DynamicColor::Foreground),
        b"background" => KittyKey::Dynamic(DynamicColor::Background),
        b"cursor" => KittyKey::Dynamic(DynamicColor::Cursor),
        b"selection_background"
        | b"selection_foreground"
        | b"cursor_text"
        | b"visual_bell"
        | b"transparent_background_color1"
        | b"transparent_background_color2"
        | b"transparent_background_color3"
        | b"transparent_background_color4"
        | b"transparent_background_color5"
        | b"transparent_background_color6"
        | b"transparent_background_color7" => KittyKey::NoColor,
        _ => {
            if !key.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let digits = &key[key.iter().position(|&b| b != b'0').unwrap_or(key.len())..];
            if digits.len() > 3 {
                return None;
            }
            let index = digits
                .iter()
                .fold(0u16, |index, &d| index * 10 + u16::from(d - b'0'));
            KittyKey::Palette(u8::try_from(index).ok()?)
        }
    })
}

/// Parses the text of OSC 21 after `21;`: `key=value` fields separated by `;`, as kitty's
/// specification defines them (https://sw.kovidgoyal.net/kitty/color-stack/). As in kitty and
/// libghostty-vt, empty fields and fields without a key are left out, a set with an invalid color
/// is ignored, and a key is read as sent: the spaces in the specification's syntax are only there
/// for reading. As in libghostty-vt, spaces around a value are ignored.
pub(crate) fn parse_osc21(body: &[u8]) -> Vec<KittyField<'_>> {
    let mut parsed = Vec::new();
    for field in fields(body) {
        let (key, value) = match field.iter().position(|&b| b == b'=') {
            Some(eq) => (&field[..eq], Some(&field[eq + 1..])),
            None => (field, None),
        };
        if key.is_empty() {
            continue;
        }
        let Some(color) = kitty_key(key) else {
            parsed.push(KittyField::Unknown(key));
            continue;
        };
        let value = match value.map(trim_spaces) {
            None => KittyValue::Reset,
            Some(b"") => KittyValue::Unfixed,
            Some(b"?") => KittyValue::Query,
            Some(spec) => match parse_kitty_color_spec(spec) {
                Some(rgb) => KittyValue::Set(rgb),
                None => continue,
            },
        };
        parsed.push(KittyField::Color { key, color, value });
    }
    parsed
}

/// Appends a field to the reply to an OSC 21 string: `;key=rgb:rr/gg/bb`, or `;key=` for a color
/// without a fixed value, as kitty's specification encodes them.
pub(crate) fn push_kitty_color(reply: &mut Vec<u8>, key: &[u8], rgb: Option<[u8; 3]>) {
    reply.push(b';');
    reply.extend_from_slice(key);
    reply.push(b'=');
    if let Some([r, g, b]) = rgb {
        reply.extend_from_slice(format!("rgb:{r:02x}/{g:02x}/{b:02x}").as_bytes());
    }
}

/// Appends the field that answers an unknown key in an OSC 21 string: `;unknown=` and the key in
/// Base64 without padding, as kitty's specification requires.
pub(crate) fn push_kitty_unknown(reply: &mut Vec<u8>, key: &[u8]) {
    reply.extend_from_slice(b";unknown=");
    let mut encoded = crate::base64::encode_bytes(key);
    while encoded.last() == Some(&b'=') {
        encoded.pop();
    }
    reply.extend_from_slice(&encoded);
}

/// A number of kitty's color encoding, for `rgbi:` components: an optional sign, digits with an
/// optional decimal point and at least one digit, and an optional exponent.
fn kitty_number(text: &[u8]) -> Option<f64> {
    let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
    let mut i = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let int = digits(&text[i..]);
    i += int;
    let mut frac = 0;
    if text.get(i) == Some(&b'.') {
        frac = digits(&text[i + 1..]);
        i += 1 + frac;
    }
    if int + frac == 0 {
        return None;
    }
    if matches!(text.get(i), Some(b'e' | b'E')) {
        i += 1 + usize::from(matches!(text.get(i + 1), Some(b'+' | b'-')));
        let exp = digits(&text[i..]);
        if exp == 0 {
            return None;
        }
        i += exp;
    }
    if i != text.len() {
        return None;
    }
    std::str::from_utf8(text).ok()?.parse().ok()
}

/// Reads an OSC 21 color value as kitty's specification encodes it: the forms of
/// `parse_color_spec()`, except that `rgbi:` components may have an exponent and are clipped to 0
/// to 1, and the name `debianred` of the specification's table is also a color. The value may end
/// with an alpha value after `@`, which is ignored, as the terminal has no alpha; the
/// specification takes the default alpha for one that isn't a number.
pub(crate) fn parse_kitty_color_spec(spec: &[u8]) -> Option<[u8; 3]> {
    let spec = trim_blanks(match spec.iter().position(|&b| b == b'@') {
        Some(at) => &spec[..at],
        None => spec,
    });
    if let Some(components) = strip_prefix_ignore_case(spec, b"rgbi:") {
        let level = |text: &[u8]| {
            kitty_number(text).map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let mut parts = components.splitn(3, |&b| b == b'/');
        let (Some(r), Some(g), Some(b)) = (parts.next(), parts.next(), parts.next()) else {
            return None;
        };
        return Some([level(r)?, level(g)?, level(b)?]);
    }
    if spec.eq_ignore_ascii_case(b"debianred") {
        return Some([0xd7, 0x07, 0x51]);
    }
    parse_color_spec(spec)
}

/// Leaves out spaces at both ends.
fn trim_spaces(text: &[u8]) -> &[u8] {
    let start = text.iter().position(|&b| b != b' ').unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(start, |end| end + 1);
    &text[start..end]
}

/// Leaves out spaces and tabs at both ends.
fn trim_blanks(spec: &[u8]) -> &[u8] {
    let blank = |b: &u8| *b == b' ' || *b == b'\t';
    let start = spec.iter().position(|b| !blank(b)).unwrap_or(spec.len());
    let end = spec
        .iter()
        .rposition(|b| !blank(b))
        .map_or(start, |end| end + 1);
    &spec[start..end]
}

/// The color named `name` in X11's `rgb.txt`, in any case.
fn x11_color(name: &[u8]) -> Option<[u8; 3]> {
    X11_COLORS
        .binary_search_by(|(entry, _)| -> Ordering {
            entry.bytes().cmp(name.iter().map(u8::to_ascii_lowercase))
        })
        .ok()
        .map(|i| X11_COLORS[i].1)
}

/// The value of one to four hexadecimal digits.
fn hex_value(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    digits.iter().try_fold(0, |value, &b| {
        Some(value * 16 + char::from(b).to_digit(16)?)
    })
}

/// An `rgb:` component: one to four hexadecimal digits, which XParseColor scales to 16 bits. The
/// color keeps the high byte, as xterm's does on a display with 8 bits per color.
fn from_scaled_hex(digits: &[u8]) -> Option<u8> {
    hex_value(digits).map(|value| {
        let max = (1u32 << (4 * digits.len())) - 1;
        ((value * 0xffff / max) >> 8) as u8
    })
}

/// A component of a `#` form: one to four hexadecimal digits, which are the most significant
/// bits of the value in XParseColor.
fn from_high_hex(digits: &[u8]) -> Option<u8> {
    hex_value(digits).map(|value| ((value << (16 - 4 * digits.len())) >> 8) as u8)
}

/// A decimal fraction from 0 to 1, as libghostty-vt's `fraction.parse` reads it: an optional
/// sign, then digits with an optional decimal point and at least one digit.
fn parse_fraction(text: &[u8]) -> Option<f64> {
    let (negative, text) = match text.split_first() {
        Some((b'+', rest)) => (false, rest),
        Some((b'-', rest)) => (true, rest),
        _ => (false, text),
    };
    let (int, frac) = match text.iter().position(|&b| b == b'.') {
        Some(point) => (&text[..point], &text[point + 1..]),
        None => (text, &[][..]),
    };
    if int.len() + frac.len() == 0
        || !int.iter().all(u8::is_ascii_digit)
        || !frac.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let int_part = int
        .iter()
        .fold(0.0, |acc, &d| acc * 10.0 + f64::from(d - b'0'));
    // Up to 15 fractional digits, so that the division below rounds once.
    let (mut numerator, mut scale) = (0u64, 1u64);
    for &d in frac.iter().take(15) {
        numerator = numerator * 10 + u64::from(d - b'0');
        scale *= 10;
    }
    let magnitude = int_part + numerator as f64 / scale as f64;
    let value = if negative { -magnitude } else { magnitude };
    (0.0..=1.0).contains(&value).then_some(value)
}

/// An `rgbi:` intensity, rounded to the nearest of 256 levels, as kitty does. XParseColor's
/// result depends on the display.
fn from_intensity(text: &[u8]) -> Option<u8> {
    parse_fraction(text).map(|value| (value * 255.0).round() as u8)
}

/// Case-insensitively strips `prefix` from `spec`.
fn strip_prefix_ignore_case<'a>(spec: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let (start, rest) = spec.split_at_checked(prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then_some(rest)
}

/// Reads an OSC 4 color specification as XParseColor reads it, which ctlseqs specifies:
/// `rgb:r/g/b` with 1 to 4 hexadecimal digits per component, `rgbi:r/g/b` with intensities from 0
/// to 1, `#rgb` and its 6-, 9- and 12-digit forms, or an X11 color name, all in any case. As in
/// libghostty-vt, spaces and tabs around it are ignored, and an `rgb:` or `rgbi:` specification
/// needs three components and nothing after them.
pub(crate) fn parse_color_spec(spec: &[u8]) -> Option<[u8; 3]> {
    let spec = trim_blanks(spec);
    if spec.is_empty() {
        return None;
    }

    if let Some(digits) = spec.strip_prefix(b"#") {
        let width = match digits.len() {
            3 | 6 | 9 | 12 => digits.len() / 3,
            _ => return None,
        };
        return Some([
            from_high_hex(&digits[..width])?,
            from_high_hex(&digits[width..2 * width])?,
            from_high_hex(&digits[2 * width..])?,
        ]);
    }

    if let Some(rgb) = x11_color(spec) {
        return Some(rgb);
    }

    let (components, intensity) = match strip_prefix_ignore_case(spec, b"rgbi:") {
        Some(rest) => (rest, true),
        None => (strip_prefix_ignore_case(spec, b"rgb:")?, false),
    };
    let component = |text: &[u8]| {
        if intensity {
            from_intensity(text)
        } else {
            from_scaled_hex(text)
        }
    };
    let mut parts = components.splitn(3, |&b| b == b'/');
    let (Some(r), Some(g), Some(b)) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    Some([component(r)?, component(g)?, component(b)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_colors_are_sorted_lowercase_names() {
        assert!(X11_COLORS.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(
            X11_COLORS
                .iter()
                .all(|(name, _)| !name.bytes().any(|b| b.is_ascii_uppercase()))
        );
        assert_eq!(x11_color(b"Ghost White"), Some([248, 248, 255]));
        assert_eq!(x11_color(b"GHOSTWHITE"), Some([248, 248, 255]));
        assert_eq!(x11_color(b"alice blue"), Some([240, 248, 255]));
        assert_eq!(x11_color(b"YellowGreen"), Some([154, 205, 50]));
        assert_eq!(x11_color(b"ghost  white"), None);
        assert_eq!(x11_color(b"notacolor"), None);
    }

    #[test]
    fn color_specs() {
        let cases: &[(&[u8], Option<[u8; 3]>)] = &[
            (b"rgb:12/34/56", Some([0x12, 0x34, 0x56])),
            (b"rgb:1/2/3", Some([0x11, 0x22, 0x33])),
            (b"rgb:123/456/789", Some([0x12, 0x45, 0x78])),
            (b"rgb:ffff/0/8", Some([0xff, 0x00, 0x88])),
            (b"rgb:8000/8000/8000", Some([0x80, 0x80, 0x80])),
            (b"rgb:800/800/800", Some([0x80, 0x80, 0x80])),
            (b"rgb:12345/0/0", None),
            (b"rgb:12/34", None),
            (b"rgb:12/34/56/78", None),
            (b"rgb://", None),
            (b"rgb:12/34/5g", None),
            (b"RGB:12/34/56", Some([0x12, 0x34, 0x56])),
            (b"rgbi:0.5/0.25/1", Some([0x80, 0x40, 0xff])),
            (b"rgbi:1./.5/-0", Some([0xff, 0x80, 0x00])),
            (b"rgbi:0.001/0.003/0.998", Some([0x00, 0x01, 0xfe])),
            (b"RGBI:1/0/0", Some([0xff, 0x00, 0x00])),
            (b"rgbi:2/0/0", None),
            (b"rgbi:5e-1/0/0", None),
            (b"#fff", Some([0xf0, 0xf0, 0xf0])),
            (b"#ABC", Some([0xa0, 0xb0, 0xc0])),
            (b"#123456", Some([0x12, 0x34, 0x56])),
            (b"#800800800", Some([0x80, 0x80, 0x80])),
            (b"#ffff00000000", Some([0xff, 0x00, 0x00])),
            (b"#12345", None),
            (b"123456", None),
            (b"abc", None),
            (b"red", Some([0xff, 0x00, 0x00])),
            (b"Red", Some([0xff, 0x00, 0x00])),
            (b" red\t", Some([0xff, 0x00, 0x00])),
            (b"", None),
            (b"  ", None),
            (b"CIELab:50/0/0", None),
        ];
        for &(spec, rgb) in cases {
            assert_eq!(parse_color_spec(spec), rgb, "{}", spec.escape_ascii());
        }
    }

    #[test]
    fn osc4_lists() {
        use PaletteRequest::{Query, Set};
        let cases: &[(&[u8], &[PaletteRequest])] = &[
            (b"1;red", &[Set(1, [255, 0, 0])]),
            (b"1;?", &[Query(1)]),
            (
                b"1;red;2;?;3;blue",
                &[Set(1, [255, 0, 0]), Query(2), Set(3, [0, 0, 255])],
            ),
            (b"1;;red", &[Set(1, [255, 0, 0])]),
            (b"01;red", &[Set(1, [255, 0, 0])]),
            (b"1;bogus;2;blue", &[]),
            (b"1;red;bogus;blue;2;blue", &[Set(1, [255, 0, 0])]),
            (b"256;red;1;blue", &[Set(1, [0, 0, 255])]),
            (b"260;?;1;?", &[Query(1)]),
            (b"261;red;1;blue", &[]),
            (b"300;red;1;blue", &[]),
            (b"-1;red", &[]),
            (b" 1;red", &[]),
            (b"+1;red", &[]),
            (b"1", &[]),
            (b"", &[]),
            (b"255;red", &[Set(255, [255, 0, 0])]),
        ];
        for &(body, requests) in cases {
            assert_eq!(parse_osc4(body), requests, "{}", body.escape_ascii());
        }
    }

    #[test]
    fn osc104_lists() {
        use PaletteRequest::{Reset, ResetAll};
        let cases: &[(&[u8], &[PaletteRequest])] = &[
            (b"", &[ResetAll]),
            (b"1", &[Reset(1)]),
            (b"1;2", &[Reset(1), Reset(2)]),
            (b"a;1", &[Reset(1)]),
            (b"1x;2", &[Reset(2)]),
            (b" 1", &[ResetAll]),
            (b";", &[ResetAll]),
            (b"300", &[ResetAll]),
            (b"256", &[]),
            (b"256;3", &[Reset(3)]),
        ];
        for &(body, requests) in cases {
            assert_eq!(parse_osc104(body), requests, "{}", body.escape_ascii());
        }
    }

    #[test]
    fn query_replies() {
        assert_eq!(
            query_reply(1, [0x12, 0x34, 0x56], false),
            b"\x1b]4;1;rgb:1212/3434/5656\x1b\\"
        );
        assert_eq!(
            query_reply(255, [0xff, 0, 0x0a], true),
            b"\x1b]4;255;rgb:ffff/0000/0a0a\x07"
        );
        assert_eq!(
            dynamic_query_reply(DynamicColor::Background, [0x12, 0x34, 0x56], false),
            b"\x1b]11;rgb:1212/3434/5656\x1b\\"
        );
        assert_eq!(
            dynamic_query_reply(DynamicColor::Cursor, [0xff, 0, 0x0a], true),
            b"\x1b]12;rgb:ffff/0000/0a0a\x07"
        );
    }

    #[test]
    fn osc_dynamic_lists() {
        use DynamicColor::{Background, Cursor, Foreground};
        use DynamicRequest::{Query, Set};
        let cases: &[(i32, &[u8], &[DynamicRequest])] = &[
            (10, b"?", &[Query(Foreground)]),
            (11, b"red", &[Set(Background, [255, 0, 0])]),
            (
                10,
                b"?;?;?;?",
                &[Query(Foreground), Query(Background), Query(Cursor)],
            ),
            (
                11,
                b"?;#010203",
                &[Query(Background), Set(Cursor, [1, 2, 3])],
            ),
            (10, b";;?", &[Query(Foreground)]),
            (10, b"bogus;?", &[]),
            (10, b"?;bogus;?", &[Query(Foreground)]),
            (12, b"?;red;?;?;?;?;?;?", &[Query(Cursor)]),
            (12, b"?;bogus;?", &[Query(Cursor)]),
            (13, b"?;red", &[]),
            (19, b"?", &[]),
            (10, b"", &[]),
            (10, b" ?", &[]),
        ];
        for &(command, body, requests) in cases {
            assert_eq!(
                parse_osc_dynamic(command, body),
                requests,
                "{command};{}",
                body.escape_ascii()
            );
        }
    }

    #[test]
    fn osc_dynamic_resets() {
        let cases: &[(i32, &[u8], Option<DynamicColor>)] = &[
            (110, b"", Some(DynamicColor::Foreground)),
            (111, b"", Some(DynamicColor::Background)),
            (112, b"", Some(DynamicColor::Cursor)),
            (112, b";", Some(DynamicColor::Cursor)),
            (110, b"x", None),
            (110, b"?", None),
            (110, b" ", None),
            (113, b"", None),
            (119, b"", None),
        ];
        for &(command, body, color) in cases {
            assert_eq!(
                parse_osc_dynamic_reset(command, body),
                color,
                "{command};{}",
                body.escape_ascii()
            );
        }
    }

    /// OSC 21 values: the forms of `parse_color_spec()`, with kitty's `rgbi:` numbers, alpha
    /// values and `debianred` (#808).
    #[test]
    fn kitty_color_specs() {
        let cases: &[(&[u8], Option<[u8; 3]>)] = &[
            (b"rgb:12/34/56", Some([0x12, 0x34, 0x56])),
            (b"rgb:f/0/0", Some([0xff, 0x00, 0x00])),
            (b"#3a7", Some([0x30, 0xa0, 0x70])),
            (b"#3000a0007000", Some([0x30, 0xa0, 0x70])),
            (b"Red", Some([0xff, 0x00, 0x00])),
            (b"sea green", Some([0x2e, 0x8b, 0x57])),
            (b"DebianRed", Some([0xd7, 0x07, 0x51])),
            (b"crimson", Some([0xdc, 0x14, 0x3c])),
            (b"rgbi:0.5/0.25/1", Some([0x80, 0x40, 0xff])),
            (b"rgbi:1e0/5E-1/+.5", Some([0xff, 0x80, 0x80])),
            (b"rgbi:2/-1/1e400", Some([0xff, 0x00, 0xff])),
            (b"rgbi:1./0/0", Some([0xff, 0x00, 0x00])),
            (b"rgbi:./0/0", None),
            (b"rgbi:1e/0/0", None),
            (b"rgbi:1e+/0/0", None),
            (b"rgbi:inf/0/0", None),
            (b"rgbi:nan/0/0", None),
            (b"rgbi:0x1/0/0", None),
            (b"rgbi:1/0", None),
            (b"rgbi:1/0/0/0", None),
            (b"red@0.5", Some([0xff, 0x00, 0x00])),
            (b"rgb:ff0000@0.1", None),
            (b"rgb:ff/00/00@0.1", Some([0xff, 0x00, 0x00])),
            (b"#ff0000@0.3", Some([0xff, 0x00, 0x00])),
            (b"red@-1", Some([0xff, 0x00, 0x00])),
            (b"red@2e0", Some([0xff, 0x00, 0x00])),
            (b" red @ 1 ", Some([0xff, 0x00, 0x00])),
            // An alpha value that isn't a number takes the default alpha.
            (b"red@", Some([0xff, 0x00, 0x00])),
            (b"red@x", Some([0xff, 0x00, 0x00])),
            (b"red@0.5@0.5", Some([0xff, 0x00, 0x00])),
            (b"@0.5", None),
            (b"bogus@0.5", None),
            (b"123456", None),
            (b"", None),
        ];
        for &(spec, rgb) in cases {
            assert_eq!(parse_kitty_color_spec(spec), rgb, "{}", spec.escape_ascii());
        }
    }

    #[test]
    fn osc21_fields() {
        use DynamicColor::{Background, Cursor, Foreground};
        use KittyField::Unknown;
        use KittyKey::{Dynamic, NoColor, Palette};
        use KittyValue::{Query, Reset, Set, Unfixed};
        let color = |key: &'static [u8], color, value| KittyField::Color { key, color, value };
        let cases: &[(&[u8], &[KittyField])] = &[
            (
                b"foreground=?;background=#010203;cursor=;1",
                &[
                    color(b"foreground", Dynamic(Foreground), Query),
                    color(b"background", Dynamic(Background), Set([1, 2, 3])),
                    color(b"cursor", Dynamic(Cursor), Unfixed),
                    color(b"1", Palette(1), Reset),
                ],
            ),
            (
                b"0=?;01=?;255=red;0000000000007=?",
                &[
                    color(b"0", Palette(0), Query),
                    color(b"01", Palette(1), Query),
                    color(b"255", Palette(255), Set([255, 0, 0])),
                    color(b"0000000000007", Palette(7), Query),
                ],
            ),
            (
                b"256=?;-1=?;+1=?;1x=?;1_0=?",
                &[
                    Unknown(b"256"),
                    Unknown(b"-1"),
                    Unknown(b"+1"),
                    Unknown(b"1x"),
                    Unknown(b"1_0"),
                ],
            ),
            (
                b"selection_background=?;selection_foreground;cursor_text=red;visual_bell=",
                &[
                    color(b"selection_background", NoColor, Query),
                    color(b"selection_foreground", NoColor, Reset),
                    color(b"cursor_text", NoColor, Set([255, 0, 0])),
                    color(b"visual_bell", NoColor, Unfixed),
                ],
            ),
            (
                b"transparent_background_color1=?;transparent_background_color7=?",
                &[
                    color(b"transparent_background_color1", NoColor, Query),
                    color(b"transparent_background_color7", NoColor, Query),
                ],
            ),
            (
                b"transparent_background_color0;transparent_background_color8;transparent_background_color01",
                &[
                    Unknown(b"transparent_background_color0"),
                    Unknown(b"transparent_background_color8"),
                    Unknown(b"transparent_background_color01"),
                ],
            ),
            (
                b"Foreground=?; foreground=?;foreground =?;nonsense",
                &[
                    Unknown(b"Foreground"),
                    Unknown(b" foreground"),
                    Unknown(b"foreground "),
                    Unknown(b"nonsense"),
                ],
            ),
            // Spaces around a value are ignored.
            (
                b"foreground= ? ;background= ;cursor= red ",
                &[
                    color(b"foreground", Dynamic(Foreground), Query),
                    color(b"background", Dynamic(Background), Unfixed),
                    color(b"cursor", Dynamic(Cursor), Set([255, 0, 0])),
                ],
            ),
            // A set with an invalid color is left out, also for a key without a color.
            (
                b"foreground=bogus;cursor_text=bogus;foreground=\t;foreground=rgb:ff/00/00=x;nonsense=bogus",
                &[Unknown(b"nonsense")],
            ),
            (b";;=?;=;", &[]),
            (b"", &[]),
            (
                b"foreground=?;foreground=?",
                &[
                    color(b"foreground", Dynamic(Foreground), Query),
                    color(b"foreground", Dynamic(Foreground), Query),
                ],
            ),
        ];
        for &(body, fields) in cases {
            assert_eq!(parse_osc21(body), fields, "{}", body.escape_ascii());
        }
    }

    #[test]
    fn osc21_reply_fields() {
        let mut reply = Vec::new();
        push_kitty_color(&mut reply, b"foreground", Some([0x0a, 0xbc, 0xff]));
        push_kitty_color(&mut reply, b"cursor", None);
        push_kitty_color(&mut reply, b"01", Some([0, 0, 0]));
        // Base64 without padding, of the key as sent.
        for key in [&b"nonsense"[..], b"n", b"no", b"non", b"\xff\x00;"] {
            push_kitty_unknown(&mut reply, key);
        }
        assert_eq!(
            reply.escape_ascii().to_string(),
            b";foreground=rgb:0a/bc/ff;cursor=;01=rgb:00/00/00;unknown=bm9uc2Vuc2U;unknown=bg;unknown=bm8;unknown=bm9u;unknown=/wA7"
                .escape_ascii()
                .to_string()
        );
    }
}
