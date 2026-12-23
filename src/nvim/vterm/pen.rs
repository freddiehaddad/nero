//! VTerm pen and SGR color/attribute handling (`src/nvim/vterm/pen.c`).
#![forbid(unsafe_code)]

use crate::vterm::color::DynamicColor;
use crate::vterm::keyboard::{VTermColor, VTermPen, VTermStateFull};
use crate::vterm::mouse::VTermPos;
use crate::vterm::parser::VTermStringFragment;
use crate::vterm::screen::{VTermGlyphInfo, VTermLineInfo, VTermScreen, VTermStateFields};

pub type VTermAttr = i32;
pub type VTermValueType = i32;
pub type VTermProp = i32;

const VTERM_COLOR_RGB: u8 = 0x00;
pub(crate) const VTERM_COLOR_INDEXED: u8 = 0x01;
const VTERM_COLOR_TYPE_MASK: u8 = 0x01;
pub(crate) const VTERM_COLOR_DEFAULT_FG: u8 = 0x02;
pub(crate) const VTERM_COLOR_DEFAULT_BG: u8 = 0x04;
const VTERM_COLOR_DEFAULT_MASK: u8 = 0x06;

pub(crate) const VTERM_VALUETYPE_BOOL: VTermValueType = 1;
pub(crate) const VTERM_VALUETYPE_INT: VTermValueType = 2;
pub(crate) const VTERM_VALUETYPE_COLOR: VTermValueType = 4;

pub(crate) const VTERM_ATTR_BOLD: VTermAttr = 1;
pub(crate) const VTERM_ATTR_UNDERLINE: VTermAttr = 2;
pub(crate) const VTERM_ATTR_ITALIC: VTermAttr = 3;
pub(crate) const VTERM_ATTR_BLINK: VTermAttr = 4;
pub(crate) const VTERM_ATTR_REVERSE: VTermAttr = 5;
pub(crate) const VTERM_ATTR_CONCEAL: VTermAttr = 6;
pub(crate) const VTERM_ATTR_STRIKE: VTermAttr = 7;
pub(crate) const VTERM_ATTR_FONT: VTermAttr = 8;
pub(crate) const VTERM_ATTR_FOREGROUND: VTermAttr = 9;
pub(crate) const VTERM_ATTR_BACKGROUND: VTermAttr = 10;
pub(crate) const VTERM_ATTR_SMALL: VTermAttr = 11;
pub(crate) const VTERM_ATTR_BASELINE: VTermAttr = 12;
pub(crate) const VTERM_ATTR_URI: VTermAttr = 13;
pub(crate) const VTERM_ATTR_DIM: VTermAttr = 14;
pub(crate) const VTERM_ATTR_OVERLINE: VTermAttr = 15;
pub(crate) const VTERM_ATTR_UNDERLINE_COLOR: VTermAttr = 16;

/// The value of `VTERM_ATTR_UNDERLINE_COLOR` without an underline color, when the underline has
/// the text's color.
pub(crate) const VTERM_NO_UNDERLINE_COLOR: VTermColor = VTermColor {
    bytes: [VTERM_COLOR_DEFAULT_FG, 0, 0, 0],
};

pub(crate) const VTERM_UNDERLINE_SINGLE: u32 = 1;
pub(crate) const VTERM_UNDERLINE_DOUBLE: u32 = 2;
pub(crate) const VTERM_UNDERLINE_CURLY: u32 = 3;
pub(crate) const VTERM_UNDERLINE_DOTTED: u32 = 4;
pub(crate) const VTERM_UNDERLINE_DASHED: u32 = 5;

pub(crate) const CSI_ARG_FLAG_MORE_U32: u32 = 1u32 << 31;
pub(crate) const CSI_ARG_MASK_U32: u32 = !(1u32 << 31);

#[derive(Clone, Copy)]
pub enum VTermValue<'a> {
    Boolean(i32),
    Number(i32),
    String(VTermStringFragment<'a>),
    Color(VTermColor),
}

impl<'a> VTermValue<'a> {
    #[inline]
    pub const fn boolean(self) -> bool {
        match self {
            Self::Boolean(v) | Self::Number(v) => v != 0,
            _ => false,
        }
    }

    #[inline]
    pub const fn number(self) -> i32 {
        match self {
            Self::Number(v) | Self::Boolean(v) => v,
            _ => 0,
        }
    }

    #[inline]
    pub const fn string(self) -> VTermStringFragment<'a> {
        match self {
            Self::String(s) => s,
            _ => unreachable!(),
        }
    }

    #[inline]
    pub const fn color(self) -> VTermColor {
        match self {
            Self::Color(c) => c,
            _ => unreachable!(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct VTermRect {
    pub start_row: i32,
    pub end_row: i32,
    pub start_col: i32,
    pub end_col: i32,
}

pub type VTermPutGlyphFn =
    fn(info: &mut VTermGlyphInfo, pos: VTermPos, user: Option<&mut VTermScreen>) -> i32;
/// Writes `text`, printable ASCII characters, to the cells from `pos` on, each one column wide
/// with the flags of `info`, as `putglyph` would write them one after another. Returns false,
/// having written nothing, when one `putglyph` call per character could change other cells or
/// report the damage otherwise; the caller then makes those calls.
pub type VTermPutAsciiFn =
    fn(text: &[u32], info: &VTermGlyphInfo, pos: VTermPos, user: Option<&mut VTermScreen>) -> bool;
pub type VTermMoveCursorFn<T = VTermScreen> =
    fn(pos: VTermPos, oldpos: VTermPos, visible: i32, user: Option<&mut T>) -> i32;
pub type VTermScrollRectFn =
    fn(rect: VTermRect, downward: i32, rightward: i32, user: Option<&mut VTermScreen>) -> i32;
pub type VTermMoveRectFn<T = VTermScreen> =
    fn(dest: VTermRect, src: VTermRect, user: Option<&mut T>) -> i32;
pub type VTermEraseFn = fn(rect: VTermRect, selective: i32, user: Option<&mut VTermScreen>) -> i32;
pub type VTermSetPenAttrFn =
    fn(attr: VTermAttr, val: &mut VTermValue<'_>, user: Option<&mut VTermScreen>) -> i32;
pub type VTermSetTermPropFn<T = VTermScreen> =
    fn(prop: VTermProp, val: &mut VTermValue<'_>, user: Option<&mut T>) -> i32;
pub type VTermStateResizeFn =
    fn(rows: i32, cols: i32, fields: &mut VTermStateFields, user: Option<&mut VTermScreen>) -> i32;
pub type VTermSetLineInfoFn = fn(
    row: i32,
    newinfo: &VTermLineInfo,
    oldinfo: &VTermLineInfo,
    user: Option<&mut VTermScreen>,
) -> i32;

pub struct VTermStateCallbacks {
    pub putglyph: Option<VTermPutGlyphFn>,
    /// Optional: without it, text is written with `putglyph` alone.
    pub put_ascii: Option<VTermPutAsciiFn>,
    pub movecursor: Option<VTermMoveCursorFn>,
    pub scrollrect: Option<VTermScrollRectFn>,
    pub moverect: Option<VTermMoveRectFn>,
    pub erase: Option<VTermEraseFn>,
    pub initpen: Option<fn(user: Option<&mut VTermScreen>) -> i32>,
    pub setpenattr: Option<VTermSetPenAttrFn>,
    pub settermprop: Option<VTermSetTermPropFn>,
    pub bell: Option<fn(user: Option<&mut VTermScreen>) -> i32>,
    pub resize: Option<VTermStateResizeFn>,
    pub theme: Option<fn(dark: &mut bool, user: Option<&mut VTermScreen>) -> i32>,
    pub setlineinfo: Option<VTermSetLineInfoFn>,
    pub sb_clear: Option<fn(user: Option<&mut VTermScreen>) -> i32>,
    /// RIS discarded the history and every row of the screen, which it has erased (#556).
    pub full_reset: Option<fn(user: Option<&mut VTermScreen>) -> i32>,
}

/// Colors 0 to 15, libghostty-vt's defaults (`Name.default` in `src/terminal/color.zig`), as
/// upstream. No specification gives them, and `g:terminal_color_N` overrides them (#774).
const ANSI_COLORS: [[u8; 3]; 16] = [
    [0x1d, 0x1f, 0x21],
    [0xcc, 0x66, 0x66],
    [0xb5, 0xbd, 0x68],
    [0xf0, 0xc6, 0x74],
    [0x81, 0xa2, 0xbe],
    [0xb2, 0x94, 0xbb],
    [0x8a, 0xbe, 0xb7],
    [0xc5, 0xc8, 0xc6],
    [0x66, 0x66, 0x66],
    [0xd5, 0x4e, 0x53],
    [0xb9, 0xca, 0x4a],
    [0xe7, 0xc5, 0x47],
    [0x7a, 0xa6, 0xda],
    [0xc3, 0x97, 0xd8],
    [0x70, 0xc0, 0xb1],
    [0xea, 0xea, 0xea],
];

/// The levels of the 6×6×6 color cube, colors 16 to 231: xterm's, which programs that use 256
/// colors are written for, and libghostty-vt's (#774).
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The 256-color palette (#561), as libghostty-vt's `DynamicPalette`: `current` is what cells are
/// drawn with, and `default` what OSC 104, DECSTR and RIS restore. `g:terminal_color_N` changes
/// the default; OSC 4 changes only the current palette.
pub struct VTermPalette {
    current: [[u8; 3]; 256],
    default: [[u8; 3]; 256],
    /// The entries that OSC 4 changed, which a new default doesn't replace.
    changed: [u64; 4],
}

impl Default for VTermPalette {
    /// The emulator's palette: the 16 ANSI colors, a 6×6×6 color cube and 24 grays.
    fn default() -> Self {
        let mut default = [[0; 3]; 256];
        for (i, entry) in default.iter_mut().enumerate() {
            *entry = match i {
                0..16 => ANSI_COLORS[i],
                16..232 => {
                    let i = i - 16;
                    [
                        CUBE_LEVELS[i / 36],
                        CUBE_LEVELS[(i / 6) % 6],
                        CUBE_LEVELS[i % 6],
                    ]
                }
                // The 24 grays from 8 to 238, as in xterm and libghostty-vt.
                _ => [8 + 10 * (i - 232) as u8; 3],
            };
        }
        Self {
            current: default,
            default,
            changed: [0; 4],
        }
    }
}

impl VTermPalette {
    /// The color that entry `index` draws with.
    #[inline]
    pub fn get(&self, index: u8) -> [u8; 3] {
        self.current[usize::from(index)]
    }

    /// Whether entry `index` differs from its default.
    #[inline]
    pub fn differs_from_default(&self, index: u8) -> bool {
        self.current[usize::from(index)] != self.default[usize::from(index)]
    }

    fn mark(&mut self, index: u8, changed: bool) {
        let (word, bit) = (usize::from(index / 64), index % 64);
        if changed {
            self.changed[word] |= 1 << bit;
        } else {
            self.changed[word] &= !(1 << bit);
        }
    }

    /// Sets entry `index` (OSC 4). Returns whether its color changed.
    pub fn set(&mut self, index: u8, rgb: [u8; 3]) -> bool {
        self.mark(index, true);
        std::mem::replace(&mut self.current[usize::from(index)], rgb) != rgb
    }

    /// Restores the default of entry `index` (OSC 104). Returns whether its color changed.
    pub fn reset(&mut self, index: u8) -> bool {
        self.mark(index, false);
        let default = self.default[usize::from(index)];
        std::mem::replace(&mut self.current[usize::from(index)], default) != default
    }

    /// Restores every default (OSC 104 without an index, DECSTR, RIS). Returns whether a color
    /// changed.
    pub fn reset_all(&mut self) -> bool {
        self.changed = [0; 4];
        let changed = self.current != self.default;
        self.current = self.default;
        changed
    }

    /// Sets the default of entry `index`, which is also its color unless OSC 4 changed it.
    pub fn set_default(&mut self, index: u8, rgb: [u8; 3]) {
        let (word, bit) = (usize::from(index / 64), index % 64);
        self.default[usize::from(index)] = rgb;
        if self.changed[word] & (1 << bit) == 0 {
            self.current[usize::from(index)] = rgb;
        }
    }
}

/// The color that a program gave a dynamic color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ProgramColor {
    /// None, or the program restored the default.
    #[default]
    Default,
    /// A color, set with OSC 10, 11, 12 or 21.
    Rgb([u8; 3]),
    /// No fixed color, set with OSC 21 `cursor=` (#808).
    Unfixed,
}

/// xterm's dynamic colors (#770), as libghostty-vt's `DynamicRGB`: for the foreground, background
/// and cursor, the default that the editor gives and the color that the program set with OSC 10,
/// 11, 12 or 21, which applies until OSC 110, 111, 112 or 21 restores the default. RIS and DECSTR
/// keep both, as in xterm and libghostty-vt. With 'termguicolors', the program's foreground and
/// background also draw the cells in the default colors, as xterm draws them; upstream only
/// reports them (#809). The cursor color only answers queries.
#[derive(Clone, Copy, Debug, Default)]
pub struct DynamicColors {
    default: [Option<[u8; 3]>; 3],
    set: [ProgramColor; 3],
}

impl DynamicColors {
    /// The color that an OSC 21 query reports: the program's, otherwise the default. `None` if the
    /// color has no fixed value: it has no default and the program set none, or the program made
    /// the cursor color unfixed (#808).
    pub fn fixed(&self, color: DynamicColor) -> Option<[u8; 3]> {
        match self.set[color as usize] {
            ProgramColor::Default => self.default[color as usize],
            ProgramColor::Rgb(rgb) => Some(rgb),
            ProgramColor::Unfixed => None,
        }
    }

    /// The color that an OSC 10, 11 or 12 query reports: the fixed color. A cursor without one is
    /// reported in the foreground color, as libghostty-vt's `colorForXterm` reports it.
    pub fn get(&self, color: DynamicColor) -> Option<[u8; 3]> {
        let own = self.fixed(color);
        match color {
            DynamicColor::Cursor => own.or_else(|| self.get(DynamicColor::Foreground)),
            _ => own,
        }
    }

    /// Sets the color as the program does with OSC 10, 11, 12 or 21.
    pub fn set(&mut self, color: DynamicColor, rgb: [u8; 3]) {
        self.set[color as usize] = ProgramColor::Rgb(rgb);
    }

    /// Restores the default, as OSC 110, 111, 112 or 21 does.
    pub fn reset(&mut self, color: DynamicColor) {
        self.set[color as usize] = ProgramColor::Default;
    }

    /// Gives the cursor no fixed color, as OSC 21 `cursor=` does: kitty's specification says that
    /// the cursor then usually takes the color of the text under it (#808).
    pub fn unfix_cursor(&mut self) {
        self.set[DynamicColor::Cursor as usize] = ProgramColor::Unfixed;
    }

    /// Sets the defaults, which the editor takes from its colors; `None` has no default.
    pub fn set_defaults(&mut self, defaults: [Option<[u8; 3]>; 3]) {
        self.default = defaults;
    }

    /// The foreground and background that the program set, which draw the cells in the default
    /// colors; `None` where it set none, and the editor's colors draw them (#809).
    pub fn drawn(&self) -> [Option<[u8; 3]>; 2] {
        [DynamicColor::Foreground, DynamicColor::Background].map(|color| {
            match self.set[color as usize] {
                ProgramColor::Rgb(rgb) => Some(rgb),
                ProgramColor::Default | ProgramColor::Unfixed => None,
            }
        })
    }
}

impl VTermColor {
    #[inline]
    pub const fn type_byte(&self) -> u8 {
        self.bytes[0]
    }
    #[inline]
    pub const fn set_type_byte(&mut self, t: u8) {
        self.bytes[0] = t;
    }
    #[inline]
    pub const fn red(&self) -> u8 {
        self.bytes[1]
    }
    #[inline]
    pub const fn green(&self) -> u8 {
        self.bytes[2]
    }
    #[inline]
    pub const fn blue(&self) -> u8 {
        self.bytes[3]
    }
    #[inline]
    pub const fn idx(&self) -> u8 {
        self.bytes[1]
    }
    #[inline]
    pub const fn is_indexed(&self) -> bool {
        (self.bytes[0] & VTERM_COLOR_TYPE_MASK) == VTERM_COLOR_INDEXED
    }
    #[inline]
    pub const fn is_rgb(&self) -> bool {
        (self.bytes[0] & VTERM_COLOR_TYPE_MASK) == VTERM_COLOR_RGB
    }
    #[inline]
    pub const fn is_default_fg(&self) -> bool {
        (self.bytes[0] & VTERM_COLOR_DEFAULT_FG) != 0
    }
    #[inline]
    pub const fn is_default_bg(&self) -> bool {
        (self.bytes[0] & VTERM_COLOR_DEFAULT_BG) != 0
    }
    #[inline]
    pub const fn set_rgb(&mut self, r: u8, g: u8, b: u8) {
        self.bytes = [VTERM_COLOR_RGB, r, g, b];
    }
    #[inline]
    pub const fn set_indexed(&mut self, idx: u8) {
        self.bytes[0] = VTERM_COLOR_INDEXED;
        self.bytes[1] = idx;
    }
}

impl VTermPen {
    /// The underline color that SGR 58 set, or `None` for the text's color (#614).
    #[inline]
    pub const fn ul_color(&self) -> Option<VTermColor> {
        if (self.flags >> 18) & 0x01 != 0 {
            Some(self.ul)
        } else {
            None
        }
    }
    #[inline]
    pub const fn set_ul_color(&mut self, color: Option<VTermColor>) {
        match color {
            Some(color) => {
                self.ul = color;
                self.flags |= 0x01 << 18;
            }
            None => {
                self.ul = VTermColor { bytes: [0; 4] };
                self.flags &= !(0x01 << 18);
            }
        }
    }
    #[inline]
    pub const fn bold(&self) -> u32 {
        self.flags & 0x01
    }
    #[inline]
    pub const fn set_bold(&mut self, val: u32) {
        self.flags = (self.flags & !0x01) | (val & 0x01);
    }
    #[inline]
    pub const fn underline(&self) -> u32 {
        // The style's third bit (dotted and dashed, #615) is bit 17, after the other fields.
        ((self.flags >> 1) & 0x03) | ((self.flags >> 15) & 0x04)
    }
    #[inline]
    pub const fn set_underline(&mut self, val: u32) {
        self.flags = (self.flags & !((0x03 << 1) | (0x01 << 17)))
            | ((val & 0x03) << 1)
            | ((val & 0x04) << 15);
    }
    #[inline]
    pub const fn italic(&self) -> u32 {
        (self.flags >> 3) & 0x01
    }
    #[inline]
    pub const fn set_italic(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 3)) | ((val & 0x01) << 3);
    }
    #[inline]
    pub const fn blink(&self) -> u32 {
        (self.flags >> 4) & 0x01
    }
    #[inline]
    pub const fn set_blink(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 4)) | ((val & 0x01) << 4);
    }
    #[inline]
    pub const fn reverse(&self) -> u32 {
        (self.flags >> 5) & 0x01
    }
    #[inline]
    pub const fn set_reverse(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 5)) | ((val & 0x01) << 5);
    }
    #[inline]
    pub const fn conceal(&self) -> u32 {
        (self.flags >> 6) & 0x01
    }
    #[inline]
    pub const fn set_conceal(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 6)) | ((val & 0x01) << 6);
    }
    #[inline]
    pub const fn strike(&self) -> u32 {
        (self.flags >> 7) & 0x01
    }
    #[inline]
    pub const fn set_strike(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 7)) | ((val & 0x01) << 7);
    }
    #[inline]
    pub const fn font(&self) -> u32 {
        (self.flags >> 8) & 0x0f
    }
    #[inline]
    pub const fn set_font(&mut self, val: u32) {
        self.flags = (self.flags & !(0x0f << 8)) | ((val & 0x0f) << 8);
    }
    #[inline]
    pub const fn small(&self) -> u32 {
        (self.flags >> 12) & 0x01
    }
    #[inline]
    pub const fn set_small(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 12)) | ((val & 0x01) << 12);
    }
    #[inline]
    pub const fn baseline(&self) -> u32 {
        (self.flags >> 13) & 0x03
    }
    #[inline]
    pub const fn set_baseline(&mut self, val: u32) {
        self.flags = (self.flags & !(0x03 << 13)) | ((val & 0x03) << 13);
    }
    #[inline]
    pub const fn dim(&self) -> u32 {
        (self.flags >> 15) & 0x01
    }
    #[inline]
    pub const fn set_dim(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 15)) | ((val & 0x01) << 15);
    }
    #[inline]
    pub const fn overline(&self) -> u32 {
        (self.flags >> 16) & 0x01
    }
    #[inline]
    pub const fn set_overline(&mut self, val: u32) {
        self.flags = (self.flags & !(0x01 << 16)) | ((val & 0x01) << 16);
    }
}

use crate::vterm::state::{CSI_ARG_MISSING, csi_arg, csi_arg_has_more, csi_arg_is_missing};
use crate::vterm::vterm::vterm_get_attr_type;

fn lookup_colour(
    _state: &VTermStateFull,
    palette: i32,
    args: &[i64],
    col: &mut VTermColor,
) -> usize {
    let argcount = args.len();
    match palette {
        2 => {
            let mut grouplen: usize = 0;
            while grouplen < argcount && csi_arg_has_more(args[grouplen]) {
                grouplen += 1;
            }
            grouplen = if grouplen < argcount {
                grouplen + 1
            } else {
                argcount
            };
            let skip = if grouplen > 3 { 1 } else { 0 };

            if argcount.saturating_sub(skip) < 3 {
                return argcount;
            }

            col.set_rgb(
                csi_arg(args[skip]) as u8,
                csi_arg(args[skip + 1]) as u8,
                csi_arg(args[skip + 2]) as u8,
            );

            skip + 3
        }
        5 => {
            if argcount == 0 || csi_arg_is_missing(args[0]) {
                return usize::from(argcount != 0);
            }

            col.set_indexed(args[0] as u8);

            usize::from(argcount != 0)
        }
        _ => 0,
    }
}

/// Reads into `col` the sub-parameters of 38, 48 or 58 in a form that ISO 8613-6 (ITU T.416)
/// defines: `5:Pi`, or `2:Pi:Pr:Pg:Pb` followed by up to 3 elements that Nero doesn't use. It also
/// reads `2:Pr:Pg:Pb`, without the color-space ID, which programs send. Returns false for any other
/// form, which SGR ignores (#779).
fn lookup_colour_group(subs: &[i64], col: &mut VTermColor) -> bool {
    match subs {
        [space, index] if csi_arg(*space) == 5 && !csi_arg_is_missing(*index) => {
            col.set_indexed(csi_arg(*index) as u8);
            true
        }
        [space, rest @ ..] if csi_arg(*space) == 2 && (3..=7).contains(&rest.len()) => {
            let rgb = if rest.len() == 3 { rest } else { &rest[1..4] };
            col.set_rgb(
                csi_arg(rgb[0]) as u8,
                csi_arg(rgb[1]) as u8,
                csi_arg(rgb[2]) as u8,
            );
            true
        }
        _ => false,
    }
}

/// Acts on the SGR parameter at `argi`, which has colon sub-parameters, and returns the index of
/// the parameter after them. ECMA-48 5.4.2 b) makes the parameter one value. SGR acts on the ones
/// that a specification defines and ignores the rest, with their sub-parameters, as DEC STD 070
/// ignores parameters it doesn't implement (#779). Kept out of `vterm_state_setpen()`, which
/// handles parameters without sub-parameters. The parser always passes the parameter after a
/// colon; without one, the list of sub-parameters is empty and the parameter is ignored.
#[cold]
#[inline(never)]
fn setpen_group(state: &mut VTermStateFull, args: &[i64], argi: usize) -> usize {
    let mut last = argi;
    while last + 1 < args.len() && csi_arg_has_more(args[last]) {
        last += 1;
    }
    let subs = &args[argi + 1..=last];
    match csi_arg(args[argi]) {
        // kitty's underline styles; one it doesn't define is a single underline, as in Neovim
        // master.
        4 => {
            if let [style] = subs
                && !csi_arg_is_missing(*style)
            {
                state.pen.set_underline(match csi_arg(*style) {
                    0 => 0,
                    2 => VTERM_UNDERLINE_DOUBLE,
                    3 => VTERM_UNDERLINE_CURLY,
                    4 => VTERM_UNDERLINE_DOTTED,
                    5 => VTERM_UNDERLINE_DASHED,
                    _ => VTERM_UNDERLINE_SINGLE,
                });
                setpenattr_int(state, VTERM_ATTR_UNDERLINE, state.pen.underline() as i32);
            }
        }
        38 => {
            let mut fg = state.pen.fg;
            if lookup_colour_group(subs, &mut fg) {
                state.pen.fg = fg;
                setpenattr_col(state, VTERM_ATTR_FOREGROUND, fg);
            }
        }
        48 => {
            let mut bg = state.pen.bg;
            if lookup_colour_group(subs, &mut bg) {
                state.pen.bg = bg;
                setpenattr_col(state, VTERM_ATTR_BACKGROUND, bg);
            }
        }
        58 => {
            let mut ul = state.pen.ul_color().unwrap_or(VTERM_NO_UNDERLINE_COLOR);
            if lookup_colour_group(subs, &mut ul) {
                set_pen_ul_color(state, ul);
            }
        }
        _ => {}
    }
    last + 1
}

fn setpenattr(
    state: &mut VTermStateFull,
    attr: VTermAttr,
    _type: VTermValueType,
    val: &mut VTermValue,
) {
    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.setpenattr
    {
        cb(attr, val, state.screen_opt());
    }
}

fn setpenattr_bool(state: &mut VTermStateFull, attr: VTermAttr, boolean: i32) {
    let mut val = VTermValue::Boolean(boolean);
    setpenattr(state, attr, VTERM_VALUETYPE_BOOL, &mut val);
}

fn setpenattr_int(state: &mut VTermStateFull, attr: VTermAttr, number: i32) {
    let mut val = VTermValue::Number(number);
    setpenattr(state, attr, VTERM_VALUETYPE_INT, &mut val);
}

fn setpenattr_col(state: &mut VTermStateFull, attr: VTermAttr, color: VTermColor) {
    let mut val = VTermValue::Color(color);
    setpenattr(state, attr, VTERM_VALUETYPE_COLOR, &mut val);
}

fn set_pen_col_ansi(state: &mut VTermStateFull, attr: VTermAttr, col: i32) {
    let colp = if attr == VTERM_ATTR_BACKGROUND {
        &mut state.pen.bg
    } else {
        &mut state.pen.fg
    };
    colp.set_indexed(col as u8);
    let col_val = *colp;
    setpenattr_col(state, attr, col_val);
}

/// Sets the pen's underline color, or removes it for `VTERM_NO_UNDERLINE_COLOR`.
fn set_pen_ul_color(state: &mut VTermStateFull, col: VTermColor) {
    state
        .pen
        .set_ul_color((!col.is_default_fg()).then_some(col));
    setpenattr_col(state, VTERM_ATTR_UNDERLINE_COLOR, col);
}

pub fn vterm_state_newpen(state: &mut VTermStateFull) {
    state.default_fg.set_rgb(240, 240, 240);
    state.default_bg.set_rgb(0, 0, 0);
    let dfg = state.default_fg;
    let dbg = state.default_bg;
    vterm_state_set_default_colors(state, Some(&dfg), Some(&dbg));
}

pub fn vterm_state_resetpen(state: &mut VTermStateFull) {
    state.pen.set_bold(0);
    setpenattr_bool(state, VTERM_ATTR_BOLD, 0);
    state.pen.set_underline(0);
    setpenattr_int(state, VTERM_ATTR_UNDERLINE, 0);
    state.pen.set_italic(0);
    setpenattr_bool(state, VTERM_ATTR_ITALIC, 0);
    state.pen.set_blink(0);
    setpenattr_bool(state, VTERM_ATTR_BLINK, 0);
    state.pen.set_reverse(0);
    setpenattr_bool(state, VTERM_ATTR_REVERSE, 0);
    state.pen.set_conceal(0);
    setpenattr_bool(state, VTERM_ATTR_CONCEAL, 0);
    state.pen.set_strike(0);
    setpenattr_bool(state, VTERM_ATTR_STRIKE, 0);
    state.pen.set_font(0);
    setpenattr_int(state, VTERM_ATTR_FONT, 0);
    state.pen.set_small(0);
    setpenattr_bool(state, VTERM_ATTR_SMALL, 0);
    state.pen.set_baseline(0);
    setpenattr_int(state, VTERM_ATTR_BASELINE, 0);
    state.pen.set_dim(0);
    setpenattr_bool(state, VTERM_ATTR_DIM, 0);
    state.pen.set_overline(0);
    setpenattr_bool(state, VTERM_ATTR_OVERLINE, 0);

    state.pen.fg = state.default_fg;
    setpenattr_col(state, VTERM_ATTR_FOREGROUND, state.default_fg);
    state.pen.bg = state.default_bg;
    setpenattr_col(state, VTERM_ATTR_BACKGROUND, state.default_bg);
    set_pen_ul_color(state, VTERM_NO_UNDERLINE_COLOR);

    state.pen.uri = 0;
    setpenattr_int(state, VTERM_ATTR_URI, 0);
}

/// Selects `pen` and reports each of its attributes, as DECRC does.
pub fn vterm_state_restorepen(state: &mut VTermStateFull, pen: VTermPen) {
    state.pen = pen;

    setpenattr_bool(state, VTERM_ATTR_BOLD, state.pen.bold() as i32);
    setpenattr_int(state, VTERM_ATTR_UNDERLINE, state.pen.underline() as i32);
    setpenattr_bool(state, VTERM_ATTR_ITALIC, state.pen.italic() as i32);
    setpenattr_bool(state, VTERM_ATTR_BLINK, state.pen.blink() as i32);
    setpenattr_bool(state, VTERM_ATTR_REVERSE, state.pen.reverse() as i32);
    setpenattr_bool(state, VTERM_ATTR_CONCEAL, state.pen.conceal() as i32);
    setpenattr_bool(state, VTERM_ATTR_STRIKE, state.pen.strike() as i32);
    setpenattr_int(state, VTERM_ATTR_FONT, state.pen.font() as i32);
    setpenattr_bool(state, VTERM_ATTR_SMALL, state.pen.small() as i32);
    setpenattr_int(state, VTERM_ATTR_BASELINE, state.pen.baseline() as i32);
    setpenattr_bool(state, VTERM_ATTR_DIM, state.pen.dim() as i32);
    setpenattr_bool(state, VTERM_ATTR_OVERLINE, state.pen.overline() as i32);

    setpenattr_col(state, VTERM_ATTR_FOREGROUND, state.pen.fg);
    setpenattr_col(state, VTERM_ATTR_BACKGROUND, state.pen.bg);
    let ul = state.pen.ul_color().unwrap_or(VTERM_NO_UNDERLINE_COLOR);
    setpenattr_col(state, VTERM_ATTR_UNDERLINE_COLOR, ul);

    setpenattr_int(state, VTERM_ATTR_URI, state.pen.uri);
}

pub fn vterm_state_set_default_colors(
    state: &mut VTermStateFull,
    default_fg: Option<&VTermColor>,
    default_bg: Option<&VTermColor>,
) {
    if let Some(default_fg) = default_fg {
        state.default_fg = *default_fg;
        let t = (state.default_fg.type_byte() & !VTERM_COLOR_DEFAULT_MASK) | VTERM_COLOR_DEFAULT_FG;
        state.default_fg.set_type_byte(t);
    }

    if let Some(default_bg) = default_bg {
        state.default_bg = *default_bg;
        let t = (state.default_bg.type_byte() & !VTERM_COLOR_DEFAULT_MASK) | VTERM_COLOR_DEFAULT_BG;
        state.default_bg.set_type_byte(t);
    }
}

/// Sets the default of ANSI color `index` (`g:terminal_color_N`), which OSC 104, DECSTR and RIS
/// restore.
pub fn vterm_state_set_palette_color(state: &mut VTermStateFull, index: i32, col: &VTermColor) {
    if (0..16).contains(&index) {
        state
            .palette
            .set_default(index as u8, [col.bytes[1], col.bytes[2], col.bytes[3]]);
    }
}

pub fn vterm_state_convert_color_to_rgb(state: &VTermStateFull, col: &mut VTermColor) {
    if col.is_indexed() {
        let [r, g, b] = state.palette.get(col.idx());
        col.set_rgb(r, g, b);
    }
    let t = col.type_byte() & VTERM_COLOR_TYPE_MASK;
    col.set_type_byte(t);
}

pub fn vterm_state_setpen(state: &mut VTermStateFull, args: &[i64]) {
    let argcount = args.len();
    let mut argi: usize = 0;

    while argi < argcount {
        if csi_arg_has_more(args[argi]) {
            argi = setpen_group(state, args, argi);
            continue;
        }
        let arg = csi_arg(args[argi]);
        match arg {
            CSI_ARG_MISSING | 0 => {
                vterm_state_resetpen(state);
            }
            1 => {
                let fg = state.pen.fg;
                state.pen.set_bold(1);
                setpenattr_bool(state, VTERM_ATTR_BOLD, 1);
                if !fg.is_default_fg()
                    && fg.is_indexed()
                    && fg.idx() < 8
                    && state.bold_is_highbright != 0
                {
                    let idx = i32::from(fg.idx()) + if state.pen.bold() != 0 { 8 } else { 0 };
                    set_pen_col_ansi(state, VTERM_ATTR_FOREGROUND, idx);
                }
            }
            2 => {
                state.pen.set_dim(1);
                setpenattr_bool(state, VTERM_ATTR_DIM, 1);
            }
            3 => {
                state.pen.set_italic(1);
                setpenattr_bool(state, VTERM_ATTR_ITALIC, 1);
            }
            4 => {
                state.pen.set_underline(VTERM_UNDERLINE_SINGLE);
                setpenattr_int(state, VTERM_ATTR_UNDERLINE, state.pen.underline() as i32);
            }
            // Rapid blink (6) sets the one blink attribute, as in xterm (#616).
            5 | 6 => {
                state.pen.set_blink(1);
                setpenattr_bool(state, VTERM_ATTR_BLINK, 1);
            }
            7 => {
                state.pen.set_reverse(1);
                setpenattr_bool(state, VTERM_ATTR_REVERSE, 1);
            }
            8 => {
                state.pen.set_conceal(1);
                setpenattr_bool(state, VTERM_ATTR_CONCEAL, 1);
            }
            9 => {
                state.pen.set_strike(1);
                setpenattr_bool(state, VTERM_ATTR_STRIKE, 1);
            }
            // The primary font. Nero draws no other, so the alternate fonts (11 to 19) are ignored
            // below (#773).
            10 => {
                state.pen.set_font(0);
                setpenattr_int(state, VTERM_ATTR_FONT, 0);
            }
            21 => {
                state.pen.set_underline(VTERM_UNDERLINE_DOUBLE);
                setpenattr_int(state, VTERM_ATTR_UNDERLINE, state.pen.underline() as i32);
            }
            22 => {
                state.pen.set_bold(0);
                setpenattr_bool(state, VTERM_ATTR_BOLD, 0);
                state.pen.set_dim(0);
                setpenattr_bool(state, VTERM_ATTR_DIM, 0);
            }
            23 => {
                state.pen.set_italic(0);
                setpenattr_bool(state, VTERM_ATTR_ITALIC, 0);
            }
            24 => {
                state.pen.set_underline(0);
                setpenattr_int(state, VTERM_ATTR_UNDERLINE, 0);
            }
            25 => {
                state.pen.set_blink(0);
                setpenattr_bool(state, VTERM_ATTR_BLINK, 0);
            }
            27 => {
                state.pen.set_reverse(0);
                setpenattr_bool(state, VTERM_ATTR_REVERSE, 0);
            }
            28 => {
                state.pen.set_conceal(0);
                setpenattr_bool(state, VTERM_ATTR_CONCEAL, 0);
            }
            29 => {
                state.pen.set_strike(0);
                setpenattr_bool(state, VTERM_ATTR_STRIKE, 0);
            }
            30..=37 => {
                let mut value = arg - 30;
                if state.pen.bold() != 0 && state.bold_is_highbright != 0 {
                    value += 8;
                }
                set_pen_col_ansi(state, VTERM_ATTR_FOREGROUND, value);
            }
            38 => {
                if argi + 1 >= argcount {
                    return;
                }
                let mut fg = state.pen.fg;
                argi += 1 + lookup_colour(
                    state,
                    csi_arg(args[argi + 1]),
                    &args[(argi + 2).min(argcount)..],
                    &mut fg,
                );
                state.pen.fg = fg;
                setpenattr_col(state, VTERM_ATTR_FOREGROUND, fg);
            }
            39 => {
                state.pen.fg = state.default_fg;
                setpenattr_col(state, VTERM_ATTR_FOREGROUND, state.pen.fg);
            }
            40..=47 => {
                let value = arg - 40;
                set_pen_col_ansi(state, VTERM_ATTR_BACKGROUND, value);
            }
            48 => {
                if argi + 1 >= argcount {
                    return;
                }
                let mut bg = state.pen.bg;
                argi += 1 + lookup_colour(
                    state,
                    csi_arg(args[argi + 1]),
                    &args[(argi + 2).min(argcount)..],
                    &mut bg,
                );
                state.pen.bg = bg;
                setpenattr_col(state, VTERM_ATTR_BACKGROUND, bg);
            }
            49 => {
                state.pen.bg = state.default_bg;
                setpenattr_col(state, VTERM_ATTR_BACKGROUND, state.pen.bg);
            }
            53 => {
                state.pen.set_overline(1);
                setpenattr_bool(state, VTERM_ATTR_OVERLINE, 1);
            }
            55 => {
                state.pen.set_overline(0);
                setpenattr_bool(state, VTERM_ATTR_OVERLINE, 0);
            }
            // The underline color takes a color as 38 and 48 do (#614).
            58 => {
                if argi + 1 >= argcount {
                    return;
                }
                // A color that doesn't parse leaves the pen's as it was.
                let mut ul = state.pen.ul_color().unwrap_or(VTERM_NO_UNDERLINE_COLOR);
                argi += 1 + lookup_colour(
                    state,
                    csi_arg(args[argi + 1]),
                    &args[(argi + 2).min(argcount)..],
                    &mut ul,
                );
                set_pen_ul_color(state, ul);
            }
            59 => set_pen_ul_color(state, VTERM_NO_UNDERLINE_COLOR),
            90..=97 => {
                let value = arg - 90 + 8;
                set_pen_col_ansi(state, VTERM_ATTR_FOREGROUND, value);
            }
            100..=107 => {
                let value = arg - 100 + 8;
                set_pen_col_ansi(state, VTERM_ATTR_BACKGROUND, value);
            }
            // Parameters Nero doesn't implement, among them the alternate fonts (11 to 19) and
            // superscript and subscript (73 to 75), which it doesn't draw. DEC STD 070 ignores
            // them, so a DECRQSS reply doesn't report them either, as in libghostty-vt (#773).
            _ => {}
        }

        while argi < argcount {
            let cur = args[argi];
            argi += 1;
            if !csi_arg_has_more(cur) {
                break;
            }
        }
    }
}

/// Appends `code:5:n` for an indexed color or `code:2::r:g:b` for an RGB one to `args`.
fn push_extended_color(col: &VTermColor, code: i64, args: &mut Vec<i64>) {
    let more = CSI_ARG_FLAG_MORE_U32 as i64;
    args.push(more | code);
    if col.is_indexed() {
        args.push(more | 5);
        args.push(i64::from(col.idx()));
    } else {
        args.push(more | 2);
        // The empty color-space ID of ITU T.416, as xterm writes it.
        args.push(more | i64::from(CSI_ARG_MISSING));
        args.push(more | i64::from(col.red()));
        args.push(more | i64::from(col.green()));
        args.push(i64::from(col.blue()));
    }
}

fn vterm_state_getpen_color(col: &VTermColor, args: &mut Vec<i64>, fg: bool) {
    if (fg && col.is_default_fg()) || (!fg && col.is_default_bg()) {
        return;
    }

    if col.is_indexed() {
        let idx = col.idx();
        if idx < 8 {
            args.push(i64::from(idx) + if fg { 30 } else { 40 });
        } else if idx < 16 {
            args.push(i64::from(idx - 8) + if fg { 90 } else { 100 });
        } else {
            push_extended_color(col, if fg { 38 } else { 48 }, args);
        }
    } else if col.is_rgb() {
        push_extended_color(col, if fg { 38 } else { 48 }, args);
    }
}

/// Appends the SGR arguments that select the current pen to `args`, in the order of
/// libghostty-vt's `printAttributes()`: an underline style other than single as `4:n`, double
/// included, and overline right after the underline (#773).
pub fn vterm_state_getpen(state: &VTermStateFull, args: &mut Vec<i64>) {
    let more = CSI_ARG_FLAG_MORE_U32 as i64;

    if state.pen.bold() != 0 {
        args.push(1);
    }
    if state.pen.dim() != 0 {
        args.push(2);
    }
    if state.pen.italic() != 0 {
        args.push(3);
    }
    match state.pen.underline() {
        VTERM_UNDERLINE_SINGLE => args.push(4),
        style @ VTERM_UNDERLINE_DOUBLE..=VTERM_UNDERLINE_DASHED => {
            args.push(4 | more);
            args.push(i64::from(style));
        }
        _ => {}
    }
    if state.pen.overline() != 0 {
        args.push(53);
    }
    if state.pen.blink() != 0 {
        args.push(5);
    }
    if state.pen.reverse() != 0 {
        args.push(7);
    }
    if state.pen.conceal() != 0 {
        args.push(8);
    }
    if state.pen.strike() != 0 {
        args.push(9);
    }

    vterm_state_getpen_color(&state.pen.fg, args, true);
    vterm_state_getpen_color(&state.pen.bg, args, false);
    // The underline color, as kitty, foot and VTE report it; libghostty-vt leaves it out (#632).
    if let Some(ul) = state.pen.ul_color()
        && (ul.is_indexed() || ul.is_rgb())
    {
        push_extended_color(&ul, 58, args);
    }
}

pub fn vterm_state_set_penattr(
    state: &mut VTermStateFull,
    attr: VTermAttr,
    r#type: VTermValueType,
    val: &mut VTermValue,
) -> i32 {
    if r#type != vterm_get_attr_type(attr) {
        return 0;
    }

    match attr {
        VTERM_ATTR_BOLD => state.pen.set_bold(val.boolean() as u32),
        VTERM_ATTR_UNDERLINE => state.pen.set_underline(val.number() as u32),
        VTERM_ATTR_ITALIC => state.pen.set_italic(val.boolean() as u32),
        VTERM_ATTR_BLINK => state.pen.set_blink(val.boolean() as u32),
        VTERM_ATTR_REVERSE => state.pen.set_reverse(val.boolean() as u32),
        VTERM_ATTR_CONCEAL => state.pen.set_conceal(val.boolean() as u32),
        VTERM_ATTR_STRIKE => state.pen.set_strike(val.boolean() as u32),
        VTERM_ATTR_FONT => state.pen.set_font(val.number() as u32),
        VTERM_ATTR_FOREGROUND => state.pen.fg = val.color(),
        VTERM_ATTR_BACKGROUND => state.pen.bg = val.color(),
        VTERM_ATTR_SMALL => state.pen.set_small(val.boolean() as u32),
        VTERM_ATTR_BASELINE => state.pen.set_baseline(val.number() as u32),
        VTERM_ATTR_URI => state.pen.uri = val.number(),
        VTERM_ATTR_DIM => state.pen.set_dim(val.boolean() as u32),
        VTERM_ATTR_OVERLINE => state.pen.set_overline(val.boolean() as u32),
        VTERM_ATTR_UNDERLINE_COLOR => {
            let col = val.color();
            state
                .pen
                .set_ul_color((!col.is_default_fg()).then_some(col));
        }
        _ => return 0,
    }

    if let Some(callbacks) = state.callbacks
        && let Some(cb) = callbacks.setpenattr
    {
        cb(attr, val, state.screen_opt());
    }

    1
}
